//! The state of a loaded program, between calls and across `reload_module`.

use std::sync::{Arc, Mutex};

use super_ffi::{Engine, Report, Value};
use super_frontend::{CfgContext, analyze_next_version, analyze_project};
use super_runtime::{HostEnv, JitOptions, Session, Version, Vm};

/// An engine with one program whose files the test rewrites.
struct Live {
    dir: tempfile::TempDir,
    engine: Engine,
}

impl Live {
    fn new(source: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("app.sr"), source).unwrap();
        let mut engine = Engine::new();
        let loaded = engine.load_file(dir.path().join("app.sr"));
        loaded.unwrap_or_else(|e| panic!("{e}"));
        Self { dir, engine }
    }

    fn write(&self, name: &str, source: &str) {
        std::fs::write(self.dir.path().join(name), source).unwrap();
    }

    fn try_reload(&mut self, source: &str) -> Result<Report, String> {
        self.write("app.sr", source);
        self.engine.reload_module(self.dir.path().join("app.sr"))
    }

    fn reload(&mut self, source: &str) -> Report {
        self.try_reload(source).unwrap_or_else(|e| panic!("{e}"))
    }

    fn call(&mut self, name: &str) -> String {
        match self.engine.call_values("", name, vec![]) {
            Ok(v) => v.to_string(),
            Err(e) => format!("error: {e}"),
        }
    }
}

fn resets(report: &Report) -> Vec<&str> {
    report.reset.iter().map(|r| r.name.as_str()).collect()
}

#[test]
fn state_lives_between_calls() {
    let mut p = Live::new(
        "state n = 0\nstate log = []\nhits = shared 0\n\
         +step() : i64 {\n  n += 1\n  @log.push(\"s{n}\")\n  @hits += 2\n  return n\n}\n\
         +seen() : str => \"{n} {log} {hits.load()}\"\n",
    );
    p.call("step");
    assert_eq!(p.call("step"), "2");
    assert_eq!(p.call("seen"), "2 [\"s1\", \"s2\"] 4");
}

#[test]
fn a_reload_keeps_state_and_computes_the_rest_anew() {
    let mut p = Live::new(
        "state n = 0\nSTEP = 1\ncache = shared 0\n\
         +step() : i64 {\n  n += STEP\n  @cache += 1\n  return n\n}\n\
         +cached() : i64 => cache.load()\n",
    );
    p.call("step");
    p.call("step");
    let report = p.reload(
        "state n = 0\nSTEP = 10\ncache = shared 0\nstate fresh = 7\n\
         +step() : i64 {\n  n += STEP\n  @cache += 1\n  return n\n}\n\
         +cached() : i64 => cache.load()\n+fresh_one() : i64 => fresh\n",
    );
    assert_eq!(report.kept, ["n"]);
    assert_eq!(resets(&report), [""; 0]);
    assert_eq!(p.call("step"), "12");
    assert_eq!(p.call("cached"), "1");
    assert_eq!(p.call("fresh_one"), "7");
}

const PLAYER: &str = "Player = {\n  name: str\n  hp: i64\n}\n\
     state player = Player{name: \"ann\", hp: 100}\nstate team = [Player{name: \"bo\", hp: 50}]\n\
     +hit() {\n  player.hp -= 30\n  team[0].hp -= 1\n}\n\
     +show() : str => \"{player} {team}\"\n";

#[test]
fn struct_fields_come_and_go() {
    let mut p = Live::new(PLAYER);
    p.call("hit");
    let report = p.reload(
        "Player = {\n  hp: i64\n  speed: f64 = 1.5\n  tag: str?\n}\n\
         state player = Player{hp: 100, speed: 9.0}\nstate team = [Player{hp: 50}]\n\
         +show() : str => \"{player.hp} {player.speed} {player.tag} {team[0].hp} {team[0].speed}\"\n\
         +raw() : str => \"{player}\"\n",
    );
    assert_eq!(resets(&report), [""; 0]);
    // The `state` itself knows a speed; for the one in the list there is the declared default.
    assert_eq!(p.call("show"), "70 9 none 49 1.5");
    assert!(!p.call("raw").contains("ann"));
}

