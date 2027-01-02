//! Types and constants that belong to a type, and traits for types declared elsewhere.
//!
//! `Item: type` in a trait is a parameter of the trait that the conforming type settles: this pass
//! turns it into one, and `Item: type = i64` in the type into the argument. `User: Loud = extend
//! { … }` moves into the declaration of `User`. [`crate::generics`] does the rest: it knows what
//! `C.Item` and `C.LIMIT` mean once `C` stands for a type.

use std::collections::{HashMap, HashSet};

use super_core::names::SCOPE_MARK;
use super_core::{DiagnosticKind, Diagnostics, Interner, Span, SymId, err};

use crate::ast::*;
use crate::walk::{Rewrite, walk_expr, walk_function, walk_member, walk_pattern, walk_type};

struct Prepare<'a> {
    interner: &'a mut Interner,
    diagnostics: &'a mut Diagnostics,
    /// How many names [`Prepare::fresh`] has made.
    made: usize,
    /// What an extension calls a type that its trait settles, by the names of the extended type
    /// and of that type.
    inside: HashMap<(SymId, SymId), SymId>,
}

/// What the header and the members of a struct or sum type are.
struct Parts<'a> {
    name: SymId,
    generics: &'a [TypeParam],
    traits: &'a mut Vec<SymId>,
    trait_args: &'a mut Vec<TraitArgs>,
    members: &'a mut Vec<Member>,
    methods: &'a mut Vec<Function>,
    span: Span,
}

impl<'a> Parts<'a> {
    fn of(item: &'a mut Item) -> Option<Self> {
        Some(match item {
            Item::Struct(s) if s.refinement.is_none() => Parts {
                name: s.name,
                generics: &s.generics,
                traits: &mut s.traits,
                trait_args: &mut s.trait_args,
                members: &mut s.members,
                methods: &mut s.methods,
                span: s.span,
            },
            Item::Sum(s) => Parts {
                name: s.name,
                generics: &s.generics,
                traits: &mut s.traits,
                trait_args: &mut s.trait_args,
                members: &mut s.members,
                methods: &mut s.methods,
                span: s.span,
            },
            _ => return None,
        })
    }
}

/// Runs once names are resolved. `local_start` is where the items of the entry file start.
pub(crate) fn prepare(
    module: &mut Module,
    local_start: &mut usize,
    interner: &mut Interner,
    diagnostics: &mut Diagnostics,
) {
    let mut pass = Prepare {
        interner,
        diagnostics,
        made: 0,
        inside: HashMap::new(),
    };
    pass.extend(&mut module.items, local_start);
    pass.names(&module.items);
    pass.settle(&mut module.items);
}

