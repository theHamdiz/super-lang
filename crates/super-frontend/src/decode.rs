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
use super_core::names::plain;
use super_core::{Diagnostics, Interner, Span, SymId};

pub(crate) const PREFIX: &str = "__as_";
/// Marks the place of a field's default expression in the generated text.
const DEFAULT: &str = "__default_";
/// The path that says that `value` is a JSON text, to be read straight into the type.
const DIRECT: &str = "\u{0}json";
/// The function of `std.fmt.json` that reads a text as a type.
pub(crate) const JSON_DECODE: &str = "json_decode";
/// The functions of `std.fmt.json` that a direct reader calls.
pub(crate) const PIECES: [&str; 13] = [
    "json_plain",
    "json_space_end",
    "json_open_at",
    "json_more_at",
    "json_text_at",
    "json_key_at",
    "json_field_at",
    "json_colon_end",
    "json_int_at",
    "json_float_at",
    "json_bool_at",
    "json_null_at",
    "json_skip_at",
];
const OR_FAIL: &str = "or err { fail err }";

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
                        let shown = plain(name).into_owned();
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
    let json = json_pieces(module, interner);
    let mut writer = Writer {
        module,
        interner,
        json,
        lists: HashMap::new(),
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
    let whole: Vec<SymId> = (wanted.iter().copied())
        .filter(|name| writer.reads_whole(*name))
        .collect();
    let mut direct = HashMap::new();
    for name in whole {
        let ty = writer.word(name);
        let decoder = format!("{PREFIX}{}", writer.interner.resolve(name));
        let decoder = writer.interner.intern(&decoder);
        let reader = writer.interner.intern(&format!("__json_of_{ty}"));
        direct.insert(decoder, reader);
    }
    let decode = writer.json.as_ref().map(|(decode, _)| *decode);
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
    if let Some(decode) = decode {
        let mut calls = DirectCalls { decode, direct };
        for item in &mut module.items {
            walk_item(&mut calls, item);
        }
    }
    module.items.append(&mut generated.items);
}

/// `json_decode` and the functions in [`PIECES`], by their names in the program; none without it.
fn json_pieces(module: &Module, interner: &Interner) -> Option<(SymId, HashMap<String, SymId>)> {
    let functions = || {
        module.items.iter().filter_map(|item| match item {
            Item::Function(f) if f.owner.is_none() => Some(f),
            _ => None,
        })
    };
    let is = |f: &&Function, name: &str| plain(interner.resolve(f.name)) == name;
    let takes_type = |f: &&Function| {
        let first = f.params.first();
        first.is_some_and(|p| matches!(p.ty, TypeExpr::Type(_)))
    };
    let decode = functions().find(|f| is(f, JSON_DECODE) && takes_type(f))?;
    let mut pieces = HashMap::new();
    for name in PIECES {
        let same_file = |f: &&Function| f.span.file_index() == decode.span.file_index();
        let piece = functions().find(|f| is(f, name) && same_file(f))?;
        pieces.insert(name.to_owned(), piece.name);
    }
    Some((decode.name, pieces))
}

/// `json_decode(Order, text)` calls the reader of the type.
struct DirectCalls {
    decode: SymId,
    /// The reader for each decoder.
    direct: HashMap<SymId, SymId>,
}

impl Rewrite for DirectCalls {
    fn expr(&mut self, expr: &mut Expr) {
        walk_expr(self, expr);
        if let Expr::Call { callee, args, .. } = expr
            && let Expr::Ident(name, _) = &mut **callee
            && *name == self.decode
            && let [Expr::Ident(decoder, _), _] = &args[..]
            && let Some(reader) = self.direct.get(decoder)
        {
            *name = *reader;
            args.remove(0);
        }
    }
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
    /// [`json_pieces`].
    json: Option<(SymId, HashMap<String, SymId>)>,
    /// The direct reader of each list and map type, by the type's text.
    lists: HashMap<String, String>,
}

/// One field that a direct reader fills.
struct Slot<'a> {
    name: String,
    ty: &'a TypeExpr,
    default: Option<&'a Expr>,
}

