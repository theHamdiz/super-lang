//! Pratt / recursive-descent parser for Super.

use crate::ast::*;
use crate::lexer::Lexer;
use crate::token::{ContextualKeyword, Token, TokenKind};
use std::borrow::Cow;
use std::collections::HashSet;
use super_core::names::writer;
use super_core::{
    BytePos, Diagnostic, DiagnosticKind, Diagnostics, Interner, Severity, Span, SymId,
};

struct Preamble {
    outer: SymId,
    inner_lines: Vec<String>,
    attrs: Vec<MetaAttr>,
}

/// What an attribute stands before.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    Function,
    Method,
    Binding,
    Loop,
    Other,
}

pub struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
    /// Source text that token spans index into, starting at byte `source_base`
    /// of file `source_file`. Spans outside this window have no text.
    source: &'a str,
    source_base: u32,
    source_file: u32,
    /// `line_starts[i]` is true when token `i` is the first on its line.
    line_starts: Cow<'a, [bool]>,
    /// Byte offsets of every `\n` in `source` (file mode), for macro locations.
    newlines: Vec<u32>,
    /// Location reported by macro calls parsed out of an expansion.
    inherited_location: Option<(u32, u32)>,
    /// Set while parsing `if`/`while`/`for` heads so `#NAME {` stays a value
    /// followed by the body block rather than a brace-delimited macro call.
    in_block_head: bool,
    interner: &'a mut Interner,
    diagnostics: &'a mut Diagnostics,
    /// `//!` / `/*!` lines collected for the enclosing module.
    module_doc_lines: Vec<String>,
    /// How deep the code being parsed is nested.
    depth: u32,
    /// Set when the code is nested too deep: the rest is not read.
    gave_up: bool,
    /// The laws made from `#ensures` so far.
    contract_names: HashSet<String>,
}

/// Later passes go through nested code by recursion, so its depth has a limit.
const MOST_NESTED: u32 = 1_000;
/// The same for operators and calls in a row, as in `a + b + c`.
const LONGEST_CHAIN: u32 = 3_000;

impl<'a> Parser<'a> {
    pub fn new(
        tokens: &'a [Token],
        source: &'a str,
        interner: &'a mut Interner,
        diagnostics: &'a mut Diagnostics,
    ) -> Self {
        let mut line_starts = Vec::with_capacity(tokens.len());
        let mut prev_hi = 0usize;
        for (index, token) in tokens.iter().enumerate() {
            let lo = token.span.lo.as_usize();
            let starts = index == 0 || source.get(prev_hi..lo).is_none_or(|gap| gap.contains('\n'));
            line_starts.push(starts);
            prev_hi = token.span.hi.as_usize();
        }
        let newlines = source
            .bytes()
            .enumerate()
            .filter(|(_, byte)| *byte == b'\n')
            .map(|(offset, _)| offset as u32)
            .collect();
        Self {
            tokens,
            pos: 0,
            source,
            source_base: 0,
            source_file: tokens.first().map_or(0, |token| token.span.file),
            line_starts: Cow::Owned(line_starts),
            newlines,
            inherited_location: None,
            in_block_head: false,
            interner,
            diagnostics,
            module_doc_lines: Vec::new(),
            depth: 0,
            gave_up: false,
            contract_names: HashSet::new(),
        }
    }

    /// Parser over tokens produced by macro expansion. `window` is the source
    /// text of the outermost call (`text`, starting at byte `base` of `file`).
    pub fn for_expansion(
        stream: &'a TokenStream,
        window: (&'a str, u32, u32),
        location: (u32, u32),
        interner: &'a mut Interner,
        diagnostics: &'a mut Diagnostics,
    ) -> Self {
        Self {
            tokens: &stream.tokens,
            pos: 0,
            source: window.0,
            source_base: window.1,
            source_file: window.2,
            line_starts: Cow::Borrowed(&stream.line_starts),
            newlines: Vec::new(),
            inherited_location: Some(location),
            in_block_head: false,
            interner,
            diagnostics,
            module_doc_lines: Vec::new(),
            depth: 0,
            gave_up: false,
            contract_names: HashSet::new(),
        }
    }

    /// Number of tokens consumed so far.
    pub fn position(&self) -> usize {
        self.pos
    }

    /// Consume a `,` if it is next.
    pub fn eat_comma(&mut self) -> bool {
        self.eat(TokenKind::Comma)
    }

    /// Resume parsing at token `pos` (macro fragment matching).
    pub fn seek(&mut self, pos: usize) {
        self.pos = pos.min(self.tokens.len());
    }

    /// Parse a `{ … }` block (the `block` macro fragment).
    pub fn parse_block_fragment(&mut self) -> Block {
        self.parse_block()
    }

    /// True once every token has been consumed.
    pub fn at_end(&self) -> bool {
        self.pos >= self.tokens.len() || self.is(TokenKind::Eof)
    }

    /// Parse one expression (used by macro fragments and expansions).
    pub fn parse_expression(&mut self) -> Expr {
        self.parse_expr(0)
    }

    /// Parse an expression that binds tighter than comparison, logic, ranges,
    /// `or`, and assignment (the `term` macro fragment).
    pub fn parse_term(&mut self) -> Expr {
        self.parse_expr(15)
    }

    /// Parse a type expression (the `type` macro fragment).
    pub fn parse_type(&mut self) -> TypeExpr {
        self.parse_type_expr()
    }

    /// Parse statements until the end of input, as the body of a block.
    pub fn parse_statements(&mut self) -> Vec<Stmt> {
        let mut stmts = Vec::new();
        while !self.at_end() {
            let pos = self.pos;
            let stmt = self.parse_stmt();
            if self.pos == pos && matches!(stmt, Stmt::Expr(Expr::None(_))) {
                self.error_here("unexpected token in macro expansion");
                self.advance();
                continue;
            }
            stmts.push(stmt);
        }
        stmts
    }

    /// Text of `span` when it lies inside this parser's source window.
    fn span_text(&self, span: Span) -> Option<&'a str> {
        if span.file_index() != self.source_file || span.lo.0 < self.source_base {
            return None;
        }
        let lo = (span.lo.0 - self.source_base) as usize;
        let hi = (span.hi.0.checked_sub(self.source_base)?) as usize;
        self.source.get(lo..hi)
    }

    pub fn parse_module(&mut self) -> Module {
        let start = self.current().span;
        self.module_doc_lines.clear();
        let mut items = Vec::new();
        while !self.is(TokenKind::Eof) {
            let before = self.pos;
            let errors = self.diagnostics.len();
            let mut group = self.parse_item_group();
            if let Some(next) = self.recover_after(errors) {
                group.retain(|item| item.span().lo < next);
            }
            if group.is_empty() {
                if self.pos == before {
                    self.advance();
                }
            } else {
                items.extend(group);
            }
        }
        let end = self.previous_span();
        let docs = if self.module_doc_lines.is_empty() {
            self.blank_doc()
        } else {
            let text = self.module_doc_lines.join("\n");
            self.interner.intern(&text)
        };
        Module {
            items,
            span: start.merge(end),
            docs,
            macros: Vec::new(),
            macro_files: Vec::new(),
            hidden: Default::default(),
            visible: Default::default(),
            used: Default::default(),
            generics: Default::default(),
            constants: Default::default(),
            computed: Default::default(),
        }
    }

    /// Leading `///` / `/**` (outer), `//!` / `/*!` (inner), and meta attributes.
    fn take_preamble(&mut self) -> Preamble {
        let mut outer_lines = Vec::new();
        let mut inner_lines = Vec::new();
        let mut attrs = Vec::new();
        loop {
            match self.current().kind {
                TokenKind::DocOuter => {
                    let tok = self.advance();
                    outer_lines.push(self.doc_text(tok));
                }
                TokenKind::DocInner => {
                    let tok = self.advance();
                    inner_lines.push(self.doc_text(tok));
                }
                TokenKind::MetaCommentLine | TokenKind::MetaCommentBlock => {
                    attrs.push(self.parse_meta_attr_token());
                }
                TokenKind::Hash if self.looks_like_hash_meta_attr() => {
                    attrs.push(self.parse_hash_meta_attr());
                }
                _ => break,
            }
        }
        let outer = if outer_lines.is_empty() {
            self.blank_doc()
        } else {
            let text = outer_lines.join("\n");
            self.interner.intern(&text)
        };
        Preamble {
            outer,
            inner_lines,
            attrs,
        }
    }

    fn doc_text(&self, tok: Token) -> String {
        tok.sym
            .map(|sym| self.interner.resolve(sym).to_string())
            .unwrap_or_default()
    }

    fn blank_doc(&mut self) -> SymId {
        self.interner.intern("")
    }

    fn doc_empty(&self, docs: SymId) -> bool {
        self.interner.resolve(docs).is_empty()
    }

    fn prepend_doc(&mut self, outer: SymId, inner: SymId) -> SymId {
        let outer_text = self.interner.resolve(outer).to_string();
        let inner_text = self.interner.resolve(inner).to_string();
        match (outer_text.is_empty(), inner_text.is_empty()) {
            (true, _) => inner,
            (_, true) => outer,
            _ => self.interner.intern(&format!("{outer_text}\n{inner_text}")),
        }
    }

    fn join_doc(&mut self, existing: SymId, lines: &[String]) -> SymId {
        if lines.is_empty() {
            return existing;
        }
        let extra = lines.join("\n");
        let prev = self.interner.resolve(existing).to_string();
        if prev.is_empty() {
            self.interner.intern(&extra)
        } else {
            self.interner.intern(&format!("{prev}\n{extra}"))
        }
    }

    /// Skip documentation and meta-comment tokens when peeking.
    fn sig_at(&self, mut index: usize) -> (usize, Option<TokenKind>) {
        loop {
            match self.peek_kind(index) {
                Some(
                    TokenKind::DocOuter
                    | TokenKind::DocInner
                    | TokenKind::MetaCommentLine
                    | TokenKind::MetaCommentBlock,
                ) => index += 1,
                other => return (index, other),
            }
        }
    }

    /// `#inline` / `#simd` / `#unroll(N)` / `#get("/…")` — not `#Name = expr` comptime bindings.
    fn looks_like_hash_meta_attr(&self) -> bool {
        if self.current().kind != TokenKind::Hash {
            return false;
        }
        match self.peek_kind(1) {
            Some(TokenKind::Ident) => {
                let sym = self.tokens.get(self.pos + 1).and_then(|t| t.sym);
                let Some(sym) = sym else {
                    return false;
                };
                crate::intrinsics::is_attribute_macro(self.word(sym))
            }
            _ => false,
        }
    }

    fn parse_hash_meta_attr(&mut self) -> MetaAttr {
        let start = self.expect(TokenKind::Hash).span;
        let name_tok = self.advance();
        let name = name_tok
            .sym
            .map(|s| self.interner.resolve(s).to_string())
            .unwrap_or_default();
        let contract = match name.as_str() {
            "requires" => Some(MetaAttrKind::Requires as fn(Box<Expr>) -> MetaAttrKind),
            "ensures" => Some(MetaAttrKind::Ensures as fn(_) -> _),
            "memory" => Some(MetaAttrKind::Memory as fn(_) -> _),
            _ => None,
        };
        if let Some(contract) = contract {
            return self.parse_contract(start, &name, contract);
        }
        if name == "uses" {
            return self.parse_uses(start);
        }
        if name == crate::contracts::NEVER_PANICS {
            // The law of a contract says that the call ends without a panic, whatever else it says.
            let span = start.merge(self.previous_span());
            return MetaAttr {
                raw: self.interner.intern(&name),
                kind: MetaAttrKind::Ensures(Box::new(Expr::Bool(true, span))),
                span,
            };
        }
        let mut text = name;
        if self.eat(TokenKind::LParen) {
            text.push('(');
            // Copy raw args until matching `)`.
            let mut depth = 1usize;
            while !self.is(TokenKind::Eof) && depth > 0 {
                let tok = self.advance();
                match tok.kind {
                    TokenKind::LParen => {
                        depth += 1;
                        text.push('(');
                    }
                    TokenKind::RParen => {
                        depth -= 1;
                        text.push(')');
                    }
                    TokenKind::Comma => text.push(','),
                    TokenKind::Int => {
                        if let Some(s) = tok.sym {
                            text.push_str(self.interner.resolve(s));
                        }
                    }
                    TokenKind::Ident => {
                        if let Some(s) = tok.sym {
                            text.push_str(self.interner.resolve(s));
                        }
                    }
                    TokenKind::Test => text.push_str("test"),
                    TokenKind::String => {
                        // Preserve quotes so `#law("…")` / `#proof(…)` round-trip.
                        if let Some(s) = tok.sym {
                            text.push('"');
                            text.push_str(self.interner.resolve(s));
                            text.push('"');
                        }
                    }
                    TokenKind::Dot => text.push('.'),
                    TokenKind::Colon => text.push(':'),
                    TokenKind::Eq => text.push('='),
                    TokenKind::Bang => text.push('!'),
                    TokenKind::AmpAmp => text.push_str("&&"),
                    TokenKind::PipePipe => text.push_str("||"),
                    TokenKind::Plus | TokenKind::Minus => {
                        // Keep arithmetic punctuation inside meta args when present.
                        text.push(if tok.kind == TokenKind::Plus {
                            '+'
                        } else {
                            '-'
                        });
                    }
                    _ => {}
                }
            }
        }
        let raw = self.interner.intern(&text);
        let kind = parse_meta_directive(&text, self.interner);
        MetaAttr {
            kind,
            span: start.merge(self.previous_span()),
            raw,
        }
    }

    /// `(expression)` after `#requires`, `#ensures` or `#memory`.
    fn parse_contract(
        &mut self,
        start: Span,
        name: &str,
        kind: fn(Box<Expr>) -> MetaAttrKind,
    ) -> MetaAttr {
        self.expect(TokenKind::LParen);
        let head = std::mem::replace(&mut self.in_block_head, false);
        let cond = Box::new(self.parse_expr(0));
        self.in_block_head = head;
        self.expect(TokenKind::RParen);
        let source = self.span_text(cond.span()).unwrap_or("…");
        let source = source.split_whitespace().collect::<Vec<_>>().join(" ");
        MetaAttr {
            raw: self.interner.intern(&format!("{name}({source})")),
            kind: kind(cond),
            span: start.merge(self.previous_span()),
        }
    }

    /// The rest of `#uses(files, net)`.
    fn parse_uses(&mut self, start: Span) -> MetaAttr {
        use crate::services::{SERVICES, Services};

        let mut services = Services::NONE;
        let mut words = Vec::new();
        self.expect(TokenKind::LParen);
        while !self.is(TokenKind::RParen) && !self.is(TokenKind::Eof) {
            let word = self.advance();
            let name = self.span_text(word.span).unwrap_or_default().to_owned();
            match Services::named(&name) {
                Some(service) => services = services.and(service),
                None => {
                    let known = SERVICES.map(|(name, _)| name).join(", ");
                    self.diagnostics.error_help(
                        DiagnosticKind::Syntax,
                        word.span,
                        format!("there is no service `{name}`"),
                        format!("the services are {known}"),
                    );
                }
            }
            words.push(name);
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RParen);
        MetaAttr {
            raw: self.interner.intern(&format!("uses({})", words.join(","))),
            kind: MetaAttrKind::Uses(services),
            span: start.merge(self.previous_span()),
        }
    }

    /// Build the contracts of the functions and methods in `items` into them, and add the laws
    /// that state what they ensure.
    fn apply_contracts(&mut self, items: &mut Vec<Item>) {
        let mut laws = Vec::new();
        let mut contracts = crate::contracts::Contracts {
            interner: self.interner,
            diagnostics: self.diagnostics,
            names: &mut self.contract_names,
            made: 0,
            inner: Vec::new(),
        };
        for item in items.iter_mut() {
            match item {
                Item::Function(f) => {
                    laws.extend(contracts.apply(f, &[]));
                    laws.extend(contracts.inner.drain(..).map(Item::Function));
                }
                Item::Struct(s) | Item::Extend(s) => {
                    let (of, methods) = (&s.generics, s.methods.iter_mut());
                    laws.extend(methods.filter_map(|f| contracts.apply(f, of)));
                    s.methods.append(&mut contracts.inner);
                }
                Item::Sum(s) => {
                    let (of, methods) = (&s.generics, s.methods.iter_mut());
                    laws.extend(methods.filter_map(|f| contracts.apply(f, of)));
                    s.methods.append(&mut contracts.inner);
                }
                Item::Trait(t) => {
                    for method in &mut t.methods {
                        contracts.apply_to_trait(method);
                    }
                }
                _ => {}
            }
        }
        items.append(&mut laws);
    }

    fn parse_meta_attr_token(&mut self) -> MetaAttr {
        let tok = self.advance();
        let raw = tok.sym.unwrap_or_else(|| self.interner.intern(""));
        let text = self.interner.resolve(raw).to_string();
        let kind = parse_meta_directive(&text, self.interner);
        MetaAttr {
            kind,
            span: tok.span,
            raw,
        }
    }

    /// One preamble may expand to several items (`+a, +b, c = 1, 2, 3`).
    fn parse_item_group(&mut self) -> Vec<Item> {
        let pre = self.take_preamble();
        self.module_doc_lines.extend(pre.inner_lines);
        if self.is(TokenKind::Eof) {
            if !self.doc_empty(pre.outer) {
                self.error_here("documentation comment is not attached to a declaration");
            }
            if pre.attrs.is_empty() {
                return Vec::new();
            }
        }
        let mut cfg_attrs = Vec::new();
        let mut attrs = Vec::new();
        for attr in pre.attrs {
            if matches!(attr.kind, MetaAttrKind::Cfg(_)) {
                cfg_attrs.push(attr);
            } else {
                attrs.push(attr);
            }
        }
        let docs = pre.outer;
        // These say something about a type or value they name, not about the next item.
        let (facts, attrs): (Vec<_>, Vec<_>) = attrs.into_iter().partition(|attr| {
            matches!(
                attr.kind,
                MetaAttrKind::AssertSize { .. } | MetaAttrKind::Inspect(_)
            )
        });
        let mut items = Vec::new();
        if let Some(first) = facts.first() {
            let span = first.span;
            items.push(Item::Binding(Binding {
                exported: false,
                mutable: false,
                comptime: true,
                name: self.interner.intern(crate::meta::ATTRIBUTE_ITEM),
                ty: None,
                value: Expr::None(span),
                span,
                attrs: facts,
                docs: self.blank_doc(),
            }));
        }
        if self.is(TokenKind::Eof) {
            cfg_attrs.extend(attrs);
            self.attrs_on(cfg_attrs, Place::Other);
            return items;
        }
        if self.looks_like_multi_binding_item() {
            items.extend(self.parse_multi_binding_items(attrs, docs));
        } else {
            items.extend(self.parse_item_single(attrs, docs));
        }
        self.apply_contracts(&mut items);
        if cfg_attrs.is_empty() {
            return items;
        }
        let guard_span = cfg_attrs[0].span;
        let mut guarded = Vec::with_capacity(items.len() * 2);
        for item in items {
            guarded.push(Item::Binding(Binding {
                exported: false,
                mutable: false,
                comptime: false,
                name: self.interner.intern("__cfg_guard"),
                ty: None,
                value: Expr::None(guard_span),
                span: guard_span,
                attrs: cfg_attrs.clone(),
                docs: self.blank_doc(),
            }));
            guarded.push(item);
        }
        guarded
    }

    fn parse_item_single(&mut self, attrs: Vec<MetaAttr>, docs: SymId) -> Option<Item> {
        match self.current().kind {
            TokenKind::Use => {
                let item = Item::Use(self.parse_use(false));
                Some(self.finish_item(item, Vec::new(), docs))
            }
            TokenKind::Test => {
                let item = Item::Test(self.parse_test());
                Some(self.finish_item(item, Vec::new(), docs))
            }
            TokenKind::State => {
                let item = Item::State(self.parse_state());
                Some(self.finish_item(item, Vec::new(), docs))
            }
            TokenKind::Hash if self.looks_like_macro_def() => {
                Some(Item::Macro(self.parse_macro_def(false, docs)))
            }
            TokenKind::Hash => {
                let item = self.parse_comptime_item(false, attrs)?;
                Some(self.finish_item(item, Vec::new(), docs))
            }
            TokenKind::Plus if self.peek_kind(1) == Some(TokenKind::Use) => {
                self.advance();
                let item = Item::Use(self.parse_use(true));
                Some(self.finish_item(item, Vec::new(), docs))
            }
            TokenKind::Plus => {
                // `+#NAME = …` exports a comptime binding; `+#name { … }` a macro.
                if self.peek_kind(1) == Some(TokenKind::Hash) {
                    self.advance(); // consume `+`
                    if self.looks_like_macro_def() {
                        return Some(Item::Macro(self.parse_macro_def(true, docs)));
                    }
                    let item = self.parse_comptime_item(true, attrs)?;
                    return Some(self.finish_item(item, Vec::new(), docs));
                }
                let item = self.parse_exported_item()?;
                Some(self.finish_item(item, attrs, docs))
            }
            TokenKind::Ident => {
                let item = self.parse_named_item(false)?;
                Some(self.finish_item(item, attrs, docs))
            }
            _ => {
                if self.is(TokenKind::Ident) && self.looks_like_binding() {
                    let mut b = self.parse_binding(false, false);
                    b.attrs = attrs;
                    b.docs = docs;
                    return Some(Item::Binding(b));
                }
                if !self.doc_empty(docs) {
                    self.error_here("documentation comment is not attached to a declaration");
                }
                self.error_here("expected item");
                None
            }
        }
    }

    /// `+tasks, +next_id, name = [], 1, "Ahmad"` — module-level multi-binding.
    /// Each name may carry its own `+` (export) or stay private; optional `: T`.
    fn looks_like_multi_binding_item(&self) -> bool {
        let mut i = 0usize;
        if matches!(self.peek_kind(i), Some(TokenKind::Plus | TokenKind::Minus)) {
            i += 1;
        }
        let Some(name_kind) = self.peek_kind(i) else {
            return false;
        };
        if !Self::is_binding_name_kind(name_kind) {
            return false;
        }
        if self.looks_like_conforming_type_at(i) {
            return false;
        }
        i += 1;
        if self.peek_kind(i) == Some(TokenKind::Colon) {
            i = self.skip_type_tokens(i + 1);
        }
        self.peek_kind(i) == Some(TokenKind::Comma)
    }

    /// Skip a type-expression's tokens until a top-level `,` / `=` / brace / EOF.
    fn skip_type_tokens(&self, mut i: usize) -> usize {
        if let Some(end) = self.type_end(self.pos + i, 0) {
            return end - self.pos;
        }
        let mut depth = 0i32;
        while let Some(k) = self.peek_kind(i) {
            match k {
                TokenKind::LBracket | TokenKind::LParen => {
                    depth += 1;
                    i += 1;
                }
                TokenKind::RBracket | TokenKind::RParen => {
                    depth -= 1;
                    i += 1;
                }
                TokenKind::Comma | TokenKind::Eq | TokenKind::LBrace | TokenKind::RBrace
                    if depth == 0 =>
                {
                    return i;
                }
                TokenKind::Eof => return i,
                _ => i += 1,
            }
        }
        i
    }

