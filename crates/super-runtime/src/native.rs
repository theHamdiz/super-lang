//! How a program becomes a native binary: as C alone, as C linked with the runtime library, or
//! as an image that the runtime library's VM runs.

use crate::bytecode::{Chunk, Op};
use crate::moves::reads_from_outside;
use crate::target::{CompileTarget, Env, Os};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use super_core::Interner;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Engine {
    /// The generated C needs nothing else.
    C,
    /// The C calls these host functions, which only the runtime library has.
    CWithRuntime(BTreeSet<String>),
    /// Channels, shared values, `select`, and tasks that do I/O or capture variables: these need
    /// the VM's scheduler.
    Vm,
}

/// Pick the engine from the code reachable from the entry point and the tests.
pub fn engine_for(chunk: &Chunk, interner: &Interner, target: &CompileTarget) -> Engine {
    let reach = Reachable::from_start(chunk);
    let spawns = || reach.ops(chunk).any(|op| matches!(op, Op::Spawn(_)));
    if reach.ops(chunk).any(needs_scheduler)
        || reach.tasks_need_scheduler(chunk, interner)
        // `drop` methods run when a task ends, which others can see.
        || !chunk.drops.kinds.is_empty() && spawns()
    {
        return Engine::Vm;
    }
    let c_runtime = c_runtime_sources(target);
    let missing: BTreeSet<String> = reach
        .ops(chunk)
        .filter_map(|op| host_name(op, interner))
        .filter(|name| {
            name.starts_with("sys_")
                && !c_runtime.iter().any(|c| c.contains(&format!("\"{name}\"")))
        })
        .map(str::to_owned)
        .collect();
    if missing.is_empty() {
        Engine::C
    } else {
        Engine::CWithRuntime(missing)
    }
}

/// Does the program need nothing of a C library but memory, texts, numbers and output? For the
/// functions of mathematics the library of the system is faster than the one of the compiler.
pub(crate) fn computes_only(chunk: &Chunk, interner: &Interner) -> bool {
    use super_frontend::services::Services;

    const OTHERS: [&str; 7] = [
        "sys_attempt",
        "sys_conn_",
        "sys_heap_",
        "sys_isatty",
        "sys_limit_",
        "sys_req_",
        "sys_term_",
    ];
    const SLOW_WITHOUT: [&str; 17] = [
        "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "sinh", "cosh", "tanh", "exp", "ln",
        "log2", "log10", "pow", "hypot", "cbrt",
    ];
    let reach = Reachable::from_start(chunk);
    let mut hosts = reach.ops(chunk).filter_map(|op| host_name(op, interner));
    hosts.all(|name| {
        let services = Services::of_host(name);
        let short = name.strip_prefix("sys_").unwrap_or(name);
        services.beyond(Services::CONSOLE).is_empty()
            && !short.starts_with("stdin")
            && !OTHERS.iter().any(|other| name.starts_with(other))
            && !SLOW_WITHOUT.contains(&short)
    })
}

fn needs_scheduler(op: &Op) -> bool {
    matches!(
        op,
        Op::ChanNew
            | Op::ChanSend
            | Op::ChanTrySend
            | Op::ChanRecv
            | Op::ChanClose
            | Op::ChanTryRecv
            | Op::SharedNew
            | Op::SharedLoad
            | Op::SharedAdd
            | Op::SelectWhen(_)
    )
}

fn host_name<'a>(op: &Op, interner: &'a Interner) -> Option<&'a str> {
    let Op::CallHost(name, _) = op else {
        return None;
    };
    let name = interner.resolve(*name);
    Some(name.strip_prefix("host.").unwrap_or(name))
}

/// The C runtime as `target` compiles it. Its network half is written three times: for
/// WebAssembly, for Windows and for everything else.
fn c_runtime_sources(target: &CompileTarget) -> [&'static str; 2] {
    let [runtime, net] = crate::c_emit::runtime_sources();
    let (wasm, rest) = net
        .split_once("\n#elif defined(_WIN32)\n")
        .expect("the network host has a WebAssembly part");
    let (windows, posix) = rest
        .split_once("\n#else\n")
        .expect("the network host has a Windows part");
    let net = if target.stands_alone() {
        wasm
    } else if target.os == Os::Windows {
        windows
    } else {
        posix
    };
    [runtime, net]
}

/// Functions reachable from top-level code.
struct Reachable {
    main: std::ops::Range<usize>,
    functions: BTreeSet<usize>,
}

