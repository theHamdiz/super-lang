//! Symbolic execution of texts and arrays, compared with the VM.

use std::time::{Duration, Instant};
use super_core::SourceFile;
use super_frontend::analyze;
use super_frontend::ast::Item;
use super_frontend::verify::{
    Bank, Decision, Explore, LawExecutor, LawValue, Limits, Model, RunOutcome, SymInput, SymRun,
    Term, decide,
};
use super_runtime::VmLawExecutor;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, n: usize) -> usize {
        ((self.next() >> 32) % n as u64) as usize
    }
}

/// `m` with values for the digits that `path` has unknowns for. `None` if there are none, so that
/// no input takes this path.
fn with_digits(path: Term, bank: &mut Bank, inputs: &[Term], m: &Model) -> Option<Model> {
    let mut all = path;
    for (t, value) in inputs.iter().zip(&m.bv) {
        let value = bank.constant(*value as i64);
        let is = bank.eq(*t, value);
        all = bank.and(all, is);
    }
    let limits = Limits {
        deadline: None,
        max_conflicts: u64::MAX,
    };
    match decide(bank, all, limits) {
        Decision::Sat(found) => Some(found),
        Decision::Unsat { .. } => None,
        Decision::Unknown => panic!("no limit was given"),
    }
}

/// What the obligations say one concrete run does, if there are unknowns next to the inputs.
fn predict_digits(run: &SymRun, bank: &mut Bank, inputs: &[Term], m: &Model) -> Option<RunOutcome> {
    let mut asserts = 0;
    for o in &run.obligations {
        if with_digits(o.path, bank, inputs, m).is_none() {
            continue;
        }
        let not = bank.not(o.claim);
        let wrong = bank.and(o.path, not);
        let fails = with_digits(wrong, bank, inputs, m).is_some();
        match (&o.panic, fails) {
            (None, false) => asserts += 1,
            (Some(_), false) => {}
            (None, true) => {
                return Some(RunOutcome::AssertFailed {
                    detail: String::new(),
                });
            }
            (Some(_), true) => {
                return Some(RunOutcome::Panicked {
                    detail: String::new(),
                });
            }
        }
    }
    run.stuck
        .is_none()
        .then_some(RunOutcome::Completed { asserts })
}

/// A model of the digits for each obligation whose path these inputs take. The last input, `bit`,
/// decides nothing but the claim and is left open.
fn digits_of(run: &SymRun, bank: &mut Bank, inputs: &[Term], m: &Model) -> Vec<Option<Model>> {
    let inputs = &inputs[..inputs.len() - 1];
    let paths: Vec<Term> = run.obligations.iter().map(|o| o.path).collect();
    let solved = paths.into_iter();
    solved.map(|p| with_digits(p, bank, inputs, m)).collect()
}

/// [`predict`] with the digits of [`digits_of`].
fn predict_with(
    run: &SymRun,
    bank: &Bank,
    digits: &[Option<Model>],
    m: &Model,
) -> Option<RunOutcome> {
    let bit = m.bv.len() - 1;
    let mut asserts = 0;
    for (o, digits) in run.obligations.iter().zip(digits) {
        let Some(digits) = digits else { continue };
        let mut model = digits.clone();
        model.bv[bit] = m.bv[bit];
        if bank.eval(o.claim, &model) != 1 {
            return Some(RunOutcome::AssertFailed {
                detail: String::new(),
            });
        }
        asserts += usize::from(o.panic.is_none());
    }
    run.stuck
        .is_none()
        .then_some(RunOutcome::Completed { asserts })
}

/// What the obligations say one concrete run does.
fn predict(run: &SymRun, bank: &Bank, m: &Model) -> Option<RunOutcome> {
    let mut asserts = 0;
    for o in &run.obligations {
        if bank.eval(o.path, m) == 0 {
            continue;
        }
        match (&o.panic, bank.eval(o.claim, m) == 1) {
            (None, true) => asserts += 1,
            (Some(_), true) => {}
            (None, false) => {
                return Some(RunOutcome::AssertFailed {
                    detail: String::new(),
                });
            }
            (Some(_), false) => {
                return Some(RunOutcome::Panicked {
                    detail: String::new(),
                });
            }
        }
    }
    run.stuck
        .is_none()
        .then_some(RunOutcome::Completed { asserts })
}

