//! Values that outlive the version of the program that made them.
//!
//! A struct is a set of named fields and a sum value knows the name of its case, so a value of an
//! older version can be compared with the type as it is now: fields that are gone are dropped, new
//! ones get a value, cases get their new number, and integers become floats where the type did.
//! A value whose type has a condition has to meet it as it is now.
//! What cannot fit is reported to the caller, who starts it anew.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::sync::Arc;

use super_core::{Interner, SymId, TypeId, names};
use super_frontend::sema::{TypeKind, TypedModule};

use crate::fields::Fields;
use crate::list::List;
use crate::sched::SharedCell;
use crate::value::Value;

/// The types of one version of a program.
pub(crate) struct Types {
    typed: Arc<TypedModule>,
    names: Arc<Interner>,
    /// Structs and sums by the name their values carry.
    labels: HashMap<String, TypeId>,
    /// Fields that a value of an older version may lack or hold with another type.
    young: HashSet<(String, String)>,
    /// Some type changed since the program started, so older values may turn up anywhere.
    pub changed: bool,
}

impl Types {
    pub fn new(typed: Arc<TypedModule>, names: Arc<Interner>, before: Option<&Types>) -> Self {
        let labels = (typed.structs.iter().chain(&typed.sums))
            .map(|(name, ty)| (names.resolve(*name).to_owned(), *ty))
            .collect();
        let mut types = Self {
            typed,
            names,
            labels,
            young: HashSet::new(),
            changed: false,
        };
        if let Some(before) = before {
            types.changed = before.changed || types.differ_from(before);
            let mut young = before.young.clone();
            for (label, id) in &types.labels {
                let Some(old) = before.labels.get(label) else {
                    continue;
                };
                let old: HashMap<_, _> = before.fields(*old).collect();
                for (field, ty) in types.fields(*id) {
                    let same = old
                        .get(field)
                        .is_some_and(|t| before.text(*t) == types.text(ty));
                    if !same {
                        young.insert((label.clone(), field.to_owned()));
                    }
                }
            }
            types.young = young;
        }
        types
    }

    /// Whether the default of this field may be needed for a value that has none.
    pub fn wants_default(&self, owner: SymId, field: SymId) -> bool {
        let name = |id| self.names.resolve(id).to_owned();
        self.young.contains(&(name(owner), name(field)))
    }

    /// Whether a type that both versions have means something else now.
    pub fn differ_from(&self, before: &Types) -> bool {
        self.labels.iter().any(|(label, id)| {
            let old = before.labels.get(label);
            old.is_some_and(|old| before.definition(*old) != self.definition(*id))
        })
    }

    /// Whether some type has a condition. What it says may change with the functions it calls.
    pub fn have_conditions(&self) -> bool {
        !self.typed.refined.is_empty()
    }

    pub fn state(&self, name: SymId) -> Option<TypeId> {
        self.typed.states.get(&name).copied()
    }

    fn kind(&self, id: TypeId) -> &TypeKind {
        self.typed.types.get_type(id)
    }

    /// The type as the source writes it, with the fields of a record that has no name.
    pub fn text(&self, id: TypeId) -> String {
        match self.kind(id) {
            TypeKind::Struct { name, fields, .. } if self.names.resolve(*name).is_empty() => {
                let fields: Vec<String> = fields
                    .iter()
                    .map(|f| format!("{}: {}", self.names.resolve(f.name), self.text(f.ty)))
                    .collect();
                format!("{{{}}}", fields.join(", "))
            }
            TypeKind::Optional(t) => format!("{}?", self.text(*t)),
            TypeKind::Error(t) => format!("{}!", self.text(*t)),
            TypeKind::Array(t) => format!("[{}]", self.text(*t)),
            TypeKind::Shared(t) => format!("shared {}", self.text(*t)),
            TypeKind::Map { key, value } => {
                format!("{{{}: {}}}", self.text(*key), self.text(*value))
            }
            _ => self.typed.type_name(id, &self.names),
        }
    }