impl Reachable {
    fn from_start(chunk: &Chunk) -> Self {
        let mut reach = Self {
            main: start_of(chunk)..chunk.ops.len(),
            functions: BTreeSet::new(),
        };
        let mut todo = callees(&chunk.ops[reach.main.clone()]);
        let drops = chunk.drops.kinds.iter().filter_map(|kind| kind.function);
        todo.extend(drops.map(usize::from));
        while let Some(f) = todo.pop() {
            if f < chunk.functions.len() && reach.functions.insert(f) {
                todo.extend(callees(&chunk.ops[body(chunk, f)]));
            }
        }
        reach
    }

    fn ops<'a>(&'a self, chunk: &'a Chunk) -> impl Iterator<Item = &'a Op> {
        let bodies = self.functions.iter().map(|f| body(chunk, *f));
        std::iter::once(self.main.clone())
            .chain(bodies)
            .flat_map(|range| &chunk.ops[range])
    }

    /// C runs a task where it is spawned, which only pure work cannot tell apart from a
    /// concurrent run, and calls it without the variables around it.
    fn tasks_need_scheduler(&self, chunk: &Chunk, interner: &Interner) -> bool {
        let spawned = self.ops(chunk).filter_map(|op| match op {
            Op::Spawn(f) => Some(*f as usize),
            _ => None,
        });
        let mut todo: Vec<usize> = spawned.collect();
        if todo
            .iter()
            .any(|f| reads_from_outside(chunk, body(chunk, *f)))
        {
            return true;
        }
        let mut seen = BTreeSet::new();
        while let Some(f) = todo.pop() {
            if f >= chunk.functions.len() || !seen.insert(f) {
                continue;
            }
            let ops = &chunk.ops[body(chunk, f)];
            if ops.iter().any(|op| {
                matches!(op, Op::Print | Op::CallValue(_) | Op::StoreGlobal(_))
                    || host_name(op, interner).is_some_and(|name| !is_pure_host(name))
            }) {
                return true;
            }
            todo.extend(callees(ops));
        }
        false
    }
}

/// Host functions that only compute.
fn is_pure_host(name: &str) -> bool {
    const PURE: &[&str] = &[
        "sys_arr_",
        "sys_str_",
        "sys_byte",
        "sys_sb_",
        "sys_i64_",
        "sys_f64_",
        "sys_u8_",
        "sys_be32_",
        "sys_crc32",
        "sys_sha",
        "sys_hmac_",
        "sys_to_",
        "sys_chr",
        "sys_ord",
    ];
    const MATH: &[&str] = &[
        "sys_abs",
        "sys_sqrt",
        "sys_floor",
        "sys_ceil",
        "sys_round",
        "sys_sin",
        "sys_cos",
        "sys_tan",
        "sys_exp",
        "sys_ln",
        "sys_log2",
        "sys_log10",
        "sys_pow",
        "sys_fmod",
        "sys_atan2",
        "sys_hypot",
        "sys_cbrt",
    ];
    crate::traits::is_intrinsic(name)
        || MATH.contains(&name)
        || PURE.iter().any(|prefix| name.starts_with(prefix))
}

fn callees(ops: &[Op]) -> Vec<usize> {
    ops.iter()
        .filter_map(|op| match op {
            Op::Call(f, _)
            | Op::CallMut(f, _, _)
            | Op::MakeFn(f)
            | Op::MakeClosure(f, _)
            | Op::Spawn(f) => Some(*f as usize),
            _ => None,
        })
        .collect()
}

/// Where top-level code starts: function bodies come first, behind a jump to it.
fn start_of(chunk: &Chunk) -> usize {
    match chunk.ops.first() {
        Some(Op::Jump(t)) => (*t as usize).min(chunk.ops.len()),
        _ => 0,
    }
}

/// Ops of function `f`: from its entry to the next function's, or to the top-level code.
fn body(chunk: &Chunk, f: usize) -> std::ops::Range<usize> {
    let start = chunk.functions[f].entry as usize;
    let end = chunk
        .functions
        .iter()
        .map(|g| g.entry as usize)
        .chain(chunk.tests.iter().map(|t| t.entry as usize))
        .chain([start_of(chunk)])
        .filter(|at| *at > start)
        .min();
    start..end.unwrap_or(chunk.ops.len()).min(chunk.ops.len())
}

/// C source whose `main` runs `image` on the VM in the runtime library.
pub fn image_launcher(image: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(image.len() * 5 + 512);
    out.push_str(
        "/* Generated by Super: a program image and the call that runs it. */\n\
         #include <stddef.h>\n\
         int super_rt_main(const unsigned char *image, size_t len, int argc, char **argv);\n\
         static const unsigned char super_image[] = {",
    );
    for (i, byte) in image.iter().enumerate() {
        let sep = if i % 24 == 0 { "\n" } else { "" };
        let _ = write!(out, "{sep}{byte},");
    }
    out.push_str(
        "\n};\n\
         int main(int argc, char **argv) {\n  \
         return super_rt_main(super_image, sizeof super_image, argc, argv);\n}\n",
    );
    out
}

