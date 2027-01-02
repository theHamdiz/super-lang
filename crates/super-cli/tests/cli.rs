use std::fs;
use std::process::Command;

/// The name of an executable file, which ends in `.exe` on Windows.
fn program(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

fn super_command() -> Command {
    Command::new(env!("CARGO_BIN_EXE_super"))
}

#[test]
fn check_rejects_non_response_route_handler_with_route_context() {
    let temp = tempfile::tempdir().unwrap();
    let bad = temp.path().join("bad_route.sr");
    fs::write(
        &bad,
        r#"
use std.net.http
+main() {
    app = App.new()
    @app.get("/ping", |_req| { "pong" })
}
"#,
    )
    .unwrap();
    let output = super_command()
        .args(["check", bad.to_str().unwrap()])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(stderr.contains("route \"/ping\" (App.get)"), "{stderr}");
    assert!(stderr.contains("Response"), "{stderr}");
    assert!(stderr.contains("str"), "{stderr}");
    assert!(stderr.contains("http.ok"), "{stderr}");

    let good = temp.path().join("good_route.sr");
    fs::write(
        &good,
        r#"
use std.net.http
+main() {
    app = App.new()
    @app.get("/ping", |_req| { ok({pong: true}) })
}
"#,
    )
    .unwrap();
    let output = super_command()
        .args(["check", good.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn routes_block_preserves_handler_diagnostics() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("routes_type_error.sr");
    fs::write(
        &source,
        r#"
use std.net.http
+main() {
    app = #routes {
        get "/macro-ping" { "pong" }
    }
}
"#,
    )
    .unwrap();
    let output = super_command()
        .args(["check", source.to_str().unwrap()])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(
        stderr.contains("route \"/macro-ping\" (App.get)"),
        "{stderr}"
    );
    assert!(stderr.contains("Response"), "{stderr}");
    assert!(stderr.contains("str"), "{stderr}");
    assert!(stderr.contains("\"pong\""), "{stderr}");
}

#[test]
fn fmt_check_stdin_and_in_place_round_trip() {
    use std::io::Write;
    let ugly = "+main() {\nprint(\"x\")   \n\n\n}\n";
    let pretty = "+main() {\n    print(\"x\")\n}\n";
    let mut child = super_command()
        .args(["fmt", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(ugly.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), pretty);

    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("main.sr");
    fs::write(&file, ugly).unwrap();
    let check = super_command()
        .args(["fmt", "--check"])
        .arg(&file)
        .output()
        .unwrap();
    assert_eq!(check.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&check.stdout).contains("main.sr"));
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        ugly,
        "--check must not write"
    );
    assert!(
        super_command()
            .arg("fmt")
            .arg(&file)
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), pretty);
    let again = super_command()
        .args(["fmt", "--check"])
        .arg(&file)
        .output()
        .unwrap();
    assert!(again.status.success());
}

#[test]
fn fmt_refuses_files_that_do_not_lex() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("bad.sr");
    fs::write(&file, "x = \"open\n").unwrap();
    let output = super_command().arg("fmt").arg(&file).output().unwrap();
    assert!(!output.status.success());
    assert_eq!(fs::read_to_string(&file).unwrap(), "x = \"open\n");
}

#[test]
fn lint_reports_fixes_and_lists_rules() {
    let rules = super_command().args(["lint", "--rules"]).output().unwrap();
    let table = String::from_utf8_lossy(&rules.stdout);
    for id in [
        "S001", "S002", "S003", "S004", "S005", "S006", "S007", "S008",
    ] {
        assert!(table.contains(id), "{table}");
    }
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("app.sr");
    fs::write(
        &file,
        "+P = {\n    +x: i64\n}\n+make(x: i64) : P => P{x: x}\n",
    )
    .unwrap();
    let output = super_command().arg("lint").arg(&file).output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(1), "{stdout}");
    assert!(
        stdout.contains("app.sr:2:5: warning[S007 redundant-plus]"),
        "{stdout}"
    );
    assert!(stdout.contains("warning[S008 redundant-pun]"), "{stdout}");
    let fixed = super_command()
        .args(["lint", "--fix"])
        .arg(&file)
        .output()
        .unwrap();
    assert!(
        fixed.status.success(),
        "{}",
        String::from_utf8_lossy(&fixed.stderr)
    );
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "+P = {\n    x: i64\n}\n+make(x: i64) : P => P{x}\n"
    );
    let check = super_command().arg("check").arg(&file).output().unwrap();
    assert!(
        check.status.success(),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );
}

#[test]
fn a_shared_module_reports_its_errors_once() {
    let temp = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| fs::write(temp.path().join(name), text).unwrap();
    write("c.sr", "+c() : i64 {\n    #inline\n    x = 1\n    x\n}\n");
    write("a.sr", "use c\n+a() : i64 => c()\n");
    write("main.sr", "use c\nuse a\nmain() { print(a() + c()) }\n");
    let output = super_command()
        .arg("run")
        .arg(temp.path().join("main.sr"))
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(stderr.matches("error").count(), 1, "{stderr}");
}

#[test]
fn a_program_with_channels_can_be_written_as_c() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("main.sr");
    let text = "main() {\n    ch = chan[i64](1)\n    t = spawn { ch.send(42) }\n    print(ch.recv() or 0)\n    await t\n}\n";
    fs::write(&source, text).unwrap();
    let c = temp.path().join("main.c");
    let output = super_command()
        .args(["emit-c", source.to_str().unwrap(), "--out"])
        .arg(&c)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(fs::read_to_string(&c).unwrap().contains("super_rt_main"));
}

#[test]
fn a_method_of_arrays_and_maps_changes_a_field_in_place_natively() {
    // The type of `entries` is not known, so the call branches on it. A copy of the map on either
    // way would make every call as slow as the map is large.
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("main.sr");
    let text = "Cache = {\n    entries: _ = {}\n    forget(@self, key: str) { @self.entries.remove(key) }\n}\n+main() {\n    c = Cache{}\n    @c.forget(\"a\")\n    print(c)\n}\n";
    fs::write(&source, text).unwrap();
    let c = temp.path().join("main.c");
    let output = super_command()
        .args(["emit-c", source.to_str().unwrap(), "--out"])
        .arg(&c)
        .output()
        .unwrap();
    assert!(output.status.success());
    let c = fs::read_to_string(&c).unwrap();
    assert!(
        c.contains("t1_d = l0_S0.entries;\n    l0_S0.entries = SUPER_NULL;"),
        "the field is copied"
    );
}

#[test]
fn old_bare_forms_point_to_their_macros() {
    let temp = tempfile::tempdir().unwrap();
    for (name, body) in [
        ("old_assert.sr", "test \"t\" {\n    assert(1 == 1)\n}\n"),
        (
            "old_assert_err.sr",
            "f() : i64! { fail \"x\" }\ntest \"t\" {\n    assert_err(f())\n}\n",
        ),
        (
            "old_routes.sr",
            "use std.net.http\n+main() {\n    app = routes {\n        get \"/x\" { ok(1) }\n    }\n}\n",
        ),
    ] {
        let source = temp.path().join(name);
        fs::write(&source, body).unwrap();
        let output = super_command()
            .args(["check", source.to_str().unwrap()])
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{name}: {stderr}");
        let macro_name = match name {
            "old_assert.sr" => "assert",
            "old_assert_err.sr" => "assert_err",
            _ => {
                assert!(stderr.contains("write `#routes { … }`"), "{stderr}");
                continue;
            }
        };
        assert!(
            stderr.contains(&format!("`{macro_name}` is a macro: write `#{macro_name}(")),
            "{name}: {stderr}"
        );
    }
}

#[test]
fn user_binding_named_routes_is_an_ordinary_value() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("routes_value.sr");
    fs::write(
        &source,
        r#"
use std.net.http
test "routes is just a name" {
    routes = ["/a", "/b"]
    assert_eq(len(routes), 2)
    app = #routes {
        get "/a" { ok("a") }
    }
    tc = TestClient.new(app)
    assert_eq(@tc.get("/a").status, 200)
}
"#,
    )
    .unwrap();
    let output = super_command()
        .args(["test", source.to_str().unwrap()])
        .output()
        .unwrap();
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success(), "{combined}");
    assert!(combined.contains("2 assertion(s) passed"), "{combined}");
}

