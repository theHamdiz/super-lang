//! `xs.keep(…).map(…).sum()` runs as one loop. It has to give what the steps give when each one
//! makes an array of its own. The VM and the native back end share the code that merges the
//! steps, so comparing them with each other would not find a mistake in it.

use std::fmt::Write as _;
use std::process::{Command, Stdio};

const STEPS: [&str; 7] = [
    "keep(it > 2)",
    "keep(it % 2 == 0)",
    "keep(index > 0)",
    "map(it * 2)",
    "map(it - index)",
    "map(7 - it)",
    "map(double)",
];

const ENDS: [&str; 13] = [
    "sum()",
    "product()",
    "min()",
    "max()",
    "mean()",
    "variance()",
    "any(it > 5)",
    "any(index == 2)",
    "all(it > 2)",
    "all(small)",
    "reduce(1, acc * 3 + it)",
    "reduce(0, acc + index)",
    "map(it > 4).any()",
];

const SOURCES: [&str; 4] = ["[1, 2, 3, 4, 5]", "1..6", "[4]", "[1][1..1]"];

/// All chains of up to three steps.
fn chains() -> Vec<Vec<&'static str>> {
    let mut all = vec![vec![]];
    let mut last = all.clone();
    for _ in 0..3 {
        last = last
            .iter()
            .flat_map(|chain| STEPS.map(|step| [chain.as_slice(), &[step]].concat()))
            .collect();
        all.extend(last.iter().cloned());
    }
    all
}

fn program() -> String {
    let mut text = String::from(
        "double(x: i64) : i64 => x * 2\nsmall(x: i64) : bool => x < 9\n\
         same(chain: str, fused: _, apart: _) {\n    \
         ensure \"{fused}\" == \"{apart}\" else { panic \"{chain}: {fused}, not {apart}\" }\n}\n",
    );
    let mut calls = String::new();
    for (at, chain) in chains().iter().enumerate() {
        let _ = writeln!(text, "chain{at}(xs: _) {{");
        let mut before = "xs".to_string();
        for (n, step) in chain.iter().enumerate() {
            let _ = writeln!(text, "    s{n} = {before}.{step}");
            before = format!("s{n}");
        }
        let steps: String = chain.iter().map(|step| format!(".{step}")).collect();
        for end in ENDS {
            let _ = writeln!(
                text,
                "    same(\"xs{steps}.{end}\", xs{steps}.{end}, {before}.{end})"
            );
        }
        text.push_str("}\n");
        for source in SOURCES {
            let _ = writeln!(calls, "    chain{at}({source})");
        }
    }
    let _ = writeln!(text, "main() {{\n{calls}    print(\"done\")\n}}");
    text
}

#[test]
fn merged_steps_give_what_separate_steps_give() {
    let dir = std::env::temp_dir().join(format!("super-pipelines-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join("chains.sr");
    std::fs::write(&source, program()).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_super"))
        .arg("run")
        .arg(&source)
        .env(
            "SUPER_STD",
            concat!(env!("CARGO_MANIFEST_DIR"), "/../../stdlib"),
        )
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let (said, wrong) = (&out.stdout, String::from_utf8_lossy(&out.stderr));
    assert!(said == b"done\n", "{}", &wrong[..wrong.len().min(3000)]);
    let _ = std::fs::remove_dir_all(&dir);
}
