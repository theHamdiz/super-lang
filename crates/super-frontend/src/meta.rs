//! Code that runs while the program is compiled.
//!
//! `#NAME = …`, `#{ … }`, `#if`, `#for`, quoted code and `Type.size` are worked out here, before
//! types are checked, and replaced by ordinary code. Nothing after this pass sees them.
//! [`eval`] is the interpreter, [`value`] its values, [`unroll`] and [`lanes`] the loop attributes.

use crate::ast::*;
use crate::layout::Layouts;
use crate::walk::{Rewrite, walk_block, walk_body, walk_expr, walk_stmt};
use std::collections::{HashMap, HashSet};
use super_core::{Diagnostic, DiagnosticKind, Diagnostics, Interner, Severity, Span, SymId};

mod eval;
mod lanes;
mod map;
mod own;
pub(crate) mod rounds;
mod text;
pub(crate) mod types;
mod unroll;
mod value;

use eval::{Eval, Frame, Stop, problem};
pub use value::{Closure, CtValue, Quoted};

/// What compile-time code came to, for the editor.
#[derive(Clone, Debug, Default)]
pub struct MetaCache {
    pub bindings: HashMap<SymId, CtValue>,
    /// By [`span_key`]: what stands in the program instead.
    pub expansions: HashMap<u64, String>,
}

/// Only the part that is used takes memory.
const STACK: usize = 512 << 20;

/// Synthesize `f(b, a) => f(a, b)` preserving visibility and `@` on swapped params.
fn synthesize_symmetric(f: &Function) -> Option<Function> {
    if !f.is_symmetric() || f.params.len() != 2 {
        return None;
    }
    let a = &f.params[0];
    let b = &f.params[1];
    if type_expr_key(&a.ty) == type_expr_key(&b.ty) && a.mutable == b.mutable {
        return None;
    }
    let p0 = Param {
        mutable: b.mutable,
        comptime: b.comptime,
        name: b.name,
        ty: b.ty.clone(),
        span: b.span,
    };
    let p1 = Param {
        mutable: a.mutable,
        comptime: a.comptime,
        name: a.name,
        ty: a.ty.clone(),
        span: a.span,
    };
    let call_args = vec![
        if a.mutable {
            Expr::Unary {
                op: UnOp::MutRef,
                expr: Box::new(Expr::Ident(a.name, a.span)),
                span: a.span,
            }
        } else {
            Expr::Ident(a.name, a.span)
        },
        if b.mutable {
            Expr::Unary {
                op: UnOp::MutRef,
                expr: Box::new(Expr::Ident(b.name, b.span)),
                span: b.span,
            }
        } else {
            Expr::Ident(b.name, b.span)
        },
    ];
    // Mirror body calls the original with original argument order.
    let body = FnBody::Expr(Expr::Call {
        callee: Box::new(Expr::Ident(f.name, f.span)),
        args: call_args,
        punning: false,
        span: f.span,
    });
    // Drop Symmetric on the mirror to avoid recursive synthesis.
    let attrs: Vec<MetaAttr> = f
        .attrs
        .iter()
        .filter(|a| !matches!(a.kind, MetaAttrKind::Symmetric))
        .cloned()
        .collect();
    Some(Function {
        exported: f.exported,
        private: false,
        name: f.name,
        owner: f.owner,
        generics: f.generics.clone(),
        params: vec![p0, p1],
        ret: f.ret.clone(),
        body,
        span: f.span,
        attrs,
        docs: f.docs,
    })
}

/// The address of the end of the stack, about.
fn stack_at() -> usize {
    let here = 0u8;
    std::ptr::from_ref(&here).addr()
}

/// Names of the items that only hold compile-time statements or attributes.
pub const STATEMENT_ITEM: &str = "__comptime_stmt";
pub const ATTRIBUTE_ITEM: &str = "__meta_inline";

/// Where a function is among the items.
#[derive(Clone, Copy)]
struct FnAt {
    item: usize,
    method: Option<usize>,
}

impl FnAt {
    fn of(self, items: &[Item]) -> Option<&Function> {
        match (&items[self.item], self.method) {
            (Item::Function(f), None) => Some(f),
            (Item::Struct(s), Some(at)) => s.methods.get(at),
            (Item::Sum(s), Some(at)) => s.methods.get(at),
            _ => None,
        }
    }

    fn of_mut(self, items: &mut [Item]) -> Option<&mut Function> {
        match (&mut items[self.item], self.method) {
            (Item::Function(f), None) => Some(f),
            (Item::Struct(s), Some(at)) => s.methods.get_mut(at),
            (Item::Sum(s), Some(at)) => s.methods.get_mut(at),
            _ => None,
        }
    }
}