#[test]
fn assert_captures_expression_and_evaluates_once() {
    let temp = tempfile::tempdir().unwrap();
    let passing = temp.path().join("assert_once.sr");
    fs::write(
        &passing,
        r#"
touch(@value: i64) : bool {
    value += 1
    true
}
test "once" {
    value = 0
    #assert(touch(@value))
    assert_eq(value, 1)
}
"#,
    )
    .unwrap();
    let output = super_command()
        .args(["test", passing.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let failing = temp.path().join("assert_message.sr");
    fs::write(
        &failing,
        r#"
use std.core.str

test "message" {
    body = "hello"
    #assert(contains(body, "x"))
}
"#,
    )
    .unwrap();
    let output = super_command()
        .args(["test", failing.to_str().unwrap()])
        .output()
        .unwrap();
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!output.status.success(), "{combined}");
    assert!(combined.contains("assertion failed at"), "{combined}");
    assert!(combined.contains("contains(body, \"x\")"), "{combined}");
    assert!(combined.contains("body ="), "{combined}");
    assert!(combined.contains("hello"), "{combined}");
    assert!(combined.contains("\"x\" ="), "{combined}");
    assert!(
        combined.contains("contains(body, \"x\") = false"),
        "{combined}"
    );
}

#[test]
fn assert_err_checks_error_values_and_optional_text() {
    let temp = tempfile::tempdir().unwrap();
    let passing = temp.path().join("assert_err.sr");
    fs::write(
        &passing,
        r#"
fails() : i64! {
    fail "boom"
}
test "error assertion" {
    #assert_err(fails())
    #assert_err(fails(), "boom")
}
"#,
    )
    .unwrap();
    let output = super_command()
        .args(["test", passing.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("2 assertion(s) passed"),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );

    let failing = temp.path().join("assert_err_value.sr");
    fs::write(
        &failing,
        r#"
test "expected error" {
    #assert_err(42)
}
"#,
    )
    .unwrap();
    let output = super_command()
        .args(["test", failing.to_str().unwrap()])
        .output()
        .unwrap();
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!output.status.success(), "{combined}");
    assert!(combined.contains("expected error"), "{combined}");
    assert!(combined.contains("\n42\n"), "{combined}");
}

#[test]
fn init_scaffolds_a_checkable_package() {
    let temp = tempfile::tempdir().unwrap();
    let status = super_command()
        .arg("init")
        .current_dir(temp.path())
        .status()
        .unwrap();
    assert!(status.success());
    let manifest = fs::read_to_string(temp.path().join("Pod.toml")).unwrap();
    assert!(manifest.contains("[pod]"));
    assert!(manifest.contains("kind = \"bin\""));
    assert!(manifest.contains("[profile.test]"));
    assert!(manifest.contains("[profile.release]"));
    assert!(manifest.contains("lto = \"fat\""));
    assert!(manifest.contains("profile = \"dev\""));
    assert!(manifest.contains("backend = \"c23\""));
    assert!(manifest.contains("mode = \"aot\""));
    assert!(temp.path().join("src/main.sr").is_file());
    assert!(temp.path().join("assets/.gitkeep").is_file());
    assert!(temp.path().join(".gitignore").is_file());

    let status = super_command()
        .arg("check")
        .current_dir(temp.path())
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn build_selects_cfg_items_from_pod_features() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir_all(temp.path().join("src")).unwrap();
    fs::write(
        temp.path().join("Pod.toml"),
        r#"
[pod]
name = "cfg-features"
version = "0.1.0"
[features]
default = ["pro"]
pro = []
"#,
    )
    .unwrap();
    fs::write(
        temp.path().join("src/main.sr"),
        r#"
#cfg(feature = "pro")
+message() : str => "pro"
#cfg(not(feature = "pro"))
+message() : str => "base"
+main() { print(message()) }
"#,
    )
    .unwrap();

    for args in [
        vec!["build"],
        vec!["build", "--no-default-features"],
        vec!["build", "--all-features"],
        vec!["build", "--features", "pro"],
    ] {
        let output = super_command()
            .args(args)
            .current_dir(temp.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let unknown = super_command()
        .args(["build", "--features", "missing"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(!unknown.status.success());
    assert!(
        String::from_utf8_lossy(&unknown.stderr).contains("unknown Pod feature"),
        "{}",
        String::from_utf8_lossy(&unknown.stderr)
    );
}

#[test]
fn test_command_sets_cfg_test_before_collecting_tests() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("cfg_test.sr");
    fs::write(
        &source,
        r#"
#cfg(test)
test "enabled during super test" { assert_eq(1, 1) }

#cfg(not(test))
test "must be stripped" { assert_eq(1, 2) }
"#,
    )
    .unwrap();

    let output = super_command().arg("test").arg(&source).output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stdout}\n{stderr}");
    assert!(
        stdout.contains("1 assertion(s) passed") || stderr.contains("1 assertion(s) passed"),
        "{stdout}\n{stderr}"
    );
}

#[test]
fn new_macro_pod_scaffolds_and_tests() {
    let temp = tempfile::tempdir().unwrap();
    let status = super_command()
        .args(["new", "--macro", "doubler"])
        .current_dir(temp.path())
        .status()
        .unwrap();
    assert!(status.success());
    let root = temp.path().join("doubler");
    let manifest = fs::read_to_string(root.join("Pod.toml")).unwrap();
    assert!(manifest.contains("kind = \"macro\""));
    assert!(root.join("src/macros.sr").is_file());
    let tested = super_command()
        .arg("test")
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(
        tested.status.success(),
        "{}",
        String::from_utf8_lossy(&tested.stderr)
    );
}

/// `super fmt` leaves the files of a new Pod as they are, and `super test .` runs only its own.
#[test]
fn new_pods_are_formatted_and_test_their_own_files() {
    let temp = tempfile::tempdir().unwrap();
    for kind in ["--bin", "--lib", "--macro"] {
        let name = format!("pod_{}", &kind[2..]);
        let made = super_command()
            .args(["new", kind, &name])
            .current_dir(temp.path())
            .status();
        assert!(made.unwrap().success());
        let root = temp.path().join(&name);
        let source = fs::read_dir(root.join("src")).unwrap().next().unwrap();
        let source = source.unwrap().path();
        let before = fs::read_to_string(&source).unwrap();
        let formatted = super_command()
            .args(["fmt", "."])
            .current_dir(&root)
            .status();
        assert!(formatted.unwrap().success());
        assert_eq!(fs::read_to_string(&source).unwrap(), before, "{kind}");

        fs::create_dir_all(root.join("vendor/other/src")).unwrap();
        fs::write(
            root.join("vendor/other/src/lib.sr"),
            "test \"of another Pod\" { #assert(false) }\n",
        )
        .unwrap();
        let tested = super_command()
            .args(["test", "."])
            .current_dir(&root)
            .output();
        let tested = tested.unwrap();
        let errors = String::from_utf8_lossy(&tested.stderr);
        assert!(tested.status.success(), "{kind}: {errors}");
    }
}

/// A reader that stops early (`| head`) is no reason to panic.
#[cfg(unix)]
#[test]
fn a_closed_pipe_ends_the_output_quietly() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("a.sr");
    fs::write(&file, "use std.math.core\nmain() { print(sqrt(2.0)) }\n").unwrap();
    let mut child = super_command()
        .arg("disasm")
        .arg(&file)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let done = child.wait_with_output().unwrap();
    assert_eq!(String::from_utf8_lossy(&done.stderr), "");
    assert!(done.status.success());
}

/// A full disk must not look like success. Without any output a program just runs.
#[cfg(target_os = "linux")]
#[test]
fn lost_output_is_a_failure() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("a.sr");
    fs::write(&file, "main() { for i in 0..9000 { print(i) } }\n").unwrap();
    let (fast, whole) = (temp.path().join("fast"), temp.path().join("whole"));
    for (out, more) in [(&fast, &["--release"][..]), (&whole, &["--debug"][..])] {
        let mut build = super_command();
        let built = build.arg("build").args(more).arg(&file).arg("-o").arg(out);
        let built = built.output().unwrap();
        let errors = String::from_utf8_lossy(&built.stderr);
        assert!(built.status.success(), "{errors}");
    }
    let mut run = super_command();
    run.arg("run").arg(&file);
    for mut program in [run, Command::new(&fast), Command::new(&whole)] {
        let full = fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .unwrap();
        let done = program.stdout(full).output().unwrap();
        let errors = String::from_utf8_lossy(&done.stderr);
        assert_eq!(done.status.code(), Some(1), "{program:?}");
        assert!(
            errors.contains("error: cannot print: "),
            "{program:?}: {errors}"
        );
    }
    for program in [&fast, &whole] {
        let silent = Command::new("sh")
            .args(["-c", "exec \"$0\" >&-"])
            .arg(program)
            .output()
            .unwrap();
        assert!(silent.status.success(), "{silent:?}");
        assert_eq!(String::from_utf8_lossy(&silent.stderr), "");
    }
}

#[test]
fn consumer_imports_macro_pod() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    assert!(
        super_command()
            .args(["new", "--macro", "doubler"])
            .current_dir(temp.path())
            .status()
            .unwrap()
            .success()
    );
    assert!(
        super_command()
            .args(["new", "--bin", "app"])
            .current_dir(temp.path())
            .status()
            .unwrap()
            .success()
    );
    fs::write(
        app.join("src/main.sr"),
        "use doubler\n+main() {\n    print(add_n(2, 5))\n}\n",
    )
    .unwrap();
    assert!(
        super_command()
            .args(["add", "../doubler"])
            .current_dir(&app)
            .status()
            .unwrap()
            .success()
    );
    let checked = super_command()
        .arg("check")
        .current_dir(&app)
        .output()
        .unwrap();
    assert!(
        checked.status.success(),
        "{}",
        String::from_utf8_lossy(&checked.stderr)
    );
}

