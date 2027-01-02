//! Black-box soundness tests for `super verify`.
//!
//! Each test pins one way the verifier could report success without having
//! established the law. They run the real binary, so they cover the CLI, the
//! engine, the VM executor, and the host functions together.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Run {
    ok: bool,
    json: Value,
    raw: String,
}

impl Run {
    fn law(&self, name: &str) -> &Value {
        self.json["laws"]
            .as_array()
            .and_then(|laws| laws.iter().find(|l| l["name"] == name))
            .unwrap_or_else(|| panic!("no result for `{name}` in {}", self.raw))
    }

    #[track_caller]
    fn expect(&self, name: &str, outcome: &str) -> &Value {
        let law = self.law(name);
        assert_eq!(law["outcome"], outcome, "{law:#}");
        law
    }
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("workspace root")
        .to_path_buf()
}

fn super_cmd(args: &[&str], file: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_super"))
        .arg("verify")
        .args(args)
        .arg(file)
        .current_dir(file.parent().expect("parent"))
        .env("SUPER_STD", repo_root().join("stdlib"))
        .env("NO_COLOR", "1")
        .output()
        .expect("run super")
}

fn verify_file(args: &[&str], file: &Path) -> Run {
    let mut all = vec!["--json"];
    // These tests ask what can be proved, not how fast: a debug build on a busy
    // machine needs several times the default budget.
    if !args.contains(&"--timeout") {
        all.extend(["--timeout", "120000"]);
    }
    all.extend_from_slice(args);
    let out = super_cmd(&all, file);
    let raw = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let json = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("--json stdout is not one JSON document ({e}):\n{raw}"));
    Run {
        ok: out.status.success(),
        json,
        raw,
    }
}

fn verify_with(args: &[&str], src: &str) -> Run {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("subject.sr");
    std::fs::write(&file, src).expect("write");
    verify_file(args, &file)
}

fn verify(src: &str) -> Run {
    verify_with(&[], src)
}

// --- Defect 1: proofs that never mention the law ---------------------------

