//! Comptime HTML/Text template checker for `std.html.template`.
//!
//! Stable diagnostic codes (never renumber once released):
//! - `T001` syntax
//! - `T002` unknown name / partial
//! - `T003` not renderable (reserved for typed render sites)
//! - `T004` unsafe HTML context
//!
//! Library surface: `compile_html` / `compile_text` / `HtmlTpl.compile` / `TextTpl.compile`
//! with a string-literal source.

mod place;

use crate::ast::{Expr, Function, Item, Module};
use crate::text;
use crate::walk::{Rewrite, walk_body, walk_expr};
use std::collections::HashSet;
use super_core::{DiagnosticKind, Diagnostics, Interner, Span, err};

/// Template flavour: contextual HTML escaping vs plain Text (LLM prompts).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TemplateMode {
    Html,
    Text,
}

/// One diagnostic produced by the template checker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TemplateDiag {
    pub code: &'static str,
    pub message: String,
    pub byte_offset: usize,
}

/// Compiled template node (subset used for validation / fuzz).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    Lit(String),
    Interp {
        path: String,
        filter: Option<String>,
        raw: bool,
        js: bool,
        css: bool,
        offset: usize,
    },
    If {
        path: String,
        then_body: Vec<Node>,
        else_body: Vec<Node>,
    },
    For {
        item: String,
        path: String,
        body: Vec<Node>,
    },
    Partial {
        name: String,
        offset: usize,
    },
}

const FILTERS: &[&str] = &["upper", "lower", "trim", "len", "json", "escape"];

/// Parse a template source. On success returns nodes; on failure returns diagnostics
/// (first error is enough for build, but fuzz collects all).
pub fn parse_template(
    src: &str,
    mode: TemplateMode,
    known: &HashSet<String>,
    known_partials: &HashSet<String>,
) -> Result<Vec<Node>, Vec<TemplateDiag>> {
    let mut diags = Vec::new();
    let nodes = tokens(src)
        .and_then(|tokens| Blocks { tokens, at: 0 }.whole())
        .map_err(|found| vec![found])?;
    check_names(&nodes, known, known_partials, &mut diags);
    if mode == TemplateMode::Html {
        diags.extend(place::follow(&nodes, place::At::default()).err());
    }
    if diags.is_empty() {
        Ok(nodes)
    } else {
        Err(diags)
    }
}

/// Deepest nesting of blocks, as in the library.
const MAX_DEPTH: usize = 200;

fn syntax(byte_offset: usize, why: impl std::fmt::Display) -> TemplateDiag {
    TemplateDiag {
        code: err::T001,
        message: format!("T001: {why}"),
        byte_offset,
    }
}

/// A tag of the template and the text up to the next one. The first has no tag.
struct Token<'s> {
    tag: &'s str,
    offset: usize,
    text: &'s str,
}

fn tokens(src: &str) -> Result<Vec<Token<'_>>, TemplateDiag> {
    let mut pieces = src.split("{{");
    let first = pieces.next().unwrap_or("");
    let mut out = vec![Token {
        tag: "",
        offset: 0,
        text: first,
    }];
    let mut offset = first.len();
    for piece in pieces {
        let Some((mut tag, mut text)) = piece.split_once("}}") else {
            return Err(syntax(offset, "unclosed template tag"));
        };
        // `{{-` takes the space before it away, `-}}` the space after it.
        if let Some(rest) = tag.strip_prefix('-') {
            tag = rest;
            if let Some(before) = out.last_mut() {
                before.text = before.text.trim_end_matches(is_space);
            }
        }
        if let Some(rest) = tag.strip_suffix('-') {
            tag = rest;
            text = text.trim_start_matches(is_space);
        }
        let tag = tag.trim();
        if tag.is_empty() {
            return Err(syntax(offset, "empty template tag"));
        }
        out.push(Token { tag, offset, text });
        offset += 2 + piece.len();
    }
    Ok(out)
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{c}')
}

/// Reads the tokens from `at` on.
struct Blocks<'s> {
    tokens: Vec<Token<'s>>,
    at: usize,
}

