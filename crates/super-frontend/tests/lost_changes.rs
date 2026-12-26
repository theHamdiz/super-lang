//! E0306: changes that the program could never see (SPECIFICATION §4.5).

use super_core::Interner;

/// `(message, source text it points at)` of every E0306 in the body of `main`.
fn lost(body: &str) -> Vec<(String, String)> {
    let src = format!(
        "Bag = {{\n    items: _ = []\n    n: i64 = 0\n}}\nadd(@xs: _) {{ @xs.push(1) }}\n+main() {{\n{body}\n}}\n"
    );
    let mut interner = Interner::new();
    let mut diagnostics = super_core::Diagnostics::new();
    let tokens = super_frontend::Lexer::new(&src, &mut interner, &mut diagnostics).tokenize();
    let module =
        super_frontend::Parser::new(&tokens, &src, &mut interner, &mut diagnostics).parse_module();
    assert!(!diagnostics.has_errors(), "{src}");
    super_frontend::lint::check_captures(&module, &interner, &mut diagnostics);
    diagnostics
        .iter()
        .map(|d| {
            let at = d.span.lo.as_usize()..d.span.hi.as_usize();
            (d.message.clone(), src[at].to_owned())
        })
        .collect()
}

#[test]
fn a_list_is_not_changed_in_the_body_of_its_own_loop() {
    for (body, place) in [
        ("xs = [1]\nfor @xs { @xs.push(2) }", "@xs"),
        ("xs = [1]\nfor @xs { xs = [] }", "xs"),
        ("xs = [1]\nfor @x in xs { xs[0] = 2 }", "xs[0]"),
        ("xs = [1]\nfor @xs { add(@xs) }", "@xs"),
        ("b = Bag{}\nfor @b.items { @b.items.push(2) }", "@b.items"),
        ("xs = [1]\nfor @xs { for 0..2 { xs[it] += 1 } }", "xs[it]"),
    ] {
        let found = lost(body);
        assert_eq!(found.len(), 1, "{body}: {found:?}");
        assert!(found[0].0.contains("`for @` loop"), "{found:?}");
        assert!(
            found[0].1.starts_with(place.trim_start_matches('@')) || found[0].1.starts_with(place),
            "{body}: {found:?}"
        );
    }
}

#[test]
fn other_changes_in_a_loop_are_kept() {
    for body in [
        "xs = [1]\nfor @xs { it += 1 }",
        // Not a loop that writes back.
        "xs = [1]\nfor xs { @xs.push(it) }",
        "xs = [1]\nys = []\nfor @xs { @ys.push(it) }",
        "b = Bag{}\nfor @b.items { b.n += it }",
        "xs = [1]\nfor @xs { it += 1 }\n@xs.push(2)",
        // Another row.
        "g = [[1], [2]]\nfor @g[0] { g[1][0] += it }",
    ] {
        assert_eq!(lost(body), [], "{body}");
    }
}

#[test]
fn a_copy_in_a_function_value_or_task_is_not_changed() {
    for body in [
        "n = 0\nf = |x| { n += x }\nf(1)",
        "n = 0\nscope { spawn { n += 1 } }",
        "xs = [1]\nf = |x| { @xs.push(x) }\nf(1)",
    ] {
        let found = lost(body);
        assert_eq!(found.len(), 1, "{body}: {found:?}");
        assert!(found[0].0.contains("a copy of"), "{found:?}");
    }
}
