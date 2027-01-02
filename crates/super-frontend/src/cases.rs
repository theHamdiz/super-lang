//! Tests with parameters: `test "…" (xs: [i64], user: User) { … }`.
//!
//! The parser leaves the parameters as the first statements of the block, without a value. Here
//! the test becomes a call of `__check` in `stdlib/diag/cases.sr`, which runs the block with many
//! values, and this pass writes the function that makes them:
//!
//! ```text
//! __Values_0 = {
//!     xs: [i64]
//!     user: User
//! }
//! __made_0(from: Choices) : Made {
//!     by = from
//!     a0 = __any_0(@by)
//!     a1 = __any_User(@by)
//!     Made{values: __Values_0{xs: a0, user: a1}, by}
//! }
//! ```
//!
//! These are ordinary Super code, so every backend tries the same values.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::Write;

use super_core::names::plain;
use super_core::{DiagnosticKind, Diagnostics, Interner, Span, SymId};

use crate::ast::*;
use crate::lexer::Lexer;
use crate::parser::Parser;
use crate::walk::{Rewrite, walk_expr, walk_stmt};

const PREFIX: &str = "__any_";
/// The struct with the parameters of a test.
const VALUES: &str = "__Values_";
/// How often a type with a condition is tried before the test gives up.
const ATTEMPTS: i64 = 600;

pub(crate) fn add_makers(
    module: &mut Module,
    interner: &mut Interner,
    diagnostics: &mut Diagnostics,
) {
    let has_cases = |item: &Item| matches!(item, Item::Test(t) if t.cases > 0);
    if !module.items.iter().any(has_cases) {
        return;
    }
    let Some(library) = Library::find(module, interner) else {
        for item in &mut module.items {
            if let Item::Test(test) = item
                && test.cases > 0
            {
                diagnostics.error_help(
                    DiagnosticKind::Type,
                    test.span,
                    "a test with parameters needs the standard library",
                    "`std.diag.cases` makes their values; is `SUPER_STD` set to the right folder?",
                );
                leave_out(test);
            }
        }
        return;
    };
    let mut writer = Writer {
        module,
        interner,
        out: String::new(),
        todo: Vec::new(),
        spelled: library.words.clone(),
        parts: HashMap::new(),
        added: String::new(),
    };
    let mut made = HashMap::new();
    for (at, item) in module.items.iter().enumerate() {
        let Item::Test(test) = item else { continue };
        if test.cases == 0 {
            continue;
        }
        match writer.values(at, test) {
            Ok(()) => {
                made.insert(at, [format!("__made_{at}"), format!("{VALUES}{at}")]);
            }
            Err(problem) => diagnostics.error_help(
                DiagnosticKind::Type,
                problem.span,
                problem.message,
                problem.help,
            ),
        }
    }
    writer.out.push_str(&writer.added);
    let Writer { out, spelled, .. } = writer;
    let mut tokens = Lexer::new(&out, interner, diagnostics)
        .with_file(Span::GENERATED_FILE)
        .tokenize();
    for token in &mut tokens {
        if let Some(name) = token.sym.and_then(|sym| spelled.get(&sym)) {
            token.sym = Some(*name);
        }
    }
    let mut generated = Parser::new(&tokens, &out, interner, diagnostics).parse_module();
    for (at, item) in module.items.iter_mut().enumerate() {
        let Item::Test(test) = item else { continue };
        if test.cases == 0 {
            continue;
        }
        match made.remove(&at) {
            Some(names) => call(test, &names, library.check, interner),
            None => leave_out(test),
        }
    }
    module.items.append(&mut generated.items);
}

/// What the generated code uses of `std.diag.cases`.
struct Library {
    check: SymId,
    /// The words of the generated text that have another name in this program.
    words: HashMap<SymId, SymId>,
}

impl Library {
    fn find(module: &Module, interner: &mut Interner) -> Option<Self> {
        let called = |name: SymId, text: &str| plain(interner.resolve(name)) == text;
        let choices = module.items.iter().find_map(|item| match item {
            Item::Struct(s) if called(s.name, "Choices") => {
                let mut methods = s.methods.iter();
                methods.any(|m| called(m.name, "__near")).then_some(s)
            }
            _ => None,
        })?;
        let file = choices.span.file_index();
        let made = module.items.iter().find_map(|item| match item {
            Item::Struct(s) if s.span.file_index() == file && called(s.name, "Made") => {
                Some(s.name)
            }
            _ => None,
        })?;
        let check = module.items.iter().find_map(|item| match item {
            Item::Function(f) if f.span.file_index() == file && called(f.name, "__check") => {
                Some(f.name)
            }
            _ => None,
        })?;
        let names = [("Choices", choices.name), ("Made", made)];
        let words = names.map(|(word, name)| (interner.intern(word), name));
        Some(Self {
            check,
            words: words.into(),
        })
    }
}

