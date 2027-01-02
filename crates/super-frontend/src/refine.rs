//! Types with a condition: `Month = i64 where 1 <= it && it <= 12`.
//!
//! A `Month` is an `i64` everywhere, and what reaches a place that is declared as `Month` is
//! checked there: a constant while the program is compiled, everything else when it runs. The
//! type checker finds the places (`sema::refined`). This module adds the functions that check,
//! has every function check its own parameters, and turns the type of a law's parameter into a
//! precondition. At the end it puts the plain type everywhere, so no later stage has to know
//! about any of this.

use crate::ast::{
    BinOp, Block, Expr, FnBody, Function, Item, Module, Param, Refinement, Stmt, SumDef, TypeExpr,
    UnOp,
};
use crate::generics::remark_item;
use crate::lexer::Lexer;
use crate::meta::Remark;
use crate::parser::Parser;
use crate::walk::{Rewrite, walk_expr, walk_function, walk_item, walk_type};
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use super_core::{DiagnosticKind, Diagnostics, Interner, OF_CONTRACT, Span, SymId, err};

/// Gives its argument back, or panics.
pub const MUST: &str = "__must";
/// The same for a value of unknown type.
pub const OPEN: &str = "__open";
/// The same for a parameter that may be absent.
const MAY: &str = "__may";
/// The same for a parameter that may be an error.
const TRY: &str = "__try";
/// Does everything in a value hold what its type says?
const VALID: &str = "__valid_";
/// Tells the positions in this module's text from those in the text of the decoders.
const MARK: u32 = 0x3e1d_7a53;

/// Put functions behind the types with a condition, and checks in front of the functions that
/// take one.
pub(crate) fn add_checks(
    module: &mut Module,
    interner: &mut Interner,
    diagnostics: &mut Diagnostics,
) {
    let refined: HashSet<SymId> = module.items.iter().filter_map(refined_name).collect();
    if refined.is_empty() {
        return;
    }
    report_changing(module, interner, diagnostics);
    let valid = add_functions(module, &refined, interner, diagnostics);
    let mut entries = Entries {
        must: interner.intern(MUST),
        may: interner.intern(MAY),
        attempt: interner.intern(TRY),
        refined,
        made: 0,
    };
    let mut valid = valid.into_iter();
    for item in &mut module.items {
        match item {
            Item::Function(f) if f.is_law() || f.is_proof() => {
                entries.assume(f, valid.next().unwrap_or_default());
                walk_item(&mut entries, item);
            }
            // What asks whether a value is one of the type takes any value.
            Item::Function(f) if interner.resolve(f.name).starts_with(VALID) => {}
            Item::Function(f) => {
                entries.check(&f.params, &mut f.body);
                walk_item(&mut entries, item);
            }
            Item::Struct(s) => {
                for method in &mut s.methods {
                    entries.check(&method.params, &mut method.body);
                }
                walk_item(&mut entries, item);
            }
            Item::Sum(s) => {
                for method in &mut s.methods {
                    entries.check(&method.params, &mut method.body);
                }
                walk_item(&mut entries, item);
            }
            _ => walk_item(&mut entries, item),
        }
    }
}

/// A condition that holds for a value once has to hold for it always, so it cannot look at a
/// `state`. Nor can it ask whether something has the type that it belongs to.
fn report_changing(module: &Module, interner: &Interner, diagnostics: &mut Diagnostics) {
    /// The names in the code that a condition runs, and the functions still to look at.
    struct Uses<'a> {
        functions: &'a HashMap<SymId, Vec<&'a Function>>,
        seen: HashSet<SymId>,
        todo: Vec<&'a Function>,
    }
    impl Uses<'_> {
        fn name(&mut self, name: SymId) {
            if self.seen.insert(name) {
                self.todo
                    .extend(self.functions.get(&name).into_iter().flatten());
            }
        }
    }
    impl Rewrite for Uses<'_> {
        fn expr(&mut self, expr: &mut Expr) {
            match expr {
                Expr::Ident(name, _) => self.name(*name),
                Expr::Pipeline { method, .. } => self.name(*method),
                _ => {}
            }
            walk_expr(self, expr);
        }
        fn ty(&mut self, ty: &mut TypeExpr) {
            self.seen.extend(type_name(ty));
            walk_type(self, ty);
        }
    }
    let mut functions: HashMap<SymId, Vec<&Function>> = HashMap::new();
    let mut states = Vec::new();
    for item in &module.items {
        match item {
            Item::Function(f) => functions.entry(f.name).or_default().push(f),
            Item::State(s) => states.push(s.name),
            _ => {}
        }
    }
    for item in &module.items {
        let Item::Struct(s) = item else { continue };
        let Some(refinement) = &s.refinement else {
            continue;
        };
        let mut uses = Uses {
            functions: &functions,
            seen: HashSet::new(),
            todo: Vec::new(),
        };
        uses.expr(&mut refinement.cond.clone());
        while let Some(f) = uses.todo.pop() {
            walk_function(&mut uses, &mut f.clone());
        }
        let plain = |name| super_core::names::plain(interner.resolve(name)).into_owned();
        let own = plain(s.name);
        let (message, help) = if uses.seen.contains(&s.name) {
            (
                format!("the condition of `{own}` needs `{own}` itself"),
                "write what holds for the plain value",
            )
        } else if let Some(state) = states.iter().find(|state| uses.seen.contains(state)) {
            (
                format!(
                    "the condition of `{own}` looks at the state `{}`",
                    plain(*state)
                ),
                "a value that has the type once must keep it: use constants and what follows from them",
            )
        } else {
            continue;
        };
        let at = refinement.cond.span();
        diagnostics.error_code_help(DiagnosticKind::Type, at, err::E0201, message, help);
    }
}

