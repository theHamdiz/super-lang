//! `examples/43_super_in_super`, the compiler for Super that is written in Super: its parser
//! against the one in Rust over every program of this repository, what its programs do against
//! what they do in the VM, and that it compiles itself.

mod agents;
mod deliveries;
mod dump;
mod editor;
mod memory;
mod projects;
mod tools;

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use super_core::{Diagnostics, Interner};
use super_frontend::lexer::Lexer;
use super_frontend::parser::Parser;

fn repository() -> PathBuf {
    // Not `canonicalize`: on Windows, C compilers do not take what it gives.
    let mut parts = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors();
    parts.nth(2).unwrap().to_owned()
}

/// The file of the program `name` in `dir`.
fn program_in(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}

/// The C compiler that the compiler calls too.
fn c_compiler() -> String {
    std::env::var("CC").unwrap_or_else(|_| (if cfg!(windows) { "gcc" } else { "cc" }).to_owned())
}

fn in_repository(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut command = Command::new(program);
    command
        .current_dir(repository())
        .env("SUPER_STD", repository().join("stdlib"))
        .env("SUPER_GUI", "headless")
        // Some tests of the library start another program.
        .env("SUPER_BIN", env!("CARGO_BIN_EXE_super"))
        .stdin(Stdio::null());
    command
}

const COMPILER: &str = "examples/43_super_in_super/src/main.sr";
const PROGRAMS: &str = "crates/super-cli/tests/super_in_super/programs";
const BACKENDS: &str = "crates/super-cli/tests/backends";

/// The compiler, built by the Rust toolchain. None without a C compiler that knows C23.
fn stage_1() -> Option<&'static Path> {
    static BUILT: OnceLock<Option<(tempfile::TempDir, PathBuf)>> = OnceLock::new();
    let built = BUILT.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let (probe, binary) = (dir.path().join("probe.c"), program_in(dir.path(), "stage1"));
        fs::write(&probe, "int main(void) { return nullptr != nullptr; }").unwrap();
        let cc = Command::new(c_compiler())
            .args(["-std=gnu23", "-o"])
            .args([&binary, &probe])
            .output();
        if !cc.is_ok_and(|run| run.status.success()) {
            assert!(
                std::env::var_os("CI").is_none(),
                "the C compiler does not know C23"
            );
            eprintln!("skipped: there is no C compiler that knows C23");
            return None;
        }
        succeeded(
            in_repository(env!("CARGO_BIN_EXE_super"))
                .args(["build", "--release", "-o"])
                .arg(&binary)
                .arg(COMPILER),
        );
        Some((dir, binary))
    });
    built.as_ref().map(|(_, binary)| binary.as_path())
}

fn succeeded(command: &mut Command) -> Vec<u8> {
    let run = command.output().unwrap();
    let errors = String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "{command:?}: {errors}");
    run.stdout
}