#[test]
fn add_path_dependency_and_check_import() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let utils = temp.path().join("utils");
    fs::create_dir_all(app.join("src")).unwrap();
    fs::create_dir_all(utils.join("src")).unwrap();
    fs::write(
        app.join("Pod.toml"),
        "[pod]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\n",
    )
    .unwrap();
    fs::write(
        utils.join("Pod.toml"),
        "[pod]\nname = \"utils\"\nversion = \"0.1.0\"\n\n[dependencies]\n",
    )
    .unwrap();
    fs::write(
        app.join("src/main.sr"),
        "use utils\n+main() {\n    print(answer())\n}\n",
    )
    .unwrap();
    fs::write(utils.join("src/lib.sr"), "+answer() : i64 => 42\n").unwrap();

    let status = super_command()
        .args(["add", "../utils"])
        .current_dir(&app)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(app.join("Pod.lock").is_file());

    let status = super_command()
        .arg("check")
        .current_dir(&app)
        .status()
        .unwrap();
    assert!(status.success());
}

/// The file is the user's: comments stay, and an `add` that cannot be resolved changes nothing.
#[test]
fn add_and_remove_touch_only_their_line_of_the_manifest() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let manifest = app.join("Pod.toml");
    let before = "# my app\n[pod]\nname = \"app\" # short\nversion = \"0.1.0\"\n\n[dependencies]\n# none yet\n\n[build]\nprofile = \"release\"\n";
    for (name, needs) in [("utils", ""), ("broken", "gone = { path = \"../gone\" }\n")] {
        let pod = temp.path().join(name);
        fs::create_dir_all(pod.join("src")).unwrap();
        fs::write(pod.join("src/lib.sr"), "+answer() : i64 => 42\n").unwrap();
        let text =
            format!("[pod]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n[dependencies]\n{needs}");
        fs::write(pod.join("Pod.toml"), text).unwrap();
    }
    fs::create_dir_all(app.join("src")).unwrap();
    fs::write(app.join("src/main.sr"), "+main() {}\n").unwrap();
    fs::write(&manifest, before).unwrap();
    let run = |args: [&str; 2]| {
        let status = super_command().args(args).current_dir(&app).status();
        (
            status.unwrap().success(),
            fs::read_to_string(&manifest).unwrap(),
        )
    };
    assert_eq!(run(["add", "../broken"]), (false, before.to_owned()));
    let (added, text) = run(["add", "../utils"]);
    assert!(added);
    assert!(text.contains("utils = { path = \"../utils\" }\n"), "{text}");
    for kept in ["# my app", "# short", "# none yet", "[build]\nprofile"] {
        assert!(text.contains(kept), "{kept} is gone from {text}");
    }
    assert_eq!(run(["remove", "utils"]), (true, before.to_owned()));
}

#[test]
fn build_reads_super_toml_profile_and_fetches_dependency() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    let utils = temp.path().join("utils");
    fs::create_dir_all(app.join("src")).unwrap();
    fs::create_dir_all(utils.join("src")).unwrap();
    fs::write(
        app.join("Pod.toml"),
        r#"[pod]
name = "app"
version = "0.1.0"

[build]
profile = "release"

[dependencies]
utils = { path = "../utils" }
"#,
    )
    .unwrap();
    fs::write(
        utils.join("Pod.toml"),
        "[pod]\nname = \"utils\"\nversion = \"0.1.0\"\n\n[dependencies]\n",
    )
    .unwrap();
    fs::write(
        app.join("src/main.sr"),
        "use utils\n+main() {\n    print(answer())\n}\n",
    )
    .unwrap();
    fs::write(utils.join("src/lib.sr"), "+answer() : i64 => 42\n").unwrap();

    let from_src = super_command()
        .arg("r")
        .current_dir(app.join("src"))
        .output()
        .unwrap();
    assert!(
        from_src.status.success(),
        "run from package subdir failed: {}",
        String::from_utf8_lossy(&from_src.stderr)
    );
    assert!(String::from_utf8_lossy(&from_src.stdout).contains("42"));
    assert!(app.join("Pod.lock").is_file());

    let built = super_command().arg("b").current_dir(&app).output().unwrap();
    assert!(
        built.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&built.stderr)
    );
    let stdout = String::from_utf8_lossy(&built.stdout);
    let stderr = String::from_utf8_lossy(&built.stderr);
    assert!(
        !stdout.contains("42"),
        "build must not run the program:\n{stdout}"
    );
    assert!(stderr.contains("Finished"), "{stderr}");
    assert!(stderr.contains("Compiling"), "{stderr}");
    assert!(stderr.contains("profile release"), "{stderr}");
    assert!(stderr.contains("-flto"), "{stderr}");
    assert!(stderr.contains("-funroll-loops"), "{stderr}");
    assert!(stderr.contains("[aot c23]"), "{stderr}");
    let bin = app.join(program("target/release/app"));
    assert!(bin.is_file(), "release build should be a binary: {stderr}");
    let bytes = fs::read(&bin).unwrap();
    let magic: &[u8] = if cfg!(windows) {
        b"MZ"
    } else if cfg!(target_os = "macos") {
        &[0xcf, 0xfa, 0xed, 0xfe]
    } else {
        b"\x7fELF"
    };
    assert!(
        bytes.starts_with(magic),
        "expected an executable of this system, got {} bytes starting {:?}",
        bytes.len(),
        &bytes[..bytes.len().min(16)]
    );
    assert!(!app.join("target/release/app.superb").is_file());
    let ran = Command::new(&bin).output().unwrap();
    assert!(
        ran.status.success(),
        "{}",
        String::from_utf8_lossy(&ran.stderr)
    );
    assert!(String::from_utf8_lossy(&ran.stdout).contains("42"));

    let debug = super_command()
        .args(["b", "-d"])
        .current_dir(&app)
        .output()
        .unwrap();
    assert!(
        debug.status.success(),
        "{}",
        String::from_utf8_lossy(&debug.stderr)
    );
    let stdout = String::from_utf8_lossy(&debug.stdout);
    let stderr = String::from_utf8_lossy(&debug.stderr);
    assert!(stderr.contains("profile dev"), "{stderr}\n{stdout}");
    assert!(stderr.contains("-O0"), "{stderr}");
    assert!(stderr.contains("Finished"), "{stderr}");
    assert!(app.join(program("target/dev/app")).is_file(), "{stderr}");
    assert!(!app.join("target/dev/app.superb-dev").is_file());
}

#[test]
fn bytecode_mode_writes_a_module_instead_of_a_binary() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("hello");
    fs::create_dir_all(&app).unwrap();
    assert!(
        super_command()
            .arg("init")
            .current_dir(&app)
            .status()
            .unwrap()
            .success()
    );
    let built = super_command()
        .args(["b", "--mode", "bytecode"])
        .current_dir(&app)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&built.stderr);
    assert!(built.status.success(), "{stderr}");
    assert!(stderr.contains("Writing"), "{stderr}");
    assert!(stderr.contains("Finished"), "{stderr}");
    assert!(stderr.contains("[bytecode"), "{stderr}");
    assert!(!stderr.contains("Compiling"), "{stderr}");
    let module = app.join("target/dev/hello.superb-dev");
    let source = super_command()
        .arg("run")
        .current_dir(&app)
        .output()
        .unwrap();
    let image = super_command().arg("run").arg(&module).output().unwrap();
    assert!(image.status.success() && !image.stdout.is_empty());
    assert_eq!(image.stdout, source.stdout);
    assert!(!app.join(program("target/dev/hello")).exists());
}

#[test]
fn help_lists_every_command() {
    let help = super_command().arg("--help").output().unwrap();
    assert!(
        help.status.success(),
        "{}",
        String::from_utf8_lossy(&help.stderr)
    );
    let text = String::from_utf8_lossy(&help.stdout);
    for name in [
        "new",
        "init",
        "fmt",
        "doc",
        "add",
        "remove",
        "update",
        "fetch",
        "vendor",
        "publish",
        "completions",
        "run",
        "test",
        "check",
        "build",
        "install",
        "uninstall",
        "list",
        "which",
        "clean",
        "emit-c",
        "lsp",
        "bench",
        "bindgen",
        "disasm",
        "help",
    ] {
        assert!(text.contains(name), "missing `{name}` in:\n{text}");
    }
    let install = super_command().args(["help", "install"]).output().unwrap();
    let install_text = String::from_utf8_lossy(&install.stdout);
    assert!(install.status.success(), "{install_text}");
    assert!(install_text.contains("PATH"), "{install_text}");
    assert!(install_text.contains("-O3"), "{install_text}");
    let clean = super_command().args(["clean", "--help"]).output().unwrap();
    let clean_text = String::from_utf8_lossy(&clean.stdout);
    assert!(clean.status.success(), "{clean_text}");
    assert!(clean_text.contains("-d"), "{clean_text}");
    assert!(clean_text.contains("-r"), "{clean_text}");
    assert!(clean_text.contains("-a"), "{clean_text}");
    assert!(
        clean_text.to_ascii_lowercase().contains("default"),
        "{clean_text}"
    );
}

