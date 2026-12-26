//! Defaults of fields that never come to an end: `Node = { next: Node? = Node{} }`.
//!
//! A literal takes the defaults of the fields it leaves out, so a default that makes a value of its
//! own type and leaves the same field out would go on forever.

use crate::ast::{Expr, FieldDef, Item, Module, RecordField, StructDef, TypeExpr};
use crate::generics::nothing;
use crate::walk::{Rewrite, walk_expr, walk_type};
use std::collections::{HashMap, HashSet};
use super_core::{DiagnosticKind, Diagnostics, Interner, SymId, err};

/// A struct and one of its fields that has a default.
type Place = (SymId, SymId);

/// Report every default that needs itself, and take it out.
pub(crate) fn report_endless(
    module: &mut Module,
    interner: &Interner,
    diagnostics: &mut Diagnostics,
) {
    let mut structs: HashMap<SymId, &StructDef> = HashMap::new();
    for item in &module.items {
        if let Item::Struct(s) = item {
            structs.entry(s.name).or_insert(s);
        }
    }
    let mut needs: HashMap<Place, Vec<Place>> = HashMap::new();
    for s in structs.values() {
        for field in &s.fields {
            if let Some(default) = &field.default {
                needs.insert((s.name, field.name), needed(field, default, &structs));
            }
        }
    }
    let mut endless = HashSet::new();
    for place in needs.keys() {
        let mut seen = HashSet::new();
        let mut todo: Vec<Place> = needs[place].clone();
        while let Some(next) = todo.pop() {
            if next == *place {
                endless.insert(*place);
                break;
            }
            if seen.insert(next) {
                todo.extend(needs.get(&next).into_iter().flatten());
            }
        }
    }
    if endless.is_empty() {
        return;
    }
    let plain = |name| super_core::names::plain(interner.resolve(name)).into_owned();
    for item in &mut module.items {
        let Item::Struct(s) = item else { continue };
        for field in &mut s.fields {
            let Some(default) = &mut field.default else {
                continue;
            };
            if !endless.contains(&(s.name, field.name)) {
                continue;
            }
            let (own, name) = (plain(s.name), plain(field.name));
            diagnostics.error_code_help(
                DiagnosticKind::Type,
                default.span(),
                err::E0201,
                format!(
                    "the default of `{name}` makes a `{own}` that needs the same default again"
                ),
                format!("give `{name}` a value there, such as `none`, or leave the default out"),
            );
            *default = nothing(default.span());
        }
    }
}

/// The defaults that the default of `field` takes from others.
fn needed(field: &FieldDef, default: &Expr, structs: &HashMap<SymId, &StructDef>) -> Vec<Place> {
    struct Literals<'a> {
        structs: &'a HashMap<SymId, &'a StructDef>,
        /// What a literal without a name can be.
        inferred: Option<SymId>,
        found: Vec<Place>,
    }
    impl Literals<'_> {
        fn literal(&mut self, name: SymId, given: &[RecordField]) {
            let Some(s) = self.structs.get(&name) else {
                return;
            };
            let gives = |field: SymId| {
                given.iter().any(|g| match (&g.name, &g.value) {
                    (Some(name), _) => *name == field,
                    (None, Expr::Ident(name, _)) => *name == field,
                    _ => false,
                })
            };
            let left_out = s.fields.iter().filter(|f| f.default.is_some());
            let left_out = left_out.filter(|f| !gives(f.name));
            self.found.extend(left_out.map(|f| (name, f.name)));
        }
    }
    impl Rewrite for Literals<'_> {
        fn expr(&mut self, expr: &mut Expr) {
            match expr {
                Expr::StructLit {
                    name: Some(name),
                    fields,
                    ..
                } => self.literal(*name, fields),
                Expr::InferredStruct { fields, .. } => {
                    if let Some(name) = self.inferred {
                        self.literal(name, fields);
                    }
                }
                _ => {}
            }
            walk_expr(self, expr);
        }
    }
    struct Named<'a>(&'a HashMap<SymId, &'a StructDef>, HashSet<SymId>);
    impl Rewrite for Named<'_> {
        fn ty(&mut self, ty: &mut TypeExpr) {
            if let TypeExpr::Named(name, _) = ty
                && self.0.contains_key(name)
            {
                self.1.insert(*name);
            }
            walk_type(self, ty);
        }
    }
    let mut named = Named(structs, HashSet::new());
    named.ty(&mut field.ty.clone());
    let mut literals = Literals {
        structs,
        inferred: (named.1.len() == 1)
            .then(|| named.1.iter().next().copied())
            .flatten(),
        found: Vec::new(),
    };
    literals.expr(&mut default.clone());
    literals.found
}