#[test]
fn a_new_field_without_a_value_starts_the_state_again() {
    let mut p = Live::new(PLAYER);
    p.call("hit");
    let report = p.reload(
        "Player = {\n  name: str\n  hp: i64\n  level: i64\n}\n\
         state player = Player{name: \"ann\", hp: 100, level: 3}\n\
         state team = [Player{name: \"bo\", hp: 50, level: 1}]\n\
         +show() : str => \"{player.hp} {player.level} {team[0].hp} {team[0].level}\"\n",
    );
    assert_eq!(p.call("show"), "70 3 50 1");
    assert_eq!(resets(&report), ["team"]);
    assert!(report.reset[0].reason.contains("level"), "{report:?}");
}

#[test]
fn types_that_changed() {
    let mut p = Live::new(
        "Box = {\n  size: i64\n  mark: i64\n}\n\
         state n = 1\nstate name = 5\nstate xs = [1, 2]\nstate box = Box{size: 2, mark: 3}\n\
         +step() {\n  n += 1\n  name += 1\n  @xs.push(3)\n  box.size = 8\n  box.mark = 9\n}\n",
    );
    p.call("step");
    let report = p.reload(
        "Box = {\n  size: f64\n  mark: str\n}\n\
         state n = 0.5\nstate name = \"none\"\nstate xs = [0.0]\n\
         state box = Box{size: 0.0, mark: \"new\"}\n\
         +show() : str => \"{n / 4.0} {name} {xs[2] / 2.0} {box.size / 16.0} {box.mark}\"\n",
    );
    assert_eq!(p.call("show"), "0.5 none 1.5 0.5 new");
    let mut lost = resets(&report);
    lost.sort_unstable();
    assert_eq!(lost, ["box.mark", "name"]);
    let name = report.reset.iter().find(|r| r.name == "name").unwrap();
    assert_eq!(name.reason, "it is `str` now, not `i64`");
}

#[test]
fn cases_of_a_sum_keep_their_meaning() {
    let mut p = Live::new(
        "Mode = {\n  Idle\n  Busy(job: str)\n  Gone\n}\n\
         state a = Mode.Busy(\"x\")\nstate b: Mode = Mode.Idle\nstate c: Mode = Mode.Idle\n\
         +go() {\n  b = Mode.Gone\n  c = Mode.Busy(\"y\")\n}\n",
    );
    p.call("go");
    let report = p.reload(
        "Mode = {\n  Starting\n  Gone\n  Busy(job: str)\n}\n\
         state a = Mode.Busy(\"x\")\nstate b: Mode = Mode.Starting\nstate c: Mode = Mode.Starting\n\
         tell(m: Mode) : str {\n  when m {\n    Mode.Starting => \"starting\"\n    \
         Mode.Gone => \"gone\"\n    Mode.Busy { job } => job\n  }\n}\n\
         +show() : str => \"{tell(a)} {tell(b)} {tell(c)}\"\n",
    );
    assert_eq!(p.call("show"), "x gone y");
    assert_eq!(resets(&report), [""; 0]);
    let report = p.reload(
        "Mode = {\n  Starting\n  Busy(job: str)\n}\n\
         state a = Mode.Busy(\"x\")\nstate b: Mode = Mode.Starting\nstate c: Mode = Mode.Starting\n",
    );
    assert_eq!(resets(&report), ["b"]);
}

#[test]
fn function_values_mean_the_same_function() {
    let source = |more: &str, twice: &str, scale: &str| {
        format!(
            "{more}Hook = {{\n  run: Fn[i64, i64]\n}}\n\
             twice(n: i64) : i64 => {twice}\n\
             state hook = Hook{{run: twice}}\nstate edited = |n| {{ n + {scale} }}\n\
             state same = |n| {{ twice(n) + 1 }}\nstate count = 0\n\
             +bump() {{\n  count += 1\n}}\n\
             +show() : str {{\n  f = hook.run\n  g = edited\n  h = same\n  \
             return \"{{f(10)}} {{g(10)}} {{h(10)}} {{count}}\"\n}}\n"
        )
    };
    let mut p = Live::new(&source("", "n * 2", "100"));
    p.call("bump");
    assert_eq!(p.call("show"), "20 110 21 1");
    // Functions in front of the old ones move every index.
    let more = "first() => 1\nsecond(a: i64) => a\nthird = |x| { x }\n";
    let report = p.reload(&source(more, "n * 3", "200"));
    assert_eq!(p.call("show"), "30 110 31 1");
    assert_eq!(report.old_functions, ["edited"]);
    // Undone: the lambda that the state holds is part of the program again.
    let report = p.reload(&source(more, "n * 4", "100"));
    assert_eq!(p.call("show"), "40 110 41 1");
    assert_eq!(report.old_functions, [""; 0]);
}

