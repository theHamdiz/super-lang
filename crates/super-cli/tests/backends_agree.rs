//! The VM, its JIT and the native backend must print the same text and end the same way. Runs the
//! programs in `tests/backends` and generated ones; the VM without the JIT is the reference.
//!
//! `SUPER_FUZZ_PROGRAMS=200 SUPER_FUZZ_SEED=7 cargo test --release --test backends_agree` hunts
//! further than the default run.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::io::{Read as _, Seek as _};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const JOBS: usize = 4;

/// What a program may use. A generated one can double a text again and again, and then takes all
/// the memory there is.
const MEMORY_KB: u64 = 2 * 1024 * 1024;
const CPU_SECONDS: u64 = 60;
const OUTPUT_KB: u64 = 64 * 1024;

const TOO_LONG: &str = "went over its time limit";
const TOO_BIG: &str = "went over its memory limit";
const TOO_MUCH_TEXT: &str = "went over its output limit";

fn have_cc() -> bool {
    Command::new("cc").arg("--version").output().is_ok()
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("super-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `program` with the limits above. The shell sets them and is replaced by the program.
fn limited(program: impl AsRef<OsStr>) -> Command {
    if !cfg!(unix) {
        let mut command = Command::new(program);
        command.env("SUPER_GUI", "headless");
        return command;
    }
    // The size of a file counts in blocks of 512 bytes.
    let limits = format!(
        "ulimit -c 0; ulimit -d {MEMORY_KB}; ulimit -t {CPU_SECONDS}; ulimit -f {}; \
         exec \"$0\" \"$@\"",
        OUTPUT_KB * 2
    );
    let mut command = Command::new("sh");
    command.args(["-c", &limits]).arg(program);
    // Without a screen everywhere, as on the machines that run these tests.
    command.env("SUPER_GUI", "headless");
    command
}

/// Run to the end: the exit status, stdout and stderr. The output goes to files, whose size the
/// system limits, and a program that waits for something forever is stopped.
fn run_to_end(command: &mut Command) -> (ExitStatus, String, String) {
    let mut files = [tempfile::tempfile().unwrap(), tempfile::tempfile().unwrap()];
    let mut child = command
        .stdin(Stdio::null())
        .stdout(files[0].try_clone().unwrap())
        .stderr(files[1].try_clone().unwrap())
        .spawn()
        .unwrap();
    let end = Instant::now() + Duration::from_secs(4 * CPU_SECONDS);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > end {
            child.kill().unwrap();
            break child.wait().unwrap();
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    let [stdout, stderr] = files.each_mut().map(|file| {
        let mut bytes = Vec::new();
        file.rewind().unwrap();
        file.read_to_end(&mut bytes).unwrap();
        String::from_utf8_lossy(&bytes).to_string()
    });
    (status, stdout, stderr)
}

/// The limit that ended a program, if one did.
fn over_limit(status: ExitStatus, stderr: &str) -> Option<&'static str> {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        // SIGKILL comes from `run_to_end`, SIGXCPU and SIGXFSZ from the system.
        match status.signal() {
            Some(9 | 24) => return Some(TOO_LONG),
            Some(25) => return Some(TOO_MUCH_TEXT),
            _ => {}
        }
    }
    let refused = |l: &str| l.starts_with("memory allocation of") || l.ends_with("out of memory");
    (!status.success() && stderr.lines().any(refused)).then_some(TOO_BIG)
}

/// Exit status and stdout, then what went wrong in one line.
fn outcome(command: &mut Command) -> Outcome {
    let (status, stdout, stderr) = run_to_end(command);
    if let Some(limit) = over_limit(status, &stderr) {
        return (None, stdout, limit.to_string());
    }
    let first = stderr.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let message = first.trim_start_matches("error: ").to_string();
    (status.code(), stdout, message)
}

fn went_over(outcome: &Outcome) -> bool {
    [TOO_LONG, TOO_BIG, TOO_MUCH_TEXT].contains(&outcome.2.as_str())
}

/// What differs between the backends for the program at `source`, if anything.
fn difference(dir: &Path, source: &Path) -> Option<String> {
    let stdlib = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../stdlib");
    let super_bin = env!("CARGO_BIN_EXE_super");
    let stem = source.file_stem().unwrap().to_string_lossy().to_string();
    let out = dir.join(&stem);
    // `gen7`, and not `generic_calls`.
    let numbered = |rest: &str| rest.starts_with(|c: char| c == '_' || c.is_ascii_digit());
    let generated = stem.strip_prefix("gen").is_some_and(numbered);
    let (built, _, text) = run_to_end(
        limited(super_bin)
            .args(["build", "--release"])
            .arg(source)
            .arg("-o")
            .arg(&out)
            .current_dir(dir)
            .env("SUPER_STD", &stdlib),
    );
    if !built.success() {
        // The checker may turn a generated program down (a borrow that escapes, say).
        if generated && text.contains("check failed") {
            eprintln!("skipping {stem}: the checker turns it down");
            return None;
        }
        let text = over_limit(built, &text).unwrap_or(&text);
        return Some(format!("{stem}: the native build failed\n{text}"));
    }
    let run = |name, value| {
        let mut command = limited(super_bin);
        command.arg("run").arg(source).env("SUPER_STD", &stdlib);
        outcome(command.env(name, value))
    };
    let vm = run("SUPER_JIT", "off");
    let jit = run("SUPER_JIT_THRESHOLD", "0");
    let native = outcome(&mut limited(&out));
    let _ = std::fs::remove_file(&out);
    let others = [("with the JIT", jit), ("natively", native)];
    if went_over(&vm) {
        // The VM is the slowest, so time says nothing. Memory has to run out everywhere.
        let alike = vm.2 == TOO_LONG || others.iter().all(|(_, other)| went_over(other));
        if generated && alike {
            eprintln!("skipping {stem}: it {}", vm.2);
            return None;
        }
        return Some(format!("{stem}: {} in the VM", vm.2));
    }
    let found = others.iter().filter(|(_, other)| *other != vm);
    let texts: Vec<_> = found
        .map(|(how, other)| describe(&stem, &vm, how, other))
        .collect();
    if !texts.is_empty() {
        return Some(texts.join("\n"));
    }
    let wrong = (vm.0 == Some(0)).then(|| dropped_wrongly(&vm.1)).flatten();
    wrong.map(|what| format!("{stem}: {what}"))
}

type Outcome = (Option<i32>, String, String);

fn describe(stem: &str, vm: &Outcome, how: &str, other: &Outcome) -> String {
    let mut text = format!("{stem}: exit {:?} in the VM, {:?} {how}\n", vm.0, other.0);
    if vm.2 != other.2 {
        let _ = writeln!(text, "  VM:    {}\n  other: {}", vm.2, other.2);
    }
    let (mut a, mut b) = (vm.1.lines(), other.1.lines());
    for line in 1.. {
        let (x, y) = (a.next(), b.next());
        if x != y {
            let _ = writeln!(text, "  line {line}\n  VM:    {x:?}\n  other: {y:?}");
            break;
        }
        if x.is_none() {
            break;
        }
    }
    text
}

/// Every value that says `new #n` has to say `drop #n` later, once.
fn dropped_wrongly(output: &str) -> Option<String> {
    let mut alive = HashSet::new();
    for line in output.lines() {
        if let Some(id) = line.strip_prefix("new #") {
            alive.insert(id);
        } else if let Some(id) = line.strip_prefix("drop #")
            && !alive.remove(id)
        {
            return Some(format!("#{id} was dropped twice"));
        }
    }
    let left = alive.into_iter().min()?;
    Some(format!("#{left} was never dropped"))
}

fn compare_all(dir: &Path, sources: &[PathBuf]) {
    let next = AtomicUsize::new(0);
    let found = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..JOBS {
            scope.spawn(|| {
                while let Some(source) = sources.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if let Some(text) = difference(dir, source) {
                        found.lock().unwrap().push(text);
                    }
                }
            });
        }
    });
    let found = found.into_inner().unwrap();
    assert!(
        found.is_empty(),
        "programs are kept in {}\n{}",
        dir.display(),
        found.join("\n")
    );
    if std::env::var_os("SUPER_FUZZ_KEEP").is_none() {
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn corpus_programs_behave_the_same() {
    if !have_cc() {
        eprintln!("skipping: no C compiler");
        return;
    }
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut sources: Vec<PathBuf> = std::fs::read_dir(tests.join("backends"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "sr"))
        .collect();
    sources.push(tests.join("super_in_super/programs/windows.sr"));
    sources.sort();
    assert!(!sources.is_empty());
    compare_all(&scratch("backends"), &sources);
}

/// With a copy of the list for each push, this program takes minutes.
#[test]
fn pushes_do_not_copy_the_list() {
    if !have_cc() {
        eprintln!("skipping: no C compiler");
        return;
    }
    let programs = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/backends");
    let small = std::fs::read_to_string(programs.join("push_into_fields.sr")).unwrap();
    let large = small.replace("n = 2000", "n = 200000");
    assert_ne!(small, large);
    let dir = scratch("pushes");
    let source = dir.join("push_into_fields.sr");
    std::fs::write(&source, large).unwrap();
    compare_all(&dir, &[source]);
}

#[test]
fn impossible_writes_stop_with_the_same_message() {
    if !have_cc() {
        eprintln!("skipping: no C compiler");
        return;
    }
    let cases = [
        ("5", "field(@v)", "cannot set `x` of i64"),
        ("[1]", "field(@v)", "cannot set `x` of array"),
        ("true", "element(@v)", "cannot set an element of bool"),
        ("\"text\"", "element(@v)", "cannot set an element of str"),
        (
            "{a: 1}",
            "element(@v)",
            "the keys of a map are text, not i64: `m[\"{key}\"]`",
        ),
        ("5", "print(pop(v))", "cannot take elements from i64"),
        (
            "[1]",
            "print(at(v, \"a\"))",
            "an index is an integer, not str",
        ),
        (
            "[1]",
            "print(at(v, none))",
            "an index is an integer, not none",
        ),
        (
            "[1]",
            "print(at(v, 0.5))",
            "an index is an integer, not f64",
        ),
        (
            "[1]",
            "print(at(v, true))",
            "an index is an integer, not bool",
        ),
        ("[1]", "v[text()] = 2", "an index is an integer, not str"),
        (
            "\"a\"",
            "print(at(v, none))",
            "an index is an integer, not none",
        ),
        ("[1]", "print(v[text()..1])", "expected `i64`, found `str`"),
        (
            "[1]",
            "print(from(v, \"0\"))",
            "expected `i64`, found `str`",
        ),
        ("5", "print(part(v))", "cannot take a part of i64"),
        ("\"text\"", "ones(@v)", "expected `[_]`, found `str`"),
        ("{a: 1}", "ones(@v)", "expected `[_]`, found `map`"),
        ("[\"a\"]", "print(total(v))", "cannot compute str - i64"),
    ];
    let dir = scratch("writes");
    let mut sources = Vec::new();
    for (i, (value, action, message)) in cases.iter().enumerate() {
        let path = dir.join(format!("write{i}.sr"));
        let text = format!(
            "field(@v: _) {{ v.x = 1 }}\nelement(@v: _) {{ v[0] = 1 }}\n\
             pop(v: _) : _ => host.sys_arr_pop(v)\n\
             at(v: _, i: _) : _ => v[i]\ntext() : _ => \"0\"\npart(v: _) : _ => v[0..1]\n\
             from(v: _, i: _) : _ => v[i..1]\n\
             ones(@v: _) {{ for @v {{ it = 1 }} }}\ntotal(v: _) => v.sum()\n\
             main() {{\n    v = {value}\n    print(v)\n    {action}\n    print(\"after\")\n}}\n"
        );
        std::fs::write(&path, text).unwrap();
        let stdlib = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../stdlib");
        let mut run = Command::new(env!("CARGO_BIN_EXE_super"));
        let (status, stdout, said) = outcome(run.arg("run").arg(&path).env("SUPER_STD", stdlib));
        assert!(
            status == Some(1) && !stdout.contains("after") && said.contains(message),
            "{value}, {action}: {status:?} {stdout}{said}"
        );
        sources.push(path);
    }
    compare_all(&dir, &sources);
}

/// Only a generated program may be left out for what it uses, and only when every engine agrees.
#[test]
fn a_program_that_takes_all_memory_is_stopped() {
    if !cfg!(target_os = "linux") || !have_cc() {
        eprintln!("skipping: no memory limit, or no C compiler");
        return;
    }
    let dir = scratch("greedy");
    let doubling =
        "main() {\n    t = \"text\"\n    for 0..40 { t = t + t }\n    print(t.len())\n}\n";
    let [generated, written] = ["gen_greedy.sr", "greedy.sr"].map(|name| {
        let path = dir.join(name);
        std::fs::write(&path, doubling).unwrap();
        difference(&dir, &path)
    });
    assert_eq!(generated, None);
    assert!(written.is_some_and(|text| text.contains(TOO_BIG)));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn generated_programs_behave_the_same() {
    if !have_cc() {
        eprintln!("skipping: no C compiler");
        return;
    }
    let number = |name: &str, default: u64| {
        std::env::var(name).map_or(default, |v| v.parse().expect("a number"))
    };
    let (seed, count) = (
        number("SUPER_FUZZ_SEED", 1),
        number("SUPER_FUZZ_PROGRAMS", 12),
    );
    let dir = scratch("generated");
    let sources: Vec<PathBuf> = (seed..seed + count)
        .map(|seed| {
            let path = dir.join(format!("gen{seed}.sr"));
            std::fs::write(&path, Gen::program(seed)).unwrap();
            path
        })
        .collect();
    compare_all(&dir, &sources);
}

// --- program generator ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Int,
    Float,
    Bool,
    Str,
    Ints,
    Floats,
    Strs,
    Rows,
    Point,
    Points,
    Map,
    /// A struct that holds a struct, a list of structs and a list of texts.
    Nest,
    Nests,
}

use Kind::*;

const KINDS: [Kind; 13] = [
    Int, Float, Bool, Str, Ints, Floats, Strs, Rows, Point, Points, Map, Nest, Nests,
];

struct Function {
    name: String,
    params: Vec<(Kind, bool)>, // `true`: passed with `@`
    ret: Kind,
}

struct Gen {
    state: u64,
    out: String,
    indent: usize,
    names: usize,
    vars: Vec<(String, Kind)>,
    functions: Vec<Function>,
    /// Nesting of loops and blocks, which bounds the size of the program.
    depth: usize,
    in_loop: bool,
    ret: Kind,
    /// Which structs declare `Drop`.
    drops: Drops,
}

#[derive(Clone, Copy, PartialEq)]
enum Drops {
    None,
    /// `P`, which `N` holds.
    Inner,
    Both,
}

const PRELUDE: &str = r#"use std.core.collections

P = {
    a: i64 = 1
    b: f64 = 0.5
    s: str = "p"
    xs: _ = []

    bump(@self, by: i64) : i64 {
        self.a += by
        self.xs = arr_push(self.xs, by)
        self.a
    }
    scaled(self, k: f64) : f64 => self.b * k + self.a
}

N = {
    p: P = P{}
    ps: _ = [P{a: 7, s: "seven", xs: [7]}]
    names: _ = ["n"]

    rename(@self, name: str) : str {
        old = self.p.s
        self.p.s = name + "'"
        self.names = arr_push(self.names, old)
        old
    }
}

state total = 0
state kept = []
state label = "start"

checked(text: str, n: i64) : str! {
    if n % 3 == 0 { fail "bad " + text }
    if n % 3 == 1 { return text }
    return text + "!"
}
first_long(texts: _, n: i64) : str? {
    for texts { if it.len() > n { return it } }
    none
}

pick(m: _, k: str) : _ => m[k]
put(@v: _, w: _) { v = w }
mark(@v: _, n: i64) { v.seen = n }

// Text that contains other text, whole, could double with every round of a loop.
short(text: str) : str => if text.len() > 200 { text[0..200] } else { text }

at(i: i64, n: i64) : i64 => if n == 0 { 0 } else { ((i % n) + n) % n }

"#;

/// What a struct gets that declares `Drop`; see [`dropped_wrongly`].
const DROPPED: &str = r#"
    id: i64 = tick()

    drop(@self) {
        print("drop #{self.id}")
        total += self.id
    }
"#;

const TICK: &str = r#"
state made = 0
tick() : i64 {
    made += 1
    print("new #{made}")
    made
}
"#;

impl Gen {
    fn program(seed: u64) -> String {
        let drops = [Drops::None, Drops::Inner, Drops::Both][seed as usize % 3];
        let mut prelude = PRELUDE.to_string();
        if drops != Drops::None {
            prelude = prelude.replace("\nP = {\n", &format!("\nP: Drop = {{{DROPPED}"));
            prelude.push_str(TICK);
        }
        if drops == Drops::Both {
            prelude = prelude.replace("\nN = {\n", &format!("\nN: Drop = {{{DROPPED}"));
        }
        let mut g = Gen {
            state: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
            out: prelude,
            indent: 0,
            names: 0,
            vars: Vec::new(),
            functions: Vec::new(),
            depth: 0,
            in_loop: false,
            ret: Int,
            drops,
        };
        for i in 0..5 {
            g.function(i);
        }
        g.line("+main() {");
        g.indent = 1;
        g.ret = Bool;
        for _ in 0..3 {
            for i in 0..g.functions.len() {
                let call = g.call(i);
                g.line(&format!("print({call})"));
            }
            g.statement();
        }
        g.show_all();
        g.line("print(\"{total} {kept} {label}\")");
        g.indent = 0;
        g.line("}");
        g.out
    }

    fn below(&mut self, n: usize) -> usize {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;
        (self.state >> 11) as usize % n
    }

    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }

    fn line(&mut self, text: &str) {
        for _ in 0..self.indent {
            self.out.push_str("    ");
        }
        self.out.push_str(text);
        self.out.push('\n');
    }

    fn fresh(&mut self) -> String {
        self.names += 1;
        format!("_v{}", self.names)
    }

    fn var(&mut self, kind: Kind) -> Option<String> {
        let fit: Vec<usize> = (0..self.vars.len())
            .filter(|&i| self.vars[i].1 == kind)
            .collect();
        if fit.is_empty() {
            return None;
        }
        let pick = fit[self.below(fit.len())];
        Some(self.vars[pick].0.clone())
    }

    /// A variable of this kind, introduced when there is none.
    fn need(&mut self, kind: Kind) -> String {
        if let Some(name) = self.var(kind) {
            return name;
        }
        let value = self.literal(kind);
        let name = self.fresh();
        self.line(&format!("{name} = {value}"));
        self.vars.push((name.clone(), kind));
        name
    }

    fn function(&mut self, index: usize) {
        let mut params = Vec::new();
        let mut header = String::new();
        self.vars.clear();
        for i in 0..1 + self.below(4) {
            let kind = KINDS[self.below(KINDS.len())];
            let changed = !matches!(kind, Int | Float | Bool | Str) && self.chance(50);
            let ty = match kind {
                Int => ": i64",
                Float => ": f64",
                Str => ": str",
                Point => ": P",
                Nest => ": N",
                _ => "",
            };
            let ty = if self.chance(70) { ty } else { "" };
            if i > 0 {
                header.push_str(", ");
            }
            let _ = write!(header, "{}_p{i}{ty}", if changed { "@" } else { "" });
            self.vars.push((format!("_p{i}"), kind));
            params.push((kind, changed));
        }
        // Handing a parameter back gives the caller two names for one object.
        let handed_back = (self.chance(40)).then(|| self.below(params.len()));
        let ret = handed_back.map_or_else(|| KINDS[self.below(KINDS.len())], |i| params[i].0);
        let declared = match ret {
            Int if self.chance(60) => " : i64",
            Float if self.chance(60) => " : f64",
            Str if self.chance(60) => " : str",
            Point if self.chance(60) => " : P",
            Nest if self.chance(60) => " : N",
            _ => "",
        };
        self.ret = ret;
        self.line(&format!("f{index}({header}){declared} {{"));
        self.indent += 1;
        for _ in 0..3 + self.below(6) {
            self.statement();
        }
        if self.chance(40) {
            self.show_all();
        }
        let value = match handed_back {
            Some(i) => format!("_p{i}"),
            None => self.expr(ret, 2),
        };
        self.line(&format!("return {value}"));
        self.indent -= 1;
        self.line("}");
        self.line("");
        self.functions.push(Function {
            name: format!("f{index}"),
            params,
            ret,
        });
        self.vars.clear();
    }

    fn call(&mut self, index: usize) -> String {
        let params = self.functions[index].params.clone();
        let mut args = Vec::new();
        let mut taken = Vec::new();
        for (kind, changed) in params {
            if changed {
                // Two `@` arguments never name the same variable.
                let mut name = self.need(kind);
                if taken.contains(&name) {
                    let value = self.literal(kind);
                    name = self.fresh();
                    self.line(&format!("{name} = {value}"));
                    self.vars.push((name.clone(), kind));
                }
                taken.push(name.clone());
                args.push(format!("@{name}"));
            } else {
                args.push(self.expr(kind, 1));
            }
        }
        format!("{}({})", self.functions[index].name, args.join(", "))
    }

    fn show_all(&mut self) {
        for (name, _) in self.vars.clone() {
            self.line(&format!("print({name})"));
        }
    }

    fn block(&mut self, statements: usize) {
        let known = self.vars.len();
        self.indent += 1;
        self.depth += 1;
        for _ in 0..statements {
            self.statement();
        }
        self.depth -= 1;
        self.indent -= 1;
        self.vars.truncate(known);
    }

    fn statement(&mut self) {
        if self.drops != Drops::None && self.chance(4) {
            let name = self.need(Point);
            return self.line(&format!("@{name}.drop()"));
        }
        match self.below(33) {
            // Text that grows, and a second name for it.
            20 => {
                let (name, value) = (self.need(Str), self.expr(Str, 1));
                self.line(&format!("{name} = {name} + short({value})"));
                if self.chance(40) {
                    let other = self.fresh();
                    self.line(&format!("{other} = {name}"));
                    self.line(&format!("{name} = {name} + \"~\""));
                    self.vars.push((other, Str));
                }
            }
            // The same value in two places; one of them changes.
            21 => {
                let (kind, item) =
                    [(Ints, Int), (Strs, Str), (Points, Point), (Nests, Nest)][self.below(4)];
                let (name, value) = (self.need(kind), self.expr(item, 1));
                let other = self.fresh();
                self.line(&format!("{other} = {name}"));
                self.line(&format!("{name} = arr_push({name}, {value})"));
                if self.chance(50) {
                    self.line(&format!("{other}[0] = {name}[{name}.len() - 1]"));
                }
                self.vars.push((other, kind));
            }
            22 => {
                let (name, value) = (self.need(Nest), self.expr(Str, 1));
                match self.below(5) {
                    0 => self.line(&format!("print(@{name}.rename({value}))")),
                    1 => self.line(&format!("{name}.p.s = {name}.p.s + short({value})")),
                    2 => self.line(&format!("{name}.names = arr_push({name}.names, {value})")),
                    3 => {
                        let point = self.expr(Point, 1);
                        self.line(&format!("{name}.ps = arr_push({name}.ps, {point})"));
                    }
                    _ => {
                        let point = self.expr(Point, 1);
                        self.line(&format!("{name}.p = {point}"));
                    }
                }
            }
            // A closure keeps what it captured, whatever happens to the variable.
            23 if self.depth < 2 => {
                let kind = [Str, Ints, Strs, Point, Nest][self.below(5)];
                let name = self.need(kind);
                let (f, value, arg) = (self.fresh(), self.expr(kind, 1), self.expr(Int, 1));
                self.line(&format!("{f} = |k| {{ \"{{k}} {{{name}}}\" }}"));
                self.line(&format!("{name} = {value}"));
                self.line(&format!("print({f}({arg}))"));
            }
            24 => {
                let (text, n) = (self.expr(Str, 1), self.expr(Int, 1));
                let (name, other) = (self.fresh(), self.expr(Str, 0));
                match self.below(3) {
                    0 => self.line(&format!("{name} = checked({text}, {n}) or {other}")),
                    1 => self.line(&format!(
                        "{name} = checked({text}, {n}) or err {{ \"<\" + err + \">\" }}"
                    )),
                    _ => {
                        let texts = self.need(Strs);
                        self.line(&format!("{name} = first_long({texts}, 2) or {other}"));
                    }
                }
                self.vars.push((name, Str));
            }
            25 => {
                let value = self.expr(Str, 1);
                let old = self.fresh();
                self.line(&format!("{old} = label"));
                self.line(&format!("label = {value}"));
                self.vars.push((old, Str));
            }
            26 => {
                let (name, value) = (self.need(Nests), self.expr(Str, 1));
                self.line(&format!(
                    "for @{name} {{ it.p.s = it.p.s + short({value}) }}"
                ));
            }
            // A value whose type nobody declared, in a variable that has one.
            27 => {
                let kind = KINDS[self.below(KINDS.len())];
                let (name, value) = (self.need(kind), self.expr(kind, 1));
                if self.chance(50) {
                    self.line(&format!("{name} = pick({{k: {value}}}, \"k\")"));
                } else {
                    self.line(&format!("put(@{name}, {value})"));
                }
            }
            // The same with a value of another kind.
            28 => {
                let (first, then) = (KINDS[self.below(13)], KINDS[self.below(13)]);
                let (value, other, when) =
                    (self.expr(first, 1), self.expr(then, 1), self.expr(Bool, 1));
                let name = self.fresh();
                self.line(&format!("{name} = {value}"));
                if self.chance(50) {
                    self.line(&format!("if {when} {{ put(@{name}, {other}) }}"));
                } else {
                    let picked = format!("pick({{k: {other}}}, \"k\")");
                    self.line(&format!("if {when} {{ {name} = {picked} }}"));
                }
                self.line(&format!("print({name})"));
            }
            29 => {
                let (name, n) = (self.need(Point), self.expr(Int, 1));
                let copy = self.fresh();
                self.line(&format!("{copy} = {name}"));
                self.line(&format!("mark(@{copy}, {n})"));
                self.line(&format!("print(\"{{{copy}}} {{{name}}}\")"));
            }
            30 => {
                let (kind, item) =
                    [(Ints, Int), (Strs, Str), (Points, Point), (Rows, Ints)][self.below(4)];
                let (name, value) = (self.need(kind), self.expr(item, 1));
                self.line(&format!("@{name}.push({value})"));
                if self.chance(40) {
                    self.line(&format!("print(@{name}.pop())"));
                }
            }
            // Parts of parts.
            31 | 32 => {
                let (name, n) = (self.need(Nest), self.expr(Int, 1));
                let line = match self.below(4) {
                    0 => format!("@{name}.p.xs.push({n})"),
                    1 => format!("@{name}.names.push(\"n{{{n}}}\")"),
                    2 => format!("if {name}.ps.len() > 0 {{ {name}.ps[0].a = {n} }}"),
                    _ => {
                        let point = self.expr(Point, 1);
                        format!("@{name}.ps.push({point})")
                    }
                };
                self.line(&line);
            }
            0..=2 => {
                let kind = KINDS[self.below(KINDS.len())];
                let value = self.expr(kind, 2);
                let name = self.fresh();
                self.line(&format!("{name} = {value}"));
                self.vars.push((name, kind));
            }
            3 | 4 => {
                let kind = KINDS[self.below(KINDS.len())];
                let name = self.need(kind);
                let value = self.expr(kind, 2);
                self.line(&format!("{name} = {value}"));
            }
            5 => {
                let (name, value) = (self.need(Int), self.expr(Int, 2));
                let op = ["+=", "-=", "*="][self.below(3)];
                self.line(&format!("{name} {op} {value}"));
            }
            6 => {
                let (kind, item) =
                    [(Ints, Int), (Floats, Float), (Strs, Str), (Rows, Ints)][self.below(4)];
                let (name, value) = (self.need(kind), self.expr(item, 1));
                self.line(&format!("{name} = arr_push({name}, {value})"));
            }
            7 | 8 => {
                let (kind, item) = [
                    (Ints, Int),
                    (Floats, Float),
                    (Strs, Str),
                    (Rows, Ints),
                    (Points, Point),
                    (Nests, Nest),
                ][self.below(6)];
                let name = self.need(kind);
                let (at, value) = (self.expr(Int, 1), self.expr(item, 1));
                self.line(&format!(
                    "if {name}.len() > 0 {{ {name}[at({at}, {name}.len())] = {value} }}"
                ));
            }
            9 => {
                let name = self.need(Point);
                let (field, kind) =
                    [("a", Int), ("b", Float), ("s", Str), ("xs", Ints)][self.below(4)];
                let value = self.expr(kind, 1);
                self.line(&format!("{name}.{field} = {value}"));
            }
            10 => {
                let (name, by) = (self.need(Point), self.expr(Int, 1));
                self.line(&format!("@{name}.bump({by})"));
            }
            11 => {
                let (name, by) = (self.need(Points), self.expr(Int, 1));
                self.line(&format!("for @{name} {{ it.a += {by} }}"));
            }
            12 => {
                let (name, value) = (self.need(Map), self.expr(Int, 1));
                let key = ["k", "m", "zz"][self.below(3)];
                self.line(&format!("{name}[\"{key}\"] = {value}"));
            }
            13 | 14 if self.depth < 2 => {
                let test = self.expr(Bool, 2);
                self.line(&format!("if {test} {{"));
                self.block(2);
                if self.chance(50) {
                    self.line("} else {");
                    self.block(2);
                }
                self.line("}");
            }
            15 | 16 if self.depth < 2 => {
                let turns = 1 + self.below(6);
                let index = self.fresh();
                self.line(&format!("for 0..{turns} {{"));
                self.indent += 1;
                self.line(&format!("{index} = it"));
                self.indent -= 1;
                self.vars.push((index.clone(), Int));
                let outer = std::mem::replace(&mut self.in_loop, true);
                self.block(3);
                self.in_loop = outer;
                self.vars.retain(|(name, _)| *name != index);
                self.line("}");
            }
            17 if self.in_loop => {
                let test = self.expr(Bool, 1);
                let end = ["break", "continue"][self.below(2)];
                self.line(&format!("if {test} {{ {end} }}"));
            }
            17 if self.depth > 0 && self.ret != Bool => {
                let (test, value) = (self.expr(Bool, 1), self.expr(self.ret, 1));
                self.line(&format!("if {test} {{ return {value} }}"));
            }
            18 => {
                let value = self.expr(Int, 1);
                self.line(&format!("total += {value}"));
                if self.chance(30) {
                    let list = self.expr(Ints, 1);
                    self.line(&format!("kept = {list}"));
                }
            }
            _ if !self.functions.is_empty() => {
                let index = self.below(self.functions.len());
                let kind = self.functions[index].ret;
                let call = self.call(index);
                let name = self.fresh();
                self.line(&format!("{name} = {call}"));
                self.vars.push((name, kind));
            }
            _ => {
                let value = self.expr(Int, 1);
                self.line(&format!("print({value})"));
            }
        }
    }

    fn literal(&mut self, kind: Kind) -> String {
        match kind {
            Int => match self.below(8) {
                0 => "9223372036854775807".into(),
                1 => "(0 - 5)".into(),
                2 => "4294967296".into(),
                _ => self.below(12).to_string(),
            },
            Float => {
                ["0.0", "1.5", "0.1", "(0.0 - 2.25)", "1e18", "3.0", "1e-7"][self.below(7)].into()
            }
            Bool => ["true", "false"][self.below(2)].into(),
            Str => ["\"\"", "\"abc\"", "\"héß\"", "\"x\"", "\"日本 q\""][self.below(5)].into(),
            Point => {
                let (a, s) = (self.literal(Int), self.literal(Str));
                format!("P{{a: {a}, s: {s}}}")
            }
            Map => format!("{{\"k\": {}, \"m\": 2}}", self.below(9)),
            Ints => self.list(Int),
            Floats => self.list(Float),
            Strs => self.list(Str),
            Rows => self.list(Ints),
            Points => self.list(Point),
            Nest => format!("N{{p: {}}}", self.literal(Point)),
            Nests => self.list(Nest),
        }
    }

    fn list(&mut self, item: Kind) -> String {
        let count = 1 + self.below(4);
        let items: Vec<String> = (0..count).map(|_| self.literal(item)).collect();
        format!("[{}]", items.join(", "))
    }

    fn expr(&mut self, kind: Kind, depth: usize) -> String {
        if depth == 0 || self.chance(25) {
            if let Some(name) = self.var(kind)
                && self.chance(80)
            {
                return name;
            }
            return self.literal(kind);
        }
        let d = depth - 1;
        match kind {
            Int => match self.below(12) {
                0..=3 => {
                    let op = ["+", "-", "*", "&", "|", "^"][self.below(6)];
                    format!("({} {op} {})", self.expr(Int, d), self.expr(Int, d))
                }
                4 => {
                    let op = ["/", "%"][self.below(2)];
                    format!("({} {op} ({} | 1))", self.expr(Int, d), self.expr(Int, d))
                }
                5 => {
                    let op = ["<<", ">>", ">>>"][self.below(3)];
                    format!("({} {op} {})", self.expr(Int, d), self.below(70))
                }
                6 => {
                    let list = [Ints, Floats, Strs, Rows, Points][self.below(5)];
                    format!("{}.len()", self.need(list))
                }
                7 => format!("{}.len()", self.need(Str)),
                8 => format!("{}.a", self.need(Point)),
                9 => {
                    let (name, at) = (self.need(Ints), self.expr(Int, d));
                    format!(
                        "(if {name}.len() > 0 {{ {name}[at({at}, {name}.len())] }} else {{ 0 }})"
                    )
                }
                10 => format!("({}[\"k\"] or 0)", self.need(Map)),
                _ => format!(
                    "(if {} {{ {} }} else {{ {} }})",
                    self.expr(Bool, d),
                    self.expr(Int, d),
                    self.expr(Int, d)
                ),
            },
            Float => match self.below(6) {
                0..=2 => {
                    let op = ["+", "-", "*", "/"][self.below(4)];
                    let right = [Float, Int][self.below(2)];
                    if op == "/" && right == Int {
                        return format!("({} / ({} | 1))", self.expr(Float, d), self.expr(Int, d));
                    }
                    format!("({} {op} {})", self.expr(Float, d), self.expr(right, d))
                }
                3 => format!("{}.b", self.need(Point)),
                4 => format!("{}.scaled({})", self.need(Point), self.expr(Float, d)),
                _ => {
                    let (name, at) = (self.need(Floats), self.expr(Int, d));
                    format!(
                        "(if {name}.len() > 0 {{ {name}[at({at}, {name}.len())] }} else {{ 0.5 }})"
                    )
                }
            },
            Bool => match self.below(6) {
                0..=2 => {
                    let side = [Int, Float, Str][self.below(3)];
                    let op = ["<", "<=", ">", ">=", "==", "!="][self.below(6)];
                    format!("({} {op} {})", self.expr(side, d), self.expr(side, d))
                }
                3 => format!("({} && {})", self.expr(Bool, d), self.expr(Bool, d)),
                4 => format!("({} || {})", self.expr(Bool, d), self.expr(Bool, d)),
                _ => {
                    let side = [Ints, Point, Strs, Map, Rows][self.below(5)];
                    format!("({} == {})", self.expr(side, d), self.expr(side, d))
                }
            },
            Str => match self.below(5) {
                0 => format!("({} + short({}))", self.expr(Str, d), self.expr(Str, d)),
                1 | 2 => {
                    let any = KINDS[self.below(KINDS.len())];
                    let name = self.need(any);
                    let more = self.expr(Str, d);
                    match any {
                        Int | Float | Bool | Ints | Floats | Rows | Map => {
                            format!("(\"<{{{name}}}>\" + {more})")
                        }
                        _ => format!("(short(\"<{{{name}}}>\") + {more})"),
                    }
                }
                3 => {
                    let (name, at) = (self.need(Str), self.below(4));
                    format!("{name}[{at}..{}]", at + self.below(4))
                }
                _ if self.chance(50) => {
                    let (name, at) = (self.need(Strs), self.expr(Int, d));
                    format!(
                        "(if {name}.len() > 0 {{ {name}[at({at}, {name}.len())] }} else {{ \"\" }})"
                    )
                }
                _ if self.chance(40) => format!("{}.p.s", self.need(Nest)),
                _ => format!("{}.s", self.need(Point)),
            },
            Ints => match self.below(5) {
                0 => format!("arr_push({}, {})", self.expr(Ints, d), self.expr(Int, d)),
                1 => format!("({} + {}[0..20])", self.expr(Ints, d), self.need(Ints)),
                2 => format!("{}.xs", self.need(Point)),
                3 => {
                    let (name, k) = (self.need(Ints), self.expr(Int, 0));
                    format!("{name}.map(it * {k})")
                }
                _ => {
                    let (name, at) = (self.need(Ints), self.below(3));
                    format!("{name}[{at}..{}]", at + self.below(3))
                }
            },
            Point => {
                if self.chance(25) {
                    return format!("{}.p", self.need(Nest));
                }
                if self.chance(50) {
                    let name = self.need(Points);
                    let at = self.expr(Int, d);
                    let other = self.literal(Point);
                    return format!(
                        "(if {name}.len() > 0 {{ {name}[at({at}, {name}.len())] }} else {{ {other} }})"
                    );
                }
                format!(
                    "P{{a: {}, b: {}, s: {}, xs: {}}}",
                    self.expr(Int, d),
                    self.expr(Float, d),
                    self.expr(Str, d),
                    self.expr(Ints, d)
                )
            }
            Rows => format!("[{}, {}]", self.expr(Ints, d), self.expr(Ints, d)),
            Points if self.chance(20) => format!("{}.ps", self.need(Nest)),
            Points => format!("[{}, {}]", self.expr(Point, d), self.expr(Point, d)),
            Nests => format!("[{}, {}]", self.expr(Nest, d), self.expr(Nest, d)),
            Nest => format!(
                "N{{p: {}, ps: {}, names: {}}}",
                self.expr(Point, d),
                self.expr(Points, d),
                self.expr(Strs, d)
            ),
            Floats => format!("[{}, {}]", self.expr(Float, d), self.expr(Float, d)),
            Strs if self.chance(30) => format!("{}.names", self.need(Nest)),
            Strs => format!("[{}, {}]", self.expr(Str, d), self.expr(Str, d)),
            Map => format!("{{\"k\": {}}}", self.expr(Int, d)),
        }
    }
}
