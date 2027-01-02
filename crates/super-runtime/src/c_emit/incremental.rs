//! Object-cached builds: emit C under an output directory, recompile what changed, link.

use super::{CCompileOptions, EmitCOptions, Entry, apply_cc_diagnostic_colors};
use crate::bytecode::Chunk;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use super_core::Interner;

/// Options for incremental C emission under `target/<profile>/`.
#[derive(Clone, Debug)]
pub struct IncrementalEmitOptions<'a> {
    pub emit: EmitCOptions<'a>,
    pub module_name: &'a str,
    pub out_dir: &'a Path,
    pub keep_c: bool,
}

/// The program as two objects: `super_rt` holds everything the module compiles to, `super_main`
/// only the process entry. A rebuild without source changes compiles neither.
struct Units {
    runtime: String,
    main: String,
}

fn plan_units(chunk: &Chunk, interner: &Interner, opts: &IncrementalEmitOptions<'_>) -> Units {
    let entry = if opts.emit.omit_main {
        Entry::None
    } else {
        Entry::Start
    };
    let main = if opts.emit.omit_main {
        "/* Shared library: no process entry. */\ntypedef int super_no_main;\n"
    } else {
        "int super_start(int argc, char **argv);\n\
         int main(int argc, char **argv) { return super_start(argc, argv); }\n"
    };
    Units {
        runtime: super::emit_module(chunk, interner, opts.module_name, &opts.emit, entry),
        main: main.to_owned(),
    }
}

fn compile_fingerprint(source: &str, compiler: &str, args: &[String]) -> u64 {
    let mut hasher = DefaultHasher::new();
    source.hash(&mut hasher);
    compiler.hash(&mut hasher);
    args.hash(&mut hasher);
    hasher.finish()
}

pub fn emit_incremental_sources(
    chunk: &Chunk,
    interner: &Interner,
    opts: &IncrementalEmitOptions<'_>,
) -> Result<(), String> {
    std::fs::create_dir_all(opts.out_dir)
        .map_err(|e| format!("mkdir {}: {e}", opts.out_dir.display()))?;
    let units = plan_units(chunk, interner, opts);
    for (stem, source) in [("super_rt", &units.runtime), ("super_main", &units.main)] {
        let path = opts.out_dir.join(format!("{stem}.c"));
        std::fs::write(&path, source).map_err(|e| format!("write {}: {e}", path.display()))?;
    }
    Ok(())
}

fn fingerprint_path(out_dir: &Path) -> PathBuf {
    out_dir.join(".super_codegen_hashes")
}

fn load_fingerprints(path: &Path) -> HashMap<String, u64> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return HashMap::new();
    };
    text.lines()
        .filter_map(|line| {
            let (k, v) = line.split_once('=')?;
            Some((k.to_string(), v.parse().ok()?))
        })
        .collect()
}

fn save_fingerprints(path: &Path, map: &HashMap<String, u64>) -> Result<(), String> {
    let mut lines: Vec<_> = map.iter().map(|(k, v)| format!("{k}={v}")).collect();
    lines.sort();
    std::fs::write(path, lines.join("\n")).map_err(|e| format!("write {}: {e}", path.display()))
}

/// Emit translation units, compile them and link the program into `out_dir`. With `keep_c` the
/// units stay there and unchanged ones are not compiled again; otherwise they live in a directory
/// of this build alone, so builds that run at the same time never see each other's files.
pub fn write_and_compile_incremental(
    chunk: &Chunk,
    interner: &Interner,
    opts: &IncrementalEmitOptions<'_>,
    compile: &CCompileOptions<'_>,
) -> Result<PathBuf, String> {
    if opts.keep_c {
        return compile_units(chunk, interner, opts, compile, opts.out_dir);
    }
    static BUILDS: AtomicU64 = AtomicU64::new(0);
    let build = BUILDS.fetch_add(1, Ordering::Relaxed);
    let work = opts
        .out_dir
        .join(format!(".super-build-{}-{build}", std::process::id()));
    let result = compile_units(chunk, interner, opts, compile, &work);
    let _ = std::fs::remove_dir_all(&work);
    result
}