/// What `command` does in at most `minutes`; after that it is stopped, with all it started, and
/// the error says so with what it wrote until then.
fn within(minutes: u64, command: &mut Command) -> Result<Output, String> {
    let [mut stdout, mut stderr] = [(); 2].map(|()| tempfile::tempfile().unwrap());
    command
        .stdout(stdout.try_clone().unwrap())
        .stderr(stderr.try_clone().unwrap());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(command, 0);
    let end = Instant::now() + Duration::from_secs(60 * minutes);
    let mut child = command.spawn().unwrap();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if Instant::now() > end {
            let group = format!("-{}", child.id());
            let _ = Command::new("kill").args(["-9", "--", &group]).status();
            let _ = child.kill();
            child.wait().unwrap();
            break None;
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    let [stdout, stderr] = [&mut stdout, &mut stderr].map(|file| {
        let mut bytes = Vec::new();
        file.seek(SeekFrom::Start(0)).unwrap();
        file.read_to_end(&mut bytes).unwrap();
        bytes
    });
    match status {
        Some(status) => Ok(Output {
            status,
            stdout,
            stderr,
        }),
        None => Err(format!(
            "still ran after {minutes} minutes\n{}\n{}",
            String::from_utf8_lossy(&stdout),
            String::from_utf8_lossy(&stderr)
        )),
    }
}

/// `command` with how long it ran and the most memory it held, where the system tells that.
fn measured(command: &mut Command, name: &str) -> Output {
    let start = Instant::now();
    let child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let status = format!("/proc/{}/status", child.id());
    let watch = std::thread::spawn(move || {
        let mut peak = 0;
        // The mark is gone when the process has ended, whether or not it was waited for.
        while let Some(kb) = fs::read_to_string(&status).ok().and_then(|text| {
            let mark = text.lines().find_map(|line| line.strip_prefix("VmHWM:"))?;
            mark.trim().strip_suffix(" kB")?.parse::<u64>().ok()
        }) {
            peak = kb.max(peak);
            std::thread::sleep(Duration::from_millis(1));
        }
        peak
    });
    let run = child.wait_with_output().unwrap();
    let seconds = start.elapsed().as_secs_f64();
    let peak = watch.join().unwrap() as f64 / 1024.0;
    eprintln!("{name}: {seconds:.2} s, {peak:.0} MB");
    run
}

fn programs(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() && !path.ends_with("target") {
            programs(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "sr") {
            found.push(path);
        }
    }
}

#[test]
fn both_parsers_read_every_program_the_same_way() {
    let Some(compiler) = stage_1() else {
        return;
    };
    let mut files = Vec::new();
    for dir in ["stdlib", "examples", "pods", "benchmarks", "crates"] {
        let dir = repository().join(dir);
        if dir.exists() {
            programs(&dir, &mut files);
        }
    }
    files.sort();
    assert!(files.len() > 400, "only {} files", files.len());
    let mut different = Vec::new();
    for file in &files {
        let source = fs::read_to_string(file).unwrap();
        let (mut names, mut found) = (Interner::new(), Diagnostics::new());
        let tokens = Lexer::new(&source, &mut names, &mut found).tokenize();
        let module = Parser::new(&tokens, &source, &mut names, &mut found).parse_module();
        let run = Command::new(compiler).arg("tree").arg(file).output();
        let run = run.unwrap();
        let accepted = run.status.success();
        if accepted == found.has_errors() {
            let errors = String::from_utf8_lossy(&run.stderr).into_owned();
            different.push(format!("{}: accepted: {accepted} {errors}", file.display()));
        } else if accepted {
            let theirs = String::from_utf8_lossy(&run.stdout);
            // The compiler writes `/` in paths, on Windows too.
            let path = file.display().to_string();
            let path = if cfg!(windows) {
                path.replace('\\', "/")
            } else {
                path
            };
            let ours = format!("File {path}\n{}\n", dump::dump(&module, &source, &names));
            let mut lines = ours.lines().zip(theirs.lines());
            if let Some((a, b)) = lines.find(|(a, b)| a != b) {
                different.push(format!("{}:\n  rust:  {a}\n  super: {b}", file.display()));
            } else if *ours != *theirs {
                different.push(format!("{}: one tree is longer", file.display()));
            }
        }
    }
    assert!(
        different.is_empty(),
        "{} of {} files differ:\n{}",
        different.len(),
        files.len(),
        different.join("\n")
    );
}

/// Stage 1 is the compiler as the Rust toolchain builds it, stage 2 as stage 1 builds it, and
/// stage 3 as stage 2 does. All three have to translate the compiler to the same C.
#[test]
fn the_compiler_compiles_itself() {
    let Some(stage_1) = stage_1() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let mut compilers = vec![stage_1.to_owned()];
    for stage in 2..=3 {
        let binary = program_in(dir.path(), &format!("stage{stage}"));
        let compiler = compilers.last().unwrap();
        let name = format!("stage {} builds stage {stage}, with cc", stage - 1);
        let run = measured(
            in_repository(compiler)
                .args(["build", COMPILER])
                .arg(&binary),
            &name,
        );
        let errors = String::from_utf8_lossy(&run.stderr);
        assert!(run.status.success(), "{name}: {errors}");
        compilers.push(binary);
    }
    let translated = compilers.iter().zip(1..).map(|(compiler, stage)| {
        let name = format!("stage {stage} translates the compiler");
        let run = measured(in_repository(compiler).args(["emit", COMPILER]), &name);
        let errors = String::from_utf8_lossy(&run.stderr);
        assert!(run.status.success(), "{name}: {errors}");
        run.stdout
    });
    let translated: Vec<_> = translated.collect();
    let code = String::from_utf8_lossy(&translated[0]);
    assert!(code.contains("\nint main("), "this is not C");
    for (code, stage) in translated.iter().zip(1..).skip(1) {
        // Not `assert_eq!`: it would print a megabyte.
        assert!(*code == translated[0], "stage {stage} differs from stage 1");
    }
}

/// A program of many functions is compiled in parts. Its `par` loops need threads there too.
#[test]
fn a_large_program_runs_loops_on_threads() {
    let Some(compiler) = stage_1() else {
        return;
    };
    let functions: String = (0..900)
        .map(|n| {
            format!(
                "f{n}(a: i64, s: str) : str {{\n    t = \"{{s}} {n}\"\n    \
                 if a > {n} {{ return t + \"x\" }}\n    \"{{t}} {{a}}\"\n}}\n\n"
            )
        })
        .collect();
    let calls: String = (0..900)
        .map(|n| format!("    length += f{n}({}, \"a\").len()\n", n % 5))
        .collect();
    let source = format!(
        "{functions}+main() {{\n    total, length = 0, 0\n    par y in 0..100000 {{\n        \
         part = 0\n        for 0..20 {{ part += it * y }}\n        total += part % 7\n    }}\n\
         {calls}    print(\"{{total}} {{length}}\")\n}}\n"
    );
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("large.sr");
    let binary = program_in(dir.path(), "large");
    std::fs::write(&file, source).unwrap();
    succeeded(in_repository(compiler).arg("build").arg(&file).arg(&binary));
    let parts = PathBuf::from(format!("{}.parts", binary.display()));
    assert!(parts.is_dir(), "the program is too small for several parts");
    let expected = succeeded(
        in_repository(env!("CARGO_BIN_EXE_super"))
            .arg("run")
            .arg(&file),
    );
    assert_eq!(succeeded(&mut in_repository(&binary)), expected);
}

/// The number in the text of a function, `fn#3` or `closure#7[1]`, is one that each compiler
/// gives.
fn without_numbers(output: &[u8]) -> String {
    let text = String::from_utf8_lossy(output);
    ["fn#", "closure#"]
        .iter()
        .fold(text.into_owned(), |text, mark| {
            let parts = text.split(mark).enumerate();
            let digit = |c: char| c.is_ascii_digit();
            let parts = parts.map(|(at, part)| {
                if at == 0 {
                    part
                } else {
                    part.trim_start_matches(digit)
                }
            });
            parts.collect::<Vec<_>>().join(mark)
        })
}

#[test]
fn its_programs_do_what_the_vm_does() {
    let Some(compiler) = stage_1() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let own = [
        "alternatives",
        "attempts",
        "never_panics",
        "both_ways",
        "choices",
        "closed_sockets",
        "compile_time",
        "compile_time_values",
        "components",
        "condition_fails",
        "conditions",
        "contracts",
        "control",
        "copies",
        "database_file",
        "database_servers",
        "durations",
        "encrypted",
        "ended_programs",
        "event_queues",
        "file_identity",
        "flat_lists",
        "flat_structs",
        "floats",
        "foreign_calls",
        "function_values",
        "generic_cases",
        "generic_contracts",
        "hashes_and_keys",
        "held_lists",
        "host_data",
        "host_files",
        "host_hashes",
        "host_lists",
        "host_texts",
        "kept_uses",
        "kinds_of_use",
        "lent",
        "loop_claims",
        "loop_views",
        "macro_contracts",
        "macro_names",
        "macros",
        "messages",
        "module_values",
        "next_line",
        "number_conditions",
        "number_texts",
        "numbers",
        "odd_names",
        "opened_state",
        "parallel_rounds",
        "plain_host",
        "post_quantum",
        "replaced_items",
        "rows",
        "server",
        "set_items",
        "sha256",
        "slow_peer",
        "small_pieces",
        "stack_end",
        "start",
        "steps",
        "struct_rows",
        "taken_connection",
        "task_failures",
        "tasks",
        "traits",
        "type_arguments",
        "type_members",
        "type_parameters",
        "typed_maps",
        "typed_pipelines",
        "values",
        "windows",
    ]
    .map(|name| format!("{PROGRAMS}/{name}.sr"));
    let examples = [
        "examples/10_mapreduce_kv/src/main.sr",
        "examples/11_voxel_raycast/src/main.sr",
        "examples/14_tcp_message_broker/src/main.sr",
        "examples/18_rigidbody_sandbox/src/main.sr",
        "examples/doc_data_stack/main.sr",
        "examples/doc_errors/main.sr",
        "examples/doc_features/src/main.sr",
        "examples/doc_cli/main.sr",
    ];
    // Those that the backends of `super` are compared with.
    let mut shared: Vec<String> = fs::read_dir(repository().join(BACKENDS))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".sr"))
        .map(|name| format!("{BACKENDS}/{name}"))
        .collect();
    shared.sort();
    let own = own.iter().chain(&shared).map(String::as_str);
    let all: Vec<&str> = own.chain(examples).collect();
    let binary_of = |at: usize| program_in(dir.path(), &format!("program{at}"));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let builders = std::thread::available_parallelism().map_or(2, |n| n.get().div_ceil(2).min(8));
    let (done, built) = std::sync::mpsc::channel();
    // Several are built at the same time, but they run one after another: some measure time.
    let wrong = std::thread::scope(|scope| {
        for _ in 0..builders {
            let done = done.clone();
            let (all, next, binary_of) = (&all, &next, &binary_of);
            scope.spawn(move || {
                while let Some(program) =
                    all.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                {
                    let at = all.iter().position(|other| other == program).unwrap();
                    let built = in_repository(compiler)
                        .args(["build", program])
                        .arg(binary_of(at))
                        .output()
                        .unwrap();
                    if done.send((*program, binary_of(at), built)).is_err() {
                        return;
                    }
                }
            });
        }
        drop(done);
        differences(built)
    });
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// What programs do otherwise than on the VM. Each comes with what its build said.
fn differences(programs: std::sync::mpsc::Receiver<(&str, PathBuf, Output)>) -> Vec<String> {
    let mut wrong = Vec::new();
    for (program, binary, built) in programs {
        eprintln!("runs {program}");
        if !built.status.success() {
            let errors = String::from_utf8_lossy(&built.stderr);
            let first: Vec<&str> = errors.lines().take(20).collect();
            wrong.push(format!("{program} does not build:\n{}", first.join("\n")));
            continue;
        }
        let theirs = match within(5, &mut in_repository(&binary)) {
            Ok(theirs) => theirs,
            Err(why) => {
                wrong.push(format!("{program} {why}"));
                continue;
            }
        };
        let _ = fs::remove_file(&binary);
        let mut vm = in_repository(env!("CARGO_BIN_EXE_super"));
        let vm = match within(5, vm.args(["run", program])) {
            Ok(vm) => vm,
            Err(why) => {
                wrong.push(format!("{program} on the VM {why}"));
                continue;
            }
        };
        if theirs.status.code() != vm.status.code() {
            wrong.push(format!(
                "{program} ends with {}, on the VM with {}",
                theirs.status, vm.status
            ));
        }
        let ours = without_numbers(&theirs.stdout);
        // The VM asks `WSAPoll` anew on Windows, so there it tells of the same bytes again.
        let wanted = if cfg!(windows) && program.ends_with("event_queues.sr") {
            "[1]\n[]\n[1]\nbytes[2]\n[]\n[1]\n[1]\n0\n[2]\n[]\ntrue\n[]\n".to_owned()
        } else {
            without_numbers(&vm.stdout)
        };
        if ours != wanted {
            wrong.push(format!(
                "{program}: {}",
                String::from_utf8_lossy(&theirs.stderr)
            ));
            let (mut ours, mut wanted) = (ours.lines(), wanted.lines());
            for line in 1.. {
                let (ours, wanted) = (ours.next(), wanted.next());
                if ours.is_none() && wanted.is_none() {
                    break;
                }
                if ours != wanted {
                    wrong.push(format!("  line {line}: {ours:?}, on the VM {wanted:?}"));
                }
            }
        }
    }
    wrong
}