    fn parse_multi_binding_items(&mut self, attrs: Vec<MetaAttr>, docs: SymId) -> Vec<Item> {
        let attrs = self.attrs_on(attrs, Place::Binding);
        let mut targets: Vec<(bool, SymId, Option<TypeExpr>, Span)> = Vec::new();
        loop {
            let exported = if self.eat(TokenKind::Plus) {
                true
            } else {
                let _ = self.eat(TokenKind::Minus);
                false
            };
            let start = self.current().span;
            let name = self.expect_ident();
            let ty = if self.eat(TokenKind::Colon) {
                Some(self.parse_type_expr())
            } else {
                None
            };
            let span = start.merge(self.previous_span());
            targets.push((exported, name, ty, span));
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::Eq);
        let mut values = Vec::new();
        loop {
            values.push(self.parse_expr(1));
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        if targets.len() != values.len() {
            self.error_here(format!(
                "multi-binding has {} names but {} values",
                targets.len(),
                values.len()
            ));
        }
        let blank = self.blank_doc();
        let mut out = Vec::with_capacity(targets.len());
        for (idx, ((exported, name, ty, tspan), value)) in
            targets.into_iter().zip(values).enumerate()
        {
            let span = tspan.merge(value.span());
            out.push(Item::Binding(Binding {
                exported,
                mutable: false,
                comptime: false,
                name,
                ty,
                value,
                span,
                attrs: if idx == 0 { attrs.clone() } else { Vec::new() },
                docs: if idx == 0 { docs } else { blank },
            }));
        }
        out
    }

    fn attrs_of_item(&mut self, attrs: Vec<MetaAttr>, item: &Item) -> Vec<MetaAttr> {
        let place = match item {
            Item::Function(_) => Place::Function,
            Item::Binding(b) if !b.comptime => Place::Binding,
            _ => Place::Other,
        };
        self.attrs_on(attrs, place)
    }

    /// The attributes that mean something at `place`; the others are errors.
    fn attrs_on(&mut self, attrs: Vec<MetaAttr>, place: Place) -> Vec<MetaAttr> {
        let mut kept = Vec::with_capacity(attrs.len());
        for attr in attrs {
            let belongs = match attr.kind {
                MetaAttrKind::Unroll(_) | MetaAttrKind::Simd => "directly before a `for` loop",
                MetaAttrKind::Inline
                | MetaAttrKind::Symmetric
                | MetaAttrKind::Requires(_)
                | MetaAttrKind::Ensures(_)
                | MetaAttrKind::Memory(_)
                | MetaAttrKind::Uses(_) => "directly before a function",
                MetaAttrKind::Law { .. } | MetaAttrKind::Proof { .. } => {
                    "directly before a function outside of a type"
                }
                MetaAttrKind::Route { .. } => "directly before a function or a `|req| …` binding",
                MetaAttrKind::AssertSize { .. }
                | MetaAttrKind::Inspect(_)
                | MetaAttrKind::Cfg(_) => "before something at the top level of a file",
                MetaAttrKind::Unknown => "",
            };
            let fits = match attr.kind {
                MetaAttrKind::Unroll(_) | MetaAttrKind::Simd => place == Place::Loop,
                MetaAttrKind::Route { .. } => matches!(place, Place::Function | Place::Binding),
                MetaAttrKind::Inline
                | MetaAttrKind::Symmetric
                | MetaAttrKind::Requires(_)
                | MetaAttrKind::Ensures(_)
                | MetaAttrKind::Memory(_)
                | MetaAttrKind::Uses(_) => {
                    matches!(place, Place::Function | Place::Method)
                }
                MetaAttrKind::Law { .. } | MetaAttrKind::Proof { .. } => place == Place::Function,
                _ => false,
            };
            if fits {
                kept.push(attr);
                continue;
            }
            let text = self.interner.resolve(attr.raw).trim();
            let message = if belongs.is_empty() {
                format!("there is no attribute `#{text}`")
            } else {
                format!("`#{text}` belongs {belongs}")
            };
            self.diagnostics
                .error(DiagnosticKind::Syntax, attr.span, message);
        }
        kept
    }

    fn finish_item(&mut self, mut item: Item, attrs: Vec<MetaAttr>, docs: SymId) -> Item {
        let attrs = self.attrs_of_item(attrs, &item);
        match &mut item {
            Item::Function(f) => {
                f.attrs.extend(attrs);
                f.docs = self.prepend_doc(docs, f.docs);
            }
            Item::Struct(s) | Item::Extend(s) => {
                s.docs = self.prepend_doc(docs, s.docs);
            }
            Item::Sum(s) => {
                s.docs = self.prepend_doc(docs, s.docs);
            }
            Item::Binding(b) => {
                b.attrs.extend(attrs);
                b.docs = self.prepend_doc(docs, b.docs);
            }
            Item::Use(u) => u.docs = docs,
            Item::State(s) => s.docs = docs,
            Item::Test(t) => t.docs = docs,
            Item::Trait(t) => t.docs = self.prepend_doc(docs, t.docs),
            Item::Macro(m) => m.docs = self.prepend_doc(docs, m.docs),
        }
        item
    }

    fn parse_comptime_item(&mut self, exported: bool, attrs: Vec<MetaAttr>) -> Option<Item> {
        let start = self.expect(TokenKind::Hash).span;
        // #if / #for / #{ as top-level are rare; primarily #Name = expr
        if self.is(TokenKind::If)
            || self.is(TokenKind::For)
            || self.is(TokenKind::Each)
            || self.is(TokenKind::LBrace)
        {
            let expr = self.parse_hash_expr_after_hash(start);
            return Some(Item::Binding(Binding {
                exported,
                mutable: false,
                comptime: true,
                name: self.interner.intern(crate::meta::STATEMENT_ITEM),
                ty: None,
                value: expr,
                span: start.merge(self.previous_span()),
                attrs,
                docs: self.blank_doc(),
            }));
        }
        let name = self.expect_ident();
        // `#name(#param: T, …) : Ret => body` — named comptime specialization function.
        if self.is(TokenKind::LParen) {
            self.expect(TokenKind::LParen);
            let mut params = Vec::new();
            while !self.is(TokenKind::RParen) && !self.is(TokenKind::Eof) {
                params.push(self.parse_param(None));
                if !self.eat(TokenKind::Comma) {
                    break;
                }
            }
            self.expect(TokenKind::RParen);
            let ret = if self.eat(TokenKind::Colon) {
                Some(self.parse_type_expr())
            } else {
                None
            };
            let body = if self.eat(TokenKind::FatArrow) {
                FnBody::Expr(self.parse_expr(0))
            } else if self.is(TokenKind::Eq) {
                self.error_here(
                    "expression function bodies use `=>`, not `=`; write `f(...) => expr` or `f(...) { … }`",
                );
                self.advance();
                FnBody::Expr(self.parse_expr(0))
            } else {
                FnBody::Block(self.parse_block())
            };
            return Some(Item::Function(Function {
                exported,
                private: false,
                name,
                owner: None,
                generics: Vec::new(),
                params,
                ret,
                body,
                span: start.merge(self.previous_span()),
                attrs,
                docs: self.blank_doc(),
            }));
        }
        let ty = if self.eat(TokenKind::Colon) {
            Some(self.parse_type_expr())
        } else {
            None
        };
        self.expect(TokenKind::Eq);
        let value = self.parse_expr(0);
        Some(Item::Binding(Binding {
            exported,
            mutable: false,
            comptime: true,
            name,
            ty,
            value,
            span: start.merge(self.previous_span()),
            attrs,
            docs: self.blank_doc(),
        }))
    }

    fn parse_exported_item(&mut self) -> Option<Item> {
        self.expect(TokenKind::Plus);
        self.parse_named_item(true)
    }

    fn parse_named_item(&mut self, exported: bool) -> Option<Item> {
        if self.is_function_header() {
            return Some(Item::Function(self.parse_function(exported)));
        }
        // Name[T] = { … }, Name[T]: Trait = { … }, Name[T] = trait { … }
        if let Some(after) = self.after_type_params() {
            if self.peek_kind(after) == Some(TokenKind::Eq)
                && self.peek_kind(after + 1) == Some(TokenKind::Trait)
            {
                return Some(Item::Trait(self.parse_trait(exported)));
            }
            return Some(self.parse_type_def(exported));
        }
        // name = trait { signatures }
        if self.is(TokenKind::Ident)
            && self.peek_kind(1) == Some(TokenKind::Eq)
            && self.peek_kind(2) == Some(TokenKind::Trait)
        {
            return Some(Item::Trait(self.parse_trait(exported)));
        }
        if self.looks_like_refined_type() {
            return Some(self.parse_refined_type(exported));
        }
        // name = { ... }  → struct or sum
        if self.is(TokenKind::Ident)
            && self.peek_kind(1) == Some(TokenKind::Eq)
            && self.peek_kind(2) == Some(TokenKind::LBrace)
        {
            if self.looks_like_map_binding() {
                return Some(Item::Binding(self.parse_binding(exported, false)));
            }
            return Some(self.parse_type_def(exported));
        }
        // +Name: Widget, Other = { … }  — traits declared on the type
        if self.looks_like_conforming_type() {
            return Some(self.parse_type_def(exported));
        }
        if self.looks_like_binding() {
            return Some(Item::Binding(self.parse_binding(exported, false)));
        }
        self.error_here("expected declaration");
        None
    }

    /// How many tokens `[T, U: Ord]` has from `at` on; 0 if something else stands there.
    fn type_params_len(&self, at: usize) -> usize {
        if self.peek_kind(at) != Some(TokenKind::LBracket) {
            return 0;
        }
        let mut end = at + 1;
        let mut bound = false;
        loop {
            match self.peek_kind(end) {
                Some(
                    kind @ (TokenKind::Ident
                    | TokenKind::Comma
                    | TokenKind::Colon
                    | TokenKind::Plus),
                ) => {
                    bound |= kind == TokenKind::Colon;
                    end += 1
                }
                // `T: Into[[str]]`
                Some(TokenKind::LBracket) if bound => {
                    match self.type_list_from(self.pos + end, 0) {
                        Some(after) => end = after - self.pos,
                        None => return 0,
                    }
                }
                Some(TokenKind::RBracket) if end > at + 1 => return end + 1 - at,
                _ => return 0,
            }
        }
    }

    /// `Name[T, U: Ord]` in front of `=` or `:`: how many tokens it has.
    fn after_type_params(&self) -> Option<usize> {
        if !self.is(TokenKind::Ident) || self.peek_kind(1) != Some(TokenKind::LBracket) {
            return None;
        }
        let after = 1 + self.type_params_len(1);
        let header = matches!(
            self.peek_kind(after),
            Some(TokenKind::Eq | TokenKind::Colon)
        );
        (after > 1 && header).then_some(after)
    }

    /// `Ord + Into[str]`
    fn parse_bounds(&mut self) -> (Vec<SymId>, Vec<TraitArgs>) {
        let (mut bounds, mut args) = (Vec::new(), Vec::new());
        loop {
            let start = self.current().span;
            bounds.push(self.expect_ident());
            let given = self.parse_type_args();
            if !given.is_empty() {
                args.push(TraitArgs {
                    at: bounds.len() - 1,
                    args: given,
                    span: start.merge(self.previous_span()),
                });
            }
            if self.at_line_start() || !self.eat(TokenKind::Plus) {
                return (bounds, args);
            }
        }
    }

    /// `[T, U: Ord + Display]` after the name of a type or trait.
    fn parse_type_params(&mut self) -> Vec<TypeParam> {
        let mut params: Vec<TypeParam> = Vec::new();
        if !self.eat(TokenKind::LBracket) {
            return params;
        }
        while !self.is(TokenKind::RBracket) && !self.is(TokenKind::Eof) {
            let start = self.current().span;
            let name = self.expect_ident();
            if params.iter().any(|p| p.name == name) {
                self.error_here("two type parameters have the same name");
            }
            let (bounds, args) = match self.eat(TokenKind::Colon) {
                true => self.parse_bounds(),
                false => Default::default(),
            };
            params.push(TypeParam {
                name,
                bounds,
                args,
                span: start.merge(self.previous_span()),
            });
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RBracket);
        params
    }

    /// `ports = {http: 80}` is a value, `Port = {number: i64}` a type. What follows the first
    /// key tells; where both read the same (`{a: b}`, `{a, b}`, `{}`), the name does: types are
    /// written `LikeThis`.
    fn looks_like_map_binding(&self) -> bool {
        let text = |at: usize| match self.tokens.get(self.pos + at) {
            Some(token) if token.kind == TokenKind::Ident => {
                token.sym.map_or("", |sym| self.interner.resolve(sym))
            }
            _ => "",
        };
        let is_type_name =
            |name: &str| name.starts_with(char::is_uppercase) && name.contains(char::is_lowercase);
        let value_name = text(0).len() > 1 && !is_type_name(text(0));
        let (first, second) = (self.peek_kind(3), self.peek_kind(4));
        match (first, second) {
            (Some(TokenKind::String | TokenKind::LBracket), _) => true,
            (Some(TokenKind::RBrace), _) => value_name,
            (Some(TokenKind::Ident), Some(TokenKind::Comma | TokenKind::RBrace)) => value_name,
            (Some(first), Some(TokenKind::Colon)) if Self::is_binding_name_kind(first) => {
                match self.peek_kind(5) {
                    // In `LIMITS = {xs: [MAX]}`, both names are written like constants.
                    Some(TokenKind::LBracket | TokenKind::LBrace)
                        if self.reads_as_bracketed_type(5) =>
                    {
                        let end = self.type_end(self.pos + 5, 0).unwrap_or(self.pos);
                        let constant = |name: &str| {
                            name.len() > 1 && !is_type_name(name) && !is_builtin_type(name)
                        };
                        value_name && self.type_names(self.pos + 5, end).any(constant)
                    }
                    Some(TokenKind::Ident) => {
                        let value = text(5);
                        let after = self.peek_kind(6);
                        let applied = matches!(after, Some(TokenKind::LParen | TokenKind::LBrace));
                        // `http.Request`
                        let path = after == Some(TokenKind::Dot) && is_type_name(text(7));
                        // `Kind.When` is a case of a sum.
                        let case = after == Some(TokenKind::Dot) && is_type_name(value);
                        let ty = !case && (is_type_name(value) || path || is_builtin_type(value));
                        value_name && (applied || !ty)
                    }
                    Some(
                        TokenKind::Int
                        | TokenKind::Float
                        | TokenKind::String
                        | TokenKind::True
                        | TokenKind::False
                        | TokenKind::None
                        | TokenKind::LBrace
                        | TokenKind::LBracket
                        | TokenKind::LParen
                        | TokenKind::Pipe
                        | TokenKind::PipePipe
                        | TokenKind::Minus
                        | TokenKind::Dot,
                    ) => true,
                    _ => false,
                }
            }
            _ => false,
        }
    }

    fn is_function_header(&self) -> bool {
        // name( or + already consumed: name(
        if !self.is(TokenKind::Ident) {
            return false;
        }
        self.peek_kind(1 + self.type_params_len(1)) == Some(TokenKind::LParen)
    }

    fn looks_like_binding(&self) -> bool {
        // Soft keywords (`scope`, `after`, `type`, …) may be binding names when
        // followed by `=` / `:`; statement forms keep priority when more specific
        // (e.g. `scope {` via the Scope arm).
        if !Self::is_binding_name_kind(self.current().kind) {
            return false;
        }
        matches!(self.peek_kind(1), Some(TokenKind::Eq | TokenKind::Colon))
    }

    fn is_binding_name_kind(kind: TokenKind) -> bool {
        Self::is_name_token_kind(kind)
            && !matches!(kind, TokenKind::True | TokenKind::False | TokenKind::None)
    }

    /// Soft keywords usable as *expression* identifiers.
    /// Keep this narrow: control-flow keywords (`if`/`for`/`return`/…) have dedicated
    /// primary arms later in `parse_prefix` and must not be stolen here.
    fn is_expr_ident_kind(kind: TokenKind) -> bool {
        matches!(
            kind,
            TokenKind::Ident
                | TokenKind::State
                | TokenKind::Test
                | TokenKind::Err
                | TokenKind::Use
                | TokenKind::After
                | TokenKind::Type
                | TokenKind::Code
                | TokenKind::Trait
                | TokenKind::Scope
                | TokenKind::Parallel // `chan`/`shared` keep dedicated primary arms (see below).
        )
    }

    fn parse_use(&mut self, exported: bool) -> UseItem {
        let start = self.advance().span;
        let mut path = Vec::new();
        path.push(self.expect_ident());
        while self.eat(TokenKind::Dot) {
            // `use auth.{a, b}` — selectors, not another path segment
            if self.is(TokenKind::LBrace) {
                break;
            }
            path.push(self.expect_ident());
        }
        let mut renames = Vec::new();
        let mut macros = Vec::new();
        let selectors = if self.eat(TokenKind::LBrace) {
            let mut sels = Vec::new();
            while !self.is(TokenKind::RBrace) && !self.is(TokenKind::Eof) {
                let hash = self.eat(TokenKind::Hash);
                let name = self.expect_ident();
                sels.push(name);
                if hash {
                    macros.push(name);
                } else if self.at_contextual(ContextualKeyword::As) {
                    self.advance();
                    renames.push((name, self.expect_ident()));
                }
                if !self.eat(TokenKind::Comma) {
                    break;
                }
            }
            self.expect(TokenKind::RBrace);
            Some(sels)
        } else {
            None
        };
        let alias = if self.at_contextual(ContextualKeyword::As) {
            self.advance();
            Some(self.expect_ident())
        } else {
            None
        };
        UseItem {
            exported,
            path,
            alias,
            selectors,
            macros,
            files: Vec::new(),
            renames,
            bindings: Vec::new(),
            span: start.merge(self.previous_span()),
            docs: self.blank_doc(),
        }
    }

    fn parse_test(&mut self) -> TestBlock {
        let start = self.advance().span; // test
        let name = self.expect_string_sym();
        let name = self.literal_value(name);
        let mut params = Vec::new();
        if self.eat(TokenKind::LParen) {
            while !matches!(self.current().kind, TokenKind::RParen | TokenKind::Eof) {
                params.push(self.parse_test_param());
                if !self.eat(TokenKind::Comma) {
                    break;
                }
            }
            self.expect(TokenKind::RParen);
        }
        let mut body = self.parse_block();
        let cases = params.len();
        body.stmts.splice(0..0, params);
        TestBlock {
            name,
            cases,
            body,
            span: start.merge(self.previous_span()),
            docs: self.blank_doc(),
        }
    }

    /// `xs: [i64]` of a test: a variable that gets its values later.
    fn parse_test_param(&mut self) -> Stmt {
        let start = self.current().span;
        let name = self.expect_ident();
        self.expect(TokenKind::Colon);
        let ty = self.parse_type_expr();
        let span = start.merge(self.previous_span());
        Stmt::Binding(Binding {
            exported: false,
            mutable: false,
            comptime: false,
            name,
            ty: Some(ty),
            value: Expr::None(span),
            span,
            attrs: Vec::new(),
            docs: self.blank_doc(),
        })
    }

    fn parse_state(&mut self) -> StateDef {
        let start = self.advance().span; // state
        let name = self.expect_ident();
        let ty = self.eat(TokenKind::Colon).then(|| self.parse_type_expr());
        self.expect(TokenKind::Eq);
        let value = self.parse_expr(0);
        StateDef {
            name,
            ty,
            value,
            span: start.merge(self.previous_span()),
            docs: self.blank_doc(),
        }
    }

    fn parse_trait(&mut self, exported: bool) -> TraitDef {
        let start = self.current().span;
        let name = self.expect_ident();
        let generics = self.parse_type_params();
        self.expect(TokenKind::Eq);
        self.expect(TokenKind::Trait);
        self.expect(TokenKind::LBrace);
        let mut methods = Vec::new();
        let mut members = Vec::new();
        let mut docs = self.blank_doc();
        while !self.is(TokenKind::RBrace) && !self.is(TokenKind::Eof) {
            let pre = self.take_preamble();
            docs = self.join_doc(docs, &pre.inner_lines);
            if self.is(TokenKind::RBrace) || self.is(TokenKind::Eof) {
                break;
            }
            if self.at_member(true) {
                self.attrs_on(pre.attrs, Place::Other);
                members.push(self.parse_member(true, pre.outer));
                self.eat(TokenKind::Comma);
                continue;
            }
            let mut method = self.parse_trait_method(name);
            let place = match method.body {
                Some(_) => Place::Method,
                None => Place::Other,
            };
            method.attrs = self.attrs_on(pre.attrs, place);
            method.docs = pre.outer;
            methods.push(method);
            self.eat(TokenKind::Comma);
        }
        self.expect(TokenKind::RBrace);
        TraitDef {
            exported,
            name,
            generics,
            methods,
            members,
            settled: 0,
            span: start.merge(self.previous_span()),
            docs,
        }
    }

    /// Does `Item: type` or `LIMIT = 10` stand here? In a trait, `LIMIT: i64` is one too.
    fn at_member(&self, in_trait: bool) -> bool {
        let sign = matches!(self.peek_kind(0), Some(TokenKind::Plus | TokenKind::Minus));
        self.is_member_at(sign as usize, in_trait)
    }

    fn is_member_at(&self, at: usize, in_trait: bool) -> bool {
        let named = matches!(self.peek_kind(at), Some(kind) if Self::is_name_token_kind(kind));
        named
            && match self.peek_kind(at + 1) {
                Some(TokenKind::Eq) => true,
                Some(TokenKind::Colon) => {
                    in_trait || self.peek_kind(at + 2) == Some(TokenKind::Type)
                }
                _ => false,
            }
    }

    fn at_line_start(&self) -> bool {
        self.line_starts.get(self.pos).copied().unwrap_or(false)
    }

    fn parse_member(&mut self, in_trait: bool, docs: SymId) -> Member {
        let start = self.current().span;
        if !self.eat(TokenKind::Plus) && self.is(TokenKind::Minus) {
            self.error_here("types and constants of a type are visible wherever the type is");
            self.advance();
        }
        let name = self.expect_ident();
        let typed = self.eat(TokenKind::Colon);
        let kind = if typed && self.eat(TokenKind::Type) {
            // On the next line, `+` stands before a public member.
            let (bounds, args) = match !self.at_line_start() && self.eat(TokenKind::Plus) {
                true => self.parse_bounds(),
                false => Default::default(),
            };
            let value = self.eat(TokenKind::Eq).then(|| self.parse_type_expr());
            if !in_trait && value.is_none() {
                self.error_here("say which type it is: `Name: type = i64`");
            }
            MemberKind::Type {
                bounds,
                args,
                value,
            }
        } else {
            let ty = typed.then(|| self.parse_type_expr());
            let value = self.eat(TokenKind::Eq).then(|| self.parse_expr(0));
            if in_trait && ty.is_none() {
                self.error_here("a trait says the type of a constant: `NAME: i64 = 10`");
            }
            MemberKind::Const { ty, value }
        };
        Member {
            name,
            inside: name,
            kind,
            span: start.merge(self.previous_span()),
            docs,
        }
    }

    /// The token after the member that starts `at` tokens from here.
    fn member_end(&self, at: usize) -> usize {
        let mut depth = 0usize;
        let mut end = at + 1;
        loop {
            match self.peek_kind(end) {
                None | Some(TokenKind::Eof) => return end,
                Some(TokenKind::Comma) if depth == 0 => return end + 1,
                Some(TokenKind::RBrace) if depth == 0 => return end,
                Some(_) if depth == 0 && self.line_starts.get(self.pos + end) == Some(&true) => {
                    return end;
                }
                Some(TokenKind::LBrace | TokenKind::LParen | TokenKind::LBracket) => depth += 1,
                Some(TokenKind::RBrace | TokenKind::RParen | TokenKind::RBracket) => {
                    depth = depth.saturating_sub(1);
                }
                _ => {}
            }
            end += 1;
        }
    }

    /// `+paint(self, x: i64) : str`, with a body for the types that have none of their own.
    fn parse_trait_method(&mut self, owner: SymId) -> TraitMethod {
        let start = self.current().span;
        let private = !self.eat(TokenKind::Plus) && self.eat(TokenKind::Minus);
        let name = self.expect_method_name();
        self.expect(TokenKind::LParen);
        let mut params = Vec::new();
        while !self.is(TokenKind::RParen) && !self.is(TokenKind::Eof) {
            params.push(self.parse_param(Some(owner)));
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RParen);
        let ret = if self.eat(TokenKind::Colon) {
            Some(self.parse_type_expr())
        } else {
            None
        };
        let body = if self.eat(TokenKind::FatArrow) {
            Some(FnBody::Expr(self.parse_expr(0)))
        } else if self.is(TokenKind::LBrace) {
            Some(FnBody::Block(self.parse_block()))
        } else if self.is(TokenKind::Eq) {
            self.error_here("the body of a method follows `=>` or stands in `{ … }`");
            self.advance();
            Some(FnBody::Expr(self.parse_expr(0)))
        } else {
            None
        };
        TraitMethod {
            private,
            name,
            params,
            ret,
            body,
            attrs: Vec::new(),
            span: start.merge(self.previous_span()),
            docs: self.blank_doc(),
        }
    }

    fn expect_method_name(&mut self) -> SymId {
        if Self::is_name_token_kind(self.current().kind) {
            return self.expect_ident();
        }
        let tok = self.advance();
        let text = self.source_span(tok.span);
        if text.is_empty() {
            self.interner.intern("_")
        } else {
            self.interner.intern(&text)
        }
    }

    fn source_span(&self, span: Span) -> String {
        self.span_text(span).unwrap_or("").to_string()
    }

    /// `+Name: Widget, Other = {` — a type body, not `name: Type = { key: "value" }`.
    fn looks_like_conforming_type(&self) -> bool {
        self.looks_like_conforming_type_at(0)
    }

    fn looks_like_conforming_type_at(&self, name_at: usize) -> bool {
        if !matches!(
            self.peek_kind(name_at),
            Some(k) if Self::is_binding_name_kind(k)
        ) {
            return false;
        }
        if self.peek_kind(name_at + 1) != Some(TokenKind::Colon) {
            return false;
        }
        let mut i = name_at + 2;
        loop {
            if self.peek_kind(i) != Some(TokenKind::Ident) {
                return false;
            }
            i += 1;
            if self.peek_kind(i) == Some(TokenKind::LBracket) {
                let Some(end) = self.type_list_end(self.pos + i) else {
                    return false;
                };
                i = end - self.pos;
            }
            if self.peek_kind(i) != Some(TokenKind::Comma) {
                break;
            }
            i += 1;
        }
        if self.peek_kind(i) != Some(TokenKind::Eq) {
            return false;
        }
        i += 1;
        if self.is_extend_at(i) {
            return true;
        }
        if self.peek_kind(i) != Some(TokenKind::LBrace) {
            return false;
        }
        self.tokens_look_like_type_body(i + 1)
    }

    /// `extend {`
    fn is_extend_at(&self, at: usize) -> bool {
        let word = self.tokens.get(self.pos + at);
        let word = word
            .filter(|t| t.kind == TokenKind::Ident)
            .and_then(|t| t.sym);
        word.is_some_and(|word| self.interner.resolve(word) == "extend")
            && self.peek_kind(at + 1) == Some(TokenKind::LBrace)
    }

    fn tokens_look_like_type_body(&self, mut i: usize) -> bool {
        while matches!(
            self.peek_kind(i),
            Some(
                TokenKind::DocOuter
                    | TokenKind::DocInner
                    | TokenKind::MetaCommentLine
                    | TokenKind::MetaCommentBlock
            )
        ) {
            i += 1;
        }
        match self.peek_kind(i) {
            Some(TokenKind::RBrace | TokenKind::Plus | TokenKind::Minus) => true,
            Some(TokenKind::Ident) => match self.peek_kind(i + 1) {
                Some(TokenKind::Colon) if self.reads_as_bracketed_type(i + 2) => true,
                Some(TokenKind::Colon) => !matches!(
                    self.peek_kind(i + 2),
                    Some(
                        TokenKind::String
                            | TokenKind::Int
                            | TokenKind::Float
                            | TokenKind::True
                            | TokenKind::False
                            | TokenKind::LBrace
                            | TokenKind::LBracket
                            | TokenKind::Dot
                    )
                ),
                _ => true,
            },
            _ => false,
        }
    }

    /// `Month = i64 where …`, with `where` in the same line.
    fn looks_like_refined_type(&self) -> bool {
        if !self.is(TokenKind::Ident) || self.peek_kind(1) != Some(TokenKind::Eq) {
            return false;
        }
        let Some(at) = self.type_end(self.pos + 2, 0) else {
            return false;
        };
        let word = self.tokens.get(at).filter(|t| t.kind == TokenKind::Ident);
        let word = word.and_then(|t| t.sym);
        word.is_some_and(|word| self.interner.resolve(word) == "where")
            && !self.line_starts.get(at).copied().unwrap_or(false)
    }

    fn parse_refined_type(&mut self, exported: bool) -> Item {
        let start = self.current().span;
        let name = self.expect_ident();
        self.expect(TokenKind::Eq);
        let base = self.parse_type_expr();
        self.advance();
        let from = self.current().span.lo.as_usize();
        let cond = self.parse_expr(0);
        let to = self.previous_span().hi.as_usize();
        let written = self.source.get(from..to).unwrap_or_default();
        let written = written.split_whitespace().collect::<Vec<_>>().join(" ");
        Item::Struct(StructDef {
            exported,
            name,
            generics: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            members: Vec::new(),
            traits: Vec::new(),
            trait_args: Vec::new(),
            refinement: Some(Box::new(Refinement {
                base,
                cond,
                written: self.interner.intern(&written),
            })),
            span: start.merge(self.previous_span()),
            attrs: Vec::new(),
            docs: self.blank_doc(),
        })
    }

    fn parse_type_def(&mut self, exported: bool) -> Item {
        let start = self.current().span;
        let name = self.expect_ident();
        let generics = self.parse_type_params();
        let mut traits = Vec::new();
        let mut trait_args = Vec::new();
        if self.eat(TokenKind::Colon) {
            loop {
                let trait_at = self.current().span;
                let trait_name = self.expect_ident();
                let args = self.parse_type_args();
                if !args.is_empty() || !traits.contains(&trait_name) {
                    if !args.is_empty() {
                        trait_args.push(TraitArgs {
                            at: traits.len(),
                            args,
                            span: trait_at.merge(self.previous_span()),
                        });
                    }
                    traits.push(trait_name);
                }
                if !self.eat(TokenKind::Comma) {
                    break;
                }
            }
        }
        self.expect(TokenKind::Eq);
        let extends = self.is_extend_at(0);
        if extends {
            let wrong = if exported {
                Some("an extension has no `+`: it is there wherever its file is used")
            } else if traits.is_empty() {
                Some("an extension names a trait: `User: Loud = extend { … }`")
            } else {
                None
            };
            if let Some(message) = wrong {
                let head = start.merge(self.current().span);
                self.diagnostics
                    .error(DiagnosticKind::Syntax, head, message);
            }
            self.advance();
        }
        match self.parse_type_body(exported || extends, name, start) {
            Item::Struct(s) => {
                let s = StructDef {
                    exported,
                    generics,
                    traits,
                    trait_args,
                    ..s
                };
                if !extends {
                    return Item::Struct(s);
                }
                if let Some(field) = s.fields.first() {
                    let message = "an extension cannot add a field to a type";
                    self.diagnostics
                        .error(DiagnosticKind::Syntax, field.span, message);
                }
                Item::Extend(s)
            }
            Item::Sum(s) => {
                if extends {
                    let message = "an extension cannot add a case to a type";
                    self.diagnostics
                        .error(DiagnosticKind::Syntax, s.span, message);
                }
                Item::Sum(SumDef {
                    generics,
                    traits,
                    trait_args,
                    ..s
                })
            }
            item => item,
        }
    }

    /// `{ … }` of a type, whose header the caller fills in.
    fn parse_type_body(&mut self, exported: bool, name: SymId, start: Span) -> Item {
        let (generics, traits, trait_args) = (Vec::new(), Vec::new(), Vec::new());
        let mut members = Vec::new();
        self.expect(TokenKind::LBrace);
        // Peek first content to decide struct vs sum
        if self.is_sum_body() {
            let mut variants = Vec::new();
            let mut methods = Vec::new();
            let mut docs = self.blank_doc();
            while !self.is(TokenKind::RBrace) && !self.is(TokenKind::Eof) {
                let pre = self.take_preamble();
                docs = self.join_doc(docs, &pre.inner_lines);
                if self.is(TokenKind::RBrace) || self.is(TokenKind::Eof) {
                    if !self.doc_empty(pre.outer) {
                        self.error_here("documentation comment is not attached to a declaration");
                    }
                    break;
                }
                if self.at_member(false) {
                    self.attrs_on(pre.attrs, Place::Other);
                    members.push(self.parse_member(false, pre.outer));
                } else if self.looks_like_sum_method() {
                    let private = matches!(self.peek_kind(0), Some(TokenKind::Minus));
                    let mut m = self.parse_function_for_type(exported && !private, Some(name));
                    m.private = private;
                    m.docs = pre.outer;
                    let attrs = self.attrs_on(pre.attrs, Place::Method);
                    m.attrs.extend(attrs);
                    methods.push(m);
                } else {
                    self.attrs_on(pre.attrs, Place::Other);
                    let mut variant = self.parse_variant();
                    variant.docs = pre.outer;
                    variants.push(variant);
                }
                self.eat(TokenKind::Comma);
            }
            self.expect(TokenKind::RBrace);
            if variants.is_empty() && !methods.is_empty() {
                // Only methods: a struct without fields.
                return Item::Struct(StructDef {
                    exported,
                    name,
                    generics,
                    fields: Vec::new(),
                    methods,
                    members,
                    traits,
                    trait_args,
                    refinement: None,
                    span: start.merge(self.previous_span()),
                    attrs: Vec::new(),
                    docs,
                });
            }
            Item::Sum(SumDef {
                exported,
                name,
                generics,
                variants,
                traits,
                trait_args,
                methods,
                members,
                span: start.merge(self.previous_span()),
                docs,
            })
        } else {
            let mut fields = Vec::new();
            let mut methods = Vec::new();
            let mut docs = self.blank_doc();
            while !self.is(TokenKind::RBrace) && !self.is(TokenKind::Eof) {
                let pre = self.take_preamble();
                docs = self.join_doc(docs, &pre.inner_lines);
                if self.is(TokenKind::RBrace) || self.is(TokenKind::Eof) {
                    if !self.doc_empty(pre.outer) {
                        self.error_here("documentation comment is not attached to a declaration");
                    }
                    break;
                }
                if self.at_member(false) {
                    self.attrs_on(pre.attrs, Place::Other);
                    members.push(self.parse_member(false, pre.outer));
                } else if self.looks_like_method() {
                    // Member visibility matches fields: public by default on an
                    // exported type; `-name` is file-private; leading `+` is
                    // redundant and ignored (same as `+field`).
                    let private = matches!(self.peek_kind(0), Some(TokenKind::Minus));
                    let mut m = self.parse_function_for_type(exported && !private, Some(name));
                    m.private = private;
                    m.docs = pre.outer;
                    let attrs = self.attrs_on(pre.attrs, Place::Method);
                    m.attrs.extend(attrs);
                    methods.push(m);
                } else {
                    self.attrs_on(pre.attrs, Place::Other);
                    let mut field = self.parse_field_def();
                    field.docs = pre.outer;
                    fields.push(field);
                }
                // Newlines OR commas may separate fields/methods.
                self.eat(TokenKind::Comma);
            }
            self.expect(TokenKind::RBrace);
            Item::Struct(StructDef {
                exported,
                name,
                generics,
                fields,
                methods,
                members,
                traits,
                trait_args,
                refinement: None,
                span: start.merge(self.previous_span()),
                attrs: Vec::new(),
                docs,
            })
        }
    }

    /// Method: `name(` / `+name(` / `-name(` — not `name: Type`.
    /// Soft keywords (`after`, `use`, `get`, `post`, …) count as method names.
    fn looks_like_method(&self) -> bool {
        let mut i = 0;
        if matches!(self.peek_kind(0), Some(TokenKind::Plus | TokenKind::Minus)) {
            i = 1;
        }
        let name_ok = matches!(self.peek_kind(i), Some(k) if Self::is_name_token_kind(k));
        if !name_ok {
            return false;
        }
        let after = i + 1 + self.type_params_len(i + 1);
        matches!(self.peek_kind(after), Some(TokenKind::LParen))
    }

    /// Sum-body method vs payload variant: both are `Name(…)`, but methods continue
    /// with `: Ret`, `{ body }`, or `= expr` after the parameter list (or use `@self`).
    fn looks_like_sum_method(&self) -> bool {
        if !self.looks_like_method() {
            return false;
        }
        let mut i = 0;
        if matches!(self.peek_kind(0), Some(TokenKind::Plus | TokenKind::Minus)) {
            i = 1;
        }
        i += 1; // name
        i += self.type_params_len(i);
        if self.peek_kind(i) != Some(TokenKind::LParen) {
            return false;
        }
        let mut depth = 0i32;
        loop {
            match self.peek_kind(i) {
                Some(TokenKind::LParen) => depth += 1,
                Some(TokenKind::At) if depth == 1 => return true, // `@self`
                Some(TokenKind::RParen) => {
                    depth -= 1;
                    if depth == 0 {
                        i += 1;
                        break;
                    }
                }
                Some(TokenKind::Eof) | None => return false,
                _ => {}
            }
            i += 1;
            if i > 512 {
                return false;
            }
        }
        matches!(
            self.peek_kind(i),
            Some(TokenKind::Colon | TokenKind::LBrace | TokenKind::Eq | TokenKind::FatArrow)
        )
    }

    /// Keywords usable as identifiers in name positions (methods, fields, `.member`).
    /// Statement forms (`use path`, `after …`, `get "…"`) still win in item/stmt parsers.
    fn is_name_token_kind(kind: TokenKind) -> bool {
        matches!(
            kind,
            TokenKind::Ident
                | TokenKind::State
                | TokenKind::Test
                | TokenKind::Err
                | TokenKind::Use
                | TokenKind::Ensure
                | TokenKind::When
                | TokenKind::Select
                | TokenKind::Each
                | TokenKind::For
                | TokenKind::Par
                | TokenKind::While
                | TokenKind::Loop
                | TokenKind::Break
                | TokenKind::Continue
                | TokenKind::Spawn
                | TokenKind::Scope
                | TokenKind::Await
                | TokenKind::Return
                | TokenKind::Fail
                | TokenKind::Panic
                | TokenKind::Or
                | TokenKind::In
                | TokenKind::Else
                | TokenKind::If
                | TokenKind::Embed
                | TokenKind::After
                | TokenKind::Type
                | TokenKind::Code
                | TokenKind::Trait
                | TokenKind::Parallel
                | TokenKind::Chan
                | TokenKind::Shared
                | TokenKind::None
                | TokenKind::True
                | TokenKind::False
        )
    }

    fn soft_ident_text(kind: TokenKind) -> Option<&'static str> {
        Some(match kind {
            TokenKind::Use => "use",
            TokenKind::State => "state",
            TokenKind::Test => "test",
            TokenKind::Err => "err",
            TokenKind::Ensure => "ensure",
            TokenKind::When => "when",
            TokenKind::Select => "select",
            TokenKind::Each => "each",
            TokenKind::For => "for",
            TokenKind::Par => "par",
            TokenKind::While => "while",
            TokenKind::Loop => "loop",
            TokenKind::Break => "break",
            TokenKind::Continue => "continue",
            TokenKind::Spawn => "spawn",
            TokenKind::Scope => "scope",
            TokenKind::Await => "await",
            TokenKind::Return => "return",
            TokenKind::Fail => "fail",
            TokenKind::Panic => "panic",
            TokenKind::Or => "or",
            TokenKind::In => "in",
            TokenKind::Else => "else",
            TokenKind::If => "if",
            TokenKind::Embed => "embed",
            TokenKind::After => "after",
            TokenKind::Type => "type",
            TokenKind::Code => "Code",
            TokenKind::Trait => "trait",
            TokenKind::Parallel => "parallel",
            TokenKind::Chan => "chan",
            TokenKind::Shared => "shared",
            TokenKind::None => "none",
            TokenKind::True => "true",
            TokenKind::False => "false",
            _ => return None,
        })
    }