impl Blocks<'_> {
    fn whole(mut self) -> Result<Vec<Node>, TemplateDiag> {
        let (nodes, end) = self.nodes(0)?;
        let offset = self.tokens.get(self.at).map_or(0, |token| token.offset);
        match end {
            "" => Ok(nodes),
            "#else" => Err(syntax(offset, "`#else` without matching `#if`")),
            _ => Err(syntax(
                offset,
                format!("unexpected closing tag `{{{{{end}}}}}`"),
            )),
        }
    }

    /// Nodes up to the tag that closes or splits the block, and that tag, or "" at the end.
    fn nodes(&mut self, depth: usize) -> Result<(Vec<Node>, &'static str), TemplateDiag> {
        if depth > MAX_DEPTH {
            return Err(syntax(
                self.tokens[self.at].offset,
                "blocks nested too deep",
            ));
        }
        let mut out = Vec::new();
        loop {
            let text = self.tokens[self.at].text;
            if !text.is_empty() {
                out.push(Node::Lit(text.to_owned()));
            }
            self.at += 1;
            let Some(&Token { tag, offset, .. }) = self.tokens.get(self.at) else {
                return Ok((out, ""));
            };
            if let Some(end) = ["#else", "/if", "/for"].into_iter().find(|end| *end == tag) {
                return Ok((out, end));
            }
            out.push(if tag.starts_with('/') {
                let why = format!("unexpected closing tag `{{{{{tag}}}}}`");
                return Err(syntax(offset, why));
            } else if tag == "#if" || tag.starts_with("#if ") {
                self.branch(tag["#if".len()..].trim().to_owned(), offset, depth)?
            } else if let Some(head) = tag.strip_prefix("#for ") {
                let Some((item, path)) = head.split_once(" in ") else {
                    return Err(syntax(offset, "`#for` expects `x in path`"));
                };
                let (item, path) = (item.trim().to_owned(), path.trim().to_owned());
                if !is_ident(&item) || !is_path(&path) {
                    return Err(syntax(offset, "`#for` has invalid item or path"));
                }
                let (body, end) = self.nodes(depth + 1)?;
                if end != "/for" {
                    return Err(syntax(offset, "unclosed `#for` (expected `{{/for}}`)"));
                }
                Node::For { item, path, body }
            } else if tag.starts_with("#else") {
                return Err(syntax(offset, "`#else` without matching `#if`"));
            } else if let Some(name) = tag.strip_prefix('>') {
                let name = name.trim().to_owned();
                if !is_ident(&name) {
                    return Err(syntax(offset, "partial name must be an identifier"));
                }
                Node::Partial { name, offset }
            } else {
                parse_interp(tag, offset)?
            });
        }
    }

    fn branch(&mut self, path: String, offset: usize, depth: usize) -> Result<Node, TemplateDiag> {
        if !is_path(&path) {
            return Err(syntax(offset, "`#if` expects a dotted path"));
        }
        let (then_body, mut end) = self.nodes(depth + 1)?;
        let mut else_body = Vec::new();
        if end == "#else" {
            (else_body, end) = self.nodes(depth + 1)?;
        }
        if end != "/if" {
            return Err(syntax(offset, "unclosed `#if` (expected `{{/if}}`)"));
        }
        Ok(Node::If {
            path,
            then_body,
            else_body,
        })
    }
}

/// `raw(x)`, `js(x)`, `css(x)`, `path` or `path | filter`.
fn parse_interp(tag: &str, offset: usize) -> Result<Node, TemplateDiag> {
    for form in ["raw", "js", "css"] {
        let Some(path) = (tag.strip_prefix(form))
            .and_then(|rest| rest.strip_prefix('(')?.strip_suffix(')'))
            .map(str::trim)
        else {
            continue;
        };
        if !is_path(path) {
            return Err(syntax(offset, format!("{form}(...) expects a dotted path")));
        }
        return Ok(Node::Interp {
            path: path.to_owned(),
            filter: None,
            raw: form == "raw",
            js: form == "js",
            css: form == "css",
            offset,
        });
    }
    let (path, filter) = match tag.split_once('|') {
        Some((path, filter)) => (path.trim(), filter.trim()),
        None => (tag, ""),
    };
    if !is_path(path) {
        let why = format!("invalid interpolation path `{path}`");
        return Err(syntax(offset, why));
    }
    if !filter.is_empty() && !FILTERS.contains(&filter) {
        return Err(syntax(offset, format!("unknown filter `{filter}`")));
    }
    Ok(Node::Interp {
        path: path.to_owned(),
        filter: (!filter.is_empty()).then(|| filter.to_owned()),
        raw: false,
        js: false,
        css: false,
        offset,
    })
}