fn refined_name(item: &Item) -> Option<SymId> {
    match item {
        Item::Struct(s) if s.refinement.is_some() => Some(s.name),
        _ => None,
    }
}

fn type_name(ty: &TypeExpr) -> Option<SymId> {
    match ty {
        TypeExpr::Named(name, _) => Some(*name),
        TypeExpr::Path(path, _) => path.last().copied(),
        _ => None,
    }
}

/// Every type with a value of a refined type in it, with the types of its parts.
fn conditional_types(module: &Module, refined: &HashSet<SymId>) -> HashSet<SymId> {
    let mut found = refined.clone();
    loop {
        let before = found.len();
        for item in &module.items {
            let (name, parts): (SymId, Vec<&TypeExpr>) = match item {
                Item::Struct(s) => (s.name, s.fields.iter().map(|f| &f.ty).collect()),
                Item::Sum(s) => {
                    let fields = s.variants.iter().flat_map(|v| &v.fields);
                    (s.name, fields.map(|(_, ty)| ty).collect())
                }
                _ => continue,
            };
            if parts.iter().any(|ty| mentions(ty, &found)) {
                found.insert(name);
            }
        }
        if found.len() == before {
            return found;
        }
    }
}

/// Is there a value of one of `types` in a value of type `ty`?
fn mentions(ty: &TypeExpr, types: &HashSet<SymId>) -> bool {
    match ty {
        TypeExpr::Optional(t, _)
        | TypeExpr::Error(t, _)
        | TypeExpr::List(t, _)
        | TypeExpr::Map(_, t, _) => mentions(t, types),
        _ => type_name(ty).is_some_and(|name| types.contains(&name)),
    }
}

/// Text of generated code, with a word for every name that is not known or cannot be written.
struct Writer<'a> {
    out: String,
    interner: &'a mut Interner,
    words: HashMap<SymId, SymId>,
    types: HashMap<SymId, TypeExpr>,
    /// The function that looks at a whole value, for each type by its text.
    valid: HashMap<String, String>,
    todo: Vec<(String, TypeExpr)>,
    conditional: HashSet<SymId>,
    refined: &'a HashSet<SymId>,
}

