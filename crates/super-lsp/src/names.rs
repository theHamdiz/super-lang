//! Where a name of the program is written: references and rename, over the files of a workspace.

use crate::generics;
use crate::protocol::{Request, Response};
use crate::server::{
    AnalyzeDoc, LspServer, is_hash_form, location_json, name_span_within, path_to_uri,
    request_position, same_file, span_range_json, uri_to_path,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use super_core::{Diagnostics, Interner, SourceFile, Span, SymId, names::plain};
use super_frontend::ast::{Expr, Function, Item, Member, MemberKind, Stmt, WhenPattern};
use super_frontend::text::{braces, hole_code};
use super_frontend::walk::{Rewrite, walk_body, walk_expr, walk_pattern, walk_stmt};
use super_frontend::{Lexer, Parser, Token, TokenKind, is_verify_sidecar, resolve_sidecar_primary};

/// Files looked at for one request.
const MAX_FILES: usize = 5000;

/// Folders looked into, the nearest first: a file outside of any project may lie in a folder with
/// everything the user has.
const MAX_FOLDERS: usize = 2000;

/// What a name stands for.
#[derive(Clone, Debug)]
enum Target {
    /// A variable or parameter, defined at the span; the other one is the item it is in.
    Local(Span, Span),
    /// A top-level name of the file, and whether other files can use it.
    Global { home: PathBuf, exported: bool },
}

/// One file and the places of the name in it.
struct Found {
    uri: String,
    file: SourceFile,
    places: Vec<Place>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Place {
    span: Span,
    definition: bool,
    /// `{host}` stands for `{host: host}`: the field keeps its name.
    pun: bool,
}

impl LspServer {
    pub(crate) fn references(&self, req: Request) -> String {
        let with_definition = req.params["context"]["includeDeclaration"]
            .as_bool()
            .unwrap_or(true);
        let found = self.name_at(&req).and_then(|name| self.find(&name));
        let locations: Vec<Value> = (found.unwrap_or_default().iter())
            .flat_map(|found| {
                (found.places.iter())
                    .filter(|place| with_definition || !place.definition)
                    .map(|place| location_json(&found.uri, &found.file, place.span))
            })
            .collect();
        serde_json::to_string(&Response::result(req.id, Value::Array(locations))).unwrap()
    }

    pub(crate) fn prepare_rename(&self, req: Request) -> String {
        let answer = self.name_at(&req).map(|name| {
            json!({ "range": span_range_json(&name.file, name.span), "placeholder": name.text })
        });
        respond(req, answer)
    }

    pub(crate) fn rename(&self, req: Request) -> String {
        let new = req.params["newName"].as_str().unwrap_or("").to_owned();
        let answer = self
            .name_at(&req)
            .and_then(|name| self.rename_to(&name, &new));
        respond(req, answer)
    }

    fn rename_to(&self, name: &Name, new: &str) -> Result<Value, String> {
        if !is_name(new) {
            return Err(format!("`{new}` cannot be a name"));
        }
        let found = self.find(name)?;
        let mut changes = serde_json::Map::new();
        let mut texts = HashMap::new();
        for found in &found {
            let within = match &name.target {
                Target::Local(_, item) => *item,
                Target::Global { .. } => whole(&found.file.text),
            };
            if (names_in(&found.file.text).iter())
                .any(|seen| seen.text == new && !seen.member && inside(seen.span, within))
            {
                let file = found.file.path.rsplit('/').next().unwrap_or("");
                return Err(format!("`{new}` is already a name in `{file}`"));
            }
            let mut text = found.file.text.to_string();
            let mut edits = Vec::new();
            for place in &found.places {
                let written = match place.pun {
                    true => format!("{}: {new}", name.text),
                    false => new.to_owned(),
                };
                edits.push(json!({
                    "range": span_range_json(&found.file, place.span),
                    "newText": written,
                }));
            }
            for place in found.places.iter().rev() {
                let range = place.span.lo.as_usize()..place.span.hi.as_usize();
                match place.pun {
                    true => text.insert_str(range.end, &format!(": {new}")),
                    false => text.replace_range(range, new),
                }
            }
            changes.insert(found.uri.clone(), Value::Array(edits));
            texts.insert(found.uri.clone(), text);
        }
        // The compiler has the last word: what was right before has to be right after.
        let after = self.with_texts(&texts);
        for (uri, text) in &texts {
            let before = self.text_of(uri).unwrap_or_default();
            let known: usize = errors(&self.analyze_doc(uri, &before)).len();
            let now = errors(&after.analyze_doc(uri, text));
            if now.len() > known {
                let why = now.first().cloned().unwrap_or_default();
                return Err(format!("`{new}` does not work here: {}", plain(&why)));
            }
        }
        Ok(json!({ "changes": changes }))
    }

    /// This server with other texts for some files.
    fn with_texts(&self, texts: &HashMap<String, String>) -> LspServer {
        let mut other = LspServer::new();
        other.docs.clone_from(&self.docs);
        for (uri, text) in texts {
            let path = uri_to_path(uri);
            other
                .docs
                .retain(|open, _| match (&path, uri_to_path(open)) {
                    (Some(path), Some(open)) => !same_file(path, &open),
                    _ => open != uri,
                });
            other.docs.insert(uri.clone(), text.clone());
        }
        other
    }

    fn text_of(&self, uri: &str) -> Option<String> {
        let open = self.docs.get(uri).cloned();
        open.or_else(|| std::fs::read_to_string(uri_to_path(uri)?).ok())
    }

    /// The name under the cursor, or why it cannot be followed.
    fn name_at(&self, req: &Request) -> Result<Name, String> {
        let uri = req.params["textDocument"]["uri"].as_str().unwrap_or("");
        let text = self.docs.get(uri).cloned().unwrap_or_default();
        let file = SourceFile::new(uri, &text);
        let at = request_position(req, &file).as_usize();
        let nothing = || "there is no name here".to_owned();
        let names = names_in(&text);
        // The cursor may stand after the last letter.
        let mut near = names
            .iter()
            .filter(|seen| (seen.span.lo.as_usize()..=seen.span.hi.as_usize()).contains(&at));
        let seen = near.next_back().ok_or_else(nothing)?;
        let span = seen.span;
        let word = seen.text.clone();
        let other = seen.member || seen.label;
        let doc = self.analyze_doc(uri, &text);
        let own = uri_to_path(uri).unwrap_or_else(|| PathBuf::from(uri));
        let item = (doc.module.items.iter().map(Item::span))
            .find(|item| item.file_index() == 0 && inside(span, *item));
        let local = attributions(&doc, &text, &word).remove(&(span.lo.0, span.hi.0));
        let target = match local {
            _ if word == "self" => return Err("`self` is the only name for it".to_owned()),
            Some(Owner::Local(definition)) => {
                Target::Local(definition, item.unwrap_or_else(|| whole(&text)))
            }
            Some(Owner::Implicit) => {
                return Err(format!("`{word}` has no definition: the language gives it"));
            }
            _ => {
                let target = global(&doc, &word, &own);
                let modules = match &target {
                    Some(Target::Global { home, .. }) => module_names(&text, &doc, home),
                    _ => Vec::new(),
                };
                let places = places(&doc, &text, &word, Owner::Global, whole(&text), &modules);
                let here = places.iter().any(|place| place.span == span);
                target.filter(|_| here).ok_or_else(|| match other {
                    true => format!("`{word}` is a field, a method or a variant; only variables, functions, constants and types can be followed"),
                    false => format!("`{word}` is not defined in this program"),
                })?
            }
        };
        // Its names are changed only from inside.
        let library = |path: &Path| {
            path.starts_with("stdlib:") || (doc.std_root.iter()).any(|root| path.starts_with(root))
        };
        if let Target::Global { home, .. } = &target
            && library(home)
            && !library(&own)
        {
            return Err(format!("`{word}` belongs to the standard library"));
        }
        Ok(Name {
            uri: uri.to_owned(),
            file,
            text: word,
            span,
            target,
        })
    }

    fn find(&self, name: &Name) -> Result<Vec<Found>, String> {
        let (home, exported) = match &name.target {
            Target::Local(definition, item) => {
                let doc = self.analyze_doc(&name.uri, &name.file.text);
                let own = Owner::Local(*definition);
                let places = places(&doc, &name.file.text, &name.text, own, *item, &[]);
                return Ok(vec![Found {
                    uri: name.uri.clone(),
                    file: name.file.clone(),
                    places,
                }]);
            }
            Target::Global { home, exported } => (home, *exported),
        };
        let own = uri_to_path(&name.uri).unwrap_or_else(|| PathBuf::from(&name.uri));
        let mut files = BTreeMap::from([(own.clone(), name.uri.clone())]);
        let add = |path: PathBuf, files: &mut BTreeMap<PathBuf, String>| {
            if !files.keys().any(|known| same_file(known, &path)) {
                let open = self.docs.keys();
                let open = open
                    .filter(|uri| uri_to_path(uri).is_some_and(|open| same_file(&open, &path)))
                    .min();
                let uri = open.cloned().unwrap_or_else(|| path_to_uri(&path));
                files.insert(path, uri);
            }
        };
        add(home.clone(), &mut files);
        for path in self.workspace_files(home) {
            if exported || is_verify_sidecar(&path) {
                add(path, &mut files);
            }
        }
        let mut out = Vec::new();
        for (path, uri) in files {
            let Some(text) = self.text_of(&uri).filter(|text| text.contains(&name.text)) else {
                continue;
            };
            if !same_file(&module_of(&path), home) && !may_import(&text, home) {
                continue;
            }
            let doc = self.analyze_doc(&uri, &text);
            match global(&doc, &name.text, &path) {
                Some(Target::Global { home: other, .. }) if same_file(&other, home) => {}
                _ => continue,
            }
            let modules = module_names(&text, &doc, home);
            let places = places(
                &doc,
                &text,
                &name.text,
                Owner::Global,
                whole(&text),
                &modules,
            );
            if !places.is_empty() {
                let file = SourceFile::new(path.display().to_string(), text);
                out.push(Found { uri, file, places });
            }
        }
        Ok(out)
    }

    /// The `.sr` files of the workspace, or of the project around `home`.
    fn workspace_files(&self, home: &Path) -> Vec<PathBuf> {
        let around = home.parent().unwrap_or(Path::new("."));
        let project = (around.ancestors())
            .find(|dir| dir.join("Pod.toml").is_file())
            .unwrap_or(around);
        let mut pending = VecDeque::from([project.to_path_buf()]);
        pending.extend(
            (self.roots.iter())
                .filter(|root| home.starts_with(root))
                .cloned(),
        );
        let mut seen = HashSet::new();
        let mut files = Vec::new();
        while let Some(dir) = pending.pop_front() {
            if seen.len() >= MAX_FOLDERS || files.len() >= MAX_FILES {
                break;
            }
            if !seen.insert(dir.clone()) {
                continue;
            }
            for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let path = entry.path();
                let name = entry.file_name();
                let name = name.to_string_lossy();
                // Links are not followed: they may lead in a circle.
                match entry.file_type() {
                    Ok(kind) if kind.is_dir() => {
                        if !name.starts_with('.') && name != "target" && name != "node_modules" {
                            pending.push_back(path);
                        }
                    }
                    Ok(_) if name.ends_with(".sr") => files.push(path),
                    _ => {}
                }
            }
        }
        files.sort();
        files.dedup();
        files
    }
}

/// The name a request is about.
struct Name {
    uri: String,
    file: SourceFile,
    text: String,
    span: Span,
    target: Target,
}

fn respond(req: Request, answer: Result<Value, String>) -> String {
    let response = match answer {
        Ok(value) => Response::result(req.id, value),
        // RequestFailed of the protocol: the editor shows the message.
        Err(why) => Response::error(req.id, -32803, why),
    };
    serde_json::to_string(&response).unwrap()
}

fn errors(doc: &AnalyzeDoc) -> Vec<String> {
    (doc.diagnostics.iter())
        .filter(|d| d.severity == super_core::Severity::Error)
        .map(|d| d.message.clone())
        .collect()
}

fn whole(text: &str) -> Span {
    Span::from_offsets(0, text.len() as u32)
}

fn inside(span: Span, outer: Span) -> bool {
    outer.lo <= span.lo && span.hi <= outer.hi
}

fn is_name(text: &str) -> bool {
    let mut interner = Interner::new();
    let mut diagnostics = Diagnostics::new();
    let tokens = Lexer::new(text, &mut interner, &mut diagnostics).tokenize();
    let one = matches!(&tokens[..], [name, end]
        if name.kind == TokenKind::Ident && end.kind == TokenKind::Eof);
    one && text != "_" && text != "self" && !diagnostics.has_errors()
}

/// The top-level name `word` as the file of `doc` sees it.
fn global(doc: &AnalyzeDoc, word: &str, own: &Path) -> Option<Target> {
    // A module and the files with its laws see each other's names without an import.
    let home = module_of(own);
    let exported = (doc.module.items.iter())
        .filter(|item| item_name(item, &doc.interner).as_deref() == Some(word))
        .filter(|item| match item.span().file_index() {
            0 => true,
            file => (doc.sources.get(&file))
                .is_some_and(|file| same_file(&module_of(Path::new(&file.path)), &home)),
        })
        .map(is_exported)
        .next();
    if let Some(exported) = exported {
        return Some(Target::Global { home, exported });
    }
    let named = |sym| plain(doc.interner.resolve(sym)) == word;
    let origin = (doc.symbol_origins.iter())
        .find(|(sym, origin)| named(**sym) && !origin.path.as_os_str().is_empty())?;
    Some(Target::Global {
        home: module_of(&origin.1.path),
        exported: true,
    })
}

/// Can a file with this text see the names of the module at `home`? Only what it imports is looked
/// at, so that not every file with the word in it has to be checked in full.
fn may_import(text: &str, home: &Path) -> bool {
    let (module, _) = parse(text);
    // `use std.sys` can stand for a whole folder.
    let own = home.file_stem().into_iter();
    let names: Vec<_> = (own.chain(home.ancestors().skip(1).take(2).filter_map(Path::file_name)))
        .filter_map(|name| name.to_str())
        .collect();
    module.items.iter().any(|item| match item {
        Item::Use(import) => {
            let written = text.get(import.span.lo.as_usize()..import.span.hi.as_usize());
            written.is_none_or(|written| names.iter().any(|name| written.contains(name)))
        }
        _ => false,
    })
}

fn module_of(path: &Path) -> PathBuf {
    let laws = is_verify_sidecar(path);
    (laws.then(|| resolve_sidecar_primary(path)).flatten()).unwrap_or_else(|| path.to_path_buf())
}

fn is_exported(item: &Item) -> bool {
    match item {
        Item::Function(f) => f.exported,
        Item::Binding(b) => b.exported,
        Item::Struct(s) => s.exported,
        Item::Sum(s) => s.exported,
        Item::Trait(t) => t.exported,
        _ => false,
    }
}

/// What the compiler says a name refers to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Owner {
    Local(Span),
    Implicit,
    Global,
}

