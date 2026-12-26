//! Values that exist while the program is compiled.

use super::map::Entries;
use crate::ast::{Expr, FnBody, Param};
use std::cmp::Ordering;
use std::collections::HashMap;
use super_core::show::{push_float, push_quoted};
use super_core::{Interner, SymId};

/// What lies deeper in a value is shown as `...`, as in the running program.
pub(super) const DEEPEST: usize = 32;

#[derive(Clone, Debug)]
pub enum CtValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    /// In nanoseconds.
    Duration(i64),
    Str(String),
    Array(Vec<CtValue>),
    /// `a..b` as a value: the list of these numbers, which is shown the way it was written.
    Range(i64, i64),
    /// A map, or an anonymous record. Entries keep the order they were written in.
    Map(Entries),
    Struct {
        name: SymId,
        fields: Vec<(SymId, CtValue)>,
    },
    Variant {
        sum: SymId,
        variant: SymId,
        fields: Vec<(SymId, CtValue)>,
    },
    /// The result of `fail`.
    Failed(String),
    /// Quoted code, `Code[T]`.
    Code(Box<Quoted>),
    /// A type, as in `User.size`.
    TypeRef(SymId),
    Function(Box<Closure>),
}

#[derive(Clone, Debug)]
pub struct Quoted {
    pub code: Expr,
    /// How many expressions, statements and blocks there are in it.
    pub size: u64,
}

impl CtValue {
    /// Quoted code is only there to be spliced, and a type to be asked: they have no value at run
    /// time. That of a file is made later, but it is a value like any other.
    pub(super) fn is_for_compiler(&self) -> bool {
        match self {
            CtValue::Code(_) => !self.holds_file(),
            other => matches!(other, CtValue::TypeRef(_)),
        }
    }

    /// Is an `embed "…"` in it?
    pub(super) fn holds_file(&self) -> bool {
        match self {
            CtValue::Code(code) => matches!(code.code, Expr::Embed { .. }),
            CtValue::Array(items) => items.iter().any(Self::holds_file),
            CtValue::Map(entries) => entries.iter().any(|(_, value)| value.holds_file()),
            CtValue::Struct { fields, .. } | CtValue::Variant { fields, .. } => {
                fields.iter().any(|(_, value)| value.holds_file())
            }
            _ => false,
        }
    }

    /// Is there a function in it?
    pub(super) fn holds_function(&self) -> bool {
        match self {
            CtValue::Function(_) => true,
            CtValue::Array(items) => items.iter().any(Self::holds_function),
            CtValue::Map(entries) => entries.iter().any(|(_, value)| value.holds_function()),
            CtValue::Struct { fields, .. } | CtValue::Variant { fields, .. } => {
                fields.iter().any(|(_, value)| value.holds_function())
            }
            _ => false,
        }
    }