    fn is_sum_body(&self) -> bool {
        // Sum variants: Ident or Ident( without `: type`.
        // Leading doc comments are not part of the decision, and neither are types and constants
        // of the type.
        let (mut i, mut kind) = self.sig_at(0);
        while self.is_member_at(i, false) {
            (i, kind) = self.sig_at(self.member_end(i));
        }
        if !matches!(
            kind,
            Some(TokenKind::Ident | TokenKind::Code | TokenKind::Plus | TokenKind::Minus)
        ) {
            return false;
        }
        if matches!(kind, Some(TokenKind::Plus | TokenKind::Minus)) {
            i += 1;
        }
        if !matches!(self.peek_kind(i), Some(TokenKind::Ident | TokenKind::Code)) {
            return false;
        }
        match self.peek_kind(i + 1) {
            Some(TokenKind::Colon) => false, // field
            Some(TokenKind::LParen) => true, // variant with payload
            Some(TokenKind::RBrace) | None => true,
            Some(TokenKind::Ident) | Some(TokenKind::Minus) | Some(TokenKind::Plus) => {
                // Next line-ish: if next token after ident is Ident starting new field with colon
                // Heuristic: bare Ident followed by another Ident → could be unit variants
                true
            }
            _ => true,
        }
    }

    fn parse_variant(&mut self) -> VariantDef {
        let start = self.current().span;
        let name = self.expect_ident();
        let mut fields = Vec::new();
        if self.eat(TokenKind::LParen) {
            while !self.is(TokenKind::RParen) && !self.is(TokenKind::Eof) {
                let fname = self.expect_ident();
                self.expect(TokenKind::Colon);
                let ty = self.parse_type_expr();
                fields.push((fname, ty));
                self.eat(TokenKind::Comma);
            }
            self.expect(TokenKind::RParen);
        }
        VariantDef {
            name,
            fields,
            span: start.merge(self.previous_span()),
            docs: self.blank_doc(),
        }
    }

    fn parse_field_def(&mut self) -> FieldDef {
        let start = self.current().span;
        let private = self.eat(TokenKind::Minus);
        let _ = self.eat(TokenKind::Plus); // ignore redundant +
        let name = self.expect_ident();
        self.expect(TokenKind::Colon);
        let ty = self.parse_type_expr();
        let default = if self.eat(TokenKind::Eq) {
            Some(self.parse_expr(0))
        } else {
            None
        };
        FieldDef {
            private,
            name,
            ty,
            default,
            span: start.merge(self.previous_span()),
            docs: self.blank_doc(),
        }
    }

    fn parse_function(&mut self, exported: bool) -> Function {
        self.parse_function_for_type(exported, None)
    }

    fn parse_function_for_type(&mut self, exported: bool, owner: Option<SymId>) -> Function {
        let start = self.current().span;
        let _ = self.eat(TokenKind::Plus);
        let _ = self.eat(TokenKind::Minus);
        let name = self.expect_ident();
        let generics = self.parse_type_params();
        self.expect(TokenKind::LParen);
        let mut params = Vec::new();
        while !self.is(TokenKind::RParen) && !self.is(TokenKind::Eof) {
            params.push(self.parse_param(owner));
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RParen);
        let ret = if self.eat(TokenKind::Colon) {
            Some(self.parse_type_expr())
        } else {
            None
        };
        // Expression bodies use `=>` only (`=` is for bindings / defaults).
        // Auto-inline is a later leaf/`#inline`/host heuristic — not every `=>`.
        let body = if self.eat(TokenKind::FatArrow) {
            FnBody::Expr(self.parse_expr(0))
        } else if self.is(TokenKind::Eq) {
            self.error_here(
                "expression function bodies use `=>`, not `=`; write `f(...) => expr` or `f(...) { … }`",
            );
            self.advance();
            FnBody::Expr(self.parse_expr(0))
        } else {
            FnBody::Block(self.parse_block())
        };
        Function {
            exported,
            private: false,
            name,
            owner,
            generics,
            params,
            ret,
            body,
            span: start.merge(self.previous_span()),
            attrs: Vec::new(),
            docs: self.blank_doc(),
        }
    }

    /// `|x: i64| => x * 2` / `|@acc, x| { … }` / `|| => 0`
    fn parse_lambda(&mut self) -> Expr {
        let start = self.current().span;
        let mut params = Vec::new();
        // `|| { … }` takes nothing, like `| | { … }`.
        if !self.eat(TokenKind::PipePipe) {
            self.expect(TokenKind::Pipe);
            if !self.is(TokenKind::Pipe) {
                loop {
                    params.push(self.parse_param(None));
                    if !self.eat(TokenKind::Comma) {
                        break;
                    }
                }
            }
            self.expect(TokenKind::Pipe);
        }
        let ret = if self.eat(TokenKind::Colon) {
            Some(self.parse_type_expr())
        } else {
            None
        };
        let body = if self.eat(TokenKind::FatArrow) {
            FnBody::Expr(self.parse_expr(0))
        } else if self.is(TokenKind::Eq) {
            self.error_here("lambda bodies use `=>` or `{ … }`, not `=`");
            self.advance();
            FnBody::Expr(self.parse_expr(0))
        } else {
            FnBody::Block(self.parse_block())
        };
        Expr::Lambda {
            params,
            ret,
            body: Box::new(body),
            captures: Vec::new(),
            span: start.merge(self.previous_span()),
        }
    }

    fn parse_param(&mut self, owner: Option<SymId>) -> Param {
        let start = self.current().span;
        let comptime = self.eat(TokenKind::Hash);
        let mutable = self.eat(TokenKind::At);
        let name = self.expect_ident();
        // `self` / `@self` inside a type method — type inferred as the owner.
        if let Some(owner) = owner
            && self.is_contextual(name, ContextualKeyword::SelfValue)
            && !self.is(TokenKind::Colon)
        {
            let ty = TypeExpr::Named(owner, start);
            return Param {
                mutable,
                comptime,
                name,
                ty,
                span: start.merge(self.previous_span()),
            };
        }
        // Untyped params default to `_` (inferred / monomorphized).
        let ty = if self.eat(TokenKind::Colon) {
            self.parse_type_expr()
        } else {
            TypeExpr::Named(self.interner.intern("_"), self.previous_span())
        };
        Param {
            mutable,
            comptime,
            name,
            ty,
            span: start.merge(self.previous_span()),
        }
    }

    fn parse_binding(&mut self, exported: bool, mutable: bool) -> Binding {
        let start = self.current().span;
        let name = self.expect_ident();
        let ty = if self.eat(TokenKind::Colon) {
            Some(self.parse_type_expr())
        } else {
            None
        };
        self.expect(TokenKind::Eq);
        let value = self.parse_expr(0);
        Binding {
            exported,
            mutable,
            comptime: false,
            name,
            ty,
            value,
            span: start.merge(self.previous_span()),
            attrs: Vec::new(),
            docs: self.blank_doc(),
        }
    }

    fn parse_type_expr(&mut self) -> TypeExpr {
        let start = self.current().span;
        if self.is(TokenKind::Type) {
            let t = self.advance();
            return TypeExpr::Type(t.span);
        }
        if self.is(TokenKind::Code) {
            self.advance();
            self.expect(TokenKind::LBracket);
            let inner = self.parse_type_expr();
            self.expect(TokenKind::RBracket);
            return TypeExpr::Code(Box::new(inner), start.merge(self.previous_span()));
        }
        if self.is(TokenKind::Chan) {
            self.advance();
            self.expect(TokenKind::LBracket);
            let inner = self.parse_type_expr();
            self.expect(TokenKind::RBracket);
            let ty = TypeExpr::Chan(Box::new(inner), start.merge(self.previous_span()));
            return self.parse_type_suffix(start, ty);
        }
        if self.eat(TokenKind::LBracket) {
            let item = self.nested(Self::parse_type_expr);
            self.expect(TokenKind::RBracket);
            let ty = TypeExpr::List(Box::new(item), start.merge(self.previous_span()));
            return self.parse_type_suffix(start, ty);
        }
        if self.eat(TokenKind::LBrace) {
            let key = self.nested(Self::parse_type_expr);
            self.expect(TokenKind::Colon);
            let value = self.nested(Self::parse_type_expr);
            self.expect(TokenKind::RBrace);
            let span = start.merge(self.previous_span());
            let ty = TypeExpr::Map(Box::new(key), Box::new(value), span);
            return self.parse_type_suffix(start, ty);
        }
        if !self.is(TokenKind::Ident) {
            self.error_here("expected type");
            return TypeExpr::Named(self.interner.intern("_"), start);
        }
        let mut path = vec![self.expect_ident()];
        while self.eat(TokenKind::Dot) {
            path.push(self.expect_ident());
        }
        // `Name[Arg, …]` — type application, resolved by name after parsing
        // (the builtin `Fn[Params…, Ret]` is one such constructor).
        if path.len() <= 2 && self.eat(TokenKind::LBracket) {
            let mut args = Vec::new();
            if !self.is(TokenKind::RBracket) {
                loop {
                    args.push(self.parse_type_expr());
                    if !self.eat(TokenKind::Comma) {
                        break;
                    }
                }
            }
            self.expect(TokenKind::RBracket);
            let name = path.pop().expect("one name was read");
            let ty = TypeExpr::Apply {
                module: path.pop(),
                name,
                args,
                span: start.merge(self.previous_span()),
            };
            let ty = self.parse_type_members(start, ty);
            return self.parse_type_suffix(start, ty);
        }
        let ty = if path.len() == 1 {
            TypeExpr::Named(path[0], start.merge(self.previous_span()))
        } else {
            TypeExpr::Path(path, start.merge(self.previous_span()))
        };
        self.parse_type_suffix(start, ty)
    }

    /// The `.Item` of `Stack[i64].Item`.
    fn parse_type_members(&mut self, start: Span, mut ty: TypeExpr) -> TypeExpr {
        while self.is(TokenKind::Dot)
            && !self.at_line_start()
            && self.peek_kind(1) == Some(TokenKind::Ident)
        {
            self.advance();
            let name = self.expect_ident();
            ty = TypeExpr::Member(Box::new(ty), name, start.merge(self.previous_span()));
        }
        ty
    }

    /// `[i64, str]` after the name of a generic type.
    fn parse_type_args(&mut self) -> Vec<TypeExpr> {
        let mut args = Vec::new();
        if !self.eat(TokenKind::LBracket) {
            return args;
        }
        while !self.is(TokenKind::RBracket) && !self.is(TokenKind::Eof) {
            args.push(self.nested(Self::parse_type_expr));
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RBracket);
        args
    }

    /// Where the type that begins at `at` ends, if one does.
    fn type_end(&self, mut at: usize, depth: u32) -> Option<usize> {
        if depth > 64 {
            return None;
        }
        let kind = |at: usize| self.tokens.get(at).map(|t| t.kind);
        match kind(at)? {
            TokenKind::LBracket => {
                at = self.type_end(at + 1, depth + 1)?;
                (kind(at) == Some(TokenKind::RBracket)).then_some(())?;
                at += 1;
            }
            TokenKind::LBrace => {
                at = self.type_end(at + 1, depth + 1)?;
                (kind(at) == Some(TokenKind::Colon)).then_some(())?;
                at = self.type_end(at + 1, depth + 1)?;
                (kind(at) == Some(TokenKind::RBrace)).then_some(())?;
                at += 1;
            }
            TokenKind::Ident | TokenKind::Chan => {
                at += 1;
                while kind(at) == Some(TokenKind::Dot) && kind(at + 1) == Some(TokenKind::Ident) {
                    at += 2;
                }
                if kind(at) == Some(TokenKind::LBracket) {
                    at = self.type_list_from(at, depth + 1)?;
                    while kind(at) == Some(TokenKind::Dot) && kind(at + 1) == Some(TokenKind::Ident)
                    {
                        at += 2;
                    }
                }
            }
            _ => return None,
        }
        while matches!(kind(at), Some(TokenKind::Question | TokenKind::Bang)) {
            at += 1;
        }
        Some(at)
    }

    /// Where `[T, U]`, which begins at `at`, ends, if there are only types in it.
    fn type_list_end(&self, at: usize) -> Option<usize> {
        self.type_list_from(at, 0)
    }

    fn type_list_from(&self, mut at: usize, depth: u32) -> Option<usize> {
        loop {
            at = self.type_end(at + 1, depth)?;
            match self.tokens.get(at)?.kind {
                TokenKind::Comma => {}
                TokenKind::RBracket => return Some(at + 1),
                _ => return None,
            }
        }
    }