impl Writer<'_> {
    fn word(&mut self, name: SymId) -> String {
        let word = format!("T_{}", name.index());
        self.words.insert(self.interner.intern(&word), name);
        word
    }

    /// A function that says whether all of a `ty` is what the types say. `None`: it always is.
    fn valid(&mut self, ty: &TypeExpr) -> Option<String> {
        if !mentions(ty, &self.conditional) {
            return None;
        }
        let made = self.valid.len();
        let name = self.valid.entry(ty.text(self.interner)).or_insert_with(|| {
            let name = format!("{VALID}{made}");
            self.todo.push((name.clone(), ty.clone()));
            name
        });
        Some(name.clone())
    }

    fn refined_type(&mut self, name: SymId, refinement: &Refinement) -> SymId {
        let word = self.word(name);
        let at = name.index();
        let base = self.interner.intern(&format!("B_{at}"));
        self.types.insert(base, refinement.base.clone());
        let shown = super_core::names::plain(self.interner.resolve(name)).into_owned();
        let written = self.interner.resolve(refinement.written);
        let wrong = crate::text::encode(&format!(" is not a {shown}: `{written}` is false"));
        let _ = write!(
            self.out,
            r#"
{word} = {{
    holds(it_: B_{at}) : bool => C_{at}
    of(value: B_{at}) : {word}! {{
        ensure {word}.holds(value) else {{ fail "{{value}}{wrong}" }}
        value
    }}
    {MUST}(value: B_{at}) : {word} {{
        ensure {word}.holds(value) else {{ panic "{{value}}{wrong}" }}
        value
    }}
    {OPEN}(value) : {word} {{
        known: B_{at} = value
        {word}.{MUST}(known)
    }}
    {MAY}(value: B_{at}?) {{
        known = value or {{ return }}
        _ = {word}.{MUST}(known)
    }}
    {TRY}(value: B_{at}!) {{
        known = value or {{ return }}
        _ = {word}.{MUST}(known)
    }}
}}
"#
        );
        self.interner.intern(&format!("C_{at}"))
    }

    fn valid_function(&mut self, module: &Module, name: &str, ty: &TypeExpr) {
        let at = format!("V_{name}");
        self.types.insert(self.interner.intern(&at), ty.clone());
        let mut body = String::new();
        let ask = |check: Option<String>, value: &str, body: &mut String| {
            if let Some(check) = check {
                let _ = writeln!(body, "    ensure {check}({value}) else {{ return false }}");
            }
        };
        match ty {
            TypeExpr::Optional(inner, _) => {
                body.push_str("    known = v or { return true }\n");
                ask(self.valid(inner), "known", &mut body);
            }
            TypeExpr::List(inner, _) => {
                body.push_str("    for v {\n");
                ask(self.valid(inner), "it", &mut body);
                body.push_str("    }\n");
            }
            TypeExpr::Map(_, inner, _) => {
                body.push_str("    for key in v {\n");
                ask(self.valid(inner), "v[key]", &mut body);
                body.push_str("    }\n");
            }
            _ => {
                let own = type_name(ty).expect("a type with a condition in it has a name");
                if self.refined.contains(&own) {
                    let _ = writeln!(body, "    return {}.holds(v)", self.word(own));
                }
                for item in &module.items {
                    match item {
                        Item::Struct(s) if s.name == own => {
                            for field in &s.fields {
                                let label = self.interner.resolve(field.name).to_owned();
                                ask(self.valid(&field.ty), &format!("v.{label}"), &mut body);
                            }
                        }
                        Item::Sum(s) if s.name == own => self.valid_cases(s, &mut body),
                        _ => {}
                    }
                }
            }
        }
        let end = if body.trim_start().starts_with("return") {
            ""
        } else {
            "    true\n"
        };
        let _ = write!(self.out, "\n{name}(v: {at}) : bool {{\n{body}{end}}}\n");
    }

    fn valid_cases(&mut self, s: &SumDef, body: &mut String) {
        let ty = self.word(s.name);
        body.push_str("    when v {\n");
        for variant in &s.variants {
            let mut names = Vec::new();
            let mut parts = Vec::new();
            for (field, field_ty) in &variant.fields {
                if let Some(check) = self.valid(field_ty) {
                    let part = format!("f{}", names.len());
                    names.push(format!("{}: {part}", self.interner.resolve(*field)));
                    parts.push(format!("{check}({part})"));
                }
            }
            if !parts.is_empty() {
                let case = self.interner.resolve(variant.name);
                let (names, parts) = (names.join(", "), parts.join(" && "));
                let _ = writeln!(
                    body,
                    "        {ty}.{case} {{ {names} }} => {{ ensure {parts} else {{ return false }} }}"
                );
            }
        }
        body.push_str("        else => {}\n    }\n");
    }
}

