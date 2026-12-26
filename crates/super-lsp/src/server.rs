//! LSP feature handlers backed by the arena frontend.

use crate::generics;
use crate::protocol::{Request, Response};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use super_core::{
    BytePos, Diagnostic, DiagnosticKind, Diagnostics, Interner, Severity, SourceFile, Span, TypeId,
    err::E0503, names::plain,
};
use super_frontend::ast::{Item, Module};
use super_frontend::meta::MetaCache;
use super_frontend::sema::{StorageClass, SymbolInfo, SymbolKind, TypeKind, TypedModule};
use super_frontend::{
    ImportTarget, SolverKind, SymbolOrigin, TokenKind, VerifyOptions, analyze,
    analyze_project_buffers, module_disk_path, module_source_text, stdlib_import_next_segments,
    stdlib_use_completions_for, verify_module,
};
use super_runtime::VmLawExecutor;

pub struct LspServer {
    pub(crate) docs: HashMap<String, String>,
    /// The folders the editor has open.
    pub(crate) roots: Vec<PathBuf>,
    exit: bool,
}

impl LspServer {
    pub fn new() -> Self {
        Self {
            docs: HashMap::new(),
            roots: Vec::new(),
            exit: false,
        }
    }

    pub fn should_exit(&self) -> bool {
        self.exit
    }

    pub fn handle_raw(&mut self, raw: &str) -> Option<String> {
        let req: Request = serde_json::from_str(raw).ok()?;
        self.handle(req)
    }

    pub fn handle(&mut self, req: Request) -> Option<String> {
        match req.method.as_str() {
            "initialize" => {
                let folders = req.params["workspaceFolders"].as_array();
                let folders = folders.into_iter().flatten().map(|folder| &folder["uri"]);
                self.roots = folders
                    .chain([&req.params["rootUri"]])
                    .filter_map(|uri| uri_to_path(uri.as_str()?))
                    .collect();
                Some(
                serde_json::to_string(&Response::result(
                    req.id,
                    json!({
                        "capabilities": {
                            "positionEncoding": "utf-16",
                            "textDocumentSync": { "openClose": true, "change": 2 },
                            "hoverProvider": true,
                            "codeLensProvider": { "resolveProvider": false },
                            "definitionProvider": true,
                            "referencesProvider": true,
                            "renameProvider": { "prepareProvider": true },
                            "inlayHintProvider": true,
                            "signatureHelpProvider": {
                                "triggerCharacters": ["(", ","],
                                "retriggerCharacters": [","]
                            },
                            "documentSymbolProvider": true,
                            "documentFormattingProvider": true,
                            "completionProvider": { "triggerCharacters": [".", "@", "+", "#", "/", "{", ","] },
                            "semanticTokensProvider": {
                                "legend": {
                                    "tokenTypes": [
                                        "namespace", "type", "class", "enum", "interface",
                                        "struct", "typeParameter", "parameter", "variable",
                                        "property", "enumMember", "event", "function",
                                        "method", "macro", "keyword", "modifier", "comment",
                                        "string", "number", "regexp", "operator"
                                    ],
                                    "tokenModifiers": [
                                        "declaration", "definition", "readonly", "static",
                                        "deprecated", "abstract", "async", "modification",
                                        "documentation", "defaultLibrary", "exported"
                                    ]
                                },
                                "full": true
                            }
                        },
                        "serverInfo": { "name": "super-lsp", "version": env!("CARGO_PKG_VERSION") }
                    }),
                ))
                .unwrap(),
            )
            }
            "initialized" | "textDocument/didSave" => None,
            // The editor shows the file of the disk again, without marks.
            "textDocument/didClose" => {
                let uri = req.params["textDocument"]["uri"].as_str()?;
                self.docs.remove(uri);
                Some(Response::notification(
                    "textDocument/publishDiagnostics",
                    json!({ "uri": uri, "diagnostics": [] }),
                ))
            }
            "shutdown" => {
                Some(serde_json::to_string(&Response::result(req.id, Value::Null)).unwrap())
            }
            "exit" => {
                self.exit = true;
                None
            }
            "textDocument/didOpen" => {
                let uri = req.params["textDocument"]["uri"].as_str()?.to_owned();
                let text = req.params["textDocument"]["text"].as_str()?.to_owned();
                self.docs.insert(uri.clone(), text.clone());
                Some(self.publish_diagnostics(&uri, &text))
            }
            "textDocument/didChange" => {
                let uri = req.params["textDocument"]["uri"].as_str()?.to_owned();
                let changes = req.params["contentChanges"].as_array()?;
                let base = self.docs.get(&uri).cloned().unwrap_or_default();
                let text = apply_content_changes(&base, changes);
                self.docs.insert(uri.clone(), text.clone());
                Some(self.publish_diagnostics(&uri, &text))
            }
            "textDocument/hover" => Some(self.hover(req)),
            "textDocument/codeLens" => Some(self.code_lens(req)),
            "textDocument/definition" => Some(self.definition(req)),
            "textDocument/references" => Some(self.references(req)),
            "textDocument/rename" => Some(self.rename(req)),
            "textDocument/prepareRename" => Some(self.prepare_rename(req)),
            "textDocument/inlayHint" => Some(self.inlay_hints(req)),
            "textDocument/signatureHelp" => Some(self.signature_help(req)),
            "textDocument/documentSymbol" => Some(self.document_symbols(req)),
            "textDocument/completion" => Some(self.completion(req)),
            "textDocument/semanticTokens/full" => Some(self.semantic_tokens(req)),
            "textDocument/formatting" => Some(self.formatting(req)),
            _ => {
                if req.id.is_some() {
                    Some(
                        serde_json::to_string(&Response::error(
                            req.id,
                            -32601,
                            format!("method not found: {}", req.method),
                        ))
                        .unwrap(),
                    )
                } else {
                    None
                }
            }
        }
    }

    /// `super fmt` for the whole document: one edit, or none when the text is
    /// already formatted or does not lex.
    fn formatting(&self, req: Request) -> String {
        let uri = req.params["textDocument"]["uri"]
            .as_str()
            .unwrap_or_default();
        let text = self.docs.get(uri).map(String::as_str).unwrap_or_default();
        let edits = match super_frontend::format::format_source(text) {
            Ok(formatted) if formatted != text => {
                let last = text.rsplit('\n').next().unwrap_or_default();
                json!([{
                    "range": {
                        "start": { "line": 0, "character": 0 },
                        "end": {
                            "line": text.matches('\n').count(),
                            "character": last.encode_utf16().count(),
                        },
                    },
                    "newText": formatted,
                }])
            }
            _ => json!([]),
        };
        serde_json::to_string(&Response::result(req.id, edits)).unwrap()
    }

    fn publish_diagnostics(&self, uri: &str, text: &str) -> String {
        let file = SourceFile::new(uri, text);
        let mut result = self.analyze_doc(uri, text);
        if !result.diagnostics.has_errors() {
            verify_inline(&mut result);
        }
        let mut diags: Vec<Value> = (result.diagnostics.iter())
            .filter_map(|d| diagnostic_json(&result, &file, d))
            .collect();
        if !result.diagnostics.has_errors() {
            diags.extend(lint_diagnostics(uri, text));
        }
        Response::notification(
            "textDocument/publishDiagnostics",
            json!({ "uri": uri, "diagnostics": diags }),
        )
    }