/// A parameter whose values nobody can make.
struct Problem {
    span: Span,
    message: String,
    help: String,
}

struct Writer<'a> {
    module: &'a Module,
    interner: &'a mut Interner,
    out: String,
    todo: Vec<SymId>,
    /// `Box[i64]` is no word: a word that stands for it in the text, and for its maker.
    spelled: HashMap<SymId, SymId>,
    /// The maker of each list, map and optional type, by the type's text.
    parts: HashMap<String, String>,
    added: String,
}

impl Writer<'_> {
    /// `__made_…`, and the makers of all types in it.
    fn values(&mut self, at: usize, test: &TestBlock) -> Result<(), Problem> {
        let mut body = String::new();
        let mut fields = Vec::new();
        let mut types = String::new();
        for (i, param) in params(test).enumerate() {
            let name = self.interner.resolve(param.name).to_owned();
            let ty = param.ty.as_ref().expect("a type");
            let value = self.any(ty, param.span)?;
            let spelled = self.spell(ty).ok_or_else(|| self.cannot(ty, param.span))?;
            let _ = writeln!(types, "  {name}: {spelled}");
            let _ = writeln!(body, "  a{i} = {value}");
            fields.push(format!("{name}: a{i}"));
        }
        let mut done = BTreeSet::new();
        while let Some(name) = self.todo.pop() {
            let maker = format!("{PREFIX}{}", self.word(name));
            if done.insert(name) && !self.out.contains(&format!("\n{maker}(")) {
                self.maker(name, test.span)?;
            }
        }
        let _ = writeln!(
            self.out,
            "{VALUES}{at} = {{\n{types}}}\n__made_{at}(from: Choices) : Made {{\n  by = from\n{body}  Made{{values: {VALUES}{at}{{{}}}, by}}\n}}",
            fields.join(", ")
        );
        Ok(())
    }

    /// The word for `name` in the generated text.
    fn word(&mut self, name: SymId) -> String {
        let text = self.interner.resolve(name).to_owned();
        if text.chars().all(|c| c == '_' || c.is_alphanumeric()) {
            return text;
        }
        let word = format!("T_{}", name.index());
        self.spelled.insert(self.interner.intern(&word), name);
        word
    }

    /// `ty` as the generated text writes it.
    fn spell(&mut self, ty: &TypeExpr) -> Option<String> {
        Some(match ty {
            TypeExpr::Named(name, _) => self.word(*name),
            TypeExpr::Path(path, _) => self.word(*path.last()?),
            TypeExpr::Optional(inner, _) => format!("{}?", self.spell(inner)?),
            TypeExpr::List(item, _) => format!("[{}]", self.spell(item)?),
            TypeExpr::Map(_, value, _) => format!("{{str: {}}}", self.spell(value)?),
            _ => return None,
        })
    }

    fn cannot(&self, ty: &TypeExpr, span: Span) -> Problem {
        Problem {
            span,
            message: format!(
                "a test cannot make values of the type `{}`",
                plain(&ty.text(self.interner))
            ),
            help: "numbers, texts, lists, maps, optionals, and structs and sums of them work"
                .to_owned(),
        }
    }

    /// Code that makes a value of the type `ty` out of `by`.
    fn any(&mut self, ty: &TypeExpr, span: Span) -> Result<String, Problem> {
        let name = match ty {
            TypeExpr::Named(name, _) => *name,
            TypeExpr::Path(path, _) if !path.is_empty() => path[path.len() - 1],
            TypeExpr::List(..) | TypeExpr::Map(..) | TypeExpr::Optional(..) => {
                return Ok(format!("{}(@by)", self.part(ty, span)?));
            }
            _ => return Err(self.cannot(ty, span)),
        };
        let text = self.interner.resolve(name).to_owned();
        if let Some((lo, hi)) = range_of(&text) {
            return Ok(match (lo, hi) {
                (i64::MIN, i64::MAX) => "@by.int()".to_owned(),
                _ => format!("@by.int({lo}, {hi})"),
            });
        }
        Ok(match text.as_str() {
            "f64" => "@by.float()".to_owned(),
            "f32" => "@by.int(-8000000, 8000000) / 8.0".to_owned(),
            "bool" => "@by.flag()".to_owned(),
            "str" => "@by.text()".to_owned(),
            "duration" => "@by.time()".to_owned(),
            _ if self.type_named(name).is_some() => {
                self.todo.push(name);
                format!("{PREFIX}{}(@by)", self.word(name))
            }
            _ => return Err(self.cannot(ty, span)),
        })
    }

    /// The maker of a list, a map or an optional.
    fn part(&mut self, ty: &TypeExpr, span: Span) -> Result<String, Problem> {
        let spelled = self.spell(ty).ok_or_else(|| self.cannot(ty, span))?;
        if let Some(name) = self.parts.get(&spelled) {
            return Ok(name.clone());
        }
        let name = format!("{PREFIX}{}", self.parts.len());
        self.parts.insert(spelled.clone(), name.clone());
        let body = match ty {
            TypeExpr::List(item, _) => {
                let value = self.any(item, span)?;
                format!(
                    "  out: {spelled} = []\n  while @by.more() {{\n    a = {value}\n    @out.push(a)\n  }}\n  out\n"
                )
            }
            TypeExpr::Map(key, value, _) => {
                if key.text(self.interner) != "str" {
                    return Err(self.cannot(ty, span));
                }
                let value = self.any(value, span)?;
                format!(
                    "  out: {spelled} = {{}}\n  while @by.more() {{\n    key = @by.text()\n    a = {value}\n    out[key] = a\n  }}\n  out\n"
                )
            }
            TypeExpr::Optional(inner, _) => {
                let value = self.any(inner, span)?;
                format!("  if !@by.more() {{ return none }}\n  {value}\n")
            }
            _ => return Err(self.cannot(ty, span)),
        };
        let _ = writeln!(self.added, "{name}(@by: Choices) : {spelled} {{\n{body}}}");
        Ok(name)
    }

    fn type_named(&self, name: SymId) -> Option<&Item> {
        self.module.items.iter().find(|item| match item {
            Item::Struct(s) => s.name == name,
            Item::Sum(s) => s.name == name,
            _ => false,
        })
    }

    fn maker(&mut self, name: SymId, span: Span) -> Result<(), Problem> {
        let module = self.module;
        let word = self.word(name);
        let head = format!("\n{PREFIX}{word}(@by: Choices) : {word} {{\n");
        let mut items = module.items.iter();
        let found = items.find_map(|item| match item {
            Item::Struct(s) if s.name == name => Some((&s.methods, item)),
            Item::Sum(s) if s.name == name => Some((&s.methods, item)),
            _ => None,
        });
        let (methods, item) = found.expect("only declared types are put on the list");
        // The type knows best.
        if methods.iter().any(|m| {
            self.interner.resolve(m.name) == "any"
                && m.params.first().is_some_and(|p| {
                    let ty = plain(&p.ty.text(self.interner)).into_owned();
                    m.params.len() == 1 && p.mutable && ty == "Choices"
                })
        }) {
            let _ = writeln!(self.out, "{head}  {word}.any(@by)\n}}");
            return Ok(());
        }
        let mut body = String::new();
        match item {
            Item::Struct(s) if s.refinement.is_some() => {
                let refinement = s.refinement.as_ref().expect("just asked");
                let value = self.near(refinement, span)?;
                let shown = plain(self.interner.resolve(name)).into_owned();
                let _ = write!(
                    body,
                    "  for attempt in 0..{ATTEMPTS} {{\n    a = {value}\n    return {word}.of(a) or err {{ continue }}\n  }}\n  panic \"no value for `{shown}` was found: give the parameter a struct that has a function `any(@by: Choices)`\"\n"
                );
            }
            Item::Struct(s) => {
                if let Some(field) = (s.fields.iter())
                    .find(|f| f.private && s.span.file_index() != span.file_index())
                {
                    let (shown, field) = (
                        plain(self.interner.resolve(name)).into_owned(),
                        self.interner.resolve(field.name).to_owned(),
                    );
                    return Err(Problem {
                        span,
                        message: format!(
                            "a test cannot make values of the type `{shown}`: its field `{field}` is file-private"
                        ),
                        help: format!(
                            "give `{shown}` a function `any(@by: Choices) : {shown}`, or make it from other parameters in the test"
                        ),
                    });
                }
                body.push_str("  @by.__enter()\n");
                let mut fields = Vec::new();
                for (i, field) in s.fields.iter().enumerate() {
                    let value = self.any(&field.ty, span)?;
                    let _ = writeln!(body, "  a{i} = {value}");
                    fields.push(format!("{}: a{i}", self.interner.resolve(field.name)));
                }
                let fields = fields.join(", ");
                let _ = write!(body, "  @by.__leave()\n  {word}{{{fields}}}\n");
            }
            Item::Sum(s) => {
                let heights = Heights::of(module);
                let simplest = heights.simplest(s).ok_or_else(|| Problem {
                    span,
                    message: format!(
                        "a test cannot make values of the type `{}`: every case of it holds another one",
                        plain(self.interner.resolve(name))
                    ),
                    help: "give it a case that ends".to_owned(),
                })?;
                let _ = write!(
                    body,
                    "  picked = @by.__case({}, {simplest})\n  @by.__enter()\n",
                    s.variants.len()
                );
                for (at, variant) in s.variants.iter().enumerate() {
                    let case = self.interner.resolve(variant.name).to_owned();
                    let mut args = Vec::new();
                    let _ = writeln!(body, "  if picked == {at} {{");
                    for (i, (_, ty)) in variant.fields.iter().enumerate() {
                        let value = self.any(ty, span)?;
                        let _ = writeln!(body, "    a{i} = {value}");
                        args.push(format!("a{i}"));
                    }
                    let args = match args.is_empty() {
                        true => String::new(),
                        false => format!("({})", args.join(", ")),
                    };
                    let _ = write!(
                        body,
                        "    @by.__leave()\n    return {word}.{case}{args}\n  }}\n"
                    );
                }
                body.push_str("  panic \"there is no such case\"\n");
            }
            _ => unreachable!("only types are found"),
        }
        let _ = writeln!(self.out, "{head}{body}}}");
        Ok(())
    }

    /// A value that may meet the condition: the numbers in it are good places to look at.
    fn near(&mut self, refinement: &Refinement, span: Span) -> Result<String, Problem> {
        let base = &refinement.base;
        let text = base.text(self.interner);
        if let Some((lo, hi)) = range_of(&text) {
            let mut numbers = Numbers(BTreeSet::new());
            numbers.expr(&mut refinement.cond.clone());
            let marks: Vec<String> = numbers.0.iter().map(i64::to_string).collect();
            let lo = if lo == i64::MIN {
                format!("({} - 1)", lo + 1)
            } else {
                lo.to_string()
            };
            return Ok(format!(
                "@by.__near(attempt, [{}], {lo}, {hi})",
                marks.join(", ")
            ));
        }
        if text == "str" {
            return Ok("@by.__near_text(attempt)".to_owned());
        }
        self.any(base, span)
    }
}

