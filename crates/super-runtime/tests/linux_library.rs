//! The C library that a Linux program brings when it only computes and prints: its heap and the
//! functions that work on many bytes at a time, tried with random sizes and places.
#![cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]

use std::process::Command;

const SOURCES: [&str; 5] = [
    include_str!("../src/c_emit/metal/libc.h"),
    include_str!("../src/c_emit/metal/math.c"),
    include_str!("../src/c_emit/metal/libc.c"),
    include_str!("../src/c_emit/metal/linux.c"),
    include_str!("fixtures/linux_library.c"),
];

#[test]
fn the_linux_library_holds() {
    let dir = std::env::temp_dir().join(format!("super-linux-library-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join("library.c");
    std::fs::write(
        &source,
        format!("#define SUPER_LINUX 1\n{}", SOURCES.concat()),
    )
    .unwrap();
    let mut processors = vec!["generic"];
    if cfg!(target_arch = "x86_64") {
        // The functions are written for 16 and for 32 bytes at a time.
        if std::is_x86_feature_detected!("avx") {
            processors.push("avx");
        }
        if std::is_x86_feature_detected!("avx2") {
            processors.push("avx2");
        }
    }
    for compiler in ["gcc", "clang"] {
        if Command::new(compiler).arg("--version").output().is_err() {
            continue;
        }
        for processor in &processors {
            for level in ["-O0", "-O3"] {
                let program = dir.join("library");
                let mut build = Command::new(compiler);
                if *processor != "generic" {
                    build.arg(format!("-m{processor}"));
                }
                let standard = super_runtime::target::driver(compiler).c23;
                let built = build
                    .arg(level)
                    .arg(format!("-std={standard}"))
                    .args(["-fwrapv", "-fPIE", "-fno-stack-protector", "-w"])
                    .args(["-fno-math-errno", "-nostdlib", "-static-pie"])
                    .arg("-o")
                    .arg(&program)
                    .arg(&source)
                    .arg("-lgcc")
                    .output()
                    .unwrap();
                let case = format!("{compiler} {level} {processor}");
                assert!(
                    built.status.success(),
                    "{case}: {}",
                    String::from_utf8_lossy(&built.stderr)
                );
                let ran = Command::new(&program)
                    .arg("an argument")
                    .env("SUPER_TEST_WORD", "a word")
                    .output()
                    .unwrap();
                let printed = String::from_utf8_lossy(&ran.stdout);
                assert!(ran.status.success(), "{case}: {} {printed}", ran.status);
                let numbers: String = (0..3000).map(|i| format!("{i}\n")).collect();
                assert_eq!(printed, numbers, "{case}");
            }
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
