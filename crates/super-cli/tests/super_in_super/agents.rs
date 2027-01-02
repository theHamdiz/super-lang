//! `mcp` answers as `super mcp` does.

use super::{in_repository, stage_1};
use serde_json::{Value, json};
use std::io::Write as _;
use std::path::Path;
use std::process::Stdio;

const ENDS: &str = concat!(
    "\n{\"jsonrpc\":\"2.0\",\"method\":\"initialized\"}\n",
    "{\"jsonrpc\":\"2.0\",\"method\":\"nobody knows it\"}\n\n{this is no JSON\n",
    "{\"jsonrpc\":\"2.0\",\"id\":\"text\",\"method\":\"ping\"}\n",
    "Content-Length: 43\r\nOther: 1\r\n\r\n",
    "{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"unknown\"}",
    "{\"jsonrpc\":\"2.0\",\"method\":\"exit\"}\n",
    "{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"ping\"}\n",
);

/// What a client may ask, each with its parameters.
fn questions() -> Vec<(String, Value)> {
    let mut all = Vec::new();
    for method in [
        "initialize",
        "ping",
        "shutdown",
        "tools/list",
        "resources/list",
        "resources/templates/list",
        "prompts/list",
        "resources/read",
        "nobody knows it",
    ] {
        all.push((method.to_owned(), json!({})));
    }
    let mut tool = |name: &str, arguments: Value| {
        let params = json!({"name": name, "arguments": arguments});
        all.push(("tools/call".to_owned(), params));
    };
    for name in [
        "nobody knows it",
        "super_overview",
        "super_cli_help",
        "super_search",
    ] {
        tool(name, json!({}));
    }
    for query in [
        "optional error",
        "websocket",
        " Json ",
        "sort list",
        "zzzz",
        "é",
        "",
    ] {
        for kind in ["all", "feature", "algorithm", "example", "stdlib"] {
            tool("super_search", json!({"query": query, "kind": kind}));
        }
        tool(
            "super_search",
            json!({"query": query, "limit": 3, "offset": 2}),
        );
        tool(
            "super_search",
            json!({"query": query, "limit": 0, "offset": -4}),
        );
        let format = json!({"query": query, "limit": 500, "response_format": "json"});
        tool("super_search", format);
    }
    for of in ["features", "algorithms", "examples", "stdlib"] {
        let name = format!("super_list_{of}");
        for arguments in [
            json!({}),
            json!({"limit": 2, "offset": 1}),
            json!({"offset": 1000}),
            json!({"category": "syntax", "kind": "game", "layer": "net"}),
        ] {
            tool(&name, arguments);
        }
    }
    tool("super_list_stdlib", json!({"coverage": true}));
    for (of, ids) in [
        ("feature", ["bindings", "optionals-errors", "nothing", ""]),
        ("algorithm", ["quicksort", "BINARY search", "nothing", ""]),
        ("example", ["task-api", "01_space_shooter", "shooter", ""]),
        ("cheatsheet", ["syntax", "nothing", "", "CLI commands"]),
    ] {
        for id in ids {
            let name = if of == "cheatsheet" {
                "super_cheatsheet".into()
            } else {
                format!("super_get_{of}")
            };
            tool(&name, json!({"id": id}));
        }
    }
    for path in ["net.http", "std.core.str", "nothing", "math.linalg"] {
        tool("super_get_stdlib", json!({"path": path}));
        tool(
            "super_get_stdlib",
            json!({"path": path, "include_source": false}),
        );
        tool(
            "super_get_stdlib",
            json!({"path": path, "max_source_chars": 777}),
        );
    }
    for uri in [
        "overview",
        "laws",
        "feature/bindings",
        "algorithm/quicksort",
        "example/task-api",
        "stdlib/net.http",
        "stdlib/nothing",
        "nothing/at-all",
    ] {
        let params = json!({"uri": format!("super://{uri}")});
        all.push(("resources/read".to_owned(), params));
    }
    for name in ["learn-super", "write-super", "explore-stdlib", "nothing"] {
        for arguments in [
            json!({}),
            json!({"goal": "g", "task": "a \"b\"", "layer_or_path": "net"}),
        ] {
            let params = json!({"name": name, "arguments": arguments});
            all.push(("prompts/get".to_owned(), params));
        }
    }
    all
}

/// The answer without the order of its keys, also in the texts that are JSON themselves.
fn read(line: &str) -> Value {
    fn open(value: Value) -> Value {
        match value {
            Value::Object(parts) => parts.into_iter().map(|(k, v)| (k, open(v))).collect(),
            Value::Array(items) => items.into_iter().map(open).collect(),
            Value::String(text) if text.starts_with('{') => {
                serde_json::from_str(&text).unwrap_or(Value::String(text))
            }
            other => other,
        }
    }
    serde_json::from_str(line).map_or_else(|_| Value::String(line.to_owned()), open)
}

#[test]
fn both_servers_answer_agents_the_same_way() {
    let Some(compiler) = stage_1() else {
        return;
    };
    let questions = questions();
    let mut input = String::new();
    for (id, (method, params)) in questions.iter().enumerate() {
        let one = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        input += &format!("{one}\n");
    }
    input = input.trim_end().to_owned() + ENDS;
    let answers = |program: &Path| {
        let mut server = in_repository(program)
            .arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = server.stdin.take().unwrap();
        let input = input.clone();
        let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
        let output = server.wait_with_output().unwrap();
        // The server may end before it has read what comes after `exit`.
        let _ = writer.join().unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    };
    let ours = answers(compiler);
    let wanted = answers(Path::new(env!("CARGO_BIN_EXE_super")));
    assert_eq!(ours.lines().count(), wanted.lines().count());
    assert!(wanted.lines().count() > questions.len());
    for (at, (ours, wanted)) in ours.lines().zip(wanted.lines()).enumerate() {
        assert_eq!(read(ours), read(wanted), "{:?}", questions.get(at));
    }
}
