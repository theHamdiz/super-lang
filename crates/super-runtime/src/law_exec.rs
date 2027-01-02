//! Runs `#law` bodies for `super verify`.
//!
//! Laws are compiled by the ordinary compiler and optimizer, and run on the
//! ordinary VM with the real host functions. The symbolic tier (`law_sym`)
//! interprets the same bytecode, so both tiers and the shipped program agree on
//! what the code means.

use crate::apart::counting_alone;
use crate::bytecode::{Chunk, Op};
use crate::compiler::Compiler;
use crate::entries::Case;
use crate::host::HostEnv;
use crate::law_sym;
use crate::opt::optimize_laws;
use crate::services::{Rules, Usage};
use crate::value::Value;
use crate::vm::{LawLimits, TIMED_OUT, Vm, VmError};
use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use super_core::{Interner, SymId};
use super_frontend::ast::{Item, MetaAttrKind, Module};
use super_frontend::sema::TypedModule;
use super_frontend::services::Services;
use super_frontend::verify::{
    Bank, Explore, LawExecutor, LawSession, LawValue, RunOutcome, SymInput, SymRun, Term,
};

/// Instructions one sampled run may take. A closed law, which runs once, is
/// limited only by the deadline.
const MAX_OPS_PER_SAMPLE: u64 = 50_000_000;
const MAX_FRAMES: usize = 20_000;

/// Turn every `#law` and `#proof` into an ordinary function, which the compiler
/// would otherwise skip. Returns the module item behind each new name.
pub(crate) fn laws_as_functions(
    module: &mut Module,
    interner: &mut Interner,
) -> HashMap<SymId, usize> {
    let mut names = HashMap::new();
    for (i, item) in module.items.iter_mut().enumerate() {
        let Item::Function(f) = item else { continue };
        if !f.is_verify_only() {
            continue;
        }
        // A law may share its name with the function it is about. Calls in
        // the module must keep meaning that function.
        f.name = interner.intern(&format!("#law:{i}"));
        f.attrs.retain(|a| {
            !matches!(
                a.kind,
                MetaAttrKind::Law { .. } | MetaAttrKind::Proof { .. }
            )
        });
        names.insert(f.name, i);
    }
    names
}

/// The VM-backed [`LawExecutor`].
pub struct VmLawExecutor {
    chunk: Chunk,
    interner: Arc<Interner>,
    host: Option<Arc<HostEnv>>,
    /// Module item index of each law or proof, with its compiled function.
    functions: HashMap<usize, usize>,
    /// The items of those that use what a program has only once.
    alone: HashSet<usize>,
}

impl VmLawExecutor {
    /// Compile every `#law` and `#proof` of an analyzed module. Without a
    /// `host`, laws that reach a host function cannot be run.
    pub fn new(
        module: &Module,
        typed: &TypedModule,
        interner: &Interner,
        base_dir: impl Into<PathBuf>,
        host: Option<Arc<HostEnv>>,
    ) -> Result<Self, String> {
        let mut interner = interner.clone();
        let mut module = module.clone();
        let names = laws_as_functions(&mut module, &mut interner);
        let meta = optimize_laws(&mut module, typed, &mut interner);
        let chunk = Compiler::with_base(&mut interner, typed, true, base_dir)
            .with_opt_meta(meta)
            .compile_laws(&module);
        // Constant and function operands are 16 bits wide.
        let limit = usize::from(u16::MAX) + 1;
        if chunk.consts.len() > limit || chunk.functions.len() > limit {
            return Err(format!(
                "the module is too large to run: {} constants and {} functions, at most {limit} each",
                chunk.consts.len(),
                chunk.functions.len()
            ));
        }
        let functions: HashMap<usize, usize> = chunk
            .functions
            .iter()
            .enumerate()
            .filter_map(|(idx, f)| names.get(&f.name).map(|item| (*item, idx)))
            .collect();
        let usage = Usage::of(&chunk, typed, &interner, &Rules::default());
        let once = [
            Services::CONSOLE,
            Services::SCREEN,
            Services::ENV,
            Services::PROCESS,
        ];
        let is_alone = |idx: usize| {
            let used = usage.of_function(idx).and(usage.of_module());
            once.iter().any(|one| one.beyond(used).is_empty())
        };
        let alone = (functions.iter())
            .filter(|(_, idx)| is_alone(**idx))
            .map(|(item, _)| *item)
            .collect();
        Ok(Self {
            chunk,
            interner: Arc::new(interner),
            host,
            functions,
            alone,
        })
    }

