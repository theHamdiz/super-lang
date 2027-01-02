//! Super CLI toolchain: run, test, build, install, clean, check, lsp, mcp, bindgen.

mod bindgen;
mod clean;
mod pkg;
mod pod_archive;
mod project;
mod ship;
mod testing;
mod ui;
mod watch;

use clap::{Args, CommandFactory, Parser, Subcommand};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use super_core::SourceFile;
use super_frontend::services::Services;
use super_frontend::{
    CfgContext, ProjectAnalyze, SolverKind, VerifyOptions, analyze_next_version,
    analyze_project_with_paths_and_cfg, check_benchmark_file, find_benchmarks_root,
    format_laws_lock, parse_laws_lock, path_is_benchmark_source, prove_law_bench_001,
    verify_module,
};
use super_host::default_host_env;
use super_runtime::{
    Compiler, EmitCOptions, IncrementalEmitOptions, JitOptions, ResolvedProfile, VmLawExecutor,
    disassemble, emit_c_module, emit_incremental_sources, optimize_module, run_module_with_host,
    syntax_check_c, write_and_compile_incremental, write_and_maybe_compile_with,
};

#[global_allocator]
static HEAP: super_host::heap::Counting = super_host::heap::Counting;

#[derive(Parser, Debug)]
#[command(
    name = "super",
    version,
    about = "The compiler and package manager for the Super language",
    long_about = "Build, run, test, install, and clean Super programs.\n\n\
`super install` (`super i`) ships a native release binary onto PATH.\n\
`super uninstall` (`super u`) removes a binary installed that way.\n\
`super list` and `super which` show those binaries.\n\
`super clean` removes target/ artifacts (`-d` debug, `-r` release, `-a` all).\n\
`super check` (`super c`) type-checks and syntax-checks the emitted C.\n\
`super verify` (`super v`) discharges #law invariants (zero runtime overhead).\n\
`super targets` lists every compile destination (linux/windows/macos/wasm/…).\n\
`super mcp` starts the local agent knowledge MCP server.\n\
`super help` and `super help <COMMAND>` print usage.",
    disable_help_subcommand = false,
    arg_required_else_help = true
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

/// Native code generation and link settings, shared by `build` and `emit-c`.
#[derive(Args, Debug)]
struct NativeOpts {
    #[command(flatten)]
    features: FeatureOpts,
    /// Release profile: `-O3`, fat LTO, strip, `-march=native`, unroll
    #[arg(short = 'r', long)]
    release: bool,
    /// Debug profile: `-O0 -g`, tests kept
    #[arg(short = 'd', long, visible_alias = "dev")]
    debug: bool,
    /// Named profile: `dev`, `test`, `release`, `size`, `fast`
    #[arg(long, value_name = "NAME")]
    profile: Option<String>,
    /// Optimization level: `0`, `1`, `2`, `3`, `s`, `z`, `g`, `fast`
    #[arg(short = 'O', long = "opt", value_name = "LEVEL")]
    opt: Option<String>,
    /// Link-time optimization: `off`, `thin`, or `fat`. `--lto` alone means thin.
    #[arg(
        long,
        value_name = "MODE",
        num_args = 0..=1,
        default_missing_value = "thin"
    )]
    lto: Option<String>,
    /// Strip symbols from the linked binary (`-s`)
    #[arg(short = 's', long)]
    strip: bool,
    /// Keep symbols even when the profile strips them
    #[arg(long, conflicts_with = "strip")]
    no_strip: bool,
    /// Emit debug info (`-g`)
    #[arg(short = 'g', long = "debug-info")]
    debug_info: bool,
    /// Link the C library into the program in any case (`-static`). Without this option, the profiles
    /// release, size and fast do so on Linux where the program needs nothing else of the system
    #[arg(long = "static", conflicts_with_all = ["shared", "no_static"])]
    static_link: bool,
    /// Use the C library of the system, also where the profile or Pod.toml says otherwise
    #[arg(long = "no-static", conflicts_with = "static_link")]
    no_static: bool,
    /// `-march` CPU. Bare `--target-cpu` means `native`. `generic` omits `-march`.
    #[arg(
        long,
        visible_alias = "march",
        value_name = "CPU",
        num_args = 0..=1,
        default_missing_value = "native"
    )]
    target_cpu: Option<String>,
    /// Compile destination triple (`native`, `wasm32-wasi`, `aarch64-unknown-linux-gnu`, …).
    ///
    /// Overrides `[build] target` / `[build] targets`. See `super targets`.
    #[arg(long = "target", value_name = "TRIPLE")]
    target: Option<String>,
    /// Enable `-ffast-math` (on for `fast` only): floats are no longer IEEE
    #[arg(long)]
    fast_math: bool,
    /// Disable `-ffast-math`
    #[arg(long, conflicts_with = "fast_math")]
    no_fast_math: bool,
    /// Extra linker argument, repeated. Bare tokens are passed as `-Wl,<ARG>`.
    #[arg(long = "link-arg", value_name = "ARG")]
    link_args: Vec<String>,
    /// Build a shared library (`.so` / `.dylib` / `.dll`)
    #[arg(long)]
    shared: bool,
    /// C codegen split: `incremental` (default) or `single` (one `.c` file).
    #[arg(long = "codegen-units", value_name = "MODE")]
    codegen_units: Option<String>,
    /// Keep generated `.c` / `.o` under `target/<profile>/` after linking.
    #[arg(long = "keep-c")]
    keep_c: bool,
    /// Discard intermediate `.c` / `.o` after a successful link (default).
    #[arg(long = "no-keep-c", conflicts_with = "keep_c")]
    no_keep_c: bool,
    /// Max C statements per function before outlining (`0` disables; default 1500).
    #[arg(long = "outline-stmt-threshold", value_name = "N")]
    outline_stmt_threshold: Option<usize>,
}

#[derive(Args, Clone, Debug, Default)]
struct FeatureOpts {
    /// Enable comma-separated Pod features. May be repeated.
    #[arg(long, value_name = "FEATURE", value_delimiter = ',')]
    features: Vec<String>,
    /// Enable every feature declared in `[features]`.
    #[arg(long, conflicts_with = "features")]
    all_features: bool,
    /// Do not enable the `[features].default` set.
    #[arg(long)]
    no_default_features: bool,
}

impl NativeOpts {
    fn choices<'a>(
        &'a self,
        std: Option<&'a str>,
        cc: Option<&'a str>,
        out: Option<&'a Path>,
        c23: bool,
    ) -> pkg::CliBuildChoices<'a> {
        let strip = if self.no_strip {
            Some(false)
        } else if self.strip {
            Some(true)
        } else {
            None
        };
        let fast_math = if self.no_fast_math {
            Some(false)
        } else if self.fast_math {
            Some(true)
        } else {
            None
        };
        pkg::CliBuildChoices {
            release: self.release,
            debug: self.debug,
            profile: self.profile.as_deref(),
            opt: self.opt.as_deref(),
            lto: self.lto.as_deref(),
            strip,
            debug_info: self.debug_info.then_some(true),
            fast_math,
            static_link: if self.no_static {
                Some(false)
            } else if self.static_link {
                Some(true)
            } else {
                None
            },
            target_cpu: self.target_cpu.as_deref(),
            link_args: &self.link_args,
            shared: self.shared,
            c23,
            std,
            cc,
            out,
            backend: None,
            mode: None,
            target: self.target.as_deref(),
            force_native: false,
            codegen_units: self
                .codegen_units
                .as_deref()
                .and_then(|raw| pkg::CodegenUnits::parse(raw).ok()),
            keep_c: if self.no_keep_c {
                Some(false)
            } else if self.keep_c {
                Some(true)
            } else {
                None
            },
            outline_stmt_threshold: self.outline_stmt_threshold,
            features: &self.features.features,
            all_features: self.features.all_features,
            no_default_features: self.features.no_default_features,
        }
    }
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Create a new Super Pod (`Pod.toml`)
    New {
        /// Pod name and destination directory
        name: String,
        /// Create a reusable library Pod (`kind = "lib"`)
        #[arg(long, group = "kind")]
        lib: bool,
        /// Create an executable Pod (`kind = "bin"`, the default)
        #[arg(long, group = "kind")]
        bin: bool,
        /// Create a comptime macro Pod (`kind = "macro"`)
        #[arg(long = "macro", group = "kind")]
        macro_pod: bool,
    },
    /// Initialize a Super Pod in the current directory
    Init {
        /// Create a reusable library Pod
        #[arg(long, group = "init_kind")]
        lib: bool,
        /// Create an executable Pod (the default)
        #[arg(long, group = "init_kind")]
        bin: bool,
        /// Create a comptime macro Pod
        #[arg(long = "macro", group = "init_kind")]
        macro_pod: bool,
    },
    /// Lint Super sources with named rules (`super lint --rules` lists them)
    Lint {
        /// Files or directories
        #[arg(default_value = ".")]
        paths: Vec<PathBuf>,
        /// Apply the safe mechanical fixes (S007, S008) in place
        #[arg(long)]
        fix: bool,
        /// Print the rule table and exit
        #[arg(long)]
        rules: bool,
        /// TOML file with a `[lint]` table, used instead of each file's Pod.toml
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// Format Super source files in place (`-` formats stdin to stdout)
    Fmt {
        /// Files or directories; `-` reads stdin and writes stdout
        #[arg(default_value = ".")]
        paths: Vec<PathBuf>,
        /// Do not write; exit 1 and list the files that are not formatted
        #[arg(long)]
        check: bool,
    },
    /// Generate Markdown API documentation from `///` comments
    Doc {
        #[arg(default_value = ".")]
        path: PathBuf,
    },
    /// Add a path or Git dependency to Pod.toml
    Add { package: String },
    /// Say what each function can touch: files, net, env, process, clock, random, console,
    /// screen, native
    Uses {
        /// A Super file, or a directory with a Pod.toml
        #[arg(default_value = ".")]
        path: PathBuf,
    },
    /// Remove a dependency from Pod.toml
    Remove { package: String },
    /// Update dependencies and rewrite Pod.lock
    Update,
    /// Fetch dependencies and write Pod.lock
    Fetch,
    /// Copy resolved dependencies into vendor/
    Vendor,
    /// Publish the current Pod into the local filesystem registry (`~/.super/registry`)
    Publish,
    /// Pack / extract / verify `.pod` archives (tar+zstd; D2–D4)
    Pod {
        #[command(subcommand)]
        command: PodCmd,
    },
    /// Generate shell completion scripts
    Completions { shell: clap_complete::Shell },
    /// Compile and run a Super program (`super r`).
    /// With no file, uses Pod.toml and src/main.sr at the package root.
    #[command(visible_alias = "r")]
    Run {
        file: Option<PathBuf>,
        /// Run a cached native build (C23) instead of the VM
        #[arg(long)]
        jit: bool,
        /// Stay, and give the program its new code whenever a source file changes. `state` keeps
        /// its values
        #[arg(short = 'w', long, conflicts_with = "jit")]
        watch: bool,
        /// Arguments for the program, after `--` (read them with `host.sys_args()`)
        #[arg(last = true)]
        args: Vec<String>,
    },
    /// Run all Super test blocks under a path
    Test {
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Compile the tests with the C23 backend instead of running them in the VM
        #[arg(long)]
        native: bool,
        /// Only tests whose name contains this text
        #[arg(short, long, value_name = "TEXT")]
        filter: Option<String>,
        /// Only the tests that failed the last time under this path
        #[arg(long, conflicts_with = "native")]
        failed: bool,
        /// Name the tests and run none
        #[arg(long)]
        list: bool,
        /// Show the N tests that took the longest
        #[arg(long, value_name = "N", conflicts_with = "native")]
        slowest: Option<usize>,
        /// Run the tests of unchanged files too, that passed before and touch nothing outside
        #[arg(long)]
        all: bool,
    },
    /// Discharge `#law` invariants (`super v`).
    ///
    /// Each law is reported as `proved` (holds for all inputs), `checked` (no
    /// inputs; executed once), `bounded` (holds for all inputs with arrays and
    /// texts up to the length shown), `tested` (held on sampled inputs),
    /// `falsified` (with a counterexample) or `unproved`. The last two fail.
    /// `#ensures` before a function is a law too. None of them is part of a
    /// built program.
    #[command(visible_alias = "v")]
    Verify {
        /// Source file or package root (default: current Pod entry)
        file: Option<PathBuf>,
        /// Fail if any `#law`, or a helper it calls in its own law file, differs
        /// from `laws.lock` (CI mode)
        #[arg(long)]
        locked_laws: bool,
        /// Also fail laws that are only `bounded` or `tested`
        #[arg(long)]
        require_proved: bool,
        /// `auto` (default), `smt` (prove only), `comptime` (prove by rewriting
        /// only), or `fuzz` (run and sample only)
        #[arg(long, value_name = "SOLVER")]
        solver: Option<String>,
        /// Time budget per law in milliseconds
        #[arg(long, value_name = "MS")]
        timeout: Option<u64>,
        /// How many laws to decide at the same time (default: half of the processors, at most 8)
        #[arg(long, value_name = "N")]
        jobs: Option<std::num::NonZeroUsize>,
        /// Emit a machine-readable JSON report on stdout
        #[arg(long)]
        json: bool,
    },
    /// Type-check a source file or the current package, then syntax-check the emitted C (`super c`).
    ///
    /// A green check means the host C compiler accepts the same C23 translation
    /// `super build` would compile. Diagnostics use the same cyan status colors
    /// as the build steps.
    #[command(visible_alias = "c")]
    Check { file: Option<PathBuf> },
    /// Build a native binary (`super b`).
    ///
    /// The default backend is `c23` and the default mode is `aot`, from
    /// `[build]` in Pod.toml when those keys are set. `-r`
    /// selects the release profile. Host binaries land at
    /// `target/<profile>/<package>`; an explicit `--target` (or
    /// `[build] target` / `targets`) writes
    /// `target/<triple>/<profile>/<package>` (`.wasm` for WebAssembly).
    /// `--mode bytecode` writes a portable `.superb` module instead.
    /// With no file, uses Pod.toml and the Pod entry.
    #[command(visible_alias = "b")]
    Build {
        file: Option<PathBuf>,
        #[command(flatten)]
        native: NativeOpts,
        /// Code generator: `c23` (default) or `vm`; `jit` means `c23`
        #[arg(long, value_name = "BACKEND")]
        backend: Option<String>,
        /// `aot` (default native binary) or `bytecode`; `jit` means `aot`
        #[arg(long, value_name = "MODE")]
        mode: Option<String>,
        /// Transpile to C and compile with the host C compiler
        #[arg(long)]
        c: bool,
        /// Emit C only (no C compile / link step)
        #[arg(long)]
        emit_c: bool,
        /// Force C compile after emit (redundant with `--c`; useful with `--emit-c --cc`)
        #[arg(long)]
        cc: bool,
        /// C compiler binary (default: `cc`); implies `--c`
        #[arg(long, value_name = "BIN", alias = "compiler")]
        cc_bin: Option<String>,
        /// Output path for generated C (default: `<file>.c`)
        #[arg(long, value_name = "PATH")]
        out_c: Option<PathBuf>,
        /// Output path for compiled binary or shared library
        #[arg(short, long, value_name = "PATH")]
        out: Option<PathBuf>,
        /// C language standard (default `c23`, or `[build].std` in Pod.toml)
        #[arg(long = "std", value_name = "STD")]
        c_std: Option<String>,
        /// Compile through the C23 backend (alias for `--c --std c23`)
        #[arg(long)]
        c23: bool,
    },
    /// Install the current program onto PATH at the maximum release profile (`super i`).
    ///
    /// Builds a native C23 binary and forces the release profile to its peak:
    /// `-O3`, fat LTO, `-march=native`, unroll, and strip. Test
    /// blocks are stripped. The executable name is the package name (`name.exe`
    /// on Windows).
    ///
    /// The destination is `--bin-dir`, else `SUPER_INSTALL_DIR`, else the first
    /// user bin already on `PATH` (`~/.local/bin`, `~/bin`, `~/.cargo/bin`),
    /// else `~/.local/bin`. On Windows those directories sit under the user
    /// profile. When Super creates `~/.local/bin` and it is not on `PATH`, it
    /// adds that directory to the user environment: the shell startup file on
    /// Unix (zsh, bash, fish, nushell, or POSIX sh) and the user `Path` on
    /// Windows. A new terminal can then run the program by name.
    ///
    /// Run it inside a package, from any subdirectory, or pass a path. A
    /// workspace is a `Pod.toml` with `[workspace] members`, or a directory
    /// whose children are packages. Every binary member is installed. A library
    /// (no `src/main.sr`) is skipped. Re-running replaces a binary Super
    /// installed. `--force` replaces an executable Super did not install.
    ///
    /// Receipts live in `installed.toml` under `SUPER_DATA_DIR`,
    /// `$XDG_DATA_HOME/super`, `~/.local/share/super`, or `%LOCALAPPDATA%\super`.
    #[command(visible_alias = "i")]
    Install {
        /// Package or workspace directory (default: the current directory)
        path: Option<PathBuf>,
        /// Directory that receives the executable. Overrides `SUPER_INSTALL_DIR`.
        #[arg(long, value_name = "DIR")]
        bin_dir: Option<PathBuf>,
        /// Replace an existing executable that Super did not install
        #[arg(long)]
        force: bool,
    },
    /// Remove a program installed by `super install` (`super u`).
    ///
    /// With no name, uninstalls the package in the current directory. Only
    /// binaries recorded by `super install` are removed. The `PATH` entry itself
    /// stays, so other installed programs keep working.
    #[command(visible_alias = "u")]
    Uninstall {
        /// Installed package name. Defaults to the package around the current directory.
        name: Option<String>,
    },
    /// List programs installed by `super install`.
    ///
    /// Prints name, version, executable path, and package root. A missing file
    /// is marked `(missing)`.
    #[command(visible_alias = "installed")]
    List,
    /// Print the executable path of an installed program.
    ///
    /// With no name, uses the package around the current directory. Prints only
    /// the path, so the result can be used in a script. Exits with an error
    /// when the program is not installed or the file is gone.
    Which {
        /// Installed package name. Defaults to the current package.
        name: Option<String>,
    },
    /// Remove binary artifacts under `target/`. `-a` is the default.
    ///
    /// `-d` / `--debug` removes debug binaries (`target/dev` and `target/debug`).
    /// `-r` / `--release` removes release binaries (`target/release`).
    /// `-a` / `--all` removes the whole `target/` directory, including dev,
    /// test, release, fast, and size. With no flag, `-a` is used.
    ///
    /// Pass a package, a workspace, or omit the path to use the current
    /// directory. A workspace cleans every member.
    Clean {
        /// Package or workspace directory (default: the current directory)
        path: Option<PathBuf>,
        /// Remove debug binaries (`target/dev`, `target/debug`)
        #[arg(short = 'd', long = "debug", conflicts_with_all = ["release", "all"])]
        debug: bool,
        /// Remove release binaries (`target/release`)
        #[arg(short = 'r', long = "release", conflicts_with_all = ["debug", "all"])]
        release: bool,
        /// Remove every profile under `target/` (the default)
        #[arg(short = 'a', long = "all", conflicts_with_all = ["debug", "release"])]
        all: bool,
    },
    /// List every compile destination Super accepts (`--target`, `[build] target`).
    ///
    /// Prints the host triple plus the catalog of linux, windows, macos,
    /// android, freebsd, and WebAssembly (`wasm32-wasi`, `wasm32-unknown-unknown`, …)
    /// destinations. Cross and wasm builds prefer `zig cc` when installed.
    #[command(visible_alias = "triples")]
    Targets,
    /// Emit optimized C AOT source (no compile unless `--cc`)
    EmitC {
        file: Option<PathBuf>,
        #[command(flatten)]
        native: NativeOpts,
        #[arg(short, long, value_name = "PATH")]
        out: Option<PathBuf>,
        #[arg(long)]
        cc: bool,
        #[arg(long, value_name = "BIN", alias = "compiler")]
        cc_bin: Option<String>,
        /// C language standard (default `c23`, or `[build].std` in Pod.toml)
        #[arg(long = "std", value_name = "STD")]
        c_std: Option<String>,
    },
    /// Start language server (stdio)
    Lsp,
    /// Start the embedded MCP knowledge server for coding agents (stdio)
    ///
    /// Speaks Model Context Protocol over newline-delimited JSON-RPC 2.0.
    /// Tools cover language features, algorithms, examples/, and stdlib coverage.
    Mcp,
    /// Time two Super programs on this machine: moving 100 million things, and answering
    /// 10,000 orders over HTTP + JSON; with `super run` and as native programs
    Bench,
    /// Generate a C/C++ header from exported Super declarations
    Bindgen {
        file: PathBuf,
        /// Output header path
        #[arg(long)]
        out: PathBuf,
    },
    /// Print the optimized bytecode, or the machine code that the JIT makes of it
    Disasm {
        file: PathBuf,
        /// Also print machine code, and what keeps the other functions in the VM
        #[arg(long)]
        jit: bool,
    },
}

