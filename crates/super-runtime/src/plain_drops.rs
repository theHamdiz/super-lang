//! Types whose `drop` only gives a buffer back, where no second holder ever exists.
//!
//! Such a value stays in the variable that it was made for: it is only lent to calls and looked
//! into. Then nobody has to count its holders. Its buffer is given back where the block of the
//! variable ends, and to all other code the type is a plain struct, with typed native code and
//! all. Where any code of the program does more with one, its type stays with [`crate::drops`].

use std::collections::{BTreeMap, BTreeSet, HashSet};

use super_core::{Interner, SymId};

use crate::bytecode::{Chunk, Op};
use crate::traits::bare_name;
use crate::value::Value;

/// Host functions that end a buffer, and do nothing for one that has ended.
const ENDS: &[&str] = &["sys_sb_free"];

/// How many ops of no effect the compiler writes behind each `Release`, so that there is room for
/// what takes its place here.
pub(crate) const ROOM: usize = 3;

/// What an operand is with respect to the type.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Is {
    Other,
    /// Just made, and in no variable yet.
    New,
    /// What a variable holds.
    Lent,
}

#[derive(Clone, PartialEq)]
struct State {
    stack: Vec<Is>,
    /// The variables that hold a value to be ended.
    full: BTreeSet<u16>,
}

/// The type, and what its `drop` does.
struct Plain {
    name: SymId,
    method: usize,
    field: SymId,
    end: SymId,
}

struct Walk<'a> {
    chunk: &'a Chunk,
    plain: &'a Plain,
    /// The functions that can run, and the parameters that get such a value.
    reached: BTreeMap<usize, BTreeSet<u16>>,
    /// Functions that return a new one, and those that return anything else.
    makers: BTreeSet<usize>,
    others: BTreeSet<usize>,
    /// Functions that are used as values.
    values: BTreeSet<usize>,
    /// The `Release` ops that end one.
    ends: BTreeSet<usize>,
    /// Some code does more with such a value.
    escapes: bool,
}

/// Rewrites the releases of such types, and answers which these are.
pub(crate) fn settle(
    chunk: &mut Chunk,
    names: &Interner,
    methods: &[(SymId, u16)],
) -> HashSet<SymId> {
    let mut done = HashSet::new();
    for (name, method) in methods {
        let Some(plain) = Plain::of(chunk, names, *name, usize::from(*method)) else {
            continue;
        };
        let Some(ends) = Walk::new(chunk, &plain, methods).run() else {
            continue;
        };
        for at in ends {
            let Op::Release(slot) = chunk.ops[at] else {
                unreachable!("noted for a release");
            };
            let code = [
                Op::LoadLocal(slot),
                Op::GetField(plain.field),
                Op::CallHost(plain.end, 1),
                Op::Pop,
            ];
            chunk.ops[at..=at + ROOM].clone_from_slice(&code);
        }
        // Nothing notes any more whether it has run.
        let first = chunk.functions[plain.method].entry as usize;
        if matches!(chunk.ops[first], Op::BeginDrop) {
            let yes = chunk.add_const(Value::Bool(true));
            chunk.ops[first] = Op::LoadConst(yes);
        }
        done.insert(*name);
    }
    done
}

impl Plain {
    fn of(chunk: &Chunk, names: &Interner, name: SymId, method: usize) -> Option<Self> {
        let mut found = None;
        let mut last = [None, None];
        let mut at = chunk.functions[method].entry as usize;
        loop {
            let op = chunk.ops.get(at)?;
            match op {
                Op::Nop | Op::Release(_) => {
                    at += 1;
                    continue;
                }
                Op::CallHost(end, 1) if ENDS.contains(&bare_name(names.resolve(*end))) => {
                    let [Some(Op::LoadLocal(0)), Some(Op::GetField(field))] = last else {
                        return None;
                    };
                    let own = Self {
                        name,
                        method,
                        field,
                        end: *end,
                    };
                    if found.replace(own).is_some() {
                        return None;
                    }
                }
                Op::BeginDrop
                | Op::JumpIfTrue(_)
                | Op::LoadConst(_)
                | Op::LoadLocal(0)
                | Op::GetField(_)
                | Op::Pop => {}
                Op::Return if found.is_some() => return found,
                // The code for one that has been dropped before.
                Op::Return => {}
                _ => return None,
            }
            last = [last[1].take(), Some(op.clone())];
            at += 1;
        }
    }
}