    fn function(&self, item: usize) -> Result<usize, String> {
        self.functions
            .get(&item)
            .copied()
            .ok_or_else(|| "it was not compiled".to_owned())
    }

    /// A VM with the module's top-level state set up.
    fn start(&self, deadline: Instant) -> Result<Vm, String> {
        let limits = LawLimits {
            deadline,
            max_ops: u64::MAX,
            max_frames: MAX_FRAMES,
        };
        let mut vm = Vm::for_laws(
            self.chunk.clone(),
            Arc::clone(&self.interner),
            self.host.clone(),
            limits,
        );
        match catch_unwind(AssertUnwindSafe(|| vm.run_init())) {
            Ok(Ok(())) => Ok(vm),
            Ok(Err(e)) => Err(format!("module setup failed: {}", describe(&e))),
            Err(_) => Err("module setup crashed in a host function".into()),
        }
    }
}

struct VmSession<'e> {
    executor: &'e VmLawExecutor,
    vm: Vm,
    idx: usize,
    globals: HashMap<SymId, Value>,
    deadline: Instant,
    /// Whether the module has a cell, a channel or a task at its top level. A run changes what is
    /// in it, so the next one needs a new one.
    leaves_traces: bool,
    has_run: bool,
}

/// Whether two holders of this value see what the other does to it.
fn is_held_in_common(value: &Value) -> bool {
    match value {
        Value::Chan(_) | Value::Task(_) | Value::SharedInt(_) | Value::Shared(_) => true,
        Value::ExtRef { .. } | Value::ExtSlice { .. } => true,
        Value::Array(items) => items.iter().any(is_held_in_common),
        Value::Closure { env, .. } => env.iter().any(is_held_in_common),
        Value::Map(fields) | Value::Struct { fields, .. } | Value::Sum { fields, .. } => {
            fields.values().any(is_held_in_common)
        }
        Value::Optional(inner) => inner.as_deref().is_some_and(is_held_in_common),
        Value::Null | Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::Str(_) => false,
        Value::Bytes(_) | Value::Range { .. } | Value::ArrayI64(_) | Value::ArrayF64(_) => false,
        Value::Error(_) | Value::Duration(_) | Value::Func(_) => false,
    }
}

impl LawSession for VmSession<'_> {
    fn run(&mut self, args: &[LawValue]) -> RunOutcome {
        if self.leaves_traces && self.has_run {
            match self.executor.start(self.deadline) {
                Ok(vm) => {
                    self.globals = vm.globals().clone();
                    self.vm = vm;
                }
                Err(_) if Instant::now() > self.deadline => return RunOutcome::TimedOut,
                Err(reason) => return RunOutcome::Stuck { reason },
            }
        }
        self.has_run = true;
        let limits = LawLimits {
            deadline: self.deadline,
            max_ops: if args.is_empty() {
                u64::MAX
            } else {
                MAX_OPS_PER_SAMPLE
            },
            max_frames: MAX_FRAMES,
        };
        let args = args.iter().map(to_value).collect();
        let ran = catch_unwind(AssertUnwindSafe(|| {
            self.vm.run_law(self.idx, args, &self.globals, limits)
        }));
        match ran {
            Err(payload) => RunOutcome::Panicked {
                detail: format!("a host function crashed: {}", panic_text(&*payload)),
            },
            // A host function that waits does not look at the time.
            Ok(Ok(_)) if Instant::now() > self.deadline => RunOutcome::TimedOut,
            Ok(Ok(asserts)) => RunOutcome::Completed { asserts },
            Ok(Err(e @ VmError::AssertFailed { .. })) => RunOutcome::AssertFailed {
                detail: failure_report(&self.vm.output()).unwrap_or_else(|| describe(&e)),
            },
            Ok(Err(VmError::Panic(detail))) => RunOutcome::Panicked { detail },
            Ok(Err(VmError::Runtime(m))) if m == TIMED_OUT => RunOutcome::TimedOut,
            Ok(Err(e)) => RunOutcome::Stuck {
                reason: describe(&e),
            },
        }
    }

    fn impure(&self) -> Option<String> {
        self.vm.law_impurity().map(str::to_owned)
    }
}

