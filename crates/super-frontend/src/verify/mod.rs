//! Law & proof verification (`#law`, `#proof`, `super verify`).
//!
//! Every law ends in exactly one [`Outcome`], and the outcome says what was
//! established, not how hard the verifier tried:
//!
//! * `proved`: holds for all inputs. The law's bytecode was executed
//!   symbolically and every assertion follows from its path, by rewriting or by
//!   a SAT refutation of the negation.
//! * `checked`: a law without parameters, established by running it.
//! * `bounded`: holds for all inputs up to a stated size, by the solver or by running each of
//!   them, and on samples beyond that.
//! * `tested`: held on every sampled input that met its preconditions.
//! * `falsified`: a concrete run violates it.
//! * `unproved`: none of the above. Code that cannot be executed, assertions
//!   that are never reached, and preconditions nothing satisfies all end here.
//!
//! This crate decides what has to be shown. Running code, concretely or
//! symbolically, is the job of the [`LawExecutor`] in [`VerifyOptions`].
//!
//! `#law` / `#proof` items never reach C23, the JIT, or shipped bytecode.

mod algebra;
mod blast;
mod bv;
mod canon;
mod exec;
mod facts;
mod fingerprint;
mod float;
mod hash;
mod parts;
mod sample;
mod sat;
mod small;
mod words;

pub use blast::{Decision, Session, decide};
pub use bv::{Bank, Model, Term, Witness};
pub use exec::{
    Explore, LawExecutor, LawSession, LawValue, Obligation, RunOutcome, SymInput, SymRun,
};
pub use hash::{HashMap as TermMap, HashSet as TermSet};
pub use parts::{Parts, conjuncts};
pub use sat::Limits;
pub use words::Words;

use crate::ast::{Function, Item, Module, TypeExpr};
use canon::{Canon, canon};
use fingerprint::{definitions, law_fingerprint};
use sample::{Sampler, Shape, shrink};
use small::{Small, combinations};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use super_core::{
    DiagnosticKind, Diagnostics, Interner, SourceFile, Span,
    err::{E0502, E0503},
};

pub const DEFAULT_VERIFY_TIMEOUT_MS: u64 = 10_000;

/// Runs that must meet a law's preconditions before testing stops.
const WANTED_SAMPLES: usize = 256;
/// Runs after which testing stops even if most missed the preconditions.
const MAX_SAMPLES: usize = 8192;
/// Inputs of the first small domain that is run as a whole, and of the last.
const FIRST_RUNS: u64 = 2_000;
const MOST_RUNS: u64 = 1_000_000;
/// Below this many satisfying runs, running out of time is not a test result.
const MIN_SAMPLES: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SolverKind {
    Auto,
    Smt,
    Comptime,
    Fuzz,
}

impl SolverKind {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "smt" | "bitvector" | "bv" => Ok(Self::Smt),
            "comptime" | "rewrite" | "eq" => Ok(Self::Comptime),
            "fuzz" | "property" | "pbt" => Ok(Self::Fuzz),
            other => Err(format!(
                "unknown solver `{other}` (expected auto, smt, comptime, fuzz)"
            )),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Smt => "smt",
            Self::Comptime => "comptime",
            Self::Fuzz => "fuzz",
        }
    }
}

#[derive(Clone)]
pub struct VerifyOptions {
    pub locked_laws: bool,
    pub solver: SolverKind,
    /// Time budget per law, for all tiers together.
    pub timeout_ms: u64,
    /// How many laws are decided at the same time.
    pub jobs: usize,
    pub pod_root: Option<PathBuf>,
    pub law_lock: BTreeMap<String, String>,
    /// When set, discharge structural LAW-BENCH-001 over this `benchmarks/` tree.
    pub bench_root: Option<PathBuf>,
    /// Fail laws that were only `tested`.
    pub require_proved: bool,
    /// Runs the laws. Without one, every law is `unproved`.
    pub executor: Option<Arc<dyn LawExecutor>>,
    /// Source text by module file index (`ProjectAnalyze::sources`), used to
    /// quote goals and to find the helpers in a law's own file.
    pub sources: Arc<HashMap<u32, SourceFile>>,
}

impl std::fmt::Debug for VerifyOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VerifyOptions")
            .field("locked_laws", &self.locked_laws)
            .field("solver", &self.solver)
            .field("timeout_ms", &self.timeout_ms)
            .field("jobs", &self.jobs)
            .field("pod_root", &self.pod_root)
            .field("bench_root", &self.bench_root)
            .field("require_proved", &self.require_proved)
            .field("executor", &self.executor.is_some())
            .finish_non_exhaustive()
    }
}

impl Default for VerifyOptions {
    fn default() -> Self {
        Self {
            locked_laws: false,
            solver: SolverKind::Auto,
            timeout_ms: DEFAULT_VERIFY_TIMEOUT_MS,
            jobs: 1,
            pod_root: None,
            law_lock: BTreeMap::new(),
            bench_root: None,
            require_proved: false,
            executor: None,
            sources: Arc::default(),
        }
    }
}

/// What was established about a law.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Outcome {
    /// Holds for all inputs.
    Proved,
    /// Has no inputs, and held when executed.
    Checked,
    /// Holds for all inputs up to a stated size, and on sampled inputs beyond that. The solver
    /// decided it for arrays and (ASCII) texts up to a length, or the law was run on every input
    /// of a small domain.
    Bounded,
    /// Held on the sampled inputs. Other inputs were not examined.
    Tested,
    /// Violated by a concrete run.
    Falsified,
    /// Nothing was established.
    #[default]
    Unproved,
}

impl Outcome {
    pub const ALL: [Self; 6] = [
        Self::Proved,
        Self::Checked,
        Self::Bounded,
        Self::Tested,
        Self::Falsified,
        Self::Unproved,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Proved => "proved",
            Self::Checked => "checked",
            Self::Bounded => "bounded",
            Self::Tested => "tested",
            Self::Falsified => "falsified",
            Self::Unproved => "unproved",
        }
    }

    /// Whether a law with this outcome passes by default.
    pub fn is_pass(self) -> bool {
        self.is_exhaustive() || matches!(self, Self::Bounded | Self::Tested)
    }

    /// Whether every input was covered, as `--require-proved` demands.
    pub fn is_exhaustive(self) -> bool {
        matches!(self, Self::Proved | Self::Checked)
    }
}

/// Which machinery produced an outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DischargeTier {
    /// Bit-blasting and SAT search.
    Smt,
    /// Term rewriting alone.
    Comptime,
    /// Concrete runs on sampled inputs.
    Fuzz,
    /// A concrete run for each input of a small domain.
    Exhaustive,
    /// One concrete run of a law without parameters.
    Exec,
    /// Filesystem / suite-integrity laws (e.g. LAW-BENCH-001) discharged by the
    /// verify engine itself — not by Super `#assert` bodies.
    Structural,
}

impl DischargeTier {
    pub fn name(self) -> &'static str {
        match self {
            Self::Smt => "smt",
            Self::Comptime => "comptime",
            Self::Fuzz => "fuzz",
            Self::Exhaustive => "exhaustive",
            Self::Exec => "exec",
            Self::Structural => "structural",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Counterexample {
    pub bindings: BTreeMap<String, String>,
}

/// What a law is sampled on.
struct Sampled<'a> {
    /// Name and shape of each parameter.
    shapes: &'a [(String, Shape)],
    sampler: Sampler,
}

/// How many concrete runs a `tested` law had.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Samples {
    pub run: usize,
    /// Runs that met the preconditions and reached an assertion.
    pub satisfied: usize,
}

#[derive(Clone, Debug, Default)]
pub struct LawResult {
    pub name: String,
    pub description: String,
    pub span: Span,
    pub outcome: Outcome,
    /// `outcome.is_pass()`, kept as a field for report consumers.
    pub passed: bool,
    pub tier: Option<DischargeTier>,
    pub message: String,
    pub counterexample: Option<Counterexample>,
    pub code: Option<&'static str>,
    pub body_hash: String,
    pub samples: Option<Samples>,
    /// Lemmas proved by the law's `#proof` items and assumed while discharging it.
    pub lemmas: usize,
    /// For `unproved`: the assertion left open and what was known there.
    pub open_goal: Option<String>,
    /// The failure would remain with a larger time budget and a complete host.
    pub definite: bool,
    /// `#never_panics`: some inputs that pass are not enough.
    pub needs_all: bool,
}

impl LawResult {
    /// With every name as the source spells it.
    fn in_plain_names(mut self) -> Self {
        let plain = |text: &str| super_core::names::plain(text).into_owned();
        (self.name, self.message) = (plain(&self.name), plain(&self.message));
        self.open_goal = self.open_goal.as_deref().map(plain);
        if let Some(found) = &mut self.counterexample {
            let bindings = std::mem::take(&mut found.bindings).into_iter();
            found.bindings = bindings
                .map(|(name, value)| (plain(&name), plain(&value)))
                .collect();
        }
        self
    }
}