/// The tests of the library pass with it too. All modules take minutes, so that is for
/// `SUPER_WHOLE_LIBRARY=1`; else those run that lean on the functions of the host the most.
#[test]
fn the_library_passes_its_tests() {
    let Some(compiler) = stage_1() else {
        return;
    };
    let mut modules = Vec::new();
    if std::env::var_os("SUPER_WHOLE_LIBRARY").is_some() {
        programs(&repository().join("stdlib"), &mut modules);
        modules.retain(|path| {
            let name = path.file_name().unwrap().to_string_lossy();
            !name.ends_with(".law.sr") && !name.ends_with(".proof.sr")
        });
    } else {
        for name in [
            "core/str",
            "data/frame",
            "db/mysql",
            "db/postgres",
            "db/sqlite",
            "fmt/json",
            "net/tcp",
            "net/tls",
            "sec/hash",
            "sec/pq",
            "sec/sign",
            "sys/proc",
        ] {
            modules.push(repository().join(format!("stdlib/{name}.sr")));
        }
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().div_ceil(4));
    let failed: Vec<String> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut failed = Vec::new();
                    while let Some(module) =
                        modules.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                    {
                        match within(15, in_repository(compiler).arg("test").arg(module)) {
                            Ok(run) if run.status.success() => {}
                            Ok(run) => {
                                let errors = String::from_utf8_lossy(&run.stderr);
                                failed.push(format!("{}: {errors}", module.display()));
                            }
                            Err(why) => failed.push(format!("{} {why}", module.display())),
                        }
                    }
                    failed
                })
            })
            .collect();
        let joined = workers
            .into_iter()
            .flat_map(|worker| worker.join().unwrap());
        joined.collect()
    });
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// Tests with parameters and `#replace(…)`: it tries the values that the toolchain does, and finds
/// the same smallest ones that fail.
#[test]
fn its_tests_try_the_same_values() {
    let Some(compiler) = stage_1() else {
        return;
    };
    for name in ["values_hold", "values_fail", "replaced"] {
        let path = format!("crates/super-cli/tests/fixtures/{name}.sr");
        let of = |program: &Path| {
            let run = within(5, in_repository(program).args(["test", &path])).unwrap();
            let text = String::from_utf8_lossy(&[run.stdout, run.stderr].concat()).into_owned();
            let mut found = text.lines().filter(|line| line.starts_with("fails for"));
            let found: Vec<String> = found.by_ref().map(str::to_owned).collect();
            (run.status.success(), found, text)
        };
        let ours = of(compiler);
        let wanted = of(Path::new(env!("CARGO_BIN_EXE_super")));
        assert_eq!((ours.0, &ours.1), (wanted.0, &wanted.1), "{}", ours.2);
    }
}

