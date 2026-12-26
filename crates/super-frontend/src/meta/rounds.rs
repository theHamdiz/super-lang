//! Functions that run while compiling and hold compile-time code themselves.
//!
//! `x = #if wide { 1.5 } else { 1 }`: what `x` is shows once the `#if` is gone, and the same is
//! true of `${ … }`, `#for` and `value.(#name)`. So a module where such a function runs is
//! expanded again. In the next round functions run as the last one left them, with the types that
//! the checker finds in them then, until nothing changes any more.

use super::types::Notes;
use super::*;
use crate::generics::Finds;
use crate::sema::SemanticAnalyzer;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

/// Each round settles what rests on the one before.
const MOST_ROUNDS: usize = 8;

/// Functions without compile-time code, by position and the names of their parameters: a mirrored
/// function stands where the one does that it mirrors.
pub(super) type Ready = HashMap<(u64, Vec<SymId>), Arc<Function>>;

pub(super) fn ready_key(f: &Function) -> (u64, Vec<SymId>) {
    (
        span_key(f.span),
        f.params.iter().map(|param| param.name).collect(),
    )
}

/// Replace everything that belongs to compile time by what it comes to. Also gives what generic
/// functions were told by code that is replaced.
pub(crate) fn expand(
    module: &mut Module,
    interner: &mut Interner,
    diagnostics: &mut Diagnostics,
    prepare: impl Fn(&mut SemanticAnalyzer),
) -> (MetaCache, Option<Finds>) {
    let mut notes = Notes::of(module, interner, &prepare);
    let told = notes.as_mut().map(Notes::told);
    let start = notes
        .as_ref()
        .is_some_and(Notes::may_change)
        .then(|| (module.clone(), diagnostics.clone()));
    let mut ready = Ready::new();
    let mut last = None;
    for round in 1.. {
        let mut meta = MetaEngine::new(interner, diagnostics);
        meta.notes = notes;
        meta.ready = ready;
        meta.expand_module(module);
        let (cache, unsure) = (meta.cache, meta.unsure);
        notes = meta.notes;
        let (Some((parsed, reported)), Some(span)) = (&start, unsure) else {
            return (cache, told);
        };
        let now = fingerprint(module, interner);
        if last == Some(now) {
            return (cache, told);
        }
        if round == MOST_ROUNDS {
            diagnostics.error_code(
                DiagnosticKind::Type,
                span,
                super_core::err::E0501,
                "the types in this function depend on what it gives while compiling",
            );
            return (cache, told);
        }
        last = Some(now);
        if let Some(notes) = &mut notes {
            notes.look_again(module, interner, &prepare);
        }
        ready = Ready::new();
        for item in std::mem::take(&mut module.items) {
            let functions = match item {
                Item::Function(f) => vec![f],
                Item::Struct(StructDef { methods, .. }) | Item::Sum(SumDef { methods, .. }) => {
                    methods
                }
                _ => continue,
            };
            ready.extend(functions.into_iter().map(|f| (ready_key(&f), Arc::new(f))));
        }
        module.clone_from(parsed);
        diagnostics.clone_from(reported);
    }
    unreachable!("the last round returns")
}

/// Two modules with the same code have the same one, wherever that stands.
fn fingerprint(module: &mut Module, interner: &Interner) -> u64 {
    struct Print<'i>(DefaultHasher, &'i Interner);
    impl Print<'_> {
        fn name(&mut self, name: SymId) {
            super_core::names::plain(self.1.resolve(name)).hash(&mut self.0);
        }
    }
    impl Rewrite for Print<'_> {
        fn stmt(&mut self, stmt: &mut Stmt) {
            std::mem::discriminant(stmt).hash(&mut self.0);
            walk_stmt(self, stmt);
        }
        fn expr(&mut self, expr: &mut Expr) {
            std::mem::discriminant(expr).hash(&mut self.0);
            match expr {
                Expr::Int(n, _) => n.hash(&mut self.0),
                Expr::Float(f, _) => f.to_bits().hash(&mut self.0),
                Expr::Bool(b, _) => b.hash(&mut self.0),
                Expr::String(name, _) | Expr::Ident(name, _) => self.name(*name),
                Expr::Field { field, .. } => self.name(*field),
                Expr::NamedVariant { sum, variant, .. } => {
                    self.name(*sum);
                    self.name(*variant);
                }
                Expr::Record(fields, _) | Expr::StructLit { fields, .. } => {
                    for name in fields.iter().filter_map(|field| field.name) {
                        self.name(name);
                    }
                }
                _ => {}
            }
            walk_expr(self, expr);
        }
    }
    let mut print = Print(DefaultHasher::new(), interner);
    for item in &mut module.items {
        crate::walk::walk_item(&mut print, item);
    }
    print.0.finish()
}
