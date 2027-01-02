//! Symbolic execution of bytecode, for the proving tier of `super verify`.
//!
//! Integers and booleans are bitvector terms; everything built from them
//! (structs, arrays, sums, maps) is tracked by its parts. Values that involve
//! no input stay ordinary [`Value`]s and are computed by the VM's own functions.
//! Each instruction here mirrors its handler in `vm.rs`.
//!
//! A branch on an input splits the execution. Splits are scheduled so that the
//! one furthest behind runs first, which makes the two sides of a branch meet
//! again where control flow joins; there they are merged into one state with
//! conditional values. Loops are unrolled while another iteration is possible, unless they say
//! what holds in every round; see `induct.rs`.
//!
//! Anything without a precise encoding ends the attempt with a reason. The
//! result is then only good for finding counterexamples, which are replayed on
//! the VM before anyone hears about them.

use crate::bytecode::{Chunk, Op};
use crate::entries::{Case, Label};
use crate::fields::Fields;
use crate::host::HostEnv;
use crate::text::Text;
use crate::value::Value;
use crate::vm::{
    VmError, VmResult, add_values, array_fn, cmp_values, div_rem_values, index_get_value,
    index_set_value, is_array_fn, is_pure_host_fn, num_values, numeric_operands,
};
use floats::{Float, is_float};
use induct::{Change, Claims, Cut, Place};
use live::Live;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};
use super_core::names::plain;
use super_core::{Held, Interner, Num, SymId};
use super_frontend::verify::{
    Bank, Decision, Explore, Limits, Obligation, Parts, Session, SymInput, SymRun, Term, TermMap,
    TermSet, Witness, Words, conjuncts,
};
use texts::Piece;

mod bytes;
mod floats;
mod induct;
mod live;
mod texts;
mod unknown;
mod values;

const MAX_STEPS: usize = 4_000_000;
const MAX_STATES: usize = 4_096;
const MAX_FRAMES: usize = 256;
const MAX_TERMS: usize = 3_000_000;
const MAX_WITNESSES: usize = 24;
/// Longest array that may be indexed by an unknown integer.
const MAX_SELECT: usize = 256;
/// Numbers of a range that is used as a list.
const MAX_LISTED: usize = 4_096;
/// Bytes or elements that a sum of two values may have. A loop without a known end that doubles
/// a text would otherwise take all the memory there is.
const MAX_JOINED: usize = 1 << 20;
/// Values within values. They are walked by calls within calls, for which there is only so much
/// stack.
const MOST_NESTED: usize = 500;
/// Between the name of a type and a tag. No name has it, unlike `:`, which `G[{str: i64}]` has.
const TAG: char = '\0';
/// Conflicts spent on asking whether a branch can be taken at all.
const FEASIBILITY_CONFLICTS: u64 = 3_000;
/// How many cases are tried word by word before a question goes to the solver.
const FEASIBILITY_CASES: usize = 4;
const LEAST_PATIENCE: Duration = Duration::from_millis(10);

pub(crate) struct Program<'a> {
    pub chunk: &'a Chunk,
    pub interner: &'a Interner,
    pub host: Option<&'a HostEnv>,
    pub globals: &'a HashMap<SymId, Value>,
    /// The names that may have another value in another run.
    pub varying: &'a HashSet<SymId>,
    /// Module setup called this host function, so not all of its state is constant.
    pub impure_setup: Option<&'a str>,
}

pub(crate) fn execute(
    program: &Program<'_>,
    function: usize,
    inputs: &[SymInput],
    assume: Term,
    bank: &mut Bank,
    how: Explore,
    deadline: Instant,
) -> SymRun {
    let mut exec = Exec::new(program, function, bank, how, deadline);
    exec.run(function, inputs, assume);
    SymRun {
        obligations: exec.obligations,
        sites: exec.sites.len(),
        stuck: exec.stuck,
        guess: exec.guess,
        cut: exec.cut,
    }
}

#[derive(Clone, Debug)]
enum Sym {
    Int(Term),
    Bool(Term),
    /// Never one that is known.
    Float(Float),
    /// No input is involved. Never an `Int` or `Bool`.
    Conc(Value),
    Agg(Rc<Agg>),
    Array(Rc<Array>),
    /// The characters of a text, some of which depend on an input. The range of each tells how
    /// many bytes it takes; see `width`.
    Text(Rc<Vec<Term>>),
    /// A text with at least one number in it that nobody has looked into yet.
    Written(Rc<Vec<Piece>>),
    /// Raw bytes, each from 0 to 255.
    Bytes(Rc<Vec<Term>>),
    Closure(u16, Rc<Vec<Sym>>),
    /// An error whose message depends on an input: a text, or something unknown.
    Failed(Rc<Sym>),
    /// Not representable; the string says what it is.
    Opaque(Rc<str>),
    /// A local that nothing reads any more, after two states were merged.
    Dead,
}

#[derive(Clone, Debug, PartialEq)]
enum AggKind {
    Struct { label: Option<Label> },
    Sum { tag: u32, case: Case },
    Map,
}

impl AggKind {
    /// A map, whichever way it was written: `{a: 1}` makes a record without a name.
    fn is_map(&self) -> bool {
        matches!(self, Self::Map | Self::Struct { label: None, .. })
    }

    fn type_name(&self) -> Option<&str> {
        match self {
            Self::Struct { label, .. } => label.as_deref(),
            Self::Sum { case, .. } => Some(case.name()),
            Self::Map => None,
        }
    }
}

#[derive(Clone, Debug)]
struct Agg {
    kind: AggKind,
    fields: BTreeMap<String, Sym>,
}

#[derive(Clone, Debug)]
struct Array {
    storage: Storage,
    items: Vec<Sym>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Storage {
    Any,
    /// `Value::ArrayI64`: every element is an integer.
    Ints,
    /// An array made of floats, as `[0.0; n]`: an integer that is stored becomes one.
    Floats,
}

#[derive(Clone, Debug)]
enum Iter {
    /// `index` of the numbers up to `end` were given, and `cur` is the next.
    Range {
        cur: Term,
        end: Term,
        index: Term,
    },
    Items {
        items: Rc<Vec<Sym>>,
        index: usize,
    },
}

#[derive(Clone, Debug)]
struct Frame {
    return_ip: usize,
    locals: Vec<Sym>,
    writebacks: Vec<(u16, u16)>,
    iter_depth: usize,
    stack_base: usize,
    /// Enclosing loops of the current instruction with the number of times
    /// each has jumped back, outermost first.
    trips: Vec<(u32, u32)>,
}

#[derive(Clone, Debug)]
struct State {
    ip: usize,
    frames: Vec<Frame>,
    stack: Vec<Sym>,
    iters: Vec<Iter>,
    globals: Rc<HashMap<SymId, Sym>>,
    /// Conjunction of everything assumed on the way here.
    path: Vec<Term>,
    /// The values of terms that this case is about.
    facts: Rc<TermMap<Term, u64>>,
    /// Loops around the current instruction, of which this is any round.
    cuts: Vec<Rc<Cut>>,
    /// What loops say about their rounds, while it is evaluated.
    claims: Vec<Claims>,
    /// How many `LookBegin` are open.
    looks: u32,
}

enum Halt {
    /// This path is over: it returned, panicked, or cannot happen.
    Done,
    Stuck(String),
    /// A `Dead` local was read. That would be a bug in `live.rs`.
    DeadRead,
    /// The characters of this number are needed first.
    Spell(Piece),
}

type Step<T> = Result<T, Halt>;

/// The states at the next instruction of each, in program order.
type Waiting = BTreeMap<Vec<usize>, Vec<State>>;

/// What is still to be run.
enum Todo {
    States(Waiting),
    Cases(Cases),
}

/// `state` with each value of `term`, which is on top of its stack, from `next` to `last`.
struct Cases {
    state: State,
    term: Term,
    next: i64,
    last: i64,
    /// Not inside of another case.
    outermost: bool,
    /// How many were done, and since when.
    done: u32,
    since: Instant,
}

/// Function bodies are contiguous, so the one at `entry` ends where the next begins.
pub(crate) fn end_of(chunk: &Chunk, entry: usize) -> usize {
    let entries = chunk.functions.iter().map(|f| f.entry as usize);
    let next = entries.filter(|e| *e > entry).min();
    next.unwrap_or(chunk.ops.len())
}

/// Longest value cut at positions that depend on an input.
const MAX_CUT: usize = 12;
/// Most values of an integer that get a path each.
const MAX_SPLIT: usize = 64;
/// Most values of an integer that get a run each.
const MAX_CASES: i64 = 100_000;

const TOO_LONG: &str = "it builds a text or array of more than a million elements";
const OUT_OF_TIME: &str = "symbolic execution ran out of its time budget";
const NOT_ASCII: &str = "it makes a text that may have characters outside ASCII";
const NOT_AN_INDEX: &str = "it uses something other than an integer as an index";
const DROPS: &str = "it uses a value that has a `drop` method";
/// What an unknown text is called.
const SOME_TEXT: &str = "text built from an input";
const LONG_RANGE: &str = "it uses a long range as a list";

/// A range with more numbers than are spelled out.
fn long_range(s: &Sym) -> bool {
    matches!(s, Sym::Conc(range @ Value::Range { .. }) if crate::traits::list_len(range) > MAX_LISTED)
}

fn stuck<T>(reason: impl Into<String>) -> Step<T> {
    Err(Halt::Stuck(reason.into()))
}

struct Exec<'p, 'a> {
    program: &'p Program<'a>,
    bank: &'p mut Bank,
    how: Explore,
    deadline: Instant,
    /// Some input certainly gets to an assertion.
    reached: bool,
    live: HashMap<usize, Rc<Live>>,
    /// Where each function begins, in order, and its number.
    entries: Vec<(usize, usize)>,
    /// The instructions that more than one other may lead to.
    joins: Vec<bool>,
    /// Numbers written as text: by sign and number of digits, when it is so, and the characters.
    spellings: TermMap<(Term, bool, u32), (Term, Vec<Term>)>,
    /// What the digits of such a number have to do with it, by digit.
    definitions: TermMap<Term, Term>,
    /// Calls of functions without a model, by name; see `unknown.rs`.
    calls: HashMap<String, Vec<unknown::Call>>,
    /// Why a model may not be a counterexample.
    guess: Option<String>,
    /// Some loop was cut, so that one state stands for all of its rounds.
    cut: bool,
    /// What the rounds of a loop change, by the position of its claims.
    changing: HashMap<usize, HashMap<Place, Change>>,
    /// More was found to change, so everything has to be done again.
    again: bool,
    with_definitions: TermMap<Term, Term>,
    without_digits: TermSet<Term>,
    globals: Rc<HashMap<SymId, Sym>>,
    obligations: Vec<Obligation>,
    /// `AssertEq` instructions of the law's own body, by position.
    sites: HashMap<usize, usize>,
    /// Loops as instruction intervals.
    loops: Vec<(usize, usize)>,
    stuck: Option<String>,
    /// Time for one feasibility query over a whole path.
    patience: Duration,
    /// It never becomes less than this.
    least_patience: Duration,
    /// Feasibility queries that ran out of budget.
    unknowns: usize,
    /// Answers to feasibility queries.
    asked: TermMap<Term, bool>,
    words: Words,
    solver: Session,
    parts: Parts,
    /// Inputs that some path takes, the newest last. Most conditions hold for one of them.
    witnesses: Vec<Witness>,
    /// The path of the state that a step is made of, or nothing.
    here: Vec<Term>,
    /// Types, and variants of types, whose `drop` method does something that a law could see.
    dropped: Vec<(SymId, Option<u32>)>,
}

const NULL: Sym = Sym::Conc(Value::Null);

const NO_ELEMENTS: &str = "it sets an element of a value that has none";

impl<'p, 'a> Exec<'p, 'a> {
    fn new(
        program: &'p Program<'a>,
        function: usize,
        bank: &'p mut Bank,
        how: Explore,
        deadline: Instant,
    ) -> Self {
        let chunk = program.chunk;
        let entry = chunk.functions[function].entry as usize;
        let end = end_of(chunk, entry);
        let sites = (entry..end)
            .filter(|i| matches!(chunk.ops[*i], Op::AssertEq))
            .enumerate()
            .map(|(n, i)| (i, n))
            .collect();
        let mut by_start: BTreeMap<usize, usize> = BTreeMap::new();
        for (i, op) in chunk.ops.iter().enumerate() {
            let target = match op {
                Op::Jump(t)
                | Op::JumpIfFalse(t)
                | Op::JumpIfTrue(t)
                | Op::JumpIfLt(t)
                | Op::JumpIfGe(t)
                | Op::JumpIfEq(t)
                | Op::JumpIfNe(t) => *t as usize,
                Op::LoopStep { body, .. } => *body as usize,
                _ => continue,
            };
            if target <= i {
                let e = by_start.entry(target).or_insert(i);
                *e = (*e).max(i);
            }
        }
        let entries = chunk.functions.iter().enumerate();
        let mut entries: Vec<_> = entries.map(|(i, f)| (f.entry as usize, i)).collect();
        entries.sort_unstable();
        let mut joins = vec![false; chunk.ops.len() + 1];
        for (i, op) in chunk.ops.iter().enumerate() {
            if let Some(target) = op.jump_target() {
                joins[target as usize] = true;
            }
            joins[i + 1] |= matches!(op, Op::Call(..) | Op::CallMut(..) | Op::CallValue(_));
        }
        let kinds = chunk.drops.kinds.iter().filter(|kind| {
            let method = kind.function;
            method.is_some_and(|f| !values::unobserved(chunk, program.interner, f))
        });
        let kinds = kinds.map(|k| (k.name, k.variant.as_ref().map(|(tag, _)| *tag)));
        let time = deadline.saturating_duration_since(Instant::now());
        let mut exec = Self {
            dropped: kinds.collect(),
            program,
            bank,
            how,
            deadline,
            reached: false,
            live: HashMap::new(),
            entries,
            joins,
            spellings: TermMap::default(),
            definitions: TermMap::default(),
            calls: HashMap::new(),
            guess: None,
            cut: false,
            changing: HashMap::new(),
            again: false,
            with_definitions: TermMap::default(),
            without_digits: TermSet::default(),
            globals: Rc::default(),
            obligations: Vec::new(),
            sites,
            loops: by_start.into_iter().collect(),
            stuck: None,
            patience: (time / 50).max(LEAST_PATIENCE),
            least_patience: (time / 500).max(LEAST_PATIENCE),
            unknowns: 0,
            asked: TermMap::default(),
            words: Words::default(),
            solver: Session::default(),
            parts: Parts::default(),
            witnesses: Vec::new(),
            here: Vec::new(),
        };
        let mut globals = HashMap::new();
        for (name, value) in program.globals {
            if !program.varying.contains(name) {
                globals.insert(*name, exec.lift(value.clone()));
            }
        }
        for name in program.varying {
            let f = program.impure_setup.unwrap_or("a task");
            let known = program.interner.resolve(*name);
            let what = format!("module state `{known}` (setup calls `{f}`)");
            globals.insert(*name, Sym::Opaque(what.into()));
        }
        exec.globals = Rc::new(globals);
        exec
    }

    /// Explore every path.
    fn run(&mut self, function: usize, inputs: &[SymInput], assume: Term) {
        loop {
            self.again = false;
            self.explore(function, inputs, assume);
            if !self.again {
                return;
            }
            // It stopped to put more on the list of what loops change.
            self.obligations.clear();
            self.reached = false;
            self.stuck = None;
        }
    }

    fn explore(&mut self, function: usize, inputs: &[SymInput], assume: Term) {
        if inputs.iter().any(|input| self.may_drop(input)) {
            self.stuck = Some(DROPS.into());
            return;
        }
        let args: Vec<Sym> = inputs.iter().map(|i| self.input(i)).collect();
        let mut first = State {
            ip: 0,
            frames: Vec::new(),
            stack: Vec::new(),
            iters: Vec::new(),
            globals: Rc::clone(&self.globals),
            path: vec![assume],
            facts: Rc::default(),
            cuts: Vec::new(),
            claims: Vec::new(),
            looks: 0,
        };
        if let Err(Halt::Stuck(reason)) =
            self.enter(&mut first, function, args, Vec::new(), usize::MAX)
        {
            self.stuck = Some(reason);
            return;
        }
        let mut waiting = Waiting::new();
        self.wait(&mut waiting, first);
        let mut todo = vec![Todo::States(waiting)];
        let mut steps = 0;
        while let Some(next) = todo.pop() {
            let mut waiting = match next {
                Todo::States(waiting) => waiting,
                Todo::Cases(mut cases) => {
                    if cases.outermost && self.hopeless(&cases) {
                        self.stuck.get_or_insert(OUT_OF_TIME.into());
                        return;
                    }
                    let state = self.next_case(&mut cases);
                    if cases.next <= cases.last {
                        todo.push(Todo::Cases(cases));
                    }
                    let mut waiting = Waiting::new();
                    if let Some(state) = state {
                        self.wait(&mut waiting, state);
                    }
                    waiting
                }
            };
            let inside = !todo.is_empty();
            match self.run_states(&mut waiting, &mut steps) {
                Err(reason) => {
                    self.stuck.get_or_insert(reason);
                    return;
                }
                Ok(None) => {}
                Ok(Some((state, (term, next, last)))) => {
                    if !waiting.is_empty() {
                        todo.push(Todo::States(waiting));
                    }
                    todo.push(Todo::Cases(Cases {
                        state,
                        term,
                        next,
                        last,
                        outermost: !inside,
                        done: 0,
                        since: Instant::now(),
                    }));
                }
            }
            if self.again || self.ends_early() {
                return;
            }
        }
    }

    /// Whether an obstacle on one path is one for all.
    fn ends_early(&self) -> bool {
        !matches!(self.how, Explore::Paths | Explore::Rounds) && self.stuck.is_some()
    }

    /// Run the states until all have ended, or until one is to be taken apart into cases: then
    /// it is returned with the term and its values. An error ends the whole execution.
    #[expect(clippy::type_complexity)]
    fn run_states(
        &mut self,
        waiting: &mut Waiting,
        steps: &mut usize,
    ) -> Result<Option<(State, (Term, i64, i64))>, String> {
        while let Some(mut group) = waiting.first_entry() {
            let state = group.get_mut().pop();
            if group.get().is_empty() {
                group.remove();
            }
            let Some(mut state) = state else { continue };
            // Nothing can be merged with it before it comes to where the next one waits.
            loop {
                *steps += 1;
                if *steps > MAX_STEPS && self.how != Explore::Cases {
                    return Err("it takes too many steps".into());
                } else if self.bank.len() > MAX_TERMS {
                    return Err("the formula is too large".into());
                } else if Instant::now() >= self.deadline {
                    return Err(OUT_OF_TIME.into());
                }
                let before = self.may_spell(&state).then(|| state.clone());
                let done = self.step(&mut state);
                let cases = match &done {
                    Ok(_) if self.how == Explore::Cases => self.cases(&mut state),
                    _ => None,
                };
                match done {
                    Ok(more) if cases.is_some() => {
                        for other in more {
                            self.wait(waiting, other);
                        }
                        return Ok(cases.map(|cases| (state, cases)));
                    }
                    // Paths come together where something jumps to, or returns to.
                    Ok(more) if more.is_empty() && !self.joins[state.ip] => continue,
                    Ok(more) if more.is_empty() => {
                        let next = waiting.keys().next();
                        if next.is_none_or(|next| self.position(&state) < *next) {
                            continue;
                        }
                        self.wait(waiting, state);
                    }
                    Ok(more) => {
                        self.wait(waiting, state);
                        for other in more {
                            self.wait(waiting, other);
                        }
                        if waiting.values().map(Vec::len).sum::<usize>() > MAX_STATES {
                            return Err("it has too many paths".into());
                        }
                    }
                    Err(Halt::Done) => {}
                    Err(Halt::Spell(number)) => match before {
                        Some(before) => {
                            for way in self.spell(&before, number) {
                                self.wait(waiting, way);
                            }
                            if waiting.values().map(Vec::len).sum::<usize>() > MAX_STATES {
                                return Err("it has too many paths".into());
                            }
                        }
                        None => {
                            let bug = "internal error: a number was not expected here";
                            self.stuck.get_or_insert(bug.into());
                        }
                    },
                    Err(Halt::DeadRead) => {
                        let bug = "internal error: a merged value was read";
                        self.stuck.get_or_insert(bug.into());
                    }
                    Err(Halt::Stuck(reason)) => {
                        // Not a problem if no input gets here.
                        if self.feasible(&state.path) {
                            self.stuck.get_or_insert(reason);
                        }
                    }
                }
                if self.again || self.ends_early() {
                    return Ok(None);
                }
                break;
            }
        }
        Ok(None)
    }