#[derive(Clone, Debug, Default)]
pub struct VerifyReport {
    pub results: Vec<LawResult>,
    pub proofs_seen: usize,
    pub laws_seen: usize,
    pub new_lock: BTreeMap<String, String>,
    pub require_proved: bool,
}

impl VerifyReport {
    fn accepts(&self, r: &LawResult) -> bool {
        r.passed && self.refusal(r).is_none()
    }

    /// Why a law that passed is not enough here.
    pub fn refusal(&self, r: &LawResult) -> Option<&'static str> {
        if !r.passed || r.outcome.is_exhaustive() {
            None
        } else if self.require_proved {
            Some("--require-proved")
        } else if r.needs_all && r.outcome == Outcome::Tested {
            Some("#never_panics")
        } else {
            None
        }
    }

    pub fn passed(&self) -> bool {
        self.results.iter().all(|r| self.accepts(r))
    }

    pub fn failed_count(&self) -> usize {
        self.results.iter().filter(|r| !self.accepts(r)).count()
    }

    pub fn count(&self, outcome: Outcome) -> usize {
        self.results.iter().filter(|r| r.outcome == outcome).count()
    }

    /// `3 proved, 1 checked, 1 bounded, 2 tested, 0 falsified, 0 unproved`
    pub fn tally(&self) -> String {
        Outcome::ALL
            .map(|o| format!("{} {}", self.count(o), o.name()))
            .join(", ")
    }

    pub fn to_json(&self) -> String {
        let mut laws = Vec::new();
        for r in &self.results {
            let mut obj = format!(
                "\"name\":{},\"description\":{},\"outcome\":{},\"passed\":{},\"message\":{},\"body_hash\":{}",
                json_str(&r.name),
                json_str(&r.description),
                json_str(r.outcome.name()),
                self.accepts(r),
                json_str(&r.message),
                json_str(&r.body_hash),
            );
            if let Some(tier) = r.tier {
                obj.push_str(&format!(",\"tier\":{}", json_str(tier.name())));
            }
            if let Some(code) = r.code {
                obj.push_str(&format!(",\"code\":{}", json_str(code)));
            }
            if let Some(s) = r.samples {
                obj.push_str(&format!(
                    ",\"samples\":{{\"run\":{},\"satisfied\":{}}}",
                    s.run, s.satisfied
                ));
            }
            if r.lemmas > 0 {
                obj.push_str(&format!(",\"lemmas\":{}", r.lemmas));
            }
            if let Some(goal) = &r.open_goal {
                obj.push_str(&format!(",\"open_goal\":{}", json_str(goal)));
            }
            if let Some(cex) = &r.counterexample {
                let binds = cex
                    .bindings
                    .iter()
                    .map(|(k, v)| format!("{}:{}", json_str(k), json_str(v)))
                    .collect::<Vec<_>>()
                    .join(",");
                obj.push_str(&format!(",\"counterexample\":{{{binds}}}"));
            }
            laws.push(format!("{{{obj}}}"));
        }
        let counts = Outcome::ALL
            .map(|o| format!("\"{}\":{}", o.name(), self.count(o)))
            .join(",");
        format!(
            "{{\"passed\":{},\"laws_seen\":{},\"proofs_seen\":{},{counts},\"failed\":{},\"laws\":[{}]}}",
            self.passed(),
            self.laws_seen,
            self.proofs_seen,
            self.failed_count(),
            laws.join(",")
        )
    }
}

fn json_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn collect_verify_items<'a>(
    module: &'a Module,
    _interner: &Interner,
) -> (Vec<&'a Function>, Vec<&'a Function>) {
    let mut laws = Vec::new();
    let mut proofs = Vec::new();
    for item in &module.items {
        let Item::Function(f) = item else { continue };
        if f.is_law() {
            laws.push(f);
        } else if f.is_proof() {
            proofs.push(f);
        }
    }
    (laws, proofs)
}

/// True when `path` has the laws or proofs of another file (`*.law.sr` / `*.proof.sr`).
pub fn is_verify_sidecar(path: &Path) -> bool {
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
    name.ends_with(".law.sr") || name.ends_with(".proof.sr")
}

/// The module names a companion can belong to: `ledger.law.sr` to `ledger`, and
/// `ledger.topic.law.sr` to `ledger.topic` or else `ledger`.
fn sidecar_stems(name: &str) -> impl Iterator<Item = &str> {
    let stem = name
        .strip_suffix(".law.sr")
        .or_else(|| name.strip_suffix(".proof.sr"));
    let module = stem.and_then(|stem| stem.rsplit_once('.')).map(|(m, _)| m);
    stem.into_iter().chain(module)
}

/// Resolve the primary module that a law/proof sidecar should be analyzed with.
///
/// Order: sibling `stem.sr` (`ledger.law.sr` or `ledger.topic.law.sr` → `ledger.sr`) →
/// Pod entry (`src/main.sr` / `src/lib.sr` / …) → none (analyze sidecar alone).
pub fn resolve_sidecar_primary(sidecar: &Path) -> Option<PathBuf> {
    if !is_verify_sidecar(sidecar) {
        return None;
    }
    let name = sidecar.file_name()?.to_str()?;
    let parent = sidecar.parent()?;
    for stem in sidecar_stems(name) {
        let sibling = parent.join(format!("{stem}.sr"));
        if sibling.is_file() {
            return Some(sibling);
        }
    }
    // Walk up for Pod.toml and use the package entry.
    let mut cur = parent.to_path_buf();
    loop {
        if cur.join("Pod.toml").is_file() {
            for rel in [
                "src/main.sr",
                "src/lib.sr",
                "src/macros.sr",
                "main.sr",
                "lib.sr",
            ] {
                let p = cur.join(rel);
                if p.is_file() {
                    return Some(p);
                }
            }
            break;
        }
        if !cur.pop() {
            break;
        }
    }
    None
}

