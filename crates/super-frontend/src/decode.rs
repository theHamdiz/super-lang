//! Typed decoding: `req.json(User)`, `json_decode(User, text)`, `db.query_one(User, …)`.
//!
//! A type name passed as an argument becomes a reference to a generated function
//! `__as_User(value, at) : User!` that checks untyped data against the type and builds it. The
//! functions are ordinary Super code, so every backend runs the same checks. `at` is the path of
//! the value inside the document; it makes errors read `address.city: expected str, found i64`.

use crate::ast::*;
use crate::lexer::Lexer;
use crate::parser::Parser;
use crate::walk::{Rewrite, walk_arm, walk_block, walk_expr, walk_function, walk_item, walk_stmt};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::Write;
use super_core::{Diagnostics, Interner, Span, SymId};

pub(crate) const PREFIX: &str = "__as_";
/// Marks the place of a field's default expression in the generated text.
const DEFAULT: &str = "__default_";

const HELPERS: &str = r#"
__as_fail(v, at: str, want: str) : str {
    k = __kind(v)
    where = if at == "" { "value" } else { at }
    if k == "none" { return "{where}: missing, expected {want}" }
    "{where}: expected {want}, found {k}"
}
__as_i64(v, at: str) : i64! {
    ensure __kind(v) == "i64" else { fail __as_fail(v, at, "i64") }
    v
}
__as_int(v, at: str, want: str, lo: i64, hi: i64) : i64! {
    ensure __kind(v) == "i64" else { fail __as_fail(v, at, want) }
    ensure v >= lo && v <= hi else { fail "{at}: {v} does not fit in {want}" }
    v
}
__as_f64(v, at: str) : f64! {
    k = __kind(v)
    ensure k == "f64" || k == "i64" else { fail __as_fail(v, at, "f64") }
    v * 1.0
}
__as_bool(v, at: str) : bool! {
    ensure __kind(v) == "bool" else { fail __as_fail(v, at, "bool") }
    v
}
__as_str(v, at: str) : str! {
    ensure __kind(v) == "str" else { fail __as_fail(v, at, "str") }
    v
}
__as_private(at: str) : bool! {
    fail "{at}: a private field without a default cannot be read from data"
}
__as_never(at: str) : _! {
    fail "{at}: this field's type cannot be read from data"
}
"#;

/// A type name passed as an argument is a reference to that type's decoder.
struct TypeArguments<'a> {
    types: HashSet<SymId>,
    wanted: BTreeSet<SymId>,
    /// The variables that the code can see here. They hide types.
    locals: Vec<SymId>,
    interner: &'a mut Interner,
}

impl TypeArguments<'_> {
    fn is_print(&self, callee: &Expr) -> bool {
        matches!(callee, Expr::Ident(name, _)
            if matches!(self.interner.resolve(*name), "print" | "println"))
    }

    fn argument(&mut self, arg: &mut Expr) {
        if let Expr::Ident(name, _) = arg
            && self.types.contains(name)
            && !self.locals.contains(name)
        {
            self.wanted.insert(*name);
            let decoder = format!("{PREFIX}{}", self.interner.resolve(*name));
            *name = self.interner.intern(&decoder);
        }
    }
}

impl Rewrite for TypeArguments<'_> {
    fn binder(&mut self, name: &mut SymId) {
        self.locals.push(*name);
    }

    fn function(&mut self, f: &mut Function) {
        let outer = self.locals.len();
        walk_function(self, f);
        self.locals.truncate(outer);
    }

    fn block(&mut self, block: &mut Block) {
        let outer = self.locals.len();
        walk_block(self, block);
        self.locals.truncate(outer);
    }

    fn stmt(&mut self, stmt: &mut Stmt) {
        let outer = self.locals.len();
        walk_stmt(self, stmt);
        if !stmt.declares() {
            self.locals.truncate(outer);
        }
    }

    fn arm(&mut self, arm: &mut WhenArm) {
        let outer = self.locals.len();
        walk_arm(self, arm);
        self.locals.truncate(outer);
    }

    fn expr(&mut self, expr: &mut Expr) {
        let outer = self.locals.len();
        walk_expr(self, expr);
        self.locals.truncate(outer);
        let args = match expr {
            Expr::Call { callee, .. } if matches!(**callee, Expr::ComptimeRef { .. }) => return,
            // It shows values, and a type is none. What a failed `#assert(User.ok(1))` prints of
            // `User` is its name.
            Expr::Call {
                callee, args, span, ..
            } if self.is_print(callee) => {
                for arg in args.iter_mut().filter(|_| span.expansion_mark() != 0) {
                    if let Expr::Ident(name, at) = arg
                        && self.types.contains(name)
                        && !self.locals.contains(name)
                    {
                        let name = self.interner.resolve(*name);
                        let shown = super_core::names::plain(name).into_owned();
                        *arg = Expr::String(self.interner.intern(&shown), *at);
                    }
                }
                return;
            }
            Expr::Call { args, .. } | Expr::Pipeline { args, .. } => args,
            _ => return,
        };
        for arg in args {
            self.argument(arg);
        }
    }
}