#[test]
fn install_ships_a_release_binary_and_uninstall_removes_it() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("hello");
    let bin_dir = temp.path().join("bin");
    let data = temp.path().join("data");
    fs::create_dir_all(&app).unwrap();
    let status = super_command()
        .arg("init")
        .current_dir(&app)
        .status()
        .unwrap();
    assert!(status.success());

    let installed = super_command()
        .args(["i"])
        .current_dir(app.join("src"))
        .env("SUPER_INSTALL_DIR", &bin_dir)
        .env("SUPER_DATA_DIR", &data)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&installed.stdout);
    let stderr = String::from_utf8_lossy(&installed.stderr);
    assert!(
        installed.status.success(),
        "install failed\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(stderr.contains("profile release"), "{stderr}");
    assert!(stderr.contains("-O3"), "{stderr}");
    assert!(stderr.contains("-flto"), "{stderr}");
    assert!(stderr.contains("Finished"), "{stderr}");
    assert!(stdout.contains("installed hello"), "{stdout}");
    let bin = bin_dir.join(if cfg!(windows) { "hello.exe" } else { "hello" });
    assert!(bin.is_file(), "missing {}", bin.display());

    let ran = Command::new(&bin).output().unwrap();
    assert!(
        ran.status.success(),
        "{}",
        String::from_utf8_lossy(&ran.stderr)
    );
    assert!(String::from_utf8_lossy(&ran.stdout).contains("Hello from Super!"));

    let listed = super_command()
        .arg("list")
        .env("SUPER_DATA_DIR", &data)
        .output()
        .unwrap();
    assert!(listed.status.success());
    assert!(String::from_utf8_lossy(&listed.stdout).contains("hello"));

    let which = super_command()
        .args(["which", "hello"])
        .env("SUPER_DATA_DIR", &data)
        .output()
        .unwrap();
    assert!(which.status.success());
    assert_eq!(
        String::from_utf8_lossy(&which.stdout).trim(),
        bin.display().to_string()
    );

    let removed = super_command()
        .args(["u", "hello"])
        .env("SUPER_DATA_DIR", &data)
        .output()
        .unwrap();
    assert!(
        removed.status.success(),
        "{}",
        String::from_utf8_lossy(&removed.stderr)
    );
    assert!(!bin.exists());
}

#[test]
fn clean_debug_release_and_all_keep_the_other_profile() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("hello");
    fs::create_dir_all(&app).unwrap();
    assert!(
        super_command()
            .arg("init")
            .current_dir(&app)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        super_command()
            .args(["b", "-d"])
            .current_dir(&app)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        super_command()
            .args(["b", "-r"])
            .current_dir(&app)
            .status()
            .unwrap()
            .success()
    );
    assert!(app.join("target/dev").is_dir());
    assert!(app.join("target/release").is_dir());

    let debug = super_command()
        .args(["clean", "-d"])
        .current_dir(app.join("src"))
        .output()
        .unwrap();
    assert!(
        debug.status.success(),
        "{}",
        String::from_utf8_lossy(&debug.stderr)
    );
    assert!(String::from_utf8_lossy(&debug.stdout).contains("debug"));
    assert!(!app.join("target/dev").exists());
    assert!(app.join("target/release").is_dir());

    let release = super_command()
        .args(["clean", "-r"])
        .current_dir(&app)
        .output()
        .unwrap();
    assert!(release.status.success());
    assert!(!app.join("target/release").exists());

    assert!(
        super_command()
            .args(["b", "-d"])
            .current_dir(&app)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        super_command()
            .args(["b", "-r"])
            .current_dir(&app)
            .status()
            .unwrap()
            .success()
    );
    let all = super_command()
        .arg("clean")
        .current_dir(&app)
        .output()
        .unwrap();
    assert!(
        all.status.success(),
        "{}",
        String::from_utf8_lossy(&all.stderr)
    );
    assert!(String::from_utf8_lossy(&all.stdout).contains("all"));
    assert!(!app.join("target").exists());
}

#[test]
fn install_refuses_a_library_package() {
    let temp = tempfile::tempdir().unwrap();
    let status = super_command()
        .args(["new", "--lib", "utils"])
        .current_dir(temp.path())
        .status()
        .unwrap();
    assert!(status.success());
    let installed = super_command()
        .arg("install")
        .current_dir(temp.path().join("utils"))
        .env("SUPER_INSTALL_DIR", temp.path().join("bin"))
        .env("SUPER_DATA_DIR", temp.path().join("data"))
        .output()
        .unwrap();
    assert!(!installed.status.success());
    let stderr = String::from_utf8_lossy(&installed.stderr);
    assert!(
        stderr.contains("src/main.sr") || stderr.contains("library"),
        "{stderr}"
    );
}

#[test]
fn check_alias_colors_steps_and_accepts_nested_c_types() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("nested");
    fs::create_dir_all(app.join("src")).unwrap();
    fs::write(
        app.join("Pod.toml"),
        "[pod]\nname = \"nested\"\nversion = \"0.1.0\"\n\n[build]\nprofile = \"dev\"\nbackend = \"c23\"\nmode = \"aot\"\n",
    )
    .unwrap();
    fs::write(
        app.join("src/payload.sr"),
        "+Payload = { n: i64 = 1 }\n+Mode = {\n On\n Off\n}\n",
    )
    .unwrap();
    fs::write(
        app.join("src/main.sr"),
        "use payload\n+Holder = {\n value: Payload\n flag: Mode\n}\n+main() {\n    print(4)\n}\n",
    )
    .unwrap();

    let help = super_command().arg("--help").output().unwrap();
    let help_text = String::from_utf8_lossy(&help.stdout);
    assert!(help.status.success(), "{help_text}");
    assert!(help_text.contains("[alias: c]"), "{help_text}");

    let checked = super_command()
        .arg("c")
        .current_dir(&app)
        .env("FORCE_COLOR", "1")
        .env_remove("NO_COLOR")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&checked.stderr);
    assert!(checked.status.success(), "{stderr}");
    assert!(stderr.contains("Checking"), "{stderr}");
    assert!(stderr.contains("Compiling"), "{stderr}");
    assert!(stderr.contains("cc -fsyntax-only"), "{stderr}");
    assert!(stderr.contains("Finished"), "{stderr}");
    assert!(stderr.contains("\u{1b}[38;2;0;214;170m"), "{stderr}");
    assert!(app.join("target/check/nested.c").is_file(), "{stderr}");
}

#[test]
fn targets_lists_catalog_including_wasm() {
    let out = super_command().arg("targets").output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("wasm32-wasi"), "{stdout}");
    assert!(stdout.contains("wasm32-unknown-unknown"), "{stdout}");
    // There is no C library for it.
    assert!(!stdout.contains("wasm64"), "{stdout}");
    assert!(stdout.contains("x86_64-unknown-linux-gnu"), "{stdout}");
    assert!(stdout.contains("host:"), "{stdout}");
}

#[test]
fn build_wasm32_wasi_writes_nested_artifact() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("wasm_app");
    fs::create_dir_all(app.join("src")).unwrap();
    fs::write(
        app.join("Pod.toml"),
        r#"[pod]
name = "wasm_app"
version = "0.1.0"
kind = "bin"

[build]
profile = "dev"
backend = "c23"
mode = "aot"
target = "wasm32-wasi"
"#,
    )
    .unwrap();
    fs::write(app.join("src/main.sr"), "+main() {\n    print(1)\n}\n").unwrap();

    let built = super_command().arg("b").current_dir(&app).output().unwrap();
    let stderr = String::from_utf8_lossy(&built.stderr);
    if !built.status.success()
        && (stderr.contains("bits/libc-header-start.h")
            || stderr.contains("unable to find")
            || stderr.contains("has no C library for")
            || stderr.contains("No such file")
            || !cross_cc_available("wasm32-wasi"))
    {
        eprintln!("skip wasm32-wasi build: no usable wasm/cross toolchain\n{stderr}");
        return;
    }
    assert!(
        built.status.success(),
        "wasm build failed: {stderr}\n{}",
        String::from_utf8_lossy(&built.stdout)
    );
    assert!(stderr.contains("wasm32-wasi"), "{stderr}");
    let wasm = app.join("target/wasm32-wasi/dev/wasm_app.wasm");
    assert!(wasm.is_file(), "missing {wasm:?}: {stderr}");
    let bytes = fs::read(&wasm).unwrap();
    assert!(
        bytes.starts_with(&[0x00, 0x61, 0x73, 0x6d]),
        "expected wasm magic, got {:?}",
        &bytes[..bytes.len().min(8)]
    );
}

#[test]
fn webassembly_says_which_programs_it_has_no_scheduler_for() {
    if !cross_cc_available("wasm32-wasi") {
        eprintln!("skip: needs zig");
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("app.sr");
    let program = "main() {\n    hits = shared 0\n    scope {\n        for 0..10 { spawn { @hits += 1 } }\n    }\n    print(hits.load())\n}\n";
    fs::write(&source, program).unwrap();
    let built = super_command()
        .args(["build", "--target", "wasm32-unknown-unknown"])
        .arg(&source)
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&built.stderr);
    assert!(!built.status.success(), "{errors}");
    assert!(
        errors.contains("needs the scheduler of the Super runtime library"),
        "{errors}"
    );
}

