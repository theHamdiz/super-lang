//! `Drop` as an embedding host sees it: calls, failures, results and reloads.

use std::sync::{Arc, Mutex};

use super_ffi::{Engine, Value};

/// An engine whose program tells `note(…)` what it drops.
struct Watched {
    dir: tempfile::TempDir,
    engine: Engine,
    notes: Arc<Mutex<Vec<String>>>,
}

const DOOR: &str = "Door: Drop = {\n  name: str\n  drop(@self) { host.note(self.name) }\n}\n";

impl Watched {
    fn new(source: &str) -> Self {
        let notes = Arc::new(Mutex::new(Vec::new()));
        let mut p = Self {
            dir: tempfile::tempdir().unwrap(),
            engine: Engine::new(),
            notes: Arc::clone(&notes),
        };
        let note = Arc::clone(&notes);
        let write = move |what: Value| {
            note.lock().unwrap().push(what.to_string());
            Value::Null
        };
        p.engine.register("host.note", write);
        // `Secret.clear` asks for the length of what it is about to replace.
        let length = move |text: Value| {
            notes.lock().unwrap().push(format!("length of {text}"));
            Value::Int(text.to_string().chars().count() as i64)
        };
        p.engine.register("host.sys_str_len", length);
        let chr = |code: Value| Value::Str(char::from(code.as_int() as u8).to_string().into());
        p.engine.register("host.sys_chr", chr);
        std::fs::write(p.path(), source).unwrap();
        let loaded = p.engine.load_file(p.path());
        loaded.unwrap_or_else(|e| panic!("{e}"));
        p
    }

    fn path(&self) -> std::path::PathBuf {
        self.dir.path().join("app.sr")
    }

    fn reload(&mut self, source: &str) {
        std::fs::write(self.path(), source).unwrap();
        let done = self.engine.reload_module(self.path());
        done.unwrap_or_else(|e| panic!("{e}"));
    }

    fn call(&mut self, name: &str) -> Result<Value, String> {
        let result = self.engine.call_values("", name, vec![]);
        result.map_err(|e| e.to_string())
    }

    fn notes(&self) -> Vec<String> {
        std::mem::take(&mut *self.notes.lock().unwrap())
    }
}

#[test]
fn a_secret_is_cleared_at_the_end_of_its_scope() {
    let stdlib = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../stdlib");
    // SAFETY: no other test in this file reads or writes the environment.
    unsafe { std::env::set_var("SUPER_STD", stdlib) };
    let mut p = Watched::new(
        "use std.sec.secret\n\
         +login() : bool {\n  s = Secret.of(\"hunter2\")\n  host.note(\"in\")\n  s.alive\n}\n",
    );
    assert!(p.call("login").unwrap().as_bool());
    assert_eq!(p.notes(), ["in", "length of hunter2"]);
}

#[test]
fn a_failed_call_drops_what_it_held() {
    let mut p = Watched::new(&format!(
        "{DOOR}+work() {{\n  a = Door{{name: \"a\"}}\n  b = [Door{{name: \"b\"}}]\n  \
         xs = [1]\n  print(xs[len(a.name) + len(b)])\n}}\n"
    ));
    assert!(p.call("work").unwrap_err().contains("out of bounds"));
    let mut notes = p.notes();
    notes.sort();
    assert_eq!(notes, ["a", "b"]);
}

#[test]
fn state_lives_on_and_results_belong_to_the_host() {
    let mut p = Watched::new(&format!(
        "{DOOR}state kept: _ = Door{{name: \"first\"}}\n\
         +keep() {{ kept = Door{{name: \"kept\"}} }}\n\
         +replace() {{ kept = Door{{name: \"new\"}} }}\n\
         +give() : Door => Door{{name: \"given\"}}\n"
    ));
    assert!(p.notes().is_empty());
    p.call("keep").unwrap();
    assert_eq!(p.notes(), ["first"]);
    p.call("replace").unwrap();
    assert_eq!(p.notes(), ["kept"]);
    drop(p.call("give").unwrap());
    assert!(p.notes().is_empty());
}

#[test]
fn a_reload_changes_what_drop_does() {
    let state = "state door: _ = Door{name: \"first\"}\n\
                 +turn() { door = Door{name: \"next\"} }\n";
    let plain = "Door = {\n  name: str\n}\n";
    let mut p = Watched::new(&format!("{plain}{state}"));
    // A type that gains `Drop` drops the values made from now on.
    p.reload(&format!("{DOOR}{state}"));
    p.call("turn").unwrap();
    assert!(p.notes().is_empty());
    p.call("turn").unwrap();
    assert_eq!(p.notes(), ["next"]);
    // The method that runs is the one of today.
    let louder = DOOR.replace("host.note(self.name)", "host.note(\"bye {self.name}\")");
    p.reload(&format!("{louder}{state}"));
    p.call("turn").unwrap();
    assert_eq!(p.notes(), ["bye next"]);
    // A value goes on with the method it had when the type loses it.
    p.reload(&format!("{plain}{state}"));
    p.call("turn").unwrap();
    assert_eq!(p.notes(), ["bye next"]);
    p.call("turn").unwrap();
    assert!(p.notes().is_empty());
}

#[test]
fn a_reload_drops_the_bindings_that_it_computes_again() {
    let mut p = Watched::new(&format!(
        "{DOOR}front = Door{{name: \"front\"}}\nstate side: _ = Door{{name: \"side\"}}\n\
         +look() : str => \"{{front.name}} {{side.name}} 1\"\n"
    ));
    p.call("look").unwrap();
    assert!(p.notes().is_empty());
    p.reload(&format!(
        "{DOOR}front = Door{{name: \"new front\"}}\nstate side: _ = Door{{name: \"side\"}}\n\
         +look() : str => \"{{front.name}} {{side.name}} 2\"\n"
    ));
    assert_eq!(p.call("look").unwrap().to_string(), "new front side 2");
    assert_eq!(p.notes(), ["front"]);
}

/// Only `super verify` evaluates claims about loops, also not a program that is a text.
#[test]
fn an_evaluated_program_has_no_claims() {
    let source = "bad() : bool {\n  host.note(\"asked\")\n  false\n}\n\
                  run() : i64 {\n  for i in 0..3 {\n    #invariant(bad())\n    host.note(i)\n  }\n  0\n}\ndone = run()\n";
    let notes = Arc::new(Mutex::new(Vec::new()));
    let mut engine = Engine::new();
    let to = Arc::clone(&notes);
    engine.register("host.note", move |what: Value| {
        to.lock().unwrap().push(what.to_string());
        Value::Null
    });
    let result = engine.eval("claims.sr", source);
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(*notes.lock().unwrap(), ["0", "1", "2"]);
}
