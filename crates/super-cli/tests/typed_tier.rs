//! What native code does with functions on plain numbers and on boxed values. A program that runs
//! boxed gives the same results, only many times slower, so no other test would notice.

use std::path::Path;
use std::process::Command;

/// The C that `super check` emits for the program. The C compiler must accept it.
fn emitted_c(name: &str, source: &str) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("workspace root");
    let dir = std::env::temp_dir().join(format!("super-typed-{name}-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("Pod.toml"),
        format!("[pod]\nname = \"{name}\"\nversion = \"0.1.0\"\n"),
    )
    .unwrap();
    std::fs::write(dir.join("src/main.sr"), source).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_super"))
        .arg("check")
        .arg(&dir)
        .env("SUPER_STD", root.join("stdlib"))
        .output()
        .unwrap();
    let c = std::fs::read_to_string(dir.join(format!("target/check/{name}.c")));
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    c.unwrap()
}

/// The emitted C names every function that runs on boxed values, and why.
fn assert_typed(name: &str, source: &str) {
    let c = emitted_c(name, source);
    let boxed: Vec<_> = c.lines().filter(|l| l.contains("boxed fallback")).collect();
    assert!(boxed.is_empty(), "{boxed:#?}");
}

/// `RingBuf.push` takes an `i64`. While the type of `road.ys` is still unknown, the emitter also
/// looks at that call, with a float.
#[test]
fn pushing_to_two_open_fields() {
    assert_typed(
        "road",
        r#"use std.math.core

Road = {
    xs: _ = []
    ys: _ = []

    pave() : Road {
        road = Road{}
        a, b = [0.0, 12.0], [112.0, 12.0]
        for 0..5 {
            @road.xs.push(m_lerp(a[0], b[0], it / 4.0))
            @road.ys.push(m_lerp(a[1], b[1], it / 4.0))
        }
        road
    }
}

+main() {
    road = Road.pave()
    print("{len(road.xs)} {len(road.ys)}")
}
"#,
    );
}

/// Once a type of the program has its own `+`, every `+` on open fields asks for it first.
#[test]
fn adding_open_fields_beside_a_type_with_its_own_plus() {
    assert_typed(
        "track",
        r#"Money: Add = {
    cents: i64
    add(self, other: Money) : Money => Money{cents: self.cents + other.cents}
}

Track = {
    xs: _ = []
    ys: _ = []

    shift(@self) {
        for i in 0..len(self.xs) { self.xs[i] = self.xs[i] + self.ys[i] }
    }
}

+main() {
    track = Track{}
    for 0..5 {
        @track.xs.push(it * 0.5)
        @track.ys.push(1.0)
    }
    @track.shift()
    both = Money{cents: 150} + Money{cents: 275}
    print("{track.xs[4]} {both.cents}")
}
"#,
    );
}

/// `Bag.grow` runs on boxed values because of the task, so `bag` changes its form inside the loop.
#[test]
fn a_struct_that_a_loop_hands_to_boxed_code() {
    let c = emitted_c(
        "bag",
        r#"three() : i64 => 3

Bag = {
    items: _ = []
    n: i64 = 0

    grow(@self) {
        task = spawn three()
        self.n += await task
        @self.items.push(self.n * 0.5)
    }
}

+main() {
    bag = Bag{items: [0.0]}
    while bag.n < 9 { @bag.grow() }
    print("{bag.n}")
}
"#,
    );
    assert!(c.contains("boxed fallback: Bag_grow"), "nothing is tested");
}

/// `measure` runs boxed because of the task, but it promises a number, and `work` runs on numbers.
#[test]
fn a_number_from_boxed_code_is_a_number() {
    let c = emitted_c(
        "measure",
        r#"three() : i64 => 3

measure() : i64 {
    task = spawn three()
    await task
}

work(n: i64) : i64 {
    total = 0
    for 0..n { total += it * it % 7 }
    total
}

+main() { print("{work(measure())}") }
"#,
    );
    assert!(c.contains("boxed fallback: measure"), "nothing is tested");
    assert!(c.contains("super_u_work_"), "`work` runs boxed");
}

/// Two types have a `push`, so the call on `road.xs` is chosen at run time. The array must still leave
/// its field for that call: with a second holder, every `push` copies all of it.
#[test]
fn a_method_that_several_types_have_gets_the_only_reference() {
    let c = emitted_c(
        "paved",
        r#"Bits = {
    n: i64 = 0
    push(@self, bit: i64) { self.n = self.n * 2 + bit }
}

Road = {
    xs: _ = []

    pave(@self, n: i64) {
        for 0..n { @self.xs.push(it * 0.5) }
    }
}

+main() {
    road = Road{}
    @road.pave(1000)
    bits = Bits{}
    @bits.push(1)
    print("{len(road.xs)} {bits.n}")
}
"#,
    );
    let pave = &c[c.find("super_u_Road_pave_").expect("runs boxed")..];
    assert!(
        c.contains(".xs = nullptr;") && !pave.contains("sup_hold(l0_S0.xs)"),
        "the array is held twice"
    );
}

/// A check and a panic are no reason to leave typed code.
#[test]
fn contracts_and_panics_stay_typed() {
    assert_typed(
        "checked",
        r#"
#requires(n > 0)
#memory(8 * n + 5000)
squares(n: i64) : [i64] => (0..n).map(it * it)

third(xs: [i64]) : i64 {
    if len(xs) < 3 { panic "only {len(xs)} numbers" }
    xs[2]
}

main() { print(third(squares(10))) }
"#,
    );
}

/// The list is out of the struct while `put` has it, so nothing is copied.
#[test]
fn a_field_that_a_function_changes_is_not_copied() {
    let c = emitted_c(
        "put",
        r#"
put(@xs: [i64], at: i64, value: i64) { xs[at] = value }

Bag = {
    xs: [i64] = [0; 100]
    count: i64 = 0

    add(@self, value: i64) {
        put(@self.xs, self.count, value)
        self.count += 1
    }
}

main() {
    bag = Bag{}
    for 0..100 { @bag.add(it) }
    print("{bag.count} {bag.xs.sum()}")
}
"#,
    );
    let start = c
        .match_indices("Bag_add")
        .map(|(at, _)| at)
        .find(|&at| c[at..].split_once('\n').unwrap().0.ends_with('{'))
        .expect("no body of `add`");
    let body = &c[start..];
    let body = &body[..body.find("\n}").unwrap()];
    assert!(!body.contains("dup"), "{body}");
}
