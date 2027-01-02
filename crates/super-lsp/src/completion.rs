//! `textDocument/completion`: members after a dot, module paths inside `use std…`, and otherwise
//! keywords, compile-time names, declarations and the variables of the function around the cursor.

use crate::generics;
use crate::protocol::{Request, Response};
use crate::server::{
    AnalyzeDoc, LspServer, WORDS, dot_receiver_type, format_fn_signature, format_type,
    is_ident_byte, markdown_doc, request_position, stdlib_import_completion_items,
    stdlib_import_suffix_at, type_accepts_owner,
};
use serde_json::{Value, json};
use std::collections::HashSet;
use super_core::{BytePos, SourceFile, Span, SymId, TypeId, names::plain};
use super_frontend::ast::Item;
use super_frontend::sema::{SymbolKind, TypeKind};

impl LspServer {
    pub(crate) fn completion(&self, req: Request) -> String {
        let uri = req.params["textDocument"]["uri"].as_str().unwrap_or("");
        let mut text = self.docs.get(uri).cloned().unwrap_or_default();
        let pos = request_position(&req, &SourceFile::new(uri, &text));
        let items = match stdlib_import_suffix_at(&text, pos.as_usize()) {
            Some(suffix) => {
                let result = self.analyze_doc(uri, &text);
                let filter = suffix.as_deref().unwrap_or("");
                stdlib_import_completion_items(result.std_root.as_deref(), filter)
            }
            None => match member_start(&text, pos.as_usize()) {
                Some(start) => {
                    // `user.` alone does not parse: finish it, so that `user` has a type. The
                    // name of an array method brings the methods of arrays and maps in.
                    if start == pos.as_usize() {
                        text.insert_str(start, "push");
                    }
                    let doc = self.analyze_doc(uri, &text);
                    let mut items = Vec::new();
                    let at = BytePos(start as u32);
                    if let Some(receiver) = dot_receiver_type(&doc.typed, &text, at) {
                        push_members(&mut items, &doc, receiver);
                    }
                    if items.is_empty() {
                        push_variants(&mut items, &doc, &text[..start]);
                    }
                    push_own(&mut items, &doc, &text[..start]);
                    visible(items)
                }
                None => {
                    let doc = self.analyze_doc(uri, &text);
                    let mut items = WORDS["offers"].as_array().cloned().unwrap_or_default();
                    push_names(&mut items, &doc, pos);
                    let scopes = generics::scopes(&text);
                    for scope in &scopes {
                        if generics::scope_at(&scopes, &scope.name, pos)
                            .is_some_and(|here| here.declared == scope.declared)
                        {
                            let detail = format!("type parameter of {}", scope.of);
                            items.push(item(&scope.name, 25, detail, ""));
                        }
                    }
                    visible(items)
                }
            },
        };
        serde_json::to_string(&Response::result(req.id, Value::Array(items))).unwrap()
    }
}

/// Start of the name being written when it follows a dot: `user.na|`, but not `1.5` or `0..n`.
fn member_start(text: &str, offset: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut start = offset.min(bytes.len());
    while start > 0 && is_ident_byte(bytes[start - 1]) {
        start -= 1;
    }
    let before = text.get(..start)?.strip_suffix('.')?.trim_end();
    let last = before.chars().last()?;
    let number = before
        .rsplit(|c: char| !(c.is_alphanumeric() || c == '_'))
        .next()
        .is_some_and(|word| word.starts_with(|c: char| c.is_ascii_digit()));
    (last != '.' && !number).then_some(start)
}

/// Leave out what the compiler made for itself. A variable that had to make room for a definition
/// goes by the name that the source gives it.
fn visible(mut items: Vec<Value>) -> Vec<Value> {
    for item in &mut items {
        let label = item["label"].as_str().unwrap_or_default();
        if let Some(name) = super_core::names::apart(label) {
            item["label"] = json!(name);
        }
    }
    items.retain(|item| {
        let label = item["label"].as_str().unwrap_or_default();
        !label.contains(super_core::names::SCOPE_MARK) && !label.starts_with("__")
    });
    items
}

/// What the file calls a definition, which may be of another file.
fn labels(doc: &AnalyzeDoc, name: SymId) -> Vec<&str> {
    let names = doc.module.visible.get(&name);
    let names = names.map_or(std::slice::from_ref(&name), Vec::as_slice);
    names.iter().map(|n| doc.interner.resolve(*n)).collect()
}