#[test]
fn its_errors_say_where() {
    let Some(compiler) = stage_1() else {
        return;
    };
    for (name, error) in [
        ("open_brace", "3:1: error: expected expression near `}`"),
        ("unknown_name", "3:11: error: undefined name `nowhere`"),
    ] {
        let path = format!("{PROGRAMS}/{name}.sr");
        let run = in_repository(compiler)
            .args(["emit", &path])
            .output()
            .unwrap();
        assert_eq!(run.status.code(), Some(1), "{name}");
        assert!(run.stdout.is_empty(), "{name}");
        let errors = String::from_utf8_lossy(&run.stderr);
        assert_eq!(errors.trim_end(), format!("{path}:{error}"));
    }
}

/// A value of unknown type is tested wherever it gets to a place that declares a type: as an
/// argument, also of a function that is a value, in a field, in a list or a map, in a channel.
#[test]
fn no_value_of_another_type_gets_to_a_declared_place() {
    let Some(compiler) = stage_1() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let source = format!("{BACKENDS}/values_of_unknown_type.sr");
    let (theirs, ours) = (
        program_in(dir.path(), "theirs"),
        program_in(dir.path(), "ours"),
    );
    let toolchain = env!("CARGO_BIN_EXE_super");
    let mut build = in_repository(toolchain);
    succeeded(
        build
            .args(["build", "--release", &source, "-o"])
            .arg(&theirs),
    );
    succeeded(in_repository(compiler).args(["build", &source]).arg(&ours));
    for at in 0..31 {
        let at = at.to_string();
        let mut vm = in_repository(toolchain);
        vm.args(["run", &source, "--", &at]);
        let mut programs = [vm, in_repository(&theirs), in_repository(&ours)];
        for (way, program) in programs.iter_mut().enumerate() {
            let run = program.args((way > 0).then_some(&at)).output().unwrap();
            let error = String::from_utf8_lossy(&run.stderr);
            assert!(
                run.stdout.is_empty() && !run.status.success(),
                "{at} {way}: {error}"
            );
            let wanted = match at.as_str() {
                "7" => "error: cannot compare ",
                _ => "error: expected `",
            };
            assert!(error.starts_with(wanted), "{at} {way}: {error}");
        }
    }
}