#[test]
fn a_function_that_is_gone_can_still_be_called_through_a_value() {
    let mut p = Live::new(
        "helper(n: i64) : i64 => n + 1\nold(n: i64) : i64 => helper(n) * 2\n\
         state f = old\n+run() : i64 {\n  g = f\n  return g(1)\n}\n",
    );
    assert_eq!(p.call("run"), "4");
    for round in 2..5 {
        let report = p.reload(&format!(
            "helper(n: i64) : i64 => n + {round}\nother(n: i64) : i64 => 0\n\
             state f = other\n+run() : i64 {{\n  g = f\n  return g(1)\n}}\n"
        ));
        assert_eq!(report.old_functions, ["f"]);
        assert_eq!(p.call("run"), ((1 + round) * 2).to_string());
    }
}

#[test]
fn a_function_value_with_other_parameters_does_not_fit() {
    let mut p = Live::new(
        "Hook = {\n  run: Fn[i64, i64]\n}\nadd(a: i64) : i64 => a + 1\nstate h = Hook{run: add}\n",
    );
    let report = p.reload(
        "Hook = {\n  run: Fn[i64, i64, i64]\n}\nadd(a: i64, b: i64) : i64 => a + b\n\
         state h = Hook{run: add}\n+go() : i64 {\n  f = h.run\n  return f(2, 3)\n}\n",
    );
    assert_eq!(resets(&report), ["h.run"]);
    assert_eq!(p.call("go"), "5");
}

#[test]
fn a_broken_source_changes_nothing() {
    let good = "state n = 0\n+step() : i64 {\n  n += 1\n  return n\n}\n";
    let mut p = Live::new(good);
    p.call("step");
    let e = p.try_reload("state n = 0\n+step() : i64 {\n  return missing + 1\n}\n");
    assert!(e.unwrap_err().contains("missing"));
    assert!(p.engine.last_error().contains("missing"));
    assert_eq!(p.call("step"), "2");
    // The source is fine, and its first value cannot be computed.
    let e = p.try_reload("state n = 0\nxs = [1]\nbad = xs[n + 5]\n+step() : i64 => 100\n");
    assert!(e.unwrap_err().contains("out of bounds"));
    assert_eq!(p.call("step"), "3");
    p.reload("state n = 0\n+step() : i64 {\n  n += 10\n  return n\n}\n");
    assert_eq!(p.call("step"), "13");
    assert_eq!(p.engine.last_error(), "");
}

#[test]
fn a_failed_call_leaves_the_program_usable() {
    let mut p = Live::new(
        "state n = 0\nstate xs = [1]\n\
         inner(i: i64) : i64 => xs[i]\n+bad() : i64 {\n  n += 1\n  for 0..3 {\n    inner(it * 9)\n  }\n  \
         return 0\n}\n+get() : i64 => n\n",
    );
    assert!(p.call("bad").contains("out of bounds"));
    assert!(p.call("bad").contains("out of bounds"));
    assert_eq!(p.call("get"), "2");
}

#[test]
fn the_same_name_in_two_modules() {
    let dir = tempfile::tempdir().unwrap();
    let put = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
    let main = |uses: &str| {
        format!(
            "{uses}use b\nstate n = 1\n+bump() {{\n  n += 1\n  bump_b()\n}}\n+show() : str => \"{{n}} {{get_b()}}\"\n"
        )
    };
    let b = "state n = 100\nstate extra = 0\n+bump_b() {\n  n += 10\n}\n+get_b() : i64 => n\n";
    put("b.sr", b);
    put("app.sr", &main(""));
    let mut engine = Engine::new();
    engine.load_file(dir.path().join("app.sr")).unwrap();
    engine.call_values("", "bump", vec![]).unwrap();
    // A module that is read before `b`, and has an `n` and an `extra` as well.
    put(
        "a.sr",
        "state n = -1\nstate extra = 5\n+get_a() : i64 => n + extra\n",
    );
    put(
        "app.sr",
        &main("use a\n").replace("{get_b()}", "{get_b()} {get_a()}"),
    );
    let report = engine.reload_module(dir.path().join("app.sr")).unwrap();
    assert_eq!(resets(&report), [""; 0]);
    let shown = engine.call_values("", "show", vec![]).unwrap();
    assert_eq!(shown.to_string(), "2 110 4");
}