/// The whole numbers in a condition.
struct Numbers(BTreeSet<i64>);

impl Rewrite for Numbers {
    fn expr(&mut self, expr: &mut Expr) {
        if let Expr::Int(n, _) = expr {
            self.0.insert(*n);
        }
        walk_expr(self, expr);
    }
}

/// How many types lie within each other at least, for the types that hold themselves.
struct Heights {
    known: HashMap<SymId, usize>,
    declared: HashSet<SymId>,
}

impl Heights {
    fn of(module: &Module) -> Self {
        let names = module.items.iter().filter_map(|item| match item {
            Item::Struct(s) if s.refinement.is_none() => Some(s.name),
            Item::Sum(s) => Some(s.name),
            _ => None,
        });
        let mut heights = Self {
            known: HashMap::new(),
            declared: names.collect(),
        };
        loop {
            let mut is_done = true;
            for item in &module.items {
                let (name, height) = match item {
                    Item::Struct(s) => (s.name, heights.all(s.fields.iter().map(|f| &f.ty))),
                    Item::Sum(s) => {
                        let cases = s.variants.iter();
                        let each = cases.filter_map(|v| heights.all(v.fields.iter().map(|f| &f.1)));
                        (s.name, each.min())
                    }
                    _ => continue,
                };
                if let Some(height) = height
                    && !heights.known.contains_key(&name)
                {
                    heights.known.insert(name, height + 1);
                    is_done = false;
                }
            }
            if is_done {
                return heights;
            }
        }
    }

