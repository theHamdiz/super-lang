//! Transpile Super bytecode to optimized standalone C.
//!
//! Arithmetic / control-flow ops lower to native C; host calls fall back to a
//! thin runtime shim so the output remains linkable with `cc -O3`.

use crate::bytecode::{Chunk, Op};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use super_core::{Interner, SymId, TypeId};
use super_frontend::ast::{Item, Module, StructDef, SumDef, TypeExpr};
use super_frontend::sema::{TypeKind, TypedModule};

mod bits;
mod boxed;
mod flow;
mod incremental;
mod outline;
mod ownership;
mod places;
mod ranges;
mod share;
mod unboxed;

pub use incremental::{
    IncrementalEmitOptions, emit_incremental_sources, write_and_compile_incremental,
};
pub use outline::DEFAULT_OUTLINE_STMT_THRESHOLD;

/// Options controlling C source emission (ABI layouts, entry symbol, test stripping).
#[derive(Clone, Debug)]
pub struct EmitCOptions<'a> {
    pub typed: Option<&'a TypedModule>,
    pub module: Option<&'a Module>,
    /// When true, omit `int main` (shared library / host-loaded module).
    pub omit_main: bool,
    /// Recorded in banner comment (`release` strips `test` blocks at compile time).
    pub release: bool,
    /// Max C statements per lowered function before automatic outlining (`0` disables).
    /// Defaults to [`DEFAULT_OUTLINE_STMT_THRESHOLD`] (~1500).
    pub outline_stmt_threshold: usize,
    /// The chunk came from `Compiler::compile_tests`: `main` reports the assertion count.
    pub tests: bool,
    /// The program is linked with the runtime library, which serves every host function that C
    /// does not.
    pub runtime: bool,
    /// The program runs without an operating system, and brings its own C library.
    pub metal: bool,
    /// The program brings its own C library for Linux if it can: see [`crate::native::computes_only`].
    pub alone: bool,
}

impl Default for EmitCOptions<'_> {
    fn default() -> Self {
        Self {
            typed: None,
            module: None,
            omit_main: false,
            release: false,
            outline_stmt_threshold: DEFAULT_OUTLINE_STMT_THRESHOLD,
            tests: false,
            runtime: false,
            metal: false,
            alone: false,
        }
    }
}

/// Host-compiler optimization level. Spellings match `gcc`/`clang` (`-O3`, `-Os`, `-Oz`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodegenOpt {
    O0,
    O1,
    O2,
    O3,
    /// Optimize for size (`-Os`).
    Os,
    /// Optimize harder for size (`-Oz`).
    Oz,
    /// Optimize while keeping a debugger usable (`-Og`).
    Og,
    /// `-Ofast` (relaxes IEEE where the host compiler does).
    Ofast,
}

impl CodegenOpt {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().trim_start_matches("-O").trim_start_matches('O') {
            "0" => Ok(Self::O0),
            "1" => Ok(Self::O1),
            "2" => Ok(Self::O2),
            "3" => Ok(Self::O3),
            "s" | "size" => Ok(Self::Os),
            "z" => Ok(Self::Oz),
            "g" => Ok(Self::Og),
            "fast" => Ok(Self::Ofast),
            other => Err(format!(
                "unknown optimization level `{other}` (expected 0, 1, 2, 3, s, z, g, fast)"
            )),
        }
    }

    pub fn flag(self) -> &'static str {
        match self {
            Self::O0 => "-O0",
            Self::O1 => "-O1",
            Self::O2 => "-O2",
            Self::O3 => "-O3",
            Self::Os => "-Os",
            Self::Oz => "-Oz",
            Self::Og => "-Og",
            Self::Ofast => "-Ofast",
        }
    }
}

/// Link-time optimization, matching cargo's `lto` and gcc's `-flto`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LtoMode {
    Off,
    Thin,
    Fat,
}

impl LtoMode {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim() {
            "off" | "none" | "false" | "0" => Ok(Self::Off),
            "thin" => Ok(Self::Thin),
            "fat" | "full" | "on" | "true" | "1" => Ok(Self::Fat),
            other => Err(format!(
                "unknown lto mode `{other}` (expected off, thin, fat)"
            )),
        }
    }

    /// Host flag. GCC has no `-flto=thin`; that spelling is Clang's.
    /// `zig cc` is Clang-compatible (`-flto=auto` is rejected by peer).
    pub fn flag(self, compiler: &str) -> Option<&'static str> {
        let name = compiler.rsplit(['/', '\\']).next().unwrap_or(compiler);
        let clang_like = name.contains("clang") || name == "zig" || name.starts_with("zig");
        match (self, clang_like) {
            (Self::Off, _) => None,
            (Self::Thin, true) => Some("-flto=thin"),
            (Self::Thin, false) => Some("-flto=auto"),
            (Self::Fat, true) => Some("-flto=full"),
            // GCC `-flto` alone serializes LTRANS and warns; `-flto=auto` keeps fat LTO parallel.
            (Self::Fat, false) => Some("-flto=auto"),
        }
    }
}

/// Named build profile. `dev` is the default; `--release` selects [`Release`](Self::Release).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildProfile {
    Dev,
    /// Optimized tests: faster than `dev`, still keeps `test` blocks and debug info.
    Test,
    Release,
    Size,
    Fast,
}

/// Extra host flags that only the peak profiles ask for (GCC).
const MAX_SPEED_FLAGS: &[&str] = &[
    "-fomit-frame-pointer",
    "-funroll-loops",
    "-fno-plt",
    "-fno-semantic-interposition",
    // Physics / solver leaves are large once `#inline` expands; raise GCC's
    // heuristic so `always_inline` callees actually flatten into the grid loop.
    "-finline-limit=100000",
    "-fpartial-inlining",
];
/// What Clang and `zig cc` know of them.
const MAX_SPEED_FLAGS_CLANG: &[&str] = &["-fomit-frame-pointer", "-funroll-loops", "-fno-plt"];

impl BuildProfile {
    pub fn parse(name: &str) -> Result<Self, String> {
        match name.trim() {
            "dev" | "debug" => Ok(Self::Dev),
            "test" => Ok(Self::Test),
            "release" | "rel" => Ok(Self::Release),
            "size" | "release-size" | "minsize" => Ok(Self::Size),
            "fast" | "release-fast" => Ok(Self::Fast),
            other => Err(format!(
                "unknown profile `{other}` (expected dev, test, release, size, fast)"
            )),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Dev => "dev",
            Self::Test => "test",
            Self::Release => "release",
            Self::Size => "size",
            Self::Fast => "fast",
        }
    }

    fn preset(self) -> ProfilePreset {
        match self {
            Self::Dev => ProfilePreset {
                opt: CodegenOpt::O0,
                lto: LtoMode::Off,
                strip: false,
                debug_info: true,
                target_cpu: None,
                fast_math: false,
                gc_sections: false,
                strip_tests: false,
                max_speed: false,
                // Dynamic link keeps `super test` / debug rebuilds light.
                linking: Linking::Dynamic,
            },
            // Tests stay correct and debuggable, but -O2 keeps large suites from
            // running at the unoptimized dev speed.
            Self::Test => ProfilePreset {
                opt: CodegenOpt::O2,
                lto: LtoMode::Off,
                strip: false,
                debug_info: true,
                target_cpu: Some("native"),
                fast_math: false,
                gc_sections: false,
                strip_tests: false,
                max_speed: false,
                linking: Linking::Dynamic,
            },
            // Peak speed: fat LTO, native CPU and `MAX_SPEED_FLAGS`. Only `fast` also
            // gives up IEEE floats (`x != x` for NaN, compensated sums).
            Self::Release | Self::Fast => ProfilePreset {
                opt: CodegenOpt::O3,
                lto: LtoMode::Fat,
                strip: true,
                debug_info: false,
                target_cpu: Some("native"),
                fast_math: matches!(self, Self::Fast),
                // Drop unused runtime helpers from the fat C prelude — cuts
                // text RSS on small kernels without changing semantics.
                gc_sections: true,
                strip_tests: true,
                max_speed: true,
                linking: Linking::Fitting,
            },
            Self::Size => ProfilePreset {
                opt: CodegenOpt::Os,
                lto: LtoMode::Fat,
                strip: true,
                debug_info: false,
                target_cpu: None,
                fast_math: false,
                gc_sections: true,
                strip_tests: true,
                max_speed: false,
                linking: Linking::Fitting,
            },
        }
    }
}

struct ProfilePreset {
    opt: CodegenOpt,
    lto: LtoMode,
    strip: bool,
    debug_info: bool,
    target_cpu: Option<&'static str>,
    fast_math: bool,
    gc_sections: bool,
    strip_tests: bool,
    max_speed: bool,
    linking: Linking,
}

/// How a program gets the C library.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Linking {
    /// From the system, when the program starts.
    #[default]
    Dynamic,
    /// It is part of the program.
    Static,
    /// Part of the program where that changes nothing but its size and memory: on Linux, unless
    /// the program looks up host names, opens windows or loads libraries, which the C library
    /// does with files of the system.
    Fitting,
    /// Part of the program if this system has the library to link: such a program was looked at.
    Inside,
    /// The program needs no more than what the compiler brings itself, as it only computes and
    /// prints. Elsewhere than on Linux, this is [`Self::Inside`].
    Alone,
}

impl Linking {
    /// What [`Self::Fitting`] means for the program in `chunk`.
    #[must_use]
    pub fn settled(self, chunk: &Chunk, interner: &Interner) -> Self {
        use super_frontend::services::Services;

        let system = Services::NET.and(Services::SCREEN).and(Services::NATIVE);
        let asks_system = |op: &Op| {
            let Op::CallHost(name, _) = op else {
                return false;
            };
            let used = Services::of_host(crate::traits::bare_name(interner.resolve(*name)));
            used.beyond(system) != used
        };
        match self {
            Self::Fitting if chunk.ops.iter().any(asks_system) => Self::Dynamic,
            Self::Fitting if crate::native::computes_only(chunk, interner) => Self::Alone,
            Self::Fitting => Self::Inside,
            _ => self,
        }
    }
}

impl From<bool> for Linking {
    fn from(is_static: bool) -> Self {
        if is_static {
            Self::Static
        } else {
            Self::Dynamic
        }
    }
}

/// CLI knobs layered on top of a [`BuildProfile`]. `None` keeps the profile's value.
#[derive(Clone, Debug, Default)]
pub struct ProfileOverrides<'a> {
    pub profile: Option<&'a str>,
    /// `-r` / `--release`.
    pub release: bool,
    /// `-d` / `--debug`. Selects the dev profile.
    pub debug: bool,
    pub opt: Option<&'a str>,
    pub lto: Option<&'a str>,
    pub strip: Option<bool>,
    pub debug_info: Option<bool>,
    pub fast_math: Option<bool>,
    /// `None` keeps the profile preset (`true` for release/size/fast).
    pub static_link: Option<bool>,
    pub target_cpu: Option<&'a str>,
    pub link_args: &'a [String],
}

/// Fully resolved native build settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedProfile {
    pub profile: BuildProfile,
    pub opt: CodegenOpt,
    pub lto: LtoMode,
    pub strip: bool,
    pub debug_info: bool,
    pub fast_math: bool,
    pub linking: Linking,
    pub target_cpu: Option<String>,
    pub gc_sections: bool,
    pub strip_tests: bool,
    /// Peak-speed host flags (`-funroll-loops`, `-fno-plt`, …). On for `release` and `fast`.
    pub max_speed: bool,
    pub link_args: Vec<String>,
}

impl ResolvedProfile {
    /// The options that the profile stands for, as `cc` spells them.
    pub fn summary(&self) -> String {
        self.summary_for("cc", &crate::target::CompileTarget::host())
    }

    /// The options that the profile stands for, as the compiler `cc` gets them for `target`.
    pub fn summary_for(&self, cc: &str, target: &crate::target::CompileTarget) -> String {
        let clang = crate::target::driver(cc).clang;
        let machine = !target.stands_alone();
        let mut parts = vec![self.opt.flag().to_string()];
        if let Some(flag) = self.lto.flag(if clang { "clang" } else { cc }) {
            parts.push(flag.to_string());
        }
        if let Some(cpu) = self.target_cpu.as_deref().filter(|cpu| {
            machine && *cpu != "generic" && (*cpu != "native" || target.allows_native_cpu())
        }) {
            parts.push(format!("-march={cpu}"));
        }
        if self.fast_math && machine {
            parts.push("-ffast-math".into());
        }
        if self.max_speed && machine {
            let flags = if clang {
                MAX_SPEED_FLAGS_CLANG
            } else {
                MAX_SPEED_FLAGS
            };
            parts.extend(flags.iter().map(|flag| (*flag).to_string()));
        }
        if self.gc_sections && machine {
            parts.push(unused_sections_flag(target).into());
        }
        if self.strip {
            parts.push(strip_flag(target).into());
        }
        if self.debug_info {
            parts.push("-g".into());
        }
        if self.linking == Linking::Static {
            parts.push("-static".into());
        }
        parts.join(" ")
    }

    pub fn compile_options<'a>(
        &'a self,
        cc: Option<&'a str>,
        out_bin: Option<&'a Path>,
        std: &'a str,
        shared: bool,
    ) -> CCompileOptions<'a> {
        self.compile_options_for(cc, out_bin, std, shared, None)
    }

    pub fn compile_options_for<'a>(
        &'a self,
        cc: Option<&'a str>,
        out_bin: Option<&'a Path>,
        std: &'a str,
        shared: bool,
        target: Option<&'a crate::target::CompileTarget>,
    ) -> CCompileOptions<'a> {
        let mut target_cpu = self.target_cpu.as_deref();
        if let Some(target) = target
            && !target.allows_native_cpu()
            && target_cpu == Some("native")
        {
            // Cross builds cannot ask the host CPU; fall back to generic.
            target_cpu = None;
        }
        CCompileOptions {
            cc,
            out_bin,
            opt: self.opt,
            shared,
            std,
            lto: self.lto,
            strip: self.strip,
            debug_info: self.debug_info,
            linking: self.linking,
            target_cpu,
            fast_math: self.fast_math,
            gc_sections: self.gc_sections,
            max_speed: self.max_speed,
            link_args: &self.link_args,
            target,
            // Callers may tighten this after a look at the emitted C.
            needs_threads: true,
            has_windows: true,
            alone: false,
            runtime_lib: None,
        }
    }
}

/// Do several threads run loops of the emitted C?
pub fn c_source_needs_threads(c_source: &str) -> bool {
    c_source.contains("#define SUP_SHARES 1")
}

/// Does the emitted C bring its own C library for Linux?
fn c_source_stands_alone(c_source: &str) -> bool {
    c_source.contains(ALONE)
}

/// Does the emitted C open windows?
pub fn c_source_has_windows(c_source: &str) -> bool {
    c_source.contains("#define SUP_WINDOWS 1")
}

pub fn resolve_profile(overrides: ProfileOverrides<'_>) -> Result<ResolvedProfile, String> {
    if overrides.release && overrides.debug {
        return Err("`-r`/`--release` and `-d`/`--debug` cannot be combined".into());
    }
    let profile = match (overrides.release, overrides.debug, overrides.profile) {
        (true, _, Some(name)) if BuildProfile::parse(name)? != BuildProfile::Release => {
            return Err(
                "`-r`/`--release` selects the release profile; drop it or pass `--profile release`"
                    .into(),
            );
        }
        (true, _, _) => BuildProfile::Release,
        (_, true, Some(name)) if BuildProfile::parse(name)? != BuildProfile::Dev => {
            return Err(
                "`-d`/`--debug` selects the dev profile; drop it or pass `--profile dev`".into(),
            );
        }
        (_, true, _) => BuildProfile::Dev,
        (false, false, Some(name)) => BuildProfile::parse(name)?,
        (false, false, None) => BuildProfile::Dev,
    };
    let preset = profile.preset();
    let opt = match overrides.opt {
        Some(raw) => CodegenOpt::parse(raw)?,
        None => preset.opt,
    };
    let lto = match overrides.lto {
        Some(raw) => LtoMode::parse(raw)?,
        None => preset.lto,
    };
    let target_cpu = match overrides.target_cpu {
        Some(cpu) if cpu == "generic" || cpu.is_empty() => None,
        Some(cpu) => Some(cpu.to_string()),
        None => preset.target_cpu.map(str::to_string),
    };
    Ok(ResolvedProfile {
        profile,
        opt,
        lto,
        strip: overrides.strip.unwrap_or(preset.strip),
        debug_info: overrides.debug_info.unwrap_or(preset.debug_info),
        fast_math: overrides.fast_math.unwrap_or(preset.fast_math),
        linking: overrides.static_link.map_or(preset.linking, Linking::from),
        target_cpu,
        gc_sections: preset.gc_sections,
        strip_tests: preset.strip_tests,
        max_speed: preset.max_speed,
        link_args: overrides.link_args.to_vec(),
    })
}

/// Options passed to the system C compiler when linking emitted sources.
#[derive(Clone, Debug)]
pub struct CCompileOptions<'a> {
    pub cc: Option<&'a str>,
    pub out_bin: Option<&'a Path>,
    pub opt: CodegenOpt,
    pub shared: bool,
    pub std: &'a str,
    pub lto: LtoMode,
    pub strip: bool,
    pub debug_info: bool,
    pub linking: Linking,
    /// `None` omits `-march` (generic). `"native"` is `-march=native`.
    pub target_cpu: Option<&'a str>,
    pub fast_math: bool,
    pub gc_sections: bool,
    pub max_speed: bool,
    pub link_args: &'a [String],
    /// Destination architecture / OS. Defaults to the host.
    pub target: Option<&'a crate::target::CompileTarget>,
    /// Threads share the rounds of loops.
    pub needs_threads: bool,
    /// The program opens windows, for which macOS has libraries.
    pub has_windows: bool,
    /// The emitted C has its own C library for Linux in it.
    pub alone: bool,
    /// The Super runtime library to link, for programs the C runtime alone cannot run.
    pub runtime_lib: Option<&'a Path>,
}

impl<'a> Default for CCompileOptions<'a> {
    fn default() -> Self {
        Self {
            cc: None,
            out_bin: None,
            opt: CodegenOpt::O3,
            shared: false,
            std: "c23",
            lto: LtoMode::Off,
            strip: false,
            debug_info: false,
            linking: Linking::Dynamic,
            target_cpu: Some("native"),
            fast_math: false,
            gc_sections: false,
            max_speed: false,
            link_args: &[],
            target: None,
            needs_threads: true,
            has_windows: true,
            alone: false,
            runtime_lib: None,
        }
    }
}

/// Leave out what nothing uses. Apple's linker has its own options.
fn unused_sections_flag(target: &crate::target::CompileTarget) -> &'static str {
    match target.os {
        crate::target::Os::Macos | crate::target::Os::Ios => "-Wl,-dead_strip",
        _ => "-Wl,--gc-sections",
    }
}

/// Leave out the names of functions and debug information.
fn strip_flag(target: &crate::target::CompileTarget) -> &'static str {
    match target.os {
        crate::target::Os::Macos | crate::target::Os::Ios => "-Wl,-x",
        _ => "-s",
    }
}