/// Adds the functions of the types. Returns, for every law, the function that looks at each of
/// its parameters.
fn add_functions(
    module: &mut Module,
    refined: &HashSet<SymId>,
    interner: &mut Interner,
    diagnostics: &mut Diagnostics,
) -> Vec<Vec<Option<SymId>>> {
    let mut writer = Writer {
        out: String::new(),
        interner,
        words: HashMap::new(),
        types: HashMap::new(),
        valid: HashMap::new(),
        todo: Vec::new(),
        conditional: conditional_types(module, refined),
        refined,
    };
    let mut conditions = HashMap::new();
    let mut laws = Vec::new();
    for item in &module.items {
        match item {
            Item::Struct(s) => {
                if let Some(refinement) = &s.refinement {
                    let condition = writer.refined_type(s.name, refinement);
                    conditions.insert(condition, refinement.cond.clone());
                }
            }
            Item::Function(f) if f.is_law() || f.is_proof() => {
                let checks = f.params.iter().map(|p| {
                    let check = writer.valid(&p.ty)?;
                    Some(writer.interner.intern(&check))
                });
                laws.push(checks.collect());
            }
            _ => {}
        }
    }
    while let Some((name, ty)) = writer.todo.pop() {
        writer.valid_function(module, &name, &ty);
    }
    let Writer {
        out,
        interner,
        words,
        types,
        ..
    } = writer;
    let mut tokens = Lexer::new(&out, interner, diagnostics)
        .with_file(Span::GENERATED_FILE)
        .tokenize();
    for token in &mut tokens {
        if let Some(name) = token.sym.and_then(|sym| words.get(&sym)) {
            token.sym = Some(*name);
        }
    }
    let mut generated = Parser::new(&tokens, &out, interner, diagnostics).parse_module();
    let mut fill = Fill {
        types,
        conditions,
        written: interner.intern("it_"),
        it: interner.intern("it"),
    };
    let mut methods = HashMap::new();
    for mut item in generated.items.drain(..) {
        remark_item(&mut Remark(MARK), &mut item);
        walk_item(&mut fill, &mut item);
        match item {
            Item::Struct(s) => _ = methods.insert(s.name, s.methods),
            item => module.items.push(item),
        }
    }
    for item in &mut module.items {
        if let Item::Struct(s) = item
            && s.refinement.is_some()
        {
            s.methods = methods.remove(&s.name).unwrap_or_default();
            for method in &mut s.methods {
                method.exported = s.exported;
            }
        }
    }
    laws
}

/// Puts the base type and the condition where the generated text has a word for them.
struct Fill {
    types: HashMap<SymId, TypeExpr>,
    conditions: HashMap<SymId, Expr>,
    written: SymId,
    it: SymId,
}

impl Rewrite for Fill {
    fn ty(&mut self, ty: &mut TypeExpr) {
        match ty {
            TypeExpr::Named(name, _) if self.types.contains_key(name) => {
                *ty = self.types[name].clone();
            }
            ty => walk_type(self, ty),
        }
    }

    fn expr(&mut self, expr: &mut Expr) {
        match expr {
            Expr::Ident(name, _) if self.conditions.contains_key(name) => {
                *expr = self.conditions[name].clone();
            }
            expr => walk_expr(self, expr),
        }
    }

    fn binder(&mut self, name: &mut SymId) {
        if *name == self.written {
            *name = self.it;
        }
    }
}

/// Every function checks what it gets, so it does not matter who calls it: other code in
/// Super, a program in another language, or a call through a value.
struct Entries {
    must: SymId,
    may: SymId,
    attempt: SymId,
    refined: HashSet<SymId>,
    made: u32,
}

impl Entries {
    fn at(&mut self, span: Span) -> Span {
        self.made = self.made.wrapping_add(1).max(1);
        span.with_expansion_mark(self.made ^ MARK.rotate_right(3) & !OF_CONTRACT)
    }

    fn check(&mut self, params: &[Param], body: &mut FnBody) {
        let mut checks = Vec::new();
        for param in params {
            let (ty, method) = match &param.ty {
                TypeExpr::Optional(inner, _) => (type_name(inner), self.may),
                TypeExpr::Error(inner, _) => (type_name(inner), self.attempt),
                ty => (type_name(ty), self.must),
            };
            if let Some(ty) = ty.filter(|ty| self.refined.contains(ty)) {
                checks.push(Stmt::Expr(Expr::Pipeline {
                    base: Box::new(Expr::Ident(ty, self.at(param.span))),
                    method,
                    free: None,
                    args: vec![Expr::Ident(param.name, self.at(param.span))],
                    span: self.at(param.span),
                }));
            }
        }
        self.prepend(checks, body);
    }

    /// What a law says holds for the values that its parameters can have.
    fn assume(&mut self, law: &mut Function, valid: Vec<Option<SymId>>) {
        let mut given = Vec::new();
        for (param, valid) in law.params.iter().zip(valid) {
            let Some(valid) = valid else { continue };
            let span = param.span;
            given.push(Stmt::Ensure {
                cond: Expr::Call {
                    callee: Box::new(Expr::Ident(valid, self.at(span))),
                    args: vec![Expr::Ident(param.name, self.at(span))],
                    punning: false,
                    span: self.at(span),
                },
                else_block: Block {
                    stmts: vec![Stmt::Return(None, self.at(span))],
                    span: self.at(span),
                },
                span: self.at(span),
            });
        }
        self.prepend(given, &mut law.body);
    }