    fn all<'a>(&self, types: impl Iterator<Item = &'a TypeExpr>) -> Option<usize> {
        types
            .map(|ty| self.height(ty))
            .try_fold(0, |most, one| one.map(|one| most.max(one)))
    }

    /// `None`: not known yet. A list may be empty, and an optional `none`.
    fn height(&self, ty: &TypeExpr) -> Option<usize> {
        match ty {
            TypeExpr::Named(name, _) => match self.known.get(name) {
                Some(height) => Some(*height),
                None => (!self.declared.contains(name)).then_some(0),
            },
            _ => Some(0),
        }
    }

    /// The number of the case that ends first.
    fn simplest(&self, s: &SumDef) -> Option<usize> {
        let cases = s.variants.iter().enumerate();
        let heights =
            cases.filter_map(|(at, v)| Some((self.all(v.fields.iter().map(|f| &f.1))?, at)));
        heights.min().map(|(_, at)| at)
    }
}

/// The parameters of a test, which stand at the start of its block.
fn params(test: &TestBlock) -> impl Iterator<Item = &Binding> {
    test.body.stmts[..test.cases].iter().map(|stmt| match stmt {
        Stmt::Binding(binding) => binding,
        _ => unreachable!("the parser puts the parameters first"),
    })
}

/// A test that has an error already: nothing in it is looked at.
fn leave_out(test: &mut TestBlock) {
    test.cases = 0;
    test.body.stmts.clear();
}