pub fn discover_law_proof_files(module_path: &Path, pod_root: Option<&Path>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(stem) = module_path.file_stem().and_then(|s| s.to_str()) {
        let base = stem.strip_suffix(".law").unwrap_or(stem);
        let base = base.strip_suffix(".proof").unwrap_or(base);
        if let Some(parent) = module_path.parent() {
            for entry in std::fs::read_dir(parent).into_iter().flatten().flatten() {
                let p = entry.path();
                let name = entry.file_name();
                let name = name.to_str().unwrap_or("");
                // `a.b.law.sr` belongs to `a.b.sr` when there is one.
                let owner = sidecar_stems(name)
                    .find(|stem| *stem == base || parent.join(format!("{stem}.sr")).is_file());
                if owner == Some(base) && p != module_path && p.is_file() {
                    out.push(p);
                }
            }
        }
    }
    if let Some(root) = pod_root {
        for dir in ["laws", "src"] {
            let dir_path = root.join(dir);
            if !dir_path.is_dir() {
                continue;
            }
            if let Ok(rd) = std::fs::read_dir(&dir_path) {
                for entry in rd.flatten() {
                    let p = entry.path();
                    let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
                    if (name.ends_with(".law.sr") || name.ends_with(".proof.sr"))
                        && p.is_file()
                        && !out.contains(&p)
                    {
                        out.push(p);
                    }
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

pub fn parse_laws_lock(text: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let k = k.trim().trim_matches('"');
        let v = v.trim().trim_matches('"');
        if !k.is_empty() && !v.is_empty() {
            map.insert(k.to_string(), v.to_string());
        }
    }
    map
}

pub fn format_laws_lock(lock: &BTreeMap<String, String>) -> String {
    let mut out = String::from(
        "# Super laws.lock — content hashes of #law bodies\n# Generated by `super verify`.\n\n[laws]\n",
    );
    for (k, v) in lock {
        out.push_str(&format!("{k} = {v:?}\n"));
    }
    out
}

/// Why a `#proof` was rejected.
struct ProofError {
    why: String,
    /// See [`LawResult::definite`].
    definite: bool,
}

impl ProofError {
    fn wrong(why: impl Into<String>) -> Self {
        Self {
            why: why.into(),
            definite: true,
        }
    }

    fn open(why: impl Into<String>) -> Self {
        Self {
            why: why.into(),
            definite: false,
        }
    }
}

/// A verify-only function and its place in the module.
#[derive(Clone, Copy)]
struct Subject<'a> {
    item: usize,
    f: &'a Function,
}

pub fn verify_module(
    module: &Module,
    interner: &Interner,
    diagnostics: &mut Diagnostics,
    opts: &VerifyOptions,
) -> VerifyReport {
    let mut laws = Vec::new();
    let mut proofs = Vec::new();
    for (item, it) in module.items.iter().enumerate() {
        let Item::Function(f) = it else { continue };
        if f.is_law() {
            laws.push(Subject { item, f });
        } else if f.is_proof() {
            proofs.push(Subject { item, f });
        }
    }
    let mut report = VerifyReport {
        proofs_seen: proofs.len(),
        laws_seen: laws.len(),
        require_proved: opts.require_proved,
        ..VerifyReport::default()
    };
    let engine = Engine {
        module,
        interner,
        opts,
    };

    let decide = |law: &Subject<'_>| {
        let own: Vec<Subject<'_>> = proofs
            .iter()
            .filter(|p| p.f.proof_target() == Some(law.f.name))
            .copied()
            .collect();
        engine.law(*law, &own)
    };
    // First those that may run side by side, then the others one by one.
    let is_alone = |law: &Subject<'_>| {
        let mut own = proofs
            .iter()
            .filter(|p| p.f.proof_target() == Some(law.f.name));
        let executor = opts.executor.as_ref();
        executor.is_some_and(|all| all.is_alone(law.item) || own.any(|p| all.is_alone(p.item)))
    };
    let (alone, beside): (Vec<_>, Vec<_>) = (0..laws.len()).partition(|at| is_alone(&laws[*at]));
    let decide_at = |at: &usize| (*at, decide(&laws[*at]));
    let mut results = in_parallel(opts.jobs, &beside, decide_at);
    results.extend(in_parallel(1, &alone, decide_at));
    results.sort_by_key(|(at, _)| *at);
    for (_, result) in results {
        report
            .new_lock
            .insert(result.name.clone(), result.body_hash.clone());
        report.results.push(result.in_plain_names());
    }

    for p in &proofs {
        let Some(target) = p.f.proof_target() else {
            continue;
        };
        if laws.iter().any(|l| l.f.name == target) {
            continue;
        }
        let (name, target) = (interner.resolve(p.f.name), interner.resolve(target));
        report.results.push(LawResult {
            name: name.to_owned(),
            description: format!("proof of `{target}`"),
            span: p.f.span,
            message: format!("proof `{name}` references unknown law `{target}`"),
            code: Some(E0503),
            definite: true,
            ..LawResult::default()
        });
    }

    for r in &report.results {
        if !r.passed {
            diagnostics.error_code(
                DiagnosticKind::Other,
                r.span,
                r.code.unwrap_or(E0503),
                r.message.clone(),
            );
        }
    }

    // Structural laws (cannot be expressed as Super `#law` bodies): LAW-BENCH-001/002.
    let bench_root = opts.bench_root.clone().or_else(|| {
        opts.pod_root
            .as_ref()
            .and_then(|r| crate::bench_purity::find_benchmarks_root(Some(r)))
    });
    if let Some(bench_root) = bench_root {
        let mut structural = vec![crate::bench_purity::prove_law_bench_001(&bench_root).1];
        if let Some(workspace) = crate::bench_purity::find_workspace_root(Some(&bench_root)) {
            structural.push(crate::bench_purity::prove_law_bench_002(&workspace).1);
        }
        for result in structural {
            report.laws_seen += 1;
            report.proofs_seen += 1; // structural proof object (scan + gate evidence)
            if !result.passed {
                diagnostics.error_code(
                    DiagnosticKind::Other,
                    result.span,
                    result.code.unwrap_or(super_core::err::E0504),
                    result.message.clone(),
                );
            }
            // Not a law of this Pod: it stays out of its lock file.
            report.results.push(result);
        }
    }

    report
}

/// How many laws a command decides at the same time. They have a time limit, so they do not compete
/// for the processors, and each may need a gigabyte.
pub fn law_jobs() -> usize {
    let processors = std::thread::available_parallelism().map_or(1, Into::into);
    (processors / 2).clamp(1, 8)
}

/// `f` of every item, in the order of the items, with up to `jobs` threads.
fn in_parallel<T: Sync, R: Send>(jobs: usize, items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    /// Laws recurse, so each gets more room than a thread or a program has by itself.
    const STACK: usize = 64 << 20;
    let next = AtomicUsize::new(0);
    let done = Mutex::new(Vec::with_capacity(items.len()));
    let work = || {
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            let Some(item) = items.get(i) else { break };
            let result = f(item);
            done.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((i, result));
        }
    };
    std::thread::scope(|scope| {
        for n in 0..jobs.max(1).min(items.len()) {
            let worker = std::thread::Builder::new().stack_size(STACK);
            if worker.spawn_scoped(scope, work).is_err() {
                // The others do the rest. If there are none, this thread does.
                if n == 0 {
                    work();
                }
                break;
            }
        }
    });
    let mut done = done.into_inner().unwrap_or_else(PoisonError::into_inner);
    done.sort_by_key(|(i, _)| *i);
    done.into_iter().map(|(_, result)| result).collect()
}

/// The symbolic tier's verdict on one law or proof body.
enum Verdict {
    /// Every obligation holds on every path. `rewriting` if no search was needed.
    /// `reached` if an input that gets to an assertion is known, too.
    Holds { rewriting: bool, reached: bool },
    /// Nothing satisfies the conditions in front of the assertions.
    Vacuous,
    /// This model violates an obligation, according to the encoding.
    Violated(Model),
    /// No assertion was reached.
    Silent,
    /// Undecided: the reason, and the assertion site it concerns if known.
    Open { reason: String, site: Option<usize> },
}

/// What is known about a law for arrays of limited length.
#[derive(Default)]
struct Bounded {
    /// It holds for all arrays and texts up to this length, and some of them reach an assertion.
    longest: Option<usize>,
    /// The length at which the attempt ended early, and why.
    stopped: Option<(usize, String)>,
}

/// Longest arrays and texts a law is examined with completely. Most mistakes show with few
/// elements, and the work grows quickly with every one more.
const MAX_BOUND: usize = 4;
const UNREACHED: &str = "could not establish that any input reaches an assertion";
/// Below this, too little was covered to be worth a claim.
const MIN_BOUND: usize = 2;
/// Arrays and texts beyond this give too many combinations of lengths.
const MAX_SIZED_PARTS: usize = 3;

/// Bitvector variables shared between a law and its proofs, by parameter name.
type Inputs = BTreeMap<String, (Shape, SymInput)>;

struct Engine<'a> {
    module: &'a Module,
    interner: &'a Interner,
    opts: &'a VerifyOptions,
}

