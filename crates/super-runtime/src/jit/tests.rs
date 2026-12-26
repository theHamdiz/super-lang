//! Every program here runs twice, in the interpreter alone and with everything that can be
//! compiled compiled on first use, and has to do the same.

mod random;

use super::*;
use crate::compiler::Compiler;
use crate::host::MathFn;
use crate::vm::Vm;
use super_core::{Diagnostics, SourceFile};
use super_frontend::{Lexer, Parser, SemanticAnalyzer};

/// What a program does as far as anyone can see.
#[derive(Debug, PartialEq)]
struct Outcome {
    printed: Vec<String>,
    result: String,
    trace: Vec<String>,
    asserts: usize,
}

fn compile(src: &str) -> (Chunk, Interner) {
    let source = SourceFile::new("t.sr", src);
    let mut interner = Interner::new();
    let mut diags = Diagnostics::new();
    let tokens = Lexer::new(&source.text, &mut interner, &mut diags).tokenize();
    let mut module = Parser::new(&tokens, &source.text, &mut interner, &mut diags).parse_module();
    super_frontend::macros::expand_module(&mut module, &mut interner, &mut diags);
    let typed = SemanticAnalyzer::new(&mut interner, &mut diags).analyze(&module);
    let errors: Vec<_> = diags.iter().map(ToString::to_string).collect();
    assert!(!diags.has_errors(), "{src}\n{}", errors.join("\n"));
    let meta = crate::optimize_module(&mut module, &typed, &mut interner);
    let chunk = Compiler::new(&mut interner, &typed, false)
        .with_opt_meta(meta)
        .compile(&module);
    (chunk, interner)
}

fn host() -> Arc<HostEnv> {
    let mut host = HostEnv::default();
    host.register_math("sys_sqrt", MathFn::Sqrt);
    host.register_math("sys_sin", MathFn::One(f64::sin));
    host.register_math("sys_pow", MathFn::Two(f64::powf));
    host.register_math("sys_to_int", MathFn::ToInt);
    host.register_math("sys_to_float", MathFn::ToFloat);
    Arc::new(host)
}

fn run(src: &str, options: JitOptions) -> (Outcome, JitStats) {
    let (chunk, interner) = compile(src);
    let mut vm = Vm::new(chunk, &interner).with_host(host());
    vm.set_jit(options);
    vm.capture_output();
    let result = vm.run();
    let (result, trace) = match result {
        Ok(value) => (format!("{value:?}"), Vec::new()),
        Err(error) => {
            let failure = vm.failure(error);
            let steps = failure.trace.iter();
            let steps = steps.map(|step| format!("{:?} {:?}", step.function, step.span));
            (failure.error.to_string(), steps.collect())
        }
    };
    let outcome = Outcome {
        printed: vm.output(),
        result,
        trace,
        asserts: vm.tests_passed(),
    };
    assert_eq!(
        exec::OWNED.get(),
        0,
        "arrays left in native frames by {src}"
    );
    (outcome, vm.jit_stats())
}

/// Compare the two ways, and return the common outcome and what the JIT did.
#[track_caller]
fn check(src: &str) -> (Outcome, JitStats) {
    let (expected, _) = run(src, JitOptions::OFF);
    let (outcome, stats) = run(src, JitOptions::EAGER);
    assert_eq!(expected, outcome, "{src}");
    if exec::SUPPORTED {
        assert!(stats.compiled > 0, "nothing was compiled of {src}");
    }
    (outcome, stats)
}

/// Like [`check`], for programs that native code runs from the first call to the last.
#[track_caller]
fn check_native(src: &str, printed: &[&str]) {
    let (outcome, stats) = check(src);
    assert_eq!(outcome.printed, printed, "{src}");
    if exec::SUPPORTED {
        // `main` prints, so each of its lines is an exit at most.
        let lines = src.matches("print(").count() as u64;
        assert!(stats.exits <= lines, "{} exits in {src}", stats.exits);
    }
}

