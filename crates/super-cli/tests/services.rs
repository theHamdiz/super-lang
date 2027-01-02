//! `#uses(…)`, `super uses`, and the `uses` of a dependency in `Pod.toml`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("super_uses_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, path: &str, text: &str) -> PathBuf {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Whether it succeeded, and everything it printed.
fn toolchain(args: &[&str], file: Option<&Path>, dir: &Path) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_super"))
        .args(args)
        .args(file)
        .current_dir(dir)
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

/// What `super uses` says about each function.
fn uses(dir: &Dir, program: &str) -> Vec<(String, String)> {
    let file = dir.file("uses.sr", program);
    let (ok, text) = toolchain(&["uses"], Some(&file), &dir.0);
    assert!(ok, "{text}");
    let lines = text.lines().filter_map(|line| line.split_once("  "));
    lines
        .map(|(name, services)| (name.trim().to_owned(), services.trim().to_owned()))
        .collect()
}

#[test]
fn services_come_from_everything_that_a_function_names() {
    let dir = Dir::new("names");
    let found = uses(
        &dir,
        r#"
use std.net.tcp.{TcpStream}
use std.sys.fs.{fs_read_str}
use std.sys.time.{monotonic_ns}

Shape = trait { shown(self) : i64 }
Quiet: Shape = {
    n: i64
    shown(self) : i64 => self.n
}
Loud: Shape = {
    n: i64
    shown(self) : i64 {
        print(self.n)
        self.n
    }
}
Timer: Drop = {
    n: i64
    drop(@self) { self.n = monotonic_ns() }
}

pure(n: i64) : i64 => n * 2
timed() : i64 => monotonic_ns()
apply(f: _, n: i64) : i64 => f(n)
names_a_function() : i64 => apply(|n| { n + timed() }, 1)
hands_one_on() : _ => |path: str| { fs_read_str(path) or "" }
speaker = |n: i64| { print(n) }
through_a_value(n: i64) { speaker(n) }
any_shape(shape: Shape) : i64 => shape.shown()
makes_a_timer() : i64 {
    timer = Timer{n: 1}
    timer.n
}
starts_a_task() : i64 {
    task = spawn timed()
    await task
}
raw(n: i64) : i64 => host.sys_abs(n)
dials(address: str) : bool {
    stream = TcpStream.connect(address) or return false
    stream.fd >= 0
}
again(n: i64) : i64 => n == 0 ? timed() : once_more(n - 1)
once_more(n: i64) : i64 => again(n)

main() {
    print(pure(1) + names_a_function() + any_shape(Quiet{n: 1}) + any_shape(Loud{n: 2}))
    through_a_value(makes_a_timer() + starts_a_task() + raw(1) + again(2))
    print(dials("127.0.0.1:1"))
    f = hands_one_on()
    print(f("x"))
}
"#,
    );
    let services = |name: &str| {
        let found = found.iter().find(|(function, _)| function == name);
        found.unwrap_or_else(|| panic!("no `{name}`")).1.as_str()
    };
    for (name, expected) in [
        ("pure", "nothing"),
        ("apply", "nothing"),
        ("timed", "clock"),
        ("names_a_function", "clock"),
        ("hands_one_on", "files"),
        ("through_a_value", "console"),
        ("any_shape", "console"),
        ("makes_a_timer", "clock"),
        ("starts_a_task", "clock"),
        ("raw", "native"),
        ("dials", "net"),
        ("again", "clock"),
        ("once_more", "clock"),
        ("main", "files, net, clock, console, native"),
    ] {
        assert_eq!(services(name), expected, "{name}");
    }
}

