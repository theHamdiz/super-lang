//! Memory goes back when its last holder is gone, without a collector and without help from the
//! program. The programs in `tests/memory` make far more garbage than they are allowed to keep.
#![cfg(target_os = "linux")]

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const JOBS: usize = 6;

/// Peak resident memory that a native program may reach.
const NATIVE_KB: u64 = 20 * 1024;
/// The VM carries the compiler and the standard library as well.
const VM_KB: u64 = 48 * 1024;

fn tests() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests")
}

fn programs(dir: &str) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(tests().join(dir))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "sr"))
        .collect();
    found.sort();
    assert!(!found.is_empty());
    found
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("super-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn super_command() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_super"));
    command
        .env("SUPER_STD", tests().join("../../../stdlib"))
        .stdin(Stdio::null());
    command
}

/// Whether `cc` makes programs that run with these flags.
fn cc_works(dir: &Path, flags: &[&str]) -> bool {
    let (source, out) = (dir.join("probe.c"), dir.join("probe"));
    std::fs::write(&source, "int main(void) { return 0; }").unwrap();
    let made = Command::new("cc")
        .args(flags)
        .arg(&source)
        .arg("-o")
        .arg(&out)
        .output();
    made.is_ok_and(|o| o.status.success())
        && Command::new(&out)
            .output()
            .is_ok_and(|o| o.status.success())
}

/// The highest resident size of a run, in kB. On a busy machine a short program can be over before
/// the first look at it, so it runs again then.
fn peak_kb(command: &mut Command, limit: u64) -> u64 {
    (0..50)
        .map(|_| peak_of_run(command, limit))
        .find(|peak| *peak > 0)
        .unwrap_or(0)
}

/// Run to the end. The mark that the kernel reports only ever rises, so the last look before the
/// exit misses next to nothing.
fn peak_of_run(command: &mut Command, limit: u64) -> u64 {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let status = format!("/proc/{}/status", child.id());
    let mut peak = 0;
    loop {
        if let Ok(text) = std::fs::read_to_string(&status) {
            let mark = text.lines().find_map(|l| l.strip_prefix("VmHWM:"));
            let kb = mark.and_then(|m| m.trim().trim_end_matches(" kB").parse().ok());
            peak = peak.max(kb.unwrap_or(0));
        }
        if peak > limit {
            // A program that never gives memory back could take all there is.
            child.kill().unwrap();
            child.wait().unwrap();
            return peak;
        }
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success(), "{command:?}: {status}");
            return peak;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn programs_do_not_grow_in_the_vm() {
    for source in programs("memory") {
        let peak = peak_kb(super_command().arg("run").arg(&source), VM_KB);
        assert!(peak > 0 && peak <= VM_KB, "{}: {peak} kB", source.display());
    }
}

#[test]
fn programs_do_not_grow_natively() {
    let dir = scratch("memory");
    if !cc_works(&dir, &[]) {
        eprintln!("skipping: no C compiler");
        return;
    }
    // In typed and in boxed code.
    for boxed in [false, true] {
        for source in programs("memory") {
            let out = dir.join(source.file_stem().unwrap());
            let mut build = super_command();
            if boxed {
                build.env("SUPER_BOXED_C", "1");
            }
            let built = build
                .args(["build", "--release"])
                .arg(&source)
                .arg("-o")
                .arg(&out);
            let built = built.output().unwrap();
            let log = String::from_utf8_lossy(&built.stderr);
            assert!(built.status.success(), "{}\n{log}", source.display());
            let peak = peak_kb(&mut Command::new(&out), NATIVE_KB);
            let name = source.display();
            assert!(
                peak > 0 && peak <= NATIVE_KB,
                "{name} (boxed: {boxed}): {peak} kB"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Every block is released exactly once: the sanitizers see no leak, no use after a release and
/// no release of something that is gone.
#[test]
fn native_programs_release_everything_once() {
    let dir = scratch("leaks");
    let flags = [
        "-fsanitize=address,undefined",
        "-fno-sanitize-recover=undefined",
    ];
    if !cc_works(&dir, &flags) {
        eprintln!("skipping: the C compiler has no sanitizers");
        return;
    }
    let cc = dir.join("cc");
    let script = format!(
        "#!/bin/sh\nexec /usr/bin/env cc \"$@\" -O1 {}\n",
        flags.join(" ")
    );
    std::fs::write(&cc, script).unwrap();
    std::fs::set_permissions(&cc, std::fs::Permissions::from_mode(0o755)).unwrap();
    let sources = programs("backends");
    let runs: Vec<_> = [false, true]
        .into_iter()
        .flat_map(|boxed| sources.iter().map(move |source| (source, boxed)))
        .collect();
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..JOBS {
            scope.spawn(|| {
                while let Some((source, boxed)) = runs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    releases_everything_once(&dir, &cc, source, *boxed);
                }
            });
        }
    });
    let _ = std::fs::remove_dir_all(&dir);
}

fn releases_everything_once(dir: &Path, cc: &Path, source: &Path, boxed: bool) {
    let stem = source.file_stem().unwrap().to_string_lossy();
    let out = dir.join(format!("{stem}-{boxed}"));
    let mut build = super_command();
    if boxed {
        build.env("SUPER_BOXED_C", "1");
    }
    build.args(["build", "--cc-bin"]).arg(cc);
    let built = build.arg(source).arg("-o").arg(&out).output().unwrap();
    let log = String::from_utf8_lossy(&built.stderr);
    assert!(built.status.success(), "{stem}\n{log}");
    // Several of these programs end in an error on purpose. What a call held that `outcome` saw
    // panic stays in memory, as its documentation says.
    let catches = std::fs::read_to_string(source)
        .unwrap()
        .contains("std.diag.cases");
    let leaks = if catches {
        "detect_leaks=0"
    } else {
        "detect_leaks=1"
    };
    let run = Command::new(&out)
        .env("ASAN_OPTIONS", leaks)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&run.stderr);
    assert!(
        !text.contains("Sanitizer") && !text.contains("runtime error"),
        "{stem} (boxed: {boxed})\n{text}"
    );
}
