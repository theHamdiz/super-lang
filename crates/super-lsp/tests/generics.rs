//! Generic declarations in the editor: one `Stack[T]`, however many types it is used with.

use serde_json::{Value, json};
use super_lsp::LspServer;

const URI: &str = "file:///generic.sr";
const TEXT: &str = r#"/// A pile of things.
Stack[T] = {
    items: [T] = []
    /// Put one on top.
    push(@self, item: T) {
        size = self.items.len()
        first = item
        if size >= 0 { @self.items.push(first) }
    }
}
Tree[T] = {
    Empty
    Node(left: Tree[T], value: T)
}
/// The greater one.
largest[T: Ord](a: T, b: T) : T => if a > b { a } else { b }
filled[T](items: [T]) : Stack[T] => .{items}
main() {
    stack = Stack[i64]{}
    @stack.push(3)
    more = filled[str](["a"])
    names = more.items
    big = largest(1, 2)
    tree: Tree[i64] = Tree.Empty
    print("{names} {big} {tree}")
}
"#;

struct Editor(LspServer);

impl Editor {
    fn new() -> Self {
        let mut editor = Self(LspServer::new());
        let document = json!({"uri": URI, "languageId": "super", "version": 1, "text": TEXT});
        let marks = editor.send("textDocument/didOpen", json!({ "textDocument": document }));
        assert_eq!(marks["params"]["diagnostics"], json!([]));
        editor
    }

    fn send(&mut self, method: &str, params: Value) -> Value {
        let ask = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        serde_json::from_str(&self.0.handle_raw(&ask.to_string()).unwrap()).unwrap()
    }

    /// Ask about the first letter after `before` where `before` and `after` stand together.
    fn at(&mut self, method: &str, before: &str, after: &str) -> Value {
        let at = TEXT.find(&format!("{before}{after}")).unwrap() + before.len();
        let start = TEXT[..at].rfind('\n').map_or(0, |line| line + 1);
        let line = TEXT[..at].matches('\n').count();
        let params = json!({
            "textDocument": {"uri": URI},
            "position": {"line": line, "character": at - start},
            "context": {"includeDeclaration": true},
            "newName": "Other",
        });
        self.send(method, params)["result"].take()
    }

    fn hover(&mut self, before: &str, after: &str) -> String {
        let hover = self.at("textDocument/hover", before, after);
        hover["contents"]["value"].as_str().unwrap().to_owned()
    }

    fn definition(&mut self, before: &str, after: &str) -> (u64, String) {
        place(&self.at("textDocument/definition", before, after)["range"])
    }

    fn whole(&mut self, method: &str) -> Value {
        let params = json!({"textDocument": {"uri": URI}, "range": {
            "start": {"line": 0, "character": 0}, "end": {"line": 99, "character": 0}}});
        self.send(method, params)["result"].take()
    }
}

/// The line, from 1, and the text of a range.
fn place(range: &Value) -> (u64, String) {
    let number = |end: &str, part: &str| range[end][part].as_u64().unwrap() as usize;
    let line = TEXT.lines().nth(number("start", "line")).unwrap();
    let text = &line[number("start", "character")..number("end", "character")];
    (number("start", "line") as u64 + 1, text.to_owned())
}

#[test]
fn hover_shows_what_is_written() {
    let mut editor = Editor::new();
    for (before, after) in [("", "Stack[T]"), ("stack = ", "Stack[i64]")] {
        let card = editor.hover(before, after);
        for part in [
            "Stack[T] = {",
            "items: [T]",
            "push(@self, item: T)",
            "A pile of things.",
            "`Stack[i64]`, `Stack[str]`",
        ] {
            assert!(card.contains(part), "{part}: {card}");
        }
    }
    assert!(
        editor
            .hover("largest[", "T: Ord")
            .contains("type parameter of `largest`")
    );
    assert!(editor.hover("b: ", "T) : T").contains("T: Ord"));
    assert!(
        editor
            .hover("big = ", "largest")
            .contains("largest[T: Ord](a: T, b: T) : T")
    );
    assert!(editor.hover("push(@self, ", "item").contains("item: T\n"));
    assert!(editor.hover("", "first = item").contains("first: T\n"));
    assert!(editor.hover("", "size = ").contains("size: i64\n"));
    assert!(editor.hover("@stack.", "push").contains("item: i64"));
}