    fn fields(&self, id: TypeId) -> impl Iterator<Item = (&str, TypeId)> {
        let fields = match self.kind(id) {
            TypeKind::Struct { fields, .. } => fields.as_slice(),
            _ => &[],
        };
        fields.iter().map(|f| (self.names.resolve(f.name), f.ty))
    }

    fn definition(&self, id: TypeId) -> String {
        let mut out = self.typed.condition(id, &self.names).unwrap_or_default();
        for (name, ty) in self.fields(id) {
            let _ = write!(out, "{name}: {}, ", self.text(ty));
        }
        if let TypeKind::Sum { variants, .. } = self.kind(id) {
            for v in variants {
                let _ = write!(out, "{} {}(", v.tag, self.names.resolve(v.name));
                for (name, ty) in &v.fields {
                    let _ = write!(out, "{}: {}, ", self.names.resolve(*name), self.text(*ty));
                }
                out.push(')');
            }
        }
        out
    }

    /// The type of a field that a case of a sum carries.
    fn payload(&self, label: &str, case: &str, field: &str) -> Option<TypeId> {
        let TypeKind::Sum { variants, .. } = self.kind(*self.labels.get(label)?) else {
            return None;
        };
        let is = |id: SymId, text: &str| self.names.resolve(id) == text;
        let case = variants.iter().find(|v| is(v.name, case))?;
        let field = case.fields.iter().find(|(name, _)| is(*name, field))?;
        Some(field.1)
    }

    /// The case that a sum value stands for when it is only its number.
    fn case_of(&self, label: &str, tag: i64) -> Option<&str> {
        let TypeKind::Sum { variants, .. } = self.kind(*self.labels.get(label)?) else {
            return None;
        };
        let case = variants.iter().find(|v| i64::from(v.tag) == tag)?;
        Some(self.names.resolve(case.name))
    }
}

/// Where new fields get their values.
pub(crate) trait Fresh {
    /// The value that the `state` starts with in the new version.
    fn first(&mut self) -> Option<Value>;
    /// The declared default of a struct field.
    fn default(&mut self, label: &str, field: &str) -> Option<Value>;
    /// Whether `v` meets the condition of the type called `name`.
    fn holds(&mut self, name: SymId, v: &Value) -> bool;
}

enum Step {
    Field(String),
    /// An element or entry, which the first value has no counterpart for.
    Within,
}

/// One pass over a value. `Ok(None)` means that it can stay as it is.
type Fit = Result<Option<Value>, String>;

pub(crate) struct Reshape<'a> {
    pub to: &'a Types,
    /// The types that the value was made with. Without them only what surely changed is adapted,
    /// and what does not fit stays as it is.
    pub from: Option<&'a Types>,
    /// Number of parameters of a function.
    pub arity: &'a dyn Fn(u16) -> Option<usize>,
    pub fresh: &'a mut dyn Fresh,
    /// Parts that were replaced because they did not fit, and why.
    pub lost: Vec<(String, String)>,
    /// New contents of `shared` cells. The cells are changed when the whole value fits.
    pub cells: Vec<(Arc<SharedCell>, Value)>,
    seen: HashSet<usize>,
    path: Vec<Step>,
}

impl<'a> Reshape<'a> {
    pub fn new(
        to: &'a Types,
        from: Option<&'a Types>,
        arity: &'a dyn Fn(u16) -> Option<usize>,
        fresh: &'a mut dyn Fresh,
    ) -> Self {
        Self {
            to,
            from,
            arity,
            fresh,
            lost: Vec::new(),
            cells: Vec::new(),
            seen: HashSet::new(),
            path: Vec::new(),
        }
    }

    /// The value of the `state` called `name`.
    pub fn state(&mut self, name: &str, value: &Value, was: TypeId, ty: TypeId) -> Fit {
        self.path = vec![Step::Field(names::plain(name).into_owned())];
        let same = self
            .from
            .is_some_and(|from| from.text(was) == self.to.text(ty));
        self.fit(value, ty, same)
    }

