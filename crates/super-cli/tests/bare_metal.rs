//! Programs for processors without an operating system, started in QEMU: they print what the VM
//! prints, and end the way that the machine can tell.
//!
//! A machine is left out when its emulator or a C compiler for it is missing, unless
//! `SUPER_MACHINES=aarch64,arm,riscv64,riscv32,x86_64` says that it has to be there.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const JOBS: usize = 4;
const SECONDS: u64 = 120;

struct Machine {
    name: &'static str,
    target: &'static str,
    emulator: &'static str,
    options: &'static [&'static str],
    /// The status of the emulator for a program that ends with a status.
    status: fn(i32) -> i32,
}

fn as_it_is(code: i32) -> i32 {
    code
}

/// The device for this leaves no way to say 0, so 0 turns the machine off.
fn doubled(code: i32) -> i32 {
    if code == 0 { 0 } else { code * 2 + 1 }
}

const MACHINES: [Machine; 6] = [
    Machine {
        name: "x86_64",
        target: "x86_64-unknown-none",
        emulator: "qemu-system-x86_64",
        options: &["-device", "isa-debug-exit,iobase=0xf4"],
        status: doubled,
    },
    Machine {
        name: "aarch64",
        target: "aarch64-unknown-none",
        emulator: "qemu-system-aarch64",
        options: &["-M", "virt", "-cpu", "cortex-a53", "-semihosting"],
        status: as_it_is,
    },
    Machine {
        name: "riscv64",
        target: "riscv64gc-unknown-none-elf",
        emulator: "qemu-system-riscv64",
        options: &["-M", "virt", "-bios", "none"],
        status: as_it_is,
    },
    Machine {
        name: "riscv32",
        target: "riscv32imac-unknown-none-elf",
        emulator: "qemu-system-riscv32",
        options: &["-M", "virt", "-bios", "none"],
        status: as_it_is,
    },
    Machine {
        name: "arm",
        target: "thumbv7em-none-eabihf",
        emulator: "qemu-system-arm",
        options: &["-M", "mps2-an500", "-semihosting"],
        status: as_it_is,
    },
    Machine {
        name: "arm",
        target: "thumbv7m-none-eabi",
        emulator: "qemu-system-arm",
        options: &["-M", "mps2-an385", "-semihosting"],
        status: as_it_is,
    },
];

/// The programs of `tests/backends` that need functions which only exist with a system, and what
/// the compiler says about them.
const NEED_A_SYSTEM: [(&str, &str); 11] = [
    ("builders", "are not available on"),
    ("byte_payloads", "are not available on"),
    ("condition_places", "needs the scheduler"),
    ("lent_numbers", "cannot catch it"),
    ("narrow_numbers_fail", "cannot catch it"),
    ("open_fields_fail", "cannot catch it"),
    ("plain_builders", "are not available on"),
    ("shared_cells", "needs the scheduler"),
    ("shared_in_itself", "needs the scheduler"),
    ("task_captures", "needs the scheduler"),
    ("values_of_unknown_type", "needs the scheduler"),
];

/// Programs that need more than the 4 MB that a small board has if nobody says otherwise.
const NEED_MEMORY: [&str; 4] = [
    "push_with_drop",
    "deep_values",
    "deep_releases",
    "lists_by_reference",
];

/// The first page of a machine is memory like any other, which this program expects not to be.
const DIFFERS: &str = "raw_memory";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn command(program: &str) -> Command {
    let mut command = Command::new(program);
    command.env("SUPER_STD", root().join("stdlib"));
    command.stdin(Stdio::null());
    command
}

fn build(machine: &Machine, source: &Path, out: &Path) -> Output {
    command(env!("CARGO_BIN_EXE_super"))
        .args(["build", "--release", "--target", machine.target])
        .arg(source)
        .arg("-o")
        .arg(out)
        .current_dir(out.parent().unwrap())
        .output()
        .unwrap()
}

