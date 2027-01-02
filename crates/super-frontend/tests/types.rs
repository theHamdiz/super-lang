//! The static type rules (SPECIFICATION §4.2): every wrong program gets exactly one error, on
//! the right expression, and correct programs get none.

use super_core::{Diagnostics, Interner};
use super_frontend::{Lexer, Parser, SemanticAnalyzer};

/// Declarations every case can use.
const PRELUDE: &str = "\
A = {
    n: i64 = 1
    get(self) : i64 => self.n
}
B = { m: i64 = 1 }
S = {
    s: str
    n: i64 = 0
}
Status = {
    Pending
    Paid(amount: f64)
}
maybe(x: i64) : i64? => if x > 0 { x } else { none }
risky(x: i64) : i64! {
    ensure x > 0 else { fail \"not positive\" }
    x
}
";

fn analyze(body: &str) -> (String, Diagnostics) {
    let src = format!("{PRELUDE}{body}\n");
    let mut interner = Interner::new();
    let mut diagnostics = Diagnostics::new();
    let tokens = Lexer::new(&src, &mut interner, &mut diagnostics).tokenize();
    let mut module = Parser::new(&tokens, &src, &mut interner, &mut diagnostics).parse_module();
    super_frontend::macros::expand_module(&mut module, &mut interner, &mut diagnostics);
    let _ = SemanticAnalyzer::new(&mut interner, &mut diagnostics).analyze(&module);
    (src, diagnostics)
}

/// `(code, message, source text it points at)` of every error.
fn errors(body: &str) -> Vec<(String, String, String)> {
    let (src, diagnostics) = analyze(body);
    diagnostics
        .into_vec()
        .into_iter()
        .filter(|d| d.severity == super_core::Severity::Error)
        .map(|d| {
            let at = &src[d.span.lo.0 as usize..d.span.hi.0 as usize];
            (
                d.code.unwrap_or_default().to_string(),
                d.message,
                at.to_string(),
            )
        })
        .collect()
}

#[track_caller]
fn rejects(cases: &[(&str, &str, &str, &str)]) {
    for (body, code, message, at) in cases {
        let found = errors(body);
        let [(got_code, got_message, got_at)] = found.as_slice() else {
            panic!("expected one error for\n{body}\ngot {found:?}");
        };
        assert_eq!(got_code, code, "{body}\n{got_message}");
        assert!(got_message.contains(message), "{body}\n{got_message}");
        assert_eq!(got_at.trim(), *at, "{body}\n{got_message}");
    }
}

#[track_caller]
fn accepts(cases: &[&str]) {
    for body in cases {
        let found = errors(body);
        assert!(
            found.is_empty(),
            "expected no error for\n{body}\ngot {found:?}"
        );
    }
}

#[test]
fn results_fit_the_declared_type() {
    let int = "expected `i64`, found `str`";
    rejects(&[
        ("f() : i64 => \"a\"", "E0201", int, "\"a\""),
        ("f() : i64 { \"a\" }", "E0201", int, "\"a\""),
        (
            "f(c: bool) : i64 {\n    if c { return \"a\" }\n    1\n}",
            "E0201",
            int,
            "\"a\"",
        ),
        ("f() : i64 => none", "E0201", "found `none`", "none"),
        (
            "f() : str => 1",
            "E0201",
            "expected `str`, found `i64`",
            "1",
        ),
        (
            "f() : bool => 1",
            "E0201",
            "expected `bool`, found `i64`",
            "1",
        ),
        ("f(a: A) : str => a.n", "E0201", "expected `str`", "a.n"),
        (
            "f(a: A) : str => a.get()",
            "E0201",
            "expected `str`",
            "a.get()",
        ),
        ("f() : i64 => maybe(1)", "E0202", "found `i64?`", "maybe(1)"),
        ("f() : A => A", "E0201", "`A` is a type, not a value", "A"),
        (
            "f() : [A] => [A]",
            "E0201",
            "`A` is a type, not a value",
            "A",
        ),
        (
            "f(a: A) => a * 3",
            "E0201",
            "values of type `A` have no `*`",
            "a",
        ),
        (
            "f(a: A) => a & 3",
            "E0201",
            "values of type `A` have no `&`",
            "a",
        ),
        (
            "V: Add = {\n    x: i64\n    add(self, o: V) : V => V{x: self.x + o.x}\n}\nf(v: V) : V => v + 3",
            "E0201",
            "expected `V`, found `i64`",
            "3",
        ),
        (
            "f() : i64 => maybe(1) or err { 5 }",
            "E0202",
            "`or err` handles an error, and a `i64?` has none",
            "maybe(1)",
        ),
        (
            "f() {\n    x = maybe(1) or err { return }\n    print(x)\n}",
            "E0202",
            "`or err` handles an error",
            "maybe(1)",
        ),
    ]);
    accepts(&[
        "f() : i64? => 1",
        "f() : i64! => 1",
        "f() : f64 => 1",
        "f() => \"a\"",
        "f(x) : i64 => x",
        "f() : i64 => Status.Pending",
    ]);
}

#[test]
fn every_path_gives_a_result() {
    rejects(&[
        (
            "f(x: i64) : i64 {\n    if x > 0 { return 1 }\n}",
            "E0201",
            "gives no value",
            "if x > 0 { return 1 }",
        ),
        (
            "f(x: i64) : i64! {\n    if x > 0 { return }\n    x\n}",
            "E0201",
            "`return` gives no value",
            "return",
        ),
        (
            "f(x: i64) : i64 {\n    while x > 0 { return 1 }\n}",
            "E0201",
            "ends without a value",
            "while x > 0 { return 1 }",
        ),
        (
            "f(x: i64) : i64 {\n    ensure x > 0 else { fail \"no\" }\n    x\n}",
            "E0201",
            "`fail` in a function that returns `i64`",
            "fail \"no\"",
        ),
    ]);
    accepts(&[
        "f(x: i64) : i64 {\n    if x > 0 { return 1 }\n    panic \"no\"\n}",
        "f(x: i64) : i64 {\n    if x > 0 { 1 } else { 2 }\n}",
        "f() : i64 {\n    i = 0\n    while true {\n        i += 1\n        if i > 3 { return i }\n    }\n}",
        "f(x: i64) : i64! {\n    if x > 0 { return x }\n    fail \"no\"\n}",
        "f(x: i64) : i64? {\n    if x > 0 { return }\n    x\n}",
        "f(s: Status) : f64 {\n    when s {\n        Status.Paid { amount } => amount\n        else => 0.0\n    }\n}",
        "f(x: i64) {\n    if x > 0 { return }\n    print(x)\n}",
    ]);
}

#[test]
fn locals_keep_their_type() {
    rejects(&[
        (
            "f() { x: i64 = \"a\"\n print(x) }",
            "E0201",
            "expected `i64`",
            "\"a\"",
        ),
        (
            "f() { x = 1\n x = \"a\"\n print(x) }",
            "E0201",
            "expected `i64`",
            "\"a\"",
        ),
        (
            "f() { x = 1\n x += \"a\"\n print(x) }",
            "E0201",
            "expected `i64`",
            "\"a\"",
        ),
        (
            "f() { xs = [1]\n xs[0] = \"a\"\n print(xs) }",
            "E0201",
            "expected `i64`",
            "\"a\"",
        ),
        (
            "f() { a = A{}\n a.n = \"x\"\n print(a) }",
            "E0201",
            "expected `i64`",
            "\"x\"",
        ),
        (
            "f() { x: i64 = 1\n x = 1.5\n print(x) }",
            "E0201",
            "found `f64`",
            "1.5",
        ),
    ]);
    accepts(&[
        // An inferred integer that later holds a float is a float from the start.
        "f() : f64 {\n    t = 0\n    t = t + 0.5\n    t\n}",
        "f() { x: _ = 1\n x = \"a\"\n print(x) }",
        "f() { x = none\n x = \"a\"\n print(x) }",
        "f() { x: i64? = none\n x = 1\n print(x) }",
    ]);
}

#[test]
fn arguments_fit_the_parameters() {
    let takes = "f(x: i64) => x\n";
    let call = |arg: &str| format!("{takes}g() => f({arg})");
    rejects(&[
        (
            &call("\"a\""),
            "E0201",
            "expected `i64`, found `str`",
            "\"a\"",
        ),
        (&call("1.5"), "E0201", "expected `i64`, found `f64`", "1.5"),
        (&call("maybe(1)"), "E0202", "found `i64?`", "maybe(1)"),
        (
            &call("1, 2"),
            "E0201",
            "`f` takes 1 argument, found 2",
            "f(1, 2)",
        ),
        (&call(""), "E0201", "`f` takes 1 argument, found 0", "f()"),
        (
            "f(a: A) => a.n\ng() => f(B{})",
            "E0201",
            "expected `A`, found `B`",
            "B{}",
        ),
        (
            "f(a: A) => a.n\ng() => f({n: 1})",
            "E0201",
            "expected `A`",
            "{n: 1}",
        ),
        (
            "f() { print(1, 2) }",
            "E0201",
            "`print` takes one value",
            "print(1, 2)",
        ),
        ("f(x: Zed) => x", "E0101", "undefined type `Zed`", "Zed"),
    ]);
    accepts(&[
        "f(x: f64) => x\ng() => f(1)",
        "f(x: i64) => x\ng(y) => f(y)",
        "f(x: i64) => x\ng() => f(Status.Pending)",
        "f(a: A) => a.n\ng() => f(.{n: 1})",
        "f(x: u8) => x\ng(y: i64) => f(y)",
    ]);
}

#[test]
fn operators_need_fitting_operands() {
    let on = |e: &str| format!("f() => {e}");
    rejects(&[
        (&on("1 + \"a\""), "E0201", "found `str`", "\"a\""),
        (&on("\"a\" + 1"), "E0201", "found `i64`", "1"),
        (&on("1 < \"a\""), "E0201", "found `str`", "\"a\""),
        (&on("A{} < A{}"), "E0201", "`A` have no order", "A{}"),
        (&on("-\"a\""), "E0201", "found `str`", "\"a\""),
        (&on("!1"), "E0201", "expected `bool`, found `i64`", "1"),
        (
            &on("1 && true"),
            "E0201",
            "expected `bool`, found `i64`",
            "1",
        ),
        (&on("maybe(1) + 1"), "E0202", "found `i64?`", "maybe(1)"),
        (&on("[1][\"a\"]"), "E0201", "found `str`", "\"a\""),
        ("f() { if 1 { print(1) } }", "E0201", "expected `bool`", "1"),
        (
            "f() { while \"a\" { print(1) } }",
            "E0201",
            "expected `bool`",
            "\"a\"",
        ),
    ]);
    accepts(&[
        "f() => 1 + 1.5",
        "f() => \"a\" + \"b\"",
        "f() => [1] + [2]",
        "f() => 1 < 2.5",
        "f(x) => x + 1",
        "f() => maybe(1) or 0",
    ]);
}

#[test]
fn literals_name_known_and_required_fields() {
    rejects(&[
        ("f() => A{z: 1}", "E0103", "`A` has no field `z`", "z: 1"),
        (
            "f() => S{n: 1}",
            "E0201",
            "missing field `s` in `S`",
            "S{n: 1}",
        ),
        ("f() : A => .{n: \"x\"}", "E0201", "expected `i64`", "\"x\""),
        ("f(a: A) => a.zed", "E0103", "zed", "a.zed"),
    ]);
    accepts(&[
        "f() => S{s: \"a\"}",
        "Opt = {\n    a: i64?\n    b: _\n}\nf() => Opt{}",
        "f() : A => .{}",
        "f() : i64 => {a: 1, b: 2}.len",
    ]);
}

#[test]
fn branches_agree() {
    rejects(&[(
        "f(x: i64) {\n    y = if x > 0 { 1 } else { \"a\" }\n    print(y)\n}",
        "E0201",
        "this branch gives `str`, but an earlier one gives `i64`",
        "\"a\"",
    )]);
    accepts(&[
        "f(x: i64) {\n    y: _ = if x > 0 { 1 } else { \"a\" }\n    print(y)\n}",
        "f(x: i64) : f64 => if x > 0 { 1 } else { 2.5 }",
        "f(x: i64) : i64? => if x > 0 { 1 } else { none }",
        "f(x: i64) : i64 {\n    y = if x > 0 { x } else { return 0 }\n    y + 1\n}",
    ]);
}

#[test]
fn a_test_for_none_unwraps_a_local() {
    accepts(&[
        "f(x: i64) : i64 {\n    v = maybe(x)\n    if v == none { return 0 }\n    v + 1\n}",
        "f(x: i64) : i64 {\n    v = maybe(x)\n    ensure v != none else { return 0 }\n    v + 1\n}",
        "f(x: i64) : bool {\n    v = maybe(x)\n    v != none && v > 3\n}",
    ]);
    rejects(&[(
        "f(x: i64) : i64 {\n    v = maybe(x)\n    if v != none { print(v + 1) }\n    v\n}",
        "E0202",
        "found `i64?`",
        "v",
    )]);
}

#[test]
fn methods_belong_to_their_type() {
    rejects(&[
        (
            "f() { xs = [1]\n xs.get() }",
            "E0101",
            "no method `get` on an array",
            "xs.get()",
        ),
        (
            "f(b: B) => b.get()",
            "E0101",
            "no method `get` on `B`",
            "b.get()",
        ),
        (
            "f(n: i64) => n.get()",
            "E0101",
            "no method `get` on `i64`",
            "n.get()",
        ),
    ]);
    accepts(&["f(x) => x.get()", "f(a: A) => a.get()"]);
}

#[test]
fn built_in_methods_need_a_fitting_value() {
    let code = |line: &str| format!("P = {{ x: i64 = 0 }}\nmain() {{ {line} }}");
    for (line, message) in [
        ("print(\"a\".abs())", "`str` has no `abs`"),
        ("print(round([1.5]))", "`[f64]` has no `round`"),
        ("print(P{}.abs())", "`P` has no `abs`"),
        ("print(7.ms.round())", "`duration` has no `round`"),
        ("print(7.ms.len())", "`duration` has no `len`"),
        ("print(5.map(it + 1))", "cannot loop over `i64`"),
        ("print(true.keep(it))", "cannot loop over `bool`"),
        ("print(P{}.any(it))", "cannot loop over `P`"),
        ("print(\"ab\".sum(1))", "`sum` takes 0 arguments, found 1"),
        ("print(5.to_str(1))", "`to_str` takes 0 arguments, found 1"),
        (
            "print({a: 1}.sum())",
            "`sum` has no meaning for values of type `str`",
        ),
    ] {
        let found = errors(&code(line));
        assert_eq!(found.len(), 1, "{line}: {found:?}");
        assert!(format!("{found:?}").contains(message), "{line}: {found:?}");
    }
    for line in [
        "print((-5).abs() + 2.5.round(1))",
        "print((-7.ms).abs())",
        "print({a: 1}.map(it + \"!\"))",
        "print(\"ab\".map(it))",
        "m = {a: 1}\n print(m.any(it == \"a\"))",
    ] {
        let found = errors(&code(line));
        assert!(found.is_empty(), "{line}: {found:?}");
    }
}

#[test]
fn overloads_are_chosen_by_type() {
    let two = "f(a: A) => a.n\nf(b: B) => b.m\n";
    accepts(&[
        &format!("{two}g() => f(A{{}})"),
        &format!("{two}g() => f(B{{}})"),
        &format!("{two}g(b: B) => b.f()"),
    ]);
    rejects(&[
        (
            &format!("{two}g(v) => f(v)"),
            "E0205",
            "ambiguous call to `f`",
            "f(v)",
        ),
        (&format!("{two}g() => f(1)"), "E0201", "`f`", "f(1)"),
    ]);
}

#[test]
fn setting_an_exclusive_parameter_uses_it() {
    let unused = |body: &str| {
        let (_, found) = analyze(body);
        found.iter().any(|d| d.code == Some("E0304"))
    };
    assert!(!unused("f(@p) { p = 1 }"));
    assert!(!unused("f(@p: i64) { p = 1 }"));
    assert!(unused("f(@p) { print(1) }"));
    assert!(unused("f(p) { p = 1 }"));
}

#[test]
fn one_syntax_error_is_reported_once() {
    // Of `f` only its mistake, and `g` is read as usual.
    let source =
        "f(x: (i64) : i64, y: i64) : i64 => x(x(y))\ng() { nope()\n    y = ]\n}\nh() { }\n";
    let result = super_frontend::analyze(&super_core::SourceFile::new("t.sr", source));
    let errors: Vec<_> = result
        .diagnostics
        .iter()
        .map(|d| d.message.as_str())
        .collect();
    assert_eq!(
        errors,
        ["expected type near `(`", "expected expression near `]`"]
    );
}

#[test]
fn assignments_to_unknown_names_say_what_to_do() {
    for source in ["f() { @db = 1 }", "f() { @db.x = 1 }", "f() { @db += 1 }"] {
        let diagnostics = analyze(source).1.into_vec();
        let help = diagnostics[0].help.clone().unwrap_or_default();
        assert!(help.contains("make it first with `db = …`"), "{help}");
    }
}

#[test]
fn code_in_text_is_checked() {
    rejects(&[
        ("f() : str => \"a {nope} b\"", "E0101", "nope", "nope"),
        ("f(s: S) : str => \"a {s.size}\"", "E0103", "size", "s.size"),
        ("f() : str => \"{1 + true}\"", "E0201", "", "true"),
        (
            "f() : str => \"{print(1)}\"",
            "E0201",
            "no value",
            "print(1)",
        ),
    ]);
    accepts(&[
        "f(s: S) : str => \"{s.s} {s.n + 1} {[1, 2].map(it * 2)}\"",
        "f() : str => \"{{literal}} \\{also\\} {} { spaced out }\"",
    ]);
}

#[test]
fn a_name_is_defined_once() {
    rejects(&[
        (
            "T = { a: i64\n  a: str }",
            "E0206",
            "the field `a` twice",
            "a: str",
        ),
        (
            "T = { a: i64 }\nT = { b: i64 }",
            "E0206",
            "defines the type `T` twice",
            "T = { b: i64 }",
        ),
        (
            "K = {\n    One\n    One\n}",
            "E0206",
            "the variant `One` twice",
            "One",
        ),
        (
            "K = {\n    One(a: i64, a: i64)\n}",
            "E0206",
            "the field `a` twice",
            "One(a: i64, a: i64)",
        ),
        (
            "f(a: i64, a: i64) => a",
            "E0206",
            "takes `a` twice",
            "a: i64",
        ),
        ("f() => |a, a| => a", "E0206", "takes `a` twice", "a"),
        ("f() => {a: 1, a: 2}", "E0206", "`a` twice", "2"),
        ("f() => B{m: 1, m: 2}", "E0206", "`m` twice", "m: 2"),
        ("X = 1\nX = 2", "E0206", "defines `X` twice", "X = 2"),
    ]);
    accepts(&[
        "f(_: i64, _: i64) => 1",
        "f() => |_, _| => 1",
        "f(a: i64) { a = a + 1 }",
        "f() => {a: {a: 1}}",
    ]);
}

#[test]
fn break_and_continue_need_a_loop() {
    rejects(&[
        (
            "f() { break }",
            "E0001",
            "`break` outside of a loop",
            "break",
        ),
        (
            "f() { if maybe(1) != none { continue } }",
            "E0001",
            "`continue` outside of a loop",
            "continue",
        ),
        // The function in the loop is not the loop.
        (
            "f() { for 0..3 { g = |x| { break } } }",
            "E0001",
            "`break` outside of a loop",
            "break",
        ),
    ]);
    accepts(&[
        "f() { for 0..3 { if it == 1 { continue } } }",
        "f() { loop { break } }",
        "f() { while true { break if risky(1) == 1 } }",
    ]);
}

#[test]
fn module_values_are_there_before_they_are_read() {
    rejects(&[(
        "X = f()\nY = 5\nf() : i64 => Y",
        "E0101",
        "`X` calls a function that reads `Y`",
        "f()",
    )]);
    accepts(&[
        "Y = 5\nX = f()\nf() : i64 => Y",
        "f() : i64 => Y\nY = 5\nX = f()",
        // Nobody calls it before the end of the module.
        "X = f\nY = 5\nf() : i64 => Y",
    ]);
}

#[test]
fn a_field_that_only_some_variants_have_may_be_absent() {
    let k = "K = {\n    One(n: i64)\n    Two(s: str)\n}\n";
    rejects(&[(
        &format!("{k}f(k: K) : i64 => k.n"),
        "E0202",
        "found `i64?`",
        "k.n",
    )]);
    accepts(&[
        &format!("{k}f(k: K) : i64 => k.n or 0"),
        &format!(
            "{k}f(k: K) : i64 {{\n    when k {{\n        K.One {{ n }} => n\n        else => 0\n    }}\n}}"
        ),
        "K = {\n    One(n: i64)\n    Two(n: i64)\n}\nf(k: K) : i64 => k.n",
    ]);
}

#[test]
fn ensure_narrows_only_when_the_block_leaves() {
    rejects(&[(
        "f() : i64 {\n    x = maybe(0)\n    ensure x != none else { print(\"no\") }\n    x\n}",
        "E0202",
        "found `i64?`",
        "x",
    )]);
    accepts(&["f() : i64 {\n    x = maybe(0)\n    ensure x != none else { return 1 }\n    x\n}"]);
}

#[test]
fn a_panic_message_is_not_the_value_of_its_block() {
    accepts(&[
        "r(x: i64) : A! {\n    ensure x > 0 else { fail \"no\" }\n    A{n: x}\n}\nf() : A {\n    a = r(1) or err { panic err }\n    a = r(2) or err { panic err }\n    a\n}",
    ]);
}
