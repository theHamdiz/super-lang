//! Projects with dependencies: the same work with both toolchains, in two directories.

use super::{in_repository, stage_1};
use std::fs;
use std::path::Path;
use std::process::Command;

const REGISTRY_1: &str = "+old() : i64 => 1\n";
const REGISTRY_2: &str = "+old() : i64 => 15\n";
const GEO: &str = "/// Area.\n+area(w: i64, h: i64) : i64 => w * h\n\n+stamp() : i64 {\n    print(\"x\")\n    3\n}\n";
const APP: &str = "use geo.{area, stamp}\nuse geo.more.{deep}\nuse shelf\nuse tool\n\n\
    +main() {\n    print(\"{area(2, 3)} {deep(1)} {tool.twice(4)} {shelf.old()} {stamp()}\")\n}\n\n\
    test \"a\" {\n    assert_eq(area(2, 2), 4)\n}\n";

/// Works with `program` in `dir`, and writes down what happens.
struct Work<'a> {
    program: &'a Path,
    dir: &'a Path,
    log: String,
}

impl Work<'_> {
    /// Runs the program in `place` and keeps what it says, without what depends on the directory or only tells
    /// how far it is.
    fn run(&mut self, place: &str, args: &[&str]) {
        let run = in_repository(self.program)
            .args(args)
            .current_dir(self.dir.join(place))
            .env("HOME", self.dir.join("home"))
            .output()
            .unwrap();
        self.log += &format!("$ {}\n", args.join(" "));
        for text in [&run.stdout, &run.stderr] {
            for line in String::from_utf8_lossy(text).lines() {
                let steps = [
                    "Resolving",
                    "Parsing",
                    "Checking",
                    "Emitting",
                    "Compiling",
                    "-->",
                    "|",
                    "=",
                ];
                let plain = line.trim_start();
                if steps.iter().any(|step| plain.starts_with(step)) || plain.is_empty() {
                    continue;
                }
                let line = line.replace('\\', "/");
                let dir = self.dir.to_str().unwrap().replace('\\', "/");
                self.log += &format!("{}\n", line.replace(&dir, "DIR"));
            }
        }
        self.log += &format!("ok: {}\n", run.status.success());
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.dir.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn change(&self, path: &str, from: &str, to: &str) {
        let text = fs::read_to_string(self.dir.join(path)).unwrap();
        assert!(text.contains(from), "{path} has no {from:?}:\n{text}");
        self.write(path, &text.replacen(from, to, 1));
    }

    /// Keeps a file, where a commit is only said to be one.
    fn show(&mut self, path: &str) {
        let text = fs::read_to_string(self.dir.join(path)).unwrap();
        self.log += &format!("== {path}\n");
        for line in text.lines() {
            let line = if line.starts_with("commit = ") {
                "commit"
            } else {
                line
            };
            let dir = self.dir.to_str().unwrap().replace('\\', "/");
            self.log += &format!("{}\n", line.replace(&dir, "DIR"));
        }
    }

    fn git(&self, args: &[&str]) {
        let run = Command::new("git")
            .args(["-c", "user.name=a", "-c", "user.email=a@example.com"])
            .args(["-c", "core.autocrlf=false", "-c", "init.defaultBranch=main"])
            .args(args)
            .current_dir(self.dir.join("tool.git"))
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
    }
}

