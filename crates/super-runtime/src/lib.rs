//! Runtime: bytecode VM with its task scheduler and JIT, and native code emitters.

#![deny(unsafe_op_in_unsafe_fn)]
// Style lints the emitters and optimizer opt out of: index loops walk several
// parallel op arrays, emitter entry points take many independent knobs, and
// error values stay unboxed because the error path is cold.
#![allow(
    clippy::needless_range_loop,
    clippy::result_large_err,
    clippy::result_unit_err,
    clippy::too_many_arguments,
    clippy::type_complexity,
    clippy::wrong_self_convention
)]

pub mod aot_host;
pub mod apart;
pub mod bytecode;
pub mod c_codegen;
pub mod c_emit;
pub mod c_keywords;
pub mod compiler;
mod drops;
pub mod entries;
pub mod escape_region;
pub mod fields;
pub mod host;
pub mod image;
pub mod jit;
mod law_exec;
mod law_host;
mod law_setup;
mod law_sym;
pub mod list;
mod moves;
pub mod native;
pub mod opt;
mod own;
pub mod places;
mod plain_drops;
pub mod reload;
mod reshape;
pub mod sched;
pub mod services;
mod shapes;
mod stacks;
pub mod target;
pub mod testing;
pub mod text;
pub mod traits;
pub mod value;
pub mod vm;

pub use bytecode::{Chunk, Op, OptNoteKind};
pub use c_emit::{
    BuildProfile, CCompileOptions, CodegenOpt, DEFAULT_OUTLINE_STMT_THRESHOLD, EmitCOptions,
    IncrementalEmitOptions, Linking, LtoMode, ProfileOverrides, ResolvedProfile, emit_c,
    emit_c_module, emit_incremental_sources, resolve_profile, syntax_check_c,
    write_and_compile_incremental, write_and_maybe_compile, write_and_maybe_compile_with,
};
pub use c_keywords::{C_KEYWORDS, c_ident, is_c_keyword};
pub use compiler::Compiler;
pub use compiler::check_calls;
pub use entries::{Case, Entries, Label};
pub use escape_region::{
    AllocSiteFacts, EscapeClass, EscapeEdge, EscapeSummary, SiteClass, classify_module,
    classify_module_summary, classify_promote_everything, classify_site,
};
pub use host::{ExtSliceBinding, HostCallback, HostEnv, MathFn, parse_layout_descriptor};
pub use image::{Program, SourceMap};
pub use jit::{JitOptions, JitStats};
pub use law_exec::VmLawExecutor;
pub use opt::{OptMeta, OptStats, disassemble, escape_birth_region, optimize_module, peephole};
pub use reload::{Change, Report, Reset, Session, Version};
pub use sched::{Channel, Scheduler, SharedCell, SharedInt, TaskHandle};
pub use stacks::{
    conn_enter as vm_conn_enter, conn_leave as vm_conn_leave, conn_stats as vm_conn_stats,
    req_enter as vm_req_enter, req_leave as vm_req_leave, req_stats as vm_req_stats,
};
pub use target::{
    Arch, CcInvocation, CcKind, CompileTarget, Env, KNOWN_TARGETS, Os, TargetCatalogEntry, Vendor,
    format_catalog, select_compiler,
};
pub use text::Text;
pub use value::{ExtField, ExtKind, Floats, Value};
pub use vm::{RunError, TraceFrame, Vm, VmError, VmResult};

use super_core::Interner;
use super_frontend::ast::Module;
use super_frontend::sema::TypedModule;

/// Compile a typed module to bytecode and execute it.
pub fn run_module(
    module: &Module,
    typed: &TypedModule,
    interner: &mut Interner,
    strip_tests: bool,
) -> VmResult<Value> {
    run_module_in(module, typed, interner, strip_tests, ".")
}

/// Like [`run_module`], but resolve `embed` paths relative to `base_dir`.
pub fn run_module_in(
    module: &Module,
    typed: &TypedModule,
    interner: &mut Interner,
    strip_tests: bool,
    base_dir: impl Into<std::path::PathBuf>,
) -> VmResult<Value> {
    Ok(run_module_with_host(
        module,
        typed,
        interner,
        strip_tests,
        base_dir,
        None,
    )?)
}

/// Like [`run_module_in`], optionally attaching a [`HostEnv`] for Tier-1 syscalls.
pub fn run_module_with_host(
    module: &Module,
    typed: &TypedModule,
    interner: &mut Interner,
    strip_tests: bool,
    base_dir: impl Into<std::path::PathBuf>,
    host: Option<std::sync::Arc<HostEnv>>,
) -> Result<Value, RunError> {
    let mut module = module.clone();
    let meta = optimize_module(&mut module, typed, interner);
    let compiler = Compiler::with_base(interner, typed, strip_tests, base_dir).with_opt_meta(meta);
    let chunk = compiler.compile(&module);
    let _ = &module; // optimized AST is what we compile
    let mut vm = Vm::new(chunk, interner);
    if let Some(h) = host {
        vm.set_host(h);
    }
    let outcome = vm.run();
    outcome.map_err(|e| vm.failure(e))
}

/// Compile and run only `test` blocks; returns number of tests passed.
pub fn run_tests(module: &Module, typed: &TypedModule, interner: &mut Interner) -> VmResult<usize> {
    run_tests_in(module, typed, interner, ".")
}

pub fn run_tests_in(
    module: &Module,
    typed: &TypedModule,
    interner: &mut Interner,
    base_dir: impl Into<std::path::PathBuf>,
) -> VmResult<usize> {
    Ok(run_tests_with_host(
        module, typed, interner, base_dir, None,
    )?)
}

/// Like [`run_tests_in`], optionally attaching a [`HostEnv`] for Tier-1 syscalls.
pub fn run_tests_with_host(
    module: &Module,
    typed: &TypedModule,
    interner: &mut Interner,
    base_dir: impl Into<std::path::PathBuf>,
    host: Option<std::sync::Arc<HostEnv>>,
) -> Result<usize, RunError> {
    let jit = JitOptions::from_env();
    run_tests_with_jit(module, typed, interner, base_dir, host, jit)
}

/// Like [`run_tests_with_host`], with a say in when native code is used.
pub fn run_tests_with_jit(
    module: &Module,
    typed: &TypedModule,
    interner: &mut Interner,
    base_dir: impl Into<std::path::PathBuf>,
    host: Option<std::sync::Arc<HostEnv>>,
    jit: JitOptions,
) -> Result<usize, RunError> {
    let tests = testing::Tests::compile(module, typed, interner, base_dir, host, jit);
    let report = tests.run(false);
    match report.failures.into_iter().next() {
        Some(failure) => Err(failure),
        None => Ok(report.passed),
    }
}