impl<'a> Writer<'a> {
    /// Whether JSON text can be read straight into `ty`.
    fn is_direct(&self, ty: &TypeExpr, seen: &mut HashSet<SymId>) -> bool {
        let name = match ty {
            TypeExpr::Named(name, _) => *name,
            TypeExpr::Path(path, _) => match path.last() {
                Some(name) => *name,
                None => return false,
            },
            TypeExpr::Optional(inner, _) => {
                return !matches!(**inner, TypeExpr::Optional(..)) && self.is_direct(inner, seen);
            }
            TypeExpr::List(inner, _) | TypeExpr::Map(_, inner, _) => {
                return self.is_direct(inner, seen);
            }
            _ => return false,
        };
        let module = self.module;
        for item in &module.items {
            match item {
                Item::Struct(s) if s.name == name => {
                    if !seen.insert(name) {
                        return true;
                    }
                    if let Some(refinement) = &s.refinement {
                        return self.is_direct(&refinement.base, seen);
                    }
                    return s.fields.iter().all(|field| {
                        let optional = matches!(field.ty, TypeExpr::Optional(..));
                        if field.private {
                            field.default.is_some() || optional
                        } else {
                            self.is_direct(&field.ty, seen)
                        }
                    });
                }
                Item::Sum(s) if s.name == name => {
                    let mut fields = s.variants.iter().flat_map(|v| &v.fields);
                    return !seen.insert(name) || fields.all(|(_, ty)| self.is_direct(ty, seen));
                }
                _ => {}
            }
        }
        scalar_range(self.interner.resolve(name)).is_some()
            || matches!(self.interner.resolve(name), "bool" | "str" | "f64" | "f32")
    }

    fn reads_whole(&self, name: SymId) -> bool {
        let ty = TypeExpr::Named(name, Span::default());
        self.json.is_some() && self.is_direct(&ty, &mut HashSet::new())
    }

    /// The name of `piece` of `std.fmt.json` in the generated text.
    fn piece(&mut self, piece: &str) -> String {
        if let Some((_, pieces)) = &self.json {
            let word = self.interner.intern(piece);
            self.spelled.insert(word, pieces[piece]);
        }
        piece.to_owned()
    }

    /// `__as_T` reads JSON text when the path says so; see `json_decode`.
    fn direct_reader(&mut self, name: SymId, ty: &str) {
        if self.json.is_none() {
            return;
        }
        if !self.reads_whole(name) {
            self.line(format_args!("  if at == \"{DIRECT}\" {{ fail \"\" }}"));
            return;
        }
        self.line(format_args!(
            "  if at == \"{DIRECT}\" {{ return __json_whole_{ty}(v) {OR_FAIL} }}"
        ));
        let skip = self.piece("json_space_end");
        let plain = self.piece("json_plain");
        let _ = write!(
            self.added,
            "__json_whole_{ty}(s: str) : {ty}! {{\n  i = {skip}(s, 0)\n  a = __json_{ty}(s, @i, 0) {OR_FAIL}\n  ensure {skip}(s, i) == host.sys_byte_len(s) else {{ fail \"\" }}\n  a\n}}\n\
             __json_text_{ty}(@s: str) : bool {{\n  s = {plain}({PREFIX}{ty}, s) or err {{\n    s = \"{{err}}\"\n    return false\n  }}\n  true\n}}\n\
             __json_of_{ty}(s: str) : {ty}! {{\n  a = __json_whole_{ty}(s) or err {{\n    text = s\n    ensure __json_text_{ty}(@text) else {{ fail text }}\n    return __json_whole_{ty}(text) {OR_FAIL}\n  }}\n  a\n}}\n"
        );
    }