    /// Whether the next instruction may ask for the characters of a number.
    fn may_spell(&self, s: &State) -> bool {
        let used = match self.program.chunk.ops.get(s.ip) {
            Some(Op::CallHost(_, n)) => usize::from(*n),
            Some(
                Op::LoadConst(_)
                | Op::LoadLocal(_)
                | Op::StoreLocal(_)
                | Op::Release(_)
                | Op::Move(..)
                | Op::Jump(_)
                | Op::JumpIfFalse(_)
                | Op::JumpIfTrue(_)
                | Op::Pop
                | Op::Dup
                | Op::Add
                | Op::Return
                | Op::Nop,
            ) => 0,
            _ => 4,
        };
        s.stack.iter().rev().take(used).any(texts::has_written)
    }

    // ---- cases ----------------------------------------------------------

    /// Put what the case says in place of the value on top of the stack. If that leaves an
    /// integer with few values, returns it with the least and the greatest of them.
    fn cases(&mut self, s: &mut State) -> Option<(Term, i64, i64)> {
        let (term, is_bool) = match s.stack.last()? {
            Sym::Int(t) => (*t, false),
            Sym::Bool(t) => (*t, true),
            Sym::Written(pieces) if !s.facts.is_empty() => {
                let mut pieces = pieces.to_vec();
                for piece in &mut pieces {
                    let t = match piece {
                        Piece::Char(t) | Piece::Int(t) => t,
                        Piece::Bool(_) => continue,
                    };
                    if let Some(value) = self.bank.settled(*t, &s.facts) {
                        *t = self.bank.constant(value as i64);
                    }
                }
                *s.stack.last_mut()? = self.text_from(pieces);
                return None;
            }
            Sym::Float(Float::Bits(t)) if !s.facts.is_empty() => {
                let bits = self.bank.settled(*t, &s.facts)?;
                *s.stack.last_mut()? = Sym::Conc(Value::Float(f64::from_bits(bits)));
                return None;
            }
            _ => return None,
        };
        if self.bank.as_const(term).is_some() || self.bank.as_bool(term).is_some() {
            return None;
        }
        if !s.facts.is_empty()
            && let Some(value) = self.bank.settled(term, &s.facts)
        {
            *s.stack.last_mut()? = match is_bool {
                true => self.boolean(value == 1),
                false => self.int(value as i64),
            };
            return None;
        }
        if is_bool {
            return None;
        }
        let (least, most) = self.bank.bounds(term, &s.path);
        let few = most.checked_sub(least).is_some_and(|n| n < MAX_CASES);
        few.then_some((term, least, most))
    }

    /// The state for the next value, unless no input has it.
    fn next_case(&mut self, cases: &mut Cases) -> Option<State> {
        let value = cases.next;
        cases.next += 1;
        cases.done += 1;
        let known = self.bank.constant(value);
        let here = self.bank.eq(cases.term, known);
        let mut state = cases.state.clone();
        match self.bank.as_bool(here) {
            Some(false) => return None,
            Some(true) => {}
            None => state.path.push(here),
        }
        // Numbers made of the same input do not have every pair of values.
        if !state.facts.is_empty() && !self.feasible(&state.path) {
            return None;
        }
        Rc::make_mut(&mut state.facts).insert(cases.term, value as u64);
        *state.stack.last_mut()? = Sym::Int(known);
        Some(state)
    }

    /// Whether the time will be over long before the cases are.
    fn hopeless(&self, cases: &Cases) -> bool {
        if cases.done < 8 {
            return false;
        }
        let each = cases.since.elapsed().as_secs_f64() / f64::from(cases.done);
        let left = self.deadline.saturating_duration_since(Instant::now());
        let more = cases.last.saturating_sub(cases.next).saturating_add(1);
        each * more as f64 > 2.0 * left.as_secs_f64()
    }

    /// Whether something happens when the input, or a part of it, goes away.
    fn may_drop(&self, input: &SymInput) -> bool {
        match input {
            // A sum type, among others. What it holds is not known here.
            SymInput::Opaque { types, .. } => {
                (self.dropped.iter()).any(|(name, _)| types.contains(name))
            }
            SymInput::Struct { name, fields } => {
                self.dropped.contains(&(*name, None))
                    || fields.iter().any(|(_, f)| self.may_drop(f))
            }
            SymInput::Array(items) => items.iter().any(|item| self.may_drop(item)),
            SymInput::Int(_) | SymInput::Bool(_) | SymInput::Float(_) | SymInput::Text(_) => false,
        }
    }

    fn input(&mut self, input: &SymInput) -> Sym {
        match input {
            SymInput::Int(t) => Sym::Int(*t),
            SymInput::Bool(t) => Sym::Bool(*t),
            SymInput::Float(t) => Sym::Float(Float::Bits(*t)),
            SymInput::Opaque { what, .. } => Sym::Opaque(what.as_str().into()),
            SymInput::Text(chars) => {
                let chars = chars.iter().map(|c| self.ascii(*c)).collect();
                self.settle(Sym::Text(Rc::new(chars)))
            }
            SymInput::Array(items) => {
                let items = items.iter().map(|i| self.input(i)).collect();
                self.settle(Sym::Array(Rc::new(Array {
                    storage: Storage::Any,
                    items,
                })))
            }
            SymInput::Struct { name, fields } => Sym::Agg(Rc::new(Agg {
                kind: AggKind::Struct {
                    label: Some(self.program.interner.resolve(*name).into()),
                },
                fields: fields
                    .iter()
                    .map(|(n, f)| (n.clone(), self.input(f)))
                    .collect(),
            })),
        }
    }

    // ---- scheduling -----------------------------------------------------

    /// Put `state` where it waits, as one with the others there that are like it.
    fn wait(&mut self, waiting: &mut Waiting, mut state: State) {
        let group = waiting.entry(self.position(&state)).or_default();
        let mut i = 0;
        while i < group.len() {
            match self.merge(&group[i], &state) {
                Some(merged) => {
                    state = merged;
                    group.swap_remove(i);
                }
                None => i += 1,
            }
        }
        group.push(state);
    }

    /// The locals of the function around `ip`.
    fn live_around(&mut self, ip: usize) -> Rc<Live> {
        let chunk = self.program.chunk;
        let at = self.entries.partition_point(|(entry, _)| *entry <= ip);
        let (entry, function) = self.entries[at.saturating_sub(1)];
        let live = self.live.entry(entry).or_insert_with(|| {
            let code = entry..end_of(chunk, entry);
            Rc::new(Live::of(chunk, &chunk.functions[function], code))
        });
        Rc::clone(live)
    }

    /// Whether `pick` may find one value for both. Quick, and without making any terms.
    fn alike(a: &Sym, b: &Sym) -> bool {
        match (a, b) {
            (Sym::Array(x), Sym::Array(y)) => {
                Rc::ptr_eq(x, y)
                    || (x.storage == y.storage
                        && x.items.len() == y.items.len()
                        && x.items.iter().zip(&y.items).all(|(p, q)| Self::alike(p, q)))
            }
            (Sym::Agg(x), Sym::Agg(y)) => {
                Rc::ptr_eq(x, y)
                    || (x.kind == y.kind
                        && x.fields.len() == y.fields.len()
                        && x.fields
                            .iter()
                            .zip(&y.fields)
                            .all(|((k, p), (l, q))| k == l && Self::alike(p, q)))
            }
            (Sym::Text(x), Sym::Text(y)) => x.len() == y.len(),
            (Sym::Written(x), Sym::Written(y)) => {
                x.len() == y.len() && x.iter().zip(y.iter()).all(|(p, q)| p.same_kind(*q))
            }
            (Sym::Written(_), _) | (_, Sym::Written(_)) => false,
            (Sym::Text(x), Sym::Conc(y)) | (Sym::Conc(y), Sym::Text(x)) => {
                matches!(y, Value::Str(y) if y.chars().count() == x.len())
            }
            (Sym::Bytes(x), Sym::Bytes(y)) => x.len() == y.len(),
            (Sym::Bytes(x), y) | (y, Sym::Bytes(x)) => {
                matches!(y, Sym::Conc(Value::Bytes(y)) if y.len() == x.len())
            }
            (Sym::Array(x), Sym::Conc(y)) | (Sym::Conc(y), Sym::Array(x)) => {
                crate::traits::is_list(y) && crate::traits::list_len(y) == x.items.len()
            }
            (Sym::Conc(Value::Str(x)), Sym::Conc(Value::Str(y))) => {
                x == y
                    || x.chars()
                        .map(char::len_utf8)
                        .eq(y.chars().map(char::len_utf8))
            }
            (Sym::Conc(x), Sym::Conc(y)) if crate::traits::is_list(x) => {
                crate::traits::is_list(y)
                    && crate::traits::list_len(x) == crate::traits::list_len(y)
            }
            (Sym::Int(_), Sym::Int(_)) | (Sym::Bool(_), Sym::Bool(_)) => true,
            (Sym::Int(_) | Sym::Bool(_), _) | (_, Sym::Int(_) | Sym::Bool(_)) => false,
            _ => true,
        }
    }

    /// Program order, with loop iterations unrolled and calls placed between
    /// the call instruction and the one after it.
    fn position(&self, s: &State) -> Vec<usize> {
        let mut key = Vec::new();
        for (i, frame) in s.frames.iter().enumerate() {
            for (l, n) in &frame.trips {
                key.push(self.loops[*l as usize].0);
                key.push(*n as usize);
            }
            key.push(match s.frames.get(i + 1) {
                Some(callee) => callee.return_ip - 1,
                None => s.ip,
            });
        }
        key
    }

    /// Continue at `ip` in the current frame, keeping its loop counts.
    fn goto(&self, s: &mut State, ip: usize) {
        let back = ip < s.ip;
        s.ip = ip;
        if !s.cuts.is_empty() {
            Self::leave_cuts(s);
        }
        let Some(frame) = s.frames.last_mut() else {
            return;
        };
        frame.trips.retain(|(l, _)| {
            let (start, end) = self.loops[*l as usize];
            (start..=end).contains(&ip)
        });
        if back
            && let Some(t) = frame
                .trips
                .iter_mut()
                .rfind(|(l, _)| self.loops[*l as usize].0 == ip)
        {
            t.1 += 1;
        }
        // Loops are sorted by start, so only a few before `ip` can contain it.
        let upto = self.loops.partition_point(|(start, _)| *start <= ip);
        let entry = frame.trips.last().map(|(l, _)| *l as usize);
        for l in entry.map_or(0, |l| l + 1)..upto {
            let (start, end) = self.loops[l];
            if (start..=end).contains(&ip) {
                frame.trips.push((l as u32, 0));
            }
        }
    }

    /// One state standing for both, or `None` if they are too different.
    /// The two paths are exclusive, because every split is on a condition and
    /// its negation.
    fn merge(&mut self, a: &State, b: &State) -> Option<State> {
        let same_shape = a.stack.len() == b.stack.len()
            && a.iters.len() == b.iters.len()
            && a.frames.len() == b.frames.len()
            && a.cuts.len() == b.cuts.len()
            && a.cuts.iter().zip(&b.cuts).all(|(x, y)| Rc::ptr_eq(x, y))
            && a.claims.len() == b.claims.len()
            && a.claims.iter().zip(&b.claims).all(|(x, y)| x.alike(y))
            && a.frames.iter().zip(&b.frames).all(|(x, y)| {
                x.locals.len() == y.locals.len()
                    && x.return_ip == y.return_ip
                    && x.trips == y.trips
                    && x.iter_depth == y.iter_depth
                    && x.stack_base == y.stack_base
                    && x.writebacks == y.writebacks
            });
        if !same_shape || !a.stack.iter().zip(&b.stack).all(|(x, y)| Self::alike(x, y)) {
            return None;
        }
        // The locals that count, and whether they can be merged.
        let mut live = Vec::new();
        for (i, (f, g)) in a.frames.iter().zip(&b.frames).enumerate() {
            let ip = a.frames.get(i + 1).map_or(a.ip, |callee| callee.return_ip);
            let reads = self.live_around(ip);
            let mut row = Vec::with_capacity(f.locals.len());
            for (slot, (x, y)) in f.locals.iter().zip(&g.locals).enumerate() {
                let is_live = reads.at(ip, slot);
                if is_live && !Self::alike(x, y) {
                    return None;
                }
                row.push(is_live);
            }
            live.push(row);
        }
        let common = a
            .path
            .iter()
            .zip(&b.path)
            .take_while(|(x, y)| x == y)
            .count();
        let all = |bank: &mut Bank, ts: &[Term]| {
            let mut acc = bank.boolean(true);
            for t in ts {
                acc = bank.and(acc, *t);
            }
            acc
        };
        let only_a = all(self.bank, &a.path[common..]);
        let only_b = all(self.bank, &b.path[common..]);
        let mut out = a.clone();
        out.path.truncate(common);
        let either = self.bank.or(only_a, only_b);
        if self.bank.as_bool(either) != Some(true) {
            out.path.push(either);
        }
        for (x, y) in out.stack.iter_mut().zip(&b.stack) {
            *x = self.pick(only_a, x, y)?;
        }
        for (x, y) in out.iters.iter_mut().zip(&b.iters) {
            *x = match (&*x, y) {
                (
                    Iter::Range { cur, end, index },
                    Iter::Range {
                        cur: c,
                        end: e,
                        index: i,
                    },
                ) => Iter::Range {
                    cur: self.bank.ite(only_a, *cur, *c),
                    end: self.bank.ite(only_a, *end, *e),
                    index: self.bank.ite(only_a, *index, *i),
                },
                (
                    Iter::Items { items, index },
                    Iter::Items {
                        items: other,
                        index: i,
                    },
                ) if index == i && items.len() == other.len() => {
                    let items = if Rc::ptr_eq(items, other) {
                        Rc::clone(items)
                    } else {
                        Rc::new(
                            items
                                .iter()
                                .zip(other.iter())
                                .map(|(p, q)| self.pick(only_a, p, q))
                                .collect::<Option<_>>()?,
                        )
                    };
                    Iter::Items { items, index: *i }
                }
                _ => return None,
            };
        }
        for ((f, g), live) in out.frames.iter_mut().zip(&b.frames).zip(live) {
            for ((x, y), live) in f.locals.iter_mut().zip(&g.locals).zip(live) {
                *x = match live {
                    true => self.pick(only_a, x, y)?,
                    false => Sym::Dead,
                };
            }
        }
        if !Rc::ptr_eq(&out.globals, &b.globals) {
            if out.globals.len() != b.globals.len() {
                return None;
            }
            let merged = out
                .globals
                .iter()
                .map(|(k, x)| Some((*k, self.pick(only_a, x, b.globals.get(k)?)?)))
                .collect::<Option<HashMap<_, _>>>()?;
            out.globals = Rc::new(merged);
        }
        Some(out)
    }

    /// `if c { a } else { b }`, or `None` when no single value describes it.
    fn pick(&mut self, c: Term, a: &Sym, b: &Sym) -> Option<Sym> {
        match (a, b) {
            (Sym::Int(x), Sym::Int(y)) => Some(Sym::Int(self.bank.ite(c, *x, *y))),
            (Sym::Bool(x), Sym::Bool(y)) => Some(Sym::Bool(self.bank.ite(c, *x, *y))),
            (Sym::Opaque(x), Sym::Opaque(_)) => Some(Sym::Opaque(Rc::clone(x))),
            (Sym::Dead, Sym::Dead) => Some(Sym::Dead),
            (Sym::Closure(f, x), Sym::Closure(g, y)) if f == g && x.len() == y.len() => {
                let env = x
                    .iter()
                    .zip(y.iter())
                    .map(|(p, q)| self.pick(c, p, q))
                    .collect::<Option<_>>()?;
                Some(Sym::Closure(*f, Rc::new(env)))
            }
            (Sym::Conc(x), Sym::Conc(y)) if identical(x, y) => Some(a.clone()),
            (Sym::Failed(_), _) | (_, Sym::Failed(_)) => {
                let text = self.pick(c, &Self::message(a)?, &Self::message(b)?)?;
                Some(self.failed(text))
            }
            (x, y) if is_float(x) && is_float(y) => self.float_pick(c, x, y),
            (Sym::Written(x), Sym::Written(y)) if x.len() == y.len() => {
                let mut pieces = Vec::with_capacity(x.len());
                for (p, q) in x.iter().zip(y.iter()) {
                    pieces.push(match (*p, *q) {
                        (Piece::Char(p), Piece::Char(q)) if self.width(p) == self.width(q) => {
                            Piece::Char(self.bank.ite(c, p, q))
                        }
                        (Piece::Int(p), Piece::Int(q)) => Piece::Int(self.bank.ite(c, p, q)),
                        (Piece::Bool(p), Piece::Bool(q)) => Piece::Bool(self.bank.ite(c, p, q)),
                        _ => return None,
                    });
                }
                Some(Sym::Written(Rc::new(pieces)))
            }
            (Sym::Written(_), _) | (_, Sym::Written(_)) => None,
            _ => {
                if let (Ok(Some(x)), Ok(Some(y))) = (self.as_text(a), self.as_text(b)) {
                    if x.len() != y.len() {
                        return None;
                    }
                    let mut chars = Vec::with_capacity(x.len());
                    for (p, q) in x.iter().zip(y.iter()) {
                        if self.width(*p) != self.width(*q) {
                            return None;
                        }
                        chars.push(self.bank.ite(c, *p, *q));
                    }
                    return Some(Sym::Text(Rc::new(chars)));
                }
                if let (Some(x), Some(y)) = (self.bytes_of(a), self.bytes_of(b)) {
                    if x.len() != y.len() {
                        return None;
                    }
                    let bytes = x.iter().zip(y.iter());
                    let bytes = bytes.map(|(p, q)| self.bank.ite(c, *p, *q));
                    return Some(Sym::Bytes(Rc::new(bytes.collect())));
                }
                if let (Some(x), Some(y)) = (self.as_agg(a), self.as_agg(b)) {
                    if Rc::ptr_eq(&x, &y) {
                        return Some(Sym::Agg(x));
                    }
                    if x.kind != y.kind || !x.fields.keys().eq(y.fields.keys()) {
                        return None;
                    }
                    let fields = x
                        .fields
                        .iter()
                        .zip(y.fields.values())
                        .map(|((k, p), q)| Some((k.clone(), self.pick(c, p, q)?)))
                        .collect::<Option<_>>()?;
                    return Some(Sym::Agg(Rc::new(Agg {
                        kind: x.kind.clone(),
                        fields,
                    })));
                }
                let (x, y) = (self.as_array(a)?, self.as_array(b)?);
                if Rc::ptr_eq(&x, &y) {
                    return Some(Sym::Array(x));
                }
                if x.storage != y.storage || x.items.len() != y.items.len() {
                    return None;
                }
                let items = x
                    .items
                    .iter()
                    .zip(&y.items)
                    .map(|(p, q)| self.pick(c, p, q))
                    .collect::<Option<_>>()?;
                Some(Sym::Array(Rc::new(Array {
                    storage: x.storage,
                    items,
                })))
            }
        }
    }

