//! Names that are defined twice in one place, where the second would silently win over the first,
//! and module values that are read before they exist.

use super::*;
use crate::walk::{Rewrite, walk_expr};

impl SemanticAnalyzer<'_> {
    /// Report every name of `names` that came before. `what` is what the names stand for.
    pub(super) fn report_twice(
        &mut self,
        what: &str,
        names: impl IntoIterator<Item = (SymId, Span)>,
    ) {
        let mut seen = HashSet::new();
        for (name, span) in names {
            let label = self.interner.resolve(name);
            if label == "_" || seen.insert(name) {
                continue;
            }
            let message = format!("{what} `{label}` twice");
            self.report_type(span, err::E0206, message, "remove one, or rename it");
        }
    }

    /// Definitions of this file that have the same name.
    pub(super) fn check_definitions(&mut self, module: &Module) {
        let own = |sema: &Self| {
            let local = |(at, item): &(usize, &Item)| sema.is_local(*at, item);
            let items: Vec<Item> = module
                .items
                .iter()
                .enumerate()
                .filter(local)
                .map(|(_, item)| item.clone())
                .collect();
            items
        };
        let items = own(self);
        let types = items.iter().filter_map(|item| match item {
            Item::Struct(s) => Some((s.name, s.span)),
            Item::Sum(s) => Some((s.name, s.span)),
            Item::Trait(t) => Some((t.name, t.span)),
            _ => None,
        });
        self.report_twice("this file defines the type", types.collect::<Vec<_>>());
        let values = items.iter().filter_map(|item| match item {
            Item::Binding(b) => Some((b.name, b.span)),
            Item::State(s) => Some((s.name, s.span)),
            _ => None,
        });
        self.report_twice("this file defines", values.collect::<Vec<_>>());
        for item in &items {
            let methods = match item {
                Item::Struct(s) => {
                    let fields = s.fields.iter().map(|f| (f.name, f.span));
                    self.report_twice("this type has the field", fields);
                    &s.methods[..]
                }
                Item::Sum(s) => {
                    let variants = s.variants.iter().map(|v| (v.name, v.span));
                    self.report_twice("this type has the variant", variants);
                    for v in &s.variants {
                        let fields = v.fields.iter().map(|(name, _)| (*name, v.span));
                        self.report_twice("this variant has the field", fields);
                    }
                    &s.methods[..]
                }
                Item::Function(f) => std::slice::from_ref(f),
                _ => &[],
            };
            for f in methods {
                self.check_parameters(&f.params);
            }
        }
    }

    /// Of a function or closure; `_` may stand for several.
    pub(super) fn check_parameters(&mut self, params: &[Param]) {
        let names = params.iter().map(|p| (p.name, p.span));
        self.report_twice("this function takes", names);
    }

    /// Module values get their value from top to bottom. One whose value calls a function that
    /// reads a later one would see nothing there.
    pub(super) fn check_init_order(&mut self, module: &Module) {
        let mut order = HashMap::new();
        let mut functions: HashMap<SymId, Vec<&Function>> = HashMap::new();
        for (at, item) in module.items.iter().enumerate() {
            if !self.is_local(at, item) {
                continue;
            }
            match item {
                Item::Binding(b) if !b.comptime => _ = order.insert(b.span, (at, b.name)),
                Item::State(s) => _ = order.insert(s.span, (at, s.name)),
                Item::Function(f) => functions.entry(f.name).or_default().push(f),
                Item::Struct(StructDef { methods, .. }) | Item::Sum(SumDef { methods, .. }) => {
                    for m in methods {
                        functions.entry(m.name).or_default().push(m);
                    }
                }
                _ => {}
            }
        }
        if order.len() < 2 {
            return;
        }
        let reads: HashMap<u64, Span> = self
            .typed
            .symbol_references
            .iter()
            .filter(|r| order.contains_key(&r.def_span))
            .map(|r| (span_key(r.span), r.def_span))
            .collect();
        let mut late = Vec::new();
        for (at, item) in module.items.iter().enumerate() {
            let (name, value) = match item {
                Item::Binding(b) if !b.comptime => (b.name, &b.value),
                Item::State(s) => (s.name, &s.value),
                _ => continue,
            };
            if !self.is_local(at, item) {
                continue;
            }
            let mut reach = Reach {
                sema: self,
                functions: &functions,
                reads: &reads,
                calls: Vec::new(),
                read: Vec::new(),
            };
            reach.expr(&mut value.clone());
            // What the value itself reads is checked where it stands.
            reach.read.clear();
            let mut seen = HashSet::new();
            while let Some(f) = reach.calls.pop() {
                if seen.insert(f.span) {
                    crate::walk::walk_body(&mut reach, &mut f.body.clone());
                }
            }
            let later = reach.read.iter().filter_map(|def| order.get(def));
            if let Some((_, needs)) = later.filter(|(other, _)| *other > at).min_by_key(|r| r.0) {
                late.push((value.span(), name, *needs));
            }
        }
        for (span, name, needs) in late {
            let (name, needs) = (self.interner.resolve(name), self.interner.resolve(needs));
            let message =
                format!("`{name}` calls a function that reads `{needs}`, which has no value yet");
            let help = format!("move `{needs}` before `{name}`");
            self.report_type(span, err::E0101, message, help);
        }
    }
}

/// The calls and the module values in a piece of code.
struct Reach<'s, 'i, 'm> {
    sema: &'s SemanticAnalyzer<'i>,
    functions: &'s HashMap<SymId, Vec<&'m Function>>,
    reads: &'s HashMap<u64, Span>,
    calls: Vec<&'m Function>,
    read: Vec<Span>,
}

impl Rewrite for Reach<'_, '_, '_> {
    fn expr(&mut self, expr: &mut Expr) {
        match expr {
            // Code that runs later, if at all.
            Expr::Lambda { .. } => return,
            Expr::Ident(_, span) => self.read.extend(self.reads.get(&span_key(*span))),
            Expr::Call { callee, .. } => {
                if let Expr::Ident(name, _) = callee.as_ref() {
                    let called = self.functions.get(name).into_iter().flatten();
                    self.calls.extend(called.filter(|f| f.owner.is_none()));
                }
            }
            Expr::Pipeline { base, method, .. } => {
                let ty = self.sema.typed.expr_types.get(&span_key(base.span()));
                let owner = ty.and_then(|ty| match self.sema.kind(*ty) {
                    TypeKind::Struct { name, .. } | TypeKind::Sum { name, .. } => Some(*name),
                    _ => None,
                });
                let called = self.functions.get(method).into_iter().flatten();
                self.calls
                    .extend(called.filter(|f| f.owner.is_none() || f.owner == owner));
            }
            _ => {}
        }
        walk_expr(self, expr);
    }
}