    /// `Stack[i64].`, `Stack[i64] {`: does a type with arguments begin here? An element of a
    /// constant looks the same (`Rates[i].low`), and is told apart when names are resolved.
    fn names_applied_type(&self, name: SymId) -> bool {
        if !self.is(TokenKind::LBracket) || self.starts_line() {
            return false;
        }
        let is_type = self.interner.resolve(name).starts_with(char::is_uppercase);
        self.type_list_end(self.pos).is_some_and(|end| {
            match self.tokens.get(end).map(|t| t.kind) {
                // `wrap[i64](x)`; `steps[i](x)` calls an element of a list.
                Some(TokenKind::LParen) => {
                    !self.line_starts.get(end).copied().unwrap_or(false)
                        && self.names_types_only(self.pos + 1, end - 1)
                }
                _ if !is_type => false,
                Some(TokenKind::Dot) => true,
                // `json_decode(Pair[i64, str], text)`. One plain name may be an index as well.
                Some(TokenKind::Comma | TokenKind::RParen) => {
                    use TokenKind::{Bang, Comma, LBrace, Question};
                    let inside = self.pos + 1..end - 1;
                    let only_a_type =
                        |t: &Token| matches!(t.kind, Comma | Question | Bang | LBrace);
                    self.tokens[inside.clone()].iter().any(only_a_type)
                        && self.names_types_only(inside.start, inside.end)
                }
                Some(TokenKind::LBrace) => {
                    let brace = end - self.pos;
                    // `if S[i64]{value: 3}.ok() {`. After `if On[Fast] {` begins the body.
                    let fits_a_head = || {
                        self.names_types_only(self.pos + 1, end - 1)
                            && self.peek_kind(brace + 2) == Some(TokenKind::Colon)
                            && !self.at_typed_binding(brace + 1)
                    };
                    !self.line_starts.get(end).copied().unwrap_or(false)
                        && self.opens_fields(brace)
                        && (!self.in_block_head || fits_a_head())
                }
                _ => false,
            }
        })
    }

    /// Is there a list of fields in the braces at `at`?
    fn opens_fields(&self, at: usize) -> bool {
        self.peek_kind(at + 1) == Some(TokenKind::RBrace)
            || self.at_field_name(at + 1)
                && matches!(
                    self.peek_kind(at + 2),
                    Some(TokenKind::Colon | TokenKind::Comma | TokenKind::RBrace)
                )
    }

    /// Is `[i64]` or `{str: User}` at `at`, a type in brackets? `[x]` and `{a: b}` are values.
    fn reads_as_bracketed_type(&self, at: usize) -> bool {
        let at = self.pos + at;
        let Some(end) = self.type_end(at, 0) else {
            return false;
        };
        end > at + 1 && self.names_types_only(at, end)
    }

    /// Is every name in these tokens written like the name of a type?
    fn names_types_only(&self, at: usize, end: usize) -> bool {
        let is_type = |name: &str| {
            name == "_" || name.starts_with(char::is_uppercase) || is_builtin_type(name)
        };
        self.type_names(at, end).all(is_type)
    }

    /// The names in these tokens, without the module in `other.User`.
    fn type_names(&self, at: usize, end: usize) -> impl Iterator<Item = &str> {
        (at..end).filter_map(|at| {
            let token = &self.tokens[at];
            let is_module = self.tokens.get(at + 1).map(|t| t.kind) == Some(TokenKind::Dot);
            let is_name = token.kind == TokenKind::Ident && !is_module;
            let sym = token.sym.filter(|_| is_name)?;
            Some(self.interner.resolve(sym))
        })
    }

    /// [`Expr::Applied`]: the arguments, then what follows the type's name.
    /// `named` is that name, or `module.Name`.
    fn parse_applied(&mut self, named: Expr) -> Expr {
        let at = named.span();
        let args = self.parse_type_args();
        let expr = if self.is(TokenKind::LBrace) {
            let (module, name) = match named {
                Expr::Field { base, field, .. } => match *base {
                    Expr::Ident(module, _) => (Some(module), Some(field)),
                    _ => (None, Some(field)),
                },
                Expr::Ident(name, _) => (None, Some(name)),
                _ => (None, None),
            };
            Expr::StructLit {
                module,
                name,
                fields: self.parse_brace_fields(),
                span: at.merge(self.previous_span()),
            }
        } else if self.is(TokenKind::LParen) {
            self.finish_call(named)
        } else if matches!(self.current().kind, TokenKind::Comma | TokenKind::RParen) {
            named
        } else {
            self.finish_field_or_method(named)
        };
        Expr::Applied {
            args,
            expr: Box::new(expr),
            span: at.merge(self.previous_span()),
        }
    }

    /// The `?` and `!` after a type.
    fn parse_type_suffix(&mut self, start: Span, mut ty: TypeExpr) -> TypeExpr {
        loop {
            if self.eat(TokenKind::Question) {
                let span = start.merge(self.previous_span());
                ty = TypeExpr::Optional(Box::new(ty), span);
            } else if self.eat(TokenKind::Bang) {
                let span = start.merge(self.previous_span());
                ty = TypeExpr::Error(Box::new(ty), span);
            } else {
                break;
            }
        }
        ty
    }

    fn parse_block(&mut self) -> Block {
        let saved = std::mem::replace(&mut self.in_block_head, false);
        let block = self.nested(Self::parse_block_inner);
        self.in_block_head = saved;
        block
    }

    fn parse_block_inner(&mut self) -> Block {
        let start = self.expect(TokenKind::LBrace).span;
        self.parse_block_rest(start)
    }

    /// The statements of a block and its `}`; `start` is what opened it.
    fn parse_block_rest(&mut self, start: Span) -> Block {
        let mut stmts = Vec::new();
        while !self.is(TokenKind::RBrace) && !self.is(TokenKind::Eof) {
            let pos = self.pos;
            let stmt = self.parse_stmt();
            // `parse_stmt` yields a phantom `none` when it is already at `}`.
            // A written `none` consumes a token and is the block's value.
            if self.pos == pos
                && (self.is(TokenKind::RBrace) || self.is(TokenKind::Eof))
                && matches!(stmt, Stmt::Expr(Expr::None(_)))
            {
                break;
            }
            stmts.push(stmt);
        }
        let end = self.expect(TokenKind::RBrace).span;
        Block {
            stmts,
            span: start.merge(end),
        }
    }

    /// Whether a statement that leaves the current block starts here.
    fn at_exit(&self) -> bool {
        matches!(
            self.current().kind,
            TokenKind::Return
                | TokenKind::Break
                | TokenKind::Continue
                | TokenKind::Fail
                | TokenKind::Panic
        )
    }

    /// Whether a value follows the `return` or `panic` at `start`, rather than the end of the
    /// statement or the condition of a postfix `if`.
    fn exit_has_value(&self, start: Span) -> bool {
        !matches!(
            self.current().kind,
            TokenKind::RBrace
                | TokenKind::RParen
                | TokenKind::RBracket
                | TokenKind::Comma
                | TokenKind::Colon
                | TokenKind::Else
                | TokenKind::Eof
        ) && !self.newline_before_current(start)
            && (!self.is(TokenKind::If) || self.looks_like_block_if())
    }

    /// `return`, `break`, `continue`, `fail` or `panic`, up to the end of its value.
    fn parse_exit(&mut self) -> Stmt {
        match self.current().kind {
            TokenKind::Return => {
                let start = self.advance().span;
                let value = self.exit_has_value(start).then(|| self.parse_expr(0));
                Stmt::Return(value, start.merge(self.previous_span()))
            }
            TokenKind::Break => {
                let start = self.advance().span;
                Stmt::Break(start)
            }
            TokenKind::Continue => {
                let start = self.advance().span;
                Stmt::Continue(start)
            }
            TokenKind::Fail => {
                let start = self.advance().span;
                let expr = self.parse_expr(0);
                Stmt::Fail(expr, start.merge(self.previous_span()))
            }
            TokenKind::Panic => {
                let start = self.advance().span;
                let message = self.exit_has_value(start).then(|| self.parse_expr(0));
                Stmt::Panic(message, start.merge(self.previous_span()))
            }
            _ => unreachable!("only called where `at_exit` holds"),
        }
    }

    /// What stands after `or` and after the `=>` of an arm: `user = find(id) or return none`,
    /// `0 => break`.
    fn parse_value_or_exit(&mut self, precedence: u8) -> Expr {
        if !self.at_exit() {
            return self.parse_expr(precedence);
        }
        let start = self.current().span;
        let stmts = vec![self.parse_exit()];
        let span = start.merge(self.previous_span());
        Expr::Block(Block { stmts, span })
    }

    fn parse_stmt(&mut self) -> Stmt {
        let pre = self.take_preamble();
        if !pre.inner_lines.is_empty() {
            self.error_here(
                "inner doc comment (`//!` / `/*!`) documents the enclosing module or type",
            );
        }
        let attrs = pre.attrs;
        let looping = matches!(
            self.current().kind,
            TokenKind::Each | TokenKind::For | TokenKind::Par
        );
        let attrs = self.attrs_on(attrs, if looping { Place::Loop } else { Place::Other });
        let docs = pre.outer;
        if matches!(self.current().kind, TokenKind::RBrace | TokenKind::Eof) {
            if !self.doc_empty(docs) || !pre.inner_lines.is_empty() {
                self.error_here("documentation comment is not attached to a declaration");
            }
            return Stmt::Expr(Expr::None(self.current().span));
        }
        let mut stmt = match self.current().kind {
            TokenKind::Return
            | TokenKind::Break
            | TokenKind::Continue
            | TokenKind::Fail
            | TokenKind::Panic => self.parse_exit(),
            TokenKind::Ensure => self.parse_ensure(),
            TokenKind::Each | TokenKind::For | TokenKind::Par => {
                let mut stmt = self.parse_each();
                if let Stmt::Each {
                    attrs: ref mut a, ..
                } = stmt
                {
                    a.extend(attrs);
                }
                stmt
            }
            TokenKind::Loop => {
                let start = self.advance().span;
                let body = self.parse_block();
                Stmt::Loop {
                    body,
                    span: start.merge(self.previous_span()),
                }
            }
            TokenKind::While => {
                let start = self.advance().span;
                let cond = self.parse_head_expr();
                let body = self.parse_block();
                Stmt::While {
                    cond,
                    body,
                    span: start.merge(self.previous_span()),
                }
            }
            TokenKind::When => self.parse_when(),
            TokenKind::Select => self.parse_select(),
            // `scope { … }` only — bare `scope = …` / `scope.foo` are identifiers.
            TokenKind::Scope if self.peek_kind(1) == Some(TokenKind::LBrace) => self.parse_scope(),
            TokenKind::Hash => {
                let start = self.expect(TokenKind::Hash).span;
                if self.is(TokenKind::If) {
                    self.advance();
                    let cond = self.parse_head_expr();
                    let then_block = self.parse_block();
                    let else_block = if self.eat(TokenKind::Else) {
                        Some(self.parse_block())
                    } else {
                        None
                    };
                    Stmt::Comptime(ComptimeStmt::If {
                        cond,
                        then_block,
                        else_block,
                        span: start.merge(self.previous_span()),
                    })
                } else if self.is(TokenKind::Each) || self.is(TokenKind::For) {
                    self.advance();
                    let name = self.expect_ident();
                    self.expect(TokenKind::In);
                    let iter = self.parse_head_expr();
                    let body = self.parse_block();
                    Stmt::Comptime(ComptimeStmt::Each {
                        name,
                        iter,
                        body,
                        span: start.merge(self.previous_span()),
                    })
                } else if self.is(TokenKind::LBrace) {
                    let body = self.parse_block();
                    Stmt::Comptime(ComptimeStmt::Block(body.clone(), start.merge(body.span)))
                } else if let Some(claim) = self.claim_after_hash() {
                    self.advance();
                    self.expect(TokenKind::LParen);
                    let head = std::mem::replace(&mut self.in_block_head, false);
                    let value = self.parse_expr(0);
                    self.in_block_head = head;
                    self.expect(TokenKind::RParen);
                    let source = self.span_text(value.span()).unwrap_or("…");
                    let source = source.split_whitespace().collect::<Vec<_>>().join(" ");
                    let text = format!("{}({source})", claim.name());
                    Stmt::Claim {
                        claim,
                        value,
                        text: self.interner.intern(&text),
                        span: start.merge(self.previous_span()),
                    }
                } else if self.is(TokenKind::Ident) && self.looks_like_binding_after_hash() {
                    let mut b = self.parse_binding(false, false);
                    b.comptime = true;
                    b.docs = docs;
                    Stmt::Binding(b)
                } else {
                    // `#Name + 1` etc. — resume Pratt so infix ops bind.
                    let lhs = self.parse_hash_expr_after_hash(start);
                    Stmt::Expr(self.parse_expr_continue(lhs, 0))
                }
            }
            TokenKind::LBrace if self.looks_like_destructure() => self.parse_destructure(),
            _ if self.looks_like_binding() => {
                let mut binding = self.parse_binding(false, false);
                binding.docs = docs;
                Stmt::Binding(binding)
            }
            _ => {
                let first = self.parse_expr(0);
                if self.is(TokenKind::Comma) {
                    // `a, b = …` / `a[i], a[j] = …`
                    let start = first.span();
                    let mut targets = vec![first];
                    while self.eat(TokenKind::Comma) {
                        targets.push(self.parse_expr(18));
                    }
                    self.expect(TokenKind::Eq);
                    let targets = targets.into_iter().map(|target| self.place(target));
                    let targets = targets.collect();
                    let mut values = Vec::new();
                    loop {
                        values.push(self.parse_expr(1));
                        if !self.eat(TokenKind::Comma) {
                            break;
                        }
                    }
                    Stmt::MultiAssign {
                        targets,
                        values,
                        span: start.merge(self.previous_span()),
                    }
                } else {
                    Stmt::Expr(first)
                }
            }
        };
        if !self.doc_empty(docs) && !matches!(stmt, Stmt::Binding(_)) {
            self.error_here("documentation comment is not attached to a declaration");
        }
        // Postfix guards: `break if cond`, `return expr if cond`, `a = b if cond`.
        // Never steal a statement-level `if cond { … }` (detect brace after the condition).
        if self.is(TokenKind::If) && !self.looks_like_block_if() {
            match &stmt {
                Stmt::Break(_)
                | Stmt::Continue(_)
                | Stmt::Return(_, _)
                | Stmt::Fail(_, _)
                | Stmt::Panic(_, _)
                | Stmt::MultiAssign { .. }
                | Stmt::Binding(_)
                | Stmt::Expr(Expr::Assign { .. }) => {
                    self.advance(); // if
                    let cond = self.parse_expr(0);
                    let span = match &stmt {
                        Stmt::Break(s) | Stmt::Continue(s) => *s,
                        Stmt::Return(_, s) | Stmt::Fail(_, s) | Stmt::Panic(_, s) => *s,
                        Stmt::Expr(e) => e.span(),
                        Stmt::Binding(b) => b.span,
                        Stmt::MultiAssign { span, .. } => *span,
                        _ => self.previous_span(),
                    }
                    .merge(self.previous_span());
                    stmt = Stmt::Guarded {
                        stmt: Box::new(stmt),
                        cond,
                        span,
                    };
                }
                _ => {}
            }
        }
        stmt
    }

    /// True when `if` introduces `if <cond> { … }` rather than a postfix guard, which ends
    /// with the line of its statement.
    fn looks_like_block_if(&self) -> bool {
        if !self.is(TokenKind::If) {
            return false;
        }
        let starts_line = |at: usize| self.line_starts.get(self.pos + at) == Some(&true);
        if starts_line(0) {
            return true;
        }
        let mut depth = 0u32;
        for at in 1.. {
            let next = self.peek_kind(at);
            let continues = matches!(next, Some(TokenKind::AmpAmp | TokenKind::PipePipe));
            if depth == 0 && starts_line(at) && !continues {
                return false;
            }
            match next {
                Some(TokenKind::LBrace) if depth == 0 => return true,
                Some(kind) if kind.opens() => depth += 1,
                Some(kind) if kind.closes() && depth > 0 => {
                    depth -= 1;
                }
                None
                | Some(
                    TokenKind::RParen
                    | TokenKind::RBracket
                    | TokenKind::RBrace
                    | TokenKind::Eof
                    | TokenKind::Semicolon,
                ) => return false,
                _ => {}
            }
        }
        false
    }

    fn parse_scope(&mut self) -> Stmt {
        let start = self.advance().span;
        let body = self.parse_block();
        Stmt::Scope {
            body,
            span: start.merge(self.previous_span()),
        }
    }

    fn looks_like_destructure(&self) -> bool {
        // `{ ident ... } =`
        if !self.is(TokenKind::LBrace) {
            return false;
        }
        if self.peek_kind(1) != Some(TokenKind::Ident) {
            return false;
        }
        // scan lightly for closing brace then eq
        let mut i = 1;
        while let Some(k) = self.peek_kind(i) {
            if k == TokenKind::RBrace {
                return self.peek_kind(i + 1) == Some(TokenKind::Eq);
            }
            if k == TokenKind::LBrace {
                return false;
            }
            i += 1;
            if i > 32 {
                break;
            }
        }
        false
    }

    fn parse_destructure(&mut self) -> Stmt {
        let start = self.advance().span; // {
        let mut fields = Vec::new();
        while !self.is(TokenKind::RBrace) && !self.is(TokenKind::Eof) {
            let src = self.expect_ident();
            let local = if self.eat(TokenKind::Colon) {
                self.expect_ident()
            } else {
                src
            };
            fields.push((src, local));
            self.eat(TokenKind::Comma);
        }
        self.expect(TokenKind::RBrace);
        self.expect(TokenKind::Eq);
        let value = self.parse_expr(0);
        Stmt::Destructure {
            fields,
            value,
            span: start.merge(self.previous_span()),
        }
    }

    fn parse_ensure(&mut self) -> Stmt {
        let start = self.advance().span;
        let cond = self.parse_head_expr();
        self.expect(TokenKind::Else);
        let else_block = self.parse_block();
        Stmt::Ensure {
            cond,
            else_block,
            span: start.merge(self.previous_span()),
        }
    }

    fn parse_each(&mut self) -> Stmt {
        let start = self.advance().span;
        // `par …` is always parallel; `for parallel` / `for parallel` kept as deprecated alias.
        let parallel = matches!(self.tokens[self.pos.saturating_sub(1)].kind, TokenKind::Par)
            || self.eat(TokenKind::Parallel);
        let mut bindings = Vec::new();
        let mutable_prefix = self.eat(TokenKind::At);

        // each [parallel] @(pos: Pos), (vel: Vel) in world { }
        // for/par [parallel] @scores { }
        // for 0..100 { }
        if self.looks_like_component_binding() {
            bindings.push(self.parse_each_binding(mutable_prefix));
            while self.eat(TokenKind::Comma) {
                let m = self.eat(TokenKind::At);
                bindings.push(self.parse_each_binding(m));
            }
            self.expect(TokenKind::In);
            let iter = self.parse_head_expr();
            let body = self.parse_block();
            return Stmt::Each {
                mutable: false,
                parallel,
                iter,
                bindings,
                body,
                span: start.merge(self.previous_span()),
                attrs: Vec::new(),
            };
        }

        // `for x in xs` / `for x: i64 in 0..N` / `par y in 0..H { … }`
        if Self::is_expr_ident_kind(self.current().kind)
            && matches!(self.peek_kind(1), Some(TokenKind::In | TokenKind::Colon))
        {
            let name = self.expect_ident();
            let ty = if self.eat(TokenKind::Colon) {
                Some(self.expect_ident())
            } else {
                None
            };
            bindings.push(EachBinding {
                mutable: mutable_prefix,
                component: false,
                name,
                ty,
            });
            self.expect(TokenKind::In);
            // `for @x in xs` and `for x in @xs` both change the elements of `xs`.
            let mutable = self.eat(TokenKind::At) || mutable_prefix;
            bindings[0].mutable = mutable;
            let iter = self.parse_head_expr();
            let body = self.parse_block();
            return Stmt::Each {
                mutable,
                parallel,
                iter,
                bindings,
                body,
                span: start.merge(self.previous_span()),
                attrs: Vec::new(),
            };
        }

        let iter = self.parse_head_expr();
        let body = self.parse_block();
        Stmt::Each {
            mutable: mutable_prefix,
            parallel,
            iter,
            bindings,
            body,
            span: start.merge(self.previous_span()),
            attrs: Vec::new(),
        }
    }

    /// `(pos: Pos)` followed by `,` or `in`.
    fn looks_like_component_binding(&self) -> bool {
        use TokenKind::{Colon, Comma, Ident, In, LParen, RParen};
        [LParen, Ident, Colon, Ident, RParen]
            .into_iter()
            .enumerate()
            .all(|(at, kind)| self.peek_kind(at) == Some(kind))
            && matches!(self.peek_kind(5), Some(Comma | In))
    }

    fn parse_each_binding(&mut self, mutable: bool) -> EachBinding {
        self.expect(TokenKind::LParen);
        let name = self.expect_ident();
        let ty = if self.eat(TokenKind::Colon) {
            Some(self.expect_ident())
        } else {
            None
        };
        self.expect(TokenKind::RParen);
        EachBinding {
            mutable,
            component: true,
            name,
            ty,
        }
    }

    fn parse_when(&mut self) -> Stmt {
        let start = self.advance().span;
        // Multiplex form (legacy alias): `when { arm => … after 16.ms => … }`
        // Prefer `select { … }` (A3). Multi-method: `when (e1, e2, …) { … }`.
        // Classic: `when subject { … }`
        let subjects = if self.is(TokenKind::LBrace) {
            Vec::new()
        } else if self.is(TokenKind::LParen) && self.looks_like_when_tuple_subject() {
            self.parse_when_tuple_subjects()
        } else {
            vec![self.parse_head_expr()]
        };
        self.parse_when_arms(start, subjects)
    }

    /// A3: `select { recv => … after dur => … }` — subject-less channel mux.
    fn parse_select(&mut self) -> Stmt {
        let start = self.advance().span;
        if !self.is(TokenKind::LBrace) {
            self.error_here("expected `{` after `select` (channel multiplex has no subject)");
        }
        self.parse_when_arms(start, Vec::new())
    }

    fn parse_when_arms(&mut self, start: Span, subjects: Vec<Expr>) -> Stmt {
        self.expect(TokenKind::LBrace);
        let mut arms = Vec::new();
        while !self.is(TokenKind::RBrace) && !self.is(TokenKind::Eof) {
            let arm_start = self.current().span;
            // `_ =>` takes every value, just as `_` does in `(_, x) =>`.
            let any = !self.is(TokenKind::String)
                && self.peek_kind(1) == Some(TokenKind::FatArrow)
                && self
                    .current()
                    .sym
                    .is_some_and(|name| self.interner.resolve(name) == "_");
            let patterns = if any || self.is(TokenKind::Else) {
                self.advance();
                vec![WhenPattern::Else]
            } else if self.eat(TokenKind::After) {
                vec![WhenPattern::After(self.parse_expr(0))]
            } else if subjects.is_empty() {
                vec![WhenPattern::Expr(self.parse_expr(0))]
            } else {
                self.parse_alternatives(subjects.len() == 1)
            };
            self.expect(TokenKind::FatArrow);
            let body = self.parse_value_or_exit(0);
            let span = arm_start.merge(self.previous_span());
            // One arm for each: what they have in common is only the body.
            for pattern in patterns {
                arms.push(WhenArm {
                    pattern,
                    body: body.clone(),
                    span,
                });
            }
        }
        self.expect(TokenKind::RBrace);
        Stmt::When {
            subjects,
            arms,
            span: start.merge(self.previous_span()),
        }
    }

    /// `0 | 1`, `Shape.Dot | Shape.Line`, `(A, B) | (B, A)`: the patterns that share an arm. With one
    /// subject, numbers and texts become one condition, `it == 0 || it == 1`, and so does a range:
    /// `it >= 0 && it < 10` for `0..10`.
    fn parse_alternatives(&mut self, one_subject: bool) -> Vec<WhenPattern> {
        let first = self.current().span;
        let mut patterns = Vec::new();
        // Where each of them starts and ends, with the `|` that belongs to it.
        let mut places = Vec::new();
        let mut from = first;
        loop {
            let start = self.current().span;
            if self.looks_like_when_tuple_pattern(true) {
                patterns.extend(self.parse_when_tuple_patterns(start));
            } else if self.looks_like_variant_bind_pattern(false) {
                patterns.push(self.parse_variant_bind_pattern(start));
            } else {
                patterns.push(self.parse_alternative());
            }
            places.resize(patterns.len(), from.merge(self.previous_span()));
            let bar = self.current().span;
            if !self.eat(TokenKind::Pipe) {
                break;
            }
            if patterns.len() == 1 {
                places[0] = from.merge(bar);
            }
            from = bar;
        }
        if !one_subject {
            return patterns;
        }
        let several = patterns.len() > 1;
        let mut found: Vec<WhenPattern> = Vec::new();
        let mut shared: Option<(usize, Expr)> = None;
        for (pattern, place) in patterns.into_iter().zip(places) {
            let cond = match pattern {
                WhenPattern::Expr(Expr::Range { start, end, .. }) => within_range(*start, *end),
                WhenPattern::Expr(value) if several && is_literal(&value) => {
                    let it = Expr::It(start_of(value.span()));
                    binary(BinOp::Eq, it, value, place)
                }
                WhenPattern::Expr(cond) if several && is_condition(&cond) => cond,
                other => {
                    found.push(other);
                    continue;
                }
            };
            shared = Some(match shared {
                None => {
                    found.push(WhenPattern::Else);
                    (found.len() - 1, cond)
                }
                Some((at, before)) => {
                    let span = first.merge(cond.span());
                    (at, binary(BinOp::Or, before, cond, span))
                }
            });
        }
        if let Some((at, cond)) = shared {
            found[at] = WhenPattern::Expr(cond);
        }
        found
    }

    fn parse_alternative(&mut self) -> WhenPattern {
        let least = if self.is_followed_by_alternative() {
            8
        } else {
            0
        };
        WhenPattern::Expr(self.parse_expr(least))
    }

    /// Is there a `|` before the end of this pattern that separates it from another one? In `(a | b) =>` it computes a number,
    /// and in `it | 1 == 3 || x =>` as well.
    fn is_followed_by_alternative(&self) -> bool {
        let mut depth = 0i32;
        let mut found = false;
        for token in &self.tokens[self.pos..] {
            match token.kind {
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => depth -= 1,
                TokenKind::Pipe if depth == 0 => found = true,
                TokenKind::PipePipe
                | TokenKind::AmpAmp
                | TokenKind::Question
                | TokenKind::Or
                | TokenKind::Eq
                    if depth == 0 =>
                {
                    return false;
                }
                TokenKind::FatArrow | TokenKind::Comma if depth == 0 => return found,
                TokenKind::Eof => return false,
                _ => {}
            }
            if depth < 0 {
                return found;
            }
        }
        false
    }