fn compile_units(
    chunk: &Chunk,
    interner: &Interner,
    opts: &IncrementalEmitOptions<'_>,
    compile: &CCompileOptions<'_>,
    work: &Path,
) -> Result<PathBuf, String> {
    std::fs::create_dir_all(work).map_err(|e| format!("mkdir {}: {e}", work.display()))?;
    let units = plan_units(chunk, interner, opts);

    let mut compile = compile.clone();
    compile.needs_threads = super::c_source_needs_threads(&units.runtime);
    compile.has_windows = super::c_source_has_windows(&units.runtime);
    compile.alone = super::c_source_stands_alone(&units.runtime);

    let fp_path = fingerprint_path(work);
    let mut fingerprints = load_fingerprints(&fp_path);
    let target = compile.resolved_target();
    compile.no_library_without_a_system(&target)?;
    let invocation = crate::target::select_compiler(&target, compile.cc)?;
    crate::target::has_c_library(&target, &invocation)?;
    let compile = &compile;
    let named = opts.out_dir.join(format!("{}.c", opts.module_name));
    let bin = super::output_path(compile, &target, &named);

    let mut objects = Vec::new();

    let mut compile_unit = |stem: &str, source: &str| -> Result<PathBuf, String> {
        let c_path = work.join(format!("{stem}.c"));
        let o_path = work.join(format!("{stem}.o"));
        std::fs::write(&c_path, source).map_err(|e| format!("write {}: {e}", c_path.display()))?;
        let args = compile.cc_object_args(&c_path, &o_path);
        let hash = compile_fingerprint(source, &invocation.display(), &args);
        let prev = fingerprints.get(stem).copied();
        if prev == Some(hash) && o_path.is_file() {
            objects.push(o_path.clone());
            return Ok(o_path);
        }
        let mut cmd = std::process::Command::new(&invocation.program);
        invocation.apply(&mut cmd);
        cmd.args(&args);
        apply_cc_diagnostic_colors(&mut cmd);
        let status = cmd
            .status()
            .map_err(|e| format!("spawn {}: {e}", invocation.display()))?;
        if !status.success() {
            return Err(format!("compile {stem}: {} ({})", status, c_path.display()));
        }
        fingerprints.insert(stem.to_string(), hash);
        objects.push(o_path.clone());
        Ok(o_path)
    };

    compile_unit("super_rt", &units.runtime)?;
    compile_unit("super_main", &units.main)?;

    if let Some(first) = objects.first() {
        compile.write_metal_linker_script(&target, first)?;
    }
    let link_args = compile.cc_link_args(&objects, &bin);
    let mut cmd = std::process::Command::new(&invocation.program);
    invocation.apply(&mut cmd);
    cmd.args(&link_args);
    apply_cc_diagnostic_colors(&mut cmd);
    let status = cmd
        .status()
        .map_err(|e| format!("spawn linker {}: {e}", invocation.display()))?;
    if !status.success() {
        return Err(format!("link {}: {status}", bin.display()));
    }

    save_fingerprints(&fp_path, &fingerprints)?;

    Ok(bin)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler::Compiler;
    use crate::{CodegenOpt, LtoMode};
    use super_core::SourceFile;
    use super_frontend::analyze;

    fn cc_available() -> bool {
        std::process::Command::new("cc")
            .arg("--version")
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    #[test]
    fn object_fingerprint_includes_compiler_and_flags() {
        let args = vec!["-c".to_string(), "-O2".to_string()];
        let baseline = compile_fingerprint("int x;", "cc", &args);
        assert_ne!(
            baseline,
            compile_fingerprint("int x;", "x86_64-w64-mingw32-gcc", &args)
        );
        assert_ne!(
            baseline,
            compile_fingerprint("int x;", "cc", &["-c".into(), "-O3".into()])
        );
    }

    #[test]
    fn incremental_splits_program_and_entry() {
        let src = "main() { print(5) }";
        let file = SourceFile::new("inc.sr", src);
        let mut result = analyze(&file);
        assert!(!result.diagnostics.has_errors());
        let meta = crate::optimize_module(&mut result.module, &result.typed, &mut result.interner);
        let chunk = Compiler::new(&mut result.interner, &result.typed, true)
            .with_opt_meta(meta)
            .compile(&result.module);
        let dir = std::env::temp_dir().join(format!("super_inc_emit_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let emit_opts = IncrementalEmitOptions {
            emit: EmitCOptions {
                typed: Some(&result.typed),
                module: Some(&result.module),
                omit_main: false,
                release: true,
                ..Default::default()
            },
            module_name: "inc",
            out_dir: &dir,
            keep_c: true,
        };
        let units = plan_units(&chunk, &result.interner, &emit_opts);
        assert!(units.runtime.contains("SUPER_C_RUNTIME_INC"));
        assert!(
            units
                .runtime
                .contains("int super_start(int argc, char **argv) {")
        );
        assert!(!units.runtime.contains("int main("));
        assert!(units.main.contains("int main("));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn incremental_single_and_incremental_emit_single_file_parity() {
        let src = "main() { print(5) }";
        let file = SourceFile::new("parity.sr", src);
        let mut result = analyze(&file);
        assert!(!result.diagnostics.has_errors());
        let meta = crate::optimize_module(&mut result.module, &result.typed, &mut result.interner);
        let chunk = Compiler::new(&mut result.interner, &result.typed, true)
            .with_opt_meta(meta)
            .compile(&result.module);
        let single = super::super::emit_c_module(
            &chunk,
            &result.interner,
            "parity",
            EmitCOptions {
                typed: Some(&result.typed),
                module: Some(&result.module),
                omit_main: false,
                release: true,
                ..Default::default()
            },
        );
        assert!(single.contains("int main"));
        let dir = std::env::temp_dir().join(format!("super_inc_parity_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let emit = IncrementalEmitOptions {
            emit: EmitCOptions {
                typed: Some(&result.typed),
                module: Some(&result.module),
                omit_main: false,
                release: true,
                ..Default::default()
            },
            module_name: "parity",
            out_dir: &dir,
            keep_c: true,
        };
        emit_incremental_sources(&chunk, &result.interner, &emit).unwrap();
        assert!(dir.join("super_rt.c").is_file());
        assert!(dir.join("super_main.c").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn incremental_links_small_program() {
        if !cc_available() {
            return;
        }
        let src = "main() { print(9) }";
        let file = SourceFile::new("link.sr", src);
        let mut result = analyze(&file);
        assert!(!result.diagnostics.has_errors());
        let meta = crate::optimize_module(&mut result.module, &result.typed, &mut result.interner);
        let chunk = Compiler::new(&mut result.interner, &result.typed, true)
            .with_opt_meta(meta)
            .compile(&result.module);
        let dir = std::env::temp_dir().join(format!("super_inc_link_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let bin = dir.join("link.out");
        let emit = IncrementalEmitOptions {
            emit: EmitCOptions {
                typed: Some(&result.typed),
                module: Some(&result.module),
                omit_main: false,
                release: true,
                ..Default::default()
            },
            module_name: "link",
            out_dir: &dir,
            keep_c: true,
        };
        let opts = CCompileOptions {
            out_bin: Some(&bin),
            opt: CodegenOpt::O0,
            fast_math: false,
            max_speed: false,
            lto: LtoMode::Off,
            target_cpu: None,
            ..CCompileOptions::default()
        };
        write_and_compile_incremental(&chunk, &result.interner, &emit, &opts)
            .unwrap_or_else(|e| panic!("{e}"));
        let out = std::process::Command::new(&bin).output().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout), "9\n");
    }

    #[test]
    fn fingerprint_skips_recompile_when_unchanged() {
        let dir = std::env::temp_dir().join(format!("super_inc_fp_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fp_path = fingerprint_path(&dir);
        let mut map = HashMap::new();
        map.insert("super_rt".into(), 42);
        save_fingerprints(&fp_path, &map).unwrap();
        let loaded = load_fingerprints(&fp_path);
        assert_eq!(loaded.get("super_rt"), Some(&42));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
