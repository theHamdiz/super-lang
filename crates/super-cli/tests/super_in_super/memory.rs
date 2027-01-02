//! Programs take the memory that `docs/MEMORY_MODEL.md` calculates. The tables there are what is
//! expected here: more than that is a regression, and less means that they are out of date.

use super::{in_repository, program_in, repository, stage_1, succeeded};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// How far a number may be from the calculated one. The tables are about glibc. macOS gives a freed
/// block to whoever asks for more than half of it, and all of it counts.
const MARGIN: f64 = if cfg!(all(target_os = "linux", target_env = "gnu")) {
    0.10
} else if cfg!(target_os = "macos") {
    1.10
} else {
    0.35
};

const WAYS: [&str; 4] = ["Native", "Native, general code", "VM", "Compiler in Super"];

/// Bytes by what takes them.
type Numbers = BTreeMap<String, f64>;

/// The rows of the table whose first column is `first`: a number for each of [`WAYS`].
fn table(first: &str) -> BTreeMap<String, [f64; 4]> {
    let text = fs::read_to_string(repository().join("docs/MEMORY_MODEL.md")).unwrap();
    let cells = |line: &str| -> Vec<String> {
        let inner = line.trim().trim_matches('|');
        inner.split('|').map(|c| c.trim().to_owned()).collect()
    };
    let mut lines = text.lines().skip_while(|l| cells(l)[0] != first);
    let head = cells(lines.next().expect("the table is in docs/MEMORY_MODEL.md"));
    let columns = WAYS.map(|way| head.iter().position(|h| h == way).unwrap());
    let rows = lines.skip(1).take_while(|l| l.starts_with('|'));
    rows.map(|line| {
        let row = cells(line);
        (row[0].clone(), columns.map(|c| row[c].parse().unwrap()))
    })
    .collect()
}

/// `name: number` on each line.
fn numbers(output: &[u8]) -> Numbers {
    let text = std::str::from_utf8(output).unwrap();
    let pairs = text.lines().map(|line| line.rsplit_once(": ").unwrap());
    pairs
        .map(|(name, n)| (name.to_owned(), n.parse().unwrap()))
        .collect()
}

/// What `source` prints in each of the four ways.
fn in_all_ways(dir: &Path, compiler: &Path, source: &str) -> [Numbers; 4] {
    let native = |name: &str, boxed: bool| {
        let binary = program_in(dir, name);
        let mut build = in_repository(env!("CARGO_BIN_EXE_super"));
        if boxed {
            build.env("SUPER_BOXED_C", "1");
        }
        succeeded(
            build
                .args(["build", "--release", "-o"])
                .arg(&binary)
                .arg(source),
        );
        numbers(&succeeded(&mut in_repository(binary)))
    };
    let own = program_in(dir, "own");
    succeeded(in_repository(compiler).args(["build", source]).arg(&own));
    [
        native("typed", false),
        native("general", true),
        numbers(&succeeded(
            in_repository(env!("CARGO_BIN_EXE_super")).args(["run", source]),
        )),
        numbers(&succeeded(&mut in_repository(own))),
    ]
}

/// What is wrong with `found`, where `expected` was calculated.
fn off(expected: f64, found: f64) -> Option<&'static str> {
    // One decimal is printed.
    let margin = (expected * MARGIN).max(0.11);
    if found > expected + margin {
        Some("takes more memory than calculated")
    } else if found < expected - margin {
        Some("takes less memory than calculated; bring the expected numbers up to date")
    } else {
        None
    }
}