    /// `when (` with a comma before the matching `)` → multi-method subject tuple.
    fn looks_like_when_tuple_subject(&self) -> bool {
        if self.peek_kind(0) != Some(TokenKind::LParen) {
            return false;
        }
        let mut depth = 0i32;
        let mut i = 0;
        loop {
            match self.peek_kind(i) {
                Some(TokenKind::LParen) => depth += 1,
                Some(TokenKind::RParen) => {
                    depth -= 1;
                    if depth == 0 {
                        return false;
                    }
                }
                Some(TokenKind::Comma) if depth == 1 => return true,
                Some(TokenKind::LBrace) if depth == 0 => return false,
                Some(TokenKind::Eof) | None => return false,
                _ => {}
            }
            i += 1;
            if i > 512 {
                return false;
            }
        }
    }

    fn parse_when_tuple_subjects(&mut self) -> Vec<Expr> {
        self.expect(TokenKind::LParen);
        let mut subjects = Vec::new();
        while !self.is(TokenKind::RParen) && !self.is(TokenKind::Eof) {
            subjects.push(self.parse_expr(0));
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RParen);
        subjects
    }

    /// `(P1, P2, …) =>` arm for multi-method `when`.
    /// Where an arm begins, `|` and one more may follow.
    fn looks_like_when_tuple_pattern(&self, begins: bool) -> bool {
        if self.peek_kind(0) != Some(TokenKind::LParen) {
            return false;
        }
        let mut depth = 0i32;
        let mut i = 0;
        let mut saw_comma = false;
        loop {
            match self.peek_kind(i) {
                Some(TokenKind::LParen) => depth += 1,
                Some(TokenKind::RParen) => {
                    depth -= 1;
                    if depth == 0 {
                        let next = self.peek_kind(i + 1);
                        return saw_comma
                            && (next == Some(TokenKind::FatArrow)
                                || begins && next == Some(TokenKind::Pipe));
                    }
                }
                Some(TokenKind::Comma) if depth == 1 => saw_comma = true,
                Some(TokenKind::Eof) | None => return false,
                _ => {}
            }
            i += 1;
            if i > 512 {
                return false;
            }
        }
    }

    /// `(0 | 1, x)` is one pattern for 0 and one for 1.
    fn parse_when_tuple_patterns(&mut self, start: Span) -> Vec<WhenPattern> {
        self.expect(TokenKind::LParen);
        let mut rows = vec![Vec::new()];
        while !self.is(TokenKind::RParen) && !self.is(TokenKind::Eof) {
            let mut choices = Vec::new();
            loop {
                let elem_start = self.current().span;
                choices.push(if self.looks_like_variant_bind_pattern(true) {
                    self.parse_variant_bind_pattern(elem_start)
                } else {
                    self.parse_alternative()
                });
                if !self.eat(TokenKind::Pipe) {
                    break;
                }
            }
            if rows.len() * choices.len() > 256 {
                self.error_here("this arm stands for more than 256 patterns");
                choices.truncate(1);
            }
            let with = |row: &Vec<WhenPattern>, last: &WhenPattern| {
                let mut row = row.clone();
                row.push(last.clone());
                row
            };
            rows = rows
                .iter()
                .flat_map(|row| choices.iter().map(move |last| with(row, last)))
                .collect();
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RParen);
        let span = start.merge(self.previous_span());
        rows.into_iter()
            .map(|elems| WhenPattern::Tuple { elems, span })
            .collect()
    }

    /// `Sum.Variant { field, field: rename }` ahead of `=>` (when-arm payload destructure).
    /// Among several patterns, `(P1, P2) =>`, a `,` or `)` comes next.
    fn looks_like_variant_bind_pattern(&self, among: bool) -> bool {
        if self.peek_kind(0) != Some(TokenKind::Ident) {
            return false;
        }
        // `Holder.Item.Case { … }`, `module.Holder[i64].Item.Case { … }`
        let mut dot = 1;
        let mut applied = false;
        loop {
            if !applied && self.peek_kind(dot) == Some(TokenKind::LBracket) {
                match self.type_list_end(self.pos + dot) {
                    Some(end) => dot = end - self.pos,
                    None => return false,
                }
                applied = true;
            } else if self.peek_kind(dot) == Some(TokenKind::Dot)
                && self.peek_kind(dot + 1) == Some(TokenKind::Ident)
                && matches!(
                    self.peek_kind(dot + 2),
                    Some(TokenKind::Dot | TokenKind::LBracket)
                )
            {
                dot += 2;
            } else {
                break;
            }
        }
        if self.peek_kind(dot) != Some(TokenKind::Dot) {
            return false;
        }
        let Some(tok) = self.tokens.get(self.pos + dot + 1).copied() else {
            return false;
        };
        // `Code` is a keyword, and may name a case all the same.
        let vname = match tok.kind {
            TokenKind::Ident => tok.sym.map_or("", |sym| self.interner.resolve(sym)),
            kind => Self::soft_ident_text(kind).unwrap_or(""),
        };
        if !vname.starts_with(|c: char| c.is_ascii_uppercase()) {
            return false;
        }
        if self.peek_kind(dot + 2) != Some(TokenKind::LBrace) {
            return false;
        }
        // Scan to matching `}` then require `=>` so we do not steal `ecs.World{…}` exprs.
        let mut depth = 0i32;
        let mut i = dot + 2;
        loop {
            match self.peek_kind(i) {
                Some(TokenKind::LBrace) => depth += 1,
                Some(TokenKind::RBrace) => {
                    depth -= 1;
                    if depth == 0 {
                        return match self.peek_kind(i + 1) {
                            Some(TokenKind::FatArrow) => !among,
                            Some(TokenKind::Comma | TokenKind::RParen) => among,
                            Some(TokenKind::Pipe) => true,
                            _ => false,
                        };
                    }
                }
                Some(TokenKind::Eof) | None => return false,
                _ => {}
            }
            i += 1;
            if i > 256 {
                return false;
            }
        }
    }

    fn parse_variant_bind_pattern(&mut self, start: Span) -> WhenPattern {
        let mut sum = self.expect_ident();
        let mut args = self.parse_type_args();
        self.expect(TokenKind::Dot);
        let mut variant = self.expect_ident();
        loop {
            if args.is_empty() && self.is(TokenKind::LBracket) {
                args = self.parse_type_args();
            }
            if !self.eat(TokenKind::Dot) {
                break;
            }
            let [of, name] = [sum, variant].map(|name| self.interner.resolve(name));
            let path = format!("{of}.{name}");
            sum = self.interner.intern(&path);
            variant = self.expect_ident();
        }
        self.expect(TokenKind::LBrace);
        let mut fields = Vec::new();
        while !self.is(TokenKind::RBrace) && !self.is(TokenKind::Eof) {
            let payload = self.expect_ident();
            let local = if self.eat(TokenKind::Colon) {
                self.expect_ident()
            } else {
                payload
            };
            fields.push((self.field_of(payload), local));
            self.eat(TokenKind::Comma);
        }
        self.expect(TokenKind::RBrace);
        WhenPattern::VariantBind {
            sum,
            args,
            variant,
            fields,
            span: start.merge(self.previous_span()),
        }
    }

    // --- Pratt expression parser ---

    fn parse_expr(&mut self, min_bp: u8) -> Expr {
        self.nested(|p| {
            let lhs = p.parse_prefix();
            p.parse_expr_continue(lhs, min_bp)
        })
    }

    fn nested<T>(&mut self, parse: impl FnOnce(&mut Self) -> T) -> T {
        self.depth += 1;
        if self.depth > MOST_NESTED {
            self.give_up("this code is nested too deep");
        }
        let out = parse(self);
        self.depth -= 1;
        out
    }

    /// Report `why` and skip to the end of the file.
    fn give_up(&mut self, why: &str) {
        if self.gave_up {
            return;
        }
        let span = self.current().span;
        let error = Diagnostic::error(DiagnosticKind::Syntax, span, why.to_string())
            .with_code(super_core::err::E0001)
            .with_help("give parts of it a name, or move them to functions");
        self.diagnostics.push(error);
        self.gave_up = true;
        let end = |t: &Token| t.kind == TokenKind::Eof;
        self.pos = self
            .tokens
            .iter()
            .rposition(end)
            .unwrap_or(self.tokens.len());
    }

    fn parse_expr_continue(&mut self, mut lhs: Expr, min_bp: u8) -> Expr {
        let mut links = 0;
        loop {
            links += 1;
            if links > LONGEST_CHAIN {
                self.give_up("this expression has too many parts");
            }
            // postfix
            if self.is(TokenKind::LParen) {
                // Newline before `(` starts a new statement / when-arm
                // (`0\n(1, _) => …`), not a call `0(1, _)`.
                if self.newline_before_current(lhs.span()) {
                    break;
                }
                // Multi-method when-arm `(P1, P2) =>` must not be eaten as a call.
                if self.looks_like_when_tuple_pattern(false) {
                    break;
                }
                lhs = self.finish_call(lhs);
                continue;
            }
            if self.is(TokenKind::Dot) {
                // .{ inferred struct OR field / method OR .(comptime field)
                if self.peek_kind(1) == Some(TokenKind::LBrace) {
                    // A line starting with `.{` is a new (tail) literal, not `prev.{…}`.
                    if self.newline_before_current(lhs.span()) {
                        break;
                    }
                    lhs = self.finish_field_or_method(lhs);
                    continue;
                }
                if self.peek_kind(1) == Some(TokenKind::LParen) {
                    self.advance(); // .
                    self.expect(TokenKind::LParen);
                    let field = self.parse_expr(0);
                    self.expect(TokenKind::RParen);
                    let span = lhs.span().merge(self.previous_span());
                    lhs = Expr::ComptimeField {
                        base: Box::new(lhs),
                        field: Box::new(field),
                        span,
                    };
                    continue;
                }
                lhs = self.finish_field_or_method(lhs);
                continue;
            }
            if self.is(TokenKind::LBracket) {
                // A line starting with `[` is a new statement, not an index.
                if self.newline_before_current(lhs.span()) {
                    break;
                }
                lhs = self.finish_index(lhs);
                continue;
            }
            if self.is(TokenKind::DotDot) {
                let (l_bp, r_bp) = (8u8, 9u8);
                if l_bp < min_bp {
                    break;
                }
                self.advance();
                let end = self.parse_expr(r_bp);
                let span = lhs.span().merge(end.span());
                lhs = Expr::Range {
                    start: Box::new(lhs),
                    end: Box::new(end),
                    span,
                };
                continue;
            }

            // Ternary: `cond ? then : else`
            if self.is(TokenKind::Question) {
                let (l_bp, _) = (2u8, 3u8);
                if l_bp < min_bp {
                    break;
                }
                self.advance();
                let then_expr = self.parse_expr(0);
                self.expect(TokenKind::Colon);
                let else_expr = self.parse_expr(2);
                let span = lhs.span().merge(else_expr.span());
                lhs = Expr::Ternary {
                    cond: Box::new(lhs),
                    then_expr: Box::new(then_expr),
                    else_expr: Box::new(else_expr),
                    span,
                };
                continue;
            }

            // `or` / `or err`
            if self.is(TokenKind::Or) {
                let (l_bp, _) = (1u8, 2u8);
                if l_bp < min_bp {
                    break;
                }
                self.advance();
                if self.is(TokenKind::Err) {
                    self.advance();
                    let body = self.parse_block();
                    let span = lhs.span().merge(body.span);
                    lhs = Expr::OrErr {
                        left: Box::new(lhs),
                        body,
                        span,
                    };
                } else {
                    let right = self.parse_value_or_exit(2);
                    let span = lhs.span().merge(right.span());
                    lhs = Expr::Or {
                        left: Box::new(lhs),
                        right: Box::new(right),
                        span,
                    };
                }
                continue;
            }

            // Top-level `+export` / private `-field:` must not continue an expression.
            if self.looks_like_decl_prefix() {
                break;
            }

            let Some(op) = self.binop_of(self.current().kind) else {
                // assignment
                if let Some((op, l_bp, r_bp)) = self.assign_of(self.current().kind) {
                    if l_bp < min_bp {
                        break;
                    }
                    self.advance();
                    let value = self.parse_expr(r_bp);
                    let span = lhs.span().merge(value.span());
                    lhs = self.place(lhs);
                    lhs = Expr::Assign {
                        op,
                        target: Box::new(lhs),
                        value: Box::new(value),
                        span,
                    };
                    continue;
                }
                break;
            };
            // Newline before `+`/`-` starts a new statement (unary ± / next stmt),
            // not an infix continue — so `@self.touch(at)\n-1` is two statements.
            if matches!(op, BinOp::Add | BinOp::Sub) && self.newline_before_current(lhs.span()) {
                break;
            }
            let (l_bp, r_bp) = self.infix_binding_power(op);
            if l_bp < min_bp {
                break;
            }
            self.advance();
            let rhs = self.parse_expr(r_bp);
            let span = lhs.span().merge(rhs.span());
            lhs = Expr::Binary {
                op,
                left: Box::new(lhs),
                right: Box::new(rhs),
                span,
            };
        }
        lhs
    }

    /// True when the current token starts a new line after the expression
    /// that ends at `before`.
    fn newline_before_current(&self, before: Span) -> bool {
        if self.pos == 0 || self.pos >= self.tokens.len() {
            return false;
        }
        let _ = before;
        self.line_starts.get(self.pos).copied().unwrap_or(false)
    }

    fn parse_prefix(&mut self) -> Expr {
        let tok = self.current();
        match tok.kind {
            TokenKind::Int => {
                let text = tok.sym.map_or("", |sym| self.interner.resolve(sym));
                let n = parse_int_literal(text).unwrap_or_else(|| {
                    self.error_here("this number does not fit in 64 bits");
                    0
                });
                self.advance();
                Expr::Int(n, tok.span)
            }
            TokenKind::Float => {
                let t = self.advance();
                let text = self.interner.resolve(t.sym.unwrap());
                let cleaned: String = text.chars().filter(|c| *c != '_').collect();
                let n: f64 = cleaned.parse().unwrap_or(0.0);
                Expr::Float(n, t.span)
            }
            TokenKind::String => {
                let t = self.advance();
                self.text_literal(t.sym.unwrap(), t.span)
            }
            TokenKind::True => {
                let t = self.advance();
                Expr::Bool(true, t.span)
            }
            TokenKind::False => {
                let t = self.advance();
                Expr::Bool(false, t.span)
            }
            TokenKind::None => {
                let t = self.advance();
                Expr::None(t.span)
            }
            TokenKind::Embed => {
                let start = self.advance().span;
                let path = self.expect_string_sym();
                let path = self.literal_value(path);
                Expr::Embed {
                    path,
                    span: start.merge(self.previous_span()),
                }
            }
            // Soft keywords as values/bindings (`scope`, `after`, `use`, `type`, …).
            // Dedicated forms (`await`/`spawn`/`chan[T]`/`shared x`/`embed`) stay below.
            k if Self::is_expr_ident_kind(k) => {
                let t = self.advance();
                let sym = t.sym.unwrap_or_else(|| {
                    let text = Self::soft_ident_text(t.kind).unwrap_or("anon");
                    self.interner.intern(text)
                });
                if t.kind == TokenKind::Err {
                    Expr::ErrIdent(t.span)
                } else if self.names_applied_type(sym) {
                    self.parse_applied(Expr::Ident(sym, t.span))
                } else if self.is_contextual(sym, ContextualKeyword::It) {
                    Expr::It(t.span)
                } else if self.is_contextual(sym, ContextualKeyword::Index) {
                    Expr::IndexIdent(t.span)
                } else if self.is(TokenKind::LBrace)
                    && !(self.in_block_head
                        && !self.interner.resolve(sym).starts_with(char::is_uppercase))
                    && self.looks_like_struct_lit_body()
                {
                    // TypeName{ fields } — not `name { stmt... }` blocks after ranges, and
                    // not `if a > b { a }`, where the brace opens the body.
                    self.parse_struct_lit(Some(sym), t.span)
                } else if self.is(TokenKind::Dot) && self.peek_kind(1) == Some(TokenKind::LBrace) {
                    // TypeName.{ field punning… }
                    self.advance(); // .
                    let fields_start = self.current().span;
                    let fields = self.parse_brace_fields();
                    Expr::StructLit {
                        module: None,
                        name: Some(sym),
                        fields,
                        span: t.span.merge(fields_start).merge(self.previous_span()),
                    }
                } else if self.is(TokenKind::LBrace)
                    && !self.in_block_head
                    && !self.newline_before_current(t.span)
                {
                    let name = self.interner.resolve(sym).to_owned();
                    self.diagnostics.error_code_help(
                        DiagnosticKind::Syntax,
                        self.current().span,
                        super_core::err::E0001,
                        format!("`{name} {{` is not a struct literal or a block"),
                        format!("to invoke a block macro write `#{name} {{ … }}`"),
                    );
                    self.skip_braced();
                    Expr::Ident(sym, t.span)
                } else {
                    // `ecs.World{}` is handled via postfix field/method parsing
                    Expr::Ident(sym, t.span)
                }
            }
            TokenKind::Minus => {
                let start = self.advance().span;
                let expr = self.parse_expr(21);
                Expr::Unary {
                    op: UnOp::Neg,
                    expr: Box::new(expr),
                    span: start.merge(self.previous_span()),
                }
            }
            TokenKind::Bang => {
                let start = self.advance().span;
                let expr = self.parse_expr(21);
                Expr::Unary {
                    op: UnOp::Not,
                    expr: Box::new(expr),
                    span: start.merge(self.previous_span()),
                }
            }
            TokenKind::Tilde => {
                let start = self.advance().span;
                let expr = self.parse_expr(21);
                Expr::Unary {
                    op: UnOp::BitNot,
                    expr: Box::new(expr),
                    span: start.merge(self.previous_span()),
                }
            }
            TokenKind::At => {
                let start = self.advance().span;
                Self::marked(start, self.parse_expr(21))
            }
            // The value of its arm: `size = when n { … }`.
            TokenKind::When | TokenKind::Select => {
                // Also in the head of an `if`, where a brace after a name begins the body.
                let head = std::mem::replace(&mut self.in_block_head, false);
                let stmt = if tok.kind == TokenKind::When {
                    self.parse_when()
                } else {
                    self.parse_select()
                };
                self.in_block_head = head;
                let span = tok.span.merge(self.previous_span());
                Expr::Block(Block {
                    stmts: vec![stmt],
                    span,
                })
            }
            // `panic` / `panic msg` in expression position diverges.
            TokenKind::Panic => {
                let start = self.advance().span;
                let message = (self.exit_has_value(start)).then(|| Box::new(self.parse_expr(2)));
                Expr::Panic {
                    message,
                    span: start.merge(self.previous_span()),
                }
            }
            TokenKind::Await => {
                let start = self.advance().span;
                let expr = self.parse_expr(12);
                let span = start.merge(expr.span());
                Expr::Await(Box::new(expr), span)
            }
            TokenKind::Spawn => {
                let start = self.advance().span;
                let body = if self.is(TokenKind::LBrace) {
                    Expr::Block(self.parse_block())
                } else {
                    self.parse_expr(12)
                };
                let span = start.merge(body.span());
                Expr::Spawn {
                    body: Box::new(body),
                    span,
                }
            }
            TokenKind::Chan => {
                if self.peek_kind(1) == Some(TokenKind::LBracket) {
                    self.parse_chan_expr()
                } else {
                    // Bare `chan` as an identifier (soft).
                    let t = self.advance();
                    let sym = t.sym.unwrap_or_else(|| self.interner.intern("chan"));
                    Expr::Ident(sym, t.span)
                }
            }
            TokenKind::Shared => {
                // `shared value`; anywhere else it is a name.
                let value = matches!(
                    self.peek_kind(1),
                    Some(
                        TokenKind::Ident
                            | TokenKind::Int
                            | TokenKind::Float
                            | TokenKind::String
                            | TokenKind::True
                            | TokenKind::False
                            | TokenKind::None
                            | TokenKind::LBrace
                            | TokenKind::LBracket
                            | TokenKind::LParen
                            | TokenKind::Hash
                    )
                );
                let next_line = self.line_starts.get(self.pos + 1) == Some(&true);
                if !value || next_line {
                    let t = self.advance();
                    let sym = t.sym.unwrap_or_else(|| self.interner.intern("shared"));
                    Expr::Ident(sym, t.span)
                } else {
                    let start = self.advance().span;
                    let value = self.parse_expr(12);
                    let span = start.merge(value.span());
                    Expr::Shared {
                        value: Box::new(value),
                        span,
                    }
                }
            }
            TokenKind::Pipe | TokenKind::PipePipe => self.parse_lambda(),
            TokenKind::Hash => {
                let start = self.advance().span;
                self.parse_hash_expr_after_hash(start)
            }
            TokenKind::QuoteStart => {
                let start = self.advance().span;
                let saved = std::mem::replace(&mut self.in_block_head, false);
                let mut block = self.parse_block_rest(start);
                self.in_block_head = saved;
                let body = match block.stmts.as_mut_slice() {
                    [Stmt::Expr(only)] => std::mem::replace(only, Expr::None(start)),
                    _ => Expr::Block(block),
                };
                Expr::Quote {
                    body: Box::new(body),
                    span: start.merge(self.previous_span()),
                }
            }
            TokenKind::SpliceStart => {
                let start = self.advance().span;
                let code = self.parse_expr(0);
                self.expect(TokenKind::RBrace);
                Expr::Splice {
                    code: Box::new(code),
                    span: start.merge(self.previous_span()),
                }
            }
            TokenKind::LParen => {
                self.advance();
                let expr = self.parse_expr(0);
                self.expect(TokenKind::RParen);
                expr
            }
            TokenKind::LBracket => self.parse_array(),
            TokenKind::LBrace => self.parse_brace_expr(),
            TokenKind::Dot if self.peek_kind(1) == Some(TokenKind::LBrace) => {
                let start = self.advance().span;
                self.parse_inferred_struct_after_dot(start)
            }
            TokenKind::If => self.parse_if_expr(),
            _ => {
                let span = tok.span;
                self.error_here("expected expression");
                self.advance();
                Expr::None(span)
            }
        }
    }

    /// Expression before a body block (`if c {`, `for x in xs {`, `#if c {`).
    fn parse_head_expr(&mut self) -> Expr {
        let saved = std::mem::replace(&mut self.in_block_head, true);
        let expr = self.parse_expr(0);
        self.in_block_head = saved;
        expr
    }

    fn parse_if_expr(&mut self) -> Expr {
        let start = self.advance().span;
        let cond = self.parse_head_expr();
        let then_block = self.parse_block();
        let else_block = if self.eat(TokenKind::Else) {
            if self.is(TokenKind::If) {
                // `else if c { … }` ≡ `else { if c { … } }`
                let nested = self.parse_if_expr();
                let span = nested.span();
                Some(Block {
                    stmts: vec![Stmt::Expr(nested)],
                    span,
                })
            } else {
                Some(self.parse_block())
            }
        } else {
            None
        };
        Expr::If {
            cond: Box::new(cond),
            then_block,
            else_block,
            span: start.merge(self.previous_span()),
        }
    }

    fn parse_array(&mut self) -> Expr {
        let start = self.advance().span;
        if self.is(TokenKind::RBracket) {
            let end = self.advance().span;
            return Expr::Array(vec![], start.merge(end));
        }
        let first = self.parse_expr(0);
        // `[val; N]` stack-array repeat
        if self.eat(TokenKind::Semicolon) {
            let len = self.parse_expr(0);
            let end = self.expect(TokenKind::RBracket).span;
            return Expr::ArrayRepeat {
                value: Box::new(first),
                len: Box::new(len),
                span: start.merge(end),
            };
        }
        let mut elems = vec![first];
        while self.eat(TokenKind::Comma) {
            if self.is(TokenKind::RBracket) {
                break;
            }
            elems.push(self.parse_expr(0));
        }
        let end = self.expect(TokenKind::RBracket).span;
        Expr::Array(elems, start.merge(end))
    }