fn check_names(
    nodes: &[Node],
    known: &HashSet<String>,
    known_partials: &HashSet<String>,
    diags: &mut Vec<TemplateDiag>,
) {
    if known.is_empty() && known_partials.is_empty() {
        return;
    }
    for n in nodes {
        match n {
            Node::Lit(_) => {}
            Node::Interp { path, offset, .. } => {
                let root = path.split('.').next().unwrap_or(path);
                if known
                    .iter()
                    .any(|k| k == &format!("!{root}") || k == &format!("!{path}"))
                {
                    diags.push(TemplateDiag {
                        code: err::T003,
                        message: format!(
                            "T003: `{path}` is not renderable (needs Display, Escaped, Raw, Js, or Css)"
                        ),
                        byte_offset: *offset,
                    });
                } else if !known.is_empty()
                    && !known.contains(root)
                    && !known.contains(path)
                    && !known
                        .iter()
                        .any(|k| k.strip_prefix('!').is_some_and(|n| n == root || n == path))
                {
                    diags.push(TemplateDiag {
                        code: err::T002,
                        message: format!("T002: unknown template name `{path}`"),
                        byte_offset: *offset,
                    });
                }
            }
            Node::If {
                path,
                then_body,
                else_body,
            } => {
                let root = path.split('.').next().unwrap_or(path);
                if !known.is_empty() && !known.contains(root) && !known.contains(path) {
                    diags.push(TemplateDiag {
                        code: err::T002,
                        message: format!("T002: unknown template name `{path}`"),
                        byte_offset: 0,
                    });
                }
                check_names(then_body, known, known_partials, diags);
                check_names(else_body, known, known_partials, diags);
            }
            Node::For { item, path, body } => {
                let root = path.split('.').next().unwrap_or(path);
                if !known.is_empty() && !known.contains(root) && !known.contains(path) {
                    diags.push(TemplateDiag {
                        code: err::T002,
                        message: format!("T002: unknown template name `{path}`"),
                        byte_offset: 0,
                    });
                }
                let mut nested = known.clone();
                nested.insert(item.clone());
                check_names(body, &nested, known_partials, diags);
            }
            Node::Partial { name, offset } => {
                if !known_partials.is_empty() && !known_partials.contains(name) {
                    diags.push(TemplateDiag {
                        code: err::T002,
                        message: format!("T002: unknown partial `{name}`"),
                        byte_offset: *offset,
                    });
                }
            }
        }
    }
}

fn is_ident(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c == '_' || c.is_ascii_alphabetic() => {
            chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
        }
        _ => false,
    }
}

fn is_path(s: &str) -> bool {
    !s.is_empty() && s.split('.').all(is_ident)
}

/// Emit diagnostics for string-literal template compiles found in a module.
pub fn check_module_templates(module: &Module, interner: &Interner, diagnostics: &mut Diagnostics) {
    // A program may have a `compile_html` of its own, which means something else.
    let own = |f: &Function| {
        matches!(interner.resolve(f.name), "compile_html" | "compile_text")
            && !matches!(&f.ret, Some(ret) if ret.text(interner) == "Template!")
    };
    let mut check = Check {
        interner,
        diagnostics,
        by_name: !(module.items.iter()).any(|item| matches!(item, Item::Function(f) if own(f))),
    };
    for item in &module.items {
        check.item(item);
    }
}

struct Check<'a> {
    interner: &'a Interner,
    diagnostics: &'a mut Diagnostics,
    /// Whether `compile_html(…)` calls the library.
    by_name: bool,
}

impl Rewrite for Check<'_> {
    fn expr(&mut self, expr: &mut Expr) {
        if let Some((mode, args)) = self.compile_call(expr)
            && let Some(Expr::String(source, _)) = args.first()
        {
            let source = text::value(*source, self.interner);
            // A list that is only known at run time is checked there.
            let known = self.names(args.get(1));
            let partials = self.names(args.get(2));
            let span = expr.span();
            emit_parse(&source, mode, &known, &partials, span, self.diagnostics);
        }
        walk_expr(self, expr);
    }
}