/// The module runs in a host that offers three functions, and nothing of WASI.
#[test]
fn webassembly_without_wasi_asks_its_host_for_little() {
    let node = Command::new("node").arg("--version").output();
    if !cross_cc_available("wasm32-wasi") || !node.is_ok_and(|out| out.status.success()) {
        eprintln!("skip: needs zig and node");
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("app.sr");
    fs::write(
        &source,
        r#"main() {
    before = host.sys_unix_ns()
    host.sys_sleep_ms(20)
    print(before > 1700000000000000000 && host.sys_unix_ns() - before > 15000000)
    for ["é", "日"] { print("{index}: {it} {0.1 + 0.2}") }
    xs = [1, 2]
    n = xs.len() + 3
    print(xs[n])
}
"#,
    )
    .unwrap();
    let wasm = temp.path().join("app.wasm");
    let built = super_command()
        .args(["build", "--release", "--target", "wasm32-unknown-unknown"])
        .arg(&source)
        .arg("-o")
        .arg(&wasm)
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&built.stderr);
    if errors.contains("has no C library for") {
        eprintln!("skip: the compiler has no C library for WASI");
        return;
    }
    assert!(built.status.success(), "{errors}");
    let host = temp.path().join("host.cjs");
    fs::write(
        &host,
        r#"const code = new WebAssembly.Module(require("fs").readFileSync(process.argv[2]));
const asked = WebAssembly.Module.imports(code).map((i) => `${i.module}.${i.name}`);
let memory, text = "";
const app = new WebAssembly.Instance(code, {
    super: {
        write(fd, at, len) { text += Buffer.from(memory.buffer.slice(at, at + len)).toString("latin1"); },
        now(clock) { return (clock === 0 ? Date.now() : performance.now()) * 1e6; },
        exit(code) { text += `exit ${code}\n`; },
    },
}).exports;
memory = app.memory;
try { app._start(); } catch (e) { text += e.constructor.name; }
console.log(asked.sort().join(" "));
process.stdout.write(Buffer.from(text, "latin1"));
"#,
    )
    .unwrap();
    let ran = Command::new("node").arg(&host).arg(&wasm).output().unwrap();
    let said = String::from_utf8_lossy(&ran.stdout);
    assert!(ran.status.success(), "{ran:?}");
    assert!(
        said.starts_with(
            "super.exit super.now super.write\ntrue\n0: é 0.30000000000000004\n\
             1: 日 0.30000000000000004\n"
        ),
        "{said}"
    );
    assert!(
        said.contains("index 5 is out of bounds for length 2"),
        "{said}"
    );
    assert!(said.ends_with("exit 1\nRuntimeError"), "{said}");
}

#[test]
fn build_cli_target_overrides_manifest_and_cross_compiles() {
    // Another processor than this one: a build for the machine itself has no directory of its own.
    let (triple, processor) = if cfg!(target_arch = "aarch64") {
        ("x86_64-unknown-linux-gnu", "x86-64")
    } else {
        ("aarch64-unknown-linux-gnu", "aarch64")
    };
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("cross_app");
    fs::create_dir_all(app.join("src")).unwrap();
    fs::write(
        app.join("Pod.toml"),
        r#"[pod]
name = "cross_app"
version = "0.1.0"
kind = "bin"

[build]
profile = "dev"
backend = "c23"
mode = "aot"
"#,
    )
    .unwrap();
    fs::write(app.join("src/main.sr"), "+main() {\n    print(2)\n}\n").unwrap();

    let built = super_command()
        .args(["b", "--target", triple])
        .current_dir(&app)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&built.stderr);
    if !built.status.success()
        && (stderr.contains("bits/libc-header-start.h")
            || stderr.contains("unable to find")
            || stderr.contains("has no C library for")
            || stderr.contains("No such file")
            || stderr.contains("unrecognised emulation mode")
            || !cross_cc_available(triple))
    {
        eprintln!("skip cross build: no usable cross toolchain\n{stderr}");
        return;
    }
    assert!(
        built.status.success(),
        "cross build failed: {stderr}\n{}",
        String::from_utf8_lossy(&built.stdout)
    );
    let bin = app.join("target").join(triple).join("dev/cross_app");
    assert!(bin.is_file(), "missing {bin:?}: {stderr}");
    let file = std::process::Command::new("file")
        .arg(&bin)
        .output()
        .unwrap();
    let desc = String::from_utf8_lossy(&file.stdout);
    assert!(
        desc.contains(processor),
        "expected a program for {processor}, got {desc}"
    );
}

/// True when `zig cc` or a matching clang/gcc cross front-end is on PATH.
fn cross_cc_available(triple: &str) -> bool {
    if Command::new("zig")
        .arg("version")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        return true;
    }
    let candidates = [
        format!("{triple}-gcc"),
        format!("{triple}-clang"),
        "clang".to_string(),
    ];
    candidates.into_iter().any(|c| {
        Command::new(c)
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    })
}

#[test]
fn mcp_stdio_initialize_and_overview() {
    let mut child = super_command()
        .arg("mcp")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    {
        use std::io::Write;
        let stdin = child.stdin.as_mut().unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{}}}}"#
        )
        .unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"super_overview","arguments":{{}}}}}}"#
        )
        .unwrap();
        writeln!(stdin, r#"{{"jsonrpc":"2.0","id":3,"method":"exit"}}"#).unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("super-mcp"), "{stdout}");
    assert!(stdout.contains("stdlib_modules"), "{stdout}");
    assert!(stdout.contains("2024-11-05"), "{stdout}");
}

#[test]
fn pod_pack_extract_verify_round_trip() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("Pod.toml"),
        r#"[pod]
name = "cli_pod"
version = "0.1.0"
kind = "lib"
"#,
    )
    .unwrap();
    fs::write(
        root.join("src/lib.sr"),
        r#"
+answer() : i64 => 7

test "answer" {
    assert_eq(answer(), 7)
}
"#,
    )
    .unwrap();
    let pod = root.join("cli_pod.pod");
    let out = super_command()
        .args(["pod", "pack", ".", "-o"])
        .arg(&pod)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "pack failed: {}\n{}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(pod.is_file());
    assert!(root.join("Pod.lock").is_file());
    let lock = fs::read_to_string(root.join("Pod.lock")).unwrap();
    assert!(lock.contains("content_hash") && lock.contains("sha256:"));

    let dest = root.join("extracted");
    let extracted = super_command()
        .args(["pod", "extract"])
        .arg(&pod)
        .args(["-d"])
        .arg(&dest)
        .output()
        .unwrap();
    assert!(
        extracted.status.success(),
        "{}",
        String::from_utf8_lossy(&extracted.stderr)
    );
    assert!(dest.join("src/lib.sr").is_file());
    assert!(dest.join("pod.manifest").is_file());

    let verified = super_command()
        .args(["pod", "verify"])
        .arg(&pod)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        verified.status.success(),
        "{}",
        String::from_utf8_lossy(&verified.stderr)
    );
}

/// Pack gates must compile the JIT path without executing `main` — otherwise
/// HTTP/server entrypoints hang forever after "listening on …".
#[test]
fn pod_pack_gate_does_not_execute_blocking_main() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("Pod.toml"),
        r#"[pod]