    /// The expression that reads a `ty` at `i` in `s`, inside `depth` brackets.
    fn direct(&mut self, ty: &TypeExpr) -> String {
        let name = match ty {
            TypeExpr::Named(name, _) => *name,
            TypeExpr::Path(path, _) => *path.last().expect("a path has a name"),
            _ => {
                let part = self.direct_collection(ty);
                return format!("{part}(s, @i, depth) {OR_FAIL}");
            }
        };
        let text = self.interner.resolve(name).to_owned();
        if self.is_user_type(Some(name)) {
            self.todo.push(name);
            let word = self.word(name);
            return format!("__json_{word}(s, @i, depth) {OR_FAIL}");
        }
        if let Some((lo, hi)) = scalar_range(&text) {
            // The lowest number is no literal.
            let lo = match lo {
                i64::MIN => "-9223372036854775807 - 1".to_owned(),
                _ => lo.to_string(),
            };
            return format!("{}(s, @i, {lo}, {hi}) {OR_FAIL}", self.piece("json_int_at"));
        }
        let piece = match text.as_str() {
            "bool" => "json_bool_at",
            "str" => "json_text_at",
            _ => "json_float_at",
        };
        format!("{}(s, @i) {OR_FAIL}", self.piece(piece))
    }

    fn direct_collection(&mut self, ty: &TypeExpr) -> String {
        let spelled = self.spell(ty).unwrap_or_default();
        if let Some(name) = self.lists.get(&spelled) {
            return name.clone();
        }
        let name = format!("__json_part_{}", self.lists.len());
        self.lists.insert(spelled.clone(), name.clone());
        let (open, more) = (self.piece("json_open_at"), self.piece("json_more_at"));
        let (item, start, from, to) = match ty {
            TypeExpr::Map(_, value, _) => (&**value, "{}", 123, 125),
            TypeExpr::List(item, _) => (&**item, "[]", 91, 93),
            _ => unreachable!("only collections have parts"),
        };
        let value = match item {
            TypeExpr::Optional(inner, _) => {
                let null = self.piece("json_null_at");
                let spelled = self.spell(item).unwrap_or_default();
                let value = self.direct(inner);
                format!("a: {spelled} = none\n    if !{null}(s, @i) {{ a = {value} }}")
            }
            _ => format!("a = {}", self.direct(item)),
        };
        let (key, put) = if start == "{}" {
            let key = self.piece("json_key_at");
            (format!("k = {key}(s, @i) {OR_FAIL}\n    "), "out[k] = a")
        } else {
            (String::new(), "@out.push(a)")
        };
        let _ = write!(
            self.added,
            "{name}(s: str, @i: i64, outer: i64) : {spelled}! {{\n  depth = outer + 1\n  out: {spelled} = {start}\n  more = {open}(s, @i, {from}, {to}, outer) {OR_FAIL}\n  while more {{\n    {key}{value}\n    {put}\n    more = {more}(s, @i, {to}) {OR_FAIL}\n  }}\n  out\n}}\n"
        );
        name
    }

