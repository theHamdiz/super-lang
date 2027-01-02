//! Pattern macros.
//!
//! A macro is declared in Super source and lives in the `#` namespace:
//!
//! ```text
//! +#name {
//!     (pattern) => { template }
//!     …
//! }
//! ```
//!
//! It is invoked as `#name(…)`, `#name { … }`, or bare `#name`. Expansion runs
//! right after parsing (and module merging), before names are looked up, so every
//! later pass sees ordinary AST.
//!
//! * **Patterns** are token sequences with fragments `$x:kind` and repetitions
//!   `$( … ) sep? op` (`op` is `*`, `+`, or `?`). Rules are tried in order; the
//!   first whose pattern consumes the whole input wins. Repetitions are greedy
//!   and never backtrack.
//! * **Templates** substitute fragments (`$x`) and repeat `$( … )` groups once per
//!   captured iteration. A `$name` that no fragment binds is a fresh hygienic
//!   local, unique to that expansion. In a program of several files every other word carries the
//!   file of the macro ([`Token::write_in`]): [`crate::scopes`] looks it up there, once all
//!   macros are expanded. A variable that only the caller has is found too.
//! * **Token intrinsics** ([`TokenIntrinsic`]) run on the transcribed tokens,
//!   innermost first, before the result is parsed.
//!
//! The expansion is parsed as statements. A single expression statement becomes
//! that expression; anything else becomes a block expression, or is spliced into
//! the enclosing block when the call is itself a statement.

use crate::ast::*;
use crate::intrinsics::{GOAL_TYPE, TokenIntrinsic};
use crate::lexer::Lexer;
use crate::parser::Parser;
use crate::scopes::{Called, Hidden, Scopes};
use crate::token::{RESERVED_KEYWORDS, Token, TokenKind};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::rc::Rc;
use super_core::names::writer;
use super_core::{Diagnostic, DiagnosticKind, Diagnostics, Interner, Span, SymId};

/// Stdlib file whose macros are in scope in every module.
pub const PRELUDE_PATH: &str = "core/macros.sr";

/// Nested expansions deeper than this are reported as runaway recursion.
const MAX_DEPTH: u32 = 64;

/// What a `$x:kind` fragment accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fragment {
    /// One identifier (soft keywords included).
    Ident,
    /// `a` / `a.b.c`.
    Path,
    /// One string literal.
    Str,
    /// Number, string, `true`, `false`, `none`, or a negated number.
    Lit,
    /// A path or a literal other than `none` — a value that can be bound to a
    /// fresh local and evaluated again without side effects.
    Operand,
    /// An expression that binds tighter than comparisons (`a + b`, `f(x).y`).
    Term,
    /// Any expression.
    Expr,
    /// A `{ … }` block.
    Block,
    /// A lambda `|…| …` or a bare `{ … }` block.
    Closure,
    /// One token, or one balanced `( … )` / `[ … ]` / `{ … }` group.
    Tt,
    /// A type expression.
    Type,
}