#[test]
fn recursion_is_native() {
    check_native(
        "
fib(n: i64) : i64 {
    if n < 2 { return n }
    fib(n - 1) + fib(n - 2)
}
main() { print(fib(20)) }
",
        &["6765"],
    );
}

#[test]
fn functions_that_call_each_other() {
    check_native(
        "
even(n: i64) : bool { if n == 0 { true } else { odd(n - 1) } }
odd(n: i64) : bool { if n == 0 { false } else { even(n - 1) } }
main() { print(\"{even(500)} {odd(500)}\") }
",
        &["true false"],
    );
}

#[test]
fn integers_wrap_and_shift() {
    check_native(
        "
mix(a: i64, b: i64) : i64 {
    x = a + b
    x = x * 31 - a
    x = x ^ (b << 7) ^ (a >> 3) ^ (a >>> 5)
    x = (x | 5) & ~b
    x + (a << b) + (a >> b) + (a >>> b)
}
main() {
    print(mix(9223372036854775807, 1))
    print(mix(-9223372036854775807, 63))
    print(mix(123456789, 64))
    print(mix(-1, -1))
}
",
        &run(
            "
mix(a: i64, b: i64) : i64 {
    x = a + b
    x = x * 31 - a
    x = x ^ (b << 7) ^ (a >> 3) ^ (a >>> 5)
    x = (x | 5) & ~b
    x + (a << b) + (a >> b) + (a >>> b)
}
main() {
    print(mix(9223372036854775807, 1))
    print(mix(-9223372036854775807, 63))
    print(mix(123456789, 64))
    print(mix(-1, -1))
}
",
            JitOptions::OFF,
        )
        .0
        .printed
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>(),
    );
}

#[test]
fn division_of_every_sign() {
    check_native(
        "
quot(a: i64, b: i64) : i64 => a / b
rest(a: i64, b: i64) : i64 => a % b
fixed(a: i64) : i64 => a / 8 * 1000000 + a % 8 * 10000 + a / -1 + a % -1 + a / 10 + a % 10
main() {
    low = -9223372036854775807 - 1
    print(\"{quot(7, 2)} {quot(-7, 2)} {quot(7, -2)} {quot(-7, -2)}\")
    print(\"{rest(7, 2)} {rest(-7, 2)} {rest(7, -2)} {rest(-7, -2)}\")
    print(\"{quot(low, -1)} {rest(low, -1)} {quot(low, 1)}\")
    print(\"{fixed(17)} {fixed(-17)}\")
}
",
        &[
            "3 -3 -3 3",
            "1 -1 1 -1",
            "-9223372036854775808 0 -9223372036854775808",
            "2009991 -2009991",
        ],
    );
}

#[test]
fn floats_and_nan() {
    check(
        "
compare(a: f64, b: f64) : i64 {
    n = 0
    if a < b { n += 1 }
    if a <= b { n += 2 }
    if a > b { n += 4 }
    if a >= b { n += 8 }
    if a == b { n += 16 }
    if a != b { n += 32 }
    if !(a < b) { n += 64 }
    if !(a == b) { n += 128 }
    lt = a < b
    eq = a == b
    ne = a != b
    if lt || eq && !ne { n += 256 }
    n
}
main() {
    nan = 0.0 / 0.0
    inf = 1.0 / 0.0
    for a in [1.0, 2.0, nan, inf, -0.0] {
        for b in [1.0, nan, 0.0, inf, -inf] {
            print(compare(a, b))
        }
    }
}
",
    );
}

#[test]
fn float_arithmetic_and_math() {
    check(
        "
work(x: f64, y: f64) : f64 {
    a = x * y - x / y + x % y
    b = -a + a.abs()
    c = host.sys_sqrt(x) + host.sys_sin(y) + host.sys_pow(x, y)
    (a + b * c).round(3) + x.round()
}
convert(x: f64) : i64 => host.sys_to_int(x)
whole(n: i64) : i64 => host.sys_to_int(n)
widen(n: i64) : f64 => host.sys_to_float(n) / 3
main() {
    print(work(2.5, 1.25))
    print(work(-7.5, 2.0))
    print(convert(1e300))
    print(convert(-1e300))
    print(convert(0.0 / 0.0))
    print(convert(-3.99))
    print(widen(10))
    assert_eq(whole(9007199254740993), 9007199254740993)
    for x in [9223372036854775807.0, -9223372036854775808.0, 0.5] { print(convert(x)) }
}
",
    );
}

#[test]
fn loops_over_arrays() {
    check_native(
        "
sieve(n: i64) : i64 {
    marks = [0; n]
    count = 0
    for i in 2..n {
        if marks[i] == 0 {
            count += 1
            j = i * i
            while j < n {
                marks[j] = 1
                j += i
            }
        }
    }
    count
}
total(xs: _) : f64 {
    sum = 0.0
    for x in xs { sum += x * index }
    sum
}
scaled(n: i64) : f64 {
    xs = [1.5; n]
    for 0..n { xs[it] = xs[it] * it }
    total(xs) + xs.len
}
main() {
    print(sieve(1000))
    print(scaled(10))
}
",
        &["168", "437.5"],
    );
}

/// A loop that is hot already goes on in native code, wherever it is: over numbers or a list, inside
/// others, and in one that native code does not know.
#[test]
fn hot_loops_over_lists_are_entered_in_the_middle() {
    let options = JitOptions {
        rounds: 20,
        ..JitOptions::DEFAULT
    };
    let lists = "xs = (0..300).map(it * 3)\n    fs = (0..300).map(it * 0.5)\n    \
                 n = 0\n    f = 0.0\n";
    for body in [
        "for xs { n += it * index }",
        "for x in fs { f += x * 2.0 }",
        "for x in xs { for y in xs { n += x - y * index } }",
        "for x in xs { for 0..3 { n += x * it }\n        for y in fs { f += y } }",
        "for name in [\"a\", \"b\"] { for x in xs { n += x }\n        print(\"{name} {n}\") }",
        // The list belongs to the loop, whatever happens to the variable.
        "for x in xs { n += x\n        if index == 100 { xs = [1] } }\n    n += xs.len()",
        "for x in xs { n += x\n        xs[index] = 7 }\n    n += xs.len()",
        "for x in xs { n += x\n        if index == 250 { break } }",
        "for x in xs { n += x\n        if index == 250 { print(\"{x}\") } }",
        // Ends with an error in the middle.
        "for x in xs { n += fs[index + 10] > 0.0 ? 1 : 0 }",
    ] {
        let src = format!("main() {{\n    {lists}    {body}\n    print(\"{{n}} {{f}}\")\n}}\n");
        let (plain, _) = run(&src, JitOptions::OFF);
        let (native, stats) = run(&src, options);
        assert_eq!(plain, native, "{src}");
        let fails = !plain.trace.is_empty();
        assert_eq!(fails, body.contains("+ 10"), "{src}\n{}", plain.result);
        assert_eq!(stats.runs > 0, exec::SUPPORTED, "{body}: {stats:?}");
    }
}

#[test]
fn arrays_are_values() {
    check(
        "
change(xs: _, at: i64) : i64 {
    ys = xs
    ys[at] = 7
    ys[at] * 100 + xs[at]
}
grow(@xs: _, n: i64) {
    for 0..n { xs[it] = xs[it] + it }
}
twice(xs: _) : _ {
    ys = xs
    for 0..xs.len { ys[it] = xs[it] * 2 }
    ys
}
swap(@a: _, @b: _) {
    t = a
    a = b
    b = t
}
main() {
    xs = [1; 5]
    ys = xs
    print(change(xs, 2))
    grow(@xs, 5)
    print(xs)
    print(ys)
    print(twice(xs))
    swap(@xs, @ys)
    print(\"{xs} {ys}\")
    zs = [0.5; 3]
    zs[1] = 2
    print(zs)
}
",
    );
}

#[test]
fn errors_come_with_the_same_trace() {
    for (body, message) in [
        ("xs[n]", "panic: index 10 is out of bounds for length 3"),
        (
            "xs[0 - n]",
            "panic: index -10 is out of bounds for length 3",
        ),
        ("n / (n - 10)", "panic: division by zero (10 / 0)"),
        ("n % (n - 10)", "panic: remainder by zero (10 % 0)"),
        ("deep(n)", "panic: too deep"),
    ] {
        let (outcome, _) = check(&format!(
            "
deep(n: i64) : i64 {{
    if n == 0 {{ panic \"too deep\" }}
    deep(n - 1) + 1
}}
inner(n: i64) : i64 {{
    xs = [1; 3]
    {body}
}}
outer(n: i64) : i64 {{
    t = 0
    for i in 0..n + 1 {{
        if i == 10 {{ t += inner(i) }}
    }}
    t
}}
main() {{ print(outer(10)) }}
"
        ));
        assert_eq!(outcome.result, message);
        assert!(outcome.trace.len() >= 3, "{:?}", outcome.trace);
    }
}

#[test]
fn endless_recursion_overflows_in_order() {
    let (outcome, stats) = check(
        "
down(n: i64) : i64 { if n < 0 { 0 } else { down(n + 1) + 1 } }
main() { print(down(0)) }
",
    );
    assert_eq!(outcome.result, "panic: stack overflow");
    if exec::SUPPORTED {
        assert!(stats.exits > 100, "one native stack after another");
    }
}

#[test]
fn recursion_deeper_than_the_native_stack() {
    let (outcome, _) = check(
        "
sum(n: i64, xs: _) : i64 {
    if n == 0 { return xs[0] }
    sum(n - 1, xs) + n
}
main() { print(sum(5000, [3; 2])) }
",
    );
    assert_eq!(outcome.printed, ["12502503"]);
}

#[test]
fn what_native_code_does_not_know_happens_in_the_vm() {
    let (outcome, _) = check(
        "
step(i: i64, xs: _) : i64 {
    ys = xs
    ys[0] = i
    if i % 3 == 0 { print(\"at {i} {ys[0]} {xs[0]}\") }
    ys[0] + xs[1]
}
main() {
    xs = [4; 2]
    t = 0
    for i in 0..10 {
        for j in 0..2 { t += step(i, xs) * index }
    }
    print(t)
}
",
    );
    assert_eq!(outcome.printed.len(), 9);
}

#[test]
fn globals() {
    let (outcome, _) = check(
        "
Rate = 3
Scale = 0.5
count = 0
apply(n: i64) : f64 => n * Rate * Scale
note(n: i64) : f64 {
    count += 1
    apply(n)
}
main() {
    t = 0.0
    for 0..20 { t += note(it) }
    print(\"{t} {count}\")
}
",
    );
    assert_eq!(outcome.printed, ["285 20"]);
}

#[test]
fn a_host_may_change_a_constant() {
    let (chunk, mut interner) = compile("Rate = 3\napply(n: i64) : i64 => n * Rate\nmain() {}\n");
    let rate = interner.intern("Rate");
    let mut vm = Vm::new(chunk, &interner);
    vm.set_jit(JitOptions::EAGER);
    vm.run_init().expect("init");
    let apply = |vm: &mut Vm| match vm.call_named("apply", vec![Value::Int(5)]) {
        Ok(Value::Int(n)) => n,
        other => panic!("{other:?}"),
    };
    assert_eq!(apply(&mut vm), 15);
    vm.globals_mut().insert(rate, Value::Int(4));
    assert_eq!(apply(&mut vm), 20);
    vm.globals_mut().insert(rate, Value::Int(3));
    assert_eq!(apply(&mut vm), 15);
}

#[test]
fn tasks_share_the_code() {
    let (outcome, _) = check(
        "
work(n: i64) : i64 {
    t = 0
    for i in 0..n { t += i * i % 7 }
    t
}
main() {
    a = spawn { work(1000) }
    b = spawn { work(2000) }
    x = await a
    y = await b
    print(x + y)
}
",
    );
    assert_eq!(outcome.printed.len(), 1);
}

#[test]
fn assertions_are_counted() {
    let (outcome, _) = check(
        "
verify(n: i64) {
    for 0..n { assert_eq(it * 2, it + it) }
    assert_eq(0.5 + 0.25, 0.75)
}
main() { verify(10) }
",
    );
    assert_eq!(outcome.asserts, 11);
    let (outcome, _) = check(
        "
verify(n: i64) { for 0..n { assert_eq(it * it, it + it) } }
main() { verify(10) }
",
    );
    assert!(outcome.result.starts_with("assertion failed"));
}

#[test]
fn compiles_only_what_is_hot() {
    let src = "
once(n: i64) : i64 { n + 1 }
often(n: i64) : i64 { if n > 0 { often(n - 1) } else { 0 } }
main() {
    print(once(1))
    for 0..1000 { often(1) }
}
";
    let hot = JitOptions {
        enabled: true,
        calls: 50,
        rounds: 5000,
    };
    let (_, stats) = run(src, hot);
    assert_eq!(stats.compiled, usize::from(exec::SUPPORTED));
    assert_eq!(run(src, JitOptions::OFF).1, JitStats::default());
}

#[test]
fn code_that_always_gives_up_is_left_alone() {
    let hot = JitOptions {
        enabled: true,
        calls: 10,
        rounds: 10,
    };
    let (_, stats) = run(
        "
pick(n: i64, words: _) : i64 {
    if n < 0 { return n }
    words[n % 2].len
}
main() {
    t = 0
    words = [\"a\", \"bc\"]
    for 0..20000 { t += pick(it, words) }
    print(t)
}
",
        hot,
    );
    assert!(stats.exits < 100, "{} exits", stats.exits);
}

#[test]
fn listing_names_what_stays_in_the_vm() {
    let (chunk, interner) = compile(
        "
add(a: i64, b: i64) : i64 => a + b
first(xs: _) : f64 { xs[0] * 0.5 }
hello(name: str) { print(name) }
shout() { print(1) }
main() {
    print(add(1, 2))
    print(first([1.0; 2]))
    hello(\"x\")
    shout()
}
",
    );
    let text = listing(chunk, &interner, Some(&host()));
    if !exec::SUPPORTED {
        return assert!(text.contains("does not support"));
    }
    assert!(text.contains("add(i64, i64):"), "{text}");
    assert!(text.contains("first([f64]):"), "{text}");
    assert!(
        text.contains("hello(_):\n  ; stays in the VM because of TakeLocal(0)"),
        "{text}"
    );
    assert!(
        text.contains("shout():\n  ; stays in the VM because of Print"),
        "{text}"
    );
    assert!(text.contains(" ret\n"), "{text}");
}

/// Emit every instruction with several operands. Returns the listing without addresses.
fn every_instruction<A: Asm>() -> Vec<(String, String)> {
    use types::{Cond, FloatOp, IntOp};
    let mut asm = A::new(Code::listed());
    let (t, p) = (A::TEMPS, A::PINS);
    let last = |r: &[u8]| *r.last().expect("some registers");
    let (a, b, c) = (t[0], p[0].reg, last(t));
    let (d, e, f) = (
        A::FLOAT_TEMPS[0],
        A::FLOAT_PINS[0].reg,
        last(A::FLOAT_TEMPS),
    );
    let near = asm.code().label();
    asm.code().bind(near);
    asm.trampoline();
    asm.enter();
    asm.unwind();
    asm.leave(true);
    asm.mov(a, b);
    asm.fmov(d, e);
    for n in [
        0,
        1,
        -1,
        65536,
        -65537,
        i64::MAX,
        i64::MIN,
        0x1234_5678_9abc_def0,
    ] {
        asm.imm(b, n);
    }
    asm.float_from_bits(e, a);
    asm.float_to_bits(b, d);
    for off in [0, 8, 120, 128, 4088] {
        asm.load(a, off);
        asm.store(b, off);
        asm.fload(d, off);
        asm.fstore(e, off);
        asm.address(c, off);
    }
    asm.ctx_store(b, 8);
    asm.ctx_load(b, 16);
    asm.ctx_add(8, 1);
    asm.ctx_take(0, near);
    for op in [
        IntOp::Add,
        IntOp::Sub,
        IntOp::Mul,
        IntOp::And,
        IntOp::Or,
        IntOp::Xor,
        IntOp::Shl,
        IntOp::Shr,
        IntOp::UShr,
    ] {
        asm.int(op, a, b, c);
        asm.int(op, c, b, c);
        asm.int(op, a, a, a);
        for n in [1, 5, 63, -3, 4096, 1 << 33] {
            asm.int_imm(op, a, b, n);
        }
    }
    for rem in [false, true] {
        asm.divide(rem, a, b, c);
        for by in [1, 2, 64, 10, -1, -7] {
            asm.divide_imm(rem, c, b, by);
        }
    }
    asm.neg(a, b);
    asm.not(b, a);
    asm.abs(a, b);
    asm.predecessor(b, b);
    asm.cmp(a, b);
    for n in [0, 100, 5000, -1, 1 << 40] {
        asm.cmp_imm(b, n);
    }
    for cond in [Cond::Eq, Cond::Ne, Cond::Lt, Cond::Le, Cond::Gt, Cond::Ge] {
        asm.jump_if(cond, near);
        asm.set_if(cond, a);
        asm.jump_float(cond, d, e, true, near);
        asm.jump_float(cond, e, f, false, near);
        asm.set_float(cond, b, d, f);
    }
    asm.jump_not_below(near);
    asm.jump_zero(a, true, near);
    asm.jump_zero(b, false, near);
    asm.jump(near);
    for op in [FloatOp::Add, FloatOp::Sub, FloatOp::Mul, FloatOp::Div] {
        asm.float(op, d, e, f);
        asm.float(op, f, e, f);
    }
    asm.fneg(d, e);
    asm.fabs(e, d);
    asm.fsqrt(d, e);
    asm.to_float(e, b);
    asm.to_int(b, e, near);
    asm.element(a, c, b);
    asm.set_element(b, a, c);
    asm.felement(e, a, b);
    asm.set_felement(d, c, b);
    asm.call(near);
    asm.call_address(0x1234_5678_9abc);
    asm.shift_frame(16);
    asm.shift_frame(-4096);
    asm.jump_gave_up(near);
    assert!(asm.link());
    let bytes = std::mem::take(&mut asm.code().bytes);
    let lines = asm.code().listing.take().expect("a listing");
    let lines: Vec<_> = lines.into_iter().filter(|line| !line.remark).collect();
    let ends = lines.iter().skip(1).map(|line| line.at);
    let ends: Vec<_> = ends.chain([bytes.len()]).collect();
    let hex = |at: usize, end: usize| bytes[at..end].iter().map(|b| format!("{b:02x}")).collect();
    let pairs = lines.into_iter().zip(ends);
    pairs
        .map(|(line, end)| (hex(line.at, end), line.text))
        .collect()
}

/// The bytes in these files are those that an assembler makes of the text next to them.
#[test]
fn encodings() {
    let list = |pairs: Vec<(String, String)>| {
        let lines = pairs.iter().map(|(hex, text)| format!("{hex} {text}\n"));
        lines.collect::<String>()
    };
    let x64 = list(every_instruction::<x64::X64>());
    let a64 = list(every_instruction::<a64::A64>());
    if let Ok(dir) = std::env::var("SUPER_WRITE_ENCODINGS") {
        std::fs::write(format!("{dir}/x64.txt"), &x64).expect("write");
        std::fs::write(format!("{dir}/a64.txt"), &a64).expect("write");
    }
    assert!(x64 == include_str!("encodings/x64.txt"), "{x64}");
    assert!(a64 == include_str!("encodings/a64.txt"), "{a64}");
}
