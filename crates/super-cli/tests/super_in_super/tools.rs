//! `fmt`, `lint`, `doc` and `uses` of the compiler that is written in Super, against those of the Rust
//! toolchain: on the sources of this repository, and on copies with mistakes.

use super::{in_repository, program_in, programs, repository, stage_1};
use std::fs;
use std::path::{Path, PathBuf};

/// The same numbers on every run.
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }

    fn one_of<'a>(&mut self, all: &[&'a str]) -> &'a str {
        all[self.below(all.len() as u64) as usize]
    }
}

fn sources() -> Vec<PathBuf> {
    let mut found = Vec::new();
    for dir in ["stdlib", "examples", "crates/super-cli/tests/backends"] {
        programs(&repository().join(dir), &mut found);
    }
    found.sort();
    found
}

/// `source` with other indentation, white space at the ends of lines, and more empty lines.
fn shaken(source: &str, dice: &mut Dice) -> String {
    let mut out = String::new();
    for line in source.split_inclusive('\n') {
        if dice.below(2) == 0 {
            out.push_str(line);
            continue;
        }
        out.push_str(dice.one_of(&["", " ", "\t", "        "]));
        out.push_str(line.trim());
        out.push_str(dice.one_of(&["", " ", "\t ", "\r"]));
        out.push_str(dice.one_of(&["\n", "\n", "\n", "\n\n", "\n \n\n\n"]));
    }
    out
}

/// `source` with names, types and values that the linter has something to say about.
fn worsened(source: &str, dice: &mut Dice) -> String {
    let mut out = String::new();
    for line in source.split_inclusive('\n') {
        let indent = line.len() - line.trim_start().len();
        let (space, rest) = line.split_at(indent);
        let named = rest.starts_with(|c: char| c.is_ascii_lowercase());
        match (dice.below(60), named) {
            (0, true) if space.len() == 4 => {
                out += &format!("{space}{}{rest}", dice.one_of(&["+", "-"]));
            }
            (1, true) if indent == 0 && rest.contains('(') => {
                out += &format!("{}{}", rest[..1].to_uppercase(), &rest[1..]);
            }
            (2, _) => out += &line.replacen("(self", "(@self", 1),
            (3, _) => out += &line.replacen(" = ", " = 1 == 1 && ", 1),
            (4, _) => out += &line.replacen("for ", "for it in ", 1),
            _ => out.push_str(line),
        }
    }
    out
}

/// Writes what `change` makes of each source to `dir`, with its path in the repository.
fn copies(dir: &Path, mut change: impl FnMut(&str) -> String) -> Vec<PathBuf> {
    let root = repository();
    let copy = |path: PathBuf| {
        let to = dir.join(path.strip_prefix(&root).unwrap());
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::write(&to, change(&fs::read_to_string(&path).unwrap())).unwrap();
        to
    };
    sources().into_iter().map(copy).collect()
}

/// What `program` prints, without the line that says that it is done, and whether it found nothing. If it
/// prints nothing, what it complains about.
fn told(program: &Path, args: &[&str], paths: &[PathBuf]) -> (bool, String) {
    // Windows takes no more than 32,767 characters.
    let some = paths.chunks(100).map(|some| told_of(program, args, some));
    some.fold((true, String::new()), |(good, text), (fine, more)| {
        (good && fine, text + &more)
    })
}

fn told_of(program: &Path, args: &[&str], paths: &[PathBuf]) -> (bool, String) {
    let run = in_repository(program)
        .args(args)
        .args(paths)
        .output()
        .unwrap();
    let mut text = String::from_utf8_lossy(&run.stdout).replace("\r\n", "\n");
    if cfg!(windows) {
        // Both kinds of separators are right in a path.
        text = text.replace('\\', "/");
    }
    let kept = text
        .split_inclusive('\n')
        .filter(|line| !line.trim_start().starts_with("Finished"))
        .collect::<String>();
    if kept.is_empty() {
        return (
            run.status.success(),
            String::from_utf8_lossy(&run.stderr).into_owned(),
        );
    }
    (run.status.success(), kept)
}

pub fn rust() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_super"))
}

/// The first line that differs, for a message that can be read.
fn same(what: &str, theirs: &str, ours: &str) {
    if theirs == ours {
        return;
    }
    let mut lines = theirs.lines().zip(ours.lines()).enumerate();
    let (at, pair) = lines
        .find(|(_, (a, b))| a != b)
        .unwrap_or((theirs.lines().count().min(ours.lines().count()), ("", "")));
    panic!(
        "{what}: line {} is\n{}\nin Rust and\n{}\nin Super",
        at + 1,
        pair.0,
        pair.1
    );
}

#[test]
fn both_formatters_write_the_same() {
    let Some(ours) = stage_1() else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut dice = Dice(0x5EED);
    let files = copies(dir.path(), |source| shaken(source, &mut dice));
    let expected: Vec<_> = files
        .iter()
        .map(|file| {
            let source = fs::read_to_string(file).unwrap();
            super_frontend::format::format_source(&source).ok()
        })
        .collect();
    let taken: Vec<PathBuf> = (files.iter().zip(&expected))
        .filter(|(_, expected)| expected.is_some())
        .map(|(file, _)| file.clone())
        .collect();
    // White space within a text over several lines is part of it, and may leave no program.
    assert!(taken.len() * 10 > files.len() * 9, "{}", taken.len());
    assert!(told(ours, &["fmt"], &taken).0);
    for (file, expected) in files.iter().zip(&expected) {
        let name = file.display().to_string();
        match expected {
            Some(expected) => same(&name, expected, &fs::read_to_string(file).unwrap()),
            None => assert!(
                !told(ours, &["fmt", "--check"], std::slice::from_ref(file)).0,
                "{name}: only the formatter in Super takes it"
            ),
        }
    }
    assert!(told(ours, &["fmt", "--check"], &taken).0);
}

