//! Regression: analyzing `await spawn` (including duplicate `u =` rebinds) must not panic.
//! An LSP panic takes down Zed's Super extension entirely.

#[test]
fn analyze_await_spawn_variants_do_not_panic() {
    let root = std::env::temp_dir().join("super_await_spawn/src/main.sr");
    let needle = "        u = await spawn fetch_user(id)\n        c = await spawn fetch_cache(id)";
    let base = format!(
        "use std.net.http\n\nfetch_user(id: i64) : i64 => id * 10\n\nfetch_cache(id: i64) : i64 => id + 1\n\n\
         +build_app() : App {{\n    app = App.new()\n    \
         app = @app.get(\"/both\", |req| {{\n        id = req.query_int(\"id\", 1)\n{needle}\n        \
         ok({{user: u, cache: c}})\n    }})\n    app\n}}\n"
    );
    let variants: &[(&str, &str)] = &[
        (
            "both",
            "        u = await t_user\n        u = await spawn fetch_user(id)\n        c = await t_cache",
        ),
        (
            "only",
            "        u = await spawn fetch_user(id)\n        c = await spawn fetch_cache(id)",
        ),
        (
            "incomplete",
            "        u = await spawn\n        c = await t_cache",
        ),
        (
            "dup",
            "        u = await spawn fetch_user(id)\n        u = await spawn fetch_user(id)\n        c = await t_cache",
        ),
    ];
    for (name, new) in variants {
        let text = base.replacen(needle, new, 1);
        let result =
            std::panic::catch_unwind(|| super_frontend::analyze_project_text(&root, &text));
        assert!(
            result.is_ok(),
            "panicked on variant {name}: {:?}",
            result.err()
        );
        let a = result.unwrap();
        eprintln!("{name}: {} diagnostics", a.diagnostics.iter().count());
    }
}
