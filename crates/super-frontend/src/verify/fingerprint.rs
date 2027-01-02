//! What `laws.lock` remembers of a law: the hash of its tokens as they are written, its
//! attributes included. White space and comments are not part of it. A file that exists only to
//! state laws says with its own functions and types what they mean, so those that a law reaches
//! count too.
//!
//! The compiler in Super (`fingerprint.sr`) makes the same hashes.

use crate::ast::Item;
use crate::lexer::Lexer;
use crate::parser::Parser;
use crate::token::TokenKind;
use std::collections::{BTreeMap, BTreeSet};
use super_core::{Diagnostics, Interner};

/// The tokens of `source` with one space between them, without documentation. With
/// `only_signature`, up to where the body of the function begins.
fn tokens(source: &str, only_signature: bool) -> String {
    let (mut names, mut problems) = (Interner::new(), Diagnostics::new());
    let mut text = String::new();
    let mut depth = 0;
    for token in Lexer::new(source, &mut names, &mut problems).tokenize() {
        match token.kind {
            TokenKind::DocOuter | TokenKind::DocInner | TokenKind::Eof => continue,
            TokenKind::LBrace | TokenKind::FatArrow if only_signature && depth == 0 => break,
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => depth -= 1,
            _ => {}
        }
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(&source[token.span.lo.0 as usize..token.span.hi.0 as usize]);
    }
    text
}

/// What a file defines, apart from its laws and proofs: the name, and how it is written.
pub(super) fn definitions(source: &str) -> Vec<(String, &str)> {
    let (mut names, mut problems) = (Interner::new(), Diagnostics::new());
    let tokens = Lexer::new(source, &mut names, &mut problems).tokenize();
    let module = Parser::new(&tokens, source, &mut names, &mut problems).parse_module();
    let defined = module.items.iter().filter_map(|item| {
        let name = match item {
            Item::Function(f) if f.is_verify_only() => return None,
            Item::Function(f) => f.name,
            Item::Binding(b) => b.name,
            Item::Struct(s) | Item::Extend(s) => s.name,
            Item::Sum(s) => s.name,
            Item::State(s) => s.name,
            Item::Trait(t) => t.name,
            _ => return None,
        };
        let span = item.span();
        let text = source.get(span.lo.0 as usize..span.hi.0 as usize)?;
        Some((names.resolve(name).to_owned(), text))
    });
    defined.collect()
}

/// Everything in `text` that may be a name, also in the holes of a text.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|word| !word.is_empty())
}

/// The hash of the law at the beginning of `law`, which is the source from there on. `end` is how
/// long it is; the law of a contract has none, and is what stands in front of the body of the
/// function. `helpers` are the other things in the file of the law: their name and source.
pub(super) fn law_fingerprint(law: &str, end: Option<usize>, helpers: &[(String, &str)]) -> String {
    let mut said = match end {
        Some(end) => tokens(&law[..end], false),
        None => tokens(law, true),
    };
    let mut by_name: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for (name, source) in helpers {
        let known = by_name.entry(name).or_default();
        known.push(tokens(source, false));
    }
    let mut reached: BTreeSet<&str> = BTreeSet::new();
    let mut queue: Vec<&String> = vec![&said];
    while let Some(text) = queue.pop() {
        for word in words(text) {
            if let Some((name, texts)) = by_name.get_key_value(word)
                && reached.insert(name)
            {
                queue.extend(texts);
            }
        }
    }
    let mut more = String::new();
    for name in reached {
        for text in &by_name[name] {
            more.push_str(&format!("\nhelper {name}\n{text}"));
        }
    }
    said.push_str(&more);
    content_hash(said.as_bytes())
}

fn content_hash(data: &[u8]) -> String {
    let mut h0: u64 = 0xcbf29ce484222325;
    let mut h1: u64 = 0x100000001b3;
    for &b in data {
        h0 ^= u64::from(b);
        h0 = h0.wrapping_mul(0x100000001b3);
        h1 ^= u64::from(b.rotate_left(3));
        h1 = h1.wrapping_mul(0xcbf29ce484222325);
    }
    format!("{h0:016x}{h1:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn law(body: &str) -> String {
        let source = format!("#law(\"x\")\nx(n: i64) {{\n{body}\n}}");
        law_fingerprint(&source, Some(source.len()), &[])
    }

    #[test]
    fn formatting_and_comments_do_not_change_the_hash() {
        let base = law("#assert(n == n)");
        assert_eq!(base, law("\n\n    // a note\n    #assert( n  ==  n )"));
        assert_eq!(base, law("/* more */ #assert(n == n)\n/// said\n"));
    }

    #[test]
    fn every_kind_of_edit_changes_the_hash() {
        let variants = [
            "t = 0\nfor 0..3 { t += it }\n#assert(t == n)",
            "t = 0\nfor 0..4 { t += it }\n#assert(t == n)",
            "t = 0\nfor 0..3 { t -= it }\n#assert(t == n)",
            "xs = [1, 2]\n#assert(xs[0] == n)",
            "xs = [1, 2]\n#assert(xs[1] == n)",
            "xs = [1, 3]\n#assert(xs[1] == n)",
            "ensure n > 0 else { return }\n#assert(n > 0)",
            "ensure n > 0 else { panic \"no\" }\n#assert(n > 0)",
            "s = \"a b\"\n#assert(s[0..1] == \"a\")",
            "s = \"a  b\"\n#assert(s[0..1] == \"a\")",
        ];
        let hashes: BTreeSet<String> = variants.iter().map(|v| law(v)).collect();
        assert_eq!(hashes.len(), variants.len());
    }

    #[test]
    fn a_law_counts_what_it_reaches_in_its_file() {
        let with = |inner: &str, other: &str| {
            let helpers = [
                ("inner".to_owned(), inner),
                ("outer".to_owned(), "outer(n: i64) : i64 => inner(n)"),
                ("other".to_owned(), other),
            ];
            let law = "#law(\"x\")\nx(n: i64) { #assert(outer(n) == n) }";
            law_fingerprint(law, Some(law.len()), &helpers)
        };
        let base = with("inner(n: i64) : i64 => n", "other() => 1");
        assert_ne!(base, with("inner(n: i64) : i64 => n + 0", "other() => 1"));
        assert_eq!(base, with("inner(n: i64) : i64 => n", "other() => 2"));
    }

    #[test]
    fn a_contract_is_what_stands_before_the_body() {
        let hash = |source: &str| law_fingerprint(source, None, &[]);
        let base = hash("#ensures(result > n)\nmore(n: i64) : i64 { n + 1 }\nnext() { 1 }");
        assert_eq!(
            base,
            hash("#ensures(result > n)\nmore(n: i64) : i64 => 1 + n")
        );
        assert_ne!(
            base,
            hash("#ensures(result >= n)\nmore(n: i64) : i64 { n + 1 }")
        );
    }
}