    // ---- values ---------------------------------------------------------

    fn int(&mut self, n: i64) -> Sym {
        Sym::Int(self.bank.constant(n))
    }

    fn boolean(&mut self, b: bool) -> Sym {
        Sym::Bool(self.bank.boolean(b))
    }

    fn lift(&mut self, v: Value) -> Sym {
        match v {
            Value::Int(n) => self.int(n),
            Value::Bool(b) => self.boolean(b),
            other => Sym::Conc(other),
        }
    }

    /// The ordinary value, when no input is involved.
    fn lower(&self, s: &Sym) -> Option<Value> {
        match s {
            Sym::Int(t) => self.bank.as_const(*t).map(Value::Int),
            Sym::Bool(t) => self.bank.as_bool(*t).map(Value::Bool),
            Sym::Conc(v) => Some(v.clone()),
            Sym::Agg(a) => {
                let fields = a
                    .fields
                    .iter()
                    .map(|(k, v)| Some((k.clone(), self.lower(v)?)))
                    .collect::<Option<Fields>>()?;
                Some(match a.kind.clone() {
                    AggKind::Struct { label } => Value::Struct { label, fields },
                    AggKind::Sum { tag, case } => Value::Sum { tag, case, fields },
                    AggKind::Map => Value::Map(fields),
                })
            }
            Sym::Array(a) => {
                let items = a.items.iter().map(|v| self.lower(v));
                Some(match a.storage {
                    Storage::Ints => {
                        let ints = items.map(|v| v.map(|v| v.as_int()));
                        Value::ArrayI64(ints.collect::<Option<Vec<_>>>()?.into())
                    }
                    Storage::Floats => {
                        let floats = items.map(|v| v.map(|v| v.as_float()));
                        floats.collect::<Option<Vec<_>>>()?.into()
                    }
                    Storage::Any => crate::vm::list_of(items.collect::<Option<Vec<_>>>()?),
                })
            }
            Sym::Text(chars) => {
                let known = |c: &Term| char::from_u32(self.bank.as_const(*c)?.try_into().ok()?);
                let text: String = chars.iter().map(known).collect::<Option<_>>()?;
                Some(Value::Str(text.into()))
            }
            Sym::Bytes(bytes) => {
                let known = |b: &Term| u8::try_from(self.bank.as_const(*b)?).ok();
                let bytes = bytes.iter().map(known).collect::<Option<_>>()?;
                Some(Value::Bytes(Vec::into(bytes)))
            }
            Sym::Closure(f, env) => {
                let env: Option<Vec<_>> = env.iter().map(|v| self.lower(v)).collect();
                Some(Value::Closure {
                    fn_idx: *f,
                    env: env?.into(),
                })
            }
            Sym::Float(f) => self.known(*f).map(Value::Float),
            Sym::Written(_) | Sym::Failed(_) | Sym::Opaque(_) | Sym::Dead => None,
        }
    }

    fn lower_all(&self, items: &[Sym]) -> Option<Vec<Value>> {
        items.iter().map(|s| self.lower(s)).collect()
    }

    fn as_agg(&mut self, s: &Sym) -> Option<Rc<Agg>> {
        let (kind, fields) = match s {
            Sym::Agg(a) => return Some(Rc::clone(a)),
            Sym::Conc(Value::Struct { label, fields }) => (
                AggKind::Struct {
                    label: label.clone(),
                },
                fields,
            ),
            Sym::Conc(Value::Sum { tag, case, fields }) => (
                AggKind::Sum {
                    tag: *tag,
                    case: case.clone(),
                },
                fields,
            ),
            Sym::Conc(Value::Map(fields)) => (AggKind::Map, fields),
            _ => return None,
        };
        let fields = fields
            .iter()
            .map(|(k, v)| (k.to_owned(), self.lift(v.clone())))
            .collect();
        Some(Rc::new(Agg { kind, fields }))
    }

    fn as_array(&mut self, s: &Sym) -> Option<Rc<Array>> {
        match s {
            Sym::Array(a) => Some(Rc::clone(a)),
            Sym::Conc(Value::Array(a)) => {
                let items = a.iter().map(|v| self.lift(v.clone())).collect();
                Some(Rc::new(Array {
                    storage: Storage::Any,
                    items,
                }))
            }
            Sym::Conc(Value::ArrayI64(a)) => {
                let items = a.iter().map(|n| self.int(*n)).collect();
                Some(Rc::new(Array {
                    storage: Storage::Ints,
                    items,
                }))
            }
            Sym::Conc(Value::ArrayF64(a)) => Some(Rc::new(Array {
                storage: match a.list {
                    true => Storage::Any,
                    false => Storage::Floats,
                },
                items: a.iter().map(|x| Sym::Conc(Value::Float(*x))).collect(),
            })),
            // A longer one is not spelled out; see `long_range`.
            Sym::Conc(Value::Range { start, end }) if !long_range(s) => {
                let items = (*start..*end).map(|n| self.int(n)).collect();
                Some(Rc::new(Array {
                    storage: Storage::Ints,
                    items,
                }))
            }
            _ => None,
        }
    }

    /// The characters of a text.
    fn as_text(&mut self, s: &Sym) -> Step<Option<Rc<Vec<Term>>>> {
        Ok(match s {
            Sym::Written(pieces) => {
                let number = pieces.iter().find(|p| !matches!(p, Piece::Char(_)));
                return match number {
                    Some(number) => Err(Halt::Spell(*number)),
                    None => stuck("internal error: a text without a number"),
                };
            }
            Sym::Text(chars) => Some(Rc::clone(chars)),
            Sym::Conc(Value::Str(text)) => {
                let chars = text.chars();
                let chars = chars.map(|c| self.bank.constant(i64::from(c as u32)));
                Some(Rc::new(chars.collect()))
            }
            _ => None,
        })
    }

    /// The bytes that a character takes.
    fn width(&mut self, c: Term) -> usize {
        match self.bank.range(c) {
            (0.., ..=0x7F) => 1,
            (0x80.., ..=0x7FF) => 2,
            (0x800.., ..=0xFFFF) => 3,
            _ => 4,
        }
    }

    /// `c`, which is an ASCII character on this path, so that its range says so.
    fn ascii(&mut self, c: Term) -> Term {
        if self.bank.range(c).0 >= 0 && self.width(c) == 1 {
            return c;
        }
        let mask = self.bank.constant(0x7F);
        self.bank.bv_and(c, mask)
    }

    /// The UTF-8 form of a text.
    fn bytes(&mut self, chars: &[Term]) -> Vec<Term> {
        let mut out = Vec::with_capacity(chars.len());
        for &c in chars {
            let width = self.width(c);
            if width == 1 {
                out.push(c);
                continue;
            }
            let mut mark = [0xC0, 0xE0, 0xF0][width - 2];
            for k in (0..width).rev() {
                let [by, low, sign] = [6 * k as i64, 0x3F, mark].map(|n| self.bank.constant(n));
                let part = self.bank.lshr(c, by);
                // The first byte has all the bits that are left.
                let part = match mark {
                    0x80 => self.bank.bv_and(part, low),
                    _ => part,
                };
                out.push(self.bank.bv_or(part, sign));
                mark = 0x80;
            }
        }
        out
    }

    /// Texts of one character each.
    fn letters(&self, chars: &[Term]) -> Vec<Sym> {
        chars
            .iter()
            .map(|c| self.settle(Sym::Text(Rc::new(vec![*c]))))
            .collect()
    }

    /// The text of the characters or bytes `codes`, all of which must be ASCII on this path.
    fn text_of(&mut self, s: &State, codes: Vec<Term>) -> Step<Sym> {
        let (zero, last) = (self.bank.constant(0), self.bank.constant(127));
        let mut plain = self.bank.boolean(true);
        for c in &codes {
            let (low, high) = (self.bank.sle(zero, *c), self.bank.sle(*c, last));
            let both = self.bank.and(low, high);
            plain = self.bank.and(plain, both);
        }
        let mut path = s.path.clone();
        path.push(self.bank.not(plain));
        // Asked as a whole: the last condition alone is nearly always possible.
        let all = self.conjunction(&path);
        if self.satisfiable(all, Duration::from_millis(200)) {
            return stuck(NOT_ASCII);
        }
        let codes = codes.into_iter().map(|c| self.ascii(c)).collect();
        Ok(self.settle(Sym::Text(Rc::new(codes))))
    }

    /// Whether `needle` stands in `text` at `at`.
    fn stands_at(&mut self, text: &[Term], needle: &[Term], at: usize) -> Term {
        let Some(part) = text.get(at..at + needle.len()) else {
            return self.bank.boolean(false);
        };
        let mut all = self.bank.boolean(true);
        for (a, b) in part.iter().zip(needle) {
            let same = self.bank.eq(*a, *b);
            all = self.bank.and(all, same);
        }
        all
    }

    /// Position of the first `needle` (not empty) at or after `from`, or -1.
    fn find(&mut self, text: &[Term], needle: &[Term], from: Term) -> Term {
        let mut found = self.bank.constant(-1);
        for at in (0..(text.len() + 1).saturating_sub(needle.len())).rev() {
            let here = self.stands_at(text, needle, at);
            let at = self.bank.constant(at as i64);
            let late = self.bank.sle(from, at);
            let hit = self.bank.and(here, late);
            found = self.bank.ite(hit, at, found);
        }
        found
    }

    /// Whether `needle` stands at position `at`, which may be anything.
    fn matches_at(&mut self, text: &[Term], needle: &[Term], at: Term) -> Term {
        let mut any = self.bank.boolean(needle.is_empty());
        for k in 0..(text.len() + 1).saturating_sub(needle.len()) {
            let here = self.stands_at(text, needle, k);
            let k = self.bank.constant(k as i64);
            let there = self.bank.eq(at, k);
            let hit = self.bank.and(here, there);
            any = self.bank.or(any, hit);
        }
        any
    }

    /// `x < y` and `x == y`, by characters.
    fn text_order(&mut self, x: &[Term], y: &[Term]) -> (Term, Term) {
        let shared = x.len().min(y.len());
        // What holds if the shared part is the same.
        let mut less = self.bank.boolean(x.len() < y.len());
        let mut same = self.bank.boolean(x.len() == y.len());
        for (a, b) in x[..shared].iter().zip(&y[..shared]).rev() {
            let (lt, eq) = (self.bank.slt(*a, *b), self.bank.eq(*a, *b));
            let rest = self.bank.and(eq, less);
            less = self.bank.or(lt, rest);
            same = self.bank.and(eq, same);
        }
        (less, same)
    }

    /// One path for each value that `t` can have on this one, if they are few.
    fn split(&mut self, s: &mut State, t: Term, why: &str) -> Step<Vec<(State, i64)>> {
        if let Some(known) = self.bank.as_const(t) {
            return Ok(vec![(s.clone(), known)]);
        }
        if !self.feasible(&s.path) {
            return Err(Halt::Done);
        }
        // The other parts of the path say nothing about `t`.
        let needs = self.definitions_of(&[t]);
        let mut all = vec![t];
        for condition in s.path.iter().chain([&needs]) {
            all.push(self.defined(*condition));
        }
        let given = conjuncts(self.bank, &all[1..]);
        all.truncate(1);
        all.extend(given);
        let groups = self.parts.groups(self.bank, &all);
        let mut rest = self.conjunction(&groups[0][1..]);
        let mut out = Vec::new();
        loop {
            let left = self.deadline.saturating_duration_since(Instant::now());
            let limits = Limits {
                deadline: Some(Instant::now() + left.min(Duration::from_millis(200))),
                max_conflicts: FEASIBILITY_CONFLICTS,
            };
            let value = match self.solver.decide(self.bank, rest, limits) {
                Decision::Unsat { .. } if out.is_empty() => return Err(Halt::Done),
                Decision::Unsat { .. } => return Ok(out),
                Decision::Sat(model) => self.bank.eval(t, &model) as i64,
                Decision::Unknown => return stuck(why),
            };
            if out.len() == MAX_SPLIT {
                return stuck(why);
            }
            let known = self.bank.constant(value);
            let here = self.bank.eq(t, known);
            let mut side = s.clone();
            side.path.push(here);
            out.push((side, value));
            let others = self.bank.not(here);
            rest = self.bank.and(rest, others);
        }
    }

    /// Go on with `paths` in place of `s`, which becomes the last of them.
    fn instead(s: &mut State, mut paths: Vec<State>) -> Step<Vec<State>> {
        match paths.pop() {
            Some(last) => {
                *s = last;
                Ok(paths)
            }
            None => Err(Halt::Done),
        }
    }

    /// The part `lo..hi` of a value with `len` elements, cut by `part`. Bounds that depend
    /// on an input give one path for every result.
    fn cut(
        &mut self,
        s: &mut State,
        len: usize,
        (lo, hi): (Term, Term),
        part: impl Fn(&Self, std::ops::Range<usize>) -> Sym,
    ) -> Step<Vec<State>> {
        if let (Some(lo), Some(hi)) = (self.bank.as_const(lo), self.bank.as_const(hi)) {
            let lo = (lo.max(0) as usize).min(len);
            let hi = (hi.max(0) as usize).min(len).max(lo);
            let v = part(self, lo..hi);
            s.stack.push(v);
            return Ok(Vec::new());
        }
        if len > MAX_CUT {
            let why = "it cuts a long value at a position that depends on an input";
            // All positions beyond an end are the same.
            let [none, all] = [0, len as i64].map(|n| self.bank.constant(n));
            let [lo, hi] = [lo, hi].map(|t| {
                let (below, above) = (self.bank.slt(t, none), self.bank.slt(all, t));
                let t = self.bank.ite(above, all, t);
                self.bank.ite(below, none, t)
            });
            let mut out = Vec::new();
            for (mut side, lo) in self.split(s, lo, why)? {
                for (at, hi) in self.split(&mut side, hi, why)? {
                    out.push((at, lo, hi));
                }
            }
            let out = out.into_iter().map(|(mut side, lo, hi)| {
                let lo = (lo.max(0) as usize).min(len);
                let hi = (hi.max(0) as usize).min(len).max(lo);
                side.stack.push(part(self, lo..hi));
                side
            });
            let out = out.collect();
            return Self::instead(s, out);
        }
        // `t`, kept between 0 and `len`, is `n`.
        let is = |bank: &mut Bank, t: Term, n: usize| {
            let c = bank.constant(n as i64);
            match (n == 0, n == len) {
                (true, true) => bank.boolean(true),
                (true, false) => bank.sle(t, c),
                (false, true) => bank.sle(c, t),
                (false, false) => bank.eq(t, c),
            }
        };
        let mut cuts = Vec::new();
        // An empty part is the same wherever it is.
        let mut empty = self.bank.boolean(true);
        for from in 0..len {
            let starts = is(self.bank, lo, from);
            for to in from + 1..=len {
                let ends = is(self.bank, hi, to);
                let here = self.bank.and(starts, ends);
                let not_here = self.bank.not(here);
                empty = self.bank.and(empty, not_here);
                cuts.push((here, from..to));
            }
        }
        cuts.push((empty, 0..0));
        let mut out = Vec::new();
        for (here, range) in cuts {
            if self.bank.as_bool(here) == Some(false) {
                continue;
            }
            let mut side = s.clone();
            side.path.push(here);
            if self.feasible(&side.path) {
                let v = part(self, range);
                side.stack.push(v);
                out.push(side);
            }
        }
        Self::instead(s, out)
    }

    /// The ways to write a number, each with the condition for it. Those that `path` rules out
    /// at first sight are left out.
    fn ways(&mut self, number: Piece, path: &[Term]) -> Vec<(Term, Vec<Term>)> {
        let mut ways = Vec::new();
        match number {
            Piece::Char(_) => {}
            Piece::Bool(t) => {
                let not = self.bank.not(t);
                for (when, word) in [(t, "true"), (not, "false")] {
                    let word = word.bytes().map(|b| self.bank.constant(i64::from(b)));
                    ways.push((when, word.collect()));
                }
            }
            Piece::Int(t) => {
                let (least, most) = self.bank.bounds(t, path);
                for negative in [false, true] {
                    for count in 1..=19_u32 {
                        // The numbers written this way, but for their sign.
                        let low = if count == 1 {
                            0
                        } else {
                            10_i128.pow(count - 1)
                        };
                        let high = 10_i128.pow(count) - 1;
                        let (low, high) = if negative { (-high, -low) } else { (low, high) };
                        if i128::from(least) <= high && low <= i128::from(most) {
                            ways.push(self.written(t, negative, count));
                        }
                    }
                }
            }
        }
        ways
    }

    /// When `t` has this sign and `count` digits, and the characters it then has.
    fn written(&mut self, t: Term, negative: bool, count: u32) -> (Term, Vec<Term>) {
        // The same number has the same digits every time.
        if let Some((when, chars)) = self.spellings.get(&(t, negative, count)) {
            return (*when, chars.clone());
        }
        let power = |n: u32| 10_i64.pow(n);
        let ten = self.bank.constant(10);
        let least = if count == 1 && !negative {
            0
        } else {
            power(count - 1)
        };
        let mut digits = Vec::new();
        let mut when = {
            let least = self.bank.constant(if negative { -least } else { least });
            if negative {
                self.bank.sle(t, least)
            } else {
                self.bank.sle(least, t)
            }
        };
        // Numbers of 19 digits end where the type does.
        if count < 19 {
            let end = self.bank.constant(if negative {
                -power(count)
            } else {
                power(count)
            });
            let inside = if negative {
                self.bank.slt(end, t)
            } else {
                self.bank.slt(t, end)
            };
            when = self.bank.and(when, inside);
        }
        // The digits are unknowns of their own, tied to the number by their sum. There is always
        // exactly one such choice: the sum is less than 2^64, so it does not matter that it wraps.
        let mut chars = Vec::new();
        if negative {
            chars.push(self.bank.constant(i64::from(b'-')));
        }
        let zero = self.bank.constant(i64::from(b'0'));
        let mut sum = self.bank.constant(0);
        for _ in 0..count {
            let digit = self.bank.digit();
            digits.push(digit);
            chars.push(self.bank.add(zero, digit));
            sum = self.bank.mul(sum, ten);
            sum = self.bank.add(sum, digit);
        }
        if negative {
            let none = self.bank.constant(0);
            sum = self.bank.sub(none, sum);
        }
        // This is so for every input, and no part of the path: only what mentions the digits
        // needs it. See `defined`.
        let tied = self.bank.eq(t, sum);
        let not_when = self.bank.not(when);
        let tied = self.bank.or(not_when, tied);
        for digit in digits {
            self.definitions.insert(digit, tied);
        }
        self.spellings
            .insert((t, negative, count), (when, chars.clone()));
        (when, chars)
    }