impl CCompileOptions<'_> {
    /// Effective compile target (host when unset).
    pub fn resolved_target(&self) -> crate::target::CompileTarget {
        self.target
            .cloned()
            .unwrap_or_else(crate::target::CompileTarget::host)
    }

    /// True when LTO / max-speed flags must use Clang/`zig cc` spellings.
    /// Cross and static CRT destinations prefer `zig cc`, which rejects GCC's `-flto=auto`.
    fn clang_like_driver(&self) -> bool {
        match self.cc {
            // `select_compiler` takes `zig` or `clang` then.
            None if self.resolved_target().is_cross() => true,
            cc => crate::target::driver(cc.unwrap_or("cc")).clang,
        }
    }

    /// `zig cc`, which `select_compiler` prefers for other systems than this one.
    fn is_zig(&self) -> bool {
        self.cc.map_or_else(
            || self.resolved_target().is_cross() && crate::target::has_zig(),
            |cc| cc.contains("zig"),
        )
    }

    /// The language standard, as this compiler spells it.
    fn std_flag(&self) -> String {
        let cross = self.cc.is_none() && self.resolved_target().is_cross();
        let std = match self.std {
            "c23" if !cross => crate::target::driver(self.cc.unwrap_or("cc")).c23,
            std => std,
        };
        format!("-std={std}")
    }

    /// System libraries / frameworks. Must follow input `.c`/`.o` so static
    /// links actually pull `libm` (`sin`/`cos`/`sincos` under `-ffast-math`).
    fn sys_link_libs(&self, target: &crate::target::CompileTarget) -> Vec<String> {
        let Some(lib) = self.runtime_lib else {
            return self.c_link_libs(target);
        };
        let system = crate::native::runtime_link_libs(target);
        // MinGW's GCC brings the functions that unwind the stack; zig has them apart.
        let unwind = target.os == crate::target::Os::Windows && self.is_zig();
        std::iter::once(lib.display().to_string())
            .chain(system.iter().map(|flag| (*flag).to_string()))
            .chain(unwind.then(|| "-lunwind".to_owned()))
            .chain(self.c_link_libs(target))
            .collect()
    }

    /// What the generated C itself links with.
    fn c_link_libs(&self, target: &crate::target::CompileTarget) -> Vec<String> {
        match target.os {
            crate::target::Os::Windows => {
                vec![
                    // Unix programs ask for this much stack when they start. It is only set aside:
                    // memory goes to the part that is used.
                    "-Wl,--stack,1073741824".into(),
                    "-lws2_32".into(),
                    // mingw-w64 clang needs winpthread for clock_gettime64 /
                    // nanosleep64 pulled in via pthread_time.h wrappers. It goes into the
                    // program, which would otherwise need a DLL that Windows does not have.
                    "-Wl,-Bstatic".into(),
                    "-lwinpthread".into(),
                    "-Wl,-Bdynamic".into(),
                    "-luser32".into(),
                    "-lgdi32".into(),
                    "-lcomctl32".into(),
                ]
            }
            crate::target::Os::Macos | crate::target::Os::Ios if !self.has_windows => Vec::new(),
            crate::target::Os::Macos | crate::target::Os::Ios => vec![
                "-framework".into(),
                "AppKit".into(),
                "-framework".into(),
                "Foundation".into(),
                "-framework".into(),
                "CoreGraphics".into(),
            ],
            crate::target::Os::Wasi | crate::target::Os::Unknown | crate::target::Os::None
                if target.is_wasm() =>
            {
                Vec::new()
            }
            _ if target.is_metal() => Vec::new(),
            // Numbers that the processor does not have, such as those of 128 bits.
            _ if self.alone => vec!["-lgcc".into()],
            _ => vec!["-lm".into()],
        }
    }

    /// Argument vector for the C driver, not including the compiler binary or
    /// its leading target flags (`zig cc -target …` / `clang --target=…`).
    pub fn cc_args(&self, out_c: &Path, bin: &Path) -> Vec<String> {
        let target = self.resolved_target();
        let mut args = self.cc_common_args();
        args.extend(self.library_inside());
        args.extend(self.without_library());
        if self.gc_sections && !target.is_wasm() {
            args.push("-ffunction-sections".into());
            args.push("-fdata-sections".into());
            args.push(unused_sections_flag(&target).into());
        }
        for link in self.link_args {
            if target.is_metal() && self.memory_map_value(link).is_some() {
                continue;
            }
            args.push(link_arg(link));
        }
        if self.strip {
            args.push(strip_flag(&target).into());
        }
        args.push("-o".into());
        args.push(bin.display().to_string());
        args.push(out_c.display().to_string());
        args.extend(self.metal_link_args(&target, out_c));
        args.extend(self.sys_link_libs(&target));
        args
    }

    /// Without a system: no library, and the memory map of the compiler unless the program has its
    /// own. `source` is a file that was compiled; the map is next to it.
    fn metal_link_args(&self, target: &crate::target::CompileTarget, source: &Path) -> Vec<String> {
        if !target.is_metal() {
            return Vec::new();
        }
        // `zig` knows that there is no library, and adds its functions for the numbers that the
        // processor does not have, which `-nostdlib` leaves out.
        let mut args = vec!["-static".to_owned(), "-Wl,--build-id=none".to_owned()];
        if !self.is_zig() {
            args.push("-nostdlib".into());
        }
        if !self.is_zig() && self.clang_like_driver() {
            args.push("-fuse-ld=lld".into());
        }
        if !self.has_own_linker_script() {
            args.push(format!("-Wl,-T,{}", source.with_extension("ld").display()));
        }
        if !self.clang_like_driver() {
            args.push("-lgcc".into());
        } else if !self.is_zig() {
            args.extend(target.clang_number_library(self.cc.unwrap_or("clang")));
        }
        args
    }

    fn has_own_linker_script(&self) -> bool {
        self.link_args.iter().any(|arg| {
            let arg = arg.trim_start_matches("-Wl,");
            // `-Ttext=ADDRESS` moves a section of the memory map and does not replace it.
            let moves = ["-Ttext", "-Tdata", "-Tbss", "-Trodata"]
                .iter()
                .any(|option| {
                    arg.strip_prefix(option)
                        .is_some_and(|rest| rest.is_empty() || rest.starts_with(['=', ',', '-']))
                });
            arg.starts_with("-T") && !moves || arg.starts_with("--script")
        })
    }

    pub(crate) fn no_library_without_a_system(
        &self,
        target: &crate::target::CompileTarget,
    ) -> Result<(), String> {
        if self.shared && target.is_metal() {
            return Err(format!(
                "`{}` loads no shared libraries: build a program with `main`, or take the C of the \
                 functions with `super emit-c`",
                target.triple
            ));
        }
        Ok(())
    }

    /// The name and the value in `-Wl,--defsym=super_ram_size=64M`, which the memory map of the
    /// compiler takes itself: `zig` has no such option.
    fn memory_map_value<'b>(&self, arg: &'b str) -> Option<(&'b str, &'b str)> {
        if self.has_own_linker_script() {
            return None;
        }
        let arg = arg.strip_prefix("-Wl,").unwrap_or(arg);
        let given = arg.strip_prefix("--defsym")?.strip_prefix(['=', ','])?;
        let (name, value) = given.split_once('=')?;
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let fits = name.starts_with("super_") && !value.is_empty();
        (fits && name.chars().all(plain) && value.chars().all(plain)).then_some((name, value))
    }

    /// Put the memory map for a program without a system next to its compiled `source`.
    fn write_metal_linker_script(
        &self,
        target: &crate::target::CompileTarget,
        source: &Path,
    ) -> Result<(), String> {
        if !target.is_metal() || self.has_own_linker_script() {
            return Ok(());
        }
        let mut script: String = self
            .link_args
            .iter()
            .filter_map(|arg| self.memory_map_value(arg))
            .map(|(name, value)| format!("{name} = {value};\n"))
            .collect();
        script += &target.metal_linker_script().unwrap_or_default();
        let path = source.with_extension("ld");
        std::fs::write(&path, script).map_err(|e| format!("write {}: {e}", path.display()))
    }

    /// Host flags shared by single-file compile, per-object `-c`, and link steps.
    pub fn cc_common_args(&self) -> Vec<String> {
        let target = self.resolved_target();
        let mut args = Vec::with_capacity(24);
        args.push(self.opt.flag().to_string());
        args.push(self.std_flag());
        if target.is_metal() {
            args.extend(target.metal_cc_args(self.is_zig()));
        }
        if self.shared {
            args.push("-shared".into());
            args.push("-fPIC".into());
        }
        if self.alone || self.library_inside().is_some() {
            args.push("-fPIE".into());
        }
        if self.alone {
            args.extend(
                [
                    "-fno-stack-protector",
                    "-fno-asynchronous-unwind-tables",
                    "-fno-unwind-tables",
                ]
                .map(str::to_owned),
            );
        }
        // A static program for glibc reads files of the system to look up a host name, for
        // which the linker warns; a musl target does not.
        let want_static = self.linking == Linking::Static
            && !self.shared
            && (self.runtime_lib.is_none() || target.env != crate::target::Env::Gnu)
            && !target.is_wasm()
            && target.os == crate::target::Os::Linux;
        if want_static {
            args.push("-static".into());
        }
        let driver = if self.clang_like_driver() {
            "clang"
        } else {
            self.cc.unwrap_or("cc")
        };
        // `zig cc` 0.17 leaves the `long double` functions of its C library undefined in
        // link-time optimized Windows programs.
        // Without a system there is only one unit, and code outside of C calls into it.
        // For macOS it has no linker that knows such code.
        let no_lto = target.is_metal()
            || self.alone
            || self.is_zig()
                && matches!(
                    target.os,
                    crate::target::Os::Windows | crate::target::Os::Macos
                );
        if let Some(flag) = self.lto.flag(driver).filter(|_| !no_lto) {
            args.push(flag.to_string());
        }
        if self.debug_info {
            args.push("-g".into());
        }
        if let Some(cpu) = self
            .target_cpu
            .filter(|cpu| *cpu != "generic" && !cpu.is_empty())
            && (cpu != "native" || target.allows_native_cpu())
            && !target.is_wasm()
        {
            let arm = target.arch == crate::target::Arch::Aarch64;
            let option = if arm && self.clang_like_driver() {
                "-mcpu"
            } else {
                "-march"
            };
            args.push(format!("{option}={cpu}"));
        }
        args.push("-fwrapv".into());
        if !self.clang_like_driver() {
            // GCC 16 takes the argument `x < 0 ? 0 : x` for 0 in all calls of a function if the
            // constant 0 arrives in one of them.
            args.push("-fno-ipa-bit-cp".into());
            if target.os == crate::target::Os::Windows && target.arch == crate::target::Arch::X86_64
            {
                // GCC keeps AVX values on the stack of Windows, which is aligned to 16 bytes, and
                // moves them as if it were aligned to 32.
                args.push("-Wa,-muse-unaligned-vector-move".into());
            }
        }
        args.push("-ffp-contract=off".into());
        if self.needs_threads && target.has_pthreads() {
            args.push("-pthread".into());
        }
        if target.is_bare() {
            args.push("-DSUPER_BARE".into());
        }
        if self.fast_math && !target.stands_alone() {
            args.push("-ffast-math".into());
        }
        if target.is_metal() {
            // `metal/math.c` is right only when nothing is left out, also with `-Ofast`.
            args.push("-fno-fast-math".into());
            args.push("-ffp-contract=off".into());
        }
        if !target.is_wasm() {
            // Neither changes a result: nothing reads `errno` or the exception flags of math.
            args.push("-fno-math-errno".into());
            args.push("-fno-trapping-math".into());
        }
        if self.max_speed && !target.stands_alone() {
            let flags = if self.clang_like_driver() {
                MAX_SPEED_FLAGS_CLANG
            } else {
                MAX_SPEED_FLAGS
            };
            args.extend(flags.iter().map(|flag| (*flag).to_string()));
        }
        let warnings = warning_flags(self.clang_like_driver());
        args.extend(warnings.map(str::to_owned));
        args
    }

    /// Compile one translation unit to an object file (`-c`).
    pub fn cc_object_args(&self, out_c: &Path, out_o: &Path) -> Vec<String> {
        let mut args = self.cc_common_args();
        args.push("-c".into());
        args.push("-o".into());
        args.push(out_o.display().to_string());
        args.push(out_c.display().to_string());
        args
    }

    /// May the emitted C bring its own C library? Then it says so, and [`Self::alone`] is set.
    #[must_use]
    pub fn may_stand_alone(&self) -> bool {
        use crate::target::{Arch, Env, Os};

        let target = self.resolved_target();
        self.linking == Linking::Alone
            && target.is_host()
            && target.os == Os::Linux
            && target.env != Env::Android
            && matches!(target.arch, Arch::X86_64 | Arch::Aarch64)
            && !self.is_zig()
            && !self.shared
            && self.runtime_lib.is_none()
            && self.link_args.is_empty()
    }

    /// The options to link a program with its own C library, at an address that differs in each run.
    fn without_library(&self) -> Vec<String> {
        if !self.alone {
            return Vec::new();
        }
        [
            "-nostdlib",
            "-static-pie",
            "-Wl,--build-id=none",
            "-Wl,-z,norelro",
            "-Wl,-z,noexecstack",
        ]
        .map(str::to_owned)
        .into()
    }

    /// What puts the C library into the program, with addresses that still differ in each run.
    fn library_inside(&self) -> Option<String> {
        let target = self.resolved_target();
        let fits = matches!(self.linking, Linking::Inside | Linking::Alone)
            && !self.alone
            && target.os == crate::target::Os::Linux
            && !target.is_metal()
            && !self.shared
            && self.runtime_lib.is_none()
            && self.link_args.is_empty();
        let compiler = crate::target::select_compiler(&target, self.cc).ok()?;
        (fits && crate::target::has_static_c_library(&compiler)).then(|| "-static-pie".to_owned())
    }

    /// Link object files into the final binary or shared library.
    pub fn cc_link_args(&self, objects: &[PathBuf], bin: &Path) -> Vec<String> {
        let target = self.resolved_target();
        let mut args = self.cc_common_args();
        args.extend(self.library_inside());
        args.extend(self.without_library());
        if self.gc_sections && !target.is_wasm() {
            args.push("-ffunction-sections".into());
            args.push("-fdata-sections".into());
            args.push(unused_sections_flag(&target).into());
        }
        for link in self.link_args {
            if target.is_metal() && self.memory_map_value(link).is_some() {
                continue;
            }
            args.push(link_arg(link));
        }
        if self.strip {
            args.push(strip_flag(&target).into());
        }
        args.push("-o".into());
        args.push(bin.display().to_string());
        for object in objects {
            args.push(object.display().to_string());
        }
        if let Some(first) = objects.first() {
            args.extend(self.metal_link_args(&target, first));
        }
        // After objects: required for `-static` to resolve libm (sincos/sin/cos).
        args.extend(self.sys_link_libs(&target));
        args
    }
}

/// Emit a self-contained `.c` translation of `chunk` (backward-compatible defaults).
pub fn emit_c(chunk: &Chunk, interner: &Interner, module_name: &str) -> String {
    emit_c_module(chunk, interner, module_name, EmitCOptions::default())
}

/// How a program image starts.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Entry {
    /// `int main`.
    Main,
    /// `int super_start(argc, argv)`, for a separate `main`.
    Start,
    /// No entry point: a library.
    None,
}

/// Emit optimized standalone C with optional typed C-ABI layouts and LUT tables.
pub fn emit_c_module(
    chunk: &Chunk,
    interner: &Interner,
    module_name: &str,
    opts: EmitCOptions<'_>,
) -> String {
    let entry = if opts.omit_main {
        Entry::None
    } else {
        Entry::Main
    };
    emit_module(chunk, interner, module_name, &opts, entry)
}

/// Runtime sources in the order C needs them.
fn push_runtime(out: &mut String, linked: bool, metal: bool) {
    push_includes(out, metal);
    if linked {
        out.push_str("#define SUPER_RT 1\n");
    }
    out.push_str(&emit_font8());
    out.push_str("#define SUPER_GUI_SPLIT 1\n");
    out.push_str("#define SUPER_PROVIDER_API static\n");
    out.push_str("#define SUPER_GUI_PASTED 1\n");
    for part in [
        include_str!("gui_provider.h"),
        include_str!("gui_doc.h"),
        include_str!("gtk_provider.c"),
        include_str!("win32_provider.c"),
        include_str!("cocoa_provider.c"),
        include_str!("gui_dispatch.c"),
        &HOST_NUMBERS.sources[0],
        &HOST_NUMBERS.sources[1],
        include_str!("c_emit/bare.c"),
        if linked {
            crate::aot_host::RT_BRIDGE_C
        } else {
            ""
        },
    ] {
        out.push_str(part);
        out.push('\n');
    }
}

fn push_includes(out: &mut String, metal: bool) {
    if metal {
        out.push_str(METAL_HEADER);
        out.push_str(NO_SHARED_LIBRARIES);
        return;
    }
    out.push_str(
        "\
#define _DEFAULT_SOURCE
#include <stdint.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdarg.h>
#if defined(__has_include)
#  if __has_include(<stdbit.h>)
#    include <stdbit.h>
#  endif
#elif !defined(__wasm__) && !defined(__wasi__)
#  include <stdbit.h>
#endif
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <math.h>
#include <time.h>
#include <errno.h>
#if defined(_WIN32)
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <io.h>
#include <fcntl.h>
#include <winsock2.h>
#include <ws2tcpip.h>
static inline int super_setenv_win(const char *k, const char *v, int overwrite) { (void)overwrite; return _putenv_s(k, v); }
#define setenv super_setenv_win
#elif !defined(__wasm__) && !defined(__wasi__)
#include <dlfcn.h>
#include <unistd.h>
#include <termios.h>
#include <poll.h>
#include <signal.h>
#include <sys/ioctl.h>
#include <sys/resource.h>
#include <sys/socket.h>
#include <sys/types.h>
#include <netinet/in.h>
#include <arpa/inet.h>
#include <netdb.h>
#include <fcntl.h>
#include <sys/mman.h>
#if defined(__linux__)
#include <sys/epoll.h>
#endif
#elif defined(__wasi__)
#include <unistd.h>
#include <fcntl.h>
#endif
#if defined(_WIN32) || defined(__wasm__) || defined(__wasi__)
#ifndef RTLD_LAZY
#define RTLD_LAZY 1
#endif
#ifndef RTLD_LOCAL
#define RTLD_LOCAL 2
#endif
#ifndef RTLD_NOW
#define RTLD_NOW 4
#endif
static inline void *dlopen(const char *n, int f) { (void)n; (void)f; return 0; }
static inline void *dlsym(void *h, const char *n) { (void)h; (void)n; return 0; }
#endif

",
    );
}

/// What a processor without a system needs: its own C library, and how the program starts there.
const METAL_HEADER: &str = include_str!("c_emit/metal/libc.h");
const METAL_LIBRARY: [&str; 2] = [
    include_str!("c_emit/metal/math.c"),
    include_str!("c_emit/metal/libc.c"),
];
const METAL_BOARD: &str = include_str!("c_emit/metal/board.c");
/// The same for a Linux program that needs no other C library. The headers of a compiler for
/// vectors include the one of the system for memory, which this leaves out.
const ALONE: &str =
    "#define SUPER_LINUX 1\n#define _MM_MALLOC_H_INCLUDED 1\n#define __MM_MALLOC_H 1\n";
const LINUX: &str = include_str!("c_emit/metal/linux.c");
const NO_SHARED_LIBRARIES: &str = "\
#define RTLD_LAZY 1
#define RTLD_LOCAL 2
#define RTLD_NOW 4
static inline void *dlopen(const char *n, int f) { (void)n; (void)f; return 0; }
static inline void *dlsym(void *h, const char *n) { (void)h; (void)n; return 0; }

";

/// `main` decides the exit status only when it is declared to return an integer.
fn main_returns_status(chunk: &Chunk, interner: &Interner) -> bool {
    chunk.functions.iter().any(|f| {
        f.owner.is_none()
            && interner.resolve(f.name) == "main"
            && f.ret_tag == crate::bytecode::CTag::I64
    })
}