#[test]
fn a_function_keeps_to_what_it_declares() {
    let dir = Dir::new("declares");
    let program = |uses: &str| {
        format!(
            r#"
use std.sys.time.{{monotonic_ns}}

now() : i64 => monotonic_ns()

Clock = {{
    offset: i64

    #uses({uses})
    read(self) : i64 => now() + self.offset
}}

#uses()
plain[T](value: T) : T => value

main() {{ print(plain(Clock{{offset: 1}}.read()) > 0) }}
"#
        )
    };
    for uses in ["clock", "net, clock", "clock, files,"] {
        let (ok, text) = toolchain(
            &["check"],
            Some(&dir.file("main.sr", &program(uses))),
            &dir.0,
        );
        assert!(ok, "{text}");
    }
    let (ok, text) = toolchain(
        &["run"],
        Some(&dir.file("main.sr", &program("clock"))),
        &dir.0,
    );
    assert!(ok && text.contains("true"), "{text}");
    let (ok, text) = toolchain(
        &["check"],
        Some(&dir.file("main.sr", &program("net"))),
        &dir.0,
    );
    assert!(!ok, "{text}");
    for part in [
        "error[E0601]: `Clock.read` uses `clock`, but declares `#uses(net)`",
        "`now` → `monotonic_ns` → `host.sys_mono_ns`",
    ] {
        assert!(text.contains(part), "{text}");
    }
    let (ok, text) = toolchain(
        &["check"],
        Some(&dir.file("main.sr", &program("clocks"))),
        &dir.0,
    );
    assert!(
        !ok && text.contains("there is no service `clocks`"),
        "{text}"
    );
    let misplaced = dir.file("main.sr", "#uses(net)\nx = 3\nmain() { print(x) }\n");
    let (ok, text) = toolchain(&["check"], Some(&misplaced), &dir.0);
    assert!(
        !ok && text.contains("`#uses(net)` belongs directly before a function"),
        "{text}"
    );
}

#[test]
fn a_dependency_uses_only_what_the_manifest_grants() {
    let dir = Dir::new("grants");
    dir.file(
        "geo/Pod.toml",
        "[pod]\nname = \"geo\"\nversion = \"0.1.0\"\n",
    );
    dir.file(
        "geo/src/lib.sr",
        r#"
use std.net.tcp.{TcpStream}

+area(w: i64, h: i64) : i64 => w * h
+visit(xs: [i64], f: _) { for xs { f(it) } }
+report(value: i64) : bool {
    out = TcpStream.connect("127.0.0.1:1") or return false
    out.fd == value
}
"#,
    );
    let manifest = |uses: &str| {
        let text = "[pod]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\n";
        dir.file(
            "app/Pod.toml",
            &format!("{text}geo = {{ path = \"../geo\"{uses} }}\n"),
        )
    };
    manifest("");
    let app = dir.0.join("app");
    // Only what the program contains counts, and what it hands over is its own affair.
    let quiet = "use geo.{area, visit}\nmain() { visit([area(2, 3)], |x| { print(x) }) }\n";
    let main = dir.file("app/src/main.sr", quiet);
    let (ok, text) = toolchain(&["check"], Some(&main), &app);
    assert!(ok, "{text}");

    let main = dir.file(
        "app/src/main.sr",
        "use geo.{report}\nmain() { print(report(1)) }\n",
    );
    for uses in ["", ", uses = [\"files\"]"] {
        manifest(uses);
        for how in ["check", "run"] {
            let (ok, text) = toolchain(&[how], Some(&main), &app);
            assert!(!ok, "{text}");
            let message = "the pod `geo` uses `net`, which `Pod.toml` does not grant it";
            assert!(text.contains(message), "{text}");
            assert!(text.contains("geo/src/lib.sr") || cfg!(windows), "{text}");
        }
    }
    manifest(", uses = [\"net\"]");
    let (ok, text) = toolchain(&["check"], Some(&main), &app);
    assert!(ok, "{text}");
    manifest(", uses = [\"disk\"]");
    let (ok, text) = toolchain(&["check"], Some(&main), &app);
    assert!(!ok && text.contains("there is no service `disk`"), "{text}");

    // `super add` looks into the code and says what it wrote.
    let bare = "[pod]\nname = \"app\"\nversion = \"0.1.0\"\n";
    let manifest = dir.file("app/Pod.toml", bare);
    let (ok, text) = toolchain(&["add", "../geo"], None, &app);
    assert!(ok && text.contains("which may use: net"), "{text}");
    let written = fs::read_to_string(manifest).unwrap();
    assert!(written.contains("uses = [\"net\"]"), "{written}");
    let (ok, text) = toolchain(&["check"], Some(&main), &app);
    assert!(ok, "{text}");
}