/// A macro's own variable is not the `state` of the file that uses it, and an edit that adds one
/// leaves the `state` as it is.
#[test]
fn a_variable_of_a_macro_takes_no_state_away() {
    let mut p = Live::new("state mine = 1\n+step() : i64 {\n  mine += 1\n  return mine\n}\n");
    p.write("b.sr", "+#w { ($e:expr) => { mine = $e\n  mine + 1 } }\n");
    assert_eq!(p.call("step"), "2");
    let report = p.reload(
        "use b.{#w}\nstate mine = 1\n+step() : i64 {\n  mine += 1\n  got = #w(40)\n  return mine + got\n}\n",
    );
    assert_eq!(resets(&report), [""; 0]);
    assert_eq!(p.call("step"), "44");
}

/// A host knows functions, types and globals by the names that the source gives them, whatever
/// else in the program has these names.
#[test]
fn a_host_finds_what_shares_its_name_with_a_variable() {
    let dir = tempfile::tempdir().unwrap();
    let put = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
    let app = "use b.{#more}\nuse b\nstate hits = 1\n\
               +Pos = { x: i32  y: i32 }\n\
               +total(n: i64) : i64 => n + hits\n\
               +mixed(total: i64) : i64 => b.total(total) + #more(total)\n\
               +at(p: Pos) : i32 => p.x\n\
               +seen() : i64 => hits\n";
    let b = "+total(n: i64) : i64 => n * 10\n+only(n: i64) : i64 => n + 1\n\
             +Size = { w: i32  h: i32 }\n+area(s: Size) : i32 => s.w * s.h\n\
             +#more { ($e:expr) => { total($e) + only($e) } }\n";
    put("b.sr", b);
    put("app.sr", app);
    let mut engine = Engine::new();
    engine.load_file(dir.path().join("app.sr")).unwrap();
    let mut call = |name: &str, n: i64| {
        let result = engine.call_values("", name, vec![Value::Int(n)]);
        result.unwrap().to_string()
    };
    assert_eq!(call("total", 2), "3");
    assert_eq!(call("mixed", 2), "43");
    assert_eq!(call("only", 2), "3");
    let slots = |name: &str| engine.signature_for(name).map(|sig| sig.args.len());
    assert_eq!(slots("total"), Some(1));
    assert_eq!(slots("only"), Some(1));
    for (name, field) in [("Pos", "\"x\""), ("Size", "\"w\"")] {
        let shape = format!("{:?}", engine.parse_signature(&format!("{name}->i32")).args);
        assert!(shape.contains(field), "{name}: {shape}");
    }
    // An edit that puts a variable next to a macro takes no `state` and no function away.
    engine.call_values("", "seen", vec![]).unwrap();
    put(
        "app.sr",
        &app.replace(
            "=> hits\n",
            "{\n  hits += 1\n  only = 5\n  return hits + #more(only)\n}\n",
        ),
    );
    let report = engine.reload_module(dir.path().join("app.sr")).unwrap();
    assert_eq!(resets(&report), [""; 0]);
    let seen = engine.call_values("", "seen", vec![]).unwrap();
    assert_eq!(seen.to_string(), "58");
}