pub(super) fn emit_module(
    chunk: &Chunk,
    interner: &Interner,
    module_name: &str,
    opts: &EmitCOptions<'_>,
    entry: Entry,
) -> String {
    let mut out = String::with_capacity(512 * 1024);
    let guard = sanitize_ident(module_name).to_uppercase();
    let profile = if opts.release { "release" } else { "dev" };
    writeln!(
        out,
        "/* Generated by Super AOT ({profile}) — do not edit by hand. */"
    )
    .unwrap();
    writeln!(
        out,
        "#ifndef SUPER_C_RUNTIME_{guard}\n#define SUPER_C_RUNTIME_{guard}\n"
    )
    .unwrap();
    // Whole-program monomorphization: typed functions become unboxed C23; only truly dynamic
    // code keeps the boxed `SuperVal` lowering. Oversized bodies are outlined so GCC/Clang
    // keep a sane cost model instead of one multi-thousand-line C function.
    let analysis = boxed::Analysis::new(chunk, interner);
    let planned = unboxed::plan(chunk, interner, &analysis, opts.outline_stmt_threshold);
    let alone = opts.alone && entry != Entry::None && !planned.shares && !planned.parallel;
    if alone {
        out.push_str(ALONE);
    }
    push_runtime(&mut out, opts.runtime, opts.metal || alone);
    if opts.metal || alone {
        METAL_LIBRARY.iter().for_each(|part| out.push_str(part));
    }
    if alone {
        out.push_str(LINUX);
    } else if opts.metal && entry != Entry::None {
        out.push_str(METAL_BOARD);
    }
    // Escape-analysis → codegen: record how many Make* births were classified.
    let births = |region: u8| {
        let hits = chunk.escape_birth.iter().filter(|(_, r)| *r == region);
        hits.count()
    };
    writeln!(
        out,
        "/* escape_analysis: tagged_births={} stay_arena={} promote_or_conservative_durable={} */\n",
        chunk.escape_birth.len(),
        births(1),
        births(2)
    )
    .unwrap();

    if let (Some(typed), Some(module)) = (opts.typed, opts.module) {
        emit_c_abi_types(&mut out, typed, interner, module);
        writeln!(out).unwrap();
    }
    boxed::emit_const_pool(&mut out, chunk);

    // Module globals (LoadGlobal / StoreGlobal) — top-level `+N = …` bindings.
    let slots = chunk.ops.iter().filter_map(|op| match op {
        Op::LoadGlobal(s) | Op::StoreGlobal(s) => Some(s.index() + 1),
        _ => None,
    });
    if let Some(slots) = slots.max() {
        writeln!(
            out,
            "/* --- module globals (SymId.index → SuperVal) --- */\n\
             static SuperVal super_globals[{slots}] = {{0}};\n"
        )
        .unwrap();
    }

    if planned.shares {
        out.insert_str(0, "#define SUP_SHARES 1\n");
    }
    if planned.parallel {
        // Threads that hold and release the same values count with atomic steps.
        out.insert_str(0, "#define SUP_PARALLEL 1\n");
    }
    // An arena gives its memory back as a whole. When values have to be dropped, each one is
    // released by its last holder instead.
    let drops = !chunk.drops.kinds.is_empty();
    if drops || !chunk.ops.iter().any(|op| boxed::begins_arena(op, interner)) {
        out.insert_str(0, "#define SUP_NO_ARENAS 1\n");
    }
    if drops {
        out.insert_str(0, "#define SUP_DROPS 1\n");
    }
    let asks_for_the_heap = |op: &Op| {
        matches!(op, Op::CallHost(name, _)
            if crate::traits::asks_for_the_heap(interner.resolve(*name)))
    };
    let attempts = |op: &Op| {
        matches!(op, Op::CallHost(name, _)
            if crate::traits::bare_name(interner.resolve(*name)) == "sys_attempt")
    };
    if chunk.ops.iter().any(attempts) {
        out.insert_str(0, "#define SUP_ATTEMPTS 1\n");
    }
    let shows = |op: &Op| {
        matches!(op, Op::CallHost(name, _)
            if ["sys_gui_", "sys_window_"].iter()
                .any(|kind| crate::traits::bare_name(interner.resolve(*name)).starts_with(kind)))
    };
    // The runtime library has functions for windows in it.
    if opts.runtime || chunk.ops.iter().any(shows) {
        out.insert_str(0, "#define SUP_WINDOWS 1\n");
    }
    if chunk.ops.iter().any(asks_for_the_heap) {
        out.insert_str(0, "#define SUP_COUNT_HEAP 1\n");
    }
    out.push_str(&unboxed::unboxed_prelude());
    if planned.shares {
        out.push_str(include_str!("c_emit/share.c"));
    }
    writeln!(out).unwrap();
    for note in &planned.notes {
        writeln!(out, "{note}").unwrap();
    }
    writeln!(out, "/* --- boxed (dynamic) forward decls --- */").unwrap();
    for &fi in &planned.dyn_fns {
        let inline_kw = if chunk.functions[fi].always_inline {
            "static inline __attribute__((always_inline)) "
        } else {
            "static "
        };
        let fname = function_c_name(chunk, interner, fi);
        writeln!(
            out,
            "{inline_kw}SuperVal {fname}(SuperVal *restrict args, int nargs);"
        )
        .unwrap();
    }
    writeln!(out, "static SuperVal super_module_main(void);").unwrap();
    boxed::emit_kinds(&mut out, chunk, interner);
    out.push_str(&planned.types);
    out.push_str(&planned.decls);
    writeln!(out).unwrap();
    out.push_str(&planned.defs);

    // Copying a `SuperVal` copies all of its union, also the bytes its tag does not use.
    out.push_str(
        "#if defined(__GNUC__) && !defined(__clang__)\n\
         #pragma GCC diagnostic ignored \"-Wuninitialized\"\n\
         #pragma GCC diagnostic ignored \"-Wmaybe-uninitialized\"\n#endif\n",
    );
    for &fi in &planned.dyn_fns {
        let start = planned.entries.get(&fi);
        boxed::emit_function(&mut out, chunk, interner, &analysis, fi, start);
        writeln!(out).unwrap();
    }
    boxed::emit_call_value(&mut out, chunk, interner, &analysis, &planned.dyn_fns);
    match &planned.module_wrapper {
        Some(wrapper) => out.push_str(wrapper),
        None => boxed::emit_module_main(&mut out, chunk, interner, &analysis),
    }
    writeln!(out).unwrap();

    let mut mode = vec!["0"];
    if opts.tests {
        mode.push("SUPER_RUN_TESTS");
    } else if main_returns_status(chunk, interner) {
        mode.push("SUPER_RUN_STATUS");
    }
    if boxed::has_nul_text(chunk) {
        mode.push("SUPER_RUN_NUL_TEXT");
    }
    let start = match entry {
        Entry::Main => "int main",
        Entry::Start => "int super_start(int argc, char **argv);\nint super_start",
        Entry::None => "",
    };
    if start.is_empty() {
        writeln!(
            out,
            "/* Shared library: call super_module_main() from the host loader. */"
        )
        .unwrap();
    } else {
        writeln!(
            out,
            "{start}(int argc, char **argv) {{\n  \
             return super_run(argc, argv, super_module_main, {});\n}}",
            mode.join(" | ")
        )
        .unwrap();
    }
    writeln!(out, "\n#endif /* SUPER_C_RUNTIME_{guard} */").unwrap();
    let hosts = used_hosts(&out);
    out.insert_str(0, &hosts);
    out
}

/// Says for each function that `super_host_call` knows whether `program` calls it. The C compiler
/// leaves out the others, and all that only they need.
fn used_hosts(program: &str) -> String {
    let calls = program.split("super_host(").skip(1);
    let used: HashSet<usize> = calls
        .filter_map(|call| call.split(',').next()?.parse().ok())
        .collect();
    let mut out = String::new();
    for number in 1..=HOST_NUMBERS.numbers.len() {
        let is_used = i32::from(used.contains(&number));
        writeln!(out, "#define SUP_HOST_{number} {is_used}").unwrap();
    }
    out
}

/// The end of a function that loops for ever.
const NEVER_RETURNS: &str = "    __builtin_unreachable();\n";

fn emit_c_abi_types(out: &mut String, typed: &TypedModule, interner: &Interner, module: &Module) {
    writeln!(out, "/* --- C-ABI struct layouts (from TypedModule) --- */").unwrap();
    let mut items = Vec::new();
    for item in &module.items {
        match item {
            Item::Struct(def) if def.refinement.is_none() => items.push(AbiItem::Struct(def)),
            Item::Sum(def) => items.push(AbiItem::Sum(def)),
            _ => {}
        }
    }
    // A field of struct or sum type is a complete C type, so the dependency
    // has to be defined first. Source order is not that order: an imported
    // `SqlDb` can be mentioned by `SqliteConn` before its own typedef.
    let mut complete = HashSet::new();
    for index in abi_emit_order(&items, typed, interner) {
        let name = match items[index] {
            AbiItem::Struct(def) => {
                emit_struct_typedef(out, typed, interner, def, &complete);
                def.name
            }
            AbiItem::Sum(def) => {
                emit_sum_typedef(out, typed, interner, def, &complete);
                def.name
            }
        };
        complete.insert(abi_c_name(interner, name));
    }
}

enum AbiItem<'a> {
    Struct(&'a StructDef),
    Sum(&'a SumDef),
}

fn abi_item_name(item: &AbiItem<'_>) -> SymId {
    match item {
        AbiItem::Struct(def) => def.name,
        AbiItem::Sum(def) => def.name,
    }
}

/// Indices in an order where every struct or sum field type is already defined.
fn abi_emit_order(items: &[AbiItem<'_>], typed: &TypedModule, interner: &Interner) -> Vec<usize> {
    let mut by_name: HashMap<SymId, Vec<usize>> = HashMap::new();
    for (index, item) in items.iter().enumerate() {
        by_name.entry(abi_item_name(item)).or_default().push(index);
    }
    let mut succ = vec![Vec::new(); items.len()];
    let mut indegree = vec![0u32; items.len()];
    for (index, item) in items.iter().enumerate() {
        let mut seen = HashSet::new();
        for dep in abi_item_deps(item, typed, interner) {
            if !seen.insert(dep) {
                continue;
            }
            let Some(targets) = by_name.get(&dep) else {
                continue;
            };
            for &target in targets {
                if target == index {
                    continue;
                }
                succ[target].push(index);
                indegree[index] += 1;
            }
        }
    }
    let mut ready: Vec<usize> = indegree
        .iter()
        .enumerate()
        .filter(|(_, degree)| **degree == 0)
        .map(|(index, _)| index)
        .collect();
    let mut emitted = vec![false; items.len()];
    let mut order = Vec::with_capacity(items.len());
    while !ready.is_empty() {
        let pick = ready
            .iter()
            .enumerate()
            .min_by_key(|(_, index)| *index)
            .map(|(pos, _)| pos)
            .expect("ready is non-empty");
        let index = ready.swap_remove(pick);
        if emitted[index] {
            continue;
        }
        emitted[index] = true;
        order.push(index);
        for &dependent in &succ[index] {
            indegree[dependent] = indegree[dependent].saturating_sub(1);
            if indegree[dependent] == 0 {
                ready.push(dependent);
            }
        }
    }
    for index in 0..items.len() {
        if !emitted[index] {
            order.push(index);
        }
    }
    order
}

fn abi_item_deps(item: &AbiItem<'_>, typed: &TypedModule, interner: &Interner) -> Vec<SymId> {
    match item {
        AbiItem::Struct(def) => {
            if let Some(tid) = typed.structs.get(&def.name)
                && let TypeKind::Struct { fields, .. } = typed.types.get_type(*tid)
            {
                return fields
                    .iter()
                    .filter(|field| !field.private)
                    .filter_map(|field| type_id_dep(typed, field.ty))
                    .collect();
            }
            def.fields
                .iter()
                .filter(|field| !field.private)
                .filter_map(|field| type_expr_dep(&field.ty, interner))
                .collect()
        }
        AbiItem::Sum(def) => {
            if let Some(tid) = typed.sums.get(&def.name)
                && let TypeKind::Sum { variants, .. } = typed.types.get_type(*tid)
            {
                return variants
                    .iter()
                    .flat_map(|variant| {
                        variant
                            .fields
                            .iter()
                            .filter_map(|(_, ty)| type_id_dep(typed, *ty))
                    })
                    .collect();
            }
            def.variants
                .iter()
                .flat_map(|variant| {
                    variant
                        .fields
                        .iter()
                        .filter_map(|(_, ty)| type_expr_dep(ty, interner))
                })
                .collect()
        }
    }
}

fn type_id_dep(typed: &TypedModule, tid: TypeId) -> Option<SymId> {
    match typed.types.get_type(tid) {
        TypeKind::Struct { name, .. } | TypeKind::Sum { name, .. } => Some(*name),
        TypeKind::Optional(inner) | TypeKind::Error(inner) => type_id_dep(typed, *inner),
        TypeKind::Named(name)
            if typed.structs.contains_key(name) || typed.sums.contains_key(name) =>
        {
            Some(*name)
        }
        _ => None,
    }
}

fn type_expr_dep(ty: &TypeExpr, interner: &Interner) -> Option<SymId> {
    match ty {
        TypeExpr::Named(name, _) => {
            if is_c_primitive(interner.resolve(*name)) {
                None
            } else {
                Some(*name)
            }
        }
        TypeExpr::Optional(inner, _) | TypeExpr::Error(inner, _) => type_expr_dep(inner, interner),
        TypeExpr::Path(parts, _) => parts
            .last()
            .copied()
            .filter(|name| !is_c_primitive(interner.resolve(*name))),
        _ => None,
    }
}

fn is_c_primitive(name: &str) -> bool {
    matches!(
        name,
        "void"
            | "bool"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "int"
            | "f32"
            | "f64"
            | "str"
    )
}

fn abi_c_name(interner: &Interner, name: SymId) -> String {
    c_own_type(interner.resolve(name))
}

/// `SuperUser` for `User`. What the C runtime calls `SuperRange` stays its own.
fn c_own_type(name: &str) -> String {
    /// The types of the runtime and its providers.
    const TAKEN: &[&str] = &[
        "Arr",
        "Fn",
        "GuiCanvas",
        "GuiFns",
        "GuiHost",
        "GuiTarget",
        "Iter",
        "Obj",
        "Range",
        "Str",
        "Tag",
        "Val",
        "XApi",
        "XID",
    ];
    let own = if TAKEN.contains(&name) { "__own" } else { "" };
    format!("Super{}{own}", crate::c_keywords::c_spelling(name))
}

/// A field of a typedef. Inside its own definition a type is not complete yet, so a tree holds its
/// branches by address.
fn abi_field(cty: &str, field: &str, complete: &HashSet<String>) -> String {
    let own = cty.starts_with("Super") && !matches!(cty, "SuperStr" | "SuperVal");
    if own && !complete.contains(cty) {
        format!("const struct {cty} *{field};")
    } else {
        format!("{cty} {field};")
    }
}

fn emit_struct_typedef(
    out: &mut String,
    typed: &TypedModule,
    interner: &Interner,
    s: &super_frontend::ast::StructDef,
    complete: &HashSet<String>,
) {
    let cname = abi_c_name(interner, s.name);
    writeln!(out, "typedef struct {cname} {{").unwrap();
    if let Some(tid) = typed.structs.get(&s.name)
        && let TypeKind::Struct { fields, size, .. } = typed.types.get_type(*tid)
    {
        for f in fields {
            if f.private {
                continue;
            }
            let fname = sanitize_ident(interner.resolve(f.name));
            let cty = c_type_name(typed, interner, f.ty);
            writeln!(out, "  {}", abi_field(&cty, &fname, complete)).unwrap();
        }
        writeln!(out, "}} {cname};").unwrap();
        // Document Super's arena layout size. Exact `sizeof` equality is not
        // required on every host ABI (bool packing / SuperStr fat pointers
        // still match field order and C-ABI intent).
        writeln!(
            out,
            "/* Super ABI size={size}; host sizeof may differ by padding */"
        )
        .unwrap();
        return;
    }
    for f in &s.fields {
        if f.private {
            continue;
        }
        let fname = sanitize_ident(interner.resolve(f.name));
        let cty = type_expr_c(typed, &f.ty, interner);
        writeln!(out, "  {}", abi_field(&cty, &fname, complete)).unwrap();
    }
    writeln!(out, "}} {cname};").unwrap();
}

fn emit_sum_typedef(
    out: &mut String,
    typed: &TypedModule,
    interner: &Interner,
    s: &SumDef,
    complete: &HashSet<String>,
) {
    let cname = abi_c_name(interner, s.name);
    writeln!(out, "typedef struct {cname} {{").unwrap();
    writeln!(out, "  uint32_t tag;").unwrap();
    writeln!(out, "  union {{").unwrap();
    for v in &s.variants {
        let vname = sanitize_ident(interner.resolve(v.name));
        if v.fields.is_empty() {
            writeln!(out, "    uint8_t {vname}_pad;").unwrap();
        } else {
            writeln!(out, "    struct {{").unwrap();
            for (fname, fty) in &v.fields {
                let fnm = sanitize_ident(interner.resolve(*fname));
                let cty = type_expr_c(typed, fty, interner);
                writeln!(out, "      {}", abi_field(&cty, &fnm, complete)).unwrap();
            }
            writeln!(out, "    }} {vname};").unwrap();
        }
    }
    writeln!(out, "  }} as;").unwrap();
    writeln!(out, "}} {cname};").unwrap();
    // Not checked in C: a branch that is held by address takes less than the layout counts for
    // it, and so does every type around it.
    if let Some(tid) = typed.sums.get(&s.name)
        && let TypeKind::Sum { size, .. } = typed.types.get_type(*tid)
    {
        writeln!(out, "/* Super ABI size={size}; host sizeof may differ */").unwrap();
    }
}

fn c_type_name(typed: &TypedModule, interner: &Interner, tid: TypeId) -> String {
    match typed.types.get_type(tid) {
        TypeKind::Void | TypeKind::Never => "void".into(),
        TypeKind::Bool => "bool".into(),
        TypeKind::U8 => "uint8_t".into(),
        TypeKind::I8 => "int8_t".into(),
        TypeKind::U16 => "uint16_t".into(),
        TypeKind::I16 => "int16_t".into(),
        TypeKind::U32 => "uint32_t".into(),
        TypeKind::I32 => "int32_t".into(),
        TypeKind::U64 => "uint64_t".into(),
        TypeKind::I64 => "int64_t".into(),
        TypeKind::I128 => "__int128".into(),
        TypeKind::F32 => "float".into(),
        TypeKind::F64 => "double".into(),
        // Super `str` is a fat pointer {ptr,len} (16 bytes) to match C-ABI layouts.
        TypeKind::Str => "SuperStr".into(),
        TypeKind::Struct { name, .. } => c_own_type(interner.resolve(*name)),
        TypeKind::Sum { name, .. } => c_own_type(interner.resolve(*name)),
        _ => "int64_t".into(),
    }
}

fn type_expr_c(typed: &TypedModule, ty: &TypeExpr, interner: &Interner) -> String {
    match ty {
        TypeExpr::Named(n, _) => match interner.resolve(*n) {
            "bool" => "bool".into(),
            "u8" => "uint8_t".into(),
            "i8" => "int8_t".into(),
            "u16" => "uint16_t".into(),
            "i16" => "int16_t".into(),
            "u32" => "uint32_t".into(),
            "i32" => "int32_t".into(),
            "u64" => "uint64_t".into(),
            "i64" | "int" => "int64_t".into(),
            "i128" => "__int128".into(),
            "f32" => "float".into(),
            "f64" => "double".into(),
            "str" => "SuperStr".into(),
            other if typed.structs.contains_key(n) || typed.sums.contains_key(n) => {
                c_own_type(other)
            }
            _ => "SuperVal".into(),
        },
        TypeExpr::Optional(inner, _) | TypeExpr::Error(inner, _) => {
            type_expr_c(typed, inner, interner)
        }
        _ => "int64_t".into(),
    }
}

/// Write C source to `out_c`, optionally invoke `cc` (defaults: `-O3 -std=c23`).
/// Returns the binary path when `compile` is true.
pub fn write_and_maybe_compile(
    source: &str,
    out_c: &Path,
    compile: bool,
    cc: Option<&str>,
    out_bin: Option<&Path>,
) -> Result<Option<PathBuf>, String> {
    let opts = CCompileOptions {
        cc,
        out_bin,
        needs_threads: c_source_needs_threads(source),
        has_windows: c_source_has_windows(source),
        ..CCompileOptions::default()
    };
    if !compile {
        return write_and_maybe_compile_with(source, out_c, false, &opts);
    }
    write_and_maybe_compile_with(source, out_c, true, &opts)
}

/// An option or a source for the compiler as it is, and anything else for the linker.
fn link_arg(arg: &str) -> String {
    let source = [".c", ".s", ".S"].iter().any(|end| arg.ends_with(end));
    if arg.starts_with('-') || source {
        arg.to_owned()
    } else {
        format!("-Wl,{arg}")
    }
}

/// Where the program goes: as asked, or next to `out_c` under the name of the source.
pub(crate) fn output_path(
    opts: &CCompileOptions<'_>,
    target: &crate::target::CompileTarget,
    out_c: &Path,
) -> PathBuf {
    opts.out_bin.map(Path::to_path_buf).unwrap_or_else(|| {
        if opts.shared {
            default_shared_name(out_c)
        } else if target.is_wasm() {
            out_c.with_extension("wasm")
        } else if target.is_metal() {
            out_c.with_extension("elf")
        } else {
            let candidate = out_c.with_extension("");
            if candidate == *out_c {
                out_c.with_extension("out")
            } else {
                candidate
            }
        }
    })
}

/// Extended compile driver: shared libs (`-shared -fPIC`), custom `-O` level, and `-std=c23`.
pub fn write_and_maybe_compile_with(
    source: &str,
    out_c: &Path,
    compile: bool,
    opts: &CCompileOptions<'_>,
) -> Result<Option<PathBuf>, String> {
    std::fs::write(out_c, source).map_err(|e| format!("write {}: {e}", out_c.display()))?;
    // Callers often leave both `true`, which is always right but links more.
    let opts = &CCompileOptions {
        needs_threads: opts.needs_threads && c_source_needs_threads(source),
        has_windows: opts.has_windows && c_source_has_windows(source),
        alone: c_source_stands_alone(source),
        ..opts.clone()
    };
    if !compile {
        return Ok(None);
    }
    let target = opts.resolved_target();
    opts.no_library_without_a_system(&target)?;
    let invocation = crate::target::select_compiler(&target, opts.cc)?;
    // The arguments of the user may say where the library is.
    if opts.link_args.is_empty() {
        crate::target::has_c_library(&target, &invocation)?;
    }
    let bin = output_path(opts, &target, out_c);
    if let Some(parent) = bin.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
    }
    opts.write_metal_linker_script(&target, out_c)?;
    let mut cmd = std::process::Command::new(&invocation.program);
    invocation.apply(&mut cmd);
    cmd.args(opts.cc_args(out_c, &bin));
    apply_cc_diagnostic_colors(&mut cmd);
    let display = invocation.display();
    let status = cmd
        .status()
        .map_err(|e| format!("failed to spawn {display}: {e}"))?;
    if !status.success() {
        return Err(format!(
            "{display} failed with status {status} (source: {}, target: {})",
            out_c.display(),
            target.triple
        ));
    }
    Ok(Some(bin))
}

/// Neon-yellow warnings / cyan-red errors for GCC/Clang diagnostics (not magenta).
fn apply_cc_diagnostic_colors(cmd: &mut std::process::Command) {
    if !super_core::wants_color() {
        return;
    }
    // GCC_COLORS keys: error, warning, note, caret, locus, quote, path, …
    cmd.env(
        "GCC_COLORS",
        "error=01;38;2;255;84;112:warning=01;38;2;255;255;0:note=01;38;2;64;196;255:caret=01;38;2;0;214;170:locus=01:quote=01:path=01;38;2;120;144;156",
    );
    cmd.env("CLICOLOR_FORCE", "1");
}

/// What a compiler may say about emitted C: nothing about names that a program does not use.
fn warning_flags(clang: bool) -> impl Iterator<Item = &'static str> {
    let own: &[&str] = if clang {
        // `[[unsequenced]]` is a hint that Clang does not know.
        &["-Wno-unknown-attributes", "-Wno-parentheses-equality"]
    } else {
        // GCC knows it since 14. Copying a `SuperVal` copies all of its union, also the bytes its
        // tag does not use; the pragma in the source does not reach code that the optimizer cloned.
        // Two parameters that are only read may be the same array.
        &[
            "-Wno-attributes",
            "-Wno-maybe-uninitialized",
            // Of the parts of a value that its tag rules out.
            "-Wno-array-bounds",
            "-Wno-restrict",
        ]
    };
    [
        "-Wall",
        "-Wextra",
        "-Wno-unused-parameter",
        "-Wno-unused-variable",
        "-Wno-unused-but-set-variable",
        "-Wno-unused-label",
        "-Wno-unused-function",
        "-Wno-unused-const-variable",
    ]
    .into_iter()
    .chain(own.iter().copied())
}

