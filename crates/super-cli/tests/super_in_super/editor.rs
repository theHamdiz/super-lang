//! `lsp`: the same editor session with the Rust server and with the one written in Super.

use super::{in_repository, stage_1};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Stdio};

struct Session {
    server: Child,
    to: ChildStdin,
    from: BufReader<ChildStdout>,
    asked: i64,
}

impl Session {
    fn with(program: &Path) -> Self {
        let mut server = in_repository(program)
            .arg("lsp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let to = server.stdin.take().unwrap();
        let from = BufReader::new(server.stdout.take().unwrap());
        let mut session = Self {
            server,
            to,
            from,
            asked: 0,
        };
        session.ask("initialize", json!({ "rootUri": null }));
        session
    }

    fn send(&mut self, message: &Value) {
        let text = message.to_string();
        write!(self.to, "Content-Length: {}\r\n\r\n{text}", text.len()).unwrap();
        self.to.flush().unwrap();
    }

    fn answer(&mut self) -> Value {
        let mut size = 0;
        loop {
            let mut line = String::new();
            assert!(
                self.from.read_line(&mut line).unwrap() > 0,
                "the server ended"
            );
            match line.trim().split_once(": ") {
                Some(("Content-Length", n)) => size = n.parse().unwrap(),
                Some(_) => {}
                None => break,
            }
        }
        let mut text = vec![0; size];
        self.from.read_exact(&mut text).unwrap();
        serde_json::from_slice(&text).unwrap()
    }

    fn ask(&mut self, method: &str, params: Value) -> Value {
        self.asked += 1;
        self.send(
            &json!({ "jsonrpc": "2.0", "id": self.asked, "method": method, "params": params }),
        );
        let answer = self.answer();
        assert_eq!(answer["id"], json!(self.asked), "{answer}");
        answer
    }

    /// Opens a file and gives its marks.
    fn open(&mut self, text: &str) -> Vec<Value> {
        let document = json!({ "uri": URI, "languageId": "super", "version": 1, "text": text });
        self.send(&json!({
            "jsonrpc": "2.0", "method": "textDocument/didOpen", "params": { "textDocument": document },
        }));
        self.answer()["params"]["diagnostics"]
            .as_array()
            .unwrap()
            .clone()
    }

    /// Asks about the first `part` of `text`, `behind` bytes after its beginning.
    fn about(&mut self, method: &str, text: &str, part: &str, behind: usize) -> Value {
        let at = text.find(part).unwrap_or_else(|| panic!("{part}")) + behind;
        let line = text[..at].matches('\n').count();
        let character = at - text[..at].rfind('\n').map_or(0, |n| n + 1);
        self.ask(
            &format!("textDocument/{method}"),
            json!({
                "textDocument": { "uri": URI }, "newName": "other",
                "position": { "line": line, "character": character },
            }),
        )
    }

    fn whole(&mut self, method: &str) -> Value {
        self.ask(
            &format!("textDocument/{method}"),
            json!({ "textDocument": { "uri": URI } }),
        )
    }

    fn end(mut self) {
        assert_eq!(self.ask("shutdown", Value::Null)["result"], Value::Null);
        self.send(&json!({ "jsonrpc": "2.0", "method": "exit" }));
        assert!(self.server.wait().unwrap().success());
    }
}

const URI: &str = "file:///nowhere/shapes.sr";

const SHAPES: &str = r#"//! Shapes.

use std.core.str.{trim}

/// A place in two dimensions.
+Point = {
    x: i64
    y: i64 = 0

    /// Moves it to the right.
    shift(@self, by: i64) { self.x += by }
}

Shape = {
    Dot
    Line(to: Point)
}

/// The greater of two.
most(a: i64, b: i64) : i64 => if a > b { a } else { b }

+main() {
    place = Point{x: 1}
    @place.shift(most(2, 3))
    shape = Shape.Line(place)
    when shape {
        Shape.Line { to } => print("{to.x} {place.x}")
        Shape.Dot => print(trim(" dot "))
    }
    for step in 0..3 { print(step) }
}
"#;

/// Nothing without a C compiler.
fn both() -> Option<[Session; 2]> {
    let old = Path::new(env!("CARGO_BIN_EXE_super"));
    Some([Session::with(old), Session::with(stage_1()?)])
}

#[test]
fn both_answer_an_editor_alike() {
    let Some([mut old, mut new]) = both() else {
        return;
    };
    for session in [&mut old, &mut new] {
        assert_eq!(session.open(SHAPES), Vec::<Value>::new());
    }
    for (method, part, behind) in [
        ("definition", "Point{x: 1}", 2),
        ("definition", "most(2", 1),
        ("definition", "place.x}", 1),
        ("definition", "step)", 0),
        ("references", "place = ", 0),
        ("references", "most(a", 0),
        ("references", "by: i64", 1),
        ("prepareRename", "place = ", 2),
        ("prepareRename", "x: i64", 0),
        ("rename", "most(a", 0),
        ("rename", "step in", 0),
        ("rename", "to } =>", 0),
        ("rename", "trim(\" dot", 0),
        ("hover", "when shape", 1),
        ("hover", "for step", 1),
        ("hover", "Moves it", 1),
    ] {
        let [a, b] = [&mut old, &mut new].map(|s| s.about(method, SHAPES, part, behind));
        assert_eq!(a, b, "{method} at {part}");
    }
    // The one in Super also shows the types of loop variables.
    let hints = new.whole("inlayHint");
    for hint in old.whole("inlayHint")["result"].as_array().unwrap() {
        assert!(hints["result"].as_array().unwrap().contains(hint), "{hint}");
    }
    for method in ["documentSymbol", "codeLens", "formatting"] {
        let [a, b] = [&mut old, &mut new].map(|s| s.whole(method));
        assert_eq!(a, b, "{method}");
    }
    let [a, b] = [&mut old, &mut new].map(|s| s.ask("textDocument/unheard", json!({})));
    assert_eq!(a, b);
    old.end();
    new.end();
}

#[test]
fn both_mark_the_same_mistakes() {
    let Some([mut old, mut new]) = both() else {
        return;
    };
    for source in [
        "main() {\n    a = 1\n}\n",
        "use std.core.bytes\nf(n: i64) => 1\nmain() { print(f(2)) }\n",
        "save() : i64! { fail \"no\" }\nmain() {\n    save()\n    print(1)\n}\n",
        "main() {\n    print(1\n}\n",
        "main() { print(nothing) }\n",
        "f(n: i64) : str => n\nmain() { print(f(1)) }\n",
    ] {
        let [a, b] = [&mut old, &mut new].map(|session| {
            let marks = session.open(source);
            assert!(!marks.is_empty(), "{source}");
            marks
                .into_iter()
                .map(|m| m["range"]["start"]["line"].clone())
                .collect::<Vec<_>>()
        });
        assert_eq!(a.first(), b.first(), "{source}");
    }
    old.end();
    new.end();
}

#[test]
fn members_and_modules_are_offered() {
    let Some([mut old, mut new]) = both() else {
        return;
    };
    let source = SHAPES.replace("    shape = ", "    place.\n    shape = ");
    for session in [&mut old, &mut new] {
        session.open(&source);
        let labels = |answer: Value| -> Vec<String> {
            let items = answer["result"].as_array().unwrap().clone();
            items
                .iter()
                .map(|item| item["label"].as_str().unwrap().to_owned())
                .collect()
        };
        let mut members = labels(session.about("completion", &source, "place.\n", 6));
        members.sort();
        assert_eq!(members, ["shift", "x", "y"]);
        let modules = labels(session.about("completion", &source, "std.core.str", 9));
        assert!(
            modules.iter().any(|m| m == "str") && modules.iter().any(|m| m == "use std.core.str")
        );
        let names = labels(session.about("completion", &source, "shape = ", 0));
        for name in ["place", "Point", "most", "when", "trim"] {
            assert!(names.iter().any(|n| n == name), "{name}");
        }
        let hint = session.about("signatureHelp", &source, "most(2, 3", 9);
        assert_eq!(hint["result"]["activeParameter"], 1);
        assert_eq!(
            hint["result"]["signatures"][0]["label"],
            "most(a: i64, b: i64) : i64"
        );
    }
    old.end();
    new.end();
}