impl Prepare<'_> {
    fn text(&self, name: SymId) -> String {
        super_core::names::plain(self.interner.resolve(name)).into_owned()
    }

    fn report(&mut self, span: Span, message: String, help: impl Into<String>) {
        self.diagnostics
            .error_code_help(DiagnosticKind::Type, span, err::E0203, message, help);
    }

    /// A name that reads like `name` and that no code can mean.
    fn fresh(&mut self, name: SymId) -> SymId {
        self.made += 1;
        // No module has such a number.
        let text = format!("{}{SCOPE_MARK}{}", self.text(name), 2_000_000 + self.made);
        self.interner.intern(&text)
    }

    /// Move every extension into the type it is about.
    fn extend(&mut self, items: &mut Vec<Item>, local_start: &mut usize) {
        if !items.iter().any(|item| matches!(item, Item::Extend(_))) {
            return;
        }
        let mut kept = Vec::with_capacity(items.len());
        let mut extensions = Vec::new();
        let start = *local_start;
        for (at, item) in std::mem::take(items).into_iter().enumerate() {
            match item {
                Item::Extend(s) => {
                    *local_start -= (at < start) as usize;
                    extensions.push(s);
                }
                item => kept.push(item),
            }
        }
        *items = kept;
        // Types with a condition, and traits.
        let others = items.iter().filter_map(|item| match item {
            Item::Struct(s) => Some(s.name),
            Item::Trait(t) => Some(t.name),
            _ => None,
        });
        let known: HashSet<_> = others.collect();
        let mut places = HashMap::new();
        for (at, item) in items.iter_mut().enumerate() {
            if let Some(parts) = Parts::of(item) {
                places.entry(parts.name).or_insert(at);
            }
        }
        let types_of: HashMap<SymId, Vec<SymId>> = (items.iter())
            .filter_map(|item| match item {
                Item::Trait(t) => Some((t.name, own_types(&t.members).collect())),
                _ => None,
            })
            .collect();
        for mut extension in extensions {
            let place = places.get(&extension.name).copied();
            if let Some(at) = place {
                self.keep_apart(&mut items[at], &mut extension);
            }
            let Some(parts) = place.and_then(|at| Parts::of(&mut items[at])) else {
                let label = self.text(extension.name);
                if known.contains(&extension.name) || crate::parser::is_builtin_type(&label) {
                    self.report(
                        extension.span,
                        format!("`{label}` cannot be extended"),
                        "only a type declared with `Name = { … }` can be; for others, write a function that takes the value first",
                    );
                } else {
                    self.report(
                        extension.span,
                        format!("there is no type `{label}` to extend"),
                        "check the spelling, or import the file that declares it",
                    );
                }
                continue;
            };
            self.join(parts, extension, &types_of);
        }
    }

    /// The `T` of the declaration may be the name of something else where the extension stands.
    fn keep_apart(&mut self, item: &mut Item, extension: &mut StructDef) {
        let generics = match item {
            Item::Struct(s) => &s.generics,
            Item::Sum(s) => &s.generics,
            _ => return,
        };
        if generics.is_empty() {
            return;
        }
        let mut named = Named::default();
        for method in &mut extension.methods {
            walk_function(&mut named, method);
            walk_contracts(&mut named, method);
        }
        for member in &mut extension.members {
            walk_member(&mut named, member);
        }
        for arg in extension.trait_args.iter_mut().flat_map(|a| &mut a.args) {
            named.ty(arg);
        }
        for param in &extension.generics {
            named.0.remove(&param.name);
        }
        let taken = generics.iter().map(|p| p.name);
        let taken: Vec<_> = taken.filter(|name| named.0.contains(name)).collect();
        for name in taken {
            let to = self.fresh(name);
            rename_param(item, name, to);
        }
    }

    fn join(
        &mut self,
        into: Parts<'_>,
        mut extension: StructDef,
        types_of: &HashMap<SymId, Vec<SymId>>,
    ) {
        let label = self.text(into.name);
        if extension.generics.len() != into.generics.len() {
            let params: Vec<_> = into.generics.iter().map(|p| self.text(p.name)).collect();
            let header = match params.is_empty() {
                true => label.clone(),
                false => format!("{label}[{}]", params.join(", ")),
            };
            self.report(
                extension.span,
                format!("`{label}` has {} type parameters", params.len()),
                format!("write `{header}: Trait = extend {{ … }}`"),
            );
            return;
        }
        if let Some(param) = extension.generics.iter().find(|p| !p.bounds.is_empty()) {
            self.report(
                param.span,
                "an extension is there for every type its parameters may stand for".to_string(),
                format!("ask for the trait where `{label}` is declared"),
            );
        }
        // The parameters may have other names here.
        let names = extension.generics.iter().map(|p| p.name);
        let own = into
            .generics
            .iter()
            .map(|p| TypeExpr::Named(p.name, p.span));
        let mut put = Put(names.zip(own).collect());
        // Its types have their short names in its own braces only: `Item` may be something else
        // where the type is declared.
        for member in &mut extension.members {
            if matches!(member.kind, MemberKind::Type { .. }) {
                if extension.generics.iter().any(|p| p.name == member.name) {
                    let label = self.text(member.name);
                    self.report(
                        member.span,
                        format!("`{label}` is the name of a type parameter of this type too"),
                        "give one of them another name",
                    );
                    return;
                }
                // An extension before this one may have left it to the default of its trait.
                let known = self.inside.get(&(into.name, member.name)).copied();
                member.inside = known.unwrap_or_else(|| self.fresh(member.name));
                put.name(member.name, member.inside, member.span);
            }
        }
        for name in extension.traits.iter().filter_map(|t| types_of.get(t)) {
            for name in name {
                if own_types(&extension.members).any(|own| own == *name) {
                    continue;
                }
                // The declaration has it, or another extension.
                let is_it =
                    |m: &&Member| m.name == *name && matches!(m.kind, MemberKind::Type { .. });
                let known = into.members.iter().find(is_it).map(|m| m.inside);
                let known = known.or(self.inside.get(&(into.name, *name)).copied());
                let inside = known.unwrap_or_else(|| {
                    let inside = self.fresh(*name);
                    self.inside.insert((into.name, *name), inside);
                    inside
                });
                put.name(*name, inside, extension.span);
            }
        }
        for method in &mut extension.methods {
            // The `T` of `convert[T]` is neither the one of the type nor that of the extension.
            for at in 0..method.generics.len() {
                let name = method.generics[at].name;
                if into.generics.iter().any(|p| p.name == name) {
                    let to = self.fresh(name);
                    rename_in_method(method, name, to);
                    method.generics[at].name = to;
                }
            }
            put.method(method);
        }
        for member in &mut extension.members {
            walk_member(&mut put, member);
        }
        for arg in extension.trait_args.iter_mut().flat_map(|a| &mut a.args) {
            put.ty(arg);
        }
        for (at, name) in extension.traits.iter().enumerate() {
            let interner = &*self.interner;
            let args = |all: &[TraitArgs], at: usize| -> Vec<String> {
                let args = all.iter().filter(|args| args.at == at);
                let args = args.flat_map(|args| &args.args);
                args.map(|arg| arg.text(interner)).collect()
            };
            let new = args(&extension.trait_args, at);
            let mut known = into.traits.iter().enumerate();
            if known.any(|(at, own)| own == name && args(into.trait_args, at) == new) {
                let mut name = self.text(*name);
                if !new.is_empty() {
                    let args = new.join(", ");
                    name.push_str(&format!("[{}]", super_core::names::plain(&args)));
                }
                self.report(
                    extension.span,
                    format!("`{label}` declares `{name}` already"),
                    "a type has each trait once in a program",
                );
                return;
            }
        }
        for method in &extension.methods {
            if into.methods.iter().any(|m| m.name == method.name) {
                let name = self.text(method.name);
                self.report(
                    method.span,
                    format!("`{label}` has a method `{name}` already"),
                    "an extension adds methods, it does not replace any",
                );
                return;
            }
        }
        let before = into.traits.len();
        into.traits.append(&mut extension.traits);
        into.trait_args
            .extend(extension.trait_args.into_iter().map(|mut args| {
                args.at += before;
                args
            }));
        into.members.append(&mut extension.members);
        into.methods.append(&mut extension.methods);
    }

    /// `X.LIMIT`, `X.Case` and `self.field` are told apart by the name alone.
    fn names(&mut self, items: &[Item]) {
        let mut traits: HashMap<SymId, &TraitDef> = HashMap::new();
        for item in items {
            if let Item::Trait(t) = item {
                traits.insert(t.name, t);
            }
        }
        for item in items {
            // What the type has besides types and constants, and what that is.
            let mut taken: HashMap<SymId, &str> = HashMap::new();
            let (members, generics, wanted, span) = match item {
                Item::Struct(s) => {
                    taken.extend(s.fields.iter().map(|f| (f.name, "field")));
                    taken.extend(s.methods.iter().map(|m| (m.name, "method")));
                    (&s.members, &s.generics, &s.traits[..], s.span)
                }
                Item::Trait(t) => {
                    taken.extend(t.methods.iter().map(|m| (m.name, "method")));
                    (&t.members, &t.generics, &[][..], t.span)
                }
                Item::Sum(s) => {
                    let fields = s.variants.iter().flat_map(|v| &v.fields);
                    taken.extend(fields.map(|(name, _)| (*name, "field")));
                    taken.extend(s.methods.iter().map(|m| (m.name, "method")));
                    taken.extend(s.variants.iter().map(|v| (v.name, "case")));
                    (&s.members, &s.generics, &s.traits[..], s.span)
                }
                _ => continue,
            };
            taken.extend(generics.iter().map(|p| (p.name, "type parameter")));
            let mut own = HashSet::new();
            for member in members {
                let label = self.text(member.name);
                if let Some(what) = taken.get(&member.name) {
                    self.report(
                        member.span,
                        format!("`{label}` is the name of a {what} of this type too"),
                        "give one of them another name",
                    );
                } else if !own.insert(member.name) {
                    self.report(
                        member.span,
                        format!("`{label}` is declared twice in this type"),
                        "give one of them another name",
                    );
                }
            }
            for of in wanted.iter().filter_map(|name| traits.get(name)) {
                let supplied = of.methods.iter().filter(|m| m.body.is_some());
                let supplied = supplied.map(|m| m.name).filter(|name| own.contains(name));
                let asked = of.members.iter().map(|m| m.name);
                let asked = asked.filter(|name| taken.contains_key(name) && !own.contains(name));
                let both: Vec<_> = supplied.chain(asked).collect();
                for name in both {
                    let what = taken.get(&name).copied().unwrap_or("constant");
                    let (label, of) = (self.text(name), self.text(of.name));
                    self.report(
                        span,
                        format!(
                            "`{label}` is a {what} of this type, and `{of}` has another `{label}`"
                        ),
                        "give one of them another name",
                    );
                }
            }
        }
    }

    /// Types of a trait become its last parameters, and those of a type the arguments.
    fn settle(&mut self, items: &mut [Item]) {
        /// What the trait asks for: its own parameters, and the types after them.
        struct Asks {
            params: Vec<SymId>,
            types: Vec<(SymId, Option<TypeExpr>)>,
        }
        let mut traits = HashMap::new();
        for item in items.iter_mut() {
            let Item::Trait(t) = item else { continue };
            let params = t.generics.iter().map(|p| p.name).collect();
            let mut types = Vec::new();
            for member in std::mem::take(&mut t.members) {
                let MemberKind::Type {
                    bounds,
                    args,
                    value,
                } = member.kind
                else {
                    t.members.push(member);
                    continue;
                };
                t.settled += 1;
                types.push((member.name, value));
                t.generics.push(TypeParam {
                    name: member.name,
                    bounds,
                    args,
                    span: member.span,
                });
            }
            if !types.is_empty() {
                traits.insert(t.name, Asks { params, types });
            }
        }
        if traits.is_empty() {
            return;
        }
        for item in items {
            let Some(parts) = Parts::of(item) else {
                continue;
            };
            for (at, name) in parts.traits.iter().enumerate() {
                let Some(asks) = traits.get(name) else {
                    continue;
                };
                let known = parts.trait_args.iter().position(|args| args.at == at);
                let place = known.unwrap_or_else(|| {
                    parts.trait_args.push(TraitArgs {
                        at,
                        args: Vec::new(),
                        span: parts.span,
                    });
                    parts.trait_args.len() - 1
                });
                let span = parts.trait_args[place].span;
                let given = &mut parts.trait_args[place].args;
                if given.len() != asks.params.len() {
                    let of = super_core::names::plain(self.interner.resolve(*name));
                    let own = self.interner.resolve(asks.types[0].0);
                    let count = asks.params.len();
                    self.diagnostics.error_code_help(
                        DiagnosticKind::Type,
                        span,
                        err::E0203,
                        format!("`{of}` takes {count} types here, not {}", given.len()),
                        format!("the type says in its body what `{own}` is: `{own}: type = i64`"),
                    );
                    given.truncate(count);
                }
                let params = asks.params.iter().copied().zip(given.iter().cloned());
                let mut put = Put(params.collect());
                for (name, default) in &asks.types {
                    let own = parts.members.iter().find_map(|m| match &m.kind {
                        MemberKind::Type { value, .. } if m.name == *name => Some(value.clone()),
                        _ => None,
                    });
                    let value = match (own, default) {
                        (Some(value), _) => value,
                        (None, Some(default)) => {
                            let mut value = default.clone();
                            put.ty(&mut value);
                            parts.members.push(Member {
                                name: *name,
                                inside: (self.inside.get(&(parts.name, *name)))
                                    .copied()
                                    .unwrap_or(*name),
                                kind: MemberKind::Type {
                                    bounds: Vec::new(),
                                    args: Vec::new(),
                                    value: Some(value.clone()),
                                },
                                span: parts.span,
                                docs: self.interner.intern(""),
                            });
                            Some(value)
                        }
                        (None, None) => {
                            let label = super_core::names::plain(self.interner.resolve(parts.name));
                            let of = parts.traits[at];
                            let of = super_core::names::plain(self.interner.resolve(of));
                            let own = self.interner.resolve(*name);
                            self.diagnostics.error_code_help(
                                DiagnosticKind::Type,
                                parts.span,
                                err::E0203,
                                format!(
                                    "`{label}` does not satisfy `{of}`: missing the type `{own}`"
                                ),
                                format!("add a line such as `{own}: type = i64`"),
                            );
                            None
                        }
                    };
                    let any = || TypeExpr::Named(self.interner.intern("_"), parts.span);
                    let value = value.unwrap_or_else(any);
                    put.0.insert(*name, value.clone());
                    given.push(value);
                }
            }
        }
    }
}