/// Parse emitted C with the host compiler. Does not link or optimize.
///
/// `super check` uses this so a program that type-checks but cannot be compiled
/// (an incomplete struct, a renamed keyword that was missed) fails the check.
/// `Ok(false)` when there is no C compiler to ask.
pub fn syntax_check_c(
    source: &str,
    out_c: &Path,
    cc: Option<&str>,
    std: &str,
) -> Result<bool, String> {
    if let Some(parent) = out_c.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
    }
    std::fs::write(out_c, source).map_err(|e| format!("write {}: {e}", out_c.display()))?;
    let compiler = cc.unwrap_or("cc");
    let driver = crate::target::driver(compiler);
    let std = if std == "c23" { driver.c23 } else { std };
    let mut cmd = std::process::Command::new(compiler);
    cmd.arg("-fsyntax-only").arg(format!("-std={std}"));
    cmd.args(warning_flags(driver.clang)).arg(out_c);
    apply_cc_diagnostic_colors(&mut cmd);
    let status = match cmd.status() {
        Err(e) if cc.is_none() && e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        status => status.map_err(|e| format!("failed to spawn {compiler}: {e}"))?,
    };
    if !status.success() {
        return Err(format!(
            "{compiler} failed with status {status} (source: {})",
            out_c.display()
        ));
    }
    Ok(true)
}

fn default_shared_name(out_c: &Path) -> PathBuf {
    #[cfg(target_os = "macos")]
    let ext = "dylib";
    #[cfg(target_os = "windows")]
    let ext = "dll";
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let ext = "so";
    out_c.with_extension(ext)
}

pub(super) fn function_c_name(chunk: &Chunk, interner: &Interner, fi: usize) -> String {
    let f = &chunk.functions[fi];
    let name = sanitize_ident(interner.resolve(f.name));
    let owner = f
        .owner
        .map(|o| format!("{}_", sanitize_ident(interner.resolve(o))))
        .unwrap_or_default();
    // Deterministic FuncFamily mangling: `mod__fn__T1__T2_{fi}` when param tags known.
    // The trailing `_{fi}` preserves uniqueness across same-tag specializations.
    if !f.param_tags.is_empty()
        && f.param_tags
            .iter()
            .any(|t| !matches!(t, crate::bytecode::CTag::Dyn))
    {
        let tags: Vec<&str> = f.param_tags.iter().map(|t| t.name()).collect();
        return format!("mod__{owner}{name}__{}_{fi}", tags.join("__"));
    }
    format!("super_fn_{owner}{name}_{fi}")
}

/// Super name → C identifier. Keywords in [`crate::c_keywords::C_KEYWORDS`] gain a trailing `_`.
fn sanitize_ident(s: &str) -> String {
    crate::c_keywords::c_ident(s)
}

pub(super) fn escape_c_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            // U+0000 is C0 80 in native text. Octal: a hex escape would eat the next digits.
            '\0' => out.push_str("\\300\\200"),
            c if c.is_ascii_control() => out.push_str(&format!("\\{:03o}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn emit_font8() -> String {
    const FONT: &[u8] = include_bytes!("font8x8.bin");
    let mut out = String::with_capacity(FONT.len() * 6 + 128);
    out.push_str("/* Public-domain 8x8 bitmap, U+0000..U+007F. The least significant bit is the leftmost pixel. */\n");
    out.push_str("static const uint8_t SUPER_FONT8[128][8] = {\n");
    for row in FONT.chunks(8) {
        out.push_str("  {");
        for (i, b) in row.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            out.push_str(&format!("0x{b:02x}"));
        }
        out.push_str("},\n");
    }
    out.push_str("};\n");
    out
}

/// C text that implements the host functions of a program built without the runtime library.
pub(crate) fn runtime_sources() -> [&'static str; 2] {
    [RUNTIME_PRELUDE, crate::aot_host::NET_HOST_C]
}

const RUNTIME_PRELUDE: &str = include_str!("c_emit/runtime.c");

/// The number of each function that the C runtime has, and [`runtime_sources`] with these numbers
/// in place of the names. A `switch` finds the function then, where names need a comparison each.
struct HostNumbers {
    numbers: HashMap<&'static str, usize>,
    sources: Vec<String>,
}

static HOST_NUMBERS: std::sync::LazyLock<HostNumbers> = std::sync::LazyLock::new(|| {
    let mut numbers = HashMap::new();
    let sources = runtime_sources().map(|source| {
        let mut pieces = source.split("IS(\"");
        let mut text = pieces.next().unwrap_or_default().to_owned();
        for piece in pieces {
            let (name, rest) = piece.split_once("\")").expect("a name in quotes");
            let next = numbers.len() + 1;
            let number = numbers.entry(name).or_insert(next);
            write!(text, "IS({number}){rest}").unwrap();
        }
        text
    });
    HostNumbers {
        numbers,
        sources: sources.into(),
    }
});