/// What an edit puts next to a `state` or a constant makes room for it: a variable, the result so
/// far of `reduce`, and a trait of the language in another file.
#[test]
fn an_edit_makes_room_for_what_runs() {
    let dir = tempfile::tempdir().unwrap();
    let put = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
    let app = "use b\n+Ord = { v: i64 }\nstate acc = 1\nstate last = Ord{v: 1}\n\
               +#bump { () => { acc += 1 } }\nshown() : str => \"{acc} {last}\"\n";
    put("b.sr", "+LIMIT = 7\n+nothing() : i64 => 1\n");
    put(
        "app.sr",
        &format!(
            "{app}+step() : str {{\n  #bump()\n  last.v += 1\n  \"{{shown()}} {{b.LIMIT}}\"\n}}\n"
        ),
    );
    let path = dir.path().join("app.sr");
    let mut engine = Engine::new();
    engine.load_file(&path).unwrap();
    let step = |engine: &mut Engine| engine.call_values("", "step", vec![]).unwrap().to_string();
    assert_eq!(step(&mut engine), "2 Ord{v: 2} 7");
    put(
        "app.sr",
        &format!(
            "{app}+step() : str {{\n  LIMIT = 3\n  #bump()\n  last.v += 1\n  \
             n = [1, 2].reduce(0, acc + it)\n  \"{{shown()}} {{b.LIMIT + LIMIT + n}}\"\n}}\n"
        ),
    );
    assert_eq!(resets(&engine.reload_module(&path).unwrap()), [""; 0]);
    assert_eq!(step(&mut engine), "3 Ord{v: 3} 13");
    put(
        "b.sr",
        "Ord = trait { cmp(self, other: _) : i64 }\n\
         C: Ord = { a: i64\n  cmp(self, other: _) : i64 => self.a - other.a }\n\
         +LIMIT = 7\n+nothing() : i64 => if C{a: 1} < C{a: 2} { 1 } else { 0 }\n",
    );
    assert_eq!(resets(&engine.reload_module(&path).unwrap()), [""; 0]);
    assert_eq!(step(&mut engine), "4 Ord{v: 4} 13");
}

/// Overloads of an imported file, a function that another file has for itself, traits of the
/// language that the program writes down, and checks between items.
#[test]
fn a_host_sees_what_the_program_exports() {
    let dir = tempfile::tempdir().unwrap();
    let put = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
    put(
        "b.sr",
        "+f(x: i64) : str => \"int {x}\"\n+f(x: str) : str => \"str {x}\"\n\
         +h(x: i64) : i64 => x + 1\n+Pt = { x: i64 }\n",
    );
    put(
        "c.sr",
        "h(x: i64) : i64 => x * 100\nPt = { y: str }\n\
         +big(x: i64) : i64 => h(x) + Pt{y: \"\"}.y.len()\n",
    );
    put(
        "app.sr",
        "use b\nuse c\nDisplay = trait { display(self) : str }\n\
         +P: Display = { x: i64\n  display(self) : str => \"<{self.x}>\" }\n\
         #assert_size(P, 8)\nQ = { x: i64  y: i64 }\n#assert_size(Q, 16)\n\
         +make(x: i64) : P => P{x: x}\n+shown(x: i64) : str => \"{make(x)}\"\n\
         +sum(x: i64) : i64 => b.h(x) + c.big(x) + Q{x: 1, y: b.Pt{x: 1}.x}.y\n",
    );
    let path = dir.path().join("app.sr");
    let mut engine = Engine::new();
    engine.load_file(&path).unwrap();
    for _ in 0..2 {
        let mut call = |name: &str, arg: Value| {
            let result = engine.call_values("", name, vec![arg]);
            result.unwrap().to_string()
        };
        assert_eq!(call("f", Value::Int(1)), "int 1");
        assert_eq!(call("h", Value::Int(1)), "2");
        assert_eq!(call("shown", Value::Int(1)), "<1>");
        assert_eq!(call("sum", Value::Int(1)), "103");
        let made = engine.call_values("", "make", vec![Value::Int(1)]).unwrap();
        assert!(matches!(&made, Value::Struct { label: Some(label), .. } if &**label == "P"));
        let shape = format!("{:?}", engine.parse_signature("Pt->i64").args);
        assert!(shape.contains("\"x\""), "{shape}");
        engine.reload_module(&path).unwrap();
    }
    let app = std::fs::read_to_string(&path).unwrap();
    put(
        "app.sr",
        &app.replace("#assert_size(Q, 16)", "#assert_size(Q, 9)"),
    );
    let wrong = engine.reload_module(&path).unwrap_err();
    assert!(
        format!("{wrong:?}").contains("16 bytes, not 9"),
        "{wrong:?}"
    );
}

