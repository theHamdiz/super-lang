//! The editors in `editors/` know the language that the compiler accepts.

use std::fs;
use std::path::{Path, PathBuf};
use super_core::traits::CORE_TRAITS;
use super_frontend::intrinsics::ATTRIBUTE_MACROS;
use super_frontend::token::RESERVED_KEYWORDS;

fn editors() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../editors")
}

fn read(file: &str) -> String {
    fs::read_to_string(editors().join(file)).unwrap_or_else(|e| panic!("{file}: {e}"))
}

const TEXTMATE: &str = "vscode/syntaxes/super.tmLanguage.json";
const TREE_SITTER: &str = "tree-sitter-super/grammar.js";

#[test]
fn the_highlighters_know_every_word() {
    let words = (RESERVED_KEYWORDS.iter().copied())
        .chain(["as", "it", "index"])
        .chain(CORE_TRAITS.iter().map(|t| t.name));
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let [textmate, tree_sitter] = [TEXTMATE, TREE_SITTER].map(read);
    for word in words {
        assert!(
            textmate
                .replace("\\b", " ")
                .split(|c| !is_word(c))
                .any(|w| w == word),
            "{TEXTMATE} lacks `{word}`"
        );
        assert!(
            tree_sitter.contains(&format!("'{word}'")),
            "{TREE_SITTER} lacks `{word}`"
        );
    }
    let book = read("../book/syntaxes/super.sublime-syntax");
    for word in RESERVED_KEYWORDS {
        let known = book.split(|c| !is_word(c)).any(|w| w == *word);
        assert!(known, "the highlighter of the book lacks `{word}`");
    }
    for name in ATTRIBUTE_MACROS {
        assert!(textmate.contains(name), "{TEXTMATE} lacks `#{name}`");
    }
}

#[test]
fn copies_are_the_same() {
    for (a, b) in [
        (
            TEXTMATE,
            "textmate/Super.tmbundle/Syntaxes/Super.tmLanguage.json",
        ),
        (
            "vscode/snippets/super.json",
            "textmate/Super.tmbundle/Snippets/super.json",
        ),
        (
            "vscode/snippets/super.json",
            "zed/languages/super/snippets.json",
        ),
        (
            "tree-sitter-super/queries/highlights.scm",
            "zed/languages/super/highlights.scm",
        ),
    ] {
        assert!(read(a) == read(b), "{a} and {b} differ");
    }
}

/// A snippet with `values` in its fields.
fn fill(body: &str, values: &[&str]) -> String {
    let mut out = String::new();
    let mut rest = body;
    while let Some(start) = rest.find("${") {
        let end = start + rest[start..].find('}').unwrap();
        let field: usize = rest[start + 2..=start + 2].parse().unwrap();
        out.push_str(&rest[..start]);
        out.push_str(values[field - 1]);
        rest = &rest[end + 1..];
    }
    out + rest
}

#[test]
fn every_snippet_compiles() {
    let programs: &[(&str, &[&str], &str)] = &[
        (
            "Use module",
            &["std.net.http"],
            "HERE\nmain() { print(http.ok(1).status) }",
        ),
        ("Doc comment", &["Start."], "HERE\nmain() {}"),
        (
            "Generic type",
            &["Stack", "T", "items"],
            "HERE\nmain() { print(Stack[i64]{items: [1]}) }",
        ),
        (
            "Generic function",
            &["same", "T", "Ord", "a", "a"],
            "HERE\nmain() { print(same(1)) }",
        ),
        (
            "Trait with a default",
            &["Shape", "area", "f64", "text", "\"{self.area()}\""],
            "HERE\nDot: Shape = { area(self) : f64 => 0.0 }\nmain() { print(Dot{}.text()) }",
        ),
        (
            "Trait with a type",
            &["Container", "Item", "LIMIT", "100", "first"],
            "HERE\nOne: Container = {\n    Item: type = str\n    first(self) : str => \"a\"\n}\n\
             main() { print(\"{One{}.first()} {One.LIMIT}\") }",
        ),
        (
            "Extension",
            &["User", "Loud", "shout", "str", "self.name"],
            "User = { name: str }\nLoud = trait { shout(self) : str }\nHERE\n\
             main() { print(User{name: \"a\"}.shout()) }",
        ),
        (
            "Inline function",
            &["f", "a: i64", "a + 1"],
            "HERE\nmain() { print(f(1)) }",
        ),
        ("Stack array", &["0", "4"], "main() { print(HERE) }"),
        (
            "Parallel range",
            &["9", "n", "it"],
            "main() {\n    n = 0\nHERE\n    print(n)\n}",
        ),
        (
            "Loop for a proof",
            &["i", "9", "i >= 0", "print(i)"],
            "main() { HERE }",
        ),
        ("Loop forever", &["break"], "main() { HERE }"),
        (
            "Mutable borrow param",
            &["xs"],
            "f(HERE: _) { @xs.push(1) }\nmain() {\n    ys = [0]\n    f(@ys)\n}",
        ),
        ("Ternary", &["1 < 2", "1", "2"], "main() { print(HERE) }"),
        ("Postfix if", &["return", "1 < 2"], "main() { HERE }"),
        ("Re-export", &["std.net.http"], "HERE\nmain() {}"),
        (
            "Closure",
            &["x", "x + 1"],
            "main() { print([1].map(HERE)) }",
        ),
        ("Test", &["adds", "1 + 1", "2"], "HERE\nmain() {}"),
        (
            "Sum type",
            &["A", "B", "C", "n: i64"],
            "HERE\nmain() { print(A.C(1)) }",
        ),
        (
            "Type with a condition",
            &["Month", "i64", "1 <= it && it <= 12"],
            "HERE\nmain() { print(Month.of(3) or 1) }",
        ),
        (
            "Route",
            &["get", "/a", "h", "req", "ok: true"],
            "use std.net.http\nHERE\nmain() { h(Request.{}) }",
        ),
    ];
    let snippets: serde_json::Value =
        serde_json::from_str(&read("vscode/snippets/super.json")).unwrap();
    let snippets = snippets.as_object().unwrap();
    assert_eq!(snippets.len(), programs.len(), "a snippet has no test");
    for (name, values, around) in programs {
        let lines = snippets[*name]["body"].as_array().unwrap();
        let lines: Vec<_> = lines.iter().map(|line| line.as_str().unwrap()).collect();
        let program = around.replace("HERE", &fill(&lines.join("\n"), values));
        let file = std::env::temp_dir().join("super-snippet.sr");
        let found = super_frontend::analyze_project_text(&file, program.as_str());
        let errors: Vec<_> = (found.diagnostics.iter())
            .filter(|d| d.severity == super_core::Severity::Error)
            .map(|d| d.message.clone())
            .collect();
        assert!(errors.is_empty(), "{name}:\n{program}\n{errors:?}");
    }
}
