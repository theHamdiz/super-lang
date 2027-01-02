//! The verifier with the VM behind it, and the check that keeps `proved`
//! honest: the symbolic executor has to agree with the VM, run for run, on
//! generated programs.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use super_core::SourceFile;
use super_core::err::{E0502, E0503};
use super_frontend::ast::Item;
use super_frontend::verify::{
    Bank, Explore, LawExecutor, LawValue, Model, Outcome, RunOutcome, SymInput, VerifyReport,
};
use super_frontend::{DischargeTier, VerifyOptions, analyze, verify_module};
use super_runtime::VmLawExecutor;

fn verify(src: &str) -> VerifyReport {
    let mut r = analyze(&SourceFile::new("laws.sr", src));
    assert!(!r.diagnostics.has_errors(), "{:?}\n{src}", r.diagnostics);
    let executor = VmLawExecutor::new(&r.module, &r.typed, &r.interner, ".", None).unwrap();
    let opts = VerifyOptions {
        executor: Some(Arc::new(executor)),
        ..VerifyOptions::default()
    };
    verify_module(&r.module, &r.interner, &mut r.diagnostics, &opts)
}

/// Each law is decided alone, so it does not matter how many are at work.
#[test]
fn laws_decided_together_are_reported_in_order() {
    let laws: String = (0..40)
        .map(|n| {
            format!(
                "#law(\"law {n}\")\nlaw_{n}(a: i64) {{\n    #assert(a * {n} != {})\n}}\n",
                if n % 5 == 4 { n * 7 } else { n * 7 + 1 }
            )
        })
        .collect();
    let mut r = analyze(&SourceFile::new("laws.sr", &laws));
    assert!(!r.diagnostics.has_errors(), "{:?}", r.diagnostics);
    let executor = VmLawExecutor::new(&r.module, &r.typed, &r.interner, ".", None).unwrap();
    let mut opts = VerifyOptions {
        executor: Some(Arc::new(executor)),
        ..VerifyOptions::default()
    };
    let mut summary = |jobs| {
        opts.jobs = jobs;
        let report = verify_module(&r.module, &r.interner, &mut r.diagnostics, &opts);
        let laws = report.results.iter().filter(|l| l.name.starts_with("law_"));
        laws.map(|l| (l.name.clone(), l.outcome))
            .collect::<Vec<_>>()
    };
    let one = summary(1);
    assert_eq!(one.len(), 40);
    let falsified = one.iter().filter(|l| l.1 == Outcome::Falsified).count();
    assert!(falsified >= 8, "{one:?}");
    assert_eq!(one, summary(7));
}

#[test]
fn parses_and_discharges_equational_law() {
    let report = verify(
        r#"
#law("add is commutative for the checked identity")
add_comm(a: i64, b: i64) {
    #assert(a + b == b + a)
}

#proof(add_comm)
prove_add_comm(a: i64, b: i64) {
    #assert(a + b == b + a)
}
"#,
    );
    assert_eq!((report.laws_seen, report.proofs_seen), (1, 1));
    assert!(report.passed(), "{:?}", report.results);
    assert_eq!(report.results[0].tier, Some(DischargeTier::Comptime));
    assert_eq!(report.results[0].outcome, Outcome::Proved);
}

#[test]
fn e0503_on_todo_proof() {
    let report = verify(
        r#"
#law("never discharged")
never(x: i64) {
    #assert(x == x)
}

#proof(never)
bad_proof(x: i64) {
    #todo
}
"#,
    );
    assert!(!report.passed());
    assert_eq!(report.results[0].code, Some(E0503));
}

#[test]
fn e0502_on_broken_law() {
    let report = verify(
        r#"
#law("broken: claims 1 == 2")
broken(x: i64) {
    #assert(1 == 2)
}
"#,
    );
    assert!(!report.passed());
    assert_eq!(report.results[0].code, Some(E0502));
}