    /// How much there is to copy, in units of about ten bytes. What has a place of its own in
    /// memory also takes time to make.
    pub(super) fn weight(&self) -> u64 {
        const OWN: u64 = 32;
        const PLAIN: u64 = 4;
        match self {
            Self::Array(items) => OWN + items.iter().map(Self::weight).sum::<u64>(),
            Self::Map(entries) => {
                let entries = entries.iter().map(|(_, value)| OWN + value.weight());
                OWN + entries.sum::<u64>()
            }
            Self::Struct { fields, .. } | Self::Variant { fields, .. } => {
                OWN + fields.iter().map(|(_, value)| value.weight()).sum::<u64>()
            }
            Self::Str(text) => OWN + text.len() as u64 / 8,
            Self::Function(function) => match &**function {
                Closure::Lambda { vars, .. } => {
                    OWN + vars.values().map(|value| value.weight()).sum::<u64>()
                }
                Closure::Named(_) => OWN,
            },
            Self::Code(code) => OWN * (1 + code.size),
            _ => PLAIN,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Closure {
    /// A function of the program.
    Named(SymId),
    Lambda {
        params: Vec<Param>,
        body: FnBody,
        /// Copies of the variables around it.
        vars: HashMap<SymId, CtValue>,
        code: Box<Expr>,
    },
}

impl CtValue {
    /// What it is, for messages.
    pub fn kind(&self) -> &'static str {
        match self {
            CtValue::Null => "`none`",
            CtValue::Bool(_) => "a `bool`",
            CtValue::Int(_) => "a whole number",
            CtValue::Float(_) => "a float",
            CtValue::Duration(_) => "a duration",
            CtValue::Str(_) => "text",
            CtValue::Array(_) | CtValue::Range(..) => "an array",
            CtValue::Map(_) => "a map",
            CtValue::Struct { .. } => "a struct",
            CtValue::Variant { .. } => "a variant",
            CtValue::Failed(_) => "an error",
            CtValue::Code(_) => "code",
            CtValue::TypeRef(_) => "a type",
            CtValue::Function(_) => "a function",
        }
    }

    /// As `"{value}"` shows it; with `quote`, text stands in quotes.
    pub fn text(&self, interner: &Interner, quote: bool) -> String {
        self.text_in(interner, quote, 0)
    }

    /// The text of what is a part of `depth` other values.
    pub(super) fn text_in(&self, interner: &Interner, quote: bool, depth: usize) -> String {
        let mut out = String::new();
        self.write(&mut out, interner, quote, depth);
        out
    }

    fn write(&self, out: &mut String, interner: &Interner, quote: bool, depth: usize) {
        if depth > DEEPEST {
            out.push_str("...");
            return;
        }
        let plain = |name: SymId| super_core::names::plain(interner.resolve(name)).into_owned();
        match self {
            CtValue::Null => out.push_str("none"),
            CtValue::Bool(b) => out.push_str(&b.to_string()),
            CtValue::Int(n) => out.push_str(&n.to_string()),
            CtValue::Float(f) => push_float(out, *f),
            CtValue::Duration(ns) => out.push_str(&format!("{ns}ns")),
            CtValue::Str(text) if quote => push_quoted(out, text),
            CtValue::Str(text) => out.push_str(text),
            CtValue::Array(items) => {
                out.push('[');
                for (at, item) in items.iter().enumerate() {
                    if at > 0 {
                        out.push_str(", ");
                    }
                    item.write(out, interner, true, depth + 1);
                }
                out.push(']');
            }
            CtValue::Range(start, end) => out.push_str(&format!("{start}..{end}")),
            CtValue::Map(entries) => {
                let entries = entries.iter().map(|(name, value)| (name.as_str(), value));
                write_fields(out, interner, entries.collect(), depth);
            }
            CtValue::Struct { name, fields } => {
                out.push_str(&plain(*name));
                let fields = fields.iter().map(|(n, v)| (interner.resolve(*n), v));
                write_fields(out, interner, fields.collect(), depth);
            }
            CtValue::Variant {
                sum,
                variant,
                fields,
            } => {
                out.push_str(&format!("{}.{}", plain(*sum), plain(*variant)));
                if !fields.is_empty() {
                    let fields = fields.iter().map(|(n, v)| (interner.resolve(*n), v));
                    write_fields(out, interner, fields.collect(), depth);
                }
            }
            CtValue::Failed(message) => {
                out.push_str("error(");
                push_quoted(out, message);
                out.push(')');
            }
            CtValue::TypeRef(name) => out.push_str(&plain(*name)),
            CtValue::Code(_) => out.push_str("code"),
            CtValue::Function(_) => out.push_str("function"),
        }
    }

    /// A list of floats holds floats only: `1` next to `2.5` is `1.0`.
    pub(super) fn like(self, other: Option<&CtValue>) -> Self {
        match (self, other) {
            (CtValue::Int(n), Some(CtValue::Float(_))) => CtValue::Float(n as f64),
            (value, _) => value,
        }
    }

    /// The name that `kind_of` and the library know this kind of value by at run time.
    pub(super) fn run_time_kind(&self) -> &'static str {
        match self {
            CtValue::Null => "none",
            CtValue::Bool(_) => "bool",
            CtValue::Int(_) => "i64",
            CtValue::Float(_) => "f64",
            CtValue::Duration(_) => "duration",
            CtValue::Str(_) => "str",
            CtValue::Array(_) => "array",
            CtValue::Range(..) => "range",
            CtValue::Map(_) => "map",
            CtValue::Struct { .. } => "struct",
            CtValue::Variant { .. } => "enum",
            CtValue::Failed(_) => "error",
            CtValue::Code(_) | CtValue::TypeRef(_) | CtValue::Function(_) => "function",
        }
    }

    /// `len(value)`, for the types of the language.
    pub(super) fn len(&self) -> Option<i64> {
        match self {
            CtValue::Array(items) => Some(items.len() as i64),
            CtValue::Range(start, end) => Some(end.saturating_sub(*start).max(0)),
            CtValue::Str(text) => Some(text.len() as i64),
            CtValue::Map(entries) if entries.get("len").is_none() => Some(entries.len() as i64),
            _ => None,
        }
    }

    pub fn number(&self) -> Option<f64> {
        match self {
            CtValue::Int(n) => Some(*n as f64),
            CtValue::Float(f) => Some(*f),
            _ => None,
        }
    }

    /// Its struct or sum type.
    pub(super) fn type_name(&self) -> Option<SymId> {
        match self {
            CtValue::Struct { name, .. } | CtValue::Variant { sum: name, .. } => Some(*name),
            _ => None,
        }
    }

    /// The values in a list, a map or a value with fields, in the order in which they are shown.
    pub(super) fn parts(&self, interner: &Interner) -> Option<Vec<(Option<String>, &CtValue)>> {
        let mut parts: Vec<_> = match self {
            CtValue::Array(items) => return Some(items.iter().map(|item| (None, item)).collect()),
            CtValue::Map(entries) => (entries.iter())
                .map(|(name, value)| (Some(name.clone()), value))
                .collect(),
            CtValue::Struct { fields, .. } | CtValue::Variant { fields, .. } => (fields.iter())
                .map(|(name, value)| (Some(interner.resolve(*name).to_owned()), value))
                .collect(),
            _ => return None,
        };
        parts.sort_by(|(a, _), (b, _)| a.cmp(b));
        Some(parts)
    }

    /// What stands around the parts in the text of this value.
    pub(super) fn brackets(&self, interner: &Interner) -> (String, &'static str) {
        let plain = |name: SymId| super_core::names::plain(interner.resolve(name));
        match self {
            CtValue::Array(_) => ("[".into(), "]"),
            CtValue::Map(_) => ("{".into(), "}"),
            CtValue::Struct { name, .. } => (format!("{}{{", plain(*name)), "}"),
            CtValue::Variant { sum, variant, .. } => {
                (format!("{}.{}{{", plain(*sum), plain(*variant)), "}")
            }
            _ => (String::new(), ""),
        }
    }

    /// Are both lists, both maps, of the same type, or the same variant?
    pub(super) fn is_like(&self, other: &CtValue) -> bool {
        match (self, other) {
            (CtValue::Array(_), CtValue::Array(_)) | (CtValue::Map(_), CtValue::Map(_)) => true,
            (CtValue::Struct { name: a, .. }, CtValue::Struct { name: b, .. }) => a == b,
            (
                CtValue::Variant {
                    sum: a, variant: v, ..
                },
                CtValue::Variant {
                    sum: b, variant: w, ..
                },
            ) => a == b && v == w,
            _ => false,
        }
    }

    /// `==`, for types without an `eq` of their own.
    pub(super) fn same(&self, other: &CtValue) -> bool {
        let same_fields = |a: &[(SymId, CtValue)], b: &[(SymId, CtValue)]| {
            a.len() == b.len()
                && a.iter()
                    .all(|(name, x)| b.iter().any(|(other, y)| name == other && x.same(y)))
        };
        match (self, other) {
            (CtValue::Null, CtValue::Null) => true,
            (CtValue::Bool(a), CtValue::Bool(b)) => a == b,
            (CtValue::Int(a), CtValue::Int(b)) => a == b,
            (CtValue::Duration(a), CtValue::Duration(b)) => a == b,
            (CtValue::Int(_) | CtValue::Float(_), CtValue::Int(_) | CtValue::Float(_)) => {
                self.number() == other.number()
            }
            (CtValue::Str(a), CtValue::Str(b)) | (CtValue::Failed(a), CtValue::Failed(b)) => a == b,
            (CtValue::Array(a), CtValue::Array(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.same(b))
            }
            (CtValue::Map(a), CtValue::Map(b)) => {
                a.len() == b.len()
                    && a.iter()
                        .all(|(key, x)| b.get(key).is_some_and(|y| x.same(y)))
            }
            (CtValue::Struct { name: a, fields: x }, CtValue::Struct { name: b, fields: y }) => {
                a == b && same_fields(x, y)
            }
            (
                CtValue::Variant {
                    sum: a,
                    variant: v,
                    fields: x,
                },
                CtValue::Variant {
                    sum: b,
                    variant: w,
                    fields: y,
                },
            ) => a == b && v == w && same_fields(x, y),
            (CtValue::TypeRef(a), CtValue::TypeRef(b)) => a == b,
            _ => false,
        }
    }

    /// `None` when there is no order between the two; `Some(None)` for NaN.
    pub(super) fn order(&self, other: &CtValue) -> Option<Option<Ordering>> {
        match (self, other) {
            (CtValue::Int(a), CtValue::Int(b)) | (CtValue::Duration(a), CtValue::Duration(b)) => {
                Some(Some(a.cmp(b)))
            }
            (CtValue::Str(a), CtValue::Str(b)) => Some(Some(a.cmp(b))),
            (CtValue::Bool(a), CtValue::Bool(b)) => Some(Some(a.cmp(b))),
            (CtValue::Array(a), CtValue::Array(b)) => {
                for (a, b) in a.iter().zip(b) {
                    match a.order(b)? {
                        Some(Ordering::Equal) => {}
                        decided => return Some(decided),
                    }
                }
                Some(Some(a.len().cmp(&b.len())))
            }
            _ => Some(self.number()?.partial_cmp(&other.number()?)),
        }
    }

    /// Its elements, to be changed. `None` if it is no list, or one that is too long to write out.
    pub(super) fn list_mut(&mut self) -> Option<&mut Vec<CtValue>> {
        if let CtValue::Range(start, end) = *self {
            *self = CtValue::Array(range(start, end)?);
        }
        match self {
            CtValue::Array(items) => Some(items),
            _ => None,
        }
    }

    /// The field `name` (spelled `label`) to write to. Maps get the entry when it is missing.
    pub(super) fn field_mut(&mut self, name: SymId, label: &str) -> Option<&mut CtValue> {
        match self {
            CtValue::Struct { fields, .. } => fields
                .iter_mut()
                .find(|(has, _)| *has == name)
                .map(|(_, value)| value),
            CtValue::Map(entries) => Some(entries.entry(label)),
            _ => None,
        }
    }

    pub(super) fn at_mut(&mut self, index: &CtValue) -> Option<&mut CtValue> {
        if let CtValue::Int(at) = index
            && matches!(self, CtValue::Array(_) | CtValue::Range(..))
        {
            return self.list_mut()?.get_mut(usize::try_from(*at).ok()?);
        }
        match (self, index) {
            (CtValue::Map(entries), CtValue::Str(key)) => Some(entries.entry(key)),
            _ => None,
        }
    }
}

/// The numbers from `start` up to `end`, unless there are too many to go through.
pub(super) fn range(start: i64, end: i64) -> Option<Vec<CtValue>> {
    let few = end.saturating_sub(start) <= super::eval::MOST_STEPS as i64;
    few.then(|| (start..end).map(CtValue::Int).collect())
}

fn write_fields(
    out: &mut String,
    interner: &Interner,
    mut fields: Vec<(&str, &CtValue)>,
    depth: usize,
) {
    fields.sort_by_key(|(name, _)| *name);
    out.push('{');
    for (at, (name, value)) in fields.into_iter().enumerate() {
        if at > 0 {
            out.push_str(", ");
        }
        out.push_str(name);
        out.push_str(": ");
        value.write(out, interner, true, depth + 1);
    }
    out.push('}');
}