/// Every place of `word` that the compiler has seen as a value, with what it refers to.
fn attributions(doc: &AnalyzeDoc, text: &str, word: &str) -> HashMap<(u32, u32), Owner> {
    let named = |sym| plain(doc.interner.resolve(sym)) == word;
    // Each type made of a generic one has a copy of its code. The source has it once.
    let once = |span: Span| span.with_expansion_mark(0);
    let items: HashSet<Span> = (doc.module.items.iter())
        .map(|item| once(item.span()))
        .collect();
    let inside_item = |definition: Span| {
        definition.file_index() == 0
            && !items.contains(&definition)
            && items
                .iter()
                .any(|item| item.file_index() == 0 && inside(definition, *item))
    };
    // `it`, `index` and `err` stand for something without being written anywhere.
    let written: HashSet<Span> = (doc.typed.symbols.iter())
        .filter(|symbol| named(symbol.name) && word != "err")
        .map(|symbol| once(symbol.def_span))
        .filter(|definition| inside_item(*definition))
        .collect();
    let mut out: HashMap<_, _> = (generics::places(text, word).into_iter())
        .map(|(at, declared)| ((at.lo.0, at.hi.0), Owner::Local(declared)))
        .collect();
    let mut add = |at: Span, owner| {
        if let Some(at) = name_span_within(text, at, word) {
            out.entry((at.lo.0, at.hi.0)).or_insert(owner);
        }
    };
    let references = doc.typed.symbol_references.iter();
    for reference in references.filter(|reference| named(reference.name)) {
        if reference.span.file_index() != 0 {
            continue;
        }
        let definition = once(reference.def_span);
        let owner = match (written.contains(&definition), inside_item(definition)) {
            (true, _) => Owner::Local(definition),
            (false, true) => Owner::Implicit,
            (false, false) => Owner::Global,
        };
        add(reference.span, owner);
    }
    for definition in written {
        add(definition, Owner::Local(definition));
    }
    out
}