#[test]
fn real_body_uses_module_string_index() {
    let report = verify(
        r#"
+HEX = "0123456789ABCDEF"
+hex_val(c: str) : i64 {
    found = -1
    for 0..16 {
        if found < 0 && HEX[it] == c { found = it }
    }
    found
}

#law("hex digit A is 10")
hex_a() {
    #assert(hex_val("A") == 10)
}
"#,
    );
    assert!(report.passed(), "{:?}", report.results);
}

/// An untyped value is tested where a type is declared; the prover does the same.
#[test]
fn untyped_values_are_tested_at_declared_places() {
    let law = |claim: &str| {
        verify(&format!(
            "same(x) => x\nnext(n: i64) : i64 => n + 1\n\n#law(\"passes through\")\nthrough(x: i64) {{\n    #assert({claim})\n}}\n"
        ))
    };
    let good = law("next(same(x)) == x + 1");
    assert!(good.passed(), "{:?}", good.results);
    let wrong = law("next(same(\"a\")) == next(same(\"a\"))");
    assert!(!wrong.passed(), "{:?}", wrong.results);
}

/// Facts that need the interpreter to follow real control flow.
#[test]
fn proves_through_loops_calls_arrays_and_structs() {
    let report = verify(
        r#"
Acc = {
    balance: i64
    count: i64 = 0

    deposit(@self, n: i64) {
        self.balance += n
        self.count += 1
    }
}

clamp(n: i64, lo: i64, hi: i64) : i64 {
    if n < lo { return lo }
    if n > hi { return hi }
    n
}

popcount(n: i64) : i64 {
    total = 0
    x = n
    while x != 0 {
        total += x & 1
        x = x >>> 1
    }
    total
}

#law("clamp stays inside")
clamp_in(n: i64, lo: i64, hi: i64) {
    ensure lo <= hi else { return }
    c = clamp(n, lo, hi)
    #assert(c >= lo && c <= hi)
}

#law("deposits add up")
deposits(b: i64, x: i64, y: i64) {
    a = Acc{balance: b}
    @a.deposit(x)
    @a.deposit(y)
    #assert(a.balance == y + x + b)
    #assert(a.count == 2)
}

#law("a map is the same whichever way it was written")
spellings(n: i64) {
    counts = {}
    counts["a b"] = n
    #assert(counts == {"a b": n})
}

#law("masked index is in bounds")
masked(i: i64) {
    t = [7, 1, 9, 4]
    v = t[i & 3]
    #assert(v >= 1 && v <= 9)
}

#law("a store is read back")
stored(i: i64, v: i64) {
    ensure i >= 0 && i < 4 else { return }
    t = [0, 0, 0, 0]
    t[i] = v
    #assert(t[i] == v)
}

#law("popcount of a byte")
pop_byte(n: i64) {
    ensure n >= 0 && n < 256 else { return }
    p = popcount(n)
    #assert(p >= 0 && p <= 8)
}
"#,
    );
    for r in &report.results {
        assert_eq!(r.outcome, Outcome::Proved, "{}: {}", r.name, r.message);
    }
}

// ---- symbolic executor against the VM ------------------------------------------

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, n: usize) -> usize {
        ((self.next() >> 32) % n as u64) as usize
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len())]
    }

    fn int(&mut self) -> i64 {
        const EDGES: [i64; 12] = [
            0,
            1,
            -1,
            2,
            3,
            -7,
            63,
            64,
            i64::MAX,
            i64::MIN,
            i64::MIN + 1,
            1 << 32,
        ];
        match self.below(4) {
            0 => EDGES[self.below(EDGES.len())],
            1 | 2 => self.below(9) as i64 - 4,
            _ => self.next() as i64,
        }
    }
}

/// Generates law bodies. Every loop is bounded, so runs always end.
struct Gen<'r> {
    rng: &'r mut Rng,
    out: String,
    depth: usize,
    in_loop: bool,
}

