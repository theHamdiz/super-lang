//! References and rename: every place of a name, in every file that uses it, or a reason why not.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use super_lsp::LspServer;

struct Editor {
    server: LspServer,
    dir: PathBuf,
}

impl Editor {
    /// `files` on the disk, in a folder of their own.
    fn new(name: &str, files: &[(&str, &str)]) -> Self {
        let dir = std::env::temp_dir().join(format!("super-lsp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (file, text) in files {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        Self {
            server: LspServer::new(),
            dir: super_frontend::modules::real_path(&dir),
        }
    }

    fn uri(&self, file: &str) -> String {
        let path = self.dir.join(file).to_string_lossy().replace('\\', "/");
        let root = if path.starts_with('/') { "" } else { "/" };
        format!("file://{root}{path}")
            .replace(' ', "%20")
            .replace('é', "%C3%A9")
    }

    fn send(&mut self, method: &str, params: Value) -> Value {
        let ask = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let answer = self.server.handle_raw(&ask.to_string()).unwrap_or_default();
        serde_json::from_str(&answer).unwrap_or_default()
    }

    /// The messages for `file` with this text.
    fn open(&mut self, file: &str, text: &str) -> Vec<Value> {
        let document =
            json!({"uri": self.uri(file), "languageId": "super", "version": 1, "text": text});
        let marks = self.send("textDocument/didOpen", json!({ "textDocument": document }));
        marks["params"]["diagnostics"].as_array().unwrap().clone()
    }

    /// Rename what stands at `«` in `text`, and give the files as they are afterwards.
    fn rename(
        &mut self,
        file: &str,
        text: &str,
        new: &str,
    ) -> Result<Vec<(String, String)>, String> {
        let at = text.find('«').unwrap();
        let text = text.replacen('«', "", 1);
        let line = text[..at].matches('\n').count();
        let character = text[..at]
            .rsplit('\n')
            .next()
            .unwrap()
            .encode_utf16()
            .count();
        self.open(file, &text);
        let answer = self.send(
            "textDocument/rename",
            json!({
                "textDocument": {"uri": self.uri(file)},
                "position": {"line": line, "character": character},
                "newName": new,
            }),
        );
        if let Some(why) = answer["error"]["message"].as_str() {
            return Err(why.to_owned());
        }
        let mut out = Vec::new();
        for (uri, edits) in answer["result"]["changes"].as_object().unwrap() {
            let path = uri
                .strip_prefix("file://")
                .unwrap()
                .replace("%20", " ")
                .replace("%C3%A9", "é");
            // `/C:/folder`
            let path = path
                .strip_prefix(if cfg!(windows) { "/" } else { "" })
                .unwrap();
            let name = Path::new(path).strip_prefix(&self.dir).unwrap();
            let before = match name == Path::new(file) {
                true => text.clone(),
                false => std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}")),
            };
            out.push((
                name.display().to_string(),
                apply(&before, edits.as_array().unwrap()),
            ));
        }
        out.sort();
        Ok(out)
    }

    fn rename_here(&mut self, text: &str, new: &str) -> Result<String, String> {
        let mut files = self.rename("main.sr", text, new)?;
        assert_eq!(files.len(), 1);
        Ok(files.remove(0).1)
    }
}

impl Drop for Editor {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn apply(text: &str, edits: &[Value]) -> String {
    let offset = |place: &Value| {
        let (line, character) = (
            place["line"].as_u64().unwrap(),
            place["character"].as_u64().unwrap(),
        );
        let start: usize = text
            .split_inclusive('\n')
            .take(line as usize)
            .map(str::len)
            .sum();
        let mut units = 0;
        let rest = text[start..].char_indices();
        let mut rest = rest.take_while(|(_, c)| {
            units += c.len_utf16() as u64;
            units <= character
        });
        start + rest.by_ref().last().map_or(0, |(i, c)| i + c.len_utf8())
    };
    let mut edits: Vec<_> = (edits.iter())
        .map(|e| {
            let range = &e["range"];
            (
                offset(&range["start"]),
                offset(&range["end"]),
                e["newText"].as_str().unwrap(),
            )
        })
        .collect();
    edits.sort();
    let mut out = text.to_owned();
    for (lo, hi, new) in edits.into_iter().rev() {
        out.replace_range(lo..hi, new);
    }
    out
}

const SHAPES: &str = r#"Point = {
    x: i64 = 0
    y: i64 = 0