    /// The function `name`, which reads an object with these fields and makes `made` of them.
    fn direct_object(&mut self, name: &str, ty: &str, slots: &[Slot], made: &str) {
        let (open, more) = (self.piece("json_open_at"), self.piece("json_more_at"));
        let (field, null) = (self.piece("json_field_at"), self.piece("json_null_at"));
        let skip = self.piece("json_skip_at");
        let (mut start, mut cases, mut last) = (String::new(), String::new(), String::new());
        let (mut names, mut found) = (String::new(), String::new());
        let colon = self.piece("json_colon_end");
        for (i, slot) in slots.iter().enumerate() {
            let (inner, optional) = match slot.ty {
                TypeExpr::Optional(inner, _) => (&**inner, true),
                ty => (ty, false),
            };
            let spelled = self.spell(inner).unwrap_or_default();
            let value = self.direct(inner);
            let _ = write!(names, "{}\\\"", slot.name);
            let _ = write!(
                found,
                "if host.sys_byte_match_at(s, \"\\\"{}\\\"\", i) {{\n      k = {i}\n      i += {}\n    }} else ",
                slot.name,
                slot.name.len() + 2
            );
            let _ = writeln!(cases, "    if k == {i} {{");
            if let Some(default) = slot.default {
                let mark = format!("{DEFAULT}{}", self.defaults.len());
                self.defaults
                    .insert(self.interner.intern(&mark), default.clone());
                let sign = if optional { "?" } else { "" };
                let _ = write!(start, "  a{i}: {spelled}{sign} = {mark}\n  h{i} = false\n");
                // The last of several fields with one name counts, and `null` is the default.
                let _ = write!(
                    cases,
                    "      if {null}(s, @i) {{ ensure !h{i} else {{ fail \"\" }} }} else {{ a{i} = {value} }}\n      h{i} = true\n"
                );
            } else if optional {
                let _ = writeln!(start, "  a{i}: {spelled}? = none");
                let _ = writeln!(
                    cases,
                    "      if {null}(s, @i) {{ a{i} = none }} else {{ a{i} = {value} }}"
                );
            } else if let Some(zero) = self.zero(inner) {
                let _ = write!(start, "  a{i}: {spelled} = {zero}\n  h{i} = false\n");
                let _ = write!(cases, "      a{i} = {value}\n      h{i} = true\n");
                let _ = writeln!(last, "  ensure h{i} else {{ fail \"\" }}");
            } else {
                let _ = writeln!(start, "  o{i}: {spelled}? = none");
                let _ = writeln!(cases, "      o{i} = {value}");
                let _ = writeln!(last, "  a{i} = o{i} or {{ fail \"\" }}");
            }
            cases.push_str("    }\n");
        }
        if found.is_empty() {
            found.push_str("if true ");
        }
        let _ = write!(
            self.added,
            "{name}(s: str, @i: i64, outer: i64) : {ty}! {{\n  depth = outer + 1\n{start}  more = {open}(s, @i, 123, 125, outer) {OR_FAIL}\n  while more {{\n    k = -1\n    {found}{{ k = {field}(s, @i, \"{names}\") {OR_FAIL} }}\n    i = {colon}(s, i) {OR_FAIL}\n{cases}    if k < 0 {{ {skip}(s, @i, depth) {OR_FAIL} }}\n    more = {more}(s, @i, 125) {OR_FAIL}\n  }}\n{last}  {made}\n}}\n"
        );
    }