impl Fragment {
    pub const ALL: [Fragment; 11] = [
        Fragment::Ident,
        Fragment::Path,
        Fragment::Str,
        Fragment::Lit,
        Fragment::Operand,
        Fragment::Term,
        Fragment::Expr,
        Fragment::Block,
        Fragment::Closure,
        Fragment::Tt,
        Fragment::Type,
    ];

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    pub const fn name(self) -> &'static str {
        match self {
            Fragment::Ident => "ident",
            Fragment::Path => "path",
            Fragment::Str => "str",
            Fragment::Lit => "lit",
            Fragment::Operand => "operand",
            Fragment::Term => "term",
            Fragment::Expr => "expr",
            Fragment::Block => "block",
            Fragment::Closure => "closure",
            Fragment::Tt => "tt",
            Fragment::Type => "type",
        }
    }

    /// Substituted with invisible grouping so `$a * 2` keeps `$a` whole.
    const fn is_grouped(self) -> bool {
        matches!(self, Fragment::Term | Fragment::Expr)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RepOp {
    ZeroOrMore,
    OneOrMore,
    ZeroOrOne,
}

impl RepOp {
    fn of(kind: TokenKind) -> Option<Self> {
        match kind {
            TokenKind::Star => Some(RepOp::ZeroOrMore),
            TokenKind::Plus => Some(RepOp::OneOrMore),
            TokenKind::Question => Some(RepOp::ZeroOrOne),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
enum PatNode {
    Tok(Token),
    Frag {
        name: SymId,
        kind: Fragment,
    },
    Rep {
        body: Vec<PatNode>,
        sep: Option<Token>,
        op: RepOp,
    },
}

#[derive(Clone, Debug)]
enum TplNode {
    Tok {
        tok: Token,
        line_start: bool,
    },
    Var {
        name: SymId,
        line_start: bool,
    },
    Rep {
        body: Vec<TplNode>,
        sep: Option<Token>,
        op: RepOp,
        line_start: bool,
    },
}

#[derive(Debug)]
struct CompiledRule {
    pattern: Vec<PatNode>,
    template: Vec<TplNode>,
    /// Pattern source, for "no rule matches" diagnostics.
    shown: String,
}

#[derive(Debug)]
struct CompiledMacro {
    rules: Vec<CompiledRule>,
}

/// The file that a macro is written in, or `None` for the prelude.
type Home = Option<u32>;

/// Stands for the prelude where the number of a file is asked for: it sees what the language
/// provides, and nothing of the program.
pub(crate) const PRELUDE_FILE: u32 = 999_999;

/// Why `#name` is no macro, if the reason is another one than that there is none.
type Problem = Option<Hidden>;

/// A word, or the inside of a text, without the file that it is from.
fn word(text: &str) -> &str {
    writer(text).map_or(text, |(word, _)| word)
}

/// Tokens captured by one fragment.
#[derive(Clone, Debug)]
struct Capture {
    kind: Fragment,
    tokens: Vec<Token>,
    line_starts: Vec<bool>,
}

#[derive(Clone, Debug)]
enum Bound {
    One(Capture),
    Many(Vec<Bound>),
}

type Bindings = HashMap<SymId, Bound>;

/// Result of expanding one call.
enum Expansion {
    Expr(Expr),
    Stmts(Vec<Stmt>),
    Empty,
}

/// The call being transcribed: where intrinsics report and what `#stringify`
/// may slice.
struct CallSite {
    name: SymId,
    span: Span,
    line: u32,
    column: u32,
    text: String,
}

impl CallSite {
    fn of(call: &MacroCall, interner: &Interner) -> Self {
        Self {
            name: call.name,
            span: call.span,
            line: call.line,
            column: call.column,
            text: interner.resolve(call.text).to_owned(),
        }
    }

    /// Source text between two caller-token offsets, when the call text covers it.
    fn slice(&self, lo: u32, hi: u32) -> Option<&str> {
        let base = self.span.lo.0;
        let lo = lo.checked_sub(base)? as usize;
        let hi = hi.checked_sub(base)? as usize;
        self.text.get(lo..hi)
    }

    /// True for tokens written by the caller inside this call (not by a template).
    fn contains(&self, span: Span) -> bool {
        span.expansion_mark() == 0
            && span.file_index() == self.span.file_index()
            && span.lo >= self.span.lo
            && span.hi <= self.span.hi
    }
}

/// Parse the macro definitions of the prelude ([`PRELUDE_PATH`]).
pub fn prelude_macros(interner: &mut Interner) -> Vec<MacroDef> {
    let Some(text) = crate::modules::embedded_stdlib_get(PRELUDE_PATH) else {
        return Vec::new();
    };
    macros_in_source(text, interner)
}

/// Parse `text` and keep only its macro definitions.
pub fn macros_in_source(text: &str, interner: &mut Interner) -> Vec<MacroDef> {
    let mut scratch = Diagnostics::new();
    let tokens = Lexer::new(text, interner, &mut scratch).tokenize();
    let module = Parser::new(&tokens, text, interner, &mut scratch).parse_module();
    module
        .items
        .into_iter()
        .filter_map(|item| match item {
            Item::Macro(def) => Some(def),
            _ => None,
        })
        .collect()
}

/// Expand every macro call in `module`, with the prelude macros in scope.
pub fn expand_module(module: &mut Module, interner: &mut Interner, diagnostics: &mut Diagnostics) {
    let prelude = prelude_macros(interner);
    expand_module_with(module, &prelude, interner, diagnostics);
}

/// Expand every macro call in `module` with `extra` macros in scope as well as
/// the module's own definitions (which take precedence).
pub fn expand_module_with(
    module: &mut Module,
    extra: &[MacroDef],
    interner: &mut Interner,
    diagnostics: &mut Diagnostics,
) {
    expand_with(module, extra, None, interner, diagnostics);
    finish(module, &HashMap::new(), interner, diagnostics);
}

/// Expand every macro call in a program of several files. What comes back are the positions of
/// the items that had one. Their names are looked up next, and then comes [`finish`].
pub(crate) fn expand_program(
    module: &mut Module,
    scopes: &mut Scopes,
    interner: &mut Interner,
    diagnostics: &mut Diagnostics,
) -> HashSet<usize> {
    let prelude = prelude_macros(interner);
    expand_with(module, &prelude, Some(scopes), interner, diagnostics)
}

/// What needs to know which definition a name means: routes, and assignments to a `state`.
/// `stores`: the states that macros of other files store to, by the position of the item.
pub(crate) fn finish(
    module: &mut Module,
    stores: &HashMap<usize, HashSet<SymId>>,
    interner: &mut Interner,
    diagnostics: &mut Diagnostics,
) {
    // Apart from the marks of the expansions.
    let mut next_mark = u32::MAX / 4;
    let mark = |span: Span| {
        next_mark += 1;
        span.with_expansion_mark(next_mark)
    };
    crate::routes::add_routes(module, mark, interner, diagnostics);
    crate::state::resolve_assignments(module, stores, interner, diagnostics);
}

fn expand_with(
    module: &mut Module,
    extra: &[MacroDef],
    scopes: Option<&mut Scopes>,
    interner: &mut Interner,
    diagnostics: &mut Diagnostics,
) -> HashSet<usize> {
    let mut expander = MacroExpander::new(scopes, interner, diagnostics);
    for def in extra {
        expander.define(def, None);
    }
    let mut seen: HashMap<(Home, SymId), Span> = HashMap::new();
    for item in &module.items {
        if let Item::Macro(def) = item {
            let home = Some(def.span.file_index());
            if let Some(first) = seen.insert((home, def.name), def.span) {
                if first != def.span {
                    let name = expander.interner.resolve(def.name).to_owned();
                    expander.diagnostics.error(
                        DiagnosticKind::Syntax,
                        def.span,
                        format!("macro `#{name}` is defined more than once"),
                    );
                }
                continue;
            }
            expander.define(def, home);
        }
        let (name, file) = match item {
            Item::Binding(b) => (b.name, b.value.span().file_index()),
            Item::Function(f) => (f.name, f.span.file_index()),
            _ => continue,
        };
        expander.other.insert((file, name));
    }
    let mut touched = HashSet::new();
    for (at, item) in module.items.iter_mut().enumerate() {
        let before = expander.calls;
        expander.expand_item(item);
        if expander.calls != before {
            touched.insert(at);
        }
    }
    let mut visible: Vec<SymId> = expander.macros.keys().map(|(_, name)| *name).collect();
    visible.sort_unstable_by_key(|sym| sym.index());
    visible.dedup();
    module.macros = visible;
    module.macro_files = std::mem::take(&mut expander.called);
    touched
}

struct MacroExpander<'a, 's> {
    /// Which file each `#name` means, in a program of several files.
    scopes: Option<&'a mut Scopes<'s>>,
    interner: &'a mut Interner,
    diagnostics: &'a mut Diagnostics,
    macros: HashMap<(Home, SymId), Rc<CompiledMacro>>,
    /// Constants and functions, by file: in their file they win over a macro from elsewhere.
    other: HashSet<(u32, SymId)>,
    /// The other files whose macros the first file calls.
    called: Vec<u32>,
    /// How many macros were called so far.
    calls: usize,
    depth: u32,
    next_mark: u32,
    next_gensym: u32,
}

impl<'a, 's> MacroExpander<'a, 's> {
    fn new(
        scopes: Option<&'a mut Scopes<'s>>,
        interner: &'a mut Interner,
        diagnostics: &'a mut Diagnostics,
    ) -> Self {
        Self {
            scopes,
            interner,
            diagnostics,
            macros: HashMap::new(),
            other: HashSet::new(),
            called: Vec::new(),
            calls: 0,
            depth: 0,
            next_mark: 0,
            next_gensym: 0,
        }
    }

    // ---------------------------------------------------------------- definitions

    /// The macro that `#name` in file `file` means, or what is wrong with it.
    fn find_macro(&mut self, name: SymId, file: u32) -> Result<(Home, Rc<CompiledMacro>), Problem> {
        let at = |home: Home| Some((home, Rc::clone(self.macros.get(&(home, name))?)));
        let called = match &mut self.scopes {
            Some(scopes) => scopes.macro_called(name, file, self.interner),
            None if at(Some(file)).is_some() => Called::In(file),
            None => Called::Other,
        };
        match called {
            Called::In(file) => at(Some(file)).ok_or(None),
            Called::Ambiguous(problem) => Err(Some(problem)),
            Called::Hidden(problem) => at(None).ok_or(Some(problem)),
            Called::Other if self.other.contains(&(file, name)) => Err(None),
            Called::Other => at(None).ok_or(None),
        }
    }

    fn define(&mut self, def: &MacroDef, home: Home) {
        let report = home.is_some();
        let mut rules = Vec::with_capacity(def.rules.len());
        for rule in &def.rules {
            let pattern = self.compile_pattern(&rule.pattern.tokens);
            let mut template = rule.template.tokens.clone();
            if self.scopes.is_some() {
                self.write_in(&mut template, home.unwrap_or(PRELUDE_FILE));
            }
            let template = self.compile_template(&template, &rule.template.line_starts);
            match (pattern, template) {
                (Ok(pattern), Ok(template)) => rules.push(CompiledRule {
                    pattern,
                    template,
                    shown: self.render(&rule.pattern.tokens),
                }),
                (Err((span, message)), _) | (_, Err((span, message))) => {
                    if report {
                        let name = self.interner.resolve(def.name).to_owned();
                        self.diagnostics.error(
                            DiagnosticKind::Syntax,
                            span,
                            format!("in macro `#{name}`: {message}"),
                        );
                    }
                }
            }
        }
        self.macros
            .insert((home, def.name), Rc::new(CompiledMacro { rules }));
    }

    /// Every word of a template but the `$name`s was written in `file`.
    fn write_in(&mut self, template: &mut [Token], file: u32) {
        let mut before = None;
        for token in template {
            if before != Some(TokenKind::Dollar) {
                token.write_in(file, self.interner);
            }
            before = Some(token.kind);
        }
    }

    fn compile_pattern(&mut self, tokens: &[Token]) -> Result<Vec<PatNode>, (Span, String)> {
        let mut nodes = Vec::new();
        let mut i = 0;
        while i < tokens.len() {
            let tok = tokens[i];
            if tok.kind != TokenKind::Dollar {
                nodes.push(PatNode::Tok(tok));
                i += 1;
                continue;
            }
            match tokens.get(i + 1).map(|t| t.kind) {
                Some(TokenKind::Ident) => {
                    let name = tokens[i + 1].sym.expect("ident token has a symbol");
                    if tokens.get(i + 2).map(|t| t.kind) != Some(TokenKind::Colon) {
                        return Err((
                            tok.span,
                            "pattern fragment needs a kind: `$name:expr`".to_owned(),
                        ));
                    }
                    let kind_tok = tokens.get(i + 3).copied();
                    let kind_name = kind_tok.and_then(|t| match t.kind {
                        TokenKind::Type => Some("type".to_owned()),
                        TokenKind::Ident => t.sym.map(|s| self.interner.resolve(s).to_owned()),
                        _ => None,
                    });
                    let Some(kind) = kind_name.as_deref().and_then(Fragment::from_name) else {
                        let kinds = Fragment::ALL.map(Fragment::name).join(", ");
                        return Err((
                            kind_tok.map_or(tok.span, |t| t.span),
                            format!("unknown fragment kind; expected one of {kinds}"),
                        ));
                    };
                    nodes.push(PatNode::Frag { name, kind });
                    i += 4;
                }
                Some(TokenKind::LParen) => {
                    let close = matching_close(tokens, i + 1)
                        .ok_or((tok.span, "unclosed `$(` repetition".to_owned()))?;
                    let body = self.compile_pattern(&tokens[i + 2..close])?;
                    let (sep, op, next) = repetition_suffix(tokens, close + 1)
                        .ok_or((tok.span, "repetition needs `*`, `+`, or `?`".to_owned()))?;
                    nodes.push(PatNode::Rep { body, sep, op });
                    i = next;
                }
                _ => {
                    return Err((
                        tok.span,
                        "expected `$name:kind` or `$( … )*` after `$`".to_owned(),
                    ));
                }
            }
        }
        Ok(nodes)
    }

    fn compile_template(
        &mut self,
        tokens: &[Token],
        line_starts: &[bool],
    ) -> Result<Vec<TplNode>, (Span, String)> {
        self.compile_template_range(tokens, line_starts, 0, tokens.len())
    }

    fn compile_template_range(
        &mut self,
        tokens: &[Token],
        line_starts: &[bool],
        lo: usize,
        hi: usize,
    ) -> Result<Vec<TplNode>, (Span, String)> {
        let mut nodes = Vec::new();
        let mut i = lo;
        while i < hi {
            let tok = tokens[i];
            let line_start = line_starts.get(i).copied().unwrap_or(false);
            if tok.kind != TokenKind::Dollar {
                nodes.push(TplNode::Tok { tok, line_start });
                i += 1;
                continue;
            }
            match tokens.get(i + 1).map(|t| t.kind) {
                Some(TokenKind::Ident) => {
                    let name = tokens[i + 1].sym.expect("ident token has a symbol");
                    nodes.push(TplNode::Var { name, line_start });
                    i += 2;
                }
                Some(TokenKind::LParen) => {
                    let close = matching_close(tokens, i + 1)
                        .filter(|&close| close < hi)
                        .ok_or((tok.span, "unclosed `$(` repetition".to_owned()))?;
                    let body = self.compile_template_range(tokens, line_starts, i + 2, close)?;
                    let (sep, op, next) = repetition_suffix(&tokens[..hi], close + 1)
                        .ok_or((tok.span, "repetition needs `*`, `+`, or `?`".to_owned()))?;
                    nodes.push(TplNode::Rep {
                        body,
                        sep,
                        op,
                        line_start,
                    });
                    i = next;
                }
                _ => {
                    return Err((
                        tok.span,
                        "expected `$name` or `$( … )*` after `$`".to_owned(),
                    ));
                }
            }
        }
        Ok(nodes)
    }

    // ------------------------------------------------------------------- matching

    fn match_nodes(
        &mut self,
        nodes: &[PatNode],
        input: &TokenStream,
        pos: &mut usize,
        out: &mut Bindings,
    ) -> bool {
        for node in nodes {
            match node {
                PatNode::Tok(expected) => match input.tokens.get(*pos) {
                    Some(tok) if self.same_token(tok, expected) => *pos += 1,
                    _ => return false,
                },
                PatNode::Frag { name, kind } => {
                    let Some(end) = self.match_fragment(*kind, input, *pos) else {
                        return false;
                    };
                    out.insert(
                        *name,
                        Bound::One(Capture {
                            kind: *kind,
                            tokens: input.tokens[*pos..end].to_vec(),
                            line_starts: input.line_starts[*pos..end].to_vec(),
                        }),
                    );
                    *pos = end;
                }
                PatNode::Rep { body, sep, op } => {
                    let mut iterations: Vec<Bindings> = Vec::new();
                    loop {
                        if *op == RepOp::ZeroOrOne && !iterations.is_empty() {
                            break;
                        }
                        let start = *pos;
                        let mut cursor = *pos;
                        if !iterations.is_empty()
                            && let Some(sep) = sep
                        {
                            match input.tokens.get(cursor) {
                                Some(tok) if self.same_token(tok, sep) => cursor += 1,
                                _ => break,
                            }
                        }
                        let mut found = Bindings::new();
                        if !self.match_nodes(body, input, &mut cursor, &mut found)
                            || cursor == start
                        {
                            *pos = start;
                            break;
                        }
                        *pos = cursor;
                        iterations.push(found);
                    }
                    if *op == RepOp::OneOrMore && iterations.is_empty() {
                        return false;
                    }
                    let mut names = Vec::new();
                    pattern_names(body, &mut names);
                    for name in names {
                        let each = iterations
                            .iter_mut()
                            .map(|found| found.remove(&name).unwrap_or(Bound::Many(Vec::new())))
                            .collect();
                        out.insert(name, Bound::Many(each));
                    }
                }
            }
        }
        true
    }

    /// A word of a pattern matches from whichever file it is.
    fn same_token(&self, a: &Token, b: &Token) -> bool {
        let text = |tok: &Token| tok.sym.map(|sym| word(self.interner.resolve(sym)));
        a.kind == b.kind
            && (!matches!(
                a.kind,
                TokenKind::Ident | TokenKind::Int | TokenKind::Float | TokenKind::String
            ) || a.sym == b.sym
                || text(a) == text(b))
    }

    /// End index of a `kind` fragment starting at `pos`, if one is there.
    fn match_fragment(&mut self, kind: Fragment, input: &TokenStream, pos: usize) -> Option<usize> {
        let tokens = &input.tokens;
        let tok = *tokens.get(pos)?;
        match kind {
            Fragment::Ident => is_word(tok.kind).then_some(pos + 1),
            Fragment::Path => path_end(tokens, pos),
            Fragment::Str => (tok.kind == TokenKind::String).then_some(pos + 1),
            Fragment::Lit => literal_end(tokens, pos),
            Fragment::Operand => match tok.kind {
                TokenKind::None => None,
                _ => literal_end(tokens, pos).or_else(|| path_end(tokens, pos)),
            },
            Fragment::Tt => match tok.kind {
                kind if kind.opens() => matching_close(tokens, pos).map(|close| close + 1),
                kind if kind.closes() => None,
                _ => Some(pos + 1),
            },
            Fragment::Block => (tok.kind == TokenKind::LBrace)
                .then(|| matching_close(tokens, pos).map(|c| c + 1))?,
            Fragment::Closure => match tok.kind {
                TokenKind::LBrace => matching_close(tokens, pos).map(|close| close + 1),
                TokenKind::Pipe | TokenKind::PipePipe => self.parse_fragment(kind, input, pos),
                _ => None,
            },
            Fragment::Term | Fragment::Expr | Fragment::Type => {
                self.parse_fragment(kind, input, pos)
            }
        }
    }

    fn parse_fragment(&mut self, kind: Fragment, input: &TokenStream, pos: usize) -> Option<usize> {
        let mut scratch = Diagnostics::new();
        let mut parser = Parser::for_expansion(
            input,
            ("", 0, u32::MAX),
            (0, 0),
            self.interner,
            &mut scratch,
        );
        parser.seek(pos);
        let accepted = match kind {
            Fragment::Term => !matches!(parser.parse_term(), Expr::None(_)),
            Fragment::Expr => !matches!(parser.parse_expression(), Expr::None(_)),
            Fragment::Closure => matches!(parser.parse_expression(), Expr::Lambda { .. }),
            Fragment::Type => {
                parser.parse_type();
                true
            }
            _ => false,
        };
        let end = parser.position();
        (accepted && !scratch.has_errors() && end > pos).then_some(end)
    }

    // -------------------------------------------------------------- transcription

    fn transcribe(
        &mut self,
        nodes: &[TplNode],
        frame: &HashMap<SymId, &Bound>,
        site: &CallSite,
        names: &mut TemplateNames,
        out: &mut TokenStream,
    ) -> Result<(), String> {
        for node in nodes {
            match node {
                TplNode::Tok { tok, line_start } => {
                    let mut tok = *tok;
                    tok.span = self.mark(site.span);
                    out.push(tok, *line_start);
                }
                TplNode::Var { name, line_start } => match frame.get(name) {
                    Some(Bound::One(capture)) => {
                        // Types are kept by position, and each use may have another one.
                        let first = capture.tokens.first().map(|tok| tok.span);
                        let again = first.is_some_and(|span| !names.used.insert(span));
                        let copy = again.then(|| {
                            self.next_mark = self.next_mark.wrapping_add(1).max(1);
                            self.next_mark
                        });
                        push_capture(capture, *line_start, copy, out);
                    }
                    Some(Bound::Many(_)) => {
                        let name = self.interner.resolve(*name);
                        return Err(format!(
                            "`${name}` is captured by a repetition; use it inside `$( … )*`"
                        ));
                    }
                    None => {
                        let sym = match names.made.get(name) {
                            Some(sym) => *sym,
                            None => {
                                self.next_gensym += 1;
                                let text = format!(
                                    "__{}_{}",
                                    self.interner.resolve(*name),
                                    self.next_gensym
                                );
                                let sym = self.interner.intern(&text);
                                names.made.insert(*name, sym);
                                sym
                            }
                        };
                        let span = self.mark(site.span);
                        out.push(Token::with_sym(TokenKind::Ident, span, sym), *line_start);
                    }
                },
                TplNode::Rep {
                    body,
                    sep,
                    op,
                    line_start,
                } => {
                    let mut vars = Vec::new();
                    template_vars(body, &mut vars);
                    let mut count: Option<usize> = None;
                    for var in &vars {
                        if let Some(Bound::Many(items)) = frame.get(var) {
                            match count {
                                None => count = Some(items.len()),
                                Some(n) if n != items.len() => {
                                    return Err(
                                        "fragments repeated together matched different counts"
                                            .to_owned(),
                                    );
                                }
                                Some(_) => {}
                            }
                        }
                    }
                    let Some(count) = count else {
                        return Err(
                            "`$( … )` in a template must use a repeated fragment".to_owned()
                        );
                    };
                    if *op == RepOp::OneOrMore && count == 0 {
                        return Err("`$( … )+` matched nothing".to_owned());
                    }
                    for index in 0..count {
                        if index > 0
                            && let Some(sep) = sep
                        {
                            let mut sep = *sep;
                            sep.span = self.mark(site.span);
                            out.push(sep, false);
                        }
                        let mut inner = frame.clone();
                        for var in &vars {
                            if let Some(Bound::Many(items)) = frame.get(var) {
                                inner.insert(*var, &items[index]);
                            }
                        }
                        // `$($t)*`: code goes on as it was written, one line under the other.
                        let as_written = match (body.as_slice(), sep) {
                            ([TplNode::Var { name, .. }], None) if index > 0 => {
                                match inner.get(name) {
                                    Some(Bound::One(capture)) => capture.line_starts.first(),
                                    _ => None,
                                }
                            }
                            _ => None,
                        };
                        let starts = as_written.copied().unwrap_or(*line_start);
                        let first = out.len();
                        self.transcribe(body, &inner, site, names, out)?;
                        if let Some(flag) = out.line_starts.get_mut(first) {
                            *flag = starts;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn mark(&mut self, span: Span) -> Span {
        self.next_mark = self.next_mark.wrapping_add(1).max(1);
        span.with_expansion_mark(self.next_mark)
    }

    // ----------------------------------------------------------------- intrinsics

    /// Evaluate token intrinsics in `stream`, innermost first.
    fn eval_intrinsics(&mut self, stream: TokenStream, site: &CallSite) -> TokenStream {
        let tokens = &stream.tokens;
        let mut out = TokenStream::default();
        let mut i = 0;
        while i < tokens.len() {
            let tok = tokens[i];
            let line_start = stream.line_starts[i];
            let intrinsic = (tok.kind == TokenKind::Hash)
                .then(|| tokens.get(i + 1))
                .flatten()
                .filter(|next| next.kind == TokenKind::Ident)
                .and_then(|next| next.sym)
                .and_then(|sym| TokenIntrinsic::from_name(word(self.interner.resolve(sym))));
            let Some(intrinsic) = intrinsic else {
                out.push(tok, line_start);
                i += 1;
                continue;
            };
            let has_args = tokens.get(i + 2).map(|t| t.kind) == Some(TokenKind::LParen);
            let (args, next) = if has_args {
                match matching_close(tokens, i + 2) {
                    Some(close) => (
                        TokenStream {
                            tokens: tokens[i + 3..close].to_vec(),
                            line_starts: stream.line_starts[i + 3..close].to_vec(),
                        },
                        close + 1,
                    ),
                    None => (TokenStream::default(), tokens.len()),
                }
            } else {
                (TokenStream::default(), i + 2)
            };
            let args = self.eval_intrinsics(args, site);
            let at = tok.span.merge(tokens[next - 1].span);
            let result = self.apply_intrinsic(intrinsic, &args, at, site);
            for (index, tok) in result.into_iter().enumerate() {
                out.push(tok, index == 0 && line_start);
            }
            i = next;
        }
        out
    }

    fn apply_intrinsic(
        &mut self,
        intrinsic: TokenIntrinsic,
        args: &TokenStream,
        at: Span,
        site: &CallSite,
    ) -> Vec<Token> {
        let span = self.mark(site.span);
        match intrinsic {
            TokenIntrinsic::Stringify => {
                let text = self.stringify(&args.tokens, site);
                vec![self.string_token(&text, span)]
            }
            TokenIntrinsic::Location => {
                let text = format!("{}:{}", site.line, site.column);
                vec![self.string_token(&text, span)]
            }
            TokenIntrinsic::Concat => {
                let mut text = String::new();
                // The holes of a text in a template are about the file of the macro.
                let from = args.tokens.iter().filter(|t| t.kind == TokenKind::String);
                let from = from.filter_map(|t| self.writer(t)).next();
                for part in split_args(&args.tokens) {
                    match part {
                        [tok] => text.push_str(&self.literal_text(tok)),
                        [] => {}
                        many => text.push_str(&self.stringify(many, site)),
                    }
                }
                let mut token = self.string_token(&text, span);
                if let Some(file) = from {
                    token.write_in(file, self.interner);
                }
                vec![token]
            }
            TokenIntrinsic::Upper | TokenIntrinsic::Lower => {
                let [tok] = args.tokens.as_slice() else {
                    self.intrinsic_error(at, intrinsic, "expects exactly one token");
                    return Vec::new();
                };
                let text = self.literal_text(tok);
                let mapped = if intrinsic == TokenIntrinsic::Upper {
                    text.to_uppercase()
                } else {
                    text.to_lowercase()
                };
                let mut out = if tok.kind == TokenKind::String {
                    self.string_token(&mapped, tok.span)
                } else {
                    let sym = self.interner.intern(&mapped);
                    Token::with_sym(TokenKind::Ident, tok.span, sym)
                };
                if let Some(file) = self.writer(tok) {
                    out.write_in(file, self.interner);
                }
                vec![out]
            }
            TokenIntrinsic::Error => {
                let parts = split_args(&args.tokens);
                let (anchor, message) = match parts.as_slice() {
                    [message] => (None, *message),
                    [anchor, message] => (Some(*anchor), *message),
                    _ => {
                        self.intrinsic_error(at, intrinsic, "expects `([anchor,] message)`");
                        return Vec::new();
                    }
                };
                let message = match message {
                    [tok] if tok.kind == TokenKind::String => self.literal_text(tok),
                    _ => {
                        self.intrinsic_error(at, intrinsic, "message must be a string literal");
                        return Vec::new();
                    }
                };
                let span = anchor.and_then(caller_span).unwrap_or(site.span);
                self.diagnostics
                    .error(DiagnosticKind::Syntax, span, message);
                Vec::new()
            }
            TokenIntrinsic::EnsureDistinct => {
                let parts = split_args(&args.tokens);
                let Some((message, groups)) = parts.split_first() else {
                    self.intrinsic_error(at, intrinsic, "expects `(message, (key…) …)`");
                    return Vec::new();
                };
                let message = match message {
                    [tok] if tok.kind == TokenKind::String => self.literal_text(tok),
                    _ => {
                        self.intrinsic_error(at, intrinsic, "message must be a string literal");
                        return Vec::new();
                    }
                };
                let mut seen: Vec<String> = Vec::new();
                for group in groups.iter().flat_map(|part| top_level_groups(part)) {
                    let key = group
                        .iter()
                        .map(|tok| self.literal_text(tok))
                        .collect::<Vec<_>>()
                        .join(" ");
                    if seen.contains(&key) {
                        let span = caller_span(group).unwrap_or(site.span);
                        self.diagnostics.error(
                            DiagnosticKind::Syntax,
                            span,
                            message.replacen("{}", &key, 1),
                        );
                    } else {
                        seen.push(key);
                    }
                }
                Vec::new()
            }
        }
    }

    fn intrinsic_error(&mut self, span: Span, intrinsic: TokenIntrinsic, message: &str) {
        self.diagnostics.error(
            DiagnosticKind::Syntax,
            span,
            format!("`#{}` {message}", intrinsic.name()),
        );
    }

    /// Caller source text for `tokens` when they come from the call site, else the
    /// tokens re-rendered.
    ///
    /// Template tokens before the first or after the last caller token (a closing
    /// `)` the pattern matched literally, say) are rendered around the slice.
    fn stringify(&self, tokens: &[Token], site: &CallSite) -> String {
        let caller = |tok: &Token| site.contains(tok.span);
        let (Some(first), Some(last)) = (
            tokens.iter().position(caller),
            tokens.iter().rposition(caller),
        ) else {
            return self.render(tokens);
        };
        let inner = &tokens[first..=last];
        let lo = inner
            .iter()
            .filter(|t| caller(t))
            .map(|t| t.span.lo.0)
            .min();
        let hi = inner
            .iter()
            .filter(|t| caller(t))
            .map(|t| t.span.hi.0)
            .max();
        let Some(text) = lo.zip(hi).and_then(|(lo, hi)| site.slice(lo, hi)) else {
            return self.render(tokens);
        };
        let mut out = self.render(&tokens[..first]);
        if first > 0 && needs_space(tokens[first - 1].kind, tokens[first].kind) {
            out.push(' ');
        }
        out.push_str(text.trim());
        if let Some(next) = tokens.get(last + 1) {
            if needs_space(tokens[last].kind, next.kind) {
                out.push(' ');
            }
            out.push_str(&self.render(&tokens[last + 1..]));
        }
        out
    }

    /// The file that a word in a template was written in.
    fn writer(&self, tok: &Token) -> Option<u32> {
        let text = tok.sym.map(|sym| self.interner.resolve(sym))?;
        writer(text).map(|(_, file)| file)
    }

    /// Text of a literal-like token: string contents unescaped, words verbatim.
    fn literal_text(&self, tok: &Token) -> String {
        match tok.kind {
            TokenKind::String => {
                let sym = tok.sym.expect("string symbol");
                unescape(word(self.interner.resolve(sym)))
            }
            _ => self.token_text(tok),
        }
    }

    fn string_token(&mut self, text: &str, span: Span) -> Token {
        let sym = self.interner.intern(&escape(text));
        Token::with_sym(TokenKind::String, span, sym)
    }

    fn token_text(&self, tok: &Token) -> String {
        match tok.kind {
            TokenKind::Ident | TokenKind::Int | TokenKind::Float => tok
                .sym
                .map(|sym| word(self.interner.resolve(sym)).to_owned())
                .unwrap_or_default(),
            TokenKind::String => format!(
                "\"{}\"",
                tok.sym
                    .map(|sym| word(self.interner.resolve(sym)))
                    .unwrap_or_default()
            ),
            kind => punct_text(kind)
                .or_else(|| keyword_text(kind))
                .unwrap_or("?")
                .to_owned(),
        }
    }

    /// Tokens joined with conventional spacing.
    fn render(&self, tokens: &[Token]) -> String {
        let mut out = String::new();
        let mut prev: Option<TokenKind> = None;
        for tok in tokens {
            if let Some(prev) = prev
                && needs_space(prev, tok.kind)
            {
                out.push(' ');
            }
            out.push_str(&self.token_text(tok));
            prev = Some(tok.kind);
        }
        out
    }

    // ------------------------------------------------------------------ expansion

    fn expand_call(&mut self, call: &MacroCall) -> Expansion {
        self.calls += 1;
        let full = self.interner.resolve(call.name);
        let (name, file) = writer(full).unwrap_or((full, call.span.file_index()));
        let name = name.to_owned();
        let sym = self.interner.intern(&name);
        if let Some(intrinsic) = TokenIntrinsic::from_name(&name) {
            let site = CallSite::of(call, self.interner);
            let input = self.eval_intrinsics(call.input.clone(), &site);
            let tokens = self.apply_intrinsic(intrinsic, &input, call.span, &site);
            let stream = TokenStream {
                line_starts: vec![false; tokens.len()],
                tokens,
            };
            return self.reparse(stream, &site);
        }
        if name == GOAL_TYPE && call.delim == MacroDelim::Bare {
            return Expansion::Expr(Expr::GoalType(call.span));
        }
        let (home, mac) = match self.find_macro(sym, file) {
            Ok(found) => found,
            Err(problem) => return self.not_a_macro(call, &name, problem),
        };
        if let (Some(from), Some(scopes)) = (home, &self.scopes)
            && scopes.is_entry(file)
            && !self.called.contains(&from)
        {
            self.called.push(from);
        }
        if self.depth >= MAX_DEPTH {
            self.diagnostics.error(
                DiagnosticKind::Syntax,
                call.span,
                format!("macro `#{name}` expands recursively more than {MAX_DEPTH} levels deep"),
            );
            return Expansion::Expr(Expr::None(call.span));
        }
        let site = CallSite::of(call, self.interner);
        for rule in &mac.rules {
            let mut bindings = Bindings::new();
            let mut pos = 0;
            if !self.match_nodes(&rule.pattern, &call.input, &mut pos, &mut bindings)
                || pos != call.input.len()
            {
                continue;
            }
            let frame: HashMap<SymId, &Bound> = bindings.iter().map(|(k, v)| (*k, v)).collect();
            let mut names = TemplateNames::default();
            let mut out = TokenStream::default();
            if let Err(message) =
                self.transcribe(&rule.template, &frame, &site, &mut names, &mut out)
            {
                self.diagnostics.error(
                    DiagnosticKind::Syntax,
                    call.span,
                    format!("in expansion of `#{name}`: {message}"),
                );
                return Expansion::Expr(Expr::None(call.span));
            }
            let out = self.eval_intrinsics(out, &site);
            return self.reparse(out, &site);
        }
        let shown = mac
            .rules
            .iter()
            .map(|rule| format!("`#{name}({})`", rule.shown))
            .collect::<Vec<_>>()
            .join(", ");
        let input = self.render(&call.input.tokens);
        let mut help = format!("expected one of: {shown}");
        if let Some(why) = self.syntax_problem(&call.input) {
            write!(help, ". As an expression it has an error: {why}").unwrap();
        }
        self.diagnostics.error_help(
            DiagnosticKind::Syntax,
            call.span,
            format!("no rule of macro `#{name}` matches `{input}`"),
            help,
        );
        Expansion::Expr(Expr::None(call.span))
    }

    /// What is wrong with `input` when it is read as expressions between commas. A mistake inside
    /// of an argument makes no rule match, and the rules alone do not say where it is.
    fn syntax_problem(&mut self, input: &TokenStream) -> Option<String> {
        let mut problems = Diagnostics::new();
        let window = ("", 0, u32::MAX);
        let mut parser = Parser::for_expansion(input, window, (0, 0), self.interner, &mut problems);
        while parser.position() < input.len() {
            let start = parser.position();
            parser.parse_expression();
            let end = parser.position();
            let comma = input.tokens.get(end).map(|tok| tok.kind) == Some(TokenKind::Comma);
            if end == start || !comma {
                break;
            }
            parser.seek(end + 1);
        }
        problems.iter().next().map(|first| first.message.clone())
    }

    /// Without a macro `#name` may still be a constant, which is found out with the other names.
    fn not_a_macro(&mut self, call: &MacroCall, name: &str, problem: Problem) -> Expansion {
        let Some(problem) = problem.filter(|p| p.is_final || call.delim == MacroDelim::Brace)
        else {
            return self.no_macro(call, name);
        };
        self.diagnostics.error_code_help(
            DiagnosticKind::Type,
            call.span,
            problem.code,
            problem.message,
            problem.help,
        );
        Expansion::Expr(Expr::None(call.span))
    }

    /// `#name` without a macro: a constant, or a function that runs while compiling.
    fn no_macro(&mut self, call: &MacroCall, name: &str) -> Expansion {
        let callee = Expr::ComptimeRef {
            name: call.name,
            span: call.span,
        };
        match call.delim {
            MacroDelim::Bare => Expansion::Expr(callee),
            MacroDelim::Paren => {
                let site = CallSite::of(call, self.interner);
                let window = (site.text.as_str(), site.span.lo.0, site.span.file_index());
                let mut parser = Parser::for_expansion(
                    &call.input,
                    window,
                    (call.line, call.column),
                    self.interner,
                    self.diagnostics,
                );
                let mut args = Vec::new();
                while !parser.at_end() {
                    let before = parser.position();
                    args.push(parser.parse_expression());
                    if !parser.eat_comma() && parser.position() == before {
                        break;
                    }
                }
                Expansion::Expr(Expr::Call {
                    callee: Box::new(callee),
                    args,
                    punning: false,
                    span: call.span,
                })
            }
            MacroDelim::Brace => {
                self.diagnostics.error_help(
                    DiagnosticKind::Syntax,
                    call.span,
                    format!("unknown macro `#{name}`"),
                    "define it with `+#name { (pattern) => { template } }` or `use` the module that exports it",
                );
                Expansion::Expr(Expr::None(call.span))
            }
        }
    }

    fn reparse(&mut self, tokens: TokenStream, site: &CallSite) -> Expansion {
        if tokens.is_empty() {
            return Expansion::Empty;
        }
        let window = (site.text.as_str(), site.span.lo.0, site.span.file_index());
        let mut scratch = Diagnostics::new();
        let mut stmts = {
            let mut parser = Parser::for_expansion(
                &tokens,
                window,
                (site.line, site.column),
                self.interner,
                &mut scratch,
            );
            parser.parse_statements()
        };
        if !scratch.is_empty() {
            let name = word(self.interner.resolve(site.name)).to_owned();
            for diagnostic in scratch.into_vec() {
                self.diagnostics.push(Diagnostic {
                    message: format!("in expansion of `#{name}`: {}", diagnostic.message),
                    ..diagnostic
                });
            }
        }
        match stmts.len() {
            0 => Expansion::Empty,
            1 => match stmts.pop().expect("one statement") {
                Stmt::Expr(expr) => Expansion::Expr(expr),
                Stmt::Panic(message, span) => Expansion::Expr(Expr::Panic {
                    message: message.map(Box::new),
                    span,
                }),
                stmt => Expansion::Stmts(vec![stmt]),
            },
            _ => Expansion::Stmts(stmts),
        }
    }

    /// The expansion of `expr` if it is a macro call; `None` leaves it as is.
    fn take_call(&mut self, expr: &Expr) -> Option<Expansion> {
        match expr {
            Expr::MacroCall(call) => Some(self.expand_call(call)),
            _ => None,
        }
    }

    fn nested<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        self.depth += 1;
        let out = f(self);
        self.depth -= 1;
        out
    }

    // -------------------------------------------------------------------- walking

    fn expand_item(&mut self, item: &mut Item) {
        match item {
            Item::Use(_) | Item::Macro(_) => {}
            Item::Binding(binding) => self.expand_binding(binding),
            Item::Struct(def) | Item::Extend(def) => {
                self.expand_members(&mut def.members);
                if let Some(refinement) = &mut def.refinement {
                    self.expand_expr(&mut refinement.cond);
                }
                for field in &mut def.fields {
                    if let Some(default) = &mut field.default {
                        self.expand_expr(default);
                    }
                }
                for method in &mut def.methods {
                    self.expand_function(method);
                }
            }
            Item::Sum(def) => {
                self.expand_members(&mut def.members);
                for method in &mut def.methods {
                    self.expand_function(method);
                }
            }
            Item::Function(function) => self.expand_function(function),
            Item::State(state) => self.expand_expr(&mut state.value),
            Item::Test(test) => self.expand_block(&mut test.body),
            Item::Trait(def) => {
                self.expand_members(&mut def.members);
                for body in def.methods.iter_mut().filter_map(|m| m.body.as_mut()) {
                    self.expand_fn_body(body);
                }
            }
        }
    }

    fn expand_members(&mut self, members: &mut [Member]) {
        for member in members {
            if let MemberKind::Const {
                value: Some(value), ..
            } = &mut member.kind
            {
                self.expand_expr(value);
            }
        }
    }

    fn expand_function(&mut self, function: &mut Function) {
        self.expand_fn_body(&mut function.body);
    }

    fn expand_fn_body(&mut self, body: &mut FnBody) {
        match body {
            FnBody::Expr(expr) => self.expand_expr(expr),
            FnBody::Block(block) => self.expand_block(block),
        }
    }

    fn expand_binding(&mut self, binding: &mut Binding) {
        self.expand_expr(&mut binding.value);
    }

    fn expand_block(&mut self, block: &mut Block) {
        let stmts = std::mem::take(&mut block.stmts);
        let mut out = Vec::with_capacity(stmts.len());
        for stmt in stmts {
            self.expand_stmt_into(stmt, &mut out);
        }
        block.stmts = out;
    }

    /// Expand `stmt`, splicing a statement-position macro's statements into `out`.
    fn expand_stmt_into(&mut self, mut stmt: Stmt, out: &mut Vec<Stmt>) {
        let expansion = match &stmt {
            Stmt::Expr(expr) => self.take_call(expr),
            _ => None,
        };
        match expansion {
            None => {
                self.expand_stmt(&mut stmt);
                out.push(stmt);
            }
            Some(Expansion::Empty) => {}
            Some(Expansion::Expr(mut expr)) => {
                self.nested(|this| this.expand_expr(&mut expr));
                out.push(Stmt::Expr(expr));
            }
            Some(Expansion::Stmts(stmts)) => self.nested(|this| {
                for stmt in stmts {
                    this.expand_stmt_into(stmt, out);
                }
            }),
        }
    }

    fn expand_stmt(&mut self, stmt: &mut Stmt) {
        match stmt {
            Stmt::Binding(binding) => self.expand_binding(binding),
            Stmt::Destructure { value, .. } => self.expand_expr(value),
            Stmt::Expr(expr) | Stmt::Fail(expr, _) | Stmt::Claim { value: expr, .. } => {
                self.expand_expr(expr);
            }
            Stmt::Return(value, _) | Stmt::Panic(value, _) => {
                if let Some(value) = value {
                    self.expand_expr(value);
                }
            }
            Stmt::Ensure {
                cond, else_block, ..
            } => {
                self.expand_expr(cond);
                self.expand_block(else_block);
            }
            Stmt::Each { iter, body, .. } => {
                self.expand_expr(iter);
                self.expand_block(body);
            }
            Stmt::While { cond, body, .. } => {
                self.expand_expr(cond);
                self.expand_block(body);
            }
            Stmt::Loop { body, .. } | Stmt::Scope { body, .. } => self.expand_block(body),
            Stmt::Break(_) | Stmt::Continue(_) => {}
            Stmt::MultiAssign {
                targets, values, ..
            } => {
                for expr in targets.iter_mut().chain(values.iter_mut()) {
                    self.expand_expr(expr);
                }
            }
            Stmt::Guarded { stmt, cond, .. } => {
                self.expand_stmt(stmt);
                self.expand_expr(cond);
            }
            Stmt::When { subjects, arms, .. } => {
                for subject in subjects {
                    self.expand_expr(subject);
                }
                for arm in arms {
                    self.expand_pattern(&mut arm.pattern);
                    self.expand_expr(&mut arm.body);
                }
            }
            Stmt::Comptime(comptime) => match comptime {
                ComptimeStmt::Block(block, _) => self.expand_block(block),
                ComptimeStmt::If {
                    cond,
                    then_block,
                    else_block,
                    ..
                } => {
                    self.expand_expr(cond);
                    self.expand_block(then_block);
                    if let Some(block) = else_block {
                        self.expand_block(block);
                    }
                }
                ComptimeStmt::Each { iter, body, .. } => {
                    self.expand_expr(iter);
                    self.expand_block(body);
                }
            },
        }
    }

    fn expand_pattern(&mut self, pattern: &mut WhenPattern) {
        match pattern {
            WhenPattern::Expr(expr) | WhenPattern::After(expr) => self.expand_expr(expr),
            WhenPattern::Tuple { elems, .. } => {
                for elem in elems {
                    self.expand_pattern(elem);
                }
            }
            WhenPattern::Else | WhenPattern::VariantBind { .. } => {}
        }
    }

    fn expand_expr(&mut self, expr: &mut Expr) {
        if let Some(expansion) = self.take_call(expr) {
            let span = expr.span();
            *expr = match expansion {
                Expansion::Empty => Expr::None(span),
                Expansion::Expr(inner) => inner,
                Expansion::Stmts(stmts) => Expr::Block(Block { stmts, span }),
            };
            self.nested(|this| this.expand_expr(expr));
            return;
        }
        match expr {
            Expr::Ident(..)
            | Expr::Int(..)
            | Expr::Float(..)
            | Expr::Bool(..)
            | Expr::String(..)
            | Expr::None(_)
            | Expr::Embed { .. }
            | Expr::It(_)
            | Expr::IndexIdent(_)
            | Expr::ErrIdent(_)
            | Expr::ComptimeRef { .. }
            | Expr::GoalType(_)
            | Expr::MacroCall(_) => {}
            Expr::Applied { expr, .. } => self.expand_expr(expr),
            Expr::Binary { left, right, .. } | Expr::Or { left, right, .. } => {
                self.expand_expr(left);
                self.expand_expr(right);
            }
            Expr::Assign { target, value, .. } => {
                self.expand_expr(target);
                self.expand_expr(value);
            }
            Expr::Unary { expr: inner, .. }
            | Expr::Await(inner, _)
            | Expr::Spawn { body: inner, .. }
            | Expr::Shared { value: inner, .. }
            | Expr::Duration { value: inner, .. }
            | Expr::Quote { body: inner, .. }
            | Expr::Splice { code: inner, .. }
            | Expr::Field { base: inner, .. }
            | Expr::Chan {
                capacity: inner, ..
            } => self.expand_expr(inner),
            Expr::Call { callee, args, .. } => {
                self.expand_expr(callee);
                for arg in args {
                    self.expand_expr(arg);
                }
            }
            Expr::Pipeline { base, args, .. } => {
                self.expand_expr(base);
                for arg in args {
                    self.expand_expr(arg);
                }
            }
            Expr::NamedVariant { args, .. } | Expr::Array(args, _) | Expr::Text(args, _) => {
                for arg in args {
                    self.expand_expr(arg);
                }
            }
            Expr::Slice {
                base, start, end, ..
            } => {
                self.expand_expr(base);
                self.expand_expr(start);
                self.expand_expr(end);
            }
            Expr::Index { base, index, .. } => {
                self.expand_expr(base);
                self.expand_expr(index);
            }
            Expr::ComptimeField { base, field, .. } => {
                self.expand_expr(base);
                self.expand_expr(field);
            }
            Expr::ArrayRepeat { value, len, .. } => {
                self.expand_expr(value);
                self.expand_expr(len);
            }
            Expr::Range { start, end, .. } => {
                self.expand_expr(start);
                self.expand_expr(end);
            }
            Expr::Ternary {
                cond,
                then_expr,
                else_expr,
                ..
            } => {
                self.expand_expr(cond);
                self.expand_expr(then_expr);
                self.expand_expr(else_expr);
            }
            Expr::Map(entries, _) => {
                for entry in entries {
                    if let MapKey::Expr(key) = &mut entry.key {
                        self.expand_expr(key);
                    }
                    self.expand_expr(&mut entry.value);
                }
            }
            Expr::Record(fields, _)
            | Expr::StructLit { fields, .. }
            | Expr::InferredStruct { fields, .. } => {
                for field in fields {
                    self.expand_expr(&mut field.value);
                }
            }
            Expr::If {
                cond,
                then_block,
                else_block,
                ..
            }
            | Expr::ComptimeIf {
                cond,
                then_block,
                else_block,
                ..
            } => {
                self.expand_expr(cond);
                self.expand_block(then_block);
                if let Some(block) = else_block {
                    self.expand_block(block);
                }
            }
            Expr::Block(block) | Expr::ComptimeBlock { body: block, .. } => {
                self.expand_block(block)
            }
            Expr::OrErr { left, body, .. } => {
                self.expand_expr(left);
                self.expand_block(body);
            }
            Expr::ComptimeEach { iter, body, .. } => {
                self.expand_expr(iter);
                self.expand_block(body);
            }
            Expr::Lambda { body, .. } => self.expand_fn_body(body),
            Expr::Panic { message, .. } => {
                if let Some(message) = message {
                    self.expand_expr(message);
                }
            }
        }
    }
}

// ------------------------------------------------------------------ token helpers

/// Words usable as identifiers in fragments (`ident`, `path`).
fn is_word(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Ident
            | TokenKind::State
            | TokenKind::Test
            | TokenKind::Use
            | TokenKind::Type
            | TokenKind::Code
            | TokenKind::Trait
            | TokenKind::After
    )
}

fn path_end(tokens: &[Token], pos: usize) -> Option<usize> {
    if !is_word(tokens.get(pos)?.kind) {
        return None;
    }
    let mut end = pos + 1;
    while tokens.get(end).map(|t| t.kind) == Some(TokenKind::Dot)
        && tokens.get(end + 1).is_some_and(|t| is_word(t.kind))
    {
        end += 2;
    }
    Some(end)
}

fn literal_end(tokens: &[Token], pos: usize) -> Option<usize> {
    match tokens.get(pos)?.kind {
        TokenKind::Int
        | TokenKind::Float
        | TokenKind::String
        | TokenKind::True
        | TokenKind::False
        | TokenKind::None => Some(pos + 1),
        TokenKind::Minus => matches!(
            tokens.get(pos + 1).map(|t| t.kind),
            Some(TokenKind::Int | TokenKind::Float)
        )
        .then_some(pos + 2),
        _ => None,
    }
}

/// Index of the bracket closing the one at `open`.
fn matching_close(tokens: &[Token], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (index, tok) in tokens.iter().enumerate().skip(open) {
        match tok.kind {
            kind if kind.opens() => depth += 1,
            kind if kind.closes() => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

/// `sep? op` after a `$( … )` group: separator, operator, next index.
fn repetition_suffix(tokens: &[Token], at: usize) -> Option<(Option<Token>, RepOp, usize)> {
    let first = tokens.get(at)?;
    if let Some(op) = RepOp::of(first.kind) {
        return Some((None, op, at + 1));
    }
    let op = RepOp::of(tokens.get(at + 1)?.kind)?;
    Some((Some(*first), op, at + 2))
}

fn pattern_names(nodes: &[PatNode], out: &mut Vec<SymId>) {
    for node in nodes {
        match node {
            PatNode::Tok(_) => {}
            PatNode::Frag { name, .. } => out.push(*name),
            PatNode::Rep { body, .. } => pattern_names(body, out),
        }
    }
}

fn template_vars(nodes: &[TplNode], out: &mut Vec<SymId>) {
    for node in nodes {
        match node {
            TplNode::Tok { .. } => {}
            TplNode::Var { name, .. } => {
                if !out.contains(name) {
                    out.push(*name);
                }
            }
            TplNode::Rep { body, .. } => template_vars(body, out),
        }
    }
}

/// What one use of a macro made so far.
#[derive(Default)]
struct TemplateNames {
    /// Names of its own for `$name`s that no fragment has.
    made: HashMap<SymId, SymId>,
    /// Where the fragments begin that are in the result already.
    used: HashSet<Span>,
}

/// `copy`: the number of this use, if it is not the first one.
fn push_capture(capture: &Capture, line_start: bool, copy: Option<u32>, out: &mut TokenStream) {
    let placed = |span: Span| copy.map_or(span, |copy| span.in_copy(copy));
    let (Some(first), Some(last)) = (capture.tokens.first(), capture.tokens.last()) else {
        return;
    };
    let grouped = capture.kind.is_grouped() && capture.tokens.len() > 1;
    if grouped {
        let at = Span {
            hi: first.span.lo,
            ..first.span
        };
        out.push(Token::new(TokenKind::LParen, placed(at)), line_start);
    }
    for (index, tok) in capture.tokens.iter().enumerate() {
        let flag = if index == 0 {
            line_start && !grouped
        } else {
            capture.line_starts[index]
        };
        let mut tok = *tok;
        tok.span = placed(tok.span);
        out.push(tok, flag);
    }
    if grouped {
        let at = Span {
            lo: last.span.hi,
            ..last.span
        };
        out.push(Token::new(TokenKind::RParen, placed(at)), false);
    }
}

/// Split at top-level commas.
fn split_args(tokens: &[Token]) -> Vec<&[Token]> {
    if tokens.is_empty() {
        return Vec::new();
    }
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (index, tok) in tokens.iter().enumerate() {
        match tok.kind {
            kind if kind.opens() => depth += 1,
            kind if kind.closes() => depth = depth.saturating_sub(1),
            TokenKind::Comma if depth == 0 => {
                parts.push(&tokens[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    parts.push(&tokens[start..]);
    parts
}

/// Contents of each top-level `( … )` group in `tokens`.
fn top_level_groups(tokens: &[Token]) -> Vec<&[Token]> {
    let mut groups = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        if tokens[index].kind == TokenKind::LParen
            && let Some(close) = matching_close(tokens, index)
        {
            groups.push(&tokens[index + 1..close]);
            index = close + 1;
            continue;
        }
        index += 1;
    }
    groups
}

/// Span covering the caller-written tokens of `tokens`.
fn caller_span(tokens: &[Token]) -> Option<Span> {
    let mut inside = tokens
        .iter()
        .map(|tok| tok.span)
        .filter(|span| span.expansion_mark() == 0 && span.lo != span.hi);
    let first = inside.next()?;
    Some(inside.fold(first, Span::merge))
}

fn needs_space(prev: TokenKind, next: TokenKind) -> bool {
    use TokenKind as K;
    if matches!(
        prev,
        K::LParen | K::LBracket | K::Dot | K::At | K::Hash | K::Dollar | K::Bang
    ) {
        return false;
    }
    if matches!(
        next,
        K::RParen | K::RBracket | K::Comma | K::Dot | K::Colon | K::Semicolon
    ) {
        return false;
    }
    if matches!(next, K::LParen | K::LBracket)
        && matches!(prev, K::Ident | K::RParen | K::RBracket | K::String)
    {
        return false;
    }
    !(prev == K::DotDot || next == K::DotDot || next == K::Question)
}

fn punct_text(kind: TokenKind) -> Option<&'static str> {
    use TokenKind as K;
    Some(match kind {
        K::Plus => "+",
        K::Minus => "-",
        K::Star => "*",
        K::Slash => "/",
        K::Percent => "%",
        K::Eq => "=",
        K::EqEq => "==",
        K::NotEq => "!=",
        K::Lt => "<",
        K::LtEq => "<=",
        K::Gt => ">",
        K::GtEq => ">=",
        K::PlusEq => "+=",
        K::MinusEq => "-=",
        K::StarEq => "*=",
        K::SlashEq => "/=",
        K::PercentEq => "%=",
        K::AmpEq => "&=",
        K::PipeEq => "|=",
        K::CaretEq => "^=",
        K::ShlEq => "<<=",
        K::ShrEq => ">>=",
        K::UShrEq => ">>>=",
        K::Dot => ".",
        K::DotDot => "..",
        K::Comma => ",",
        K::Semicolon => ";",
        K::Colon => ":",
        K::Question => "?",
        K::Bang => "!",
        K::At => "@",
        K::Hash => "#",
        K::Dollar => "$",
        K::QuoteStart => "'{",
        K::SpliceStart => "${",
        K::FatArrow => "=>",
        K::Pipe => "|",
        K::Amp => "&",
        K::Caret => "^",
        K::Tilde => "~",
        K::AmpAmp => "&&",
        K::PipePipe => "||",
        K::LessLess => "<<",
        K::GreaterGreater => ">>",
        K::GreaterGreaterGreater => ">>>",
        K::LParen => "(",
        K::RParen => ")",
        K::LBrace => "{",
        K::RBrace => "}",
        K::LBracket => "[",
        K::RBracket => "]",
        _ => return None,
    })
}

fn keyword_text(kind: TokenKind) -> Option<&'static str> {
    RESERVED_KEYWORDS
        .iter()
        .copied()
        .find(|word| TokenKind::from_ident(word) == kind)
}

/// Encode text as string-token contents (the lexer's escaped form).
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch => out.push(ch),
        }
    }
    out
}

/// Decode string-token contents. Interpolation holes stay as written.
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('0') => out.push('\0'),
            Some('x') => {
                let hex: String = chars.by_ref().take(2).collect();
                if let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    out.push(ch);
                }
            }
            Some('u') => {
                let hex: String = chars
                    .by_ref()
                    .skip_while(|c| *c == '{')
                    .take_while(|c| *c != '}')
                    .collect();
                if let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    out.push(ch);
                }
            }
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests;