name = "pack_no_serve"
version = "0.1.0"
"#,
    )
    .unwrap();
    fs::write(
        root.join("src/main.sr"),
        r#"
+main() {
    print("listening on 127.0.0.1:3999")
    // Busy work that would hang a pack gate if main were executed.
    n = 0
    for 0..200000000 {
        n += 1
    }
    n
}

test "smoke" {
    assert_eq(1, 1)
}
"#,
    )
    .unwrap();
    let pod = root.join("out.pod");
    let scratch = root.join("scratch");
    fs::create_dir(&scratch).unwrap();
    let mut child = super_command()
        .args(["pod", "pack", ".", "-o"])
        .arg(&pod)
        .current_dir(root)
        .envs(["TMPDIR", "TMP", "TEMP"].map(|name| (name, &scratch)))
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(25);
    let status = loop {
        match child.try_wait().unwrap() {
            Some(status) => break status,
            None if std::time::Instant::now() > deadline => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("pod pack hung — JIT gate likely executed blocking main");
            }
            None => std::thread::sleep(std::time::Duration::from_millis(50)),
        }
    };
    let stdout = {
        let mut buf = Vec::new();
        if let Some(mut out) = child.stdout.take() {
            let _ = std::io::Read::read_to_end(&mut out, &mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    };
    let stderr = {
        let mut buf = Vec::new();
        if let Some(mut err) = child.stderr.take() {
            let _ = std::io::Read::read_to_end(&mut err, &mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    };
    assert!(status.success(), "pack failed: {stderr}\n{stdout}");
    let combined = format!("{stdout}{stderr}");
    assert!(
        combined.contains("pod pack gate: VM + JIT + C23 green"),
        "missing pack gate success: {combined}"
    );
    assert!(
        !combined.contains("listening on 127.0.0.1:3999"),
        "pack must not run main/listen: {combined}"
    );
    assert!(pod.is_file());
    let verified = super_command()
        .args(["pod", "verify"])
        .arg(&pod)
        .current_dir(root)
        .envs(["TMPDIR", "TMP", "TEMP"].map(|name| (name, &scratch)))
        .output()
        .unwrap();
    assert!(verified.status.success(), "{verified:?}");
    let left: Vec<_> = fs::read_dir(&scratch).unwrap().collect();
    assert!(left.is_empty(), "left behind: {left:?}");
}

/// Run `file` with `super run`, returning its exit status, stdout and stderr.
fn run_file(file: &std::path::Path) -> (Option<i32>, String, String) {
    let out = super_command().arg("run").arg(file).output().unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn program_image_keeps_behaviour_and_positions() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("boom.sr");
    fs::write(
        &source,
        "pick(xs, i: i64) : i64 {\n    xs[i]\n}\n\n+main() {\n    print(\"before\")\n    \
         print(pick([1, 2, 3], 9))\n}\n",
    )
    .unwrap();
    let image = temp.path().join("boom.superb");
    let built = super_command()
        .args(["build", "--mode", "bytecode", "--out"])
        .args([&image, &source])
        .output()
        .unwrap();
    assert!(built.status.success(), "{built:?}");
    // The image must not need its source.
    fs::remove_file(&source).unwrap();
    let (status, stdout, stderr) = run_file(&image);
    assert_eq!((status, stdout.as_str()), (Some(1), "before\n"));
    assert!(stderr.contains("index 9 is out of bounds for length 3"));
    assert!(stderr.contains("boom.sr:2:5 in pick"), "{stderr}");

    let whole = fs::read(&image).unwrap();
    for len in [0, 4, 8, 12, 20, whole.len() / 2, whole.len() - 1] {
        fs::write(&image, &whole[..len]).unwrap();
        let (status, stdout, stderr) = run_file(&image);
        assert_eq!((status, stdout.as_str()), (Some(1), ""), "{len}: {stderr}");
        assert!(!stderr.contains("panicked"), "{len}: {stderr}");
    }
}

#[test]
fn declared_integer_main_sets_the_exit_status() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("status.sr");
    fs::write(&file, "+main() : i64 {\n    7\n}\n").unwrap();
    assert_eq!(run_file(&file).0, Some(7));
    fs::write(&file, "+main() {\n    7\n}\n").unwrap();
    assert_eq!(run_file(&file).0, Some(0));
}

#[test]
fn an_error_of_main_is_printed_and_gives_status_1() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("fails.sr");
    for (main, printed) in [
        ("+main() { fail \"gone\" }", ""),
        (
            "+main() : i64! {\n    print(\"a\")\n    fail \"gone\"\n}",
            "a\n",
        ),
        ("load() : i64! { fail \"gone\" }\n+main() { load() }", ""),
        (
            "load() : i64! { fail \"no\" }\n+main() { x = load() or err { fail \"gone\" }\n    print(x) }",
            "",
        ),
    ] {
        fs::write(&file, main).unwrap();
        let (status, stdout, stderr) = run_file(&file);
        assert_eq!(
            (status, stdout.as_str()),
            (Some(1), printed),
            "{main}: {stderr}"
        );
        assert!(stderr.contains("error: gone"), "{main}: {stderr}");
        let native = super_command()
            .args(["run", "--jit"])
            .arg(&file)
            .output()
            .unwrap();
        assert_eq!(native.status.code(), Some(1), "{main}, native");
        let stderr = String::from_utf8_lossy(&native.stderr);
        assert!(stderr.contains("error: gone"), "{main}, native: {stderr}");
    }
}

/// The header compiles as C and as C++, and says what cannot cross.
#[test]
fn bindgen_writes_a_header_that_compiles() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("shop.sr");
    let source = "use std.math.linalg\n\
        +LIMIT = -5\n+TITLE = \"a \\\"b\\\" ü\"\n\
        +Point = {\n  x: f32\n  -note: str = \"\"\n}\n\
        +State = {\n  Open\n  At(p: Point, n: u8)\n}\n\
        +place(p: Point, default: i64) : State! => State.At(p, 1)\n\
        +name() : str => \"n\"\n+hush() { print(1) }\n\
        +count(xs: _) : i64 => len(xs)\nprivate() => 1\n";
    fs::write(&file, source).unwrap();
    let header = temp.path().join("shop.h");
    let output = super_command()
        .arg("bindgen")
        .arg(&file)
        .arg("--out")
        .arg(&header)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = fs::read_to_string(&header).unwrap();
    for part in [
        "#define SUPER_LIMIT (-5)",
        "#define SUPER_TITLE \"a \\\"b\\\" \\303\\274\"",
        "int super_shop_place(SuperEngine *engine, SuperPoint p, int64_t default_, SuperState *out_)",
        "int super_shop_hush(SuperEngine *engine)",
        "/* count: `_` has no C form. */",
    ] {
        assert!(text.contains(part), "no {part} in\n{text}");
    }
    assert!(!text.contains("private") && !text.contains("Mat"), "{text}");
    let include = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../include");
    for (compiler, name) in [("cc", "main.c"), ("c++", "main.cpp")] {
        let main = temp.path().join(name);
        fs::write(&main, "#include \"shop.h\"\nint main(void) { return 0; }\n").unwrap();
        let output = Command::new(compiler)
            .args(["-Wall", "-Wextra", "-Werror", "-fsyntax-only", "-I"])
            .arg(&include)
            .arg(&main)
            .output();
        // Not every machine that builds Super has a C++ compiler.
        let Ok(output) = output else { continue };
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

/// The programs that `super mcp` shows to agents.
#[test]
fn the_algorithms_of_the_catalog_pass_their_tests() {
    let mut above = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors();
    let repository = above.nth(2).unwrap();
    let output = super_command()
        .arg("test")
        .arg(repository.join("examples/43_super_in_super/src/knowledge/algorithms"))
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
}

#[test]
fn a_failed_assertion_shows_values_as_the_program_writes_them() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("shown.sr");
    let source = "P = { x: i64, name: str }\ntest \"t\" { assert_eq(P{x: 1, name: \"a\"}, P{x: 2, name: \"a\"}) }\n";
    fs::write(&file, source).unwrap();
    let output = super_command().arg("test").arg(&file).output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("left: P{name: \"a\", x: 1}"), "{stderr}");
}

/// Small programs that pin down what the language means, one file per topic.
#[test]
fn language_suite_passes() {
    let suite = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/language");
    for native in [&[][..], &["--native"]] {
        let run = super_command()
            .arg("test")
            .args(native)
            .arg(&suite)
            .output();
        let output = run.unwrap();
        let text = String::from_utf8_lossy(&output.stderr).into_owned()
            + &String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{native:?}: {text}");
    }
}

/// On every system: what was printed is there, then the reason, and the exit code says that it failed.
#[test]
fn a_native_program_says_that_its_stack_is_full() {
    let temp = tempfile::tempdir().unwrap();
    let source =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/backends/endless_calls.sr");
    let binary = temp.path().join(program("endless"));
    let built = super_command()
        .args(["build", "--release", "-o"])
        .args([&binary, &source])
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&built.stderr);
    assert!(built.status.success(), "{errors}");
    let run = std::process::Command::new(&binary).output().unwrap();
    let printed = [run.stdout, run.stderr].map(|bytes| String::from_utf8(bytes).unwrap());
    assert_eq!(printed, ["before\n", "error: panic: stack overflow\n"]);
    assert_eq!(run.status.code(), Some(1));
}

#[test]
fn values_without_an_order_stop_the_program() {
    let temp = tempfile::tempdir().unwrap();
    for (expr, message) in [
        ("less(none, 3)", "cannot compare none < i64"),
        ("less(\"a\", 3)", "cannot compare str < i64"),
        ("less({a: 1}, {a: 2})", "cannot compare map < map"),
        ("add(3)", "adds to a `shared` cell, not to i64"),
    ] {
        let file = temp.path().join("order.sr");
        let source = format!(
            "less(a: _, b: _) : _ => a < b\nadd(c: _) {{ @c += 1 }}\n+main() {{ {expr} }}\n"
        );
        fs::write(&file, source).unwrap();
        let output = super_command().arg("run").arg(&file).output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{expr}: {stderr}");
        assert!(stderr.contains(message), "{expr}: {stderr}");
    }
}

#[test]
fn mistakes_in_declared_routes_are_errors() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("routes.sr");
    let one = "#get(\"/a\")\none(_req: http.Request) : http.Response => http.ok(\"\")\n";
    for (source, message) in [
        (
            format!("use std.net.http\n{one}{}", one.replace("one", "two")),
            "two handlers for `GET /a`",
        ),
        (
            "use std.net.http\n#post(\"/b\")\nboth(_a: i64, _b: i64) => http.ok(\"\")\n".to_owned(),
            "the handler `both` takes 2 parameters",
        ),
        (
            "use std.core.str\n#get(\"/a\")\none(_req) => 1\n".to_owned(),
            "a route needs the HTTP module",
        ),
    ] {
        fs::write(&file, format!("{source}+main() {{ }}\n")).unwrap();
        let output = super_command().arg("check").arg(&file).output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{source}");
        assert!(stderr.contains(message), "{stderr}");
        assert!(!stderr.contains("__route"), "{stderr}");
    }
}