/// Whole numbers of the type `name` lie in this range.
fn range_of(name: &str) -> Option<(i64, i64)> {
    Some(match name {
        "i64" | "i128" => (i64::MIN, i64::MAX),
        "isize" => (i64::MIN + 1, i64::MAX),
        "u64" | "usize" | "u128" => (0, i64::MAX),
        "i32" => (i32::MIN.into(), i32::MAX.into()),
        "i16" => (i16::MIN.into(), i16::MAX.into()),
        "i8" => (i8::MIN.into(), i8::MAX.into()),
        "u32" => (0, u32::MAX.into()),
        "u16" => (0, u16::MAX.into()),
        "u8" => (0, u8::MAX.into()),
        _ => return None,
    })
}

/// Make the block of `test` a call of `__check`, with what it was as a function that says whether
/// it ran to its end.
fn call(test: &mut TestBlock, [maker, ty]: &[String; 2], check: SymId, interner: &mut Interner) {
    let span = test.span;
    let values = interner.intern("__values");
    let mut stmts = std::mem::take(&mut test.body.stmts);
    for stmt in &mut stmts[..test.cases] {
        let Stmt::Binding(binding) = stmt else {
            unreachable!("the parser puts the parameters first")
        };
        binding.value = Expr::Field {
            // Types are kept by position, so this needs one of its own.
            base: Box::new(Expr::Ident(values, start_of(binding.span))),
            field: binding.name,
            span: binding.span,
        };
    }
    test.cases = 0;
    for stmt in &mut stmts {
        Leaves.stmt(stmt);
    }
    stmts.push(Stmt::Expr(Expr::Bool(true, span)));
    let of = interner.intern(ty);
    let body = Expr::Lambda {
        params: vec![Param {
            mutable: false,
            comptime: false,
            name: values,
            ty: TypeExpr::Named(of, span),
            span,
        }],
        ret: Some(TypeExpr::Named(interner.intern("bool"), span)),
        body: Box::new(FnBody::Block(Block { stmts, span })),
        captures: Vec::new(),
        span,
    };
    let maker = interner.intern(maker);
    test.body.stmts = vec![Stmt::Expr(Expr::Call {
        callee: Box::new(Expr::Ident(check, start_of(span))),
        args: vec![
            Expr::String(test.name, span),
            Expr::Ident(maker, span),
            body,
        ],
        punning: false,
        span,
    })];
}

/// The empty position before `span`.
fn start_of(span: Span) -> Span {
    let mut start = span;
    start.hi = start.lo;
    start
}

/// `return` in a test says that the case is of no use to it.
struct Leaves;

impl Rewrite for Leaves {
    fn stmt(&mut self, stmt: &mut Stmt) {
        if let Stmt::Return(value, span) = stmt {
            *value = Some(Expr::Bool(false, *span));
        }
        walk_stmt(self, stmt);
    }
    fn expr(&mut self, expr: &mut Expr) {
        // A function in the test has returns of its own.
        if !matches!(expr, Expr::Lambda { .. }) {
            walk_expr(self, expr);
        }
    }
}
