//! Archives, installed programs and C headers: what one toolchain makes, the other one takes.

use super::{in_repository, stage_1};
use std::fs;
use std::path::{Path, PathBuf};

const MAIN: &str = "use near.{twice}\n\n+main() {\n    print(twice(21))\n}\n\n\
    test \"twice\" {\n    assert_eq(twice(4), 8)\n}\n";

const SHOP: &str = r#"use std.math.linalg
+LIMIT = -5
+RATE = 0.25
+ON = true
+TITLE = "a \"b\" ü?\n\{x}"
Month = i64 where 1 <= it && it <= 12
+Point = {
    x: f32
    -note: str = ""
}
+Empty = {
}
+Mixed = {
    a: i8
    b: i64
    c: u16
    p: Point
    class: bool
}
+State = {
    Open
    At(p: Point, n: u8)
    Long(default: u16, m: i64)
}
+Node = {
    next: Node?
    v: i64
}
+Cell[T] = {
    x: T
}
+Lists = {
    xs: [i64]
}
+place(p: Point, default: i64) : State! => State.At(p, 1)
+name() : str => "n"
+hush() { print(1) }
+count(xs: _) : i64 => len(xs)
+sum(xs: [i64]) : i64 => xs.sum()
+keys(m: {str: i64}) : i64 => len(m)
+month(m: Month) : Month => m
+many(a: i64) : i64 => a
+many(a: i64, b: i64) : i64 => a + b
+maybe(a: i64) : Mixed? => a > 0 ? Mixed{a: 1, b: 2, c: 3, p: Point{x: 1.0}, class: true} : none
+next(l: Lists) : i64 => len(l.xs)
+delete(@p: Point) { p.x = 1.0 }
+half(a: f64) => a / 2.0
+cell(c: Cell[i64]) : i64 => c.x
+each_one(f: Fn[i64, str]) : str => f(1)
private() => 1
"#;

/// Runs `program` in `dir`, which also is the home of the user. Gives whether it went well, and what it said.
fn run(program: &Path, dir: &Path, args: &[&str]) -> (bool, String) {
    let run = in_repository(program)
        .args(args)
        .current_dir(dir)
        .env("HOME", dir)
        .env("SUPER_DATA_DIR", dir.join("data"))
        .env("SUPER_INSTALL_DIR", dir.join("bin"))
        .output()
        .unwrap();
    let said = [run.stdout, run.stderr].concat();
    (
        run.status.success(),
        String::from_utf8_lossy(&said).into_owned(),
    )
}

fn done(program: &Path, dir: &Path, args: &[&str]) -> String {
    let (fine, said) = run(program, dir, args);
    assert!(fine, "{} {args:?}: {said}", program.display());
    said
}

/// A Pod with files of every kind, and some that do not belong into an archive.
fn pod(dir: &Path, name: &str) -> PathBuf {
    let root = dir.join(name);
    let manifest = format!("[pod]\nname = \"{name}\"\nversion = \"1.2.3\"\n");
    let noise: Vec<u8> = (0..70_000_u64)
        .map(|n| ((n * n * 2_654_435_761) >> 13) as u8)
        .collect();
    for (path, data) in [
        ("Pod.toml", manifest.as_bytes()),
        ("src/main.sr", MAIN.as_bytes()),
        ("src/near.sr", b"+twice(n: i64) : i64 => n * 2\n"),
        ("assets/deep/er/noise.bin", &noise),
        ("assets/empty", b""),
        ("target/old", b"no"),
        ("old.pod", b"no"),
    ] {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }
    root
}

/// The files below `dir` with what is in them, in order.
fn files(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut found = Vec::new();
    let mut open = vec![dir.to_owned()];
    while let Some(at) = open.pop() {
        for entry in fs::read_dir(&at).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                open.push(path);
            } else {
                let name = path.strip_prefix(dir).unwrap().to_str().unwrap();
                found.push((name.replace('\\', "/"), fs::read(&path).unwrap()));
            }
        }
    }
    found.sort();
    found
}

#[test]
fn each_unpacks_what_the_other_one_packed() {
    let Some(ours) = stage_1() else {
        return;
    };
    let theirs = super::tools::rust();
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut unpacked = Vec::new();
    let mut locks = Vec::new();
    for (packer, reader, archive) in [(theirs, ours, "a.pod"), (ours, theirs, "b.pod")] {
        let root = pod(dir, "box");
        let _ = fs::remove_file(root.join("Pod.lock"));
        let said = done(packer, dir, &["pod", "pack", "box", "-o", archive]);
        assert!(said.contains("green"), "{said}");
        let lock = fs::read_to_string(root.join("Pod.lock")).unwrap();
        let hash = lock.split("sha256:").nth(1).unwrap();
        let hash = format!("sha256:{}", hash.split('"').next().unwrap());
        locks.push(lock.replace(&hash, "HASH"));
        let whole = dir.join(archive);
        let whole = whole.to_str().unwrap();
        // In the Pod, its lock file says what the archive is.
        let said = done(reader, &root, &["pod", "verify", whole]);
        assert!(said.contains(&format!("verify hash: {hash}")), "{said}");
        let (fine, said) = run(reader, dir, &["pod", "verify", whole, "--hash", "sha256:0"]);
        assert!(!fine && said.contains("expected sha256:0"), "{said}");
        let to = format!("{archive}.d");
        let said = done(reader, dir, &["pod", "extract", archive, "-d", &to]);
        assert!(said.contains("extracted box 1.2.3 (format 1)"), "{said}");
        unpacked.push(files(&dir.join(to)));
    }
    assert!(unpacked[0] == unpacked[1]);
    let names: Vec<_> = unpacked[0].iter().map(|(name, _)| name.as_str()).collect();
    let wanted = [
        "Pod.toml",
        "assets/deep/er/noise.bin",
        "assets/empty",
        "pod.manifest",
        "src/main.sr",
        "src/near.sr",
    ];
    assert_eq!(names, wanted);
    assert_eq!(locks[0], locks[1]);

    // A Pod whose tests fail is no good to others.
    fs::write(dir.join("box/src/near.sr"), "+twice(n: i64) : i64 => n\n").unwrap();
    for program in [theirs, ours] {
        let (fine, said) = run(program, dir, &["pod", "pack", "box", "-o", "c.pod"]);
        assert!(!fine && said.contains("gate"), "{said}");
    }
}