    fn parse_brace_expr(&mut self) -> Expr {
        // Could be map, record, or block. Prefer block when the body starts with a
        // statement (`x = …`, `when`, `if`, …) so `when … => { … }` works.
        if self.looks_like_block_expr() {
            return Expr::Block(self.parse_block());
        }
        // Prefer map/record for `{k: v}` / `{a, b}` / `{}`.
        let start = self.current().span;
        self.expect(TokenKind::LBrace);
        if self.is(TokenKind::RBrace) {
            self.advance();
            return Expr::Record(vec![], start.merge(self.previous_span()));
        }
        // Lookahead: ident: → map/record field; ident, or ident} → punning record
        // string: or [ → map
        let mut entries_map = Vec::new();
        let mut fields_rec = Vec::new();
        let mut as_map = false;
        let mut as_record = false;

        loop {
            if self.is(TokenKind::RBrace) || self.is(TokenKind::Eof) {
                break;
            }
            if self.is(TokenKind::String) || self.is(TokenKind::LBracket) {
                as_map = true;
                let key = if self.is(TokenKind::String) {
                    let key = self.advance();
                    match self.text_literal(key.sym.unwrap(), key.span) {
                        Expr::String(raw, _) => MapKey::String(self.literal_value(raw)),
                        text => MapKey::Expr(text),
                    }
                } else {
                    self.expect(TokenKind::LBracket);
                    let e = self.parse_expr(0);
                    self.expect(TokenKind::RBracket);
                    MapKey::Expr(e)
                };
                self.expect(TokenKind::Colon);
                let value = self.parse_expr(0);
                entries_map.push(MapEntry { key, value });
            } else if self.at_field_name(0) {
                let name = self.expect_ident();
                if self.eat(TokenKind::Colon) {
                    let value = self.parse_expr(0);
                    // ambiguous map vs record — treat unquoted keys as record/map hybrid
                    as_record = true;
                    entries_map.push(MapEntry {
                        key: MapKey::Ident(name),
                        value: value.clone(),
                    });
                    fields_rec.push(RecordField {
                        name: Some(name),
                        value,
                        span: self.previous_span(),
                    });
                } else {
                    // punning
                    as_record = true;
                    let span = self.previous_span();
                    let value = Expr::Ident(name, span);
                    let name = self.field_of(name);
                    entries_map.push(MapEntry {
                        key: MapKey::Ident(name),
                        value: value.clone(),
                    });
                    fields_rec.push(RecordField {
                        name: Some(name),
                        value,
                        span,
                    });
                }
            } else {
                break;
            }
            self.eat(TokenKind::Comma);
        }
        let end = self.expect(TokenKind::RBrace).span;
        let span = start.merge(end);
        if as_map && !as_record {
            Expr::Map(entries_map, span)
        } else if as_record {
            // Prefer Record for anonymous structs; maps with string keys already set as_map
            if entries_map
                .iter()
                .any(|e| matches!(e.key, MapKey::String(_) | MapKey::Expr(_)))
            {
                Expr::Map(entries_map, span)
            } else {
                Expr::Record(fields_rec, span)
            }
        } else {
            Expr::Record(fields_rec, span)
        }
    }

    fn parse_struct_lit(&mut self, name: Option<SymId>, start: Span) -> Expr {
        let fields = self.parse_brace_fields();
        Expr::StructLit {
            module: None,
            name,
            fields,
            span: start.merge(self.previous_span()),
        }
    }

    fn parse_inferred_struct_after_dot(&mut self, start: Span) -> Expr {
        let fields = self.parse_brace_fields();
        Expr::InferredStruct {
            fields,
            span: start.merge(self.previous_span()),
        }
    }

    fn parse_brace_fields(&mut self) -> Vec<RecordField> {
        self.expect(TokenKind::LBrace);
        let mut fields = Vec::new();
        while !self.is(TokenKind::RBrace) && !self.is(TokenKind::Eof) {
            let fstart = self.current().span;
            if self.at_field_name(0) {
                let name = self.expect_ident();
                if self.eat(TokenKind::Colon) {
                    let value = self.parse_expr(0);
                    fields.push(RecordField {
                        name: Some(name),
                        value,
                        span: fstart.merge(self.previous_span()),
                    });
                } else {
                    fields.push(RecordField {
                        name: Some(self.field_of(name)),
                        value: Expr::Ident(name, fstart),
                        span: fstart,
                    });
                }
            } else {
                break;
            }
            self.eat(TokenKind::Comma);
        }
        self.expect(TokenKind::RBrace);
        fields
    }

    fn finish_call(&mut self, callee: Expr) -> Expr {
        self.expect(TokenKind::LParen);
        let (args, punning, end) = self.parse_call_args();
        Expr::Call {
            span: callee.span().merge(end),
            callee: Box::new(callee),
            args,
            punning,
        }
    }

    /// Parse `(args…)` after the opening `(` has already been seen (`is(LParen)`).
    fn parse_arg_list_only(&mut self) -> Vec<Expr> {
        self.expect(TokenKind::LParen);
        let (args, _, _) = self.parse_call_args();
        args
    }

    fn parse_call_args(&mut self) -> (Vec<Expr>, bool, Span) {
        let mut args = Vec::new();
        let mut punning = false;
        while !self.is(TokenKind::RParen) && !self.is(TokenKind::Eof) {
            // Call punning: `foo(.)` or `foo(a, .)` — fill remaining from locals
            if self.is(TokenKind::Dot)
                && matches!(
                    self.peek_kind(1),
                    Some(TokenKind::RParen | TokenKind::Comma) | None
                )
            {
                self.advance();
                punning = true;
                self.eat(TokenKind::Comma);
                continue;
            }
            args.push(self.parse_expr(0));
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        let end = self.expect(TokenKind::RParen).span;
        (args, punning, end)
    }

    fn parse_chan_expr(&mut self) -> Expr {
        let start = self.advance().span;
        self.expect(TokenKind::LBracket);
        let elem_ty = self.parse_type_expr();
        self.expect(TokenKind::RBracket);
        // `chan[T](64)` or bare `chan[T]` (default capacity 64).
        let (capacity, end) = if self.eat(TokenKind::LParen) {
            let capacity = self.parse_expr(0);
            let end = self.expect(TokenKind::RParen).span;
            (capacity, end)
        } else {
            (Expr::Int(64, self.previous_span()), self.previous_span())
        };
        Expr::Chan {
            elem_ty,
            capacity: Box::new(capacity),
            span: start.merge(end),
        }
    }

    /// `{…}` after `base.`, which names a type.
    fn struct_of(&mut self, base: Expr) -> Expr {
        // `models.Stack[i64].Item.{…}`
        if let Expr::Applied { args, expr, span } = base {
            let expr = Box::new(self.struct_of(*expr));
            let span = span.merge(self.previous_span());
            return Expr::Applied { args, expr, span };
        }
        let (module, name) = match &base {
            Expr::Ident(name, _) => (None, Some(*name)),
            Expr::Field { base, field, .. } => match self.type_path(base) {
                Some(module) => (Some(module), Some(*field)),
                None => (None, None),
            },
            Expr::NamedVariant {
                sum, variant, args, ..
            } if args.is_empty() => (Some(*sum), Some(*variant)),
            _ => (None, None),
        };
        if name.is_none() {
            self.report_no_type(base.span());
        }
        let fields = self.parse_brace_fields();
        Expr::StructLit {
            module,
            name,
            fields,
            span: base.span().merge(self.previous_span()),
        }
    }

    fn report_no_type(&mut self, span: Span) {
        self.diagnostics.error_code_help(
            DiagnosticKind::Syntax,
            span,
            super_core::err::E0001,
            "only the name of a module or a type can stand before the fields of a new value",
            "write `Type{…}`, `module.Type{…}` or `Type.Item{…}`",
        );
    }

    /// `models.Stack` as one name, for what stands before `.Item{…}`.
    fn type_path(&mut self, expr: &Expr) -> Option<SymId> {
        let (first, last) = match expr {
            Expr::Ident(name, _) => return Some(*name),
            Expr::Field { base, field, .. } => (self.type_path(base)?, *field),
            Expr::NamedVariant {
                sum, variant, args, ..
            } if args.is_empty() => (*sum, *variant),
            _ => return None,
        };
        let [first, last] = [first, last].map(|name| self.interner.resolve(name));
        let path = format!("{first}.{last}");
        Some(self.interner.intern(&path))
    }

    fn finish_field_or_method(&mut self, base: Expr) -> Expr {
        self.expect(TokenKind::Dot);
        // `Type.{...}` inferred/named struct after path head
        if self.is(TokenKind::LBrace) {
            return self.struct_of(base);
        }
        let field = self.expect_ident();
        let span = base.span().merge(self.previous_span());
        if matches!(base, Expr::Ident(..)) && self.names_applied_type(field) {
            let base = Box::new(base);
            return self.parse_applied(Expr::Field { base, field, span });
        }
        // Duration sugar: `16.ms` / `2.s` / `500.us`
        // A `(` on the next line starts another statement.
        let opens_call = self.is(TokenKind::LParen) && !self.newline_before_current(span);
        if matches!(base, Expr::Int(_, _) | Expr::Float(_, _)) && !opens_call {
            let unit_name = self.word(field);
            if let Some(unit) = match unit_name {
                "ms" => Some(DurationUnit::Ms),
                "us" => Some(DurationUnit::Us),
                "s" => Some(DurationUnit::S),
                _ => None,
            } {
                return Expr::Duration {
                    value: Box::new(base),
                    unit,
                    span,
                };
            }
        }
        // `ecs.World{}` / `http.Response` path then struct lit.
        // `{ 0 - 1 }` and `{ return x }` are blocks, not field lists, and in
        // `if user.active { name }` the brace opens the body.
        let opens_body =
            self.in_block_head && !self.interner.resolve(field).starts_with(char::is_uppercase);
        if self.is(TokenKind::LBrace) && !opens_body && self.looks_like_struct_lit_body() {
            let module = self.type_path(&base);
            if module.is_none() {
                self.report_no_type(base.span());
            }
            let fields = self.parse_brace_fields();
            return Expr::StructLit {
                module,
                name: Some(field),
                fields,
                span: base.span().merge(self.previous_span()),
            };
        }
        // `Status.Paid(…)`, `MwKind.Recover` — sum variant construction.
        // Variants are UpperCamelCase; lowering here keeps UFCS pipelines intact.
        if let Expr::Ident(sum, _) = &base {
            let vname = self.interner.resolve(field);
            if vname.starts_with(|c: char| c.is_ascii_uppercase()) {
                if opens_call {
                    let args = self.parse_arg_list_only();
                    let end = self.previous_span();
                    return Expr::NamedVariant {
                        sum: *sum,
                        variant: field,
                        args,
                        span: base.span().merge(end),
                    };
                }
                return Expr::NamedVariant {
                    sum: *sum,
                    variant: field,
                    args: vec![],
                    span,
                };
            }
        }
        if opens_call {
            // method call → UFCS Call(Field) or Pipeline
            let mut call = self.finish_call(Expr::Field {
                base: Box::new(base),
                field,
                span,
            });
            // Rewrite as Pipeline for clarity when used in chains
            if let Expr::Call {
                callee,
                args,
                punning: _,
                span,
            } = call
            {
                if let Expr::Field { base, field, .. } = *callee {
                    call = Expr::Pipeline {
                        base,
                        method: field,
                        free: None,
                        args,
                        span,
                    };
                } else {
                    call = Expr::Call {
                        callee,
                        args,
                        punning: false,
                        span,
                    };
                }
            }
            call
        } else {
            Expr::Field {
                base: Box::new(base),
                field,
                span,
            }
        }
    }

    fn finish_index(&mut self, base: Expr) -> Expr {
        self.expect(TokenKind::LBracket);
        // Slice shorthand: `msg[lo..hi]` — Pratt already folds `lo..hi` into Range.
        let inner = self.parse_expr(0);
        let end = self.expect(TokenKind::RBracket).span;
        let span = base.span().merge(end);
        if let Expr::Range {
            start,
            end: end_expr,
            ..
        } = inner
        {
            Expr::Slice {
                span,
                base: Box::new(base),
                start,
                end: end_expr,
            }
        } else {
            Expr::Index {
                span,
                base: Box::new(base),
                index: Box::new(inner),
            }
        }
    }

    fn binop_of(&self, kind: TokenKind) -> Option<BinOp> {
        Some(match kind {
            TokenKind::Plus => BinOp::Add,
            TokenKind::Minus => BinOp::Sub,
            TokenKind::Star => BinOp::Mul,
            TokenKind::Slash => BinOp::Div,
            TokenKind::Percent => BinOp::Rem,
            TokenKind::EqEq => BinOp::Eq,
            TokenKind::NotEq => BinOp::Ne,
            TokenKind::Lt => BinOp::Lt,
            TokenKind::LtEq => BinOp::Le,
            TokenKind::Gt => BinOp::Gt,
            TokenKind::GtEq => BinOp::Ge,
            TokenKind::AmpAmp => BinOp::And,
            TokenKind::PipePipe => BinOp::Or,
            TokenKind::Amp => BinOp::BitAnd,
            TokenKind::Pipe => BinOp::BitOr,
            TokenKind::Caret => BinOp::BitXor,
            TokenKind::LessLess => BinOp::Shl,
            TokenKind::GreaterGreater => BinOp::Shr,
            TokenKind::GreaterGreaterGreater => BinOp::UShr,
            _ => return None,
        })
    }

    fn infix_binding_power(&self, op: BinOp) -> (u8, u8) {
        match op {
            BinOp::Or => (3, 4),
            BinOp::And => (5, 6),
            BinOp::BitOr => (7, 8),
            BinOp::BitXor => (9, 10),
            BinOp::BitAnd => (11, 12),
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => (13, 14),
            BinOp::Shl | BinOp::Shr | BinOp::UShr => (15, 16),
            BinOp::Add | BinOp::Sub => (17, 18),
            BinOp::Mul | BinOp::Div | BinOp::Rem => (19, 20),
        }
    }

    fn assign_of(&self, kind: TokenKind) -> Option<(AssignOp, u8, u8)> {
        let combines = match kind {
            TokenKind::Eq => return Some((AssignOp::Assign, 2, 1)),
            TokenKind::PlusEq => BinOp::Add,
            TokenKind::MinusEq => BinOp::Sub,
            TokenKind::StarEq => BinOp::Mul,
            TokenKind::SlashEq => BinOp::Div,
            TokenKind::PercentEq => BinOp::Rem,
            TokenKind::AmpEq => BinOp::BitAnd,
            TokenKind::PipeEq => BinOp::BitOr,
            TokenKind::CaretEq => BinOp::BitXor,
            TokenKind::ShlEq => BinOp::Shl,
            TokenKind::ShrEq => BinOp::Shr,
            TokenKind::UShrEq => BinOp::UShr,
            _ => return None,
        };
        Some((AssignOp::With(combines), 2, 1))
    }

    // --- helpers ---

    /// Does `{` start statements? It starts a record or map when a name or key follows as those
    /// have it (`{a: 1}`, `{a, b}`, `{"k": 1}`, `{[k]: 1}`, `{}`), and statements otherwise.
    fn looks_like_block_expr(&self) -> bool {
        use TokenKind as T;
        if !self.is(T::LBrace) {
            return false;
        }
        if self.at_typed_binding(1) {
            return true;
        }
        match self.peek_kind(1) {
            Some(T::RBrace | T::Eof) | None => false,
            Some(T::Ident) => match self.peek_kind(2) {
                Some(T::Colon | T::RBrace | T::Ident | T::String) => false,
                Some(T::Comma) => self.looks_like_multi_assign_at(1),
                // `{a[0] = 1` against an entry `[k]: v` on the line after `a`.
                Some(T::LBracket) => !self.key_in_brackets_at(2),
                _ => !self.at_field_name(2),
            },
            Some(T::String) => self.peek_kind(2) != Some(T::Colon),
            Some(T::LBracket) => !self.key_in_brackets_at(1),
            _ => !self.at_field_name(1),
        }
    }

    /// `@` before a chain is about every call in it: `@xs.pop().name` reads `name` from what
    /// `@xs.pop()` gives, and `@a.next().next()` moves `a` as well.
    fn marked(at: Span, expr: Expr) -> Expr {
        fn calls(expr: &Expr) -> bool {
            match expr {
                Expr::Pipeline { .. } => true,
                Expr::Field { base, .. } | Expr::Index { base, .. } | Expr::Slice { base, .. } => {
                    calls(base)
                }
                _ => false,
            }
        }
        let mut expr = expr;
        let is_call = matches!(expr, Expr::Pipeline { .. });
        if let Expr::Pipeline { base, .. }
        | Expr::Field { base, .. }
        | Expr::Index { base, .. }
        | Expr::Slice { base, .. } = &mut expr
            && calls(base)
        {
            let inner = std::mem::replace(base.as_mut(), Expr::None(at));
            **base = Self::marked(at, inner);
            if !is_call {
                return expr;
            }
        }
        Expr::Unary {
            op: UnOp::MutRef,
            span: at.merge(expr.span()),
            expr: Box::new(expr),
        }
    }

    /// `[…]:` at `at` tokens from here.
    fn key_in_brackets_at(&self, at: usize) -> bool {
        let mut depth = 0usize;
        for i in at.. {
            match self.peek_kind(i) {
                Some(TokenKind::LBracket) => depth += 1,
                Some(TokenKind::RBracket) if depth == 1 => {
                    return self.peek_kind(i + 1) == Some(TokenKind::Colon);
                }
                Some(TokenKind::RBracket) => depth -= 1,
                Some(TokenKind::Eof) | None => return false,
                _ => {}
            }
        }
        false
    }

    /// `a, b.c, d = …` at `at` tokens from here, against the record `{a, b}`.
    fn looks_like_multi_assign_at(&self, mut at: usize) -> bool {
        while self.peek_kind(at) == Some(TokenKind::Ident) {
            match self.peek_kind(at + 1) {
                Some(TokenKind::Comma) => at += 2,
                Some(TokenKind::Eq | TokenKind::Dot | TokenKind::LBracket) => return true,
                _ => return false,
            }
        }
        false
    }

    /// The place an assignment writes: `@a.n = 1` is `a.n = 1`. A bare name keeps its `@`,
    /// because `@hits += 1` on a `shared` cell is an atomic add. `index` and `err` are variables.
    fn place(&mut self, target: Expr) -> Expr {
        match target {
            Expr::IndexIdent(span) => Expr::Ident(self.interner.intern("index"), span),
            Expr::ErrIdent(span) => Expr::Ident(self.interner.intern("err"), span),
            Expr::Unary {
                op: UnOp::MutRef,
                expr,
                ..
            } if matches!(*expr, Expr::Field { .. } | Expr::Index { .. }) => *expr,
            target => target,
        }
    }

    /// `name:` at `at` tokens from here, where any keyword may be the name, or a plain name.
    fn at_field_name(&self, at: usize) -> bool {
        self.peek_kind(at).is_some_and(|kind| {
            kind == TokenKind::Ident
                || self.at_variable_field(at)
                || Self::is_name_token_kind(kind)
                    && self.peek_kind(at + 1) == Some(TokenKind::Colon)
        })
    }

    /// `port: u16 = 8080`: only a block can begin like this. `{port: value}` has no `=` after what
    /// would be the type.
    fn at_typed_binding(&self, at: usize) -> bool {
        use TokenKind::{Bang, Chan, Code, Colon, Comma, Dot, Eq, Ident, LBracket, Question};
        if !self.peek_kind(at).is_some_and(Self::is_binding_name_kind)
            || self.peek_kind(at + 1) != Some(Colon)
        {
            return false;
        }
        if let Some(end) = self.type_end(self.pos + at + 2, 0) {
            return self.tokens.get(end).map(|t| t.kind) == Some(Eq);
        }
        let mut depth = 0usize;
        for i in at + 2.. {
            match self.peek_kind(i) {
                Some(Eq) => return depth == 0 && i > at + 2,
                Some(LBracket) => depth += 1,
                Some(TokenKind::RBracket) if depth > 0 => depth -= 1,
                Some(Comma) if depth > 0 => {}
                Some(Ident | Dot | Question | Bang | Chan | Code | TokenKind::Type) => {}
                _ => return false,
            }
        }
        false
    }

    /// `type` in `{name, type}`: a keyword that may name a variable gives a field its value too.
    fn at_variable_field(&self, at: usize) -> bool {
        self.peek_kind(at).is_some_and(Self::is_expr_ident_kind)
            && matches!(
                self.peek_kind(at + 1),
                Some(TokenKind::Comma | TokenKind::RBrace)
            )
    }

    /// Distinguish `User{id: 1}` / `n{a, b}` from `for i in 0..n { a, b = 1, 2 }`.
    ///
    /// A bare `Ident {` after a range end is ambiguous: Super allows both value
    /// struct literals with field punning and `for`/`for` bodies. Multi-assign
    /// `a, b = …` must win as a block, not a struct lit.
    fn looks_like_struct_lit_body(&self) -> bool {
        // Current must be `{`; peek inside.
        if !self.is(TokenKind::LBrace) || self.at_typed_binding(1) {
            return false;
        }
        match self.peek_kind(1) {
            Some(TokenKind::RBrace) => true,
            Some(TokenKind::Ident) => match self.peek_kind(2) {
                Some(TokenKind::Colon | TokenKind::RBrace) => true,
                Some(TokenKind::Comma) => self.looks_like_struct_punning_not_multi_assign(),
                _ => false,
            },
            Some(TokenKind::Minus) => true, // -private field
            Some(_) if self.peek_kind(2) == Some(TokenKind::Comma) => {
                self.looks_like_struct_punning_not_multi_assign()
            }
            _ => self.at_field_name(1),
        }
    }

    /// After `{ Ident , …` — true for `{a, b}` / `{a, b: 1}`, false for `{a, b = 1, 2}`.
    fn looks_like_struct_punning_not_multi_assign(&self) -> bool {
        let mut i = 1usize; // first Ident inside `{`
        loop {
            if !self.peek_kind(i).is_some_and(Self::is_expr_ident_kind) {
                return false;
            }
            match self.peek_kind(i + 1) {
                Some(TokenKind::Comma) => {
                    i += 2;
                    continue;
                }
                Some(TokenKind::Colon | TokenKind::RBrace) => return true,
                Some(TokenKind::Eq) => return false, // multi-assign
                _ => return false,
            }
        }
    }

    /// `+Name(` / `+Name=` / `+Name:` / `-name:` look like declarations, not infix ops.
    fn looks_like_decl_prefix(&self) -> bool {
        // A declaration prefix begins a line; `a + f(x)` mid-expression is arithmetic.
        if !self.starts_line() {
            return false;
        }
        match self.current().kind {
            TokenKind::Plus => matches!(
                (self.peek_kind(1), self.peek_kind(2)),
                (
                    Some(TokenKind::Ident),
                    Some(TokenKind::LParen | TokenKind::Eq | TokenKind::Colon)
                )
            ),
            TokenKind::Minus => {
                self.peek_kind(1) == Some(TokenKind::Ident)
                    && self.peek_kind(2) == Some(TokenKind::Colon)
            }
            _ => false,
        }
    }

    /// True when the current token is the first on its source line.
    fn starts_line(&self) -> bool {
        if self.pos == 0 {
            return true;
        }
        self.line_starts.get(self.pos).copied().unwrap_or(true)
    }

    fn current(&self) -> Token {
        self.tokens
            .get(self.pos)
            .copied()
            .unwrap_or(Token::new(TokenKind::Eof, Span::default()))
    }

    fn peek_kind(&self, offset: usize) -> Option<TokenKind> {
        self.tokens.get(self.pos + offset).map(|t| t.kind)
    }

    fn is(&self, kind: TokenKind) -> bool {
        self.current().kind == kind
    }

    /// Contextual word. `as` stays an identifier so it can still be a name.
    fn at_contextual(&self, keyword: ContextualKeyword) -> bool {
        let tok = self.current();
        tok.kind == TokenKind::Ident && tok.sym.is_some_and(|sym| self.is_contextual(sym, keyword))
    }

    fn is_contextual(&self, sym: SymId, keyword: ContextualKeyword) -> bool {
        ContextualKeyword::from_text(self.interner.resolve(sym)) == Some(keyword)
    }

    /// A name as the source spells it, also if a macro says which file it is from.
    fn word(&self, sym: SymId) -> &str {
        let text = self.interner.resolve(sym);
        writer(text).map_or(text, |(word, _)| word)
    }

    fn advance(&mut self) -> Token {
        let t = self.current();
        if t.kind != TokenKind::Eof {
            self.pos += 1;
        }
        t
    }

    fn eat(&mut self, kind: TokenKind) -> bool {
        if self.is(kind) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, kind: TokenKind) -> Token {
        if self.is(kind) {
            self.advance()
        } else {
            self.error_here(format!("expected `{}`", kind.text()));
            Token::new(kind, self.current().span)
        }
    }

    fn expect_ident(&mut self) -> SymId {
        if Self::is_name_token_kind(self.current().kind) {
            let t = self.advance();
            t.sym.unwrap_or_else(|| {
                let text = Self::soft_ident_text(t.kind).unwrap_or("anon");
                self.interner.intern(text)
            })
        } else {
            self.error_here("expected identifier");
            // Always consume one token so recovery cannot spin forever.
            if !self.is(TokenKind::Eof) {
                self.advance();
            }
            self.interner.intern("error")
        }
    }

    /// The field that `{name}` fills, or a text: neither depends on the file it is from.
    fn field_of(&mut self, name: SymId) -> SymId {
        let word = self.word(name).to_owned();
        self.interner.intern(&word)
    }

    fn expect_string_sym(&mut self) -> SymId {
        if self.is(TokenKind::String) {
            let text = self.advance().sym.unwrap();
            self.field_of(text)
        } else {
            self.error_here("expected string");
            self.interner.intern("")
        }
    }

    /// A string literal, with the code in its `{…}` holes parsed. Braces around anything but an
    /// expression (`{"a": 1}`, `{}`) are text, but there may be holes inside: `{"a": {n}}`.
    fn text_literal(&mut self, sym: SymId, span: Span) -> Expr {
        let raw = self.interner.resolve(sym);
        if !raw.contains('{') {
            return Expr::String(sym, span);
        }
        let from = writer(raw).map(|(_, file)| file);
        let raw = self.word(sym).to_owned();
        let sym = self.interner.intern(&raw);
        // Where the text starts in the file, unless a macro made it. The quote at its end has a
        // backslash when the literal stands in a hole itself.
        let base = self
            .span_text(span)
            .and_then(|text| text.strip_prefix('"'))
            .filter(|text| text.starts_with(&raw))
            .map(|_| span.lo.0 + 1);
        if let Some(at) = crate::text::cut_hole(&raw) {
            let place = base.map_or(span, |base| Span {
                lo: BytePos(base + at as u32 - 1),
                ..span
            });
            self.diagnostics.error_help(
                DiagnosticKind::Syntax,
                place,
                "the text ends before the `}` for this `{`",
                "write `\\\"` for quotes in the braces, or `\\{` for a brace that is text",
            );
        }
        let mut parts = Vec::new();
        let mut kept = 0;
        let mut holes = crate::text::braces(&raw);
        holes.reverse();
        while let Some(hole) = holes.pop() {
            let inner = &raw[hole.clone()];
            let Some(code) = self.parse_hole(inner, hole.start as u32, base, from, span) else {
                let within = crate::text::braces(inner).into_iter().rev();
                holes.extend(within.map(|r| r.start + hole.start..r.end + hole.start));
                continue;
            };
            if kept + 1 < hole.start {
                let literal = self.interner.intern(&raw[kept..hole.start - 1]);
                parts.push(Expr::String(literal, span));
            }
            parts.push(code);
            kept = hole.end + 1;
        }
        if parts.is_empty() {
            return Expr::String(sym, span);
        }
        if kept < raw.len() {
            parts.push(Expr::String(self.interner.intern(&raw[kept..]), span));
        }
        Expr::Text(parts, span)
    }

    /// The expression that `inner`, found at `start` in the text of the literal at `span`, holds.
    fn parse_hole(
        &mut self,
        inner: &str,
        start: u32,
        base: Option<u32>,
        from: Option<u32>,
        span: Span,
    ) -> Option<Expr> {
        let (code, offsets) = crate::text::hole_code(inner);
        let mut problems = Diagnostics::new();
        let mut tokens = Lexer::new(&code, self.interner, &mut problems).tokenize();
        if problems.has_errors() {
            return None;
        }
        let mut line_starts = Vec::with_capacity(tokens.len());
        let mut end = 0;
        for token in &mut tokens {
            let (lo, hi) = (token.span.lo.as_usize(), token.span.hi.as_usize());
            line_starts.push(end > 0 && code[end..lo].contains('\n'));
            end = hi;
            if let Some(file) = from {
                token.write_in(file, self.interner);
            }
            token.span = match base {
                Some(base) => Span {
                    lo: BytePos(base + start + offsets[lo]),
                    hi: BytePos(base + start + offsets[hi]),
                    ..span
                },
                // No place of its own: a mark keeps the types of its parts apart.
                None => span.in_copy(start + offsets[lo]),
            };
        }
        let stream = TokenStream {
            tokens,
            line_starts,
        };
        let location = self.location(span);
        let window = (self.source, self.source_base, self.source_file);
        let mut parser =
            Parser::for_expansion(&stream, window, location, self.interner, &mut problems);
        let expr = parser.parse_expression();
        let whole = parser.at_end();
        (whole && !problems.has_errors() && !matches!(expr, Expr::Assign { .. })).then_some(expr)
    }

    fn literal_value(&mut self, raw: SymId) -> SymId {
        let value = crate::text::value(raw, self.interner);
        self.interner.intern(&value)
    }

    fn previous_span(&self) -> Span {
        if self.pos == 0 {
            return Span::default();
        }
        self.tokens[self.pos - 1].span
    }

    /// `invariant(` or `decreases(` after `#`.
    fn claim_after_hash(&self) -> Option<Claim> {
        if !self.is(TokenKind::Ident) || self.peek_kind(1) != Some(TokenKind::LParen) {
            return None;
        }
        Claim::from_name(self.word(self.current().sym?))
    }

    fn looks_like_binding_after_hash(&self) -> bool {
        // After `#`, Ident followed by `=` or `:` is a comptime binding.
        if !self.is(TokenKind::Ident) {
            return false;
        }
        matches!(self.peek_kind(1), Some(TokenKind::Eq | TokenKind::Colon))
    }

    fn parse_hash_expr_after_hash(&mut self, start: Span) -> Expr {
        if self.is(TokenKind::LBrace) {
            let body = self.parse_block();
            return Expr::ComptimeBlock {
                body: body.clone(),
                span: start.merge(body.span),
            };
        }
        if self.is(TokenKind::If) {
            self.advance();
            let cond = self.parse_head_expr();
            let then_block = self.parse_block();
            let else_block = if self.eat(TokenKind::Else) {
                Some(self.parse_block())
            } else {
                None
            };
            return Expr::ComptimeIf {
                cond: Box::new(cond),
                then_block,
                else_block,
                span: start.merge(self.previous_span()),
            };
        }
        if self.is(TokenKind::For) || self.is(TokenKind::Each) {
            self.advance();
            let name = self.expect_ident();
            self.expect(TokenKind::In);
            let iter = self.parse_head_expr();
            let body = self.parse_block();
            return Expr::ComptimeEach {
                name,
                iter: Box::new(iter),
                body,
                span: start.merge(self.previous_span()),
            };
        }
        self.parse_macro_call(start)
    }

    /// Prefix tokens that can start an expression after `panic`.
    /// After `#`: `name(…)`, `name { … }` (outside condition heads), or bare `name`.
    /// Macro expansion decides whether the name is a macro, an intrinsic, or a
    /// compile-time value / function.
    fn parse_macro_call(&mut self, start: Span) -> Expr {
        let name = self.expect_ident();
        let name_span = self.previous_span();
        let delim = if self.is(TokenKind::LParen) && !self.newline_before_current(name_span) {
            MacroDelim::Paren
        } else if self.is(TokenKind::LBrace)
            && !self.in_block_head
            && !self.newline_before_current(name_span)
        {
            MacroDelim::Brace
        } else {
            MacroDelim::Bare
        };
        let input = if delim == MacroDelim::Bare {
            TokenStream::default()
        } else {
            self.collect_delimited()
        };
        let span = start.merge(self.previous_span());
        let (line, column) = self.location(start);
        let text = self.interner.intern(self.span_text(span).unwrap_or(""));
        Expr::MacroCall(Box::new(MacroCall {
            name,
            delim,
            input,
            span,
            line,
            column,
            text,
        }))
    }

    /// Consume a balanced `(…)` / `{…}` / `[…]` group, returning the tokens
    /// strictly inside it. Interpolated-string tokens are kept verbatim.
    fn collect_delimited(&mut self) -> TokenStream {
        let open = self.advance();
        let mut depth = 1usize;
        let mut stream = TokenStream::default();
        loop {
            let tok = self.current();
            match tok.kind {
                TokenKind::Eof => {
                    self.diagnostics.error(
                        DiagnosticKind::Syntax,
                        open.span,
                        "unclosed macro input",
                    );
                    break;
                }
                kind if kind.opens() => depth += 1,
                kind if kind.closes() => {
                    depth -= 1;
                    if depth == 0 {
                        self.advance();
                        break;
                    }
                }
                _ => {}
            }
            let line_start = self.starts_line();
            stream.push(tok, line_start);
            self.advance();
        }
        stream
    }

    /// One-based line and column of `span` in the original source. Inside a
    /// macro expansion every token reports the outermost call site.
    fn location(&self, span: Span) -> (u32, u32) {
        if let Some(location) = self.inherited_location {
            return location;
        }
        let offset = span.lo.0;
        let line = self.newlines.partition_point(|&nl| nl < offset);
        let line_lo = if line == 0 {
            0
        } else {
            self.newlines[line - 1] + 1
        };
        (line as u32 + 1, offset - line_lo + 1)
    }

    /// `#name { (pattern) => { template } … }` — a pattern macro definition.
    /// Called with the cursor on `#` (after an optional `+`).
    fn parse_macro_def(&mut self, exported: bool, docs: SymId) -> MacroDef {
        let start = self.expect(TokenKind::Hash).span;
        let name = self.expect_ident();
        self.expect(TokenKind::LBrace);
        let mut rules = Vec::new();
        while !self.is(TokenKind::RBrace) && !self.is(TokenKind::Eof) {
            let rule_start = self.current().span;
            if !self.is(TokenKind::LParen) {
                self.error_here("expected `(pattern) => { template }` in macro definition");
                self.recover_to_macro_rule();
                continue;
            }
            let pattern = self.collect_delimited();
            self.expect(TokenKind::FatArrow);
            if !self.is(TokenKind::LBrace) {
                self.error_here("expected `{` to start the macro template");
                self.recover_to_macro_rule();
                continue;
            }
            let template = self.collect_delimited();
            rules.push(MacroRule {
                pattern,
                template,
                span: rule_start.merge(self.previous_span()),
            });
            self.eat(TokenKind::Comma);
        }
        self.expect(TokenKind::RBrace);
        if rules.is_empty() {
            self.diagnostics.error(
                DiagnosticKind::Syntax,
                start,
                "macro definition needs at least one `(pattern) => { template }` rule",
            );
        }
        MacroDef {
            exported,
            name,
            rules,
            span: start.merge(self.previous_span()),
            docs,
        }
    }

    fn recover_to_macro_rule(&mut self) {
        while !matches!(
            self.current().kind,
            TokenKind::RBrace | TokenKind::Eof | TokenKind::LParen
        ) {
            self.advance();
        }
        if self.is(TokenKind::LParen) && self.starts_line() {
            return;
        }
        if self.is(TokenKind::LParen) {
            self.advance();
        }
    }

    /// `#name {` followed by `(` on the next line opens a macro definition.
    fn looks_like_macro_def(&self) -> bool {
        self.is(TokenKind::Hash)
            && self.peek_kind(1).is_some_and(Self::is_name_token_kind)
            && self.peek_kind(2) == Some(TokenKind::LBrace)
            && matches!(
                self.peek_kind(3),
                Some(TokenKind::LParen | TokenKind::RBrace)
            )
            && self.tokens.get(self.pos + 1).is_some_and(|tok| {
                tok.sym.is_none_or(|sym| {
                    let name = self.word(sym);
                    !crate::intrinsics::is_attribute_macro(name) && Claim::from_name(name).is_none()
                })
            })
    }

    /// Consume a balanced `{ … }` group without parsing it (error recovery).
    fn skip_braced(&mut self) {
        let mut depth = 0usize;
        while !self.is(TokenKind::Eof) {
            match self.advance().kind {
                kind if kind.opens() => depth += 1,
                kind if kind.closes() => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return;
                    }
                }
                _ => {}
            }
        }
    }

    /// Go on after a declaration in which errors were found. `known` counts the diagnostics from
    /// before it. One mistake tends to confuse everything after it: parsing continues at the next
    /// line that begins at the margin, which is a new declaration, and of the errors before that
    /// only the first on each line stays. Returns where that declaration begins.
    fn recover_after(&mut self, known: usize) -> Option<BytePos> {
        let new = self.diagnostics.iter().skip(known);
        let errors = new.filter(|d| d.severity == Severity::Error);
        let first = errors.map(|d| d.span.lo).min()?;
        let source = self.source;
        let next = self.tokens.iter().position(|token| {
            let at = token.span.lo.as_usize();
            token.kind == TokenKind::Eof
                || token.span.lo > first
                    && source[..at].ends_with('\n')
                    && !matches!(token.kind, TokenKind::RBrace | TokenKind::RParen)
        });
        self.pos = next.unwrap_or(self.tokens.len());
        let end = self.current().span.lo.max(BytePos(first.0 + 1));
        let mut lines = HashSet::new();
        self.diagnostics.retain_after(known, |d| {
            let line = |d: &Diagnostic| source[..d.span.lo.as_usize()].matches('\n').count();
            d.severity != Severity::Error || d.span.lo < end && lines.insert(line(d))
        });
        Some(end)
    }

    fn error_here(&mut self, msg: impl Into<String>) {
        if self.gave_up {
            return;
        }
        let span = self.current().span;
        let snippet = self.span_text(span).unwrap_or("").trim();
        let message = if snippet.is_empty() {
            msg.into()
        } else {
            // Cap snippet so diagnostics stay readable on huge tokens.
            let shown = if snippet.len() > 48 {
                format!("{}…", snippet.chars().take(45).collect::<String>())
            } else {
                snippet.to_owned()
            };
            format!("{} near `{shown}`", msg.into())
        };
        let mut error = Diagnostic::error(DiagnosticKind::Syntax, span, message)
            .with_code(super_core::err::E0001);
        if self.follows_open_hole() {
            error = error.with_help(
                "a quote inside `{…}` ends the string; write `\\\"` there, or give the value a name first",
            );
        }
        self.diagnostics.push(error);
    }

    /// `"{f("x")}"`: does the current token touch a string whose `{` is still open?
    fn follows_open_hole(&self) -> bool {
        let Some(before) = self.pos.checked_sub(1).and_then(|at| self.tokens.get(at)) else {
            return false;
        };
        before.kind == TokenKind::String
            && before.span.hi == self.current().span.lo
            && before
                .sym
                .is_some_and(|raw| crate::text::leaves_brace_open(self.interner.resolve(raw)))
    }
}