    /// What sort of value it is. Two values of different sorts are never equal, except for a
    /// number and a sum, which `equal` handles before it asks.
    fn kind_of(&mut self, s: &Sym) -> Option<&'static str> {
        Some(match s {
            Sym::Int(_) | Sym::Float(_) => "a number",
            Sym::Bool(_) => "a bool",
            Sym::Text(_) | Sym::Written(_) => "a text",
            Sym::Bytes(_) => "bytes",
            Sym::Array(_) => "a list",
            Sym::Agg(agg) if agg.kind.is_map() => "a map",
            Sym::Agg(_) => "a struct or a sum",
            Sym::Closure(..) => "a function",
            Sym::Failed(_) => "an error",
            Sym::Opaque(_) | Sym::Dead => return None,
            Sym::Conc(value) => match value {
                Value::Null | Value::Optional(None) => "nothing",
                Value::Int(_) | Value::Float(_) => "a number",
                Value::Bool(_) => "a bool",
                Value::Str(_) => "a text",
                Value::Array(_) | Value::ArrayI64(_) | Value::ArrayF64(_) | Value::Range { .. } => {
                    "a list"
                }
                Value::Map(_) | Value::Struct { label: None, .. } => "a map",
                Value::Struct { .. } | Value::Sum { .. } => "a struct or a sum",
                Value::Func(_) | Value::Closure { .. } => "a function",
                Value::Error(_) => "an error",
                Value::Bytes(_) => "bytes",
                _ => return None,
            },
        })
    }

    fn elements(&mut self, s: &Sym) -> Option<Vec<Sym>> {
        self.as_array(s).map(|a| a.items.clone())
    }

    /// What `value` is made of: the parts, named in structs, enums and maps, and a text that
    /// tells the shapes apart: `[]`, `{}`, `.Type` or, with [`TAG`] between them, `.Type` and the
    /// tag of a sum. It is empty for other values.
    fn parts(&mut self, value: &Sym) -> Step<(String, Vec<(Option<String>, Sym)>)> {
        if let Sym::Opaque(what) = value {
            return stuck(opaque(what));
        }
        if let Some(agg) = self.as_agg(value) {
            let shape = match &agg.kind {
                AggKind::Sum { tag, case } => format!(".{}{TAG}{tag}", case.name()),
                AggKind::Struct { label: Some(name) } => format!(".{name}"),
                _ => "{}".into(),
            };
            let fields = agg.fields.iter().map(|(k, v)| (Some(k.clone()), v.clone()));
            return Ok((shape, fields.collect()));
        }
        if long_range(value) {
            return stuck(LONG_RANGE);
        }
        Ok(match self.elements(value) {
            Some(items) => ("[]".into(), items.into_iter().map(|v| (None, v)).collect()),
            None => (String::new(), Vec::new()),
        })
    }

    /// See `__holds` in `own.rs`.
    fn holds(&mut self, value: &Sym, types: &str) -> Step<i64> {
        if types.is_empty() {
            return Ok(0);
        }
        let (shape, parts) = self.parts(value)?;
        if let Some(name) = shape.strip_prefix('.')
            && let name = name.split(TAG).next().unwrap_or(name)
            && types.split('|').any(|t| t == name)
        {
            return Ok(2);
        }
        for (_, part) in parts {
            if self.holds(&part, types)? > 0 {
                return Ok(1);
            }
        }
        Ok(0)
    }

    /// Prefer the ordinary representation when it exists.
    fn settle(&self, s: Sym) -> Sym {
        match &s {
            Sym::Agg(_) | Sym::Array(_) | Sym::Text(_) | Sym::Bytes(_) | Sym::Closure(..) => {
                match self.lower(&s) {
                    Some(v) => Sym::Conc(v),
                    None => s,
                }
            }
            _ => s,
        }
    }

    /// `Value::as_int`
    fn to_int(&mut self, s: &Sym) -> Step<Term> {
        match s {
            Sym::Int(t) => Ok(*t),
            Sym::Bool(b) => {
                let (one, zero) = (self.bank.constant(1), self.bank.constant(0));
                Ok(self.bank.ite(*b, one, zero))
            }
            Sym::Conc(v) => Ok(self.bank.constant(v.as_int())),
            Sym::Agg(a) => Ok(self.bank.constant(match a.kind {
                AggKind::Sum { tag, .. } => i64::from(tag),
                _ => 0,
            })),
            Sym::Array(_) | Sym::Closure(..) | Sym::Failed(_) => Ok(self.bank.constant(0)),
            Sym::Float(f) => self.float_to_int(*f),
            Sym::Text(_) | Sym::Written(_) => stuck("it uses a text as a number"),
            Sym::Bytes(_) => stuck("it uses bytes as a number"),
            Sym::Opaque(what) => stuck(opaque(what)),
            Sym::Dead => Err(Halt::DeadRead),
        }
    }

    /// What an index says; anything but an integer stops the program.
    fn index_of(&mut self, s: &Sym) -> Step<Term> {
        match s {
            Sym::Bool(_)
            | Sym::Float(_)
            | Sym::Array(_)
            | Sym::Text(_)
            | Sym::Bytes(_)
            | Sym::Closure(..)
            | Sym::Failed(_) => stuck(NOT_AN_INDEX),
            Sym::Conc(v) if crate::traits::position(v).is_none() => stuck(NOT_AN_INDEX),
            Sym::Agg(a) if !matches!(a.kind, AggKind::Sum { .. }) => stuck(NOT_AN_INDEX),
            _ => self.to_int(s),
        }
    }

    /// `Value::as_bool`
    fn to_bool(&mut self, s: &Sym) -> Step<Term> {
        match s {
            Sym::Bool(t) => Ok(*t),
            Sym::Int(t) => {
                let zero = self.bank.constant(0);
                let is_zero = self.bank.eq(*t, zero);
                Ok(self.bank.not(is_zero))
            }
            Sym::Conc(v) => Ok(self.bank.boolean(v.as_bool())),
            Sym::Float(_)
            | Sym::Agg(_)
            | Sym::Array(_)
            | Sym::Text(_)
            | Sym::Written(_)
            | Sym::Bytes(_)
            | Sym::Closure(..)
            | Sym::Failed(_) => Ok(self.bank.boolean(true)),
            Sym::Opaque(what) => stuck(opaque(what)),
            Sym::Dead => Err(Halt::DeadRead),
        }
    }

    /// `==`
    fn eq(&mut self, a: &Sym, b: &Sym) -> Step<Term> {
        self.equal(a, b, false, 0)
    }

    /// `traits::eq`, or with `close` `traits::assert_equal`.
    fn equal(&mut self, a: &Sym, b: &Sym, close: bool, depth: usize) -> Step<Term> {
        if depth > 24 {
            return stuck("it compares deeply nested values");
        }
        if let (Some(x), Some(y)) = (self.lower(a), self.lower(b)) {
            let same = match close {
                true => crate::traits::assert_equal(&x, &y),
                false => crate::traits::eq(&x, &y),
            };
            return Ok(self.bank.boolean(same));
        }
        match (a, b) {
            (Sym::Dead, _) | (_, Sym::Dead) => return Err(Halt::DeadRead),
            (Sym::Opaque(what), _) | (_, Sym::Opaque(what)) => return stuck(opaque(what)),
            (Sym::Failed(_), _) | (_, Sym::Failed(_)) => {
                return match (Self::message(a), Self::message(b)) {
                    (Some(x), Some(y)) => self.equal(&x, &y, false, depth + 1),
                    _ => Ok(self.bank.boolean(false)),
                };
            }
            (Sym::Int(x), Sym::Int(y)) => return Ok(self.bank.eq(*x, *y)),
            (Sym::Bool(x), Sym::Bool(y)) => return Ok(self.bank.bool_eq(*x, *y)),
            (x, y) if is_float(x) || is_float(y) => {
                let number = |s: &Sym| is_float(s) || matches!(s, Sym::Int(_));
                if !number(x) || !number(y) {
                    return Ok(self.bank.boolean(false));
                }
                let (x, y) = (self.to_float(x)?, self.to_float(y)?);
                return Ok(self.float_same(x, y, close));
            }
            (Sym::Written(_) | Sym::Text(_), _) | (_, Sym::Written(_) | Sym::Text(_)) => {
                return match (self.pieces(a), self.pieces(b)) {
                    (Some(x), Some(y)) => self.same_text(&x, &y),
                    _ if matches!(a, Sym::Conc(v) if v.is_absent())
                        || matches!(b, Sym::Conc(v) if v.is_absent()) =>
                    {
                        Ok(self.bank.boolean(false))
                    }
                    _ => stuck("it compares a text with another kind of value"),
                };
            }
            _ => {}
        }
        if let (Some(x), Some(y)) = (self.bytes_of(a), self.bytes_of(b)) {
            if x.len() != y.len() {
                return Ok(self.bank.boolean(false));
            }
            return Ok(self.stands_at(&x, &y, 0));
        }
        for (n, other) in [(a, b), (b, a)] {
            if let Sym::Int(n) = n {
                return Ok(match self.as_agg(other).map(|g| g.kind.clone()) {
                    Some(AggKind::Sum { tag, .. }) => {
                        let tag = self.bank.constant(i64::from(tag));
                        self.bank.eq(*n, tag)
                    }
                    _ => self.bank.boolean(false),
                });
            }
        }
        if let (Some(x), Some(y)) = (self.as_agg(a), self.as_agg(b)) {
            let same_kind = match (&x.kind, &y.kind) {
                (AggKind::Struct { label: p, .. }, AggKind::Struct { label: q, .. }) => p == q,
                (p, q) => p == q || (p.is_map() && q.is_map()),
            };
            if !same_kind {
                return Ok(self.bank.boolean(false));
            }
            // A sum without a payload matches by tag alone.
            let by_tag = matches!(x.kind, AggKind::Sum { .. })
                && (x.fields.is_empty() || y.fields.is_empty());
            if by_tag {
                return Ok(self.bank.boolean(true));
            }
            if !x.fields.keys().eq(y.fields.keys()) {
                return Ok(self.bank.boolean(false));
            }
            let mut all = self.bank.boolean(true);
            for (p, q) in x.fields.values().zip(y.fields.values()) {
                let e = self.equal(p, q, close, depth + 1)?;
                all = self.bank.and(all, e);
            }
            return Ok(all);
        }
        if let (Some(x), Some(y)) = (self.elements(a), self.elements(b)) {
            if x.len() != y.len() {
                return Ok(self.bank.boolean(false));
            }
            let mut all = self.bank.boolean(true);
            for (p, q) in x.iter().zip(&y) {
                let e = self.equal(p, q, close, depth + 1)?;
                all = self.bank.and(all, e);
            }
            return Ok(all);
        }
        if matches!((a, b), (Sym::Closure(..), _) | (_, Sym::Closure(..))) {
            return stuck("it compares functions");
        }
        if long_range(a) || long_range(b) {
            return stuck(LONG_RANGE);
        }
        // Values of different kinds are never equal.
        let kinds = (self.kind_of(a), self.kind_of(b));
        match kinds {
            (Some(p), Some(q)) if p != q => Ok(self.bank.boolean(false)),
            _ => stuck("it compares values that the prover cannot compare"),
        }
    }

    /// The four ordered comparisons, from `a < b` with operands and result
    /// possibly swapped.
    fn compare(&mut self, op: &str, a: &Sym, b: &Sym, holds: fn(Ordering) -> bool) -> Step<Term> {
        if let (Some(x), Some(y)) = (self.lower(a), self.lower(b)) {
            return match cmp_values(op, &x, &y, holds) {
                Ok(t) => Ok(self.bank.boolean(t)),
                Err(VmError::Runtime(m) | VmError::Panic(m)) => stuck(m),
                Err(_) => stuck("the comparison fails"),
            };
        }
        if Self::is_text(a)
            && Self::is_text(b)
            && let (Some(x), Some(y)) = (self.as_text(a)?, self.as_text(b)?)
        {
            let (less, same) = self.text_order(&x, &y);
            let more = self.bank.or(less, same);
            let more = self.bank.not(more);
            let mut any = self.bank.boolean(false);
            for (case, order) in [
                (less, Ordering::Less),
                (same, Ordering::Equal),
                (more, Ordering::Greater),
            ] {
                if holds(order) {
                    any = self.bank.or(any, case);
                }
            }
            return Ok(any);
        }
        let (x, y) = match (a, b) {
            (Sym::Int(x), Sym::Int(y)) => (*x, *y),
            (Sym::Bool(_), Sym::Bool(_)) => (self.to_int(a)?, self.to_int(b)?),
            (x, y) if is_float(x) || is_float(y) => {
                let number = |s: &Sym| is_float(s) || matches!(s, Sym::Int(_) | Sym::Bool(_));
                if !number(x) || !number(y) {
                    return stuck("it orders a float and another kind of value");
                }
                let (x, y) = (self.to_float(x)?, self.to_float(y)?);
                return Ok(self.float_order(x, y, holds));
            }
            (Sym::Dead, _) | (_, Sym::Dead) => return Err(Halt::DeadRead),
            (Sym::Opaque(what), _) | (_, Sym::Opaque(what)) => return stuck(opaque(what)),
            _ => return stuck("it orders values that are neither integers nor texts"),
        };
        // Which comparison this is can be read off three concrete cases.
        let t = match (
            holds(Ordering::Less),
            holds(Ordering::Equal),
            holds(Ordering::Greater),
        ) {
            (true, false, _) => self.bank.slt(x, y),
            (true, true, _) => self.bank.sle(x, y),
            (false, false, _) => self.bank.slt(y, x),
            (false, true, _) => self.bank.sle(y, x),
        };
        Ok(t)
    }

    /// `vm::add_values`
    fn add(&mut self, a: &Sym, b: &Sym) -> Step<Sym> {
        if parts(a) + parts(b) > MAX_JOINED {
            return stuck(TOO_LONG);
        }
        if let (Some(x), Some(y)) = (self.lower(a), self.lower(b)) {
            return self.computed(add_values(&x, &y));
        }
        // With a text on one side this makes a text, also of a float.
        if let Some(text) = self.joined(a, b) {
            return Ok(text);
        }
        let text =
            |s: &Sym| Self::is_text(s) || matches!(s, Sym::Conc(Value::Bytes(_)) | Sym::Bytes(_));
        if text(a) || text(b) {
            if matches!(a, Sym::Dead) || matches!(b, Sym::Dead) {
                return Err(Halt::DeadRead);
            }
            return Ok(Sym::Opaque(SOME_TEXT.into()));
        }
        if let Some(v) = self.float_op("+", a, b)? {
            return Ok(v);
        }
        if let (Some(mut items), Some(y)) = (self.elements(a), self.elements(b)) {
            items.extend(y);
            return Ok(Sym::Array(Rc::new(Array {
                storage: Storage::Any,
                items,
            })));
        }
        self.numeric("+", a, b)?;
        let (x, y) = (self.to_int(a)?, self.to_int(b)?);
        Ok(Sym::Int(self.bank.add(x, y)))
    }

    /// `vm::numeric_operands`
    fn numeric(&self, op: &str, a: &Sym, b: &Sym) -> Step<()> {
        for x in [a, b] {
            let reason = match x {
                Sym::Int(_) | Sym::Bool(_) | Sym::Float(_) => continue,
                Sym::Agg(g) if matches!(g.kind, AggKind::Sum { .. }) => continue,
                Sym::Conc(v) => match numeric_operands(op, v, &Value::Int(0)) {
                    Ok(()) => continue,
                    Err(_) => format!("cannot compute `{op}` of {}", crate::traits::kind(Some(v))),
                },
                Sym::Opaque(what) => opaque(what),
                Sym::Dead => return Err(Halt::DeadRead),
                Sym::Agg(_)
                | Sym::Array(_)
                | Sym::Text(_)
                | Sym::Written(_)
                | Sym::Bytes(_)
                | Sym::Closure(..)
                | Sym::Failed(_) => {
                    format!("cannot compute `{op}` of a value that is not a number")
                }
            };
            return stuck(reason);
        }
        Ok(())
    }

    /// The outcome of an operation on ordinary values. An error there stops the program, so
    /// nothing after it can be proved.
    fn computed(&mut self, v: VmResult<Value>) -> Step<Sym> {
        match v {
            Ok(v) => Ok(self.lift(v)),
            Err(VmError::Runtime(m) | VmError::Panic(m)) => stuck(m),
            Err(_) => stuck("internal error: an operation failed"),
        }
    }

    // ---- paths ----------------------------------------------------------

    /// What the unknowns in `terms` that are not inputs stand for. This holds for every input,
    /// with the right values for them.
    fn definitions_of(&mut self, terms: &[Term]) -> Term {
        let mut all = self.bank.boolean(true);
        if self.definitions.is_empty() {
            return all;
        }
        let mut added = TermSet::default();
        let mut open = terms.to_vec();
        while let Some(t) = open.pop() {
            let plain = &self.without_digits;
            let new = self.bank.postorder_except(&[t], |t| plain.contains(t));
            let used: BTreeSet<Term> = new
                .iter()
                .filter_map(|t| self.definitions.get(t).copied())
                .collect();
            if used.is_empty() {
                self.without_digits.extend(new);
            }
            for definition in used {
                if added.insert(definition) {
                    all = self.bank.and(all, definition);
                    open.push(definition);
                }
            }
        }
        all
    }

    /// `t` and `definitions_of` it. No input has the one without the other.
    fn defined(&mut self, t: Term) -> Term {
        if let Some(known) = self.with_definitions.get(&t) {
            return *known;
        }
        let needs = self.definitions_of(&[t]);
        let all = self.bank.and(t, needs);
        self.with_definitions.insert(t, all);
        all
    }

    fn conjunction(&mut self, path: &[Term]) -> Term {
        let mut all = self.bank.boolean(true);
        for t in path {
            all = self.bank.and(all, *t);
        }
        all
    }

    /// `false` only if no input satisfies `path`.
    fn feasible(&mut self, path: &[Term]) -> bool {
        // The newest condition alone often settles it (a loop bound that was
        // masked, say), without the rest of the path getting in the way.
        if let [_, .., last] = path
            && !self.satisfiable(*last, Duration::from_millis(200))
        {
            return false;
        }
        let before = self.unknowns;
        // Only the part with the newest condition is a new question.
        let mut parts = self.independent(path);
        parts.reverse();
        let answer = parts
            .into_iter()
            .all(|part| self.has_answer(part, self.patience));
        if self.unknowns > before {
            // Hard conditions tend to come in families. Spend less on the next.
            self.patience = (self.patience / 2).max(self.least_patience);
        }
        answer
    }

    /// The conditions of `path`, with what they need, in parts that share no input.
    fn independent(&mut self, path: &[Term]) -> Vec<Term> {
        let path: Vec<Term> = path.iter().map(|t| self.defined(*t)).collect();
        let all = conjuncts(self.bank, &path);
        let groups = self.parts.groups(self.bank, &all);
        groups.iter().map(|g| self.conjunction(g)).collect()
    }

    /// `false` only if `t` is certainly unsatisfiable.
    fn satisfiable(&mut self, t: Term, time: Duration) -> bool {
        let t = self.defined(t);
        self.has_answer(t, time)
    }