fn own_types(members: &[Member]) -> impl Iterator<Item = SymId> {
    let types = members
        .iter()
        .filter(|m| matches!(m.kind, MemberKind::Type { .. }));
    types.map(|m| m.name)
}

/// The conditions of a function, which [`walk_function`] leaves out.
fn walk_contracts(r: &mut impl Rewrite, f: &mut Function) {
    for attr in &mut f.attrs {
        if let MetaAttrKind::Requires(e) | MetaAttrKind::Ensures(e) | MetaAttrKind::Memory(e) =
            &mut attr.kind
        {
            r.expr(e);
        }
    }
}

/// Call the parameter `from` of the type `item` `to`.
fn rename_param(item: &mut Item, from: SymId, to: SymId) {
    let mut put = Put(HashMap::new());
    let (generics, members, methods, trait_args) = match item {
        Item::Struct(s) => {
            put.name(from, to, s.span);
            for field in &mut s.fields {
                put.ty(&mut field.ty);
                if let Some(default) = &mut field.default {
                    put.expr(default);
                }
            }
            (
                &mut s.generics,
                &mut s.members,
                &mut s.methods,
                &mut s.trait_args,
            )
        }
        Item::Sum(s) => {
            put.name(from, to, s.span);
            for (_, ty) in s.variants.iter_mut().flat_map(|v| &mut v.fields) {
                put.ty(ty);
            }
            (
                &mut s.generics,
                &mut s.members,
                &mut s.methods,
                &mut s.trait_args,
            )
        }
        _ => return,
    };
    for param in generics {
        if param.name == from {
            param.name = to;
        }
        for arg in param.args.iter_mut().flat_map(|a| &mut a.args) {
            put.ty(arg);
        }
    }
    for member in members {
        walk_member(&mut put, member);
    }
    for method in methods {
        put.method(method);
    }
    for arg in trait_args.iter_mut().flat_map(|a| &mut a.args) {
        put.ty(arg);
    }
}