/// The call of the host function `name`, as in `host.sys_byte_at`, with `n` arguments at `args`.
fn host_call(name: &str, args: &str, n: usize) -> String {
    let name = name.rsplit('.').next().unwrap_or(name);
    // 0 is a function that only the runtime library has, or none at all.
    let number = HOST_NUMBERS.numbers.get(name).copied().unwrap_or(0);
    let name = escape_c_string(name);
    format!("super_host({number}, \"{name}\", {args}, {n})")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler::Compiler;
    use crate::value::Value;
    use super_core::SourceFile;
    use super_frontend::analyze;

    #[test]
    fn types_do_not_take_names_of_the_runtime() {
        let sources = [
            include_str!("c_emit/runtime.c"),
            include_str!("c_emit/share.c"),
            include_str!("gui_provider.h"),
            include_str!("gui_dispatch.c"),
            include_str!("win32_provider.c"),
            include_str!("cocoa_provider.c"),
            include_str!("aot_host/rt_bridge.c"),
        ];
        for source in sources {
            let words = source.split(|c: char| !c.is_ascii_alphanumeric() && c != '_');
            for name in words.filter_map(|word| word.strip_prefix("Super")) {
                if name.starts_with(|c: char| c.is_ascii_uppercase()) {
                    assert_ne!(c_own_type(name), format!("Super{name}"), "add `{name}`");
                }
            }
        }
        assert_eq!(c_own_type("User"), "SuperUser");
        assert_eq!(c_own_type("URL"), "SuperURL");
    }

    #[test]
    fn a_program_has_only_the_host_functions_that_it_calls() {
        let number = |name: &str| HOST_NUMBERS.numbers[name];
        let call = host_call("host.sys_byte_at", "args", 2);
        assert_eq!(
            call,
            format!(
                "super_host({}, \"sys_byte_at\", args, 2)",
                number("sys_byte_at")
            )
        );
        let used = used_hosts(&call);
        let line = |name, used| format!("#define SUP_HOST_{} {used}\n", number(name));
        assert!(used.contains(&line("sys_byte_at", 1)));
        assert!(used.contains(&line("sys_tcp_connect", 0)));
        assert_eq!(used.lines().count(), HOST_NUMBERS.numbers.len());
        // One that the C runtime does not have.
        assert!(host_call("sys_no_such", "args", 0).starts_with("super_host(0, "));
        assert!(
            !HOST_NUMBERS
                .sources
                .iter()
                .any(|text| text.contains("IS(\""))
        );
    }

    #[test]
    fn moving_a_section_keeps_the_memory_map() {
        let own = |arg: &str| {
            let link_args = [arg.to_owned()];
            let build = CCompileOptions {
                link_args: &link_args,
                ..CCompileOptions::default()
            };
            build.has_own_linker_script()
        };
        for script in [
            "-Tboard.ld",
            "-Wl,-T,board.ld",
            "-T",
            "-Ttext.ld",
            "-Wl,--script=a.ld",
        ] {
            assert!(own(script), "{script}");
        }
        for other in [
            "-Wl,-Ttext=0x80200000",
            "-Wl,-Ttext-segment=4096",
            "-Wl,-Tbss,0x100",
            "-lm",
        ] {
            assert!(!own(other), "{other}");
        }
    }

    #[test]
    fn c_field_names_escape_keywords() {
        assert_eq!(sanitize_ident("short"), "short_");
        assert_eq!(sanitize_ident("int"), "int_");
        assert_eq!(sanitize_ident("balance"), "balance");
        assert_eq!(sanitize_ident("content-type"), "content__2dtype");
    }

    #[test]
    fn emit_c_wires_escape_analysis_and_omits_malloc_trim() {
        // Synthetic chunk: MakeStruct at pc 0 tagged Stay (region 1).
        let mut interner = super_core::Interner::default();
        let name = interner.intern("Point");
        let mut chunk = Chunk {
            ops: vec![Op::MakeStruct(Some(name), 0), Op::Halt],
            consts: vec![],
            functions: vec![],
            tests: vec![],
            opt_notes: vec![],
            mut_writebacks: vec![],
            escape_birth: vec![(0, 1)],
            ..Default::default()
        };
        let c = emit_c(&chunk, &interner, "escape_wire");
        assert!(
            c.contains("escape_analysis:"),
            "emitted C must record escape_analysis banner"
        );
        assert!(
            c.contains("tagged_births=1"),
            "banner must count tagged births"
        );
        assert!(
            !c.contains("malloc_trim("),
            "emitted C must not call malloc_trim"
        );
        assert!(
            c.contains("super_obj_alloc_region") && c.contains("SUP_REG_REQ"),
            "Stay-tagged MakeStruct must emit request-arena alloc_region; got snippet:\n{}",
            c.lines()
                .filter(|l| l.contains("super_obj") || l.contains("escape_analysis"))
                .take(20)
                .collect::<Vec<_>>()
                .join("\n")
        );
        // Promote/Conservative → durable
        chunk.escape_birth = vec![(0, 2)];
        let c2 = emit_c(&chunk, &interner, "escape_wire");
        assert!(
            c2.contains("super_obj_alloc_durable"),
            "Promote/Conservative must birth durable; snippet:\n{}",
            c2.lines()
                .filter(|l| l.contains("super_obj") || l.contains("escape_analysis"))
                .take(20)
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    #[test]
    fn keyword_fields_are_renamed_in_emitted_c_and_still_run() {
        let src = r#"
+Word = {
 short: i64
 int: i64
 const: i64
 restrict: i64
 volatile: i64
 signed: i64
 unsigned: i64
 extern: i64
 static: i64
 typedef: i64
 thread_local: i64
 typeof_unqual: i64
 _Decimal32: i64
 _Float64: i64
 _Noreturn: i64
 _Imaginary: i64
}
+Flag = {
 int
 short(const: i64)
}
+main() {
 w = Word{short: 1, int: 2, const: 3, restrict: 4, volatile: 5, signed: 6, unsigned: 7, extern: 8, static: 9, typedef: 10, thread_local: 11, typeof_unqual: 12, _Decimal32: 13, _Float64: 14, _Noreturn: 15, _Imaginary: 16}
 print(w.short + w.int + w.const + w._Float64)
}
"#;
        let file = SourceFile::new("keywords.sr", src);
        let mut result = analyze(&file);
        assert!(
            !result.diagnostics.has_errors(),
            "{:?}",
            result.diagnostics.iter().collect::<Vec<_>>()
        );
        let meta = crate::optimize_module(&mut result.module, &result.typed, &mut result.interner);
        let chunk = Compiler::new(&mut result.interner, &result.typed, true)
            .with_opt_meta(meta)
            .compile(&result.module);
        let c = emit_c_module(
            &chunk,
            &result.interner,
            "keywords",
            EmitCOptions {
                typed: Some(&result.typed),
                module: Some(&result.module),
                omit_main: false,
                release: true,
                ..Default::default()
            },
        );
        for word in [
            "short",
            "int",
            "const",
            "restrict",
            "volatile",
            "signed",
            "unsigned",
            "extern",
            "static",
            "typedef",
            "thread_local",
            "typeof_unqual",
            "_Decimal32",
            "_Float64",
            "_Noreturn",
            "_Imaginary",
        ] {
            assert!(
                c.contains(&format!("{word}_")),
                "emitted C did not rename `{word}`"
            );
            assert!(
                !c.lines().any(|line| {
                    let trimmed = line.trim();
                    trimmed.ends_with(&format!(" {word};")) || trimmed == format!("{word};")
                }),
                "emitted C still declares bare keyword `{word}`"
            );
        }
        if !cc_available() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("super_keywords_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("keywords");
        let opts = CCompileOptions {
            out_bin: Some(&bin),
            fast_math: false,
            max_speed: false,
            lto: LtoMode::Off,
            opt: CodegenOpt::O0,
            target_cpu: None,
            ..CCompileOptions::default()
        };
        write_and_maybe_compile_with(&c, &dir.join("keywords.c"), true, &opts)
            .unwrap_or_else(|err| panic!("{err}"));
        let out = std::process::Command::new(&bin).output().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            out.status.success(),
            "keyword binary failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout), "20\n");
    }

    #[test]
    fn imported_struct_and_sum_typedefs_precede_their_users() {
        let dir = std::env::temp_dir().join(format!("super_abi_order_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("payload.sr"),
            "+Payload = { n: i64 = 1 }\n+Mode = {\n On\n Off\n}\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("main.sr"),
            "use payload\n+Holder = {\n value: Payload\n flag: Mode\n}\n+main() { print(4) }\n",
        )
        .unwrap();
        let mut result = super_frontend::analyze_project(&dir.join("main.sr"));
        assert!(
            !result.diagnostics.has_errors(),
            "{:?}",
            result.diagnostics.iter().collect::<Vec<_>>()
        );
        let meta = crate::optimize_module(&mut result.module, &result.typed, &mut result.interner);
        let chunk = Compiler::new(&mut result.interner, &result.typed, true)
            .with_opt_meta(meta)
            .compile(&result.module);
        let c = emit_c_module(
            &chunk,
            &result.interner,
            "order",
            EmitCOptions {
                typed: Some(&result.typed),
                module: Some(&result.module),
                omit_main: false,
                release: true,
                ..Default::default()
            },
        );
        let payload = c
            .find("typedef struct SuperPayload")
            .expect("Payload typedef");
        let mode = c.find("typedef struct SuperMode").expect("Mode typedef");
        let holder = c
            .find("typedef struct SuperHolder")
            .expect("Holder typedef");
        assert!(
            payload < holder,
            "Payload must be complete before Holder\n{c}"
        );
        assert!(mode < holder, "Mode must be complete before Holder\n{c}");
        if !cc_available() {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let bin = dir.join("order");
        let opts = CCompileOptions {
            out_bin: Some(&bin),
            fast_math: false,
            max_speed: false,
            lto: LtoMode::Off,
            opt: CodegenOpt::O0,
            target_cpu: None,
            ..CCompileOptions::default()
        };
        write_and_maybe_compile_with(&c, &dir.join("order.c"), true, &opts)
            .unwrap_or_else(|err| panic!("{err}\n{c}"));
        let out = std::process::Command::new(&bin).output().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            out.status.success(),
            "order binary failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout), "4\n");
    }

    fn compile_chunk(
        src: &str,
        release: bool,
    ) -> (
        crate::bytecode::Chunk,
        super_core::Interner,
        super_frontend::Module,
    ) {
        let file = SourceFile::new("t.sr", src);
        let mut result = analyze(&file);
        assert!(
            !result.diagnostics.has_errors(),
            "{:?}",
            result.diagnostics.iter().collect::<Vec<_>>()
        );
        let meta = crate::optimize_module(&mut result.module, &result.typed, &mut result.interner);
        let chunk = Compiler::new(&mut result.interner, &result.typed, release)
            .with_opt_meta(meta)
            .compile(&result.module);
        (chunk, std::mem::take(&mut result.interner), result.module)
    }

    #[test]
    fn law_and_proof_items_emit_zero_runtime_symbols() {
        let src = r#"
#law("add is commutative")
add_comm(a: i64, b: i64) {
    #assert(a + b == b + a)
}

#proof(add_comm)
prove_add_comm(a: i64, b: i64) {
    #assert(a + b == b + a)
}

+main() { return 0 }
"#;
        let (chunk, interner, module) = compile_chunk(src, true);
        assert!(
            chunk.functions.iter().all(|f| {
                let n = interner.resolve(f.name);
                n != "add_comm" && n != "prove_add_comm"
            }),
            "bytecode must not contain verify-only functions"
        );
        let c = emit_c_module(
            &chunk,
            &interner,
            "t",
            EmitCOptions {
                typed: None,
                module: Some(&module),
                omit_main: false,
                release: true,
                ..Default::default()
            },
        );
        assert!(
            !c.contains("add_comm") && !c.contains("prove_add_comm"),
            "C23 release emit must strip #law/#proof symbols"
        );
    }

    #[test]
    fn c_host_links_sys_unix_ns_and_allows_ephemeral_port() {
        let src = r#"
main() {
    ns = host.sys_unix_ns()
    ensure ns > 0 else {
        print("bad clock")
        return 1
    }
    fd = host.sys_tcp_listen("127.0.0.1:0") or 0 - 1
    ensure fd >= 0 else {
        print("listen failed")
        return 2
    }
    addr = host.sys_fd_local_addr(fd) or "none"
    host.sys_fd_close(fd)
    print(addr)
    0
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "clock_port");
        assert!(
            c.contains("sys_unix_ns"),
            "C host must implement wall clock"
        );
        assert!(
            c.contains("port < 0 || port > 65535") || c.contains("port < 0"),
            "ephemeral port 0 must be accepted"
        );
        if let Some((_, out)) = build_and_run(src) {
            let line = out.lines().next().unwrap_or("");
            assert!(
                line.starts_with("127.0.0.1:") && line != "127.0.0.1:0",
                "expected assigned ephemeral addr, got {line:?}"
            );
        }
    }

    #[test]
    fn aot_main_return_code_becomes_process_exit() {
        // `+main` with `or err` over a boxed host result; a declared integer is the exit status.
        let src = r#"
+main() : i64 {
    x = host.sys_tcp_listen("not-a-port") or err { return 7 }
    host.sys_fd_close(x)
    0
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "exit_code");
        assert!(
            c.contains("return super_u_module()")
                || c.contains("return super_int(super_u_module())"),
            "module wrapper must forward +main's return value"
        );
        if !cc_available() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("super_exit_code_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let bin = dir.join("t.out");
        let opts = CCompileOptions {
            out_bin: Some(&bin),
            ..CCompileOptions::default()
        };
        write_and_maybe_compile_with(&c, &dir.join("t.c"), true, &opts)
            .unwrap_or_else(|e| panic!("{e}\n--- C ---\n{c}"));
        let status = std::process::Command::new(&bin).status().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(status.code(), Some(7), "expected exit 7, got {status:?}");
    }

    #[test]
    fn aot_bind_errors_include_address_and_errno_text() {
        let src = r#"
+main() {
    a = host.sys_tcp_listen("127.0.0.1:0") or err {
        print(err)
        return 1
    }
    addr = host.sys_fd_local_addr(a) or "x"
    clash = host.sys_tcp_listen(addr) or err {
        print(err)
        host.sys_fd_close(a)
        return 0
    }
    host.sys_fd_close(a)
    host.sys_fd_close(clash)
    0
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "bind_err");
        assert!(
            c.contains("super_sys_err") || c.contains("strerror"),
            "C host must format bind failures with strerror"
        );
        if let Some((_, out)) = build_and_run(src) {
            let line = out.lines().next().unwrap_or("");
            assert!(
                line.contains("bind") && line.contains("127.0.0.1:"),
                "expected descriptive bind error, got {line:?}"
            );
            assert!(
                line.to_ascii_lowercase().contains("address already in use")
                    || line.contains("Only one usage of each socket address")
                    || line.contains("EADDRINUSE")
                    || line.contains("errno"),
                "expected OS reason in bind error, got {line:?}"
            );
        }
    }

    #[test]
    fn emit_c_contains_main_and_loopstep_lowering() {
        let src = r#"
+add(a: i64, b: i64)  => a + b
main() {
    s = 0
    for 0..10 { s = s + it }
    print(add(s, 1))
}
"#;
        let file = SourceFile::new("t.sr", src);
        let mut result = analyze(&file);
        assert!(!result.diagnostics.has_errors());
        let meta = crate::optimize_module(&mut result.module, &result.typed, &mut result.interner);
        let chunk = Compiler::new(&mut result.interner, &result.typed, false)
            .with_opt_meta(meta)
            .compile(&result.module);
        let c = emit_c(&chunk, &result.interner, "t");
        assert!(c.contains("int main(int argc, char **argv)"));
        assert!(c.contains("SuperVal"), "runtime prelude missing");
        assert!(c.contains("#include <stdbool.h>"));
        assert!(
            c.contains("include <stdbit.h>"),
            "emitted C must still request stdbit when the host provides it"
        );
        assert!(c.contains("[[unsequenced]]"));
        assert!(
            c.contains("super_add") || c.contains("super_fn_") || c.contains("as.i +="),
            "expected arithmetic / LoopStep lowering"
        );
    }

    use std::sync::atomic::{AtomicUsize, Ordering};

    fn cc_available() -> bool {
        std::process::Command::new("cc")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    }

    /// Emit C for `src`, compile it with `cc -O3 -std=c23` and return `(c_source, stdout)`.
    /// `None` when no C compiler is installed (execution tests are skipped).
    /// GCC 15 deletes the `memcpy` into `sys_bytes_concat` / `sys_bytes_slice`
    /// buffers when `super_host_net` also reads a `volatile` object, so every
    /// served request head reads back empty.
    #[test]
    fn net_host_has_no_volatile_objects() {
        let src = crate::aot_host::NET_HOST_C;
        let code: Vec<&str> = src
            .lines()
            .filter(|l| l.contains("volatile ") && l.trim_end().ends_with(';'))
            .collect();
        assert!(code.is_empty(), "volatile in aot_host NET_HOST_C: {code:?}");
        assert!(src.contains("static _Atomic int g_sig_last"));
    }

    fn build_and_run(src: &str) -> Option<(String, String)> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "t");
        if !cc_available() {
            return None;
        }
        let dir = std::env::temp_dir().join(format!(
            "super_unboxed_{}_{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("t.out");
        let opts = CCompileOptions {
            out_bin: Some(&bin),
            ..CCompileOptions::default()
        };
        write_and_maybe_compile_with(&c, &dir.join("t.c"), true, &opts)
            .unwrap_or_else(|e| panic!("{e}\n--- C ---\n{c}"));
        let out = std::process::Command::new(&bin).output().unwrap();
        assert!(
            out.status.success(),
            "binary failed: {:?}\nsource: {}\nstderr: {}",
            out.status,
            dir.join("t.c").display(),
            String::from_utf8_lossy(&out.stderr)
        );
        let _ = std::fs::remove_dir_all(&dir);
        Some((c, String::from_utf8_lossy(&out.stdout).into_owned()))
    }

    #[test]
    fn aggregates_display_and_compare_the_same_on_vm_and_c() {
        let src = r#"
main() {
    scores = [10, 20, 30]
    ports = {http: 80, https: 443}
    print("scores {scores}")
    print("ports {ports}")
    print(scores == [10, 20, 30])
    print([1, 2] == [1, 3])
}
"#;
        let vm = vm_output(src);
        assert_eq!(
            vm,
            "scores [10, 20, 30]\nports {http: 80, https: 443}\ntrue\nfalse\n"
        );
        let Some((_, c_out)) = build_and_run(src) else {
            return;
        };
        assert_eq!(c_out, vm);
    }

    #[test]
    fn string_slices_stay_unboxed_and_match_the_vm() {
        let src = r#"
main() {
    p = "/ab/:c"
    u = "héllo→w"
    for 0..2 {
        p = p + "x"
        u = u + "!"
    }
    hi, neg = 30, -2
    print("[{p[1..3]}] [{p[0..0]}] [{p[5..hi]}] [{p[4..2]}] [{p[hi..hi]}] [{p[neg..3]}] [{p[1..neg]}]")
    print("[{u[1..4]}] [{u[5..7]}] [{u[6..hi]}]")
}
"#;
        let vm = vm_output(src);
        assert_eq!(vm, "[ab] [] [cxx] [] [] [/ab] []\n[éll] [→w] [w!!]\n");
        let Some((c, c_out)) = build_and_run(src) else {
            return;
        };
        assert!(
            c.contains("sup_str_slice("),
            "slice not lowered to the typed helper"
        );
        assert!(!c.contains("boxed fallback: main"), "main boxed:\n{c}");
        assert_eq!(c_out, vm);
    }

    #[test]
    fn iterating_a_returned_struct_array_stays_unboxed() {
        let src = r#"
Hit = {
    index: i64 = 0
    score: f64 = 0.0
}
search(k: i64) {
    hits = []
    for 0..k { hits = host.sys_arr_push(hits, Hit.{index: it * 2, score: 0.5 + it}) }
    hits
}
main() {
    total = 0
    for search(3) { total += it.index }
    for h in search(2) { print("{h.index} {h.score}") }
    print(total)
}
"#;
        let vm = vm_output(src);
        assert_eq!(vm, "0 0.5\n2 1.5\n6\n");
        let Some((c, c_out)) = build_and_run(src) else {
            return;
        };
        assert!(!c.contains("boxed fallback: main"), "main boxed:\n{c}");
        assert_eq!(c_out, vm);
    }

    #[test]
    fn declared_display_and_add_dispatch_on_both_backends() {
        let src = r#"
+Vec2: Add, Display = {
    x: f64 = 0.0
    y: f64 = 0.0
    +display(self) : str => "({self.x}, {self.y})"
    +add(self, other: Vec2) : Vec2 => Vec2.{x: self.x + other.x, y: self.y + other.y}
}
main() {
    a = Vec2.{x: 1.0, y: 2.0}
    b = Vec2.{x: 3.0, y: 4.0}
    c = a + b
    print("{c}")
}
"#;
        let (chunk, _, _) = compile_chunk(src, true);
        assert!(
            chunk
                .opt_notes
                .iter()
                .any(|note| matches!(note.kind, crate::bytecode::OptNoteKind::TraitDispatch)),
            "missing TraitDispatch note: {:?}",
            chunk.opt_notes
        );
        let vm = vm_output(src);
        assert_eq!(vm, "(4, 6)\n");
        let Some((_, c_out)) = build_and_run(src) else {
            return;
        };
        assert_eq!(c_out, vm);
    }

    /// Run `src` through the bytecode VM and return the printed lines.
    fn vm_output(src: &str) -> String {
        let (chunk, interner, _) = compile_chunk(src, true);
        let mut vm = crate::vm::Vm::new(chunk, &interner);
        vm.capture_output();
        vm.run().expect("vm run");
        let mut s = vm.output().join("\n");
        s.push('\n');
        s
    }

    #[test]
    fn a_par_loop_becomes_a_function_for_threads() {
        let src = r#"
main() {
    rows = [0; 128]
    par y in 0..128 { rows[y] = y * y }
    print(rows.sum())
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "parallel_range");
        assert!(
            c.contains("_share1, &of, "),
            "threads must share a race-free `par` loop:\n{c}"
        );
        assert!(!c.contains("#pragma sup_share"), "a mark is left:\n{c}");
    }

    #[test]
    fn parallel_range_executes_correctly() {
        let src = r#"
main() {
    rows = [0; 64]
    par y in 0..64 { rows[y] = y * y }
    print(rows.sum())
}
"#;
        if let Some((_, out)) = build_and_run(src) {
            assert_eq!(out.trim(), "85344");
        }
    }

    #[test]
    fn racy_par_loop_stays_sequential() {
        // Every iteration writes the same cell: not injective, must not get a pragma.
        let src = r#"
main() {
    acc = [0; 2]
    par y in 0..64 { acc[0] = y }
    print(acc[0])
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "racy");
        assert!(!c.contains("_share1"), "{c}");
        if let Some((_, out)) = build_and_run(src) {
            assert_eq!(out.trim(), "63");
        }
    }

    #[test]
    fn threads_share_a_long_sum_without_par() {
        let src = r#"
main() {
    acc = 0
    for 0..1000000 { acc += it }
    print(acc)
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "red");
        assert!(c.contains("_share1, &of, "), "{c}");
        assert!(c.contains(" += of."), "the sums come back:\n{c}");
        if let Some((_, out)) = build_and_run(src) {
            assert_eq!(out.trim(), "499999500000");
        }
    }

    #[test]
    fn a_sum_of_unknown_length_stays_on_one_thread() {
        let src = r#"
sum_to(n: i64) : i64 {
    acc = 0
    for 0..n { acc += it }
    return acc
}
main() { print(sum_to(100)) }
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "dyn_red");
        assert!(!c_source_needs_threads(&c), "{c}");
        if let Some((_, out)) = build_and_run(src) {
            assert_eq!(out.trim(), "4950");
        }
    }

    #[test]
    fn oversized_unboxed_body_is_outlined_into_restrict_helpers() {
        // Many statements in a loop body force the outliner past a low threshold.
        let src = r#"
+hot(n: i64) : i64 {
    s = 0
    for 0..n {
        s = s + it
        s = s + it * 2
        s = s + it * 3
        s = s + it * 4
        s = s + it * 5
        s = s + it * 6
        s = s + it * 7
        s = s + it * 8
        s = s + it * 9
        s = s + it * 10
        s = s + it * 11
        s = s + it * 12
        s = s + it * 13
        s = s + it * 14
        s = s + it * 15
        s = s + it * 16
    }
    return s
}
main() { print(hot(10)) }
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c_module(
            &chunk,
            &interner,
            "outline_hot",
            EmitCOptions {
                // Loop body is ~16 assigns; threshold must sit under that count.
                outline_stmt_threshold: 12,
                ..Default::default()
            },
        );
        assert!(
            c.contains("_ol_loop") || c.contains("_ol0"),
            "expected outlined helper symbol, C snippet missing _ol*"
        );
        assert!(
            c.contains("restrict fr") || c.contains("*restrict fr"),
            "expected restrict frame pointer on outlined helper"
        );
        assert!(
            c.contains("typedef struct super_u_hot_"),
            "expected outline frame typedef"
        );
        // Still a distinct modular Super→C function (no whole-program dump into main).
        assert!(c.contains("static int64_t super_u_hot_"));
        assert!(c.contains("super_u_module"));
        // Compile the outlined unit (not the default-threshold emit) for correctness.
        if cc_available() {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "super_outline_{}_{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            let bin = dir.join("t.out");
            let opts = CCompileOptions {
                out_bin: Some(&bin),
                ..CCompileOptions::default()
            };
            write_and_maybe_compile_with(&c, &dir.join("t.c"), true, &opts)
                .unwrap_or_else(|e| panic!("{e}\n--- C ---\n{c}"));
            let out = std::process::Command::new(&bin).output().unwrap();
            let _ = std::fs::remove_dir_all(&dir);
            assert!(out.status.success(), "outlined binary failed");
            // sum_k=1..16 of (it*k) for it in 0..10 = 45*136 = 6120
            assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "6120");
        }
    }

    #[test]
    fn multi_field_struct_with_empty_arrays_does_not_stack_smash() {
        // Mirrors stdlib `Matches.new` shape that smashed in examples/02_task_api.
        let src = r#"
+M = {
    names: _ = []
    values: _ = []
    sources: _ = []
    positional: _ = []
    sub_name: str = ""
    sub_m: _ = []
    help: bool = false
    show_ver: bool = false
    new() : M {
        // A loop that changes a list in a map keeps `new()` on the boxed path whose depth is checked.
        seen = {"a": [1], "b": [2]}
        for @seen["a"] { it += 1 }
        M.{
            names: [],
            values: [seen],
            sources: [],
            positional: [],
            sub_name: "",
            sub_m: [],
            help: false,
            show_ver: false
        }
    }
}
main() {
    m = M.new()
    print(m.help)
    print(m.show_ver)
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "matches_new_depth");
        // Eight field names and eight values are on the stack before the struct is made.
        let depth = c
            .lines()
            .skip_while(|l| !l.contains("super_fn_M__new_") || !l.contains('{'))
            .find_map(|l| {
                let size = l.trim().strip_prefix("SuperVal st[")?;
                size.split(']').next()?.parse::<usize>().ok()
            });
        let depth = depth.expect("M.new keeps a boxed operand stack");
        assert!(depth >= 16, "operand stack too small: st[{depth}]");
        if let Some((_, out)) = build_and_run(src) {
            assert_eq!(out.trim(), "false\nfalse");
        }
    }

    #[test]
    fn immutable_array_params_also_get_restrict() {
        let src = r#"
+sum(a, n: i64) : i64 {
    s = 0
    for 0..n { s = s + a[it] }
    return s
}
main() {
    xs = [1, 2, 3, 4]
    print(sum(xs, 4))
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "imm_restrict");
        assert!(
            c.contains("int64_t *restrict"),
            "immutable array params must be restrict for SROA:\n{c}"
        );
        if let Some((_, out)) = build_and_run(src) {
            assert_eq!(out.trim(), "10");
        }
    }

    #[test]
    fn typed_functions_lower_to_unboxed_c_without_boxed_frames() {
        let src = r#"
+add(a: i64, b: i64)  => a + b
+fib(n: i64) : i64 {
    if n < 2 { return n }
    return fib(n - 1) + fib(n - 2)
}
+half(x: f64)  => x * 0.5
main() {
    print(fib(15))
    print(add(2, 3))
    print(half(3.0))
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "typed");
        assert!(
            !c.contains("SuperVal locals["),
            "no boxed frame expected:\n{c}"
        );
        assert!(!c.contains("SuperVal stack["), "no boxed stack expected");
        assert!(c.contains("static int64_t super_u_fib_"), "{c}");
        assert!(c.contains("int64_t l0_i"), "unboxed int64_t parameter");
        assert!(
            c.contains("__attribute__((always_inline)) double super_u_half_")
                && c.contains("[[unsequenced]]"),
            "`=>` leaves are always_inline [[unsequenced]]"
        );
        if let Some((_, out)) = build_and_run(src) {
            assert_eq!(out, "610\n5\n1.5\n");
        }
    }

    #[test]
    fn growable_empty_array_push_loop_stays_unboxed() {
        // ArrEmpty → ArrI64 across a push loop must refine at loop exit so a
        // following `for xs` / index does not fall back to SuperVal frames.
        let src = r#"
main() {
    xs = []
    for 0..10 { xs = host.sys_arr_push(xs, it * 3) }
    acc = 0
    for xs { acc += it }
    print(acc)
    print(xs[0])
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "grow");
        assert!(
            !c.contains("boxed fallback:"),
            "growable push/iter must unbox:\n{}",
            c.lines()
                .filter(|l| l.contains("boxed fallback"))
                .collect::<Vec<_>>()
                .join("\n")
        );
        assert!(!c.contains("SuperVal locals["), "no boxed frame:\n{c}");
        assert!(!c.contains("SuperVal stack["), "no boxed stack");
        assert!(c.contains("sup_grow("), "expected growable storage");
        if let Some((_, out)) = build_and_run(src) {
            assert_eq!(out, "135\n0\n");
        }
    }

    fn boxed_notes(c: &str) -> String {
        c.lines()
            .filter(|l| l.contains("boxed fallback"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// `World2D`-shaped program: a `[]` struct field that widens to an array of structs.
    const STRUCT_ARRAY_WORLD: &str = r#"
Body = {
    x: f64
    vy: f64 = 0.0
    m: f64 = 1.0
}
World = {
    bodies: _ = []
    gy: f64 = 0.0
}
arr_push(a, v) => host.sys_arr_push(a, v)
arr_set(a, i, v) => host.sys_arr_set(a, i, v)
mk(x: f64, m: f64) : Body => Body.{x: x, vy: 0.0, m: m}
world(gy: f64) : World => World.{bodies: [], gy: gy}
add(@w: World, b: Body) : i64 {
    w.bodies = arr_push(w.bodies, b)
    host.sys_arr_len(w.bodies) - 1
}
pair(a: Body, b: Body) : _ {
    na = a
    nb = b
    na.vy = na.vy + 1.0
    nb.vy = nb.vy - 1.0
    return [na, nb]
}
step(@w: World, dt: f64) : i64 {
    n = host.sys_arr_len(w.bodies)
    moved = 0
    for 0..n {
        b = w.bodies[it]
        if b.m > 0.0 {
            b.vy = b.vy + w.gy * dt
            b.x = b.x + b.vy * dt
            w.bodies = arr_set(w.bodies, it, b)
            moved += 1
        }
    }
    if n >= 2 {
        r = pair(w.bodies[0], w.bodies[1])
        w.bodies = arr_set(w.bodies, 0, r[0])
        w.bodies = arr_set(w.bodies, 1, r[1])
    }
    moved
}
mass(w: World) : f64 {
    s = 0.0
    bs = w.bodies
    for bs { s += it.m }
    s
}
main() {
    w = world(-10.0)
    print(mass(w))
    _ = @w.add(mk(1.0, 2.0))
    _ = @w.add(mk(5.0, 0.0))
    _ = @w.add(mk(9.0, 3.0))
    moved = 0
    for 0..4 { moved += @w.step(0.5) }
    print(moved)
    print(host.sys_arr_len(w.bodies))
    b0 = w.bodies[0]
    b1 = w.bodies[1]
    print(b0.vy)
    print(b1.x)
    print(mass(w))
}
"#;

    #[test]
    fn empty_array_struct_field_widens_to_struct_array_and_unboxes() {
        let (chunk, interner, _) = compile_chunk(STRUCT_ARRAY_WORLD, true);
        let c = emit_c(&chunk, &interner, "arrstruct");
        assert!(
            !c.contains("boxed fallback:"),
            "struct-array world must unbox:\n{}",
            boxed_notes(&c)
        );
        assert!(!c.contains("SuperVal locals["), "no boxed frame expected");
        assert!(
            c.contains("sup_grow(") || c.contains("sup_push_copy("),
            "growable storage"
        );
        let world = c.find("/* World */").expect("World typedef");
        let world = &c[world..];
        let world = &world[..world.find('}').unwrap()];
        assert!(
            world.contains(" *bodies;") && world.contains("int64_t bodies__n;"),
            "{world}"
        );
        if let Some((_, out)) = build_and_run(STRUCT_ARRAY_WORLD) {
            // Bodies 0 and 2 fall (m > 0); body 0/1 get the pair impulse each step.
            assert_eq!(out, "0\n8\n3\n-16\n5\n5\n", "{out}");
        }
    }

    #[test]
    fn if_valued_struct_fields_keep_constant_keys_and_unbox() {
        let src = r#"
M = { status: i64 = 0, rid: i64 = -1, pid: i64 = 0, bad: bool = false }
pick(rid: i64, pid: i64, bad: bool) : M {
    if rid < 0 { return M.{status: if pid > 5 { 405 } else { 404 }} }
    M.{status: 0, rid, pid: if bad || pid < 0 { 0 } else { pid }, bad}
}
main() {
    a = pick(-1, 9, false)
    b = pick(-1, 1, false)
    c = pick(3, 7, false)
    d = pick(3, 7, true)
    print(a.status + b.status)
    print(c.rid * 100 + c.pid)
    print(d.pid)
    print(d.bad)
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "if_struct_keys");
        assert!(!c.contains("boxed fallback:"), "{}", boxed_notes(&c));
        if let Some((_, out)) = build_and_run(src) {
            assert_eq!(out, "809\n307\n0\ntrue\n");
        }
    }

    #[test]
    fn struct_array_literal_and_iteration_match_vm() {
        let src = r#"
P = { x: i64, y: i64 }
main() {
    ps = [P.{x: 1, y: 2}, P.{x: 3, y: 4}]
    ps[1] = P.{x: 30, y: 40}
    acc = 0
    for ps { acc += it.x * 10 + it.y }
    q = []
    for 0..3 { q = host.sys_arr_push(q, P.{x: it, y: it * it}) }
    for q { acc += it.y }
    print(acc)
    print(host.sys_arr_len(q))
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "arrstruct_lit");
        assert!(!c.contains("boxed fallback:"), "{}", boxed_notes(&c));
        if let Some((_, out)) = build_and_run(src) {
            assert_eq!(out, "357\n3\n");
        }
    }

    #[test]
    fn growable_nested_digest_arrays_use_sup_ai() {
        // `level = []; level = push(level, [i; 2])` is ArrAI — the sha256 merkle shape.
        let src = r#"
main() {
    level = []
    for 0..4 {
        dig = [0; 2]
        dig[0] = it
        dig[1] = it * 10
        level = host.sys_arr_push(level, dig)
    }
    d = level[2]
    print(d[0])
    print(d[1])
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "arrai");
        assert!(!c.contains("boxed fallback:"), "ArrAI push must unbox");
        assert!(c.contains("sup_ai_t"), "nested arrays lower to sup_ai_t");
        assert!(c.contains("sup_grow("), "expected growable ArrAI storage");
        if let Some((_, out)) = build_and_run(src) {
            assert_eq!(out, "2\n20\n");
        }
    }

    #[test]
    fn unit_variant_patterns_on_integer_tags_stay_unboxed() {
        let src = r#"
Kind = {
    Var
    Con
    Arrow
}
classify(kx: i64, ky: i64) : i64 {
    when (kx, ky) {
        (Kind.Var, Kind.Var) => { return 1 }
        (Kind.Var, _) => { return 1 }
        (_, Kind.Var) => { return 2 }
        (Kind.Con, Kind.Con) => { return 3 }
        (Kind.Arrow, Kind.Arrow) => { return 4 }
        else => { return 0 }
    }
}
main() {
    s = 0
    for a in 0..3 {
        for b in 0..3 { s = s * 5 + classify(a, b) }
    }
    print(s)
}
"#;
        let vm = vm_output(src);
        assert_eq!(vm, "492554\n");
        let Some((c, c_out)) = build_and_run(src) else {
            return;
        };
        assert!(
            !c.contains("boxed fallback:"),
            "integer tag dispatch must unbox:\n{c}"
        );
        assert_eq!(c_out, vm);
    }

    #[test]
    fn for_loops_walk_nested_arrays_row_by_row() {
        let src = r#"
count(rows) : i64 {
    n = 0
    for rows { n += 1 }
    n
}
main() {
    ints = []
    floats = []
    for 0..4 {
        ints = host.sys_arr_push(ints, [it, it * 10, 7])
        floats = host.sys_arr_push(floats, [it * 0.5])
    }
    s, w = 0, 0
    for ints { s += it[1] + host.sys_arr_len(it) }
    for r in floats { w += r[0] * 4.0 }
    print("{count(ints)} {count(floats)} {s} {w}")
}
"#;
        let vm = vm_output(src);
        assert_eq!(vm, "4 4 72 12\n");
        let Some((c, c_out)) = build_and_run(src) else {
            return;
        };
        assert!(
            !c.contains("boxed fallback:"),
            "nested array loops must unbox:\n{c}"
        );
        assert_eq!(c_out, vm);
    }

    #[test]
    fn array_slices_copy_a_clamped_range_and_stay_unboxed() {
        let src = r#"
main() {
    xs = [10, 20, 30, 40, 50]
    fs = [0.5, 1.5, 2.5]
    ss = ["hdr", "a", "b", "c"]
    mid = xs[1..4]
    mid[0] = 99
    tail = xs[3..100]
    empty = xs[4..2]
    neg = xs[-1..2]
    t = 0
    for s in ss[1..host.sys_arr_len(ss)] { t += s.len }
    w = 0.0
    for fs[1..3] { w += it }
    print("{xs[1]} {mid[0]} {mid[2]} {host.sys_arr_len(mid)} {host.sys_arr_len(tail)} {tail[1]}")
    print("{host.sys_arr_len(empty)} {host.sys_arr_len(neg)} {t} {w}")
}
"#;
        let vm = vm_output(src);
        assert_eq!(vm, "20 99 40 3 2 50\n0 2 3 4\n");
        let Some((c, c_out)) = build_and_run(src) else {
            return;
        };
        assert!(
            !c.contains("boxed fallback:"),
            "array slices must unbox:\n{c}"
        );
        assert_eq!(c_out, vm);
    }

    #[test]
    fn array_literals_of_arrays_unbox_as_nested_rows() {
        let src = r#"
concat(parts) {
    out = []
    for parts {
        row = it
        for 0..host.sys_arr_len(row) { out = host.sys_arr_push(out, row[it]) }
    }
    out
}
main() {
    a, b = [1, 2, 3], [40, 50]
    ab = concat([a, b, [6]])
    fs = [[0.5, 1.0], [2.0]]
    w = 0.0
    for fs { for it { w += it } }
    print("{host.sys_arr_len(ab)} {ab[0]} {ab[3]} {ab[5]} {w} {fs[1][0]}")
}
"#;
        let vm = vm_output(src);
        assert_eq!(vm, "6 1 40 6 3.5 2\n");
        let Some((c, c_out)) = build_and_run(src) else {
            return;
        };
        assert!(
            !c.contains("boxed fallback:"),
            "array-of-array literals must unbox:\n{c}"
        );
        assert_eq!(c_out, vm);
    }

    #[test]
    fn growable_f64_row_arrays_unbox_through_calls() {
        let src = r#"
Hit = {
    index: i64 = 0
    score: f64 = 0.0
}
dot(a, b) : f64 {
    s = 0.0
    for 0..host.sys_arr_len(a) { s += a[it] * b[it] }
    s
}
best(query, rows) {
    hits = []
    for 0..host.sys_arr_len(rows) { hits = host.sys_arr_push(hits, Hit.{index: it, score: dot(query, rows[it])}) }
    hits
}
main() {
    rows = []
    for 0..3 {
        r = [it * 1.5, 2.0 - it]
        rows = host.sys_arr_push(rows, r)
    }
    print("{host.sys_arr_len(rows)} {rows[2][0]}")
    for best([2.0, 1.0], rows) { print("{it.index} {it.score}") }
}
"#;
        let vm = vm_output(src);
        assert_eq!(vm, "3 3\n0 2\n1 4\n2 6\n");
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "arraf");
        assert!(
            !c.contains("boxed fallback:"),
            "f64 row arrays must unbox:\n{c}"
        );
        assert!(c.contains("sup_af_t"), "f64 rows lower to sup_af_t");
        if let Some((_, out)) = build_and_run(src) {
            assert_eq!(out, vm);
        }
    }

    #[test]
    fn at_array_param_is_restrict_pointer_with_direct_indexing() {
        let src = r#"
fill(@a, n: i64) {
    for 0..n { a[it] = it * 3 }
}
main() {
    xs = [0; 16]
    fill(@xs, 16)
    print(xs[5])
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "at");
        assert!(c.contains("int64_t *restrict l0_ai"), "{c}");
        let body = &c[c.find("static void super_u_fill_").unwrap()..];
        let body = &body[..body.find("\n}\n").unwrap()];
        assert!(
            !body.contains("super_host"),
            "no host array shim in loop body"
        );
        assert!(
            !body.contains("super_index_"),
            "no boxed indexing in loop body"
        );
        if let Some((_, out)) = build_and_run(src) {
            assert_eq!(out.trim(), "15");
        }
    }

    #[test]
    fn non_escaping_fixed_array_becomes_c_stack_array() {
        let src = r#"
main() {
    t = [0.0; 32]
    for 0..32 { t[it] = it * 0.5 }
    print(t[31])
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "stk");
        assert!(
            c.contains("double v[32]; }") && c.contains("_buf_mem"),
            "{c}"
        );
        if let Some((_, out)) = build_and_run(src) {
            assert_eq!(out.trim(), "15.5");
        }
    }

    #[test]
    fn returned_array_is_heap_allocated_not_stack() {
        let src = r#"
make(n: i64) {
    a = [0; 8]
    for 0..n { a[it] = it * it }
    return a
}
main() {
    r = make(6)
    print(r[5])
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "ret");
        let body = c
            .split("\n}\n")
            .find(|f| {
                f.lines()
                    .any(|l| l.contains("super_u_make_") && l.ends_with(") {"))
            })
            .expect("make is emitted unboxed");
        assert!(
            !body.contains("_buf["),
            "escaping arrays never live in a C stack buffer"
        );
        assert!(
            body.contains("sup_zeroed("),
            "escaping arrays live on the heap"
        );
        if let Some((_, out)) = build_and_run(src) {
            assert_eq!(out.trim(), "25");
        }
    }

    #[test]
    fn at_scalar_param_is_restrict_out_pointer() {
        let src = r#"
bump(@n: i64, by: i64) { n += by }
main() {
    k = 5
    bump(@k, 3)
    bump(@k, 4)
    print(k)
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "sc");
        assert!(c.contains("int64_t *restrict m0"), "{c}");
        if let Some((_, out)) = build_and_run(src) {
            assert_eq!(out.trim(), "12");
        }
    }

    /// Value structs lower to typed C structs (`sup_s{id}_t`) on the unboxed path.
    /// Regression: `MakeStruct`/`GetField`/`SetField` used to be silently dropped on the boxed
    /// path, collapsing the roguelike benchmark (VM 37511 vs C23 35), and later forced every
    /// struct-touching function onto the boxed `SuperVal` fallback.
    const STRUCT_PROGRAM: &str = r#"
+Room = {
    x: i64 = 0
    y: i64 = 0
    w: i64 = 0
    h: i64 = 0
}
area(r: Room) : i64 => r.w * r.h
touch(a: Room, b: Room) : bool {
    a.x <= b.x + b.w + 1 && b.x <= a.x + a.w + 1 && a.y <= b.y + b.h + 1 && b.y <= a.y + a.h + 1
}
grow(@grid, r: Room) {
    for yy in r.y..(r.y + r.h) {
        for xx in r.x..(r.x + r.w) { grid[yy * 8 + xx] = 1 }
    }
}
main() {
    grid = [0; 64]
    xs = [1, 5, 0, 0]
    a = Room{x: 1, y: 1, w: 3, h: 2}
    b = Room{x: xs[1], y: 1, w: 2, h: 2}
    print(area(a))
    print(touch(a, b))
    c = a
    c.w = 9
    print(a.w)
    print(c.w)
    c.h += 1
    print(c.h)
    grow(@grid, a)
    s = 0
    for i in 0..64 { s += grid[i] }
    print(s)
    far = Room{x: 40, y: 40, w: 1, h: 1}
    print(touch(a, far))
}
"#;

    /// Every listed function has an unboxed instance and nothing fell back to `SuperVal`.
    fn assert_fully_unboxed(c: &str, fns: &[&str]) {
        let notes: Vec<&str> = c.lines().filter(|l| l.contains("boxed fallback")).collect();
        assert!(
            notes.is_empty(),
            "unexpected boxed fallback:\n{}",
            notes.join("\n")
        );
        assert!(!c.contains("SuperVal locals["), "boxed frame emitted");
        assert!(
            !c.contains("(SuperVal *restrict args, int nargs);"),
            "a function stayed on the boxed path"
        );
        for f in fns {
            assert!(
                c.contains(&format!("super_u_{f}_")),
                "no unboxed `{f}` instance"
            );
        }
    }

    #[test]
    fn struct_program_emits_no_boxed_fallback() {
        let (chunk, interner, _) = compile_chunk(STRUCT_PROGRAM, true);
        let c = emit_c(&chunk, &interner, "rooms");
        assert_fully_unboxed(&c, &["area", "touch", "grow", "main"]);
        assert!(c.contains("typedef struct sup_s0_t { /* Room */"), "{c}");
        // `c.w = 9` / `c.h += 1` update the local in place; `c = a` is a C struct copy.
        assert!(c.contains(".w = 9LL;"), "{c}");
        assert!(c.contains(".h = ("), "{c}");
    }

    const PHYSICS_PROGRAM: &str = r#"
+Vec2 = {
    x: f64 = 0.0
    y: f64 = 0.0
    len2(self) : f64 => self.x * self.x + self.y * self.y
}
+Body = {
    pos: Vec2
    vel: Vec2
    inv_mass: f64 = 1.0
    hits: i64 = 0
    integrate(@self, dt: f64) {
        self.pos = Vec2.{x: self.pos.x + self.vel.x * dt, y: self.pos.y + self.vel.y * dt}
    }
}
+Grid = {
    w: i64 = 0
    cells: _
}
step(@b: Body, dt: f64, g: f64) {
    b.vel = Vec2.{x: b.vel.x, y: b.vel.y - g * dt}
    @b.integrate(dt)
    if b.pos.y < 0.0 {
        b.hits += 1
        b.vel = Vec2.{x: b.vel.x, y: 0.0 - b.vel.y * 0.5}
    }
}
energy(b: Body) : f64 => 0.5 * b.vel.len2() / b.inv_mass
launch(x: f64, y: f64) : Body => Body.{pos: Vec2.{x: x, y: y}, vel: Vec2.{x: 1.0, y: 0.0}, inv_mass: 0.5}
total(g: Grid) : i64 {
    s = 0
    for g.cells { s += it }
    s * g.w
}
main() {
    b = launch(0.0, 10.0)
    for 0..200 { step(@b, 0.05, 9.81) }
    print(b.hits)
    print(b.pos.x > 9.999 && b.pos.x < 10.001)
    e = energy(b)
    print(e > 1.0267 && e < 1.0268)
    c = b
    c.inv_mass = 2.0
    c.pos.x = 99.0
    print(b.inv_mass == 0.5)
    print(c.inv_mass == 2.0)
    print(c.pos.x < 11.0)
    g = Grid{w: 2, cells: [1, 2, 3]}
    print(total(g))
}
"#;

    #[test]
    fn physics_body_structs_stay_unboxed() {
        let (chunk, interner, _) = compile_chunk(PHYSICS_PROGRAM, true);
        let c = emit_c(&chunk, &interner, "physics");
        assert_fully_unboxed(
            &c,
            &[
                "step",
                "Body_integrate",
                "energy",
                "Vec2_len2",
                "launch",
                "total",
                "main",
            ],
        );
        // `@` struct params are restrict out-pointers; nested fields are `.a.b` paths.
        assert!(c.contains("*restrict m0"), "{c}");
        assert!(c.contains(".vel.y"), "{c}");
        // Array fields carry their length member.
        assert!(c.contains("int64_t cells__n;"), "{c}");
    }

    #[test]
    fn physics_body_structs_match_vm_in_c23() {
        let vm = vm_output(PHYSICS_PROGRAM);
        // `c` is a value copy; mutating its nested field does not change `b`.
        assert_eq!(vm, "172\ntrue\ntrue\ntrue\ntrue\nfalse\n12\n");
        let Some((_, out)) = build_and_run(PHYSICS_PROGRAM) else {
            return;
        };
        assert_eq!(out, vm);
    }

    #[test]
    fn struct_programs_match_vm_in_c23() {
        let Some((c, out)) = build_and_run(STRUCT_PROGRAM) else {
            return;
        };
        assert!(
            !c.contains("— skip"),
            "emitter must never skip ops silently"
        );
        // Expected lines were verified against `super run` (the full-host VM).
        assert_eq!(out.trim(), "6\ntrue\n3\n9\n3\n6\nfalse", "C23 output\n{c}");
        let spawned = std::process::Command::new("cc")
            .args([
                "-fsyntax-only",
                &format!("-std={}", crate::target::driver("cc").c23),
                "-Wall",
                "-Werror=unused-label",
                "-Werror=unused-variable",
                // Clang counts constants among the variables.
                "-Wno-unused-const-variable",
            ])
            .arg("-x")
            .arg("c")
            .arg("-")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn();
        if let Ok(mut child) = spawned {
            use std::io::Write;
            // A compiler that refuses an option ends before it has read everything.
            let _ = child.stdin.take().unwrap().write_all(c.as_bytes());
            let done = child.wait_with_output().unwrap();
            assert!(
                done.status.success(),
                "boxed C still has unused labels or locals:\n{}",
                String::from_utf8_lossy(&done.stderr)
            );
        }
    }

    #[test]
    fn fail_or_err_and_process_args_match_the_vm() {
        let src = r#"
read(path: str) : str! {
    ensure path != "" else { fail "empty" }
    "ok"
}
main() {
    print(read("cfg") or err { "bad {err}" })
    print(read("") or err { "bad {err}" })
    print(read("") or "fallback")
    print(read("cfg") or "fallback")
}
"#;
        let vm = vm_output(src);
        assert_eq!(vm, "ok\nbad empty\nfallback\nok\n");
        let Some((c, out)) = build_and_run(src) else {
            return;
        };
        assert_eq!(out, vm, "{c}");
        assert!(
            !c.contains("stack[sp++] = SUPER_NULL; /* fail */"),
            "fail must stay an error value"
        );
        assert!(c.contains("SUPER_TAG_ERR"), "{c}");
        assert!(HOST_NUMBERS.numbers.contains_key("sys_args"));
    }

    /// Boxed string indexing/slicing must follow the VM: scalar-based, `""` past the end.
    #[test]
    fn boxed_string_index_and_slice_match_vm_in_c23() {
        let src = r#"
+Tag = {
    name: str = ""
}
probe(t: Tag, n: i64) : str {
    s = t.name
    s[1..n] + "|" + s[0] + "|" + s[50] + "|" + s[3..1] + "|"
}
main() {
    print(probe(Tag{name: "hello"}, 4))
    xs = [10, 20, 30, 40]
    ys = xs[1..3]
    print(ys[0] + ys[1])
}
"#;
        let Some((c, out)) = build_and_run(src) else {
            return;
        };
        assert!(!c.contains("— skip"));
        assert_eq!(out.trim(), "ell|h|||\n50", "C23 output\n{c}");
    }

    #[test]
    fn unboxed_output_matches_vm_for_mixed_programs() {
        let src = r#"
+LIMIT = 10
+SCALE = 2.5
collatz(n: i64) : i64 {
    steps = 0
    x = n
    for 0..1000 {
        if x == 1 { break }
        if x % 2 == 0 { x = x / 2 } else { x = 3 * x + 1 }
        steps += 1
    }
    return steps
}
greet(name: str, n: i64) : str => "hi {name} #{n}"
sq(x: f64)  => x * x
main() {
    print(collatz(27))
    print(greet("bob", LIMIT))
    print(sq(SCALE))
    t = 0
    for i in 0..4 {
        for j in 0..3 { t += i * j }
    }
    print(t)
    m = 0
    for 0..50 { if it % 7 == 0 { m += 1 } }
    print(m)
    print(10 / 3)
    print(10.0 / 4.0)
    print(7 % 4)
    print(1 < 2 && 2 < 3)
}
"#;
        if let Some((c, out)) = build_and_run(src) {
            assert!(!c.contains("SuperVal lo["), "{c}");
            assert_eq!(out, vm_output(src));
        }
    }

    #[test]
    fn lazy_stack_values_survive_nested_call_results_and_joins() {
        // Three call results summed (stack temporaries must never be clobbered), an int→float
        // join at an `if` merge, string equality/concat, `continue`, unary and bit ops.
        let src = r#"
id3(x: i64)  => x + 1
pick(flag: bool) {
    v = 1
    if flag { v = 2.5 }
    return v
}
cmpstr(a: str, b: str) : bool => a == b
tri(n: i64) : i64 {
    t = 0
    i = 0
    for 0..n {
        t += id3(i) + id3(i + 1) + id3(i + 2)
        i += 1
    }
    return t
}
neg_loop() : f64 {
    x = 0
    for 0..4 { x = x + 0.5 }
    return x
}
main() {
    print(tri(5))
    print(pick(true))
    print(pick(false))
    print(cmpstr("a", "a"))
    print(cmpstr("a", "b"))
    print(neg_loop())
    s = ""
    for 0..3 { s = s + "x" }
    print(s)
    total = 0
    for i in 0..5 {
        if i == 3 { continue }
        total += i
    }
    print(total)
    print(-(3 - 5))
    print(1 << 10)
    print(0xFF & 15)
}
"#;
        if let Some((c, out)) = build_and_run(src) {
            assert!(!c.contains("SuperVal lo["), "{c}");
            assert_eq!(out, vm_output(src));
        }
    }

    #[test]
    fn heterogeneous_code_keeps_boxed_superval_path() {
        // A loop that changes a list in a map takes the general code, which must stay correct.
        let src = r#"
main() {
    rows = {"a": [1, 2], "b": [3]}
    for @rows["a"] { it += 1 }
    print(rows)
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "dyn");
        assert!(
            c.contains("boxed fallback"),
            "fallback reason is documented:\n{c}"
        );
        assert!(
            c.contains("SuperVal lo["),
            "dynamic code keeps the boxed frame"
        );
    }

    #[test]
    fn emitter_has_no_benchmark_fingerprint_templates() {
        let src = include_str!("c_emit.rs");
        let unboxed = include_str!("c_emit/unboxed.rs");
        for needle in [
            "fn try_emit_",
            "mandelbrot row par",
            "softening",
            "saxpy",
            "super_sha256_",
            "\"sha2_256\"",
        ] {
            let in_main = src
                .split("#[cfg(test)]")
                .next()
                .unwrap_or("")
                .contains(needle);
            assert!(
                !in_main,
                "fingerprint `{needle}` must not return to c_emit.rs"
            );
            assert!(
                !unboxed
                    .split("#[cfg(test)]")
                    .next()
                    .unwrap_or("")
                    .contains(needle),
                "fingerprint `{needle}` must not appear in unboxed.rs"
            );
        }
    }

    #[test]
    fn emit_c_emits_struct_layout_and_int_lut() {
        let src = r#"
+Pos = { x: f64, y: f64 }
+TABLE = [1, 2, 3]
"#;
        let file = SourceFile::new("t.sr", src);
        let result = analyze(&file);
        assert!(
            !result.diagnostics.has_errors(),
            "{:?}",
            result.diagnostics.iter().collect::<Vec<_>>()
        );
        let chunk = crate::bytecode::Chunk {
            ops: vec![Op::Halt],
            consts: vec![Value::Array(vec![Value::Int(1), Value::Int(2)].into())],
            functions: vec![],
            tests: vec![],
            opt_notes: vec![],
            mut_writebacks: vec![],
            escape_birth: vec![],
            ..Default::default()
        };
        let c = emit_c_module(
            &chunk,
            &result.interner,
            "t",
            EmitCOptions {
                typed: Some(&result.typed),
                module: Some(&result.module),
                omit_main: false,
                release: false,
                ..Default::default()
            },
        );
        assert!(c.contains("typedef struct SuperPos"));
        assert!(c.contains("double x"));
        assert!(c.contains("SUPER_LUT_0[]"));
    }

    #[test]
    fn emit_c_omit_main_for_shared() {
        let (chunk, interner, module) = compile_chunk("main() { return 0 }", false);
        let c = emit_c_module(
            &chunk,
            &interner,
            "t",
            EmitCOptions {
                typed: None,
                module: Some(&module),
                omit_main: true,
                release: false,
                ..Default::default()
            },
        );
        assert!(!c.contains("int main(void)"));
        assert!(c.contains("super_module_main"));
    }

    #[test]
    fn write_and_maybe_compile_c23_flags() {
        assert_eq!(CCompileOptions::default().std, "c23");
        let src = r#"
main() { print(42) }
"#;
        let file = SourceFile::new("t.sr", src);
        let mut result = analyze(&file);
        let meta = crate::optimize_module(&mut result.module, &result.typed, &mut result.interner);
        let chunk = Compiler::new(&mut result.interner, &result.typed, false)
            .with_opt_meta(meta)
            .compile(&result.module);
        let source = emit_c(&chunk, &result.interner, "t");
        let dir = std::env::temp_dir().join(format!("super_c_emit_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let c_path = dir.join("t.c");
        let bin_path = dir.join("t.out");
        let opts = CCompileOptions {
            out_bin: Some(&bin_path),
            opt: CodegenOpt::O3,
            std: "c23",
            ..CCompileOptions::default()
        };
        let out = write_and_maybe_compile_with(&source, &c_path, true, &opts)
            .expect("cc should compile trivial main");
        assert_eq!(out.as_deref(), Some(bin_path.as_path()));
        assert!(bin_path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn default_shared_name_uses_so_on_linux() {
        let p = std::path::PathBuf::from("/tmp/foo.c");
        let sh = default_shared_name(&p);
        assert_eq!(sh.extension().and_then(|e| e.to_str()), Some("so"));
    }

    #[test]
    fn profiles_match_cargo_and_gcc_defaults() {
        let dev = resolve_profile(ProfileOverrides {
            debug: true,
            ..ProfileOverrides::default()
        })
        .unwrap();
        assert_eq!(dev.profile, BuildProfile::Dev);
        assert_eq!(dev.opt, CodegenOpt::O0);
        assert!(!dev.strip_tests);
        assert!(dev.debug_info);
        assert!(dev.summary().contains("-O0"));
        assert!(dev.summary().contains("-g"));

        let release = resolve_profile(ProfileOverrides {
            release: true,
            ..ProfileOverrides::default()
        })
        .unwrap();
        assert_eq!(release.opt, CodegenOpt::O3);
        assert_eq!(release.lto, LtoMode::Fat);
        assert!(release.strip && release.strip_tests && release.max_speed && !release.fast_math);
        assert!(
            release.linking == Linking::Fitting,
            "release defaults to dynamic CRT on glibc (use --static / musl for static)"
        );
        assert_eq!(release.target_cpu.as_deref(), Some("native"));
        assert!(release.summary().contains("-funroll-loops"));
        assert!(release.summary().contains("-flto"));
        assert!(
            !release.summary().contains("-static"),
            "release summary must not imply -static by default"
        );

        let test_profile = resolve_profile(ProfileOverrides {
            profile: Some("test"),
            ..ProfileOverrides::default()
        })
        .unwrap();
        assert_eq!(test_profile.profile, BuildProfile::Test);
        assert_eq!(test_profile.opt, CodegenOpt::O2);
        assert!(test_profile.debug_info);
        assert!(!test_profile.strip_tests);
        assert!(!test_profile.fast_math);
        assert!(!test_profile.max_speed);
        assert_eq!(test_profile.lto, LtoMode::Off);
        assert_eq!(test_profile.target_cpu.as_deref(), Some("native"));

        let fast = resolve_profile(ProfileOverrides {
            profile: Some("fast"),
            ..ProfileOverrides::default()
        })
        .unwrap();
        assert_eq!(fast.opt, release.opt);
        assert_eq!(fast.lto, release.lto);
        assert_eq!(fast.max_speed, release.max_speed);

        let size = resolve_profile(ProfileOverrides {
            profile: Some("size"),
            opt: Some("z"),
            ..ProfileOverrides::default()
        })
        .unwrap();
        assert_eq!(size.opt, CodegenOpt::Oz);
        assert!(size.gc_sections);
        assert_eq!(size.lto, LtoMode::Fat);

        let err = resolve_profile(ProfileOverrides {
            release: true,
            debug: true,
            ..ProfileOverrides::default()
        });
        assert!(err.is_err());
    }

    #[test]
    fn windows_gnu_cc_args_link_winsock_and_winpthread() {
        let win = crate::target::CompileTarget::parse("x86_64-pc-windows-gnu").unwrap();
        let profile = resolve_profile(ProfileOverrides {
            release: true,
            ..ProfileOverrides::default()
        })
        .unwrap();
        let args = profile
            .compile_options_for(Some("clang"), None, "c23", false, Some(&win))
            .cc_args(Path::new("a.c"), Path::new("a.exe"));
        for need in [
            "-lws2_32",
            "-lwinpthread",
            "-luser32",
            "-lgdi32",
            "-lcomctl32",
        ] {
            assert!(
                args.iter().any(|arg| arg == need),
                "missing {need} in {args:?}"
            );
        }
        // Its AVX moves must not ask for more than the 16 bytes that the stack is aligned to.
        let unaligned = "-Wa,-muse-unaligned-vector-move";
        let gcc = profile
            .compile_options_for(
                Some("x86_64-w64-mingw32-gcc"),
                None,
                "c23",
                false,
                Some(&win),
            )
            .cc_args(Path::new("a.c"), Path::new("a.exe"));
        assert!(!args.iter().any(|arg| arg == unaligned));
        assert!(gcc.iter().any(|arg| arg == unaligned), "{gcc:?}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn size_profile_cc_args_request_gc_and_lto() {
        let profile = resolve_profile(ProfileOverrides {
            profile: Some("size"),
            ..ProfileOverrides::default()
        })
        .unwrap();
        let opts = profile.compile_options(None, None, "c23", false);
        let args = opts.cc_args(Path::new("a.c"), Path::new("a"));
        assert!(args.iter().any(|arg| arg == "-Os"));
        assert!(args.iter().any(|arg| arg.starts_with("-flto")), "{args:?}");
        let peak = resolve_profile(ProfileOverrides {
            release: true,
            ..ProfileOverrides::default()
        })
        .unwrap();
        let gcc = peak
            .compile_options(Some("gcc"), None, "c23", false)
            .cc_args(Path::new("a.c"), Path::new("a"));
        assert!(
            gcc.iter().any(|arg| arg == "-flto=auto"),
            "gcc fat LTO should be parallel: {gcc:?}"
        );
        assert!(gcc.iter().any(|arg| arg == "-funroll-loops"));
        assert!(gcc.iter().any(|arg| arg == "-fno-plt"));
        assert!(gcc.iter().any(|arg| arg == "-fno-semantic-interposition"));
        assert!(gcc.iter().any(|arg| arg == "-fomit-frame-pointer"));
        assert!(
            !gcc.iter().any(|arg| arg == "-static"),
            "release Linux GNU AOT must not default to -static: {gcc:?}"
        );
        let clang = peak
            .compile_options(Some("clang"), None, "c23", false)
            .cc_args(Path::new("a.c"), Path::new("a"));
        assert!(clang.iter().any(|arg| arg == "-flto=full"));
        let zig = peak
            .compile_options(Some("zig"), None, "c23", false)
            .cc_args(Path::new("a.c"), Path::new("a"));
        assert!(
            zig.iter().any(|arg| arg == "-flto=full"),
            "zig cc fat LTO must use clang spelling: {zig:?}"
        );
        assert!(!zig.iter().any(|arg| arg == "-fno-semantic-interposition"));
        assert!(args.iter().any(|arg| arg == "-ffunction-sections"));
        assert!(args.iter().any(|arg| arg == "-Wl,--gc-sections"));
        assert!(args.iter().any(|arg| arg == "-s"));
        assert!(
            !args.iter().any(|arg| arg == "-static"),
            "size profile must not default to -static: {args:?}"
        );
        assert!(!args.iter().any(|arg| arg.starts_with("-march=")));
        assert!(!args.iter().any(|arg| arg == "-ffast-math"));
        let static_rel = resolve_profile(ProfileOverrides {
            release: true,
            static_link: Some(true),
            ..ProfileOverrides::default()
        })
        .unwrap();
        let static_opts = static_rel.compile_options(None, None, "c23", false);
        let static_args = static_opts.cc_args(Path::new("a.c"), Path::new("a"));
        assert!(
            static_args.iter().any(|arg| arg == "-static"),
            "--static must request -static on sequential Linux AOT: {static_args:?}"
        );
        let dyn_rel = resolve_profile(ProfileOverrides {
            release: true,
            static_link: Some(false),
            ..ProfileOverrides::default()
        })
        .unwrap();
        let dyn_args = dyn_rel
            .compile_options(None, None, "c23", false)
            .cc_args(Path::new("a.c"), Path::new("a"));
        assert!(
            !dyn_args.iter().any(|arg| arg == "-static"),
            "--no-static must suppress -static: {dyn_args:?}"
        );
    }

    #[test]
    fn await_spawn_same_line_emits_contiguous_parent_and_runs() {
        let src = r#"
fetch(id: i64) : i64 => id + 1
main() {
    scope {
        u = await spawn fetch(3)
        print(u)
    }
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let main = chunk
            .functions
            .iter()
            .position(|f| interner.resolve(f.name) == "main")
            .expect("main");
        let spawn = chunk
            .functions
            .iter()
            .position(|f| interner.resolve(f.name).starts_with("__spawn_"))
            .expect("spawn thunk");
        let main_entry = chunk.functions[main].entry as usize;
        let spawn_entry = chunk.functions[spawn].entry as usize;
        assert!(
            spawn_entry > main_entry,
            "spawn thunk must be out-of-line after parent entry"
        );
        // Parent body must not be cut at the thunk entry (old bug: goto L_after with no label).
        let c = emit_c(&chunk, &interner, "await_spawn");
        assert!(
            !c.contains("goto L_") || c.matches("L_").count() > 1,
            "expected labeled boxed body or unboxed lowering:\n{c}"
        );
        // Syntax-check / run through C when a compiler is present.
        let Some((c_src, out)) = build_and_run(src) else {
            return;
        };
        assert!(
            !c_src.contains("super_unsupported(\"Spawn\")")
                && !c_src.contains("super_unsupported(\"Await\")"),
            "Spawn/Await must lower sequentially:\n{c_src}"
        );
        assert_eq!(out.trim(), "4");
        assert_eq!(vm_output(src).trim(), "4");
    }

    #[test]
    fn spawn_then_await_handle_matches_await_spawn() {
        let sep = r#"
fetch(id: i64) : i64 => id * 2
main() {
    scope {
        t = spawn fetch(7)
        u = await t
        print(u)
    }
}
"#;
        let same = r#"
fetch(id: i64) : i64 => id * 2
main() {
    scope {
        u = await spawn fetch(7)
        print(u)
    }
}
"#;
        assert_eq!(vm_output(sep).trim(), "14");
        assert_eq!(vm_output(same).trim(), "14");
        if let (Some((_, a)), Some((_, b))) = (build_and_run(sep), build_and_run(same)) {
            assert_eq!(a.trim(), "14");
            assert_eq!(b.trim(), "14");
        }
    }

    /// Function names the unboxer left on the boxed path.
    fn boxed_fns(c: &str) -> Vec<String> {
        c.lines()
            .filter_map(|l| l.split("boxed fallback: ").nth(1))
            .filter_map(|r| r.split(" — ").next())
            .map(str::to_string)
            .collect()
    }

    /// Emit, compile and run `src`; the AOT output must equal the VM output.
    fn assert_aot_matches_vm(src: &str) -> String {
        let vm = vm_output(src);
        if let Some((_, out)) = build_and_run(src) {
            assert_eq!(
                out.trim_end(),
                vm.trim_end(),
                "AOT output diverged from the VM"
            );
        }
        vm
    }

    const OPTIONALS_AND_ERRORS: &str = r#"
find(xs: _, k: i64) : i64? {
    for xs { if it == k { return index } }
    none
}
parse_port(s: str) : i64! {
    ensure s != "" else { fail "empty" }
    8080
}
deep(s: str) : i64! {
    p = parse_port(s) or err { fail "deep: {err}" }
    p + 1
}
main() {
    xs = [5, 7, 9]
    print(find(xs, 7) or -1)
    print(find(xs, 4) or -1)
    print(parse_port("x") or 3000)
    print(parse_port("") or 3000)
    m = parse_port("") or err {
        print("Failed: {err}")
        0
    }
    print(m)
    d = deep("") or err {
        print(err)
        -2
    }
    print(d)
    print(deep("y") or 0)
    total = 0
    for 0..10 { total += find(xs, it) or 100 }
    print(total)
}
"#;

    #[test]
    fn optional_and_fallible_calls_unbox_is_absent_or_and_fail() {
        let (chunk, interner, _) = compile_chunk(OPTIONALS_AND_ERRORS, true);
        let c = emit_c(&chunk, &interner, "opt_err");
        assert!(
            boxed_fns(&c).is_empty(),
            "everything must unbox:\n{}",
            boxed_notes(&c)
        );
        assert!(
            c.contains("sup_err_msg = sup_none_msg"),
            "`none` returns set the status"
        );
        assert!(
            c.contains("sup_err_msg = nullptr"),
            "callers reset the status after a call"
        );
        let vm = assert_aot_matches_vm(OPTIONALS_AND_ERRORS);
        assert_eq!(
            vm,
            "1\n-1\n8080\n3000\nFailed: empty\n0\ndeep: empty\n-2\n8081\n703\n"
        );
    }

    #[test]
    fn is_absent_on_known_scalar_is_a_constant_probe() {
        // `or` on a value that can never be absent folds away: no status variable, no boxing.
        let src = r#"
either[T](x: T, y: T) : T => x or y
main() {
    x = 4
    y = either(x, 9)
    s = either("hi", "no")
    print(y + 1)
    print(s)
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "probe");
        assert!(boxed_fns(&c).is_empty(), "{}", boxed_notes(&c));
        assert!(!c.contains("sup_err_msg = sup_none_msg"));
        assert_eq!(assert_aot_matches_vm(src), "5\nhi\n");
    }

    const FRAME_ACROSS_BOXED_CALLS: &str = r#"
Col = {
    name: str
    vals: _ = []
    nulls: _ = []
    push(@self, v: i64) {
        self.vals = host.sys_arr_push(self.vals, v)
        self.nulls = host.sys_arr_push(self.nulls, v < 0)
    }
    acc(self) : i64 {
        s = 0
        for self.vals { s += it }
        s
    }
}
Tab = {
    names: _ = []
    cols: _ = []
    flags: _ = []
    n: i64 = 0
    add(@self, c: Col) {
        self.names = host.sys_arr_push(self.names, c.name)
        self.cols = host.sys_arr_push(self.cols, c)
        self.flags = host.sys_arr_push(self.flags, false)
        self.n += 1
    }
    tag(@self, label: str) {
        junk = {"a": [1], "b": [2]}
        for @junk["a"] { it += 1 }
        self.names = host.sys_arr_push(self.names, label)
        self.flags = host.sys_arr_push(self.flags, true)
        self.n += host.sys_arr_len(junk)
    }
    total(self) : i64 {
        s = 0
        cs = self.cols
        for cs { s += it.acc() }
        s
    }
}
boxed_col(name: str) : Col {
    junk = {"a": [1], "b": [2]}
    for @junk["a"] { it += 1 }
    c = Col{name}
    @c.push(host.sys_arr_len(junk))
    @c.push(-1)
    c
}
main() {
    t = Tab{}
    a = Col{name: "a"}
    for 0..4 { @a.push(it * 10) }
    @t.add(a)
    @t.add(boxed_col("b"))
    @t.tag("extra")
    print(t.n)
    print(t.names)
    print(t.flags)
    print(t.total())
    c1 = t.cols[1]
    print(c1.nulls)
    print(c1.vals)
}
"#;

    #[test]
    fn frame_like_struct_with_array_fields_crosses_boxed_calls() {
        let (chunk, interner, _) = compile_chunk(FRAME_ACROSS_BOXED_CALLS, true);
        let c = emit_c(&chunk, &interner, "frame_bridge");
        let mut boxed = boxed_fns(&c);
        boxed.sort();
        // Only the two helpers that change a list in a map are boxed; `main` reads what they return.
        assert_eq!(boxed, ["Tab_tag", "boxed_col"], "{}", boxed_notes(&c));
        assert!(
            c.contains("sup_box_ab("),
            "bool arrays box for boxed callees"
        );
        let vm = assert_aot_matches_vm(FRAME_ACROSS_BOXED_CALLS);
        assert_eq!(
            vm,
            "4\n[\"a\", \"b\", \"extra\"]\n[false, false, true]\n61\n[false, true]\n[2, -1]\n"
        );
    }

    #[test]
    fn empty_array_field_filled_only_by_boxed_code_is_not_dropped() {
        // The unboxed side never sees a push, so `items` stays `[]` there; the boxed `fill`
        // must not have its elements discarded on the way back.
        let src = r#"
Bag = {
    items: _ = []
    n: i64 = 0
    fill(@self) {
        junk = {"a": [1], "b": [2]}
        for @junk["a"] { it += 1 }
        self.items = host.sys_arr_push(self.items, 42)
        self.n = host.sys_arr_len(junk)
    }
}
main() {
    b = Bag{}
    @b.fill()
    print(b.n)
    print(host.sys_arr_len(b.items))
    print(b.items[0])
}
"#;
        assert_eq!(assert_aot_matches_vm(src), "2\n1\n42\n");
    }

    #[test]
    fn bool_arrays_unbox_as_dense_bool_storage() {
        let src = r#"
Flags = {
    vals: _ = []
    push(@self, b: bool) { self.vals = host.sys_arr_push(self.vals, b) }
    get(self, i: i64) : bool => self.vals[i]
}
count(xs: _) : i64 {
    c = 0
    for xs { if it { c += 1 } }
    c
}
main() {
    flags = [true, false, true]
    flags = host.sys_arr_push(flags, true)
    flags[1] = true
    print(flags)
    print(count(flags))
    f = Flags{}
    for 0..5 { @f.push(it % 2 == 0) }
    print(f.get(0))
    print(f.get(1))
    print(f.vals)
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "bools");
        assert!(boxed_fns(&c).is_empty(), "{}", boxed_notes(&c));
        assert!(c.contains("bool *"), "dense bool storage");
        assert_eq!(
            assert_aot_matches_vm(src),
            "[true, true, true, true]\n4\ntrue\nfalse\n[true, false, true, false, true]\n"
        );
    }

    #[test]
    fn boxed_result_merges_back_into_typed_value() {
        // `boxed() or fallback` keeps the boxed result as a `SuperVal` and unboxes it at the merge.
        let src = r#"
P = {
    x: i64
    ys: _ = []
}
lookup(k: i64) : P? {
    junk = [k, "z"]
    if k > host.sys_arr_len(junk) { return P{x: k, ys: [k, k + 1]} }
    none
}
main() {
    seed = P{x: 0, ys: [9]}
    a = lookup(3) or seed
    b = lookup(-1) or seed
    print(a.x + b.x)
    print(a.ys)
    print(b.ys)
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "dyn_merge");
        assert!(
            !boxed_fns(&c).iter().any(|f| f == "main"),
            "{}",
            boxed_notes(&c)
        );
        assert_eq!(assert_aot_matches_vm(src), "3\n[3, 4]\n[9]\n");
    }

    #[test]
    fn host_str_push_i64_uses_in_place_append() {
        let src = r#"
main() {
    buf = ""
    i = 0
    while i < 3 {
        buf = host.sys_str_push_i64(buf, i)
        buf = host.sys_str_push_ascii(buf, 44)
        i += 1
    }
    print(buf)
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "push_append");
        let main_c: String = c
            .lines()
            .skip_while(|l| !l.contains("super_u_main"))
            .take_while(|l| !l.starts_with("SuperVal "))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            main_c.contains("sup_sapp_i(&l") || c.contains("sup_sapp_i(&l0"),
            "expected in-place int append in main, got:\n{main_c}"
        );
        assert!(
            c.contains("sup_sapp_ascii(&l"),
            "expected in-place ascii append"
        );
        let Some((_, out)) = build_and_run(src) else {
            return;
        };
        assert_eq!(out.trim(), "0,1,2,");
    }

    #[test]
    fn in_place_string_append_keeps_value_semantics() {
        let src = r#"
main() {
    s = "ab"
    alias = s
    s = s + "c"
    one = 1
    s = "{s}{one}"
    print(alias)
    print(s)
    a, b = "x", "y"
    for 0..3 { a = a + "1" }
    a, b = b, a
    b = b + "!"
    print(a)
    print(b)
    acc = ""
    for 0..40 { acc = "{acc}{it}" }
    snap = acc
    ok, f = true, 1.5
    acc = "{acc}end{ok}{f}"
    print(snap)
    print(acc)
    w = ""
    for 0..3 { w = "{w}[{it}]" }
    print(w)
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "sapp");
        assert!(boxed_fns(&c).is_empty(), "{}", boxed_notes(&c));
        assert!(
            c.contains("sup_sapp_s(&l"),
            "string accumulators append in place"
        );
        assert!(
            c.contains("sup_sapp_i(&l"),
            "int operands append without a temporary"
        );
        let Some((_, out)) = build_and_run(src) else {
            return;
        };
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(&lines[..4], ["ab", "abc1", "y", "x111!"]);
        let digits: String = (0..40).map(|i| i.to_string()).collect();
        assert_eq!(lines[4], digits);
        assert_eq!(lines[5], format!("{digits}endtrue1.5"));
        assert_eq!(lines[6], "[0][1][2]");
    }

    #[test]
    fn char_indexed_string_ops_match_vm_in_any_seek_order() {
        let src = r#"
main() {
    s = "héllo wörld/é/x"
    n = host.sys_str_len(s)
    out = ""
    for 0..n { out = out + s[it] + "." }
    print(out)
    print(s[n - 1])
    print(s[2])
    print(host.sys_str_find(s, "wö", 0))
    print(host.sys_str_find(s, "/", 12))
    print(host.sys_str_find(s, "é", 2))
    print(host.sys_str_find(s, "zz", 0))
    print(host.sys_str_match_at(s, "llo", 2))
    print(host.sys_str_match_at(s, "llo", 3))
    print(host.sys_str_match_at(s, "x", n - 1))
    print(s[6..11])
    print(s[13..100])
    print(s[0..1])
    print(s[1..1] == "")
    t = "aé"
    print(t[1])
    print(s[1])
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "utf8_seek");
        assert!(boxed_fns(&c).is_empty(), "{}", boxed_notes(&c));
        assert!(c.contains("sup_str_find(") && c.contains("sup_str_match_at("));
        let Some((_, out)) = build_and_run(src) else {
            return;
        };
        assert_eq!(
            out,
            "h.é.l.l.o. .w.ö.r.l.d./.é./.x.\nx\nl\n6\n13\n12\n-1\ntrue\nfalse\ntrue\nwörld\n/x\nh\ntrue\né\né\n"
        );
    }

    #[test]
    fn single_store_module_constants_fold_into_readers() {
        let src = r#"
+MASK = 255
+SHIFT = 4
mix(x: i64) : i64 => ((x >>> SHIFT) ^ x) & MASK
main() {
    t = 0
    for 0..1000 { t = t + mix(it * 2654435761) }
    print(t)
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "gconst");
        assert!(boxed_fns(&c).is_empty(), "{}", boxed_notes(&c));
        assert!(
            !c.lines()
                .any(|l| l.contains("= g_MASK") || l.contains("= g_SHIFT")),
            "constant globals are folded, not reloaded"
        );
        assert_aot_matches_vm(src);
    }

    #[test]
    fn callers_release_the_arrays_that_calls_return() {
        let src = r#"
squares(n: i64) : _ {
    out = [0; n]
    for 0..n { out[it] = it * it }
    out
}
main() {
    total = 0
    for 0..2000 {
        xs = squares(it % 50 + 1)
        total = total + xs[xs.len - 1]
    }
    print(total)
    keep = squares(5)
    more = squares(3)
    print(keep)
    print(more)
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "arena_ret");
        assert!(boxed_fns(&c).is_empty(), "{}", boxed_notes(&c));
        assert!(
            !fn_text(&c, "squares").contains("sup_drop(")
                && fn_text(&c, "main").contains("sup_drop("),
            "the array goes to the caller: {c}"
        );
        let Some((_, out)) = build_and_run(src) else {
            return;
        };
        let want: i64 = (0..2000).map(|i: i64| (i % 50) * (i % 50)).sum();
        assert_eq!(out, format!("{want}\n[0, 1, 4, 9, 16]\n[0, 1, 4]\n"));
    }

    #[test]
    fn arrays_of_text_live_across_the_parts_of_a_long_function() {
        let mut src = String::from(
            "work(n: i64) : i64 {\n    names = [\"a\", \"b\"]\n    label = \"x\"\n    t = 0\n",
        );
        for i in 0..2000 {
            src.push_str(&format!("    t = t * 3 % 1000 + {i}\n"));
            if i % 100 == 0 {
                let at = i / 100 % 2;
                src.push_str(&format!("    names[{at}] = \"n{{t}}\" + label\n"));
                src.push_str("    label = names[0]\n");
            }
        }
        // The part with this jump stays in the function.
        src.push_str("    if t < 0 { return 1 }\n    print(names)\n    print(label.len)\n");
        src.push_str("    t + n\n}\nmain() { print(work(4)) }\n");
        let (chunk, interner, _) = compile_chunk(&src, true);
        let c = emit_c(&chunk, &interner, "long_text");
        assert!(boxed_fns(&c).is_empty(), "{}", boxed_notes(&c));
        assert!(c.contains("/* outlined: "), "the function is split");
        let field = c.lines().find(|l| l.ends_with(" l1_as;"));
        let field = field.expect("the frame carries the array").trim_start();
        assert!(field.starts_with("const char *"), "{field}");
        assert_aot_matches_vm(&src);
    }

    /// The definition of the typed function `name`.
    fn fn_text<'a>(c: &'a str, name: &str) -> &'a str {
        let tag = format!("_u_{name}_");
        let of = |f: &&str| {
            let mut head = f.lines().filter(|l| l.contains(&tag));
            head.any(|l| l.starts_with("static") && l.ends_with(") {"))
        };
        c.split("\n}\n").find(of).expect("a typed function")
    }

    #[test]
    fn text_that_grows_is_released_and_results_are_kept() {
        let src = r#"
label(i: i64) : str {
    s = ""
    for 0..i { s = s + "ab" }
    "<{s}>"
}
inner(i: i64) : str => label(i) + label(i + 1)
total(n: i64) : i64 {
    t = 0
    for 0..n { t += host.sys_str_len(inner(it % 7)) }
    t
}
main() {
    print(total(5000))
    print(label(3))
    print(inner(1))
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "region_str");
        assert!(boxed_fns(&c).is_empty(), "{}", boxed_notes(&c));
        assert!(
            fn_text(&c, "label").contains("sup_sapp_s("),
            "grows in place"
        );
        assert!(fn_text(&c, "total").contains("sup_drop("), "{c}");
        let want: i64 = (0..5000).map(|i: i64| 4 * (i % 7) + 6).sum();
        let Some((_, out)) = build_and_run(src) else {
            return;
        };
        assert_eq!(out, format!("{want}\n<ababab>\n<ab><abab>\n"));
    }

    #[test]
    fn text_leaves_through_mut_params_and_failures() {
        let src = r#"
Box = {
    s: str = ""
    n: i64 = 0
}
fill(@b: Box, i: i64) {
    b.s = "v{i}"
    b.n = i
}
check(s: str) : i64! {
    ensure s != "" else { fail "empty {s}!" }
    host.sys_str_len(s)
}
main() {
    b = Box{}
    for 0..100 { @b.fill(it) }
    print(b.s)
    print(check("abc") or 0)
    r = check("") or err {
        print("err: {err}")
        7
    }
    print(r)
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "region_escape");
        assert!(boxed_fns(&c).is_empty(), "{}", boxed_notes(&c));
        let Some((_, out)) = build_and_run(src) else {
            return;
        };
        assert_eq!(out, "v99\n3\nerr: empty !\n7\n");
    }

    #[test]
    fn text_stored_into_an_array_of_the_caller_stays_alive() {
        let src = r#"
poke(@names: _, i: i64) : i64 {
    names[i % 3] = "k{i}"
    i
}
fill(@names: _, n: i64) : i64 {
    t = 0
    for 0..n { t += @names.poke(it) }
    t
}
main() {
    names = ["", "", ""]
    print(@names.fill(50))
    print(names)
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "region_pstore");
        assert!(boxed_fns(&c).is_empty(), "{}", boxed_notes(&c));
        let Some((_, out)) = build_and_run(src) else {
            return;
        };
        assert_eq!(out, "1225\n[\"k48\", \"k49\", \"k47\"]\n");
    }

    #[test]
    fn a_field_that_gets_its_own_array_back_keeps_it() {
        let src = r#"
W = {
    xs: _ = []
    n: i64 = 0
}
poke(xs: _, i: i64, v: i64) : _ {
    xs[i] = v
    xs
}
bump(@w: W, i: i64) {
    w.xs = poke(w.xs, i, w.xs[i] + 1)
}
step(@w: W, n: i64) : i64 {
    tag = ""
    for 0..n {
        @w.bump(it % 4)
        tag = "{it}"
    }
    host.sys_str_len(tag)
}
main() {
    w = W{xs: [0, 0, 0, 0]}
    print(@w.step(10))
    print(w.xs)
}
"#;
        let (chunk, interner, _) = compile_chunk(src, true);
        let c = emit_c(&chunk, &interner, "region_alias");
        assert!(boxed_fns(&c).is_empty(), "{}", boxed_notes(&c));
        let Some((_, out)) = build_and_run(src) else {
            return;
        };
        assert_eq!(out, "1\n[3, 3, 2, 2]\n");
    }
}