impl Gen<'_> {
    fn line(&mut self, text: &str) {
        self.out.push_str(&"    ".repeat(self.depth + 1));
        self.out.push_str(text);
        self.out.push('\n');
    }

    fn int(&mut self, fuel: usize) -> String {
        if fuel == 0 || self.rng.below(5) == 0 {
            return match self.rng.below(8) {
                0 => self.rng.below(5).to_string(),
                1 => format!("(-{})", 1 + self.rng.below(9)),
                2 if self.in_loop => "it".into(),
                _ => self
                    .rng
                    .pick(&["a", "b", "x", "y", "z", "s.u", "s.v"])
                    .into(),
            };
        }
        let f = fuel - 1;
        let l = self.int(f);
        match self.rng.below(22) {
            16 => format!("apply(pick, {l}, {})", self.int(f)),
            17 => format!(
                "apply(|m: i64, n: i64| {{ m - n * b }}, {l}, {})",
                self.int(f)
            ),
            18 => format!("(~{l})"),
            19 => format!("walk(\"aé\", {l})"),
            20 => format!("walk(m, {l})"),
            21 => format!("(t + [{l}])[{} & 7]", self.int(f)),
            14 => {
                let key = self.rng.pick(&["\"k\"", "\"q\"", "\"absent\""]);
                format!("((m[{key}] or 4) + {l})")
            }
            0 | 1 => format!("({l} + {})", self.int(f)),
            2 => format!("({l} - {})", self.int(f)),
            3 => format!("({l} * {})", self.int(f)),
            4 => format!("({l} / {})", self.int(f)),
            5 => format!("({l} % {})", self.int(f)),
            6 => format!("({l} & {})", self.int(f)),
            7 => format!("({l} | {})", self.int(f)),
            8 => format!("({l} ^ {})", self.int(f)),
            9 => format!("({l} << {})", self.int(f)),
            10 => format!("({l} >> {})", self.int(f)),
            11 => format!("({l} >>> {})", self.int(f)),
            12 if self.rng.below(4) == 0 => format!("t[{l}]"),
            12 => format!("t[{l} & 3]"),
            13 => format!("pick({l}, {})", self.int(f)),
            _ => format!("(-{l})"),
        }
    }

    fn cond(&mut self, fuel: usize) -> String {
        let (l, r) = (self.int(fuel), self.int(fuel));
        let op = self.rng.pick(&["<", "<=", ">", ">=", "==", "!="]);
        let c = format!("{l} {op} {r}");
        match self.rng.below(10) {
            0 => format!("({c}) && p"),
            1 => format!("({c}) || p"),
            2 => format!("!({c})"),
            // The right side may only run when the left side does not decide.
            3 => format!("{l} != 0 && (7 / {l}) {op} {r}"),
            5 => format!("[1.5, 2.5] {} w && ({c})", self.rng.pick(&["==", "!="])),
            6 => format!("[{l}, 2] {} [{r}, 2]", self.rng.pick(&["==", "!="])),
            4 => format!("{l} < 0 || {l} > 3 || t[{l}] {op} {r}"),
            _ => c,
        }
    }

    fn block(&mut self, n: usize) {
        self.depth += 1;
        for _ in 0..n {
            self.stmt();
        }
        self.depth -= 1;
    }

    fn stmt(&mut self) {
        let kind = if self.depth >= 2 {
            self.rng.below(6)
        } else {
            self.rng.below(14)
        };
        match kind {
            0..=2 => {
                let v = self.rng.pick(&["x", "y", "z"]);
                let op = self.rng.pick(&["=", "=", "+=", "-="]);
                let e = self.int(2);
                self.line(&format!("{v} {op} {e}"));
            }
            3 => {
                let (i, e) = (self.int(1), self.int(2));
                let i = if self.rng.below(3) == 0 {
                    i
                } else {
                    format!("{i} & 3")
                };
                self.line(&format!("t[{i}] = {e}"));
            }
            4 => {
                let f = self.rng.pick(&["u", "v"]);
                let e = self.int(2);
                self.line(&format!("s.{f} = {e}"));
            }
            5 if self.rng.below(3) == 0 => {
                let e = self.int(1);
                self.line(&format!("m[\"q\"] = {e}"));
            }
            5 => {
                let e = self.int(1);
                self.line(&format!("@s.bump({e})"));
            }
            6..=8 => {
                let c = self.cond(1);
                self.line(&format!("if {c} {{"));
                self.block(2);
                if self.rng.below(2) == 0 {
                    self.line("} else {");
                    self.block(2);
                }
                self.line("}");
            }
            9 | 10 if !self.in_loop => {
                let n = if self.rng.below(2) == 0 {
                    (1 + self.rng.below(3)).to_string()
                } else {
                    format!("({} & 3)", self.int(1))
                };
                self.line(&format!("for 0..{n} {{"));
                self.in_loop = true;
                self.block(2);
                if self.rng.below(2) == 0 {
                    let c = self.cond(1);
                    let exit = self.rng.pick(&["break", "break", "return"]);
                    self.depth += 1;
                    self.line(&format!("if {c} {{ {exit} }}"));
                    self.depth -= 1;
                }
                self.in_loop = false;
                self.line("}");
            }
            11 => {
                let c = self.cond(1);
                self.line(&format!("ensure {c} else {{ return }}"));
            }
            _ => {
                let c = self.cond(1);
                self.line(&format!("assert_eq({c}, true)"));
            }
        }
    }
}