fn places(
    doc: &AnalyzeDoc,
    text: &str,
    word: &str,
    owner: Owner,
    within: Span,
    modules: &[String],
) -> Vec<Place> {
    let known = attributions(doc, text, word);
    let definition = match owner {
        Owner::Local(span) => name_span_within(text, span, word),
        Owner::Implicit => None,
        Owner::Global => (doc.module.items.iter())
            .filter(|item| item.span().file_index() == 0 && !matches!(item, Item::Use(_)))
            .filter(|item| item_name(item, &doc.interner).as_deref() == Some(word))
            .find_map(|item| name_span_within(text, item.span(), word)),
    };
    let is_definition =
        |span: Span| definition.is_some_and(|at| (at.lo, at.hi) == (span.lo, span.hi));
    let mut out = Vec::new();
    for seen in names_in(text) {
        if seen.text != word || !inside(seen.span, within) {
            continue;
        }
        let mine = match known.get(&(seen.span.lo.0, seen.span.hi.0)) {
            Some(other) => *other == owner,
            None if is_definition(seen.span) => true,
            None if seen.member => {
                owner == Owner::Global && seen.module.is_some_and(|name| modules.contains(&name))
            }
            None => owner == Owner::Global && !seen.label,
        };
        if mine {
            out.push(Place {
                span: seen.span,
                definition: is_definition(seen.span),
                pun: seen.pun,
            });
        }
    }
    out
}