    fn prepend(&mut self, mut stmts: Vec<Stmt>, body: &mut FnBody) {
        if stmts.is_empty() {
            return;
        }
        match body {
            FnBody::Block(block) => {
                stmts.append(&mut block.stmts);
                block.stmts = stmts;
            }
            FnBody::Expr(value) => {
                let span = value.span();
                let value = std::mem::replace(value, Expr::None(span));
                stmts.push(Stmt::Expr(value));
                *body = FnBody::Expr(Expr::Block(Block {
                    stmts,
                    span: self.at(span),
                }));
            }
        }
    }
}

impl Rewrite for Entries {
    fn expr(&mut self, expr: &mut Expr) {
        if let Expr::Lambda { params, body, .. } = expr {
            self.check(params, body);
        }
        walk_expr(self, expr);
    }
}

/// The plain type in place of every type with a condition: what the program is made of.
pub(crate) fn erase(module: &mut Module) {
    let mut bases = HashMap::new();
    for item in &module.items {
        if let Item::Struct(s) = item
            && let Some(refinement) = &s.refinement
        {
            bases.insert(s.name, refinement.base.clone());
        }
    }
    if bases.is_empty() {
        return;
    }
    struct Plain(HashMap<SymId, TypeExpr>);
    impl Rewrite for Plain {
        fn ty(&mut self, ty: &mut TypeExpr) {
            // One may stand on another. The checker has reported those that go in circles.
            for _ in 0..=self.0.len() {
                match type_name(ty).and_then(|name| self.0.get(&name)) {
                    Some(base) => *ty = base.clone(),
                    None => break,
                }
            }
            walk_type(self, ty);
        }
    }
    let mut plain = Plain(bases);
    for item in &mut module.items {
        walk_item(&mut plain, item);
    }
}

/// A value that is known while the program is compiled.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Constant {
    Int(i64),
    Float(f64),
    Bool(bool),
    Text(String),
}

/// The value of `expr`, where `it` is `it`. `None`: that shows only when the program runs.
pub(crate) fn constant(expr: &Expr, it: Option<&Constant>, names: &Interner) -> Option<Constant> {
    use Constant::{Bool, Float, Int, Text};
    let value = |expr: &Expr| constant(expr, it, names);
    Some(match expr {
        Expr::It(_) => it?.clone(),
        Expr::Int(n, _) => Int(*n),
        Expr::Float(x, _) => Float(*x),
        Expr::Bool(b, _) => Bool(*b),
        Expr::String(text, _) => Text(crate::text::value(*text, names)),
        Expr::Unary { op, expr, .. } => match (op, value(expr)?) {
            (UnOp::Neg, Int(n)) => Int(n.checked_neg()?),
            (UnOp::Neg, Float(x)) => Float(-x),
            (UnOp::Not, Bool(b)) => Bool(!b),
            _ => return None,
        },
        Expr::Binary {
            op: op @ (BinOp::And | BinOp::Or),
            left,
            right,
            ..
        } => match (op, value(left)?) {
            (BinOp::And, Bool(true)) | (BinOp::Or, Bool(false)) => value(right)?,
            (_, decided @ Bool(_)) => decided,
            _ => return None,
        },
        Expr::Binary {
            op, left, right, ..
        } => {
            let order = match (value(left)?, value(right)?) {
                (Int(a), Int(b)) => match op {
                    BinOp::Add => return a.checked_add(b).map(Int),
                    BinOp::Sub => return a.checked_sub(b).map(Int),
                    BinOp::Mul => return a.checked_mul(b).map(Int),
                    BinOp::Rem if a >= 0 && b > 0 => return Some(Int(a % b)),
                    _ => Some(a.cmp(&b)),
                },
                (Float(a), Float(b)) => a.partial_cmp(&b),
                (Bool(a), Bool(b)) => Some(a.cmp(&b)),
                (Text(a), Text(b)) if matches!(op, BinOp::Eq | BinOp::Ne) => Some(a.cmp(&b)),
                _ => return None,
            };
            Bool(match op {
                BinOp::Eq => order.is_some_and(|o| o.is_eq()),
                BinOp::Ne => !order.is_some_and(|o| o.is_eq()),
                BinOp::Lt => order.is_some_and(|o| o.is_lt()),
                BinOp::Le => order.is_some_and(|o| o.is_le()),
                BinOp::Gt => order.is_some_and(|o| o.is_gt()),
                BinOp::Ge => order.is_some_and(|o| o.is_ge()),
                _ => return None,
            })
        }
        _ => return None,
    })
}