/// The machines that can be tried here. `dir` gets a small program for each.
fn machines(dir: &Path) -> Vec<&'static Machine> {
    let wanted = std::env::var("SUPER_MACHINES").unwrap_or_default();
    let probe = dir.join("probe.sr");
    std::fs::write(&probe, "main() { print(1) }\n").unwrap();
    let there = |machine: &&Machine| {
        let emulator = command(machine.emulator).arg("--version").output();
        let missing = if emulator.is_ok_and(|out| out.status.success()) {
            let built = build(
                machine,
                &probe,
                &dir.join(format!("{}.elf", machine.target)),
            );
            let said = String::from_utf8_lossy(&built.stderr).to_string();
            (!built.status.success()).then_some(said)
        } else {
            Some(format!("no `{}`", machine.emulator))
        };
        if let Some(why) = &missing {
            assert!(
                !wanted.split(',').any(|name| name == machine.name),
                "{}: {why}",
                machine.target
            );
            eprintln!("skipping {}: {why}", machine.target);
        }
        missing.is_none()
    };
    MACHINES.iter().filter(there).collect()
}

/// Start `kernel`. Its status and everything that it printed; no status if it does not end.
fn boot(machine: &Machine, kernel: &Path) -> (Option<i32>, String) {
    let printed = kernel.with_extension("txt");
    let mut child = command(machine.emulator)
        .args(machine.options)
        .args(["-display", "none", "-monitor", "none", "-no-reboot"])
        .arg("-serial")
        .arg(format!("file:{}", printed.display()))
        .arg("-kernel")
        .arg(kernel)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let end = Instant::now() + Duration::from_secs(SECONDS);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status.code();
        }
        if Instant::now() > end {
            child.kill().unwrap();
            child.wait().unwrap();
            break None;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let bytes = std::fs::read(&printed).unwrap_or_default();
    (status, String::from_utf8_lossy(&bytes).to_string())
}

/// Text without the places in the source that the VM shows below an error.
fn without_places(text: &str) -> String {
    let mut lines = text.lines();
    let mut kept = String::new();
    while let Some(line) = lines.next() {
        if line.starts_with("  --> ") {
            lines.next();
        } else {
            kept += line;
            kept.push('\n');
        }
    }
    kept
}

/// What is wrong with the program at `source` on `machine`, if anything.
fn difference(machine: &Machine, source: &Path, dir: &Path) -> Option<String> {
    let stem = source.file_stem().unwrap().to_str().unwrap();
    let label = format!("{stem} on {}", machine.target);
    let kernel = dir.join(format!("{stem}-{}.elf", machine.target));
    let built = build(machine, source, &kernel);
    let said = String::from_utf8_lossy(&built.stderr);
    let refused = NEED_A_SYSTEM.iter().find(|(name, _)| *name == stem);
    if let Some((_, reason)) = refused {
        let right = !built.status.success() && said.contains(reason);
        return (!right).then(|| format!("{label}: should be refused\n{said}"));
    }
    if !built.status.success() {
        return Some(format!("{label}: the build failed\n{said}"));
    }
    let run = command(env!("CARGO_BIN_EXE_super"))
        .arg("run")
        .arg(source)
        .output()
        .unwrap();
    // A machine has one place to print to.
    let vm = [run.stdout, run.stderr].concat();
    let vm = without_places(&String::from_utf8_lossy(&vm));
    let (status, printed) = boot(machine, &kernel);
    let _ = std::fs::remove_file(&kernel);
    if NEED_MEMORY.contains(&stem) && machine.name == "arm" {
        let right = printed.ends_with("error: panic: out of memory\n") && status == Some(1);
        return (!right).then(|| format!("{label}: should run out of memory\n{printed}"));
    }
    let expected = run.status.code().map(machine.status);
    if status == expected && without_places(&printed) == vm {
        return None;
    }
    let differs = vm
        .lines()
        .zip(printed.lines())
        .find(|(a, b)| a != b)
        .map(|(a, b)| format!("  VM:      {a}\n  machine: {b}\n"));
    Some(format!(
        "{label}: status {status:?}, expected {expected:?}\n{}",
        differs.unwrap_or_else(|| format!("printed: {printed}"))
    ))
}