    /// The same for a condition that comes with its definitions.
    fn has_answer(&mut self, t: Term, time: Duration) -> bool {
        if let Some(known) = self.bank.as_bool(t) {
            return known;
        }
        if let Some(known) = self.asked.get(&t) {
            return *known;
        }
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            // One step may ask for many cases before anyone looks at the time.
            self.unknowns += 1;
            return true;
        }
        for i in (0..self.witnesses.len()).rev() {
            if self.witnesses[i].eval(self.bank, t) == 1 {
                self.asked.insert(t, true);
                return true;
            }
        }
        // Most questions end here. An input that was easy to find is easy to find again, so only
        // the solver's are kept.
        let goals = conjuncts(self.bank, &[t]);
        let by_words = self.words.decide(self.bank, &goals, FEASIBILITY_CASES);
        if by_words != Decision::Unknown {
            let answer = matches!(by_words, Decision::Sat(_));
            self.asked.insert(t, answer);
            return answer;
        }
        let limits = Limits {
            deadline: Some(Instant::now() + left.min(time)),
            max_conflicts: FEASIBILITY_CONFLICTS,
        };
        let answer = match self.solver.decide(self.bank, t, limits) {
            Decision::Unsat { .. } => false,
            Decision::Sat(model) => {
                if self.witnesses.len() == MAX_WITNESSES {
                    self.witnesses.rotate_left(1);
                    self.witnesses[MAX_WITNESSES - 1].replace(model);
                } else {
                    self.witnesses.push(Witness::new(model));
                }
                true
            }
            Decision::Unknown => {
                self.unknowns += 1;
                true
            }
        };
        self.asked.insert(t, answer);
        answer
    }

    /// Assume `c` from here on.
    fn assume(&mut self, s: &mut State, c: Term) -> Step<()> {
        match self.bank.as_bool(c) {
            Some(true) => Ok(()),
            Some(false) => Err(Halt::Done),
            None => {
                s.path.push(c);
                Ok(())
            }
        }
    }

    /// Whether to spend a query on discovering that a branch is impossible.
    /// Straight-line branches merge again soon; loops and recursion do not end
    /// without it.
    fn worth_asking(s: &State) -> bool {
        s.frames.len() > 8 || s.frames.iter().any(|f| f.trips.iter().any(|(_, n)| *n > 0))
    }

    /// Go to `target` if `c`, else fall through. The other side is returned.
    fn branch(&mut self, s: &mut State, c: Term, target: usize) -> Step<Vec<State>> {
        match self.bank.as_bool(c) {
            Some(true) => {
                self.goto(s, target);
                return Ok(Vec::new());
            }
            Some(false) => return Ok(Vec::new()),
            None => {}
        }
        let not_c = self.bank.not(c);
        let mut taken = s.clone();
        taken.path.push(c);
        s.path.push(not_c);
        let ask = Self::worth_asking(s);
        if ask && !self.feasible(&taken.path) {
            return Ok(Vec::new());
        }
        self.goto(&mut taken, target);
        if ask && !self.feasible(&s.path) {
            *s = taken;
            return Ok(Vec::new());
        }
        Ok(vec![taken])
    }

    fn require(&mut self, s: &State, claim: Term, panic: Option<String>, site: Option<usize>) {
        if Self::is_supposed(s) {
            return;
        }
        let path = self.conjunction(&s.path);
        // With many cases, nearly all claims are simply true. They are kept only until one shows
        // that the law asserts something at all.
        if self.how == Explore::Cases && self.bank.as_bool(claim) == Some(true) {
            if panic.is_some() || self.reached {
                return;
            }
            let before = self.unknowns;
            self.reached = self.satisfiable(path, self.patience) && self.unknowns == before;
        }
        // Path and claim are decided together, so the path gets what either needs.
        let needs = self.bank.not(claim);
        let needs = self.definitions_of(&[path, needs]);
        let path = self.bank.and(path, needs);
        self.obligations.push(Obligation {
            path,
            claim,
            panic,
            site,
        });
    }

    fn enter(
        &mut self,
        s: &mut State,
        function: usize,
        mut locals: Vec<Sym>,
        writebacks: Vec<(u16, u16)>,
        return_ip: usize,
    ) -> Step<()> {
        let Some(f) = self.program.chunk.functions.get(function) else {
            return stuck("it calls a function that does not exist");
        };
        if s.frames.len() >= MAX_FRAMES {
            return stuck("it recurses too deeply");
        }
        locals.resize(locals.len().max(f.local_count as usize), NULL);
        s.frames.push(Frame {
            return_ip,
            locals,
            writebacks,
            iter_depth: s.iters.len(),
            stack_base: s.stack.len(),
            trips: Vec::new(),
        });
        let entry = f.entry as usize;
        s.ip = entry;
        self.goto(s, entry);
        Ok(())
    }

    fn pop(&self, s: &mut State) -> Step<Sym> {
        match s.stack.pop() {
            Some(v) => Ok(v),
            None => stuck("internal error: stack underflow"),
        }
    }

    fn pop_args(&self, s: &mut State, n: usize) -> Step<Vec<Sym>> {
        if s.stack.len() < n {
            return stuck("internal error: stack underflow");
        }
        Ok(s.stack.split_off(s.stack.len() - n))
    }

    fn local(&self, s: &State, i: u16) -> Sym {
        s.frames
            .last()
            .and_then(|f| f.locals.get(i as usize))
            .cloned()
            .unwrap_or(NULL)
    }

    fn set_local(&self, s: &mut State, i: u16, v: Sym) {
        if let Some(f) = s.frames.last_mut() {
            if i as usize >= f.locals.len() {
                f.locals.resize(i as usize + 1, NULL);
            }
            f.locals[i as usize] = v;
        }
    }

    // ---- instructions ---------------------------------------------------

    /// Execute one instruction. Returns states split off from `s`.
    fn step(&mut self, s: &mut State) -> Step<Vec<State>> {
        if Self::is_no_round(s) {
            return Err(Halt::Done);
        }
        let Some(op) = self.program.chunk.ops.get(s.ip).cloned() else {
            return Err(Halt::Done);
        };
        self.here.clone_from(&s.path);
        let at = s.ip;
        let next = at + 1;
        // A jump leaves from `at` itself: stepping past the end of a loop first
        // would forget how often it has run.
        let jumps = matches!(
            op,
            Op::Jump(_)
                | Op::JumpIfFalse(_)
                | Op::JumpIfTrue(_)
                | Op::JumpIfLt(_)
                | Op::JumpIfGe(_)
                | Op::JumpIfEq(_)
                | Op::JumpIfNe(_)
                | Op::LoopStep { .. }
                | Op::IterNext(_)
        );
        if !jumps {
            self.goto(s, next);
        }
        match op {
            Op::Nop => {}
            Op::Halt => return Err(Halt::Done),
            Op::LoadConst(i) => {
                let v = self.lift(self.program.chunk.consts[i as usize].clone());
                s.stack.push(v);
            }
            Op::LoadLocal(i) => match self.local(s, i) {
                Sym::Dead => return Err(Halt::DeadRead),
                v => s.stack.push(v),
            },
            // Written into the VM's copy of a program only.
            Op::TakeLocal(_)
            | Op::TakeField(..)
            | Op::TakeGlobal(_)
            | Op::TakeGlobalField(..)
            | Op::PlaceTake(_)
            | Op::PlaceSet(..)
            | Op::PlaceSetIt(_) => {
                return stuck("it was prepared for running");
            }
            Op::Release(i) => self.set_local(s, i, Sym::Conc(Value::Null)),
            // The model does not know when the last holder of a value goes away.
            Op::BeginDrop => return stuck(DROPS),
            Op::MakeStruct(Some(name), _) if self.dropped.contains(&(name, None)) => {
                return stuck(DROPS);
            }
            Op::MakeSum { name, tag, .. } if self.dropped.contains(&(name, Some(tag))) => {
                return stuck(DROPS);
            }
            Op::StoreGlobal(name)
                if !self.dropped.is_empty() && self.program.chunk.drops.globals.contains(&name) =>
            {
                return stuck(DROPS);
            }
            Op::StoreLocal(i) => {
                let v = self.pop(s)?;
                self.set_local(s, i, v);
            }
            Op::Move(dst, src) => {
                let v = self.local(s, src);
                self.set_local(s, dst, v);
            }
            Op::LoadGlobal(name) => match s.globals.get(&name) {
                Some(v) => s.stack.push(v.clone()),
                None => {
                    let name = self.program.interner.resolve(name);
                    if self.program.host.is_some_and(|h| h.slice(name).is_some()) {
                        return stuck("it reads host memory");
                    }
                    s.stack.push(NULL);
                }
            },
            Op::StoreGlobal(_) if s.looks > 0 => {
                return stuck("a claim or a contract changes the state of the module");
            }
            Op::StoreGlobal(name) => {
                let v = self.pop(s)?;
                Rc::make_mut(&mut s.globals).insert(name, v);
            }
            Op::Add => {
                let (b, a) = (self.pop(s)?, self.pop(s)?);
                let v = self.add(&a, &b)?;
                s.stack.push(v);
            }
            Op::Sub => self.arith(s, "-", i64::wrapping_sub, |a, b| a - b, Bank::sub)?,
            Op::Mul => self.arith(s, "*", i64::wrapping_mul, |a, b| a * b, Bank::mul)?,
            Op::AddImm(n) => {
                let (a, n) = (self.pop(s)?, self.int(n));
                let v = self.add(&a, &n)?;
                s.stack.push(v);
            }
            Op::SubImm(n) => {
                self.arith_imm(s, "-", n, i64::wrapping_sub, |a, b| a - b, Bank::sub)?
            }
            Op::MulImm(n) => {
                self.arith_imm(s, "*", n, i64::wrapping_mul, |a, b| a * b, Bank::mul)?
            }
            Op::Div => self.divide(s, false)?,
            Op::Rem => self.divide(s, true)?,
            Op::BitAnd => self.bitwise(s, "&", Bank::bv_and)?,
            Op::BitOr => self.bitwise(s, "|", Bank::bv_or)?,
            Op::BitXor => self.bitwise(s, "^", Bank::bv_xor)?,
            Op::Shl => self.bitwise(s, "<<", Bank::shl)?,
            Op::Shr => self.bitwise(s, ">>", Bank::ashr)?,
            Op::UShr => self.bitwise(s, ">>>", Bank::lshr)?,
            Op::BitNot => {
                let a = self.pop(s)?;
                self.numeric("~", &a, &a)?;
                let a = self.to_int(&a)?;
                let v = self.bank.bv_not(a);
                s.stack.push(Sym::Int(v));
            }
            Op::Neg => {
                let v = match self.pop(s)? {
                    Sym::Int(t) => Sym::Int(self.bank.neg(t)),
                    Sym::Conc(Value::Float(x)) => Sym::Conc(Value::Float(-x)),
                    Sym::Float(f) => {
                        let f = self.float_neg(f);
                        self.float(f)
                    }
                    other => {
                        self.numeric("-", &other, &other)?;
                        let t = self.to_int(&other)?;
                        Sym::Int(self.bank.neg(t))
                    }
                };
                s.stack.push(v);
            }
            Op::Hold(held, absent) => {
                let v = self.pop(s)?;
                let v = self.hold(s, v, held, absent)?;
                s.stack.push(v);
            }
            Op::ToFloat => {
                let v = match self.pop(s)? {
                    Sym::Int(t) => {
                        let f = self.float_from(t);
                        self.float(f)
                    }
                    other => other,
                };
                s.stack.push(v);
            }
            Op::Not => {
                let v = self.pop(s)?;
                let t = self.to_bool(&v)?;
                let t = self.bank.not(t);
                s.stack.push(Sym::Bool(t));
            }
            Op::And | Op::OrLog => {
                let (b, a) = (self.pop(s)?, self.pop(s)?);
                let (a, b) = (self.to_bool(&a)?, self.to_bool(&b)?);
                let t = if matches!(op, Op::And) {
                    self.bank.and(a, b)
                } else {
                    self.bank.or(a, b)
                };
                s.stack.push(Sym::Bool(t));
            }
            Op::Eq | Op::Ne => {
                let (b, a) = (self.pop(s)?, self.pop(s)?);
                let mut t = self.eq(&a, &b)?;
                if matches!(op, Op::Ne) {
                    t = self.bank.not(t);
                }
                s.stack.push(Sym::Bool(t));
            }
            Op::Lt => self.ordered(s, "<", Ordering::is_lt)?,
            Op::Le => self.ordered(s, "<=", Ordering::is_le)?,
            Op::Gt => self.ordered(s, ">", Ordering::is_gt)?,
            Op::Ge => self.ordered(s, ">=", Ordering::is_ge)?,
            Op::Jump(t) => {
                self.goto(s, t as usize);
                self.check_backedge(s, at)?;
            }
            Op::JumpIfFalse(t) | Op::JumpIfTrue(t) => {
                let v = self.pop(s)?;
                let mut c = self.to_bool(&v)?;
                if matches!(op, Op::JumpIfFalse(_)) {
                    c = self.bank.not(c);
                }
                return self.jump_if(s, c, t, next);
            }
            Op::JumpIfLt(t) | Op::JumpIfGe(t) => {
                let (b, a) = (self.pop(s)?, self.pop(s)?);
                let c = if matches!(op, Op::JumpIfLt(_)) {
                    self.compare("<", &a, &b, Ordering::is_lt)?
                } else {
                    self.compare(">=", &a, &b, Ordering::is_ge)?
                };
                return self.jump_if(s, c, t, next);
            }
            Op::JumpIfEq(t) | Op::JumpIfNe(t) => {
                let (b, a) = (self.pop(s)?, self.pop(s)?);
                let mut c = self.eq(&a, &b)?;
                if matches!(op, Op::JumpIfNe(_)) {
                    c = self.bank.not(c);
                }
                return self.jump_if(s, c, t, next);
            }
            Op::LoopStep {
                counter,
                limit,
                body,
            } => {
                let (c, l) = (self.local(s, counter), self.local(s, limit));
                let (c, l) = (self.to_int(&c)?, self.to_int(&l)?);
                let one = self.bank.constant(1);
                let c = self.bank.add(c, one);
                self.set_local(s, counter, Sym::Int(c));
                let more = self.bank.slt(c, l);
                return self.jump_if(s, more, body, next);
            }
            Op::Call(f, n) => {
                let args = self.pop_args(s, n as usize)?;
                self.enter(s, f as usize, args, Vec::new(), next)?;
            }
            Op::CallMut(f, n, wb) => {
                let args = self.pop_args(s, n as usize)?;
                let wbs = self
                    .program
                    .chunk
                    .mut_writebacks
                    .get(wb as usize)
                    .cloned()
                    .unwrap_or_default();
                self.enter(s, f as usize, args, wbs, next)?;
            }
            Op::MakeFn(f) => s.stack.push(Sym::Conc(Value::Func(f))),
            Op::MakeClosure(f, n) => {
                let env = self.pop_args(s, n as usize)?;
                let v = self.settle(Sym::Closure(f, Rc::new(env)));
                s.stack.push(v);
            }
            Op::CallValue(n) => {
                let args = self.pop_args(s, n as usize)?;
                match self.pop(s)? {
                    Sym::Conc(Value::Func(f)) => {
                        self.takes(f, args.len())?;
                        self.enter(s, f as usize, args, Vec::new(), next)?;
                    }
                    Sym::Conc(Value::Closure { fn_idx, env }) => {
                        let mut locals: Vec<Sym> =
                            env.iter().map(|v| self.lift(v.clone())).collect();
                        locals.extend(args);
                        self.takes(fn_idx, locals.len())?;
                        self.enter(s, fn_idx as usize, locals, Vec::new(), next)?;
                    }
                    Sym::Closure(f, env) => {
                        let mut locals = env.to_vec();
                        locals.extend(args);
                        self.takes(f, locals.len())?;
                        self.enter(s, f as usize, locals, Vec::new(), next)?;
                    }
                    _ => return stuck("it calls something that is not a function"),
                }
            }
            Op::CallHost(name, n) => {
                let args = self.pop_args(s, n as usize)?;
                let name = self.program.interner.resolve(name);
                return self.call_host(s, name, args);
            }
            Op::Return => {
                let ret = s.stack.pop().unwrap_or(NULL);
                let Some(frame) = s.frames.pop() else {
                    return Err(Halt::Done);
                };
                if s.frames.is_empty() {
                    return Err(Halt::Done);
                }
                s.iters.truncate(frame.iter_depth);
                s.stack.truncate(frame.stack_base);
                s.ip = frame.return_ip;
                for (slot, param) in &frame.writebacks {
                    let v = frame.locals.get(*param as usize).cloned().unwrap_or(NULL);
                    self.set_local(s, *slot, v);
                }
                s.stack.push(ret);
                let ip = s.ip;
                self.goto(s, ip);
            }
            Op::Pop => {
                self.pop(s)?;
            }
            Op::Dup => {
                let v = s.stack.last().cloned().unwrap_or(NULL);
                s.stack.push(v);
            }
            Op::MakeArray(n) => {
                let items = self.pop_args(s, n as usize)?;
                items.iter().try_for_each(shallow_enough)?;
                let v = self.settle(Sym::Array(Rc::new(Array {
                    storage: Storage::Any,
                    items,
                })));
                s.stack.push(v);
            }
            Op::MakeMap(n) => self.make_agg(s, AggKind::Map, n)?,
            Op::MakeStruct(name, n) => {
                let label = name.map(|id| self.program.interner.resolve(id).into());
                self.make_agg(s, AggKind::Struct { label }, n)?;
            }
            Op::MakeSum {
                name,
                variant,
                tag,
                n_fields,
            } => {
                let names = &self.program.interner;
                let case = Case::new(names.resolve(name), names.resolve(variant));
                self.make_agg(s, AggKind::Sum { tag, case }, n_fields)?;
            }
            Op::IsVariant(tag) => {
                let v = self.pop(s)?;
                let t = match &v {
                    Sym::Int(n) => {
                        let tag = self.bank.constant(i64::from(tag));
                        self.bank.eq(*n, tag)
                    }
                    Sym::Opaque(what) => return stuck(opaque(what)),
                    other => {
                        let is = matches!(
                            self.as_agg(other).as_deref(),
                            Some(Agg { kind: AggKind::Sum { tag: t, .. }, .. }) if *t == tag
                        );
                        self.bank.boolean(is)
                    }
                };
                s.stack.push(Sym::Bool(t));
            }
            Op::SumTag => {
                let v = self.pop(s)?;
                let t = match &v {
                    Sym::Int(n) => *n,
                    Sym::Opaque(what) => return stuck(opaque(what)),
                    other => {
                        let tag = match self.as_agg(other).as_deref() {
                            Some(Agg {
                                kind: AggKind::Sum { tag, .. },
                                ..
                            }) => i64::from(*tag),
                            _ => 0,
                        };
                        self.bank.constant(tag)
                    }
                };
                s.stack.push(Sym::Int(t));
            }
            Op::GetField(f) => {
                let base = self.pop(s)?;
                let key = self.program.interner.resolve(f);
                let v = match &base {
                    Sym::Conc(
                        Value::Struct { fields, .. }
                        | Value::Sum { fields, .. }
                        | Value::Map(fields),
                    ) => {
                        let v = fields.get(key).cloned().unwrap_or(Value::Null);
                        self.lift(v)
                    }
                    Sym::Conc(Value::ExtRef { .. }) => return stuck("it reads host memory"),
                    Sym::Agg(a) => a.fields.get(key).cloned().unwrap_or(NULL),
                    Sym::Opaque(what) => return stuck(opaque(what)),
                    _ => NULL,
                };
                s.stack.push(v);
            }
            Op::SetField(f) => {
                let (value, base) = (self.pop(s)?, self.pop(s)?);
                let key = self.program.interner.resolve(f);
                if let Sym::Opaque(what) = &base {
                    return stuck(opaque(what));
                }
                let v = match self.as_agg(&base) {
                    Some(mut agg) => {
                        Rc::make_mut(&mut agg).fields.insert(key.to_owned(), value);
                        self.settle(Sym::Agg(agg))
                    }
                    None => return stuck("it sets a field of a value that has none"),
                };
                s.stack.push(v);
            }
            Op::IndexGet | Op::LoadSliceUnchecked => {
                let (idx, base) = (self.pop(s)?, self.pop(s)?);
                return self.index_get(s, base, idx);
            }
            Op::IndexSet | Op::StoreSliceUnchecked => {
                let (value, idx, base) = (self.pop(s)?, self.pop(s)?, self.pop(s)?);
                return self.index_set(s, base, idx, value);
            }
            Op::MakeRange => {
                let (end, start) = (self.pop(s)?, self.pop(s)?);
                let (start, end) = (self.to_int(&start)?, self.to_int(&end)?);
                match (self.bank.as_const(start), self.bank.as_const(end)) {
                    (Some(start), Some(end)) => {
                        s.stack.push(Sym::Conc(Value::Range { start, end }));
                    }
                    _ => {
                        // A range is only ever iterated; do that directly.
                        if !matches!(self.program.chunk.ops.get(next), Some(Op::IterBegin)) {
                            return stuck("it stores a range that depends on an input");
                        }
                        s.iters.push(Iter::Range {
                            cur: start,
                            end,
                            index: self.bank.constant(0),
                        });
                        self.goto(s, next + 1);
                    }
                }
            }
            Op::IterBegin => {
                let it = match self.pop(s)? {
                    Sym::Conc(Value::Range { start, end }) => Iter::Range {
                        cur: self.bank.constant(start),
                        end: self.bank.constant(end),
                        index: self.bank.constant(0),
                    },
                    Sym::Conc(Value::Chan(_) | Value::ExtSlice { .. }) => {
                        return stuck("it iterates over a channel or host memory");
                    }
                    Sym::Conc(Value::Bytes(b)) => Iter::Items {
                        items: Rc::new(b.iter().map(|x| self.int(i64::from(*x))).collect()),
                        index: 0,
                    },
                    Sym::Conc(Value::Str(text)) => Iter::Items {
                        items: Rc::new(
                            text.chars()
                                .map(|c| Sym::Conc(Value::Str(Text::of_char(c))))
                                .collect(),
                        ),
                        index: 0,
                    },
                    text @ Sym::Written(_) => {
                        self.as_text(&text)?;
                        return stuck("internal error: a text without a number");
                    }
                    Sym::Text(chars) => Iter::Items {
                        items: Rc::new(self.letters(&chars)),
                        index: 0,
                    },
                    Sym::Bytes(bytes) => Iter::Items {
                        items: Rc::new(bytes.iter().map(|b| Sym::Int(*b)).collect()),
                        index: 0,
                    },
                    Sym::Opaque(what) => return stuck(opaque(&what)),
                    Sym::Dead => return Err(Halt::DeadRead),
                    other => {
                        let items = if let Some(a) = self.as_array(&other) {
                            a.items.clone()
                        } else if let Some(g) = self.as_agg(&other)
                            && matches!(g.kind, AggKind::Map | AggKind::Struct { label: None, .. })
                        {
                            // `fields` is sorted by key, as the VM's iteration is.
                            let key = |k: &String| Sym::Conc(Value::Str(k.clone().into()));
                            g.fields.keys().map(key).collect()
                        } else {
                            return stuck("it loops over a value that is not a collection");
                        };
                        Iter::Items {
                            items: Rc::new(items),
                            index: 0,
                        }
                    }
                };
                s.iters.push(it);
            }
            Op::IterPop => {
                s.iters.pop();
            }
            Op::IterNext(done) => {
                let finished = match s.iters.last() {
                    None => {
                        self.goto(s, done as usize);
                        return Ok(Vec::new());
                    }
                    Some(Iter::Items { items, index }) => self.bank.boolean(*index >= items.len()),
                    Some(Iter::Range { cur, end, .. }) => self.bank.sle(*end, *cur),
                };
                let mut out = self.jump_if(s, finished, done, next)?;
                // Whoever left the loop drops its iterator.
                for state in std::iter::once(&mut *s).chain(&mut out) {
                    if state.ip == done as usize {
                        state.iters.pop();
                    }
                }
                return Ok(out);
            }
            Op::PushIt => {
                let one = self.bank.constant(1);
                let v = match s.iters.last_mut() {
                    None => NULL,
                    Some(Iter::Range { cur, index, .. }) => {
                        let v = Sym::Int(*cur);
                        *cur = self.bank.add(*cur, one);
                        *index = self.bank.add(*index, one);
                        v
                    }
                    Some(Iter::Items { items, index }) => {
                        let v = items.get(*index).cloned().unwrap_or(NULL);
                        *index += 1;
                        v
                    }
                };
                s.stack.push(v);
            }
            Op::PushIndex => {
                let i = match s.iters.last() {
                    None => self.bank.constant(0),
                    Some(Iter::Range { index, .. }) => {
                        let one = self.bank.constant(1);
                        self.bank.sub(*index, one)
                    }
                    Some(Iter::Items { index, .. }) => {
                        self.bank.constant(index.saturating_sub(1) as i64)
                    }
                };
                s.stack.push(Sym::Int(i));
            }
            Op::IterSetIt => {
                let value = self.pop(s)?;
                let v = match s.iters.last_mut() {
                    None => NULL,
                    Some(Iter::Range { .. }) => return stuck("it changes the numbers of a range"),
                    Some(Iter::Items { items, index }) => {
                        let at = index.saturating_sub(1);
                        if at < items.len() {
                            Rc::make_mut(items)[at] = value;
                        }
                        Sym::Array(Rc::new(Array {
                            storage: Storage::Any,
                            items: items.to_vec(),
                        }))
                    }
                };
                let v = self.settle(v);
                s.stack.push(v);
            }
            Op::IsAbsent => {
                let absent = match s.stack.last() {
                    None => true,
                    Some(Sym::Conc(v)) => v.is_absent(),
                    Some(Sym::Failed(_)) => true,
                    Some(Sym::Opaque(what)) => return stuck(opaque(what)),
                    Some(_) => false,
                };
                let v = self.boolean(absent);
                s.stack.push(v);
            }
            Op::IsFn => {
                let function = match s.stack.last() {
                    Some(Sym::Conc(Value::Func(_) | Value::Closure { .. }) | Sym::Closure(..)) => {
                        true
                    }
                    Some(Sym::Opaque(what)) => return stuck(opaque(what)),
                    _ => false,
                };
                let v = self.boolean(function);
                s.stack.push(v);
            }
            Op::OrElse => {
                let v = match self.pop(s)? {
                    Sym::Conc(Value::Optional(Some(inner))) => self.lift(*inner),
                    Sym::Conc(Value::Optional(None) | Value::Error(_)) | Sym::Failed(_) => NULL,
                    Sym::Opaque(what) => return stuck(opaque(&what)),
                    other => other,
                };
                s.stack.push(v);
            }
            Op::Fail => {
                let message = self.pop(s)?;
                let v = self.failed(message);
                s.stack.push(v);
            }
            Op::Panic => {
                let message = match self.pop(s)? {
                    Sym::Conc(v) => v.as_str(),
                    _ => "panic".into(),
                };
                let never = self.bank.boolean(false);
                self.require(s, never, Some(message), None);
                return Err(Halt::Done);
            }
            Op::ClaimBegin => self.claims_begin(s, at),
            Op::LookBegin => s.looks += 1,
            Op::LookEnd => s.looks = s.looks.saturating_sub(1),
            Op::Invariant(text) => {
                let text = self.program.chunk.consts[text as usize].as_str();
                self.invariant(s, &text)?;
            }
            Op::Decreases => self.decreases(s)?,
            Op::ClaimEnd(_) => self.claims_end(s, at)?,
            Op::AssertEq => {
                let (b, a) = (self.pop(s)?, self.pop(s)?);
                let holds = self.equal(&a, &b, true, 0)?;
                // One in a claim may be wrong, but the law itself asserts nothing with it.
                let of_claim = (s.looks > 0).then(|| "an assertion in a claim is false".to_owned());
                self.require(s, holds, of_claim, self.sites.get(&at).copied());
                self.assume(s, holds)?;
                let v = self.boolean(true);
                s.stack.push(v);
            }
            Op::Print => {
                self.pop(s)?;
                s.stack.push(NULL);
            }
            Op::ScopeEnter
            | Op::ScopeExit
            | Op::Spawn(_)
            | Op::Await
            | Op::ChanNew
            | Op::ChanSend
            | Op::ChanTrySend
            | Op::ChanRecv
            | Op::ChanClose
            | Op::ChanTryRecv
            | Op::SharedNew
            | Op::SharedLoad
            | Op::SharedAdd
            | Op::ParEachBegin(_)
            | Op::SelectWhen(_) => return stuck("it uses concurrency"),
            Op::MakeDuration(_) => return stuck("it uses durations"),
        }
        Ok(Vec::new())
    }

    /// Conditional jump from the instruction at `s.ip`.
    fn jump_if(&mut self, s: &mut State, c: Term, target: u32, next: usize) -> Step<Vec<State>> {
        let at = s.ip;
        let mut out = {
            // `branch` leaves the fall-through side where it is.
            let mut other = self.branch(s, c, target as usize)?;
            for state in std::iter::once(&mut *s).chain(&mut other) {
                if state.ip == at {
                    self.goto(state, next);
                }
            }
            other
        };
        out.retain(|o| !o.frames.is_empty());
        Ok(out)
    }

    /// Unconditional loops (`while true`) have no branch to ask about.
    fn check_backedge(&mut self, s: &State, from: usize) -> Step<()> {
        let trips = s
            .frames
            .last()
            .and_then(|f| f.trips.last())
            .map_or(0, |(_, n)| *n);
        if s.ip < from && trips > 0 && trips.is_multiple_of(64) && !self.feasible(&s.path) {
            return Err(Halt::Done);
        }
        Ok(())
    }

    fn arith(
        &mut self,
        s: &mut State,
        op: &str,
        int_op: fn(i64, i64) -> i64,
        float_op: fn(f64, f64) -> f64,
        term_op: fn(&mut Bank, Term, Term) -> Term,
    ) -> Step<()> {
        let (b, a) = (self.pop(s)?, self.pop(s)?);
        let v = match (&a, &b) {
            (Sym::Int(x), Sym::Int(y)) => Sym::Int(term_op(self.bank, *x, *y)),
            _ => match (self.lower(&a), self.lower(&b)) {
                (Some(x), Some(y)) => self.computed(num_values(op, &x, &y, int_op, float_op))?,
                _ => {
                    if let Some(v) = self.float_op(op, &a, &b)? {
                        s.stack.push(v);
                        return Ok(());
                    }
                    self.numeric(op, &a, &b)?;
                    let (x, y) = (self.to_int(&a)?, self.to_int(&b)?);
                    Sym::Int(term_op(self.bank, x, y))
                }
            },
        };
        s.stack.push(v);
        Ok(())
    }

    fn arith_imm(
        &mut self,
        s: &mut State,
        op: &str,
        imm: i64,
        int_op: fn(i64, i64) -> i64,
        float_op: fn(f64, f64) -> f64,
        term_op: fn(&mut Bank, Term, Term) -> Term,
    ) -> Step<()> {
        let v = self.int(imm);
        s.stack.push(v);
        self.arith(s, op, int_op, float_op, term_op)
    }

    fn bitwise(
        &mut self,
        s: &mut State,
        name: &str,
        op: fn(&mut Bank, Term, Term) -> Term,
    ) -> Step<()> {
        let (b, a) = (self.pop(s)?, self.pop(s)?);
        self.numeric(name, &a, &b)?;
        let (a, b) = (self.to_int(&a)?, self.to_int(&b)?);
        let v = op(self.bank, a, b);
        s.stack.push(Sym::Int(v));
        Ok(())
    }

    fn ordered(&mut self, s: &mut State, op: &str, holds: fn(Ordering) -> bool) -> Step<()> {
        let (b, a) = (self.pop(s)?, self.pop(s)?);
        let t = self.compare(op, &a, &b, holds)?;
        s.stack.push(Sym::Bool(t));
        Ok(())
    }

    fn divide(&mut self, s: &mut State, rem: bool) -> Step<()> {
        let (b, a) = (self.pop(s)?, self.pop(s)?);
        if let (Some(x), Some(y)) = (self.lower(&a), self.lower(&b))
            && let Ok(v) = div_rem_values(&x, &y, rem)
        {
            let v = self.lift(v);
            s.stack.push(v);
            return Ok(());
        }
        let op = if rem { "%" } else { "/" };
        if let Some(v) = self.float_op(op, &a, &b)? {
            s.stack.push(v);
            return Ok(());
        }
        self.numeric(op, &a, &b)?;
        let (x, y) = (self.to_int(&a)?, self.to_int(&b)?);
        let zero = self.bank.constant(0);
        let is_zero = self.bank.eq(y, zero);
        let ok = self.bank.not(is_zero);
        if self.bank.as_bool(ok) != Some(true) {
            let what = if rem { "remainder" } else { "division" };
            self.require(s, ok, Some(format!("{what} by zero")), None);
            self.assume(s, ok)?;
        }
        let v = if rem {
            self.bank.srem(x, y)
        } else {
            self.bank.sdiv(x, y)
        };
        s.stack.push(Sym::Int(v));
        Ok(())
    }

    fn make_agg(&mut self, s: &mut State, kind: AggKind, n: impl Into<u32>) -> Step<()> {
        let parts = self.pop_args(s, 2 * n.into() as usize)?;
        let mut fields = BTreeMap::new();
        // Of two equal keys the last one counts, which the VM pops first.
        for pair in parts.as_chunks::<2>().0.iter().rev() {
            let Some(key) = self.lower(&pair[0]) else {
                return stuck("a map key depends on an input");
            };
            shallow_enough(&pair[1])?;
            fields
                .entry(key.as_str())
                .or_insert_with(|| pair[1].clone());
        }
        let v = self.settle(Sym::Agg(Rc::new(Agg { kind, fields })));
        s.stack.push(v);
        Ok(())
    }

    /// The entry of a map or struct that `base[idx]` names, when `idx` is a string.
    fn entry_key(&mut self, base: &Sym, idx: &Sym) -> Step<Option<String>> {
        let named = matches!(
            base,
            Sym::Agg(_) | Sym::Conc(Value::Map(_) | Value::Struct { .. } | Value::Sum { .. })
        );
        if let Some(AggKind::Sum { .. }) = self.as_agg(base).map(|agg| agg.kind.clone())
            && matches!(idx, Sym::Conc(Value::Str(_)))
        {
            return stuck("it reads an entry of a sum by name");
        }
        match idx {
            Sym::Opaque(what) if named => stuck(opaque(what)),
            Sym::Conc(Value::Str(key)) if named => Ok(Some(key.to_string())),
            _ => Ok(None),
        }
    }

    /// Require that `n` is a `num`, as the VM does, and continue under it.
    fn in_width(&mut self, s: &mut State, n: Term, num: Num) -> Step<()> {
        let Some((low, high)) = num.bounds() else {
            return Ok(());
        };
        let (low, high) = (self.bank.constant(low), self.bank.constant(high));
        let (low, high) = (self.bank.sle(low, n), self.bank.sle(n, high));
        let fits = self.bank.and(low, high);
        if self.bank.as_bool(fits) != Some(true) {
            let found = match self.bank.as_const(n) {
                Some(n) => format!("found `{n}`"),
                None => "and the number may be larger or smaller".into(),
            };
            let what = format!("expected `{}`, {found}", num.name());
            self.require(s, fits, Some(what), None);
            self.assume(s, fits)?;
        }
        Ok(())
    }

    /// Require `0 <= idx < len`, as the VM does, and continue under it.
    fn in_bounds(&mut self, s: &mut State, idx: Term, len: usize) -> Step<()> {
        let (zero, end) = (self.bank.constant(0), self.bank.constant(len as i64));
        let (low, high) = (self.bank.sle(zero, idx), self.bank.slt(idx, end));
        let inside = self.bank.and(low, high);
        if self.bank.as_bool(inside) != Some(true) {
            let what = match self.bank.as_const(idx) {
                Some(i) => format!("index {i} is out of bounds for length {len}"),
                None => format!("index out of bounds for length {len}"),
            };
            self.require(s, inside, Some(what), None);
            self.assume(s, inside)?;
        }
        Ok(())
    }

    /// `base[idx]`: an array index out of range stops the program, a string
    /// index out of range is `""`, and an absent map key is `none`.
    fn index_get(&mut self, s: &mut State, base: Sym, idx: Sym) -> Step<Vec<State>> {
        if let Sym::Opaque(what) = &base {
            return stuck(opaque(what));
        }
        if let Some(key) = self.entry_key(&base, &idx)? {
            let v = match self.as_agg(&base) {
                Some(a) if !matches!(a.kind, AggKind::Sum { .. }) => {
                    a.fields.get(&key).cloned().unwrap_or(NULL)
                }
                _ => NULL,
            };
            s.stack.push(v);
            return Ok(Vec::new());
        }
        let idx = self.index_of(&idx)?;
        let (items, outside): (Vec<Sym>, Option<Sym>) = match &base {
            Sym::Conc(Value::ExtSlice { .. }) => return stuck("it reads host memory"),
            Sym::Conc(v @ Value::Str(text)) => {
                if let Some(i) = self.bank.as_const(idx) {
                    let v = index_get_value(v.clone(), &Value::Int(i)).unwrap_or(Value::Null);
                    s.stack.push(Sym::Conc(v));
                    return Ok(Vec::new());
                }
                (
                    text.chars()
                        .map(|c| Sym::Conc(Value::Str(Text::of_char(c))))
                        .collect(),
                    Some(Sym::Conc(Value::Str(String::new().into()))),
                )
            }
            Sym::Written(_) => {
                self.as_text(&base)?;
                return stuck("internal error: a text without a number");
            }
            Sym::Text(chars) => (
                self.letters(chars),
                Some(Sym::Conc(Value::Str(String::new().into()))),
            ),
            Sym::Conc(Value::Bytes(b)) => {
                (b.iter().map(|x| self.int(i64::from(*x))).collect(), None)
            }
            Sym::Bytes(b) => (b.iter().map(|x| Sym::Int(*x)).collect(), None),
            other => match self.as_array(other) {
                Some(a) => (a.items.clone(), None),
                None if long_range(other) => return stuck(LONG_RANGE),
                // There is nothing at a position of these.
                None => match self.kind_of(other) {
                    Some("a list") | None => return stuck("it indexes a value that is not a list"),
                    Some(_) => {
                        s.stack.push(NULL);
                        return Ok(Vec::new());
                    }
                },
            },
        };
        let mut out = Vec::new();
        match outside {
            None => self.in_bounds(s, idx, items.len())?,
            Some(outside) => {
                let (zero, len) = (
                    self.bank.constant(0),
                    self.bank.constant(items.len() as i64),
                );
                let (low, high) = (self.bank.sle(zero, idx), self.bank.slt(idx, len));
                let inside = self.bank.and(low, high);
                let not_inside = self.bank.not(inside);
                let mut away = s.clone();
                away.path.push(not_inside);
                if self.feasible(&away.path) {
                    away.stack.push(outside);
                    out.push(away);
                }
                match self.assume(s, inside) {
                    Err(Halt::Done) => {
                        return match out.pop() {
                            Some(only) => {
                                *s = only;
                                Ok(out)
                            }
                            None => Err(Halt::Done),
                        };
                    }
                    other => other?,
                }
            }
        }
        if let Some(i) = self.bank.as_const(idx) {
            // In bounds, or this path would have ended above.
            let item = usize::try_from(i).ok().and_then(|i| items.get(i));
            s.stack.push(item.cloned().unwrap_or(NULL));
            return Ok(out);
        }
        if items.len() > MAX_SELECT {
            return stuck("it indexes a long array with an input");
        }
        // One conditional value if the elements are alike, else one path each.
        let mut merged = items.last().cloned();
        for (k, item) in items.iter().enumerate().rev().skip(1) {
            let Some(rest) = merged else { break };
            let k = self.bank.constant(k as i64);
            let here = self.bank.eq(idx, k);
            merged = self.pick(here, item, &rest);
        }
        if let Some(v) = merged {
            s.stack.push(v);
            return Ok(out);
        }
        for (k, item) in items.into_iter().enumerate() {
            let k = self.bank.constant(k as i64);
            let here = self.bank.eq(idx, k);
            let mut side = s.clone();
            side.path.push(here);
            if self.feasible(&side.path) {
                side.stack.push(item);
                out.push(side);
            }
        }
        Self::instead(s, out)
    }

    /// A function value called with `given` arguments (with what a closure captured).
    fn takes(&self, function: u16, given: usize) -> Step<()> {
        match self.program.chunk.functions.get(usize::from(function)) {
            Some(f) if usize::from(f.arity) != given => {
                stuck("it calls a function value with a wrong number of arguments")
            }
            _ => Ok(()),
        }
    }

    /// `base[idx] = value`, with the checks of [`Self::index_get`].
    fn index_set(&mut self, s: &mut State, base: Sym, idx: Sym, value: Sym) -> Step<Vec<State>> {
        if let Sym::Opaque(what) = &base {
            return stuck(opaque(what));
        }
        shallow_enough(&value)?;
        if let Some(key) = self.entry_key(&base, &idx)? {
            return match self.as_agg(&base) {
                Some(mut agg) => {
                    if let Some(name) = agg.kind.type_name() {
                        return stuck(crate::vm::set_by_index(name));
                    }
                    Rc::make_mut(&mut agg).fields.insert(key, value);
                    let v = self.settle(Sym::Agg(agg));
                    s.stack.push(v);
                    Ok(Vec::new())
                }
                _ => stuck(NO_ELEMENTS),
            };
        }
        let idx = self.index_of(&idx)?;
        let len = match &base {
            Sym::Conc(Value::ExtSlice { .. }) => return stuck("it writes host memory"),
            Sym::Conc(Value::ArrayF64(a)) => a.len(),
            Sym::Conc(Value::Bytes(b)) => b.len(),
            Sym::Conc(Value::Array(a)) => a.len(),
            Sym::Conc(Value::ArrayI64(a)) => a.len(),
            Sym::Array(a) => a.items.len(),
            Sym::Bytes(b) => b.len(),
            Sym::Conc(range @ Value::Range { .. }) if !long_range(&base) => {
                crate::traits::list_len(range)
            }
            _ => return stuck(NO_ELEMENTS),
        };
        self.in_bounds(s, idx, len)?;
        if matches!(base, Sym::Bytes(_) | Sym::Conc(Value::Bytes(_))) {
            let byte = self.to_int(&value)?;
            self.in_width(s, byte, super_core::Num::U8)?;
        }
        if let Some(v) = self.store(base.clone(), idx, value.clone())? {
            s.stack.push(v);
            return Ok(Vec::new());
        }
        // No single value describes an element that may be the old or the new one.
        let mut out = Vec::new();
        for (mut side, i) in self.split(s, idx, "it stores into a long array of mixed values")? {
            let i = self.bank.constant(i);
            let Some(v) = self.store(base.clone(), i, value.clone())? else {
                return stuck("internal error: a store at a known place");
            };
            side.stack.push(v);
            out.push(side);
        }
        Self::instead(s, out)
    }

    /// Replace element `idx` of an array, which is known to exist. `None` if that takes one path
    /// for each place.
    fn store(&mut self, base: Sym, idx: Term, value: Sym) -> Step<Option<Sym>> {
        if let (Sym::Conc(v), Some(i), Some(value)) =
            (&base, self.bank.as_const(idx), self.lower(&value))
        {
            let mut v = v.clone();
            return match index_set_value(&mut v, &Value::Int(i), value) {
                Ok(()) | Err(VmError::Panic(_)) => Ok(Some(Sym::Conc(v))),
                Err(_) => stuck("internal error: a store failed"),
            };
        }
        if let Some(bytes) = self.bytes_of(&base) {
            if bytes.len() > MAX_SELECT && self.bank.as_const(idx).is_none() {
                return stuck("it indexes a long array with an input");
            }
            let value = self.to_int(&value)?;
            let mut out = Vec::with_capacity(bytes.len());
            for (k, old) in bytes.iter().enumerate() {
                let k = self.bank.constant(k as i64);
                let here = self.bank.eq(idx, k);
                out.push(self.bank.ite(here, value, *old));
            }
            return Ok(Some(self.raw(out)));
        }
        let Some(mut arr) = self.as_array(&base) else {
            return stuck("internal error: neither a list nor bytes");
        };
        let value = self.stored(&mut arr, value)?;
        if let Some(i) = self.bank.as_const(idx) {
            let slot = usize::try_from(i).ok();
            if let Some(slot) = slot.filter(|i| *i < arr.items.len()) {
                Rc::make_mut(&mut arr).items[slot] = value;
            }
        } else {
            if arr.items.len() > MAX_SELECT {
                return stuck("it indexes a long array with an input");
            }
            let mut items = Vec::with_capacity(arr.items.len());
            for (k, old) in arr.items.iter().enumerate() {
                let k = self.bank.constant(k as i64);
                let here = self.bank.eq(idx, k);
                match self.pick(here, &value, old) {
                    Some(v) => items.push(v),
                    None => return Ok(None),
                }
            }
            arr = Rc::new(Array {
                storage: arr.storage,
                items,
            });
        }
        Ok(Some(self.settle(Sym::Array(arr))))
    }

    /// `value` as an element of the array, whose storage may have to change for it.
    fn stored(&mut self, arr: &mut Rc<Array>, value: Sym) -> Step<Sym> {
        let fits = match (arr.storage, &value) {
            (Storage::Floats, Sym::Int(_)) => {
                let f = self.to_float(&value)?;
                return Ok(self.float(f));
            }
            (Storage::Any, _) | (Storage::Ints, Sym::Int(_)) => true,
            (Storage::Floats, v) => is_float(v),
            (Storage::Ints, _) => false,
        };
        if !fits {
            Rc::make_mut(arr).storage = Storage::Any;
        }
        Ok(value)
    }

    /// `Op::Hold`. A value whose kind the prover does not know could stop the program.
    fn hold(&mut self, s: &mut State, v: Sym, held: Held, absent: bool) -> Step<Sym> {
        let names = self.program.interner;
        match (&v, held) {
            (Sym::Int(_), Held::Int)
            | (Sym::Bool(_), Held::Bool)
            | (Sym::Float(_), Held::Float)
            | (Sym::Text(_) | Sym::Written(_), Held::Str) => {
                return Ok(v);
            }
            (Sym::Opaque(what), Held::Str) if **what == *SOME_TEXT => return Ok(v),
            (Sym::Int(t), Held::Float) => {
                let f = self.float_from(*t);
                return Ok(self.float(f));
            }
            (Sym::Agg(a), Held::Named(name))
                if !a.kind.is_map() && a.kind.type_name() == Some(names.resolve(name)) =>
            {
                return Ok(v);
            }
            (Sym::Int(n), Held::Num(num)) if num.bounds().is_some() => {
                self.in_width(s, *n, num)?;
                return Ok(v);
            }
            (Sym::Failed(_), _) if absent => return Ok(v),
            _ => {}
        }
        let want = crate::vm::held_name(held, names);
        let Some(mut value) = self.lower(&v) else {
            return stuck(format!(
                "a value of unknown type where `{want}` is declared"
            ));
        };
        match crate::vm::hold(&mut value, held, absent, names) {
            Ok(()) => Ok(self.lift(value)),
            Err(VmError::Runtime(m) | VmError::Panic(m)) => stuck(m),
            Err(e) => stuck(e.to_string()),
        }
    }

    fn call_host(&mut self, s: &mut State, raw: &str, args: Vec<Sym>) -> Step<Vec<State>> {
        let bare = crate::traits::bare_name(raw);
        if bare == "__no_method" {
            return stuck("the value has no such method");
        }
        if bare == "__fits" && args.len() == 3 {
            let Some(Value::Str(shape)) = self.lower(&args[1]) else {
                return stuck("internal error: the shape is not known");
            };
            let v = self.fitted(s, &args[0], shape.as_str())?;
            s.stack.push(v);
            return Ok(Vec::new());
        }
        if bare == "__held_in" && args.len() == 3 {
            let Some(Value::Str(all)) = self.lower(&args[2]) else {
                return stuck("internal error: the shapes are not known");
            };
            let v = self.fitted_in(s, &args[0], &args[1], all.as_str())?;
            s.stack.push(v);
            return Ok(Vec::new());
        }
        if crate::traits::is_of_a_limit(bare) {
            let none = self.int(0);
            s.stack.push(none);
            return Ok(Vec::new());
        }
        if let Some(more) = self.call_varying(s, bare, &args)? {
            return Ok(more);
        }
        if let Some(values) = self.lower_all(&args) {
            if let ("cmp", [left, right, ..]) = (bare, values.as_slice())
                && crate::traits::order(left, right).is_err()
            {
                return stuck("the values have no order between them");
            }
            if let ("__len" | "len" | "sys_arr_len", [value]) = (bare, values.as_slice())
                && !crate::traits::has_length(value)
            {
                return stuck("the value has no length");
            }
            if let ("sys_arr_new" | "sys_bytes_new", Some(n)) = (bare, values.first())
                && n.as_int() > MAX_JOINED as i64
            {
                return stuck("it allocates an array that is too long to follow");
            }
            let v = match crate::traits::host_call(bare, &values)
                .or_else(|| crate::traits::intrinsic(bare, &values))
            {
                Some(v) => v,
                None if matches!(bare, "print" | "println") => Value::Null,
                // Its result may be as long as all of them, or longer.
                None if args.iter().map(parts).fold(0, usize::saturating_add) > MAX_JOINED => {
                    return stuck(TOO_LONG);
                }
                None => self.pure_host(raw, bare, values)?,
            };
            let v = self.lift(v);
            s.stack.push(v);
            return Ok(Vec::new());
        }
        if args.iter().any(|a| matches!(a, Sym::Dead)) {
            return Err(Halt::DeadRead);
        }
        // From here on some argument depends on an input.
        let first = args[0].clone();
        if let Some(v) = self.call_float(bare, &args)? {
            s.stack.push(v);
            return Ok(Vec::new());
        }
        if bare == "sys_hex_decode"
            && let Some(more) = self.hex_decode(s, &first)?
        {
            return Ok(more);
        }
        if let Some(v) = self.call_bytes(bare, &args)? {
            s.stack.push(v);
            return Ok(Vec::new());
        }
        if let Some(v) = self.call_text(s, bare, &args)? {
            s.stack.push(v);
            return Ok(Vec::new());
        }
        if matches!(bare, "display" | "to_str") {
            let written = match first {
                Sym::Int(t) => Some(self.text_from(vec![Piece::Int(t)])),
                Sym::Bool(t) => Some(self.text_from(vec![Piece::Bool(t)])),
                Sym::Written(_) => Some(first.clone()),
                _ => None,
            };
            if let Some(v) = written {
                s.stack.push(v);
                return Ok(Vec::new());
            }
        }
        let v = match bare {
            "print" | "println" => NULL,
            "clone" => first,
            "hash" if let Some(hash) = self.hashed(&first)? => hash,
            "display" | "to_str" | "debug"
                if let Some(text) = self.shown(&first, bare == "debug") =>
            {
                self.text_from(text)
            }
            "display" | "to_str" | "debug" | "hash" => {
                Sym::Opaque(format!("`{bare}` of an input").into())
            }
            "eq" if args.len() > 1 => Sym::Bool(self.eq(&args[0], &args[1])?),
            "cmp" if matches!(args[..], [Sym::Int(_), Sym::Int(_), ..]) => {
                let (x, y) = (self.to_int(&args[0])?, self.to_int(&args[1])?);
                let (lt, gt) = (self.bank.slt(x, y), self.bank.slt(y, x));
                let [neg, zero, one] = [-1, 0, 1].map(|n| self.bank.constant(n));
                let rest = self.bank.ite(gt, one, zero);
                Sym::Int(self.bank.ite(lt, neg, rest))
            }
            "__abs" | "abs" => {
                let x = self.to_int(&first)?;
                let zero = self.bank.constant(0);
                let (neg, minus) = (self.bank.slt(x, zero), self.bank.neg(x));
                Sym::Int(self.bank.ite(neg, minus, x))
            }
            "__is_err" if !matches!(first, Sym::Opaque(_)) => {
                self.boolean(matches!(first, Sym::Failed(_)))
            }
            "__err_text" if matches!(first, Sym::Failed(_) | Sym::Text(_) | Sym::Written(_)) => {
                Self::message(&first).unwrap_or(first)
            }
            "__differ" => {
                let never = self.bank.boolean(false);
                self.require(s, never, Some("the values differ".into()), None);
                return Err(Halt::Done);
            }
            "__equal" => {
                let close = args.get(2).and_then(|close| self.lower(close));
                let close = matches!(close, Some(Value::Bool(true)));
                Sym::Bool(self.equal(&args[0], &args[1], close, 0)?)
            }
            "__plain" => {
                let all = args
                    .iter()
                    .map(|arg| self.parts(arg))
                    .collect::<Step<Vec<_>>>()?;
                self.boolean(all.iter().all(|(kind, _)| kind.is_empty()))
            }
            "__bare" => {
                let (kind, _) = self.parts(&first)?;
                let named = kind.strip_prefix('.').is_some_and(|k| !k.starts_with(TAG));
                self.boolean(!named)
            }
            "__holds" => {
                let Some(Value::Str(types)) = self.lower(&args[1]) else {
                    return stuck("internal error: the types are not known");
                };
                let held = self.holds(&first, &types)?;
                self.int(held)
            }
            "__of_type" => {
                let Some(Value::Str(types)) = self.lower(&args[1]) else {
                    return stuck("internal error: the types are not known");
                };
                let (kind, _) = self.parts(&first)?;
                let name = kind.strip_prefix('.').and_then(|k| k.split(TAG).next());
                self.boolean(name.is_some_and(|name| types.split('|').any(|t| t == name)))
            }
            "__type" => {
                let (kind, _) = self.parts(&first)?;
                let name = kind.strip_prefix('.').unwrap_or("");
                Sym::Conc(Value::Str(
                    name.split(TAG).next().unwrap_or("").to_owned().into(),
                ))
            }
            "__alike" => {
                let [(a, x), (b, y)] = [self.parts(&args[0])?, self.parts(&args[1])?];
                let names = x.iter().map(|p| &p.0).eq(y.iter().map(|p| &p.0));
                self.boolean(!a.is_empty() && a == b && names)
            }
            "__brackets" if matches!(first, Sym::Array(_) | Sym::Agg(_)) => {
                let (open, close) = match &first {
                    Sym::Agg(a) => match &a.kind {
                        AggKind::Map => ("{".to_owned(), "}"),
                        AggKind::Struct { label } => {
                            (format!("{}{{", plain(label.as_deref().unwrap_or(""))), "}")
                        }
                        AggKind::Sum { case, .. } => {
                            (format!("{}.{}{{", plain(case.name()), case.variant()), "}")
                        }
                    },
                    _ => ("[".to_owned(), "]"),
                };
                let text = |s: String| Value::Str(s.into());
                Sym::Conc(Value::Array(vec![text(open), text(close.into())].into()))
            }
            // Only a message is made of them.
            "__brackets" => Sym::Array(Rc::new(Array {
                storage: Storage::Any,
                items: vec![Sym::Opaque(SOME_TEXT.into()); 2],
            })),
            "__parts" => {
                let items: Vec<Sym> = self.parts(&first)?.1.into_iter().map(|p| p.1).collect();
                self.settle(Sym::Array(Rc::new(Array {
                    storage: Storage::Any,
                    items,
                })))
            }
            "__names" => {
                let names = self.parts(&first)?.1.into_iter();
                let names: Vec<Value> = names.filter_map(|p| p.0.map(Value::from)).collect();
                Sym::Conc(Value::Array(names.into()))
            }
            "__kind" if !matches!(first, Sym::Opaque(_)) => {
                let kind = match &first {
                    Sym::Int(_) => "i64",
                    Sym::Bool(_) => "bool",
                    Sym::Array(_) => "array",
                    Sym::Failed(_) => "error",
                    Sym::Agg(a) if a.kind.is_map() => "map",
                    Sym::Agg(a) if matches!(a.kind, AggKind::Struct { .. }) => "struct",
                    Sym::Agg(_) => "enum",
                    _ => return stuck("it asks for the kind of a value"),
                };
                Sym::Conc(Value::Str(kind.to_owned().into()))
            }
            // The type of a receiver, for a method that several types declare.
            "__is_a" if !matches!(first, Sym::Opaque(_)) && args.len() == 2 => {
                let owner = self.lower(&args[1]);
                let is = match (&first, owner) {
                    (Sym::Array(_), Some(Value::Str(owner))) => owner == "__Array",
                    (Sym::Agg(a), Some(Value::Str(owner))) => match &a.kind {
                        kind if kind.is_map() => owner == "__Map",
                        kind => kind.type_name() == Some(owner.as_str()),
                    },
                    _ => false,
                };
                self.boolean(is)
            }
            // A field of that name comes first.
            "__field_len"
                if let Some(own) = self.as_agg(&first).and_then(|a| match a.kind {
                    AggKind::Sum { .. } => None,
                    _ => a.fields.get("len").cloned(),
                }) =>
            {
                own
            }
            "__len" | "len" | "sys_arr_len" | "__field_len" if !matches!(first, Sym::Opaque(_)) => {
                let n = match &first {
                    Sym::Array(a) => a.items.len(),
                    Sym::Agg(a) if a.kind.is_map() => a.fields.len(),
                    _ => return stuck("the value has no length"),
                };
                self.int(n as i64)
            }
            "sys_arr_push" if args.len() > 1 && self.as_array(&first).is_some() => {
                let Some(mut a) = self.as_array(&first) else {
                    return stuck("internal error: not an array");
                };
                shallow_enough(&args[1])?;
                let item = self.stored(&mut a, args[1].clone())?;
                Rc::make_mut(&mut a).items.push(item);
                self.settle(Sym::Array(a))
            }
            "sys_arr_set" if args.len() > 2 && self.as_array(&first).is_some() => {
                let [_, idx, value, ..] = &args[..] else {
                    return stuck("internal error: too few arguments");
                };
                return self.index_set(s, first, idx.clone(), value.clone());
            }
            "sys_arr_pop" if matches!(first, Sym::Array(_)) => {
                let Some(mut a) = self.as_array(&first) else {
                    return stuck("internal error: not an array");
                };
                Rc::make_mut(&mut a).items.pop();
                self.settle(Sym::Array(a))
            }
            "sys_arr_truncate" if args.len() == 2 && self.as_array(&first).is_some() => {
                let n = self.index_of(&args[1])?;
                let why = "it shortens an array to a length that depends on an input";
                let mut out = Vec::new();
                for (mut side, n) in self.split(s, n, why)? {
                    let Some(mut a) = self.as_array(&first) else {
                        return stuck("internal error: not an array");
                    };
                    let n = usize::try_from(n).unwrap_or(0);
                    Rc::make_mut(&mut a).items.truncate(n);
                    side.stack.push(self.settle(Sym::Array(a)));
                    out.push(side);
                }
                return Self::instead(s, out);
            }
            "sys_map_has" | "sys_map_remove" if matches!(first, Sym::Agg(_)) => {
                let (Sym::Agg(a), Some(Some(Value::Str(key)))) =
                    (&first, args.get(1).map(|k| self.lower(k)))
                else {
                    return stuck("it looks for a key that depends on an input");
                };
                if bare == "sys_map_has" {
                    self.boolean(a.fields.contains_key(key.as_str()))
                } else {
                    let mut a = a.as_ref().clone();
                    a.fields.remove(key.as_str());
                    self.settle(Sym::Agg(Rc::new(a)))
                }
            }
            "sys_be32_get" if args.len() == 2 && self.as_array(&first).is_some() => {
                let at = self.index_of(&args[1])?;
                let (Some(a), Some(at)) = (self.as_array(&first), self.bank.as_const(at)) else {
                    return stuck("it reads bytes at a position that depends on an input");
                };
                let part = usize::try_from(at)
                    .ok()
                    .and_then(|at| a.items.get(at..at.checked_add(4)?));
                let mut word = self.bank.constant(0);
                for byte in part.unwrap_or_default() {
                    let byte = self.to_int(byte)?;
                    let [mask, eight] = [255, 8].map(|n| self.bank.constant(n));
                    let low = self.bank.bv_and(byte, mask);
                    let high = self.bank.shl(word, eight);
                    word = self.bank.bv_or(high, low);
                }
                Sym::Int(word)
            }
            "sys_bytes_new" if args.len() == 1 => {
                let n = self.to_int(&first)?;
                let why = "it allocates bytes whose number depends on an input";
                let zero = self.bank.constant(0);
                let mut out = Vec::new();
                for (mut side, n) in self.split(s, n, why)? {
                    let Some(n) = usize::try_from(n.max(0)).ok().filter(|n| *n <= MAX_SELECT)
                    else {
                        return stuck("it allocates more bytes than can be followed");
                    };
                    side.stack.push(self.raw(vec![zero; n]));
                    out.push(side);
                }
                return Self::instead(s, out);
            }
            "sys_arr_new" if args.len() == 2 => {
                let storage = match &args[1] {
                    Sym::Int(_) | Sym::Conc(Value::Int(_)) => Storage::Ints,
                    v if is_float(v) => Storage::Floats,
                    _ => Storage::Any,
                };
                let n = self.to_int(&first)?;
                let why = "it allocates an array whose size depends on an input";
                let mut out = Vec::new();
                for (mut side, n) in self.split(s, n, why)? {
                    let Some(n) = usize::try_from(n).ok().filter(|n| *n <= MAX_SELECT) else {
                        return stuck("it allocates an array that is too long to follow");
                    };
                    let items = vec![args[1].clone(); n];
                    let array = Sym::Array(Rc::new(Array { storage, items }));
                    side.stack.push(self.settle(array));
                    out.push(side);
                }
                return Self::instead(s, out);
            }
            // Only a message is made of it.
            "__written" if self.lower(&first).is_none() => match self.shown(&first, true) {
                Some(text) => self.text_from(text),
                None => Sym::Opaque(SOME_TEXT.into()),
            },
            "__slice" | "sys_bytes_slice"
                if args.len() == 3
                    && (bare == "sys_bytes_slice" || self.bytes_of(&first).is_some()) =>
            {
                let bounds = (self.index_of(&args[1])?, self.index_of(&args[2])?);
                let Some(bytes) = self.payload(&first)? else {
                    return stuck("it cuts something that is not bytes");
                };
                return self.cut(s, bytes.len(), bounds, |me, range| {
                    me.raw(bytes[range].to_vec())
                });
            }
            "__slice" if args.len() == 3 && self.as_array(&first).is_some() => {
                let bounds = (self.index_of(&args[1])?, self.index_of(&args[2])?);
                let Some(a) = self.as_array(&first) else {
                    return stuck("internal error: not an array");
                };
                return self.cut(s, a.items.len(), bounds, |me, range| {
                    me.settle(Sym::Array(Rc::new(Array {
                        storage: a.storage,
                        items: a.items[range].to_vec(),
                    })))
                });
            }
            "__slice" | "sys_byte_slice" if args.len() == 3 && Self::is_text(&first) => {
                let bounds = (self.index_of(&args[1])?, self.index_of(&args[2])?);
                let Some(text) = self.as_text(&first)? else {
                    return stuck("internal error: not a text");
                };
                if bare == "sys_byte_slice" && text.iter().any(|c| self.width(*c) > 1) {
                    // The byte at which each character begins, and the end.
                    let mut starts = vec![0];
                    for c in text.iter() {
                        starts.push(starts[starts.len() - 1] + self.width(*c));
                    }
                    let size = starts[text.len()];
                    return self.cut(s, size, bounds, |me, range| {
                        let at = |byte| starts.binary_search(&byte);
                        match (at(range.start), at(range.end)) {
                            (Ok(from), Ok(to)) => {
                                me.settle(Sym::Text(Rc::new(text[from..to].to_vec())))
                            }
                            // Part of a character is no text.
                            _ => me.settle(Sym::Text(Rc::default())),
                        }
                    });
                }
                return self.cut(s, text.len(), bounds, |me, range| {
                    me.settle(Sym::Text(Rc::new(text[range].to_vec())))
                });
            }
            _ => {
                let unknown = args.iter().find_map(|a| match a {
                    Sym::Opaque(what) => Some(opaque(what)),
                    _ => None,
                });
                match self.unknown_call(bare, &args)? {
                    Some(v) if unknown.is_none() => v,
                    _ => {
                        let why = || format!("`{raw}` is applied to an input");
                        return stuck(unknown.unwrap_or_else(why));
                    }
                }
            }
        };
        s.stack.push(v);
        Ok(Vec::new())
    }

    /// Where a search begins: at the start, unless it is told.
    fn start(&mut self, from: &[Sym]) -> Step<Term> {
        match from.first() {
            Some(from) => self.to_int(from),
            None => Ok(self.bank.constant(0)),
        }
    }

    /// Functions of texts, or `None` if this is not one of them. They follow `host_sys.rs`.
    fn call_text(&mut self, s: &State, bare: &str, args: &[Sym]) -> Step<Option<Sym>> {
        match (bare, args) {
            ("sys_chr", [code]) => {
                let code = self.to_int(code)?;
                return self.text_of(s, vec![code]).map(Some);
            }
            ("sys_str_push_ascii", [text, code]) => {
                let Some(text) = self.as_text(text)? else {
                    return Ok(None);
                };
                // One byte of the number, as a character.
                let (code, byte) = (self.to_int(code)?, self.bank.constant(255));
                let code = self.bank.bv_and(code, byte);
                let end = self.text_of(s, vec![code])?;
                let Some(end) = self.as_text(&end)? else {
                    return Ok(None);
                };
                let codes = text.iter().chain(end.iter()).copied().collect();
                return Ok(Some(self.settle(Sym::Text(Rc::new(codes)))));
            }
            ("sys_bytes_to_str", [bytes]) => {
                if let Some(bytes) = self.bytes_of(bytes) {
                    return self.text_of(s, bytes.to_vec()).map(Some);
                }
                let Some(array) = self.as_array(bytes) else {
                    return Ok(None);
                };
                let codes = array.items.iter().map(|i| match i {
                    Sym::Int(t) => Ok(*t),
                    _ => stuck("it makes a text from values that are not integers"),
                });
                let codes = codes.collect::<Step<Vec<_>>>()?;
                return self.text_of(s, codes).map(Some);
            }
            _ => {}
        }
        let known = matches!(
            bare,
            "len"
                | "cmp"
                | "display"
                | "to_str"
                | "__len"
                | "__kind"
                | "__field_len"
                | "sys_ord"
                | "sys_str_len"
                | "sys_str_find"
                | "sys_str_match_at"
                | "sys_str_to_bytes"
        );
        let of_bytes = bare.starts_with("sys_byte_") && bare != "sys_byte_slice";
        if !known && !of_bytes {
            return Ok(None);
        }
        if bare == "__kind" && args.first().is_some_and(Self::is_text) {
            return Ok(Some(Sym::Conc(Value::Str("str".to_owned().into()))));
        }
        if matches!(bare, "display" | "to_str") && matches!(args.first(), Some(Sym::Written(_))) {
            return Ok(args.first().cloned());
        }
        let mut texts = [None, None];
        for (text, arg) in texts.iter_mut().zip(args) {
            *text = self.as_text(arg)?;
        }
        let [Some(mut text), mut other] = texts else {
            return Ok(None);
        };
        // These work on the bytes.
        if bare.starts_with("sys_byte_")
            || matches!(bare, "sys_str_to_bytes" | "len" | "__len" | "__field_len")
        {
            text = Rc::new(self.bytes(&text));
            other = other.map(|t| Rc::new(self.bytes(&t)));
        }
        let v = match (bare, other, args) {
            ("display" | "to_str", ..) => args[0].clone(),
            ("__len" | "len" | "__field_len" | "sys_str_len" | "sys_byte_len", _, [_]) => {
                self.int(text.len() as i64)
            }
            ("cmp", _, [_, other, ..]) => {
                let Some(other) = self.as_text(other)? else {
                    return stuck("it orders a text and another kind of value");
                };
                let (less, same) = self.text_order(&text, &other);
                let [neg, zero, one] = [-1, 0, 1].map(|n| self.bank.constant(n));
                let rest = self.bank.ite(same, zero, one);
                Sym::Int(self.bank.ite(less, neg, rest))
            }
            ("sys_ord", _, [_]) => match text.first() {
                Some(c) => Sym::Int(*c),
                None => self.int(-1),
            },
            ("sys_str_to_bytes", _, [_]) => Sym::Array(Rc::new(Array {
                storage: Storage::Ints,
                items: text.iter().map(|c| Sym::Int(*c)).collect(),
            })),
            ("sys_byte_at", _, [_, at]) => {
                let at = self.to_int(at)?;
                let mut byte = self.bank.constant(-1);
                for (k, c) in text.iter().enumerate() {
                    let k = self.bank.constant(k as i64);
                    let here = self.bank.eq(at, k);
                    byte = self.bank.ite(here, *c, byte);
                }
                Sym::Int(byte)
            }
            ("sys_str_find", Some(needle), [_, _, from @ ..]) => {
                let from = self.start(from)?;
                Sym::Int(if needle.is_empty() {
                    from
                } else {
                    self.find(&text, &needle, from)
                })
            }
            ("sys_byte_find", Some(needle), [_, _, from @ ..]) => {
                let from = self.start(from)?;
                if needle.is_empty() {
                    self.int(-1)
                } else {
                    Sym::Int(self.find(&text, &needle, from))
                }
            }
            ("sys_byte_find_limit", Some(needle), [_, _, from, limit]) => {
                let (from, limit) = (self.to_int(from)?, self.to_int(limit)?);
                if needle.is_empty() {
                    self.int(-1)
                } else {
                    let at = self.find(&text, &needle, from);
                    let size = self.bank.constant(needle.len() as i64);
                    let end = self.bank.add(at, size);
                    // The first one may end too late only if all others do.
                    let fits = self.bank.sle(end, limit);
                    let none = self.bank.constant(-1);
                    Sym::Int(self.bank.ite(fits, at, none))
                }
            }
            ("sys_byte_eq_range", _, [_, lo, hi, t]) => {
                let Some(t) = self.as_text(t)? else {
                    return Ok(None);
                };
                let t = self.bytes(&t);
                let (lo, hi) = (self.to_int(lo)?, self.to_int(hi)?);
                let size = self.bank.constant(t.len() as i64);
                let end = self.bank.add(lo, size);
                let long = self.bank.eq(end, hi);
                // An empty range needs a place in the text too.
                let mut any = self.bank.boolean(false);
                for at in 0..(text.len() + 1).saturating_sub(t.len()) {
                    let here = self.stands_at(&text, &t, at);
                    let at = self.bank.constant(at as i64);
                    let there = self.bank.eq(lo, at);
                    let hit = self.bank.and(here, there);
                    any = self.bank.or(any, hit);
                }
                Sym::Bool(self.bank.and(any, long))
            }
            ("sys_str_match_at" | "sys_byte_match_at", Some(needle), [_, _, at]) => {
                let at = self.to_int(at)?;
                Sym::Bool(self.matches_at(&text, &needle, at))
            }
            _ => return Ok(None),
        };
        Ok(Some(self.settle(v)))
    }

    /// Call a real host function whose arguments are all known.
    fn pure_host(&mut self, raw: &str, bare: &str, values: Vec<Value>) -> Step<Value> {
        if !is_pure_host_fn(bare) && !is_computation(bare) {
            return stuck(format!("it calls the host function `{raw}`"));
        }
        if is_array_fn(bare) {
            return match array_fn(bare, values) {
                Ok(v) => Ok(v),
                Err(VmError::Runtime(m) | VmError::Panic(m)) => stuck(m),
                Err(_) => stuck("internal error: an array operation failed"),
            };
        }
        match self
            .program
            .host
            .and_then(|h| h.call(raw, &values).or_else(|| h.call(bare, &values)))
        {
            Some(v) => Ok(v),
            None => stuck(format!("host function `{raw}` is not available")),
        }
    }
}