#[test]
fn shared_cells_and_channels_go_on() {
    let mut p = Live::new(
        "P = {\n  x: i64\n}\nstate cell = shared P{x: 1}\nstate queue = chan[P](4)\n\
         +put() {\n  queue.send(P{x: 5})\n}\n",
    );
    p.call("put");
    let report = p.reload(
        "P = {\n  x: i64\n  y: i64 = 7\n}\nstate cell = shared P{x: 1, y: 2}\nstate queue = chan[P](4)\n\
         +show() : str {\n  got = queue.recv() or P{x: 0}\n  c = cell.load()\n  return \"{got.x} {got.y} {c.x} {c.y}\"\n}\n",
    );
    assert_eq!(resets(&report), [""; 0]);
    assert_eq!(p.call("show"), "5 7 1 7");
}

#[test]
fn many_versions_do_not_pile_up() {
    let source = |n: i64| {
        format!(
            "state total = 0\nstate f = |x| {{ x }}\n\
             +run() : i64 {{\n  f = |x| {{ x + {n} }}\n  g = f\n  total += g(1)\n  return total\n}}\n"
        )
    };
    let mut p = Live::new(&source(0));
    let mut want = 0;
    for n in 0..60 {
        p.reload(&source(n));
        want += n + 1;
        assert_eq!(p.call("run"), want.to_string());
    }
}

#[test]
fn a_reload_without_a_program_loads_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.sr");
    std::fs::write(&path, "+f() : i64 => 1\n").unwrap();
    let mut engine = Engine::new();
    engine.reload_module(&path).unwrap();
    let v = engine.call_values("", "f", vec![]).unwrap();
    assert_eq!(v, Value::Int(1));
}

#[test]
fn the_same_through_the_c_functions() {
    use std::ffi::{CStr, CString, c_char, c_void};
    use super_ffi::c_api::*;

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.sr");
    let path = CString::new(file.to_str().unwrap()).unwrap();
    // SAFETY: the engine gave the pointer, and it is used before the next call that ends it.
    let text = |p: *const c_char| unsafe { CStr::from_ptr(p) }.to_str().unwrap().to_owned();
    let engine = super_engine_new();
    let step = |engine| {
        let mut out = 0i64;
        let ret: *mut c_void = (&raw mut out).cast();
        let (module, name) = (c"a".as_ptr(), c"step".as_ptr());
        assert_eq!(
            super_call(engine, module, name, std::ptr::null_mut(), ret),
            0
        );
        out
    };
    let source = "state n = 0\nstate tag = 1\n+step() : i64 {\n  n += 1\n  return n\n}\n";
    std::fs::write(&file, source).unwrap();
    assert_eq!(super_load_file(engine, path.as_ptr()), 0);
    assert_eq!(step(engine), 1);

    std::fs::write(&file, source.replace("return n", "return oops")).unwrap();
    assert_eq!(super_reload_module(engine, path.as_ptr()), -1);
    assert!(text(super_last_error(engine)).contains("oops"));
    assert_eq!(super_reset_count(engine), 0);
    assert_eq!(step(engine), 2);

    let edited = source.replace("tag = 1", "tag = \"x\"");
    std::fs::write(&file, edited.replace("return n", "return n * 100")).unwrap();
    assert_eq!(super_reload_module(engine, path.as_ptr()), 0);
    assert_eq!(super_reset_count(engine), 1);
    assert_eq!(text(super_reset_name(engine, 0)), "tag");
    let reason = text(super_reset_reason(engine, 0));
    assert_eq!(reason, "it is `str` now, not `i64`");
    assert!(super_reset_name(engine, 1).is_null());
    assert_eq!(step(engine), 300);
    super_engine_free(engine);
}

#[test]
fn hot_functions_are_replaced_too() {
    let program = |factor| {
        format!(
            "+scaled(n: i64) : i64 {{\n  t = 0\n  for 0..n {{ t += it * {factor} }}\n  return t\n}}\n"
        )
    };
    let mut p = Live::new(&program(1));
    let sum = |p: &mut Live| {
        let args = vec![Value::Int(1000)];
        p.engine.call_values("", "scaled", args).unwrap().as_int()
    };
    for _ in 0..200 {
        assert_eq!(sum(&mut p), 499_500);
    }
    p.reload(&program(2));
    for _ in 0..200 {
        assert_eq!(sum(&mut p), 999_000);
    }
}