pub(crate) fn is_builtin_type(name: &str) -> bool {
    matches!(
        name,
        "_" | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "usize"
            | "isize"
            | "f32"
            | "f64"
            | "bool"
            | "str"
            | "ptr"
    )
}

/// Parse `//#` / `/*#` directive text into a typed attribute.
pub fn parse_meta_directive(text: &str, interner: &mut Interner) -> MetaAttrKind {
    let t = text.trim();
    if t.is_empty() {
        return MetaAttrKind::Unknown;
    }
    if let Some(rest) = t.strip_prefix("unroll(")
        && let Some(end) = rest.find(')')
        && let Ok(n) = rest[..end].trim().parse::<u32>()
    {
        return MetaAttrKind::Unroll(n);
    }
    if t == "simd" {
        return MetaAttrKind::Simd;
    }
    if t == "inline" {
        return MetaAttrKind::Inline;
    }
    if let Some(rest) = t.strip_prefix("cfg(") {
        let predicate = rest.strip_suffix(')').unwrap_or(rest).trim();
        return MetaAttrKind::Cfg(interner.intern(predicate));
    }
    if let Some(rest) = t.strip_prefix("route(") {
        // route("POST", "/orders")
        let inner = rest.trim_end_matches(')');
        let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
        if parts.len() >= 2 {
            let method = parts[0].trim_matches('"');
            let path = parts[1].trim_matches('"');
            return MetaAttrKind::Route {
                method: interner.intern(method),
                path: interner.intern(path),
            };
        }
    }
    // `#get("/tasks")` and the other verbs; `any` answers every method.
    for method in [
        "get", "post", "put", "patch", "delete", "head", "options", "any",
    ] {
        let prefix = format!("{method}(");
        if let Some(rest) = t.strip_prefix(&prefix) {
            let inner = rest.trim_end_matches(')').trim();
            let path = inner.trim_matches('"');
            if !path.is_empty() {
                let verb = if method == "any" { "" } else { method };
                return MetaAttrKind::Route {
                    method: interner.intern(&verb.to_uppercase()),
                    path: interner.intern(path),
                };
            }
        }
    }
    if let Some(rest) = t.strip_prefix("assert_size(") {
        let inner = rest.trim_end_matches(')');
        let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
        if parts.len() >= 2
            && let Ok(bytes) = parts[1].parse::<u32>()
        {
            return MetaAttrKind::AssertSize {
                ty: interner.intern(parts[0]),
                bytes,
            };
        }
    }
    if let Some(rest) = t.strip_prefix("inspect(") {
        let name = rest.trim_end_matches(')').trim();
        return MetaAttrKind::Inspect(interner.intern(name));
    }
    if let Some(rest) = t.strip_prefix("law(") {
        let inner = rest.trim_end_matches(')').trim();
        let desc = inner.trim_matches('"').trim();
        if !desc.is_empty() {
            return MetaAttrKind::Law {
                description: interner.intern(desc),
            };
        }
    }
    if t == "law" {
        return MetaAttrKind::Law {
            description: interner.intern(""),
        };
    }
    if let Some(rest) = t.strip_prefix("proof(") {
        let inner = rest.trim_end_matches(')').trim();
        let law = inner.trim_matches('"').trim();
        if !law.is_empty() {
            return MetaAttrKind::Proof {
                law: interner.intern(law),
            };
        }
    }
    if t == "symmetric" {
        return MetaAttrKind::Symmetric;
    }
    MetaAttrKind::Unknown
}

/// Parse Super integer literals: decimal, `0x`/`0b`/`0o`, and `_` separators. The prefixed forms
/// write the 64 bits themselves, so `0xFFFF_FFFF_FFFF_FFFF` is -1; behind a minus they are the
/// number to take away from 0. `None` if the number is larger.
fn parse_int_literal(text: &str) -> Option<i64> {
    let raw = text.replace('_', "");
    let (negative, written) = match raw.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, raw.as_str()),
    };
    let (digits, radix) = match written.get(..2) {
        Some("0x" | "0X") => (&written[2..], 16),
        Some("0b" | "0B") => (&written[2..], 2),
        Some("0o" | "0O") => (&written[2..], 8),
        _ => return raw.parse().ok(),
    };
    let bits = u64::from_str_radix(digits, radix).ok()?;
    if negative {
        0i64.checked_sub_unsigned(bits)
    } else {
        Some(bits as i64)
    }
}

/// `it >= from && it < to`.
fn within_range(from: Expr, to: Expr) -> Expr {
    let (a, b) = (from.span(), to.span());
    let whole = a.merge(b);
    // Types are kept by position, so each part needs one of its own.
    let mut low = whole;
    low.hi = b.lo;
    let mut high = whole;
    high.lo = a.hi;
    let from = binary(BinOp::Ge, Expr::It(start_of(a)), from, low);
    let to = binary(BinOp::Lt, Expr::It(start_of(b)), to, high);
    binary(BinOp::And, from, to, whole)
}

fn binary(op: BinOp, left: Expr, right: Expr, span: Span) -> Expr {
    Expr::Binary {
        op,
        left: Box::new(left),
        right: Box::new(right),
        span,
    }
}

/// The empty position before `span`.
fn start_of(span: Span) -> Span {
    let mut start = span;
    start.hi = start.lo;
    start
}

fn is_literal(expr: &Expr) -> bool {
    match expr {
        Expr::Int(..) | Expr::Float(..) | Expr::String(..) => true,
        Expr::Unary {
            op: UnOp::Neg,
            expr,
            ..
        } => matches!(**expr, Expr::Int(..) | Expr::Float(..)),
        _ => false,
    }
}

