//! The numbers and texts that a law mentions, which samples are made of.
//!
//! They are taken from the complete `Debug` form of the tree with spans and docs removed and names
//! spelled out. A hand-written walker has to be extended for every new node and silently ignores
//! what it forgets; this one cannot leave a node out.

use std::collections::BTreeSet;
use super_core::{Interner, SymId};

#[derive(Debug, Default)]
pub(super) struct Canon {
    pub text: String,
    pub ints: BTreeSet<i64>,
    pub strings: BTreeSet<String>,
}

pub(super) fn canon(node: &impl std::fmt::Debug, interner: &Interner) -> Canon {
    let raw = format!("{node:?}");
    let mut out = Canon::default();
    let mut rest = raw.as_str();
    while let Some(c) = rest.chars().next() {
        let word_start = !out
            .text
            .ends_with(|c: char| c.is_alphanumeric() || c == '_');
        if word_start && rest.starts_with("Span {") {
            // Spans contain no nested braces.
            let end = rest.find('}').map_or(rest.len(), |i| i + 1);
            rest = &rest[end..];
            continue;
        }
        if word_start
            && let Some(tail) = rest.strip_prefix("SymId(")
            && let Some((digits, tail)) = tail.split_once(')')
            && let Some(sym) = digits.parse().ok().and_then(SymId::from_index)
        {
            rest = tail;
            if out.text.ends_with("docs: ") {
                continue;
            }
            let name = interner.resolve(sym);
            if is_assert_report(name) {
                continue;
            }
            if out.text.ends_with("String(") {
                let text = name.replace("\\n", "\n").replace("\\t", "\t");
                out.strings
                    .insert(text.replace("\\\"", "\"").replace("\\\\", "\\"));
            }
            out.text.push_str(&format!("{name:?}"));
            continue;
        }
        if word_start
            && let Some(tail) = rest.strip_prefix("Int(")
            && let Some(n) = tail
                .split([',', ')'])
                .next()
                .and_then(|d| d.parse::<i64>().ok())
        {
            out.ints.insert(n);
        }
        out.text.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// The message `#assert` generates: `assertion failed at 12:5`, a newline, then
/// the condition's source. Literals keep their escapes as written. The position moves with unrelated edits, and the
/// condition itself is in the tree.
fn is_assert_report(text: &str) -> bool {
    text.strip_prefix("assertion failed at ")
        .and_then(|t| t.split_once("\\n"))
        .and_then(|(at, _)| at.split_once(':'))
        .is_some_and(|(line, column)| {
            [line, column]
                .iter()
                .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Lexer, Parser};
    use super_core::Diagnostics;

    #[test]
    fn literals_are_collected() {
        let mut interner = Interner::new();
        let mut diags = Diagnostics::new();
        let src = "f() {\n a = 41\n b = \"x\\n\"\n}";
        let tokens = Lexer::new(src, &mut interner, &mut diags).tokenize();
        let module = Parser::new(&tokens, src, &mut interner, &mut diags).parse_module();
        let c = canon(&module.items, &interner);
        assert!(c.ints.contains(&41));
        assert!(c.strings.contains("x\n"));
        assert!(!c.text.contains("BytePos"));
    }
}