/// Call the type parameter `from` of `method` itself `to`, except where it is declared.
fn rename_in_method(method: &mut Function, from: SymId, to: SymId) {
    let mut put = Put(HashMap::new());
    put.name(from, to, method.span);
    walk_function(&mut put, method);
    walk_contracts(&mut put, method);
    for arg in (method.generics.iter_mut())
        .flat_map(|p| &mut p.args)
        .flat_map(|a| &mut a.args)
    {
        put.ty(arg);
    }
}

/// Every name that may be the one of a type.
#[derive(Default)]
pub(crate) struct Named(pub HashSet<SymId>);

impl Rewrite for Named {
    fn ty(&mut self, ty: &mut TypeExpr) {
        match ty {
            TypeExpr::Named(name, _) | TypeExpr::Apply { name, .. } => _ = self.0.insert(*name),
            TypeExpr::Path(path, _) => _ = self.0.insert(path[0]),
            _ => {}
        }
        walk_type(self, ty);
    }

    fn expr(&mut self, expr: &mut Expr) {
        match expr {
            Expr::Ident(name, _) | Expr::NamedVariant { sum: name, .. } => {
                self.0.insert(*name);
            }
            Expr::StructLit { module, name, .. } => self.0.extend(module.iter().chain(&*name)),
            _ => {}
        }
        walk_expr(self, expr);
    }