    /// A value of which nothing is known but what it says itself.
    pub fn any(&mut self, value: &Value) -> Option<Value> {
        self.unknown(value).ok().flatten()
    }

    fn fit(&mut self, v: &Value, ty: TypeId, same: bool) -> Fit {
        let new = self.fit_plain(v, ty, same)?;
        let v = new.as_ref().unwrap_or(v);
        self.meets(v, ty)?;
        if let TypeKind::Array(element) = *self.to.kind(ty)
            && self.to.typed.refined.contains_key(&element)
        {
            match v {
                Value::ArrayI64(items) => {
                    let mut items = items.iter().map(|n| Value::Int(*n));
                    items.try_for_each(|v| self.meets(&v, element))?;
                }
                Value::ArrayF64(items) => {
                    let mut items = items.iter().map(|x| Value::Float(*x));
                    items.try_for_each(|v| self.meets(&v, element))?;
                }
                _ => {}
            }
        }
        Ok(new)
    }

    /// An error if `ty` has a condition that is false for `v`.
    fn meets(&mut self, v: &Value, ty: TypeId) -> Result<(), String> {
        let to = self.to;
        match to.typed.refined.get(&ty) {
            Some(refined) if !self.fresh.holds(refined.name, v) => {
                let condition = to.typed.condition(ty, &to.names).unwrap_or_default();
                Err(format!(
                    "`{}` is `{}` now, which `{v}` is not",
                    names::plain(to.names.resolve(refined.name)),
                    names::plain(&condition)
                ))
            }
            _ => Ok(()),
        }
    }

    /// `same`: the type reads as it did, so a value that does not match it never did.
    fn fit_plain(&mut self, v: &Value, ty: TypeId, same: bool) -> Fit {
        let to = self.to;
        let kind = to.kind(ty);
        let fits = match (kind, v) {
            (TypeKind::Named(name) | TypeKind::Struct { name, .. }, _)
                if to.labels.contains_key(to.names.resolve(*name)) =>
            {
                return self.labelled(v, to.names.resolve(*name), ty, same);
            }
            (TypeKind::Sum { name, .. }, _) => {
                return self.labelled(v, to.names.resolve(*name), ty, same);
            }
            (TypeKind::Struct { .. }, Value::Struct { label: None, .. } | Value::Map(_)) => {
                return self.anonymous(v, ty, same);
            }
            (TypeKind::Struct { .. }, Value::ExtRef { .. }) => true,
            (TypeKind::Optional(_) | TypeKind::Error(_), Value::Null | Value::Optional(None)) => {
                true
            }
            (TypeKind::Error(_), Value::Error(_)) => true,
            (TypeKind::Optional(inner) | TypeKind::Error(inner), Value::Optional(Some(held))) => {
                let held = self.fit(held, *inner, same)?;
                return Ok(held.map(|v| Value::Optional(Some(Box::new(v)))));
            }
            (TypeKind::Optional(inner) | TypeKind::Error(inner), _) => {
                return self.fit(v, *inner, same);
            }
            (TypeKind::Bool, v) => matches!(v, Value::Bool(_)),
            (
                TypeKind::I8
                | TypeKind::I16
                | TypeKind::I32
                | TypeKind::I64
                | TypeKind::I128
                | TypeKind::U8
                | TypeKind::U16
                | TypeKind::U32
                | TypeKind::U64,
                v,
            ) => matches!(v, Value::Int(_)),
            (TypeKind::F32 | TypeKind::F64, Value::Int(n)) if !same => {
                return Ok(Some(Value::Float(*n as f64)));
            }
            (TypeKind::F32 | TypeKind::F64, v) => matches!(v, Value::Float(_)),
            (TypeKind::Str, v) => matches!(v, Value::Str(_) | Value::Bytes(_)),
            (TypeKind::Duration, v) => matches!(v, Value::Duration(_)),
            (TypeKind::Array(element), v) => return self.list(v, *element, same),
            (TypeKind::Map { value, .. }, Value::Map(entries)) => {
                let entries = self.entries(entries, |_| Some((*value, same)))?;
                return Ok(entries.map(Value::Map));
            }
            // `{}` and `{a: 1}` may be stored where a map is declared.
            (TypeKind::Map { .. }, Value::Struct { label: None, .. }) => true,
            (TypeKind::Func { params, .. }, Value::Func(idx)) => {
                (self.arity)(*idx).is_none_or(|n| n == params.len())
            }
            (TypeKind::Func { params, .. }, Value::Closure { fn_idx, env }) => {
                (self.arity)(*fn_idx).is_none_or(|n| n == params.len() + env.len())
            }
            (TypeKind::Chan(_), v) => matches!(v, Value::Chan(_)),
            (TypeKind::Task(_), v) => matches!(v, Value::Task(_)),
            (TypeKind::Shared(inner), Value::SharedInt(_)) => {
                matches!(to.kind(*inner), TypeKind::I64 | TypeKind::Infer)
            }
            (TypeKind::Shared(inner), Value::Shared(cell)) => {
                return self.cell(cell, Some((*inner, same)));
            }
            (
                TypeKind::Struct { .. }
                | TypeKind::Map { .. }
                | TypeKind::Func { .. }
                | TypeKind::Shared(_),
                _,
            ) => false,
            // Nothing is said about the value, except by the value itself.
            _ => return self.unknown(v),
        };
        if fits || same || self.from.is_none() {
            return self.unknown(v);
        }
        Err(self.mismatch(ty, v))
    }