fn item_name(item: &Item, names: &Interner) -> Option<String> {
    let name = match item {
        Item::Function(f) => f.name,
        Item::Binding(b) => b.name,
        Item::Struct(s) => s.name,
        Item::Sum(s) => s.name,
        Item::Trait(t) => t.name,
        Item::State(s) => s.name,
        Item::Use(_) | Item::Test(_) | Item::Macro(_) | Item::Extend(_) => return None,
    };
    Some(plain(generics::base(names.resolve(name))).into_owned())
}

/// The names under which `text` can write `module.name` for the module at `home`.
fn module_names(text: &str, doc: &AnalyzeDoc, home: &Path) -> Vec<String> {
    let (module, names) = parse(text);
    (module.items.iter())
        .filter_map(|item| match item {
            Item::Use(import) => Some(import),
            _ => None,
        })
        .filter(|import| {
            (doc.import_targets.iter()).any(|target| {
                (target.span.lo, target.span.hi) == (import.span.lo, import.span.hi)
                    && same_file(&target.path, home)
            })
        })
        .filter_map(|import| import.alias.or(import.path.last().copied()))
        .map(|name| names.resolve(name).to_owned())
        .collect()
}

/// Does `text` declare the compile-time constant `#name`?
pub(crate) fn has_constant(text: &str, name: &str) -> bool {
    let (module, names) = parse(text);
    module
        .items
        .iter()
        .any(|item| matches!(item, Item::Binding(b) if b.comptime && names.resolve(b.name) == name))
}