fn program(rng: &mut Rng) -> String {
    let mut g = Gen {
        rng,
        out: String::new(),
        depth: 0,
        in_loop: false,
    };
    for _ in 0..7 {
        g.stmt();
    }
    let last = g.int(2);
    g.line(&format!("assert_eq({last}, x)"));
    format!(
        "S = {{\n    u: i64\n    v: i64\n\n    bump(@self, n: i64) {{\n        self.u += n\n        if self.u > 9 {{ self.v = n }}\n    }}\n}}\n\n\
         pick(m: i64, n: i64) : i64 {{\n    if m < n {{ return m - 1 }}\n    n\n}}\n\n\
         apply(f: _, m: i64, n: i64) : i64 {{ f(m, n) }}\n\n\
         walk(items: _, n: i64) : i64 {{\n    k = 1\n    for c in items {{ k = k * 3 + n + index }}\n    k\n}}\n\n\
         #law(\"generated\")\ngenerated(a: i64, b: i64, p: bool) {{\n    x = a\n    y = 1\n    z = b\n    t = [a, 5, b, -1]\n    s = S{{u: b, v: 2}}\n    m = {{k: a, q: 3}}\n    w = [0.0; 2]\n    w[0] = 1.5\n    w[1] = 2.5\n{}}}\n",
        g.out
    )
}

/// What the obligations say one concrete run does.
fn predict(run: &super_frontend::verify::SymRun, bank: &Bank, m: &Model) -> Option<RunOutcome> {
    let mut asserts = 0;
    for o in &run.obligations {
        if bank.eval(o.path, m) == 0 {
            continue;
        }
        match (&o.panic, bank.eval(o.claim, m) == 1) {
            (None, true) => asserts += 1,
            (Some(_), true) => {}
            (None, false) => {
                return Some(RunOutcome::AssertFailed {
                    detail: String::new(),
                });
            }
            (Some(_), false) => {
                return Some(RunOutcome::Panicked {
                    detail: String::new(),
                });
            }
        }
    }
    run.stuck
        .is_none()
        .then_some(RunOutcome::Completed { asserts })
}

fn env(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(default)
}