    fn mismatch(&self, ty: TypeId, v: &Value) -> String {
        let found = match v {
            Value::Struct { label: Some(l), .. } => names::plain(l).into_owned(),
            Value::Sum { name, .. } => names::plain(name).into_owned(),
            Value::Null | Value::Optional(None) => "none".to_owned(),
            Value::Func(_) | Value::Closure { .. } => "function with other parameters".to_owned(),
            v => crate::traits::kind(Some(v)).to_owned(),
        };
        let want = self.to.text(ty);
        format!("it is `{}` now, not `{found}`", names::plain(&want))
    }

    /// A place declared with a struct or sum type.
    fn labelled(&mut self, v: &Value, label: &str, ty: TypeId, same: bool) -> Fit {
        match v {
            Value::Struct { label: Some(l), .. } | Value::Sum { name: l, .. } if l == label => {
                return self.unknown(v);
            }
            Value::ExtRef { .. } => return Ok(None),
            // A case without payload may be stored as its number.
            Value::Int(tag) => {
                let Some(from) = self.from else {
                    return Ok(None);
                };
                if let Some(case) = from.case_of(label, *tag) {
                    let kind = self.to.labels.get(label).map(|id| self.to.kind(*id));
                    let Some(TypeKind::Sum { variants, .. }) = kind else {
                        return Err(self.mismatch(ty, v));
                    };
                    let now = variants
                        .iter()
                        .find(|x| self.to.names.resolve(x.name) == case);
                    return match now {
                        Some(now) if i64::from(now.tag) == *tag => Ok(None),
                        Some(now) => Ok(Some(Value::Int(i64::from(now.tag)))),
                        None => Err(no_case(label, case)),
                    };
                }
            }
            _ => {}
        }
        if same || self.from.is_none() {
            return self.unknown(v);
        }
        Err(self.mismatch(ty, v))
    }