/// Each expression is applied to two texts, an array and an integer, with sizes known and contents
/// not, and what symbolic execution says about the result is compared with the VM bit by bit.
#[test]
fn texts_and_arrays_agree_with_the_vm() {
    let texts = [
        "s + t",
        "s + \"-\" + t",
        "s[n]",
        "s[1]",
        "s[n..n + 2]",
        "s[1..n]",
        "(s + t)[n..3]",
        "sys_byte_slice(s + t, n, 4)",
        "sys_bytes_to_str(sys_str_to_bytes(s))",
        "sys_chr(97 + (n & 7))",
        "sys_str_push_ascii(s, 97 + (n & 7)) + t",
        "sys_chr(sys_ord(s + \"z\"))",
        "mirror(s)",
        "if s > t { s } else { t }",
        "\"{n}\"",
        "\"{s}:{n * 1234567}/{n == 1}\"",
        "\"{9223372036854775807 - n}{n * 4611686018427387904}\"",
        "\"{n > 0}{s}{0 - n}\"",
        "\"é\" + s + \"日\"",
        "(\"é\" + s + \"日😀\")[n]",
        "(s + \"é\" + t)[n..n + 2]",
        "if n > 1 { \"é\" } else { s }",
        "risky(s, n) or err { err + \"!\" }",
        "risky(s, n) or \"none\"",
        "words(s, n)[0]",
        "words(s, n)[1]",
        "mixed(s, xs, n)",
        "(\"abcdefghijklmnop\" + s)[n..n + 3]",
        "(\"abcdefghijklmnop\" + s)[n + 15..99]",
        "sys_byte_slice(\"é\" + s + \"日\" + t, n, n + 4)",
        "sys_byte_slice(s + \"é日😀abcdefg\" + t, n + 1, 14)",
        "sys_hex_encode(raw(xs))",
        "sys_hex_encode(s + \"é\")",
        "sys_bytes_to_str(sys_bytes_slice(sys_bytes_concat(s, t), n, 3))",
        "sys_sha2_hex_of(xs)",
        "if sys_sha256_range(xs + [n], 0, xs.len()) == sys_sha256_range(raw(xs), 0, 9) { s } else { t }",
        "if s.len() > 1 { \"x\" + s } else { kind(raw(xs)) }",
    ];
    let ints = [
        "s.len()",
        "sys_str_len(s) * 10 + sys_byte_len(t)",
        "sys_str_find(s + t, t, n)",
        "sys_str_find(s, \"a\", n)",
        "sys_str_find(s, \"\", n)",
        "sys_byte_find(s + t, t, n)",
        "sys_byte_find(s, \"\", n)",
        "sys_ord(s)",
        "sys_byte_at(s, n)",
        "biggest(xs)",
        "(\"é\" + s).len()",
        "sys_str_len(\"é\" + s)",
        "sys_ord(\"日\" + s)",
        "sys_byte_at(\"日\" + s + \"é😀\", n)",
        "sys_str_find(\"é\" + s + \"é\", \"é\")",
        "sys_byte_find(\"é\" + s + \"é\", \"é\", n)",
        "sys_byte_find_limit(s + t, t, n, 3)",
        "sys_be32_get(sys_str_to_bytes(s + \"wxyz\"), 1)",
        "biggest(sys_arr_new(n & 3, n)) + xs.len()",
        "if risky(s, n) == risky(t, n) { 1 } else { 0 }",
        "raw(xs).len() + sys_bytes_new((n & 7) - 2).len()",
        "biggest(raw(xs))",
        "sys_bytes_find(sys_bytes_concat(s, raw(xs)), t, n)",
        "sys_bytes_find(raw(xs + [1, 2, 1]), raw([1]), n)",
        "sys_crc32(raw(xs)) & 4095",
        "sys_crc32(s + \"é\") >> 20",
        "sys_crc32_bytes_range(raw(xs + [n, 7, 300]), 1, 3) >> 12 & 4095",
        "raw([7, 8, 9, n])[n & 3]",
        "raw(xs + [260])[xs.len()]",
        "sys_be32_get(250..260, 3) + sys_be32_get(xs + [n, 2, 3, 4], 1)",
        "sys_be32_get([1.5, 2.5, 300.0, n / 2, 7.0], 1)",
        "sys_bytes_find(0..9, raw([n & 7, 1 + (n & 7)]), 0)",
        "sys_bytes_find([1.5, 2.0], raw([n]), 0)",
        "sys_bytes_concat(sys_arr_new(0, 1.5), raw(xs)).len()",
        "sys_crc32_bytes_range(s + \"é\", 1, 9) & 4095",
    ];
    let bools = [
        "s == t",
        "s != \"ab\"",
        "s < t",
        "s <= t",
        "s > \"b\"",
        "s >= t",
        "s < \"é\"",
        "s == \"é\"",
        "sys_str_match_at(s, t, n)",
        "sys_byte_match_at(s + t, t, n)",
        "sys_str_match_at(s, \"\", n)",
        "xs == xs[0..n]",
        "sys_byte_eq_range(s + t, n, n + 1, \"a\")",
        "sys_byte_eq_range(s + \"é\", n, 3, \"é\")",
        "s + \"é\" < t + \"é\"",
        "has(risky(s, n))",
        "raw(xs) == raw(xs[0..n])",
        "raw(xs) != raw([n & 1])",
        "sys_str_to_bytes(s) == sys_io_bytes_to_array(raw(sys_str_to_bytes(t)))",
        "sys_byte_eq_ranges(s + t, n, n + 1, t + \"é\", 0, 1)",
        "sys_byte_eq_ranges(s, 0, n, t, 0, n)",
        "sys_byte_eq_ranges(s, 1, 0, t, n, n)",
        "has(sys_hex_decode(s + t))",
    ];
    let arrays = [
        "sys_str_to_bytes(s + t)",
        "xs[n..n + 2]",
        "xs[1..n]",
        "xs + xs[n..9]",
        "sys_str_to_bytes(\"é\" + s + \"日😀\")",
        "sys_arr_truncate(xs, n & 3)",
        "typed(xs, n)",
        "raw(xs)",
        "sys_io_bytes_to_array(sys_bytes_concat(raw(xs), s + \"é\"))",
        "sys_bytes_slice(raw(xs + xs), n, 5)",
        "sys_bytes_slice(sys_bytes_new(20), n, n + 3)",
        "raw(xs + [1, 2, 3])[n..n + 2]",
        "sys_bytes_mask(raw(xs + [1, 2, 3, 4, 5]), 305419896 + n)",
        "sys_bytes_mask(s, n * 16777216)",
        "stored(raw([5, 6, 7, 8]), n & 3, n * 100 & 255)",
        "sys_hex_decode(s + \"0A\" + t + \"fF\") or sys_bytes_new(2)",
        "sys_hex_decode(sys_hex_encode(raw(xs))) or raw([9])",
        "sys_bytes_slice(3..8, n, n + 2)",
        "sys_bytes_mask([1.5, 2.5, 300.0], n)",
        "sys_arr_push(3..5, n)",
        "sys_arr_set(3..6, n & 1, n)",
        "sys_arr_truncate(3..9, n & 3)",
        "(3..9)[n..n + 2] + xs",
    ];
    let cases = (texts.iter().map(|e| (*e, "of_text(got)")))
        .chain(ints.iter().map(|e| (*e, "got")))
        .chain(bools.iter().map(|e| (*e, "if got { 1 } else { 2 }")))
        .chain(arrays.iter().map(|e| (*e, "of_array(got)")));
    let mut rng = Rng(77);
    let mut ones = 0;
    for (expr, digest) in cases {
        let src = format!(
            r#"
use host

mirror(s: str) {{
    out = ""
    for s {{ out = it + out + "." }}
    out
}}
biggest(xs: _) {{
    best = -9
    for xs {{ if it > best {{ best = it }} }}
    best
}}
risky(s: str, n: i64) : str! {{
    ensure n > 0 else {{ fail "no {{s}}" }}
    s
}}
has(v: _) : bool {{
    v or err {{ return false }}
    true
}}
words(s: str, n: i64) : [str] {{
    out: [str] = [s + "é", "b"]
    if n > 2 {{ return ["x", s] }}
    out
}}
typed(xs: _, n: i64) : [i64] {{
    ys: [i64] = xs
    m: {{str: i64}} = {{a: n}}
    ys + [m["a"] or 0]
}}
raw(xs: _) => host.sys_io_array_to_bytes(xs)
kind(v: _) : str => "{{v == raw([])}}"
stored(b: _, i: i64, v: i64) {{
    out = b
    out[i] = v
    out
}}
mixed(s: str, xs: _, n: i64) : str {{
    list: [_] = [1, "two", s, xs.len()]
    list[n & 3] = s + "!"
    "{{list[0]}},{{list[1]}},{{list[2]}},{{list[3]}}"
}}
of_array(xs: _) {{
    sum = xs.len() + 1
    for xs {{ sum = sum * 7 + it }}
    sum
}}
of_text(s: str) {{ of_array(host.sys_str_to_bytes(s)) }}

#law("generated")
t(s: str, t: str, xs: _, n: i64, bit: i64) {{
    got = {}
    code = {digest}
    #assert(((code >> bit) & 1) == 1)
}}
"#,
            expr.replace("sys_", "host.sys_")
        );
        let r = analyze(&SourceFile::new("gen.sr", &src));
        assert!(!r.diagnostics.has_errors(), "{:?}\n{src}", r.diagnostics);
        let is_law = |i: &Item| matches!(i, Item::Function(f) if f.is_law());
        let item = r.module.items.iter().position(is_law).unwrap();
        let host = Some(std::sync::Arc::new(super_host::default_host_env()));
        let exec = VmLawExecutor::new(&r.module, &r.typed, &r.interner, ".", host).unwrap();
        for sizes in [
            [0, 0, 0],
            [1, 1, 1],
            [2, 1, 2],
            [1, 2, 3],
            [3, 2, 0],
            [2, 0, 4],
        ] {
            let digits = expr.contains("{n");
            if digits && !expr.contains("{s}") && sizes != [0, 0, 0] {
                continue;
            }
            let mut bank = Bank::new(64);
            let [s, t, xs] = sizes.map(|n| (0..n).map(|_| bank.var()).collect::<Vec<_>>());
            let mut assume = bank.boolean(true);
            for c in s.iter().chain(&t) {
                let (zero, last) = (bank.constant(0), bank.constant(127));
                for limit in [bank.sle(zero, *c), bank.sle(*c, last)] {
                    assume = bank.and(assume, limit);
                }
            }
            let [n, bit] = [bank.var(), bank.var()];
            let unknown: Vec<Term> = [&s[..], &t, &xs, &[n, bit]].concat();
            let inputs = [
                SymInput::Text(s),
                SymInput::Text(t),
                SymInput::Array(xs.into_iter().map(SymInput::Int).collect()),
                SymInput::Int(n),
                SymInput::Int(bit),
            ];
            let deadline = Instant::now() + Duration::from_secs(20);
            let run = exec.symbolic(item, &inputs, assume, &mut bank, Explore::Paths, deadline);
            assert_eq!(run.stuck, None, "{expr} {sizes:?}");
            // Time for the solver in a debug build, which runs between the calls.
            let later = Instant::now() + Duration::from_secs(600);
            exec.with_session(item, later, &mut |session| {
                for round in 0..if digits { 6 } else { 40 } {
                    let mut text = |n: usize| -> String {
                        let some = b"aaabbb\0\x7f";
                        (0..n)
                            .map(|_| char::from(some[rng.below(some.len())]))
                            .collect()
                    };
                    let (s, t) = (text(sizes[0]), text(sizes[1]));
                    let xs: Vec<i64> = (0..sizes[2]).map(|_| rng.below(4) as i64 - 1).collect();
                    let n = rng.below(8) as i64 - 2;
                    let mut solved = Vec::new();
                    for bit in 0..12 {
                        let real = session.run(&[
                            LawValue::Str(s.clone()),
                            LawValue::Str(t.clone()),
                            LawValue::Array(xs.iter().map(|x| LawValue::Int(*x)).collect()),
                            LawValue::Int(n),
                            LawValue::Int(bit),
                        ]);
                        let codes = s.bytes().chain(t.bytes()).map(u64::from);
                        let model = Model {
                            bv: codes
                                .chain(xs.iter().map(|x| *x as u64))
                                .chain([n as u64, bit as u64])
                                .collect(),
                            bools: vec![],
                        };
                        if digits && bit == 0 {
                            solved = digits_of(&run, &mut bank, &unknown, &model);
                        }
                        // The full question, whether any digits at all fit, takes much longer, and
                        // half a minute for numbers of 19 digits.
                        let said = match digits {
                            true if (round, bit) == (0, 3) && !expr.contains("9223") => {
                                predict_digits(&run, &mut bank, &unknown, &model)
                            }
                            true => predict_with(&run, &bank, &solved, &model),
                            false => predict(&run, &bank, &model),
                        };
                        let holds = matches!(said, Some(RunOutcome::Completed { asserts: 1 }));
                        let held = matches!(real, RunOutcome::Completed { asserts: 1 });
                        ones += usize::from(held);
                        assert!(
                            holds == held
                                && (held || matches!(real, RunOutcome::AssertFailed { .. })),
                            "{expr}: s={s:?} t={t:?} xs={xs:?} n={n} bit={bit}\n\
                             predicted {said:?}\nVM        {real:?}"
                        );
                    }
                }
            })
            .unwrap();
        }
    }
    assert!(ones > 10_000, "{ones}");
}

