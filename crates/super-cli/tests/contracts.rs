//! `#requires` and `#ensures`: proved by `super verify`, checked at the call in every build.

use std::path::{Path, PathBuf};
use std::process::Command;

const ACCOUNT: &str = r#"
+Account = {
    id: i64
    balance: i64 = 0

    #requires(amount > 0 && amount <= self.balance)
    #ensures(self.balance == old_self.balance - amount)
    #ensures(result == self.balance && self.id == old_self.id)
    withdraw(@self, amount: i64) : i64 {
        self.balance -= amount
        self.balance
    }

    #ensures(result == (self.balance == 0))
    empty(self) : bool => self.balance == 0

    #requires(id > 0)
    #ensures(result.id == id && result.balance == 0)
    open(id: i64) : Account => Account{id}

    #ensures(result.id == 0)
    nobody() : Account => Account{id: 0}
}

Light = {
    Red
    Green

    #ensures(result != self)
    other(self) : Light => when self {
        Light.Red => Light.Green
        else => Light.Red
    }
}

#requires(low <= high)
#ensures(result >= low && result <= high)
+limit(x: i64, low: i64, high: i64) : i64 =>
    if x < low { low } else { if x > high { high } else { x } }

#requires(b != 0)
part(a: i64, b: i64) : i64 {
    return a / b
}

#ensures((result or 0) >= 0)
digit(c: i64) : i64! {
    ensure c >= 48 && c <= 57 else { fail "no digit" }
    c - 48
}

Bag = {
    items: _ = [0]

    #requires(self.items.len() > 0)
    #ensures(result == old_self.items[0] && self.items.len() == old_self.items.len() - 1)
    take_first(@self) : i64 {
        first = self.items[0]
        self.items = self.items.skip(1)
        first
    }
}

/// A parameter without a type stands for an array of integers, as in every law.
#requires(xs.len() > 0)
#ensures(result == xs[xs.len() - 1])
newest(xs) : i64 => xs[xs.len() - 1]

test "contracts" {
    a = Account{id: 1, balance: 10}
    assert_eq(@a.withdraw(3), 7)
    assert_eq(limit(50, 1, 9), 9)
    assert_eq(part(8, 2) + newest([1, 0]), 4)
    assert_eq(digit(50) or 0, 2)
}

main() {
    print("before")
    print(part(4, 0))
}
"#;

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("super_contract_{name}_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, source: &str) -> PathBuf {
        let file = self.0.join("main.sr");
        std::fs::write(&file, source).unwrap();
        file
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Whether it succeeded, and everything it printed.
fn run(program: &Path, args: &[&str], file: Option<&Path>) -> (bool, String) {
    let out = Command::new(program)
        .args(args)
        .args(file)
        .env(
            "SUPER_STD",
            concat!(env!("CARGO_MANIFEST_DIR"), "/../../stdlib"),
        )
        .output()
        .unwrap();
    let text = [out.stdout, out.stderr].concat();
    (
        out.status.success(),
        String::from_utf8_lossy(&text).into_owned(),
    )
}

fn toolchain(args: &[&str], file: &Path) -> (bool, String) {
    run(Path::new(env!("CARGO_BIN_EXE_super")), args, Some(file))
}

fn line<'a>(text: &'a str, name: &str) -> &'a str {
    text.lines()
        .find(|line| line.split_whitespace().nth(1) == Some(name))
        .unwrap_or_else(|| panic!("no `{name}` in:\n{text}"))
}

#[test]
fn what_a_function_ensures_is_proved() {
    let dir = Dir::new("proved");
    let file = dir.file(ACCOUNT);
    let (ok, text) = toolchain(&["verify"], &file);
    assert!(ok, "{text}");
    for name in [
        "Account.withdraw.contract",
        "Account.empty.contract",
        "Account.open.contract",
        "limit.contract",
        "digit.contract",
    ] {
        assert!(line(&text, name).starts_with("proved"), "{text}");
    }
    assert!(
        line(&text, "Account.nobody.contract").starts_with("checked"),
        "{text}"
    );
    assert!(
        line(&text, "Bag.take_first.contract").starts_with("bounded"),
        "{text}"
    );
    assert!(
        line(&text, "Light.other.contract").starts_with("proved"),
        "{text}"
    );
    let (ok, text) = toolchain(&["test"], &file);
    assert!(ok && text.contains("4 passed"), "{text}");
    let (ok, text) = toolchain(&["lint"], &file);
    assert!(ok && text.contains("0 warning"), "{text}");
}

