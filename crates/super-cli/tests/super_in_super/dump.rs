//! The tree of the Rust front end, written like `examples/43_super_in_super/src/dump.sr` writes
//! the tree of the front end in Super.

use std::fmt::Write;
use super_core::{Interner, Span, SymId};
use super_frontend::ast::*;

pub fn dump(module: &Module, source: &str, names: &Interner) -> String {
    let mut dump = Dump {
        out: String::new(),
        depth: 0,
        source,
        names,
    };
    dump.module(module);
    dump.out
}

struct Dump<'a> {
    out: String,
    depth: usize,
    source: &'a str,
    names: &'a Interner,
}

fn plus(exported: bool) -> &'static str {
    if exported { "+" } else { "" }
}

fn on_one_line(text: &str) -> String {
    text.replace('\n', "\\n")
}

impl Dump<'_> {
    fn name(&self, sym: SymId) -> String {
        self.names.resolve(sym).to_owned()
    }

    fn or_dash(&self, sym: Option<SymId>) -> String {
        sym.map_or_else(|| "-".to_owned(), |sym| self.name(sym))
    }

    fn list(&self, names: &[SymId], between: &str) -> String {
        let names: Vec<_> = names.iter().map(|name| self.name(*name)).collect();
        names.join(between)
    }

    fn line(&mut self, what: &str, span: Span) {
        let margin = " ".repeat(self.depth);
        writeln!(self.out, "{margin}{what} {}..{}", span.lo.0, span.hi.0).unwrap();
    }

    fn label(&mut self, what: &str) {
        let margin = " ".repeat(self.depth);
        writeln!(self.out, "{margin}{what}").unwrap();
    }

    fn nested(&mut self, inside: impl FnOnce(&mut Self)) {
        self.depth += 1;
        inside(self);
        self.depth -= 1;
    }

    fn docs(&mut self, docs: SymId) {
        let docs = self.name(docs);
        if !docs.is_empty() {
            self.label(&format!("Docs {}", on_one_line(&docs)));
        }
    }

    fn attrs(&mut self, attrs: &[MetaAttr]) {
        for attr in attrs {
            let raw = on_one_line(&self.name(attr.raw));
            self.line(&format!("Attribute {raw}"), attr.span);
        }
    }

    fn module(&mut self, module: &Module) {
        self.line("Module", module.span);
        self.nested(|d| {
            d.docs(module.docs);
            for item in &module.items {
                d.item(item);
            }
        });
    }

    fn item(&mut self, item: &Item) {
        match item {
            Item::Use(item) => {
                let path = self.list(&item.path, ".");
                let mut what = format!("Use {}{path}", plus(item.exported));
                if let Some(chosen) = &item.selectors {
                    let names = chosen.iter().map(|name| {
                        let hash = if item.macros.contains(name) { "#" } else { "" };
                        format!("{hash}{}", self.names.resolve(*name))
                    });
                    let names: Vec<String> = names.collect();
                    write!(what, " {{{}}}", names.join(", ")).unwrap();
                }
                what += &self.pairs(&item.renames);
                write!(what, " as {}", self.or_dash(item.alias)).unwrap();
                self.line(&what, item.span);
                self.nested(|d| d.docs(item.docs));
            }
            Item::Binding(b) => match self.names.resolve(b.name) {
                "__cfg_guard" | "__meta_inline" => {
                    self.line("Note", b.span);
                    self.nested(|d| d.attrs(&b.attrs));
                }
                "__comptime_stmt" => self.binding("Code", b, ""),
                name => self.binding("Bind", b, name),
            },
            Item::Struct(s) if let Some(refinement) = &s.refinement => {
                let name = self.name(s.name);
                self.line(&format!("Conditional {}{name}", plus(s.exported)), s.span);
                self.nested(|d| {
                    d.docs(s.docs);
                    d.ty(&refinement.base);
                    d.expr(&refinement.cond);
                });
            }
            Item::Struct(s) | Item::Extend(s) => {
                let name = self.name(s.name);
                let what = match item {
                    Item::Extend(_) => format!("Extend {name}"),
                    _ => format!("Struct {}{name}", plus(s.exported)),
                };
                self.line(&what, s.span);
                self.nested(|d| {
                    d.docs(s.docs);
                    d.generics(&s.generics);
                    d.traits(&s.traits, &s.trait_args);
                    d.members(&s.members);
                    for field in &s.fields {
                        let private = if field.private { "-" } else { "" };
                        let name = d.name(field.name);
                        d.line(&format!("FieldType {private}{name}"), field.span);
                        d.nested(|d| {
                            d.docs(field.docs);
                            d.ty(&field.ty);
                            field.default.iter().for_each(|value| d.expr(value));
                        });
                    }
                    s.methods.iter().for_each(|method| d.function(method));
                });
            }
            Item::Sum(s) => {
                let name = self.name(s.name);
                self.line(&format!("Sum {}{name}", plus(s.exported)), s.span);
                self.nested(|d| {
                    d.docs(s.docs);
                    d.generics(&s.generics);
                    d.traits(&s.traits, &s.trait_args);
                    d.members(&s.members);
                    for case in &s.variants {
                        d.line(&format!("CaseType {}", d.name(case.name)), case.span);
                        d.nested(|d| {
                            d.docs(case.docs);
                            for (name, ty) in &case.fields {
                                d.label(&format!("Named {}", d.name(*name)));
                                d.ty(ty);
                            }
                        });
                    }
                    s.methods.iter().for_each(|method| d.function(method));
                });
            }
            Item::Function(function) => self.function(function),
            Item::State(state) => {
                self.line(&format!("State {}", self.name(state.name)), state.span);
                self.nested(|d| {
                    d.docs(state.docs);
                    state.ty.iter().for_each(|ty| d.ty(ty));
                    d.expr(&state.value);
                });
            }
            Item::Test(test) => {
                let name = on_one_line(&self.name(test.name));
                self.line(&format!("Test {name}"), test.span);
                self.nested(|d| {
                    d.docs(test.docs);
                    d.block(&test.body);
                });
            }
            Item::Trait(t) => {
                let name = self.name(t.name);
                self.line(&format!("Trait {}{name}", plus(t.exported)), t.span);
                self.nested(|d| {
                    d.docs(t.docs);
                    d.generics(&t.generics);
                    d.members(&t.members);
                    for method in &t.methods {
                        d.line(&format!("Signature {}", d.name(method.name)), method.span);
                        d.nested(|d| {
                            d.docs(method.docs);
                            d.attrs(&method.attrs);
                            d.params(&method.params);
                            method.ret.iter().for_each(|ty| d.ty(ty));
                            method.body.iter().for_each(|body| d.body(body));
                        });
                    }
                });
            }
            Item::Macro(m) => {
                let name = self.name(m.name);
                self.line(&format!("Macro {}{name}", plus(m.exported)), m.span);
                self.nested(|d| {
                    d.docs(m.docs);
                    for rule in &m.rules {
                        d.line("Rule", rule.span);
                        d.nested(|d| {
                            d.tokens(&rule.pattern);
                            d.tokens(&rule.template);
                        });
                    }
                });
            }
        }
    }

    fn generics(&mut self, params: &[TypeParam]) {
        for param in params {
            let mut what = format!("Generic {}", self.name(param.name));
            if !param.bounds.is_empty() {
                write!(what, ": {}", self.list(&param.bounds, " + ")).unwrap();
            }
            self.line(&what, param.span);
            self.given(&param.args);
        }
    }

    fn members(&mut self, members: &[Member]) {
        for member in members {
            let mut what = format!("Own {}", self.name(member.name));
            if let MemberKind::Type { bounds, .. } = &member.kind {
                what += " type";
                if !bounds.is_empty() {
                    write!(what, " + {}", self.list(bounds, " + ")).unwrap();
                }
            }
            self.line(&what, member.span);
            self.nested(|d| {
                d.docs(member.docs);
                match &member.kind {
                    MemberKind::Type { args, value, .. } => {
                        d.given(args);
                        value.iter().for_each(|ty| d.ty(ty));
                    }
                    MemberKind::Const { ty, value } => {
                        ty.iter().for_each(|ty| d.ty(ty));
                        value.iter().for_each(|value| d.expr(value));
                    }
                }
            });
        }
    }

    fn types(&self, types: &[TypeExpr]) -> String {
        let types: Vec<_> = types.iter().map(|ty| ty.text(self.names)).collect();
        types.join(", ")
    }

    fn traits(&mut self, traits: &[SymId], given: &[TraitArgs]) {
        if !traits.is_empty() {
            self.label(&format!("Traits {}", self.list(traits, ", ")));
        }
        self.given(given);
    }

    fn given(&mut self, given: &[TraitArgs]) {
        for given in given {
            let what = format!("Given {} {}", given.at, self.types(&given.args));
            self.line(&what, given.span);
        }
    }

    fn pairs(&self, pairs: &[(SymId, SymId)]) -> String {
        let text = |(a, b): &(SymId, SymId)| format!(" {}={}", self.name(*a), self.name(*b));
        pairs.iter().map(text).collect()
    }

    fn binding(&mut self, what: &str, b: &Binding, name: &str) {
        let comptime = if b.comptime { "#" } else { "" };
        let what = format!("{what} {}{comptime}{name}", plus(b.exported));
        self.line(&what, b.span);
        self.nested(|d| {
            d.docs(b.docs);
            d.attrs(&b.attrs);
            b.ty.iter().for_each(|ty| d.ty(ty));
            d.expr(&b.value);
        });
    }

    fn function(&mut self, f: &Function) {
        let owner = f.owner.map_or(String::new(), |o| self.name(o) + ".");
        let what = format!("Fn {}{owner}{}", plus(f.exported), self.name(f.name));
        self.line(&what, f.span);
        self.nested(|d| {
            d.docs(f.docs);
            d.generics(&f.generics);
            d.attrs(&f.attrs);
            d.params(&f.params);
            f.ret.iter().for_each(|ty| d.ty(ty));
            d.body(&f.body);
        });
    }

    fn params(&mut self, params: &[Param]) {
        for param in params {
            let comptime = if param.comptime { "#" } else { "" };
            let changes = if param.mutable { "@" } else { "" };
            let name = self.name(param.name);
            self.line(&format!("Param {comptime}{changes}{name}"), param.span);
            self.nested(|d| d.ty(&param.ty));
        }
    }

    fn body(&mut self, body: &FnBody) {
        match body {
            FnBody::Expr(value) => self.expr(value),
            FnBody::Block(block) => self.block(block),
        }
    }

    fn tokens(&mut self, stream: &TokenStream) {
        let place = |t: &super_frontend::token::Token| format!("{}..{}", t.span.lo.0, t.span.hi.0);
        let places: Vec<_> = stream.tokens.iter().map(place).collect();
        self.label(&format!("Tokens {}", places.join(" ")));
    }

    fn ty(&mut self, ty: &TypeExpr) {
        self.line(&format!("Type {}", ty.text(self.names)), ty.span());
    }

    fn block(&mut self, block: &Block) {
        self.line("Block", block.span);
        self.nested(|d| block.stmts.iter().for_each(|stmt| d.stmt(stmt)));
    }

    fn stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Expr(value) => self.expr(value),
            Stmt::Binding(b) => {
                let name = self.name(b.name);
                self.binding("Bind", b, &name);
            }
            Stmt::Destructure {
                fields,
                value,
                span,
            } => {
                self.line(&format!("Unpack{}", self.pairs(fields)), *span);
                self.nested(|d| d.expr(value));
            }
            Stmt::Return(value, span) => {
                self.line("Return", *span);
                self.nested(|d| value.iter().for_each(|value| d.expr(value)));
            }
            Stmt::Ensure {
                cond,
                else_block,
                span,
            } => {
                self.line("Ensure", *span);
                self.nested(|d| {
                    d.expr(cond);
                    d.block(else_block);
                });
            }
            Stmt::Each {
                mutable,
                parallel,
                iter,
                bindings,
                body,
                span,
                attrs,
            } => {
                let mut what = "For".to_owned();
                what += if *mutable { " @" } else { "" };
                what += if *parallel { " par" } else { "" };
                for b in bindings {
                    let changes = if b.mutable { "@" } else { "" };
                    let component = if b.component { "()" } else { "" };
                    let (name, of) = (self.name(b.name), self.or_dash(b.ty));
                    write!(what, " {changes}{component}{name}:{of}").unwrap();
                }
                self.line(&what, *span);
                self.nested(|d| {
                    d.attrs(attrs);
                    d.expr(iter);
                    d.block(body);
                });
            }
            Stmt::While { cond, body, span } => {
                self.line("While", *span);
                self.nested(|d| {
                    d.expr(cond);
                    d.block(body);
                });
            }
            Stmt::Loop { body, span } => {
                self.line("Loop", *span);
                self.nested(|d| d.block(body));
            }
            Stmt::Break(span) => self.line("Break", *span),
            Stmt::Continue(span) => self.line("Continue", *span),
            Stmt::MultiAssign {
                targets,
                values,
                span,
            } => {
                self.line("AssignAll", *span);
                self.nested(|d| targets.iter().chain(values).for_each(|e| d.expr(e)));
            }
            Stmt::Guarded { stmt, cond, span } => {
                self.line("Guarded", *span);
                self.nested(|d| {
                    d.stmt(stmt);
                    d.expr(cond);
                });
            }
            Stmt::When {
                subjects,
                arms,
                span,
            } => {
                self.line("When", *span);
                self.nested(|d| {
                    subjects.iter().for_each(|subject| d.expr(subject));
                    for arm in arms {
                        d.line("Arm", arm.span);
                        d.nested(|d| {
                            d.pattern(&arm.pattern);
                            d.expr(&arm.body);
                        });
                    }
                });
            }
            Stmt::Scope { body, span } => {
                self.line("Scope", *span);
                self.nested(|d| d.block(body));
            }
            Stmt::Fail(message, span) => {
                self.line("Fail", *span);
                self.nested(|d| d.expr(message));
            }
            Stmt::Panic(message, span) => {
                self.line("Panic", *span);
                self.nested(|d| message.iter().for_each(|message| d.expr(message)));
            }
            Stmt::Claim {
                claim, value, span, ..
            } => {
                self.line(
                    match claim {
                        Claim::Invariant => "Invariant",
                        Claim::Decreases => "Decreases",
                    },
                    *span,
                );
                self.nested(|d| d.expr(value));
            }
            Stmt::Comptime(ComptimeStmt::Block(body, span)) => {
                self.line("ComptimeBlock", *span);
                self.nested(|d| d.block(body));
            }
            Stmt::Comptime(ComptimeStmt::If {
                cond,
                then_block,
                else_block,
                span,
            }) => self.comptime_if(cond, then_block, else_block.as_ref(), *span),
            Stmt::Comptime(ComptimeStmt::Each {
                name,
                iter,
                body,
                span,
            }) => self.comptime_for(*name, iter, body, *span),
        }
    }

    fn comptime_if(&mut self, cond: &Expr, yes: &Block, no: Option<&Block>, span: Span) {
        self.line("ComptimeIf", span);
        self.nested(|d| {
            d.expr(cond);
            d.block(yes);
            no.iter().for_each(|block| d.block(block));
        });
    }

    fn comptime_for(&mut self, name: SymId, items: &Expr, body: &Block, span: Span) {
        self.line(&format!("ComptimeFor {}", self.name(name)), span);
        self.nested(|d| {
            d.expr(items);
            d.block(body);
        });
    }

    fn pattern(&mut self, pattern: &WhenPattern) {
        match pattern {
            WhenPattern::Else => self.label("Else"),
            WhenPattern::Expr(value) => self.expr(value),
            WhenPattern::After(delay) => {
                self.label("After");
                self.expr(delay);
            }
            WhenPattern::VariantBind {
                sum,
                args,
                variant,
                fields,
                span,
            } => {
                let (mut sum, case) = (self.name(*sum), self.name(*variant));
                if !args.is_empty() {
                    write!(sum, "[{}]", self.types(args)).unwrap();
                }
                self.line(&format!("Open {sum}.{case}{}", self.pairs(fields)), *span);
            }
            WhenPattern::Tuple { elems, span } => {
                self.line("Tuple", *span);
                self.nested(|d| elems.iter().for_each(|elem| d.pattern(elem)));
            }
        }
    }

    fn fields(&mut self, fields: &[RecordField], placed: bool) {
        for field in fields {
            let what = format!("Set {}", self.or_dash(field.name));
            if placed {
                self.line(&what, field.span);
            } else {
                self.label(&what);
            }
            self.expr(&field.value);
        }
    }

    fn expr(&mut self, expr: &Expr) {
        let what = match expr {
            Expr::Ident(name, _) => format!("Name {}", self.name(*name)),
            Expr::Int(value, _) => format!("Int {value}"),
            Expr::Float(_, span) => {
                let text = &self.source[span.lo.as_usize()..span.hi.as_usize()];
                format!("Float {text}")
            }
            Expr::Bool(value, _) => format!("Bool {value}"),
            Expr::String(raw, _) => format!("Text {}", on_one_line(&self.name(*raw))),
            Expr::Text(..) => "Joined".to_owned(),
            Expr::None(_) => "Absent".to_owned(),
            Expr::Binary { op, .. } => format!("Binary {}", sign(*op)),
            Expr::Unary { op, .. } => {
                let op = match op {
                    UnOp::Neg => "-",
                    UnOp::Not => "!",
                    UnOp::BitNot => "~",
                    UnOp::Look => "look",
                    UnOp::MutRef => "@",
                };
                format!("Unary {op}")
            }
            Expr::Call { punning: true, .. } => "Call .".to_owned(),
            Expr::Call { .. } => "Call".to_owned(),
            Expr::Slice { .. } => "Slice".to_owned(),
            Expr::Field { field, .. } => format!("Field {}", self.name(*field)),
            Expr::Index { .. } => "Index".to_owned(),
            Expr::Assign { op, .. } => {
                format!("Assign {}=", op.combines().map_or("", sign))
            }
            Expr::Array(..) => "Array".to_owned(),
            Expr::ArrayRepeat { .. } => "Repeat".to_owned(),
            Expr::Ternary { .. } => "Choice".to_owned(),
            Expr::Map(..) => "Map".to_owned(),
            Expr::Record(..) => "Record".to_owned(),
            Expr::StructLit { module, name, .. } => {
                let (module, name) = (self.or_dash(*module), self.or_dash(*name));
                format!("Struct {module}.{name}")
            }
            Expr::InferredStruct { .. } => "Inferred".to_owned(),
            Expr::Range { .. } => "Range".to_owned(),
            Expr::If { .. } => "If".to_owned(),
            Expr::Block(_) => "Do".to_owned(),
            Expr::Or { .. } => "Or".to_owned(),
            Expr::OrErr { .. } => "OrErr".to_owned(),
            Expr::Await(..) => "Await".to_owned(),
            Expr::Spawn { .. } => "Spawn".to_owned(),
            Expr::Chan { .. } => "Chan".to_owned(),
            Expr::Shared { .. } => "Shared".to_owned(),
            Expr::Duration { unit, .. } => {
                let unit = match unit {
                    DurationUnit::Ms => "ms",
                    DurationUnit::Us => "us",
                    DurationUnit::S => "s",
                    DurationUnit::Ns => "ns",
                };
                format!("Duration {unit}")
            }
            Expr::Pipeline { method, .. } => format!("Method {}", self.name(*method)),
            Expr::Embed { path, .. } => format!("Embed {}", self.name(*path)),
            Expr::It(_) => "It".to_owned(),
            Expr::IndexIdent(_) => "Position".to_owned(),
            Expr::ErrIdent(_) => "Problem".to_owned(),
            Expr::NamedVariant { sum, variant, .. } => {
                format!("Case {}.{}", self.name(*sum), self.name(*variant))
            }
            Expr::Applied { .. } => "Applied".to_owned(),
            Expr::Quote { .. } => "Quote".to_owned(),
            Expr::Splice { .. } => "Splice".to_owned(),
            Expr::ComptimeBlock { .. } => "ComptimeBlock".to_owned(),
            Expr::ComptimeIf {
                cond,
                then_block,
                else_block,
                span,
            } => return self.comptime_if(cond, then_block, else_block.as_ref(), *span),
            Expr::ComptimeEach {
                name,
                iter,
                body,
                span,
            } => return self.comptime_for(*name, iter, body, *span),
            Expr::ComptimeField { .. } => "ComptimeField".to_owned(),
            Expr::Lambda { .. } => "Lambda".to_owned(),
            Expr::Panic { .. } => "Panic".to_owned(),
            Expr::MacroCall(call) => {
                let open = match call.delim {
                    MacroDelim::Paren => "(",
                    MacroDelim::Brace => "{",
                    MacroDelim::Bare => "",
                };
                format!("Macro {}{open}", self.name(call.name))
            }
            Expr::ComptimeRef { .. } | Expr::GoalType(_) => unreachable!("not made by the parser"),
        };
        self.line(&what, expr.span());
        self.nested(|d| d.parts(expr));
    }

    fn parts(&mut self, expr: &Expr) {
        match expr {
            Expr::Text(parts, _) | Expr::Array(parts, _) => {
                parts.iter().for_each(|part| self.expr(part));
            }
            Expr::Binary { left, right, .. } | Expr::Or { left, right, .. } => {
                self.expr(left);
                self.expr(right);
            }
            Expr::Unary { expr: value, .. }
            | Expr::Await(value, _)
            | Expr::Spawn { body: value, .. }
            | Expr::Shared { value, .. }
            | Expr::Duration { value, .. }
            | Expr::Quote { body: value, .. }
            | Expr::Splice { code: value, .. }
            | Expr::Field { base: value, .. } => self.expr(value),
            Expr::Call {
                callee: first,
                args,
                ..
            }
            | Expr::Pipeline {
                base: first, args, ..
            } => {
                self.expr(first);
                args.iter().for_each(|arg| self.expr(arg));
            }
            Expr::Slice {
                base, start, end, ..
            } => [base, start, end].into_iter().for_each(|e| self.expr(e)),
            Expr::Index { base, index, .. } => {
                self.expr(base);
                self.expr(index);
            }
            Expr::Assign { target, value, .. } => {
                self.expr(target);
                self.expr(value);
            }
            Expr::ArrayRepeat { value, len, .. } => {
                self.expr(value);
                self.expr(len);
            }
            Expr::Ternary {
                cond,
                then_expr,
                else_expr,
                ..
            } => {
                self.expr(cond);
                self.expr(then_expr);
                self.expr(else_expr);
            }
            Expr::Map(entries, _) => {
                for entry in entries {
                    match &entry.key {
                        MapKey::Ident(name) => self.label(&format!("Key {}", self.name(*name))),
                        MapKey::String(name) => {
                            let name = on_one_line(&self.name(*name));
                            self.label(&format!("Quoted {name}"));
                        }
                        MapKey::Expr(key) => self.expr(key),
                    }
                    self.expr(&entry.value);
                }
            }
            Expr::Record(fields, _) => self.fields(fields, false),
            Expr::StructLit { fields, .. } | Expr::InferredStruct { fields, .. } => {
                self.fields(fields, true);
            }
            Expr::Range { start, end, .. } => {
                self.expr(start);
                self.expr(end);
            }
            Expr::If {
                cond,
                then_block,
                else_block,
                ..
            } => {
                self.expr(cond);
                self.block(then_block);
                else_block.iter().for_each(|block| self.block(block));
            }
            Expr::Block(block) => self.block(block),
            Expr::OrErr { left, body, .. } => {
                self.expr(left);
                self.block(body);
            }
            Expr::Chan {
                elem_ty, capacity, ..
            } => {
                self.ty(elem_ty);
                self.expr(capacity);
            }
            Expr::NamedVariant { args, .. } => args.iter().for_each(|arg| self.expr(arg)),
            Expr::Applied { args, expr, .. } => {
                args.iter().for_each(|ty| self.ty(ty));
                self.expr(expr);
            }
            Expr::ComptimeBlock { body, .. } => self.block(body),
            Expr::ComptimeField { base, field, .. } => {
                self.expr(base);
                self.expr(field);
            }
            Expr::Lambda {
                params, ret, body, ..
            } => {
                self.params(params);
                ret.iter().for_each(|ty| self.ty(ty));
                self.body(body);
            }
            Expr::Panic { message, .. } => message.iter().for_each(|m| self.expr(m)),
            Expr::MacroCall(call) if call.delim != MacroDelim::Bare => self.tokens(&call.input),
            _ => {}
        }
    }
}

fn sign(op: BinOp) -> &'static str {
    match op {
        BinOp::Add => "+",
        BinOp::Sub => "-",
        BinOp::Mul => "*",
        BinOp::Div => "/",
        BinOp::Rem => "%",
        BinOp::Eq => "==",
        BinOp::Ne => "!=",
        BinOp::Lt => "<",
        BinOp::Le => "<=",
        BinOp::Gt => ">",
        BinOp::Ge => ">=",
        BinOp::And => "&&",
        BinOp::Or => "||",
        BinOp::BitAnd => "&",
        BinOp::BitOr => "|",
        BinOp::BitXor => "^",
        BinOp::Shl => "<<",
        BinOp::Shr => ">>",
        BinOp::UShr => ">>>",
    }
}