    /// A value whose own names say what it is.
    fn unknown(&mut self, v: &Value) -> Fit {
        Ok(match v {
            Value::Struct {
                name,
                label: Some(label),
                fields,
            } => {
                let Some(&ty) = self.to.labels.get(label) else {
                    return Ok(None);
                };
                self.record(fields, ty, label)?.map(|fields| Value::Struct {
                    name: *name,
                    label: Some(label.clone()),
                    fields,
                })
            }
            Value::Sum { .. } => return self.sum(v),
            Value::Struct { name, fields, .. } => {
                self.entries(fields, |_| None)?.map(|fields| Value::Struct {
                    name: *name,
                    label: None,
                    fields,
                })
            }
            Value::Map(entries) => self.entries(entries, |_| None)?.map(Value::Map),
            Value::Array(items) => self.elements(items, None)?.map(Value::Array),
            Value::Optional(Some(held)) => self
                .unknown(held)?
                .map(|v| Value::Optional(Some(Box::new(v)))),
            Value::Shared(cell) => self.cell(cell, None)?,
            Value::Closure { fn_idx, env } => self.elements(env, None)?.map(|env| Value::Closure {
                fn_idx: *fn_idx,
                env,
            }),
            _ => None,
        })
    }

    fn sum(&mut self, v: &Value) -> Fit {
        let Value::Sum {
            tag,
            name,
            variant,
            fields,
        } = v
        else {
            return Ok(None);
        };
        let to = self.to;
        let kind = to.labels.get(name).map(|id| to.kind(*id));
        let Some(TypeKind::Sum { variants, .. }) = kind else {
            return Ok(None);
        };
        let mut cases = variants.iter();
        let Some(now) = cases.find(|x| to.names.resolve(x.name) == variant) else {
            return match self.from {
                Some(_) => Err(no_case(name, variant)),
                None => Ok(None),
            };
        };
        if self.from.is_some() {
            for (field, _) in &now.fields {
                let field = to.names.resolve(*field);
                if !fields.contains_key(field) {
                    return Err(format!(
                        "`{}.{variant}` has a new `{field}`",
                        names::plain(name)
                    ));
                }
            }
        }
        let from = self.from;
        let changed = self.entries(fields, |field| {
            let ty = to.payload(name, variant, field)?;
            let was = from.map(|from| Some(from.text(from.payload(name, variant, field)?)));
            let same = was.is_none_or(|was| was.is_some_and(|was| was == to.text(ty)));
            Some((ty, same))
        })?;
        if changed.is_none() && now.tag == *tag {
            return Ok(None);
        }
        Ok(Some(Value::Sum {
            tag: now.tag,
            name: name.clone(),
            variant: variant.clone(),
            fields: changed.unwrap_or_else(|| fields.clone()),
        }))
    }

    /// The fields of a struct called `label`.
    fn record(
        &mut self,
        fields: &Fields,
        ty: TypeId,
        label: &str,
    ) -> Result<Option<Fields>, String> {
        let to = self.to;
        let from = self.from;
        let old: Option<HashMap<&str, TypeId>> =
            from.and_then(|from| Some(from.fields(*from.labels.get(label)?).collect()));
        let mut out: Option<Fields> = None;
        for (field, ty) in to.fields(ty) {
            self.path.push(Step::Field(field.to_owned()));
            let depth = self.path.len();
            let set = match fields.get(field) {
                Some(v) => {
                    let same = match (from, &old) {
                        (Some(from), Some(old)) => old
                            .get(field)
                            .is_some_and(|was| from.text(*was) == to.text(ty)),
                        _ => true,
                    };
                    let fit = self.fit(v, ty, same);
                    self.path.truncate(depth);
                    match fit {
                        Ok(set) => set,
                        Err(why) => match self.replacement(label, field) {
                            Some(v) => {
                                self.lost.push((self.place(), why));
                                Some(v)
                            }
                            None => return Err(format!("`{}`: {why}", self.place())),
                        },
                    }
                }
                // It may have been left out before, too.
                None if old.as_ref().is_some_and(|old| old.contains_key(field)) => None,
                None => match self.replacement(label, field) {
                    Some(v) => Some(v),
                    None if from.is_some() && !self.may_lack(ty) => {
                        return Err(format!("`{}` is new and has no default", self.place()));
                    }
                    None => None,
                },
            };
            self.path.pop();
            if let Some(v) = set {
                let out = out.get_or_insert_with(|| fields.clone());
                out.insert(field.to_owned(), v);
            }
        }
        let gone: Vec<&String> = fields
            .keys()
            .filter(|key| !to.fields(ty).any(|(field, _)| field == key.as_str()))
            .collect();
        if !gone.is_empty() {
            let out = out.get_or_insert_with(|| fields.clone());
            for key in gone {
                out.remove(key);
            }
        }
        Ok(out)
    }