/// Functions, types, module bindings, and the variables of the declaration around `pos`.
fn push_names(items: &mut Vec<Value>, doc: &AnalyzeDoc, pos: BytePos) {
    let (typed, interner) = (&doc.typed, &doc.interner);
    let made = |name: &super_core::SymId| doc.module.generics.origin.contains_key(name);
    for pattern in &doc.module.generics.patterns {
        let (name, kind) = match pattern {
            Item::Struct(s) => (s.name, 22),
            Item::Sum(s) => (s.name, 13),
            Item::Function(f) => (f.name, 3),
            _ => continue,
        };
        for label in labels(doc, name) {
            let detail = format!("{label}{}", generics::params_of(pattern, interner));
            items.push(item(label, kind, detail, ""));
        }
    }
    for (name, info) in &typed.functions {
        if info.owner.is_none() && !made(name) {
            for label in labels(doc, *name) {
                let detail = format_fn_signature(typed, interner, label, info);
                let docs = interner.resolve(info.docs);
                items.push(item(label, 3, detail, docs));
            }
        }
    }
    for (name, ty) in typed.structs.iter().filter(|(name, _)| !made(name)) {
        for label in labels(doc, *name) {
            let detail = typed.condition(*ty, interner);
            items.push(item(label, 22, detail.unwrap_or("struct".into()), ""));
        }
    }
    for name in typed.sums.keys().filter(|name| !made(name)) {
        for label in labels(doc, *name) {
            items.push(item(label, 13, "sum type".into(), ""));
        }
    }
    for declared in &doc.module.items {
        if let Item::Binding(b) = declared
            && b.span.file_index() != 0
            && let Some(info) = typed.bindings.get(&b.name)
        {
            for label in labels(doc, b.name) {
                items.push(item(label, 21, format_type(typed, interner, info.ty), ""));
            }
        }
    }
    let around = doc
        .module
        .items
        .iter()
        .map(|item| item.span())
        .find(|span| span.file_index() == 0 && span.lo <= pos && pos <= span.hi);
    let mut seen = HashSet::new();
    // Later declarations of a name come first.
    for symbol in typed.symbols.iter().rev() {
        let at: Span = symbol.def_span;
        let near = match symbol.kind {
            SymbolKind::Binding | SymbolKind::Const => true,
            SymbolKind::Import => false,
            _ => around.is_some_and(|span| span.lo <= at.lo && at.lo < pos),
        };
        if near && at.file_index() == 0 && seen.insert(symbol.name) {
            let label = interner.resolve(symbol.name);
            items.push(item(label, 6, format_type(typed, interner, symbol.ty), ""));
        }
    }
}

fn item(label: &str, kind: u8, detail: String, docs: &str) -> Value {
    let mut item = json!({ "label": label, "kind": kind, "detail": detail });
    if let Some(docs) = markdown_doc(docs) {
        item["documentation"] = docs;
    }
    item
}

/// What may follow the dot after a value of type `receiver`.
fn push_members(items: &mut Vec<Value>, doc: &AnalyzeDoc, receiver: TypeId) {
    let (typed, interner) = (&doc.typed, &doc.interner);
    let mut receiver = receiver;
    while let TypeKind::Optional(inner) | TypeKind::Error(inner) = typed.types.get_type(receiver) {
        receiver = *inner;
    }
    if let TypeKind::Module { name } = typed.types.get_type(receiver) {
        return push_exports(items, doc, interner.resolve(*name));
    }
    for (name, info) in &typed.functions {
        let Some(owner) = info.owner else {
            continue;
        };
        let hidden = !info.exported && info.span.file_index() != 0;
        if hidden || !type_accepts_owner(typed, interner, owner, receiver) {
            continue;
        }
        let name = interner.resolve(*name);
        let method = name.rsplit_once('.').map_or(name, |(_, method)| method);
        // `__Array` and `__Map` hold the methods of arrays and maps.
        let owner = interner.resolve(owner).trim_start_matches("__");
        let detail = format_fn_signature(typed, interner, &format!("{owner}.{method}"), info);
        items.push(item(method, 2, detail, interner.resolve(info.docs)));
    }
    match typed.types.get_type(receiver) {
        TypeKind::Struct { fields, .. } => {
            for f in fields.iter().filter(|f| !f.private || f.file == 0) {
                let ty = format_type(typed, interner, f.ty);
                items.push(item(
                    interner.resolve(f.name),
                    5,
                    ty,
                    interner.resolve(f.docs),
                ));
            }
        }
        TypeKind::Sum { name, variants, .. } => {
            for v in variants {
                let label = interner.resolve(v.name);
                let mut detail = format!("{}.{label}", interner.resolve(*name));
                if !v.fields.is_empty() {
                    let fields = v.fields.iter().map(|(name, ty)| {
                        let ty = format_type(typed, interner, *ty);
                        format!("{}: {ty}", interner.resolve(*name))
                    });
                    detail += &format!("({})", fields.collect::<Vec<_>>().join(", "));
                }
                items.push(item(label, 20, detail, interner.resolve(v.docs)));
            }
        }
        _ => {}
    }
}

