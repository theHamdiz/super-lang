//! The `test` blocks of a program, compiled once and run in any selection.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super_core::Interner;
use super_frontend::ast::Module;
use super_frontend::sema::TypedModule;

use crate::bytecode::{Chunk, Op};
use crate::services::{Rules, Usage};
use crate::{Compiler, HostEnv, JitOptions, RunError, Vm, optimize_module};

/// What came of some tests.
#[derive(Debug, Default)]
pub struct Report {
    /// Assertions that held.
    pub passed: usize,
    /// One for each test that failed, or one without a test when the module itself did.
    pub failures: Vec<RunError>,
    /// How long each test took, if that was asked for.
    pub times: Vec<(String, Duration)>,
}

pub struct Tests<'a> {
    chunk: Chunk,
    interner: &'a Interner,
    host: Option<Arc<HostEnv>>,
    jit: JitOptions,
}

impl<'a> Tests<'a> {
    pub fn compile(
        module: &Module,
        typed: &TypedModule,
        interner: &'a mut Interner,
        base_dir: impl Into<PathBuf>,
        host: Option<Arc<HostEnv>>,
        jit: JitOptions,
    ) -> Self {
        let mut module = module.clone();
        let meta = optimize_module(&mut module, typed, interner);
        let chunk = Compiler::with_base(interner, typed, false, base_dir)
            .with_opt_meta(meta)
            .compile_tests(&module);
        Self {
            chunk,
            interner,
            host,
            jit,
        }
    }

    /// Whether every run of the tests gives the same: they touch nothing outside the program,
    /// and nothing runs beside anything else.
    pub fn repeat_themselves(&self, typed: &TypedModule, rules: &Rules) -> bool {
        let side_by_side = |op: &Op| {
            matches!(
                op,
                Op::Spawn(_) | Op::Await | Op::ScopeEnter | Op::ParEachBegin(_)
            )
        };
        if self.chunk.ops.iter().any(side_by_side) {
            return false;
        }
        let usage = Usage::of(&self.chunk, typed, self.interner, rules);
        let tests = 0..self.chunk.tests.len();
        usage.of_module().is_empty() && tests.into_iter().all(|test| usage.of_test(test).is_empty())
    }

    /// The files that became part of the program with `embed`.
    pub fn embeds(&self) -> &[PathBuf] {
        &self.chunk.embeds
    }

    /// Run every test. One that fails does not keep the others from running: the program starts
    /// again behind it. With `timed`, every test has a run of its own.
    pub fn run(&self, timed: bool) -> Report {
        let mut report = Report::default();
        let count = self.chunk.tests.len();
        if timed {
            for test in 0..count {
                let start = Instant::now();
                let failed = self.run_from(test, test + 1, &mut report).is_some();
                let name = self.interner.resolve(self.chunk.tests[test].name);
                report.times.push((name.to_owned(), start.elapsed()));
                if failed && report.failures.last().is_some_and(|f| f.test.is_none()) {
                    break;
                }
            }
            return report;
        }
        let mut first = 0;
        loop {
            match self.run_from(first, count, &mut report) {
                Some(failed) if failed + 1 < count => first = failed + 1,
                _ => return report,
            }
        }
    }

    /// Run the tests `first..end`. The number of the one that failed; `end` when it was none of
    /// them but the module around them.
    fn run_from(&self, first: usize, end: usize, report: &mut Report) -> Option<usize> {
        let mut chunk = self.chunk.clone();
        // The tests follow each other, and the last one runs into the end of the program.
        let after = chunk.tests.get(end).map(|test| test.entry);
        if let (Some(from), Some(to)) = (chunk.tests.first(), chunk.tests.get(first))
            && first > 0
        {
            chunk.ops[from.entry as usize] = Op::Jump(to.entry);
        }
        if let Some(after) = after {
            chunk.ops[after as usize] = Op::Halt;
        }
        let entries: Vec<u32> = chunk.tests.iter().map(|test| test.entry).collect();
        let mut vm = Vm::new(chunk, self.interner);
        vm.set_jit(self.jit);
        if let Some(host) = &self.host {
            vm.set_host(Arc::clone(host));
        }
        let outcome = vm.run();
        report.passed += vm.tests_passed();
        let error = outcome.err()?;
        let at = vm.outermost_op();
        let failed = entries.iter().rposition(|entry| *entry as usize <= at);
        report.failures.push(vm.failure(error));
        Some(failed.unwrap_or(end))
    }
}