/// The law about a function calls that one, whatever else has its name.
#[test]
fn a_contract_is_about_its_own_function() {
    let dir = Dir::new("own");
    let file = dir.file(
        r#"
double(x: i64) : i64 => x * 2

One = {
    n: i64

    #ensures(result == x * 2)
    double(x: i64) : i64 => x * 3

    #ensures(result == 1)
    unit() : i64 => 1
}

Two = {
    n: i64

    #ensures(result == 1)
    unit() : i64 => 2

    next(self) : Two => Two{n: 0}
}

Three = {
    n: i64

    #ensures(result.n == 0)
    next(self) : Two => Two{n: self.n}
}

main() { print(double(One.double(One.unit()) + Two.unit()) + Three{n: 1}.next().next().n) }
"#,
    );
    let (ok, text) = toolchain(&["verify"], &file);
    assert!(!ok);
    for (name, how) in [
        ("One.double.contract", "falsified"),
        ("One.unit.contract", "checked"),
        ("Two.unit.contract", "falsified"),
        ("Three.next.contract", "falsified"),
    ] {
        assert!(line(&text, name).starts_with(how), "{text}");
    }
}

/// A contract that would say nothing, or something else than it seems to, is an error.
#[test]
fn a_contract_in_the_wrong_place_is_an_error() {
    let dir = Dir::new("place");
    for (program, message) in [
        (
            "Shape = trait {\n    #ensures(result >= 0)\n    area(self) : i64\n}\nmain() { }\n",
            "belongs directly before a function",
        ),
        (
            "#ensures(result == 0)\ndiff(@x: i64, old_x: i64) : i64 { x - old_x }\nmain() { }\n",
            "`old_x` is `x` before the call",
        ),
        (
            "#ensures(result == n)\nn(n: i64) : i64 => n\nmain() { }\n",
            "other than that of the function",
        ),
        (
            "#requires(true)\na, b = 1, 2\nmain() { print(a + b) }\n",
            "belongs directly before a function",
        ),
    ] {
        let (ok, text) = toolchain(&["check"], &dir.file(program));
        assert!(!ok && text.contains(message), "{program}{text}");
    }
}

#[test]
fn a_wrong_contract_is_falsified() {
    let dir = Dir::new("wrong");
    let file = dir.file(
        r#"
#ensures(result > 0)
size(x: i64) : i64 => if x < 0 { 0 - x } else { x }

#requires(low <= high)
#ensures(result >= low)
limit(x: i64, low: i64, high: i64) : i64 => if x > high { high } else { if x < low { low } else { x } }

#ensures(result >= 0)
careless(x: i64) : i64 => limit(3, x, 9) - 3

#requires(x > 0 && x < 0)
#ensures(result == 7)
never(x: i64) : i64 => x

main() { print(size(1)) }
"#,
    );
    let (ok, text) = toolchain(&["verify"], &file);
    assert!(!ok, "{text}");
    assert!(
        line(&text, "size.contract").starts_with("falsified"),
        "{text}"
    );
    assert!(
        line(&text, "limit.contract").starts_with("proved"),
        "{text}"
    );
    // It breaks what `limit` requires when `x` is above 9.
    let careless = line(&text, "careless.contract");
    assert!(careless.starts_with("falsified"), "{text}");
    assert!(careless.contains("requires(low <= high)"), "{text}");
    // Nothing meets the requirement, so nothing was shown.
    assert!(
        line(&text, "never.contract").starts_with("unproved"),
        "{text}"
    );
}

#[test]
fn a_broken_requirement_panics_in_every_build() {
    let dir = Dir::new("broken");
    let file = dir.file(ACCOUNT);
    let message = "part: requires(b != 0) is false";
    let (ok, text) = toolchain(&["run"], &file);
    assert!(
        !ok && text.contains("before") && text.contains(message),
        "{text}"
    );
    let program = dir
        .0
        .join(format!("broken{}", std::env::consts::EXE_SUFFIX));
    let (ok, text) = toolchain(
        &["build", "--release", "-o", program.to_str().unwrap()],
        &file,
    );
    assert!(ok, "{text}");
    let (ok, text) = run(&program, &[], None);
    assert!(
        !ok && text.contains("before") && text.contains(message),
        "{text}"
    );
}