/// Bytes or elements.
fn parts(value: &Sym) -> usize {
    match value {
        Sym::Conc(Value::Str(text)) => text.len(),
        Sym::Conc(Value::Bytes(bytes)) => bytes.len(),
        Sym::Conc(Value::Array(items)) => items.len(),
        Sym::Conc(Value::ArrayI64(items)) => items.len(),
        Sym::Conc(Value::ArrayF64(items)) => items.len(),
        Sym::Conc(range @ Value::Range { .. }) => crate::traits::list_len(range),
        Sym::Text(chars) => chars.len(),
        Sym::Bytes(bytes) => bytes.len(),
        Sym::Array(array) => array.items.len(),
        _ => 0,
    }
}

/// Not a value that lies too deep in others already.
fn shallow_enough(value: &Sym) -> Step<()> {
    fn within(value: &Sym, left: usize) -> bool {
        match value {
            Sym::Array(_) | Sym::Agg(_) | Sym::Closure(..) if left == 0 => false,
            Sym::Array(a) => a.items.iter().all(|v| within(v, left - 1)),
            Sym::Agg(a) => a.fields.values().all(|v| within(v, left - 1)),
            Sym::Closure(_, env) => env.iter().all(|v| within(v, left - 1)),
            _ => true,
        }
    }
    match within(value, MOST_NESTED) {
        true => Ok(()),
        false => stuck("it nests values too deeply to follow"),
    }
}