impl Engine<'_> {
    fn text(&self, s: super_core::SymId) -> String {
        self.interner.resolve(s).to_owned()
    }

    /// What `laws.lock` remembers of a law.
    fn fingerprint(&self, law: &Function) -> String {
        let file = law.span.file_index();
        let Some(source) = self.opts.sources.get(&file) else {
            return String::new();
        };
        let name = self.interner.resolve(law.name);
        let attrs = law.attrs.iter().map(|attr| attr.span);
        let from = (attrs.filter(|span| span.file_index() == file))
            .map(|span| span.lo.0)
            .fold(law.span.lo.0, u32::min) as usize;
        // No name that somebody writes has a dot.
        let end = (!name.contains('.')).then(|| (law.span.hi.0 as usize).saturating_sub(from));
        // Definitions in a file that exists only to state laws are part of what they say.
        let sidecar = is_verify_sidecar(Path::new(&source.path));
        let helpers = if sidecar {
            definitions(&source.text)
        } else {
            Vec::new()
        };
        let law = source.text.get(from..).unwrap_or_default();
        law_fingerprint(law, end.map(|end| end.min(law.len())), &helpers)
    }

    fn law(&self, law: Subject<'_>, proofs: &[Subject<'_>]) -> LawResult {
        let text = canon(law.f, self.interner);
        let name = self.text(law.f.name);
        let mut result = LawResult {
            description: law
                .f
                .law_description()
                .map(|d| self.text(d))
                .unwrap_or_default(),
            span: law.f.span,
            needs_all: (law.f.attrs.iter())
                .any(|attr| self.text(attr.raw) == crate::contracts::NEVER_PANICS),
            body_hash: self.fingerprint(law.f),
            name: name.clone(),
            ..LawResult::default()
        };
        if self.opts.locked_laws {
            let mismatch = match self.opts.law_lock.get(&name) {
                None => Some(format!(
                    "law `{name}` is not present in laws.lock (locked-laws mode)"
                )),
                Some(expected) if *expected != result.body_hash => Some(format!(
                    "law `{name}`, or a helper it calls, changed under --locked-laws \
                     (hash {} ≠ laws.lock {expected})",
                    result.body_hash
                )),
                Some(_) => None,
            };
            if let Some(message) = mismatch {
                result.message = message;
                result.code = Some(E0503);
                return result;
            }
        }
        let deadline = Instant::now() + Duration::from_millis(self.opts.timeout_ms);
        self.discharge(law, proofs, &text, deadline, &mut result);
        result.passed = result.outcome.is_pass();
        if !result.passed && result.code.is_none() {
            result.code = Some(match result.outcome {
                Outcome::Falsified => E0502,
                _ => E0503,
            });
        }
        result
    }

    /// Fill in the outcome of one law.
    fn discharge(
        &self,
        law: Subject<'_>,
        proofs: &[Subject<'_>],
        text: &Canon,
        deadline: Instant,
        out: &mut LawResult,
    ) {
        let name = out.name.clone();
        let Some(executor) = self.opts.executor.as_deref() else {
            out.message = format!("law `{name}` was not run: no executor is available here");
            return;
        };
        let start = Instant::now();
        let budget = deadline.saturating_duration_since(start);
        // Leave testing a share of the budget when the solver gets stuck.
        let symbolic_deadline = start + budget.mul_f64(0.6);

        let mut bank = Bank::new(64);
        let mut inputs = Inputs::new();
        let shapes = match self.declare(law.f, &mut inputs, &mut bank) {
            Ok(shapes) => shapes,
            Err(e) => {
                out.message = format!("law `{name}` has no valid discharge (E0503): {e}");
                out.open_goal = self.open_goal(law.f, None);
                return;
            }
        };

        // Lemmas first. Each is proved for all values of its own parameters, so
        // assuming them cannot make a false law provable.
        let mut lemmas = bank.boolean(true);
        for proof in proofs {
            match self.proof(
                executor,
                *proof,
                &mut inputs,
                &mut bank,
                lemmas,
                symbolic_deadline,
            ) {
                Ok((facts, count)) => {
                    lemmas = bank.and(lemmas, facts);
                    out.lemmas += count;
                }
                Err(e) => {
                    let proof = self.interner.resolve(proof.f.name);
                    out.message =
                        format!("proof `{proof}` of law `{name}` fails (E0503): {}", e.why);
                    out.definite = e.definite;
                    return;
                }
            }
        }

        let solver = self.opts.solver;
        let closed = shapes.is_empty();
        let mut why = String::new();
        let mut site = None;
        if solver != SolverKind::Fuzz && !(closed && solver == SolverKind::Auto) {
            // Lists and texts of unknown length rarely have a proof for all of them. Then the time
            // is better spent on the bounded ones.
            let verdict = if solver == SolverKind::Auto && has_sizes(&shapes) {
                let deadline = share(symbolic_deadline, 0.25);
                self.prove(
                    executor,
                    law,
                    &inputs,
                    &mut bank,
                    lemmas,
                    Explore::Proof,
                    deadline,
                )
            } else {
                self.prove_fully(executor, law, &inputs, &mut bank, lemmas, symbolic_deadline)
            };
            match verdict {
                // Nobody has seen an input that reaches an assertion yet.
                Verdict::Holds { reached: false, .. }
                    if !self.reaches(executor, law, &shapes, deadline) =>
                {
                    why = UNREACHED.into();
                }
                Verdict::Holds { rewriting, .. } => {
                    out.outcome = Outcome::Proved;
                    out.tier = Some(if rewriting {
                        DischargeTier::Comptime
                    } else {
                        DischargeTier::Smt
                    });
                    out.message = if rewriting {
                        "holds for all inputs, by rewriting".into()
                    } else {
                        "holds for all inputs: the negation is unsatisfiable".into()
                    };
                    return;
                }
                Verdict::Vacuous => {
                    out.message = format!(
                        "law `{name}` is vacuous (E0503): no input satisfies its preconditions"
                    );
                    out.open_goal = self.open_goal(law.f, None);
                    return;
                }
                Verdict::Violated(model) => {
                    let args: Vec<LawValue> = shapes
                        .iter()
                        .map(|(p, s)| from_model(s, &inputs[p].1, &model, &bank))
                        .collect();
                    if self.replay(executor, law, &shapes, args, deadline, out) {
                        out.tier = Some(DischargeTier::Smt);
                        return;
                    }
                    why = "the solver's candidate counterexample did not reproduce".into();
                }
                Verdict::Silent => why = "it asserts nothing".into(),
                Verdict::Open { reason, site: at } => {
                    why = reason;
                    site = at;
                }
            }
        }
        let mut bound = None;
        if solver == SolverKind::Auto && has_sizes(&shapes) {
            match self.prove_bounded(
                executor,
                law,
                &shapes,
                &inputs,
                &mut bank,
                lemmas,
                symbolic_deadline,
            ) {
                Ok(b) => {
                    // More to the point than that a length is unknown.
                    if let Some((n, reason)) = b.stopped {
                        why = format!("at length {n}, {reason}");
                    }
                    bound = b.longest;
                }
                Err(args) => {
                    if self.replay(executor, law, &shapes, args, deadline, out) {
                        out.tier = Some(DischargeTier::Smt);
                        return;
                    }
                    why = "the solver's candidate counterexample did not reproduce".into();
                }
            }
        }
        if matches!(solver, SolverKind::Auto | SolverKind::Fuzz) {
            if closed {
                self.run_closed(executor, law, deadline, out);
            } else {
                let inputs = Sampled {
                    shapes: &shapes,
                    sampler: Sampler::new(&name, text),
                };
                let missed = self.test(executor, law, inputs, deadline, &why, out);
                // The solver has reached the assertions where no sample met the preconditions.
                let unmet = out.outcome == Outcome::Unproved && missed;
                if let Some(longest) = bound
                    && (out.outcome == Outcome::Tested || unmet)
                {
                    let beyond = match unmet {
                        true => "no sample met the preconditions",
                        false => &out.message,
                    };
                    out.message = format!(
                        "holds for all inputs with {}; beyond that, {beyond}",
                        sizes_text(&shapes, longest),
                    );
                    out.outcome = Outcome::Bounded;
                    out.tier = Some(DischargeTier::Smt);
                } else if solver == SolverKind::Auto && (out.outcome == Outcome::Tested || unmet) {
                    let deadline = deadline.min(Instant::now() + budget.mul_f64(0.35));
                    self.run_all_small(executor, law, &shapes, &text.strings, deadline, out);
                }
            }
        } else {
            out.message = format!(
                "law `{name}` is open under --solver {} (E0503): {why}",
                solver.name()
            );
        }
        if out.outcome == Outcome::Unproved {
            out.open_goal = self.open_goal(law.f, site);
        }
    }

    /// Whether some sample runs to its end and asserts something on the way.
    fn reaches(
        &self,
        executor: &dyn LawExecutor,
        law: Subject<'_>,
        shapes: &[(String, Shape)],
        deadline: Instant,
    ) -> bool {
        const MOST: u64 = 400;
        let text = canon(law.f, self.interner);
        let only: Vec<Shape> = shapes.iter().map(|(_, s)| s.clone()).collect();
        let mut sampler = Sampler::new(&self.text(law.f.name), &text);
        let mut found = false;
        // Small numbers first: a loop may take as many rounds as an input says.
        let small = Small::with(&only, &text.strings, MOST);
        let ran = executor.with_session(law.item, deadline, &mut |s| {
            let mut try_it = |args: &[LawValue]| {
                let outcome = s.run(args);
                found = matches!(outcome, RunOutcome::Completed { asserts } if asserts > 0);
                !found && violation(&outcome).is_none() && Instant::now() < deadline
            };
            let mut open = true;
            if let Some(small) = &small {
                let lists: Vec<Vec<LawValue>> = only.iter().map(|x| small.values(x)).collect();
                combinations(&lists, |args| {
                    open = try_it(args);
                    open
                });
            }
            for _ in 0..MAX_SAMPLES {
                if !open {
                    return;
                }
                open = try_it(&sampler.next(&only));
            }
        });
        ran.is_ok() && found
    }

    /// Shapes of a function's parameters, with symbolic inputs for the new ones.
    fn declare(
        &self,
        f: &Function,
        inputs: &mut Inputs,
        bank: &mut Bank,
    ) -> Result<Vec<(String, Shape)>, String> {
        let mut out = Vec::new();
        for p in &f.params {
            let name = self.text(p.name);
            let shape = Shape::of(&p.ty, self.module, self.interner)
                .map_err(|e| format!("parameter `{name}`: {e}"))?;
            match inputs.get(&name) {
                Some((known, _)) if *known != shape => {
                    return Err(format!(
                        "parameter `{name}` is declared `{}` here but `{}` by the law",
                        type_text(&p.ty, self.interner),
                        known.describe()
                    ));
                }
                Some(_) => {}
                None => {
                    let input = symbolic_input(&shape, &name, bank);
                    inputs.insert(name.clone(), (shape.clone(), input));
                }
            }
            out.push((name, shape));
        }
        Ok(out)
    }

    /// Prove every assertion in a `#proof` body. Returns them as facts about
    /// the shared variables, with their number.
    fn proof(
        &self,
        executor: &dyn LawExecutor,
        proof: Subject<'_>,
        inputs: &mut Inputs,
        bank: &mut Bank,
        lemmas: Term,
        deadline: Instant,
    ) -> Result<(Term, usize), ProofError> {
        let text = canon(proof.f, self.interner).text;
        if ["not yet implemented", "not implemented"]
            .iter()
            .any(|m| text.contains(&format!("String({m:?}")))
        {
            return Err(ProofError::wrong("it contains #todo/#unimplemented"));
        }
        let shapes = self
            .declare(proof.f, inputs, bank)
            .map_err(ProofError::wrong)?;
        if shapes.is_empty() {
            // Nothing to quantify over: running it once settles it, and there
            // is no variable for the law to use it with.
            let mut outcome = Err(ProofError::open("it did not run"));
            executor
                .with_session(proof.item, deadline, &mut |s| {
                    outcome = match s.run(&[]) {
                        RunOutcome::Completed { asserts: 0 } => {
                            Err(ProofError::wrong("it asserts nothing"))
                        }
                        RunOutcome::Completed { asserts } => Ok(asserts),
                        RunOutcome::AssertFailed { detail } => {
                            Err(ProofError::wrong(format!("a lemma is false: {detail}")))
                        }
                        RunOutcome::Panicked { detail } => {
                            Err(ProofError::wrong(format!("it panicked: {detail}")))
                        }
                        RunOutcome::Stuck { reason } => Err(ProofError::open(reason)),
                        RunOutcome::TimedOut => Err(ProofError::open("timed out")),
                    };
                })
                .map_err(ProofError::open)?;
            return outcome.map(|n| (bank.boolean(true), n));
        }
        let assume = self.preconditions(&shapes, inputs, bank);
        let args = symbolic_args(&shapes, inputs);
        let how = Explore::Paths;
        let (run, verdict) =
            self.explore(executor, proof, &args, assume, bank, how, lemmas, deadline);
        match verdict {
            Verdict::Holds { .. } => {}
            Verdict::Vacuous => {
                return Err(ProofError::wrong("no input satisfies its preconditions"));
            }
            Verdict::Violated(model) => {
                let mut result = LawResult::default();
                let args = shapes
                    .iter()
                    .map(|(p, s)| from_model(s, &inputs[p].1, &model, bank))
                    .collect();
                let deadline = deadline.max(Instant::now() + Duration::from_millis(200));
                if !self.replay(executor, proof, &shapes, args, deadline, &mut result) {
                    return Err(ProofError::open(
                        "a lemma is open: the solver's candidate counterexample did not reproduce",
                    ));
                }
                let bindings = result
                    .counterexample
                    .map(|c| c.bindings)
                    .unwrap_or_default();
                let shown = bindings
                    .iter()
                    .map(|(p, v)| format!("{p}={v}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(ProofError::wrong(format!("a lemma is false for {shown}")));
            }
            Verdict::Silent => return Err(ProofError::wrong("it asserts nothing")),
            Verdict::Open { reason, .. } => {
                return Err(ProofError::open(format!("a lemma is open: {reason}")));
            }
        }
        let mut facts = bank.boolean(true);
        let mut count = 0;
        for o in run.obligations.iter().filter(|o| o.panic.is_none()) {
            let fact = bank.implies(o.path, o.claim);
            facts = bank.and(facts, fact);
            count += 1;
        }
        Ok((facts, run.sites.max(1).min(count)))
    }

    /// Conditions the declared types put on the inputs.
    fn preconditions(&self, shapes: &[(String, Shape)], inputs: &Inputs, bank: &mut Bank) -> Term {
        let mut all = bank.boolean(true);
        for (name, shape) in shapes {
            let t = in_range(shape, &inputs[name].1, bank);
            all = bank.and(all, t);
        }
        all
    }

    #[expect(clippy::too_many_arguments)]
    fn prove(
        &self,
        executor: &dyn LawExecutor,
        law: Subject<'_>,
        inputs: &Inputs,
        bank: &mut Bank,
        lemmas: Term,
        how: Explore,
        deadline: Instant,
    ) -> Verdict {
        let shapes: Vec<(String, Shape)> = law
            .f
            .params
            .iter()
            .map(|p| self.text(p.name))
            .map(|n| (n.clone(), inputs[&n].0.clone()))
            .collect();
        let assume = self.preconditions(&shapes, inputs, bank);
        let args = symbolic_args(&shapes, inputs);
        self.explore(executor, law, &args, assume, bank, how, lemmas, deadline)
            .1
    }

    /// Run the subject for `args` and decide what it has to show. If loops say what holds in their
    /// rounds, that comes first; without a proof they are unrolled.
    #[expect(clippy::too_many_arguments)]
    fn explore(
        &self,
        executor: &dyn LawExecutor,
        subject: Subject<'_>,
        args: &[SymInput],
        assume: Term,
        bank: &mut Bank,
        how: Explore,
        lemmas: Term,
        deadline: Instant,
    ) -> (SymRun, Verdict) {
        let mut weak = None;
        if how != Explore::Cases && executor.has_claims() {
            let share = share(deadline, 0.6);
            let rounds = Explore::Rounds;
            let run = executor.symbolic(subject.item, args, assume, bank, rounds, share);
            let mut verdict = self.decide_all(&run, lemmas, bank, share);
            if !run.cut && matches!(verdict, Verdict::Open { .. }) && Instant::now() >= share {
                // Nothing else will be tried, so this may take all the time.
                verdict = self.decide_all(&run, lemmas, bank, deadline);
            }
            if !run.cut || matches!(verdict, Verdict::Holds { .. }) {
                return (run, verdict);
            }
            if let Verdict::Open { .. } = verdict {
                weak = Some(verdict);
            }
        }
        let run = executor.symbolic(subject.item, args, assume, bank, how, deadline);
        let verdict = self.decide_all(&run, lemmas, bank, deadline);
        match (verdict, weak) {
            // What is wrong with the claims says more than that unrolling came to no end.
            (Verdict::Open { .. }, Some(weak)) => (run, weak),
            (verdict, _) => (run, verdict),
        }
    }

    /// `prove` in every way there is: all paths at once, then case by case.
    fn prove_fully(
        &self,
        executor: &dyn LawExecutor,
        law: Subject<'_>,
        inputs: &Inputs,
        bank: &mut Bank,
        lemmas: Term,
        deadline: Instant,
    ) -> Verdict {
        let by_paths = share(deadline, 0.5);
        let first = self.prove(
            executor,
            law,
            inputs,
            bank,
            lemmas,
            Explore::Paths,
            by_paths,
        );
        if !matches!(first, Verdict::Open { .. }) || self.opts.solver == SolverKind::Comptime {
            return first;
        }
        let cases = Explore::Cases;
        match self.prove(executor, law, inputs, bank, lemmas, cases, deadline) {
            Verdict::Open { .. } | Verdict::Vacuous | Verdict::Silent => first,
            decided => decided,
        }
    }

    /// Prove the law for every combination of array lengths up to a bound, with all
    /// element values. Returns the largest bound reached, or a candidate counterexample.
    #[expect(clippy::too_many_arguments)]
    fn prove_bounded(
        &self,
        executor: &dyn LawExecutor,
        law: Subject<'_>,
        shapes: &[(String, Shape)],
        inputs: &Inputs,
        bank: &mut Bank,
        lemmas: Term,
        deadline: Instant,
    ) -> Result<Bounded, Vec<LawValue>> {
        let slots: usize = shapes.iter().map(|(_, s)| s.sized_parts()).sum();
        let mut out = Bounded::default();
        // Lengths at which the assertions are reached at all.
        let mut met = false;
        for bound in 0..=MAX_BOUND {
            let mut lengths = vec![0; slots];
            loop {
                // Smaller combinations were done with an earlier bound.
                if lengths.contains(&bound) {
                    let mut sized = inputs.clone();
                    let mut next = lengths.iter();
                    for (name, shape) in shapes {
                        let input = with_lengths(shape, &inputs[name].1, name, &mut next, bank);
                        sized.insert(name.clone(), (shape.clone(), input));
                    }
                    match self.prove_fully(executor, law, &sized, bank, lemmas, deadline) {
                        Verdict::Holds { .. } => met = true,
                        Verdict::Vacuous | Verdict::Silent => {}
                        Verdict::Violated(model) => {
                            return Err(shapes
                                .iter()
                                .map(|(p, s)| from_model(s, &sized[p].1, &model, bank))
                                .collect());
                        }
                        Verdict::Open { reason, .. } => {
                            out.stopped = Some((bound, reason));
                            return Ok(out);
                        }
                    }
                }
                let Some(at) = lengths.iter().position(|n| *n < bound) else {
                    break;
                };
                lengths[at] += 1;
                lengths[..at].fill(0);
            }
            if met && bound >= MIN_BOUND {
                out.longest = Some(bound);
            }
        }
        Ok(out)
    }

    /// Decide `lemmas ∧ path ⇒ claim` for every obligation.
    fn decide_all(
        &self,
        run: &SymRun,
        lemmas: Term,
        bank: &mut Bank,
        deadline: Instant,
    ) -> Verdict {
        let limits = Limits::until(deadline);
        let rewriting_only = self.opts.solver == SolverKind::Comptime;
        let mut rewriting = true;
        let mut open = None;
        let mut words = Words::default();
        for o in &run.obligations {
            let bad = bank.not(o.claim);
            let bad = bank.and(o.path, bad);
            let goal = bank.and(bad, lemmas);
            if rewriting_only && bank.as_bool(goal).is_none() {
                open.get_or_insert(Verdict::Open {
                    reason: "rewriting alone does not close it".into(),
                    site: o.site,
                });
                continue;
            }
            match settle(&mut words, bank, goal, limits) {
                Decision::Unsat { by_rewriting } => rewriting &= by_rewriting,
                Decision::Sat(_) if run.guess.is_some() => {
                    let mut reason = run.guess.clone().unwrap_or_default();
                    if let Some(what) = &o.panic {
                        reason = format!("{what}, as {reason}");
                    }
                    open.get_or_insert(Verdict::Open {
                        reason,
                        site: o.site,
                    });
                }
                Decision::Sat(model) => return Verdict::Violated(model),
                Decision::Unknown => {
                    open.get_or_insert(Verdict::Open {
                        reason: "the solver ran out of its time budget".into(),
                        site: o.site,
                    });
                }
            }
        }
        if let Some(reason) = &run.stuck {
            return Verdict::Open {
                reason: reason.clone(),
                site: None,
            };
        }
        if let Some(open) = open {
            return open;
        }
        // All obligations hold, but that means nothing if none can be reached.
        let mut unknown = false;
        for o in run.obligations.iter().filter(|o| o.panic.is_none()) {
            match settle(&mut words, bank, o.path, limits) {
                Decision::Sat(_) => {
                    let reached = run.guess.is_none();
                    return Verdict::Holds { rewriting, reached };
                }
                Decision::Unsat { .. } => {}
                Decision::Unknown => unknown = true,
            }
        }
        if unknown {
            Verdict::Open {
                reason: UNREACHED.into(),
                site: None,
            }
        } else if run.sites == 0 && run.obligations.iter().all(|o| o.panic.is_some()) {
            Verdict::Silent
        } else {
            Verdict::Vacuous
        }
    }

    /// Confirm a candidate counterexample on the VM and record it, shrunk.
    fn replay(
        &self,
        executor: &dyn LawExecutor,
        law: Subject<'_>,
        shapes: &[(String, Shape)],
        args: Vec<LawValue>,
        deadline: Instant,
        out: &mut LawResult,
    ) -> bool {
        let mut confirmed = false;
        let ran = executor.with_session(law.item, deadline, &mut |s| {
            if violation(&s.run(&args)).is_some() {
                self.record_violation(s, shapes, args.clone(), out);
                confirmed = true;
            }
        });
        ran.is_ok() && confirmed
    }

    fn record_violation(
        &self,
        s: &mut dyn LawSession,
        shapes: &[(String, Shape)],
        args: Vec<LawValue>,
        out: &mut LawResult,
    ) {
        let only: Vec<Shape> = shapes.iter().map(|(_, s)| s.clone()).collect();
        let small = shrink(args, &only, |a| violation(&s.run(a)).is_some());
        let detail = violation(&s.run(&small)).unwrap_or_default();
        let bindings: BTreeMap<String, String> = shapes
            .iter()
            .zip(&small)
            .map(|((n, _), v)| (n.clone(), v.to_string()))
            .collect();
        let shown = shapes
            .iter()
            .map(|(n, _)| format!("{n}={}", bindings[n]))
            .collect::<Vec<_>>()
            .join(", ");
        out.outcome = Outcome::Falsified;
        out.definite = true;
        out.message = format!(
            "law `{}` falsified (E0502); counterexample: {shown}; {detail}",
            out.name
        );
        out.counterexample = Some(Counterexample { bindings });
    }

    fn run_closed(
        &self,
        executor: &dyn LawExecutor,
        law: Subject<'_>,
        deadline: Instant,
        out: &mut LawResult,
    ) {
        let name = out.name.clone();
        let mut outcome = RunOutcome::Stuck {
            reason: "it did not run".into(),
        };
        let mut impure = None;
        if let Err(reason) = executor.with_session(law.item, deadline, &mut |s| {
            outcome = s.run(&[]);
            impure = s.impure();
        }) {
            outcome = RunOutcome::Stuck { reason };
        }
        if let Some(detail) = violation(&outcome) {
            out.outcome = Outcome::Falsified;
            out.tier = Some(DischargeTier::Exec);
            out.message = format!("law `{name}` falsified (E0502); {detail}");
            return;
        }
        match outcome {
            RunOutcome::Completed { asserts } if asserts > 0 && impure.is_some() => {
                out.outcome = Outcome::Tested;
                out.tier = Some(DischargeTier::Exec);
                out.message = format!(
                    "executed; {asserts} assertion(s) held this time, and `{}` can give something \
                     else in another run",
                    impure.unwrap_or_default()
                );
            }
            RunOutcome::Completed { asserts } if asserts > 0 => {
                out.outcome = Outcome::Checked;
                out.tier = Some(DischargeTier::Exec);
                out.message = format!("executed; {asserts} assertion(s) held");
            }
            RunOutcome::Completed { .. } => {
                out.message = format!(
                    "law `{name}` says nothing (E0503): it finished without reaching an \
                     assertion, so either it has none or a precondition failed"
                );
            }
            RunOutcome::Stuck { reason } => {
                out.message = format!("law `{name}` could not be run (E0503): {reason}");
            }
            _ => out.message = format!("law `{name}` timed out before finishing (E0503)"),
        }
    }

    /// Run the law on sampled inputs. `why` says why it was not proved. Gives whether every sample
    /// ran and none met the preconditions.
    fn test(
        &self,
        executor: &dyn LawExecutor,
        law: Subject<'_>,
        inputs: Sampled<'_>,
        deadline: Instant,
        why: &str,
        out: &mut LawResult,
    ) -> bool {
        let Sampled {
            shapes,
            mut sampler,
        } = inputs;
        let name = out.name.clone();
        let only: Vec<Shape> = shapes.iter().map(|(_, s)| s.clone()).collect();
        let mut samples = Samples::default();
        let mut stuck: Option<String> = None;
        let mut timed_out = false;
        let ran = executor.with_session(law.item, deadline, &mut |s| {
            while samples.satisfied < WANTED_SAMPLES && samples.run < MAX_SAMPLES {
                if Instant::now() >= deadline {
                    timed_out = true;
                    return;
                }
                let args = sampler.next(&only);
                let outcome = s.run(&args);
                if violation(&outcome).is_some() {
                    out.tier = Some(DischargeTier::Fuzz);
                    self.record_violation(s, shapes, args, out);
                    return;
                }
                match outcome {
                    RunOutcome::Completed { asserts } => {
                        samples.run += 1;
                        samples.satisfied += usize::from(asserts > 0);
                    }
                    RunOutcome::TimedOut => {
                        timed_out = true;
                        return;
                    }
                    // Keep going: another input may still refute the law.
                    RunOutcome::Stuck { reason } => {
                        samples.run += 1;
                        stuck.get_or_insert(reason);
                    }
                    _ => {}
                }
            }
        });
        out.samples = Some(samples);
        if out.outcome == Outcome::Falsified {
            return false;
        }
        let missed = ran.is_ok() && stuck.is_none() && samples.satisfied == 0 && !timed_out;
        let not_proved = if why.is_empty() {
            String::new()
        } else {
            format!("; not proved because {why}")
        };
        if let Some(reason) = ran.err().or(stuck) {
            out.message = format!("law `{name}` could not be run (E0503): {reason}");
        } else if samples.satisfied == 0 {
            out.message = if timed_out {
                format!("law `{name}` timed out before any run finished (E0503)")
            } else {
                format!(
                    "law `{name}` was never exercised (E0503): none of {} samples met its \
                     preconditions and reached an assertion{not_proved}",
                    samples.run
                )
            };
        } else if timed_out && samples.satisfied < MIN_SAMPLES {
            out.message = format!(
                "law `{name}` timed out after only {} sample(s) that met its preconditions \
                 (E0503){not_proved}",
                samples.satisfied
            );
        } else {
            let sampled = shapes
                .iter()
                .map(|(n, s)| format!("{n}: {}", s.describe()))
                .collect::<Vec<_>>()
                .join(", ");
            out.outcome = Outcome::Tested;
            out.tier = Some(DischargeTier::Fuzz);
            let rest = if samples.satisfied < samples.run {
                "; the rest did not meet the preconditions"
            } else {
                ""
            };
            out.message = format!(
                "held on {} of {} samples ({sampled}){rest}{not_proved}",
                samples.satisfied, samples.run
            );
        }
        missed
    }

    /// Run the law on every input of the largest small domain that there is time for. If it holds on
    /// all of them, `out` says so; a run that fails is a counterexample.
    fn run_all_small(
        &self,
        executor: &dyn LawExecutor,
        law: Subject<'_>,
        shapes: &[(String, Shape)],
        texts: &BTreeSet<String>,
        deadline: Instant,
        out: &mut LawResult,
    ) {
        let only: Vec<Shape> = shapes.iter().map(|(_, s)| s.clone()).collect();
        let mut done: Option<(Small, Samples)> = None;
        let mut varies = None;
        let mut most = FIRST_RUNS;
        // Several lists have more inputs even when each is short.
        while Small::with(&only, texts, most).is_none() && most < MOST_RUNS {
            most = (most * 4).min(MOST_RUNS);
        }
        let enough = |small: &Small| match small.covers_all(&only) {
            true => 1,
            false => WANTED_SAMPLES,
        };
        let mut longest = usize::MAX;
        while let Some(small) = Small::up_to(longest, &only, texts, most) {
            if let Some((before, runs)) = done.as_ref().filter(|(before, _)| *before == small) {
                // More time gives no more inputs of this kind, but others may meet the
                // preconditions.
                match before.shorter() {
                    Some(shorter) if runs.satisfied < enough(before) => longest = shorter,
                    _ => break,
                }
                continue;
            }
            let begin = Instant::now();
            let lists: Vec<Vec<LawValue>> = only.iter().map(|shape| small.values(shape)).collect();
            let mut runs = Samples::default();
            let mut whole = true;
            let ran = executor.with_session(law.item, deadline, &mut |s| {
                combinations(&lists, |args| {
                    let outcome = s.run(args);
                    if varies.is_none() {
                        varies = s.impure();
                    }
                    if violation(&outcome).is_some() {
                        out.tier = Some(DischargeTier::Exhaustive);
                        self.record_violation(s, shapes, args.to_vec(), out);
                    }
                    let RunOutcome::Completed { asserts } = outcome else {
                        whole = false;
                        return false;
                    };
                    runs.run += 1;
                    runs.satisfied += usize::from(asserts > 0);
                    // Another run could give something else.
                    whole = varies.is_none() && Instant::now() < deadline;
                    whole
                });
            });
            if out.outcome == Outcome::Falsified {
                return;
            }
            if ran.is_err() || !whole {
                break;
            }
            let shorter = small.shorter().filter(|_| runs.satisfied < enough(&small));
            done = Some((small, runs));
            // As many as fit in half of the time that is left, by what these took.
            let each = begin.elapsed().as_secs_f64() / runs.run.max(1) as f64;
            let left = deadline.saturating_duration_since(Instant::now());
            let next = (left.as_secs_f64() * 0.5 / each.max(1e-9)) as u64;
            if next > most.saturating_mul(2) && most < MOST_RUNS {
                most = next.min(MOST_RUNS);
            } else if let Some(shorter) = shorter {
                // Larger numbers may meet the preconditions where longer lists of small ones do not.
                longest = shorter;
            } else {
                break;
            }
        }
        let Some((small, runs)) = done.filter(|(small, runs)| runs.satisfied >= enough(small))
        else {
            if let Some(name) = varies {
                out.message += &format!(
                    "; not run on all small inputs because `{name}` may give something else the next time"
                );
            }
            return;
        };
        let count = runs.run;
        let met = match runs.satisfied {
            n if n == count => "each of them was run".to_owned(),
            n => format!("each of them was run, and {n} met the preconditions"),
        };
        out.tier = Some(DischargeTier::Exhaustive);
        if small.covers_all(&only) {
            out.outcome = Outcome::Proved;
            out.message = format!("holds for all {count} inputs that there are: {met}");
            return;
        }
        let beyond = match out.outcome {
            Outcome::Tested => &out.message,
            _ => "no sample met the preconditions",
        };
        out.message = format!(
            "holds for all {count} inputs with {}: {met}; beyond that, {beyond}",
            small.describe(&only)
        );
        out.outcome = Outcome::Bounded;
    }

    /// The open assertion and the preconditions in front of it, as written.
    fn open_goal(&self, f: &Function, site: Option<usize>) -> Option<String> {
        let source = self.opts.sources.get(&f.span.file_index())?;
        let body = f.span.slice(&source.text);
        let mut known = Vec::new();
        let mut goals: Vec<(String, usize)> = Vec::new();
        let mut from = 0;
        for line in body.split_inclusive('\n') {
            let trimmed = line.trim_start();
            let at = from + line.len() - trimmed.len();
            from += line.len();
            if let Some(cond) = trimmed.strip_prefix("ensure ") {
                let cond = cond.split(" else").next().unwrap_or(cond);
                known.push(cond.trim().to_owned());
            }
            for word in ["#assert(", "assert_eq("] {
                if let Some(i) = body[at..from.min(body.len())].find(word) {
                    goals.push((balanced(&body[at + i..]).to_owned(), known.len()));
                    break;
                }
            }
        }
        let picked: Vec<&(String, usize)> = match site.and_then(|i| goals.get(i)) {
            Some(goal) => vec![goal],
            None => goals.iter().collect(),
        };
        let before = picked.iter().map(|g| g.1).max()?;
        let mut out = picked
            .iter()
            .map(|g| g.0.as_str())
            .collect::<Vec<_>>()
            .join("; ");
        if before > 0 {
            out.push_str(&format!("  [known: {}]", known[..before].join("; ")));
        }
        Some(out)
    }
}

/// The text up to and including the parenthesis that closes the first one.
fn balanced(text: &str) -> &str {
    let mut depth = 0;
    let mut quoted = false;
    let mut escaped = false;
    for (i, c) in text.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            '(' if !quoted => depth += 1,
            ')' if !quoted => {
                depth -= 1;
                if depth == 0 {
                    return &text[..=i];
                }
            }
            _ => {}
        }
    }
    text
}

