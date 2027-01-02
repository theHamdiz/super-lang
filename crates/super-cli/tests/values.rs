//! Tests with parameters, `#replace(…)`, and what a failing case is made smaller to.

use std::path::Path;
use std::process::Command;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");

/// Whether `super` succeeded with these arguments, and everything it printed.
fn toolchain(args: &[&str], fixture: &str, cases: Option<&str>) -> (bool, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_super"));
    command
        .args(args)
        .arg(Path::new(FIXTURES).join(fixture))
        .env_remove("SUPER_CASES")
        .env(
            "SUPER_STD",
            concat!(env!("CARGO_MANIFEST_DIR"), "/../../stdlib"),
        );
    if let Some(cases) = cases {
        command.env("SUPER_CASES", cases);
    }
    let out = command.output().unwrap();
    let text = [out.stdout, out.stderr].concat();
    (
        out.status.success(),
        String::from_utf8_lossy(&text).into_owned(),
    )
}

fn have_cc() -> bool {
    Command::new("cc").arg("--version").output().is_ok()
}

/// The values in the lines `fails for {…}, the smallest of 8 cases that do`.
fn smallest(text: &str) -> Vec<&str> {
    let lines = text
        .lines()
        .filter_map(|line| line.strip_prefix("fails for "));
    lines
        .map(|line| line.rsplit_once(", the smallest of ").unwrap().0)
        .collect()
}

#[test]
fn what_holds_holds_for_all_values() {
    for fixture in ["values_hold.sr", "replaced.sr"] {
        let (ok, text) = toolchain(&["test"], fixture, None);
        assert!(ok, "{fixture}: {text}");
        if have_cc() {
            let (ok, text) = toolchain(&["test", "--native"], fixture, None);
            assert!(ok, "{fixture} as C: {text}");
        }
    }
}

#[test]
fn a_failure_is_made_small() {
    let (ok, text) = toolchain(&["test"], "values_fail.sr", None);
    assert!(!ok);
    let empty = "Endless{n: 0, next: []}";
    let endless = format!("{{e: Endless{{n: 0, next: [{empty}, {empty}, {empty}, {empty}]}}}}");
    let wanted = [
        "{t: Tree.Node{left: Tree.Leaf{n: 32600}, right: Tree.Leaf{n: 32600}}}",
        "{s: Span{from: 0, to: 40}}",
        &endless,
        "{r: 500002}",
        "{w: \"a b\"}",
        "{a: Flags.C, b: Flags.B, c: Flags.A}",
        "{xs: []}",
        "{n: 1000}",
        "{n: -70000}",
        "{xs: [0, 100]}",
        "{a: 5, b: 5}",
        "{s: \"é\"}",
        "{x: 4}",
        "{m: {: [0, 0, 0]}}",
        "{a: \"\", b: false}",
        "{k: -100, n: 0}",
    ];
    assert_eq!(smallest(&text), wanted, "{text}");
    assert!(text.contains("no value for `Hard` was found"), "{text}");
    // Only the last run of a case prints.
    assert_eq!(
        text.lines().filter(|line| *line == "quiet").count(),
        1,
        "{text}"
    );
}

#[test]
fn the_number_of_cases_can_be_set() {
    let (ok, text) = toolchain(&["test"], "values_hold.sr", Some("5"));
    assert!(ok, "{text}");
    let (ok, text) = toolchain(&["test"], "values_hold.sr", Some("many"));
    assert!(!ok);
    assert!(text.contains("SUPER_CASES is not a number: many"), "{text}");
}

#[test]
fn wrong_replacements_are_errors() {
    let (ok, text) = toolchain(&["check"], "replaced_wrongly.sr", None);
    assert!(!ok);
    for message in [
        "`first` has type parameters, so one closure cannot replace it",
        "`#replace` needs a function, as in `#replace(fetch, |url| …)`",
        "expected `i64`, found `str`",
        "this function takes 1 parameter, found 2",
        "`#replace` belongs directly in a `test` block",
    ] {
        assert!(text.contains(message), "{message}: {text}");
    }
}