pub struct MetaEngine<'a> {
    interner: &'a mut Interner,
    diagnostics: &'a mut Diagnostics,
    pub cache: MetaCache,
    /// The items of the program. An item stays here while others are expanded, so that code
    /// that runs can use it.
    items: Vec<Item>,
    types: HashMap<SymId, usize>,
    /// Module-level names with one value.
    constants: HashMap<SymId, usize>,
    functions: HashMap<SymId, Vec<FnAt>>,
    /// See [`Module::hidden`].
    unseen: crate::scopes::HiddenNames,
    methods: HashMap<(SymId, SymId), Vec<FnAt>>,
    /// Every name that the program declares.
    declared: HashSet<SymId>,
    /// The names of whole modules, as in `str.trim(text)`, each with the file that imports it.
    modules: HashSet<(u32, SymId)>,
    layouts: Layouts,
    /// Constants worked out so far, and those being worked out.
    values: HashMap<SymId, CtValue>,
    pending: Vec<SymId>,
    /// Constants without a value because of a problem that has been reported.
    broken: HashSet<SymId>,
    /// Functions whose bodies are taken out to be expanded.
    items_out: HashSet<Span>,
    frames: Vec<Frame>,
    steps: u64,
    /// How many functions are running, one inside the other.
    calls: usize,
    /// Where the stack of the thread begins.
    stack: usize,
    /// What the checker says about the program as it was written.
    pub(crate) notes: Option<types::Notes>,
    /// Functions as the last round left them.
    ready: rounds::Ready,
    /// A function that ran, and whose types the notes may have wrong: see [`rounds`].
    unsure: Option<Span>,
    /// How much code was made so far.
    made: u64,
    /// So many pieces of quoted code are being put in place, one inside the other.
    nested: usize,
    /// Compile-time names of the function that is expanded, innermost last. `None`: the name
    /// means something at run time here.
    staged: Vec<(SymId, Option<CtValue>)>,
    /// The type that the place around an expression declares.
    goal: Option<TypeExpr>,
    /// The result type of the function that is expanded.
    result: Option<TypeExpr>,
    copies: u32,
    /// The code that runs is left in the program, so the checker sees what it uses.
    checked: bool,
    /// A `test` or a law is expanded, which may use what is private.
    in_test: bool,
    /// Constants of the finished program.
    fixed: HashSet<SymId>,
    /// See [`Module::computed`].
    computed: HashSet<u64>,
}

/// Gives every position in copied code a mark of its own: types are kept by position.
pub(crate) struct Remark(pub u32);

impl Rewrite for Remark {
    fn span(&mut self, span: &mut Span) {
        *span = span.in_copy(self.0);
    }
}

/// Counts expressions, statements and blocks.
struct Size(u64);

impl Size {
    fn of(expr: &mut Expr) -> u64 {
        let mut size = Self(0);
        size.expr(expr);
        size.0
    }
}

impl Rewrite for Size {
    fn expr(&mut self, expr: &mut Expr) {
        self.0 += 1;
        walk_expr(self, expr);
    }
    fn stmt(&mut self, stmt: &mut Stmt) {
        self.0 += 1;
        walk_stmt(self, stmt);
    }
    fn block(&mut self, block: &mut Block) {
        self.0 += 1;
        walk_block(self, block);
    }
}

/// More code than anyone wants, and little enough to keep in memory.
const MOST_CODE: u64 = 1 << 20;
/// Quoted code in quoted code, and so on.
const MOST_NESTED: usize = 200;

/// Gives the variables that quoted code introduces names of their own, so that they cannot
/// meet variables of the place it is spliced into.
struct Freshen<'i> {
    interner: &'i mut Interner,
    copy: u32,
    names: HashMap<SymId, SymId>,
}

impl Rewrite for Freshen<'_> {
    fn binder(&mut self, name: &mut SymId) {
        let (interner, copy) = (&mut *self.interner, self.copy);
        *name = *self.names.entry(*name).or_insert_with(|| {
            let text = super_core::names::plain(interner.resolve(*name)).into_owned();
            let mark = super_core::names::SCOPE_MARK;
            interner.intern(&format!("{text}{mark}{}", u64::from(copy) + (1 << 32)))
        });
    }

    fn expr(&mut self, expr: &mut Expr) {
        // What is filled in is written in names of the function that quotes.
        if let Expr::Splice { .. } = expr {
            return;
        }
        if let Expr::Ident(name, _) = expr
            && let Some(fresh) = self.names.get(name)
        {
            *name = *fresh;
        }
        walk_expr(self, expr);
    }
}

impl<'a> MetaEngine<'a> {
    pub fn new(interner: &'a mut Interner, diagnostics: &'a mut Diagnostics) -> Self {
        Self {
            interner,
            diagnostics,
            cache: MetaCache::default(),
            items: Vec::new(),
            types: HashMap::new(),
            constants: HashMap::new(),
            functions: HashMap::new(),
            unseen: HashMap::new(),
            methods: HashMap::new(),
            declared: HashSet::new(),
            modules: HashSet::new(),
            layouts: Layouts::default(),
            values: HashMap::new(),
            pending: Vec::new(),
            broken: HashSet::new(),
            items_out: HashSet::new(),
            frames: Vec::new(),
            steps: 0,
            calls: 0,
            stack: 0,
            notes: None,
            ready: rounds::Ready::new(),
            unsure: None,
            made: 0,
            nested: 0,
            staged: Vec::new(),
            goal: None,
            result: None,
            copies: 0,
            checked: false,
            in_test: false,
            fixed: HashSet::new(),
            computed: HashSet::new(),
        }
    }

    /// Replace everything that belongs to compile time by what it comes to.
    pub fn expand_module(&mut self, module: &mut Module) {
        // Code that runs here may call itself, and the stack of the caller may be small.
        std::thread::scope(|scope| {
            let worker = std::thread::Builder::new()
                .stack_size(STACK)
                .spawn_scoped(scope, || self.expand(module))
                .expect("a thread to run compile-time code");
            if let Err(panic) = worker.join() {
                std::panic::resume_unwind(panic);
            }
        });
    }

    fn expand(&mut self, module: &mut Module) {
        self.stack = stack_at();
        self.layouts = Layouts::new(module);
        self.items = std::mem::take(&mut module.items);
        self.unseen.clone_from(&module.hidden);
        self.index_items();
        for at in 0..self.items.len() {
            if let Item::Binding(b) = &self.items[at]
                && b.comptime
            {
                let (name, span) = (b.name, b.span);
                match self.interner.resolve(name) {
                    ATTRIBUTE_ITEM => self.item_attrs(at),
                    STATEMENT_ITEM => {
                        let value = b.value.clone();
                        self.run(&value);
                    }
                    _ => {
                        let value = self.run_with(span, |this| this.name(name, span));
                        self.values.insert(name, value);
                    }
                }
            }
        }
        for at in 0..self.items.len() {
            self.expand_item(at);
        }
        let mut items = Vec::with_capacity(self.items.len());
        for item in std::mem::take(&mut self.items) {
            self.finish_item(item, &mut items);
        }
        module.items = items;
        module.constants = std::mem::take(&mut self.fixed);
        module.computed = std::mem::take(&mut self.computed);
        self.cache.bindings = std::mem::take(&mut self.values);
    }