/// What went wrong, if the run contradicts the law.
fn violation(outcome: &RunOutcome) -> Option<String> {
    match outcome {
        RunOutcome::AssertFailed { detail } => Some(format!("assertion failed: {detail}")),
        RunOutcome::Panicked { detail } => Some(format!("panicked: {detail}")),
        _ => None,
    }
}

fn type_text(ty: &TypeExpr, interner: &Interner) -> String {
    match ty {
        TypeExpr::Named(s, _) => interner.resolve(*s).to_owned(),
        TypeExpr::Path(p, _) => p
            .iter()
            .map(|s| interner.resolve(*s))
            .collect::<Vec<_>>()
            .join("."),
        TypeExpr::Optional(t, _) => format!("{}?", type_text(t, interner)),
        TypeExpr::Error(t, _) => format!("{}!", type_text(t, interner)),
        TypeExpr::List(t, _) => format!("[{}]", type_text(t, interner)),
        TypeExpr::Map(k, v, _) => {
            format!("{{{}: {}}}", type_text(k, interner), type_text(v, interner))
        }
        _ => "another type".into(),
    }
}

fn symbolic_args(shapes: &[(String, Shape)], inputs: &Inputs) -> Vec<SymInput> {
    shapes.iter().map(|(n, _)| inputs[n].1.clone()).collect()
}