/// More host functions whose result depends on nothing but their arguments, for arguments that
/// are known.
pub(crate) fn is_computation(name: &str) -> bool {
    matches!(
        name,
        "sys_abs"
            | "sys_trunc"
            | "sys_round"
            | "sys_fmod"
            | "sys_hypot"
            | "sys_pow"
            | "sys_exp"
            | "sys_ln"
            | "sys_log2"
            | "sys_log10"
            | "sys_sin"
            | "sys_cos"
            | "sys_tan"
            | "sys_atan2"
            | "sys_parse_float"
            | "sys_blake2b"
            | "sys_blake3"
            | "sys_sha1_base64"
            | "sys_sha256_bytes"
            | "sys_sha256_range"
            | "sys_sha3_256"
            | "sys_sha3_512"
            | "sys_shake128"
            | "sys_shake256"
            | "sys_sinh"
            | "sys_cosh"
            | "sys_tanh"
            | "sys_asin"
            | "sys_acos"
            | "sys_atan"
            | "sys_cbrt"
            | "sys_crc32_bytes_range"
            | "sys_io_bytes_to_array"
            | "sys_io_array_to_bytes"
            | "sys_bytes_mask"
            | "sys_blake2s"
            | "sys_sha2_hex_of"
            | "sys_hmac_sha256_hex_prefix_eq_range"
            | "sys_hmac_sha256_bytes"
            | "sys_db_url"
            | "sys_has"
            | "sys_text_or_bytes"
            | "sys_clickhouse_params"
            | "sys_sign_public"
            | "sys_sign_ok"
            | "sys_mlkem768_decaps"
            | "sys_hybrid_kem_decaps"
            | "sys_mldsa65_verify"
            | "sys_hbs_sign"
            | "sys_hbs_verify"
            | "sys_argon2id"
            | "sys_keccak256"
            | "sys_kdf_sha3"
            | "sys_pbkdf2_hmac_sha256"
            | "sys_bcrypt_verify"
            | "sys_argon2id_verify"
            | "sys_ed25519_public"
            | "sys_ed25519_sign"
            | "sys_ed25519_verify"
            | "sys_aead_decrypt"
            | "sys_aead_encrypt"
            | "sys_http_dechunk"
            | "sys_json_body"
            | "sys_json_value"
            | "sys_tui_plain"
            | "sys_tui_diff"
            | "sys_str_push_ascii"
            | "sys_str_push_i64"
    )
}