pub(crate) fn parse(text: &str) -> (super_frontend::Module, Interner) {
    let mut interner = Interner::new();
    let mut diagnostics = Diagnostics::new();
    let tokens = Lexer::new(text, &mut interner, &mut diagnostics).tokenize();
    let module = Parser::new(&tokens, text, &mut interner, &mut diagnostics).parse_module();
    (module, interner)
}

/// A name as it is written.
#[derive(Clone, Debug)]
pub(crate) struct Seen {
    pub text: String,
    pub span: Span,
    /// After a dot, or declared inside a type.
    pub member: bool,
    /// The `name` of `name.` before it: it could be a module.
    pub module: Option<String>,
    /// Behind a `#` that is no attribute and no form of the language: `#LIMIT`.
    pub hashed: bool,
    /// Before a colon: the name of a field, unless the compiler knows better.
    pub label: bool,
    pub pun: bool,
}

/// Every name in `text`, also in the holes of strings.
pub(crate) fn names_in(text: &str) -> Vec<Seen> {
    let mut out = Vec::new();
    scan(text, &|at| at, &mut out);
    let (mut module, names) = parse(text);
    let mut parts = Parts::default();
    for item in &mut module.items {
        parts.item(item);
    }
    let members: HashSet<_> = (parts.members.iter())
        .filter_map(|(name, span)| name_span_within(text, *span, names.resolve(*name)))
        .map(|at| (at.lo.0, at.hi.0))
        .collect();
    let attribute = |at: Span| {
        parts
            .attributes
            .iter()
            .any(|attribute| inside(at, *attribute))
    };
    let is_macro = |name: &str| {
        module
            .items
            .iter()
            .any(|item| matches!(item, Item::Macro(m) if names.resolve(m.name) == name))
    };
    out.retain(|seen| !seen.hashed || !attribute(seen.span) && !is_macro(&seen.text));
    out.sort_by_key(|seen| (seen.span.lo, seen.span.hi));
    out.dedup_by_key(|seen| (seen.span.lo, seen.span.hi));
    for seen in &mut out {
        let braced = parts
            .patterns
            .iter()
            .any(|pattern| inside(seen.span, *pattern))
            && !seen.label
            && !seen.member
            && alone_in_braces(text, seen.span);
        let at = (seen.span.lo.0, seen.span.hi.0);
        seen.pun = braced || !seen.member && !seen.label && parts.puns.contains(&at);
        seen.member |= members.contains(&at);
    }
    out
}