    /// Prefer project analysis so `use std.*` / sibling modules resolve like `super check`.
    /// Panics from the frontend must not kill the LSP process (Zed would stop the extension).
    pub(crate) fn analyze_doc(&self, uri: &str, text: &str) -> AnalyzeDoc {
        let uri_owned = uri.to_owned();
        let text_owned = text.to_owned();
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.analyze_doc_inner(&uri_owned, &text_owned)
        })) {
            Ok(doc) => doc,
            Err(_) => {
                // Recover with an empty analysis plus a single diagnostic so the
                // editor stays responsive instead of killing `super-lsp`.
                let mut doc = self.analyze_doc_inner(uri, "");
                doc.diagnostics = Diagnostics::new();
                doc.diagnostics.error_code_help(
                    DiagnosticKind::Other,
                    Span::new(BytePos(0), BytePos(text.len().max(1) as u32)),
                    "E9999",
                    "internal LSP analysis panic (recovered) — try undoing the last edit",
                    "the language server stayed alive; please report a repro if this repeats",
                );
                doc
            }
        }
    }

    fn analyze_doc_inner(&self, uri: &str, text: &str) -> AnalyzeDoc {
        if let Some(path) = uri_to_path(uri) {
            // What is open in the editor counts, also before it is saved.
            let buffers = (self.docs.iter())
                .filter(|(open, _)| *open != uri)
                .filter_map(|(open, text)| {
                    let path = uri_to_path(open)?;
                    Some((super_frontend::modules::real_path(&path), text.clone()))
                })
                .collect();
            let mut pa = analyze_project_buffers(&path, text, buffers);
            // Positions of other files mean nothing in this one.
            let here = |span: Span| span.file_index() == 0;
            pa.typed.symbols.retain(|symbol| here(symbol.def_span));
            (pa.typed.symbol_references).retain(|reference| here(reference.span));
            pa.import_targets.retain(|target| here(target.span));
            return AnalyzeDoc {
                diagnostics: pa.diagnostics,
                typed: pa.typed,
                interner: pa.interner,
                module: pa.module,
                meta_cache: pa.meta_cache,
                std_root: pa.std_root,
                import_targets: pa.import_targets,
                module_docs: pa.module_docs,
                symbol_origins: pa.symbol_origins,
                tokens: pa.tokens,
                entry_dir: pa.entry_dir,
                sources: pa.sources,
            };
        }
        let file = SourceFile::new(uri, text);
        let r = analyze(&file);
        let mut module_docs = HashMap::new();
        if !r.interner.resolve(r.module.docs).is_empty() {
            module_docs.insert(PathBuf::from(uri), r.module.docs);
        }
        AnalyzeDoc {
            diagnostics: r.diagnostics,
            typed: r.typed,
            interner: r.interner,
            module: r.module,
            meta_cache: r.meta_cache,
            std_root: None,
            import_targets: Vec::new(),
            module_docs,
            symbol_origins: HashMap::new(),
            tokens: r.tokens,
            entry_dir: PathBuf::from("."),
            sources: Arc::new(HashMap::from([(0, file)])),
        }
    }

    fn hover(&self, req: Request) -> String {
        let uri = req.params["textDocument"]["uri"].as_str().unwrap_or("");
        let text = self.docs.get(uri).cloned().unwrap_or_default();
        let file = SourceFile::new(uri, &text);
        let line = req.params["position"]["line"].as_u64().unwrap_or(0) as u32;
        let character = req.params["position"]["character"].as_u64().unwrap_or(0) as u32;
        let pos = file.offset_at_lsp(line, character);
        let result = self.analyze_doc(uri, &text);
        let info = hover_at(&result, &file, pos, &text);
        serde_json::to_string(&Response::result(
            req.id,
            json!({
                "contents": {
                    "kind": "markdown",
                    "value": info
                }
            }),
        ))
        .unwrap()
    }

    fn code_lens(&self, req: Request) -> String {
        let uri = req.params["textDocument"]["uri"].as_str().unwrap_or("");
        let text = self.docs.get(uri).cloned().unwrap_or_default();
        let file = SourceFile::new(uri, &text);
        let result = self.analyze_doc(uri, &text);
        let (laws, _proofs) =
            super_frontend::collect_verify_items(&result.module, &result.interner);
        let mut lenses = Vec::new();
        for law in laws.iter().filter(|law| law.span.file_index() == 0) {
            let (line, character) = file.lsp_position(law.span.lo);
            let name = result.interner.resolve(law.name);
            lenses.push(json!({
                "range": {
                    "start": { "line": line, "character": character },
                    "end": { "line": line, "character": character }
                },
                "command": {
                    "title": format!("Verify law `{}`", plain(name)),
                    "command": "super.verifyLaw",
                    "arguments": [uri, name]
                }
            }));
        }
        serde_json::to_string(&Response::result(req.id, json!(lenses))).unwrap()
    }

    fn definition(&self, req: Request) -> String {
        let uri = req.params["textDocument"]["uri"].as_str().unwrap_or("");
        let text = self.docs.get(uri).cloned().unwrap_or_default();
        let file = SourceFile::new(uri, &text);
        let pos = request_position(&req, &file);
        let result = self.analyze_doc(uri, &text);
        let location = definition_location(&result, uri, &file, &text, pos);
        serde_json::to_string(&Response::result(req.id, location.unwrap_or(Value::Null))).unwrap()
    }

    fn inlay_hints(&self, req: Request) -> String {
        let uri = req.params["textDocument"]["uri"].as_str().unwrap_or("");
        let text = self.docs.get(uri).cloned().unwrap_or_default();
        let file = SourceFile::new(uri, &text);
        let result = self.analyze_doc(uri, &text);
        let mut shown = HashSet::new();
        let hints: Vec<Value> = result
            .typed
            .symbols
            .iter()
            .filter(|symbol| {
                matches!(symbol.kind, SymbolKind::Local | SymbolKind::Const)
                    && !declaration_has_type(&text, &result.interner, symbol)
                    && shown.insert((symbol.def_span.lo, symbol.def_span.hi))
            })
            .filter_map(|symbol| {
                let name_span = symbol_name_span(&text, &result.interner, symbol)?;
                let (line, character) = file.lsp_position(name_span.hi);
                Some(json!({
                    "position": { "line": line, "character": character },
                    "label": format!(": {}", type_of(&result, symbol)),
                    "kind": 1,
                    "paddingLeft": false,
                    "paddingRight": true
                }))
            })
            .collect();
        serde_json::to_string(&Response::result(req.id, Value::Array(hints))).unwrap()
    }

    fn signature_help(&self, req: Request) -> String {
        let uri = req.params["textDocument"]["uri"].as_str().unwrap_or("");
        let text = self.docs.get(uri).cloned().unwrap_or_default();
        let file = SourceFile::new(uri, &text);
        let pos = request_position(&req, &file);
        let result = self.analyze_doc(uri, &text);
        let Some((name, active_parameter)) = call_at(&text, pos.as_usize()) else {
            return serde_json::to_string(&Response::result(req.id, Value::Null)).unwrap();
        };
        let bare = name.rsplit('.').next().unwrap_or(name);
        let receiver = name.rfind('.').and_then(|dot| {
            let line_off = text[..pos.as_usize()].rfind(name).unwrap_or(0);
            receiver_type_before_dot(&result.typed, &text, line_off + dot)
        });
        let mut hits: Vec<_> = result
            .typed
            .functions
            .iter()
            .filter(|(sym, _)| {
                let candidate = result.interner.resolve(**sym);
                candidate == name || candidate.rsplit('.').next() == Some(bare)
            })
            .collect();
        if let Some(recv) = receiver {
            let matched: Vec<_> = hits
                .iter()
                .copied()
                .filter(|(_, info)| {
                    info.owner.is_some_and(|owner| {
                        type_accepts_owner(&result.typed, &result.interner, owner, recv)
                    })
                })
                .collect();
            if !matched.is_empty() {
                hits = matched;
            }
        }
        let signatures: Vec<Value> = hits
            .into_iter()
            .take(8)
            .map(|(sym, info)| {
                let label = format_fn_signature(
                    &result.typed,
                    &result.interner,
                    result.interner.resolve(*sym),
                    info,
                );
                let parameters: Vec<Value> = info
                    .params
                    .iter()
                    .map(|(param, ty, mutable)| {
                        json!({
                            "label": format!(
                                "{}{}: {}",
                                if *mutable { "@" } else { "" },
                                result.interner.resolve(*param),
                                format_type(&result.typed, &result.interner, *ty)
                            )
                        })
                    })
                    .collect();
                let mut signature = json!({
                    "label": label,
                    "parameters": parameters
                });
                if let Some(doc) = markdown_doc(result.interner.resolve(info.docs)) {
                    signature["documentation"] = doc;
                }
                signature
            })
            .collect();
        let signature = if signatures.is_empty() {
            Value::Null
        } else {
            json!({
                "signatures": signatures,
                "activeSignature": 0,
                "activeParameter": active_parameter
            })
        };
        serde_json::to_string(&Response::result(req.id, signature)).unwrap()
    }

    fn document_symbols(&self, req: Request) -> String {
        let uri = req.params["textDocument"]["uri"].as_str().unwrap_or("");
        let text = self.docs.get(uri).cloned().unwrap_or_default();
        let file = SourceFile::new(uri, &text);
        let result = self.analyze_doc(uri, &text);
        let symbols: Vec<Value> = (generics::written_items(&result).into_iter())
            .filter_map(|item| document_symbol(item, &result.interner, &file, &text))
            .collect();
        serde_json::to_string(&Response::result(req.id, Value::Array(symbols))).unwrap()
    }

    fn semantic_tokens(&self, req: Request) -> String {
        let uri = req.params["textDocument"]["uri"].as_str().unwrap_or("");
        let text = self.docs.get(uri).cloned().unwrap_or_default();
        let file = SourceFile::new(uri, &text);
        let result = self.analyze_doc(uri, &text);
        // Tokens are emitted from AST/symbol spans (not a greedy numeric scan).
        // Range exprs (`0..len(xs)`) keep full start/end spans in the parser;
        // we do not synthesize a truncated "range" token that stops at hex-looking
        // letters after `..`.
        let mut tokens: Vec<(Span, u32, u32)> = Vec::new();
        for item in generics::written_items(&result) {
            let token = match item {
                Item::Function(function) => {
                    name_span_within(&text, function.span, result.interner.resolve(function.name))
                        .map(|span| (span, 12, 1 | if function.exported { 1 << 10 } else { 0 }))
                }
                Item::Binding(binding) => {
                    name_span_within(&text, binding.span, result.interner.resolve(binding.name))
                        .map(|span| {
                            (
                                span,
                                if binding.comptime { 14 } else { 8 },
                                1 | (if binding.mutable { 1 << 7 } else { 1 << 2 })
                                    | (if binding.comptime { 1 << 3 } else { 0 })
                                    | (if binding.exported { 1 << 10 } else { 0 }),
                            )
                        })
                }
                Item::Struct(def) => {
                    name_span_within(&text, def.span, result.interner.resolve(def.name))
                        .map(|span| (span, 5, 1 | if def.exported { 1 << 10 } else { 0 }))
                }
                Item::Sum(def) => {
                    name_span_within(&text, def.span, result.interner.resolve(def.name))
                        .map(|span| (span, 3, 1 | if def.exported { 1 << 10 } else { 0 }))
                }
                Item::Trait(def) => {
                    name_span_within(&text, def.span, result.interner.resolve(def.name))
                        .map(|span| (span, 5, 1 | if def.exported { 1 << 10 } else { 0 }))
                }
                _ => None,
            };
            if let Some(token) = token {
                tokens.push(token);
            }
        }
        let params: HashSet<String> = (generics::scopes(&text).into_iter())
            .map(|scope| scope.name)
            .collect();
        for (at, declared) in params.iter().flat_map(|name| generics::places(&text, name)) {
            // typeParameter = 6
            let declares = at.lo == declared.lo;
            tokens.push((at, 6, u32::from(declares)));
        }
        for symbol in &result.typed.symbols {
            let Some(span) = symbol_name_span(&text, &result.interner, symbol) else {
                continue;
            };
            let token_type = match symbol.kind {
                SymbolKind::Param => 7,
                SymbolKind::Import => 0,
                _ => 8,
            };
            let modifiers = 1
                | (if symbol.mutable { 1 << 7 } else { 1 << 2 })
                | (if matches!(symbol.storage, StorageClass::ConstExpr) {
                    1 << 3
                } else {
                    0
                });
            tokens.push((span, token_type, modifiers));
        }
        let functions: HashSet<Span> = (result.module.items.iter())
            .filter_map(|item| match item {
                Item::Function(f) => Some(f.span),
                _ => None,
            })
            .collect();
        for reference in &result.typed.symbol_references {
            let mutable = result.typed.symbols.iter().any(|symbol| {
                symbol.name == reference.name
                    && symbol.def_span == reference.def_span
                    && symbol.mutable
            });
            let parameter = result.typed.symbols.iter().any(|symbol| {
                symbol.name == reference.name
                    && symbol.def_span == reference.def_span
                    && symbol.kind == SymbolKind::Param
            });
            // A function is called what it is declared as: function = 12.
            let kind = match functions.contains(&reference.def_span) {
                true => 12,
                false if parameter => 7,
                false => 8,
            };
            tokens.push((reference.span, kind, if mutable { 1 << 7 } else { 1 << 2 }));
        }
        for tok in &result.tokens {
            if !matches!(tok.kind, TokenKind::DocOuter | TokenKind::DocInner) {
                continue;
            }
            if tok.span.hi.as_usize() > text.len() {
                continue;
            }
            // comment = 17, documentation modifier = bit 8
            tokens.push((tok.span, 17, 1 << 8));
        }
        tokens.sort_by_key(|(span, _, _)| (span.lo, span.hi));
        tokens.dedup_by_key(|(span, _, _)| (span.lo, span.hi));

        // Encoded as LSP deltas: line, startChar, length, tokenType, tokenModifiers.
        let mut data: Vec<u32> = Vec::new();
        let mut last_line = 0u32;
        let mut last_char = 0u32;
        for (span, token_type, mods) in tokens {
            // A token stays on its line, so a comment over several becomes several.
            let mut at = span.lo.as_usize();
            let Some(written) = text.get(at..span.hi.as_usize()) else {
                continue;
            };
            for part in written.split('\n') {
                let (line, column) = file.lsp_position(BytePos(at as u32));
                at += part.len() + 1;
                let length = part.trim_end_matches('\r').encode_utf16().count() as u32;
                if length == 0 || (line, column) < (last_line, last_char) {
                    continue;
                }
                let skipped = if line == last_line { last_char } else { 0 };
                data.extend([line - last_line, column - skipped, length, token_type, mods]);
                (last_line, last_char) = (line, column);
            }
        }
        serde_json::to_string(&Response::result(req.id, json!({ "data": data }))).unwrap()
    }
}

impl Default for LspServer {
    fn default() -> Self {
        Self::new()
    }
}

/// Time per law while editing. `super verify` has the full budget.
const INLINE_VERIFY_MS: u64 = 150;

/// Report laws that are certainly wrong (E0502) and proofs that cannot work
/// (E0503). There is no host here, so a law that needs one, or more time, is
/// left to `super verify` and says nothing in the editor.
fn verify_inline(doc: &mut AnalyzeDoc) {
    let has_laws = doc
        .module
        .items
        .iter()
        .any(|i| matches!(i, Item::Function(f) if f.is_verify_only()));
    if !has_laws {
        return;
    }
    let Ok(executor) =
        VmLawExecutor::new(&doc.module, &doc.typed, &doc.interner, &doc.entry_dir, None)
    else {
        return;
    };
    let opts = VerifyOptions {
        solver: SolverKind::Smt,
        timeout_ms: INLINE_VERIFY_MS,
        executor: Some(Arc::new(executor)),
        sources: Arc::clone(&doc.sources),
        ..VerifyOptions::default()
    };
    let report = verify_module(&doc.module, &doc.interner, &mut Diagnostics::new(), &opts);
    for law in report
        .results
        .iter()
        .filter(|r| r.definite && r.span.file_index() == 0)
    {
        doc.diagnostics.error_code(
            DiagnosticKind::Other,
            law.span,
            law.code.unwrap_or(E0503),
            law.message.clone(),
        );
    }
}

pub(crate) struct AnalyzeDoc {
    pub(crate) diagnostics: Diagnostics,
    pub(crate) typed: TypedModule,
    pub(crate) interner: Interner,
    pub(crate) module: Module,
    meta_cache: MetaCache,
    pub(crate) std_root: Option<PathBuf>,
    pub(crate) import_targets: Vec<ImportTarget>,
    module_docs: HashMap<PathBuf, super_core::SymId>,
    pub(crate) symbol_origins: HashMap<super_core::SymId, SymbolOrigin>,
    tokens: Vec<super_frontend::Token>,
    entry_dir: PathBuf,
    pub(crate) sources: Arc<HashMap<u32, SourceFile>>,
}

pub(crate) fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let path = uri.strip_prefix("file://")?.as_bytes();
    let mut out = Vec::with_capacity(path.len());
    let mut i = 0;
    while i < path.len() {
        if path[i] == b'%'
            && let Some(&[high, low]) = path.get(i + 1..i + 3)
        {
            out.push(from_hex(high)? << 4 | from_hex(low)?);
            i += 3;
        } else {
            out.push(path[i]);
            i += 1;
        }
    }
    let mut path = String::from_utf8(out).ok()?;
    // `file:///C:/a.sr`
    if cfg!(windows) && path.starts_with('/') && path.as_bytes().get(2) == Some(&b':') {
        path.remove(0);
    }
    let path = PathBuf::from(path);
    (path.exists() || path.extension().and_then(|e| e.to_str()) == Some("sr")).then_some(path)
}