/// Where the type of a value shows only when the program runs, its method gets only what it asks
/// for, and leaves only what was asked for where it changes something.
#[test]
fn methods_found_while_running_test_what_they_get() {
    let Some(compiler) = stage_1() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let source = format!("{BACKENDS}/found_while_running.sr");
    let (theirs, ours) = (
        program_in(dir.path(), "theirs"),
        program_in(dir.path(), "ours"),
    );
    let toolchain = env!("CARGO_BIN_EXE_super");
    let mut build = in_repository(toolchain);
    succeeded(
        build
            .args(["build", "--release", &source, "-o"])
            .arg(&theirs),
    );
    succeeded(in_repository(compiler).args(["build", &source]).arg(&ours));
    for (at, expected) in [
        "`[i64]`",
        "`{str: i64}`",
        "`i8`, found `500`",
        "`Color`, found `str`",
        "`Item`, found `Other`",
        "`Other`, found `Item`",
        "`[str]`",
    ]
    .iter()
    .enumerate()
    {
        let at = at.to_string();
        let mut vm = in_repository(toolchain);
        vm.args(["run", &source, "--", &at]);
        let mut programs = [vm, in_repository(&theirs), in_repository(&ours)];
        for (way, program) in programs.iter_mut().enumerate() {
            let run = program.args((way > 0).then_some(&at)).output().unwrap();
            let error = String::from_utf8_lossy(&run.stderr);
            assert!(
                run.stdout.is_empty() && !run.status.success(),
                "{at} {way}: {error}"
            );
            let wanted = format!("error: expected {expected}");
            assert!(error.starts_with(&wanted), "{at} {way}: {error}");
        }
    }
}