    fn index_items(&mut self) {
        for (item, node) in self.items.iter().enumerate() {
            if let Item::Use(import) = node
                && import.selectors.is_none()
                && let Some(name) = import.alias.or(import.path.last().copied())
            {
                self.modules.insert((import.span.file_index(), name));
            }
            self.declared.extend(match node {
                Item::Function(f) => Some(f.name),
                Item::Binding(b) => Some(b.name),
                Item::State(s) => Some(s.name),
                Item::Struct(s) => Some(s.name),
                Item::Sum(s) => Some(s.name),
                Item::Trait(t) => Some(t.name),
                Item::Use(_) | Item::Test(_) | Item::Macro(_) | Item::Extend(_) => None,
            });
            let (owner, methods) = match node {
                Item::Function(f) => {
                    let at = FnAt { item, method: None };
                    self.functions.entry(f.name).or_default().push(at);
                    continue;
                }
                Item::Binding(b) if !b.mutable => {
                    self.constants.insert(b.name, item);
                    continue;
                }
                Item::Struct(s) => (s.name, &s.methods),
                Item::Sum(s) => (s.name, &s.methods),
                _ => continue,
            };
            self.types.insert(owner, item);
            for (at, method) in methods.iter().enumerate() {
                let method_at = FnAt {
                    item,
                    method: Some(at),
                };
                self.methods
                    .entry((owner, method.name))
                    .or_default()
                    .push(method_at);
            }
        }
    }

    // ---------------------------------------------------------------- items

    fn expand_item(&mut self, at: usize) {
        match &self.items[at] {
            Item::Function(_) => self.expand_function(FnAt {
                item: at,
                method: None,
            }),
            Item::Struct(s) => {
                let methods = s.methods.len();
                let defaults: Vec<(usize, Expr, TypeExpr)> = s
                    .fields
                    .iter()
                    .enumerate()
                    .filter_map(|(field, f)| Some((field, f.default.clone()?, f.ty.clone())))
                    .collect();
                for (field, mut default, ty) in defaults {
                    self.with_goal(Some(ty), |this| this.expr(&mut default));
                    if let Item::Struct(s) = &mut self.items[at] {
                        s.fields[field].default = Some(default);
                    }
                }
                self.expand_methods(at, methods);
            }
            Item::Sum(s) => {
                let methods = s.methods.len();
                self.expand_methods(at, methods);
            }
            Item::Test(t) => {
                let mut body = t.body.clone();
                self.in_test = true;
                self.block(&mut body);
                self.in_test = false;
                if let Item::Test(t) = &mut self.items[at] {
                    t.body = body;
                }
            }
            Item::State(s) => {
                let (mut value, ty) = (s.value.clone(), s.ty.clone());
                self.with_goal(ty, |this| this.expr(&mut value));
                if let Item::State(s) = &mut self.items[at] {
                    s.value = value;
                }
            }
            Item::Binding(b) => {
                let name = b.name;
                let (mut value, ty, span) = (b.value.clone(), b.ty.clone(), b.span);
                if !b.comptime {
                    self.pending.push(name);
                    self.with_goal(ty, |this| this.expr(&mut value));
                    self.pending.pop();
                } else if let Some(known) = self.values.get(&name).cloned() {
                    match self.literal(known, span) {
                        Ok(code) => value = code,
                        Err(stop) => self.stopped(stop, span),
                    }
                }
                if let Item::Binding(b) = &mut self.items[at] {
                    b.value = value;
                }
            }
            Item::Use(_) | Item::Trait(_) | Item::Macro(_) | Item::Extend(_) => {}
        }
    }

    fn expand_methods(&mut self, item: usize, count: usize) {
        for method in 0..count {
            self.expand_function(FnAt {
                item,
                method: Some(method),
            });
        }
    }

    fn expand_function(&mut self, at: FnAt) {
        let Some(f) = at.of_mut(&mut self.items) else {
            return;
        };
        if makes_code(f) {
            return;
        }
        let (span, verifies) = (f.span, f.is_verify_only());
        let empty = FnBody::Expr(Expr::None(span));
        let mut body = std::mem::replace(&mut f.body, empty);
        let ret = f.ret.clone();
        // `#n` in the body is the parameter, whatever `#n` means outside.
        self.staged = f.params.iter().map(|p| (p.name, None)).collect();
        self.items_out.insert(span);
        self.result.clone_from(&ret);
        self.in_test = verifies;
        self.with_goal(ret, |this| walk_body(this, &mut body));
        self.in_test = false;
        self.result = None;
        self.items_out.remove(&span);
        self.staged.clear();
        if let Some(f) = at.of_mut(&mut self.items) {
            f.body = body;
        }
    }

    fn finish_item(&mut self, item: Item, out: &mut Vec<Item>) {
        match item {
            Item::Function(f) if makes_code(&f) => {}
            Item::Function(f) => {
                let mirror = self.mirrored(&f);
                out.push(Item::Function(f));
                out.extend(mirror.map(Item::Function));
            }
            Item::Struct(mut s) => {
                s.methods = self.with_mirrors(s.methods);
                out.push(Item::Struct(s));
            }
            Item::Sum(mut s) => {
                s.methods = self.with_mirrors(s.methods);
                out.push(Item::Sum(s));
            }
            Item::Binding(mut b) if b.comptime => {
                let name = self.interner.resolve(b.name);
                let code = self
                    .values
                    .get(&b.name)
                    .is_some_and(CtValue::is_for_compiler);
                if name != ATTRIBUTE_ITEM && name != STATEMENT_ITEM && !code {
                    b.comptime = false;
                    self.fixed.insert(b.name);
                    if self.broken.contains(&b.name) {
                        // Whoever uses it has nothing more to say about that.
                        b.value = crate::generics::nothing(b.span);
                    }
                    out.push(Item::Binding(b));
                }
            }
            other => out.push(other),
        }
    }

