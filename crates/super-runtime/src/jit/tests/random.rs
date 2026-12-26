//! Programs made at random from what native code covers, with some of what it does not.

use super::{JitOptions, exec, run};
use std::fmt::Write;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ty {
    Int,
    Float,
    Bool,
    Ints,
    Floats,
}

struct Function {
    name: String,
    params: Vec<(Ty, bool)>,
    ret: Ty,
    /// About how many steps a call takes.
    cost: u64,
}

struct Var {
    name: String,
    ty: Ty,
    /// Whether it may be assigned to.
    open: bool,
}

struct Generator {
    seed: u64,
    out: String,
    vars: Vec<Var>,
    functions: Vec<Function>,
    names: u32,
    /// How often the code at hand runs in one call.
    rounds: u64,
    cost: u64,
    loops: u32,
    ret: Ty,
    /// The function may call itself, that many times more.
    itself: Option<(Function, u32)>,
    /// Nothing is printed on the way, so that native code can run for longer.
    quiet: bool,
}

const MAX_COST: u64 = 20_000;

impl Generator {
    fn below(&mut self, n: u64) -> u64 {
        // xorshift64*
        self.seed ^= self.seed >> 12;
        self.seed ^= self.seed << 25;
        self.seed ^= self.seed >> 27;
        (self.seed.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) % n
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }

    fn pick<'a, T>(&mut self, of: &'a [T]) -> &'a T {
        &of[self.below(of.len() as u64) as usize]
    }

    fn name(&mut self, prefix: &str) -> String {
        self.names += 1;
        format!("{prefix}{}", self.names)
    }

    fn var(&mut self, ty: Ty, open: bool) -> Option<String> {
        let fitting = self.vars.iter().filter(|v| v.ty == ty && (v.open || !open));
        let names: Vec<_> = fitting.map(|v| v.name.clone()).collect();
        (!names.is_empty()).then(|| self.pick(&names).clone())
    }

    fn line(&mut self, text: &str) {
        self.cost += 4 * self.rounds;
        let _ = writeln!(self.out, "{text}");
    }

    fn literal(&mut self, ty: Ty) -> String {
        match ty {
            Ty::Int => match self.below(8) {
                0 => "9223372036854775807".into(),
                1 => "(-9223372036854775807 - 1)".into(),
                2 => "4294967296".into(),
                3 => "(-1)".into(),
                _ => self.below(20).to_string(),
            },
            Ty::Float => self
                .pick(&["0.0", "1.5", "(-2.25)", "1e300", "0.1", "3.0", "(-0.0)"])
                .to_string(),
            Ty::Bool => self.pick(&["true", "false"]).to_string(),
            Ty::Ints => format!("[{}; {}]", self.below(9), 1 + self.below(6)),
            Ty::Floats => format!("[{}.5; {}]", self.below(9), 1 + self.below(6)),
        }
    }

    /// An index that is most often a good one.
    fn index(&mut self, array: &str, depth: u32) -> String {
        let n = self.expr(Ty::Int, depth);
        if self.chance(4) {
            n
        } else {
            format!("({n} >>> 1) % {array}.len")
        }
    }

    fn call(&mut self, ty: Ty, depth: u32) -> Option<String> {
        if let Some((function, left)) = &mut self.itself
            && function.ret == ty
            && *left > 0
        {
            *left -= 1;
            let (name, params) = (function.name.clone(), function.params.clone());
            let mut args = vec!["n - 1".to_owned()];
            for (ty, by_ref) in &params[1..] {
                args.push(self.arg(*ty, *by_ref, depth)?);
            }
            return Some(format!("{name}({})", args.join(", ")));
        }
        let room = MAX_COST.saturating_sub(self.cost) / self.rounds;
        let fitting: Vec<_> = (0..self.functions.len())
            .filter(|f| self.functions[*f].ret == ty && self.functions[*f].cost < room)
            .collect();
        if fitting.is_empty() {
            return None;
        }
        let function = *self.pick(&fitting);
        self.cost += self.functions[function].cost * self.rounds;
        let name = self.functions[function].name.clone();
        let mut args = Vec::new();
        for (i, (ty, by_ref)) in self.functions[function].params.clone().iter().enumerate() {
            args.push(if i == 0 {
                self.below(6).to_string()
            } else {
                self.arg(*ty, *by_ref, depth)?
            });
        }
        Some(format!("{name}({})", args.join(", ")))
    }

    fn arg(&mut self, ty: Ty, by_ref: bool, depth: u32) -> Option<String> {
        if by_ref {
            return self.var(ty, true).map(|name| format!("@{name}"));
        }
        Some(self.expr(ty, depth.saturating_sub(1)))
    }

    fn expr(&mut self, ty: Ty, depth: u32) -> String {
        if depth == 0 || self.chance(15) {
            if self.chance(75)
                && let Some(name) = self.var(ty, false)
            {
                return name;
            }
            return self.literal(ty);
        }
        if self.chance(12)
            && let Some(call) = self.call(ty, depth)
        {
            return call;
        }
        let depth = depth - 1;
        match ty {
            Ty::Int => match self.below(13) {
                0..6 => {
                    let op = *self.pick(&["+", "-", "*", "&", "|", "^", "<<", ">>", ">>>"]);
                    format!("({} {op} {})", self.expr(ty, depth), self.expr(ty, depth))
                }
                6 => {
                    let op = *self.pick(&["/", "%"]);
                    let by = self.expr(ty, depth);
                    let by = match self.below(20) {
                        0 => by,
                        1..8 => self.pick(&["1", "8", "7", "-1", "-16", "1000"]).to_string(),
                        _ => format!("({by} | 1)"),
                    };
                    format!("({} {op} {by})", self.expr(ty, depth))
                }
                7 => format!("(-{})", self.expr(ty, depth)),
                8 => format!("(~{})", self.expr(ty, depth)),
                9 => format!("{}.abs()", self.expr(ty, 0)),
                10 => match self.var(Ty::Ints, false) {
                    Some(array) => format!("{array}[{}]", self.index(&array, depth)),
                    None => self.expr(ty, depth),
                },
                11 => match self.var(Ty::Floats, false) {
                    Some(array) => format!("{array}.len"),
                    None => self.expr(ty, depth),
                },
                _ => format!("host.sys_to_int({})", self.expr(Ty::Float, depth)),
            },
            Ty::Float => match self.below(12) {
                0..5 => {
                    let op = *self.pick(&["+", "-", "*", "/", "%"]);
                    let other = if self.chance(20) { Ty::Int } else { ty };
                    format!(
                        "({} {op} {})",
                        self.expr(ty, depth),
                        self.expr(other, depth)
                    )
                }
                5 => format!("(-{})", self.expr(ty, depth)),
                6 => format!("host.sys_to_float({})", self.expr(Ty::Int, depth)),
                7 => format!("host.sys_sqrt({})", self.expr(ty, depth)),
                8 => format!("host.sys_sin({})", self.expr(ty, depth)),
                9 => format!("host.sys_pow({}, 1.5)", self.expr(ty, depth)),
                _ => match self.var(Ty::Floats, false) {
                    Some(array) => format!("{array}[{}]", self.index(&array, depth)),
                    None => self.expr(ty, depth),
                },
            },
            Ty::Bool => match self.below(6) {
                0..4 => {
                    let of = *self.pick(&[Ty::Int, Ty::Float]);
                    let op = *self.pick(&["<", "<=", ">", ">=", "==", "!="]);
                    format!("({} {op} {})", self.expr(of, depth), self.expr(of, depth))
                }
                4 => {
                    let op = *self.pick(&["&&", "||"]);
                    format!("({} {op} {})", self.expr(ty, depth), self.expr(ty, depth))
                }
                _ => format!("!({})", self.expr(ty, depth)),
            },
            Ty::Ints | Ty::Floats => match self.var(ty, false) {
                Some(name) => name,
                None => self.literal(ty),
            },
        }
    }

    fn block(&mut self, size: u64, depth: u32) {
        let known = self.vars.len();
        for _ in 0..1 + self.below(size) {
            self.statement(depth);
        }
        self.vars.truncate(known);
    }

    /// The body of a loop that runs about `rounds` times.
    fn loop_body(&mut self, rounds: u64, depth: u32) {
        self.rounds *= rounds;
        self.loops += 1;
        self.block(3, depth - 1);
        if self.chance(15) {
            let cond = self.expr(Ty::Bool, 1);
            let how = *self.pick(&["break", "continue"]);
            self.line(&format!("if {cond} {{ {how} }}"));
        }
        self.block(1, 0);
        self.loops -= 1;
        self.rounds /= rounds;
        self.line("}");
    }

    fn new_var(&mut self, name: String, ty: Ty, open: bool) {
        self.vars.push(Var { name, ty, open });
    }

    fn any_type(&mut self) -> Ty {
        *self.pick(&[
            Ty::Int,
            Ty::Int,
            Ty::Int,
            Ty::Float,
            Ty::Float,
            Ty::Bool,
            Ty::Ints,
            Ty::Floats,
        ])
    }

    fn statement(&mut self, depth: u32) {
        let kind = if depth == 0 {
            self.below(60)
        } else {
            self.below(100)
        };
        match kind {
            0..15 => {
                let (ty, name) = (self.any_type(), self.name("v"));
                let value = self.expr(ty, 3);
                self.line(&format!("{name} = {value}"));
                self.new_var(name, ty, true);
            }
            15..35 => {
                let ty = self.any_type();
                if let Some(name) = self.var(ty, true) {
                    let value = self.expr(ty, 3);
                    self.line(&format!("{name} = {value}"));
                }
            }
            35..53 => {
                let (array, element) = *self.pick(&[(Ty::Ints, Ty::Int), (Ty::Floats, Ty::Float)]);
                if let Some(name) = self.var(array, true) {
                    let index = self.index(&name, 1);
                    let op = *self.pick(&["=", "=", "+=", "-="]);
                    let value = self.expr(element, 2);
                    self.line(&format!("{name}[{index}] {op} {value}"));
                }
            }
            53..55 => {
                let ty = self.any_type();
                let value = self.expr(ty, 1);
                let name = self.name("p");
                self.line(&format!("{name} = {value}"));
                if self.quiet {
                    return self.new_var(name, ty, true);
                }
                self.line(&format!("print(\"{name} {{{name}}}\")"));
            }
            55..57 => {
                let value = self.expr(Ty::Int, 1);
                let same = if self.chance(95) { "" } else { " + 1" };
                let name = self.name("a");
                self.line(&format!("{name} = {value}"));
                self.line(&format!("assert_eq({name}, {name}{same})"));
            }
            57..60 => {
                let cond = self.expr(Ty::Bool, 2);
                let ty = self.ret;
                if self.loops > 0 || depth > 0 {
                    let value = self.expr(ty, 2);
                    self.line(&format!("if {cond} {{ return {value} }}"));
                }
            }
            60..78 => {
                let cond = self.expr(Ty::Bool, 2);
                self.line(&format!("if {cond} {{"));
                self.block(3, depth - 1);
                if self.chance(50) {
                    self.line("} else {");
                    self.block(3, depth - 1);
                }
                self.line("}");
            }
            _ if self.loops >= 2 || self.rounds > 200 => {}
            78..88 => {
                let name = self.name("i");
                let from = self.below(3);
                let to = self.expr(Ty::Int, 1);
                self.line(&format!("for {name} in {from}..({to} & 7) {{"));
                self.new_var(name, Ty::Int, false);
                self.loop_body(6, depth);
                self.vars.pop();
            }
            88..94 => {
                let (array, element) = *self.pick(&[(Ty::Ints, Ty::Int), (Ty::Floats, Ty::Float)]);
                let over = self.expr(array, 1);
                let name = self.name("x");
                self.line(&format!("for {name} in {over} {{"));
                self.new_var(name, element, false);
                self.loop_body(6, depth);
                self.vars.pop();
            }
            _ => {
                let name = self.name("w");
                let rounds = 1 + self.below(8);
                self.line(&format!("{name} = 0"));
                self.new_var(name.clone(), Ty::Int, false);
                self.line(&format!("while {name} < {rounds} {{"));
                self.line(&format!("{name} += 1"));
                self.loop_body(rounds, depth);
            }
        }
    }

    fn function(&mut self) {
        let name = self.name("f");
        let mut params = vec![(Ty::Int, false)];
        for _ in 0..self.below(5) {
            let ty = self.any_type();
            params.push((ty, self.chance(25)));
        }
        let ret = self.any_type();
        self.vars.clear();
        self.new_var("n".into(), Ty::Int, false);
        let mut declared = vec!["n: i64".to_owned()];
        for (ty, by_ref) in &params[1..] {
            let param = self.name("q");
            let ty_name = match ty {
                Ty::Int => "i64",
                Ty::Float => "f64",
                Ty::Bool => "bool",
                Ty::Ints | Ty::Floats => "_",
            };
            let sigil = if *by_ref { "@" } else { "" };
            declared.push(format!("{sigil}{param}: {ty_name}"));
            self.new_var(param, *ty, *by_ref);
        }
        let ret_name = match ret {
            Ty::Int => "i64",
            Ty::Float => "f64",
            Ty::Bool => "bool",
            Ty::Ints | Ty::Floats => "_",
        };
        (self.rounds, self.cost, self.loops, self.ret) = (1, 0, 0, ret);
        self.line(&format!("{name}({}) : {ret_name} {{", declared.join(", ")));
        let function = Function {
            name,
            params,
            ret,
            cost: 0,
        };
        let recursive = self.chance(40);
        if recursive {
            let value = self.expr(ret, 1);
            self.line(&format!("if n <= 0 {{ return {value} }}"));
        }
        self.itself = recursive.then_some((function, 0));
        // Calls of itself only outside of loops, two at most.
        let at_call = |g: &mut Self| {
            if let Some((_, left)) = &mut g.itself {
                *left = 1;
            }
            let value = g.expr(ret, 3);
            if let Some((_, left)) = &mut g.itself {
                *left = 0;
            }
            value
        };
        self.statement(3);
        let early = at_call(self);
        let kept = self.name("r");
        self.line(&format!("{kept} = {early}"));
        self.new_var(kept, ret, true);
        for _ in 0..1 + self.below(5) {
            self.statement(3);
        }
        let value = at_call(self);
        self.line(&format!("return {value}"));
        self.line("}");
        let calls = if recursive { 64 } else { 1 };
        // `itself` was moved out of reach only while it was being defined.
        if let Some((function, _)) = self.itself.take() {
            self.functions.push(Function {
                cost: self.cost * calls,
                ..function
            });
        }
    }

    fn program(seed: u64) -> String {
        let mut g = Self {
            seed: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
            out: String::new(),
            vars: Vec::new(),
            functions: Vec::new(),
            names: 0,
            rounds: 1,
            cost: 0,
            loops: 0,
            ret: Ty::Int,
            itself: None,
            quiet: false,
        };
        g.quiet = g.chance(50);
        for _ in 0..1 + g.below(4) {
            g.function();
        }
        g.vars.clear();
        (g.rounds, g.cost, g.ret) = (1, 0, Ty::Int);
        g.line("main() : i64 {");
        for ty in [Ty::Int, Ty::Float, Ty::Ints, Ty::Floats, Ty::Bool] {
            let (name, value) = (g.name("m"), g.literal(ty));
            g.line(&format!("{name} = {value}"));
            g.new_var(name, ty, true);
        }
        for f in 0..g.functions.len() {
            for _ in 0..3 {
                let params = g.functions[f].params.clone();
                let mut args = vec![g.below(7).to_string()];
                for (ty, by_ref) in &params[1..] {
                    args.extend(g.arg(*ty, *by_ref, 2));
                }
                let (name, r) = (g.functions[f].name.clone(), g.name("r"));
                g.line(&format!("{r} = {name}({})", args.join(", ")));
                g.line(&format!("print({r})"));
            }
        }
        g.statement(3);
        for name in g.vars.iter().map(|v| v.name.clone()).collect::<Vec<_>>() {
            g.line(&format!("print({name})"));
        }
        g.line("0\n}");
        g.out
    }
}

/// `SUPER_JIT_PROGRAMS=n` tries `n` programs instead of a few.
#[test]
fn random_programs_do_the_same() {
    let count = std::env::var("SUPER_JIT_PROGRAMS").ok();
    let count = count.and_then(|n| n.parse().ok()).unwrap_or(400);
    let first = std::env::var("SUPER_JIT_SEED").ok();
    let first = first.and_then(|n| n.parse().ok()).unwrap_or(0);
    let soon = JitOptions {
        enabled: true,
        calls: 2,
        rounds: 3,
    };
    let (mut compiled, mut finished) = (0, 0);
    for seed in first..first + count {
        let program = Generator::program(seed);
        let (expected, _) = run(&program, JitOptions::OFF);
        finished += u64::from(expected.trace.is_empty());
        for options in [JitOptions::EAGER, soon] {
            let (outcome, stats) = run(&program, options);
            assert_eq!(expected, outcome, "seed {seed}, {options:?}:\n{program}");
            compiled += stats.compiled;
        }
    }
    // The programs are of some use only if most of them run to the end.
    assert!(finished * 2 > count, "{finished} of {count} finished");
    assert!(compiled as u64 > count || !exec::SUPPORTED);
}