#[test]
fn an_unrelated_proof_cannot_make_a_false_law_pass() {
    let run = verify(
        r#"
#law("one integer is missing")
small(n: i64) { #assert(n != 990017) }

#proof(small)
bogus(n: i64) { #assert(n == n) }
"#,
    );
    assert!(!run.ok, "{}", run.raw);
    let law = run.expect("small", "falsified");
    assert_eq!(law["code"], "E0502");
    assert_eq!(law["counterexample"]["n"], "990017");
}

#[test]
fn a_proof_does_not_upgrade_a_law_it_does_not_establish() {
    // True, but nothing is known about sines, so only running it can cover it.
    let run = verify(
        r#"
#law("sines are at most one")
sine_ok(x: f64) { #assert(!(host.sys_sin(x) > 1.0)) }

#proof(sine_ok)
bogus(x: f64) { #assert(1 == 1) }
"#,
    );
    run.expect("sine_ok", "bounded");
}

#[test]
fn a_false_lemma_fails_the_proof() {
    let run = verify(
        r#"
#law("adding zero")
zero(n: i64) { #assert(n + 0 == n) }

#proof(zero)
wrong(n: i64) { #assert(n * 2 == n) }
"#,
    );
    assert!(!run.ok, "{}", run.raw);
    let law = run.expect("zero", "unproved");
    assert_eq!(law["code"], "E0503");
    assert!(
        law["message"].as_str().unwrap().contains("wrong"),
        "{law:#}"
    );
}

// --- Defect 2: "smt" that was thirteen samples -----------------------------

#[test]
fn a_counterexample_no_sampler_would_guess_is_found() {
    let run = verify(
        r#"
#law("no square-ish collision")
rare(x: i64) { #assert(x * 3 + 7 != 370370370370) }
"#,
    );
    assert!(!run.ok, "{}", run.raw);
    let law = run.expect("rare", "falsified");
    assert_eq!(law["counterexample"]["x"], "123456790121");
}

#[test]
fn proved_means_all_inputs_and_tested_says_how_many() {
    let run = verify(
        r#"
#law("clamp lands in range")
clamp_ok(x: i64) {
    y = if x < 0 { 0 } else { if x > 255 { 255 } else { x } }
    #assert(y >= 0 && y <= 255)
}

#law("concat length")
concat_len(a: str, b: str) {
    #assert(host.sys_str_len(a + b) == host.sys_str_len(a) + host.sys_str_len(b))
}

#law("roots are ordered")
ordered(a: f64, b: f64) {
    if a >= 0.0 && a <= b { #assert(host.sys_sqrt(a) <= host.sys_sqrt(b)) } else { #assert(true) }
}

#law("the clock goes forward")
clock(n: i64) {
    before = host.sys_mono_ns()
    #assert(host.sys_mono_ns() + (n & 1) >= before)
}
"#,
    );
    assert!(run.ok, "{}", run.raw);
    run.expect("clamp_ok", "proved");
    let bounded = run.expect("concat_len", "bounded");
    let says = bounded["message"].as_str().unwrap();
    assert!(says.contains("ASCII texts of up to 4 characters"), "{says}");
    let bounded = run.expect("ordered", "bounded");
    let says = bounded["message"].as_str().unwrap();
    assert!(says.contains("floats in quarters from -"), "{says}");
    let tested = run.expect("clock", "tested");
    let (ran, met) = (
        tested["samples"]["run"].as_u64().unwrap(),
        tested["samples"]["satisfied"].as_u64().unwrap(),
    );
    assert!(ran >= 20 && met == ran, "{tested:#}");
}

// --- Defect 3: unsupported code counted as success --------------------------

#[test]
fn a_host_function_that_does_not_exist_is_not_a_pass() {
    let run = verify(
        r#"
#law("nothing equals nothing")
ghost(n: i64) { #assert(host.no_such_thing(n) == host.no_such_thing(n)) }

#law("closed form")
ghost_closed() { #assert(host.no_such_thing(1) == host.no_such_thing(2)) }
"#,
    );
    assert!(!run.ok, "{}", run.raw);
    for name in ["ghost", "ghost_closed"] {
        let law = run.expect(name, "unproved");
        assert!(
            law["message"].as_str().unwrap().contains("no_such_thing"),
            "{law:#}"
        );
    }
}

#[test]
fn a_law_that_asserts_nothing_is_not_a_pass() {
    let run = verify(
        r#"
#law("says nothing")
silent(n: i64) {
    m = n + 1
    print(m)
}
"#,
    );
    assert!(!run.ok, "{}", run.raw);
    run.expect("silent", "unproved");
}

// --- Defect 4: vacuity ------------------------------------------------------

#[test]
fn contradictory_preconditions_are_vacuous_not_proved() {
    let run = verify(
        r#"
#law("vacuous")
never_reached(n: i64) {
    ensure n > 5 else { return }
    ensure n < 5 else { return }
    #assert(1 == 2)
}

#law("vacuous over strings")
never_sampled(s: str) {
    ensure host.sys_str_len(s) == 999983 else { return }
    #assert(1 == 2)
}
"#,
    );
    assert!(!run.ok, "{}", run.raw);
    for name in ["never_reached", "never_sampled"] {
        let law = run.expect(name, "unproved");
        assert_eq!(law["code"], "E0503");
        assert!(
            law["message"].as_str().unwrap().contains("precondition"),
            "{law:#}"
        );
    }
}

#[test]
fn a_failed_precondition_is_not_a_counterexample() {
    let run = verify(
        r#"
#law("halving a positive number shrinks it")
half(n: i64) {
    ensure n > 0 else { return }
    #assert(n / 2 < n)
}
"#,
    );
    assert!(run.ok, "{}", run.raw);
    run.expect("half", "proved");
}

// --- Defect 5: typed samples -------------------------------------------------

#[test]
fn parameters_are_sampled_at_their_declared_types() {
    let run = verify(
        r#"
+User = {
    id: i64
    name: str
    tags: _
}

#law("nan breaks reflexivity")
reflexive(x: f64) {
    // Infinities are not equal to themselves either; leave only NaN.
    ensure !(x > 1.0e300) && !(x < -1.0e300) else { return }
    #assert(x == x)
}

#law("bytes are not characters")
ascii_only(s: str) { #assert(host.sys_str_len(s) == host.sys_arr_len(host.sys_str_to_bytes(s))) }

#law("names are short")
short_name(u: User) { #assert(host.sys_str_len(u.name) < 8) }

#law("flags are true")
flag(b: bool) { #assert(b) }

#law("bytes fit a byte")
byte_range(b: u8) { #assert(b >= 0 && b <= 255) }

#law("small ints are not that small")
i8_small(b: i8) { #assert(b < 127) }
"#,
    );
    assert!(!run.ok, "{}", run.raw);
    let nan = run.expect("reflexive", "falsified");
    assert_eq!(nan["counterexample"]["x"], "NaN");
    let user = run.expect("short_name", "falsified");
    assert!(
        user["counterexample"]["u"]
            .as_str()
            .unwrap()
            .contains("name:"),
        "{user:#}"
    );
    run.expect("ascii_only", "falsified");
    run.expect("flag", "falsified");
    run.expect("byte_range", "proved");
    let i8_law = run.expect("i8_small", "falsified");
    assert_eq!(i8_law["counterexample"]["b"], "127");
}

#[test]
fn counterexamples_are_shrunk() {
    let run = verify(
        r#"
#law("strings stay short")
short(s: str) { #assert(host.sys_str_len(s) < 5) }
"#,
    );
    let law = run.expect("short", "falsified");
    let shown = law["counterexample"]["s"].as_str().unwrap();
    assert_eq!(shown.len(), 7, "five characters and two quotes: {shown}");
}

// --- Defect 6: a user function shadowed by a builtin --------------------------

#[test]
fn a_function_returning_nothing_is_not_replaced_by_a_builtin() {
    let run = verify(
        r#"
len(x: str) {
    _ = x
    return
}

#law("uses the module's own len")
own_len() { #assert(len("abcde") == 5) }
"#,
    );
    assert!(!run.ok, "{}", run.raw);
    run.expect("own_len", "falsified");
}

// --- Defect 7: runtime semantics ----------------------------------------------

#[test]
fn arithmetic_matches_the_vm() {
    let run = verify(
        r#"
#law("shift counts are masked")
masked(x: i64) { #assert((x << 64) == x && (x >>> 64) == x) }

#law("division by zero panics")
divides(a: i64, b: i64) { #assert((a / b) * b + a % b == a) }

#law("guarded division")
divides_guarded(a: i64, b: i64) {
    ensure b != 0 else { return }
    #assert((a / b) * b + a % b == a)
}

#law("increment grows")
grows(x: i64) { #assert(x + 1 > x) }
"#,
    );
    run.expect("masked", "proved");
    let div = run.expect("divides", "falsified");
    assert_eq!(div["counterexample"]["b"], "0");
    assert!(
        div["message"].as_str().unwrap().contains("by zero"),
        "{div:#}"
    );
    run.expect("divides_guarded", "proved");
    let grows = run.expect("grows", "falsified");
    assert_eq!(grows["counterexample"]["x"], i64::MAX.to_string());
}

#[test]
fn loops_and_compound_assignment_really_run() {
    let run = verify(
        r#"
sum_to(n: i64) : i64 {
    total = 0
    i = 1
    while i <= n {
        total += i
        i += 1
    }
    total
}

#law("gauss")
gauss() { #assert(sum_to(100) == 5050) }

#law("off by one")
gauss_wrong() { #assert(sum_to(100) == 1) }

#law("late failure inside a loop")
in_loop() { for 0..10 { #assert(it < 9) } }

#law("failure inside a branch")
in_branch(n: i64) { if n == 77001 { #assert(n < 0) } else { #assert(true) } }
"#,
    );
    let gauss = run.expect("gauss", "checked");
    assert_eq!(gauss["passed"], true);
    run.expect("gauss_wrong", "falsified");
    run.expect("in_loop", "falsified");
    let branch = run.expect("in_branch", "falsified");
    assert_eq!(branch["counterexample"]["n"], "77001");
}

#[test]
fn a_law_that_does_not_terminate_is_unproved() {
    let run = verify_with(
        &["--timeout", "300"],
        r#"
spin(n: i64) : i64 {
    x = n
    while true { x += 1 }
    x
}

#law("never finishes")
forever() { #assert(spin(1) == 1) }

#law("recurses forever")
deep() { #assert(down(1) == 1) }

down(n: i64) : i64 => down(n + 1) + 1
"#,
    );
    assert!(!run.ok, "{}", run.raw);
    run.expect("forever", "unproved");
    run.expect("deep", "unproved");
}

// --- Proof bookkeeping ----------------------------------------------------------

#[test]
fn a_proof_of_a_law_that_does_not_exist_fails_the_run() {
    let run = verify(
        r#"
#law("fine")
fine(n: i64) { #assert(n == n) }

#proof(renamed_away)
orphan(n: i64) { #assert(n == n) }
"#,
    );
    assert!(!run.ok, "{}", run.raw);
    let orphan = run.expect("orphan", "unproved");
    assert_eq!(orphan["code"], "E0503");
    assert!(orphan["message"].as_str().unwrap().contains("renamed_away"));
}

#[test]
fn every_proof_of_a_law_is_checked() {
    let run = verify(
        r#"
#law("fine")
fine(n: i64) { #assert(n == n) }

#proof(fine)
first_is_bad(n: i64) { #assert(n == 3) }

#proof(fine)
second_is_good(n: i64) { #assert(n == n) }
"#,
    );
    assert!(!run.ok, "{}", run.raw);
    let law = run.expect("fine", "unproved");
    assert!(law["message"].as_str().unwrap().contains("first_is_bad"));
}

#[test]
fn a_proof_parameter_must_have_the_laws_type() {
    let run = verify(
        r#"
#law("bounded")
bounded(n: i64) { #assert(n - n == 0) }

#proof(bounded)
narrowed(n: u8) { #assert(n <= 255) }
"#,
    );
    assert!(!run.ok, "{}", run.raw);
    let law = run.expect("bounded", "unproved");
    assert!(law["message"].as_str().unwrap().contains("u8"), "{law:#}");
}

#[test]
fn proved_lemmas_are_assumptions_for_the_law() {
    // The report says which lemmas were established and available.
    let run = verify(
        r#"
#law("difference of squares")
squares(a: i64, b: i64) { #assert((a + b) * (a - b) == a * a - b * b) }

#proof(squares)
expand(a: i64, b: i64) { #assert((a + b) * (a - b) == a * a - a * b + b * a - b * b) }
"#,
    );
    assert!(run.ok, "{}", run.raw);
    let law = run.expect("squares", "proved");
    assert_eq!(law["lemmas"], 1, "{law:#}");
}

// --- Reporting and flags ----------------------------------------------------------

#[test]
fn require_proved_rejects_laws_that_were_only_tested() {
    let src = r#"
#law("trivially proved")
p(n: i64) { #assert(n == n) }

#law("closed")
c() { #assert(2 + 2 == 4) }

#law("only tested")
t(n: i64) { #assert(host.sys_mono_ns() + (n & 1) >= 0) }

#law("only bounded")
b(xs: _) { #assert(xs.len() >= 0) }
"#;
    assert!(verify(src).ok);
    let strict = verify_with(&["--require-proved"], src);
    assert!(!strict.ok, "{}", strict.raw);
    // The outcome is still reported as what it is.
    strict.expect("t", "tested");
    strict.expect("b", "bounded");
    strict.expect("p", "proved");
    let without_t = src.split("#law(\"only tested\")").next().unwrap();
    assert!(verify_with(&["--require-proved"], without_t).ok);
    let with_b = format!(
        "{without_t}#law(\"only bounded\"){}",
        src.split("#law(\"only bounded\")").nth(1).unwrap()
    );
    assert!(!verify_with(&["--require-proved"], &with_b).ok);
}

/// `#never_panics` before a function is a law about all inputs; a sample does not do.
#[test]
fn a_function_that_never_panics() {
    let run = verify(
        r#"
#never_panics
unsafe_ratio(a: i64, b: i64) : i64 => a / b

#requires(b != 0)
#never_panics
ratio(a: i64, b: i64) : i64 => a / b

#never_panics
at(xs: [i64], i: i64) : i64 {
    if i < 0 || i >= len(xs) { return 0 }
    xs[i]
}

#never_panics
beyond(xs: [i64], i: i64) : i64 => xs[i]

#never_panics
endless(n: i64) : i64 => n == 0 ? 0 : 1 + endless(n + 1)

Meter = {
    step: i64
    #never_panics
    #ensures(result == 0 || self.step != 0)
    steps(self, way: i64) : i64 {
        if self.step == 0 { return 0 }
        way / self.step
    }
}
"#,
    );
    assert!(!run.ok, "{}", run.raw);
    run.expect("unsafe_ratio.contract", "falsified");
    run.expect("ratio.contract", "proved");
    run.expect("at.contract", "bounded");
    run.expect("beyond.contract", "falsified");
    run.expect("Meter.steps.contract", "proved");
    assert_ne!(run.law("endless.contract")["passed"], true, "{}", run.raw);

    let sampled = "#never_panics\nlater(n: i64) : i64 { host.sys_mono_ns() + (n & 1) }\n";
    let run = verify(sampled);
    assert!(!run.ok, "{}", run.raw);
    run.expect("later.contract", "tested");
    assert!(verify(&sampled.replace("#never_panics", "#ensures(true)")).ok);
}

/// What the lengths of arrays and texts add: all contents, at every small length.
#[test]
fn small_arrays_and_texts_are_covered_completely() {
    let run = verify(
        r#"
backwards(xs: _) {
    out = []
    n = xs.len()
    for 0..n { @out.push(xs[n - 1 - it]) }
    out
}
total(xs: _) : i64 {
    sum = 0
    for xs { sum += it }
    sum
}

#law("the order of numbers does not matter to their sum")
sums(xs: _) { #assert(total(backwards(xs)) == total(xs) && backwards(backwards(xs)) == xs) }

#law("false for one array in 2^192")
needle(xs: _) { #assert(xs.len() != 3 || xs[1] != 918273645) }

#law("false for one text")
word(s: str) { #assert(s + "!" != "zq~!") }

#law("false, but only for longer arrays, which are sampled")
long(xs: _) { #assert(xs.len() < 6) }

#law("a condition that small inputs do not meet leaves nothing to claim")
never_small(xs: _) {
    ensure xs.len() > 6 else { return }
    #assert(backwards(xs)[0] == xs[xs.len() - 1])
}

#law("two texts and a number")
found(a: str, b: str, n: i64) {
    whole = a + "=" + b
    at = host.sys_str_find(whole, "=", 0)
    #assert(at >= 0 && at <= host.sys_str_len(a) && whole[at] == "=" && n + at - at == n)
}
"#,
    );
    assert!(!run.ok, "{}", run.raw);
    run.expect("sums", "bounded");
    run.expect("found", "bounded");
    run.expect("never_small", "tested");
    run.expect("long", "falsified");
    let needle = run.expect("needle", "falsified");
    assert_eq!(needle["tier"], "smt");
    assert_eq!(needle["counterexample"]["xs"], "[0, 918273645, 0]");
    let word = run.expect("word", "falsified");
    assert_eq!(word["counterexample"]["s"], "\"zq~\"");
}

#[test]
fn the_summary_counts_every_outcome() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("subject.sr");
    std::fs::write(
        &file,
        r#"
#law("a")
a(n: i64) { #assert(n == n) }
#law("b")
b() { #assert(1 == 1) }
#law("c")
c(n: i64) { #assert(host.sys_mono_ns() + (n & 1) >= 0) }
#law("d")
d(n: i64) { #assert(n == 0) }
#law("e")
e(n: i64) {
    ensure n != n else { return }
    #assert(n == 0)
}
#law("f")
f(xs: _) { #assert(xs.len() >= 0) }
"#,
    )
    .unwrap();
    let run = verify_file(&[], &file);
    for k in [
        "proved",
        "checked",
        "bounded",
        "tested",
        "falsified",
        "unproved",
    ] {
        assert_eq!(run.json[k], 1, "{k}: {}", run.raw);
    }
    let out = super_cmd(&[], &file);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        text.contains("1 proved, 1 checked, 1 bounded, 1 tested, 1 falsified, 1 unproved"),
        "{text}"
    );
}

#[test]
fn an_unproved_goal_is_printed() {
    let run = verify_with(
        &["--solver", "smt"],
        r#"
#law("needs testing")
open(s: str, n: i64) {
    ensure n > 3 else { return }
    #assert(host.sys_str_len(s) >= 0)
}
"#,
    );
    assert!(!run.ok, "{}", run.raw);
    let law = run.expect("open", "unproved");
    assert!(
        law["open_goal"].as_str().unwrap().contains("sys_str_len"),
        "{law:#}"
    );
    assert!(!law["message"].as_str().unwrap().is_empty());
}

// --- laws.lock ----------------------------------------------------------------------

#[test]
fn locked_laws_covers_helpers_the_law_calls() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Pod.toml"),
        "[pod]\nname = \"t\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    let main = root.join("src/main.sr");
    std::fs::write(
        &main,
        "+double(n: i64) : i64 => n * 2\n\nmain() { print(double(2)) }\n",
    )
    .unwrap();
    let law = |helper: &str, body: &str| {
        std::fs::write(
            root.join("src/main.law.sr"),
            format!(
                "law_inner(n: i64) : i64 => {helper}\nlaw_expected(n: i64) : i64 => law_inner(n)\n\n\
                 #law(\"double doubles\")\ndoubles(n: i64) {{\n    {body}\n}}\n"
            ),
        )
        .unwrap();
    };
    let body = "#assert(double(n) == law_expected(n))";
    law("n + n", body);
    assert!(verify_file(&[], &main).ok);
    assert!(verify_file(&["--locked-laws"], &main).ok);
    // The law's own text is untouched, but what it claims has changed.
    law("double(n)", body);
    let run = verify_file(&["--locked-laws"], &main);
    assert!(!run.ok, "{}", run.raw);
    assert!(run.raw.contains("laws.lock"), "{}", run.raw);
    // Loop bounds, operators, and guards are part of a law's text too.
    law(
        "n + n",
        "for 0..3 { #assert(double(it) == law_expected(it)) }\n    #assert(n == n)",
    );
    assert!(verify_file(&[], &main).ok);
    law(
        "n + n",
        "for 0..2 { #assert(double(it) == law_expected(it)) }\n    #assert(n == n)",
    );
    assert!(!verify_file(&["--locked-laws"], &main).ok);
}

/// The right side of `&&` and `||` only has to be defined when it runs.
#[test]
fn logic_short_circuits() {
    let run = verify(
        r#"
quotient_is(n: i64, d: i64, q: i64) : bool => d != 0 && n / d == q

#law("guarded division never panics")
guarded(n: i64, d: i64) {
    #assert(!quotient_is(n, d, 1) || d != 0)
}

#law("a guarded index never panics")
guarded_index(i: i64) {
    xs = [4, 5, 6]
    #assert(i < 0 || i >= 3 || xs[i] == i + 4)
}

#law("an unguarded division can panic")
unguarded(n: i64, d: i64) {
    #assert(n / d == n / d || d == 0)
}
"#,
    );
    run.expect("guarded", "proved");
    run.expect("guarded_index", "proved");
    let bad = run.expect("unguarded", "falsified");
    assert!(
        bad["message"]
            .as_str()
            .unwrap()
            .contains("division by zero")
    );
}

/// An index out of range stops the program; it does not produce a value.
#[test]
fn an_index_out_of_range_is_a_panic() {
    let run = verify(
        r#"
#law("reading may leave the array")
read(i: i64) {
    ensure i >= 0 else { return }
    xs = [1, 1, 1]
    x = xs[i]
    #assert(x == 1 || x != 1)
}

#law("writing may leave the array")
write(i: i64) {
    ensure i <= 2 else { return }
    xs = [1, 1, 1]
    xs[i] = 1
    #assert(xs[0] == 1)
}

#law("minus one is not the last element")
negative() {
    xs = [1, 2, 3]
    #assert(xs[-1] == 3 || true)
}

#law("bounds that hold are enough")
bounded(i: i64) {
    ensure i >= 0 && i < 3 else { return }
    xs = [1, 1, 1]
    xs[i] = 7
    #assert(xs[i] == 7)
}
"#,
    );
    for name in ["read", "write", "negative"] {
        let law = run.expect(name, "falsified");
        let message = law["message"].as_str().unwrap();
        assert!(message.contains("out of bounds for length 3"), "{message}");
    }
    run.expect("bounded", "proved");
}

#[test]
fn an_absent_map_key_is_none_and_slices_clamp() {
    let run = verify(
        r#"
#law("lookup")
lookup(v: i64) {
    m = {a: v}
    #assert(m["a"] == v)
    #assert(m["b"] == none)
}

#law("slices clamp")
clamps(v: i64) {
    xs = [v, v + 1, v + 2]
    #assert(xs[1..9].len() == 2)
    #assert(xs[-4..1].len() == 1)
}
"#,
    );
    run.expect("lookup", "proved");
    run.expect("clamps", "proved");
}

/// A method that several types declare is chosen by the receiver's type.
#[test]
fn untyped_receivers_dispatch_by_type() {
    let run = verify(
        r#"
Sum = {
    n: i64 = 0
    add(@self, x: i64) { self.n += x }
    done(self) : i64 => self.n
}

Count = {
    n: i64 = 0
    add(@self, _x: i64) { self.n += 1 }
    done(self) : i64 => self.n
}

fold(a: i64, b: i64, seed: _) {
    acc = seed
    @acc.add(a)
    @acc.add(b)
    acc.done()
}

#law("each type uses its own methods")
dispatch(a: i64, b: i64) {
    #assert(fold(a, b, Sum.{n: a}) == a + a + b)
    #assert(fold(a, b, Count.{n: a}) == a + 2)
}
"#,
    );
    run.expect("dispatch", "proved");
}

#[test]
fn a_call_to_nothing_in_a_law_is_a_compile_error() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("subject.sr");
    let src = "#law(\"typo\")\ntypo(n: i64) {\n    #assert(no_such_function(n) == n)\n}\n";
    std::fs::write(&file, src).expect("write");
    let out = super_cmd(&[], &file);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        err.contains("E0101") && err.contains("no_such_function"),
        "{err}"
    );
}

/// `{total as model}` brings `model` alone. If it brought `total` as well, the law would compare
/// `b.total` with itself.
#[test]
fn a_name_imported_as_another_does_not_stand_in_for_the_program_s_own() {
    let dir = tempfile::tempdir().expect("tempdir");
    for (file, text) in [
        ("a.sr", "+total(x: i64) : i64 => x + 1\n"),
        ("b.sr", "+total(x: i64) : i64 => x + x\n"),
        ("main.sr", "use a.{total}\n\nmain() { print(total(4)) }\n"),
        (
            "main.law.sr",
            "use b.{total as model}\n\n#law(\"total is what the model says\")\n\
             same(x: i64) { #assert(total(x) == model(x)) }\n",
        ),
    ] {
        std::fs::write(dir.path().join(file), text).expect("write");
    }
    let run = verify_file(&[], &dir.path().join("main.sr"));
    assert!(!run.ok, "{}", run.raw);
    run.expect("same", "falsified");
}

#[test]
fn a_variable_does_not_stand_in_for_what_a_law_calls() {
    let dir = tempfile::tempdir().expect("tempdir");
    for (file, text) in [
        (
            "b.sr",
            "+height(x: i64) : i64 => x * 100\n+#tall { ($e:expr) => { height($e) } }\n",
        ),
        (
            "main.sr",
            "use b.{height as tall}\n\ngo(a: i64) : i64 {\n    height = tall(a)\n    height\n}\n\n\
             main() { print(go(1)) }\n",
        ),
        (
            "main.law.sr",
            "use b.{#tall}\n\n#law(\"it is a hundred times as much\")\n\
             much(a: i64) { #assert(go(a) == a * 100) }\n\n\
             #law(\"it is twice as much\")\n\
             twice(height: i64) { #assert(#tall(height) == height + height) }\n",
        ),
    ] {
        std::fs::write(dir.path().join(file), text).expect("write");
    }
    let run = verify_file(&[], &dir.path().join("main.sr"));
    run.expect("much", "proved");
    run.expect("twice", "falsified");
    assert!(!run.raw.contains('\u{E000}'), "{}", run.raw);
}

/// A method comes before a function of its name, whatever the function is called inside of the
/// compiler: `one` below gives the price, and not always a hundred.
#[test]
fn a_function_does_not_stand_in_for_a_method() {
    let dir = tempfile::tempdir().expect("tempdir");
    let main = "Item = {\n    price: i64\n\n    cost(self) : i64 => self.price\n}\n\n\
                cost(_n, _unit) : i64 => 100\none(x) : i64 => x.cost()\n\n\
                main() { print(one(Item{price: 3})) }\n";
    let laws = "#fee { () => { cost(1, 2) } }\n\n#law(\"always a hundred\")\n\
                always(cost: i64) { #assert(one(Item{price: cost}) == #fee) }\n\n\
                #law(\"the price\")\nprice(n: i64) { #assert(one(Item{price: n}) == n) }\n";
    std::fs::write(dir.path().join("main.sr"), main).expect("write");
    std::fs::write(dir.path().join("main.law.sr"), laws).expect("write");
    let run = verify_file(&[], &dir.path().join("main.sr"));
    run.expect("always", "falsified");
    assert!(!run.raw.contains('\u{E000}'), "{}", run.raw);
}

/// `size as vol` is not the method `size` of the value.
#[test]
fn a_function_under_another_name_is_no_method() {
    let dir = tempfile::tempdir().expect("tempdir");
    let main = "use b\nuse b.{size as vol}\n\nS = {\n    n: i64\n\n    size(self) : i64 => self.n\n}\n\n\
                go(x) : i64 => x.vol()\n\nmain() { print(go(S{n: 4})) }\n";
    let laws = "#law(\"its own\")\nown(n: i64) { #assert(S{n: n}.vol() == n) }\n\n\
                #law(\"the function\")\n\
                same(n: i64) { #assert(S{n: n}.vol() == b.size(1) && go(S{n: n}) == 9) }\n";
    std::fs::write(dir.path().join("b.sr"), "+size(_x) : i64 => 9\n").expect("write");
    std::fs::write(dir.path().join("main.sr"), main).expect("write");
    std::fs::write(dir.path().join("main.law.sr"), laws).expect("write");
    let run = verify_file(&[], &dir.path().join("main.sr"));
    run.expect("own", "falsified");
    run.expect("same", "proved");
}

/// What another file defines, or a variable that shares a name, is no change of a law.
#[test]
fn a_lock_only_depends_on_what_the_law_says() {
    let dir = tempfile::tempdir().expect("tempdir");
    let write = |file: &str, text: &str| {
        std::fs::write(dir.path().join(file), text).expect("write");
    };
    write(
        "Pod.toml",
        "[pod]\nname = \"locked\"\nversion = \"0.1.0\"\n",
    );
    let main = "use b\n\nmain() { print(b.total(1)) }\n";
    write(
        "b.sr",
        "+total(n: i64) : i64 => n + 1\n+#more { ($e:expr) => { total($e) } }\n",
    );
    write("main.sr", main);
    write(
        "main.law.sr",
        "use b\n\nhalf(n: i64) : i64 => n + 1\n\n#law(\"one more\")\n\
         same(n: i64) { #assert(b.total(n) == half(n)) }\n",
    );
    let entry = dir.path().join("main.sr");
    verify_file(&[], &entry).expect("same", "proved");
    let lock = || std::fs::read_to_string(dir.path().join("laws.lock")).expect("a lock");
    let before = lock();
    // Another `total` and another `half`, and variables next to a macro that means the function.
    write(
        "c.sr",
        "+total(n: i64) : i64 => n\n+half(n: i64) : i64 => n\n",
    );
    let clash =
        "use b.{#more}\nuse c\n\nhalved(total: i64) : i64 => #more(total) + c.half(total)\n";
    write(
        "main.sr",
        &main.replace("use b\n", &format!("use b\n{clash}")),
    );
    verify_file(&["--locked-laws"], &entry).expect("same", "proved");
    assert_eq!(lock(), before);
}

#[test]
fn a_law_about_a_value_with_a_destructor_is_run() {
    let run = verify(
        r#"
state closed = 0

Door: Drop = {
    n: i64
    drop(@self) { closed += self.n }
}

leave(n: i64) : i64 {
    closed = 0
    if true {
        _door = Door{n}
        closed = 1
    }
    closed
}

twice(n: i64) => n + n

#law("what a model without destructors would prove")
forgotten(n: i64) { #assert(leave(n) == 1) }

#law("the destructor has run")
counted(n: i64) { #assert(leave(n) == n + 1) }

#law("other laws in the program are still proved")
unaffected(n: i64) { #assert(twice(n) == n * 2) }
"#,
    );
    assert!(!run.ok, "{}", run.raw);
    run.expect("forgotten", "falsified");
    let counted = run.expect("counted", "bounded");
    assert_eq!(counted["tier"], "exhaustive");
    run.expect("unaffected", "proved");
}

#[test]
fn floats_are_reasoned_about_as_the_machine_has_them() {
    let run = verify(
        r#"
small(x: i64) : f64 => host.sys_to_float(x % 1000)

#law sums_commute(a: f64, b: f64) {
    x = a + b
    #assert(x == b + a || x != x)
}
#law whole_sums_associate(a: i64, b: i64, c: i64) {
    #assert(small(a) + (small(b) + small(c)) == (small(a) + small(b)) + small(c))
}
#law halves(a: i64) { #assert(small(a) / 2.0 * 2.0 == small(a)) }
#law order_is_total_without_nan(a: f64, b: f64) {
    if a == a && b == b { #assert(a < b || a == b || a > b) }
}
#law floor_is_below(a: i64) {
    x = small(a) / 4.0
    f = host.sys_floor(x)
    #assert(f <= x && x < f + 1.0)
}

#law nan(a: f64) { #assert(a == a) }
#law sums_associate(a: f64, b: f64, c: f64) {
    if a - a == 0.0 && b - b == 0.0 && c - c == 0.0 { #assert(a + (b + c) == (a + b) + c) }
}
#law minus_zero(a: f64) { if a == 0.0 { #assert(1.0 / a > 0.0) } }
#law every_integer_is_a_float(a: i64) { #assert(host.sys_to_int(host.sys_to_float(a)) == a) }
#law one_more_is_more(a: f64) { if a > 0.0 { #assert(a + 1.0 > a) } }
"#,
    );
    for law in [
        "sums_commute",
        "whole_sums_associate",
        "halves",
        "order_is_total_without_nan",
        "floor_is_below",
    ] {
        run.expect(law, "proved");
    }
    for law in [
        "nan",
        "sums_associate",
        "minus_zero",
        "every_integer_is_a_float",
        "one_more_is_more",
    ] {
        run.expect(law, "falsified");
    }
}

#[test]
fn an_error_says_what_it_says_on_every_path() {
    let run = verify(
        r#"
half(n: i64) : i64! {
    ensure n % 2 == 0 else { fail "odd {n % 2}" }
    n / 2
}
text(n: i64) : str {
    half(n) or err { return err }
    "even"
}

#law doubles(n: i64) { #assert((half(n) or 0) * 2 == n || n % 2 != 0) }
#law says_even(n: i64) { if n % 2 == 0 { #assert(text(n) == "even") } }
#law always_even(n: i64) { #assert(text(n) == "even") }
#law one_text_for_odd(n: i64) { if n % 2 != 0 { #assert(text(n) == "odd 1") } }
"#,
    );
    run.expect("doubles", "proved");
    run.expect("says_even", "proved");
    run.expect("always_even", "falsified");
    // `%` keeps the sign, so an odd number below zero says "odd -1".
    run.expect("one_text_for_odd", "falsified");
}

#[test]
fn a_loop_does_not_work_out_a_product_early() {
    // `base * 10` is only the product of one branch.
    let run = verify(
        r#"
price(qty: i64, base: i64) : i64 {
    total = 0
    for i in 0..2 { total += (if i < qty { i } else { base }) * 10 }
    total
}

#law("two paid items")
paid(base: i64) { #assert(price(2, base) == 10) }

#law("wrong")
wrong(base: i64) { #assert(price(2, base) == 1) }
"#,
    );
    run.expect("paid", "proved");
    run.expect("wrong", "falsified");
}

#[test]
fn a_range_is_the_list_of_its_numbers() {
    let run = verify(
        r#"
#law("equal to a list")
same(x: i64) { #assert([x, 1, 2] != (0..3)) }
#law("inside a list")
inner(n: i64) { #assert([(0..2)] != [[n, 1]]) }
#law("an element")
item(x: i64) {
    ensure x >= 0 && x < 5 else { return }
    r = 5..10
    #assert(r[x] != 5 + x)
}
#law("outside")
outside(x: i64) {
    r = 5..10
    v = r[x]
    #assert(v == v)
}
#law("one of them")
one(x: i64) {
    r = 5..10
    #assert(r[1] + x == 6 + x)
}
"#,
    );
    for law in ["same", "inner", "item", "outside"] {
        run.expect(law, "falsified");
    }
    run.expect("one", "proved");
}

#[test]
fn a_parameter_that_is_dropped_drops_as_the_program_does() {
    let run = verify(
        r#"
state closed: i64 = 0
R: Drop = {
    n: i64
    drop(@self) { closed += 1 }
}
W = { r: R }
put(w: W, q: R) : i64 {
    w.r = q
    closed
}
#law("replacing a field")
field(w: W, q: R) { #assert(put(w, q) == 0) }
#law("values made in the law")
made(n: i64) { #assert(put(W{r: R{n}}, R{n}) == 0) }
"#,
    );
    run.expect("field", "falsified");
    run.expect("made", "falsified");
}

#[test]
fn rounding_is_known_for_every_float() {
    let run = verify(
        r#"
#law("floor is not above")
floor(x: f64) { #assert(host.sys_floor(x) <= x || x != x) }
#law("ceil and floor mirror each other")
mirror(x: f64) { #assert(host.sys_ceil(x) == -host.sys_floor(-x) || x != x) }
#law("just under a half")
half(x: f64) {
    ensure x == 0.49999999999999994 else { return }
    #assert(host.sys_round(x) == 0.0)
}
#law("too large for an integer")
large(x: f64) {
    ensure x > 1.0e19 else { return }
    #assert(host.sys_to_int(x) == 9223372036854775807)
}
#law("no float is that integer")
never(x: f64) { #assert(host.sys_to_int(x) != 123456789012) }
#law("rounding goes up a quarter at most")
quarter(x: f64) { #assert(host.sys_round(x) <= x + 0.25 || x != x) }
"#,
    );
    for law in ["floor", "mirror", "half", "large"] {
        run.expect(law, "proved");
    }
    run.expect("never", "falsified");
    run.expect("quarter", "falsified");
}

#[test]
fn lists_maps_and_trees_can_be_asked_for() {
    let run = verify(
        r#"
Tree = {
    v: i64
    kids: [Tree]
}
Expr = {
    Num(n: i64)
    Neg(e: Expr)
    Add(a: Expr, b: Expr)
}
size(t: Tree) : i64 {
    n = 1
    for t.kids { n += size(it) }
    n
}
eval(e: Expr) : i64 {
    when e {
        Expr.Num { n } => n
        Expr.Neg { e } => 0 - eval(e)
        Expr.Add { a, b } => eval(a) + eval(b)
    }
}
#law("lists")
lists(xs: [i64], ys: [i64]) { #assert((xs + ys).len() == xs.len() + ys.len()) }
#law("short lists")
short(xs: [i64]) { #assert(xs.len() < 3) }
#law("maps")
maps(m: {str: i64}, k: str) {
    m[k] = 3
    #assert((m[k] or 0) == 3)
}
#law("small maps")
small(m: {str: i64}) { #assert(m.len() < 2) }
#law("trees")
trees(t: Tree) { #assert(size(t) >= 1) }
#law("low trees")
low(t: Tree) { #assert(size(t) < 4) }
#law("expressions")
exprs(e: Expr) { #assert(eval(Expr.Neg(e)) == 0 - eval(e)) }
#law("small results")
results(e: Expr) { #assert(eval(e) < 100) }
"#,
    );
    for law in ["lists", "maps", "trees", "exprs"] {
        let outcome = &run.law(law)["outcome"];
        assert!(
            ["tested", "bounded", "proved"].iter().any(|o| outcome == o),
            "{law}: {}",
            run.raw
        );
    }
    for law in ["short", "small", "low", "results"] {
        run.expect(law, "falsified");
    }
}

#[test]
fn a_number_in_a_text_is_the_number() {
    let r = verify(
        r##"
#law("true: what is around numbers tells them apart")
lists_differ(a: i64, b: i64, c: i64, d: i64) {
    #assert(("{a}, {b}" == "{c}, {d}") == (a == c && b == d))
}

#law("false: nothing is between them")
glued(a: i64, b: i64, c: i64, d: i64) {
    #assert(("{a}{b}" == "{c}{d}") == (a == c && b == d))
}

#law("true: digits of every number, also of the least one")
least(n: i64) {
    s = "{n}"
    #assert((s[0] == "-") == (n < 0))
    #assert(s.len() <= 20)
    #assert((s.len() == 20) == (n <= -1000000000000000000))
}

#law("false: only for the least number and its neighbours")
too_short(n: i64) { #assert("{n}".len() < 20) }

#law("false: a number is not its text with a sign in front")
plus(n: i64) { #assert("{n}" != "-7") }

#law("true: bools are words")
words(p: bool, q: bool) { #assert(("{p}/{q}" == "true/{p}") == (p && q)) }

#law("true: a list as text begins with its first number")
listed(a: i64, b: i64) { #assert("{[a, b]}" == "[{a}, {b}]") }
"##,
    );
    for law in ["lists_differ", "least", "words", "listed"] {
        r.expect(law, "proved");
    }
    for law in ["glued", "too_short", "plus"] {
        assert!(
            !["proved", "bounded"].contains(&r.law(law)["outcome"].as_str().unwrap()),
            "{:#}",
            r.law(law)
        );
    }
    r.expect("too_short", "falsified");
    r.expect("plus", "falsified");
}

#[test]
fn a_function_without_a_model_is_not_made_up() {
    let r = verify(
        r##"
#law("true: the same argument, the same result")
same(x: f64, y: f64) {
    if x == y && x != 0.0 { #assert(host.sys_sin(x) == host.sys_sin(y) || x - x != 0.0) }
    else { #assert(true) }
}

#law("true: a root is not negative")
root(n: i64) { #assert(!(host.sys_sqrt(n) < 0.0)) }

#law("false: a negative number has none")
root_of_all(n: i64) { #assert(host.sys_sqrt(n) >= 0.0) }

#law("false, but no model says why")
sine(n: i64) { #assert(host.sys_sin(n) < 0.99) }

#law("not reached: no sine is above one")
never(n: i64) {
    ensure host.sys_sin(n) > 1.5 else { return }
    #assert(n == 0)
}

#law("not reached, and no fact here says so")
never_known(n: i64) {
    ensure host.sys_exp(n) == 0.5 && host.sys_exp(n + 1) == 0.5 else { return }
    #assert(host.sys_exp(n) == host.sys_exp(n + 1))
}

#law("false: texts of one length have one hash")
one_hash(a: i64, b: i64) { #assert(a.hash() == b.hash()) }

#law("true: equal values have one hash")
equal_hash(a: i64, b: i64) { #assert(a != b || a.hash() == b.hash()) }

#law("true: a digest has 64 characters")
digest(s: str) { #assert(host.sys_sha256(s).len() == 64) }

#law("false: digests differ")
all_the_same(s: str, t: str) { #assert(host.sys_sha256(s) == host.sys_sha256(t)) }
"##,
    );
    for law in ["same", "root", "equal_hash"] {
        r.expect(law, "proved");
    }
    r.expect("digest", "bounded");
    for law in [
        "root_of_all",
        "sine",
        "never",
        "never_known",
        "one_hash",
        "all_the_same",
    ] {
        assert!(
            !["proved", "bounded"].contains(&r.law(law)["outcome"].as_str().unwrap()),
            "{:#}",
            r.law(law)
        );
    }
    r.expect("root_of_all", "falsified");
    r.expect("one_hash", "falsified");
    r.expect("all_the_same", "falsified");
}

#[test]
fn what_the_clock_says_during_setup_is_not_a_constant() {
    let r = verify(
        r##"
now() : i64 => host.sys_unix_ns()

LIMIT = 40 + 2
STARTED = now()
LATE = STARTED % 2 == 0
NAMES = ["a", "b"]
PICKED = if now() % 2 == 0 { 1 } else { 1 }
state seen = 0
state flagged = 0
note() : i64 {
    if now() % 2 == 0 { flagged = 1 }
    seen += 1
    seen
}
FIRST = note()

#law("true: untouched by the clock")
limit(n: i64) { #assert(n + LIMIT == n + 42 && NAMES[1] == "b") }

#law("false: only true today")
started(n: i64) { #assert(STARTED > n || n > 2000000000000000000) }

#law("half of the runs")
late(n: i64) { #assert(LATE == LATE && (LATE || !LATE)) }

#law("it depends on a branch that the clock decides")
flag(n: i64) { #assert(flagged < 2 && n == n) }

#law("so does this")
picked(n: i64) { #assert(PICKED + n == 1 + n) }
"##,
    );
    r.expect("limit", "proved");
    for law in ["started", "flag", "picked"] {
        let outcome = &r.law(law)["outcome"];
        assert!(
            outcome != "proved" && outcome != "bounded",
            "{:#}",
            r.law(law)
        );
    }
}

#[test]
fn a_law_without_parameters_is_checked_unless_another_run_may_differ() {
    let r = verify(
        r#"
started = host.sys_unix_ns()
fixed = 5
later() : bool => started > fixed

#law("untouched by the clock")
plain() { #assert(fixed == 5) }

#law("a computation")
power() { #assert(host.sys_pow(2.0, 3.0) == 8.0) }

#law("reads the clock of the setup")
reads() { #assert(started > 0) }

#law("a function that it calls does")
calls() { #assert(later()) }

#law("asks the clock")
asks() { #assert(host.sys_unix_ns() > 0) }

#law("one byte is appended")
push(c: i64) {
    t = host.sys_str_push_ascii("ab", c & 127)
    #assert(host.sys_ord(t[2]) == (c & 127))
}

#law("a character above 127 takes two bytes")
push_any(c: i64) { #assert(host.sys_str_push_ascii("", c).len() == 1) }
"#,
    );
    for (law, outcome) in [
        ("plain", "checked"),
        ("power", "checked"),
        ("reads", "tested"),
        ("calls", "tested"),
        ("asks", "tested"),
        ("push", "proved"),
        ("push_any", "falsified"),
    ] {
        r.expect(law, outcome);
    }
}

#[test]
fn a_text_that_doubles_without_a_known_end_does_not_take_all_memory() {
    // The number of rounds is not known, so in the search the text doubles until something stops it.
    let run = verify(
        r#"
grown(times: i64) : str {
    out = "é"
    left = times
    while left > 0 {
        out = "{out}{out}"
        left /= 2
    }
    out
}

#law("a text that grows is not empty")
grows(n: i64) {
    ensure n < 9 else { return }
    #assert(grown(n) != "")
}
"#,
    );
    assert!(run.ok, "{}", run.raw);
}

#[test]
fn values_are_what_a_run_makes_of_them() {
    let r = verify(
        r#"
#law("false: the last of two equal keys counts")
first(n: i64) {
    k = "a"
    m = {[k]: n, a: 7}
    #assert(m["a"] == n)
}
#law("true")
last(n: i64) {
    k = "a"
    m = {a: n, [k]: n + 1}
    #assert(m["a"] == n + 1)
}

Same[T]: Eq = {
    v: T
    eq(self, _o: Same[T]) : bool => true
}
Shown[T]: Display = {
    v: T
    display(self) : str => "gd"
}
#law("false: the type has a comparison of its own, whatever its name looks like")
differ(n: i64) { #assert([Same[{str: i64}]{v: {a: n}}] != [Same[{str: i64}]{v: {a: n + 1}}]) }
#law("false: and a text of its own")
text(x: i64) { #assert("{[Shown[{str: i64}]{v: {a: x}}]}" != "[gd]") }

Case = {
    N
    A(x: i64)
}
entry(v: _, key: str) => v[key]
#law("a sum has no entries")
part(n: i64) { #assert(entry(Case.A(n), "x") == none) }
size(v: _) : i64 => host.sys_arr_len(v)
#law("a number has no length")
length(x: i64) {
    v: _ = 7
    #assert(size(v) >= 0 || x == 1)
}
"#,
    );
    r.expect("last", "proved");
    for law in ["first", "differ", "text"] {
        r.expect(law, "falsified");
    }
    for law in ["part", "length"] {
        r.expect(law, "unproved");
    }
}

#[test]
fn a_law_that_takes_all_memory_does_not_take_the_others_with_it() {
    let r = verify(
        r#"
#law("a list of any length")
listed(n: i64) {
    ensure n >= 0 else { return }
    xs = [0; n]
    #assert(xs.len() == n)
}
#law("a list without an end")
endless() {
    xs = [1]
    while true { xs = xs + xs }
    #assert(true)
}
#law("lists in lists")
nested(n: i64) {
    xs: _ = n
    for 0..10000 { xs = [xs] }
    #assert(n == n)
}
#law("nothing special")
fine(n: i64) { #assert(n == n) }
"#,
    );
    for law in ["listed", "endless"] {
        let law = r.expect(law, "unproved");
        assert!(law.to_string().contains("more than 1 GB"), "{law:#}");
    }
    let nested = r.expect("nested", "bounded");
    assert_eq!(nested["tier"], "exhaustive");
    r.expect("fine", "proved");
}

#[test]
fn a_run_says_no_more_than_it_showed() {
    let r = verify_with(
        &["--timeout", "2000"],
        r#"
#law("it waits for longer than it may")
slow() {
    host.sys_sleep_ms(2500)
    #assert(true)
}
#law("another run may see another byte")
random() { #assert(host.sys_byte_at(host.sys_rand_bytes(1), 0) != 777) }
#law("no sample meets this, and the solver does")
picked(x: str, y: str) {
    ensure x == "aa" && y == "b" else { return }
    #assert(x + y == "aab")
}
"#,
    );
    r.expect("slow", "unproved");
    let random = r.expect("random", "tested");
    assert!(random.to_string().contains("sys_rand_bytes"), "{random:#}");
    let picked = r.expect("picked", "bounded");
    let none = "no sample met the preconditions";
    assert!(picked.to_string().contains(none), "{picked:#}");
}

#[test]
fn a_contract_that_leaves_its_result_out_has_no_warning() {
    let r = verify("#ensures(x > 3)\n#requires(x > 3)\nf(x: i64) : i64 => x\n");
    r.expect("f.contract", "proved");
    assert!(!r.raw.contains("unused"), "{}", r.raw);
}

#[test]
fn bytes_are_followed_one_by_one() {
    let r = verify_with(
        &["--timeout", "30000"],
        r##"
raw(xs: [i64]) => host.sys_io_array_to_bytes(xs)

#law("true: hexadecimal digits are read back")
hex(x: i64, y: i64) {
    b = raw([x, y])
    #assert((host.sys_hex_decode(host.sys_hex_encode(b)) or raw([])) == b)
}

#law("true: a mask is taken off as it was put on")
mask(x: i64, y: i64, key: i64) {
    b = raw([x, y, 3, 4, 5])
    #assert(host.sys_bytes_mask(host.sys_bytes_mask(b, key), key) == b)
}

#law("true: one changed byte changes the checksum")
checksum(x: i64, y: i64) {
    ensure (x & 255) != (y & 255) else { return }
    #assert(host.sys_crc32(raw([x, 7])) != host.sys_crc32(raw([y, 7])))
}

#law("false: 1234 is no checksum of four bytes")
no_checksum(x: i64, y: i64, z: i64, w: i64) { #assert(host.sys_crc32(raw([x, y, z, w])) != 1234) }

#law("false: only the low eight bits stay")
wide(x: i64) { #assert(raw([x])[0] == x) }

#law("false: text that is no number is an error")
no_hex(s: str) {
    b = host.sys_hex_decode(s) or err {
        #assert("{err}" == "")
        return
    }
    #assert(b.len() * 2 == s.len())
}

#law("true: text and the same bytes have one digest")
one_digest(s: str) {
    #assert(host.sys_sha256(s) == host.sys_sha256(host.sys_str_to_bytes(s)) || s != s + "")
    #assert(host.sys_blake3(raw([65])) == host.sys_blake3("A"))
}

#law("false: another digest of the same text is another one")
two_digests(s: str) { #assert(host.sys_sha3_256(s) == host.sys_sha256(s)) }

#law("true: random bytes are as many as asked for, whatever they are")
as_many(n: i64) {
    ensure n >= 0 && n < 4 else { return }
    b = host.sys_rand_bytes(3) or err { return }
    #assert(b.len() == 3 && b[n % 3] < 256)
}

#law("false: they may be anything")
never_seven() { #assert(host.sys_rand_bytes(1) != raw([7])) }

#law("false: a new one each time")
the_same() { #assert(host.sys_rand_bytes(8) == host.sys_rand_bytes(8)) }

#law("a host may lack a function")
there() { #assert(host.sys_has("sys_crc32")) }

#law("a field of that name comes first")
long(n: i64) {
    box = {len: n, other: 2}
    #assert(box.len == n)
}

#law("true: a place that is not written stays")
beside(at: i64, n: i64) {
    ensure at >= 0 && at < 3 else { return }
    list: [_] = [1, "two", 3.5]
    list[at] = n
    #assert(list[(at + 1) % 3] != n || at != 0)
    #assert(list[at] == n)
}

#law("false: it may be the place that is read")
the_other(at: i64) {
    ensure at >= 0 && at < 3 else { return }
    list: [_] = [1, "two", 3.5]
    list[at] = 9
    #assert(list[1] == "two")
}
"##,
    );
    for law in ["hex", "mask", "checksum", "long", "beside", "as_many"] {
        r.expect(law, "proved");
    }
    for law in ["wide", "no_checksum", "the_other", "no_hex"] {
        r.expect(law, "falsified");
    }
    for law in ["two_digests", "never_seven", "the_same", "there"] {
        let outcome = r.law(law)["outcome"].as_str().unwrap().to_owned();
        assert!(
            !["proved", "bounded"].contains(&&*outcome),
            "{:#}",
            r.law(law)
        );
    }
    r.expect("two_digests", "falsified");
    r.expect("the_same", "falsified");
}

/// Each of these was called proved, or took all the memory there was.
#[test]
fn bytes_come_from_the_numbers_of_a_list() {
    let r = verify_with(
        &["--timeout", "20000"],
        r##"
raw(xs: _) => host.sys_io_array_to_bytes(xs)

#law("true: a range counts as its numbers")
range(x: i64) {
    #assert(host.sys_bytes_concat(0..3, raw([x])).len() == 4)
    #assert(host.sys_bytes_find(0..3, raw([x & 1, 1 + (x & 1)]), 0) == (x & 1))
    #assert(host.sys_bytes_mask(0..3, x).len() == 3)
}

#law("true: so do floats")
floats(x: i64) {
    #assert(raw([1.5, 2.5]) == raw([1, 2]))
    #assert(host.sys_hex_encode([1.5, 2.5]) == "0102")
    #assert(host.sys_crc32_bytes_range([1.5, 2.5], 0, 2) == host.sys_crc32(raw([1, 2])))
    #assert(host.sys_bytes_concat(host.sys_arr_new(0, 1.5), raw([x])).len() == 1)
}

#law("false: they are no text")
as_text(x: i64) { #assert(host.sys_bytes_concat([1.5], raw([x])).len() != 2) }

#law("false: where the key ends matters")
keys(n: i64, m: i64, k: i64, c: i64) {
    ensure c >= 0 && c < 2 else { return }
    end = host.sys_chr(65 + c)
    a = host.sys_hmac_sha256("{n}", "{m},{m},{m},{m},{m},{m},{m},{m},{m},{k},{end}")
    t = host.sys_chr(21) + "111,111,111,111,111,111,111,111,111,1111111111," + end
    b = host.sys_hmac_sha256("3", t)
    #assert(n != 31 || m != 111 || k != 1111111111 || a == b)
}

#law("bytes that double")
doubled(x: i64) {
    b = raw([x])
    for 0..34 { b = host.sys_bytes_concat(b, b) }
    #assert(b.len() > 0)
}

#law("known bytes that double")
doubled_known(x: i64) {
    b = raw([7])
    for 0..34 { b = host.sys_bytes_concat(b, b) }
    #assert(b.len() > x)
}

#law("a checksum of many bytes")
long_checksum(x: i64) {
    b = raw([x, x >> 8, x >> 16])
    for 0..18 { b = host.sys_bytes_concat(b, b) }
    #assert(host.sys_crc32(b) != 7)
}
"##,
    );
    r.expect("range", "proved");
    r.expect("floats", "proved");
    r.expect("as_text", "falsified");
    for law in ["keys", "doubled", "doubled_known", "long_checksum"] {
        let law = r.law(law);
        // What was run on small numbers says so, and nothing about the others.
        let solved = law["outcome"] == "bounded" && law["tier"] != "exhaustive";
        assert!(law["outcome"] != "proved" && !solved, "{law:#}");
    }
}

/// Where the solver cannot follow, every input of a small domain is run. The domain is part of the
/// result, and nothing is claimed about functions that do not always give the same.
#[test]
fn a_small_domain_is_run_as_a_whole() {
    let r = verify(
        r##"
law_hash(s: str) : str => host.sys_blake3(s)

#law("two texts with one hash are one text")
one_hash(a: str, b: str) { #assert((law_hash(a) == law_hash(b)) == (a == b)) }

#law("wrong for one text, which no sample is")
rare(s: str) { #assert(law_hash(s) != law_hash("a0a")) }

#law("a byte has two digits, for all of them")
digits(n: u8) { #assert(len(host.sys_hex_encode(host.sys_chr(n & 127))) == 2) }

#law("only large numbers matter")
far(n: i64) {
    ensure n > 5000000 else { return }
    #assert(law_hash("{n}") != law_hash("1"))
}

#law("chance is not a proof")
chance(s: str) { #assert(host.sys_byte_at(host.sys_rand_bytes(1), 0) != 777 && law_hash(s) != "") }
"##,
    );
    let hash = r.expect("one_hash", "bounded");
    assert_eq!(hash["tier"], "exhaustive");
    let said = hash["message"].as_str().unwrap();
    assert!(said.contains("inputs with texts of up to "), "{said}");
    assert!(said.contains(" of the characters \"a"), "{said}");
    assert!(said.contains(": each of them was run"), "{said}");
    assert!(said.contains("; beyond that, held on "), "{said}");

    let rare = r.expect("rare", "falsified");
    assert_eq!(rare["counterexample"]["s"], "\"a0a\"", "{rare:#}");
    let far = r.expect("far", "tested");
    assert_ne!(far["tier"], "exhaustive");
    r.expect("chance", "tested");
    let digits = r.law("digits");
    assert_eq!(digits["outcome"], "proved", "{digits:#}");
}

/// A type that holds itself has no end, although only its first levels are made. A law about it is
/// not proved by running those.
#[test]
fn a_type_inside_itself_is_never_covered() {
    let r = verify(
        r##"
Chain = {
    End
    More(rest: Chain)
}

chain_len(c: Chain) : i64 {
    when c {
        Chain.More { rest } => 1 + chain_len(rest)
        else => 0
    }
}

Way = {
    Up
    Down
    By(back: bool)
}

Links = {
    next: Links? = none
}

links_len(l: Links) : i64 {
    n = 0
    at = l.next
    while at != none {
        n += 1
        at = at.next
    }
    n
}

#law("wrong for a longer chain")
short(c: Chain) { #assert(chain_len(c) < 9) }

#law("wrong for more links")
few(l: Links) { #assert(links_len(l) < 9) }

#law("four ways, and these are all")
ways(w: Way) { #assert(host.sys_blake3("{w}") != "") }
"##,
    );
    assert_ne!(r.law("short")["outcome"], "proved", "{:#}", r.law("short"));
    assert_ne!(r.law("few")["outcome"], "proved", "{:#}", r.law("few"));
    let ways = r.expect("ways", "proved");
    assert_eq!(ways["tier"], "exhaustive", "{ways:#}");
    let said = ways["message"].as_str().unwrap();
    assert!(said.contains("all 4 inputs that there are"), "{said}");
}

/// Every input is run once, which only says something if another run would go the same way.
#[test]
fn a_run_that_may_go_otherwise_covers_nothing() {
    let r = verify(
        r##"
hits = shared 0
box = [shared 0]

#law("the first input asks the system, the last one does not")
only_last(b: bool) { if !b { #assert(host.sys_pid() > 0) } else { #assert(true) } }

#law("false for 1: a law starts with a new program")
kept(n: u8) {
    @hits += 1
    if n == 1 { #assert(hits.load() > 1) } else { #assert(true) }
}

#law("and true for all of them")
anew(_n: u8) {
    @hits += 1
    cell = box[0]
    @cell += 1
    #assert(hits.load() == 1 && cell.load() == 1)
}

#law("tasks run in any order")
order(b: bool) {
    ch = chan[i64](2)
    scope {
        spawn { ch.send(1) }
        spawn { ch.send(2) }
    }
    #assert((ch.recv() or 0) > 0 || b)
}
"##,
    );
    r.expect("only_last", "tested");
    let kept = r.expect("kept", "falsified");
    assert_eq!(kept["counterexample"]["n"], "1", "{kept:#}");
    let anew = r.expect("anew", "proved");
    assert_eq!(anew["tier"], "exhaustive");
    let order = r.expect("order", "tested");
    assert!(
        order.to_string().contains("because `a task` may"),
        "{order:#}"
    );
}

/// What loops say about their rounds proves laws for any number of them.
#[test]
fn laws_about_loops_hold_for_any_number_of_rounds() {
    let run = verify_file(&[], &fixture("loops_true.sr"));
    let laws = own_laws(&run);
    assert_eq!(laws.len(), 14, "{}", run.raw);
    for law in laws {
        assert_eq!(law["outcome"], "proved", "{law:#}");
    }
}

/// A round in which it goes wrong is found, or nothing is said, also when the solver is alone.
#[test]
fn loops_do_not_prove_what_does_not_hold() {
    for solver in ["auto", "smt"] {
        // Loops without an end take all the time there is.
        let args = ["--solver", solver, "--timeout", "15000"];
        let run = verify_file(&args, &fixture("loops_false.sr"));
        let laws = own_laws(&run);
        assert_eq!(laws.len(), 20, "{}", run.raw);
        for law in laws {
            let outcome = law["outcome"].as_str().expect("an outcome");
            let is_open = ["falsified", "unproved", "tested"].contains(&outcome);
            assert!(is_open, "{law:#}");
        }
    }
}

/// The verifier runs claims and contracts, and programs do not. So nothing that they do through the
/// functions they call may help a law.
#[test]
fn claims_that_change_something_prove_nothing() {
    for solver in ["auto", "comptime", "smt"] {
        let run = verify_file(&["--solver", solver], &fixture("busy_claims.sr"));
        let laws = own_laws(&run);
        assert_eq!(laws.len(), 11, "{}", run.raw);
        for law in laws {
            // The solvers alone do not run it.
            let expected = if solver == "auto" {
                &["falsified"][..]
            } else {
                &["falsified", "unproved"]
            };
            let outcome = law["outcome"].as_str().expect("an outcome");
            assert!(expected.contains(&outcome), "{law:#}");
            let message = law["message"].as_str().expect("a message");
            let says_why = message.contains("a claim or a contract ");
            assert!(says_why || outcome == "unproved", "{law:#}");
        }
    }
    let run = verify_file(&[], &fixture("quiet_claims.sr"));
    let laws = own_laws(&run);
    assert_eq!(laws.len(), 4, "{}", run.raw);
    for law in laws {
        let outcome = law["outcome"].as_str().expect("an outcome");
        assert!(
            ["proved", "bounded", "checked"].contains(&outcome),
            "{law:#}"
        );
    }
}

/// Where long lists of small numbers do not meet the preconditions, short ones of larger do.
#[test]
fn a_small_range_with_inputs_that_count_is_found() {
    let run = verify(
        r#"
#law("lists that begin with a large number")
starts(xs: [i64], n: i64) {
    ensure xs.len() > 0 && (xs[0] == 6 || xs[0] == -6) else { return }
    #assert("{xs[0] * xs[0]}é" == "36é")
}
"#,
    );
    run.expect("starts", "bounded");
}

/// A host function that takes two buffers sees both of them.
#[test]
fn buffers_can_be_added_to_each_other() {
    let run = verify(
        r#"
use std.core.str.{str_builder}

#law("both parts are there")
cats(v: i64) {
    one = str_builder(4)
    @one.dec(v)
    other = str_builder(1)
    @other.lit("k=")
    @other.cat(one)
    #assert(other.text() == "k={v}" && one.text() == "{v}")
}

#law("nothing is added")
of_nothing(v: i64) {
    one = str_builder(4)
    @one.dec(v)
    other = str_builder(1)
    @other.cat(one)
    #assert(other.text() == "")
}
"#,
    );
    run.expect("cats", "bounded");
    run.expect("of_nothing", "falsified");
}

/// An assertion in a claim is none of the law, and macros hide nothing.
#[test]
fn claims_do_not_assert_for_the_law() {
    let run = verify(
        r#"
sure() : bool {
    assert_eq(1, 1)
    true
}
rounds(n: i64) : i64 {
    for _i in 0..n {
        #invariant(sure())
    }
    n
}
#law("asserts nothing")
nothing() { rounds(3) }
"#,
    );
    run.expect("nothing", "unproved");
    let run = super_cmd(&[], &repository_program("busy_macros.sr"));
    assert!(!run.status.success());
    let errors = String::from_utf8_lossy(&run.stderr);
    let what = "a condition of a contract changes a variable";
    assert_eq!(errors.matches(what).count(), 2, "{errors}");
}

/// A run counts its buffers from 2^52 on. A number of the program that looks like one stays what
/// it is.
#[test]
fn a_number_is_not_taken_for_a_buffer() {
    let run = verify(
        r#"
#law("stores")
stores() {
    text = host.sys_sb_new(100)
    #assert(host.sys_sb_len(text) == 0)
    p = host.sys_mem_new(16)
    host.sys_mem_store(p, "i64", 4503599627370496)
    assert_eq(host.sys_mem_load(p, "i64"), 4503599627370496)
}
#law("sums")
sums(a: i64) {
    text = host.sys_sb_new(100)
    host.sys_sb_lit(text, "123456789")
    assert_eq(host.sys_crc32_sb(text), 3421780262)
}
"#,
    );
    run.expect("stores", "tested");
    run.expect("sums", "bounded");
}

fn repository_program(name: &str) -> PathBuf {
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    tests.join("super_in_super/programs").join(name)
}

fn fixture(name: &str) -> PathBuf {
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    tests.join("fixtures").join(name)
}

/// Without the laws of the language about its benchmarks.
fn own_laws(run: &Run) -> Vec<&Value> {
    let laws = run.json["laws"].as_array().expect("laws");
    (laws.iter())
        .filter(|law| !law["name"].as_str().unwrap_or("").starts_with("law_bench"))
        .collect()
}

// --- What a program has only once ------------------------------------------

#[test]
fn laws_that_share_the_input_or_the_window_do_not_disturb_each_other() {
    for file in ["io/stdio.law.sr", "gui/window.law.sr"] {
        let run = verify_file(&["--jobs", "8"], &repo_root().join("stdlib").join(file));
        assert!(run.ok, "{file}: {}", run.raw);
        assert_eq!(run.json["falsified"], 0, "{file}: {}", run.raw);
    }
}