/// Whether a bound on the length of arrays and texts makes the inputs representable.
fn has_sizes(shapes: &[(String, Shape)]) -> bool {
    let slots = shapes.iter().map(|(_, s)| s.sized_parts()).sum();
    (1..=MAX_SIZED_PARTS).contains(&slots)
}

/// What a bound of `longest` covers.
fn sizes_text(shapes: &[(String, Shape)], longest: usize) -> String {
    let arrays = shapes.iter().any(|(_, s)| s.has_part(Shape::is_array));
    let texts = shapes.iter().any(|(_, s)| s.has_part(Shape::is_text));
    let mut parts = Vec::new();
    if arrays {
        parts.push(format!("arrays of up to {longest} elements"));
    }
    if texts {
        parts.push(format!("ASCII texts of up to {longest} characters"));
    }
    parts.join(" and ")
}

/// `input` with its arrays and texts replaced by ones of the next `lengths`.
fn with_lengths<'l>(
    shape: &Shape,
    input: &SymInput,
    path: &str,
    lengths: &mut impl Iterator<Item = &'l usize>,
    bank: &mut Bank,
) -> SymInput {
    match (shape, input) {
        (Shape::Array(item), _) => {
            let n = lengths.next().copied().unwrap_or(0);
            let items = (0..n).map(|i| symbolic_input(item, &format!("{path}[{i}]"), bank));
            SymInput::Array(items.collect())
        }
        (Shape::Str, _) => {
            let n = lengths.next().copied().unwrap_or(0);
            SymInput::Text((0..n).map(|_| bank.var()).collect())
        }
        (Shape::Struct { fields: shapes, .. }, SymInput::Struct { name, fields }) => {
            let fields = shapes.iter().zip(fields).map(|((n, s), (_, i))| {
                let part = with_lengths(s, i, &format!("{path}.{n}"), lengths, bank);
                (n.clone(), part)
            });
            SymInput::Struct {
                name: *name,
                fields: fields.collect(),
            }
        }
        _ => input.clone(),
    }
}