    of(x: i64) : Point => Point.{x}
}

Shape = {
    Dot(at: Point)
    Empty
}

LIMIT = 5

area(p: Point, n: i64) : i64 {
    q: Point = p
    f = |n| => n + LIMIT
    for x in 0..n { _ = q.x + x }
    s = Shape.Dot(p)
    when s { Shape.Dot { at } => at.x + n else => f(n) }
}

test "é: x" {
    p = Point{x: 1}
    print("é {area(p, LIMIT)} {if p.x > 0 { \"a {LIMIT}\" } else { \"LIMIT\" }}")
    n = 3
    r = {n, p}
    assert_eq(Point.of(1).x + r.n, 4)
}
"#;

fn marked(text: &str, before: &str) -> String {
    text.replacen(before, &format!("{}«", before), 1)
}

#[test]
fn the_sample_is_right() {
    let marks = Editor::new("sample", &[]).open("main.sr", SHAPES);
    let errors: Vec<_> = marks.iter().filter(|mark| mark["severity"] == 1).collect();
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn a_type_is_renamed_wherever_it_stands() {
    let mut editor = Editor::new("types", &[]);
    let renamed = editor
        .rename_here(&marked(SHAPES, "area(p: "), "Spot")
        .unwrap();
    assert_eq!(renamed, SHAPES.replace("Point", "Spot"));
    let renamed = editor.rename_here(&marked(SHAPES, "s = "), "Form").unwrap();
    assert_eq!(renamed, SHAPES.replace("Shape", "Form"));
}

#[test]
fn a_constant_is_renamed_in_texts_only_where_it_is_code() {
    let mut editor = Editor::new("constants", &[]);
    // At the end of the word, where the cursor often is.
    let renamed = editor
        .rename_here(&marked(SHAPES, "n + LIMIT"), "MOST")
        .unwrap();
    let expected = SHAPES
        .replace("LIMIT", "MOST")
        .replace("\\\"MOST\\\"", "\\\"LIMIT\\\"");
    assert_eq!(renamed, expected);
}

#[test]
fn a_local_name_is_renamed_only_where_it_is_the_same_one() {
    let mut editor = Editor::new("locals", &[]);
    let renamed = editor
        .rename_here(&marked(SHAPES, "area(p: Point, "), "count")
        .unwrap();
    let expected = (SHAPES.replace("p: Point, n: i64", "p: Point, count: i64"))
        .replace("0..n", "0..count")
        .replace("at.x + n", "at.x + count")
        .replace("f(n)", "f(count)");
    assert_eq!(renamed, expected);
    let renamed = editor
        .rename_here(&marked(SHAPES, "    f = |"), "k")
        .unwrap();
    assert_eq!(renamed, SHAPES.replace("|n| => n", "|k| => k"));
}

#[test]
fn a_field_named_after_a_variable_keeps_its_name() {
    let mut editor = Editor::new("puns", &[]);
    let renamed = editor
        .rename_here(&marked(SHAPES, "\")\n    "), "three")
        .unwrap();
    let expected = SHAPES
        .replace("    n = 3", "    three = 3")
        .replace("{n, p}", "{n: three, p}");
    assert_eq!(renamed, expected);
    let renamed = editor
        .rename_here(&marked(SHAPES, "{ at } => "), "place")
        .unwrap();
    assert_eq!(
        renamed,
        SHAPES.replace("{ at } => at.x", "{ at: place } => place.x")
    );
}

#[test]
fn taking_a_value_apart_changes_a_variable_that_can_be_renamed() {
    let mut editor = Editor::new("apart", &[]);
    let own = |x: &str| {
        format!(
            "P = {{ a: i64, b: i64 }}\n\nf() : i64 {{\n    {x} = 1\n    {{a: {x}, b}} = P{{a: 3, b: 4}}\n    {{b: {x}}} = P{{a: 5, b: 6}}\n    {x} + b\n}}\n"
        )
    };
    let written = own("x").replacen("x = 1", "«x = 1", 1);
    assert_eq!(editor.rename_here(&written, "sum"), Ok(own("sum")));
}

#[test]
fn a_rename_that_would_break_the_program_is_refused() {
    let mut editor = Editor::new("refused", &[]);
    for (before, new, why) in [
        ("n + LIMIT", "2x", "cannot be a name"),
        ("n + LIMIT", "for", "cannot be a name"),
        ("n + LIMIT", "area", "is already a name"),
        ("area(p: Point, ", "q", "is already a name"),
        ("q.", "z", "is a field, a method or a variant"),
        ("Shape.", "Spot", "is a field, a method or a variant"),
    ] {
        let refused = editor
            .rename_here(&marked(SHAPES, before), new)
            .unwrap_err();
        assert!(refused.contains(why), "{before} → {new}: {refused}");
    }
}

const HELPER: &str =
    "+half(n: i64) : i64 => n / 2\n\n+quarter(n: i64) : i64 => half(half(n))\n\nown() : i64 => 1\n";

#[test]
fn an_exported_function_is_renamed_in_every_file() {
    let other = "use helper as h\n\n+third() : i64 => h.half(6)\n";
    let stranger = "half(n: i64) : i64 => n\n\n+one() : i64 => half(1)\n";
    let picked = "use helper.{half}\n\n+two() : i64 => half(4)\n";
    let main = "use helper\n\nmain() {\n    print(half(4))\n    print(\"{half(5)}\")\n}\n";
    let mut editor = Editor::new(
        "deux étés",
        &[
            ("Pod.toml", "[package]\nname = \"x\"\nversion = \"0.1.0\"\n"),
            ("main.sr", main),
            ("helper.sr", HELPER),
            ("other.sr", other),
            ("stranger.sr", stranger),
            ("picked.sr", picked),
        ],
    );
    let expected: Vec<_> = [
        ("helper.sr", HELPER),
        ("main.sr", main),
        ("other.sr", other),
        ("picked.sr", picked),
    ]
    .map(|(file, text)| (file.to_owned(), text.replace("half", "halve")))
    .into();
    let from_use = editor
        .rename("main.sr", &marked(main, "    print("), "halve")
        .unwrap();
    assert_eq!(from_use, expected);
    let from_definition = editor
        .rename("helper.sr", &marked(HELPER, "+"), "halve")
        .unwrap();
    assert_eq!(from_definition, expected);
}

#[test]
fn a_mistake_in_an_imported_file_is_shown_at_the_import() {
    let mut editor = Editor::new(
        "imported",
        &[(
            "helper.sr",
            "// a\n// b\n+half(n: i64) : i64 => n / \"x\"\n",
        )],
    );
    let marks = editor.open("main.sr", "// é\nuse helper\n\nmain() { print(half(4)) }\n");
    assert_eq!(marks.len(), 1, "{marks:?}");
    assert_eq!(
        marks[0]["range"]["start"],
        json!({"line": 1, "character": 0})
    );
    assert_eq!(marks[0]["code"], "E0201");
    assert!(
        marks[0]["message"]
            .as_str()
            .unwrap()
            .starts_with("in `helper.sr`: expected")
    );
    let related = &marks[0]["relatedInformation"][0]["location"];
    assert_eq!(related["uri"], editor.uri("helper.sr"));
    assert_eq!(related["range"]["start"]["line"], 2);
    // The file that is open counts, not the one on the disk.
    editor.open("helper.sr", "+half(n: i64) : i64 => n / 2\n");
    assert!(
        editor
            .open("main.sr", "use helper\n\nmain() { print(half(4)) }\n")
            .is_empty()
    );
}

#[test]
fn a_closed_file_has_no_marks_and_the_one_on_the_disk_counts_again() {
    let mut editor = Editor::new("closed", &[("helper.sr", HELPER)]);
    let main = "use helper\n\nmain() { print(half(4)) }\n";
    editor.open("helper.sr", "+other() : i64 => 1\n");
    assert!(!editor.open("main.sr", main).is_empty());
    let uri = editor.uri("helper.sr");
    let closed = editor.send(
        "textDocument/didClose",
        json!({"textDocument": {"uri": uri}}),
    );
    assert_eq!(closed["params"]["diagnostics"], json!([]));
    assert!(editor.open("main.sr", main).is_empty());
}

#[test]
fn the_laws_of_a_module_belong_to_it() {
    let laws = "// the laws\n\n#law(\"halves\")\nhalves(n: i64) {\n    #assert(own() == 1 && half(n + n) == n)\n}\n";
    let mut editor = Editor::new("laws", &[("helper.sr", HELPER), ("helper.law.sr", laws)]);
    for (name, new) in [("half", "halve"), ("own", "mine")] {
        let expected: Vec<_> = [("helper.law.sr", laws), ("helper.sr", HELPER)]
            .map(|(file, text)| {
                let text = text.replace(&format!("{name}("), &format!("{new}("));
                (file.to_owned(), text)
            })
            .into();
        let at = laws.find(&format!("{name}(")).unwrap();
        let marked = format!("{}«{}", &laws[..at], &laws[at..]);
        assert_eq!(
            editor.rename("helper.law.sr", &marked, new).unwrap(),
            expected
        );
        let at = HELPER.find(&format!("{name}(")).unwrap();
        let marked = format!("{}«{}", &HELPER[..at], &HELPER[at..]);
        assert_eq!(editor.rename("helper.sr", &marked, new).unwrap(), expected);
    }
    // A mistake is marked where it is.
    let marks = editor.open("helper.law.sr", &laws.replace("own()", "owm()"));
    assert_eq!(marks.len(), 1, "{marks:?}");
    assert_eq!(
        marks[0]["range"]["start"],
        json!({"line": 4, "character": 12})
    );
}

#[test]
fn a_definition_in_another_file_is_found() {
    let mut editor = Editor::new("definition é", &[("helper.sr", HELPER)]);
    editor.open(
        "main.sr",
        "use helper\n\nmain() { n = 1\n    print(n+half(4)) }\n",
    );
    let ask = |character: u64| {
        json!({
            "textDocument": {"uri": ""},
            "position": {"line": 3, "character": character},
        })
    };
    let mut find = |character| {
        let mut params = ask(character);
        params["textDocument"]["uri"] = json!(editor.uri("main.sr"));
        editor.send("textDocument/definition", params)["result"].clone()
    };
    let place = find(13);
    assert!(
        place["uri"].as_str().unwrap().ends_with("/helper.sr"),
        "{place}"
    );
    assert_eq!(place["range"]["start"], json!({"line": 0, "character": 1}));
    // The variable before the `+`, not the function after it.
    assert_eq!(
        find(10)["range"]["start"],
        json!({"line": 2, "character": 9})
    );
}

#[test]
fn colours_are_counted_in_utf16() {
    let mut editor = Editor::new("colours", &[]);
    editor.open(
        "main.sr",
        "/// 😀\nmain() { print(\"😀é {one()}\") }\n\none() : i64 => 1\n",
    );
    let uri = editor.uri("main.sr");
    let tokens = editor.send(
        "textDocument/semanticTokens/full",
        json!({"textDocument": {"uri": uri}}),
    );
    let data: Vec<u64> = serde_json::from_value(tokens["result"]["data"].clone()).unwrap();
    let mut at = (0, 0);
    let places: Vec<_> = (data.chunks(5))
        .map(|token| {
            at = if token[0] == 0 {
                (at.0, at.1 + token[1])
            } else {
                (at.0 + token[0], token[1])
            };
            (at.0, at.1, token[2])
        })
        .collect();
    assert_eq!(places[0], (0, 0, 6));
    assert!(places.contains(&(1, 21, 3)), "{places:?}");
    assert!(places.contains(&(3, 0, 3)), "{places:?}");
}

#[test]
fn a_constant_of_compile_time_is_found_and_renamed_everywhere() {
    let part = "/// The most.\n+#LIMIT = 7\n+past(i: i64) : i64 => #LIMIT + i\n";
    let other = "#LIMIT = 1\n+own() : i64 => #LIMIT\n";
    let mut editor = Editor::new("two constants", &[("part.sr", part), ("other.sr", other)]);
    let main = "use part\nuse other\n\nmain() { print(#«LIMIT + past(1) + own()) }\n";
    let files = editor.rename("main.sr", main, "MOST").unwrap();
    let text = |name: &str| {
        let file = files.iter().find(|(file, _)| file.ends_with(name));
        file.map(|(_, text)| text.as_str())
    };
    assert_eq!(
        text("main.sr"),
        Some("use part\nuse other\n\nmain() { print(#MOST + past(1) + own()) }\n")
    );
    assert_eq!(
        text("part.sr"),
        Some(part.replace("LIMIT", "MOST").as_str())
    );
    // The one of the other module is another constant.
    assert_eq!(text("other.sr"), None);
}

/// A file offers the names that it can write: those of its imports, as it calls them.
#[test]
fn completion_offers_what_the_file_calls_things() {
    let lib = "+Circle = { r: i64 = 1 }\n+Mode = {\n    On\n    Off\n}\n+LIMIT = 3\n\
               +area(c: Circle) => c.r\n+other() => LIMIT\n";
    let mut editor = Editor::new("offered", &[("lib.sr", lib)]);
    let text = "use lib.{Circle as Round, Mode, LIMIT as MOST, area as size_of}\n\
                #let { ($n:ident, $e:expr) => { $n = $e } }\n\nmain() {\n    #let(made, 1)\n    \
                print(size_of(Round{}) + MOST + made)\n    print(Mode.On)\n    \n}\n";
    let errors = editor.open("main.sr", text);
    assert!(errors.is_empty(), "{errors:?}");
    let at = json!({"line": 7, "character": 4});
    let document = json!({"uri": editor.uri("main.sr")});
    let ask = json!({"textDocument": document, "position": at});
    let items = editor.send("textDocument/completion", ask);
    let items = items["result"].as_array().unwrap();
    let offered = |name: &str| items.iter().any(|item| item["label"] == name);
    for name in ["Round", "Mode", "MOST", "size_of", "made", "main"] {
        assert!(offered(name), "{name} is missing");
    }
    for name in ["Circle", "LIMIT", "area", "other"] {
        assert!(!offered(name), "{name} is not imported");
    }
}

#[test]
fn a_variable_next_to_a_macro_that_means_something_else() {
    let lib = "+total(a: i64) => a + 1\n+#more { ($e:expr) => { total($e) } }\n";
    let mut editor = Editor::new("beside", &[("lib.sr", lib)]);
    let text = "use lib.{#more}\n\nmain() {\n    total = 4\n    got = #more(total)\n    \
                print(total + got)\n}\n";
    let errors = editor.open("main.sr", text);
    assert!(errors.is_empty(), "{errors:?}");
    let document = json!({"uri": editor.uri("main.sr")});
    let at = json!({"line": 5, "character": 4});
    let ask = json!({"textDocument": document, "position": at});
    let items = editor.send("textDocument/completion", ask);
    let items = items["result"].as_array().unwrap();
    assert!(
        items.iter().any(|item| item["label"] == "total"),
        "{items:?}"
    );
    let at = json!({"line": 3, "character": 5});
    let ask = json!({"textDocument": document, "position": at, "newName": "sum"});
    let answer = editor.send("textDocument/rename", ask);
    let changes = answer["result"]["changes"][editor.uri("main.sr")]
        .as_array()
        .unwrap();
    assert_eq!(apply(text, changes), text.replace("total", "sum"));
}

/// What the language provides keeps its name; the variable is offered by its own all the same.
#[test]
fn a_variable_next_to_a_macro_that_calls_the_language() {
    let lib = "+#more { ($e:expr) => { $e + len([1]) } }\n";
    let mut editor = Editor::new("provided", &[("lib.sr", lib)]);
    let text = "use lib.{#more}\n\nmain() {\n    len = 4\n    got = #more(len)\n    \
                print(len + got)\n}\n";
    let errors = editor.open("main.sr", text);
    assert!(errors.is_empty(), "{errors:?}");
    let ask = json!({
        "textDocument": {"uri": editor.uri("main.sr")},
        "position": {"line": 5, "character": 4},
    });
    let items = editor.send("textDocument/completion", ask);
    let items = items["result"].as_array().unwrap();
    let labels: Vec<&str> = items.iter().filter_map(|i| i["label"].as_str()).collect();
    assert!(labels.contains(&"len"), "{labels:?}");
    assert!(!labels.iter().any(|l| l.contains('\u{E000}')), "{labels:?}");
}