#[test]
fn large_programs_are_not_cut_short() {
    use std::fmt::Write;
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("large.sr");
    let mut source = String::from("+main() {\n    sum = 0.0\n");
    for i in 0..70_000 {
        writeln!(source, "    sum += {i}.5").unwrap();
    }
    let items: Vec<String> = (0..70_000).map(|i| format!("\"s{i}\"")).collect();
    writeln!(source, "    xs = [{}]", items.join(", ")).unwrap();
    source += "    print(sum)\n    print(len(xs))\n    print(xs[69999])\n}\n";
    fs::write(&file, source).unwrap();
    let (status, stdout, stderr) = run_file(&file);
    assert_eq!(status, Some(0), "{stderr}");
    assert_eq!(stdout, "2450000000\n70000\ns69999\n");

    let names: Vec<String> = (0..300).map(|i| format!("a{i}: i64")).collect();
    let values = vec!["1"; 300].join(", ");
    let source = format!(
        "f({}) : i64 => a0\n+main() {{ print(f({values})) }}\n",
        names.join(", ")
    );
    fs::write(&file, source).unwrap();
    let (status, _, stderr) = run_file(&file);
    assert_eq!(status, Some(1));
    assert!(
        stderr.contains("300 parameters; at most 254 are supported"),
        "{stderr}"
    );
    assert!(stderr.contains("300 arguments in one call"), "{stderr}");
}

#[test]
fn check_leaves_no_files_and_needs_no_c_compiler() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("hello.sr");
    fs::write(&file, "+main() { print(1) }\n").unwrap();
    let mut check = super_command();
    check.arg("check").arg(&file).env("PATH", temp.path());
    let output = check.output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
}

#[test]
fn a_value_that_a_loop_or_call_stores_to_may_be_absent_again() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("absent.sr");
    let shared = "next(n: i64) : i64? { if n > 2 { return none }\n    n }\n\
                  reset(@x: i64?) { x = none }\n";
    let check = |body: &str| {
        fs::write(&file, format!("{shared}+main() {{\n{body}\n}}\n")).unwrap();
        let output = super_command().arg("check").arg(&file).output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        (output.status.success(), stderr)
    };
    let present = "    x = next(1)\n    ensure x != none else { return }\n";
    for body in [
        // The second round starts with what the first one stored.
        "    while true {\n        y: i64 = x\n        x = next(y + 1)\n    }",
        "    loop {\n        y: i64 = x\n        if y > 1 { x = next(y) } else { x = next(y + 1) }\n    }",
        "    for 0..3 {\n        y: i64 = x\n        x = next(y + 1)\n    }",
        "    reset(@x)\n    y: i64 = x\n    print(y)",
    ] {
        let (passed, stderr) = check(&format!("{present}{body}"));
        assert!(!passed && stderr.contains("E0202"), "{body}\n{stderr}");
    }
    for body in [
        "    x = next(1)\n    while x != none {\n        y: i64 = x\n        x = next(y + 1)\n    }",
        "    x = next(1)\n    ensure x != none else { return }\n    for 0..3 {\n        y: i64 = x\n        print(y)\n    }",
    ] {
        let (passed, stderr) = check(body);
        assert!(passed, "{body}\n{stderr}");
    }
    let (passed, stderr) = check("    for @[1, 2] { it += 1 }");
    assert!(
        !passed && stderr.contains("nothing keeps the changed elements"),
        "{stderr}"
    );
}

/// Copying what surrounds the written spot would take minutes here.
#[test]
fn writes_to_nested_places_do_not_copy() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("nested.sr");
    let source = r#"
Graph = {
    nodes: _ = []
    next_id: i64 = 0

    add(@self) {
        @self.nodes.push({id: self.next_id, seen: 0})
        self.next_id += 1
    }
}
state world = {graph: Graph{}, names: {}}
+main() {
    for 0..60000 { @world.graph.add() }
    for 0..60000 { world.names["k{it}"] = it }
    for @world.graph.nodes { it.seen += it.id }
    table = [[0; 60000], [0; 60000]]
    for 1..60000 { table[1][it] = table[1][it - 1] + table[0][it] + 1 }
    deep = {a: {b: []}}
    for 0..60000 { @deep.a.b.push(len(deep.a.b)) }
    print("{len(world.graph.nodes)} {len(world.names)} {world.graph.nodes[7].seen}")
    print("{table[1][59999]} {deep.a.b[59999]}")
}
"#;
    fs::write(&file, source).unwrap();
    let started = std::time::Instant::now();
    let (status, stdout, stderr) = run_file(&file);
    assert_eq!(status, Some(0), "{stderr}");
    assert_eq!(stdout, "60000 60000 7\n59999 59999\n");
    let took = started.elapsed();
    assert!(took.as_secs() < 20, "took {took:?}");
}

#[test]
fn a_task_that_changes_a_state_through_a_function_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.sr");
    let check = |main: &str| {
        let source = format!(
            "state n: i64 = 0\ntotal = shared 0\nbump() {{ n += 1 }}\ntwo() {{ bump() }}\n\
             add(v: i64) {{ @total += v }}\nmain() {{ {main} }}\n"
        );
        std::fs::write(&file, source).unwrap();
        let out = super_command().arg("check").arg(&file).output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        (out.status.success(), said)
    };
    for (main, message) in [
        ("await spawn { bump() }", "`bump` changes the state `n`"),
        ("await spawn { two() }", "`two` changes the state `n`"),
        (
            "await spawn { n = 4 }",
            "a task cannot change the state `n`",
        ),
    ] {
        let (ok, said) = check(main);
        assert!(
            !ok && said.contains("E0302") && said.contains(message),
            "{main}: {said}"
        );
    }
    for main in [
        "await spawn { add(3) }",
        "bump()\n await spawn { print(n) }",
    ] {
        let (ok, said) = check(main);
        assert!(ok, "{main}: {said}");
    }
}

/// Parts of a large function become C functions of their own. They get the texts they use.
#[test]
fn parts_of_a_function_with_a_text_parameter_are_built() {
    if Command::new("cc").arg("--version").output().is_err() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("parts.sr");
    let mut source = "f(s: str, n: i64) : str {\n    t = 0\n".to_owned();
    for i in 0..6 {
        source += &format!(
            "    for i in 0..n {{\n        x = \"{{s}}{{i}}\"\n        t += x.len() + {i}\n    }}\n"
        );
    }
    source += "    \"{s} {t}\"\n}\n+main() { print(f(\"a\", 5)) }\n";
    fs::write(&file, source).unwrap();
    let program = temp.path().join("parts");
    let build = super_command()
        .args(["build", "--outline-stmt-threshold", "5"])
        .arg(&file)
        .arg("-o")
        .arg(&program)
        .output()
        .unwrap();
    assert!(build.status.success(), "{build:?}");
    let run = Command::new(&program).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&run.stdout), "a 135\n");
}

/// A library named by a relative path is the same library: its files are not loaded twice.
#[test]
fn a_relative_library_path_names_the_same_files() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for library in ["stdlib", "crates/../stdlib"] {
        let out = Command::new(env!("CARGO_BIN_EXE_super"))
            .current_dir(&root)
            .env("SUPER_STD", library)
            .args(["test", "stdlib/core/own.sr"])
            .output()
            .unwrap();
        let shown = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "{library}: {shown}");
    }
}

/// Several files with private names of the same spelling: the order of a hash table shows in those.
#[test]
fn the_same_program_is_built_the_same_way() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("app.sr");
    let out = temp.path().join("app.c");
    fs::write(
        &source,
        "use std.net.http\nuse std.game.physics2d\nuse std.core.collections\n\
         main() { print(http.ok(\"a\").status) }\n",
    )
    .unwrap();
    let emitted = || {
        let mut command = super_command();
        command.arg("emit-c").arg(&source).arg("-o").arg(&out);
        let run = command.output().unwrap();
        assert!(run.status.success(), "{run:?}");
        fs::read(&out).unwrap()
    };
    let first = emitted();
    for _ in 0..4 {
        assert!(first == emitted());
    }
}

#[test]
fn a_function_called_as_a_method_uses_its_import() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("app.sr");
    for (call, used) in [("x.sqrt()", true), ("sqrt(x)", true), ("x", false)] {
        let program = format!("use std.math.core\nmain() {{\n    x = 2.0\n    print({call})\n}}\n");
        fs::write(&source, program).unwrap();
        let checked = super_command().arg("check").arg(&source).output().unwrap();
        let text = String::from_utf8_lossy(&checked.stderr);
        assert_eq!(!text.contains("E0305"), used, "{call}: {text}");
    }
}

/// `min(3, 5)` is not `Duration.min(3)`, whatever types the program knows.
#[test]
fn a_call_without_a_receiver_means_no_method() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("app.sr");
    let cell = "Cell = {\n    n: i64\n    load(n: i64) : Cell => Cell{n}\n    \
                close(self, k: i64) : i64 => self.n + k\n}\n";
    let wait = "use std.sys.time.{sleep_ms}\n";
    for (before, call, name) in [
        (cell, "load(7)", "load"),
        (cell, "close(Cell.load(1), 8)", "close"),
        (wait, "min(3, 5)", "min"),
    ] {
        let program = format!("{before}main() {{\n    print({call})\n}}\n");
        fs::write(&source, program).unwrap();
        let checked = super_command().arg("check").arg(&source).output().unwrap();
        let text = String::from_utf8_lossy(&checked.stderr);
        let wanted = format!("error[E0101]: no function or method named `{name}`");
        assert!(text.contains(&wanted), "{call}: {text}");
    }
}