/// Compare one generated program. Returns whether symbolic execution covered
/// every path, and how many runs completed, failed an assertion and panicked.
fn compare(seed: u64) -> (bool, [usize; 3]) {
    let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let src = program(&mut rng);
    let r = analyze(&SourceFile::new("gen.sr", &src));
    assert!(!r.diagnostics.has_errors(), "{:?}\n{src}", r.diagnostics);
    let item = r
        .module
        .items
        .iter()
        .position(|i| matches!(i, Item::Function(f) if f.is_law()))
        .unwrap();
    let exec = VmLawExecutor::new(&r.module, &r.typed, &r.interner, ".", None).unwrap();
    let mut bank = Bank::new(64);
    let inputs = [
        SymInput::Int(bank.var()),
        SymInput::Int(bank.var()),
        SymInput::Bool(bank.bool_var()),
    ];
    let yes = bank.boolean(true);
    let deadline = Instant::now() + Duration::from_secs(10);
    let run = exec.symbolic(item, &inputs, yes, &mut bank, Explore::Paths, deadline);
    let mut kinds = [0; 3];
    exec.with_session(item, Instant::now() + Duration::from_secs(60), &mut |s| {
        for _ in 0..60 {
            let (a, b, p) = (rng.int(), rng.int(), rng.below(2) == 1);
            let real = s.run(&[LawValue::Int(a), LawValue::Int(b), LawValue::Bool(p)]);
            let model = Model {
                bv: vec![a as u64, b as u64],
                bools: vec![p],
            };
            let Some(predicted) = predict(&run, &bank, &model) else {
                continue;
            };
            let (kind, same) = match (&predicted, &real) {
                (RunOutcome::Completed { asserts: x }, RunOutcome::Completed { asserts: y }) => {
                    (0, x == y)
                }
                (RunOutcome::AssertFailed { .. }, RunOutcome::AssertFailed { .. }) => (1, true),
                (RunOutcome::Panicked { .. }, RunOutcome::Panicked { .. }) => (2, true),
                _ => (0, false),
            };
            kinds[kind] += 1;
            assert!(
                same,
                "seed {seed}, a={a} b={b} p={p}\npredicted {predicted:?}\nVM        {real:?}\n{src}"
            );
        }
    })
    .unwrap();
    if env("SUPER_VERIFY_DIFF_TRACE", 0) == 1 {
        eprintln!("seed {seed}: {:?}", run.stuck);
    }
    (run.stuck.is_none(), kinds)
}

/// `SUPER_VERIFY_DIFF_PROGRAMS` and `SUPER_VERIFY_DIFF_SEED` widen the search.
#[test]
fn symbolic_execution_agrees_with_the_vm() {
    let programs = env("SUPER_VERIFY_DIFF_PROGRAMS", 80);
    let first = env("SUPER_VERIFY_DIFF_SEED", 1);
    let next = AtomicU64::new(first);
    let worker = || {
        let mut mine = Vec::new();
        loop {
            let seed = next.fetch_add(1, Ordering::Relaxed);
            if seed >= first + programs {
                return mine;
            }
            mine.push(compare(seed));
        }
    };
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
    let results: Vec<(bool, [usize; 3])> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..threads).map(|_| scope.spawn(worker)).collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
            .collect()
    });
    let complete = results.iter().filter(|r| r.0).count() as u64;
    let kinds = results.iter().fold([0; 3], |mut acc, r| {
        for (a, k) in acc.iter_mut().zip(r.1) {
            *a += k;
        }
        acc
    });
    eprintln!("{complete} of {programs} covered; completed/failed/panicked: {kinds:?}");
    // The comparison means nothing if the interpreter mostly gave up or the
    // programs all end the same way.
    assert!(complete * 10 >= programs * 8, "{complete} of {programs}");
    assert!(
        kinds.iter().all(|k| *k as u64 > programs),
        "completed/failed/panicked: {kinds:?}"
    );
}

/// `x`: 2^63 - 3, `y`: -2^63, `z`: 2^62. As whole numbers the parts are near 2^126, and this law
/// was once proved because they were not counted that far.
#[test]
fn a_false_law_about_the_largest_numbers_is_not_proved() {
    let report = verify(
        r#"
#law("wrong")
wrong(x: i64, y: i64, z: i64) {
    if x >= 9223372036854775787 && y <= -9223372036854775788 {
        if z >= 4611686018427387904 && z <= 4611686018427387924 {
            #assert((x << 63) - y * 9223372036854775807 + (z << 63) != 0)
        }
    }
}
"#,
    );
    let law = report.results.iter().find(|r| r.name == "wrong").unwrap();
    assert_eq!(law.outcome, Outcome::Falsified, "{}", law.message);
}