    /// A value that is there until the real one is read, as the generated text writes it.
    fn zero(&self, ty: &TypeExpr) -> Option<&'static str> {
        let name = match ty {
            TypeExpr::List(..) => return Some("[]"),
            TypeExpr::Map(..) => return Some("{}"),
            TypeExpr::Named(name, _) if !self.is_user_type(Some(*name)) => *name,
            _ => return None,
        };
        Some(match self.interner.resolve(name) {
            "bool" => "false",
            "str" => "\"\"",
            "f64" | "f32" => "0.0",
            _ => "0",
        })
    }

    fn direct_structure(&mut self, s: &'a StructDef, ty: &str) {
        if !self.reads_whole(s.name) {
            return;
        }
        let name = format!("__json_{ty}");
        if let Some(refinement) = &s.refinement {
            let value = self.direct(&refinement.base);
            let _ = write!(
                self.added,
                "{name}(s: str, @i: i64, depth: i64) : {ty}! {{\n  a = {value}\n  {ty}.of(a) {OR_FAIL}\n}}\n"
            );
            return;
        }
        let public = s.fields.iter().filter(|field| !field.private);
        let slots: Vec<Slot> = public
            .map(|field| Slot {
                name: self.interner.resolve(field.name).to_owned(),
                ty: &field.ty,
                default: field.default.as_ref(),
            })
            .collect();
        let fields = slots.iter().enumerate();
        let fields: Vec<_> = fields
            .map(|(i, slot)| format!("{}: a{i}", slot.name))
            .collect();
        let made = format!("{ty}.{{{}}}", fields.join(", "));
        self.direct_object(&name, ty, &slots, &made);
    }

    fn direct_sum(&mut self, s: &'a SumDef, ty: &str) {
        if !self.reads_whole(s.name) {
            return;
        }
        let (open, more) = (self.piece("json_open_at"), self.piece("json_more_at"));
        let (text, key) = (self.piece("json_text_at"), self.piece("json_key_at"));
        let (mut words, mut objects) = (String::new(), String::new());
        for variant in &s.variants {
            let case = self.interner.resolve(variant.name).to_owned();
            if variant.fields.is_empty() {
                let _ = writeln!(words, "    if k == \"{case}\" {{ return {ty}.{case} }}");
                continue;
            }
            let name = format!("__json_{ty}_{case}");
            let slots: Vec<Slot> = (variant.fields.iter())
                .map(|(field, ty)| Slot {
                    name: self.interner.resolve(*field).to_owned(),
                    ty,
                    default: None,
                })
                .collect();
            let args: Vec<_> = (0..slots.len()).map(|i| format!("a{i}")).collect();
            let made = format!("{ty}.{case}({})", args.join(", "));
            self.direct_object(&name, ty, &slots, &made);
            let _ = writeln!(
                objects,
                "  if k == \"{case}\" {{\n    a = {name}(s, @i, depth) {OR_FAIL}\n    more = {more}(s, @i, 125) {OR_FAIL}\n    ensure !more else {{ fail \"\" }}\n    return a\n  }}"
            );
        }
        // `"Pending"` or `{"Paid": {…}}`. An object with more keys is not worth to be fast.
        if !words.is_empty() {
            words = format!(
                "  if {}(s, i) == 34 {{\n    k = {text}(s, @i) {OR_FAIL}\n{words}    fail \"\"\n  }}\n",
                "host.sys_byte_at"
            );
        }
        let rest = if objects.is_empty() {
            "  fail \"\"\n".to_owned()
        } else {
            format!(
                "  depth = outer + 1\n  is_filled = {open}(s, @i, 123, 125, outer) {OR_FAIL}\n  ensure is_filled else {{ fail \"\" }}\n  k = {key}(s, @i) {OR_FAIL}\n{objects}  fail \"\"\n"
            )
        };
        let _ = write!(
            self.added,
            "__json_{ty}(s: str, @i: i64, outer: i64) : {ty}! {{\n{words}{rest}}}\n"
        );
    }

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
        let shown = plain(&ty.text(self.interner))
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

    fn structure(&mut self, s: &'a StructDef) {
        let ty = self.word(s.name);
        self.direct_structure(s, &ty);
        let shown = plain(self.interner.resolve(s.name)).into_owned();
        if let Some(refinement) = &s.refinement {
            let value = self.checked(&refinement.base, "v", "{at}");
            self.line(format_args!("{PREFIX}{ty}(v, at: str) : {ty}! {{"));
            self.direct_reader(s.name, &ty);
            self.line(format_args!(
                "  a = {value}\n  {ty}.of(a) or err {{ fail at == \"\" ? \"{{err}}\" : \"{{at}}: {{err}}\" }}\n}}"
            ));
            return;
        }
        self.header(&ty);
        self.direct_reader(s.name, &ty);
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
    fn sum(&mut self, s: &'a SumDef) {
        let ty = self.word(s.name);
        self.direct_sum(s, &ty);
        let shown = plain(self.interner.resolve(s.name)).into_owned();
        self.header(&ty);
        self.direct_reader(s.name, &ty);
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
        match name.as_deref() {
            Some("_") => source.to_owned(),
            Some(scalar @ ("i64" | "bool" | "str")) => call(scalar),
            Some("f64" | "f32") => call("f64"),
            Some("i128") => call("i64"),
            Some(int) if let Some((lo, hi)) = scalar_range(int) => {
                format!("__as_int({source}, \"{at}\", \"{int}\", {lo}, {hi}) {fallible}")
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

/// From what to what the whole numbers of the type `name` go, if they are data from outside.
fn scalar_range(name: &str) -> Option<(i64, i64)> {
    Some(match name {
        "i64" | "i128" => (i64::MIN, i64::MAX),
        "i8" => (i8::MIN.into(), i8::MAX.into()),
        "i16" => (i16::MIN.into(), i16::MAX.into()),
        "i32" => (i32::MIN.into(), i32::MAX.into()),
        "u8" => (0, u8::MAX.into()),
        "u16" => (0, u16::MAX.into()),
        "u32" => (0, u32::MAX.into()),
        "u64" | "usize" => (0, i64::MAX),
        "isize" => (i64::MIN + 1, i64::MAX),
        _ => return None,
    })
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