/// `check` finds every mistake of a program, and nothing is wrong with the ones that run.
#[test]
fn its_checker_finds_what_is_wrong() {
    let Some(compiler) = stage_1() else {
        return;
    };
    for (name, mistakes) in [
        (
            "wrong_types",
            &[
                "19:5: error: non-exhaustive `when` on sum type; missing `Dot`",
                "30:23: error: expected `i64`, found `str`",
                "31:5: error: `fail` in a function that returns `i64`",
                "35:11: error: undefined name `nowhere`",
                "36:11: error: `twice` takes 1 argument, found 2",
                "37:17: error: expected `i64`, found `str`",
                "38:11: error: unknown field `z` on `Point`",
                "39:23: error: `Point` has no field `w`",
                "40:11: error: missing field `x` in `Point`",
                "42:9: error: expected `i64`, found `str`",
                "43:17: error: expected `f64`, found `str`",
                "44:17: error: expected `i64`, found `str?`",
                "45:11: error: expected `i64`, found `i64!` (fallible value)",
                "47:5: error: cannot mutate without `@`",
                "48:11: error: no function or method named `shout`",
                "49:11: error: `Shape` has no case or constant `Round`",
                "50:11: error: variant `Square` expects 1 field(s), found 2",
                "51:8: error: expected `bool`, found `i64`",
                "52:18: error: expected `i64`, found `str`",
                "53:9: error: cannot loop over `i64`",
                "54:11: error: expected a function, found `i64`",
                "55:31: error: undefined name `missing`",
                "56:11: error: `Point` is a type, not a value",
                "57:12: error: undefined type `Nothing`",
                "58:11: error: `str` has no `abs`",
                "59:11: error: cannot loop over `i64`",
                "60:11: error: `sum` takes 0 arguments, found 1",
                "61:11: error: `to_str` takes 0 arguments, found 1",
                "62:11: error: `duration` has no `len`",
                "63:11: error: `sum` has no meaning for values of type `str`",
                "65:5: error: a `shared` cell changes with `+=` and `-=`, not with `*=`",
                "66:13: error: expected `shared i64`, found `i64`",
                "68:16: error: expected `str?`, found `i64`",
                "69:11: error: this `bool` is never missing, so what follows `or` is never used",
                "70:11: error: this `i64` is never missing, so what follows `or` is never used",
            ][..],
        ),
        (
            "wrong_uses",
            &[
                "24:19: error: `direct` uses `clock`, but declares `#uses(net)`: `timed` → `monotonic_ns` → `host.sys_mono_ns`",
                "27:19: error: `as_value` uses `clock`, but declares `#uses()`: `timed` → `monotonic_ns` → `host.sys_mono_ns`",
                "30:16: error: `kept` uses `console`, but declares `#uses()`: `print`",
                "33:34: error: `any_shape` uses `console`, but declares `#uses()`: `Loud.shown` → `print`",
                "37:13: error: `with_drop` uses `clock`, but declares `#uses()`: `Timer.drop` → `monotonic_ns` → `host.sys_mono_ns`",
                "42:23: error: `by_default` uses `clock`, but declares `#uses()`: `monotonic_ns` → `host.sys_mono_ns`",
                "45:22: error: `raw` uses `native`, but declares `#uses()`: `host.sys_abs`",
                "49:14: error: `dials` uses `net`, but declares `#uses(clock, files)`: `TcpStream.connect` → `socket_tcp_connect` → `host.sys_tcp_connect`",
            ][..],
        ),
        (
            "wrong_claims",
            &[
                "3:5: error: `#invariant` outside of a loop",
                "6:20: error: expected `bool`, found `i64`",
                "7:20: error: expected `i64`, found `str`",
                "8:20: error: `#invariant` changes a variable",
                "9:20: error: undefined name `missing`",
            ][..],
        ),
        (
            "busy_claims",
            &[
                "13:20: error: `#invariant` changes a variable",
                "17:20: error: `#invariant` changes a variable",
                "21:20: error: `#invariant` changes a variable",
                "22:20: error: `#invariant` jumps somewhere else",
                "26:20: error: `#invariant` jumps somewhere else",
                "30:20: error: `#invariant` jumps somewhere else",
                "31:20: error: `#invariant` has a claim about a loop in it",
            ][..],
        ),
        (
            "busy_contracts",
            &[
                "2:11: error: `#requires` changes a variable, but a contract only looks at values",
                "6:10: error: `#ensures` jumps somewhere else, but a contract only looks at values",
            ][..],
        ),
        (
            "busy_macros",
            &[
                "11:10: error: a condition of a contract changes a variable, but it only looks at values",
                "15:10: error: a condition of a contract changes a variable, but it only looks at values",
            ][..],
        ),
        (
            "private_names",
            &[
                "6:11: error: field 'code' on 'Safe' is file-private (marked with '-')",
                "7:11: error: method 'matches' on 'Safe' is file-private (marked with '-')",
                "8:11: error: module `safe` has no `secret`",
            ][..],
        ),
        (
            "compile_time_errors",
            &[
                "3:8: error: division of 3 by zero",
                "4:9: error: the value of `missing_one` is only known when the program runs",
                "6:1: error: `Pair` has 16 bytes, not 12",
                "13:26: error: these calls go too deep to run while compiling",
                "15:20: error: the value of `counter` is only known when the program runs",
                "24:5: error: assertion failed at 24:5",
                "  #assert(LIMIT == 4)",
                "  LIMIT == 4 = false",
                "31:9: error: the value of `n` is only known when the program runs",
                "32:15: error: cannot loop over a whole number",
                "35:11: error: a field is named by text, not by a whole number",
                "36:11: error: quoted code is put to use with `${ … }`",
                "37:10: error: index 5 is out of bounds for length 2",
            ][..],
        ),
        (
            "task_errors",
            &[
                "24:15: error: `add` changes the state `total`, but this task works on a copy of it",
                "25:17: error: `twice` changes the state `total`, but this task works on a copy of it",
                "26:15: error: `note` changes the state `log`, but this task works on a copy of it",
                "27:17: error: a task cannot change the state `total`: it works on a copy",
                "28:18: error: a task cannot change the state `log`: it works on a copy",
                "29:18: error: a task cannot change the state `at`: it works on a copy",
                "30:17: error: a task cannot change the state `at`: it works on a copy",
                "32:14: error: a task cannot change the state `log`: it works on a copy",
                "34:28: error: `add` changes the state `total`, but this task works on a copy of it",
                "40:23: error: expected `i64`, found `str`",
                "42:15: error: expected `i64`, found `str`",
                "44:37: error: expected `i64`, found `i64?` (optional value)",
            ][..],
        ),
        (
            "route_errors",
            &[
                "8:1: error: two handlers for `GET /a`",
                "11:1: error: the handler `third` takes 2 parameters",
            ][..],
        ),
        (
            "lost_changes",
            &[
                "10:31: error: this changes a copy of `n`, and the change is lost; function values and tasks capture copies",
                "12:20: error: this changes a copy of `log`, and the change is lost; function values and tasks capture copies",
                "15:17: error: this changes a copy of `counter`, and the change is lost; function values and tasks capture copies",
                "20:10: error: this changes `xs`, and the end of the `for @` loop over it undoes that",
            ][..],
        ),
        ("tasks", &[][..]),
        ("traits", &[][..]),
    ] {
        let path = format!("{PROGRAMS}/{name}.sr");
        let run = in_repository(compiler)
            .args(["check", &path])
            .output()
            .unwrap();
        let errors = String::from_utf8_lossy(&run.stderr).replace(&format!("{path}:"), "");
        let errors: Vec<_> = errors.lines().collect();
        assert_eq!(errors, mistakes, "{name}");
        assert_eq!(run.status.success(), mistakes.is_empty(), "{name}");
    }
}

/// `real_window.rs` does the same with the programs of the other compiler.
#[test]
#[ignore = "opens a window"]
fn its_programs_open_windows() {
    let Some(stage_1) = stage_1() else { return };
    let dir = tempfile::tempdir().unwrap();
    let program = program_in(dir.path(), "window");
    succeeded(
        in_repository(stage_1)
            .args(["build", "crates/super-cli/tests/fixtures/real_window.sr"])
            .arg(&program),
    );
    let run = in_repository(&program).env_remove("SUPER_GUI").output();
    let run = run.unwrap();
    let [text, errors] = [&run.stdout, &run.stderr].map(|bytes| String::from_utf8_lossy(bytes));
    assert!(run.status.success(), "{text}{errors}");
    let expected = "a window: true\nclosed: false\nclosed: false\n\
        values: [\"Amina\", \"1\", \"40\", \"0\"]\nagain: true\nclosed: false\n";
    assert_eq!(text, expected, "{errors}");
}
