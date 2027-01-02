//! What a program says when a value does not fit where it is stored: in the VM, in typed C and in
//! general C. `backends_agree` runs the same programs without a name and compares how each case ends.

use std::path::{Path, PathBuf};
use std::process::Command;

const PROGRAMS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/backends");

const OPEN_FIELDS: &[(&str, &str)] = &[
    ("text for a number", "expected `i64`, found `str`"),
    ("none for a text", "expected `str`, found `none`"),
    ("a fraction", "expected `i64`, found `f64`"),
    ("element", "expected `u8`, found `400`"),
    ("push", "expected `u8`, found `400`"),
    ("push a number", "expected `str`, found `i64`"),
    ("extend", "expected `[u8]`, but it holds `400`"),
    ("join", "expected `[u8]`, but it holds `400`"),
    ("add", "expected `u8`, found `402`"),
    ("in a row", "expected `i16`, found `40000`"),
    ("push to a row", "expected `i16`, found `40000`"),
    ("push a row", "expected `[i16]`, but it holds `40000`"),
    ("field in a list", "expected `u8`, found `400`"),
    ("map entry", "expected `i16`, found `40000`"),
    ("loop", "expected `u8`, found `400`"),
    ("two at once", "expected `str`, found `i64`"),
    ("another type", "expected `Inner`, found `i64`"),
    ("whole list", "expected `[u8]`, but it holds `300`"),
    (
        "by index",
        "a field of a `R` is set by its name, as in `value.field = 1`",
    ),
    ("no such field", "a `R` has no field `zz`"),
    ("lent on", "expected `[u8]`, but it holds `400`"),
    ("case", "expected `i64`, found `str`"),
    ("narrow in a case", "expected `u8`, found `400`"),
];

const NARROW_NUMBERS: &[(&str, &str)] = &[
    ("field", "expected `u8`, found `300`"),
    ("field added to", "expected `u8`, found `256`"),
    ("element", "expected `u8`, found `-1`"),
    ("push", "expected `i8`, found `128`"),
    ("parameter", "expected `u16`, found `65536`"),
    ("result", "expected `u8`, found `256`"),
    ("list", "expected `[u8]`, but it holds `700`"),
    ("rows", "expected `[[i16]]`, but it holds `70000`"),
    ("variable", "expected `i32`, found `6000000000`"),
    ("lent list", "expected `[u8]`, but it holds `500`"),
    ("lent element", "expected `[u8]`, but it holds `-5`"),
];

fn toolchain() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_super"));
    command.env(
        "SUPER_STD",
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../stdlib"),
    );
    command
}

/// The first line that starts with `error: `, without that.
fn error_of(command: &mut Command) -> String {
    let out = command.output().unwrap();
    let text = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!out.status.success(), "it succeeded: {text}");
    let found = text.lines().find_map(|line| line.strip_prefix("error: "));
    found.unwrap_or(&text).to_owned()
}

fn check(name: &str, cases: &[(&str, &str)]) {
    let source = Path::new(PROGRAMS).join(name);
    let mut wrong = Vec::new();
    let mut compare = |how: &str, case: &str, wanted: &str, found: String| {
        if found != wanted {
            wrong.push(format!(
                "{case} ({how})\n  wanted: {wanted}\n  found:  {found}"
            ));
        }
    };
    for (case, wanted) in cases {
        let found = error_of(toolchain().arg("run").arg(&source).args(["--", case]));
        compare("VM", case, wanted, found);
    }
    if Command::new("cc").arg("--version").output().is_ok() {
        let dir = std::env::temp_dir().join(format!("super-narrow-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (how, general) in [("typed C", false), ("general C", true)] {
            let program: PathBuf = dir.join(if general { "general" } else { "typed" });
            let mut build = toolchain();
            build.args(["build", "--release", "-o"]).arg(&program);
            if general {
                build.env("SUPER_BOXED_C", "1");
            }
            let out = build.arg(&source).output().unwrap();
            let text = String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "{name}: {text}");
            for (case, wanted) in cases {
                compare(
                    how,
                    case,
                    wanted,
                    error_of(Command::new(&program).arg(case)),
                );
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
    assert!(wrong.is_empty(), "{name}\n{}", wrong.join("\n"));
}

#[test]
fn fields_of_values_of_unknown_type() {
    check("open_fields_fail.sr", OPEN_FIELDS);
}

#[test]
fn numbers_of_fewer_bits() {
    check("narrow_numbers_fail.sr", NARROW_NUMBERS);
}
