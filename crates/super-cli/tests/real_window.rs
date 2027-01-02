//! Programs with a window on a real screen. The other tests draw without one.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn repository() -> PathBuf {
    // Not `canonicalize`: on Windows, C compilers do not take what it gives.
    let mut parts = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors();
    parts.nth(2).unwrap().to_owned()
}

fn plain(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut command = Command::new(program);
    command
        .env("SUPER_STD", repository().join("stdlib"))
        .env_remove("SUPER_GUI")
        .stdin(std::process::Stdio::null());
    command
}

fn source() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/real_window.sr")
}

/// The program in the VM and as a native one, which is built into `dir`.
fn both(dir: &Path) -> [Command; 2] {
    let native = dir.join(format!("window{}", std::env::consts::EXE_SUFFIX));
    let built = plain(env!("CARGO_BIN_EXE_super"))
        .args(["build", "--release", "-o"])
        .args([&native, &source()])
        .output()
        .unwrap();
    assert!(built.status.success(), "{}", texts(&built));
    let mut vm = plain(env!("CARGO_BIN_EXE_super"));
    vm.arg("run").arg(source()).arg("--");
    [vm, plain(native)]
}

fn texts(run: &Output) -> String {
    let [stdout, stderr] = [&run.stdout, &run.stderr].map(|bytes| String::from_utf8_lossy(bytes));
    format!("{}\n{stdout}{stderr}", run.status)
}

#[test]
#[cfg(target_os = "linux")]
fn without_a_screen_a_program_says_so_and_ends() {
    let dir = tempfile::tempdir().unwrap();
    for mut command in both(dir.path()) {
        let run = command
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .output()
            .unwrap();
        let text = texts(&run);
        assert!(run.status.success(), "{text}");
        assert!(text.contains("a window: false"), "{text}");
        let told = text.matches("gui: no display, window not opened").count();
        assert_eq!(told, 1, "{text}");
    }
}

/// Nothing is set that asks for a window: a screen is enough.
#[test]
#[ignore = "opens a window"]
fn a_window_opens_and_shows_a_drawing_and_controls() {
    let dir = tempfile::tempdir().unwrap();
    for mut command in both(dir.path()) {
        let text = texts(&command.output().unwrap());
        let lines: Vec<&str> = text.lines().filter(|line| line.contains(": ")).collect();
        let expected = [
            "a window: true",
            "closed: false",
            "closed: false",
            "values: [\"Amina\", \"1\", \"40\", \"0\"]",
            "again: true",
            "closed: false",
        ];
        for (at, line) in expected.iter().enumerate() {
            assert!(
                lines.iter().any(|l| l == line),
                "line {at}, {line}:\n{text}"
            );
        }
        assert_eq!(text.matches("closed: false").count(), 3, "{text}");
    }
}

/// What the person at the screen does ends the program's loop, and the next window opens.
#[test]
#[cfg(windows)]
#[ignore = "opens a window"]
fn a_closed_window_is_noticed() {
    let dir = tempfile::tempdir().unwrap();
    for mut command in both(dir.path()) {
        command
            .arg("20000")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let child = command.spawn().unwrap();
        let begun = std::time::Instant::now();
        // Without `/F`, it asks the window to close. Once for the drawing, once for the controls.
        for _ in 0..2 {
            std::thread::sleep(std::time::Duration::from_secs(4));
            let asked = Command::new("taskkill")
                .args(["/PID", &child.id().to_string()])
                .output()
                .unwrap();
            assert!(asked.status.success(), "{}", texts(&asked));
        }
        let run = child.wait_with_output().unwrap();
        let text = texts(&run);
        assert!(run.status.success(), "{text}");
        assert!(text.contains("closed: true"), "{text}");
        assert!(begun.elapsed().as_secs() < 18, "{text}");
    }
}