/// Add decoders for the types that are passed as arguments, and for those of their fields.
pub(crate) fn add_decoders(
    module: &mut Module,
    interner: &mut Interner,
    diagnostics: &mut Diagnostics,
) {
    let types = module.items.iter().filter_map(|item| match item {
        Item::Struct(s) => Some(s.name),
        Item::Sum(s) => Some(s.name),
        _ => None,
    });
    let mut arguments = TypeArguments {
        types: types.collect(),
        wanted: BTreeSet::new(),
        locals: Vec::new(),
        interner,
    };
    for item in &mut module.items {
        walk_item(&mut arguments, item);
    }
    let TypeArguments {
        wanted, interner, ..
    } = arguments;
    if wanted.is_empty() {
        return;
    }
    let mut writer = Writer {
        module,
        interner,
        out: HELPERS.to_owned(),
        todo: wanted.iter().copied().collect(),
        defaults: HashMap::new(),
        spelled: HashMap::new(),
        parts: HashMap::new(),
        added: String::new(),
    };
    let mut done = BTreeSet::new();
    while let Some(name) = writer.todo.pop() {
        if done.insert(name) {
            writer.decoder(name);
        }
    }
    writer.out.push_str(&writer.added);
    let Writer {
        out,
        defaults,
        spelled,
        ..
    } = writer;
    let mut tokens = Lexer::new(&out, interner, diagnostics)
        .with_file(Span::GENERATED_FILE)
        .tokenize();
    for token in &mut tokens {
        if let Some(name) = token.sym.and_then(|sym| spelled.get(&sym)) {
            token.sym = Some(*name);
        }
    }
    let mut generated = Parser::new(&tokens, &out, interner, diagnostics).parse_module();
    for item in &mut generated.items {
        if let Item::Function(f) = item
            && let FnBody::Block(body) = &mut f.body
        {
            fill_defaults(body, &defaults);
        }
    }
    module.items.append(&mut generated.items);
}

struct Writer<'a> {
    module: &'a Module,
    interner: &'a mut Interner,
    out: String,
    todo: Vec<SymId>,
    defaults: HashMap<SymId, Expr>,
    /// `Box[i64]` is no word: a word that stands for it in the text, and for its decoder.
    spelled: HashMap<SymId, SymId>,
    /// The decoder of each list and map type, by the type's text.
    parts: HashMap<String, String>,
    added: String,
}

