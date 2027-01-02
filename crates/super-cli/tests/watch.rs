//! `super run --watch`: the test edits the files of a program that runs.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

/// Only reached when something hangs.
const PATIENCE: Duration = Duration::from_secs(60);

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

struct Watched {
    dir: tempfile::TempDir,
    child: Child,
    lines: Receiver<String>,
    seen: Vec<String>,
}

impl Watched {
    fn start(files: &[(&str, &str)], args: &[&str]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in files {
            std::fs::write(dir.path().join(name), text).unwrap();
        }
        let mut child = Command::new(env!("CARGO_BIN_EXE_super"))
            .env("SUPER_STD", repo().join("stdlib"))
            .args(["run", "--watch"])
            .arg(dir.path().join(files[0].0))
            .arg("--")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let (tx, lines) = channel();
        let streams: [Box<dyn Read + Send>; 2] = [
            Box::new(child.stdout.take().unwrap()),
            Box::new(child.stderr.take().unwrap()),
        ];
        for stream in streams {
            let tx = tx.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(stream).lines().map_while(Result::ok) {
                    let _ = tx.send(line);
                }
            });
        }
        Self {
            dir,
            child,
            lines,
            seen: Vec::new(),
        }
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.dir.path().join(name), text).unwrap();
    }

    /// The next line with `text` in it. Everything before it is skipped.
    fn wait_for(&mut self, text: &str) -> String {
        self.wait_for_either(text, text)
    }

    fn wait_for_either(&mut self, text: &str, other: &str) -> String {
        let end = Instant::now() + PATIENCE;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let Ok(line) = self.lines.recv_timeout(left) else {
                panic!("no `{text}` or `{other}` after:\n{}", self.seen.join("\n"));
            };
            self.seen.push(line.clone());
            if line.contains(text) || line.contains(other) {
                return line;
            }
        }
    }

    /// Lines with these texts, in any order: output and messages are two streams.
    fn wait_for_both(&mut self, a: &str, b: &str) {
        let line = self.wait_for_either(a, b);
        self.wait_for(if line.contains(a) { b } else { a });
    }

    /// The number after `label` in the next line that has it.
    fn number(&mut self, label: &str) -> i64 {
        let line = self.wait_for(label);
        let rest = line.split(label).nth(1).unwrap();
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        digits.parse().unwrap_or_else(|_| panic!("{line}"))
    }

    fn has_said(&self, text: &str) -> bool {
        self.seen.iter().any(|line| line.contains(text))
    }
}