impl<'a> Walk<'a> {
    fn new(chunk: &'a Chunk, plain: &'a Plain, methods: &[(SymId, u16)]) -> Self {
        // No call leads to the `drop` of the other types.
        let others = methods.iter().map(|(_, f)| usize::from(*f));
        let others = others.filter(|f| *f != plain.method);
        Self {
            chunk,
            plain,
            reached: others.map(|f| (f, BTreeSet::new())).collect(),
            makers: BTreeSet::new(),
            others: BTreeSet::new(),
            values: BTreeSet::new(),
            ends: BTreeSet::new(),
            escapes: false,
        }
    }

    /// `None` where any code does more with such a value.
    fn run(mut self) -> Option<BTreeSet<usize>> {
        loop {
            let known = (self.reached.clone(), self.makers.clone());
            // What was found with less knowledge does not count.
            self.escapes = false;
            self.ends.clear();
            self.others.clear();
            let tests = self.chunk.tests.iter().map(|test| test.entry as usize);
            for entry in [0].into_iter().chain(tests) {
                self.body(entry, None);
            }
            for f in known.0.keys() {
                self.body(self.chunk.functions[*f].entry as usize, Some(*f));
            }
            if known == (self.reached.clone(), self.makers.clone()) {
                break;
            }
        }
        let mixed = !self.makers.is_disjoint(&self.others);
        let hidden = !self.makers.is_disjoint(&self.values);
        let own = self.reached.contains_key(&self.plain.method);
        (!self.escapes && !mixed && !hidden && !own).then_some(self.ends)
    }

    fn body(&mut self, entry: usize, function: Option<usize>) {
        let start = State {
            stack: Vec::new(),
            full: BTreeSet::new(),
        };
        let mut before = BTreeMap::from([(entry, start)]);
        let mut todo = vec![entry];
        while let Some(at) = todo.pop() {
            let Some(op) = self.chunk.ops.get(at) else {
                continue;
            };
            let mut state = before[&at].clone();
            self.step(at, op, function, &mut state);
            let ends = matches!(op, Op::Jump(_) | Op::Return | Op::Halt | Op::Panic);
            let next = (!ends).then_some(at + 1);
            for to in next.into_iter().chain(op.jump_target().map(|t| t as usize)) {
                match before.get(&to) {
                    None => {
                        before.insert(to, state.clone());
                        todo.push(to);
                    }
                    // Whether there is one to end must not depend on the way here.
                    Some(known) => self.escapes |= *known != state,
                }
            }
        }
    }