/// Word by word if that is enough, then with circuits for a moment, which many need no more than,
/// then with what equations say, else with circuits for as long as there is time.
fn settle(words: &mut Words, bank: &mut Bank, goal: Term, limits: Limits) -> Decision {
    const CASES: usize = 16;
    const MOMENT: Duration = Duration::from_millis(400);
    let late = limits.deadline.is_some_and(|d| Instant::now() >= d);
    if bank.as_bool(goal).is_some() || late {
        return decide(bank, goal, limits);
    }
    let mut goals = conjuncts(bank, &[goal]);
    let by_words = words.decide(bank, &goals, CASES);
    if by_words != Decision::Unknown {
        return by_words;
    }
    let moment = Instant::now() + MOMENT;
    let moment = limits
        .deadline
        .map_or(moment, |d| moment.min(share(d, 0.1)));
    let quick = Limits {
        deadline: Some(moment),
        ..limits
    };
    match decide(bank, goal, quick) {
        Decision::Unknown => {}
        decided => return decided,
    }
    if let Some(solved) = algebra::solve_equations(bank, &goals) {
        if solved.iter().any(|t| bank.as_bool(*t) == Some(false)) {
            return Decision::Unsat {
                by_rewriting: false,
            };
        }
        match words.decide(bank, &solved, CASES) {
            Decision::Unknown => goals = solved,
            Decision::Sat(model) if bank.eval(goal, &model) != 1 => {}
            decided => return decided,
        }
    }
    if let Some(loose) = algebra::without_products(bank, &goals) {
        let time = limits.deadline.map(|deadline| share(deadline, 0.4));
        match by_cases(bank, &goals, time) {
            Decision::Sat(model) if bank.eval(goal, &model) != 1 => {}
            Decision::Unknown => {}
            decided => return decided,
        }
        let none = Decision::Unsat {
            by_rewriting: false,
        };
        // Its unknowns are ones that no other question has.
        if Words::default().decide(bank, &loose, CASES) == none {
            return none;
        }
        let time = limits.deadline.map(|deadline| share(deadline, 0.25));
        let limits = Limits {
            deadline: time,
            ..limits
        };
        let all = all_of(bank, &loose);
        if decide(bank, all, limits) == none {
            return none;
        }
    }
    let all = all_of(bank, &goals);
    match decide(bank, all, limits) {
        Decision::Sat(model) if bank.eval(goal, &model) != 1 => Decision::Unknown,
        decided => decided,
    }
}