impl Drop for Watched {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

const LOOP: &str = "use std.sys.time\nstate n = 0\nstep() {\n  n += 1\n  print(\"one {n};\")\n}\n\
     +main() {\n  print(\"main starts\")\n  loop {\n    step()\n    sleep(Duration.ms(5))\n  }\n}\n";

#[test]
fn a_loop_calls_the_new_function_and_state_goes_on() {
    let mut p = Watched::start(&[("app.sr", LOOP)], &[]);
    while p.number("one ") < 5 {}
    p.write(
        "app.sr",
        &LOOP.replace("\"one {n};\"", "\"two {n}; {n * 2}\""),
    );
    let first = p.number("two ");
    assert!(first > 5, "{first}");
    let last_old = p.seen.iter().rev().find(|l| l.starts_with("one")).unwrap();
    assert_eq!(*last_old, format!("one {};", first - 1));
    let starts = p.seen.iter().filter(|l| *l == "main starts").count();
    assert_eq!(starts, 1);
}

#[test]
fn a_method_that_loops_on_a_state_goes_on_with_what_it_has() {
    let source = |step: i64| {
        format!(
            "use std.sys.time\nGame = {{\n  turn: i64\n\n  step(@self) {{\n    self.turn += {step}\n    \
             print(\"by {step} to {{self.turn}};\")\n  }}\n\n  run(@self) {{\n    loop {{\n      @self.step()\n      \
             sleep(Duration.ms(5))\n    }}\n  }}\n}}\nstate game = Game{{turn: 0}}\n+main() {{\n  @game.run()\n}}\n"
        )
    };
    let mut p = Watched::start(&[("app.sr", &source(1))], &[]);
    p.wait_for("by 1 to 5;");
    p.write("app.sr", &source(1000));
    assert!(p.number("by 1000 to ") > 1005);
    if !p.has_said("still running") && !p.has_said("reloaded") {
        p.wait_for_either("still running", "reloaded");
    }
}

#[test]
fn errors_leave_the_old_code_running() {
    let mut p = Watched::start(&[("app.sr", LOOP)], &[]);
    p.wait_for("one 2;");
    p.write("app.sr", &LOOP.replace("n += 1", "n += missing"));
    p.wait_for("undefined name `missing`");
    p.wait_for("not reloaded");
    let n = p.number("one ");
    assert!(p.number("one ") > n);
    // Compiles, and its first values cannot be computed.
    let bad = LOOP.replace("one", "worse") + "xs = [1]\nbad = xs[n + 5]\n";
    p.write("app.sr", &bad);
    p.wait_for("out of bounds");
    p.wait_for("first values of the new code");
    p.wait_for("one ");
    p.write("app.sr", &LOOP.replace("one", "good"));
    assert!(p.number("good ") > n);
    assert!(!p.has_said("worse "));
}

#[test]
fn a_program_that_ended_runs_again_with_its_state() {
    let source = |text: &str| {
        format!("P = {{\n  x: i64\n}}\nstate p = P{{x: 1}}\n+main() {{\n  p.x += 1\n  {text}\n}}\n")
    };
    let mut p = Watched::start(&[("app.sr", &source("print(\"a {p.x}\")"))], &[]);
    p.wait_for_both("a 2", "the program ended");
    p.write("app.sr", &source("print(\"b {p.x}\")"));
    p.wait_for_both("b 3", "the program ended");
    // A failure is shown with the lines of the code that runs.
    p.write("app.sr", &source("xs = [1]\n  print(\"{xs[p.x]}\")"));
    p.wait_for("out of bounds");
    p.wait_for("app.sr:8:");
    p.wait_for("print(");
    p.write(
        "app.sr",
        &source("print(\"c {p.x}\")")
            .replace("x: i64", "x: str")
            .replace("x: 1", "x: \"s\"")
            .replace("p.x += 1", "p.x += \"t\""),
    );
    p.wait_for_both("`p.x` starts again: it is `str` now, not `i64`", "c st");
}

#[test]
fn a_kept_state_meets_the_condition_as_it_is_now() {
    let source = |most: i64, limit: i64, show: &str| {
        format!(
            "Low = i64 where it <= {most}\nsmall(n: i64) : bool => n < {limit}\n\
             Small = i64 where small(it)\nP = {{\n  low: Low = 1\n  other: i64 = 7\n}}\n\
             state p = P{{}}\nstate xs: [Low] = [1]\nstate s: Small = 2\n\
             +main() {{\n  {show}\n}}\n"
        )
    };
    let set = "p.low = 50\n  p.other = 8\n  xs = [40, 50]\n  s = 60\n  print(\"set\")";
    let mut p = Watched::start(&[("app.sr", &source(100, 100, set))], &[]);
    p.wait_for_both("set", "the program ended");
    let show = |tag: &str| format!("print(\"{tag} {{p.low}} {{p.other}} {{xs}} {{s}}\")");
    p.write("app.sr", &source(100, 100, &show("a")));
    p.wait_for_both("a 50 8 [40, 50] 60", "the program ended");
    let before = p.seen.len();
    p.write("app.sr", &source(45, 100, &show("b")));
    // The last of the messages, and what the program prints, on the other stream.
    p.wait_for_both("b 1 8 [1] 60", "`xs` starts again");
    assert!(
        p.has_said("`p.low` starts again: `Low` is `i64 where it <= 45` now, which `50` is not")
    );
    let ended = |line: &String| line.contains("the program ended");
    if !p.seen[before..].iter().any(ended) {
        p.wait_for("the program ended");
    }
    // The condition reads as before, but the function in it does not.
    p.write("app.sr", &source(45, 10, &show("c")));
    p.wait_for_both("`s` starts again", "c 1 8 [1] 2");
}

#[test]
fn modules_are_watched_too_and_may_appear_later() {
    let main = "use util\nuse std.sys.time\nstate n = 0\n+main() {\n  loop {\n    n += 1\n    \
                print(label(n))\n    sleep(Duration.ms(5))\n  }\n}\n";
    let util = "+label(n: i64) : str => \"u {n};\"\n";
    let mut p = Watched::start(&[("app.sr", main), ("util.sr", util)], &[]);
    p.wait_for("u 2;");
    p.write("util.sr", &util.replace("u {n}", "v {n}"));
    assert!(p.number("v ") > 2);
    p.write("util.sr", "use more\n+label(n: i64) : str => tag(n)\n");
    p.wait_for("not reloaded");
    p.write("more.sr", "+tag(n: i64) : str => \"w {n};\"\n");
    p.wait_for("w ");
}

#[test]
fn tasks_move_on_as_well() {
    let source = |tag: &str| {
        format!(
            "use std.sys.time\n\
             tick(id: i64, n: i64) {{\n  print(\"{tag} task {{id}} at {{n}};\")\n}}\n\
             work(id: i64) {{\n  n = 0\n  loop {{\n    n += 1\n    tick(id, n)\n    sleep(Duration.ms(5))\n  }}\n}}\n\
             +main() {{\n  scope {{\n    spawn {{ work(1) }}\n    spawn {{ work(2) }}\n  }}\n}}\n"
        )
    };
    let mut p = Watched::start(&[("app.sr", &source("old"))], &[]);
    p.wait_for("old task 1 at 3;");
    p.write("app.sr", &source("new"));
    assert!(p.number("new task 1 at ") > 3);
    p.wait_for("new task 2 at ");
}

#[test]
fn the_space_shooter_keeps_its_world() {
    let source = std::fs::read_to_string(repo().join("examples/01_space_shooter/src/main.sr"));
    let source = source.unwrap();
    let mut p = Watched::start(&[("main.sr", &source)], &["--demo", "300"]);
    // One printed field: its heading and its rows. Messages may come in between.
    let shown = |p: &mut Watched, title: &str| {
        let heading = p.wait_for(title);
        let mut rows = Vec::new();
        loop {
            let line = p.wait_for_either("│", "└");
            if line.contains('└') {
                return (heading.trim().to_string(), rows);
            }
            rows.push(line);
        }
    };
    assert_eq!(shown(&mut p, "SCORE=").0, "SCORE=0 HP=3 WAVE=0");
    let (score, field) = shown(&mut p, "SCORE=");
    assert!(!score.starts_with("SCORE=0 "), "{score}");
    if !p.has_said("the program ended") {
        p.wait_for("the program ended");
    }
    // The next round shows with the new code what the round before left, and goes on from there.
    let edited = source.replace("\"SCORE=", "\"POINTS=");
    assert_ne!(edited, source);
    p.write("main.sr", &edited);
    let points = score.replace("SCORE", "POINTS");
    assert_eq!(shown(&mut p, "POINTS="), (points.clone(), field));
    assert_ne!(shown(&mut p, "POINTS=").0, points);
}

fn get(addr: &str, path: &str) -> String {
    let end = Instant::now() + PATIENCE;
    let mut stream = loop {
        match TcpStream::connect(addr) {
            Ok(stream) => break stream,
            Err(e) => assert!(Instant::now() < end, "{addr}: {e}"),
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer
}

#[test]
fn a_server_serves_new_routes_and_keeps_its_state() {
    let port = 32_100 + std::process::id() % 400;
    let addr = format!("127.0.0.1:{port}");
    let source = format!(
        "use std.net.http\nstate hits = 0\n\
         #get(\"/hit\")\nhit(_req: Request) : Response {{\n  hits += 1\n  ok(\"hits {{hits}}\")\n}}\n\
         mine(_req: Request) : Response => ok(\"mine 1\")\n\
         +main() {{\n  app = http.declared_routes()\n  @app.get(\"/mine\", mine)\n  \
         @app.serve(\"{addr}\") or err {{ print(\"{{err}}\") }}\n}}\n"
    );
    let mut p = Watched::start(&[("app.sr", &source)], &[]);
    assert!(get(&addr, "/hit").contains("hits 1"));
    assert!(get(&addr, "/late").contains("404"));
    let edited = source
        .replace("hits {hits}", "seen {hits}")
        .replace("mine 1", "mine 2")
        + "#get(\"/late\")\nlate(_req: Request) : Response => ok(\"late {hits}\")\n";
    p.write("app.sr", &edited);
    // The server takes the new code in when it calls something: at the next request.
    let end = Instant::now() + PATIENCE;
    while !get(&addr, "/late").contains("late 1") {
        assert!(Instant::now() < end, "{}", p.seen.join("\n"));
    }
    assert!(get(&addr, "/hit").contains("seen 2"));
    assert!(get(&addr, "/mine").contains("mine 2"));
    // A route that is gone is not served any more.
    p.write("app.sr", &edited.replace("#get(\"/hit\")\n", ""));
    while get(&addr, "/hit").contains("seen") {
        assert!(Instant::now() < end, "{}", p.seen.join("\n"));
    }
    assert!(get(&addr, "/late").contains("late "));
    assert!(get(&addr, "/mine").contains("mine 2"));
    p.wait_for("reloaded");

    #[cfg(unix)]
    {
        let pid = p.child.id().to_string();
        let sent = Command::new("kill").args(["-INT", &pid]).status().unwrap();
        assert!(sent.success());
        while p.child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < end + PATIENCE);
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[test]
fn only_source_can_be_watched() {
    let run = |args: &[&str]| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_super"));
        let out = c.args(args).stdin(Stdio::null()).output().unwrap();
        assert!(!out.status.success());
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    assert!(run(&["run", "--watch", "--jit", "a.sr"]).contains("cannot be used with"));
    assert!(run(&["run", "--watch", "a.superb"]).contains("needs the source"));
}
