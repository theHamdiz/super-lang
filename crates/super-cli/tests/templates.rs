//! Templates are checked twice: while a program is compiled, and by `std.html.template` when it
//! runs. Both must take and refuse the same ones.

use std::collections::HashSet;
use std::process::Command;
use super_frontend::template::{TemplateMode, parse_template};

const PIECES: &[&str] = &[
    "{{x}}",
    "{{x}}",
    "{{x}}",
    "{{js(x)}}",
    "{{js(x)}}",
    "{{css(x)}}",
    "{{raw(x)}}",
    "{{x|upper}}",
    "{{> p}}",
    "{{#if x}}",
    "{{#if x}}",
    "{{#else}}",
    "{{/if}}",
    "{{/if}}",
    "{{#for i in x}}",
    "{{/for}}",
    "{{- x -}}",
    "<p>",
    "</p>",
    "<p ",
    "<a href=\"",
    "<a href='",
    "<img src=",
    "<a title=\"",
    "<b onclick=\"",
    "<b style=\"",
    "<",
    ">",
    "\"",
    "'",
    "\">",
    "=",
    "/",
    ":",
    " ",
    "a",
    "on",
    "class=",
    "javascript:",
    "http://",
    "?q=",
    "#",
    "<script>",
    "</script>",
    "<style>",
    "</style>",
    "<title>",
    "</title>",
    "<!--",
    "-->",
    "--",
    "<!",
    "\\",
    "`",
    "${",
    "{",
    "}",
    "//",
    "/*",
    "*/",
    "\n",
    "[",
    "]",
    "return",
    "&quot;",
    "&#39;",
    "&",
    ";",
    "é",
    "-",
    "!",
    "srcdoc=\"",
    "<iframe ",
];

/// Templates of up to a dozen pieces; most of them close the blocks they open.
fn templates(count: usize) -> Vec<String> {
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = |below: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 16) as usize % below
    };
    (0..count)
        .map(|_| {
            let mut text = String::new();
            let mut open = Vec::new();
            for _ in 0..next(12) + 1 {
                let piece = PIECES[next(PIECES.len())];
                match piece {
                    "{{#if x}}" => open.push("{{/if}}"),
                    "{{#for i in x}}" => open.push("{{/for}}"),
                    "{{/if}}" | "{{/for}}" if open.last() == Some(&piece) => {
                        open.pop();
                    }
                    "{{/if}}" | "{{/for}}" | "{{#else}}" if next(8) > 0 => continue,
                    _ => {}
                }
                text.push_str(piece);
            }
            open.iter().rev().for_each(|close| text.push_str(close));
            text
        })
        .collect()
}

#[test]
fn templates_are_judged_alike_at_compile_time_and_at_run_time() {
    let all = templates(4000);
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("templates.txt");
    std::fs::write(&input, all.join("\u{1}")).unwrap();
    let program = dir.path().join("judge.sr");
    let source = r#"use std.html.template
use std.core.str
use std.sys.fs

judge(src: str) : str {
    _ = compile_html(src) or err { return err[0..4] }
    "good"
}

main() {
    all = fs_read_str("INPUT") or err { panic err }
    for split(all, "\u{1}") { print(judge(it)) }
}
"#;
    std::fs::write(&program, source.replace("INPUT", input.to_str().unwrap())).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_super"))
        .arg("run")
        .arg(&program)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let at_run_time: Vec<&str> = text.lines().collect();
    assert_eq!(
        at_run_time.len(),
        all.len(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let none = HashSet::new();
    let mut seen = HashSet::new();
    for (template, at_run_time) in all.iter().zip(at_run_time) {
        let at_compile_time = match parse_template(template, TemplateMode::Html, &none, &none) {
            Ok(_) => "good",
            Err(found) => found[0].code,
        };
        assert_eq!(at_compile_time, at_run_time, "{template:?}");
        seen.insert(at_run_time.to_owned());
    }
    assert!(seen.len() >= 3, "only {seen:?}");
}
