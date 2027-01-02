//! Lexical tokens for Super.

use super_core::{Interner, Span, SymId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    // Punctuation
    Plus,                  // +
    Minus,                 // -
    Star,                  // *
    Slash,                 // /
    Percent,               // %
    Eq,                    // =
    EqEq,                  // ==
    NotEq,                 // !=
    Lt,                    // <
    LtEq,                  // <=
    Gt,                    // >
    GtEq,                  // >=
    PlusEq,                // +=
    MinusEq,               // -=
    StarEq,                // *=
    SlashEq,               // /=
    PercentEq,             // %=
    AmpEq,                 // &=
    PipeEq,                // |=
    CaretEq,               // ^=
    ShlEq,                 // <<=
    ShrEq,                 // >>=
    UShrEq,                // >>>=
    Dot,                   // .
    DotDot,                // ..
    Comma,                 // ,
    Semicolon,             // ;
    Colon,                 // :
    Question,              // ?
    Bang,                  // !
    At,                    // @
    Hash,                  // #
    Dollar,                // $
    QuoteStart,            // '{
    SpliceStart,           // ${
    FatArrow,              // =>
    Pipe,                  // |
    Amp,                   // &
    Caret,                 // ^
    Tilde,                 // ~
    AmpAmp,                // &&
    PipePipe,              // ||
    LessLess,              // <<
    GreaterGreater,        // >>
    GreaterGreaterGreater, // >>>

    LParen,   // (
    RParen,   // )
    LBrace,   // {
    RBrace,   // }
    LBracket, // [
    RBracket, // ]

    // Keywords
    When,
    /// Channel / concurrency multiplex (`select { recv => … after … => … }`).
    /// Replaces subject-less `when { … }` (A3); `when` without a subject remains accepted.
    Select,
    Ensure,
    Else,
    Each,
    For,
    /// `par 0..N { … }` — parallel loop (replaces `for parallel`).
    Par,
    While,
    Loop,
    Break,
    Continue,
    In,
    Return,
    Fail,
    /// Unrecoverable abort (`panic` / `panic "msg"`). Distinct from `fail` (`T!`).
    Panic,
    None,
    Or,
    Err,
    Test,
    If,
    State,
    Await,
    Use,
    Embed,
    True,
    False,
    Scope,
    Spawn,
    Parallel,
    Chan,
    Shared,
    After,
    Type,
    Code,
    /// `+Name = trait { … }` — a method contract.
    Trait,

    // Literals / identifiers
    Ident,
    Int,
    Float,
    String,

    /// `//# …` executable meta-comment (content in `sym`, excluding `//#` prefix).
    MetaCommentLine,
    /// `/*# … #*/` executable meta-comment block.
    MetaCommentBlock,
    /// Outer documentation: `///` line or `/** … */` block. Body text is in `sym`.
    DocOuter,
    /// Inner documentation: `//!` line or `/*! … */` block. Body text is in `sym`.
    DocInner,

    Eof,
    Error,
}

impl TokenKind {
    /// Does this begin a group that a closing bracket ends?
    pub fn opens(self) -> bool {
        matches!(
            self,
            Self::LParen | Self::LBracket | Self::LBrace | Self::QuoteStart | Self::SpliceStart
        )
    }

    /// Does this end a group?
    pub fn closes(self) -> bool {
        matches!(self, Self::RParen | Self::RBracket | Self::RBrace)
    }

