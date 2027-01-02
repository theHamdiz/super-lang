use super::*;
use crate::analyze;
use super_core::SourceFile;

fn messages(source: &str) -> Vec<(Severity, String)> {
    let result = analyze(&SourceFile::new("test.sr", source));
    result
        .diagnostics
        .iter()
        .map(|d| (d.severity, d.message.clone()))
        .collect()
}

/// `source` has exactly one error, and it says `text`.
#[track_caller]
fn fails(source: &str, text: &str) {
    let found = messages(source);
    let errors: Vec<&String> = found
        .iter()
        .filter(|(severity, _)| *severity == Severity::Error)
        .map(|(_, message)| message)
        .collect();
    assert!(
        matches!(errors.as_slice(), [one] if one.contains(text)),
        "wanted one error with {text:?}, found {found:?}"
    );
}

#[test]
fn what_cannot_be_worked_out_is_an_error() {
    fails("#X = 10 / 0", "division of 10 by zero");
    fails(
        "state n = 1\n#X = n + 1",
        "`n` is only known when the program runs",
    );
    fails("#A = #B + 1\n#B = #A + 1", "`A` depends on itself");
    fails("#X = f()\nf() : i64 { loop { }\n1 }", "too long");
    fails("#X = f(1)\nf(n: i64) : i64 => f(n + 1)", "too deep");
    fails("#X = [1, 2][5]", "index 5 is out of bounds for length 2");
    fails("#X = f()\nf() : i64! { fail \"bad\" }", "this failed: bad");
    fails("#X = f()\nf() : i64 { panic \"stop here\" }", "stop here");
    fails("#G = #goal_type", "which type is expected");
    fails("#Q = '{ nope + 1 }", "there is no `nope`");
    fails("#{ assert_eq(1 + 1, 3) }", "assert_eq failed: 2 != 3");
    fails(
        "main() { #if 1 { print(1) } }",
        "a condition is `true` or `false`",
    );
}

/// What is built counts, so none of these takes all memory before the steps run out.
#[test]
fn values_that_grow_without_end_are_an_error() {
    for body in [
        "s = \"abcdefgh\"\nloop { s += s }",
        "s = \"abcdefgh\"\nloop { s = \"{s}{s}\" }",
        "xs = [1, 2]\nloop { xs += xs }",
        "xs = [[1]]\nloop { @xs.push([0; 1000000]) }",
        "xs = [[1]]\nloop { ys = 0..5000000\n@ys.push(1)\n@xs.push(ys) }",
        "fs = [|x| => x]\nloop { @fs.push(|x| => x) }",
    ] {
        fails(&format!("#X = f()\nf() : i64 {{ {body}\n1 }}"), "too long");
    }
}

#[test]
fn what_the_program_would_stop_at_is_an_error() {
    fails(
        "#X = f()\nf() : _ { g(\"a\") }\ng(x: _) : i64 => h(x)\nh(x: i64) => x",
        "expected `i64`, found `str`",
    );
    fails(
        "#X = f([1])\nf(k: _) : _ { m = {a: 1}\nm[k[0]] = 2\nm }",
        "the keys of a map are text, not i64",
    );
    fails(
        "#X = f([\"a\", \"b\"])\nf(xs: _) : _ => xs.sum()",
        "no meaning for text",
    );
}

#[test]
fn what_only_the_program_can_do_is_an_error() {
    fails(
        "D: Drop = { n: i64\ndrop(@self) { self.n = 0 } }\n#X = f()\nf() : i64 { d = D{n: 1}\nd.n }",
        "which only runs in the program",
    );
    fails(
        "#X = f()\nf() : str { g = |x: i64| { x }\n\"{g}\" }",
        "a function has no text",
    );
}

#[test]
fn code_in_deep_brackets_ends_in_an_error() {
    let deep = format!("{}r(n - 1){}", "(1 + [".repeat(40), "][0])".repeat(40));
    fails(
        &format!("#X = r(990)\nr(n: i64) : i64 {{ if n == 0 {{ return 0 }}\n{deep} }}"),
        "too deep",
    );
}

#[test]
fn a_function_keeps_only_the_variables_that_it_uses() {
    let source = "#X = f()\nf() : i64 {\nh = |x: i64| { x }\nfor 0..200 { g = h\nh = |x: i64| { x + index } }\n1 }";
    assert!(
        messages(source)
            .iter()
            .all(|(kind, _)| *kind != Severity::Error)
    );
}

#[test]
fn sizes_are_checked() {
    fails(
        "P = { x: f64 }\n#assert_size(P, 4)",
        "`P` has 8 bytes, not 4",
    );
    fails("#assert_size(Nothing, 4)", "no struct or sum `Nothing`");
    assert!(messages("#assert_size(P, 8)\nP = { x: f64 }").is_empty());
}

#[test]
fn inspect_shows_a_type_or_a_value() {
    let said = messages("P = { x: f64\n n: i32 }\n#N = [1, 2]\n#inspect(P)\n#inspect(N)");
    let said: Vec<&str> = said.iter().map(|(_, message)| message.as_str()).collect();
    assert_eq!(
        said,
        [
            "P has 16 bytes, aligned to 8: x: f64 at 0, n: i32 at 8",
            "N = [1, 2]"
        ]
    );
}

#[test]
fn simd_loops_have_independent_steps() {
    let source = |body: &str| format!("f() {{\n#simd\nfor 0..4 {{ {body} }}\n}}");
    fails(&source("if it == 2 { break }"), "ends the loop early");
    fails(&source("return"), "ends the loop early");
    fails(&source("for 0..2 { }"), "another loop inside");
    fails(&source("print(\"{it}\")"), "makes text");
    assert!(messages("f(@a: _) {\n#simd\nfor 0..4 { a[it] = it * 2 }\n}").is_empty());
}

#[test]
fn results_are_kept_for_the_editor() {
    let result = analyze(&SourceFile::new("test.sr", "#N = 4 * 2\nf() : i64 => #N"));
    let name = result.interner.lookup("N").expect("the name");
    assert!(matches!(
        result.meta_cache.bindings.get(&name),
        Some(CtValue::Int(8))
    ));
    assert!(
        result
            .meta_cache
            .expansions
            .values()
            .any(|text| text == "8")
    );
}

#[test]
fn span_key_packs_lo_hi_for_expr_type_map() {
    let span = Span::from_offsets(12, 34);
    assert_eq!(span_key(span), (12u64 << 32) | 34);
    assert_ne!(span_key(span), span_key(Span::from_offsets(12, 35)));
    assert_ne!(span_key(span), span_key(span.with_file(1)));
}