#[derive(Subcommand, Debug)]
enum PodCmd {
    /// Build a `.pod` (tar+zstd), then extract → compile → test VM/JIT/C23 unless `--skip-gate`
    Pack {
        /// Output archive path (default: `target/<name>-<version>.pod`)
        #[arg(long, short = 'o')]
        out: Option<PathBuf>,
        /// Skip extract/compile/test gate (still writes the archive + Pod.lock hash)
        #[arg(long)]
        skip_gate: bool,
        /// Pod root (default: current package)
        #[arg(default_value = ".")]
        path: PathBuf,
    },
    /// Extract a `.pod` into a directory (rejects unsafe members)
    Extract {
        /// Archive to extract
        file: PathBuf,
        /// Destination directory (created)
        #[arg(long, short = 'd')]
        dir: PathBuf,
    },
    /// Verify zstd magic, `pod.manifest` first entry, and optional `--hash`
    Verify {
        file: PathBuf,
        /// Expected `sha256:…` content hash (or read from Pod.lock when omitted beside a Pod)
        #[arg(long)]
        hash: Option<String>,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Commands::New {
            name,
            lib,
            bin: _,
            macro_pod,
        } => {
            let root = PathBuf::from(&name);
            if root.exists() {
                command_error(format!("destination `{}` already exists", root.display()))
            } else {
                let package_name = root
                    .file_name()
                    .and_then(|part| part.to_str())
                    .unwrap_or(&name);
                let kind = if macro_pod {
                    pkg::PodKind::Macro
                } else if lib {
                    pkg::PodKind::Lib
                } else {
                    pkg::PodKind::Bin
                };
                command_result(project::scaffold_kind(&root, package_name, kind), |()| {
                    format!("created {} pod `{package_name}`", kind.name())
                })
            }
        }
        Commands::Init {
            lib,
            bin: _,
            macro_pod,
        } => {
            let cwd = match std::env::current_dir() {
                Ok(path) => path,
                Err(error) => return command_error(error),
            };
            let name = cwd
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("super_pod");
            let kind = if macro_pod {
                pkg::PodKind::Macro
            } else if lib {
                pkg::PodKind::Lib
            } else {
                pkg::PodKind::Bin
            };
            command_result(project::scaffold_kind(&cwd, name, kind), |()| {
                format!("initialized {} pod `{name}`", kind.name())
            })
        }
        Commands::Fmt { paths, check } => run_fmt(&paths, check),
        Commands::Lint {
            paths,
            fix,
            rules,
            config,
        } => run_lint(&paths, fix, rules, config.as_deref()),
        Commands::Doc { path } => match project::generate_docs(&path) {
            Ok(docs) => {
                ui::out!("{docs}");
                if !docs.ends_with('\n') {
                    ui::outln!();
                }
                ui::say_note("Finished  documentation");
                ExitCode::SUCCESS
            }
            Err(error) => command_error(error),
        },
        Commands::Add { package } => with_manifest(|manifest| {
            let name = pkg::add(manifest, &package)?;
            let resolved = pkg::resolve(manifest, false)?;
            let root = resolved.iter().find(|(pod, _)| *pod == name);
            let services = root.map_or(Ok(Services::NONE), |(_, root)| services_below(root))?;
            if services.is_empty() {
                return Ok(format!(
                    "added `{name}`, which uses nothing outside of the program"
                ));
            }
            pkg::grant(manifest, &name, services)?;
            Ok(format!(
                "added `{name}`, which may use: {} (`uses` in Pod.toml)",
                services.list()
            ))
        }),
        Commands::Uses { path } => run_uses(&path),
        Commands::Remove { package } => with_manifest(|manifest| {
            pkg::remove(manifest, &package)?;
            Ok(format!("removed `{package}`"))
        }),
        Commands::Update => with_workspace(|start| {
            let packages = pkg::resolve_workspace(start, true)?;
            Ok(format!("updated {} package(s)", packages.len()))
        }),
        Commands::Fetch => with_workspace(|start| {
            let packages = pkg::resolve_workspace(start, false)?;
            Ok(format!("fetched {} package(s)", packages.len()))
        }),
        Commands::Publish => with_manifest(pkg::publish),
        Commands::Pod { command } => cmd_pod(command),
        Commands::Vendor => with_manifest(|manifest| {
            let count = pkg::vendor(manifest)?;
            Ok(format!("vendored {count} package(s)"))
        }),
        Commands::Completions { shell } => {
            clap_complete::generate(shell, &mut Cli::command(), "super", &mut std::io::stdout());
            ExitCode::SUCCESS
        }
        Commands::Run {
            file,
            jit,
            watch,
            args,
        } => {
            let file = match resolve_entry(file) {
                Ok(file) => file,
                Err(error) => return command_error(error),
            };
            let applied = match load_applied(&file, pkg::CliBuildChoices::default()) {
                Ok(applied) => applied,
                Err(error) => return command_error(error),
            };
            let debug_assertions = matches!(
                applied.profile.profile,
                super_runtime::BuildProfile::Dev | super_runtime::BuildProfile::Test
            );
            if watch {
                return cmd_watch(&file, &args, applied, debug_assertions);
            }
            cmd_run(
                &file,
                &args,
                jit,
                applied.profile.strip_tests,
                &applied.target,
                &applied.features,
                debug_assertions,
            )
        }
        Commands::Test {
            path,
            native,
            filter,
            failed,
            list,
            slowest,
            all,
        } => {
            let options = testing::Options {
                native,
                filter,
                failed,
                list,
                slowest,
                all,
            };
            testing::run(&path, &options)
        }
        Commands::Verify {
            file,
            locked_laws,
            require_proved,
            solver,
            timeout,
            jobs,
            json,
        } => match resolve_entry(file) {
            Ok(file) => cmd_verify(
                &file,
                locked_laws,
                require_proved,
                solver.as_deref(),
                timeout,
                jobs,
                json,
            ),
            Err(error) => command_error(error),
        },
        Commands::Check { file } => match resolve_entry(file) {
            Ok(file) => {
                let mut ui = ui::BuildUi::new(ui::CHECK_STEPS);
                cmd_check(&file, &mut ui)
            }
            Err(error) => command_error(error),
        },
        Commands::Build {
            file,
            native,
            backend,
            mode,
            c,
            emit_c,
            cc,
            cc_bin,
            out_c,
            out,
            c_std,
            c23,
        } => {
            let entries = match resolve_build_entries(file) {
                Ok(entries) => entries,
                Err(error) => return command_error(error),
            };
            let mut last = ExitCode::SUCCESS;
            for file in entries {
                let mut choices =
                    native.choices(c_std.as_deref(), cc_bin.as_deref(), out.as_deref(), c23);
                choices.backend = backend.as_deref();
                choices.mode = mode.as_deref();
                choices.force_native = c || c23 || cc || cc_bin.is_some();
                let applied = match load_applied(&file, choices) {
                    Ok(applied) => applied,
                    Err(error) => return command_error(error),
                };
                if maybe_require_verify(&file, applied.profile.strip_tests) != ExitCode::SUCCESS {
                    return ExitCode::FAILURE;
                }
                // `--emit-c` alone writes C and does not link. `--cc` links that C.
                let explicit_c = c || c23 || cc || cc_bin.is_some();
                let emit_only = emit_c && !explicit_c;
                let bytecode = !emit_c && !applied.mode.native();
                let steps: &[&str] = if bytecode {
                    ui::BYTECODE_STEPS
                } else if emit_only {
                    ui::EMIT_STEPS
                } else {
                    ui::NATIVE_STEPS
                };
                let targets = applied.targets.clone();
                for (index, target) in targets.iter().enumerate() {
                    let one = if targets.len() == 1 {
                        applied.clone()
                    } else {
                        match rebind_applied(&file, &applied, target.clone()) {
                            Ok(one) => one,
                            Err(error) => return command_error(error),
                        }
                    };
                    if targets.len() > 1 {
                        ui::say_ok(&format!(
                            "Target    {} ({}/{})",
                            one.target.triple,
                            index + 1,
                            targets.len()
                        ));
                    }
                    let mut progress = ui::BuildUi::new(steps);
                    last = cmd_build(&file, &one, emit_only, out_c.as_deref(), &mut progress);
                    if last != ExitCode::SUCCESS {
                        return last;
                    }
                }
            }
            last
        }
        Commands::Install {
            path,
            bin_dir,
            force,
        } => cmd_install(path, bin_dir, force),
        Commands::Uninstall { name } => cmd_uninstall(name),
        Commands::List => cmd_list(),
        Commands::Which { name } => cmd_which(name),
        Commands::Clean {
            path,
            debug,
            release,
            all,
        } => cmd_clean(path, clean::CleanMode::from_flags(debug, release, all)),
        Commands::Targets => {
            ui::out!("{}", super_runtime::format_catalog());
            ExitCode::SUCCESS
        }
        Commands::EmitC {
            file,
            native,
            out,
            cc,
            cc_bin,
            c_std,
        } => {
            let file = match resolve_entry(file) {
                Ok(file) => file,
                Err(error) => return command_error(error),
            };
            let applied = match load_applied(
                &file,
                native.choices(c_std.as_deref(), cc_bin.as_deref(), out.as_deref(), false),
            ) {
                Ok(applied) => applied,
                Err(error) => return command_error(error),
            };
            cmd_emit_c(
                &file,
                &applied.profile,
                applied.out.as_deref(),
                cc || applied.cc.is_some(),
                applied.cc.as_deref(),
                applied.shared,
                &applied.std,
                applied.outline_stmt_threshold,
                &applied.target,
                &applied.features,
            )
        }
        Commands::Lsp => {
            if let Err(e) = super_lsp::run_stdio() {
                ui::say_err(&format!("error: lsp: {e}"));
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Commands::Mcp => {
            if let Err(e) = super_mcp::run_stdio() {
                ui::say_err(&format!("error: mcp: {e}"));
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Commands::Bench => cmd_bench(),
        Commands::Bindgen { file, out } => match bindgen::generate(&file, &out) {
            Ok(()) => {
                ui::say_ok(&format!("Finished  wrote {}", out.display()));
                ExitCode::SUCCESS
            }
            Err(e) => {
                ui::say_err(&format!("error: bindgen: {e}"));
                ExitCode::FAILURE
            }
        },
        Commands::Disasm { file, jit } => cmd_disasm(&file, jit),
    }
}

fn run_lint(paths: &[PathBuf], fix: bool, rules: bool, config: Option<&Path>) -> ExitCode {
    use super_frontend::lint::Rule;
    if rules {
        for rule in Rule::ALL {
            let fixable = if matches!(rule, Rule::RedundantPlus | Rule::RedundantPun) {
                " (fixable)"
            } else {
                ""
            };
            ui::outln!(
                "{}  {:<15} {:<8} {}{fixable}",
                rule.id(),
                rule.name(),
                rule.default_severity().label(),
                rule.summary()
            );
        }
        return ExitCode::SUCCESS;
    }
    let report = match project::lint_paths(paths, fix, config) {
        Ok(report) => report,
        Err(error) => return command_error(error),
    };
    let mut counts = [0usize; 3];
    for (file, finding) in &report.findings {
        counts[finding.severity as usize] += 1;
        ui::outln!(
            "{}:{}:{}: {}[{} {}]: {}",
            file.display(),
            finding.line,
            finding.column,
            finding.severity.label(),
            finding.rule.id(),
            finding.rule.name(),
            finding.message
        );
    }
    let [info, warnings, errors] = counts;
    let summary = format!(
        "{} file(s): {errors} error(s), {warnings} warning(s), {info} info, {} fixed",
        report.checked, report.fixed
    );
    if errors + warnings > 0 {
        eprintln!("{summary}");
        ExitCode::from(1)
    } else {
        ui::say_ok(&format!("Finished  {summary}"));
        ExitCode::SUCCESS
    }
}

fn run_fmt(paths: &[PathBuf], check: bool) -> ExitCode {
    use std::io::{Read, Write};
    if paths.len() == 1 && paths[0].as_os_str() == "-" {
        let mut source = String::new();
        if let Err(error) = std::io::stdin().read_to_string(&mut source) {
            return command_error(error);
        }
        return match super_frontend::format::format_source(&source) {
            Ok(formatted) if check => {
                if formatted == source {
                    ExitCode::SUCCESS
                } else {
                    eprintln!("<stdin> is not formatted");
                    ExitCode::from(1)
                }
            }
            Ok(formatted) => {
                let mut stdout = std::io::stdout().lock();
                match stdout.write_all(formatted.as_bytes()) {
                    Ok(()) => ExitCode::SUCCESS,
                    Err(error) => command_error(error),
                }
            }
            Err(error) => command_error(error),
        };
    }
    match project::format_paths(paths, check) {
        Ok(report) if check => {
            for file in &report.changed {
                ui::outln!("{}", file.display());
            }
            if report.changed.is_empty() {
                ui::say_ok(&format!(
                    "Finished  {} file(s) already formatted",
                    report.checked
                ));
                ExitCode::SUCCESS
            } else {
                eprintln!(
                    "{} of {} file(s) need `super fmt`",
                    report.changed.len(),
                    report.checked
                );
                ExitCode::from(1)
            }
        }
        Ok(report) => {
            ui::say_ok(&format!(
                "Finished  formatted {} of {} file(s)",
                report.changed.len(),
                report.checked
            ));
            ExitCode::SUCCESS
        }
        Err(error) => command_error(error),
    }
}

fn command_result<T, E, F>(result: Result<T, E>, success: F) -> ExitCode
where
    E: std::fmt::Display,
    F: FnOnce(T) -> String,
{
    match result {
        Ok(value) => {
            ui::say_ok(&format!("Finished  {}", success(value)));
            ExitCode::SUCCESS
        }
        Err(error) => command_error(error),
    }
}

fn command_error(error: impl std::fmt::Display) -> ExitCode {
    ui::say_err(&format!("error: {error}"));
    ExitCode::FAILURE
}

fn with_manifest(action: impl FnOnce(&Path) -> Result<String, String>) -> ExitCode {
    let cwd = match std::env::current_dir() {
        Ok(path) => path,
        Err(error) => return command_error(error),
    };
    let Some(manifest) = pkg::find_manifest(&cwd) else {
        return command_error(format!("could not find {}", pkg::MANIFEST_POD));
    };
    command_result(action(&manifest), |message| message)
}

fn with_workspace(action: impl FnOnce(&Path) -> Result<String, String>) -> ExitCode {
    let cwd = match std::env::current_dir() {
        Ok(path) => path,
        Err(error) => return command_error(error),
    };
    if pkg::find_manifest(&cwd).is_none() {
        return command_error(format!("could not find {}", pkg::MANIFEST_POD));
    }
    command_result(action(&cwd), |message| message)
}

fn default_entry() -> Option<PathBuf> {
    ["src/main.sr", "src/macros.sr", "src/lib.sr"]
        .into_iter()
        .map(PathBuf::from)
        .find(|path| path.is_file())
}

fn resolve_build_entries(file: Option<PathBuf>) -> Result<Vec<PathBuf>, String> {
    if let Some(file) = file {
        if file.is_dir() {
            return resolve_entry(Some(file)).map(|entry| vec![entry]);
        }
        return Ok(vec![file]);
    }
    let cwd = std::env::current_dir().map_err(|error| error.to_string())?;
    if let Ok(roots) = ship::package_roots(&cwd) {
        let entries: Vec<_> = roots
            .iter()
            .filter_map(|root| pkg::package_entry(&root.manifest))
            .collect();
        if !entries.is_empty() {
            return Ok(entries);
        }
    }
    resolve_entry(None).map(|entry| vec![entry])
}

fn resolve_entry(file: Option<PathBuf>) -> Result<PathBuf, String> {
    if let Some(file) = file {
        if file.is_dir() {
            let manifest = pkg::find_manifest(&file)
                .ok_or_else(|| format!("{} has no {}", file.display(), pkg::MANIFEST_POD))?;
            return pkg::package_entry(&manifest).ok_or_else(|| {
                format!(
                    "{} has no src/main.sr, src/macros.sr, src/lib.sr, or a single src/*.sr",
                    manifest.display()
                )
            });
        }
        return Ok(file);
    }
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    if let Some(manifest) = pkg::find_manifest(&cwd) {
        return pkg::package_entry(&manifest).ok_or_else(|| {
            format!(
                "{} has no src/main.sr, src/macros.sr, or src/lib.sr",
                manifest.display()
            )
        });
    }
    default_entry().ok_or_else(|| {
        format!(
            "no source file supplied and no {} was found",
            pkg::MANIFEST_POD
        )
    })
}

fn ensure_resolved(file: &Path) -> Result<(), String> {
    if pkg::find_manifest(file).is_some() {
        pkg::resolve_workspace(file, false)?;
    }
    Ok(())
}

fn cmd_install(path: Option<PathBuf>, bin_dir: Option<PathBuf>, force: bool) -> ExitCode {
    let start = match command_start(path) {
        Ok(start) => start,
        Err(error) => return command_error(error),
    };
    let roots = match ship::package_roots(&start) {
        Ok(roots) => roots,
        Err(error) => return command_error(error),
    };
    let binaries: Vec<_> = roots
        .iter()
        .filter(|root| root.is_binary())
        .cloned()
        .collect();
    for root in roots.iter().filter(|root| !root.is_binary()) {
        ui::say_warn(&format!(
            "skipped `{}` ({} pod; only bin pods install)",
            root.name,
            root.kind.name()
        ));
    }
    if binaries.is_empty() {
        return command_error("nothing to install: no bin pod with src/main.sr");
    }
    let names: Vec<_> = binaries.iter().map(|root| root.name.as_str()).collect();
    if let Some(dup) = duplicate_name(&names) {
        return command_error(format!(
            "two pods are named `{dup}`; install them separately"
        ));
    }
    let (dest_dir, note) = match ship::prepare_bin_dir(bin_dir.as_deref()) {
        Ok(prepared) => prepared,
        Err(error) => return command_error(error),
    };
    for package in &binaries {
        if let Some(entry) = pkg::package_entry(&package.root.join(pkg::MANIFEST_POD))
            && maybe_require_verify(&entry, true) != ExitCode::SUCCESS
        {
            return ExitCode::FAILURE;
        }
        let out = package
            .root
            .join("target")
            .join("release")
            .join(ship::executable_file_name(&package.name));
        let entry = package.main.as_deref().expect("binary package");
        if build_max_release(entry, &out) != ExitCode::SUCCESS {
            return ExitCode::FAILURE;
        }
        match ship::install_binary(package, &out, &dest_dir, force) {
            Ok(dest) => ui::say_ok(&format!(
                "Finished  installed {} {} → {}",
                package.name,
                package.version,
                dest.display()
            )),
            Err(error) => return command_error(error),
        }
    }
    if let Some(note) = note {
        ui::say_warn(&note);
    }
    ExitCode::SUCCESS
}

fn cmd_uninstall(name: Option<String>) -> ExitCode {
    let name = match name {
        Some(name) => name,
        None => match current_package_name() {
            Ok(name) => name,
            Err(error) => return command_error(error),
        },
    };
    match ship::uninstall_name(&name) {
        Ok(path) => {
            ui::say_ok(&format!(
                "Finished  uninstalled {name} ({})",
                path.display()
            ));
            ExitCode::SUCCESS
        }
        Err(error) => command_error(error),
    }
}

fn cmd_list() -> ExitCode {
    let rows = match ship::list_installed() {
        Ok(rows) => rows,
        Err(error) => return command_error(error),
    };
    if rows.is_empty() {
        ui::say_ok("no programs installed");
        return ExitCode::SUCCESS;
    }
    for row in rows {
        let missing = if row.bin.is_file() {
            String::new()
        } else {
            ui::paint_text(ui::Tone::Err, " (missing)")
        };
        ui::outln!(
            "{} {} {} {}{missing}",
            ui::paint_text(ui::Tone::Ok, &row.name),
            row.version,
            row.bin.display(),
            row.root.display()
        );
    }
    ExitCode::SUCCESS
}

fn cmd_which(name: Option<String>) -> ExitCode {
    let name = match name {
        Some(name) => name,
        None => match current_package_name() {
            Ok(name) => name,
            Err(error) => return command_error(error),
        },
    };
    match ship::which(&name) {
        Ok(path) => {
            ui::outln!("{}", path.display());
            ExitCode::SUCCESS
        }
        Err(error) => command_error(error),
    }
}

fn cmd_clean(path: Option<PathBuf>, mode: clean::CleanMode) -> ExitCode {
    let start = match command_start(path) {
        Ok(start) => start,
        Err(error) => return command_error(error),
    };
    match clean::discover_and_clean(&start, mode) {
        Ok(removed) => {
            ui::say_ok(&clean::report(&removed, mode));
            ExitCode::SUCCESS
        }
        Err(error) => command_error(error),
    }
}

fn command_start(path: Option<PathBuf>) -> Result<PathBuf, String> {
    match path {
        Some(path) if path.exists() => Ok(path),
        Some(path) => Err(format!("{} does not exist", path.display())),
        None => std::env::current_dir().map_err(|error| error.to_string()),
    }
}

fn current_package_name() -> Result<String, String> {
    let start = std::env::current_dir().map_err(|error| error.to_string())?;
    let roots = ship::package_roots(&start)?;
    let binaries: Vec<_> = roots.iter().filter(|root| root.is_binary()).collect();
    match binaries.as_slice() {
        [one] => Ok(one.name.clone()),
        [] => Err("the current package is a library; pass the program name".into()),
        many => Err(format!(
            "this directory installs {} programs; pass a name ({})",
            many.len(),
            many.iter()
                .map(|root| root.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

fn duplicate_name<'a>(names: &[&'a str]) -> Option<&'a str> {
    let mut seen = Vec::new();
    for name in names {
        if seen.contains(name) {
            return Some(*name);
        }
        seen.push(*name);
    }
    None
}

fn max_release_choices(out: &Path) -> pkg::CliBuildChoices<'_> {
    pkg::CliBuildChoices {
        release: true,
        debug: false,
        profile: Some("release"),
        opt: Some("3"),
        lto: Some("fat"),
        strip: Some(true),
        debug_info: Some(false),
        fast_math: Some(false),
        // Leave unset so release preset stays dynamic on glibc (no NSS ld warnings).
        static_link: None,
        target_cpu: Some("native"),
        link_args: &[],
        shared: false,
        c23: true,
        std: Some("c23"),
        cc: None,
        out: Some(out),
        backend: Some("c23"),
        mode: Some("aot"),
        target: None,
        force_native: true,
        codegen_units: None,
        keep_c: None,
        outline_stmt_threshold: None,
        features: &[],
        all_features: false,
        no_default_features: false,
    }
}

fn build_max_release(entry: &Path, out: &Path) -> ExitCode {
    let applied = match load_applied(entry, max_release_choices(out)) {
        Ok(mut applied) => {
            applied.shared = false;
            applied.c23 = true;
            applied.std = "c23".into();
            applied.out = Some(out.to_path_buf());
            applied
        }
        Err(error) => return command_error(error),
    };
    let mut progress = ui::BuildUi::new(ui::NATIVE_STEPS);
    cmd_build(entry, &applied, false, None, &mut progress)
}

fn load_applied(
    file: &Path,
    choices: pkg::CliBuildChoices<'_>,
) -> Result<pkg::AppliedBuild, String> {
    let Some(manifest_path) = pkg::find_manifest(file) else {
        return pkg::apply_cli(choices);
    };
    pkg::resolve(&manifest_path, false)?;
    let manifest = pkg::parse_manifest(&manifest_path)?;
    let dir = manifest_path.parent().unwrap_or(Path::new("."));
    pkg::apply_manifest(&manifest, dir, choices)
}

fn rebind_applied(
    file: &Path,
    applied: &pkg::AppliedBuild,
    target: super_runtime::CompileTarget,
) -> Result<pkg::AppliedBuild, String> {
    let Some(manifest_path) = pkg::find_manifest(file) else {
        let mut one = applied.clone();
        one.target = target.clone();
        one.targets = vec![target];
        if !one.target.allows_native_cpu() && one.profile.target_cpu.as_deref() == Some("native") {
            one.profile.target_cpu = None;
        }
        return Ok(one);
    };
    let manifest = pkg::parse_manifest(&manifest_path)?;
    let dir = manifest_path.parent().unwrap_or(Path::new("."));
    pkg::apply_for_target(applied.clone(), &manifest, dir, target)
}

fn test_scope(path: &Path) -> PathBuf {
    if path == Path::new(".")
        && let Ok(cwd) = std::env::current_dir()
        && let Some(manifest) = pkg::find_manifest(&cwd)
        && let Some(root) = manifest.parent()
    {
        return root.to_path_buf();
    }
    path.to_path_buf()
}

fn analyze_cli_project(file: &Path) -> ProjectAnalyze {
    analyze_cli_project_mode(file, false, false)
}

fn analyze_cli_project_mode(file: &Path, debug_assertions: bool, test: bool) -> ProjectAnalyze {
    let target = super_runtime::CompileTarget::host();
    let features = pkg::find_manifest(file)
        .and_then(|path| pkg::parse_manifest(&path).ok())
        .and_then(|manifest| manifest.resolve_features(&[], false, false).ok())
        .unwrap_or_default();
    analyze_cli_project_for_mode(file, &target, &features, debug_assertions, test)
}

/// Analyze a project and reject calls that resolve to nothing.
fn analyze_cli_project_for_mode(
    file: &Path,
    target: &super_runtime::CompileTarget,
    features: &std::collections::BTreeSet<String>,
    debug_assertions: bool,
    test: bool,
) -> ProjectAnalyze {
    analyze_cli_version(file, target, features, debug_assertions, test, None)
}

/// The same, as the next version of a program that runs.
fn analyze_cli_version(
    file: &Path,
    target: &super_runtime::CompileTarget,
    features: &std::collections::BTreeSet<String>,
    debug_assertions: bool,
    test: bool,
    before: Option<watch::Before>,
) -> ProjectAnalyze {
    let (mut r, grants) =
        analyze_cli_sources(file, target, features, debug_assertions, test, before);
    if !r.diagnostics.has_errors() {
        static HOST: std::sync::OnceLock<super_runtime::HostEnv> = std::sync::OnceLock::new();
        let host = HOST.get_or_init(super_host::default_host_env);
        super_runtime::check_calls(
            &r.module,
            &r.typed,
            &mut r.interner,
            &mut r.diagnostics,
            // Other names belong to the program that embeds this module.
            &|name| !name.starts_with("sys_") || host.fns.contains_key(name),
            &rules(&r.files, r.std_root.as_deref(), &grants),
        );
    }
    r
}

/// A dependency: its name, its directory, and what it may use.
type Granted = (String, PathBuf, Services);

/// Where files of the standard library are that come with the toolchain.
const EMBEDDED: &str = "stdlib://";

fn rules<'a>(
    files: &'a [PathBuf],
    library: Option<&'a Path>,
    grants: &'a [Granted],
) -> super_runtime::services::Rules<'a> {
    let within = |file: u32, root: &Path| {
        (files.get(file as usize)).is_some_and(|path| path.starts_with(root))
    };
    super_runtime::services::Rules {
        grants: (grants.iter())
            .map(|(pod, root, services)| super_runtime::services::Grant {
                pod: pod.clone(),
                services: *services,
                owns: Box::new(move |file| within(file, root)),
            })
            .collect(),
        library: Some(Box::new(move |file| match library {
            Some(root) => within(file, root),
            None => within(file, Path::new(EMBEDDED)),
        })),
    }
}

fn analyze_cli_sources(
    file: &Path,
    target: &super_runtime::CompileTarget,
    features: &std::collections::BTreeSet<String>,
    debug_assertions: bool,
    test: bool,
    before: Option<watch::Before>,
) -> (ProjectAnalyze, Vec<Granted>) {
    let analyze = |paths: &[(String, PathBuf)], cfg: &CfgContext| match before {
        Some(before) => analyze_next_version(file, paths, cfg, before),
        None => analyze_project_with_paths_and_cfg(file, paths, cfg),
    };
    let cfg = CfgContext {
        target_os: match target.os {
            super_runtime::Os::Macos => "macos",
            _ => target.os.as_str(),
        }
        .into(),
        target_arch: target.arch.cfg_name().into(),
        target_env: target.env.as_str().into(),
        target_family: if target.os == super_runtime::Os::Windows {
            "windows"
        } else if target.is_wasm() {
            "wasm"
        } else if target.is_metal() {
            "none"
        } else {
            "unix"
        }
        .into(),
        features: features.clone(),
        debug_assertions,
        test,
    };
    let Some(manifest) = pkg::find_manifest(file) else {
        return (analyze(&[], &cfg), Vec::new());
    };
    let resolved =
        pkg::resolve(&manifest, false).and_then(|paths| Ok((granted(&manifest, &paths)?, paths)));
    match resolved {
        Ok((grants, paths)) => (analyze(&paths, &cfg), grants),
        Err(error) => {
            let mut result = analyze(&[], &cfg);
            result.diagnostics.error(
                super_core::DiagnosticKind::Syntax,
                super_core::Span::default(),
                format!("package resolution failed: {error}"),
            );
            (result, Vec::new())
        }
    }
}

/// What the manifest lets each of its dependencies use. `paths` are the resolved ones.
fn granted(manifest: &Path, paths: &[(String, PathBuf)]) -> Result<Vec<Granted>, String> {
    let mut grants = Vec::new();
    for (name, dependency) in pkg::parse_manifest(manifest)?.dependencies {
        if let Some((_, root)) = paths.iter().find(|(resolved, _)| *resolved == name) {
            grants.push((name, root.clone(), dependency.services()?));
        }
    }
    Ok(grants)
}

/// What the functions in `file` and the other files of its pod use.
fn functions_with_services(file: &Path) -> Result<Vec<(String, u32, Services)>, String> {
    let mut r = analyze_cli_project(file);
    if r.diagnostics.has_errors() {
        print_diags(&r);
        return Err(format!("{} has errors", file.display()));
    }
    let library = r.std_root.clone().unwrap_or_else(|| EMBEDDED.into());
    let rules = rules(&r.files, Some(&library), &[]);
    let mut all = super_runtime::services::of_module(&r.module, &r.typed, &mut r.interner, &rules);
    all.retain(|(_, file, _)| {
        let path = r.files.get(*file as usize);
        path.is_some_and(|path| !path.starts_with(&library))
    });
    Ok(all)
}

/// What the files below `root` use together.
fn services_below(root: &Path) -> Result<Services, String> {
    let mut all = Services::NONE;
    for file in collect_sr_files(root) {
        for (_, _, services) in functions_with_services(&file)? {
            all = all.and(services);
        }
    }
    Ok(all)
}

/// `super uses`.
fn run_uses(path: &Path) -> ExitCode {
    let entry = if path.is_dir() {
        pkg::find_manifest(path).and_then(|manifest| pkg::package_entry(&manifest))
    } else {
        Some(path.to_path_buf())
    };
    let Some(entry) = entry else {
        return command_error(format!("nothing to look at in {}", path.display()));
    };
    let functions = match functions_with_services(&entry) {
        Ok(functions) => functions,
        Err(error) => return command_error(error),
    };
    let wide = functions.iter().map(|(name, ..)| name.chars().count());
    let wide = wide.max().unwrap_or(0);
    for (name, _, services) in functions {
        let services = match services.is_empty() {
            true => "nothing".to_owned(),
            false => services.list(),
        };
        ui::outln!("{name:wide$}  {services}");
    }
    ExitCode::SUCCESS
}

fn print_diags(result: &ProjectAnalyze) {
    eprint!("{}", render_diags(result));
}

fn render_diags(result: &ProjectAnalyze) -> String {
    let all = result.diagnostics.iter();
    all.map(|d| d.render_colored(&result.source_of(d.span)))
        .collect()
}

/// Report a runtime error with the source line it came from and the calls that led there.
/// `source_of` finds the file of a span when the running program did not bring its sources.
fn print_run_error(
    failure: &super_runtime::RunError,
    source_of: impl Fn(super_core::Span) -> SourceFile,
) {
    ui::say_err(&format!("error: {}", failure.error));
    if let Some(test) = &failure.test {
        eprintln!("  in test \"{test}\"");
    }
    let written =
        |f: &&super_runtime::TraceFrame| f.span.file_index() != super_core::Span::GENERATED_FILE;
    for (depth, frame) in failure.trace.iter().filter(written).enumerate().take(16) {
        let own = frame.sources.as_ref();
        let own = own.and_then(|files| files.get(&frame.span.file_index()));
        let file = own.cloned().unwrap_or_else(|| source_of(frame.span));
        let ((line, col), _) = file.span_line_col(frame.span);
        let name = frame.function.as_deref().map(|f| format!(" in {f}"));
        eprintln!(
            "  --> {}:{line}:{col}{}",
            file.path,
            name.unwrap_or_default()
        );
        if depth == 0
            && let Some(text) = file.line_text(line)
        {
            eprintln!("      {}", text.trim());
        }
    }
    if failure.trace.len() > 16 {
        eprintln!("  … {} more calls", failure.trace.len() - 16);
    }
}

fn cmd_disasm(file: &Path, jit: bool) -> ExitCode {
    let mut result = analyze_cli_project(file);
    if result.diagnostics.has_errors() {
        print_diags(&result);
        return ExitCode::FAILURE;
    }
    let base = result.entry_dir.clone();
    let meta = optimize_module(&mut result.module, &result.typed, &mut result.interner);
    let chunk = Compiler::with_base(&mut result.interner, &result.typed, false, &base)
        .with_opt_meta(meta.clone())
        .compile(&result.module);
    let fused_ops = chunk
        .ops
        .iter()
        .filter(|o| {
            matches!(
                o,
                super_runtime::Op::AddImm(_)
                    | super_runtime::Op::SubImm(_)
                    | super_runtime::Op::MulImm(_)
                    | super_runtime::Op::JumpIfLt(_)
                    | super_runtime::Op::JumpIfGe(_)
                    | super_runtime::Op::JumpIfEq(_)
                    | super_runtime::Op::JumpIfNe(_)
                    | super_runtime::Op::LoadSliceUnchecked
                    | super_runtime::Op::LoopStep { .. }
            )
        })
        .count();
    let nop_slack = chunk
        .ops
        .iter()
        .filter(|o| matches!(o, super_runtime::Op::Nop))
        .count();
    let bce_notes = chunk
        .opt_notes
        .iter()
        .filter(|n| matches!(n.kind, super_runtime::OptNoteKind::BoundsCheckElim))
        .count();
    let unchecked = chunk
        .ops
        .iter()
        .filter(|o| {
            matches!(
                o,
                super_runtime::Op::LoadSliceUnchecked | super_runtime::Op::StoreSliceUnchecked
            )
        })
        .count();
    ui::outln!(
        "; opt stats: folds={} dead_branches={} bce={} unchecked={} | bytecode: ops={} fused_superops={} nops={} notes={}",
        meta.stats.folds,
        meta.stats.dead_branches,
        bce_notes,
        unchecked,
        chunk.ops.len(),
        fused_ops,
        nop_slack,
        chunk.opt_notes.len()
    );
    ui::out!(
        "{}",
        disassemble(&chunk, &result.interner, Some(&result.typed))
    );
    if jit {
        let host = default_host_env();
        ui::out!(
            "{}",
            super_runtime::jit::listing(chunk, &result.interner, Some(&host))
        );
    }
    ExitCode::SUCCESS
}

fn is_image(file: &Path) -> bool {
    file.extension()
        .is_some_and(|e| e == "superb" || e == "superb-dev")
}

fn cmd_watch(
    file: &Path,
    args: &[String],
    build: pkg::AppliedBuild,
    debug_assertions: bool,
) -> ExitCode {
    if is_image(file) {
        return command_error("`--watch` needs the source of a program, not a compiled one");
    }
    let program = std::iter::once(file.display().to_string()).chain(args.iter().cloned());
    super_host::set_program_args(program.collect());
    let entry = file.to_path_buf();
    watch::run(file, pkg::find_manifest(file), move |before| {
        analyze_cli_version(
            &entry,
            &build.target,
            &build.features,
            debug_assertions,
            false,
            before,
        )
    })
}

fn cmd_run(
    file: &Path,
    args: &[String],
    jit: bool,
    strip_tests: bool,
    target: &super_runtime::CompileTarget,
    features: &std::collections::BTreeSet<String>,
    debug_assertions: bool,
) -> ExitCode {
    let program = std::iter::once(file.display().to_string()).chain(args.iter().cloned());
    super_host::set_program_args(program.collect());
    if is_image(file) {
        return run_image(file);
    }
    // `--jit` compiles with the C23 backend and caches the binary. Programs that need the
    // runtime library run on the VM below, which already has it.
    if jit {
        match run_jit_cached_native(file, args) {
            Ok(Some(code)) => return code,
            Ok(None) => {}
            Err(e) => {
                ui::say_warn(&format!(
                    "jit: native cache path failed ({e}); falling back to interpreter"
                ));
            }
        }
    }
    let mut result = analyze_cli_project_for_mode(file, target, features, debug_assertions, false);
    if result.diagnostics.has_errors() {
        print_diags(&result);
        return ExitCode::FAILURE;
    }
    let base = result.entry_dir.clone();
    let outcome = run_module_with_host(
        &result.module,
        &result.typed,
        &mut result.interner,
        strip_tests,
        &base,
        Some(Arc::new(default_host_env())),
    );
    match outcome {
        Ok(super_runtime::Value::Int(status)) if main_returns_int(&result) => {
            ExitCode::from(status as u8)
        }
        Ok(_) => ExitCode::SUCCESS,
        Err(e) => {
            print_run_error(&e, |span| result.source_of(span));
            super_host::program_failed();
            ExitCode::FAILURE
        }
    }
}

/// Is this a program of the benchmark suite, which must not use the host? A project of a user may
/// have a folder of that name too; only the suite has the runner.
fn is_benchmark(file: &Path) -> bool {
    let whole = super_frontend::modules::real_path(file);
    path_is_benchmark_source(&whole)
        && find_benchmarks_root(Some(&whole)).is_some_and(|root| whole.starts_with(root))
}

/// Whether `main` declares an integer result, which is then the exit status.
fn main_returns_int(result: &ProjectAnalyze) -> bool {
    use super_frontend::ast::{Item, TypeExpr};
    result.module.items.iter().any(|item| match item {
        Item::Function(f) if f.owner.is_none() && result.interner.resolve(f.name) == "main" => {
            matches!(&f.ret, Some(TypeExpr::Named(t, _)) if result.interner.resolve(*t) == "i64")
        }
        _ => false,
    })
}

/// Where the toolchain keeps files of this kind that it can make again.
fn cache_dir(kind: &str) -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(std::env::temp_dir)
        .join("super")
        .join(kind)
}

/// Compile via C23 AOT into `~/.cache/super/jit/<hash>`, then exec.
///
/// Cold builds use a **cycle-fast** profile (O3, no fat LTO, dynamic CRT) so
/// edit→verify does not wait on release-link; warm hits match AOT run speed.
/// Protocol 2.0.0 treats Super JIT compile as free (like an interpreter) —
/// populate the cache before timing when measuring Cycle.
fn run_jit_cached_native(file: &Path, args: &[String]) -> Result<Option<ExitCode>, String> {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    use std::process::Command;
    use super_runtime::c_emit::{CCompileOptions, CodegenOpt, LtoMode};

    let mut hasher = DefaultHasher::new();
    let entry = file
        .canonicalize()
        .map_err(|e| format!("read {}: {e}", file.display()))?;
    entry.hash(&mut hasher);
    env!("CARGO_PKG_VERSION").hash(&mut hasher);
    // Invalidate when the `super` binary itself changes.
    if let Ok(exe) = std::env::current_exe() {
        source_stamp(&exe).hash(&mut hasher);
    }
    let key = format!("{:016x}", hasher.finish());
    let cache_root = cache_dir("jit");
    fs::create_dir_all(&cache_root).map_err(|e| format!("cache dir: {e}"))?;
    let bin = cache_root.join(&key);
    let c_path = cache_root.join(format!("{key}.c"));
    // The stamps of every module the cached binary was built from.
    let stamps_path = cache_root.join(format!("{key}.sources"));
    let fresh = bin.exists()
        && fs::read_to_string(&stamps_path).is_ok_and(|stamps| {
            stamps.lines().all(|line| {
                line.split_once('\t')
                    .is_some_and(|(stamp, path)| source_stamp(Path::new(path)) == stamp)
            })
        });
    if !fresh {
        let mut result = analyze_cli_project(file);
        if result.diagnostics.has_errors() {
            print_diags(&result);
            return Ok(Some(ExitCode::FAILURE));
        }
        let base = result.entry_dir.clone();
        let meta = optimize_module(&mut result.module, &result.typed, &mut result.interner);
        let chunk = Compiler::with_base(&mut result.interner, &result.typed, true, &base)
            .with_opt_meta(meta)
            .compile(&result.module);
        let host = super_runtime::CompileTarget::host();
        let engine = super_runtime::native::engine_for(&chunk, &result.interner, &host);
        if engine == super_runtime::native::Engine::Vm {
            return Ok(None);
        }
        // Without the library the program runs on the VM, which has every host function.
        let Ok(runtime_lib) = super_runtime::native::runtime_for(&engine, &host) else {
            return Ok(None);
        };
        let stem = file
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("super_jit");
        let source = emit_c_module(
            &chunk,
            &result.interner,
            stem,
            EmitCOptions {
                typed: Some(&result.typed),
                module: Some(&result.module),
                omit_main: false,
                release: true,
                runtime: runtime_lib.is_some(),
                ..Default::default()
            },
        );
        // Fast edit→verify: same opt level as release runs, but skip fat LTO, so cold `cc`
        // finishes in hundreds of ms, not multi-second.
        let compile_opts = CCompileOptions {
            cc: None,
            out_bin: Some(bin.as_path()),
            opt: CodegenOpt::O3,
            shared: false,
            std: "c23",
            lto: LtoMode::Off,
            strip: true,
            debug_info: false,
            linking: super_runtime::Linking::Fitting.settled(&chunk, &result.interner),
            target_cpu: Some("native"),
            fast_math: false,
            gc_sections: true,
            max_speed: true,
            link_args: &[],
            target: None,
            needs_threads: true,
            has_windows: true,
            runtime_lib: runtime_lib.as_deref(),
            alone: false,
        };
        write_and_maybe_compile_with(&source, &c_path, true, &compile_opts)
            .map_err(|e| format!("cc: {e}"))?;
        let _ = fs::remove_file(&c_path);
        let stamps: String = result
            .files
            .iter()
            .filter(|path| path.is_file())
            .map(|path| format!("{}\t{}\n", source_stamp(path), path.display()))
            .collect();
        fs::write(&stamps_path, stamps).map_err(|e| format!("cache: {e}"))?;
    }
    let status = Command::new(&bin)
        .args(args)
        .status()
        .map_err(|e| format!("exec {}: {e}", bin.display()))?;
    Ok(Some(ExitCode::from(status.code().unwrap_or(1) as u8)))
}

/// Length and modification time of `path`, to notice edits.
fn source_stamp(path: &Path) -> String {
    fs::metadata(path).map_or_else(
        |_| "missing".into(),
        |meta| format!("{}-{:?}", meta.len(), meta.modified().ok()),
    )
}

#[allow(clippy::too_many_arguments)]
fn emit_c_pipeline(
    file: &Path,
    profile: &ResolvedProfile,
    out_c: Option<&Path>,
    compile_c: bool,
    cc: Option<&str>,
    out_bin: Option<&Path>,
    shared: bool,
    c_std: &str,
    outline_stmt_threshold: usize,
    target: &super_runtime::CompileTarget,
    features: &std::collections::BTreeSet<String>,
) -> ExitCode {
    let mut result = analyze_cli_project_for_mode(
        file,
        target,
        features,
        matches!(
            profile.profile,
            super_runtime::BuildProfile::Dev | super_runtime::BuildProfile::Test
        ),
        false,
    );
    if result.diagnostics.has_errors() {
        print_diags(&result);
        return ExitCode::FAILURE;
    }
    let base = result.entry_dir.clone();
    let meta = optimize_module(&mut result.module, &result.typed, &mut result.interner);
    let chunk = Compiler::with_base(
        &mut result.interner,
        &result.typed,
        profile.strip_tests,
        &base,
    )
    .with_opt_meta(meta)
    .compile(&result.module);

    let stem = file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("super_module");
    // Prefer writing `.c` beside `--out` binary so `super build --c` never
    // clobbers a hand-written peer `algo.c` sitting next to `algo.sr`.
    let package_bin = out_bin
        .map(Path::to_path_buf)
        .or_else(|| pkg::default_artifact(file, profile.profile.name(), true, profile.strip_tests));
    let c_path = out_c.map(Path::to_path_buf).unwrap_or_else(|| {
        if let Some(bin) = package_bin.as_ref() {
            bin.with_extension("c")
        } else if let Some(bin) = out_bin {
            bin.with_extension("c")
        } else {
            file.with_extension("c")
        }
    });
    if let Some(parent) = c_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let engine = super_runtime::native::engine_for(&chunk, &result.interner, target);
    let runtime_lib = match super_runtime::native::runtime_for(&engine, target) {
        Ok(lib) => lib,
        Err(error) if compile_c => {
            eprintln!("error: {error}");
            return ExitCode::FAILURE;
        }
        Err(_) => None,
    };
    let linking = profile.linking.settled(&chunk, &result.interner);
    let source = if engine == super_runtime::native::Engine::Vm {
        match vm_launcher(chunk, &result, shared) {
            Ok(source) => source,
            Err(error) => {
                eprintln!("error: {}: {error}", file.display());
                return ExitCode::FAILURE;
            }
        }
    } else {
        emit_c_module(
            &chunk,
            &result.interner,
            stem,
            EmitCOptions {
                typed: Some(&result.typed),
                module: Some(&result.module),
                omit_main: shared,
                release: profile.strip_tests,
                outline_stmt_threshold,
                tests: false,
                runtime: runtime_lib.is_some(),
                metal: target.is_metal(),
                alone: false,
            },
        )
    };
    let mut compile_opts =
        profile.compile_options(cc, package_bin.as_deref().or(out_bin), c_std, shared);
    compile_opts.target = Some(target);
    compile_opts.linking = linking;
    compile_opts.runtime_lib = runtime_lib.as_deref();
    match write_and_maybe_compile_with(&source, &c_path, compile_c, &compile_opts) {
        Ok(bin) => {
            if let Some(bin) = bin {
                let kind = if shared { "shared lib" } else { "binary" };
                ui::say_ok(&format!(
                    "Finished  emitted {} ({} AOT, {} bytes, profile {}) → compiled {kind} {} [{} {}]",
                    c_path.display(),
                    c_std.to_ascii_uppercase(),
                    source.len(),
                    profile.profile.name(),
                    bin.display(),
                    cc.unwrap_or("cc"),
                    profile.summary_for(cc.unwrap_or("cc"), target)
                ));
            } else {
                ui::say_ok(&format!(
                    "Finished  emitted {} ({} AOT, {} bytes) — pass --cc to compile",
                    c_path.display(),
                    c_std.to_ascii_uppercase(),
                    source.len()
                ));
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            ui::say_err(&format!("error: c emit: {e}"));
            ExitCode::FAILURE
        }
    }
}

fn cmd_check(file: &Path, ui: &mut ui::BuildUi) -> ExitCode {
    ui.begin("dependencies");
    if let Err(error) = ensure_resolved(file) {
        ui.fail(&error.to_string());
        return ExitCode::FAILURE;
    }
    ui.next(short_source(file));
    // LAW-BENCH-001 / E0504: benchmarks/**/*.sr must never import or call `host`.
    if is_benchmark(file)
        && let Ok(text) = fs::read_to_string(file)
        && let Err(v) = check_benchmark_file(file, &text)
    {
        ui::say_err(&format!("error[{}]: {}", v.code, v.diagnostic_message()));
        ui.fail("check failed (LAW-BENCH-001)");
        return ExitCode::FAILURE;
    }
    let mut result = analyze_cli_project_mode(file, true, false);
    if result.diagnostics.has_errors() {
        print_diags(&result);
        ui.fail("check failed");
        return ExitCode::FAILURE;
    }
    let warnings = warning_count(&result.diagnostics);
    ui.next(if warnings == 0 {
        "ok".to_string()
    } else {
        format!("{warnings} warning(s)")
    });

    let base = result.entry_dir.clone();
    let meta = optimize_module(&mut result.module, &result.typed, &mut result.interner);
    let chunk = Compiler::with_base(&mut result.interner, &result.typed, false, &base)
        .with_opt_meta(meta)
        .compile(&result.module);
    let stem = file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("super_module");
    let source = emit_c_module(
        &chunk,
        &result.interner,
        stem,
        EmitCOptions {
            typed: Some(&result.typed),
            module: Some(&result.module),
            omit_main: false,
            release: false,
            ..Default::default()
        },
    );
    ui.next(format!("C23, {} bytes", source.len()));

    // A Pod keeps the C in its target directory. For a loose file it stays only when the C
    // compiler rejects it, which is a bug worth reporting.
    let in_pod = pkg::default_artifact(file, "check", true, false);
    let keep = in_pod.is_some();
    let c_path = in_pod.map_or_else(
        || std::env::temp_dir().join(format!("super-check-{}.c", std::process::id())),
        |bin| bin.with_extension("c"),
    );
    ui.next("cc -fsyntax-only, as C23");
    ui.external_follows();
    let checked = syntax_check_c(&source, &c_path, None, "c23");
    if checked.is_ok() && !keep {
        let _ = fs::remove_file(&c_path);
    }
    match checked {
        Ok(_) => conclude(
            ui,
            &result,
            warnings,
            &format!("checked {}", file.display()),
        ),
        Err(error) => {
            ui.fail(&error);
            ExitCode::FAILURE
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn cmd_emit_c(
    file: &Path,
    profile: &ResolvedProfile,
    out_c: Option<&Path>,
    compile_c: bool,
    cc: Option<&str>,
    shared: bool,
    c_std: &str,
    outline_stmt_threshold: usize,
    target: &super_runtime::CompileTarget,
    features: &std::collections::BTreeSet<String>,
) -> ExitCode {
    emit_c_pipeline(
        file,
        profile,
        out_c,
        compile_c,
        cc,
        None,
        shared,
        c_std,
        outline_stmt_threshold,
        target,
        features,
    )
}

/// The C compiler of a build, for the options it takes.
fn compiler_name(applied: &pkg::AppliedBuild) -> &str {
    let usual = if applied.target.is_cross() {
        "clang"
    } else {
        "cc"
    };
    applied.cc.as_deref().unwrap_or(usual)
}

fn cmd_build(
    file: &Path,
    applied: &pkg::AppliedBuild,
    emit_only: bool,
    out_c: Option<&Path>,
    ui: &mut ui::BuildUi,
) -> ExitCode {
    let profile = &applied.profile;
    // A7: unused locals and params are errors under release profiles.
    if profile.strip_tests && std::env::var_os("SUPER_DENY_UNUSED").is_none() {
        // SAFETY: single-threaded CLI sets this before analysis; no concurrent env readers.
        unsafe { std::env::set_var("SUPER_DENY_UNUSED", "release") };
    }
    ui.begin("dependencies");
    ui.next(short_source(file));
    let mut result = analyze_cli_project_for_mode(
        file,
        &applied.target,
        &applied.features,
        matches!(
            profile.profile,
            super_runtime::BuildProfile::Dev | super_runtime::BuildProfile::Test
        ),
        false,
    );
    if result.diagnostics.has_errors() {
        print_diags(&result);
        ui.fail("check failed");
        return ExitCode::FAILURE;
    }
    let warnings = warning_count(&result.diagnostics);
    ui.next(if warnings == 0 {
        "ok".to_string()
    } else {
        format!("{warnings} warning(s)")
    });
    ui.next(profile.summary_for(compiler_name(applied), &applied.target));

    let base = result.entry_dir.clone();
    let meta = optimize_module(&mut result.module, &result.typed, &mut result.interner);
    let chunk = Compiler::with_base(
        &mut result.interner,
        &result.typed,
        profile.strip_tests,
        &base,
    )
    .with_opt_meta(meta)
    .compile(&result.module);

    if !applied.mode.native() && !emit_only {
        return write_bytecode(file, applied, chunk, &result, warnings, ui);
    }

    let native_out = applied.out.clone().or_else(|| {
        pkg::default_artifact_for(
            file,
            profile.profile.name(),
            true,
            profile.strip_tests,
            &applied.target,
        )
    });
    // A file outside a Pod is built into `target`, whichever engine it needs.
    let native_out = native_out.or_else(|| {
        let name = file.file_stem()?.to_str()?;
        (!emit_only && out_c.is_none())
            .then(|| Path::new("target").join(applied.target.artifact_name(name, applied.shared)))
    });
    let c_path = out_c
        .map(Path::to_path_buf)
        .unwrap_or_else(|| match &native_out {
            Some(bin) => bin.with_extension("c"),
            None => file.with_extension("c"),
        });
    if let Some(parent) = c_path.parent()
        && let Err(error) = fs::create_dir_all(parent)
    {
        ui.fail(&format!("mkdir {}: {error}", parent.display()));
        return ExitCode::FAILURE;
    }

    let engine = super_runtime::native::engine_for(&chunk, &result.interner, &applied.target);
    if engine == super_runtime::native::Engine::Vm {
        return build_with_vm(
            file, applied, emit_only, chunk, &result, warnings, &c_path, native_out, ui,
        );
    }

    let runtime_lib = match super_runtime::native::runtime_for(&engine, &applied.target) {
        Ok(lib) => lib,
        Err(error) if !emit_only => {
            ui.fail(&error);
            return ExitCode::FAILURE;
        }
        Err(_) => None,
    };

    let via = match applied.mode {
        pkg::CompileMode::Jit => "C23 AOT (mode jit)",
        _ => "C23 AOT",
    };
    ui.next(format!("{via} ({})", applied.target.triple));
    let stem = file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("super_module");
    let emit_opts = EmitCOptions {
        typed: Some(&result.typed),
        module: Some(&result.module),
        omit_main: applied.shared,
        release: profile.strip_tests,
        outline_stmt_threshold: applied.outline_stmt_threshold,
        tests: false,
        runtime: runtime_lib.is_some(),
        metal: applied.target.is_metal(),
        alone: false,
    };

    let codegen_dir = native_out
        .as_ref()
        .and_then(|bin| bin.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| {
            pkg::find_manifest(file)
                .and_then(|m| m.parent().map(|p| p.to_path_buf()))
                .map(|root| applied.target.artifact_dir(&root, profile.profile.name()))
                .unwrap_or_else(|| PathBuf::from("target"))
        });

    if emit_only {
        ui.set_detail(format!("{via}, emit-only"));
        if applied.codegen_units == pkg::CodegenUnits::Single {
            let source = emit_c_module(&chunk, &result.interner, stem, emit_opts);
            if let Err(error) = fs::write(&c_path, source.as_bytes()) {
                ui.fail(&format!("write {}: {error}", c_path.display()));
                return ExitCode::FAILURE;
            }
            return conclude(
                ui,
                &result,
                warnings,
                &format!(
                    "profile {} target {} [{} {}] → {}",
                    profile.profile.name(),
                    applied.target.triple,
                    applied.mode.name(),
                    applied.backend.name(),
                    c_path.display()
                ),
            );
        }
        let incremental = IncrementalEmitOptions {
            emit: emit_opts,
            module_name: stem,
            out_dir: &codegen_dir,
            keep_c: true,
        };
        if let Err(error) = emit_incremental_sources(&chunk, &result.interner, &incremental) {
            ui.fail(&error);
            return ExitCode::FAILURE;
        }
        return conclude(
            ui,
            &result,
            warnings,
            &format!(
                "profile {} codegen {} → {}",
                profile.profile.name(),
                applied.codegen_units.name(),
                codegen_dir.display()
            ),
        );
    }

    let cc_label = applied
        .cc
        .as_deref()
        .unwrap_or(if applied.target.is_cross() {
            "zig|clang"
        } else {
            "cc"
        });
    ui.next(format!(
        "{cc_label} {} [{}] codegen={}",
        profile.summary_for(compiler_name(applied), &applied.target),
        applied.target.triple,
        applied.codegen_units.name()
    ));
    ui.external_follows();
    let mut compile_opts = profile.compile_options_for(
        applied.cc.as_deref(),
        native_out.as_deref(),
        &applied.std,
        applied.shared,
        Some(&applied.target),
    );
    compile_opts.linking = compile_opts.linking.settled(&chunk, &result.interner);
    compile_opts.runtime_lib = runtime_lib.as_deref();
    let emit_opts = EmitCOptions {
        alone: compile_opts.may_stand_alone(),
        ..emit_opts
    };

    let build_result = if applied.codegen_units == pkg::CodegenUnits::Single {
        let source = emit_c_module(&chunk, &result.interner, stem, emit_opts);
        ui.set_detail(format!("{via}, {} bytes", source.len()));
        write_and_maybe_compile_with(&source, &c_path, true, &compile_opts)
    } else {
        ui.set_detail(format!(
            "{via}, incremental TU emission → {}",
            codegen_dir.display()
        ));
        let incremental = IncrementalEmitOptions {
            emit: emit_opts,
            module_name: stem,
            out_dir: &codegen_dir,
            keep_c: applied.keep_c,
        };
        write_and_compile_incremental(&chunk, &result.interner, &incremental, &compile_opts)
            .map(Some)
    };

    match build_result {
        Ok(Some(bin)) => {
            retire_bytecode_stub(&bin);
            conclude(
                ui,
                &result,
                warnings,
                &format!(
                    "profile {} target {} [{} {}] → {}",
                    profile.profile.name(),
                    applied.target.triple,
                    applied.mode.name(),
                    applied.backend.name(),
                    bin.display()
                ),
            )
        }
        Ok(None) => {
            ui.fail("the C compiler did not produce a binary");
            ExitCode::FAILURE
        }
        Err(error) => {
            ui.fail(&error);
            ExitCode::FAILURE
        }
    }
}

/// `chunk` with the source positions `result` knows, ready to run without its sources.
fn program_of(chunk: super_runtime::Chunk, result: &ProjectAnalyze) -> super_runtime::Program {
    let files = (0..result.files.len() as u32)
        .map(|i| {
            let span = super_core::Span::default().with_file(i);
            super_runtime::SourceMap::new(&result.source_of(span))
        })
        .collect();
    super_runtime::Program::new(chunk, &result.interner, files)
}

/// Build a native binary that runs the program on the VM in the runtime library.
#[allow(clippy::too_many_arguments)]
fn build_with_vm(
    file: &Path,
    applied: &pkg::AppliedBuild,
    emit_only: bool,
    chunk: super_runtime::Chunk,
    result: &ProjectAnalyze,
    warnings: usize,
    c_path: &Path,
    out: Option<PathBuf>,
    ui: &mut ui::BuildUi,
) -> ExitCode {
    ui.next(format!("program image ({})", applied.target.triple));
    let built = || -> Result<PathBuf, String> {
        let source = vm_launcher(chunk, result, applied.shared)?;
        if emit_only {
            return fs::write(c_path, source)
                .map(|()| c_path.to_path_buf())
                .map_err(|e| format!("write {}: {e}", c_path.display()));
        }
        let lib = super_runtime::native::find_runtime_lib(&applied.target)?;
        let mut options = applied.profile.compile_options_for(
            applied.cc.as_deref(),
            out.as_deref(),
            &applied.std,
            false,
            Some(&applied.target),
        );
        options.runtime_lib = Some(&lib);
        options.gc_sections = true;
        options.lto = super_runtime::c_emit::LtoMode::Off;
        let bin = write_and_maybe_compile_with(&source, c_path, true, &options)?;
        if !applied.keep_c {
            let _ = fs::remove_file(c_path);
        }
        bin.ok_or_else(|| "the C compiler did not produce a binary".into())
    };
    ui.next(format!("Super runtime [{}]", applied.target.triple));
    ui.external_follows();
    match built() {
        Ok(bin) => {
            if !emit_only {
                retire_bytecode_stub(&bin);
            }
            let detail = format!(
                "profile {} target {} [vm: uses channels, shared values or tasks] → {}",
                applied.profile.profile.name(),
                applied.target.triple,
                bin.display()
            );
            conclude(ui, result, warnings, &detail)
        }
        Err(error) => {
            ui.fail(&format!("{}: {error}", file.display()));
            ExitCode::FAILURE
        }
    }
}

/// C source of a program that runs on the VM: its bytecode and a `main` that starts it.
fn vm_launcher(
    chunk: super_runtime::Chunk,
    result: &ProjectAnalyze,
    shared: bool,
) -> Result<String, String> {
    if shared {
        return Err(
            "channels, shared values and tasks that do I/O or capture variables need the VM, \
             which a shared library cannot carry; embed the module with super-ffi instead"
                .into(),
        );
    }
    let image = program_of(chunk, result).to_bytes()?;
    Ok(super_runtime::native::image_launcher(&image))
}

/// Run a `.superb` program image.
fn run_image(file: &Path) -> ExitCode {
    let program = fs::read(file)
        .map_err(|e| e.to_string())
        .and_then(|bytes| super_runtime::Program::from_bytes(&bytes));
    let program = match program {
        Ok(program) => program,
        Err(error) => {
            ui::say_err(&format!("error: {}: {error}", file.display()));
            return ExitCode::FAILURE;
        }
    };
    match program.run(Arc::new(default_host_env())) {
        Ok(status) => ExitCode::from(status),
        Err(failure) => {
            ui::say_err(&program.describe(&failure));
            super_host::program_failed();
            ExitCode::FAILURE
        }
    }
}

fn write_bytecode(
    file: &Path,
    applied: &pkg::AppliedBuild,
    chunk: super_runtime::Chunk,
    result: &super_frontend::ProjectAnalyze,
    warnings: usize,
    ui: &mut ui::BuildUi,
) -> ExitCode {
    let profile = &applied.profile;
    let ops = chunk.ops.len();
    let image = match program_of(chunk, result).to_bytes() {
        Ok(image) => image,
        Err(error) => {
            ui.fail(&error);
            return ExitCode::FAILURE;
        }
    };
    ui.next(format!("{ops} ops, {} bytes", image.len()));
    let out = applied.out.clone().unwrap_or_else(|| {
        pkg::default_artifact(file, profile.profile.name(), false, profile.strip_tests)
            .unwrap_or_else(|| {
                file.with_extension(if profile.strip_tests {
                    "superb"
                } else {
                    "superb-dev"
                })
            })
    });
    if let Some(parent) = out.parent()
        && let Err(error) = fs::create_dir_all(parent)
    {
        ui.fail(&format!("mkdir {}: {error}", parent.display()));
        return ExitCode::FAILURE;
    }
    if let Err(error) = fs::write(&out, image) {
        ui.fail(&format!("write {}: {error}", out.display()));
        return ExitCode::FAILURE;
    }
    conclude(
        ui,
        result,
        warnings,
        &format!(
            "profile {} [bytecode {}] → {}",
            profile.profile.name(),
            applied.backend.name(),
            out.display()
        ),
    )
}

fn conclude(
    ui: &mut ui::BuildUi,
    result: &ProjectAnalyze,
    warnings: usize,
    detail: &str,
) -> ExitCode {
    ui.seal();
    if warnings > 0 {
        print_diags(result);
    }
    ui.status(warnings, detail);
    ExitCode::SUCCESS
}

fn warning_count(diags: &super_core::Diagnostics) -> usize {
    diags
        .iter()
        .filter(|diag| diag.severity == super_core::Severity::Warning)
        .count()
}

fn short_source(file: &Path) -> String {
    match (
        file.parent().and_then(|parent| parent.file_name()),
        file.file_name(),
    ) {
        (Some(dir), Some(name)) => {
            format!("{}/{}", dir.to_string_lossy(), name.to_string_lossy())
        }
        (_, Some(name)) => name.to_string_lossy().into_owned(),
        _ => file.display().to_string(),
    }
}

fn retire_bytecode_stub(bin: &Path) {
    let Some(dir) = bin.parent() else {
        return;
    };
    let Some(name) = bin.file_name().and_then(|name| name.to_str()) else {
        return;
    };
    let _ = fs::remove_file(dir.join(format!("{name}.superb")));
    let _ = fs::remove_file(dir.join(format!("{name}.superb-dev")));
}

fn cmd_verify(
    file: &Path,
    locked_laws: bool,
    require_proved: bool,
    solver: Option<&str>,
    timeout: Option<u64>,
    jobs: Option<std::num::NonZeroUsize>,
    json: bool,
) -> ExitCode {
    // LAW-BENCH-001 / E0504 structural discharge before behavioral #law tiers.
    if is_benchmark(file)
        && let Ok(text) = fs::read_to_string(file)
        && let Err(v) = check_benchmark_file(file, &text)
    {
        ui::say_err(&format!("error[{}]: {}", v.code, v.diagnostic_message()));
        return ExitCode::FAILURE;
    }
    let mut result = analyze_cli_project(file);
    if result.diagnostics.has_errors() {
        print_diags(&result);
        return ExitCode::FAILURE;
    }

    let pod_root = pkg::find_manifest(file).and_then(|m| m.parent().map(|p| p.to_path_buf()));

    let mut law_lock = std::collections::BTreeMap::new();
    let lock_path = pod_root.as_ref().map(|r| r.join("laws.lock"));
    if let Some(path) = &lock_path
        && let Ok(text) = fs::read_to_string(path)
    {
        law_lock = parse_laws_lock(&text);
    }

    let mut solver_kind = SolverKind::Auto;
    if let Some(raw) = solver {
        match SolverKind::parse(raw) {
            Ok(s) => solver_kind = s,
            Err(e) => {
                ui::say_err(&format!("error: {e}"));
                return ExitCode::FAILURE;
            }
        }
    } else if let Some(manifest_path) = pkg::find_manifest(file)
        && let Ok(manifest) = pkg::parse_manifest(&manifest_path)
        && let Some(raw) = manifest.verify.solver.as_deref()
    {
        match SolverKind::parse(raw) {
            Ok(s) => solver_kind = s,
            Err(e) => {
                ui::say_err(&format!("error: Pod.toml [verify] solver: {e}"));
                return ExitCode::FAILURE;
            }
        }
    }

    // LAW-BENCH-001: structural discharge over benchmarks/ when present in the
    // repo (or when the entry itself lives under benchmarks/).
    let bench_root = find_benchmarks_root(Some(file))
        .or_else(|| {
            pod_root
                .as_deref()
                .and_then(|r| find_benchmarks_root(Some(r)))
        })
        .or_else(|| find_benchmarks_root(None));

    let executor = match VmLawExecutor::new(
        &result.module,
        &result.typed,
        &result.interner,
        &result.entry_dir,
        Some(Arc::new(default_host_env())),
    ) {
        Ok(executor) => executor,
        Err(e) => {
            ui::say_err(&format!("error: cannot run the laws: {e}"));
            return ExitCode::FAILURE;
        }
    };
    let opts = VerifyOptions {
        locked_laws,
        require_proved,
        executor: Some(Arc::new(executor)),
        sources: Arc::clone(&result.sources),
        solver: solver_kind,
        timeout_ms: timeout.unwrap_or(super_frontend::DEFAULT_VERIFY_TIMEOUT_MS),
        jobs: jobs.map_or_else(super_frontend::law_jobs, Into::into),
        pod_root: pod_root.clone(),
        law_lock,
        bench_root: bench_root.clone(),
    };

    let mut report = verify_module(
        &result.module,
        &result.interner,
        &mut result.diagnostics,
        &opts,
    );

    // If the module had zero `#law` items but we still have a benchmarks tree,
    // ensure LAW-BENCH-001 ran (verify_module already does when bench_root is set;
    // this branch covers a dedicated `super verify --bench-purity` style invoke
    // where analyze might be of a non-law file).
    if bench_root.is_some()
        && !report
            .results
            .iter()
            .any(|r| r.name == super_frontend::LAW_BENCH_001_NAME)
        && let Some(root) = &bench_root
    {
        let (_proof, result_law) = prove_law_bench_001(root);
        report.laws_seen += 1;
        report.proofs_seen += 1;
        if !result_law.passed {
            ui::say_err(&format!(
                "FAIL {} — {}",
                result_law.name, result_law.message
            ));
        }
        report.results.push(result_law);
    }

    if !locked_laws
        && let Some(path) = &lock_path
        && !report.new_lock.is_empty()
    {
        // The other files of the Pod keep their laws.
        let mut whole = opts.law_lock.clone();
        whole.append(&mut report.new_lock);
        if whole != opts.law_lock
            && let Err(e) = fs::write(path, format_laws_lock(&whole))
        {
            ui::say_err(&format!("error: cannot write {}: {e}", path.display()));
            return ExitCode::FAILURE;
        }
    }

    if json {
        ui::outln!("{}", report.to_json());
    } else {
        for r in &report.results {
            let refusal = report.refusal(r);
            if r.passed && refusal.is_none() {
                let lemmas = match r.lemmas {
                    0 => String::new(),
                    n => format!(" [{n} lemma(s)]"),
                };
                ui::say_ok(&format!(
                    "{:<9} {} — {}{lemmas}",
                    r.outcome.name(),
                    r.name,
                    r.message
                ));
                continue;
            }
            let why = refusal.map_or_else(String::new, |by| format!(" ({by})"));
            ui::say_err(&format!(
                "{:<9} {}{why} — {}",
                r.outcome.name(),
                r.name,
                r.message
            ));
            if let Some(goal) = &r.open_goal {
                ui::say_err(&format!("          open goal: {goal}"));
            }
        }
        if report.laws_seen == 0 {
            ui::say_ok("super verify: no #law items found");
        } else {
            let summary = format!(
                "super verify: {} ({} laws, {} proofs, solver {})",
                report.tally(),
                report.laws_seen,
                report.proofs_seen,
                solver_kind.name()
            );
            if report.passed() {
                ui::say_ok(&summary);
            } else {
                ui::say_err(&summary);
            }
        }
        if result.diagnostics.has_errors() {
            print_diags(&result);
        }
    }

    if report.passed() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// When `[verify] require-on-release = true`, run verification before a release build.
fn maybe_require_verify(file: &Path, release: bool) -> ExitCode {
    if !release {
        return ExitCode::SUCCESS;
    }
    let Some(manifest_path) = pkg::find_manifest(file) else {
        return ExitCode::SUCCESS;
    };
    let Ok(manifest) = pkg::parse_manifest(&manifest_path) else {
        return ExitCode::SUCCESS;
    };
    if !manifest.verify.require_on_release {
        return ExitCode::SUCCESS;
    }
    ui::say_ok("verify: [verify] require-on-release — running `super verify --locked-laws`");
    cmd_verify(
        file,
        true,
        false,
        manifest.verify.solver.as_deref(),
        None,
        None,
        false,
    )
}

fn cmd_pod(command: PodCmd) -> ExitCode {
    match command {
        PodCmd::Pack {
            out,
            skip_gate,
            path,
        } => cmd_pod_pack(&path, out.as_deref(), skip_gate),
        PodCmd::Extract { file, dir } => match pod_archive::extract_archive(&file, &dir) {
            Ok(info) => {
                ui::say_ok(&format!(
                    "extracted {} {} (format {}) → {}",
                    info.name,
                    info.version,
                    info.format,
                    dir.display()
                ));
                ExitCode::SUCCESS
            }
            Err(e) => command_error(e),
        },
        PodCmd::Verify { file, hash } => cmd_pod_verify(&file, hash.as_deref()),
    }
}

fn cmd_pod_pack(path: &Path, out: Option<&Path>, skip_gate: bool) -> ExitCode {
    let Some(manifest_path) = pkg::find_manifest(path) else {
        return command_error(format!(
            "could not find {} from {}",
            pkg::MANIFEST_POD,
            path.display()
        ));
    };
    let root = manifest_path.parent().unwrap_or(Path::new("."));
    let manifest = match pkg::parse_manifest(&manifest_path) {
        Ok(m) => m,
        Err(e) => return command_error(e),
    };
    let id = match manifest.identity() {
        Ok(id) => id,
        Err(e) => return command_error(e),
    };
    let default_out = root
        .join("target")
        .join(format!("{}-{}.pod", id.name, id.version));
    let out_path = out.map(Path::to_path_buf).unwrap_or(default_out);

    let packed = match pod_archive::pack_directory(root, &out_path) {
        Ok(p) => p,
        Err(e) => return command_error(e),
    };
    if let Err(e) = pod_archive::write_lock_content_hash(&manifest_path, &packed.content_hash) {
        return command_error(e);
    }
    ui::say_ok(&format!(
        "packed {} ({} bytes, {})",
        packed.archive.display(),
        packed.bytes,
        packed.content_hash
    ));

    if skip_gate {
        return ExitCode::SUCCESS;
    }

    // D4 gate: extract → compile clean → test VM, JIT and C23.
    let tmp = match Unpacked::new() {
        Ok(t) => t,
        Err(e) => return command_error(e),
    };
    let extract_root = tmp.0.join("extract");
    if let Err(e) = pod_archive::extract_archive(&packed.archive, &extract_root) {
        return command_error(format!("gate extract failed: {e}"));
    }
    if let Err(e) = pod_archive::verify_hash(&packed.archive, &packed.content_hash) {
        return command_error(format!("gate hash failed: {e}"));
    }
    let entry = match resolve_pod_entry(&extract_root) {
        Ok(e) => e,
        Err(e) => return command_error(e),
    };
    ui::say_ok(&format!("gate: testing {}", entry.display()));

    // The tests with the interpreter alone, then with all that can be native code native from
    // the first call on.
    let interpreted = match run_tests_on_entry(&entry, JitOptions::OFF) {
        Ok(n) => n,
        Err(e) => return command_error(format!("gate VM failed: {e}")),
    };
    ui::say_ok(&format!("gate VM: {interpreted} assertion(s) passed"));
    match run_tests_on_entry(&entry, JitOptions::EAGER) {
        Ok(n) if n == interpreted => ui::say_ok(&format!("gate JIT: {n} assertion(s) passed")),
        Ok(n) => {
            return command_error(format!(
                "gate JIT failed: {n} assertion(s) passed, not {interpreted}"
            ));
        }
        Err(e) => return command_error(format!("gate JIT failed: {e}")),
    }

    // C23 backend: emit + syntax-check
    match gate_c23(&entry) {
        Ok(true) => ui::say_ok("gate C23: emit + syntax-check ok"),
        Ok(false) => ui::say_ok("gate C23: emit ok; no C compiler here to check the code"),
        Err(e) => return command_error(format!("gate C23 failed: {e}")),
    }

    ui::say_ok("pod pack gate: VM + JIT + C23 green");
    ExitCode::SUCCESS
}

/// A directory for the unpacked copy of a pod, which goes away with it.
struct Unpacked(PathBuf);

impl Unpacked {
    fn new() -> Result<Self, String> {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let name = format!(
            "super-pod-{}-{}",
            std::process::id(),
            now.map_or(0, |d| d.as_nanos())
        );
        let dir = std::env::temp_dir().join(name);
        fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
        Ok(Self(dir))
    }
}

impl Drop for Unpacked {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn resolve_pod_entry(root: &Path) -> Result<PathBuf, String> {
    let manifest_path = root.join(pkg::MANIFEST_POD);
    pkg::package_entry(&manifest_path)
        .ok_or_else(|| format!("could not resolve Pod entry under {}", root.display()))
}

fn run_tests_on_entry(entry: &Path, jit: JitOptions) -> Result<usize, String> {
    let mut result = analyze_cli_project(entry);
    if result.diagnostics.has_errors() {
        return Err(format!(
            "analyze errors: {}",
            result
                .diagnostics
                .iter()
                .map(|d| d.to_string())
                .collect::<Vec<_>>()
                .join("; ")
        ));
    }
    let base = result.entry_dir.clone();
    super_runtime::run_tests_with_jit(
        &result.module,
        &result.typed,
        &mut result.interner,
        &base,
        Some(Arc::new(default_host_env())),
        jit,
    )
    .map_err(|e| e.error.to_string())
}

/// False when there is no C compiler to ask.
fn gate_c23(entry: &Path) -> Result<bool, String> {
    let mut result = analyze_cli_project(entry);
    if result.diagnostics.has_errors() {
        return Err("analyze failed".into());
    }
    let base = result.entry_dir.clone();
    let meta = optimize_module(&mut result.module, &result.typed, &mut result.interner);
    let chunk = Compiler::with_base(&mut result.interner, &result.typed, false, &base)
        .with_opt_meta(meta)
        .compile(&result.module);
    let stem = entry
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("pod_module");
    let source = emit_c_module(
        &chunk,
        &result.interner,
        stem,
        EmitCOptions {
            typed: Some(&result.typed),
            module: Some(&result.module),
            omit_main: false,
            release: true,
            ..Default::default()
        },
    );
    let out_c = std::env::temp_dir().join(format!("super-pod-gate-{}.c", std::process::id()));
    let checked = syntax_check_c(&source, &out_c, None, "c23")
        .map_err(|e| format!("cc -fsyntax-only: {e}"))?;
    let _ = fs::remove_file(&out_c);
    Ok(checked)
}

fn cmd_pod_verify(file: &Path, hash: Option<&str>) -> ExitCode {
    let bytes = match fs::read(file) {
        Ok(b) => b,
        Err(e) => return command_error(e.to_string()),
    };
    if bytes.len() < 4 || bytes[..4] != pod_archive::ZSTD_MAGIC {
        return command_error(format!(
            "{} is not a zstd .pod (missing magic)",
            file.display()
        ));
    }
    let tmp = match Unpacked::new() {
        Ok(t) => t,
        Err(e) => return command_error(e),
    };
    let dest = tmp.0.join("v");
    match pod_archive::extract_archive(file, &dest) {
        Ok(info) => {
            ui::say_ok(&format!(
                "verify structure: {} {} format={} ok",
                info.name, info.version, info.format
            ));
        }
        Err(e) => return command_error(e),
    }
    let expected = if let Some(h) = hash {
        Some(h.to_owned())
    } else if let Some(manifest) = pkg::find_manifest(Path::new(".")) {
        match pkg::parse_manifest(&manifest) {
            Ok(m) => match m.identity() {
                Ok(id) => pod_archive::lock_content_hash(&manifest, &id.name)
                    .ok()
                    .flatten(),
                Err(_) => None,
            },
            Err(_) => None,
        }
    } else {
        None
    };
    if let Some(h) = expected {
        if let Err(e) = pod_archive::verify_hash(file, &h) {
            return command_error(e);
        }
        ui::say_ok(&format!("verify hash: {h}"));
    } else {
        let got = pod_archive::content_hash(&bytes);
        ui::say_ok(&format!("verify hash (computed): {got}"));
    }
    ExitCode::SUCCESS
}

/// Build the `test` blocks of `file` with the C23 backend and run them.
fn run_native_tests(file: &Path, result: &mut ProjectAnalyze) -> Result<String, String> {
    let base = result.entry_dir.clone();
    let meta = optimize_module(&mut result.module, &result.typed, &mut result.interner);
    let chunk = Compiler::with_base(&mut result.interner, &result.typed, false, &base)
        .with_opt_meta(meta)
        .compile_tests(&result.module);
    if chunk.tests.is_empty() {
        return Ok("no tests".into());
    }
    let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or("tests");
    let host = super_runtime::CompileTarget::host();
    let engine = super_runtime::native::engine_for(&chunk, &result.interner, &host);
    let on_vm = engine == super_runtime::native::Engine::Vm;
    let runtime_lib = super_runtime::native::runtime_for(&engine, &host)?;
    let source = if on_vm {
        super_runtime::native::image_launcher(&program_of(chunk, result).to_bytes()?)
    } else {
        emit_c_module(
            &chunk,
            &result.interner,
            stem,
            EmitCOptions {
                typed: Some(&result.typed),
                module: Some(&result.module),
                tests: true,
                runtime: runtime_lib.is_some(),
                ..Default::default()
            },
        )
    };
    let dir = std::env::temp_dir().join(format!("super-test-{}", std::process::id()));
    fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let c_path = dir.join(format!("{stem}.c"));
    let bin = dir.join(stem);
    let options = super_runtime::c_emit::CCompileOptions {
        out_bin: Some(bin.as_path()),
        opt: super_runtime::c_emit::CodegenOpt::O1,
        needs_threads: !on_vm,
        runtime_lib: runtime_lib.as_deref(),
        ..Default::default()
    };
    let outcome = write_and_maybe_compile_with(&source, &c_path, true, &options).and_then(|_| {
        let mut tests = std::process::Command::new(&bin);
        if std::env::var_os("SUPER_GUI").is_none() {
            tests.env("SUPER_GUI", "headless");
        }
        tests
            .current_dir(std::env::current_dir().unwrap_or_default())
            // For tests that start the toolchain: `/proc/self/exe` is the test program here.
            .env("SUPER_BIN", std::env::current_exe().unwrap_or_default())
            .output()
            .map_err(|e| format!("run {}: {e}", bin.display()))
    });
    if std::env::var_os("SUPER_KEEP_C").is_none() {
        let _ = fs::remove_dir_all(&dir);
    }
    let out = outcome?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let last = stdout.lines().next_back().unwrap_or_default().to_owned();
    if out.status.success() {
        return Ok(if on_vm {
            "passed on the runtime library's VM".into()
        } else {
            last
        });
    }
    Err(format!(
        "{}{last}\n{}",
        String::from_utf8_lossy(&out.stderr),
        out.status
    ))
}

fn ensure_test_profile(path: &Path) -> Result<(), String> {
    if pkg::find_manifest(path).is_none() {
        return Ok(());
    };
    pkg::resolve_workspace(path, false)?;
    let Some(manifest_path) = pkg::find_manifest(path) else {
        return Ok(());
    };
    let manifest = pkg::parse_manifest(&manifest_path)?;
    let choices = pkg::CliBuildChoices {
        profile: Some("test"),
        ..Default::default()
    };
    let dir = manifest_path.parent().unwrap_or(Path::new("."));
    pkg::apply_manifest(&manifest, dir, choices).map(|_| ())
}

/// Canonical Super source extension is `.sr`; `.sup` is accepted as a legacy alias.
fn is_sr_source(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("sr") | Some("sup")
    )
}

/// `*.law.sr` / `*.proof.sr` are verify-only companions — not standalone test units.
fn is_verify_sidecar(path: &Path) -> bool {
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
    name.ends_with(".law.sr") || name.ends_with(".proof.sr")
}

fn collect_sr_files(path: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if path.is_file() {
        if is_sr_source(path) && !is_verify_sidecar(path) {
            out.push(path.to_path_buf());
        }
        return out;
    }
    fn collect_into(dir: &Path, out: &mut Vec<PathBuf>) {
        if let Ok(entries) = fs::read_dir(dir) {
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() {
                    // Build output and the code of others.
                    let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
                    if matches!(name, "target" | "vendor" | ".git" | "node_modules") {
                        continue;
                    }
                    collect_into(&p, out);
                } else if is_sr_source(&p) && !is_verify_sidecar(&p) {
                    out.push(p);
                }
            }
        }
    }
    collect_into(path, &mut out);
    out.sort();
    out
}

/// The programs of `super bench`. Each prints the median and the 95th percentile of its laps in
/// nanoseconds, the things done in a lap, and the number of laps.
const BENCHES: [(&str, &str); 2] = [
    ("things moved", include_str!("../bench/ecs.sr")),
    (
        "orders over HTTP + JSON",
        include_str!("../bench/http_json.sr"),
    ),
];

fn cmd_bench() -> ExitCode {
    let dir = std::env::temp_dir().join(format!("super-bench-{}", std::process::id()));
    let outcome = run_benches(&dir);
    let _ = fs::remove_dir_all(&dir);
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            ui::say_err(&format!("error: {e}"));
            ExitCode::FAILURE
        }
    }
}

fn run_benches(dir: &Path) -> Result<(), String> {
    use std::process::Command;
    let output = |command: &mut Command| {
        let out = command
            .current_dir(dir)
            .output()
            .map_err(|e| e.to_string())?;
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
        }
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    };
    fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let toolchain = std::env::current_exe().map_err(|e| e.to_string())?;
    for (at, (what, source)) in BENCHES.iter().enumerate() {
        let file = dir.join(format!("bench{at}.sr"));
        fs::write(&file, source).map_err(|e| format!("write {}: {e}", file.display()))?;
        let ran = output(Command::new(&toolchain).arg("run").arg(&file))?;
        ui::outln!("{}", bench_line(what, "super run", &ran)?);
        let binary = dir.join(format!("bench{at}"));
        let mut build = Command::new(&toolchain);
        build.args(["build", "--release", "--out"]).arg(&binary);
        output(build.arg(&file)).map_err(|e| format!("native build: {e}"))?;
        let ran = output(&mut Command::new(&binary))?;
        ui::outln!("{}", bench_line(what, "native", &ran)?);
    }
    Ok(())
}

fn bench_line(what: &str, engine: &str, printed: &str) -> Result<String, String> {
    let numbers: Vec<f64> = printed
        .split_whitespace()
        .filter_map(|n| n.parse().ok())
        .collect();
    let [median, p95, things, laps] = numbers[..] else {
        return Err(format!("{what}: unexpected output {printed:?}"));
    };
    let each = |ns: f64| ns / things;
    let rate = 1e9 / each(median);
    let rate = match rate {
        r if r >= 1e6 => format!("{:.0} million", r / 1e6),
        r => format!("{r:.0}"),
    };
    Ok(format!(
        "{what:<24} {engine:<10} {rate:>12} a second   {:.1} ns each (95%: {:.1} ns)   {laps} laps of {things}",
        each(median),
        each(p95),
    ))
}

#[cfg(test)]
mod cli_tests {
    use super::{Cli, Commands, NativeOpts, bench_line, pkg};
    use clap::Parser;
    use super_runtime::BuildProfile;

    fn native(argv: &[&str]) -> NativeOpts {
        let cli = Cli::try_parse_from(argv).unwrap_or_else(|err| panic!("{err}"));
        match cli.command {
            Commands::Build { native, .. } => native,
            other => panic!("expected build, got {other:?}"),
        }
    }

    fn resolved(argv: &[&str]) -> super_runtime::ResolvedProfile {
        let opts = native(argv);
        pkg::apply_cli(opts.choices(None, None, None, false))
            .unwrap_or_else(|err| panic!("{err}"))
            .profile
    }

    #[test]
    fn short_run_and_build_aliases() {
        let run = Cli::try_parse_from(["super", "r", "main.sr"]).expect("super r");
        assert!(matches!(run.command, Commands::Run { jit: false, .. }));
        let built = native(&["super", "b", "main.sr"]);
        assert!(!built.release && !built.debug);
        assert_eq!(
            resolved(&["super", "b", "main.sr"]).profile,
            BuildProfile::Dev
        );
        let bare = Cli::try_parse_from(["super", "b"]).expect("super b");
        assert!(matches!(bare.command, Commands::Build { file: None, .. }));
        let bare_run = Cli::try_parse_from(["super", "r"]).expect("super r");
        assert!(matches!(bare_run.command, Commands::Run { file: None, .. }));
    }

    #[test]
    fn a_bench_line_counts_single_things() {
        let line = bench_line("orders", "native", "2000 3000 10 7\n").unwrap();
        for part in [
            "orders",
            "native",
            "5 million a second",
            "200.0 ns each",
            "300.0 ns",
            "7 laps of 10",
        ] {
            assert!(line.contains(part), "{part} in {line}");
        }
        assert!(bench_line("orders", "native", "2000 3000").is_err());
    }

    #[test]
    fn lsp_and_mcp_parse() {
        assert!(matches!(
            Cli::try_parse_from(["super", "lsp"]).unwrap().command,
            Commands::Lsp
        ));
        assert!(matches!(
            Cli::try_parse_from(["super", "mcp"]).unwrap().command,
            Commands::Mcp
        ));
    }

    #[test]
    fn install_clean_and_which_parse() {
        let install = Cli::try_parse_from(["super", "i", "--force", "--bin-dir", "bin"]).unwrap();
        assert!(matches!(
            install.command,
            Commands::Install {
                force: true,
                bin_dir: Some(_),
                ..
            }
        ));
        let uninstall = Cli::try_parse_from(["super", "u", "hello"]).unwrap();
        assert!(matches!(
            uninstall.command,
            Commands::Uninstall { name: Some(_) }
        ));
        assert!(Cli::try_parse_from(["super", "list"]).is_ok());
        assert!(Cli::try_parse_from(["super", "installed"]).is_ok());
        assert!(Cli::try_parse_from(["super", "which"]).is_ok());
        let debug = Cli::try_parse_from(["super", "clean", "-d"]).unwrap();
        assert!(matches!(
            debug.command,
            Commands::Clean {
                debug: true,
                release: false,
                all: false,
                ..
            }
        ));
        assert!(Cli::try_parse_from(["super", "clean", "-r"]).is_ok());
        assert!(Cli::try_parse_from(["super", "clean", "-a"]).is_ok());
        assert!(Cli::try_parse_from(["super", "clean"]).is_ok());
        assert!(Cli::try_parse_from(["super", "clean", "-d", "-r"]).is_err());
        assert!(Cli::try_parse_from(["super", "clean", "-d", "-a"]).is_err());
    }

    #[test]
    fn release_and_debug_short_flags() {
        let release = native(&["super", "b", "-r", "--c23", "main.sr"]);
        assert!(release.release);
        assert_eq!(
            resolved(&["super", "b", "-r", "--c23", "main.sr"]).profile,
            BuildProfile::Release
        );
        let debug = resolved(&["super", "b", "-d", "main.sr"]);
        assert_eq!(debug.profile, BuildProfile::Dev);
        assert!(debug.summary().contains("-O0"));
        let mixed = native(&["super", "b", "-r", "-d", "main.sr"]);
        assert!(pkg::apply_cli(mixed.choices(None, None, None, false)).is_err());
    }
}