/// All of it. What it gives is the same for both.
fn session(program: &Path) -> String {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    // What Windows gives here begins with `\\?\`, which C compilers do not take.
    let root = Path::new(root.to_str().unwrap().trim_start_matches(r"\\?\")).to_owned();
    let mut work = Work {
        program,
        dir: &root,
        log: String::new(),
    };
    for args in [
        &["new", "app"][..],
        &["new", "geo", "--lib"],
        &["new", "kit", "--macro"],
        &["new", "shelf", "--lib"],
        &["new", "app"],
    ] {
        work.run("", args);
    }
    for path in [
        "app/Pod.toml",
        "app/src/main.sr",
        "app/.gitignore",
        "geo/Pod.toml",
        "geo/src/lib.sr",
        "kit/Pod.toml",
        "kit/src/macros.sr",
    ] {
        work.show(path);
    }
    work.write("geo/src/lib.sr", GEO);
    work.write("geo/src/more.sr", "+deep(n: i64) : i64 => n + 1\n");

    // Two versions in the registry.
    work.write("shelf/src/lib.sr", REGISTRY_1);
    work.run("shelf", &["publish"]);
    work.change(
        "shelf/Pod.toml",
        "version = \"0.1.0\"",
        "version = \"0.1.5\"",
    );
    work.write("shelf/src/lib.sr", REGISTRY_2);
    work.run("shelf", &["publish"]);
    work.run("shelf", &["publish"]);

    // A git repository, where what comes after the tag is not taken.
    work.write(
        "tool.git/Pod.toml",
        "[pod]\nname = \"tool\"\nversion = \"1.0.0\"\nkind = \"lib\"\n",
    );
    work.write("tool.git/src/lib.sr", "+twice(n: i64) : i64 => n * 2\n");
    for args in [
        &["init", "-q"][..],
        &["add", "-A"],
        &["commit", "-qm", "one"],
        &["tag", "v1"],
    ] {
        work.git(args);
    }
    work.write("tool.git/src/lib.sr", "+twice(n: i64) : i64 => n * 200\n");
    work.git(&["commit", "-qam", "two"]);

    let slash = if cfg!(windows) { "/" } else { "" };
    let address = format!(
        "file://{slash}{}/tool.git",
        root.to_str().unwrap().replace('\\', "/")
    );
    let wanted =
        format!("[dependencies]\nshelf = \"0.1\"\ntool = {{ git = \"{address}\", tag = \"v1\" }}");
    work.change("app/Pod.toml", "[dependencies]", &wanted);
    work.write("app/src/main.sr", APP);
    work.run("app", &["add", "../geo"]);
    work.run("app", &["fetch"]);
    work.show("app/Pod.toml");
    work.show("app/Pod.lock");
    work.run("app", &["run"]);

    // What `geo` may use is only what `Pod.toml` says.
    work.change("app/Pod.toml", ", uses = [\"console\"]", "");
    work.run("app", &["check"]);
    let message = "the pod `geo` uses `console`, which `Pod.toml` does not grant it";
    assert!(work.log.contains(message), "{}", work.log);
    work.log.truncate(work.log.rfind("$ check").unwrap());

    work.run("app", &["remove", "geo"]);
    work.run("app", &["remove", "geo"]);
    work.run("app", &["vendor"]);
    for path in ["app/vendor/shelf/src/lib.sr", "app/vendor/tool/src/lib.sr"] {
        work.show(path);
    }
    for args in [&["remove", "shelf"][..], &["remove", "tool"], &["update"]] {
        work.run("app", args);
    }
    work.write("app/target/dev/app", &"x".repeat(2000));
    work.write("app/target/release/deps/app", "xyz");
    work.run("app", &["clean", "--debug"]);
    work.run("app", &["clean", "-r"]);
    work.write("app/target/debug/app", "x");
    work.run("", &["clean", "app"]);
    work.run("app", &["clean"]);
    assert!(!work.dir.join("app/target").exists());
    for path in ["app/Pod.toml", "app/Pod.lock"] {
        work.show(path);
    }
    work.log
}

#[test]
fn both_work_with_projects_the_same_way() {
    let Some(compiler) = stage_1() else {
        return;
    };
    let (theirs, ours) = (session(super::tools::rust()), session(compiler));
    for (theirs, ours) in theirs.lines().zip(ours.lines()) {
        assert_eq!(theirs, ours, "the Rust toolchain is on the left");
    }
    assert_eq!(theirs.lines().count(), ours.lines().count());
    assert!(ours.contains("6 2 8 15 3"), "{ours}");
}