impl LawExecutor for VmLawExecutor {
    fn has_claims(&self) -> bool {
        (self.chunk.ops.iter()).any(|op| matches!(op, Op::ClaimBegin))
    }

    fn is_alone(&self, item: usize) -> bool {
        self.alone.contains(&item)
    }

    fn with_session(
        &self,
        item: usize,
        deadline: Instant,
        f: &mut dyn FnMut(&mut dyn LawSession),
    ) -> Result<(), String> {
        let idx = self.function(item)?;
        let vm = self.start(deadline)?;
        let globals = vm.globals().clone();
        let mut session = VmSession {
            executor: self,
            vm,
            idx,
            leaves_traces: globals.values().any(is_held_in_common),
            globals,
            deadline,
            has_run: false,
        };
        counting_alone(|| f(&mut session));
        Ok(())
    }

    fn symbolic(
        &self,
        item: usize,
        inputs: &[SymInput],
        assume: Term,
        bank: &mut Bank,
        how: Explore,
        deadline: Instant,
    ) -> SymRun {
        let stuck = |reason: String| SymRun {
            stuck: Some(reason),
            ..SymRun::default()
        };
        let idx = match self.function(item) {
            Ok(idx) => idx,
            Err(e) => return stuck(e),
        };
        let (globals, varying, impure) = match self.start(deadline) {
            Ok(vm) => (
                vm.globals().clone(),
                vm.law_varying(),
                vm.law_impurity().map(str::to_owned),
            ),
            Err(e) => return stuck(e),
        };
        law_sym::execute(
            &law_sym::Program {
                chunk: &self.chunk,
                interner: &self.interner,
                host: self.host.as_deref(),
                globals: &globals,
                varying: &varying,
                impure_setup: impure.as_deref(),
            },
            idx,
            inputs,
            assume,
            bank,
            how,
            deadline,
        )
    }
}

fn to_value(v: &LawValue) -> Value {
    let map = |fields: &[(String, LawValue)]| {
        fields
            .iter()
            .map(|(n, v)| (n.clone(), to_value(v)))
            .collect()
    };
    match v {
        LawValue::Int(n) => Value::Int(*n),
        LawValue::Bool(b) => Value::Bool(*b),
        LawValue::Float(x) => Value::Float(*x),
        LawValue::Str(s) => Value::Str(s.clone().into()),
        LawValue::Array(items) => Value::Array(items.iter().map(to_value).collect()),
        LawValue::Map(entries) => Value::Map(map(entries)),
        LawValue::Struct { label, fields, .. } => Value::Struct {
            label: Some(label.as_str().into()),
            fields: map(fields),
        },
        LawValue::Sum {
            label,
            tag,
            variant,
            fields,
            ..
        } => Value::Sum {
            tag: *tag,
            case: Case::new(label, variant),
            fields: map(fields),
        },
        LawValue::None => Value::Optional(None),
    }
}

fn describe(e: &VmError) -> String {
    match e {
        VmError::Runtime(m) => m.clone(),
        VmError::AssertFailed { left, right } => format!("{left} != {right}"),
        VmError::Panic(m) => format!("panic: {m}"),
        VmError::StackUnderflow => "internal error: stack underflow".into(),
    }
}

fn panic_text(payload: &(dyn std::any::Any + Send)) -> &str {
    payload
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| payload.downcast_ref::<&str>().copied())
        .unwrap_or("no message")
}

/// The lines the last failing `#assert` printed, on one line.
fn failure_report(output: &[String]) -> Option<String> {
    const HEAD: &str = "assertion failed at ";
    let start = output.iter().rposition(|l| l.starts_with(HEAD))?;
    let mut out = String::new();
    for line in output[start..].iter().flat_map(|l| l.lines()) {
        let line = line.trim();
        if !out.is_empty() {
            out.push_str(if out.ends_with('=') { " " } else { "; " });
        }
        out.push_str(line.strip_prefix(HEAD).unwrap_or(line));
    }
    Some(out)
}