/// The way back: characters that mean something in a URI are written as escapes.
pub(crate) fn path_to_uri(path: &Path) -> String {
    let text = path.to_string_lossy();
    let mut out = String::from("file://");
    if cfg!(windows) && !text.starts_with('/') {
        out.push('/');
    }
    for byte in text.bytes() {
        match byte {
            b'\\' if cfg!(windows) => out.push('/'),
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'-' | b'.' | b'_' | b'~' | b':' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

pub(crate) fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

fn from_hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[derive(Clone, Copy)]
struct ResolvedSymbol {
    name: super_core::SymId,
    def_span: Span,
}

pub(crate) fn request_position(req: &Request, file: &SourceFile) -> BytePos {
    let line = req.params["position"]["line"].as_u64().unwrap_or(0) as u32;
    let character = req.params["position"]["character"].as_u64().unwrap_or(0) as u32;
    file.offset_at_lsp(line, character)
}

fn span_contains(span: Span, pos: BytePos) -> bool {
    span.lo.0 <= pos.0 && pos.0 < span.hi.0.max(span.lo.0.saturating_add(1))
}

fn symbol_name_span(text: &str, interner: &Interner, symbol: &SymbolInfo) -> Option<Span> {
    name_span_within(text, symbol.def_span, interner.resolve(symbol.name))
}

pub(crate) fn name_span_within(text: &str, span: Span, name: &str) -> Option<Span> {
    let name = &*plain(generics::base(name));
    if name.is_empty() || name.starts_with("__") {
        return None;
    }
    let lo = span.lo.as_usize().min(text.len());
    let hi = span.hi.as_usize().min(text.len());
    let slice = &text[lo..hi];
    for (relative, _) in slice.match_indices(name) {
        let start = lo + relative;
        let end = start + name.len();
        let before = start.checked_sub(1).and_then(|i| text.as_bytes().get(i));
        let after = text.as_bytes().get(end);
        if !before.is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
            && !after.is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
        {
            return Some(Span::from_offsets(start as u32, end as u32));
        }
    }
    None
}

fn resolve_symbol_at(result: &AnalyzeDoc, text: &str, pos: BytePos) -> Option<ResolvedSymbol> {
    for symbol in &result.typed.symbols {
        let Some(name_span) = symbol_name_span(text, &result.interner, symbol) else {
            continue;
        };
        if span_contains(name_span, pos) {
            return Some(ResolvedSymbol {
                name: symbol.name,
                def_span: symbol.def_span,
            });
        }
    }
    if let Some(reference) = result
        .typed
        .symbol_references
        .iter()
        .filter(|reference| span_contains(reference.span, pos))
        .min_by_key(|reference| reference.span.len())
    {
        return Some(ResolvedSymbol {
            name: reference.name,
            def_span: reference.def_span,
        });
    }
    let word = ident_at(text, pos.as_usize())?;
    let bare = word.trim_start_matches(['+', '-', '#', '@']);
    let name = result
        .interner
        .lookup(bare)
        .or_else(|| result.interner.lookup(word))?;

    if let Some(info) = result.typed.functions.get(&name) {
        return Some(ResolvedSymbol {
            name,
            def_span: info.span,
        });
    }
    if let Some(info) = result.typed.bindings.get(&name) {
        return Some(ResolvedSymbol {
            name,
            def_span: info.span,
        });
    }
    if let Some(origin) = result.symbol_origins.get(&name) {
        return Some(ResolvedSymbol {
            name,
            def_span: origin.span,
        });
    }
    None
}

/// Apply LSP `textDocument/didChange` content changes (full or incremental).
fn apply_content_changes(base: &str, changes: &[Value]) -> String {
    let mut doc = base.to_string();
    for change in changes {
        let Some(replacement) = change.get("text").and_then(|t| t.as_str()) else {
            continue;
        };
        let Some(range) = change.get("range") else {
            // Full-document sync: `text` replaces the entire buffer.
            doc = replacement.to_owned();
            continue;
        };
        let file = SourceFile::new("", &doc);
        let start = file.offset_at_lsp(
            range["start"]["line"].as_u64().unwrap_or(0) as u32,
            range["start"]["character"].as_u64().unwrap_or(0) as u32,
        );
        let end = file.offset_at_lsp(
            range["end"]["line"].as_u64().unwrap_or(0) as u32,
            range["end"]["character"].as_u64().unwrap_or(0) as u32,
        );
        let lo = start.as_usize().min(doc.len());
        let hi = end.as_usize().min(doc.len()).max(lo);
        doc.replace_range(lo..hi, replacement);
    }
    doc
}

pub(crate) fn span_range_json(file: &SourceFile, span: Span) -> Value {
    let ((sl, sc), (el, ec)) = file.lsp_span_range(span);
    json!({
        "start": { "line": sl, "character": sc },
        "end": { "line": el, "character": ec }
    })
}

pub(crate) fn location_json(uri: &str, file: &SourceFile, span: Span) -> Value {
    json!({ "uri": uri, "range": span_range_json(file, span) })
}

fn definition_location(
    result: &AnalyzeDoc,
    entry_uri: &str,
    entry_file: &SourceFile,
    text: &str,
    pos: BytePos,
) -> Option<Value> {
    if let Some(import) = result
        .import_targets
        .iter()
        .find(|target| span_contains(target.span, pos))
    {
        return external_location_at(result, &import.path, Span::from_offsets(0, 1));
    }
    let (name, span) = (member_definition(result, text, pos))
        .or_else(|| {
            let symbol = resolve_symbol_at(result, text, pos)?;
            let name = result.interner.resolve(symbol.name);
            Some((
                name.rsplit('.').next().unwrap_or(name).to_owned(),
                symbol.def_span,
            ))
        })
        .or_else(|| type_definition(result, text, pos))?;
    let at = |text: &str| name_span_within(text, span, &name).unwrap_or(span);
    if span.file_index() == 0 {
        return Some(location_json(entry_uri, entry_file, at(text)));
    }
    let other = result.sources.get(&span.file_index())?;
    let path = module_disk_path(Path::new(&other.path), result.std_root.as_deref())?;
    Some(location_json(&path_to_uri(&path), other, at(&other.text)))
}

/// The declaration of the method, field or variant under the cursor, with its name.
fn member_definition(doc: &AnalyzeDoc, text: &str, pos: BytePos) -> Option<(String, Span)> {
    let (lo, hi) = ident_span_at(text, pos.as_usize())?;
    if !preceded_by_dot(text, lo) {
        return None;
    }
    let word = &text[lo..hi];
    let (typed, names) = (&doc.typed, &doc.interner);
    // `Status.Paid`: the name before the dot is the type.
    let before = text[..lo].trim_end().trim_end_matches('.').trim_end();
    let owner = ident_at(before, before.len().checked_sub(1)?).unwrap_or("");
    let receiver = member_receiver_type(typed, names, text, pos);
    let mine = |name: super_core::SymId| {
        receiver.is_some_and(|ty| type_accepts_owner(typed, names, name, ty))
            || plain(generics::base(names.resolve(name))) == owner
    };
    let method = (typed.functions.iter())
        .filter(|(_, info)| info.owner.is_some_and(mine))
        .find(|(key, _)| names.resolve(**key).rsplit('.').next() == Some(word))
        .map(|(_, info)| info.span);
    let part = || {
        doc.module.items.iter().find_map(|item| match item {
            Item::Struct(s) if mine(s.name) => (s.fields.iter())
                .find(|field| plain(names.resolve(field.name)) == word)
                .map(|field| field.span),
            Item::Sum(s) if mine(s.name) => (s.variants.iter())
                .find(|variant| plain(names.resolve(variant.name)) == word)
                .map(|variant| variant.span),
            _ => None,
        })
    };
    Some((word.to_owned(), method.or_else(part)?))
}

/// The declaration of the type, trait or type parameter under the cursor, with its name.
fn type_definition(doc: &AnalyzeDoc, text: &str, pos: BytePos) -> Option<(String, Span)> {
    let word = ident_at(text, pos.as_usize())?;
    let word = word.trim_start_matches(['+', '-', '#', '@']);
    let scopes = generics::scopes(text);
    if let Some(scope) = generics::scope_at(&scopes, word, pos) {
        return Some((word.to_owned(), scope.declared));
    }
    let declared = doc.module.items.iter().filter_map(|item| match item {
        Item::Struct(s) => Some((s.name, s.exported, s.span)),
        Item::Sum(s) => Some((s.name, s.exported, s.span)),
        Item::Trait(t) => Some((t.name, t.exported, t.span)),
        Item::Function(f) => Some((f.name, f.exported, f.span)),
        _ => None,
    });
    declared
        .filter(|(name, ..)| plain(generics::base(doc.interner.resolve(*name))) == word)
        .filter(|(_, exported, span)| *exported || span.file_index() == 0)
        .min_by_key(|(_, _, span)| span.file_index() != 0)
        .map(|(.., span)| (word.to_owned(), span))
}

fn external_location_at(result: &AnalyzeDoc, path: &Path, def_span: Span) -> Option<Value> {
    let uri = path_to_uri(&module_disk_path(path, result.std_root.as_deref())?);
    let src = module_source_text(path, result.std_root.as_deref())?;
    let file = SourceFile::new(&uri, &src);
    Some(location_json(&uri, &file, def_span))
}

fn declaration_has_type(text: &str, interner: &Interner, symbol: &SymbolInfo) -> bool {
    let Some(name_span) = symbol_name_span(text, interner, symbol) else {
        return true;
    };
    let after_name = name_span.hi.as_usize().min(text.len());
    let end = symbol.def_span.hi.as_usize().min(text.len());
    text[after_name..end]
        .split('=')
        .next()
        .is_some_and(|prefix| prefix.contains(':'))
}

fn call_at(text: &str, offset: usize) -> Option<(&str, u32)> {
    let bytes = text.as_bytes();
    let mut depth = 0u32;
    let mut open = None;
    for i in (0..offset.min(bytes.len())).rev() {
        match bytes[i] {
            b')' | b']' | b'}' => depth += 1,
            b'(' if depth == 0 => {
                open = Some(i);
                break;
            }
            b'(' | b'[' | b'{' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    let open = open?;
    let mut end = open;
    while end > 0 && text.as_bytes()[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    let mut start = end;
    while start > 0 {
        let byte = text.as_bytes()[start - 1];
        if byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.') {
            start -= 1;
        } else {
            break;
        }
    }
    let name = &text[start..end];
    if name.is_empty() {
        return None;
    }
    let mut active = 0u32;
    let mut nested = 0u32;
    for byte in &bytes[open + 1..offset.min(bytes.len())] {
        match byte {
            b'(' | b'[' | b'{' => nested += 1,
            b')' | b']' | b'}' => nested = nested.saturating_sub(1),
            b',' if nested == 0 => active += 1,
            _ => {}
        }
    }
    Some((name, active))
}

fn document_symbol(
    item: &Item,
    interner: &Interner,
    file: &SourceFile,
    text: &str,
) -> Option<Value> {
    let (name, kind, span, name_sym) = match item {
        Item::Use(import) => (
            {
                let mut label = import
                    .path
                    .iter()
                    .map(|part| interner.resolve(*part))
                    .collect::<Vec<_>>()
                    .join(".");
                if let Some(alias) = import.alias {
                    label = format!("{label} as {}", interner.resolve(alias));
                }
                label
            },
            2,
            import.span,
            import.alias.or_else(|| import.path.last().copied()),
        ),
        Item::Binding(binding) => (
            interner.resolve(binding.name).to_owned(),
            if binding.comptime { 14 } else { 13 },
            binding.span,
            Some(binding.name),
        ),
        Item::Struct(def) => (
            interner.resolve(def.name).to_owned(),
            23,
            def.span,
            Some(def.name),
        ),
        Item::Extend(def) => {
            let traits: Vec<_> = def.traits.iter().map(|t| interner.resolve(*t)).collect();
            (
                format!("{}: {}", interner.resolve(def.name), traits.join(", ")),
                19,
                def.span,
                Some(def.name),
            )
        }
        Item::Sum(def) => (
            interner.resolve(def.name).to_owned(),
            10,
            def.span,
            Some(def.name),
        ),
        Item::Function(function) => (
            interner.resolve(function.name).to_owned(),
            12,
            function.span,
            Some(function.name),
        ),
        Item::State(state) => (
            interner.resolve(state.name).to_owned(),
            13,
            state.span,
            Some(state.name),
        ),
        Item::Test(test) => (
            format!("test {}", interner.resolve(test.name)),
            12,
            test.span,
            None,
        ),
        Item::Trait(def) => (
            interner.resolve(def.name).to_owned(),
            11,
            def.span,
            Some(def.name),
        ),
        Item::Macro(def) => (
            format!("#{}", interner.resolve(def.name)),
            12,
            def.span,
            Some(def.name),
        ),
    };
    if name.starts_with("__") {
        return None;
    }
    let selection = name_sym
        .and_then(|sym| name_span_within(text, span, interner.resolve(sym)))
        .unwrap_or(span);
    let mut symbol = json!({
        "name": format!("{name}{}", generics::params_of(item, interner)),
        "kind": kind,
        "range": span_range_json(file, span),
        "selectionRange": span_range_json(file, selection)
    });
    if let Some(detail) = item_doc_detail(item, interner) {
        symbol["detail"] = json!(detail);
    }
    Some(symbol)
}

fn item_doc_detail(item: &Item, interner: &Interner) -> Option<String> {
    let docs = match item {
        Item::Function(f) => f.docs,
        Item::Binding(b) => b.docs,
        Item::Struct(s) | Item::Extend(s) => s.docs,
        Item::Sum(s) => s.docs,
        Item::State(s) => s.docs,
        Item::Test(t) => t.docs,
        Item::Trait(t) => t.docs,
        Item::Use(u) => u.docs,
        Item::Macro(m) => m.docs,
    };
    let text = interner.resolve(docs);
    let line = text.lines().find(|line| !line.trim().is_empty())?;
    Some(line.trim().to_string())
}

fn hover_at(result: &AnalyzeDoc, file: &SourceFile, pos: BytePos, text: &str) -> String {
    if let Some(doc) = doc_comment_hover(text, pos.as_usize()) {
        return doc;
    }
    let word = ident_at(text, pos.as_usize());
    let typed = &result.typed;
    let interner = &result.interner;

    // `#get`, `#todo`, `#inline`, … — never resolve as ordinary methods/idents.
    if let Some(macro_card) = hash_macro_hover_at(text, pos.as_usize(), word) {
        return macro_card;
    }

    if let Some(sigil) = sigil_hover(text, pos.as_usize()) {
        return sigil;
    }

    // Soft keywords after `.` are methods/fields (`@app.use`), not import/control forms.
    let after_dot = word
        .and_then(|_| ident_span_at(text, pos.as_usize()))
        .is_some_and(|(lo, _)| preceded_by_dot(text, lo));
    if !after_dot && let Some((title, note)) = word.and_then(keyword_hover) {
        return md_hover(title, note);
    }

    if let Some(builtin) = word.and_then(builtin_type_hover) {
        return builtin;
    }

    if let Some(comptime) = comptime_hover(result, file, pos, text, word) {
        return comptime;
    }

    if let Some(word) = word.filter(|_| !after_dot) {
        let scopes = generics::scopes(text);
        if let Some(scope) = generics::scope_at(&scopes, word, pos) {
            return md_hover(&scope.text, &format!("type parameter of `{}`", scope.of));
        }
    }

    let parameter = typed.symbols.iter().find(|symbol| {
        let name = symbol_name_span(text, interner, symbol);
        symbol.kind == SymbolKind::Param && name.is_some_and(|name| span_contains(name, pos))
    });
    if let Some(parameter) = parameter {
        return format_symbol_card(result, text, file, parameter);
    }

    if let Some(label) = label_hover(text, pos.as_usize(), result, word) {
        return label;
    }

    if let Some(name) = word {
        let bare = name.trim_start_matches(['+', '-', '#', '@']);
        if member_receiver_type(typed, interner, text, pos).is_some()
            && let Some(card) = member_hover(typed, interner, bare, text, pos)
        {
            return card;
        }
    }

    if let Some(symbol) = resolve_symbol_at(result, text, pos)
        && let Some(info) = result
            .typed
            .symbols
            .iter()
            .find(|info| info.name == symbol.name && info.def_span == symbol.def_span)
    {
        return format_symbol_card(result, text, file, info);
    }

    if let Some(name) = word {
        let bare = name.trim_start_matches(['+', '-', '#', '@']);
        let sym = interner.lookup(bare).or_else(|| interner.lookup(name));

        if let Some(sym) = sym {
            if let Some(tid) = typed.structs.get(&sym) {
                return format_struct_card(typed, interner, bare, *tid);
            }
            if let Some(lines) = typed.trait_sigs.get(&sym) {
                return format_trait_card(bare, lines);
            }
            if let Some(tid) = typed.sums.get(&sym) {
                return format_sum_card(typed, interner, bare, *tid);
            }
            if let Some(info) = typed.functions.get(&sym) {
                return format_fn_card(typed, interner, bare, info);
            }
            // UFCS / nested methods are keyed as `Owner.method`.
            if let Some(card) = find_method_card(typed, interner, bare, text, pos) {
                return card;
            }
            if let Some(info) = typed.bindings.get(&sym) {
                return format_binding_card(typed, interner, bare, info);
            }
            if let Some(val) = result.meta_cache.bindings.get(&sym) {
                let body = format!("#{bare} = {}", val.text(&result.interner, true));
                return md_hover(&body, "compile-time constant · stripped from runtime");
            }

            let mut field_hits = Vec::new();
            for (sname, tid) in &typed.structs {
                if let TypeKind::Struct {
                    fields,
                    size,
                    align,
                    ..
                } = typed.types.get_type(*tid)
                    && let Some(f) = fields.iter().find(|f| f.name == sym)
                {
                    field_hits.push((
                        interner.resolve(*sname).to_string(),
                        interner.resolve(f.name).to_string(),
                        f.offset,
                        f.private,
                        format_type(typed, interner, f.ty),
                        *size,
                        *align,
                        interner.resolve(f.docs).to_string(),
                    ));
                }
            }
            if let Some(card) = render_field_hits(bare, &field_hits) {
                return card;
            }
        }

        if let Some(card) = core_trait_hover(bare) {
            return card;
        }

        if let Some(item) = generics::pattern(result, bare) {
            return generics::card(result, item);
        }

        if let Some(ty) = best_expr_type(typed, pos) {
            return format_typed_name(typed, interner, bare, ty);
        }
        // An ordinary name everywhere but behind the type in `Name = type where condition`.
        if bare == "where" {
            return md_hover(
                "Name = <type> where <condition>",
                "a type with a condition about `it`, the value: checked while compiling where the value is known, else when the program runs.",
            );
        }

        return md_hover(
            bare,
            "unresolved symbol in this scope — check spelling, `use`, or `+` export",
        );
    }

    if let Some(ty) = best_expr_type(typed, pos) {
        return format_typed_name(typed, interner, &format_type(typed, interner, ty), ty);
    }

    contextual_fallback(text, pos.as_usize())
}

fn current_line_prefix(text: &str, offset: usize) -> &str {
    let end = offset.min(text.len());
    let start = text[..end].rfind('\n').map(|i| i + 1).unwrap_or(0);
    &text[start..end]
}

/// `None` = not in a `use std…` import; `Some(None)` / `Some(Some(prefix))` = stdlib path filter.
pub(crate) fn stdlib_import_suffix_at(text: &str, offset: usize) -> Option<Option<String>> {
    let line = current_line_prefix(text, offset);
    let trimmed = line.trim_start();
    if !trimmed.starts_with("use ") {
        return None;
    }
    let rest = trimmed.strip_prefix("use ")?.trim_start();
    if !rest.starts_with("std") {
        return None;
    }
    let after = rest.strip_prefix("std").unwrap_or("");
    if !after.is_empty() && !after.starts_with('.') {
        return None;
    }
    // Stop at selectors / alias so `use std.net.http.{…}` stays an import context
    // only through the path portion.
    let path = after
        .strip_prefix('.')
        .unwrap_or("")
        .split(['{', ' ', '\t'])
        .next()
        .unwrap_or("")
        .trim();
    Some(Some(path.to_string()))
}

/// Completions for `use std…` — next path segment plus matching full modules.
pub(crate) fn stdlib_import_completion_items(
    std_root: Option<&std::path::Path>,
    filter: &str,
) -> Vec<Value> {
    let mut items = Vec::new();
    let parent = filter.trim().trim_end_matches('.');
    // Next segment under the current prefix (`use std.net.` → `http`, not `App`).
    for seg in stdlib_import_next_segments(parent) {
        let insert = if parent.is_empty() {
            format!("std.{seg}")
        } else {
            format!("{parent}.{seg}")
        };
        items.push(json!({
            "label": seg,
            "kind": 9,
            "detail": format!("use std.{insert}"),
            "insertText": seg,
            "filterText": format!("{seg} std.{insert}"),
            "sortText": format!("0{seg}"),
        }));
    }
    for module in stdlib_use_completions_for(std_root, Some(filter)) {
        // Insert only what remains after the already-typed prefix.
        let insert = if parent.is_empty() {
            module.manifest_path.clone()
        } else if let Some(rest) = module.manifest_path.strip_prefix(&format!("{parent}.")) {
            rest.to_string()
        } else if module.manifest_path.starts_with(parent) {
            module.manifest_path[parent.len()..]
                .trim_start_matches('.')
                .to_string()
        } else {
            module
                .manifest_path
                .rsplit('.')
                .next()
                .unwrap_or(&module.manifest_path)
                .to_string()
        };
        items.push(json!({
            "label": module.use_line,
            "kind": 9,
            "detail": format!("stdlib/{} · {}", module.source_rel, module.layer),
            "documentation": {
                "kind": "markdown",
                "value": format!("{}\n\n`{}`", module.summary, module.manifest_path)
            },
            "insertText": insert,
            "filterText": format!("{} {}", module.use_line, module.manifest_path),
            "sortText": format!("1{}", module.manifest_path),
        }));
    }
    items
}

pub(crate) fn dot_receiver_type(typed: &TypedModule, text: &str, pos: BytePos) -> Option<TypeId> {
    let offset = pos.as_usize();
    if offset == 0 || offset > text.len() {
        return None;
    }
    let bytes = text.as_bytes();
    let mut p = offset.saturating_sub(1);
    while p > 0 && bytes[p].is_ascii_whitespace() {
        p -= 1;
    }
    if bytes.get(p) != Some(&b'.') {
        return None;
    }
    receiver_type_before_dot(typed, text, p)
}

/// Type of the expression immediately before `dot`.
fn receiver_type_before_dot(typed: &TypedModule, text: &str, dot: usize) -> Option<TypeId> {
    if dot == 0 {
        return None;
    }
    let bytes = text.as_bytes();
    let mut q = dot - 1;
    while q > 0 && bytes[q].is_ascii_whitespace() {
        q -= 1;
    }
    if bytes[q].is_ascii_whitespace() {
        return None;
    }
    best_expr_type(typed, BytePos(q as u32))
}

/// Receiver of the member under the cursor: `recv.member`, `recv.` , or `Type.{field`.
fn member_receiver_type(
    typed: &TypedModule,
    interner: &Interner,
    text: &str,
    pos: BytePos,
) -> Option<TypeId> {
    if let Some(ty) = dot_receiver_type(typed, text, pos) {
        return Some(ty);
    }
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let offset = pos.as_usize().min(bytes.len() - 1);
    let mut start = offset;
    if is_ident_byte(bytes[start]) {
        while start > 0 && is_ident_byte(bytes[start - 1]) {
            start -= 1;
        }
    }
    if start == 0 {
        return None;
    }
    let mut p = start - 1;
    while p > 0 && bytes[p].is_ascii_whitespace() {
        p -= 1;
    }
    if bytes[p] == b'.' {
        return receiver_type_before_dot(typed, text, p);
    }
    if bytes[p] == b'{' && p > 0 && bytes[p - 1] == b'.' {
        let mut end = p - 1;
        while end > 0 && bytes[end - 1].is_ascii_whitespace() {
            end -= 1;
        }
        if end == 0 {
            return None;
        }
        let mut name_lo = end - 1;
        while name_lo > 0 && is_ident_byte(bytes[name_lo - 1]) {
            name_lo -= 1;
        }
        let name = &text[name_lo..end];
        let sym = interner.lookup(name)?;
        return typed
            .structs
            .get(&sym)
            .copied()
            .or_else(|| typed.sums.get(&sym).copied());
    }
    None
}

pub(crate) fn type_accepts_owner(
    typed: &TypedModule,
    interner: &Interner,
    owner: super_core::SymId,
    receiver: TypeId,
) -> bool {
    if typed.structs.get(&owner) == Some(&receiver) || typed.sums.get(&owner) == Some(&receiver) {
        return true;
    }
    match typed.types.get_type(receiver) {
        TypeKind::Named(n) if *n == owner => true,
        TypeKind::Struct { name, .. } if *name == owner => true,
        TypeKind::Struct { name, .. } if interner.resolve(*name).is_empty() => {
            interner.resolve(owner) == "__Map"
        }
        TypeKind::Sum { name, .. } if *name == owner => true,
        TypeKind::Array(_) => interner.resolve(owner) == "__Array",
        TypeKind::Map { .. } => interner.resolve(owner) == "__Map",
        TypeKind::Optional(inner) | TypeKind::Error(inner) => {
            type_accepts_owner(typed, interner, owner, *inner)
        }
        _ => interner.resolve(owner) == format_type(typed, interner, receiver),
    }
}

pub(crate) fn markdown_doc(docs: &str) -> Option<Value> {
    let docs = docs.trim();
    if docs.is_empty() {
        return None;
    }
    Some(json!({
        "kind": "markdown",
        "value": docs
    }))
}

fn md_hover(body: &str, note: &str) -> String {
    let mut out = format!("```super\n{body}\n```");
    if !note.is_empty() {
        out.push('\n');
        out.push_str(note);
    }
    out
}

/// Signature in a fence, then the documentation registered on the declaration.
/// A generic note is only the lead text when nothing was documented.
pub(crate) fn card_with_doc(body: &str, note: &str, docs: &str) -> String {
    let docs = docs.trim();
    if docs.is_empty() {
        return md_hover(body, note);
    }
    let mut card = md_hover(body, "");
    append_doc(&mut card, docs);
    if !note.is_empty() && note != "pure value return" {
        card.push_str("\n\n");
        card.push_str(note);
    }
    card
}

/// Copies of generic code differ in their marks only.
fn same_place(a: Span, b: Span) -> bool {
    (a.file_index(), a.lo, a.hi) == (b.file_index(), b.lo, b.hi)
}

/// The type of a variable. Generic code is checked first with `T` itself, and then for every use:
/// the first one is what is written.
fn type_of(result: &AnalyzeDoc, symbol: &SymbolInfo) -> String {
    let same = |other: &&SymbolInfo| {
        same_place(other.def_span, symbol.def_span)
            && other.kind == symbol.kind
            && other.name == symbol.name
    };
    let first = result.typed.symbols.iter().find(same).unwrap_or(symbol);
    format_type(&result.typed, &result.interner, first.ty)
}

fn format_symbol_card(
    result: &AnalyzeDoc,
    text: &str,
    file: &SourceFile,
    symbol: &SymbolInfo,
) -> String {
    let name = result.interner.resolve(symbol.name);
    let prefix = if symbol.mutable { "@" } else { "" };
    let ty = type_of(result, symbol);
    let body = format!("{prefix}{name}: {ty}");
    let kind = match symbol.kind {
        SymbolKind::Local => "local",
        SymbolKind::Param => "parameter",
        SymbolKind::Binding => "module binding",
        SymbolKind::Import => "import",
        SymbolKind::LoopBinder => "loop binder",
        SymbolKind::Const => "compile-time constant",
    };
    let storage = match symbol.storage {
        StorageClass::Register => "register",
        StorageClass::StackLocal => "stack local",
        StorageClass::StackArray => "stack array",
        StorageClass::ConstExpr => "comptime",
        StorageClass::Param => "parameter ABI",
    };
    let mut notes = vec![
        kind.to_owned(),
        if symbol.mutable {
            "mutable (`@`)".to_owned()
        } else {
            "immutable".to_owned()
        },
        storage.to_owned(),
    ];
    if let Some(value) = result.meta_cache.bindings.get(&symbol.name) {
        notes.push(format!("value `{}`", value.text(&result.interner, true)));
    }
    let module = uri_to_path(&file.path)
        .and_then(|path| {
            path.file_stem()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| file.path.clone());
    notes.push(format!("module `{module}`"));
    let docs = stored_symbol_doc(result, symbol).unwrap_or_else(|| {
        if symbol.def_span.hi.as_usize() <= text.len() {
            doc_comments_before(text, symbol.def_span.lo.as_usize())
        } else {
            String::new()
        }
    });
    card_with_doc(&body, &notes.join(" · "), &docs)
}

fn append_doc(card: &mut String, docs: &str) {
    if docs.is_empty() {
        return;
    }
    card.push_str("\n\n");
    card.push_str(docs);
}

fn stored_symbol_doc(result: &AnalyzeDoc, symbol: &SymbolInfo) -> Option<String> {
    let name = symbol.name;
    if let Some(info) = result.typed.functions.get(&name) {
        let text = result.interner.resolve(info.docs);
        if !text.is_empty() {
            return Some(text.to_string());
        }
    }
    let short = result.interner.resolve(name);
    for (key, info) in &result.typed.functions {
        let q = result.interner.resolve(*key);
        let Some((_, method)) = q.rsplit_once('.') else {
            continue;
        };
        if method != short || info.span != symbol.def_span {
            continue;
        }
        let text = result.interner.resolve(info.docs);
        if !text.is_empty() {
            return Some(text.to_string());
        }
    }
    if let Some(docs) = result.typed.binding_docs.get(&name) {
        let text = result.interner.resolve(*docs);
        if !text.is_empty() {
            return Some(text.to_string());
        }
    }
    if let Some(docs) = result.typed.type_docs.get(&name) {
        let text = result.interner.resolve(*docs);
        if !text.is_empty() {
            return Some(text.to_string());
        }
    }
    if symbol.kind == SymbolKind::Import {
        let pos = symbol.def_span.lo;
        for target in &result.import_targets {
            if target.span.lo <= pos
                && pos < target.span.hi
                && let Some(docs) = result.module_docs.get(&target.path)
            {
                let text = result.interner.resolve(*docs);
                if !text.is_empty() {
                    return Some(text.to_string());
                }
            }
        }
    }
    None
}

/// Hovering a `///`, `//!`, `/**`, or `/*!` comment shows that comment as Markdown.
fn doc_comment_hover(text: &str, offset: usize) -> Option<String> {
    let offset = offset.min(text.len());
    let line_start = text[..offset].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let line_end = text[offset..]
        .find('\n')
        .map(|i| offset + i)
        .unwrap_or(text.len());
    let line = text[line_start..line_end].trim();
    if let Some(rest) = line.strip_prefix("///") {
        if rest.starts_with('/') {
            return None;
        }
        return Some(collect_line_docs(text, line_start, "///"));
    }
    if let Some(rest) = line.strip_prefix("//!") {
        let _ = rest;
        return Some(collect_line_docs(text, line_start, "//!"));
    }
    if text[..offset].rfind("/*").is_some_and(|start| {
        let head = text.get(start..start + 3).unwrap_or("");
        (head == "/**" || head == "/*!")
            && text[start + 2..offset].find("*/").is_none()
            && !text[start..].starts_with("/***")
            && !text[start..].starts_with("/**/")
    }) {
        let start = text[..offset].rfind("/*")?;
        let end = text[start..].find("*/").map(|i| start + i)?;
        let body = text[start + 3..end].trim();
        let cleaned = body
            .lines()
            .map(|line| {
                let trimmed = line.trim();
                trimmed
                    .strip_prefix('*')
                    .map(|rest| rest.strip_prefix(' ').unwrap_or(rest))
                    .unwrap_or(trimmed)
            })
            .collect::<Vec<_>>()
            .join("\n");
        return Some(cleaned.trim().to_string());
    }
    None
}

fn collect_line_docs(text: &str, from_line: usize, marker: &str) -> String {
    let mut start = from_line;
    while start > 0 {
        let prev_end = start - 1;
        let prev_start = text[..prev_end].rfind('\n').map(|i| i + 1).unwrap_or(0);
        let prev = text[prev_start..prev_end].trim();
        if prev.starts_with(marker) && (marker != "///" || !prev.starts_with("////")) {
            start = prev_start;
        } else {
            break;
        }
    }
    let mut lines = Vec::new();
    let mut cursor = start;
    while cursor < text.len() {
        let end = text[cursor..]
            .find('\n')
            .map(|i| cursor + i)
            .unwrap_or(text.len());
        let line = text[cursor..end].trim();
        if let Some(rest) = line.strip_prefix(marker) {
            if marker == "///" && rest.starts_with('/') {
                break;
            }
            lines.push(rest.strip_prefix(' ').unwrap_or(rest).to_string());
            cursor = if end < text.len() { end + 1 } else { end };
        } else {
            break;
        }
    }
    lines.join("\n")
}

fn doc_comments_before(text: &str, offset: usize) -> String {
    let prefix = &text[..offset.min(text.len())];
    let mut docs = Vec::new();
    for line in prefix.lines().rev() {
        let trimmed = line.trim();
        if let Some(doc) = trimmed.strip_prefix("///") {
            docs.push(doc.trim().to_owned());
        } else if trimmed.is_empty() && docs.is_empty() {
            continue;
        } else {
            break;
        }
    }
    docs.reverse();
    docs.join("\n")
}

fn keyword_hover(word: &str) -> Option<(&'static str, &'static str)> {
    Some(match word {
        "when" => (
            "when <expr> { … }",
            "pattern match on a value; arms bind `it`. Use `else =>` as the catch-all.",
        ),
        "each" => (
            "for <iter> { … }  |  for parallel <iter> { … }",
            "iterate with implicit `it` and `index`. Prefix the collection with `@` to mutate in place. `parallel` shares the steps out over the processor cores.",
        ),
        "ensure" => (
            "ensure <cond> else { … }",
            "early-exit guard — runs the `else` block (usually `return` / `fail`) when the condition is false.",
        ),
        "or" => (
            "<T?>/<T!> or <default>  |  or err { … }",
            "unwrap an optional / fallible value. Prefer `or err { … }` when you need the error payload.",
        ),
        "err" => (
            "or err { … }",
            "binds the error string as `err` inside the handler block.",
        ),
        "else" => (
            "else => …  |  else { … }",
            "fallback arm for `when` / `if` / `ensure`.",
        ),
        "if" => (
            "if <cond> { … } else { … }",
            "expression-capable conditional; the last expression in a branch is the value.",
        ),
        "return" => (
            "return <expr>",
            "exit the current function with a value (or bare `return` for void).",
        ),
        "fail" => (
            "fail <msg>",
            "produce a `T!` error value — pair with `: T!` return types and `or`.",
        ),
        "panic" => (
            "panic  |  panic <msg>",
            "unrecoverable abort — prints the message and stops the process. Distinct from `fail` (which yields a `T!` error for `or`). Prefer `#todo` / `#unimplemented` for unfinished code.",
        ),
        "test" => (
            "test \"name\" { … }",
            "first-class unit/integration test. Sees private `-` fields; stripped by `super build --release`.",
        ),
        "trait" => (
            "+Name = trait { +method(self) : T }",
            "method contract. A type declares it inline: `+Toggle: Name = { … }` and writes each method there.",
        ),
        "use" => (
            "use std.<area>.<module>",
            "import a stdlib or sibling module (e.g. `use std.net.http`, `use std.core.str`).",
        ),
        "state" => (
            "state <name> = <expr>",
            "module binding that keeps its value when the code is replaced: `super run --watch`, or `Engine::reload_module` in an embedding program. Other module bindings are computed again.",
        ),
        "scope" => (
            "scope { spawn …; … }",
            "structured concurrency: waits for every task started in it before the block exits.",
        ),
        "spawn" => (
            "spawn { … } : task[T]",
            "start a task that runs beside this code. `await` it for its result.",
        ),
        "await" => (
            "await <task[T]>",
            "wait until the task completes; gives its `T`.",
        ),
        "chan" => (
            "chan[T](cap)  |  ch.send(v) / ch.recv()",
            "bounded queue between tasks: `send` waits while it is full, `recv` while it is empty.",
        ),
        "shared" => (
            "shared <expr>  ·  .load() / .store(v)",
            "value that all tasks see; every load, store and `+=` is atomic.",
        ),
        "after" => (
            "when { after <duration> => … }",
            "timer arm — fires once the duration elapses inside a `when` select.",
        ),
        "parallel" => (
            "for parallel <iter> { … }",
            "loop whose steps are shared out over the processor cores.",
        ),
        "in" => (
            "for <x> in <iter>  |  #for i in 0..N",
            "iteration binder for `for` / comptime `#for`.",
        ),
        "get" | "post" | "put" | "delete" => (
            "#get(\"/path\")  ·  #post(\"/path\")  ·  #put  ·  #delete",
            "Write a route as an attribute of the function that answers it: `#get(\"/tasks\") handle(req: Request) : Response { … }`.",
        ),
        "embed" => (
            "embed \"path\"",
            "embed a file as a compile-time string / byte constant.",
        ),
        "true" | "false" => ("bool", "boolean literal"),
        "none" => (
            "none",
            "empty optional (`T?`). Unwrap with `or` / `or err`.",
        ),
        "it" => (
            "it",
            "implicit element binder inside `for` / `when` / pipeline closures.",
        ),
        "index" => ("index", "implicit 0-based index binder inside `for` loops."),
        "type" => (
            "T: type",
            "a type given at compile time: `.fields`, `.field_types`, `.size`, `.align`, `.name`.",
        ),
        "Code" => (
            "Code[T]",
            "quoted AST value from `'{ … }`; splice back with `${ … }`.",
        ),
        _ => return None,
    })
}

fn builtin_type_hover(word: &str) -> Option<String> {
    let (body, note) = match word {
        "i64" => ("i64", "64-bit signed integer · register / stack scalar"),
        "u8" => ("u8", "8-bit unsigned integer"),
        "u16" => ("u16", "16-bit unsigned integer"),
        "u32" => ("u32", "32-bit unsigned integer"),
        "u64" => (
            "u64",
            "64-bit unsigned integer in the C layout; arithmetic is signed 64-bit",
        ),
        "i8" => ("i8", "8-bit signed integer"),
        "i16" => ("i16", "16-bit signed integer"),
        "i32" => ("i32", "32-bit signed integer"),
        "i128" => (
            "i128",
            "takes 128 bits in the C layout; its value is a 64-bit signed integer",
        ),
        "f32" => ("f32", "32-bit IEEE float · SIMD-friendly"),
        "f64" => ("f64", "64-bit IEEE float · dense in arrays"),
        "bool" => ("bool", "boolean · 1 byte C-ABI"),
        "str" => ("str", "fat pointer `{ptr, len}` · 16 B C-ABI (`SuperStr`)"),
        "void" => ("void", "no value"),
        "duration" => ("duration", "nanosecond duration · literals: `16.ms`, `1.s`"),
        "_" => ("_", "inferred type — filled from goal type / use site"),
        _ => return None,
    };
    Some(md_hover(body, note))
}

fn sigil_hover(text: &str, offset: usize) -> Option<String> {
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let i = offset.min(bytes.len().saturating_sub(1));
    let b = bytes[i];
    let (body, note) = match b {
        b'@' => (
            "@name  |  @expr.method(…)",
            "in-place mutation / mutable reference. Required to write fields or pass `inout` params.",
        ),
        b'+' if !bytes.get(i + 1).is_some_and(|c| c.is_ascii_digit()) => (
            "+Name / +fn",
            "public export. Top-level items are private unless prefixed with `+`.",
        ),
        b'-' if !bytes.get(i + 1).is_some_and(|c| c.is_ascii_digit()) => (
            "-field",
            "file-private field — visible inside this module and `test` blocks only.",
        ),
        b'#' => {
            // Prefer the specific directive when `#get` / `#todo` / … follows.
            let after = i + 1;
            if after < bytes.len()
                && is_ident_byte(bytes[after])
                && let Some(name) = ident_at(text, after)
            {
                let bare = name.trim_start_matches('#');
                if let Some(card) = hash_macro_hover(bare) {
                    return Some(card);
                }
            }
            (
                "#attr  |  #name = …  |  #{ … }  |  #if / #for",
                "comptime attribute, binding, or block. Route attrs (`#get`/`#post`), diagnostics (`#todo`), and metaprogramming — erased or applied at compile time.",
            )
        }
        b'?' => (
            "T?",
            "a `T` or `none`. Must unwrap with `or` before use as `T`.",
        ),
        b'!' if !matches!(bytes.get(i + 1), Some(b'=')) => (
            "T!",
            "fallible value / error channel. Unwrap with `or` / `or err`; produce with `fail`.",
        ),
        b'.' if matches!(bytes.get(i + 1), Some(b'{')) => (
            ".{ field, … }",
            "inferred struct literal — fills the goal type (return / param / annotated binding).",
        ),
        _ => return None,
    };
    Some(md_hover(body, note))
}

fn label_hover(
    text: &str,
    offset: usize,
    result: &AnalyzeDoc,
    word: Option<&str>,
) -> Option<String> {
    let name = word?;
    let bare = name.trim_start_matches(['+', '-', '@']);
    let bytes = text.as_bytes();
    let mut i = offset.min(bytes.len().saturating_sub(1));
    // Walk to end of ident, then skip whitespace — a following `:` means label.
    while i < bytes.len() && is_ident_byte(bytes[i]) {
        i += 1;
    }
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if bytes.get(i) != Some(&b':') {
        return None;
    }
    let typed = &result.typed;
    let interner = &result.interner;
    if let Some(sym) = interner.lookup(bare) {
        if let Some(info) = typed.bindings.get(&sym) {
            return Some(format_binding_card(typed, interner, bare, info));
        }
        let mut hits = Vec::new();
        for (sname, tid) in &typed.structs {
            if let TypeKind::Struct { fields, .. } = typed.types.get_type(*tid)
                && let Some(f) = fields.iter().find(|f| f.name == sym)
            {
                hits.push((*sname, *tid, f));
            }
        }
        let pos = BytePos(offset as u32);
        if let Some(recv) = member_receiver_type(typed, interner, text, pos) {
            hits.retain(|(owner, tid, _)| {
                *tid == recv || type_accepts_owner(typed, interner, *owner, recv)
            });
        }
        if hits.len() == 1 {
            let (sname, _, f) = hits[0];
            let vis = if f.private { "-" } else { "+" };
            let body = format!(
                "{}: {}   // {}.{}{}",
                bare,
                format_type(typed, interner, f.ty),
                interner.resolve(sname),
                vis,
                bare
            );
            return Some(card_with_doc(
                &body,
                &format!("struct field label · C-ABI offset {}", f.offset),
                interner.resolve(f.docs),
            ));
        }
        if hits.len() > 1 {
            let mut body = format!("field `{bare}`:");
            for (sname, _, f) in hits.iter().take(6) {
                body.push_str(&format!(
                    "\n  {}.{}: {}",
                    interner.resolve(*sname),
                    bare,
                    format_type(typed, interner, f.ty)
                ));
                let docs = interner.resolve(f.docs);
                if let Some(line) = docs.lines().find(|line| !line.trim().is_empty()) {
                    body.push_str(&format!("\n    {line}"));
                }
            }
            return Some(md_hover(&body, ""));
        }
    }
    Some(md_hover(
        &format!("{bare}: …"),
        "label — typed binding, struct field, or unquoted map key",
    ))
}

fn contextual_fallback(text: &str, offset: usize) -> String {
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return md_hover("(", "expression / grouping");
    }
    let i = offset.min(bytes.len().saturating_sub(1));
    match bytes[i] {
        b'{' => md_hover("{ … }", "block, struct, map, or sum literal"),
        b'}' => md_hover("}", "end of block / literal"),
        b'[' => md_hover("[ … ]", "array literal or index / slice"),
        b']' => md_hover("]", "end of array / index"),
        b'(' => md_hover("( … )", "grouping or call arguments"),
        b')' => md_hover(")", "end of grouping / call"),
        b',' => md_hover(",", "argument / field / element separator"),
        b';' => md_hover(
            "=",
            "binding or assignment (use `@` for mutation of existing values)",
        ),
        b':' => md_hover("name: Type", "type ascription or label separator"),
        b'"' => md_hover("\"…\"", "string literal — interpolate with `{expr}`"),
        b'/' if matches!(bytes.get(i + 1), Some(b'/')) => md_hover(
            "// comment",
            "line comment — `//#` directives are live metaprogramming",
        ),
        c if c.is_ascii_digit() => md_hover("<number>", "numeric literal (`i64` / `f64` inferred)"),
        _ => md_hover(
            "<expr>",
            "move the cursor onto a name, type, keyword, or `@`/`+`/`#` sigil for details",
        ),
    }
}

fn member_hover(
    typed: &TypedModule,
    interner: &Interner,
    bare: &str,
    text: &str,
    pos: BytePos,
) -> Option<String> {
    if let Some(card) = find_method_card(typed, interner, bare, text, pos) {
        return Some(card);
    }
    let mut fields = field_hits(typed, interner, bare);
    if let Some(recv) = member_receiver_type(typed, interner, text, pos) {
        fields.retain(|(sname, ..)| {
            interner
                .lookup(sname)
                .is_some_and(|owner| type_accepts_owner(typed, interner, owner, recv))
        });
    }
    if let Some(card) = render_field_hits(bare, &fields) {
        return Some(card);
    }
    variant_card(typed, interner, bare, text, pos)
}

/// `(struct, field, offset, private, type, size, align, docs)` for hover.
type FieldHit = (String, String, u32, bool, String, u32, u32, String);

fn field_hits(typed: &TypedModule, interner: &Interner, bare: &str) -> Vec<FieldHit> {
    let Some(sym) = interner.lookup(bare) else {
        return Vec::new();
    };
    let mut field_hits = Vec::new();
    for (sname, tid) in &typed.structs {
        if let TypeKind::Struct {
            fields,
            size,
            align,
            ..
        } = typed.types.get_type(*tid)
            && let Some(f) = fields.iter().find(|f| f.name == sym)
        {
            field_hits.push((
                interner.resolve(*sname).to_string(),
                interner.resolve(f.name).to_string(),
                f.offset,
                f.private,
                format_type(typed, interner, f.ty),
                *size,
                *align,
                interner.resolve(f.docs).to_string(),
            ));
        }
    }
    field_hits
}

fn render_field_hits(bare: &str, field_hits: &[FieldHit]) -> Option<String> {
    if field_hits.len() == 1 {
        let (sname, fname, off, private, ty, size, align, docs) = &field_hits[0];
        let vis = if *private { "-" } else { "+" };
        let body = format!("{sname}.{vis}{fname}: {ty}");
        return Some(card_with_doc(
            &body,
            &format!("field @ byte offset {off} · parent `{sname}` is {size} B / align {align}"),
            docs,
        ));
    }
    if field_hits.len() > 1 {
        let mut body = format!("field `{bare}` appears on:");
        for (sname, fname, off, private, ty, _, _, docs) in field_hits.iter().take(6) {
            let vis = if *private { "-" } else { "+" };
            body.push_str(&format!("\n  {sname}.{vis}{fname}: {ty}  //@+{off}"));
            if let Some(line) = docs.lines().find(|line| !line.trim().is_empty()) {
                body.push_str(&format!("\n    {line}"));
            }
        }
        if field_hits.len() > 6 {
            body.push_str("\n  …");
        }
        let note = if field_hits.iter().any(|hit| !hit.7.trim().is_empty()) {
            ""
        } else {
            "ambiguous field name — qualify with the parent type"
        };
        return Some(md_hover(&body, note));
    }
    None
}

fn variant_card(
    typed: &TypedModule,
    interner: &Interner,
    bare: &str,
    text: &str,
    pos: BytePos,
) -> Option<String> {
    let sym = interner.lookup(bare)?;
    let mut hits = Vec::new();
    for (sname, tid) in &typed.sums {
        if let TypeKind::Sum { variants, .. } = typed.types.get_type(*tid)
            && let Some(v) = variants.iter().find(|v| v.name == sym)
        {
            hits.push((*sname, v));
        }
    }
    if hits.is_empty() {
        return None;
    }
    if let Some(recv) = member_receiver_type(typed, interner, text, pos) {
        let matched: Vec<_> = hits
            .into_iter()
            .filter(|(owner, _)| type_accepts_owner(typed, interner, *owner, recv))
            .collect();
        if matched.is_empty() {
            return None;
        }
        hits = matched;
    }
    if hits.len() == 1 {
        let (owner, variant) = hits[0];
        let owner_name = interner.resolve(owner);
        let vname = interner.resolve(variant.name);
        let body = if variant.fields.is_empty() {
            format!("{owner_name}.{vname}")
        } else {
            let payload: Vec<_> = variant
                .fields
                .iter()
                .map(|(n, t)| {
                    format!(
                        "{}: {}",
                        interner.resolve(*n),
                        format_type(typed, interner, *t)
                    )
                })
                .collect();
            format!("{owner_name}.{vname}({})", payload.join(", "))
        };
        return Some(card_with_doc(
            &body,
            &format!("variant of `{owner_name}`"),
            interner.resolve(variant.docs),
        ));
    }
    let mut body = format!("variant `{bare}` appears on:");
    for (owner, variant) in hits.iter().take(6) {
        body.push_str(&format!(
            "\n  {}.{}",
            interner.resolve(*owner),
            interner.resolve(variant.name)
        ));
        let docs = interner.resolve(variant.docs);
        if let Some(line) = docs.lines().find(|line| !line.trim().is_empty()) {
            body.push_str(&format!("\n    {line}"));
        }
    }
    Some(md_hover(&body, ""))
}

fn find_method_card(
    typed: &TypedModule,
    interner: &Interner,
    bare: &str,
    text: &str,
    pos: BytePos,
) -> Option<String> {
    let mut hits = Vec::new();
    for (key, info) in &typed.functions {
        let q = interner.resolve(*key);
        if let Some((owner, method)) = q.rsplit_once('.')
            && method == bare
        {
            hits.push((owner.to_string(), info));
        }
    }
    if hits.is_empty() {
        return None;
    }
    if let Some(recv) = member_receiver_type(typed, interner, text, pos) {
        let matched: Vec<_> = hits
            .into_iter()
            .filter(|(_, info)| {
                info.owner
                    .is_some_and(|owner| type_accepts_owner(typed, interner, owner, recv))
            })
            .collect();
        if matched.is_empty() {
            return None;
        }
        hits = matched;
    }
    let defined_here: Vec<_> = hits
        .iter()
        .filter(|(_, info)| span_contains(info.span, pos) && info.span.hi.as_usize() <= text.len())
        .map(|(owner, info)| (owner.clone(), *info))
        .collect();
    if defined_here.len() == 1 {
        hits = defined_here;
    }
    if hits.len() == 1 {
        let (owner, info) = &hits[0];
        return Some(format_fn_card_named(
            typed,
            interner,
            &format!("{owner}.{bare}"),
            info,
        ));
    }
    let mut body = format!("method `{bare}`");
    for (owner, info) in hits.iter().take(8) {
        let sig = format_fn_signature(typed, interner, bare, info);
        body.push_str(&format!("\n  {owner}.{sig}"));
        let docs = interner.resolve(info.docs);
        if let Some(line) = docs.lines().find(|line| !line.trim().is_empty()) {
            body.push_str(&format!("\n    {line}"));
        }
    }
    if hits.len() > 8 {
        body.push_str("\n  …");
    }
    let note = if hits
        .iter()
        .any(|(_, info)| !interner.resolve(info.docs).trim().is_empty())
    {
        ""
    } else {
        "call as `receiver.method(…)` or `Type.method(…)`"
    };
    Some(md_hover(&body, note))
}

fn format_typed_name(typed: &TypedModule, interner: &Interner, name: &str, ty: TypeId) -> String {
    // Prefer rich cards for named aggregates instead of a generic C-ABI blurb.
    match typed.types.get_type(ty) {
        TypeKind::Struct { name: sn, .. } => {
            let n = interner.resolve(*sn);
            if !n.is_empty() && n != "_" {
                return format_struct_card(typed, interner, n, ty);
            }
        }
        TypeKind::Sum { name: sn, .. } => {
            let n = interner.resolve(*sn);
            if !n.is_empty() {
                return format_sum_card(typed, interner, n, ty);
            }
        }
        TypeKind::Named(sn) => {
            if let Some(tid) = typed.structs.get(sn) {
                return format_struct_card(typed, interner, interner.resolve(*sn), *tid);
            }
            if let Some(tid) = typed.sums.get(sn) {
                return format_sum_card(typed, interner, interner.resolve(*sn), *tid);
            }
        }
        TypeKind::Func { .. } => {
            let body = format!("{name}: {}", format_type(typed, interner, ty));
            return md_hover(&body, "function type");
        }
        _ => {}
    }
    let body = format!("{name}: {}", format_type(typed, interner, ty));
    md_hover(&body, &type_note(typed, interner, ty))
}

/// Hover card for a `#name` comptime attribute or builtin macro.
fn hash_macro_hover(bare: &str) -> Option<String> {
    let (syntax, note) = match bare {
        "get" | "post" | "put" | "patch" | "delete" | "head" | "options" | "any" => {
            return Some(md_hover(
                &format!("#{bare}(\"/path\")"),
                "HTTP route: the next function or lambda answers these requests in `http.serve`, `http.simulate` and `http.declared_routes()`.",
            ));
        }
        "inline" => ("#inline", "Compile the next function into its callers."),
        "simd" => (
            "#simd",
            "The steps of the next loop may run side by side: a step that ends the loop, can fail, starts a task or builds text is an error (E0501). The C compiler then chooses the lanes.",
        ),
        "unroll" => (
            "#unroll(N)",
            "Write out the next `for` loop when it has at most `N` steps, known while compiling. Any other loop stays a loop; the result is the same.",
        ),
        "inspect" => (
            "#inspect(name)",
            "Show the layout of a type or the value of a compile-time constant as a note while checking.",
        ),
        "assert_size" => (
            "#assert_size(T, N)",
            "Refuse to compile unless `T` takes `N` bytes in the C layout.",
        ),
        "law" => (
            "#law(\"description\") name(params) { … }",
            "Human-locked behavioral invariant. `super verify` reports it as proved (all inputs), checked (no inputs), bounded (all inputs up to a length), tested (sampled inputs only), falsified or unproved. Completely stripped from C23, JIT, and shipped bytecode — zero runtime overhead. Prefer `*.law.sr` for AI-safe file separation.",
        ),
        "proof" => (
            "#proof(law_ident) name(params) { … }",
            "Lemmas for a `#law`. Every `#assert` must itself be proved for all inputs; it is then assumed, by parameter name, while the law is proved. The law must still hold on its own statement. Stripped from all runtime backends. A false, open or `#todo` lemma yields E0503.",
        ),
        "requires" => (
            "#requires(cond)",
            "What the next function expects. Checked at every call, in every build: the call panics when `cond` is false.",
        ),
        "ensures" => (
            "#ensures(cond)",
            "What the next function promises when its requirements hold. `super verify` proves or tests it as the law `name.contract`. `result` is the returned value; for an `@` parameter `x`, `old_x` is its value before the call. Not computed when the program runs.",
        ),
        "todo" => (
            "#todo  |  #todo(\"message\")",
            "Builtin macro — expands to `panic` with a not-yet-implemented message. Always available; no `use` required.",
        ),
        "unimplemented" => (
            "#unimplemented  |  #unimplemented(\"message\")",
            "Builtin macro — expands to `panic` marking a deliberate unfinished path. Always available.",
        ),
        "unreachable" => (
            "#unreachable  |  #unreachable(\"message\")",
            "Builtin macro — expands to `panic` for a branch that must never run. Always available.",
        ),
        "assert" => (
            "#assert(cond)  |  #assert(cond, \"message\")",
            "Builtin macro — panics when `cond` is false. Always available.",
        ),
        "dbg" => (
            "#dbg(expr)",
            "Builtin macro — prints `expr` with its value and yields `expr`. Always available.",
        ),
        "if" => (
            "#if <cond> { … } else { … }",
            "Decided while compiling: only the taken branch becomes part of the program, the other need not make sense.",
        ),
        "for" => (
            "#for x in xs { … }",
            "Runs while compiling: as a statement it writes its body once per element, as a value it gives an array.",
        ),
        _ => return None,
    };
    Some(md_hover(syntax, note))
}

/// Is `#name` a form of the language?
pub(crate) fn is_hash_form(name: &str) -> bool {
    hash_macro_hover(name).is_some()
}

/// True when `word` is a `#…` form or the identifier is immediately preceded by `#`.
fn hash_macro_hover_at(text: &str, offset: usize, word: Option<&str>) -> Option<String> {
    let constant = |name: &str| crate::names::has_constant(text, name);
    if let Some(w) = word {
        if w.starts_with('#') {
            let bare = w.trim_start_matches('#');
            if let Some(card) = hash_macro_hover(bare) {
                return Some(card);
            }
            if constant(bare) {
                return None;
            }
            return Some(md_hover(
                &format!("#{bare}"),
                "comptime attribute or macro — not a runtime method or binding",
            ));
        }
        // `#` is an ident byte, so `#get` is usually one token; still guard the
        // rare case where the cursor sits on `get` after a lone `#`.
        if let Some(start) = word_start(text, offset)
            && start > 0
            && text.as_bytes()[start - 1] == b'#'
        {
            if let Some(card) = hash_macro_hover(w.trim_start_matches(['+', '-', '@'])) {
                return Some(card);
            }
            if constant(w) {
                return None;
            }
            return Some(md_hover(
                &format!("#{w}"),
                "comptime attribute or macro — not a runtime method or binding",
            ));
        }
    } else if text.as_bytes().get(offset).copied() == Some(b'#') {
        return sigil_hover(text, offset);
    }
    None
}

fn word_start(text: &str, offset: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let mut i = offset.min(bytes.len().saturating_sub(1));
    if !is_ident_byte(bytes[i]) {
        if i > 0 && is_ident_byte(bytes[i - 1]) {
            i -= 1;
        } else {
            return None;
        }
    }
    while i > 0 && is_ident_byte(bytes[i - 1]) {
        i -= 1;
    }
    Some(i)
}

fn comptime_hover(
    result: &AnalyzeDoc,
    file: &SourceFile,
    pos: BytePos,
    text: &str,
    word: Option<&str>,
) -> Option<String> {
    if let Some(w) = word
        && w.starts_with('#')
        && let Some(sym) = result.interner.lookup(w.trim_start_matches('#'))
        && let Some(val) = result.meta_cache.bindings.get(&sym)
    {
        return Some(md_hover(
            &format!("{w} = {}", val.text(&result.interner, true)),
            "compile-time constant",
        ));
    }
    let key = hover_span_key(super_core::Span::from_offsets(
        pos.0,
        pos.0.saturating_add(1),
    ));
    if let Some(v) = result.meta_cache.expansions.get(&key) {
        return Some(md_hover(v, "comptime expansion"));
    }
    if (text.as_bytes().get(pos.as_usize()).copied() == Some(b'$')
        || text
            .get(pos.as_usize().saturating_sub(1)..=pos.as_usize())
            .is_some_and(|s| s.contains("${")))
        && let Some(ty) = best_expr_type(&result.typed, pos)
    {
        return Some(md_hover(
            &format_type(&result.typed, &result.interner, ty),
            "spliced comptime expression",
        ));
    }
    let line = file.line_text(file.line_col(pos).0)?;
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') || trimmed.starts_with("//#") {
        let token = trimmed
            .trim_start_matches("//#")
            .trim_start_matches('#')
            .split_whitespace()
            .next()?;
        let sym = result.interner.lookup(token)?;
        if let Some(val) = result.meta_cache.bindings.get(&sym) {
            return Some(md_hover(
                &format!("#{token} = {}", val.text(&result.interner, true)),
                "compile-time constant",
            ));
        }
    }
    None
}

fn hover_span_key(span: super_core::Span) -> u64 {
    ((span.lo.0 as u64) << 32) | span.hi.0 as u64
}

fn ident_at(text: &str, offset: usize) -> Option<&str> {
    let (lo, hi) = ident_span_at(text, offset)?;
    let s = &text[lo..hi];
    if s.is_empty() { None } else { Some(s) }
}

pub(crate) fn ident_span_at(text: &str, offset: usize) -> Option<(usize, usize)> {
    if text.is_empty() {
        return None;
    }
    let bytes = text.as_bytes();
    let mut i = offset.min(bytes.len().saturating_sub(1));
    if !is_ident_byte(bytes[i]) {
        if i > 0 && is_ident_byte(bytes[i - 1]) {
            i -= 1;
        } else {
            return None;
        }
    }
    let mut lo = i;
    while lo > 0 && is_ident_byte(bytes[lo - 1]) {
        lo -= 1;
    }
    let mut hi = i + 1;
    while hi < bytes.len() && is_ident_byte(bytes[hi]) {
        hi += 1;
    }
    Some((lo, hi))
}

/// True when `offset` sits immediately after a `.` accessor (ignoring whitespace).
fn preceded_by_dot(text: &str, offset: usize) -> bool {
    let bytes = text.as_bytes();
    let mut i = offset;
    while i > 0 && bytes[i - 1].is_ascii_whitespace() {
        i -= 1;
    }
    i > 0 && bytes[i - 1] == b'.'
}

pub(crate) fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn best_expr_type(typed: &TypedModule, pos: BytePos) -> Option<TypeId> {
    let mut best: Option<(u32, TypeId)> = None;
    for (key, tid) in &typed.expr_types {
        let lo = (*key >> 32) as u32;
        let hi = (*key & 0xffff_ffff) as u32;
        // The keys of other files are scrambled; most of them give a range of this size.
        let own = hi >= lo && hi - lo < 1 << 24;
        if own && lo <= pos.0 && pos.0 < hi.max(lo + 1) {
            let len = hi.saturating_sub(lo);
            if best.map(|(l, _)| len < l).unwrap_or(true) {
                best = Some((len, *tid));
            }
        }
    }
    best.map(|(_, t)| t)
}

fn core_trait_hover(name: &str) -> Option<String> {
    if let Some(tr) = super_core::traits::core_trait(name) {
        let body = if tr.methods.is_empty() {
            format!("+{name} = trait {{}}")
        } else {
            let lines: Vec<String> = tr
                .methods
                .iter()
                .map(|method| {
                    let receiver = if method.mutable_self {
                        "@self"
                    } else if method.has_self {
                        "self"
                    } else if method.params == 1 {
                        "value"
                    } else {
                        ""
                    };
                    let extra = if method.has_self && method.params > 1 {
                        ", other"
                    } else {
                        ""
                    };
                    let ret = method
                        .ret
                        .map(|ret| format!(" : {ret}"))
                        .unwrap_or_default();
                    format!("{0}({receiver}{extra}){ret}", method.name)
                })
                .collect();
            format_trait_card(name, &lines)
        };
        return Some(if tr.methods.is_empty() {
            card_with_doc(&body, "language trait · marker · ambient", "")
        } else {
            body
        });
    }
    let builtin = super_core::traits::builtin_traits(name);
    if builtin.is_empty() {
        return None;
    }
    Some(md_hover(
        &format!("{name}: {}", builtin.join(" + ")),
        "builtin trait witness · same algorithm on the VM and the C23 backend",
    ))
}

fn format_trait_card(name: &str, lines: &[String]) -> String {
    let mut body = format!("+{name} = trait {{");
    for line in lines.iter().take(12) {
        body.push_str("\n  +");
        body.push_str(line);
    }
    if lines.len() > 12 {
        body.push_str(&format!("\n  // … {} more methods", lines.len() - 12));
    }
    body.push_str("\n}");
    card_with_doc(
        &body,
        "method contract · language traits are ambient · static call when declared",
        "",
    )
}

fn format_struct_card(typed: &TypedModule, interner: &Interner, name: &str, tid: TypeId) -> String {
    if let Some(condition) = typed.condition(tid, interner) {
        return card_with_doc(
            &format!("{name} = {condition}"),
            &format!("every value is tested on its way in · `{name}.of(value)` tests one"),
            &named_doc(interner, name, &typed.type_docs),
        );
    }
    let declared = interner.lookup(name).and_then(|sym| typed.impls.get(&sym));
    let trait_list = declared.map(|names| {
        names
            .iter()
            .map(|name| interner.resolve(*name))
            .collect::<Vec<_>>()
            .join(", ")
    });
    match typed.types.get_type(tid) {
        TypeKind::Struct {
            size,
            align,
            fields,
            ..
        } => {
            let header = match &trait_list {
                Some(list) => format!("+{name}: {list} = {{"),
                None => format!("+{name} = {{"),
            };
            let mut body = header;
            let show = fields.len().min(12);
            for f in fields.iter().take(show) {
                let vis = if f.private { "-" } else { "+" };
                body.push_str(&format!(
                    "\n  {vis}{}: {}  //@+{}",
                    interner.resolve(f.name),
                    format_type(typed, interner, f.ty),
                    f.offset
                ));
            }
            if fields.len() > show {
                body.push_str(&format!("\n  // … {} more fields", fields.len() - show));
            }
            body.push_str("\n}");
            let mut footer = format!(
                "{} field{} · {size} B · align {align} · flat C-ABI / stack",
                fields.len(),
                if fields.len() == 1 { "" } else { "s" }
            );
            if let Some(list) = &trait_list {
                footer.push_str(" · ");
                footer.push_str(list);
            }
            card_with_doc(&body, &footer, &named_doc(interner, name, &typed.type_docs))
        }
        _ => card_with_doc(
            &format!("{name}: struct"),
            "named aggregate",
            &named_doc(interner, name, &typed.type_docs),
        ),
    }
}

fn format_sum_card(typed: &TypedModule, interner: &Interner, name: &str, tid: TypeId) -> String {
    match typed.types.get_type(tid) {
        TypeKind::Sum { size, variants, .. } => {
            let mut body = format!("{name} = {{");
            let show = variants.len().min(12);
            for v in variants.iter().take(show) {
                if v.fields.is_empty() {
                    body.push_str(&format!("\n  {}", interner.resolve(v.name)));
                } else {
                    let payload: Vec<_> = v
                        .fields
                        .iter()
                        .map(|(n, t)| {
                            format!(
                                "{}: {}",
                                interner.resolve(*n),
                                format_type(typed, interner, *t)
                            )
                        })
                        .collect();
                    body.push_str(&format!(
                        "\n  {}({})",
                        interner.resolve(v.name),
                        payload.join(", ")
                    ));
                }
            }
            if variants.len() > show {
                body.push_str(&format!("\n  // … {} more variants", variants.len() - show));
            }
            body.push_str("\n}");
            card_with_doc(
                &body,
                &format!(
                    "{} variant{} · {size} B tagged union",
                    variants.len(),
                    if variants.len() == 1 { "" } else { "s" }
                ),
                &named_doc(interner, name, &typed.type_docs),
            )
        }
        _ => card_with_doc(
            &format!("{name}: sum"),
            "tagged union",
            &named_doc(interner, name, &typed.type_docs),
        ),
    }
}

fn named_doc(
    interner: &Interner,
    name: &str,
    docs: &HashMap<super_core::SymId, super_core::SymId>,
) -> String {
    interner
        .lookup(name)
        .and_then(|sym| docs.get(&sym))
        .map(|doc| interner.resolve(*doc).to_string())
        .unwrap_or_default()
}

pub(crate) fn format_fn_signature(
    typed: &TypedModule,
    interner: &Interner,
    name: &str,
    info: &super_frontend::sema::FunctionInfo,
) -> String {
    let export = if info.exported { "+" } else { "" };
    let generics = info.generics.iter().map(|(stand_in, bounds)| {
        let bounds = bounds.iter().map(|bound| interner.resolve(*bound));
        generics::with_bounds(&format_type(typed, interner, *stand_in), bounds)
    });
    let generics = match generics.collect::<Vec<_>>().join(", ") {
        none if none.is_empty() => none,
        some => format!("[{some}]"),
    };
    let params: Vec<String> = info
        .params
        .iter()
        .map(|(n, t, mut_ref)| {
            let at = if *mut_ref { "@" } else { "" };
            format!(
                "{at}{}: {}",
                interner.resolve(*n),
                format_type(typed, interner, *t)
            )
        })
        .collect();
    let ret_id = match typed.types.get_type(info.ty) {
        TypeKind::Func { ret, .. } => *ret,
        _ => info.ty,
    };
    let ret = format_type(typed, interner, ret_id);
    format!("{export}{name}{generics}({}): {ret}", params.join(", "))
}

fn format_fn_card(
    typed: &TypedModule,
    interner: &Interner,
    name: &str,
    info: &super_frontend::sema::FunctionInfo,
) -> String {
    let display = if let Some(owner) = info.owner {
        format!("{}.{}", interner.resolve(owner), name)
    } else {
        name.to_string()
    };
    format_fn_card_named(typed, interner, &display, info)
}

fn format_fn_card_named(
    typed: &TypedModule,
    interner: &Interner,
    display_name: &str,
    info: &super_frontend::sema::FunctionInfo,
) -> String {
    let body = format_fn_signature(typed, interner, display_name, info);
    let ret_id = match typed.types.get_type(info.ty) {
        TypeKind::Func { ret, .. } => *ret,
        _ => info.ty,
    };
    let mut notes = Vec::new();
    if let Some(owner) = info.owner {
        notes.push(format!("method of `{}`", interner.resolve(owner)));
    }
    for (n, t, m) in &info.params {
        if *m {
            notes.push(format!(
                "mutates `{}: {}` in-place (`@`)",
                interner.resolve(*n),
                format_type(typed, interner, *t)
            ));
        }
    }
    match typed.types.get_type(ret_id) {
        TypeKind::Task(inner) => notes.push(format!(
            "returns `task[{}]` — `await` to join",
            format_type(typed, interner, *inner)
        )),
        TypeKind::Optional(inner) => notes.push(format!(
            "returns optional `{}?` — unwrap with `or`",
            format_type(typed, interner, *inner)
        )),
        TypeKind::Error(inner) => notes.push(format!(
            "fallible `{}!` — unwrap with `or` / `or err`",
            format_type(typed, interner, *inner)
        )),
        TypeKind::Struct { name, size, .. } => {
            let n = interner.resolve(*name);
            if !n.is_empty() {
                notes.push(format!("returns `{n}` ({size} B flat C-ABI)"));
            }
        }
        _ => {}
    }
    let docs = interner.resolve(info.docs);
    let note = if notes.is_empty() && docs.trim().is_empty() {
        "pure value return"
    } else {
        ""
    };
    let joined = if note.is_empty() {
        notes.join(" · ")
    } else {
        note.to_string()
    };
    card_with_doc(&body, &joined, docs)
}

fn format_binding_card(
    typed: &TypedModule,
    interner: &Interner,
    name: &str,
    info: &super_frontend::sema::BindingInfo,
) -> String {
    // Prefer struct/sum cards when the binding's type is a named aggregate.
    match typed.types.get_type(info.ty) {
        TypeKind::Struct { name: sn, .. } => {
            let n = interner.resolve(*sn);
            if !n.is_empty() && n != "_" {
                let mut card = format_struct_card(typed, interner, n, info.ty);
                if info.mutable {
                    card.push_str("\n`@` mutable binding");
                } else {
                    card.push_str(&format!("\nbinding `{name}`"));
                }
                append_doc(&mut card, &named_doc(interner, name, &typed.binding_docs));
                return card;
            }
        }
        TypeKind::Sum { name: sn, .. } => {
            let n = interner.resolve(*sn);
            if !n.is_empty() {
                let mut card = format_sum_card(typed, interner, n, info.ty);
                card.push_str(&format!("\nbinding `{name}`"));
                append_doc(&mut card, &named_doc(interner, name, &typed.binding_docs));
                return card;
            }
        }
        TypeKind::Named(sn) => {
            if let Some(tid) = typed.structs.get(sn) {
                return format_binding_card(
                    typed,
                    interner,
                    name,
                    &super_frontend::sema::BindingInfo {
                        ty: *tid,
                        exported: info.exported,
                        mutable: info.mutable,
                        span: info.span,
                    },
                );
            }
        }
        _ => {}
    }
    let prefix = if info.mutable { "@" } else { "" };
    let export = if info.exported { "+" } else { "" };
    let body = format!(
        "{export}{prefix}{name}: {}",
        format_type(typed, interner, info.ty)
    );
    card_with_doc(
        &body,
        &binding_note(typed, interner, info.ty, info.mutable),
        &named_doc(interner, name, &typed.binding_docs),
    )
}

fn binding_note(typed: &TypedModule, interner: &Interner, tid: TypeId, mutable: bool) -> String {
    let base = type_note(typed, interner, tid);
    if mutable {
        if base.is_empty() {
            "mutable binding — writes require `@`".into()
        } else {
            format!("mutable · {base}")
        }
    } else if base.is_empty() {
        "immutable binding (default)".into()
    } else {
        base
    }
}

pub(crate) fn format_type(typed: &TypedModule, interner: &Interner, tid: TypeId) -> String {
    if let Some(name) = typed.stand_ins.get(&tid) {
        return plain(interner.resolve(*name)).into_owned();
    }
    if let Some(refined) = typed.refined.get(&tid) {
        return interner.resolve(refined.name).to_owned();
    }
    match typed.types.get_type(tid) {
        TypeKind::Void => "void".into(),
        TypeKind::Bool => "bool".into(),
        TypeKind::I64 => "i64".into(),
        TypeKind::I8 => "i8".into(),
        TypeKind::I16 => "i16".into(),
        TypeKind::I32 => "i32".into(),
        TypeKind::I128 => "i128".into(),
        TypeKind::U8 => "u8".into(),
        TypeKind::U16 => "u16".into(),
        TypeKind::U32 => "u32".into(),
        TypeKind::U64 => "u64".into(),
        TypeKind::F32 => "f32".into(),
        TypeKind::F64 => "f64".into(),
        TypeKind::Str => "str".into(),
        TypeKind::Optional(t) if matches!(typed.types.get_type(*t), TypeKind::Never) => {
            "none".into()
        }
        TypeKind::Optional(t) => format!("{}?", format_type(typed, interner, *t)),
        TypeKind::Error(t) => format!("{}!", format_type(typed, interner, *t)),
        TypeKind::Array(t) => format!("[{}]", format_type(typed, interner, *t)),
        TypeKind::Map { key, value } => format!(
            "{{{}: {}}}",
            format_type(typed, interner, *key),
            format_type(typed, interner, *value)
        ),
        TypeKind::Struct { name, fields, .. } => {
            let n = interner.resolve(*name);
            if n.is_empty() || n == "_" {
                // Anonymous / inferred record — show a short field sketch.
                let sketch: Vec<_> = fields
                    .iter()
                    .take(4)
                    .map(|f| {
                        format!(
                            "{}: {}",
                            interner.resolve(f.name),
                            format_type(typed, interner, f.ty)
                        )
                    })
                    .collect();
                if sketch.is_empty() {
                    "{…}".into()
                } else if fields.len() > 4 {
                    format!("{{{}, …}}", sketch.join(", "))
                } else {
                    format!("{{{}}}", sketch.join(", "))
                }
            } else {
                n.into()
            }
        }
        TypeKind::Sum { name, .. } => {
            let n = interner.resolve(*name);
            if n.is_empty() { "sum".into() } else { n.into() }
        }
        TypeKind::Func { params, ret } => {
            let ps: Vec<_> = params
                .iter()
                .map(|p| format_type(typed, interner, *p))
                .collect();
            format!(
                "({}) → {}",
                ps.join(", "),
                format_type(typed, interner, *ret)
            )
        }
        TypeKind::Named(n) => {
            if let Some(tid) = typed.structs.get(n).or_else(|| typed.sums.get(n)) {
                format_type(typed, interner, *tid)
            } else {
                interner.resolve(*n).into()
            }
        }
        TypeKind::Module { name } => format!("module {}", interner.resolve(*name)),
        TypeKind::Infer => "_".into(),
        TypeKind::Never => "never".into(),
        TypeKind::Chan(t) => format!("chan[{}]", format_type(typed, interner, *t)),
        TypeKind::Task(t) => format!("task[{}]", format_type(typed, interner, *t)),
        TypeKind::Shared(t) => format!("shared {}", format_type(typed, interner, *t)),
        TypeKind::Duration => "duration".into(),
        TypeKind::TypeMeta => "type".into(),
        TypeKind::Code(t) => format!("Code[{}]", format_type(typed, interner, *t)),
        TypeKind::TraitBound { name } => format!("trait {}", interner.resolve(*name)),
    }
}

fn type_note(typed: &TypedModule, interner: &Interner, tid: TypeId) -> String {
    match typed.types.get_type(tid) {
        TypeKind::Chan(t) => format!("channel of `{}`", format_type(typed, interner, *t)),
        TypeKind::Task(t) => format!(
            "task giving `{}` — await to join",
            format_type(typed, interner, *t)
        ),
        TypeKind::Shared(t) => format!("atomic value of `{}`", format_type(typed, interner, *t)),
        TypeKind::Duration => "nanosecond duration (literals: `16.ms`, `1.s`)".into(),
        TypeKind::Code(t) => format!(
            "quoted AST `Code[{}]` (comptime)",
            format_type(typed, interner, *t)
        ),
        TypeKind::Struct {
            name,
            size,
            align,
            fields,
            ..
        } => {
            let n = interner.resolve(*name);
            if n.is_empty() || n == "_" {
                format!(
                    "anonymous record · {} field{} · {size} B / align {align}",
                    fields.len(),
                    if fields.len() == 1 { "" } else { "s" }
                )
            } else {
                format!("`{n}` · {size} B / align {align} · {} fields", fields.len())
            }
        }
        TypeKind::Sum {
            name,
            size,
            variants,
            ..
        } => {
            format!(
                "`{}` · {size} B tagged union · {} variants",
                interner.resolve(*name),
                variants.len()
            )
        }
        TypeKind::Optional(t) => format!(
            "optional `{}?` — unwrap with `or`",
            format_type(typed, interner, *t)
        ),
        TypeKind::Error(t) => format!(
            "fallible `{}!` — unwrap with `or` / `or err`",
            format_type(typed, interner, *t)
        ),
        TypeKind::Array(t) => format!("contiguous array of `{}`", format_type(typed, interner, *t)),
        TypeKind::Map { key, value } => format!(
            "map `{} → {}`",
            format_type(typed, interner, *key),
            format_type(typed, interner, *value)
        ),
        TypeKind::Module { name } => {
            format!("imported module `{}`", interner.resolve(*name))
        }
        TypeKind::Infer => "type not yet inferred — annotate or use a goal type".into(),
        TypeKind::Str => "fat string `{ptr, len}` (16 B)".into(),
        TypeKind::I8
        | TypeKind::I16
        | TypeKind::I32
        | TypeKind::I64
        | TypeKind::I128
        | TypeKind::U8
        | TypeKind::U16
        | TypeKind::U32
        | TypeKind::U64
        | TypeKind::F32
        | TypeKind::F64
        | TypeKind::Bool => "stack scalar".into(),
        _ => String::new(),
    }
}

/// `super lint` findings (default rules; Pod.toml policy applies on the CLI).
/// One message for the editor, or none if it is of no use there.
fn diagnostic_json(doc: &AnalyzeDoc, file: &SourceFile, d: &Diagnostic) -> Option<Value> {
    let severity = match d.severity {
        Severity::Error => 1,
        Severity::Warning => 2,
        Severity::Info => 3,
        Severity::Hint => 4,
    };
    let source = match d.kind {
        DiagnosticKind::Syntax => "super-syntax",
        DiagnosticKind::Type => "super-type",
        DiagnosticKind::Mutation => "super-mutation",
        DiagnosticKind::Lifetime => "super-lifetime",
        _ => "super",
    };
    let mut message = d.message.clone();
    if let Some(help) = &d.help {
        message.push_str("\nhelp: ");
        message.push_str(help);
    }
    let mut out = json!({ "severity": severity, "source": source });
    if let Some(code) = d.code {
        out["code"] = json!(code);
    }
    let elsewhere = (d.span.file_index() != 0)
        .then(|| doc.sources.get(&d.span.file_index()))
        .flatten();
    if let Some(other) = elsewhere {
        // The mistake is in a file that this one imports: say so where it is imported.
        if d.severity != Severity::Error {
            return None;
        }
        let path = Path::new(&other.path);
        let import = (doc.import_targets.iter())
            .find(|target| same_file(&target.path, path))
            .map_or(Span::from_offsets(0, 1), |target| target.span);
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        out["range"] = span_range_json(file, import);
        out["message"] = json!(format!("in `{name}`: {message}"));
        if let Some(path) = module_disk_path(path, doc.std_root.as_deref()) {
            out["relatedInformation"] = json!([{
                "location": location_json(&path_to_uri(&path), other, d.span),
                "message": d.message,
            }]);
        }
        return Some(out);
    }
    out["range"] = span_range_json(file, d.span);
    out["message"] = json!(message);
    Some(out)
}

fn lint_diagnostics(uri: &str, text: &str) -> Vec<Value> {
    use super_frontend::lint::{LintContext, Severity as LintSeverity, lint_source};
    let path = uri_to_path(uri).unwrap_or_else(|| PathBuf::from(uri));
    let Ok(findings) = lint_source(text, &LintContext::for_path(&path.to_string_lossy())) else {
        return Vec::new();
    };
    let file = SourceFile::new("", text);
    findings
        .into_iter()
        .map(|f| {
            // The columns of the linter are bytes.
            let before = (text.split('\n').take(f.line as usize - 1)).map(|line| line.len() + 1);
            let at = before.sum::<usize>() + f.column as usize - 1;
            let at = ident_span_at(text, at)
                .filter(|(lo, _)| *lo == at)
                .unwrap_or((at, at + 1));
            json!({
                "range": span_range_json(&file, Span::from_offsets(at.0 as u32, at.1 as u32)),
                "severity": match f.severity {
                    LintSeverity::Error => 1,
                    LintSeverity::Warning => 2,
                    LintSeverity::Info => 3,
                },
                "source": "super-lint",
                "code": f.rule.id(),
                "message": format!("{} ({})", f.message, f.rule.name()),
            })
        })
        .collect()
}