    fn with_mirrors(&mut self, methods: Vec<Function>) -> Vec<Function> {
        let mut out = Vec::with_capacity(methods.len());
        for method in methods.into_iter().filter(|f| !makes_code(f)) {
            let mirror = self.mirrored(&method);
            out.push(method);
            out.extend(mirror);
        }
        out
    }

    fn mirrored(&mut self, f: &Function) -> Option<Function> {
        let attr = f
            .attrs
            .iter()
            .find(|a| matches!(a.kind, MetaAttrKind::Symmetric))?;
        self.validate_symmetric(f, attr.span);
        synthesize_symmetric(f)
    }

    /// `#symmetric` requires arity 2 with distinct parameter types / mutability.
    fn validate_symmetric(&mut self, f: &Function, span: Span) {
        if f.params.len() != 2 {
            self.diagnostics.error_code(
                DiagnosticKind::Type,
                span,
                super_core::err::E0501,
                format!(
                    "`#symmetric` requires exactly 2 parameters (found {})",
                    f.params.len()
                ),
            );
            return;
        }
        let a = &f.params[0];
        let b = &f.params[1];
        let same_ty = type_expr_key(&a.ty) == type_expr_key(&b.ty);
        if same_ty && a.mutable == b.mutable {
            self.diagnostics.error_code(
                DiagnosticKind::Type,
                span,
                super_core::err::E0501,
                "`#symmetric` requires distinct parameter types or `@` mutability",
            );
        }
    }

    /// `#assert_size(T, n)` and `#inspect(name)`.
    fn item_attrs(&mut self, at: usize) {
        let Item::Binding(holder) = &self.items[at] else {
            return;
        };
        for attr in holder.attrs.clone() {
            match attr.kind {
                MetaAttrKind::AssertSize { ty, bytes } => {
                    let name = super_core::names::plain(self.interner.resolve(ty)).into_owned();
                    let message = match self.layouts.of_name(ty, self.interner) {
                        None => format!("there is no struct or sum `{name}`"),
                        Some(layout) if layout.size != bytes => {
                            format!("`{name}` has {} bytes, not {bytes}", layout.size)
                        }
                        Some(_) => continue,
                    };
                    self.report(attr.span, message);
                }
                MetaAttrKind::Inspect(name) => {
                    let shown = self.inspected(name, attr.span);
                    if let Some(shown) = shown {
                        self.cache
                            .expansions
                            .insert(span_key(attr.span), shown.clone());
                        self.diagnostics.push(Diagnostic {
                            severity: Severity::Info,
                            ..Diagnostic::warning(DiagnosticKind::Type, attr.span, shown)
                        });
                    }
                }
                _ => {}
            }
        }
    }

    /// What `#inspect(name)` says.
    fn inspected(&mut self, name: SymId, span: Span) -> Option<String> {
        let shown = super_core::names::plain(self.interner.resolve(name)).into_owned();
        let Some(&at) = self.types.get(&name) else {
            let value = self.run_with(span, |this| this.name(name, span));
            return match value {
                CtValue::Null => None,
                value => Some(format!("{shown} = {}", value.text(self.interner, false))),
            };
        };
        let layout = self.layouts.of_name(name, self.interner)?;
        let mut parts = Vec::new();
        match &self.items[at] {
            Item::Struct(s) => {
                let types: Vec<TypeExpr> = s.fields.iter().map(|f| f.ty.clone()).collect();
                let (offsets, _) = self.layouts.place_all(&types, self.interner);
                for (field, offset) in s.fields.iter().zip(offsets) {
                    let (label, ty) =
                        (self.interner.resolve(field.name), self.type_text(&field.ty));
                    parts.push(format!("{label}: {ty} at {offset}"));
                }
            }
            Item::Sum(s) => {
                parts.extend(
                    s.variants
                        .iter()
                        .map(|v| self.interner.resolve(v.name).to_owned()),
                );
            }
            _ => return None,
        }
        Some(format!(
            "{shown} has {} bytes, aligned to {}: {}",
            layout.size,
            layout.align,
            parts.join(", ")
        ))
    }

    // ---------------------------------------------------------------- names and values

    /// The compile-time value that `name` has here.
    fn known(&self, name: SymId) -> Option<&CtValue> {
        match self.staged.iter().rev().find(|(has, _)| *has == name) {
            Some((_, value)) => value.as_ref(),
            None => self.values.get(&name),
        }
    }

    /// Does `name` belong to the running program here, hiding any compile-time meaning?
    fn hidden(&self, name: SymId) -> bool {
        let found = self.staged.iter().rev().find(|(has, _)| *has == name);
        matches!(found, Some((_, None)))
    }

    fn with_goal<T>(&mut self, goal: Option<TypeExpr>, run: impl FnOnce(&mut Self) -> T) -> T {
        let outer = std::mem::replace(&mut self.goal, goal);
        let result = run(self);
        self.goal = outer;
        result
    }

    fn stopped(&mut self, stop: Stop, at: Span) {
        self.run_with(at, |_| Err(stop));
    }

    /// Run `expr` without reporting anything when that is not possible.
    fn attempt(&mut self, expr: &Expr) -> Option<CtValue> {
        let steps = std::mem::take(&mut self.steps);
        self.frames.push(Frame::default());
        let result = self.eval(expr);
        self.frames.pop();
        self.steps = steps;
        result.ok()
    }