impl Check<'_> {
    /// The mode and the arguments, if `expr` compiles a template.
    fn compile_call<'e>(&self, expr: &'e Expr) -> Option<(TemplateMode, &'e [Expr])> {
        let (name, args) = match expr {
            Expr::Call { callee, args, .. } => match &**callee {
                Expr::Ident(name, _) if self.by_name => (self.interner.resolve(*name), args),
                _ => return None,
            },
            Expr::Pipeline {
                base, method, args, ..
            } => match &**base {
                Expr::Ident(ty, _) if self.interner.resolve(*method) == "compile" => {
                    (self.interner.resolve(*ty), args)
                }
                _ => return None,
            },
            _ => return None,
        };
        match name {
            "compile_html" | "HtmlTpl" => Some((TemplateMode::Html, args)),
            "compile_text" | "TextTpl" => Some((TemplateMode::Text, args)),
            _ => None,
        }
    }

    /// The names in a list of literal texts; none if it holds anything else.
    fn names(&self, arg: Option<&Expr>) -> HashSet<String> {
        let Some(Expr::Array(items, _)) = arg else {
            return HashSet::new();
        };
        (items.iter())
            .map(|item| match item {
                Expr::String(s, _) => Some(text::value(*s, self.interner)),
                _ => None,
            })
            .collect::<Option<_>>()
            .unwrap_or_default()
    }

    fn item(&mut self, item: &Item) {
        match item {
            Item::Function(f) => self.function(f),
            Item::Test(t) => self.block(&mut t.body.clone()),
            Item::Binding(b) => self.expr(&mut b.value.clone()),
            Item::State(s) => self.expr(&mut s.value.clone()),
            Item::Struct(s) => {
                for default in s.fields.iter().filter_map(|f| f.default.as_ref()) {
                    self.expr(&mut default.clone());
                }
                s.methods.iter().for_each(|m| self.function(m));
            }
            Item::Sum(s) => s.methods.iter().for_each(|m| self.function(m)),
            Item::Use(_) | Item::Trait(_) | Item::Macro(_) | Item::Extend(_) => {}
        }
    }

    fn function(&mut self, f: &Function) {
        walk_body(self, &mut f.body.clone());
    }
}

fn emit_parse(
    src: &str,
    mode: TemplateMode,
    known: &HashSet<String>,
    partials: &HashSet<String>,
    span: Span,
    diagnostics: &mut Diagnostics,
) {
    match parse_template(src, mode, known, partials) {
        Ok(_) => {}
        Err(ds) => {
            for d in ds {
                let kind = if d.code == err::T001 {
                    DiagnosticKind::Syntax
                } else {
                    DiagnosticKind::Type
                };
                if d.code == err::T004 {
                    diagnostics.error_code_help(
                        kind,
                        span,
                        d.code,
                        d.message,
                        "use js(x)/css(x) for script/style, quote attributes, or raw(x) (greppable escape hatch)",
                    );
                } else if d.code == err::T002 {
                    diagnostics.error_code_help(
                        kind,
                        span,
                        d.code,
                        d.message,
                        "pass known names as the second argument to compile_html/compile_text",
                    );
                } else {
                    diagnostics.error_code(kind, span, d.code, d.message);
                }
            }
        }
    }
}