/// An archive with one more file than it should have.
fn hostile(name: &str, kind: tar::EntryType) -> Vec<u8> {
    let mut archive = tar::Builder::new(Vec::new());
    let manifest = b"format = 1\nname = \"x\"\nversion = \"1.0.0\"\n";
    let entries = [
        ("pod.manifest", tar::EntryType::Regular, &manifest[..]),
        (name, kind, b"x"),
    ];
    for (name, kind, data) in entries {
        let mut header = tar::Header::new_ustar();
        // The writer would refuse such names.
        header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
        header.set_entry_type(kind);
        header.set_mode(0o644);
        let data = if kind.is_file() { data } else { b"" };
        header.set_size(data.len() as u64);
        if !kind.is_file() {
            header.set_link_name("/etc/passwd").unwrap();
        }
        header.set_cksum();
        archive.append(&header, data).unwrap();
    }
    zstd::encode_all(&archive.into_inner().unwrap()[..], 3).unwrap()
}

#[test]
fn neither_writes_outside_of_the_directory() {
    let Some(ours) = stage_1() else {
        return;
    };
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("in/here");
    fs::create_dir_all(&dir).unwrap();
    for (name, kind) in [
        ("../evil", tar::EntryType::Regular),
        ("a/../../evil", tar::EntryType::Regular),
        ("/evil", tar::EntryType::Regular),
        ("..\\evil", tar::EntryType::Regular),
        ("c:evil", tar::EntryType::Regular),
        ("link", tar::EntryType::Symlink),
        ("link", tar::EntryType::Link),
    ] {
        fs::write(dir.join("x.pod"), hostile(name, kind)).unwrap();
        for program in [super::tools::rust(), ours] {
            let (fine, said) = run(program, &dir, &["pod", "extract", "x.pod", "-d", "out"]);
            assert!(!fine && said.contains(name), "{name}: {said}");
        }
    }
    fs::remove_dir_all(&dir).unwrap();
    assert!(files(temp.path()).is_empty());
}

#[test]
fn each_manages_what_the_other_one_installed() {
    let Some(ours) = stage_1() else {
        return;
    };
    let theirs = super::tools::rust();
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    pod(dir, "box");
    let program = dir
        .join("bin")
        .join(if cfg!(windows) { "box.exe" } else { "box" });
    for (first, second) in [(theirs, ours), (ours, theirs)] {
        let said = done(first, dir, &["install", "box"]);
        assert!(said.contains("installed box 1.2.3"), "{said}");
        assert!(said.contains("is not on PATH"), "{said}");
        let run_it = std::process::Command::new(&program).output().unwrap();
        assert_eq!(run_it.stdout, b"42\n");
        let (a, b) = (done(first, dir, &["list"]), done(second, dir, &["list"]));
        assert_eq!(a.replace('\\', "/"), b.replace('\\', "/"));
        assert!(a.starts_with("box 1.2.3 "), "{a}");
        let there = done(second, dir, &["which", "box"]);
        assert_eq!(Path::new(there.trim()), program);
        // In the directory of the Pod, its name is not needed.
        let said = done(
            second,
            &dir.join("box/src"),
            &["bindgen", "near.sr", "--out", "n.h"],
        );
        assert!(said.contains("wrote n.h"), "{said}");
        done(second, dir, &["install", "box"]);
        let said = done(second, dir, &["uninstall", "box"]);
        assert!(said.contains("uninstalled box"), "{said}");
        assert!(!program.exists());
        assert!(!run(first, dir, &["which", "box"]).0);

        // A program of somebody else stays, unless one says otherwise.
        fs::write(&program, "mine").unwrap();
        let (fine, said) = run(first, dir, &["install", "box"]);
        assert!(!fine && said.contains("--force"), "{said}");
        assert_eq!(fs::read(&program).unwrap(), b"mine");
        done(first, dir, &["install", "box", "--force"]);
        done(second, dir, &["uninstall", "box"]);
    }
}

#[test]
fn both_write_the_same_headers() {
    let Some(ours) = stage_1() else {
        return;
    };
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::write(dir.join("shop.sr"), SHOP).unwrap();
    let library = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../stdlib");
    let mut sources = vec![dir.join("shop.sr")];
    // With generic types, laws that share a name with a function, many structs, and functions as arguments.
    for name in [
        "core/cache",
        "net/smtp",
        "net/http",
        "sys/proc",
        "game/physics2d",
    ] {
        sources.push(library.join(name).with_extension("sr"));
    }
    for source in sources {
        let headers = [super::tools::rust(), ours].map(|program| {
            let source = source.to_str().unwrap();
            done(program, dir, &["bindgen", source, "--out", "out.h"]);
            fs::read_to_string(dir.join("out.h")).unwrap()
        });
        for (theirs, ours) in headers[0].lines().zip(headers[1].lines()) {
            assert_eq!(theirs, ours, "{}", source.display());
        }
        assert_eq!(headers[0].len(), headers[1].len(), "{}", source.display());
    }
}