    /// Code with `value` as its result.
    fn literal(&mut self, value: CtValue, span: Span) -> Eval<Expr> {
        // Elements may have different types, and types are kept by position.
        self.copies = self.copies.wrapping_add(1);
        let mut own = span;
        Remark(self.copies).span(&mut own);
        let fields = |this: &mut Self, fields: Vec<(SymId, CtValue)>| -> Eval<Vec<RecordField>> {
            fields
                .into_iter()
                .map(|(name, value)| {
                    Ok(RecordField {
                        name: Some(name),
                        value: this.literal(value, span)?,
                        span: own,
                    })
                })
                .collect()
        };
        Ok(match value {
            CtValue::Null => Expr::None(own),
            CtValue::Bool(b) => Expr::Bool(b, own),
            CtValue::Int(n) => Expr::Int(n, own),
            CtValue::Float(f) => Expr::Float(f, own),
            CtValue::Duration(ns) => Expr::Duration {
                value: Box::new(Expr::Int(ns, own)),
                unit: DurationUnit::Ns,
                span: own,
            },
            CtValue::Str(text) => {
                Expr::String(self.interner.intern(&crate::text::encode(&text)), own)
            }
            CtValue::Array(items) => {
                let items: Eval<Vec<Expr>> =
                    items.into_iter().map(|v| self.literal(v, span)).collect();
                Expr::Array(items?, own)
            }
            CtValue::Range(start, end) => Expr::Range {
                start: Box::new(Expr::Int(start, own)),
                end: Box::new(Expr::Int(end, own)),
                span: own,
            },
            CtValue::Map(entries) => {
                let named = |name: &str| {
                    !name.is_empty()
                        && !name.starts_with(|c: char| c.is_ascii_digit())
                        && name.chars().all(crate::text::is_name_char)
                };
                if entries.len() <= usize::from(u16::MAX)
                    && entries.iter().all(|(name, _)| named(name))
                {
                    let entries = entries
                        .into_iter()
                        .map(|(name, value)| (self.interner.intern(&name), value))
                        .collect();
                    Expr::Record(fields(self, entries)?, own)
                } else {
                    let entries: Eval<Vec<MapEntry>> = entries
                        .into_iter()
                        .map(|(name, value)| {
                            Ok(MapEntry {
                                key: MapKey::String(self.interner.intern(&name)),
                                value: self.literal(value, span)?,
                            })
                        })
                        .collect();
                    Expr::Map(entries?, own)
                }
            }
            CtValue::Struct {
                name,
                fields: parts,
            } => {
                self.computed.insert(span_key(own));
                Expr::StructLit {
                    module: None,
                    name: Some(name),
                    fields: fields(self, parts)?,
                    span: own,
                }
            }
            CtValue::Variant {
                sum,
                variant,
                fields,
            } => {
                let args: Eval<Vec<Expr>> = fields
                    .into_iter()
                    .map(|(_, value)| self.literal(value, span))
                    .collect();
                Expr::NamedVariant {
                    sum,
                    variant,
                    args: args?,
                    span: own,
                }
            }
            CtValue::Failed(message) => {
                return problem(span, format!("this failed: {message}"));
            }
            CtValue::TypeRef(name) => Expr::Ident(name, own),
            CtValue::Code(code) => {
                self.steps += code.size;
                let mut code = code.code;
                Remark(self.copies).expr(&mut code);
                code
            }
            CtValue::Function(function) => match *function {
                Closure::Named(name) => Expr::Ident(name, own),
                Closure::Lambda { vars, code, .. } => {
                    // The variables it captured are gone at run time; their values are not.
                    self.frames.push(Frame::with(vars));
                    let code = self.quote(*code);
                    self.frames.pop();
                    code?
                }
            },
        })
    }

    /// Put the code for `value` in the place of `expr`.
    fn replace(&mut self, expr: &mut Expr, value: CtValue) {
        let span = expr.span();
        let shown = match &value {
            CtValue::Code(_) => "code".to_owned(),
            value => value.text(self.interner, false),
        };
        self.cache.expansions.insert(span_key(span), shown);
        let quoted = match &value {
            CtValue::Code(code) => Some(code.size),
            _ => None,
        };
        if quoted.is_some_and(|size| !self.may_make(size, span)) {
            *expr = Expr::None(span);
            return;
        }
        match self.literal(value, span) {
            Ok(code) => *expr = code,
            Err(stop) => {
                self.stopped(stop, span);
                *expr = Expr::None(span);
            }
        }
        // There may be compile-time code in it.
        if quoted.is_some() {
            if self.nested == MOST_NESTED {
                self.report(span, "this code quotes itself without end");
                self.made = u64::MAX;
                *expr = Expr::None(span);
                return;
            }
            self.nested += 1;
            self.expr(expr);
            self.nested -= 1;
        }
    }

    /// Is there room for `size` more pieces of code? If not, that is said once.
    fn may_make(&mut self, size: u64, span: Span) -> bool {
        let before = self.made;
        self.made = before.saturating_add(size);
        if before <= MOST_CODE && self.made > MOST_CODE {
            self.report(span, "this makes too much code");
        }
        self.made <= MOST_CODE
    }

    /// `ty` as it is written.
    fn type_text(&self, ty: &TypeExpr) -> String {
        let name = |sym: SymId| super_core::names::plain(self.interner.resolve(sym)).into_owned();
        match ty {
            TypeExpr::Named(sym, _) => name(*sym),
            TypeExpr::Path(path, _) => path
                .iter()
                .map(|sym| name(*sym))
                .collect::<Vec<_>>()
                .join("."),
            TypeExpr::Member(of, sym, _) => format!("{}.{}", self.type_text(of), name(*sym)),
            TypeExpr::Optional(inner, _) => format!("{}?", self.type_text(inner)),
            TypeExpr::Error(inner, _) => format!("{}!", self.type_text(inner)),
            TypeExpr::Chan(inner, _) => format!("chan[{}]", self.type_text(inner)),
            TypeExpr::Type(_) => "type".into(),
            TypeExpr::List(item, _) => format!("[{}]", self.type_text(item)),
            TypeExpr::Map(key, value, _) => {
                format!("{{{}: {}}}", self.type_text(key), self.type_text(value))
            }
            TypeExpr::Code(inner, _) => format!("Code[{}]", self.type_text(inner)),
            TypeExpr::Apply {
                name: sym, args, ..
            } => {
                let args: Vec<String> = args.iter().map(|ty| self.type_text(ty)).collect();
                format!("{}[{}]", name(*sym), args.join(", "))
            }
        }
    }

