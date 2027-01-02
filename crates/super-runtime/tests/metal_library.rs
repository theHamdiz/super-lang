//! The C library that programs without a system bring along, next to the one of this system.
//! Needs Linux on x86-64 with GCC, `objcopy` and libquadmath, and is skipped elsewhere.

use std::path::Path;
use std::process::Command;

fn output_of(command: &mut Command) -> Option<(bool, String)> {
    let out = command.output().ok()?;
    let text = [out.stdout, out.stderr].concat();
    Some((
        out.status.success(),
        String::from_utf8_lossy(&text).to_string(),
    ))
}

/// Compile the library with `m_` before each name, link `tests/metal/{name}.c` to it, and run that.
fn compare(name: &str, flags: &[&str], libraries: &[&str]) {
    let tools = ["gcc", "objcopy"].map(|tool| Command::new(tool).arg("--version").output());
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) || tools.iter().any(Result::is_err) {
        eprintln!("skipping: needs Linux on x86-64, gcc and objcopy");
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let metal = root.join("src/c_emit/metal");
    let dir = tempfile::tempdir().unwrap();
    let (object, program) = (dir.path().join("ours.o"), dir.path().join("test"));
    // The runtime comes before these files in a program, with its header.
    let whole = dir.path().join("ours.c");
    let text = ["libc.h", "math.c", "libc.c"]
        .map(|file| std::fs::read_to_string(metal.join(file)).unwrap());
    std::fs::write(&whole, text.join("\n")).unwrap();
    let (built, said) = output_of(
        Command::new("gcc")
            .args([
                "-std=gnu2x",
                "-O2",
                "-ffreestanding",
                "-ffp-contract=off",
                "-c",
            ])
            .args(["-fno-stack-protector", "-U_FORTIFY_SOURCE"])
            .args(flags)
            .arg(&whole)
            .arg("-o")
            .arg(&object),
    )
    .unwrap();
    assert!(built, "{said}");
    let renamed = Command::new("objcopy")
        .arg("--prefix-symbols=m_")
        .arg(&object)
        .status();
    assert!(renamed.unwrap().success());
    let (built, said) = output_of(
        Command::new("gcc")
            .args(["-std=gnu2x", "-O1", "-w"])
            .arg(root.join(format!("tests/metal/{name}.c")))
            .arg(&object)
            .arg("-o")
            .arg(&program)
            .arg("-Wl,--defsym=m_super_heap_end=m_super_heap_start+0x4000000")
            .args(libraries),
    )
    .unwrap();
    if !built && said.contains("quadmath") {
        eprintln!("skipping: no libquadmath");
        return;
    }
    assert!(built, "{said}");
    let (right, said) = output_of(&mut Command::new(&program)).unwrap();
    assert!(right, "{said}");
}

#[test]
fn every_function_of_mathematics_gives_the_nearest_number() {
    compare("math", &[], &["-lquadmath", "-lm"]);
}

/// Processors without an instruction for square roots.
#[test]
fn square_roots_without_an_instruction() {
    compare("math", &["-DSUPER_SOFT_SQRT"], &["-lquadmath", "-lm"]);
}

#[test]
fn text_memory_and_order_are_those_of_the_system() {
    compare("libc", &[], &["-lm"]);
}