    /// A record without a name. Its type is that of the literal the `state` starts with.
    fn anonymous(&mut self, v: &Value, ty: TypeId, same: bool) -> Fit {
        let (Value::Struct { fields, .. } | Value::Map(fields)) = v else {
            return Ok(None);
        };
        let to = self.to;
        let mut out = None;
        for (field, ty) in to.fields(ty) {
            self.path.push(Step::Field(field.to_owned()));
            let depth = self.path.len();
            let set = match fields.get(field) {
                Some(v) => {
                    let fit = self.fit(v, ty, same);
                    self.path.truncate(depth);
                    match fit {
                        Ok(set) => set,
                        Err(why) => match self.replacement("", field) {
                            Some(v) => {
                                self.lost.push((self.place(), why));
                                Some(v)
                            }
                            None => return Err(why),
                        },
                    }
                }
                None if same => None,
                None => self.replacement("", field),
            };
            self.path.pop();
            if let Some(v) = set {
                let out = out.get_or_insert_with(|| fields.clone());
                out.insert(field.to_owned(), v);
            }
        }
        Ok(out.map(|fields| match v {
            Value::Struct { name, label, .. } => Value::Struct {
                name: *name,
                label: label.clone(),
                fields,
            },
            _ => Value::Map(fields),
        }))
    }

    /// Whether a struct may lack a field of this type.
    fn may_lack(&self, ty: TypeId) -> bool {
        matches!(
            self.to.kind(ty),
            TypeKind::Optional(_) | TypeKind::Infer | TypeKind::Error(_)
        )
    }

    /// What the field at the current path starts with: its value in the first value of the
    /// `state`, or else the default that its struct declares.
    fn replacement(&mut self, label: &str, field: &str) -> Option<Value> {
        self.first_value(label)
            .or_else(|| self.fresh.default(label, field))
    }

    fn first_value(&mut self, label: &str) -> Option<Value> {
        if self.from.is_none() || self.path.iter().any(|s| matches!(s, Step::Within)) {
            return None;
        }
        let mut at = self.fresh.first()?;
        let last = self.path.len() - 1;
        for (i, step) in self.path.iter().enumerate().skip(1) {
            let Step::Field(name) = step else { return None };
            while let Value::Optional(Some(held)) = at {
                at = *held;
            }
            let (Value::Struct { fields, .. } | Value::Map(fields)) = &at else {
                return None;
            };
            // The same path may lead through another type there.
            if i == last
                && !matches!(&at, Value::Struct { label: l, .. } if l.as_deref().unwrap_or("") == label)
                && !label.is_empty()
            {
                return None;
            }
            at = fields.get(name)?.clone();
        }
        Some(at)
    }

    fn entries(
        &mut self,
        entries: &Fields,
        ty: impl Fn(&str) -> Option<(TypeId, bool)>,
    ) -> Result<Option<Fields>, String> {
        let mut out: Option<Fields> = None;
        self.path.push(Step::Within);
        for (key, v) in entries {
            let new = match ty(key) {
                Some((ty, same)) => self.fit(v, ty, same)?,
                None => self.unknown(v)?,
            };
            if let Some(v) = new {
                out.get_or_insert_with(|| entries.clone())
                    .insert(key.clone(), v);
            }
        }
        self.path.pop();
        Ok(out)
    }