/// The same for floats. The bits of `x` and `y` may be anything; `n` and `m` are small integers.
#[test]
fn floats_agree_with_the_vm() {
    let cases = [
        "x + y == z",
        "x - y < z",
        "x * y <= z",
        "x / y > z",
        "x + 0.1 >= y",
        "-x == y",
        "x != x",
        "sys_abs(x) < y",
        "(if x < y { x } else { y }) == z",
        "f(n) + f(m) == z",
        "f(n) * f(m) < z",
        "f(n) / 8.0 * f(m) / 4.0 == f(n * m) / 32.0",
        "f(n) - 0.5 < f(m)",
        "f(n) / f(m) > z",
        "f(n) / 3.0 == f(m)",
        "1.0 / (f(n) * -1.0) < 0.0",
        "1.0 / (f(n) * 0.0) > 0.0",
        "1.0 / (f(n) / 4.0 - f(n) * 0.25) > 0.0",
        "1.0 / sys_ceil(f(n) / 4.0) < 0.0",
        "1.0 / -(f(n) * 0.0) < 0.0",
        "sys_floor(f(n) / 4.0) == f(m)",
        "sys_ceil(f(n) / 4.0) == f(m)",
        "sys_trunc(f(n) / 4.0) == f(m)",
        "sys_round(f(n) / 4.0) == f(m)",
        "sys_to_int(f(n) / 4.0) == m",
        "sys_to_int(f(n) * 1.5) == m",
        "f(big(n)) == f(big(n) + m)",
        "f(big(n)) + f(m) > z",
        "f(n) == m",
        "n < f(m) + 0.25",
        "sys_arr_new(3, f(n))[1] == f(m)",
        "total([f(n), f(m), 0.5]) == z",
        "pick(n, x, y) == z",
        "pick(n, 1.5, f(m)) == z",
        "x.cmp(y) == n",
    ];
    let pool = [
        0.0,
        -0.0,
        1.0,
        -1.0,
        0.5,
        0.1,
        3.0,
        1e300,
        -1e300,
        f64::MIN_POSITIVE,
        f64::from_bits(1),
        f64::MAX,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NAN,
    ];
    let mut rng = Rng(4711);
    let (mut yes, mut no) = (0, 0);
    for (case, close) in cases.iter().flat_map(|c| [(*c, false), (*c, true)]) {
        // An assertion of equality also accepts what is very close.
        let claim = match (close, case.split_once(" == ")) {
            (true, Some((a, b))) => format!("assert_eq({a}, {b})"),
            (true, None) => continue,
            (false, _) => format!("#assert({case})"),
        };
        let src = format!(
            r#"
use host

f(n: i64) : f64 => host.sys_to_float(n)
big(n: i64) : i64 => n * 9007199254740993
total(xs: _) {{
    sum = 0.0
    for xs {{ sum = sum + it }}
    sum
}}
pick(n: i64, x: f64, y: f64) : f64 {{
    if n > 1 {{ return x }}
    y
}}

#law("generated")
t(x: f64, y: f64, z: f64, n: i64, m: i64) {{
    {}
}}
"#,
            claim.replace("sys_", "host.sys_")
        );
        let r = analyze(&SourceFile::new("gen.sr", &src));
        assert!(!r.diagnostics.has_errors(), "{:?}\n{src}", r.diagnostics);
        let is_law = |i: &Item| matches!(i, Item::Function(f) if f.is_law());
        let item = r.module.items.iter().position(is_law).unwrap();
        let host = Some(std::sync::Arc::new(super_host::default_host_env()));
        let exec = VmLawExecutor::new(&r.module, &r.typed, &r.interner, ".", host).unwrap();
        let mut bank = Bank::new(64);
        let [x, y, z, n, m] = std::array::from_fn(|_| bank.var());
        let mut assume = bank.boolean(true);
        for t in [n, m] {
            let (low, high) = (bank.constant(-1000), bank.constant(1000));
            for limit in [bank.sle(low, t), bank.sle(t, high)] {
                assume = bank.and(assume, limit);
            }
        }
        let inputs = [
            SymInput::Float(x),
            SymInput::Float(y),
            SymInput::Float(z),
            SymInput::Int(n),
            SymInput::Int(m),
        ];
        let deadline = Instant::now() + Duration::from_secs(20);
        let run = exec.symbolic(item, &inputs, assume, &mut bank, Explore::Paths, deadline);
        assert_eq!(run.stuck, None, "{claim}");
        let later = Instant::now() + Duration::from_secs(60);
        exec.with_session(item, later, &mut |session| {
            for _ in 0..2000 {
                let mut float = |a: f64, b: f64| match rng.below(4) {
                    0 => f64::from_bits(rng.next()),
                    1 => pool[rng.below(pool.len())],
                    2 => a + b,
                    _ => a * b,
                };
                let x = float(1.5, 0.1);
                let y = float(x, 0.1);
                let z = float(x, y);
                let n = rng.below(13) as i64 - 6;
                let m = match rng.below(4) {
                    0 => n / 4,
                    1 => rng.below(2000) as i64 - 1000,
                    _ => rng.below(13) as i64 - 6,
                };
                let real = session.run(&[
                    LawValue::Float(x),
                    LawValue::Float(y),
                    LawValue::Float(z),
                    LawValue::Int(n),
                    LawValue::Int(m),
                ]);
                let model = Model {
                    bv: vec![x.to_bits(), y.to_bits(), z.to_bits(), n as u64, m as u64],
                    bools: vec![],
                };
                let said = predict(&run, &bank, &model);
                let holds = matches!(said, Some(RunOutcome::Completed { .. }));
                let held = matches!(real, RunOutcome::Completed { .. });
                *(if held { &mut yes } else { &mut no }) += 1;
                assert!(
                    holds == held && (held || matches!(real, RunOutcome::AssertFailed { .. })),
                    "{claim}: x={x:?} y={y:?} z={z:?} n={n} m={m}\n\
                     predicted {said:?}\nVM        {real:?}"
                );
            }
        })
        .unwrap();
    }
    assert!(yes > 10_000 && no > 10_000, "{yes} {no}");
}
