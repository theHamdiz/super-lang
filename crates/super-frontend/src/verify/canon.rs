//! Canonical text of AST items, for `laws.lock` hashes.
//!
//! The text is derived from the complete `Debug` form of the tree with spans
//! and docs removed and names spelled out. A hand-written walker has to be
//! extended for every new node and silently ignores what it forgets; this one
//! cannot leave a node out.

use crate::ast::Item;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use super_core::{Interner, SymId};

#[derive(Debug, Default)]
pub(super) struct Canon {
    pub text: String,
    /// Every name that occurs, including field and method names.
    pub names: BTreeSet<String>,
    pub ints: BTreeSet<i64>,
    pub strings: BTreeSet<String>,
}

pub(super) fn canon(node: &impl std::fmt::Debug, interner: &Interner) -> Canon {
    let raw = format!("{node:?}");
    let mut out = Canon::default();
    let mut gensyms: HashMap<String, usize> = HashMap::new();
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
            let shown = match gensym_base(name) {
                Some(base) => {
                    let next = gensyms.len();
                    let id = *gensyms.entry(name.to_owned()).or_insert(next);
                    format!("{base}#{id}")
                }
                None => name.to_owned(),
            };
            if out.text.ends_with("String(") {
                let plain = name.replace("\\n", "\n").replace("\\t", "\t");
                out.strings
                    .insert(plain.replace("\\\"", "\"").replace("\\\\", "\\"));
            } else {
                out.names.insert(name.to_owned());
            }
            out.text.push_str(&format!("{shown:?}"));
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

/// `__ok_17` was made by a macro expansion. The number depends on how many
/// expansions came before it anywhere in the module, so it is not content.
fn gensym_base(name: &str) -> Option<&str> {
    let (base, digits) = name.strip_prefix("__")?.rsplit_once('_')?;
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then_some(base)
}

fn item_name(item: &Item, interner: &Interner) -> Option<String> {
    let sym = match item {
        Item::Function(f) if f.is_verify_only() => return None,
        Item::Function(f) => f.name,
        Item::Binding(b) => b.name,
        Item::Struct(s) => s.name,
        Item::Sum(s) => s.name,
        Item::State(s) => s.name,
        Item::Trait(t) => t.name,
        _ => return None,
    };
    Some(interner.resolve(sym).to_owned())
}

/// Hash of a law together with every definition it reaches among `helpers`.
pub(super) fn law_fingerprint(law: &Canon, helpers: &[&Item], interner: &Interner) -> String {
    let mut by_name: BTreeMap<String, Vec<&Item>> = BTreeMap::new();
    for item in helpers {
        if let Some(name) = item_name(item, interner) {
            by_name.entry(name).or_default().push(item);
        }
    }
    let mut reached: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut queue: Vec<String> = law.names.iter().cloned().collect();
    while let Some(name) = queue.pop() {
        if reached.contains_key(&name) {
            continue;
        }
        let Some(items) = by_name.get(&name) else {
            continue;
        };
        let mut texts = Vec::new();
        for item in items {
            let c = canon(item, interner);
            queue.extend(c.names);
            texts.push(c.text);
        }
        reached.insert(name, texts);
    }
    let mut buf = law.text.clone();
    for (name, texts) in reached {
        for text in texts {
            buf.push_str(&format!("\nhelper {name}\n{text}"));
        }
    }
    content_hash(buf.as_bytes())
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
    use crate::ast::Module;
    use crate::{Lexer, Parser};
    use super_core::{Diagnostics, SourceFile};

    fn hash(src: &str) -> String {
        let source = SourceFile::new("t.law.sr", src);
        let mut interner = Interner::new();
        let mut diags = Diagnostics::new();
        let tokens = Lexer::new(&source.text, &mut interner, &mut diags).tokenize();
        let mut module: Module =
            Parser::new(&tokens, &source.text, &mut interner, &mut diags).parse_module();
        crate::macros::expand_module(&mut module, &mut interner, &mut diags);
        assert!(!diags.has_errors(), "{:?}", diags.into_vec());
        let items: Vec<&Item> = module.items.iter().collect();
        let law = module
            .items
            .iter()
            .find_map(|i| match i {
                Item::Function(f) if f.is_law() => Some(f),
                _ => None,
            })
            .expect("a law");
        law_fingerprint(&canon(law, &interner), &items, &interner)
    }

    fn law(body: &str) -> String {
        hash(&format!("#law(\"x\")\nx(n: i64) {{\n{body}\n}}\n"))
    }

    #[test]
    fn formatting_comments_and_unrelated_code_do_not_change_the_hash() {
        let base = law("#assert(n == n)");
        assert_eq!(base, law("\n\n    // a note\n    #assert( n  ==  n )"));
        let unrelated =
            "other(k: i64) { #assert(k == 1) }\n\n#law(\"x\")\nx(n: i64) {\n#assert(n == n)\n}\n";
        assert_eq!(base, hash(unrelated));
    }

    #[test]
    fn every_kind_of_edit_changes_the_hash() {
        let variants = [
            "t = 0\nfor 0..3 { t += it }\n#assert(t == n)",
            "t = 0\nfor 0..4 { t += it }\n#assert(t == n)",
            "t = 0\nfor 0..3 { t -= it }\n#assert(t == n)",
            "t = 0\nfor 0..3 { t *= it }\n#assert(t == n)",
            "t = 0\nwhile t < 3 { t += 1 }\n#assert(t == n)",
            "t = 0\nwhile t < 4 { t += 1 }\n#assert(t == n)",
            "xs = [1, 2]\n#assert(xs[0] == n)",
            "xs = [1, 2]\n#assert(xs[1] == n)",
            "xs = [1, 3]\n#assert(xs[1] == n)",
            "ensure n > 0 else { return }\n#assert(n > 0)",
            "ensure n > 1 else { return }\n#assert(n > 0)",
            "ensure n > 0 else { panic \"no\" }\n#assert(n > 0)",
            "s = \"abc\"\n#assert(s[0..1] == \"a\")",
            "s = \"abc\"\n#assert(s[0..2] == \"a\")",
            "when n {\n1 => assert_eq(n, 1)\nelse => print(n)\n}",
            "when n {\n2 => assert_eq(n, 1)\nelse => print(n)\n}",
        ];
        let hashes: BTreeSet<String> = variants.iter().map(|v| law(v)).collect();
        assert_eq!(hashes.len(), variants.len());
    }

    #[test]
    fn helpers_are_hashed_transitively() {
        let with = |inner: &str| {
            hash(&format!(
                "inner(n: i64) : i64 => {inner}\nouter(n: i64) : i64 => inner(n)\n\n#law(\"x\")\nx(n: i64) {{ #assert(outer(n) == n) }}\n"
            ))
        };
        assert_ne!(with("n"), with("n + 0"));
    }

    #[test]
    fn literals_are_collected() {
        let mut interner = Interner::new();
        let mut diags = Diagnostics::new();
        let src = "f() { a = 41; }".replace(';', "\n");
        let tokens = Lexer::new(&src, &mut interner, &mut diags).tokenize();
        let module = Parser::new(&tokens, &src, &mut interner, &mut diags).parse_module();
        let c = canon(&module.items, &interner);
        assert!(c.ints.contains(&41));
        assert!(c.names.contains("a"));
        assert!(!c.text.contains("BytePos"));
    }
}