    // ---------------------------------------------------------------- code

    /// Expand `stmt` into any number of statements.
    fn expand_into(&mut self, mut stmt: Stmt, out: &mut Vec<Stmt>) {
        match stmt {
            Stmt::Comptime(ComptimeStmt::Block(body, span)) => {
                self.frames.push(Frame::default());
                self.steps = 0;
                let result = self.eval_open(&body);
                let frame = self.frames.pop().unwrap_or_default();
                if let Err(stop) = result {
                    self.stopped(stop, span);
                }
                for stmt in &body.stmts {
                    if let Stmt::Binding(b) = stmt
                        && let Some(value) = frame.get(b.name)
                    {
                        self.stage(b, value.clone(), out);
                    }
                }
            }
            Stmt::Comptime(ComptimeStmt::If {
                cond,
                then_block,
                else_block,
                ..
            }) => {
                let chosen = match self.decided(&cond) {
                    Some(true) => Some(then_block),
                    Some(false) => else_block,
                    None => None,
                };
                for stmt in chosen.into_iter().flat_map(|block| block.stmts) {
                    self.expand_into(stmt, out);
                }
            }
            Stmt::Comptime(ComptimeStmt::Each {
                name,
                iter,
                mut body,
                span,
            }) => {
                let mut size = Size(0);
                size.block(&mut body);
                let items = self.run_with(span, |this| Ok(CtValue::Array(this.elements(&iter)?)));
                let CtValue::Array(items) = items else {
                    return;
                };
                for item in items {
                    if !self.may_make(size.0, span) {
                        return;
                    }
                    let mut body = body.clone();
                    self.copy(&mut body);
                    let depth = self.staged.len();
                    self.staged.push((name, Some(item)));
                    self.block(&mut body);
                    self.staged.truncate(depth);
                    out.push(Stmt::Expr(Expr::Block(body)));
                }
            }
            Stmt::Binding(ref b) if b.comptime || matches!(b.value, Expr::Quote { .. }) => {
                let goal = b.ty.clone();
                let value = self.with_goal(goal, |this| this.run(&b.value));
                self.stage(b, value, out);
            }
            Stmt::Each { .. } => {
                self.stmt(&mut stmt);
                self.loop_attrs(stmt, out);
            }
            mut other => {
                self.stmt(&mut other);
                out.push(other);
            }
        }
    }

    /// `b` has `value` from here on, while compiling and at run time.
    fn stage(&mut self, b: &Binding, value: CtValue, out: &mut Vec<Stmt>) {
        let compile_time_only = value.is_for_compiler();
        self.staged.push((b.name, Some(value.clone())));
        if compile_time_only {
            return;
        }
        let mut span = b.span;
        self.copies = self.copies.wrapping_add(1);
        Remark(self.copies).span(&mut span);
        match self.literal(value, b.value.span()) {
            Ok(code) => out.push(Stmt::Binding(Binding {
                comptime: false,
                value: code,
                span,
                ..b.clone()
            })),
            Err(stop) => self.stopped(stop, b.span),
        }
    }

    fn decided(&mut self, cond: &Expr) -> Option<bool> {
        match self.run(cond) {
            CtValue::Bool(holds) => Some(holds),
            CtValue::Null => None,
            other => {
                let message = format!("a condition is `true` or `false`, not {}", other.kind());
                self.report(cond.span(), message);
                None
            }
        }
    }

    fn copy(&mut self, block: &mut Block) {
        self.copies = self.copies.wrapping_add(1);
        Remark(self.copies).block(block);
    }

    fn loop_attrs(&mut self, stmt: Stmt, out: &mut Vec<Stmt>) {
        let Stmt::Each { attrs, .. } = &stmt else {
            out.push(stmt);
            return;
        };
        let simd = attrs.iter().find(|a| matches!(a.kind, MetaAttrKind::Simd));
        if let Some(simd) = simd
            && let Some((at, why)) = lanes::obstacle(&stmt)
        {
            let help = format!("the steps of a `#simd` loop run side by side, but {why}");
            self.report(if at.lo == at.hi { simd.span } else { at }, help);
        }
        let factor = attrs.iter().find_map(|a| match a.kind {
            MetaAttrKind::Unroll(n) => Some(n),
            _ => None,
        });
        match factor.and_then(|n| self.unrolled(n, &stmt)) {
            Some(steps) => out.extend(steps),
            None => out.push(stmt),
        }
    }

    /// `T.size`, `T.fields` and the like, when `base` is a type here.
    fn type_fact(&mut self, base: SymId, what: SymId) -> Option<CtValue> {
        if self.hidden(base) || self.methods.contains_key(&(base, what)) {
            return None;
        }
        if let Some(Item::Sum(s)) = self.types.get(&base).map(|&at| &self.items[at])
            && s.variants.iter().any(|v| v.name == what)
        {
            return None;
        }
        self.reflect(base, what)
    }

    /// `#name(args)`: runs now if every argument is known now.
    fn staged_call(&mut self, name: SymId, args: &[Expr], span: Span) -> Option<CtValue> {
        if self.hidden(name) || !self.functions.contains_key(&name) {
            return None;
        }
        for arg in args {
            self.attempt(arg)?;
        }
        Some(self.run_with(span, |this| {
            let values = this.eval_all(args)?;
            this.call_named(name, values, span)
        }))
    }