/// Each choice on its own, with what equations and the facts about products say then.
fn by_cases(bank: &mut Bank, goals: &[Term], deadline: Option<Instant>) -> Decision {
    const MOST: usize = 128;
    let none = Decision::Unsat {
        by_rewriting: false,
    };
    let mut open = vec![goals.to_vec()];
    let mut seen = 0;
    while let Some(mut goals) = open.pop() {
        seen += 1;
        if seen > MOST || deadline.is_some_and(|d| Instant::now() >= d) {
            return Decision::Unknown;
        }
        if let Some(solved) = algebra::solve_equations(bank, &goals) {
            goals = solved;
        }
        if goals.iter().any(|t| bank.as_bool(*t) == Some(false)) {
            continue;
        }
        match Words::default().decide(bank, &goals, 1) {
            Decision::Unknown => {}
            decided if decided == none => continue,
            decided => return decided,
        }
        if let Some(loose) = algebra::without_products(bank, &goals)
            && Words::default().decide(bank, &loose, 4) == none
        {
            continue;
        }
        match algebra::cases(bank, &goals) {
            Some(two) => open.extend(two),
            None => return Decision::Unknown,
        }
    }
    none
}

fn all_of(bank: &mut Bank, conditions: &[Term]) -> Term {
    let mut all = bank.boolean(true);
    for t in conditions {
        all = bank.and(all, *t);
    }
    all
}

/// The moment when this part of the time until `deadline` is over.
fn share(deadline: Instant, part: f64) -> Instant {
    let now = Instant::now();
    now + deadline.saturating_duration_since(now).mul_f64(part)
}

fn symbolic_input(shape: &Shape, path: &str, bank: &mut Bank) -> SymInput {
    match shape {
        Shape::Int { .. } => SymInput::Int(bank.var()),
        Shape::Bool => SymInput::Bool(bank.bool_var()),
        Shape::Float => SymInput::Float(bank.var()),
        Shape::Struct { name, fields, .. } => SymInput::Struct {
            name: *name,
            fields: fields
                .iter()
                .map(|(n, s)| (n.clone(), symbolic_input(s, &format!("{path}.{n}"), bank)))
                .collect(),
        },
        other => {
            let mut types = Vec::new();
            other.named_types(&mut types);
            SymInput::Opaque {
                what: format!("`{path}` ({})", other.describe()),
                types,
            }
        }
    }
}

fn in_range(shape: &Shape, input: &SymInput, bank: &mut Bank) -> Term {
    match (shape, input) {
        (Shape::Int { min, max }, SymInput::Int(v)) => {
            if (*min, *max) == (i64::MIN, i64::MAX) {
                return bank.boolean(true);
            }
            let (lo, hi) = (bank.constant(*min), bank.constant(*max));
            let (a, b) = (bank.sle(lo, *v), bank.sle(*v, hi));
            bank.and(a, b)
        }
        (Shape::Struct { fields: shapes, .. }, SymInput::Struct { fields, .. }) => {
            let mut all = bank.boolean(true);
            for ((_, s), (_, i)) in shapes.iter().zip(fields) {
                let t = in_range(s, i, bank);
                all = bank.and(all, t);
            }
            all
        }
        (Shape::Array(item), SymInput::Array(items)) => {
            let mut all = bank.boolean(true);
            for i in items {
                let t = in_range(item, i, bank);
                all = bank.and(all, t);
            }
            all
        }
        (Shape::Str, SymInput::Text(chars)) => {
            let (zero, last) = (bank.constant(0), bank.constant(127));
            let mut all = bank.boolean(true);
            for c in chars {
                let (low, high) = (bank.sle(zero, *c), bank.sle(*c, last));
                let both = bank.and(low, high);
                all = bank.and(all, both);
            }
            all
        }
        _ => bank.boolean(true),
    }
}

/// The concrete argument a model describes.
fn from_model(shape: &Shape, input: &SymInput, model: &Model, bank: &Bank) -> LawValue {
    match (shape, input) {
        (Shape::Int { .. }, SymInput::Int(t)) => LawValue::Int(bank.eval(*t, model) as i64),
        (Shape::Bool, SymInput::Bool(t)) => LawValue::Bool(bank.eval(*t, model) == 1),
        (Shape::Float, SymInput::Float(t)) => LawValue::Float(f64::from_bits(bank.eval(*t, model))),
        (
            Shape::Struct {
                name,
                label,
                fields: shapes,
            },
            SymInput::Struct { fields, .. },
        ) => LawValue::Struct {
            name: *name,
            label: label.clone(),
            fields: shapes
                .iter()
                .zip(fields)
                .map(|((n, s), (_, i))| (n.clone(), from_model(s, i, model, bank)))
                .collect(),
        },
        (Shape::Array(item), SymInput::Array(items)) => LawValue::Array(
            items
                .iter()
                .map(|i| from_model(item, i, model, bank))
                .collect(),
        ),
        (Shape::Str, SymInput::Text(chars)) => LawValue::Str(
            chars
                .iter()
                .map(|c| char::from(bank.eval(*c, model) as u8))
                .collect(),
        ),
        // The encoding does not constrain it; the replay decides whether that
        // matters.
        _ => shape.simplest(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn balanced_stops_at_the_matching_parenthesis() {
        assert_eq!(
            balanced("#assert(f(a) == \")\") rest"),
            "#assert(f(a) == \")\")"
        );
    }

    #[test]
    fn without_an_executor_nothing_is_claimed() {
        let src = "#law(\"x\")\nx(n: i64) { #assert(n == n) }\n";
        let mut interner = Interner::new();
        let mut diags = Diagnostics::new();
        let tokens = crate::Lexer::new(src, &mut interner, &mut diags).tokenize();
        let mut module = crate::Parser::new(&tokens, src, &mut interner, &mut diags).parse_module();
        crate::macros::expand_module(&mut module, &mut interner, &mut diags);
        let report = verify_module(&module, &interner, &mut diags, &VerifyOptions::default());
        assert!(!report.passed());
        assert_eq!(report.results[0].outcome, Outcome::Unproved);
    }

    #[test]
    fn sidecar_helpers_detect_and_resolve() {
        assert!(is_verify_sidecar(Path::new("ledger.law.sr")));
        assert!(is_verify_sidecar(Path::new("ledger.proof.sr")));
        assert!(!is_verify_sidecar(Path::new("ledger.sr")));
        assert!(!is_verify_sidecar(Path::new("main.sr")));

        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("super-sidecar-{stamp}"));
        let src = dir.join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(dir.join("Pod.toml"), "[pod]\nname=\"t\"\n").unwrap();
        let main = src.join("main.sr");
        let law = src.join("ledger.law.sr");
        std::fs::write(&main, "+main() {}\n").unwrap();
        std::fs::write(&law, "#law(\"x\") x() { #assert(1==1) }\n").unwrap();
        let primary = resolve_sidecar_primary(&law).expect("primary");
        assert_eq!(primary, main);

        let sibling_mod = src.join("reduce.sr");
        let sibling_law = src.join("reduce.law.sr");
        std::fs::write(&sibling_mod, "+add(a: i64, b: i64) => a + b\n").unwrap();
        std::fs::write(&sibling_law, "#law(\"y\") y() { #assert(1==1) }\n").unwrap();
        assert_eq!(
            resolve_sidecar_primary(&sibling_law).expect("sibling"),
            sibling_mod
        );

        // A module can have more law files, one for each topic.
        let topic = src.join("reduce.merge.law.sr");
        let other = src.join("reduce.split.law.sr");
        std::fs::write(&topic, "").unwrap();
        std::fs::write(&other, "").unwrap();
        std::fs::write(src.join("reduce.split.sr"), "").unwrap();
        assert_eq!(resolve_sidecar_primary(&topic), Some(sibling_mod.clone()));
        assert_eq!(
            discover_law_proof_files(&sibling_mod, None),
            [sibling_law, topic]
        );
        assert_eq!(
            discover_law_proof_files(&src.join("reduce.split.sr"), None),
            [other]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