    /// Punctuation as it is written; other kinds by a word for them.
    pub fn text(self) -> &'static str {
        match self {
            Self::Plus => "+",
            Self::Eq => "=",
            Self::Dot => ".",
            Self::Colon => ":",
            Self::Hash => "#",
            Self::FatArrow => "=>",
            Self::Pipe => "|",
            Self::LParen => "(",
            Self::RParen => ")",
            Self::LBrace => "{",
            Self::RBrace => "}",
            Self::LBracket => "[",
            Self::RBracket => "]",
            Self::Else => "else",
            Self::In => "in",
            Self::Trait => "trait",
            _ => "another token",
        }
    }

    pub fn from_ident(name: &str) -> Self {
        match name {
            "when" => Self::When,
            "select" => Self::Select,
            "ensure" => Self::Ensure,
            "else" => Self::Else,
            "each" => Self::Each,
            "for" => Self::For,
            "par" => Self::Par,
            "while" => Self::While,
            "loop" => Self::Loop,
            "break" => Self::Break,
            "continue" => Self::Continue,
            "in" => Self::In,
            "return" => Self::Return,
            "fail" => Self::Fail,
            "panic" => Self::Panic,
            "none" => Self::None,
            "or" => Self::Or,
            "err" => Self::Err,
            "test" => Self::Test,
            "if" => Self::If,
            "state" => Self::State,
            "await" => Self::Await,
            "use" => Self::Use,
            "embed" => Self::Embed,
            "true" => Self::True,
            "false" => Self::False,
            "scope" => Self::Scope,
            "spawn" => Self::Spawn,
            "parallel" => Self::Parallel,
            "chan" => Self::Chan,
            "shared" => Self::Shared,
            "after" => Self::After,
            "type" => Self::Type,
            "Code" => Self::Code,
            "trait" => Self::Trait,
            _ => Self::Ident,
        }
    }
}

/// Every reserved keyword, in the order the specification lists them.
pub const RESERVED_KEYWORDS: &[&str] = &[
    "after", "await", "break", "chan", "Code", "continue", "each", "else", "embed", "ensure",
    "err", "fail", "false", "for", "if", "in", "loop", "none", "or", "panic", "par", "parallel",
    "return", "scope", "select", "shared", "spawn", "state", "test", "trait", "true", "type",
    "use", "when", "while",
];

/// Keywords that only have meaning in one grammatical position and are ordinary
/// identifiers everywhere else. The parser asks this table instead of comparing
/// identifier text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextualKeyword {
    /// `use m.{a as b}` / `use m as n` — import rename.
    As,
    /// Implicit element in `for`, `when`, and pipeline closures.
    It,
    /// Implicit position in `for` and pipeline closures.
    Index,
    /// Receiver parameter of a method (`self` / `@self`).
    SelfValue,
    /// `_` — wildcard pattern and inferred type.
    Underscore,
}

impl ContextualKeyword {
    pub const ALL: [ContextualKeyword; 5] = [
        ContextualKeyword::As,
        ContextualKeyword::It,
        ContextualKeyword::Index,
        ContextualKeyword::SelfValue,
        ContextualKeyword::Underscore,
    ];

    pub fn from_text(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kw| kw.as_str() == text)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            ContextualKeyword::As => "as",
            ContextualKeyword::It => "it",
            ContextualKeyword::Index => "index",
            ContextualKeyword::SelfValue => "self",
            ContextualKeyword::Underscore => "_",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
    pub sym: Option<SymId>,
}

impl Token {
    /// Say that the word was written in `file`, wherever a macro puts it: a name, or a text with
    /// names in its holes. Words with a meaning of their own stay as they are.
    pub(crate) fn write_in(&mut self, file: u32, interner: &mut Interner) {
        let Some(sym) = self.sym else { return };
        let text = interner.resolve(sym);
        let has_names = match self.kind {
            TokenKind::Ident => {
                ContextualKeyword::from_text(text).is_none()
                    && !crate::parser::is_builtin_type(text)
            }
            TokenKind::String => text.contains('{'),
            _ => false,
        };
        if has_names {
            let text = super_core::names::written_in(text, file);
            self.sym = Some(interner.intern(&text));
        }
    }

    pub fn new(kind: TokenKind, span: Span) -> Self {
        Self {
            kind,
            span,
            sym: None,
        }
    }

    pub fn with_sym(kind: TokenKind, span: Span, sym: SymId) -> Self {
        Self {
            kind,
            span,
            sym: Some(sym),
        }
    }
}