/// `run` goes on with the code it began with, and calls the new `step` from the moment on that
/// there is one, also when both are native code.
#[test]
fn a_running_loop_calls_the_new_version() {
    let program = |step: &str| {
        format!(
            "step(@a: _, t: i64) : i64 {{\n  a[0] += 1\n  return t + {step}\n}}\n\
             +run(k: i64) : _ {{\n  t = 0\n  a = [0; 2]\n  for i in 0..k {{\n    \
             if i == 500 {{\n      host.swap()\n      continue\n    }}\n    \
             for j in 0..3 {{ a[1] += j }}\n    \
             t = step(@a, t)\n  }}\n  a[1] = t\n  return a\n}}\n"
        )
    };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("app.sr");
    for jit in [JitOptions::OFF, JitOptions::EAGER, JitOptions::from_env()] {
        std::fs::write(&file, program("1")).unwrap();
        let first = Version::build(analyze_project(&file), None).unwrap();
        std::fs::write(&file, program("1000")).unwrap();
        let next = analyze_next_version(&file, &[], &CfgContext::host(), first.seed());
        let next = Version::build(next, Some(&first)).unwrap();
        let session = Session::new(first, |_| {});
        let mut host = HostEnv::new();
        let (offered, next) = (Arc::clone(&session), Mutex::new(Some(next)));
        let swap = move |_: &[Value]| {
            if let Some(next) = next.lock().unwrap().take() {
                offered.offer(next);
            }
            Value::Null
        };
        host.register_fn("host.swap", Arc::new(swap));
        let mut vm = Vm::following(&session, Arc::new(host)).unwrap();
        vm.set_jit(jit);
        let mut run = || vm.call_named("run", vec![Value::Int(1000)]).unwrap();
        assert_eq!(run().to_string(), "[999, 499500]", "{jit:?}");
        assert_eq!(run().to_string(), "[999, 999000]", "{jit:?}");
    }
}

