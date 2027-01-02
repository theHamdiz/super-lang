//! `super run` and `super test` with native code from the first call on must do exactly what they
//! do without any: the same output, exit status and messages, down to the source trace.

use std::path::Path;
use std::process::{Command, Output, Stdio};

const PROGRAMS: &[(&str, &str)] = &[
    (
        "recursion",
        r#"
fib(n: i64) : i64 {
    if n < 2 { return n }
    fib(n - 1) + fib(n - 2)
}
is_even(n: i64) : bool {
    if n == 0 { return true }
    is_odd(n - 1)
}
is_odd(n: i64) : bool {
    if n == 0 { return false }
    is_even(n - 1)
}
main() { print("{fib(20)} {is_even(5000)} {is_odd(5000)}") }
"#,
    ),
    (
        "integers",
        r#"
mix(a: i64, b: i64) : i64 {
    x = a * b + (a << (b & 127)) - (a >> 3) ^ (b >>> 5)
    if b == 0 { return x }
    x + a / b + a % b
}
main() {
    low = -9223372036854775807 - 1
    for a in [low, -7, 0, 5, 9223372036854775807] {
        for b in [low, -1, 0, 3, 64] { print(mix(a, b)) }
    }
}
"#,
    ),
    (
        "floats",
        r#"
least(a: f64, b: f64) : f64 {
    if a < b { return a }
    if a == b { return a + b }
    if a != a { return -1.0 }
    b
}
main() {
    nan = 0.0 / 0.0
    for a in [nan, -0.0, 0.1, 1e308] {
        for b in [nan, 0.0, 0.2, -1e308] { print("{least(a, b)} {a * 10.0} {a % 0.03}") }
    }
}
"#,
    ),
    (
        "arrays",
        r#"
smooth(@a: _, k: f64) {
    for i in 1..a.len { a[i] = a[i - 1] * k + a[i] }
}
sorted(a: _) : _ {
    b = a
    for i in 1..b.len {
        j = i
        while j > 0 && b[j - 1] > b[j] {
            t = b[j]
            b[j] = b[j - 1]
            b[j - 1] = t
            j -= 1
        }
    }
    b
}
main() {
    a = [0.5; 8]
    kept = a
    smooth(@a, 0.5)
    print("{a} {kept}")
    n = [0; 9]
    for i in 0..9 { n[i] = (i * 7) % 9 }
    print("{sorted(n)} {n}")
}
"#,
    ),
    (
        "index_error",
        r#"
at(a: _, i: i64) : i64 { a[i] * 2 }
sum(a: _, n: i64) : i64 {
    t = 0
    for i in 0..n {
        t += at(a, i)
    }
    t
}
main() {
    a = [3; 5]
    print(sum(a, 5))
    print(sum(a, 6))
}
"#,
    ),
    (
        "write_error",
        r#"
fill(@a: _, n: i64) {
    for i in 0..n { a[i] = i }
}
main() {
    a = [0; 4]
    fill(@a, 4)
    print(a)
    fill(@a, 5)
}
"#,
    ),
    (
        "zero_division",
        r#"
ratio(a: i64, b: i64) : i64 { a / b }
walk(n: i64) : i64 {
    if n == 0 { return ratio(1, n) }
    walk(n - 1) + ratio(n, n)
}
main() {
    print(ratio(7, 2))
    print(walk(30))
}
"#,
    ),
    (
        "zero_remainder",
        r#"
main() {
    t = 0
    for i in 0..10 { t += 100 % (7 - i) }
    print(t)
}
"#,
    ),
    (
        "overflow",
        r#"
down(n: i64) : i64 {
    if n == -1 { return 0 }
    down(n + 1) + 1
}
main() {
    print("before")
    print(down(1))
}
"#,
    ),
    (
        "deep",
        r#"
down(n: i64) : i64 {
    if n == 0 { return 0 }
    down(n - 1) + 1
}
main() { print(down(150000)) }
"#,
    ),
    (
        "printing",
        r#"
step(i: i64, x: f64) : f64 {
    y = x * 1.5
    if i % 3 == 0 { print("{i}: {y}") }
    if y > 40.0 { panic "too much: {y}" }
    y
}
main() {
    x = 1.0
    for i in 0..20 { x = step(i, x) }
}
"#,
    ),
];

fn command(args: &[&str], (name, value): (&str, &str)) -> Output {
    let stdlib = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../stdlib");
    Command::new(env!("CARGO_BIN_EXE_super"))
        .args(args)
        .env("SUPER_STD", stdlib)
        .env_remove("SUPER_JIT")
        .env_remove("SUPER_JIT_THRESHOLD")
        .env(name, value)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

/// Run it both ways. What it printed, on both streams.
fn same(args: &[&str]) -> (String, String) {
    let off = command(args, ("SUPER_JIT", "off"));
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    for threshold in ["0", "3"] {
        let on = command(args, ("SUPER_JIT_THRESHOLD", threshold));
        assert_eq!(text(&off.stdout), text(&on.stdout), "{args:?}");
        assert_eq!(text(&off.stderr), text(&on.stderr), "{args:?}");
        assert_eq!(off.status, on.status, "{args:?}");
    }
    (text(&off.stdout), text(&off.stderr))
}

#[test]
fn programs_do_the_same_with_native_code() {
    let dir = tempfile::tempdir().unwrap();
    let run = |name: &str| {
        let (_, source) = PROGRAMS.iter().find(|(n, _)| *n == name).unwrap();
        let file = dir.path().join(format!("{name}.sr"));
        std::fs::write(&file, source).unwrap();
        same(&["run", file.to_str().unwrap()])
    };
    for (name, _) in PROGRAMS {
        let (out, err) = run(name);
        assert!(!err.contains("check failed"), "{name}: {err}");
        assert!(!(out.is_empty() && err.is_empty()), "{name} did nothing");
    }
    // They fail where they are meant to, and say from where.
    let (out, err) = run("index_error");
    assert_eq!(out, "30\n");
    for place in [
        "index_error.sr:2:",
        "index_error.sr:6:",
        "index_error.sr:13:",
    ] {
        assert!(err.contains(place), "{err}");
    }
    let (out, err) = run("overflow");
    assert_eq!(out, "before\n");
    assert!(err.contains("stack overflow"), "{err}");
    assert_eq!(run("deep").0, "150000\n");
}

#[test]
fn listing_shows_native_code_and_what_has_none() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("listing.sr");
    let source = "add(a: i64, b: i64) : i64 { a + b }\nmain() { print(add(1, 2)) }\n";
    std::fs::write(&file, source).unwrap();
    let out = command(&["disasm", "--jit", file.to_str().unwrap()], ("LANG", "C"));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{text}");
    assert!(
        text.contains("main():\n  ; stays in the VM because of"),
        "{text}"
    );
    if cfg!(any(target_arch = "x86_64", target_arch = "aarch64")) {
        let (_, add) = text.split_once("add(i64, i64):").expect("a function");
        let add = add.split("main():").next().unwrap_or(add);
        assert!(add.contains("add") && add.contains("ret"), "{text}");
    }
}
