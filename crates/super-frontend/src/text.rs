//! String literals: escapes, and the `{…}` holes of interpolated text.
//!
//! The parser turns `"total {a + b}"` into [`Expr::Text`](crate::ast::Expr::Text), so every
//! later pass sees the code in a hole as the expression it is. A plain literal keeps its text
//! as written; [`decode`] gives its value and [`encode`] is the way back.

use std::ops::Range;
use super_core::Interner;
use super_core::names::SCOPE_MARK;

/// Value of literal text: escapes decoded, every other character as it is.
pub fn decode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let Some(escape) = rest.chars().next() else {
            out.push('\\');
            break;
        };
        rest = &rest[escape.len_utf8()..];
        match escape {
            'n' => out.push('\n'),
            't' => out.push('\t'),
            'r' => out.push('\r'),
            '0' => out.push('\0'),
            '\\' | '"' | '\'' | '{' | '}' => out.push(escape),
            'x' => match rest
                .get(..2)
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
            {
                Some(byte) if byte < 0x80 => {
                    out.push(byte as char);
                    rest = &rest[2..];
                }
                _ => out.push_str("\\x"),
            },
            'u' => match unicode_escape(rest) {
                Some((decoded, len)) => {
                    out.push(decoded);
                    rest = &rest[len..];
                }
                None => out.push_str("\\u"),
            },
            // The lexer reported it; keep the text recognisable.
            other => {
                out.push('\\');
                out.push(other);
            }
        }
    }
    out.push_str(rest);
    out
}

/// `{1F600}…`: the character and the length of its escape.
fn unicode_escape(rest: &str) -> Option<(char, usize)> {
    let body = rest.strip_prefix('{')?;
    let close = body.find('}')?;
    let scalar = u32::from_str_radix(&body[..close], 16).ok()?;
    Some((char::from_u32(scalar)?, close + 2))
}

/// Literal text whose [`decode`]d value is `value`, without a hole in it.
pub fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        if matches!(c, '\\' | '"' | '{' | '}') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Where the `{…}` of literal text are, without their braces. Whether one of them is a hole or
/// just text is for its content to say: `{"a": 1}`, `{}` and `{2,3}` are not expressions.
pub fn braces(raw: &str) -> Vec<Range<usize>> {
    scan(raw).0
}

/// Where the code of a hole begins that the text ends in the middle of, like `"{names.join("`.
pub fn cut_hole(raw: &str) -> Option<usize> {
    scan(raw).1
}

fn scan(raw: &str) -> (Vec<Range<usize>>, Option<usize>) {
    let bytes = raw.as_bytes();
    let mut out = Vec::new();
    let mut cut = None;
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => {
                at += 1;
                // The braces of `\u{…}` belong to the escape.
                if bytes.get(at) == Some(&b'u')
                    && let Some((_, len)) = unicode_escape(&raw[at + 1..])
                {
                    at += len;
                }
                at += 1;
            }
            // `{{name}}` is how templates are written.
            b'{' if bytes.get(at + 1) == Some(&b'{') => {
                while bytes.get(at) == Some(&b'{') {
                    at += 1;
                }
            }
            b'{' => match closing(bytes, at + 1) {
                Some(end) => {
                    if is_hole(&raw[at + 1..end]) {
                        out.push(at + 1..end);
                    }
                    at = end + 1;
                }
                None => {
                    at += 1;
                    let named = |c: &u8| c.is_ascii_alphabetic() || *c == b'_' || *c == b'@';
                    if bytes.get(at).is_some_and(named) {
                        cut.get_or_insert(at);
                    }
                }
            },
            _ => at += 1,
        }
    }
    (out, cut)
}

/// Does a `{` in the literal text `raw` stay open?
pub fn leaves_brace_open(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    let opened = |at: &usize| bytes[*at] == b'{' && (*at == 0 || bytes[at - 1] != b'\\');
    (0..bytes.len())
        .rfind(opened)
        .is_some_and(|at| closing(bytes, at + 1).is_none())
}

/// Index of the `}` that closes a brace opened just before `from`.
fn closing(bytes: &[u8], from: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut quoted = false;
    let mut at = from;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' if bytes.get(at + 1) == Some(&b'"') => {
                quoted = !quoted;
                at += 1;
            }
            b'{' if !quoted => depth += 1,
            b'}' if !quoted => {
                depth -= 1;
                if depth == 0 {
                    return Some(at);
                }
            }
            _ => {}
        }
        at += 1;
    }
    None
}

fn is_hole(inner: &str) -> bool {
    !inner
        .bytes()
        .all(|c| c.is_ascii_digit() || c == b',' || c.is_ascii_whitespace())
}

/// The code of a hole without the backslashes in front of its quotes, and for each byte of it
/// (and one past the end) its offset in `inner`.
pub fn hole_code(inner: &str) -> (String, Vec<u32>) {
    let mut code = String::with_capacity(inner.len());
    let mut offsets = Vec::with_capacity(inner.len() + 1);
    let mut chars = inner.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        if c == '\\' && chars.peek().is_some_and(|(_, next)| *next == '"') {
            continue;
        }
        offsets.extend((0..c.len_utf8()).map(|i| (at + i) as u32));
        code.push(c);
    }
    offsets.push(inner.len() as u32);
    (code, offsets)
}

/// Value of the literal `sym`.
pub fn value(sym: super_core::SymId, interner: &Interner) -> String {
    decode(interner.resolve(sym))
}

/// Whether `c` can be part of a name, counting the mark that keeps files apart.
pub fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == SCOPE_MARK
}

#[cfg(test)]
mod tests {
    use super::*;

    fn holes(raw: &str) -> Vec<&str> {
        braces(raw).into_iter().map(|r| &raw[r]).collect()
    }

    #[test]
    fn escapes_have_their_value() {
        assert_eq!(decode(r"a\n\t\\\{\}\x41\u{e9}é"), "a\n\t\\{}Aéé");
        assert_eq!(decode("plain"), "plain");
    }

    #[test]
    fn encoding_is_undone_by_decoding() {
        for text in ["", "a{b}c", r"\d+\", "\"quoted\"", "}{", "é\n"] {
            assert_eq!(decode(&encode(text)), text);
            assert!(braces(&encode(text)).is_empty(), "{text}");
        }
    }

    #[test]
    fn a_text_that_ends_in_code() {
        assert_eq!(cut_hole(r#"a {names.join("#), Some(3));
        assert_eq!(cut_hole("{x} {y"), Some(5));
        for whole in [
            r"\{names",
            "{",
            "{ x",
            "{{name",
            r#"{\"a\": "#,
            "{a}",
            "{2,",
            r"\u{41",
        ] {
            assert_eq!(cut_hole(whole), None, "{whole}");
        }
    }

    #[test]
    fn braces_that_may_hold_code() {
        assert_eq!(holes("{a} and {b.c}"), ["a", "b.c"]);
        assert_eq!(holes(r#"{f(\"}\")}x"#), [r#"f(\"}\")"#]);
        assert_eq!(holes(r"\{a\} \u{41} {} {2,3}"), Vec::<&str>::new());
        assert_eq!(holes("{{name}} {x"), Vec::<&str>::new());
        assert_eq!(holes("{when a { 1 }}"), ["when a { 1 }"]);
    }

    #[test]
    fn offsets_survive_unescaping() {
        let (code, offsets) = hole_code(r#"f(\"a\")"#);
        assert_eq!(code, r#"f("a")"#);
        assert_eq!(offsets, [0, 1, 3, 4, 6, 7, 8]);
    }
}