/// File name of the runtime library for `target`.
fn runtime_lib_name(target: &CompileTarget) -> &'static str {
    match (target.os, target.env) {
        (Os::Windows, Env::Msvc) => "super_rt.lib",
        _ => "libsuper_rt.a",
    }
}

/// Find the runtime library for `target`: `SUPER_RT_LIB`, next to an installed toolchain
/// (`lib/<triple>/`), or in the Cargo target directory of a source checkout.
pub fn find_runtime_lib(target: &CompileTarget) -> Result<PathBuf, String> {
    if target.stands_alone() {
        return Err(format!(
            "this program needs the scheduler of the Super runtime library, for channels, shared \
             cells, or tasks that print or use the variables around them; it is not available on {}\n  \
             help: a task that only computes from its arguments builds for it",
            target.triple
        ));
    }
    if let Some(path) = std::env::var_os("SUPER_RT_LIB") {
        return Ok(PathBuf::from(path));
    }
    let name = runtime_lib_name(target);
    let exe = std::env::current_exe().unwrap_or_default();
    let bin = exe.parent().unwrap_or(Path::new("."));
    let mut places = vec![bin.join("../lib").join(&target.triple).join(name)];
    if target.is_cross() {
        // target/<profile>/super beside target/<triple>/<profile>/.
        if let (Some(root), Some(profile)) = (bin.parent(), bin.file_name()) {
            places.push(root.join(&target.triple).join(profile).join(name));
        }
    } else {
        places.push(bin.join(name));
    }
    places.iter().find(|p| p.is_file()).cloned().ok_or_else(|| {
        format!(
            "the Super runtime library for {} is not installed (looked for {})\n  \
             help: it ships in the release bundle for that target; from a source checkout run \
             `cargo build --release -p super-rt --target {}`, or set SUPER_RT_LIB",
            target.triple,
            places[0].display(),
            target.triple
        )
    })
}

/// The runtime library that a program on `engine` is linked with, if any.
///
/// The event-driven HTTP kernel is the one part a program can do without: `std.net.http` asks
/// for it with `sys_has` and otherwise serves from C and decodes chunked bodies itself. A
/// program that needs nothing else still builds where the library is not installed.
pub fn runtime_for(engine: &Engine, target: &CompileTarget) -> Result<Option<PathBuf>, String> {
    let names = match engine {
        Engine::C => return Ok(None),
        Engine::Vm => return find_runtime_lib(target).map(Some),
        Engine::CWithRuntime(names) => names,
    };
    let optional = names
        .iter()
        .all(|name| name.starts_with("sys_srv_") || name == "sys_http_dechunk");
    if target.stands_alone() && !optional {
        return Err(format!(
            "{} not available on {}",
            listing(names),
            target.triple
        ));
    }
    match find_runtime_lib(target) {
        Ok(lib) if !target.stands_alone() => Ok(Some(lib)),
        _ if optional => Ok(None),
        Ok(_) => unreachable!("refused above"),
        Err(error) => Err(format!(
            "{} part of the Super runtime library, and {error}",
            listing(names)
        )),
    }
}

/// `a, b and c are`, at most five names.
fn listing(names: &BTreeSet<String>) -> String {
    let mut shown: Vec<String> = names.iter().take(5).map(|n| format!("`{n}`")).collect();
    if names.len() > 5 {
        shown.push(format!("{} more", names.len() - 5));
    }
    let last = shown.pop().unwrap_or_default();
    if shown.is_empty() {
        format!("{last} is")
    } else {
        format!("{} and {last} are", shown.join(", "))
    }
}