/// What follows the name of a type: the cases of a generic sum type, `Tree.` before it is known
/// which `Tree[T]` is meant, and `of` for a type with a condition.
fn push_variants(items: &mut Vec<Value>, doc: &AnalyzeDoc, before: &str) {
    let before = before.trim_end().trim_end_matches('.').trim_end();
    let word = before
        .rsplit(|c: char| !(c.is_alphanumeric() || c == '_'))
        .next();
    let (typed, names) = (&doc.typed, &doc.interner);
    let checked = word
        .and_then(|word| typed.structs.get(&names.lookup(word)?))
        .and_then(|ty| typed.refined.get(ty));
    if let (Some(name), Some(refined)) = (word, checked) {
        let base = format_type(typed, names, refined.base);
        let docs = "The value, or an error when it does not meet the condition of the type.";
        items.push(item(
            "of",
            2,
            format!("{name}.of(value: {base}) : {base}!"),
            docs,
        ));
        return;
    }
    let Some(Item::Sum(sum)) = word.and_then(|word| generics::pattern(doc, word)) else {
        return;
    };
    for v in &sum.variants {
        let fields = (v.fields.iter())
            .map(|(name, ty)| format!("{}: {}", names.resolve(*name), ty.text(names)));
        let mut detail = format!("{}.{}", names.resolve(sum.name), names.resolve(v.name));
        if !v.fields.is_empty() {
            detail += &format!("({})", fields.collect::<Vec<_>>().join(", "));
        }
        items.push(item(
            names.resolve(v.name),
            20,
            detail,
            names.resolve(v.docs),
        ));
    }
}

/// The types and constants that belong to the type whose name comes before the dot.
fn push_own(items: &mut Vec<Value>, doc: &AnalyzeDoc, before: &str) {
    let before = before.trim_end().trim_end_matches('.').trim_end();
    let word = before
        .rsplit(|c: char| !(c.is_alphanumeric() || c == '_'))
        .next()
        .unwrap_or_default();
    let names = &doc.interner;
    // `Names.LIMIT` is a value of the module by that name.
    let constants = doc.typed.bindings.iter().filter_map(|(name, info)| {
        let (owner, name) = names.resolve(*name).split_once('.')?;
        let detail = format!("{word}.{name}: {}", format_type(&doc.typed, names, info.ty));
        (plain(owner) == word).then(|| item(name, 21, detail, ""))
    });
    let types = doc.module.generics.settled.iter();
    let types = types.filter_map(|((owner, name), ty)| {
        let name = names.resolve(*name);
        let detail = format!("{word}.{name}: type = {}", ty.text(names));
        (plain(names.resolve(*owner)) == word).then(|| item(name, 7, detail, ""))
    });
    let mut own: Vec<_> = constants.chain(types).collect();
    own.sort_by_key(|item| item["label"].to_string());
    items.extend(own);
}

/// The exported names of module `module`.
fn push_exports(items: &mut Vec<Value>, doc: &AnalyzeDoc, module: &str) {
    let (typed, interner) = (&doc.typed, &doc.interner);
    let is_module = |file: u32| {
        doc.sources.get(&file).is_some_and(|source| {
            let path = std::path::Path::new(&source.path);
            path.file_stem().is_some_and(|stem| stem == module)
        })
    };
    // An import under another name does not tell its file: offer the names of all others.
    let known = doc.sources.keys().any(|file| is_module(*file));
    let from_module = |span: Span| match known {
        true => is_module(span.file_index()),
        false => span.file_index() != 0,
    };
    for (name, info) in &typed.functions {
        if info.owner.is_none() && info.exported && from_module(info.span) {
            let label = &*plain(interner.resolve(*name));
            let detail = format_fn_signature(typed, interner, &format!("{module}.{label}"), info);
            items.push(item(label, 3, detail, interner.resolve(info.docs)));
        }
    }
    for declared in &doc.module.items {
        let (name, kind) = match declared {
            Item::Struct(s) if s.exported && from_module(s.span) => (s.name, 22),
            Item::Sum(s) if s.exported && from_module(s.span) => (s.name, 13),
            Item::Binding(b) if b.exported && from_module(b.span) => (b.name, 6),
            _ => continue,
        };
        let label = &*plain(interner.resolve(name));
        items.push(item(label, kind, format!("{module}.{label}"), ""));
    }
}