/// What a C program sees: texts, structs and sums by value, errors as a status.
#[test]
fn values_cross_the_c_functions() {
    use std::ffi::{CStr, CString, c_char, c_void};
    use super_ffi::c_api::*;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Point {
        x: f32,
        y: f32,
        label: *const c_char,
    }
    #[repr(C)]
    struct Shift {
        point: Point,
        dx: f32,
        small: u8,
        wide: i16,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Paid {
        tag: u32,
        amount: f64,
        by: *const c_char,
    }
    /// Called by the program with a struct and a text; gives a text.
    unsafe extern "C" fn show(_: *mut c_void, args: *mut c_void, ret: *mut c_void) {
        #[repr(C)]
        struct Args {
            point: Point,
            sign: *const c_char,
        }
        // SAFETY: the engine passes what the signature says.
        unsafe {
            let args = &*args.cast::<Args>();
            let sign = CStr::from_ptr(args.sign).to_str().unwrap();
            assert_eq!((args.point.x, sign), (3.5, "?"));
            ret.cast::<*const c_char>().write(args.point.label);
        }
    }

    // `linalg` brings methods with the names of these functions.
    let source = "use std.math.linalg\n\
        +Point = {\n  x: f32\n  y: f32\n  label: str = \"\"\n}\n\
        +State = {\n  Open\n  Paid(amount: f64, by: str)\n}\n\
        +shift(p: Point, dx: f32, small: u8, wide: i16) : Point {\n  p.x += dx + small + wide\n  p.label = \"{p.label}!\"\n  p\n}\n\
        +find(name: str) : str? {\n  if name == \"x\" { return \"found\" }\n  none\n}\n\
        +half(n: i64) : i64! {\n  if n % 2 != 0 { fail \"{n} is odd\" }\n  n / 2\n}\n\
        +pay(s: State) : State {\n  when s {\n    State.Paid { amount, by } => State.Paid(amount * 2.0, \"{by} twice\")\n    else => State.Paid(1.0, \"cash\")\n  }\n}\n\
        +tell(p: Point) : str => host.show(p, \"?\")\n\
        +loose(x: _) => x\n";
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.sr");
    std::fs::write(&file, source).unwrap();
    let path = CString::new(file.to_str().unwrap()).unwrap();
    // SAFETY: each text is read before the next call that may end it.
    let text = |p: *const c_char| unsafe { CStr::from_ptr(p) }.to_str().unwrap().to_owned();
    let engine = super_engine_new();
    let why = || text(super_last_error(engine));
    // Bound before `Point` is known.
    let (host, name, sig) = (c"host", c"show", c"Point,str->str");
    let null = std::ptr::null_mut();
    assert_eq!(
        super_bind_fn(
            engine,
            host.as_ptr(),
            name.as_ptr(),
            Some(show),
            null,
            sig.as_ptr()
        ),
        0
    );
    assert_eq!(super_load_file(engine, path.as_ptr()), 0, "{}", why());
    let call = |name: &CStr, args: *mut c_void, ret: *mut c_void| {
        super_call(engine, c"a".as_ptr(), name.as_ptr(), args, ret)
    };

    let mut args = Shift {
        point: Point {
            x: 1.5,
            y: -2.0,
            label: c"here".as_ptr(),
        },
        dx: 2.0,
        small: 200,
        wide: -200,
    };
    let mut moved = args.point;
    assert_eq!(
        call(c"shift", (&raw mut args).cast(), (&raw mut moved).cast()),
        0,
        "{}",
        why()
    );
    assert_eq!(
        (moved.x, moved.y, text(moved.label)),
        (3.5, -2.0, "here!".into())
    );

    // The text of the last result is an argument of the next call.
    let mut said: *const c_char = std::ptr::null();
    let ret: *mut c_void = (&raw mut said).cast();
    assert_eq!(call(c"tell", (&raw mut moved).cast(), ret), 0, "{}", why());
    assert_eq!(text(said), "here!");

    let mut wanted = c"x".as_ptr();
    assert_eq!(call(c"find", (&raw mut wanted).cast(), ret), 0, "{}", why());
    assert_eq!(text(said), "found");
    wanted = c"y".as_ptr();
    assert_eq!(call(c"find", (&raw mut wanted).cast(), ret), 0);
    assert!(said.is_null());
    wanted = std::ptr::null();
    assert_eq!(call(c"find", (&raw mut wanted).cast(), ret), -1);
    assert_eq!(why(), "argument 1: a text is the null pointer");

    let (mut n, mut out) = (7i64, 0i64);
    assert_eq!(
        call(c"half", (&raw mut n).cast(), (&raw mut out).cast()),
        -1
    );
    assert_eq!((why(), out), ("7 is odd".into(), 0));
    assert_eq!(call(c"half", null, (&raw mut out).cast()), -1);

    let mut state = Paid {
        tag: 0,
        amount: 0.0,
        by: std::ptr::null(),
    };
    for (amount, by) in [(1.0, "cash"), (2.0, "cash twice")] {
        let mut next = state;
        assert_eq!(
            call(c"pay", (&raw mut state).cast(), (&raw mut next).cast()),
            0,
            "{}",
            why()
        );
        assert_eq!(
            (next.tag, next.amount, text(next.by)),
            (1, amount, by.to_owned())
        );
        state = next;
    }
    state.tag = 9;
    assert_eq!(call(c"pay", (&raw mut state).cast(), null), -1);
    assert_eq!(why(), "argument 1: `State` has no case 9");

    assert_eq!(call(c"loose", (&raw mut n).cast(), null), -1);
    assert_eq!(why(), "argument 1: `_` has no C form");
    super_engine_free(engine);
}

/// Without a layout, the program's structs tell the fields, and only if they agree.
#[test]
fn a_shared_slice_takes_the_layout_of_the_only_struct_of_its_size() {
    let mut p = Live::new(
        "+Agent = { id: i32  heat: f32  x: f64 }\n+Pos = { a: i32  b: i32 }\n+Vel = { va: f32  vb: f32 }\n\
         +Named = { name: str  n: i64 }\n+run() { }\n",
    );
    let mut words = [0u64; 4];
    let ptr = words.as_mut_ptr().cast();
    assert_eq!(p.engine.bind_slice("agents", ptr, 2, 16, None), Ok(()));
    let several = p.engine.bind_slice("pairs", ptr, 4, 8, None);
    assert!(several.unwrap_err().contains("several structs of 8 bytes"));
    let none = p.engine.bind_slice("odd", ptr, 1, 24, None);
    assert!(
        none.unwrap_err()
            .contains("no struct of numbers of 24 bytes")
    );
    let given = p.engine.bind_slice("pairs", ptr, 4, 8, Some("a:i32,b:i32"));
    assert_eq!(given, Ok(()));
}