/// An import that nothing needs changes nothing; an unused variable may be a mistake.
#[test]
fn a_release_build_accepts_an_unused_import() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("a.sr");
    let build = |source: &str, deny: bool| {
        fs::write(&file, source).unwrap();
        let mut command = super_command();
        command.args(["build", "--release", "-o"]);
        command.arg(temp.path().join(program("a"))).arg(&file);
        if deny {
            command.env("SUPER_DENY_UNUSED", "1");
        }
        let output = command.output().unwrap();
        let text = String::from_utf8_lossy(&output.stderr).into_owned();
        (output.status.success(), text)
    };
    let import = "use std.core.bytes\nmain() { print(1) }\n";
    let (built, text) = build(import, false);
    assert!(built && text.contains("warning[E0305]"), "{text}");
    assert!(!build(import, true).0);
    assert!(!build("main() {\n x = 1\n print(1)\n}\n", false).0);
}

/// The C library inside of a program can neither load GTK nor look up names: such a program needs
/// the one of the system. Others do without.
#[test]
#[cfg(target_os = "linux")]
fn windows_and_the_network_use_the_c_library_of_the_system() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("app.sr");
    let app = temp.path().join("app");
    let uses_system = |text: &str| {
        fs::write(&source, text).unwrap();
        let mut command = super_command();
        command.args(["build", "--release", "-o"]);
        let built = command.arg(&app).arg(&source).output().unwrap();
        let errors = String::from_utf8_lossy(&built.stderr);
        assert!(built.status.success(), "{errors}");
        assert!(!errors.contains("statically linked"), "{errors}");
        // Where the program names what loads its libraries.
        fs::read(&app).unwrap().windows(4).any(|at| at == b"/ld-")
    };
    let window = "use std.gui.window.{gui_present}\nmain() { gui_present(3, 4, \"\") }\n";
    assert!(uses_system(window));
    let lookup = "use std.io.socket.{socket_dns_lookup}\n\
        main() { print(socket_dns_lookup(\"localhost:80\") or \"none\") }\n";
    assert!(uses_system(lookup));
    let count = "main() {\n    sum = 0\n    for 0..9 { sum += it }\n    print(sum)\n}\n";
    let library = std::process::Command::new("cc")
        .arg("-print-file-name=rcrt1.o")
        .output();
    if library.is_ok_and(|out| out.stdout.contains(&b'/')) {
        assert!(!uses_system(count));
    }
}

/// Whether `super test` succeeds with `args`, and what it prints. Its cache is in `dir`.
fn super_test(dir: &std::path::Path, args: &[&str]) -> (bool, String) {
    let run = super_command()
        .arg("test")
        .args(args)
        .current_dir(dir)
        .env("XDG_CACHE_HOME", dir.join("cache"))
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    let text = [run.stdout, run.stderr].concat();
    (
        run.status.success(),
        String::from_utf8_lossy(&text).into_owned(),
    )
}

#[test]
fn tests_can_be_listed_chosen_and_repeated() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("sums.sr");
    let write = |second: i64| {
        let text = format!(
            "test \"one\" {{ assert_eq(1, 1) }}\n\
             test \"two\" {{ assert_eq(2, {second}) }}\n\
             test \"three\" {{ assert_eq(3, 3)\n assert_eq(4, 4) }}\n"
        );
        fs::write(&source, text).unwrap();
    };
    write(7);

    let (ok, text) = super_test(temp.path(), &["--list", "sums.sr"]);
    assert!(ok, "{text}");
    for name in ["sums.sr: one", "sums.sr: two", "sums.sr: three"] {
        assert!(text.contains(name), "{text}");
    }

    // One test that fails does not hide the others.
    let (ok, text) = super_test(temp.path(), &["sums.sr"]);
    assert!(!ok && text.contains("in test \"two\""), "{text}");
    assert!(text.contains("3 passed"), "{text}");

    let (ok, text) = super_test(temp.path(), &["--filter", "thr", "sums.sr"]);
    assert!(ok && text.contains("2 assertion(s) passed"), "{text}");
    let (ok, text) = super_test(temp.path(), &["--filter", "four", "sums.sr"]);
    assert!(!ok && text.contains("no such test"), "{text}");
    let (ok, text) = super_test(
        temp.path(),
        &["--filter", "thr", "--slowest", "5", "sums.sr"],
    );
    assert!(ok && text.contains(" ms  sums.sr: three"), "{text}");

    // Only what failed the last time: `two`.
    super_test(temp.path(), &["sums.sr"]);
    write(2);
    let (ok, text) = super_test(temp.path(), &["--failed", "sums.sr"]);
    assert!(ok && text.contains("1 assertion(s) passed"), "{text}");

    // A name with a line break is one entry of the memory, and a test that is gone is no failure.
    let odd = "test \"a\\nb\" { assert_eq(1, 2) }\ntest \"c\" { assert_eq(3, 3) }\n";
    fs::write(&source, odd).unwrap();
    super_test(temp.path(), &["sums.sr"]);
    let (ok, text) = super_test(temp.path(), &["--failed", "sums.sr"]);
    assert!(!ok && text.contains("0 passed"), "{text}");
    fs::write(&source, "test \"c\" { assert_eq(3, 3) }\n").unwrap();
    let (ok, text) = super_test(temp.path(), &["--failed", "sums.sr"]);
    assert!(ok, "{text}");
    let (ok, text) = super_test(temp.path(), &["--failed", "sums.sr"]);
    assert!(
        ok && text.contains("nothing failed the last time"),
        "{text}"
    );
}

/// `#NAME` means the constant of the module it stands in, whatever others have.
#[test]
fn a_constant_of_compile_time_is_that_of_its_module() {
    let temp = tempfile::tempdir().unwrap();
    let part = "#LIMIT = 7\n+past(i: i64) : i64 => #LIMIT + i\n";
    fs::write(temp.path().join("part.sr"), part).unwrap();
    let main = temp.path().join("main.sr");
    let text = "use part\n#LIMIT = 100\nmain() { print(past(1) + #LIMIT) }\n";
    fs::write(&main, text).unwrap();
    assert_eq!(run_file(&main).1, "108\n");
}

/// Tests that touch nothing outside the program are not computed again until something of it
/// changes: the file, one that it uses, one that joins it, an embedded text or a variable.
#[test]
fn passed_tests_wait_for_a_change() {
    let temp = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| fs::write(temp.path().join(name), text).unwrap();
    let main = "use part.{two}\nTEXT = embed \"text.txt\"\n\
        test \"sum\" { #assert(two() == 2)\n assert_eq(len(TEXT), 5) }\n";
    write("sums.sr", main);
    write("part.sr", "+two() : i64 => 2\n");
    write("text.txt", "hello");
    fs::create_dir(temp.path().join("cache")).unwrap();
    let again = |args: &[&str]| {
        let (ok, text) = super_test(temp.path(), args);
        assert!(ok, "{text}");
        assert!(text.contains("super test: 2 passed"), "{text}");
        text.contains("Unchanged sums.sr: 2 assertion(s) passed")
    };
    let file: &[&str] = &["sums.sr"];
    assert!(!again(file));
    assert!(again(file) && again(file));
    assert!(!again(&["--all", "sums.sr"]));
    assert!(!again(&["--filter", "sum", "sums.sr"]));
    assert!(!again(&["--slowest", "1", "sums.sr"]));
    assert!(again(file));

    write("sums.sr", &format!("{main}// More.\n"));
    assert!(!again(file) && again(file));
    write("part.sr", "+two() : i64 => 1 + 1\n");
    assert!(!again(file) && again(file));
    write("text.txt", "world");
    assert!(!again(file) && again(file));
    write("sums.law.sr", "// Belongs to the program now.\n");
    assert!(!again(file) && again(file));
    write("Pod.toml", "[pod]\nname = \"sums\"\nversion = \"0.1.0\"\n");
    assert!(!again(file) && again(file));

    // A change that breaks a test is seen, and what failed runs until it passes.
    write("part.sr", "+two() : i64 => 3\n");
    assert!(!super_test(temp.path(), file).0);
    assert!(!super_test(temp.path(), file).0);
    write("part.sr", "+two() : i64 => 1 + 1\n");
    assert!(!again(file) && again(file));
}

/// The clock, files and tasks may give something else the next time.
#[test]
fn tests_that_look_outside_always_run() {
    let temp = tempfile::tempdir().unwrap();
    for (name, body) in [
        ("clock", "#assert(monotonic_ns() >= 0)"),
        ("files", "#assert(!io_exists(\"not here\"))"),
        ("tasks", "t = spawn { 1 }\n assert_eq(await t, 1)"),
        ("console", "print(1)\n #assert(true)"),
    ] {
        let source = format!(
            "use std.sys.time.{{monotonic_ns}}\nuse std.io.fs.{{io_exists}}\ntest \"t\" {{ {body} }}\n"
        );
        let file = format!("{name}.sr");
        fs::write(temp.path().join(&file), source).unwrap();
        for _ in 0..2 {
            let (ok, text) = super_test(temp.path(), &[&file]);
            assert!(ok && !text.contains("Unchanged"), "{name}: {text}");
        }
    }
}