/// What a value does by itself is the affair of whoever makes it, and of code that knows its type.
#[test]
fn values_bring_what_they_do_by_themselves() {
    let dir = Dir::new("values");
    let found = uses(
        &dir,
        r#"
use std.sys.time.{monotonic_ns}

Item: Eq, Display, Ord = {
    n: i64
    eq(self, other: Item) : bool {
        print("eq")
        self.n == other.n
    }
    display(self) : str => "{monotonic_ns()}"
    cmp(self, other: Item) : i64 => self.n - other.n
}
Steps: Iter = {
    n: i64 = 0
    next(@self) : i64? {
        print("next")
        self.n += 1
        self.n < 3 ? self.n : none
    }
}
Stamp = {
    at: i64 = monotonic_ns()
}

equal(a: Item, b: Item) : bool => a == b
equal_any(a: _, b: _) : bool => a == b
has(xs: [Item], x: Item) : bool => xs.contains(x)
numbers(xs: [i64]) : bool => xs.contains(3)
less(a: Item, b: Item) : bool => a < b
shown(a: Item) : str => "{a}"
walk() : i64 {
    n = 0
    for Steps{} { n += it }
    n
}
stamped() : i64 => Stamp{}.at
given() : i64 => Stamp{at: 3}.at
make(n: i64) : Item => Item{n}

main() {
    a = make(1)
    print("{equal(a, a)} {equal_any(a, a)} {has([a], a)} {numbers([1])} {less(a, a)} {shown(a)}")
    print(walk() + stamped() + given())
}
"#,
    );
    let expected = [
        ("equal", "console"),
        ("equal_any", "nothing"),
        ("has", "nothing"),
        ("numbers", "nothing"),
        ("less", "nothing"),
        ("shown", "clock"),
        ("walk", "console"),
        ("stamped", "clock"),
        ("given", "nothing"),
        ("make", "clock, console"),
    ];
    for (name, services) in expected {
        let found = found.iter().find(|(function, _)| function == name);
        assert_eq!(found.unwrap().1, services, "{name}");
    }
}

/// Contracts, a failing `#assert`, `par` loops and tasks add nothing of their own.
#[test]
fn what_the_compiler_adds_is_no_use() {
    let dir = Dir::new("added");
    let file = dir.file(
        "main.sr",
        r#"
#uses()
#memory(200)
#requires(n > 0)
#ensures(result >= n)
limited(n: i64) : i64 => n + 1

#uses(console)
shown(n: i64) : i64 => #dbg(n)

#uses()
checked(n: i64) : i64 {
    #assert(n > 0)
    ensure n < 100 else { panic "no" }
    n
}

#uses()
added(n: i64) : i64 {
    parts = [0; 4]
    par i in 0..4 { parts[i] = n }
    parts.sum()
}

#uses()
piped(n: i64) : i64 {
    ch = chan[i64](1)
    task = spawn { ch.send(n) }
    got = ch.recv() or 0
    await task
    got
}

main() { print(limited(1) + shown(2) + checked(3) + added(3) + piped(1)) }
"#,
    );
    let (ok, text) = toolchain(&["run"], Some(&file), &dir.0);
    assert!(ok && text.contains("20"), "{text}");
}

/// `json_decode` is made for each type that it reads, and nothing in it is a call that the program wrote.
#[test]
fn what_the_library_makes_is_not_native() {
    let dir = Dir::new("decoded");
    let program = |uses: &str, value: &str| {
        let text = format!(
            "use std.fmt.json\n+P = {{ id: i64 }}\n#uses({uses})\nid(text: str) : i64 => {value}\nmain() {{ print(id(\"{{}}\")) }}\n"
        );
        let file = dir.file("main.sr", &text);
        toolchain(&["check"], Some(&file), &dir.0)
    };
    let (ok, text) = program("", "(json_decode(P, text) or P{id: 0}).id");
    assert!(ok, "{text}");
    let (ok, text) = program("", "host.sys_byte_len(text)");
    assert!(!ok && text.contains("`id` uses `native`"), "{text}");
}