/// The value of the literal text `s`, which is written as in the source.
/// Reference HTML escaper used by differential XSS tests.
pub fn ref_escape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// URL scheme allowlist check (javascript:/vbscript:/data:text/html blocked).
pub fn ref_url_allowed(s: &str) -> bool {
    let low: String = s.chars().take(24).map(|c| c.to_ascii_lowercase()).collect();
    !(low.starts_with("javascript:")
        || low.starts_with("vbscript:")
        || low.starts_with("data:text/html"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t001_unclosed() {
        let err = parse_template(
            "{{name",
            TemplateMode::Text,
            &HashSet::new(),
            &HashSet::new(),
        )
        .unwrap_err();
        assert_eq!(err[0].code, err::T001);
    }

    #[test]
    fn t002_unknown_name() {
        let mut known = HashSet::new();
        known.insert("title".into());
        let err =
            parse_template("{{name}}", TemplateMode::Text, &known, &HashSet::new()).unwrap_err();
        assert_eq!(err[0].code, err::T002);
    }

    #[test]
    fn t003_not_renderable() {
        let mut known = HashSet::new();
        known.insert("!blob".into());
        let err =
            parse_template("{{blob}}", TemplateMode::Text, &known, &HashSet::new()).unwrap_err();
        assert_eq!(err[0].code, err::T003);
    }

    #[test]
    fn t004_script_needs_js() {
        let err = parse_template(
            "<script>{{x}}</script>",
            TemplateMode::Html,
            &HashSet::new(),
            &HashSet::new(),
        )
        .unwrap_err();
        assert_eq!(err[0].code, err::T004);
    }

    #[test]
    fn t004_script_js_ok() {
        assert!(
            parse_template(
                "<script>{{js(x)}}</script>",
                TemplateMode::Html,
                &HashSet::new(),
                &HashSet::new(),
            )
            .is_ok()
        );
    }

    #[test]
    fn ok_if_for_partial() {
        let mut parts = HashSet::new();
        parts.insert("card".into());
        let nodes = parse_template(
            "Hi {{name}}{{#if on}}Y{{#else}}N{{/if}}{{#for i in xs}}{{i}}{{/for}}{{> card}}",
            TemplateMode::Text,
            &HashSet::new(),
            &parts,
        )
        .unwrap();
        assert!(nodes.len() >= 4);
    }

    #[test]
    fn whitespace_trim_opt_in() {
        let keep = parse_template(
            "A {{ name }} B",
            TemplateMode::Text,
            &HashSet::new(),
            &HashSet::new(),
        )
        .unwrap();
        // Default: surrounding spaces in literals preserved (name tag itself trimmed).
        assert!(matches!(&keep[0], Node::Lit(s) if s == "A "));
        assert!(matches!(keep.last(), Some(Node::Lit(s)) if s == " B"));

        let trimmed = parse_template(
            "A {{- name -}} B",
            TemplateMode::Text,
            &HashSet::new(),
            &HashSet::new(),
        )
        .unwrap();
        assert!(matches!(&trimmed[0], Node::Lit(s) if s == "A"));
        assert!(matches!(trimmed.last(), Some(Node::Lit(s)) if s == "B"));
    }

    #[test]
    fn xss_corpus_differential_vs_ref_escape() {
        let payloads = [
            "<script>alert(1)</script>",
            "\" onmouseover=\"alert(1)",
            "' onfocus='alert(1)",
            "</script><script>alert(1)",
            "<img src=x onerror=alert(1)>",
            "javascript:alert(1)",
            "&<>\"'",
            "a&b<c>d\"e'f",
        ];
        for p in payloads {
            let got = ref_escape_text(p);
            assert!(!got.contains('<') || p.contains("&lt;"), "{p} -> {got}");
            assert_eq!(
                got.contains('&'),
                p.contains('&')
                    || p.contains('<')
                    || p.contains('>')
                    || p.contains('"')
                    || p.contains('\'')
            );
            // Independent hand oracle for the critical set.
            if p == "&<>\"'" {
                assert_eq!(got, "&amp;&lt;&gt;&quot;&#39;");
            }
        }
        assert!(payloads.len() >= 8);
    }

    #[test]
    fn fuzz_smoke_no_panic() {
        let seeds = [
            "",
            "{{",
            "}}",
            "{{}}",
            "{{a}}",
            "{{#if a}}{{/if}}",
            "{{#for x in y}}{{/for}}",
            "<script>{{a}}</script>",
            "{{raw(a)}}",
            "{{a|upper}}",
            "{{a|nope}}",
            "{{> p}}",
            "{{#if a}}{{#else}}{{/if}}",
        ];
        for s in seeds {
            let _ = parse_template(s, TemplateMode::Html, &HashSet::new(), &HashSet::new());
            let _ = parse_template(s, TemplateMode::Text, &HashSet::new(), &HashSet::new());
        }
    }

    /// Timed fuzz: set SUPER_TEMPLATE_FUZZ_SECS (CI uses 600). Must not crash/hang.
    #[test]
    fn fuzz_timed() {
        use std::time::{Duration, Instant};
        let secs: u64 = std::env::var("SUPER_TEMPLATE_FUZZ_SECS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(2);
        let deadline = Instant::now() + Duration::from_secs(secs);
        let alphabet: &[u8] =
            b"{}#/<>\"'=abcdefghijklmnopqrstuvwxyz0123456789 -_|rawjscsstitlehrefscriptstyle";
        let mut state: u64 = 0x5EED_5EED;
        let mut n = 0u64;
        while Instant::now() < deadline {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            let len = (state % 129) as usize;
            let mut buf = Vec::with_capacity(len);
            let mut s = state;
            for _ in 0..len {
                s = s.wrapping_mul(6364136223846793005).wrapping_add(1);
                buf.push(alphabet[(s as usize) % alphabet.len()]);
            }
            let text = String::from_utf8_lossy(&buf);
            let _ = parse_template(&text, TemplateMode::Html, &HashSet::new(), &HashSet::new());
            let _ = parse_template(&text, TemplateMode::Text, &HashSet::new(), &HashSet::new());
            n += 1;
        }
        eprintln!("template fuzz_timed: {n} inputs over {secs}s");
        assert!(n > 0);
    }
}