fn opaque(what: &str) -> String {
    format!("it depends on {what}, which has no bitvector encoding")
}

/// The same value in every observable way. Unlike the language's `==`, this
/// tells `-0.0` from `0.0` and does not round.
fn identical(a: &Value, b: &Value) -> bool {
    let maps = |x: &Fields, y: &Fields| {
        x.len() == y.len()
            && x.iter()
                .all(|(k, v)| y.get(k).is_some_and(|w| identical(v, w)))
    };
    match (a, b) {
        (Value::Null, Value::Null) | (Value::Optional(None), Value::Optional(None)) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Int(x), Value::Int(y)) | (Value::Duration(x), Value::Duration(y)) => x == y,
        (Value::Float(x), Value::Float(y)) => x.to_bits() == y.to_bits(),
        (Value::Str(x), Value::Str(y)) => x == y,
        (Value::Error(x), Value::Error(y)) => x == y,
        (Value::Bytes(x), Value::Bytes(y)) => x == y,
        (Value::Range { start: a, end: b }, Value::Range { start: c, end: d }) => (a, b) == (c, d),
        (Value::Optional(Some(x)), Value::Optional(Some(y))) => identical(x, y),
        (Value::Array(x), Value::Array(y)) => {
            crate::list::List::ptr_eq(x, y)
                || (x.len() == y.len() && x.iter().zip(y.iter()).all(|(p, q)| identical(p, q)))
        }
        (Value::ArrayI64(x), Value::ArrayI64(y)) => x == y,
        (Value::ArrayF64(x), Value::ArrayF64(y)) => {
            x.len() == y.len()
                && x.iter()
                    .zip(y.iter())
                    .all(|(p, q)| p.to_bits() == q.to_bits())
        }
        (Value::Map(x), Value::Map(y)) => maps(x, y),
        (
            Value::Struct {
                label: l,
                fields: x,
            },
            Value::Struct {
                label: k,
                fields: y,
            },
        ) => l == k && maps(x, y),
        (
            Value::Sum {
                tag: t,
                case: c,
                fields: x,
            },
            Value::Sum {
                tag: u,
                case: d,
                fields: y,
            },
        ) => t == u && c == d && maps(x, y),
        (Value::Func(x), Value::Func(y)) => x == y,
        _ => false,
    }
}