#[test]
fn both_linters_find_the_same() {
    let Some(ours) = stage_1() else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut dice = Dice(0xF1A7);
    let mut files = copies(dir.path(), |source| worsened(source, &mut dice));
    files.retain(|file| {
        let source = fs::read_to_string(file).unwrap();
        super_frontend::lint::lint_source(&source, &Default::default()).is_ok()
    });
    assert!(files.len() > 100, "{}", files.len());
    let (theirs, ours_say) = (
        told(rust(), &["lint"], &files),
        told(ours, &["lint"], &files),
    );
    assert!(theirs.1.lines().count() > 200, "{}", theirs.1);
    same("lint", &theirs.1, &ours_say.1);
    assert_eq!(theirs.0, ours_say.0);

    // What each of them makes of the same mistakes.
    let mended = |program: &Path| -> Vec<String> {
        let before: Vec<_> = files.iter().map(|f| fs::read(f).unwrap()).collect();
        told(program, &["lint", "--fix"], &files);
        let after = files.iter().map(|f| fs::read_to_string(f).unwrap());
        let after = after.collect();
        for (file, text) in files.iter().zip(before) {
            fs::write(file, text).unwrap();
        }
        after
    };
    let (theirs, ours) = (mended(rust()), mended(ours));
    for ((file, theirs), ours) in files.iter().zip(&theirs).zip(&ours) {
        same(&file.display().to_string(), theirs, ours);
    }
}

#[test]
fn both_describe_the_library_the_same_way() {
    let Some(ours) = stage_1() else { return };
    for dir in ["stdlib", "examples"] {
        let path = [PathBuf::from(dir)];
        let (theirs, ours) = (told(rust(), &["doc"], &path), told(ours, &["doc"], &path));
        assert!(theirs.0 && ours.0 && theirs.1.lines().count() > 1000);
        same(dir, &theirs.1, &ours.1);
    }
}

/// Where a method is called on a value of unknown type, each of them has its own idea of which types
/// may be there, so these programs are some without such calls.
#[test]
fn both_list_the_same_services() {
    let Some(ours) = stage_1() else { return };
    for name in [
        "00_hello_api",
        "01_space_shooter",
        "02_task_api",
        "04_law_verify",
        "08_kv_cache_engine",
        "09_http_load_tester",
        "14_tcp_message_broker",
        "16_resp_lru_cache",
        "19_ws_multiroom_chat",
        "27_gui_todo",
        "31_escape_service",
    ] {
        let path = [PathBuf::from("examples").join(name)];
        let lists = [rust(), ours].map(|program| {
            let (good, text) = told(program, &["uses"], &path);
            assert!(good && !text.is_empty(), "{name}: {text}");
            let mut lines: Vec<String> = (text.lines())
                .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
                .collect();
            lines.sort();
            lines.join("\n")
        });
        same(name, &lists[0], &lists[1]);
    }
}

/// Values of a type that only a call without a type shows.
#[test]
fn services_of_values_that_others_make() {
    let Some(ours) = stage_1() else { return };
    let dir = tempfile::tempdir().unwrap();
    let file = program_in(dir.path(), "main").with_extension("sr");
    let program = r#"use std.fmt.json
use std.sys.time.{monotonic_ns}
+Read = {
    id: i64
    tell(self) : i64 => monotonic_ns() * 0 + self.id
}
Kept = {
    id: i64 = 4
    tell_kept(self) : i64 => monotonic_ns() * 0 + self.id
}
Never = {
    id: i64
    tell_never(self) : i64 => monotonic_ns() * 0 + self.id
}
Case = {
    One
    Two(n: i64)
    tell_case(self) : i64 => monotonic_ns() * 0 + 9
}
kept = [Kept{}]
read(p: _) : i64 => p.tell()
held(q: _) : i64 => q.tell_kept()
case(k: _) : i64 => k.tell_case()
never(k: _) : i64 => k.tell_never()
main() {
    print(read(json_decode(Read, "\{\"id\": 3}") or none))
    print(held(kept[0]))
    print(case(Case.One))
}
"#;
    fs::write(&file, program).unwrap();
    let (good, text) = told(ours, &["uses"], &[file]);
    assert!(good, "{text}");
    let services = |name: &str| {
        let line = text
            .lines()
            .find(|line| line.starts_with(&format!("{name} ")));
        line.and_then(|line| line.split_once("  "))
            .map(|(_, rest)| rest.trim().to_owned())
    };
    for (name, expected) in [
        ("read", "clock"),
        ("held", "clock"),
        ("case", "clock"),
        ("never", "nothing"),
        ("main", "clock, console"),
    ] {
        assert_eq!(services(name).as_deref(), Some(expected), "{name}: {text}");
    }
}