    fn list(&mut self, v: &Value, element: TypeId, same: bool) -> Fit {
        let kind = self.to.kind(element);
        let float = matches!(kind, TypeKind::F32 | TypeKind::F64);
        let any = matches!(kind, TypeKind::Infer);
        let int = matches!(
            kind,
            TypeKind::I8
                | TypeKind::I16
                | TypeKind::I32
                | TypeKind::I64
                | TypeKind::I128
                | TypeKind::U8
                | TypeKind::U16
                | TypeKind::U32
                | TypeKind::U64
        );
        let fits = match v {
            Value::Array(items) => {
                return Ok(self
                    .elements(items, Some((element, same)))?
                    .map(Value::Array));
            }
            Value::ArrayI64(items) if float && !same => {
                let floats: Vec<f64> = items.iter().map(|n| *n as f64).collect();
                return Ok(Some(floats.into()));
            }
            Value::ArrayI64(items) => any || int || items.is_empty(),
            Value::ArrayF64(items) => any || float || items.is_empty(),
            Value::Bytes(_) | Value::Range { .. } => any || int,
            Value::ExtSlice { .. } => true,
            _ => false,
        };
        if fits || same || self.from.is_none() {
            return Ok(None);
        }
        let want = self.to.text(element);
        Err(format!(
            "it is `[{}]` now, not `{}`",
            names::plain(&want),
            crate::traits::kind(Some(v))
        ))
    }

    fn elements(
        &mut self,
        items: &List,
        ty: Option<(TypeId, bool)>,
    ) -> Result<Option<List>, String> {
        let mut out: Option<Vec<Value>> = None;
        self.path.push(Step::Within);
        for (i, v) in items.iter().enumerate() {
            let new = match ty {
                Some((ty, same)) => self.fit(v, ty, same)?,
                None => self.unknown(v)?,
            };
            if let Some(v) = new {
                out.get_or_insert_with(|| items.to_vec())[i] = v;
            }
        }
        self.path.pop();
        Ok(out.map(List::from))
    }

    /// Everyone who holds the cell goes on sharing it, so what changes is its content.
    fn cell(&mut self, cell: &Arc<SharedCell>, ty: Option<(TypeId, bool)>) -> Fit {
        // A cell can be reached from several places, itself included.
        if self.seen.insert(Arc::as_ptr(cell) as usize) {
            self.path.push(Step::Within);
            let held = cell.load();
            let new = match ty {
                Some((ty, same)) => self.fit(&held, ty, same)?,
                None => self.unknown(&held)?,
            };
            self.path.pop();
            if let Some(new) = new {
                self.cells.push((Arc::clone(cell), new));
            }
        }
        Ok(None)
    }

    /// The current path as the source would write it.
    fn place(&self) -> String {
        let mut out = String::new();
        for step in &self.path {
            match step {
                Step::Field(name) => {
                    if !out.is_empty() {
                        out.push('.');
                    }
                    out.push_str(name);
                }
                Step::Within => out.push_str("[…]"),
            }
        }
        out
    }
}

fn no_case(sum: &str, case: &str) -> String {
    format!("`{}` has no case `{case}` now", names::plain(sum))
}

/// Collect the functions that `value` refers to. `false` when some may be out of sight, as in a
/// channel or in the result of a task.
pub(crate) fn functions_in(value: &Value, found: &mut HashSet<u16>) -> bool {
    fn walk(value: &Value, found: &mut HashSet<u16>, cells: &mut HashSet<usize>) -> bool {
        match value {
            Value::Func(idx) => {
                found.insert(*idx);
                true
            }
            Value::Closure { fn_idx, env } => {
                found.insert(*fn_idx);
                env.iter().all(|v| walk(v, found, cells))
            }
            Value::Array(items) => items.iter().all(|v| walk(v, found, cells)),
            Value::Map(fields) | Value::Struct { fields, .. } | Value::Sum { fields, .. } => {
                found.extend(fields.drop_method());
                fields.values().all(|v| walk(v, found, cells))
            }
            Value::Optional(Some(held)) => walk(held, found, cells),
            Value::Shared(cell) => {
                !cells.insert(Arc::as_ptr(cell) as usize) || walk(&cell.load(), found, cells)
            }
            Value::Chan(_) | Value::Task(_) => false,
            _ => true,
        }
    }
    walk(value, found, &mut HashSet::new())
}