/// Does it say whether the arm fits, as `it > 3` does?
fn is_condition(expr: &Expr) -> bool {
    use BinOp::{Eq, Ge, Gt, Le, Lt, Ne};
    matches!(
        expr,
        Expr::Binary {
            op: Eq | Ne | Lt | Le | Gt | Ge,
            ..
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::Lexer;
    use super_core::Interner;

    fn parse(src: &str) -> (Module, Diagnostics) {
        let mut interner = Interner::new();
        let mut diags = Diagnostics::new();
        let tokens = Lexer::new(src, &mut interner, &mut diags).tokenize();
        let mut parser = Parser::new(&tokens, src, &mut interner, &mut diags);
        let module = parser.parse_module();
        (module, diags)
    }

    #[test]
    fn integers_have_64_bits() {
        assert_eq!(parse_int_literal("-9223372036854775808"), Some(i64::MIN));
        assert_eq!(parse_int_literal("0xFFFF_FFFF_FFFF_FFFF"), Some(-1));
        assert_eq!(parse_int_literal("0b101"), Some(5));
        assert_eq!(parse_int_literal("9223372036854775808"), None);
        let (_, diagnostics) = parse("n = 0x1_0000_0000_0000_0000");
        assert!(diagnostics.has_errors());
    }

    #[test]
    fn parses_callable_type_signature() {
        let (module, diagnostics) = parse("register(handler: Fn[Request, Response]) : i64 => 1");
        assert!(!diagnostics.has_errors(), "{:?}", diagnostics.into_vec());
        let Item::Function(function) = &module.items[0] else {
            panic!("expected function");
        };
        let TypeExpr::Apply { args, .. } = &function.params[0].ty else {
            panic!("expected applied parameter type");
        };
        assert_eq!(args.len(), 2);
        assert!(args.iter().all(|arg| matches!(arg, TypeExpr::Named(..))));
    }

    #[test]
    fn parses_import_aliases() {
        let src = "use std.gui as App\nuse std.gui.{Gui as Desk, Node}\n";
        let mut interner = Interner::new();
        let mut diags = Diagnostics::new();
        let tokens = Lexer::new(src, &mut interner, &mut diags).tokenize();
        let mut parser = Parser::new(&tokens, src, &mut interner, &mut diags);
        let module = parser.parse_module();
        assert!(!diags.has_errors(), "{:?}", diags.into_vec());
        let Item::Use(module_alias) = &module.items[0] else {
            panic!("module alias");
        };
        assert_eq!(interner.resolve(module_alias.alias.expect("alias")), "App");
        let Item::Use(renamed) = &module.items[1] else {
            panic!("rename");
        };
        assert_eq!(interner.resolve(renamed.renames[0].0), "Gui");
        assert_eq!(interner.resolve(renamed.renames[0].1), "Desk");
        assert!(renamed.renames.len() == 1);
    }

    #[test]
    fn parses_braced_sibling_module_import() {
        let src = "use std.data.{column, frame, plan}\n";
        let mut interner = Interner::new();
        let mut diags = Diagnostics::new();
        let tokens = Lexer::new(src, &mut interner, &mut diags).tokenize();
        let mut parser = Parser::new(&tokens, src, &mut interner, &mut diags);
        let module = parser.parse_module();
        assert!(!diags.has_errors(), "{:?}", diags.into_vec());
        let Item::Use(u) = &module.items[0] else {
            panic!("use");
        };
        assert_eq!(u.path.len(), 2);
        assert_eq!(interner.resolve(u.path[0]), "std");
        assert_eq!(interner.resolve(u.path[1]), "data");
        let sels = u.selectors.as_ref().expect("selectors");
        assert_eq!(sels.len(), 3);
        assert_eq!(interner.resolve(sels[0]), "column");
        assert_eq!(interner.resolve(sels[1]), "frame");
        assert_eq!(interner.resolve(sels[2]), "plan");
    }

    #[test]
    fn parses_inline_trait_declaration() {
        let src = r#"
+Widget = trait {
    +paint(self) : str
    +hit(self, x: i64, y: i64) : bool
}
+Badge: Widget = {
    label: str = ""
    +paint(self) : str => self.label
    +hit(self, x: i64, y: i64) : bool => x == y
}
"#;
        let mut interner = Interner::new();
        let mut diags = Diagnostics::new();
        let tokens = Lexer::new(src, &mut interner, &mut diags).tokenize();
        let mut parser = Parser::new(&tokens, src, &mut interner, &mut diags);
        let module = parser.parse_module();
        assert!(!diags.has_errors(), "{:?}", diags.into_vec());
        let Item::Trait(tr) = &module.items[0] else {
            panic!("trait");
        };
        assert_eq!(interner.resolve(tr.name), "Widget");
        assert_eq!(tr.methods.len(), 2);
        let Item::Struct(badge) = &module.items[1] else {
            panic!("badge");
        };
        assert_eq!(interner.resolve(badge.traits[0]), "Widget");
        assert_eq!(badge.methods.len(), 2);
    }

    #[test]
    fn parses_bindings() {
        let (m, d) = parse("+TaxRate = 0.14\nhost = \"localhost\"\nport: u16 = 8080");
        assert!(!d.has_errors(), "{:?}", d.into_vec());
        assert_eq!(m.items.len(), 3);
    }

    #[test]
    fn parses_struct_and_sum() {
        let (m, d) = parse(
            r#"
+User = {
    id: i64
    name: str
    balance: f64 = 0.0
    -secret_token: str = "internal"
}
Status = {
    Pending
    Paid(amount: f64)
    Failed(reason: str)
}
"#,
        );
        assert!(!d.has_errors(), "{:?}", d.into_vec());
        assert!(matches!(m.items[0], Item::Struct(_)));
        assert!(matches!(m.items[1], Item::Sum(_)));
    }

    #[test]
    fn parses_named_variant_construction() {
        let (m, d) = parse(
            r#"
Status = {
    Pending
    Paid(amount: f64)
}
+main() {
    a = Status.Pending
    b = Status.Paid(49.95)
}
"#,
        );
        assert!(!d.has_errors(), "{:?}", d.into_vec());
        let Item::Function(f) = &m.items[1] else {
            panic!("expected function");
        };
        let FnBody::Block(body) = &f.body else {
            panic!("expected block");
        };
        let Stmt::Binding(a) = &body.stmts[0] else {
            panic!("expected binding a");
        };
        assert!(
            matches!(&a.value, Expr::NamedVariant { args, .. } if args.is_empty()),
            "Pending should be NamedVariant: {:?}",
            a.value
        );
        let Stmt::Binding(b) = &body.stmts[1] else {
            panic!("expected binding b");
        };
        assert!(
            matches!(&b.value, Expr::NamedVariant { args, .. } if args.len() == 1),
            "Paid(...) should be NamedVariant: {:?}",
            b.value
        );
    }

    #[test]
    fn parses_sum_with_methods() {
        let (m, d, interner) = parse_with_interner(
            r#"
Status = {
    Pending
    Paid(amount: f64)
    is_ok(@self) : bool {
        true
    }
}
"#,
        );
        assert!(!d.has_errors(), "{:?}", d.into_vec());
        let Item::Sum(s) = &m.items[0] else {
            panic!("expected sum");
        };
        assert_eq!(s.variants.len(), 2);
        assert_eq!(s.methods.len(), 1);
        assert_eq!(interner.resolve(s.methods[0].name), "is_ok");
    }

    #[test]
    fn parses_select_multiplex() {
        let (m, d, _) = parse_with_interner(
            r#"
+main() {
    ch = chan[i64](1)
    select {
        ch.recv() => 1
        after 1 => 0
        else => -1
    }
}
"#,
        );
        assert!(!d.has_errors(), "{:?}", d.into_vec());
        let Item::Function(f) = &m.items[0] else {
            panic!("expected function");
        };
        let FnBody::Block(body) = &f.body else {
            panic!("expected block");
        };
        let Stmt::When { subjects, arms, .. } = &body.stmts[1] else {
            panic!("expected select→When, got {:?}", body.stmts[1]);
        };
        assert!(subjects.is_empty(), "select must be subject-less");
        assert_eq!(arms.len(), 3);
        assert!(matches!(arms[1].pattern, WhenPattern::After(_)));
        assert!(matches!(arms[2].pattern, WhenPattern::Else));
    }

    #[test]
    fn select_requires_brace() {
        let (_m, d) = parse("+main() { select 1 }");
        assert!(
            d.has_errors(),
            "select with a subject must be a syntax error"
        );
    }

    #[test]
    fn legacy_when_multiplex_still_parses() {
        let (m, d) = parse(
            r#"
+main() {
    when {
        after 1 => 0
        else => 1
    }
}
"#,
        );
        assert!(!d.has_errors(), "{:?}", d.into_vec());
        let Item::Function(f) = &m.items[0] else {
            panic!("expected function");
        };
        let FnBody::Block(body) = &f.body else {
            panic!("expected block");
        };
        let Stmt::When { subjects, .. } = &body.stmts[0] else {
            panic!("expected when multiplex");
        };
        assert!(subjects.is_empty());
    }

    #[test]
    fn parses_when_variant_bind() {
        let (m, d, interner) = parse_with_interner(
            r#"
Status = {
    Pending
    Paid(amount: f64)
}
+main() {
    s = Status.Paid(1.0)
    when s {
        Status.Paid { amount } => amount
        Status.Failed { reason: r } => 0.0
        else => 0.0
    }
}
"#,
        );
        assert!(!d.has_errors(), "{:?}", d.into_vec());
        let Item::Function(f) = &m.items[1] else {
            panic!("expected function");
        };
        let FnBody::Block(body) = &f.body else {
            panic!("expected block");
        };
        let Stmt::When { arms, .. } = &body.stmts[1] else {
            panic!("expected when, got {:?}", body.stmts[1]);
        };
        assert!(matches!(
            &arms[0].pattern,
            WhenPattern::VariantBind { fields, .. } if fields.len() == 1
                && interner.resolve(fields[0].0) == "amount"
                && interner.resolve(fields[0].1) == "amount"
        ));
        assert!(matches!(
            &arms[1].pattern,
            WhenPattern::VariantBind { fields, .. } if fields.len() == 1
                && interner.resolve(fields[0].0) == "reason"
                && interner.resolve(fields[0].1) == "r"
        ));
    }

    #[test]
    fn parses_function_and_ufcs() {
        let (m, d) = parse(
            r#"
+add_tax(amount: f64)  => amount * (1.0 + TaxRate)
+discount(@target: User, percent: f64) : f64 {
    cut = target.balance * (percent / 100.0)
    target.balance -= cut
    return target.balance
}
"#,
        );
        assert!(!d.has_errors(), "{:?}", d.into_vec());
        assert_eq!(m.items.len(), 2);
    }

    #[test]
    fn parses_panic_and_macro_calls() {
        let (m, d) = parse(
            r#"
main() {
    panic
    panic "boom"
    #todo
    #todo("later")
    #unimplemented
    #unreachable("nope")
    #assert(1 == 1)
    #assert(true, "ok")
    x = #dbg(1 + 2)
}
"#,
        );
        assert!(!d.has_errors(), "{:?}", d.into_vec());
        let Item::Function(f) = &m.items[0] else {
            panic!("expected function");
        };
        let FnBody::Block(body) = &f.body else {
            panic!("expected block");
        };
        assert!(
            matches!(body.stmts[0], Stmt::Panic(None, _)),
            "bare panic: {:?}",
            body.stmts[0]
        );
        assert!(
            matches!(body.stmts[1], Stmt::Panic(Some(_), _)),
            "panic msg: {:?}",
            body.stmts[1]
        );
        let Stmt::Expr(Expr::MacroCall(todo)) = &body.stmts[2] else {
            panic!("#todo: {:?}", body.stmts[2]);
        };
        assert_eq!(todo.delim, MacroDelim::Bare);
        assert!(todo.input.is_empty());
        let Stmt::Expr(Expr::MacroCall(assert)) = &body.stmts[6] else {
            panic!("#assert: {:?}", body.stmts[6]);
        };
        assert_eq!(assert.delim, MacroDelim::Paren);
        assert_eq!(assert.input.len(), 3);
        assert_eq!((assert.line, assert.column), (9, 5));
        assert!(
            matches!(
                body.stmts.last(),
                Some(Stmt::Binding(Binding {
                    value: Expr::MacroCall(_),
                    ..
                }))
            ),
            "#dbg binding: {:?}",
            body.stmts.last()
        );
    }

    #[test]
    fn parses_symmetric_attr() {
        let (m, d) = parse(
            r#"
#symmetric
+add(a: i64, b: f64) : f64 => a.to_float() + b
"#,
        );
        assert!(!d.has_errors(), "{:?}", d.into_vec());
        let Item::Function(f) = &m.items[0] else {
            panic!("expected symmetric fn");
        };
        assert!(f.is_symmetric(), "expected #symmetric on first fn");
    }

    #[test]
    fn parses_tuple_when() {
        let (m, d) = parse(
            r#"
+dispatch(x: i64, y: i64) : i64 {
    when (x, y) {
        (0, 0) => 0
        (1, _) => 1
        else => 2
    }
}
"#,
        );
        assert!(!d.has_errors(), "{:?}", d.into_vec());
        let Item::Function(g) = &m.items[0] else {
            panic!("expected dispatch fn");
        };
        let FnBody::Block(body) = &g.body else {
            panic!("expected block");
        };
        let Stmt::When { subjects, arms, .. } = &body.stmts[0] else {
            panic!("expected when, got {:?}", body.stmts[0]);
        };
        assert_eq!(subjects.len(), 2);
        assert_eq!(arms.len(), 3);
        assert!(matches!(&arms[0].pattern, WhenPattern::Tuple { elems, .. } if elems.len() == 2));
        assert!(matches!(&arms[1].pattern, WhenPattern::Tuple { elems, .. } if elems.len() == 2));
        assert!(matches!(arms[2].pattern, WhenPattern::Else));
    }

    #[test]
    fn parses_law_and_proof_attrs() {
        let (m, d) = parse(
            r#"
#law("add is commutative")
add_comm(a: i64, b: i64) {
    #assert(a + b == b + a)
}

#proof(add_comm)
prove_add_comm(a: i64, b: i64) {
    #assert(a + b == b + a)
}
"#,
        );
        assert!(!d.has_errors(), "{:?}", d.into_vec());
        assert!(matches!(&m.items[0], Item::Function(f) if f.is_law()));
        assert!(matches!(&m.items[1], Item::Function(f) if f.is_proof()));
        if let Item::Function(f) = &m.items[0] {
            let desc = f.law_description().expect("law desc");
            // description is interned — resolve via a fresh interner path is awkward here;
            // presence of Law attr is enough alongside is_law().
            let _ = desc;
        }
    }

    #[test]
    fn parses_lambda_and_route_attrs() {
        let (m, d) = parse(
            r#"
#get("/tasks")
list_tasks(req: i64) : i64 => req

#post("/login")
login = |req: i64| : i64 => req

double = |x: i64| => x * 2
"#,
        );
        assert!(!d.has_errors(), "{:?}", d.into_vec());
        assert!(matches!(&m.items[0], Item::Function(f) if {
            f.attrs.iter().any(|a| matches!(&a.kind, MetaAttrKind::Route { .. }))
        }));
        assert!(matches!(&m.items[1], Item::Binding(b) if {
            matches!(&b.value, Expr::Lambda { .. })
                && b.attrs.iter().any(|a| matches!(&a.kind, MetaAttrKind::Route { .. }))
        }));
        assert!(matches!(&m.items[2], Item::Binding(b) if matches!(&b.value, Expr::Lambda { .. })));
    }

    #[test]
    fn parses_test_block() {
        let (m, d) = parse(
            r#"
test "discount reduces balance accurately" {
    assert_eq(1, 1)
}
"#,
        );
        assert!(!d.has_errors(), "{:?}", d.into_vec());
        assert!(matches!(m.items[0], Item::Test(_)));
    }

    #[test]
    fn parses_comptime_and_meta() {
        let (m, d) = parse(
            r#"
//# unroll(4)
#N = 4
#TABLE = #for i in 0..4 { i }
#Target = #goal_type
f(x: i64)  => '{ x + 1 }
g(y: i64)  => ${ f(y) }
"#,
        );
        assert!(!d.has_errors(), "{:?}", d.into_vec());
        assert!(
            m.items
                .iter()
                .any(|i| matches!(i, Item::Binding(Binding { comptime: true, .. })))
        );
    }

    #[test]
    fn parses_exported_comptime_bindings_and_functions() {
        let (m, d) = parse(
            r#"
+#WIDTH = 8
+#make_add(#n: i64, x: i64) : i64 => x + #n
"#,
        );
        assert!(!d.has_errors(), "{:?}", d.into_vec());
        assert!(m.items.iter().any(|i| matches!(
            i,
            Item::Binding(Binding {
                exported: true,
                comptime: true,
                ..
            })
        )));
        assert!(
            m.items
                .iter()
                .any(|i| matches!(i, Item::Function(Function { exported: true, .. })))
        );
    }

    #[test]
    fn parses_hash_meta_attrs_without_comment() {
        let (m, d) = parse(
            r#"
#inline
+hot(x: f64) : f64 {
    #simd
    #unroll(4)
    for 0..4 { x += 1.0 }
    x
}
"#,
        );
        assert!(!d.has_errors(), "{:?}", d.into_vec());
        let Item::Function(f) = &m.items[0] else {
            panic!("expected function");
        };
        assert!(matches!(f.attrs[0].kind, MetaAttrKind::Inline));
        let FnBody::Block(body) = &f.body else {
            panic!("expected a block");
        };
        let Stmt::Each { attrs, .. } = &body.stmts[0] else {
            panic!("expected a loop");
        };
        assert_eq!(attrs.len(), 2);
    }

    #[test]
    fn an_attribute_that_means_nothing_is_an_error() {
        for source in [
            "#simd\nf() {}",
            "#unroll(many)\nf() {}",
            "f() {\n#inline\nx = 1\n}",
            "#inline\nUser = { id: i64 }",
            "//# colour(red)\nf() {}",
        ] {
            assert!(parse(source).1.has_errors(), "{source}");
        }
    }

    #[test]
    fn parses_multi_assign_inside_for_range_ident() {
        // Regression: `0..n { a, b = … }` must not parse `n{ a, b = … }` as a struct lit.
        let (m, d) = parse(
            r#"
+main() {
    n = 3
    for i in 0..n {
        for j in 0..n {
            ax, ay = 0.0, 0.0
            ax += 1.0
            ay += 1.0
        }
    }
}
"#,
        );
        assert!(!d.has_errors(), "{:?}", d.into_vec());
        assert!(!m.items.is_empty());
    }

    #[test]
    fn range_span_covers_full_call_rhs() {
        // Site highlighter regression twin: AST span for `0..len(xs)` / `0..foo(bar.baz)`
        // must cover the entire range expression, not stop at a short ident.
        let src = r#"
+main() {
    for 0..len(xs) { }
    for 0..foo(bar.baz) { }
}
"#;
        let (m, d) = parse(src);
        assert!(!d.has_errors(), "{:?}", d.into_vec());
        let Item::Function(f) = &m.items[0] else {
            panic!("expected function");
        };
        let FnBody::Block(body) = &f.body else {
            panic!("expected block body");
        };
        let mut ranges = Vec::new();
        for stmt in &body.stmts {
            let Stmt::Each { iter, .. } = stmt else {
                continue;
            };
            if let Expr::Range { span, .. } = iter {
                ranges.push(&src[span.lo.as_usize()..span.hi.as_usize()]);
            }
        }
        assert_eq!(
            ranges,
            vec!["0..len(xs)", "0..foo(bar.baz)"],
            "range spans truncated: {ranges:?}"
        );
    }

    #[test]
    fn parses_module_multi_binding_with_per_name_export() {
        let (m, d, interner) = parse_with_interner(
            r#"
+tasks, +next_id, name = [], 1, "Ahmad"
+a: i64, b: str = 7, "x"
"#,
        );
        assert!(!d.has_errors(), "{:?}", d.into_vec());
        let bindings: Vec<_> = m
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Binding(b) => Some(b),
                _ => None,
            })
            .collect();
        assert_eq!(
            bindings.len(),
            5,
            "expected 5 bindings, got {}",
            bindings.len()
        );
        assert!(bindings[0].exported);
        assert_eq!(interner.resolve(bindings[0].name), "tasks");
        assert!(bindings[1].exported);
        assert_eq!(interner.resolve(bindings[1].name), "next_id");
        assert!(!bindings[2].exported);
        assert_eq!(interner.resolve(bindings[2].name), "name");
        assert!(bindings[3].exported && bindings[3].ty.is_some());
        assert!(!bindings[4].exported && bindings[4].ty.is_some());
    }

    fn parse_with_interner(src: &str) -> (Module, Diagnostics, Interner) {
        let mut interner = Interner::new();
        let mut diags = Diagnostics::new();
        let tokens = Lexer::new(src, &mut interner, &mut diags).tokenize();
        let mut parser = Parser::new(&tokens, src, &mut interner, &mut diags);
        let module = parser.parse_module();
        (module, diags, interner)
    }

    #[test]
    fn sum_is_ordinary_ident_not_reduction_keyword() {
        let (m, d, interner) = parse_with_interner("sum = 1\n");
        assert!(!d.has_errors(), "{:?}", d.into_vec());
        let Item::Binding(b) = &m.items[0] else {
            panic!("expected binding");
        };
        assert_eq!(interner.resolve(b.name), "sum");
        assert!(matches!(b.value, Expr::Int(1, _)));

        let (m, d, interner) =
            parse_with_interner("+main() {\n    rows = [1, 2, 3]\n    total = rows.sum()\n}\n");
        assert!(!d.has_errors(), "{:?}", d.into_vec());
        let Item::Function(f) = &m.items[0] else {
            panic!("expected main");
        };
        let FnBody::Block(body) = &f.body else {
            panic!("expected block body");
        };
        let Stmt::Binding(total) = &body.stmts[1] else {
            panic!("expected total binding");
        };
        assert_eq!(interner.resolve(total.name), "total");
        let Expr::Pipeline {
            base, method, args, ..
        } = &total.value
        else {
            panic!("expected rows.sum() as Pipeline, got {:?}", total.value);
        };
        assert!(args.is_empty());
        assert_eq!(interner.resolve(*method), "sum");
        assert!(matches!(base.as_ref(), Expr::Ident(name, _) if interner.resolve(*name) == "rows"));

        let (_m, d, _) = parse_with_interner("+main() { sum for rows }\n");
        assert!(
            d.has_errors(),
            "sum for rows must not parse as keyword reduction; expected parse errors, got {:?}",
            d.into_vec()
        );
    }

    #[test]
    fn ufcs_chain_parses_as_left_nested_pipelines() {
        let (m, d) = parse("+x() => 49.0.sqrt().floor().to_int()\n");
        assert!(!d.has_errors(), "{:?}", d.into_vec());
        let Item::Function(f) = &m.items[0] else {
            panic!("expected function")
        };
        // Each stage's result is the next receiver: to_int(floor(sqrt(49.0))).
        let mut depth = 0;
        let mut cur = match &f.body {
            FnBody::Expr(e) => e,
            other => panic!("unexpected body {other:?}"),
        };
        while let Expr::Pipeline { base, args, .. } = cur {
            assert!(args.is_empty());
            depth += 1;
            cur = base;
        }
        assert_eq!(depth, 3);
        assert!(matches!(cur, Expr::Float(..)));
    }

    #[test]
    fn doc_comments_attach_to_the_next_declaration() {
        let src = "\
//! JSON helpers.\n\
/// Adds tax.\n\
+add(amount: f64) => amount\n\
+User = {\n\
    //! A person.\n\
    /// Identifier.\n\
    id: i64\n\
    /// Apply a percent cut.\n\
    discount(@self, percent: f64) : f64 => percent\n\
}\n\
/**\n\
 * Payment state.\n\
 */\n\
Status = {\n\
    /// Waiting.\n\
    Pending\n\
    Paid(amount: f64)\n\
}\n\
+main() {\n\
    /// scratch total\n\
    total = 1\n\
}\n\
";
        let mut interner = Interner::new();
        let mut diags = Diagnostics::new();
        let tokens = Lexer::new(src, &mut interner, &mut diags).tokenize();
        let mut parser = Parser::new(&tokens, src, &mut interner, &mut diags);
        let module = parser.parse_module();
        assert!(!diags.has_errors(), "{:?}", diags.into_vec());
        assert_eq!(interner.resolve(module.docs), "JSON helpers.");
        let Item::Function(add) = &module.items[0] else {
            panic!("expected add");
        };
        assert_eq!(interner.resolve(add.docs), "Adds tax.");
        let Item::Struct(user) = &module.items[1] else {
            panic!("expected User");
        };
        assert_eq!(interner.resolve(user.docs), "A person.");
        assert_eq!(interner.resolve(user.fields[0].docs), "Identifier.");
        assert_eq!(
            interner.resolve(user.methods[0].docs),
            "Apply a percent cut."
        );
        let Item::Sum(status) = &module.items[2] else {
            panic!("expected Status");
        };
        assert_eq!(interner.resolve(status.docs), "Payment state.");
        assert_eq!(interner.resolve(status.variants[0].docs), "Waiting.");
        let Item::Function(main) = &module.items[3] else {
            panic!("expected main");
        };
        let FnBody::Block(body) = &main.body else {
            panic!("expected block");
        };
        let Stmt::Binding(total) = &body.stmts[0] else {
            panic!("expected binding, got {:?}", body.stmts[0]);
        };
        assert_eq!(interner.resolve(total.docs), "scratch total");
    }

    #[test]
    fn nested_call_and_ufcs_chain_both_parse() {
        let (_m, d) = parse(
            "+a() => to_int(floor(sqrt(49.0)))\n+b() => 49.0.sqrt().floor().to_int()\n+c(s: str) => s.byte_len().to_float()\n",
        );
        assert!(!d.has_errors(), "{:?}", d.into_vec());
    }

    #[test]
    fn lowercase_name_before_body_brace_is_not_a_struct_literal() {
        let (module, diagnostics) = parse(
            "mx(a: i64, b: i64) : i64 => if a > b { a } else { b }\nmk(v: i64) : P {\n    if v > 0 { return P{v} }\n    P{v: 0}\n}\n",
        );
        assert!(!diagnostics.has_errors(), "{:?}", diagnostics.into_vec());
        let Item::Function(function) = &module.items[0] else {
            panic!("expected function");
        };
        let FnBody::Expr(Expr::If { cond, .. }) = &function.body else {
            panic!("expected if expression, got {:?}", function.body);
        };
        assert!(
            matches!(cond.as_ref(), Expr::Binary { right, .. } if matches!(right.as_ref(), Expr::Ident(..)))
        );
    }

    #[test]
    fn assert_and_routes_are_ordinary_names() {
        let (module, diagnostics) = parse(
            r#"
test "plain names" {
    routes = [1, 2]
    assert(len(routes) == 2)
    #assert(len(routes) == 2)
}
"#,
        );
        assert!(!diagnostics.has_errors(), "{:?}", diagnostics.into_vec());
        let Item::Test(test) = &module.items[0] else {
            panic!("expected test");
        };
        assert!(matches!(test.body.stmts[0], Stmt::Binding(..)));
        assert!(matches!(
            &test.body.stmts[1],
            Stmt::Expr(Expr::Call { callee, .. }) if matches!(callee.as_ref(), Expr::Ident(..))
        ));
        assert!(matches!(
            &test.body.stmts[2],
            Stmt::Expr(Expr::MacroCall(_))
        ));
    }

    #[test]
    fn name_followed_by_brace_points_to_the_macro_form() {
        let (module, diagnostics) = parse(
            r#"
+main() {
    app = routes {
        get "/x" { ok(1) }
        post "/y" |req| { ok(2) }
    }
    print(app)
}
"#,
        );
        let errors = diagnostics.into_vec();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(
            errors[0].help.as_deref(),
            Some("to invoke a block macro write `#routes { … }`")
        );
        let Item::Function(Function {
            body: FnBody::Block(body),
            ..
        }) = &module.items[0]
        else {
            panic!("expected a block function");
        };
        assert_eq!(body.stmts.len(), 2, "recovery resumes after the braces");
    }

    #[test]
    fn names_before_block_bodies_are_not_flagged() {
        let (_, diagnostics) = parse(
            r#"
+main() {
    xs = [1, 2]
    ok = true
    for xs { print(it) }
    if ok { print(1) }
    while ok { break }
    when ok { else => print(2) }
}
"#,
        );
        assert!(!diagnostics.has_errors(), "{:?}", diagnostics.into_vec());
    }

    #[test]
    fn soft_keyword_methods_fields_and_ufcs_parse() {
        // Regression: `after`/`use`/`get`/`type`/… are statement keywords but must
        // remain valid method, field, and UFCS names (HTTP App fluent API).
        let src = r#"
+App = {
    routes: i64 = 0
    after_count: i64 = 0
    use(@self, kind: i64) : App {
        self.routes += kind
        self
    }
    get(@self, path: str) : App => self
    post(@self, path: str) : App => self
    put(@self, path: str) : App => self
    delete(@self, path: str) : App => self
    type(@self) : i64 => 1
    after(@self, req: i64, res: i64) : i64 {
        self.after_count += 1
        res
    }
    match(self, path: str) : i64 => 0
}
+dispatch(@app: App, req: i64) : i64 {
    _ = @app.use(1).get("/").post("/").put("/").delete("/")
    app.after(req, 200)
}
"#;
        let mut interner = Interner::new();
        let mut diags = Diagnostics::new();
        let tokens = Lexer::new(src, &mut interner, &mut diags).tokenize();
        let mut parser = Parser::new(&tokens, src, &mut interner, &mut diags);
        let module = parser.parse_module();
        assert!(!diags.has_errors(), "{:?}", diags.into_vec());
        let Item::Struct(app) = &module.items[0] else {
            panic!("expected App struct");
        };
        let names: Vec<&str> = app
            .methods
            .iter()
            .map(|m| interner.resolve(m.name))
            .collect();
        assert_eq!(
            names,
            [
                "use", "get", "post", "put", "delete", "type", "after", "match"
            ]
        );
        assert_eq!(module.items.len(), 2);
    }

    #[test]
    fn get_is_contextual_for_instances_types_and_chains() {
        let (module, diagnostics) = parse(
            r#"
+probe(x: i64) {
    a = x.get("key")
    app_get = App.get
    map_get = Map.get
    chained = x.get("/a", 1).post("/b", 2)
}
"#,
        );
        assert!(!diagnostics.has_errors(), "{:?}", diagnostics.into_vec());
        let Item::Function(function) = &module.items[0] else {
            panic!("expected function");
        };
        let FnBody::Block(body) = &function.body else {
            panic!("expected block");
        };
        assert_eq!(body.stmts.len(), 4);
        for statement in [&body.stmts[0], &body.stmts[3]] {
            assert!(matches!(
                statement,
                Stmt::Binding(Binding {
                    value: Expr::Pipeline { .. },
                    ..
                })
            ));
        }
        for statement in [&body.stmts[1], &body.stmts[2]] {
            assert!(matches!(
                statement,
                Stmt::Binding(Binding {
                    value: Expr::Field { .. },
                    ..
                })
            ));
        }
    }

    #[test]
    fn soft_keyword_binding_and_scope_stmt_are_contextual() {
        // `scope = …` is a binding; `scope { … }` remains the concurrency statement.
        let (m, d) = parse(
            r#"
+check(scopes: _, idx: i64) : bool {
    scope = scopes[idx]
    if scope == "" { return true }
    false
}
+region() {
    scope {
        x = 1
    }
}
"#,
        );
        assert!(!d.has_errors(), "{:?}", d.into_vec());
        assert_eq!(m.items.len(), 2);
    }

    #[test]
    fn exported_type_methods_are_public_by_default_minus_hides() {
        // Leading field forces struct (not sum) body classification.
        let (m, d) = parse(
            "+T = {\n  x: i64 = 0\n  pub_m(self) : i64 => 1\n  +also_pub(self) : i64 => 2\n  -hidden(self) : i64 => 3\n}\n",
        );
        assert!(!d.has_errors(), "{:?}", d.into_vec());
        let Item::Struct(s) = &m.items[0] else {
            panic!("expected struct");
        };
        assert!(s.exported);
        assert_eq!(s.methods.len(), 3);
        assert!(s.methods[0].exported, "bare method should be public");
        assert!(s.methods[1].exported, "redundant +method should be public");
        assert!(!s.methods[2].exported, "-method should be file-private");
    }

    #[test]
    fn stdlib_sources_parse_with_docs() {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.extension().and_then(|ext| ext.to_str()) == Some("sr") {
                    out.push(path);
                }
            }
        }
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../stdlib");
        let mut files = Vec::new();
        walk(&root, &mut files);
        assert!(
            files.len() > 50,
            "expected the stdlib tree at {}",
            root.display()
        );
        let mut failed = Vec::new();
        for path in &files {
            let src = std::fs::read_to_string(path).unwrap();
            let (_module, diags) = parse(&src);
            if diags.has_errors() {
                failed.push(format!("{}: {:?}", path.display(), diags.into_vec()));
            }
        }
        assert!(
            failed.is_empty(),
            "stdlib failed to parse:\n{}",
            failed.join("\n")
        );
    }
}