/// System libraries the runtime library needs, for the C driver.
pub fn runtime_link_libs(target: &CompileTarget) -> &'static [&'static str] {
    match target.os {
        Os::Windows => &[
            "-lws2_32",
            "-luserenv",
            "-lntdll",
            "-lbcrypt",
            "-lcrypt32",
            "-ladvapi32",
            "-lsecur32",
            "-lncrypt",
            "-lole32",
            "-loleaut32",
            "-lshell32",
            "-luser32",
            "-lgdi32",
            "-lcomctl32",
            "-lkernel32",
        ],
        Os::Macos | Os::Ios => &[
            "-framework",
            "Security",
            "-framework",
            "CoreFoundation",
            // For windows, which are in the same library.
            "-framework",
            "CoreGraphics",
            "-lSystem",
            "-lm",
            "-lobjc",
        ],
        // The compiler of the system has the unwinder of GCC, `zig` brings LLVM's.
        Os::Linux if target.env == Env::Musl && target.is_host() => {
            &["-lgcc_eh", "-lm", "-lpthread"]
        }
        Os::Linux if target.env == Env::Musl => &["-lunwind", "-lm", "-lpthread"],
        Os::Linux => &["-lgcc_s", "-lutil", "-lrt", "-lpthread", "-lm", "-ldl"],
        _ => &["-lgcc_s", "-lpthread", "-lm"],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Compiler;
    use super_core::Diagnostics;
    use super_frontend::{Lexer, Parser, SemanticAnalyzer};

    fn engine(src: &str) -> Engine {
        engine_on(src, CompileTarget::host())
    }

    fn engine_on(src: &str, target: CompileTarget) -> Engine {
        let mut interner = Interner::new();
        let mut diags = Diagnostics::new();
        let tokens = Lexer::new(src, &mut interner, &mut diags).tokenize();
        let module = Parser::new(&tokens, src, &mut interner, &mut diags).parse_module();
        let typed = SemanticAnalyzer::new(&mut interner, &mut diags).analyze(&module);
        assert!(!diags.has_errors(), "{diags:?}");
        let chunk = Compiler::new(&mut interner, &typed, true).compile(&module);
        engine_for(&chunk, &interner, &target)
    }

    #[test]
    fn plain_programs_need_only_c() {
        assert_eq!(engine("+main() {\n print(1 + 2)\n}\n"), Engine::C);
    }

    #[test]
    fn unreachable_channels_do_not_pull_in_the_vm() {
        let unused = "idle() {\n c = chan[i64](1)\n c.send(1)\n}\n";
        assert_eq!(
            engine(&format!("{unused}+main() {{\n print(1)\n}}\n")),
            Engine::C
        );
        assert_eq!(
            engine(&format!("{unused}+main() {{\n idle()\n}}\n")),
            Engine::Vm
        );
    }

    #[test]
    fn only_tasks_with_effects_or_captures_need_the_vm() {
        let main = "+main() {\n t = spawn work(2)\n print(await t)\n}\n";
        assert_eq!(engine(&format!("work(n: i64) => n * 2\n{main}")), Engine::C);
        let io = "work(n: i64) : i64 {\n print(n)\n n\n}\n";
        assert_eq!(engine(&format!("{io}{main}")), Engine::Vm);
        let captures = "+main() {\n k = 2\n t = spawn { j = k + 1\n j }\n print(await t)\n}\n";
        assert_eq!(engine(captures), Engine::Vm);
        let own = "+main() {\n k = 2\n t = spawn { j = 3\n j }\n print((await t) + k)\n}\n";
        assert_eq!(engine(own), Engine::C);
    }

    #[test]
    fn missing_host_functions_are_named() {
        let src = "use host\n+main() {\n print(host.sys_sqlite_open(\"x\"))\n}\n";
        let Engine::CWithRuntime(missing) = engine(src) else {
            panic!("expected the runtime library");
        };
        assert_eq!(missing.into_iter().collect::<Vec<_>>(), ["sys_sqlite_open"]);
    }

    #[test]
    fn what_the_c_runtime_has_depends_on_the_target() {
        let src = "use host\n+main() {\n print(host.sys_udp_bind(\"127.0.0.1:0\"))\n}\n";
        let on = |triple| engine_on(src, CompileTarget::parse(triple).unwrap());
        assert_eq!(on("x86_64-pc-windows-gnu"), Engine::C);
        assert!(matches!(
            on("x86_64-unknown-linux-gnu"),
            Engine::CWithRuntime(_)
        ));
    }

    #[test]
    fn a_missing_library_names_what_the_program_calls() {
        let names = |list: &[&str]| list.iter().map(|n| (*n).to_owned()).collect();
        let wasm = CompileTarget::parse("wasm32-wasi").unwrap();
        let of = |list: &[&str]| runtime_for(&Engine::CWithRuntime(names(list)), &wasm);
        assert_eq!(
            of(&["sys_a"]).unwrap_err(),
            "`sys_a` is not available on wasm32-wasi"
        );
        assert_eq!(
            of(&["sys_a", "sys_b", "sys_c"]).unwrap_err(),
            "`sys_a`, `sys_b` and `sys_c` are not available on wasm32-wasi"
        );
        assert_eq!(runtime_for(&Engine::C, &wasm), Ok(None));
        assert_eq!(of(&["sys_srv_open"]), Ok(None));
    }
}
