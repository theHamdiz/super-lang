//! `examples/43_super_in_super`, the compiler for Super that is written in Super: its parser
//! against the one in Rust over every program of this repository, what its programs do against
//! what they do in the VM, and that it compiles itself.

mod dump;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use super_core::{Diagnostics, Interner};
use super_frontend::lexer::Lexer;
use super_frontend::parser::Parser;

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn in_repository(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut command = Command::new(program);
    command
        .current_dir(repository())
        .env("SUPER_STD", repository().join("stdlib"))
        .stdin(Stdio::null());
    command
}

const COMPILER: &str = "examples/43_super_in_super/src/main.sr";

/// The compiler, built by the Rust toolchain. None without a C compiler that knows C23.
fn stage_1() -> Option<&'static Path> {
    static BUILT: OnceLock<Option<(tempfile::TempDir, PathBuf)>> = OnceLock::new();
    let built = BUILT.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let (probe, binary) = (dir.path().join("probe.c"), dir.path().join("stage1"));
        fs::write(&probe, "int main(void) { return nullptr != nullptr; }").unwrap();
        let cc = Command::new("cc")
            .args(["-std=gnu23", "-o"])
            .args([&binary, &probe])
            .output();
        if !cc.is_ok_and(|run| run.status.success()) {
            eprintln!("skipped: there is no C compiler");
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
            let ours = format!(
                "File {}\n{}\n",
                file.display(),
                dump::dump(&module, &source, &names)
            );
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
        let binary = dir.path().join(format!("stage{stage}"));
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
    assert!(translated[0].starts_with(b"#define"), "this is not C");
    for (code, stage) in translated.iter().zip(1..).skip(1) {
        // Not `assert_eq!`: it would print a megabyte.
        assert!(*code == translated[0], "stage {stage} differs from stage 1");
    }
}

#[test]
fn its_programs_do_what_the_vm_does() {
    let Some(compiler) = stage_1() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let own = ["conditions", "contracts", "control", "numbers", "values"]
        .map(|name| format!("crates/super-cli/tests/super_in_super/programs/{name}.sr"));
    let examples = [
        "examples/11_voxel_raycast/src/main.sr",
        "examples/18_rigidbody_sandbox/src/main.sr",
        "examples/doc_data_stack/main.sr",
        "examples/doc_errors/main.sr",
        "examples/doc_cli/main.sr",
    ];
    for program in own.iter().map(String::as_str).chain(examples) {
        let binary = dir.path().join("program");
        succeeded(
            in_repository(compiler)
                .args(["build", program])
                .arg(&binary),
        );
        let theirs = in_repository(&binary).output().unwrap();
        let vm = in_repository(env!("CARGO_BIN_EXE_super"))
            .args(["run", program])
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&theirs.stdout),
            String::from_utf8_lossy(&vm.stdout),
            "{program}"
        );
        assert_eq!(theirs.status.code(), vm.status.code(), "{program}");
    }
}

#[test]
fn its_errors_say_where() {
    let Some(compiler) = stage_1() else {
        return;
    };
    let programs = "crates/super-cli/tests/super_in_super/programs";
    for (name, error) in [
        ("open_brace", "3:1: error: expected expression near `}`"),
        ("unknown_name", "3:11: error: there is no `nowhere` here"),
        (
            "type_parameters",
            "4:11: error: a function with type parameters is not in the part of Super that this compiler translates",
        ),
        (
            "type_members",
            "2:5: error: a type or constant of a type is not in the part of Super that this compiler translates",
        ),
        (
            "compile_time",
            "1:1: error: code that runs at compile time is not in the part of Super that this compiler translates",
        ),
        (
            "missing_part",
            "2:15: error: this expression is not in the part of Super that this compiler translates",
        ),
    ] {
        let path = format!("{programs}/{name}.sr");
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