#[test]
fn contracts_that_cannot_be_stated_are_errors() {
    for (source, message) in [
        (
            "#ensures(result > 0)\nf(result: i64) : i64 => result\n",
            "`result` is the returned value in `#ensures`",
        ),
        (
            "#requires(1 < 2)\nx = 3\n",
            "`#requires(1 < 2)` belongs directly before a function",
        ),
        (
            "#requires(y > 2)\nf(x: i64) : i64 => x\n",
            "undefined name `y`",
        ),
        ("#ensures(result + 1)\nf(x: i64) : i64 => x\n", "bool"),
    ] {
        let dir = Dir::new(&format!("error{}", message.len()));
        let (ok, text) = toolchain(&["check"], &dir.file(source));
        assert!(!ok && text.contains(message), "{source}\n{text}");
    }
}

/// A list that grows holds the old block as well for a moment: that is more than 8 bytes a number.
/// macOS rounds large blocks up to 16 KiB.
const COPIES: &str = r#"
Bag = {
    items: [i64] = []

    #memory(16 * n + 10000)
    fill(@self, n: i64) {
        for i in 0..n { @self.items.push(i) }
    }
}

#memory(8 * n + 20000)
numbers(n: i64) : [i64] => [0; n]

#memory(8 * n + 20000)
three(n: i64) : i64 {
    a, b, c = [0; n], [1; n], [2; n]
    for i in 0..n { a[i] += b[i] + c[i] }
    a.sum()
}

main() {
    print(len(numbers(100000)))
    bag = Bag{}
    @bag.fill(100000)
    print("before")
    print(three(100000))
}
"#;

#[test]
fn a_broken_memory_limit_stops_native_programs() {
    let dir = Dir::new("memory");
    let file = dir.file(COPIES);
    let program = dir
        .0
        .join(format!("memory{}", std::env::consts::EXE_SUFFIX));
    for boxed in [false, true] {
        let mut build = Command::new(env!("CARGO_BIN_EXE_super"));
        if boxed {
            build.env("SUPER_BOXED_C", "1");
        }
        let out = build
            .args(["build", "--release", "-o"])
            .arg(&program)
            .arg(&file)
            .env(
                "SUPER_STD",
                concat!(env!("CARGO_MANIFEST_DIR"), "/../../stdlib"),
            )
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let (ok, text) = run(&program, &[], None);
        let message = "three: `memory(8 * n + 20000)` is broken, bytes in use at once: 24";
        assert!(
            !ok && text.contains("before") && text.contains(message),
            "{text}"
        );
    }
}

/// The VM has other sizes than native code, so it only stops what no program would need.
#[test]
fn the_vm_stops_what_is_far_above_a_memory_limit() {
    let dir = Dir::new("far");
    let (ok, text) = toolchain(&["run"], &dir.file(COPIES));
    assert!(ok && text.contains("before"), "{text}");
    let far = COPIES.replace("8 * n + 20000)\nthree", "10)\nthree");
    let (ok, text) = toolchain(&["run"], &dir.file(&far));
    let message = "three: `memory(10)` is broken, bytes in use at once: ";
    assert!(!ok && text.contains(message), "{text}");
}

#[test]
fn memory_limits_that_cannot_be_stated_are_errors() {
    for (at, (source, message)) in [
        (
            "#memory(10)\n#memory(20)\nf(x: i64) : i64 => x\n",
            "a function has one `#memory` limit",
        ),
        (
            "#memory(100)\nx = 3\n",
            "`#memory(100)` belongs directly before a function",
        ),
        ("#memory(y)\nf(x: i64) : i64 => x\n", "undefined name `y`"),
        ("#memory(\"much\")\nf(x: i64) : i64 => x\n", "i64"),
        (
            "#memory(@xs.pop())\nf(@xs: [i64]) : i64 => len(xs)\n",
            "but a contract only looks at values",
        ),
        (
            "Shape = trait {\n    #memory(100)\n    area(self) : i64\n}\n",
            "belongs directly before a function",
        ),
        (
            "#memory(100)\nf(#n: i64) : i64 => n\n",
            "`#memory` cannot measure a function with a compile-time parameter",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let dir = Dir::new(&format!("limit{at}"));
        let source = format!("{source}main() {{ print(1) }}\n");
        let (ok, text) = toolchain(&["check"], &dir.file(&source));
        assert!(!ok && text.contains(message), "{source}\n{text}");
    }
}