fn compare(source: &str, first: &str) {
    let Some(compiler) = stage_1() else {
        return;
    };
    let expected = table(first);
    let dir = tempfile::tempdir().unwrap();
    let found = in_all_ways(dir.path(), compiler, source);
    let mut wrong = Vec::new();
    for (at, way) in WAYS.iter().enumerate() {
        let names: Vec<_> = found[at].keys().collect();
        assert_eq!(names, expected.keys().collect::<Vec<_>>(), "{way}");
        for (name, row) in &expected {
            let (expected, found) = (row[at], found[at][name]);
            if let Some(why) = off(expected, found) {
                wrong.push(format!("{way}: {name} {why}: {found}, not {expected}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn values_take_the_memory_that_is_calculated() {
    compare("crates/super-cli/tests/memory_model/values.sr", "Value");
}

#[test]
fn work_takes_the_memory_that_is_calculated() {
    compare("crates/super-cli/tests/memory_model/work.sr", "Work");
}

const PEAKS: &str = "crates/super-cli/tests/memory_model/peaks.txt";

fn copy_folder(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap();
        if path.is_dir() {
            if name != "target" {
                copy_folder(&path, &to.join(name));
            }
        } else {
            fs::copy(&path, to.join(name)).unwrap();
        }
    }
}

/// A copy of `program` whose `main` may use no memory, so that it stops with what it used.
fn without_memory(program: &str, dir: &Path) -> PathBuf {
    let mut parts = program.splitn(3, '/');
    let (group, pod, file) = (parts.next(), parts.next(), parts.next());
    let folder = Path::new(group.unwrap()).join(pod.unwrap());
    copy_folder(&repository().join(&folder), &dir.join(&folder));
    let copy = dir.join(folder).join(file.unwrap());
    let source = fs::read_to_string(&copy).unwrap();
    let lines = source.lines().map(|line| {
        let starts = line.starts_with("main(") || line.starts_with("+main(");
        [if starts { "#memory(0)\n" } else { "" }, line, "\n"].concat()
    });
    fs::write(&copy, lines.collect::<String>()).unwrap();
    copy
}

/// The most bytes in use at once, as the broken limit says.
fn peak(program: &str, run: &mut Command) -> f64 {
    let out = run.output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    let found = said.split("bytes in use at once: ").nth(1);
    let digits = found.map(|rest| rest.chars().take_while(char::is_ascii_digit).collect());
    let number = digits.and_then(|digits: String| digits.parse().ok());
    number.unwrap_or_else(|| panic!("{program} did not stop at its limit: {said}"))
}

/// The peaks of `program` in native code and in the VM.
fn peaks_of(program: &str) -> [f64; 2] {
    let dir = tempfile::tempdir().unwrap();
    let source = without_memory(program, dir.path());
    let binary = program_in(dir.path(), "program");
    let mut build = in_repository(env!("CARGO_BIN_EXE_super"));
    succeeded(
        build
            .args(["build", "--release", "-o"])
            .arg(&binary)
            .arg(&source),
    );
    [
        peak(program, &mut in_repository(&binary)),
        peak(
            program,
            in_repository(env!("CARGO_BIN_EXE_super"))
                .arg("run")
                .arg(&source),
        ),
    ]
}

/// Whole programs do not come to need more than they did. After a change that is meant,
/// `SUPER_RECORD_PEAKS=1` writes the new numbers. They are about the blocks of glibc.
#[cfg_attr(
    not(all(target_os = "linux", target_env = "gnu")),
    ignore = "the numbers are those of glibc"
)]
#[test]
fn programs_take_no_more_memory_than_before() {
    let path = repository().join(PEAKS);
    let text = fs::read_to_string(&path).unwrap();
    let rows: Vec<(&str, [f64; 2])> = text
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| {
            let cells: Vec<&str> = line.split_whitespace().collect();
            (cells[0], [1, 2].map(|at| cells[at].parse().unwrap()))
        })
        .collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let found = std::sync::Mutex::new(BTreeMap::new());
    let workers = std::thread::available_parallelism().map_or(2, |n| n.get().div_ceil(2).min(8));
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                while let Some((program, _)) =
                    rows.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                {
                    let peaks = peaks_of(program);
                    found.lock().unwrap().insert(*program, peaks);
                }
            });
        }
    });
    let found = found.into_inner().unwrap();
    if std::env::var_os("SUPER_RECORD_PEAKS").is_some() {
        let notes = text.lines().filter(|line| line.starts_with('#'));
        let numbers = rows
            .iter()
            .map(|(name, _)| format!("{name:<51} {:>9} {:>9}", found[name][0], found[name][1]));
        let lines = notes.map(str::to_owned).chain(numbers);
        fs::write(&path, lines.map(|line| line + "\n").collect::<String>()).unwrap();
        return;
    }
    let mut wrong = Vec::new();
    for (program, expected) in &rows {
        for (at, way) in ["Native", "VM"].iter().enumerate() {
            let (expected, found) = (expected[at], found[program][at]);
            if let Some(why) = off(expected, found) {
                wrong.push(format!("{way}: {program} {why}: {found}, not {expected}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A tenth is what the tables allow. This is about the gate itself: it must not let more pass.
#[test]
fn an_increase_is_noticed() {
    assert_eq!(off(100.0, 100.0), None);
    assert_eq!(off(0.0, 0.1), None);
    let far = 100.0 * MARGIN + 1.0;
    assert!(off(100.0, 100.0 + far).is_some_and(|why| why.contains("more")));
    assert!(off(100.0, 100.0 - far).is_some_and(|why| why.contains("less")));
    assert!(off(0.0, 8.0).is_some_and(|why| why.contains("more")));
}
