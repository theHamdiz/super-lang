//! Zero-allocation frontend: lex → parse → single-pass sema.

#![deny(unsafe_op_in_unsafe_fn)]

pub mod ast;
pub mod bench_purity;
mod cases;
pub mod cfg;
mod contracts;
mod decode;
mod defaults;
pub mod embed;
pub mod format;
pub mod generics;
pub mod intrinsics;
pub mod layout;
pub mod lexer;
pub mod lint;
pub mod macros;
mod members;
pub mod meta;
pub mod modules;
pub mod parser;
pub mod refine;
mod replace;
pub mod routes;
pub mod scopes;
pub mod sema;
pub mod services;
mod state;
pub mod template;
pub mod text;
pub mod token;
pub mod verify;
pub mod walk;

use super_core::{Diagnostics, Interner, SourceFile};

pub use ast::{Ast, Module};
pub use bench_purity::{
    BenchHostBanProof, HostBanViolation, LAW_BENCH_001, LAW_BENCH_001_NAME, LAW_BENCH_001_TITLE,
    check_benchmark_file, check_source_bans_host, find_benchmarks_root, path_is_benchmark_source,
    prove_law_bench_001,
};
pub use cfg::CfgContext;
pub use lexer::Lexer;
pub use meta::{CtValue, MetaCache, MetaEngine};
pub use modules::{
    ImportTarget, ProjectAnalyze, StdlibModuleMeta, SymbolOrigin, analyze_next_version,
    analyze_project, analyze_project_buffers, analyze_project_text,
    analyze_project_text_with_paths, analyze_project_text_with_paths_and_cfg,
    analyze_project_with_paths, analyze_project_with_paths_and_cfg, find_std_root,
    find_std_root_for_entry, find_std_root_from_env, find_std_root_near, module_disk_path,
    module_source_text, std_embedded_source, stdlib_import_next_segments, stdlib_module_catalog,
    stdlib_module_catalog_for, stdlib_use_completions, stdlib_use_completions_for,
    stdlib_use_line_for_manifest,
};
pub use parser::Parser;
pub use sema::{SemanticAnalyzer, TypedModule};
pub use token::{Token, TokenKind};
pub use verify::{
    Counterexample, DEFAULT_VERIFY_TIMEOUT_MS, DischargeTier, LawExecutor, LawResult, Outcome,
    Samples, SolverKind, VerifyOptions, VerifyReport, collect_verify_items,
    discover_law_proof_files, format_laws_lock, is_verify_sidecar, law_jobs, parse_laws_lock,
    resolve_sidecar_primary, verify_module,
};

/// Lex, parse, expand macros and `#` metaprogramming, and type-check a source file.
/// Prefer [`analyze_project`] for real files so `use` / `std.*` resolve.
pub fn analyze(source: &SourceFile) -> AnalyzeResult {
    let mut interner = Interner::with_capacity(256);
    let mut diagnostics = Diagnostics::new();
    let tokens = Lexer::new(&source.text, &mut interner, &mut diagnostics).tokenize();
    let mut parser = Parser::new(&tokens, &source.text, &mut interner, &mut diagnostics);
    let mut module = parser.parse_module();
    cfg::strip_cfg_items(
        &mut module,
        &interner,
        &mut diagnostics,
        &CfgContext::host(),
    );
    macros::expand_module(&mut module, &mut interner, &mut diagnostics);
    let (typed, meta_cache) =
        check_module(&mut module, 0, &mut interner, &mut diagnostics, |_, _| {});
    AnalyzeResult {
        module,
        typed,
        interner,
        diagnostics,
        tokens,
        meta_cache,
    }
}

/// Make generic types, run `#` metaprogramming and check the types of a module whose names are
/// resolved. `prepare` gets the checker and the position of the first item of the entry file.
pub(crate) fn check_module(
    module: &mut Module,
    local_start: usize,
    interner: &mut Interner,
    diagnostics: &mut Diagnostics,
    prepare: impl Fn(&mut SemanticAnalyzer, usize),
) -> (TypedModule, MetaCache) {
    let mut local_start = local_start;
    members::prepare(module, &mut local_start, interner, diagnostics);
    let mut told = generics::Told::default();
    let made = generics::made_for_types(&mut module.items, interner);
    let before = (!made.is_empty()).then(|| (module.clone(), diagnostics.clone()));
    loop {
        let local_start =
            generics::expand(module, local_start, &made, &mut told, interner, diagnostics);
        defaults::report_endless(module, interner, diagnostics);
        refine::add_checks(module, interner, diagnostics);
        decode::add_decoders(module, interner, diagnostics);
        cases::add_makers(module, interner, diagnostics);
        let (meta_cache, told_before) =
            meta::rounds::expand(module, interner, diagnostics, |sema| {
                prepare(sema, local_start);
            });
        template::check_module_templates(module, interner, diagnostics);
        lint::check_captures(module, interner, diagnostics);
        let mut sema = SemanticAnalyzer::new(interner, diagnostics);
        prepare(&mut sema, local_start);
        let mut typed = sema.analyze(module);
        // What rests on a type that is not known yet waits until nothing else is new.
        let (told_now, told_late) = (
            std::mem::take(&mut typed.told),
            std::mem::take(&mut typed.told_late),
        );
        if let Some((parsed, reported)) = &before
            && (told.learn(told_now)
                || told.learn(told_late)
                || told_before.is_some_and(|before| told.learn(before)))
        {
            module.clone_from(parsed);
            diagnostics.clone_from(reported);
            continue;
        }
        generics::settle(module, &typed.instances);
        refine::erase(module);
        diagnostics.syntax_first();
        return (typed, meta_cache);
    }
}

pub struct AnalyzeResult {
    pub module: Module,
    pub typed: TypedModule,
    pub interner: Interner,
    pub diagnostics: Diagnostics,
    pub tokens: Vec<Token>,
    pub meta_cache: MetaCache,
}