#[test]
fn names_lead_to_their_declaration() {
    let mut editor = Editor::new();
    for (before, after, line, name) in [
        ("stack = ", "Stack[i64]", 2, "Stack"),
        ("items: [", "T]", 2, "T"),
        ("b: ", "T) : T", 16, "T"),
        ("@stack.", "push(3)", 5, "push"),
        ("more.", "items", 3, "items"),
        ("Tree.", "Empty", 12, "Empty"),
        ("more = ", "filled", 17, "filled"),
        ("tree: ", "Tree[i64]", 11, "Tree"),
    ] {
        let found = editor.definition(before, after);
        assert_eq!(found, (line, name.to_owned()), "{before}{after}");
    }
}

#[test]
fn rename_changes_every_use_and_no_other_parameter() {
    let mut editor = Editor::new();
    let mut lines = |before: &str, after: &str| -> Vec<u64> {
        let edits = editor.at("textDocument/rename", before, after);
        let edits = edits["changes"][URI].as_array().unwrap().clone();
        edits.iter().map(|edit| place(&edit["range"]).0).collect()
    };
    assert_eq!(lines("stack = ", "Stack[i64]"), [2, 17, 19]);
    assert_eq!(lines("Stack[", "T] = {"), [2, 3, 5]);
    assert_eq!(lines("largest[", "T: Ord"), [16, 16, 16, 16]);
    assert_eq!(lines("tree: ", "Tree[i64]"), [11, 13, 24, 24]);
}

#[test]
fn lists_show_a_generic_type_once() {
    let mut editor = Editor::new();
    let symbols = editor.whole("textDocument/documentSymbol");
    let names: Vec<_> = (symbols.as_array().unwrap().iter())
        .map(|symbol| symbol["name"].as_str().unwrap())
        .collect();
    let all = [
        "Stack[T]",
        "Tree[T]",
        "largest[T: Ord]",
        "filled[T]",
        "main",
    ];
    assert_eq!(names, all);
    let hints = editor.whole("textDocument/inlayHint");
    let first: Vec<_> = (hints.as_array().unwrap().iter())
        .filter(|hint| hint["position"]["line"] == 6)
        .map(|hint| hint["label"].as_str().unwrap())
        .collect();
    assert_eq!(first, [": T"]);
}

#[test]
fn completion_knows_type_parameters_and_cases() {
    let mut editor = Editor::new();
    let mut labels = |before: &str, after: &str| -> Vec<String> {
        let items = editor.at("textDocument/completion", before, after);
        let items = items.as_array().unwrap().iter();
        items
            .map(|i| i["label"].as_str().unwrap().to_owned())
            .collect()
    };
    let inside = labels("", "first = item");
    for name in ["T", "Stack", "Tree", "largest", "item"] {
        assert_eq!(
            inside.iter().filter(|label| *label == name).count(),
            1,
            "{name}"
        );
    }
    assert!(
        !inside
            .iter()
            .any(|label| label.contains('[') && label.starts_with("Stack"))
    );
    assert!(!labels("", "tree: Tree").contains(&"T".to_owned()));
    let cases = labels("Tree.", "Empty");
    assert!(cases.contains(&"Empty".to_owned()) && cases.contains(&"Node".to_owned()));
}

#[test]
fn type_parameters_are_coloured() {
    let mut editor = Editor::new();
    let tokens = editor.whole("textDocument/semanticTokens/full");
    let data: Vec<u64> = (tokens["data"].as_array().unwrap().iter())
        .map(|number| number.as_u64().unwrap())
        .collect();
    let parameters = data.chunks(5).filter(|token| token[3] == 6).count();
    assert_eq!(parameters, 3 + 3 + 4 + 3);
}

/// `Stack[i64]` and `Stack[str]` have a copy of the code each, and the source has it once.
#[test]
fn names_within_generic_code_are_found_every_time() {
    for _ in 0..8 {
        let mut editor = Editor::new();
        for (before, after, name, places) in [
            ("push(@self, ", "item", "item", vec![5, 7]),
            ("first = ", "item", "item", vec![5, 7]),
            ("", "first = item", "first", vec![7, 8]),
            ("items.push(", "first)", "first", vec![7, 8]),
        ] {
            let found = editor.at("textDocument/references", before, after);
            let found = (found.as_array().unwrap().iter()).map(|at| place(&at["range"]));
            let wanted = places.iter().map(|line| (*line, name.to_owned()));
            assert!(found.eq(wanted), "{before}{after}");
            let new = editor.at("textDocument/rename", before, after);
            assert_eq!(new["changes"][URI].as_array().unwrap().len(), 2);
        }
    }
}