/// Between `{` or `,` and `,` or `}`.
fn alone_in_braces(text: &str, span: Span) -> bool {
    let before = text[..span.lo.as_usize()].trim_end().chars().next_back();
    let after = text[span.hi.as_usize()..].trim_start().chars().next();
    matches!(before, Some('{' | ',')) && matches!(after, Some('}' | ','))
}

/// Whether braces in a text hold an expression, and not just braces.
fn is_code(inner: &str) -> bool {
    let mut interner = Interner::new();
    let mut diagnostics = Diagnostics::new();
    let text = format!("x = (\n{inner}\n)");
    let tokens = Lexer::new(&text, &mut interner, &mut diagnostics).tokenize();
    Parser::new(&tokens, &text, &mut interner, &mut diagnostics).parse_module();
    !diagnostics.has_errors()
}

fn scan(code: &str, at: &dyn Fn(u32) -> u32, out: &mut Vec<Seen>) {
    let mut interner = Interner::new();
    let tokens = Lexer::new(code, &mut interner, &mut Diagnostics::new()).tokenize();
    let kind = |i: Option<usize>| i.and_then(|i| tokens.get(i)).map(|t: &Token| t.kind);
    let written = |token: &Token| {
        (code.get(token.span.lo.as_usize()..token.span.hi.as_usize())).unwrap_or("")
    };
    for (i, token) in tokens.iter().enumerate() {
        if token.kind == TokenKind::String && written(token).starts_with('"') {
            let inside = token.span.lo.as_usize() + 1..token.span.hi.as_usize() - 1;
            for hole in braces(&code[inside.clone()]) {
                let start = inside.start + hole.start;
                // A quote in a hole is written `\"`.
                let (code, places) = hole_code(&code[start..inside.start + hole.end]);
                let within = |i: u32| places.get(i as usize).copied().unwrap_or(i);
                if is_code(&code) {
                    scan(&code, &|i| at(start as u32 + within(i)), out);
                }
            }
        }
        let hashed = kind(i.checked_sub(1)) == Some(TokenKind::Hash);
        if token.kind != TokenKind::Ident || hashed && is_hash_form(written(token)) {
            continue;
        }
        let member = kind(i.checked_sub(1)) == Some(TokenKind::Dot);
        let qualified = member
            && kind(i.checked_sub(2)) == Some(TokenKind::Ident)
            && kind(i.checked_sub(3)) != Some(TokenKind::Dot);
        out.push(Seen {
            text: written(token).to_owned(),
            span: Span::from_offsets(at(token.span.lo.0), at(token.span.hi.0 - 1) + 1),
            member,
            hashed,
            module: qualified.then(|| written(&tokens[i - 2]).to_owned()),
            label: !hashed && kind(Some(i + 1)) == Some(TokenKind::Colon),
            pun: false,
        });
    }
}