    /// The declared type of each parameter, when there is one function `callee`.
    fn wanted(&self, callee: &Expr) -> Vec<TypeExpr> {
        let Expr::Ident(name, _) = callee else {
            return Vec::new();
        };
        match self.functions.get(name).map(Vec::as_slice) {
            Some([one]) if !self.hidden(*name) => one.of(&self.items).map_or_else(Vec::new, |f| {
                f.params.iter().map(|p| p.ty.clone()).collect()
            }),
            _ => Vec::new(),
        }
    }

    fn field_goals(&mut self, name: Option<SymId>, fields: &mut [RecordField]) {
        let declared: HashMap<SymId, TypeExpr> = name
            .and_then(|name| self.types.get(&name))
            .map(|&at| match &self.items[at] {
                Item::Struct(s) => s.fields.iter().map(|f| (f.name, f.ty.clone())).collect(),
                _ => HashMap::new(),
            })
            .unwrap_or_default();
        for field in fields {
            if field.name.is_none()
                && let Expr::Ident(name, _) = &field.value
            {
                field.name = Some(*name);
            }
            let goal = field.name.and_then(|name| declared.get(&name).cloned());
            self.with_goal(goal, |this| this.expr(&mut field.value));
        }
    }
}

/// Does `f` give quoted code? Then it only runs while the program is compiled.
fn makes_code(f: &Function) -> bool {
    let quotes = |e: &Expr| matches!(e, Expr::Quote { .. });
    matches!(f.ret, Some(TypeExpr::Code(..)))
        || match &f.body {
            FnBody::Expr(e) => quotes(e),
            FnBody::Block(body) => match body.stmts.last() {
                Some(Stmt::Expr(e) | Stmt::Return(Some(e), _)) => quotes(e),
                _ => false,
            },
        }
}

/// `stmt` at the end of a block: `#{ … }` gives its value, and so does `#for` where a value of
/// a declared type is expected.
fn last_value(stmt: Stmt, expected: bool) -> Stmt {
    match stmt {
        Stmt::Comptime(ComptimeStmt::Block(body, span)) => {
            Stmt::Expr(Expr::ComptimeBlock { body, span })
        }
        Stmt::Comptime(ComptimeStmt::Each {
            name,
            iter,
            body,
            span,
        }) if expected => Stmt::Expr(Expr::ComptimeEach {
            name,
            iter: Box::new(iter),
            body,
            span,
        }),
        other => other,
    }
}