impl Writer<'_> {
    fn decoder(&mut self, name: SymId) {
        let module = self.module;
        for item in &module.items {
            match item {
                Item::Struct(s) if s.name == name => return self.structure(s),
                Item::Sum(s) if s.name == name => return self.sum(s),
                _ => {}
            }
        }
    }

    fn line(&mut self, text: std::fmt::Arguments<'_>) {
        let _ = self.out.write_fmt(text);
        self.out.push('\n');
    }

    /// The word for `name` in the generated text.
    fn word(&mut self, name: SymId) -> String {
        let text = self.interner.resolve(name).to_owned();
        if !text.contains('[') {
            return text;
        }
        let word = format!("T_{}", name.index());
        let decoder = self.interner.intern(&format!("{PREFIX}{text}"));
        let short = self.interner.intern(&format!("{PREFIX}{word}"));
        self.spelled.insert(short, decoder);
        self.spelled.insert(self.interner.intern(&word), name);
        word
    }

    /// `ty` as the generated text writes it. `None` for what has no form in outside data.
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

    /// The decoder of a list or a map, which checks every part.
    fn collection(&mut self, ty: &TypeExpr) -> Option<String> {
        let spelled = self.spell(ty)?;
        if let Some(name) = self.parts.get(&spelled) {
            return Some(name.clone());
        }
        let name = format!("part_{}", self.parts.len());
        self.parts.insert(spelled.clone(), name.clone());
        let shown = super_core::names::plain(&ty.text(self.interner))
            .replace('{', "\\{")
            .replace('}', "\\}");
        let body = match ty {
            TypeExpr::List(item, _) => {
                let value = self.checked(item, "it", "{at}[{index}]");
                format!(
                    "  ensure __kind(v) == \"array\" else {{ fail __as_fail(v, at, \"{shown}\") }}\n  out: {spelled} = []\n  for v {{\n    a = {value}\n    @out.push(a)\n  }}\n"
                )
            }
            TypeExpr::Map(_, value, _) => {
                let value = self.checked(value, "v[key]", "{p}{key}");
                format!(
                    "  ensure __kind(v) == \"map\" else {{ fail __as_fail(v, at, \"{shown}\") }}\n  p = if at == \"\" {{ \"\" }} else {{ \"{{at}}.\" }}\n  out: {spelled} = {{}}\n  for key in v {{\n    a = {value}\n    out[key] = a\n  }}\n"
                )
            }
            _ => return None,
        };
        let head = format!("{PREFIX}{name}(v, at: str) : {spelled}! {{\n");
        self.added.push_str(&format!("{head}{body}  out\n}}\n"));
        Some(name)
    }

    fn header(&mut self, ty: &str) {
        self.line(format_args!("{PREFIX}{ty}(v, at: str) : {ty}! {{"));
        self.line(format_args!(
            "  p = if at == \"\" {{ \"\" }} else {{ \"{{at}}.\" }}"
        ));
    }

    fn structure(&mut self, s: &StructDef) {
        let ty = self.word(s.name);
        let shown = self.interner.resolve(s.name).to_owned();
        if let Some(refinement) = &s.refinement {
            let value = self.checked(&refinement.base, "v", "{at}");
            self.line(format_args!(
                "{PREFIX}{ty}(v, at: str) : {ty}! {{\n  a = {value}\n  {ty}.of(a) or err {{ fail at == \"\" ? \"{{err}}\" : \"{{at}}: {{err}}\" }}\n}}"
            ));
            return;
        }
        self.header(&ty);
        self.line(format_args!(
            "  ensure __kind(v) == \"map\" else {{ fail __as_fail(v, at, \"{shown}\") }}"
        ));
        let mut fields = Vec::new();
        for (i, field) in s.fields.iter().enumerate() {
            let name = self.interner.resolve(field.name).to_owned();
            // Data from outside never sets a file-private field: it keeps its default.
            if field.private {
                if field.default.is_none() && !matches!(field.ty, TypeExpr::Optional(..)) {
                    self.line(format_args!(
                        "  __as_private(\"{{p}}{name}\") or err {{ fail \"{{err}}\" }}"
                    ));
                }
                continue;
            }
            fields.push(format!("{name}: a{i}"));
            let source = format!("v[\"{name}\"]");
            let (ty, optional) = match &field.ty {
                TypeExpr::Optional(inner, _) => (inner.as_ref(), true),
                ty => (ty, false),
            };
            let default = field.default.as_ref().map(|value| {
                let mark = format!("{DEFAULT}{}", self.defaults.len());
                self.defaults
                    .insert(self.interner.intern(&mark), value.clone());
                mark
            });
            let value = self.checked(ty, &source, &format!("{{p}}{name}"));
            match default.or(optional.then(|| "none".to_owned())) {
                Some(start) => {
                    // `[]` alone does not say what the list is of.
                    let spelled = self.spell(&field.ty);
                    let spelled = spelled.map_or(String::new(), |ty| format!(": {ty}"));
                    self.line(format_args!("  a{i}{spelled} = {start}"));
                    self.line(format_args!(
                        "  if __kind({source}) != \"none\" {{ a{i} = {value} }}"
                    ));
                }
                None => self.line(format_args!("  a{i} = {value}")),
            }
        }
        let fields = fields.join(", ");
        self.line(format_args!("  {ty}.{{{fields}}}\n}}"));
    }

    /// `"Pending"` or `{"Paid": {"amount": 2.5}}`, as `json_encode` writes them.
    fn sum(&mut self, s: &SumDef) {
        let ty = self.word(s.name);
        let shown = self.interner.resolve(s.name).to_owned();
        self.header(&ty);
        self.line(format_args!("  k = __kind(v)"));
        for variant in &s.variants {
            let case = self.interner.resolve(variant.name).to_owned();
            if variant.fields.is_empty() {
                self.line(format_args!(
                    "  if k == \"str\" {{ if v == \"{case}\" {{ return {ty}.{case} }} }}"
                ));
                continue;
            }
            self.line(format_args!("  if k == \"map\" {{"));
            self.line(format_args!("    f = v[\"{case}\"]"));
            self.line(format_args!("    if __kind(f) == \"map\" {{"));
            let mut args = Vec::new();
            for (i, (field, ty)) in variant.fields.iter().enumerate() {
                let field = self.interner.resolve(*field).to_owned();
                let source = format!("f[\"{field}\"]");
                let value = self.checked(ty, &source, &format!("{{p}}{case}.{field}"));
                self.line(format_args!("      a{i} = {value}"));
                args.push(format!("a{i}"));
            }
            let args = args.join(", ");
            self.line(format_args!(
                "      return {ty}.{case}({args})\n    }}\n  }}"
            ));
        }
        self.line(format_args!("  fail __as_fail(v, at, \"{shown}\")\n}}"));
    }

    /// Expression that reads `source` as `ty`, or fails naming the path `at`.
    fn checked(&mut self, ty: &TypeExpr, source: &str, at: &str) -> String {
        let fallible = "or err { fail \"{err}\" }";
        let call = |f: &str| format!("{PREFIX}{f}({source}, \"{at}\") {fallible}");
        let named = match ty {
            TypeExpr::Named(name, _) => Some(*name),
            TypeExpr::Path(path, _) => path.last().copied(),
            TypeExpr::List(..) | TypeExpr::Map(..) => match self.collection(ty) {
                Some(decoder) => return call(&decoder),
                None => None,
            },
            TypeExpr::Optional(inner, _) => {
                let inner = self.checked(inner, source, at);
                return format!("if __kind({source}) == \"none\" {{ none }} else {{ {inner} }}");
            }
            _ => None,
        };
        let name = named.map(|n| self.interner.resolve(n).to_owned());
        let ranged = |want: &str, lo: i64, hi: i64| {
            format!("__as_int({source}, \"{at}\", \"{want}\", {lo}, {hi}) {fallible}")
        };
        match name.as_deref() {
            Some("_") => source.to_owned(),
            Some(scalar @ ("i64" | "bool" | "str")) => call(scalar),
            Some("f64" | "f32") => call("f64"),
            Some("i128") => call("i64"),
            Some("i8") => ranged("i8", i8::MIN.into(), i8::MAX.into()),
            Some("i16") => ranged("i16", i16::MIN.into(), i16::MAX.into()),
            Some("i32") => ranged("i32", i32::MIN.into(), i32::MAX.into()),
            Some("u8") => ranged("u8", 0, u8::MAX.into()),
            Some("u16") => ranged("u16", 0, u16::MAX.into()),
            Some("u32") => ranged("u32", 0, u32::MAX.into()),
            Some(int @ ("u64" | "usize" | "isize")) => {
                ranged(int, if int == "isize" { i64::MIN + 1 } else { 0 }, i64::MAX)
            }
            Some(_) if self.is_user_type(named) => {
                self.todo.extend(named);
                let word = self.word(named.expect("a name"));
                call(&word)
            }
            // Functions, channels and shared cells have no form in outside data.
            _ => format!("__as_never(\"{at}\") {fallible}"),
        }
    }

    fn is_user_type(&self, name: Option<SymId>) -> bool {
        self.module.items.iter().any(|item| match item {
            Item::Struct(s) => Some(s.name) == name,
            Item::Sum(s) => Some(s.name) == name,
            _ => false,
        })
    }
}

/// Put the fields' own default expressions where the generated text names them.
fn fill_defaults(body: &mut Block, defaults: &HashMap<SymId, Expr>) {
    for stmt in &mut body.stmts {
        let value = match stmt {
            Stmt::Binding(b) => &mut b.value,
            Stmt::Expr(Expr::Assign { value, .. }) => value.as_mut(),
            _ => continue,
        };
        if let Expr::Ident(name, _) = value
            && let Some(default) = defaults.get(name)
        {
            *value = default.clone();
        }
    }
}