/// The parts of a file that its tokens alone do not show.
#[derive(Default)]
struct Parts {
    /// Methods and variants where they are declared.
    members: Vec<(SymId, Span)>,
    puns: HashSet<(u32, u32)>,
    /// `#get("/")` before a function, and what else stands before an item.
    attributes: Vec<Span>,
    /// Patterns and destructuring statements, where `{a}` stands for `{a: a}` too.
    patterns: Vec<Span>,
}

impl Parts {
    fn item(&mut self, item: &mut Item) {
        let attributes = match item {
            Item::Function(f) => &f.attrs,
            Item::Binding(b) => &b.attrs,
            Item::Struct(s) | Item::Extend(s) => &s.attrs,
            _ => &Vec::new(),
        };
        self.attributes.extend(attributes.iter().map(|a| a.span));
        match item {
            Item::Function(f) => walk_body(self, &mut f.body),
            Item::Binding(b) => self.expr(&mut b.value),
            Item::State(s) => self.expr(&mut s.value),
            Item::Test(t) => self.block(&mut t.body),
            Item::Struct(s) | Item::Extend(s) => {
                self.constants(&mut s.members);
                for default in s.fields.iter_mut().filter_map(|f| f.default.as_mut()) {
                    self.expr(default);
                }
                self.methods(&mut s.methods);
            }
            Item::Sum(s) => {
                self.constants(&mut s.members);
                (self.members).extend(
                    s.variants
                        .iter()
                        .map(|variant| (variant.name, variant.span)),
                );
                self.methods(&mut s.methods);
            }
            Item::Trait(t) => self.constants(&mut t.members),
            Item::Use(_) | Item::Macro(_) => {}
        }
    }
}

impl Parts {
    fn constants(&mut self, members: &mut [Member]) {
        for member in members {
            self.members.push((member.name, member.span));
            if let MemberKind::Const {
                value: Some(value), ..
            } = &mut member.kind
            {
                self.expr(value);
            }
        }
    }

    fn methods(&mut self, methods: &mut [Function]) {
        for method in methods {
            self.members.push((method.name, method.span));
            self.attributes.extend(method.attrs.iter().map(|a| a.span));
            walk_body(self, &mut method.body);
        }
    }
}

impl Rewrite for Parts {
    fn expr(&mut self, expr: &mut Expr) {
        match expr {
            Expr::StructLit { fields, .. }
            | Expr::InferredStruct { fields, .. }
            | Expr::Record(fields, _) => {
                for field in fields {
                    // `{a: a}` has the same names, but the second one follows a colon.
                    if let Expr::Ident(name, span) = &field.value
                        && field.name.is_none_or(|field| field == *name)
                    {
                        self.puns.insert((span.lo.0, span.hi.0));
                    }
                }
            }
            _ => {}
        }
        walk_expr(self, expr);
    }

    fn stmt(&mut self, stmt: &mut Stmt) {
        match stmt {
            Stmt::Destructure { span, .. } => self.patterns.push(*span),
            Stmt::When { arms, .. } => {
                for arm in arms.iter_mut() {
                    self.pattern(&mut arm.pattern);
                }
            }
            _ => {}
        }
        walk_stmt(self, stmt);
    }
}

impl Parts {
    fn pattern(&mut self, pattern: &mut WhenPattern) {
        match pattern {
            WhenPattern::VariantBind { span, .. } => self.patterns.push(*span),
            WhenPattern::Tuple { elems, .. } => {
                elems.iter_mut().for_each(|elem| self.pattern(elem));
            }
            other => walk_pattern(self, other),
        }
    }
}