#[test]
fn programs_print_the_same_without_a_system() {
    let dir = tempfile::tempdir().unwrap();
    let machines = machines(dir.path());
    let mut work = Vec::new();
    for entry in std::fs::read_dir(root().join("crates/super-cli/tests/backends")).unwrap() {
        let path = entry.unwrap().path();
        let is_program = path.extension().is_some_and(|e| e == "sr");
        if is_program && path.file_stem().is_some_and(|stem| stem != DIFFERS) {
            work.extend(machines.iter().map(|machine| (*machine, path.clone())));
        }
    }
    let next = AtomicUsize::new(0);
    let wrong = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..JOBS {
            scope.spawn(|| {
                while let Some((machine, source)) = work.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if let Some(text) = difference(machine, source, dir.path()) {
                        wrong.lock().unwrap().push(text);
                    }
                }
            });
        }
    });
    let wrong = wrong.into_inner().unwrap();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// How a program ends, and what the machine is asked for: a status, a full stack, no memory left,
/// an address that is not there, and the clock.
#[test]
fn a_machine_tells_how_a_program_ended() {
    let dir = tempfile::tempdir().unwrap();
    // `None`: the machine itself decides about the address.
    let cases = [
        (
            "status",
            "main() : i64 {\n    print(\"seven\")\n    7\n}\n",
            7,
            "seven\n",
        ),
        (
            "stack",
            "deep(n: i64) : i64 => n == 0 ? 0 : 1 + deep(n + 1) * 3\n\
             main() {\n    print(\"go\")\n    print(deep(1))\n}\n",
            1,
            "go\nerror: panic: stack overflow\n",
        ),
        (
            "memory",
            "main() {\n    all = []\n    while true { @all.push(\"text {len(all)}\") }\n}\n",
            1,
            "error: panic: out of memory\n",
        ),
        (
            "clock",
            "use std.sys.time\nmain() {\n    begin = Instant.now()\n    sleep_ms(50)\n    \
             ms = begin.elapsed_ms()\n    print(ms >= 50 && ms < 5000)\n}\n",
            0,
            "true\n",
        ),
        (
            "refused",
            "main() {\n    print(host.sys_mem_load(6, \"i32\"))\n}\n",
            0,
            "error(\"mem: 0x6 is not a multiple of 4\")\n",
        ),
    ];
    for machine in machines(dir.path()) {
        for (name, text, code, printed) in cases {
            let source = dir.path().join(format!("{name}.sr"));
            std::fs::write(&source, text).unwrap();
            let kernel = dir.path().join(format!("{name}.elf"));
            let built = build(machine, &source, &kernel);
            let said = String::from_utf8_lossy(&built.stderr);
            assert!(built.status.success(), "{name}, {}: {said}", machine.target);
            assert_eq!(
                boot(machine, &kernel),
                (Some((machine.status)(code)), printed.to_string()),
                "{name}, {}",
                machine.target
            );
        }
        let source = dir.path().join("fault.sr");
        let text = "main() {\n    print(\"reading\")\n    \
                    print(host.sys_mem_load(0xF000_0000_0000 >> ADDRESS, \"i64\"))\n}\n";
        // Nothing is there: 0xF0000000 on a processor of 32 bits.
        let small = ["riscv32", "arm"].contains(&machine.name);
        let text = text.replace("ADDRESS", if small { "16" } else { "0" });
        std::fs::write(&source, text).unwrap();
        let kernel = dir.path().join("fault.elf");
        assert!(build(machine, &source, &kernel).status.success());
        let (status, printed) = boot(machine, &kernel);
        assert_eq!(status, Some((machine.status)(134) & 0xff), "{printed}");
        let start = "reading\nerror: panic: processor fault ";
        assert!(printed.starts_with(start), "{}: {printed}", machine.target);
    }
}

/// Without a debugger, telling one the status is itself a fault, which nobody should read about.
#[test]
fn a_program_ends_quietly_without_a_debugger() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("quiet.sr");
    std::fs::write(&source, "main() { print(\"done\") }\n").unwrap();
    for machine in machines(dir.path()) {
        if machine.name != "aarch64" {
            continue;
        }
        let kernel = dir.path().join("quiet.elf");
        assert!(build(machine, &source, &kernel).status.success());
        let alone = Machine {
            options: &["-M", "virt", "-cpu", "cortex-a53"],
            ..*machine
        };
        assert_eq!(boot(&alone, &kernel), (Some(0), "done\n".to_owned()));
    }
}