    fn step(&mut self, at: usize, op: &Op, function: Option<usize>, state: &mut State) {
        let (pops, pushes) = op.stack_effect();
        let args = (state.stack).split_off(state.stack.len().saturating_sub(pops));
        let any = args.iter().any(|is| *is != Is::Other);
        let lent = function.and_then(|f| self.reached.get(&f));
        let is_param = |slot: &u16| lent.is_some_and(|lent| lent.contains(slot));
        let holds = |state: &State, slot: &u16| state.full.contains(slot) || is_param(slot);
        let result = match op {
            Op::LoadLocal(slot) if holds(state, slot) => Is::Lent,
            Op::StoreLocal(slot) => {
                self.escapes |= args == [Is::Lent] || holds(state, slot);
                if args == [Is::New] {
                    state.full.insert(*slot);
                }
                return;
            }
            Op::Release(slot) => {
                if state.full.remove(slot) {
                    let room = self.chunk.ops.get(at + 1..=at + ROOM);
                    self.escapes |=
                        room.is_none_or(|ops| !ops.iter().all(|op| matches!(op, Op::Nop)));
                    self.ends.insert(at);
                }
                return;
            }
            Op::Move(a, b) => {
                self.escapes |= holds(state, a) || holds(state, b);
                return;
            }
            Op::TakeLocal(slot) | Op::TakeField(slot, _) => {
                self.escapes |= holds(state, slot);
                Is::Other
            }
            Op::MakeStruct(Some(name), _) if *name == self.plain.name && !any => Is::New,
            Op::GetField(_) | Op::Pop if args == [Is::Lent] => Is::Other,
            Op::Dup => match state.stack.last() {
                Some(Is::New) => {
                    self.escapes = true;
                    Is::Other
                }
                top => top.copied().unwrap_or(Is::Other),
            },
            Op::Call(f, _) | Op::CallMut(f, ..) => {
                let f = usize::from(*f);
                self.escapes |= args.contains(&Is::New);
                if let Op::CallMut(_, _, id) = op {
                    let pairs = self.chunk.mut_writebacks.get(usize::from(*id));
                    for (slot, param) in pairs.into_iter().flatten() {
                        // Nothing else comes back than what was lent.
                        let is_lent = args.get(usize::from(*param)) == Some(&Is::Lent);
                        self.escapes |= is_lent != holds(state, slot);
                    }
                }
                let params = self.reached.entry(f).or_default();
                let given = args.iter().zip(0u16..).filter(|(is, _)| **is == Is::Lent);
                params.extend(given.map(|(_, param)| param));
                if self.makers.contains(&f) {
                    Is::New
                } else {
                    Is::Other
                }
            }
            Op::MakeFn(f) | Op::MakeClosure(f, _) => {
                self.escapes |= any;
                self.reached.entry(usize::from(*f)).or_default();
                self.values.insert(usize::from(*f));
                Is::Other
            }
            Op::Return => {
                self.escapes |= args == [Is::Lent] || !state.full.is_empty();
                if let Some(f) = function {
                    let to = match args[..] {
                        [Is::New] => &mut self.makers,
                        _ => &mut self.others,
                    };
                    to.insert(f);
                }
                return;
            }
            // When a task stops with a panic, others go on, and what it has must still end.
            Op::Spawn(_)
            | Op::ParEachBegin(_)
            | Op::PlaceTake(_)
            | Op::PlaceSet(..)
            | Op::PlaceSetIt(_) => {
                self.escapes = true;
                Is::Other
            }
            _ => {
                self.escapes |= any;
                Is::Other
            }
        };
        state.stack.extend(std::iter::repeat_n(result, pushes));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler::Compiler;
    use super_core::{Diagnostics, SourceFile};
    use super_frontend::lexer::Lexer;
    use super_frontend::parser::Parser;
    use super_frontend::sema::SemanticAnalyzer;

    const TYPE: &str = "Buf: Drop = {\n    h: i64 = 0\n    len(self) : i64 => host.sys_sb_len(self.h)\n    add(@self, s: str) { host.sys_sb_lit(self.h, s) }\n    drop(@self) { host.sys_sb_free(self.h) }\n}\nbuf(n: i64) : Buf => Buf.{h: host.sys_sb_new(n)}\n";

    /// How many places give a buffer back, or `None` where the type stays with the others.
    fn ends(program: &str) -> Option<usize> {
        let source = SourceFile::new("t.sr", format!("{TYPE}{program}"));
        let mut names = Interner::new();
        let mut diags = Diagnostics::new();
        let tokens = Lexer::new(&source.text, &mut names, &mut diags).tokenize();
        let mut module = Parser::new(&tokens, &source.text, &mut names, &mut diags).parse_module();
        let typed = SemanticAnalyzer::new(&mut names, &mut diags).analyze(&module);
        let errors: Vec<_> = diags.iter().map(ToString::to_string).collect();
        assert!(!diags.has_errors(), "{program}\n{}", errors.join("\n"));
        let meta = crate::optimize_module(&mut module, &typed, &mut names);
        let chunk = Compiler::new(&mut names, &typed, false)
            .with_opt_meta(meta)
            .compile(&module);
        let frees = |op: &&Op| matches!(op, Op::CallHost(name, _) if bare_name(names.resolve(*name)) == "sys_sb_free");
        let all = chunk.ops.iter().filter(frees).count();
        assert!(chunk.drops.kinds.is_empty() || all == 1, "{program}");
        // One is in the method itself.
        chunk.drops.kinds.is_empty().then_some(all - 1)
    }

    #[test]
    fn what_stays_in_its_variable_ends_with_the_block() {
        for (program, places) in [
            (
                "main() {\n    b = buf(8)\n    @b.add(\"x\")\n    print(b.len())\n}",
                1,
            ),
            // Every way out of the block.
            (
                "f(n: i64) : i64 {\n    b = buf(8)\n    if n > 3 { return b.len() }\n    1\n}\nmain() { print(f(4)) }",
                2,
            ),
            (
                "main() {\n    for 0..9 {\n        b = buf(8)\n        if it == 2 { continue }\n        if it == 5 { break }\n        print(b.len())\n    }\n}",
                2,
            ),
            // Lent on and on.
            (
                "g(@b: Buf, n: i64) {\n    if n == 0 { return }\n    @b.add(\"x\")\n    g(@b, n - 1)\n}\nlook(b: Buf) : i64 => b.len()\nmain() {\n    b = buf(8)\n    g(@b, 3)\n    print(look(b) + look(b))\n}",
                1,
            ),
        ] {
            assert_eq!(ends(program), Some(places), "{program}");
        }
    }

    #[test]
    fn what_may_have_a_second_holder_is_counted() {
        for program in [
            "main() {\n    b = buf(8)\n    c = b\n    print(c.len())\n}",
            "main() {\n    b = buf(8)\n    b = buf(9)\n    print(b.len())\n}",
            "main() {\n    print(buf(8).len())\n}",
            "main() {\n    buf(8)\n    print(1)\n}",
            "main() {\n    all = [buf(8), buf(9)]\n    print(all[0].len())\n}",
            "P = { b: Buf }\nmain() {\n    p = P.{b: buf(8)}\n    print(p.b.len())\n}",
            "f() : Buf {\n    b = buf(8)\n    @b.add(\"x\")\n    b\n}\nmain() {\n    b = f()\n    print(b.len())\n}",
            "f(b: Buf) : Buf => b\nmain() {\n    b = buf(8)\n    print(f(b).len())\n}",
            "f(yes: bool) : Buf? => if yes { buf(8) } else { none }\nmain() {\n    b = f(true) or buf(9)\n    print(b.len())\n}",
            "f(@b: Buf) { b = buf(9) }\nmain() {\n    b = buf(8)\n    f(@b)\n    print(b.len())\n}",
            "main() {\n    b = buf(8)\n    f = || => b.len()\n    print(f())\n}",
            "main() {\n    b = buf(8)\n    t = spawn { b.len() }\n    print(await t)\n}",
            "main() {\n    all = (0..3).map(buf)\n    print(all[0].len())\n}",
            "main() {\n    b = buf(8)\n    print(b)\n}",
            "main() {\n    b = buf(8)\n    b.h = 0\n    print(b.len())\n}",
            "main() {\n    b = buf(8)\n    @b.drop()\n    print(b.len())\n}",
            "keep = buf(8)\nmain() { print(keep.len()) }",
            // Only the `drop` of another type gets there.
            "Log: Drop = {\n    n: i64\n    drop(@self) { note(self.n) }\n}\nnote(n: i64) {\n    b = buf(n)\n    all = [b, b]\n    print(all[0].len())\n}\nmain() {\n    l = Log.{n: 8}\n    b = buf(l.n)\n    print(b.len())\n}",
            // A task may panic while the others go on.
            "work(n: i64) : i64 {\n    b = buf(n)\n    if n > 3 { panic \"stop\" }\n    b.len()\n}\nmain() {\n    t = spawn work(8)\n    print(1)\n}",
        ] {
            assert_eq!(ends(program), None, "{program}");
        }
    }
}