    fn pattern(&mut self, pattern: &mut WhenPattern) {
        if let WhenPattern::VariantBind { sum, .. } = pattern {
            self.0.insert(*sum);
        }
        walk_pattern(self, pattern);
    }
}

/// Types in the place of names.
struct Put(HashMap<SymId, TypeExpr>);

impl Put {
    fn name(&mut self, from: SymId, to: SymId, span: Span) {
        self.0.insert(from, TypeExpr::Named(to, span));
    }

    /// The `T` of `convert[T]` is not the one of the type around it.
    fn method(&mut self, method: &mut Function) {
        let hidden = method.generics.iter();
        let hidden: Vec<_> = hidden
            .filter_map(|p| self.0.remove_entry(&p.name))
            .collect();
        walk_function(self, method);
        walk_contracts(self, method);
        self.0.extend(hidden);
    }

    fn rename(&self, name: &mut SymId) {
        if let Some(TypeExpr::Named(to, _)) = self.0.get(name) {
            *name = *to;
        }
    }
}

impl Rewrite for Put {
    fn ty(&mut self, ty: &mut TypeExpr) {
        match ty {
            TypeExpr::Named(name, _) if self.0.contains_key(name) => *ty = self.0[name].clone(),
            TypeExpr::Path(path, _) => self.rename(&mut path[0]),
            ty => walk_type(self, ty),
        }
    }

    fn expr(&mut self, expr: &mut Expr) {
        match expr {
            Expr::Ident(name, _) | Expr::NamedVariant { sum: name, .. } => self.rename(name),
            // `T.Item{…}`: only the first name can be a parameter.
            Expr::StructLit {
                module: Some(name), ..
            }
            | Expr::StructLit {
                name: Some(name), ..
            } => self.rename(name),
            _ => {}
        }
        walk_expr(self, expr);
    }

    fn pattern(&mut self, pattern: &mut WhenPattern) {
        if let WhenPattern::VariantBind { sum, .. } = pattern {
            self.rename(sum);
        }
        walk_pattern(self, pattern);
    }
}