/// The example, with the memory that its `Pod.toml` gives the machine.
#[test]
fn the_example_finds_the_devices() {
    let dir = tempfile::tempdir().unwrap();
    let pod = dir.path().join("44_bare_metal");
    let from = root().join("examples/44_bare_metal");
    std::fs::create_dir_all(pod.join("src")).unwrap();
    for file in ["Pod.toml", "src/main.sr"] {
        std::fs::copy(from.join(file), pod.join(file)).unwrap();
    }
    for machine in machines(dir.path()) {
        let built = command(env!("CARGO_BIN_EXE_super"))
            .args(["build", "--release", "--target", machine.target])
            .current_dir(&pod)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&built.stderr);
        assert!(built.status.success(), "{}: {said}", machine.target);
        let kernel = pod.join(format!(
            "target/{}/release/44_bare_metal.elf",
            machine.target
        ));
        let (status, printed) = boot(machine, &kernel);
        assert_eq!(status, Some(0), "{}: {printed}", machine.target);
        assert!(printed.contains(": found\n"), "{printed}");
        assert!(printed.contains("9592 primes below 100000"), "{printed}");
    }
}

/// Another board: C functions of the program take the place of the ones that the compiler brings.
#[test]
fn a_board_brings_its_own_functions() {
    let dir = tempfile::tempdir().unwrap();
    let pod = dir.path().join("board");
    std::fs::create_dir_all(pod.join("src")).unwrap();
    std::fs::write(
        pod.join("src/main.sr"),
        "main() : i64 {\n    print(\"abc\")\n    5\n}\n",
    )
    .unwrap();
    std::fs::write(
        pod.join("board.c"),
        "#include <stddef.h>\n#include <stdint.h>\n\
         void super_bare_write(int fd, const void *bytes, size_t n) {\n  const char *p = bytes;\n  \
         while (n--) __asm__ volatile(\"outb %0, %1\" : : \"a\"((char)(*p++ ^ 1)), \"Nd\"((uint16_t)0x3f8));\n}\n\
         void super_bare_exit(int32_t status) {\n  \
         __asm__ volatile(\"outl %0, %1\" : : \"a\"(status + 10), \"Nd\"((uint16_t)0xf4));\n  \
         for (;;) {}\n}\n",
    )
    .unwrap();
    std::fs::write(
        pod.join("Pod.toml"),
        "[pod]\nname = \"board\"\nversion = \"0.1.0\"\n\n[target.x86_64-unknown-none]\n\
         link-args = [\"board.c\"]\n",
    )
    .unwrap();
    let Some(pc) = machines(dir.path())
        .into_iter()
        .find(|m| m.name == "x86_64")
    else {
        return;
    };
    let built = command(env!("CARGO_BIN_EXE_super"))
        .args(["build", "--release", "--target", pc.target])
        .current_dir(&pod)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&built.stderr);
    assert!(built.status.success(), "{said}");
    let kernel = pod.join(format!("target/{}/release/board.elf", pc.target));
    // Every letter with its lowest bit turned over: `a` is `` ` ``, the end of the line 11.
    assert_eq!(boot(pc, &kernel), (Some(31), "`cb\u{b}".to_string()));
}

/// What a machine has no room for is said before anything is compiled.
#[test]
fn a_shared_library_needs_a_system() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("lib.sr");
    std::fs::write(
        &source,
        "+twice(n: i64) : i64 => n * 2\nmain() { print(twice(2)) }\n",
    )
    .unwrap();
    let built = command(env!("CARGO_BIN_EXE_super"))
        .args([
            "build",
            "--release",
            "--shared",
            "--target",
            "riscv64gc-unknown-none-elf",
        ])
        .arg(&source)
        .current_dir(dir.path())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&built.stderr);
    assert!(!built.status.success());
    assert!(said.contains("loads no shared libraries"), "{said}");
}