impl Rewrite for MetaEngine<'_> {
    fn binder(&mut self, name: &mut SymId) {
        if self.known(*name).is_some() && self.staged.iter().any(|(has, _)| has == name) {
            self.staged.push((*name, None));
        }
    }

    fn block(&mut self, block: &mut Block) {
        let goal = self.goal.take();
        let depth = self.staged.len();
        let mut out = Vec::with_capacity(block.stmts.len());
        let last = block.stmts.len();
        for (at, mut stmt) in std::mem::take(&mut block.stmts).into_iter().enumerate() {
            if at + 1 == last {
                self.goal.clone_from(&goal);
                stmt = last_value(stmt, goal.is_some());
            }
            self.expand_into(stmt, &mut out);
        }
        block.stmts = out;
        self.staged.truncate(depth);
        self.goal = goal;
    }

    fn stmt(&mut self, stmt: &mut Stmt) {
        let depth = self.staged.len();
        match stmt {
            Stmt::Binding(b) => {
                let goal = b.ty.clone();
                self.with_goal(goal, |this| this.expr(&mut b.value));
                self.binder(&mut b.name);
            }
            // These introduce names for the statements that follow.
            Stmt::Destructure { .. } | Stmt::MultiAssign { .. } => {
                self.with_goal(None, |this| walk_stmt(this, stmt));
            }
            Stmt::Return(value, _) => {
                if let Some(value) = value {
                    let goal = self.result.clone();
                    self.with_goal(goal, |this| this.expr(value));
                }
            }
            Stmt::Expr(e) => self.expr(e),
            Stmt::Guarded { stmt, cond, span } => {
                self.with_goal(None, |this| this.expr(cond));
                let inner = std::mem::replace(&mut **stmt, Stmt::Break(*span));
                let mut out = Vec::new();
                self.expand_into(inner, &mut out);
                **stmt = match out.len() {
                    1 => out.remove(0),
                    _ => Stmt::Expr(Expr::Block(Block {
                        stmts: out,
                        span: *span,
                    })),
                };
            }
            Stmt::When { .. } => {
                walk_stmt(self, stmt);
                self.staged.truncate(depth);
            }
            other => {
                self.with_goal(None, |this| walk_stmt(this, other));
                self.staged.truncate(depth);
            }
        }
    }

    fn expr(&mut self, expr: &mut Expr) {
        let span = expr.span();
        match expr {
            Expr::Ident(name, _) => {
                let staged = self.staged.iter().rev().find(|(has, _)| has == name);
                if let Some((_, Some(value))) = staged {
                    let value = value.clone();
                    self.replace(expr, value);
                }
            }
            Expr::ComptimeRef { name, .. } => {
                let name = *name;
                if !self.hidden(name) {
                    if let Some(value) = self.known(name).cloned() {
                        return self.replace(expr, value);
                    }
                    if self.constants.contains_key(&name) {
                        let value = self.run_with(span, |this| this.name(name, span));
                        return self.replace(expr, value);
                    }
                }
                *expr = Expr::Ident(name, span);
            }
            Expr::Call {
                callee,
                args,
                punning,
                ..
            } => {
                if let Expr::ComptimeRef { name, span: at } = callee.as_ref() {
                    let (name, at) = (*name, *at);
                    if !*punning && let Some(value) = self.staged_call(name, args, span) {
                        return self.replace(expr, value);
                    }
                    if self.functions.contains_key(&name) {
                        **callee = Expr::Ident(name, at);
                    }
                }
                let wanted = self.wanted(callee);
                self.with_goal(None, |this| this.expr(callee));
                for (at, arg) in args.iter_mut().enumerate() {
                    self.with_goal(wanted.get(at).cloned(), |this| this.expr(arg));
                }
            }
            Expr::Splice { code, .. } => {
                let value = self.run(code);
                self.replace(expr, value);
            }
            Expr::Quote { .. } => {
                self.report(span, "quoted code is put to use with `${ … }`");
                *expr = Expr::None(span);
            }
            Expr::ComptimeBlock { .. } | Expr::ComptimeEach { .. } | Expr::GoalType(_) => {
                let code = expr.clone();
                let value = self.run(&code);
                self.replace(expr, value);
            }
            Expr::ComptimeIf {
                cond,
                then_block,
                else_block,
                ..
            } => {
                let chosen = match self.decided(cond) {
                    Some(true) => Some(then_block.clone()),
                    Some(false) => else_block.take(),
                    None => None,
                };
                *expr = chosen.map_or(Expr::None(span), Expr::Block);
                self.expr(expr);
            }
            Expr::ComptimeField { base, field, .. } => {
                let mut base = std::mem::replace(&mut **base, Expr::None(span));
                let field = field.clone();
                self.with_goal(None, |this| this.expr(&mut base));
                let field = self.run(&field);
                *expr = match field {
                    CtValue::Str(name) => Expr::Field {
                        base: Box::new(base),
                        field: self.interner.intern(&name),
                        span,
                    },
                    CtValue::Null => Expr::None(span),
                    other => {
                        let kind = other.kind();
                        self.report(span, format!("a field is named by text, not by {kind}"));
                        Expr::None(span)
                    }
                };
            }
            Expr::Field { base, field, .. } => {
                if let Expr::Ident(ty, _) = base.as_ref()
                    && let Some(value) = self.type_fact(*ty, *field)
                {
                    return self.replace(expr, value);
                }
                self.with_goal(None, |this| walk_expr(this, expr));
            }
            Expr::NamedVariant {
                sum, variant, args, ..
            } => {
                if args.is_empty()
                    && let Some(value) = self.type_fact(*sum, *variant)
                {
                    return self.replace(expr, value);
                }
                self.with_goal(None, |this| walk_expr(this, expr));
            }
            Expr::StructLit { name, fields, .. } => {
                let name = *name;
                self.with_goal(None, |this| this.field_goals(name, fields));
            }
            Expr::InferredStruct { fields, .. } => {
                let mut ty = self.goal.as_ref();
                while let Some(TypeExpr::Optional(inner, _) | TypeExpr::Error(inner, _)) = ty {
                    ty = Some(inner);
                }
                let name = match ty {
                    Some(TypeExpr::Named(name, _)) => Some(*name),
                    _ => None,
                };
                self.with_goal(None, |this| this.field_goals(name, fields));
            }
            Expr::Lambda { ret, .. } => {
                let depth = self.staged.len();
                let goal = ret.clone();
                let result = std::mem::replace(&mut self.result, goal.clone());
                self.with_goal(goal, |this| walk_expr(this, expr));
                self.result = result;
                self.staged.truncate(depth);
            }
            Expr::Block(block) => self.block(block),
            Expr::If {
                cond,
                then_block,
                else_block,
                ..
            } => {
                self.with_goal(None, |this| this.expr(cond));
                self.block(then_block);
                if let Some(block) = else_block {
                    self.block(block);
                }
            }
            Expr::Ternary {
                cond,
                then_expr,
                else_expr,
                ..
            } => {
                self.with_goal(None, |this| this.expr(cond));
                self.expr(then_expr);
                self.expr(else_expr);
            }
            Expr::Or { left, right, .. } => {
                self.expr(left);
                self.expr(right);
            }
            Expr::OrErr { left, body, .. } => {
                self.expr(left);
                self.block(body);
            }
            other => self.with_goal(None, |this| walk_expr(this, other)),
        }
    }
}

/// Stable key for comparing parameter type annotations (for `#symmetric`).
fn type_expr_key(te: &TypeExpr) -> String {
    match te {
        TypeExpr::Named(n, _) => format!("N{}", n.index()),
        TypeExpr::Optional(inner, _) => format!("?{}", type_expr_key(inner)),
        TypeExpr::Error(inner, _) => format!("!{}", type_expr_key(inner)),
        TypeExpr::Path(parts, _) => {
            let ids: Vec<_> = parts.iter().map(|p| p.index().to_string()).collect();
            format!("P{}", ids.join("."))
        }
        TypeExpr::Member(of, name, _) => format!("{}.{}", type_expr_key(of), name.index()),
        TypeExpr::Chan(inner, _) => format!("C{}", type_expr_key(inner)),
        TypeExpr::Type(_) => "type".into(),
        TypeExpr::List(item, _) => format!("L{}", type_expr_key(item)),
        TypeExpr::Map(key, value, _) => {
            format!("M{}:{}", type_expr_key(key), type_expr_key(value))
        }
        TypeExpr::Code(inner, _) => format!("Code{}", type_expr_key(inner)),
        TypeExpr::Apply { name, args, .. } => {
            let args = args.iter().map(type_expr_key).collect::<Vec<_>>().join(",");
            format!("A{}[{args}]", name.index())
        }
    }
}

pub fn span_key(span: Span) -> u64 {
    let packed = ((span.lo.0 as u64) << 32) | span.hi.0 as u64;
    // File 0 keeps the historical key. Any other module mixes in its index so
    // the same byte range in two files does not share an expression type.
    packed
        ^ (span.file as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (span.mark as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9)
}

#[cfg(test)]
mod tests;
