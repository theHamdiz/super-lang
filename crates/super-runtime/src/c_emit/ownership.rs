//! Where a container needs to be marked as shared.
//!
//! Every write in the bytecode is functional: `xs[i] = v` loads `xs`, makes the updated array and
//! stores it back. The C code updates the array in place instead, which is only right while no
//! other holder can still see the old value. This pass follows every container from the ops that
//! load it to the ops that change it or keep it, and when another live holder exists it picks the
//! op that created the second reference. That op marks the object as shared, and the next write
//! through any holder copies it first.

use super::flow::Flow;
use crate::bytecode::{CTag, Chunk, Op};
use crate::value::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use super_core::{Interner, SymId};

/// Marks for one body.
#[derive(Default, Debug)]
pub(super) struct Marks {
    /// Ops whose result another holder keeps.
    pub share: BTreeSet<usize>,
    /// By-value parameters this body changes or keeps while the caller still holds them.
    pub share_params: BTreeSet<u16>,
    /// Field and element loads whose result is changed or kept: shared when the parent is.
    pub inherit: BTreeSet<usize>,
    /// Ops that push an array element which is still needed after its place changes. Typed code
    /// otherwise works on `p[i]` itself; here it takes a copy.
    pub detach: BTreeSet<usize>,
}

/// Facts about whole functions, by function index.
pub(super) struct Summary {
    reads: Vec<HashSet<SymId>>,
    writes: Vec<HashSet<SymId>>,
    /// Functions that `CallValue` can reach.
    values: Vec<usize>,
    /// `@` parameters: the callee owns the argument and hands it back.
    owned: Vec<HashSet<u16>>,
    /// By-value parameters that the callee changes or keeps. The caller gives up its reference,
    /// and shares the object first when it still needs it.
    moved: Vec<HashSet<u16>>,
    /// What the result of a call may still refer to.
    results: Vec<Escape>,
    /// Functions that only pass their parameters on to a host function (`arr_push`).
    forwards: HashMap<usize, SymId>,
}

/// The host function that `fi` consists of a call to, with the same arguments.
pub(super) fn forwarded(chunk: &Chunk, fi: usize) -> Option<SymId> {
    let f = chunk.functions.get(fi)?;
    if f.mut_params.contains(&true) || is_scalar_tag(Some(&f.ret_tag)) {
        return None;
    }
    let arity = f.arity as usize;
    let body = chunk
        .ops
        .get(f.entry as usize..f.entry as usize + arity + 2)?;
    let (loads, call) = body.split_at(arity);
    let in_order = |(i, op): (usize, &Op)| matches!(op, Op::LoadLocal(s) if *s as usize == i);
    match call {
        [Op::CallHost(sym, n), Op::Return]
            if *n as usize == arity && loads.iter().enumerate().all(in_order) =>
        {
            Some(*sym)
        }
        _ => None,
    }
}

/// What a function result can refer to. `true`: it can be that very object, not only a part of it
/// or something around a part.
#[derive(Clone, Default, PartialEq, Eq)]
struct Escape {
    /// By-value arguments.
    params: BTreeMap<u16, bool>,
    globals: BTreeMap<SymId, bool>,
    /// `@` arguments, as they are handed back.
    outs: BTreeMap<u16, bool>,
}

fn note<K: Ord>(into: &mut BTreeMap<K, bool>, key: K, whole: bool) {
    *into.entry(key).or_default() |= whole;
}

impl Escape {
    fn extend(&mut self, other: &Self) {
        other
            .params
            .iter()
            .for_each(|(k, w)| note(&mut self.params, *k, *w));
        other
            .globals
            .iter()
            .for_each(|(k, w)| note(&mut self.globals, *k, *w));
        other
            .outs
            .iter()
            .for_each(|(k, w)| note(&mut self.outs, *k, *w));
    }
}

impl Summary {
    pub fn new(chunk: &Chunk, flows: &HashMap<usize, Flow>) -> Self {
        let n = chunk.functions.len();
        let mut owned: Vec<HashSet<u16>> = chunk
            .functions
            .iter()
            .map(|f| {
                let muts = f.mut_params.iter().enumerate();
                muts.filter(|(_, m)| **m).map(|(i, _)| i as u16).collect()
            })
            .collect();
        for op in &chunk.ops {
            if let Op::CallMut(f, _, wb) = op
                && let Some(list) = chunk.mut_writebacks.get(*wb as usize)
                && let Some(set) = owned.get_mut(*f as usize)
            {
                set.extend(list.iter().map(|(_, param)| *param));
            }
        }
        let values: BTreeSet<usize> = chunk
            .ops
            .iter()
            .filter_map(|op| match op {
                Op::MakeFn(f) | Op::MakeClosure(f, _) => Some(*f as usize),
                _ => None,
            })
            .filter(|f| *f < n)
            .collect();
        let mut summary = Self {
            reads: vec![HashSet::new(); n],
            writes: vec![HashSet::new(); n],
            values: values.into_iter().collect(),
            owned,
            moved: vec![HashSet::new(); n],
            results: vec![Escape::default(); n],
            forwards: (0..n)
                .filter_map(|f| Some((f, forwarded(chunk, f)?)))
                .collect(),
        };
        let mut calls = vec![BTreeSet::new(); n];
        for (fi, flow) in flows {
            for pc in flow.ops.keys() {
                match &chunk.ops[*pc] {
                    Op::LoadGlobal(g) => {
                        summary.reads[*fi].insert(*g);
                    }
                    Op::StoreGlobal(g) => {
                        summary.writes[*fi].insert(*g);
                    }
                    op => calls[*fi].extend(summary.callees(op)),
                }
            }
        }
        loop {
            let mut changed = false;
            for (fi, callees) in calls.iter().enumerate() {
                for callee in callees {
                    if *callee == fi || *callee >= n {
                        continue;
                    }
                    let (r, w) = (
                        summary.reads[*callee].clone(),
                        summary.writes[*callee].clone(),
                    );
                    let before = summary.reads[fi].len() + summary.writes[fi].len();
                    summary.reads[fi].extend(r);
                    summary.writes[fi].extend(w);
                    changed |= summary.reads[fi].len() + summary.writes[fi].len() != before;
                }
            }
            if !changed {
                return summary;
            }
        }
    }

    /// Find what function results refer to. Bodies are looked at until nothing changes.
    /// Returns the functions with a new answer.
    fn trace_results(
        &mut self,
        code: &Code<'_>,
        callers: &HashMap<usize, BTreeSet<usize>>,
        from: impl Iterator<Item = usize>,
    ) -> BTreeSet<usize> {
        let has_parts = |fi: &usize| !is_scalar_tag(Some(&code.chunk.functions[*fi].ret_tag));
        let mut todo: BTreeSet<usize> = from.filter(has_parts).collect();
        let mut changed = BTreeSet::new();
        while let Some(fi) = todo.pop_first() {
            let mut pass = Pass::new(code, &code.flows[&fi], self, Some(fi));
            pass.liveness();
            let found = pass.result_escape();
            if found != self.results[fi] {
                self.results[fi] = found;
                changed.insert(fi);
                let callers = callers.get(&fi).into_iter().flatten().copied();
                todo.extend(callers.filter(has_parts));
            }
        }
        changed
    }

    fn result_of(&self, callees: &[usize]) -> Escape {
        let mut out = Escape::default();
        for f in callees {
            if let Some(e) = self.results.get(*f) {
                out.extend(e);
            }
        }
        out
    }

    pub fn callees(&self, op: &Op) -> Vec<usize> {
        match op {
            Op::Call(f, _) | Op::CallMut(f, _, _) | Op::Spawn(f) => vec![*f as usize],
            Op::CallValue(_) => self.values.clone(),
            _ => Vec::new(),
        }
    }

    fn touched<'a>(sets: &'a [HashSet<SymId>], callees: &[usize]) -> Vec<&'a SymId> {
        let sets = callees.iter().filter_map(|f| sets.get(*f));
        sets.flatten().collect()
    }

    /// Functions that run an op with `is_source`, or call one that does.
    pub fn reaching(
        &self,
        chunk: &Chunk,
        flows: &HashMap<usize, Flow>,
        is_source: impl Fn(&Op) -> bool,
    ) -> HashSet<usize> {
        let mut found: HashSet<usize> = HashSet::new();
        loop {
            let before = found.len();
            for (fi, flow) in flows {
                let mut ops = flow.ops.keys().map(|pc| &chunk.ops[*pc]);
                if ops.any(|op| {
                    is_source(op) || self.callees(op).iter().any(|callee| found.contains(callee))
                }) {
                    found.insert(*fi);
                }
            }
            if found.len() == before {
                return found;
            }
        }
    }

    pub fn call_touches(&self, op: &Op, g: SymId) -> bool {
        let callees = self.callees(op);
        callees.iter().any(|f| {
            self.reads.get(*f).is_some_and(|s| s.contains(&g))
                || self.writes.get(*f).is_some_and(|s| s.contains(&g))
        })
    }

    /// The host call that the op amounts to.
    pub fn host_op(&self, op: &Op) -> Option<(SymId, u8)> {
        match op {
            Op::CallHost(sym, n) => Some((*sym, *n)),
            Op::Call(f, n) => Some((*self.forwards.get(&(*f as usize))?, *n)),
            _ => None,
        }
    }

    pub fn is_owned(&self, f: usize, param: u16) -> bool {
        self.owned.get(f).is_some_and(|set| set.contains(&param))
    }

    pub fn gives_back(&self, f: usize, param: u16) -> bool {
        let result = self.results.get(f);
        result.is_some_and(|result| result.params.contains_key(&param))
    }

    pub fn is_moved(&self, f: usize, param: u16) -> bool {
        self.moved.get(f).is_some_and(|set| set.contains(&param))
    }

    /// The callee may change the argument in place, or keep it.
    fn takes(&self, f: usize, param: u16) -> bool {
        self.is_owned(f, param) || self.is_moved(f, param)
    }
}

/// Something that can hold a container.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Base {
    Slot(u16),
    Global(SymId),
    /// The caller's reference to a by-value argument.
    Param(u16),
    /// An object made by the op at this pc (`1..` are written-back arguments).
    Made(u32, u16),
    /// The object the op at this pc last changed. It keeps its other origins, so this one only
    /// tells which op the value came out of.
    Changed(u32),
    /// What the variable held before its last assignment.
    PastSlot(u16),
    PastGlobal(SymId),
    /// What the op at this pc made the last time.
    PastMade(u32, u16),
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Origin {
    base: Base,
    /// The object is somewhere inside `base` instead of being `base` itself.
    child: bool,
    /// Ops that created this second reference.
    via: Vec<u32>,
    /// On some path no op did: the value came straight from `base`. Then the ops that pushed the
    /// value (`Val::toks`) are the ones that can part it from `base`.
    direct: bool,
    /// The expression that is being worked out loaded it from `base`, on every path. Otherwise a
    /// variable got it from there earlier.
    near: bool,
    /// Ops that loaded the part out of its container; empty when unknown.
    at: Vec<u32>,
}

impl Origin {
    fn whole(base: Base) -> Self {
        Self {
            base,
            child: false,
            via: Vec::new(),
            direct: true,
            near: false,
            at: Vec::new(),
        }
    }

    /// Every op that has to copy so that a value pushed by `toks` is apart from `base`.
    fn refs(&self, toks: &[u32]) -> Vec<u32> {
        let mut refs = self.via.clone();
        if self.direct {
            merge_sorted(&mut refs, toks);
        }
        refs
    }
}

/// What is known about one operand, iterator or local slot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Val {
    /// Never a container.
    scalar: bool,
    /// Ops that pushed it.
    toks: Vec<u32>,
    origins: Vec<Origin>,
    /// Element loads (`IndexGet`, `PushIt`) whose element this can still be. Typed code works on it
    /// in its array, also when it changes.
    place: Vec<u32>,
}

type Ref = Rc<Val>;

impl Val {
    fn scalar(pc: usize) -> Ref {
        Rc::new(Self {
            scalar: true,
            toks: vec![pc as u32],
            ..Self::default()
        })
    }

    fn made(pc: usize, part: u16) -> Ref {
        Rc::new(Self {
            scalar: false,
            toks: vec![pc as u32],
            origins: vec![Origin::whole(Base::Made(pc as u32, part))],
            place: Vec::new(),
        })
    }

    /// This object after the op at `pc` changed it in place.
    fn updated(&self, pc: usize) -> Ref {
        let mut out = Self {
            scalar: false,
            toks: vec![pc as u32],
            ..self.held()
        };
        out.origins.retain(|o| !matches!(o.base, Base::Changed(_)));
        let base = if out.origins.is_empty() {
            Base::Made(pc as u32, 0)
        } else {
            Base::Changed(pc as u32)
        };
        merge_origin(&mut out.origins, &Origin::whole(base));
        Rc::new(out)
    }

    /// `base` stands for another object from now on.
    fn rename(&mut self, base: Base, past: Base) {
        for mut origin in std::mem::take(&mut self.origins) {
            if origin.base == base {
                origin.base = past;
            }
            merge_origin(&mut self.origins, &origin);
        }
    }

    fn with_tok(&self, pc: usize) -> Ref {
        Rc::new(Self {
            toks: vec![pc as u32],
            ..self.clone()
        })
    }

    /// Both references exist from now on: name the op behind the direct ones.
    fn held(&self) -> Self {
        let mut out = self.clone();
        for origin in &mut out.origins {
            origin.via = origin.refs(&self.toks);
            origin.direct = false;
        }
        out
    }

    /// An element or field of this value, loaded by `pc`.
    fn child(&self, pc: usize) -> Ref {
        let mut origins: Vec<Origin> = Vec::new();
        for origin in &self.origins {
            merge_origin(
                &mut origins,
                &Origin {
                    base: origin.base,
                    child: true,
                    via: origin.refs(&[pc as u32]),
                    direct: false,
                    near: origin.near,
                    at: vec![pc as u32],
                },
            );
        }
        Rc::new(Self {
            scalar: self.scalar,
            toks: vec![pc as u32],
            origins,
            place: Vec::new(),
        })
    }

    fn join(&self, other: &Self) -> Self {
        let mut out = self.clone();
        // An empty slot joins with anything.
        out.scalar = match (self.is_empty(), other.is_empty()) {
            (true, _) => other.scalar,
            (_, true) => self.scalar,
            _ => self.scalar && other.scalar,
        };
        merge_sorted(&mut out.toks, &other.toks);
        merge_sorted(&mut out.place, &other.place);
        for origin in &other.origins {
            merge_origin(&mut out.origins, origin);
        }
        out
    }

    fn is_empty(&self) -> bool {
        self.toks.is_empty() && self.origins.is_empty()
    }
}

fn merge_sorted(into: &mut Vec<u32>, from: &[u32]) {
    for x in from {
        if let Err(at) = into.binary_search(x) {
            into.insert(at, *x);
        }
    }
}

fn merge_origin(into: &mut Vec<Origin>, new: &Origin) {
    let key = |o: &Origin| (o.base, o.child);
    match into.binary_search_by_key(&key(new), key) {
        Ok(i) => {
            merge_sorted(&mut into[i].via, &new.via);
            into[i].direct |= new.direct;
            into[i].near &= new.near;
            if new.at.is_empty() {
                into[i].at.clear();
            } else if !into[i].at.is_empty() {
                merge_sorted(&mut into[i].at, &new.at);
            }
        }
        Err(at) => into.insert(at, new.clone()),
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
struct State {
    stack: Vec<Ref>,
    iters: Vec<Ref>,
    slots: Vec<Ref>,
}

impl State {
    fn rename(&mut self, base: Base, past: Base) {
        let all = self.stack.iter_mut().chain(&mut self.iters);
        for v in all.chain(&mut self.slots) {
            if v.origins.iter().any(|o| o.base == base) {
                Rc::make_mut(v).rename(base, past);
            }
        }
    }

    /// The op at `pc` makes new objects; those it made before are other ones.
    fn begin(&mut self, pc: usize) {
        let made = |b: Base| matches!(b, Base::Made(at, _) if at as usize == pc);
        let all = self.stack.iter().chain(&self.iters).chain(&self.slots);
        let old: BTreeSet<Base> = all
            .flat_map(|v| v.origins.iter().map(|o| o.base))
            .filter(|b| made(*b))
            .collect();
        for base in old {
            if let Base::Made(at, part) = base {
                self.rename(base, Base::PastMade(at, part));
            }
        }
    }

    fn assign_global(&mut self, g: SymId, v: &Val) {
        let here = Base::Global(g);
        if !v.origins.iter().any(|o| o.base == here && !o.child) {
            self.rename(here, Base::PastGlobal(g));
        }
    }

    /// The global may refer to another object from now on.
    fn unsettle(&mut self, g: SymId) {
        let all = self.stack.iter_mut().chain(&mut self.iters);
        for v in all.chain(&mut self.slots) {
            let old = v.origins.iter().find(|o| o.base == Base::Global(g));
            if let Some(old) = old.cloned() {
                let base = Base::PastGlobal(g);
                merge_origin(&mut Rc::make_mut(v).origins, &Origin { base, ..old });
            }
        }
    }

    fn assign(&mut self, slot: u16, v: &Val) {
        let mut v = v.held();
        for origin in &mut v.origins {
            origin.near = false;
        }
        let here = Base::Slot(slot);
        if v.origins.iter().any(|o| o.base == here && !o.child) {
            v.origins.retain(|o| o.base != here || o.child);
        } else {
            self.rename(here, Base::PastSlot(slot));
            v.rename(here, Base::PastSlot(slot));
        }
        self.slots[slot as usize] = Rc::new(v);
    }
}

/// How an op uses one operand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Use {
    Read,
    /// Changed in place, one level deep.
    Change,
    /// Changed at any depth, or kept by another object.
    Keep,
}

fn host_use(name: &str, operand: usize) -> Use {
    let name = crate::traits::bare_name(name);
    match (name, operand) {
        (
            "sys_arr_set"
            | "sys_arr_push"
            | "sys_arr_pop"
            | "sys_arr_truncate"
            | "sys_map_remove"
            | "sys_arr_memset"
            | "sys_be32_put"
            | "sys_i64_merge"
            | "sys_i64_gather"
            | "sys_i64_gather_dense"
            | "sys_f64_gather"
            | "sys_f64_gather_dense",
            0,
        ) => Use::Change,
        ("sys_arr_push", 1) | ("sys_arr_set", 2) | ("sys_arr_new", 1) | ("sys_req_promote", 0) => {
            Use::Keep
        }
        (
            "__is_err" | "__err_text" | "__len" | "__field_len" | "__to_int" | "__to_float" | "len"
            | "__abs" | "abs" | "display" | "to_str" | "debug" | "hash" | "eq" | "cmp" | "round"
            | "__is_a" | "__no_method" | "__group" | "__slice" | "clone" | "__plain" | "__bare"
            | "__holds" | "__of_type" | "__type" | "__alike" | "__parts" | "__names" | "__brackets"
            | "__written" | "__equal" | "__order" | "__differ" | "__uncaught" | "__fits"
            | "__held_in",
            _,
        ) => Use::Read,
        (name, _) if name.starts_with("sys_") => Use::Read,
        _ => Use::Keep,
    }
}

fn is_scalar_tag(tag: Option<&CTag>) -> bool {
    matches!(tag, Some(CTag::I64 | CTag::F64 | CTag::Bool | CTag::Str))
}

#[derive(Clone, PartialEq, Eq)]
struct Bits(Vec<u64>);

impl Bits {
    fn new(n: usize) -> Self {
        Self(vec![0; n.div_ceil(64)])
    }
    fn set(&mut self, i: usize) {
        self.0[i / 64] |= 1 << (i % 64);
    }
    fn clear(&mut self, i: usize) {
        self.0[i / 64] &= !(1 << (i % 64));
    }
    fn has(&self, i: usize) -> bool {
        self.0[i / 64] >> (i % 64) & 1 == 1
    }
    fn union(&mut self, other: &Self) -> bool {
        let mut changed = false;
        for (a, b) in self.0.iter_mut().zip(&other.0) {
            changed |= *a | *b != *a;
            *a |= *b;
        }
        changed
    }
}

enum PathStep {
    Field(SymId),
    Index(u32),
}

/// What typed code knows about values: these never hold an array.
#[derive(Default)]
pub(super) struct Flat {
    /// Ops that push such a value.
    pub ops: HashSet<usize>,
    /// Those of them that push a struct.
    pub structs: HashSet<usize>,
    pub params: HashSet<(usize, u16)>,
    /// Ops and arguments that are known to be something else.
    pub other_ops: HashSet<usize>,
    pub other_params: HashSet<(usize, u16)>,
}

impl Flat {
    /// Whether something that is assumed in `before` does not hold.
    pub fn breaks(&self, before: &Self) -> bool {
        let known = self.structs.intersection(&before.ops);
        !self.other_ops.is_disjoint(&before.ops)
            || !self.other_params.is_disjoint(&before.params)
            || known.into_iter().any(|pc| !before.structs.contains(pc))
    }
}

pub(super) struct Code<'a> {
    pub chunk: &'a Chunk,
    pub interner: &'a Interner,
    pub flows: &'a HashMap<usize, Flow>,
    pub top: &'a Flow,
    /// Set for typed code, which copies where boxed code marks an object as shared.
    pub flat: Option<&'a Flat>,
}

/// Marks for every function and for top-level code.
pub(super) fn solve(code: &Code<'_>) -> (Summary, HashMap<usize, Marks>, Marks) {
    let mut summary = Summary::new(code.chunk, code.flows);
    let mut callers: HashMap<usize, BTreeSet<usize>> = HashMap::new();
    let mut spawned = HashSet::new();
    let ops = code.flows.iter().map(|(fi, flow)| (Some(*fi), flow));
    for (fi, flow) in ops.chain([(None, code.top)]) {
        for pc in flow.ops.keys() {
            let op = &code.chunk.ops[*pc];
            if let Op::Spawn(f) = op {
                spawned.insert(*f as usize);
            }
            for callee in summary.callees(op) {
                callers.entry(callee).or_default().extend(fi);
            }
        }
    }
    let mut marks: HashMap<usize, Marks> = HashMap::new();
    let mut todo: BTreeSet<usize> = code.flows.keys().copied().collect();
    summary.trace_results(code, &callers, todo.iter().copied());
    while !todo.is_empty() {
        let mut taken = BTreeSet::new();
        for fi in &todo {
            let mut found = analyze(code, &code.flows[fi], &summary, Some(*fi));
            if !spawned.contains(fi) && !found.share_params.is_empty() {
                summary.moved[*fi].extend(&found.share_params);
                found.share_params.clear();
                taken.insert(*fi);
            }
            marks.insert(*fi, found);
        }
        let new_results = summary.trace_results(code, &callers, taken.iter().copied());
        let changed: BTreeSet<usize> = taken.union(&new_results).copied().collect();
        todo = taken;
        for f in &changed {
            todo.extend(callers.get(f).into_iter().flatten());
        }
    }
    let top = analyze(code, code.top, &summary, None);
    (summary, marks, top)
}

struct Pass<'a> {
    chunk: &'a Chunk,
    interner: &'a Interner,
    flow: &'a Flow,
    summary: &'a Summary,
    flat: Option<&'a Flat>,
    /// Function index; `None` for top-level code.
    func: Option<usize>,
    slots: usize,
    globals: BTreeMap<SymId, usize>,
    /// Variables read later, after the op.
    live_out: HashMap<usize, Bits>,
    operands: HashMap<usize, Vec<Ref>>,
    /// Uses of the result of each op: `(consumer, operand index)`.
    consumers: HashMap<u32, Vec<(usize, usize)>>,
    marks: Marks,
    /// Parts of by-value parameters that are changed or kept: `(parameter, ops that load it)`.
    param_parts: Vec<(u16, Vec<u32>)>,
}

fn analyze(code: &Code<'_>, flow: &Flow, summary: &Summary, func: Option<usize>) -> Marks {
    let mut pass = Pass::new(code, flow, summary, func);
    pass.liveness();
    let states = pass.flow_states();
    pass.index_operands(&states);
    for (pc, state) in &states {
        pass.check(*pc, state);
    }
    pass.settle_parts();
    pass.inherit();
    pass.marks
}

impl<'a> Pass<'a> {
    fn new(code: &Code<'a>, flow: &'a Flow, summary: &'a Summary, func: Option<usize>) -> Self {
        let chunk = code.chunk;
        let mut slots = func.map_or(0, |f| {
            let f = &chunk.functions[f];
            (f.local_count as usize).max(f.arity as usize)
        });
        let mut globals = BTreeMap::new();
        for pc in flow.ops.keys() {
            let mut slot = |s: u16| slots = slots.max(s as usize + 1);
            let kept = summary.result_of(&summary.callees(&chunk.ops[*pc]));
            for g in kept.globals.into_keys() {
                let next = globals.len();
                globals.entry(g).or_insert(next);
            }
            match &chunk.ops[*pc] {
                Op::LoadLocal(s) | Op::StoreLocal(s) => slot(*s),
                Op::Move(a, b) => {
                    slot(*a);
                    slot(*b);
                }
                Op::LoopStep { counter, limit, .. } => {
                    slot(*counter);
                    slot(*limit);
                }
                Op::CallMut(_, _, wb) => {
                    for (s, _) in chunk.mut_writebacks.get(*wb as usize).into_iter().flatten() {
                        slot(*s);
                    }
                }
                Op::LoadGlobal(g) | Op::StoreGlobal(g) => {
                    let next = globals.len();
                    globals.entry(*g).or_insert(next);
                }
                _ => {}
            }
        }
        Self {
            chunk,
            interner: code.interner,
            flow,
            summary,
            flat: code.flat,
            func,
            slots,
            globals,
            live_out: HashMap::new(),
            operands: HashMap::new(),
            consumers: HashMap::new(),
            marks: Marks::default(),
            param_parts: Vec::new(),
        }
    }
}

impl Pass<'_> {
    /// The op at `pc`, seen through functions that forward to a host function.
    fn op(&self, pc: usize) -> Op {
        let op = &self.chunk.ops[pc];
        let host = self.summary.host_op(op);
        host.map_or_else(|| op.clone(), |(sym, n)| Op::CallHost(sym, n))
    }

    fn writebacks(&self, op: &Op) -> &[(u16, u16)] {
        match op {
            Op::CallMut(_, _, wb) => {
                let list = self.chunk.mut_writebacks.get(*wb as usize);
                list.map_or(&[], Vec::as_slice)
            }
            _ => &[],
        }
    }

    fn var(&self, base: Base) -> Option<usize> {
        match base {
            Base::Slot(s) => Some(s as usize),
            Base::Global(g) => self.globals.get(&g).map(|i| self.slots + i),
            _ => None,
        }
    }

    /// Variables overwritten by the op.
    fn defs(&self, pc: usize) -> Vec<usize> {
        match &self.chunk.ops[pc] {
            Op::StoreLocal(s) | Op::Move(s, _) => vec![*s as usize],
            Op::StoreGlobal(g) => self.var(Base::Global(*g)).into_iter().collect(),
            op => {
                let slots = self.writebacks(op).iter().map(|(s, _)| *s as usize);
                slots.collect()
            }
        }
    }

    fn uses(&self, pc: usize) -> Vec<usize> {
        let op = &self.chunk.ops[pc];
        match op {
            Op::LoadLocal(s) | Op::Move(_, s) => vec![*s as usize],
            Op::LoadGlobal(g) => self.var(Base::Global(*g)).into_iter().collect(),
            Op::LoopStep { counter, limit, .. } => vec![*counter as usize, *limit as usize],
            Op::Return if self.func.is_some() => {
                let owned = self.func.map(|f| &self.summary.owned[f]);
                let params = owned.into_iter().flatten().map(|p| *p as usize);
                let globals = self.globals.values().map(|i| self.slots + i);
                params.chain(globals).collect()
            }
            op => {
                let read = Summary::touched(&self.summary.reads, &self.summary.callees(op));
                read.into_iter()
                    .filter_map(|g| self.var(Base::Global(*g)))
                    .collect()
            }
        }
    }

    fn liveness(&mut self) {
        let vars = self.slots + self.globals.len();
        let mut live_in: HashMap<usize, Bits> = HashMap::new();
        let pcs: Vec<usize> = self.flow.ops.keys().rev().copied().collect();
        loop {
            let mut changed = false;
            for pc in &pcs {
                let mut live = Bits::new(vars);
                for next in self.flow.successors(self.chunk, *pc) {
                    if let Some(bits) = live_in.get(&next) {
                        live.union(bits);
                    }
                }
                self.live_out.insert(*pc, live.clone());
                for d in self.defs(*pc) {
                    live.clear(d);
                }
                for u in self.uses(*pc) {
                    live.set(u);
                }
                let known = live_in.entry(*pc).or_insert_with(|| {
                    changed = true;
                    Bits::new(vars)
                });
                changed |= known.union(&live);
            }
            if !changed {
                break;
            }
        }
    }

    /// Arguments and globals that the returned value may be, or be a part of.
    fn result_escape(&self) -> Escape {
        let mut out = Escape::default();
        self.each_state(|pc, state| {
            if !matches!(self.chunk.ops[pc], Op::Return) {
                return;
            }
            let Some(value) = state.stack.last().filter(|v| !v.scalar) else {
                return;
            };
            for origin in &value.origins {
                match origin.base {
                    Base::Param(p) => note(&mut out.params, p, !origin.child),
                    Base::Global(g) => note(&mut out.globals, g, !origin.child),
                    _ => {}
                }
            }
            for param in self.handed_back() {
                let slot = Origin::whole(Base::Slot(param));
                let held = state.slots[param as usize].origins.iter().chain([&slot]);
                for (a, b) in held.flat_map(|a| value.origins.iter().map(move |b| (a, b))) {
                    if a.base == b.base {
                        note(&mut out.outs, param, !a.child && !b.child);
                    }
                }
            }
        });
        out
    }

    /// Parameters whose last value the caller gets back, in order.
    fn handed_back(&self) -> BTreeSet<u16> {
        let owned = self.func.and_then(|f| self.summary.owned.get(f));
        owned.into_iter().flatten().copied().collect()
    }

    /// Result of a call: a new object that can hold on to arguments and globals.
    fn called(&self, pc: usize, args: &[Ref]) -> Ref {
        let op = &self.chunk.ops[pc];
        let mut out = (*Val::made(pc, 0)).clone();
        let mut add = |from: &[Origin], whole: bool| {
            for origin in from {
                let via = vec![pc as u32];
                let child = origin.child || !whole;
                merge_origin(
                    &mut out.origins,
                    &Origin {
                        child,
                        via,
                        direct: false,
                        near: origin.near,
                        ..Origin::whole(origin.base)
                    },
                );
            }
        };
        let kept = self.summary.result_of(&self.summary.callees(op));
        if let Op::CallValue(_) = op {
            // Captures shift the parameters, so any operand can be the one that comes back.
            if !kept.params.is_empty() {
                let whole = kept.params.values().any(|w| *w);
                args.iter().for_each(|a| add(&a.origins, whole));
            }
        } else {
            for (p, whole) in &kept.params {
                if let Some(arg) = args.get(*p as usize) {
                    add(&arg.origins, *whole);
                }
            }
        }
        for (g, whole) in kept.globals {
            add(&[Origin::whole(Base::Global(g))], whole);
        }
        for (_, param) in self.writebacks(op) {
            if let Some(whole) = kept.outs.get(param) {
                let now = Base::Made(pc as u32, param + 1);
                add(&[Origin::whole(now)], *whole);
            }
        }
        Rc::new(out)
    }

    fn entry_state(&self) -> State {
        let mut slots = vec![Ref::default(); self.slots];
        if let Some(fi) = self.func {
            let f = &self.chunk.functions[fi];
            for (i, slot) in slots.iter_mut().enumerate().take(f.arity as usize) {
                let i = i as u16;
                let base = if self.summary.takes(fi, i) {
                    Base::Made(u32::MAX, i)
                } else {
                    Base::Param(i)
                };
                *slot = Rc::new(Val {
                    scalar: is_scalar_tag(f.param_tags.get(i as usize))
                        || self.flat.is_some_and(|flat| flat.params.contains(&(fi, i))),
                    toks: vec![u32::MAX],
                    origins: vec![Origin::whole(base)],
                    place: Vec::new(),
                });
            }
        }
        State {
            stack: Vec::new(),
            iters: Vec::new(),
            slots,
        }
    }

    fn flow_states(&self) -> BTreeMap<usize, State> {
        let mut all = BTreeMap::new();
        self.each_state(|pc, state| {
            all.insert(pc, state.clone());
        });
        all
    }

    /// Call `seen` with what is known before each op that is reached.
    fn each_state(&self, mut seen: impl FnMut(usize, &State)) {
        if self.flow.ops.is_empty() {
            return;
        }
        // States are kept where paths meet. Everywhere else the one op before says it all.
        let mut ways: HashMap<usize, u32> = HashMap::from([(self.flow.entry, 2)]);
        for pc in self.flow.ops.keys() {
            for next in self.flow.successors(self.chunk, *pc) {
                *ways.entry(next).or_default() += 1;
            }
        }
        let mut meets = BTreeMap::from([(self.flow.entry, self.entry_state())]);
        let mut todo = BTreeSet::from([self.flow.entry]);
        while let Some(start) = todo.pop_first() {
            let state = meets[&start].clone();
            self.walk(start, state, |pc, state| {
                if ways[&pc] < 2 {
                    return true;
                }
                let news = match meets.get_mut(&pc) {
                    None => {
                        meets.insert(pc, state.clone());
                        true
                    }
                    Some(known) => join_state(known, state),
                };
                if news {
                    todo.insert(pc);
                }
                false
            });
        }
        for (start, state) in meets {
            seen(start, &state);
            self.walk(start, state, |pc, state| {
                let inner = ways[&pc] < 2;
                if inner {
                    seen(pc, state);
                }
                inner
            });
        }
    }

    /// Follow the ops from `start` with `state` before it. `go` says whether to go on after
    /// coming to an op.
    fn walk(&self, start: usize, state: State, mut go: impl FnMut(usize, &State) -> bool) {
        let mut open = vec![(start, state)];
        while let Some((pc, before)) = open.pop() {
            let after = self.after(pc, before);
            let mut nexts = self.flow.successors(self.chunk, pc);
            nexts.retain(|next| self.flow.ops.contains_key(next));
            let last = nexts.pop();
            let mut arrive = |next: usize, mut state: State| {
                if matches!(self.chunk.ops[pc], Op::Return) {
                    state = State {
                        slots: vec![Ref::default(); self.slots],
                        ..State::default()
                    };
                }
                state.iters.truncate(self.flow.ops[&next].iters);
                if go(next, &state) {
                    open.push((next, state));
                }
            };
            for next in nexts {
                arrive(next, after.clone());
            }
            if let Some(next) = last {
                arrive(next, after);
            }
        }
    }

    /// What is known after the op at `pc`.
    fn after(&self, pc: usize, before: State) -> State {
        let mut after = self.step(pc, before);
        if self.flat.is_some_and(|flat| flat.ops.contains(&pc))
            && let Some(top) = after.stack.last_mut()
            && !top.scalar
        {
            *top = if self.flat.is_some_and(|flat| flat.structs.contains(&pc)) {
                Rc::new(Val {
                    scalar: true,
                    ..(**top).clone()
                })
            } else {
                Val::scalar(pc)
            };
        }
        after
    }

    fn step(&self, pc: usize, mut s: State) -> State {
        let op = &self.op(pc);
        s.begin(pc);
        let (pops, _) = op.stack_effect();
        let keep = s.stack.len().saturating_sub(pops);
        let args = s.stack.split_off(keep);
        let arg = |i: usize| args.get(i).cloned().unwrap_or_default();
        for g in Summary::touched(&self.summary.writes, &self.summary.callees(op)) {
            s.unsettle(*g);
        }
        match op {
            Op::LoadConst(c) => {
                let array = matches!(
                    self.chunk.consts.get(*c as usize),
                    Some(Value::Array(_) | Value::Map(_) | Value::Struct { .. })
                );
                s.stack.push(if array {
                    Val::made(pc, 0)
                } else {
                    Val::scalar(pc)
                });
            }
            Op::LoadLocal(slot) => {
                let v = self.load_slot(pc, *slot, &s);
                s.stack.push(v);
            }
            Op::StoreLocal(slot) => self.store(pc, *slot, &arg(0), &mut s),
            Op::Move(dst, src) => {
                let v = self.load_slot(pc, *src, &s);
                self.store(pc, *dst, &v, &mut s);
            }
            Op::StoreGlobal(g) => s.assign_global(*g, &arg(0)),
            Op::LoadGlobal(g) => s.stack.push(Rc::new(Val {
                scalar: false,
                toks: vec![pc as u32],
                origins: vec![Origin::whole(Base::Global(*g))],
                place: Vec::new(),
            })),
            Op::Dup => {
                if let Some(top) = s.stack.last() {
                    let copy = top.held().with_tok(pc);
                    s.stack.push(copy);
                }
            }
            Op::OrElse | Op::Await | Op::Hold(..) | Op::ParEachBegin(_) => s.stack.push(arg(0)),
            Op::GetField(_) => s.stack.push(arg(0).child(pc)),
            Op::IndexGet | Op::LoadSliceUnchecked => {
                let mut item = (*arg(0).child(pc)).clone();
                item.place = self.place(pc);
                s.stack.push(Rc::new(item));
            }
            Op::IterBegin => s.iters.push(Rc::new(arg(0).held())),
            Op::IterPop => {
                s.iters.pop();
            }
            Op::PushIt => {
                let it = s.iters.last().cloned().unwrap_or_default();
                let mut item = (*it.child(pc)).clone();
                // The element is reached through this op, whoever holds the array.
                for origin in &mut item.origins {
                    origin.via = vec![pc as u32];
                    origin.direct = false;
                }
                item.place = self.place(pc);
                s.stack.push(Rc::new(item));
            }
            Op::IterSetIt => {
                let it = s.iters.last().cloned().unwrap_or_default();
                let v = it.updated(pc);
                if let Some(top) = s.iters.last_mut() {
                    *top = Rc::new(v.held());
                }
                s.stack.push(v);
            }
            Op::CallMut(..) => {
                for (slot, param) in self.writebacks(op) {
                    let mut back = (*Val::made(pc, param + 1)).clone();
                    // The callee changed an element where it is, so the variable is still that one.
                    if let Some(given) = args.get(*param as usize).filter(|v| !v.place.is_empty()) {
                        back.scalar = given.scalar;
                        back.place.clone_from(&given.place);
                        for origin in given.held().origins {
                            merge_origin(&mut back.origins, &origin);
                        }
                    }
                    s.slots[*slot as usize] = Rc::new(back);
                }
                s.stack.push(self.called(pc, &args));
            }
            Op::CallValue(_) | Op::Spawn(_) => s.stack.push(self.called(pc, &args)),
            Op::Call(f, _) => {
                let tag = self.chunk.functions.get(*f as usize).map(|f| &f.ret_tag);
                s.stack.push(if is_scalar_tag(tag) {
                    Val::scalar(pc)
                } else {
                    self.called(pc, &args)
                });
            }
            // The updated object is still the same one.
            Op::SetField(_) | Op::IndexSet | Op::StoreSliceUnchecked => {
                s.stack.push(arg(0).updated(pc));
            }
            // The test of a shape hands on what it looked at.
            Op::CallHost(name, _)
                if matches!(self.interner.resolve(*name), "__fits" | "__held_in") =>
            {
                s.stack.push(arg(0));
            }
            Op::CallHost(..) if self.operand_use(pc, 0) == Use::Change => {
                s.stack.push(arg(0).updated(pc));
            }
            Op::Add
            | Op::CallHost(..)
            | Op::MakeClosure(..)
            | Op::MakeArray(_)
            | Op::MakeMap(_)
            | Op::MakeStruct(..)
            | Op::MakeSum { .. }
            | Op::ChanRecv
            | Op::ChanTryRecv
            | Op::SharedLoad => s.stack.push(Val::made(pc, 0)),
            _ => {
                for _ in 0..op.stack_effect().1 {
                    s.stack.push(Val::scalar(pc));
                }
            }
        }
        s
    }

    /// A value that nothing else holds belongs to its new variable alone, wherever it was made.
    /// Without this, two variables that swap their values would seem to share them. Which op it
    /// came out of stays known: a list that goes back to its field needs no copy.
    fn store(&self, pc: usize, slot: u16, v: &Ref, s: &mut State) {
        s.assign(slot, v);
        if self.is_only_holder(pc, slot, v, s) {
            let made = v.origins.iter().filter_map(|o| match o.base {
                Base::Made(at, _) | Base::Changed(at) if at != u32::MAX => Some(at),
                _ => None,
            });
            let mut origins = Vec::new();
            for at in made {
                merge_origin(&mut origins, &Origin::whole(Base::Changed(at)));
            }
            Rc::make_mut(&mut s.slots[slot as usize]).origins = origins;
        }
    }

    fn is_only_holder(&self, pc: usize, slot: u16, v: &Val, s: &State) -> bool {
        let Some(live) = self.live_out.get(&pc) else {
            return false;
        };
        let alive = |var: u16| var != slot && live.has(var as usize);
        let own = |o: &Origin| match o.base {
            Base::Slot(from) => !alive(from),
            Base::Made(..) | Base::PastMade(..) | Base::PastSlot(_) | Base::Changed(_) => true,
            Base::Param(_) | Base::Global(_) | Base::PastGlobal(_) => false,
        };
        if v.scalar || !v.place.is_empty() || !v.origins.iter().all(|o| !o.child && own(o)) {
            return false;
        }
        let apart = |other: &Ref| {
            let known = |o: &Origin| {
                !matches!(o.base, Base::Changed(_))
                    && v.origins.iter().any(|mine| mine.base == o.base)
            };
            !other.origins.iter().any(known)
        };
        let slots = (0u16..).zip(&s.slots).filter(|(i, _)| alive(*i));
        let mut others = s.stack.iter().chain(&s.iters).chain(slots.map(|(_, v)| v));
        others.all(apart)
    }

    /// Only typed code works on elements in place.
    fn place(&self, pc: usize) -> Vec<u32> {
        self.flat.map_or_else(Vec::new, |_| vec![pc as u32])
    }

    fn load_slot(&self, pc: usize, slot: u16, s: &State) -> Ref {
        let held = &s.slots[slot as usize];
        let tags = self.func.map(|f| &self.chunk.functions[f].local_tags);
        let scalar = held.scalar || is_scalar_tag(tags.and_then(|t| t.get(slot as usize)));
        let mut origins = held.origins.clone();
        let near = true;
        let base = Base::Slot(slot);
        merge_origin(
            &mut origins,
            &Origin {
                near,
                ..Origin::whole(base)
            },
        );
        Rc::new(Val {
            scalar,
            toks: vec![pc as u32],
            origins,
            place: held.place.clone(),
        })
    }

    fn index_operands(&mut self, states: &BTreeMap<usize, State>) {
        for (pc, state) in states {
            let (pops, _) = self.chunk.ops[*pc].stack_effect();
            let from = state.stack.len().saturating_sub(pops);
            let args = state.stack[from..].to_vec();
            for (i, arg) in args.iter().enumerate() {
                for tok in &arg.toks {
                    self.consumers.entry(*tok).or_default().push((*pc, i));
                }
            }
            self.operands.insert(*pc, args);
        }
    }

    fn operand_use(&self, pc: usize, i: usize) -> Use {
        let op = &self.op(pc);
        match op {
            Op::Return | Op::StoreGlobal(_) | Op::MakeArray(_) | Op::MakeClosure(..) => Use::Keep,
            Op::MakeMap(_) | Op::MakeStruct(..) | Op::MakeSum { .. } => {
                if i % 2 == 1 {
                    Use::Keep
                } else {
                    Use::Read
                }
            }
            Op::SetField(_) => [Use::Change, Use::Keep][i.min(1)],
            Op::IndexSet | Op::StoreSliceUnchecked => [Use::Change, Use::Read, Use::Keep][i.min(2)],
            Op::IterSetIt => Use::Keep,
            Op::Call(f, _) | Op::CallMut(f, _, _) => {
                if self.summary.takes(*f as usize, i as u16) {
                    Use::Keep
                } else {
                    Use::Read
                }
            }
            Op::CallValue(n) => {
                let param = i.checked_sub(1).filter(|p| p < &(*n as usize));
                let owned = param.is_some_and(|p| {
                    let targets = &self.summary.values;
                    // A closure's captures come before its arguments.
                    targets.iter().any(|f| {
                        let extra = self.chunk.functions[*f].arity.saturating_sub(*n) as usize;
                        self.summary.takes(*f, (p + extra) as u16)
                    })
                });
                if owned { Use::Keep } else { Use::Read }
            }
            Op::CallHost(name, _) => host_use(self.interner.resolve(*name), i),
            Op::ChanSend | Op::SelectWhen(_) => Use::Keep,
            _ => Use::Read,
        }
    }

    fn check(&mut self, pc: usize, state: &State) {
        let op = &self.chunk.ops[pc];
        let args = self.operands[&pc].clone();
        let below = state.stack.len() - args.len();
        for (i, arg) in args.iter().enumerate() {
            let usage = self.operand_use(pc, i);
            // Typed code changes `p[i]` itself, even when the element is plain data.
            let element = arg.scalar && !arg.place.is_empty();
            let in_place = matches!(op, Op::SetField(_) | Op::CallMut(..));
            if usage == Use::Read || (arg.scalar && !(element && in_place)) {
                continue;
            }
            let others = args.iter().enumerate().filter(|(j, _)| *j != i);
            let mut held: Vec<Ref> = state.stack[..below].to_vec();
            held.extend(others.map(|(_, v)| v.clone()));
            if element {
                // Only the element itself changes: it gets a copy, not the array around it.
                let known = std::mem::take(&mut self.marks.share);
                self.check_access(pc, arg, usage, &held, state);
                let found = std::mem::replace(&mut self.marks.share, known);
                if !found.is_empty() {
                    let place = arg.place.iter().map(|at| *at as usize);
                    self.marks.detach.extend(place);
                }
            } else {
                self.check_access(pc, arg, usage, &held, state);
            }
        }
        if matches!(op, Op::IterSetIt)
            && let Some(iter) = state.iters.last()
        {
            let iter = iter.clone();
            let mut state = state.clone();
            state.iters.pop();
            let held = state.stack[..below].to_vec();
            self.check_access(pc, &iter, Use::Change, &held, &state);
        }
        let written = Summary::touched(&self.summary.writes, &self.summary.callees(op));
        let written: HashSet<SymId> = written.into_iter().copied().collect();
        if !written.is_empty() {
            self.check_global_writes(pc, &written, state);
        }
        if matches!(op, Op::Return) {
            self.check_handed_back(state);
        }
        self.check_places(pc, state, &args);
    }

    /// The caller gets every `@` parameter back as an object of its own: a global, an argument it
    /// still holds, or another `@` parameter must not be the same one.
    fn check_handed_back(&mut self, state: &State) {
        let params: Vec<u16> = self.handed_back().into_iter().collect();
        for (i, param) in params.iter().enumerate() {
            let value = state.slots[*param as usize].clone();
            if is_plain(&value) {
                continue;
            }
            for origin in &value.origins {
                match origin.base {
                    Base::Param(p) => self.mark_param(p, origin),
                    Base::Global(_) => self.mark(&origin.via),
                    _ => {}
                }
                for other in &params[i + 1..] {
                    let other = state.slots[*other as usize].clone();
                    for same in other.origins.iter().filter(|o| o.base == origin.base) {
                        self.mark(&origin.via);
                        self.mark(&same.via);
                    }
                }
            }
        }
    }

    /// The caller's reference to by-value argument `p` is changed or kept.
    fn mark_param(&mut self, p: u16, origin: &Origin) {
        if origin.direct || origin.via.contains(&u32::MAX) {
            self.marks.share_params.insert(p);
            self.mark(&origin.via);
        } else if origin.child || self.from_call(&origin.via) {
            self.param_parts.push((p, origin.via.clone()));
        } else {
            self.mark(&origin.via);
        }
    }

    /// Finds elements that are still needed after the op overwrites, moves or leaves their place.
    fn check_places(&mut self, pc: usize, state: &State, args: &[Ref]) {
        let op = &self.op(pc);
        let defs = self.defs(pc);
        // Containers whose elements change here.
        let mut bases: Vec<Base> = match op {
            Op::StoreLocal(s) | Op::Move(s, _) => vec![Base::Slot(*s)],
            Op::StoreGlobal(g) => vec![Base::Global(*g)],
            op => {
                let slots = self.writebacks(op).iter();
                slots.map(|(s, _)| Base::Slot(*s)).collect()
            }
        };
        if matches!(
            op,
            Op::IndexSet | Op::StoreSliceUnchecked | Op::CallHost(..)
        ) && self.operand_use(pc, 0) == Use::Change
            && let Some(changed) = args.first()
        {
            bases.extend(changed.origins.iter().map(|o| o.base));
        }
        let depth = state.iters.len();
        // The arrays of this body are gone after it, but its `@` parameters are not.
        if matches!(op, Op::Return) {
            for param in self.handed_back() {
                let held = &state.slots[param as usize];
                if !held.place.is_empty() {
                    self.detach(held);
                }
            }
        }
        let leaves = matches!(op, Op::IterNext(_) | Op::IterPop);
        let reloads = matches!(op, Op::IndexGet | Op::LoadSliceUnchecked | Op::PushIt);
        if bases.is_empty() && !leaves && !reloads {
            return;
        }
        let of_loop = |at: &u32| {
            let at = *at as usize;
            matches!(self.chunk.ops[at], Op::PushIt) && self.flow.ops[&at].iters == depth
        };
        let lost = |v: &Val| {
            !v.place.is_empty()
                && ((reloads && v.place.contains(&(pc as u32)))
                    || (leaves && v.place.iter().any(of_loop))
                    || v.origins.iter().any(|o| o.child && bases.contains(&o.base)))
        };
        let live = &self.live_out[&pc];
        let slots = state.slots.iter().enumerate();
        let slots = slots.filter(|(s, _)| live.has(*s) && !defs.contains(s));
        let below = state.stack.len() - args.len();
        let holders = slots.map(|(_, v)| v).chain(&state.stack[..below]);
        let found: Vec<Rc<Val>> = holders.filter(|v| lost(v)).cloned().collect();
        for element in &found {
            self.detach(element);
        }
    }

    /// A callee changes `written` in place: every reference held across the call must survive.
    fn check_global_writes(&mut self, pc: usize, written: &HashSet<SymId>, state: &State) {
        let live = self.live_out[&pc].clone();
        let slots = state.slots.iter().enumerate();
        let slots = slots.filter(|(s, _)| live.has(*s)).map(|(_, v)| v);
        let holders: Vec<Ref> = state
            .stack
            .iter()
            .chain(&state.iters)
            .chain(slots)
            .cloned()
            .collect();
        for holder in holders {
            for origin in &holder.origins {
                if matches!(origin.base, Base::Global(g) if written.contains(&g)) && !holder.scalar
                {
                    self.mark(&origin.refs(&holder.toks));
                }
            }
        }
    }

    /// `arg` is changed or kept by the op at `pc`; `held` are the other operands on the stack.
    fn check_access(&mut self, pc: usize, arg: &Val, usage: Use, held: &[Ref], state: &State) {
        let defs = self.defs(pc);
        let live = self.live_out[&pc].clone();
        let alive = |var: usize| live.has(var) && !defs.contains(&var);
        let returned = self.func.is_some() && matches!(self.chunk.ops[pc], Op::Return);
        for origin in &arg.origins {
            if matches!(origin.base, Base::Changed(_)) {
                continue;
            }
            // Written back to where it came from: no second reference.
            if usage == Use::Keep && self.returns_to_place(pc, arg, origin) {
                continue;
            }
            // The caller knows that the result is part of these (`Summary::results`).
            if returned && matches!(origin.base, Base::Param(_) | Base::Global(_)) {
                continue;
            }
            let fallback = &origin.refs(&arg.toks);
            let loads = if origin.at.is_empty() {
                &origin.via
            } else {
                &origin.at
            };
            // The variable (or caller) the object came from.
            match origin.base {
                Base::Param(p) => self.mark_param(p, origin),
                base => {
                    if self.var(base).is_some_and(alive)
                        && !(origin.child && self.replaced(pc, loads, base))
                    {
                        self.mark(fallback);
                    }
                }
            }
            let clash = |other: &Origin| {
                other.base == origin.base && (usage == Use::Keep || origin.child || !other.child)
            };
            // Other variables that refer to the same object.
            for (slot, value) in state.slots.iter().enumerate() {
                if !alive(slot) || is_plain(value) || Base::Slot(slot as u16) == origin.base {
                    continue;
                }
                // The variable that `arg` was just loaded from is covered as a base. One that it
                // was assigned from earlier can have got the object back from here since.
                let base = Base::Slot(slot as u16);
                if arg.origins.iter().any(|o| o.base == base && o.near) {
                    continue;
                }
                // The part was loaded from this variable, whose object gets it back.
                let lent = |o: &Origin| o.base == base && o.child && o.at == origin.at;
                if origin.child
                    && !origin.at.is_empty()
                    && arg.origins.iter().any(lent)
                    && self.replaced(pc, &origin.at, base)
                {
                    continue;
                }
                for other in value.origins.iter().filter(|o| clash(o)) {
                    if value.scalar {
                        self.detach(value);
                        continue;
                    }
                    if self.are_apart((arg, origin), (value, other)) {
                        continue;
                    }
                    self.mark(&other.via);
                    if other.direct {
                        self.mark(fallback);
                    }
                }
            }
            for iter in &state.iters {
                for other in iter.origins.iter().filter(|o| clash(o)) {
                    let element = origin.child
                        && origin
                            .via
                            .iter()
                            .all(|t| matches!(self.chunk.ops.get(*t as usize), Some(Op::PushIt)));
                    if !element {
                        self.mark(&other.via);
                    }
                }
            }
            for value in held {
                if is_plain(value) || self.is_dropped(value) {
                    continue;
                }
                for other in value.origins.iter().filter(|o| clash(o)) {
                    if value.scalar {
                        self.detach(value);
                    } else if origin.child {
                        if !self.stores_over(pc, value, loads)
                            && !self.is_apart(value, loads)
                            && !self.are_apart((arg, origin), (value, other))
                            && !self.is_put_back(pc, value, other)
                        {
                            self.mark(fallback);
                        }
                    } else {
                        self.mark(&other.refs(&value.toks));
                    }
                }
            }
        }
    }

    /// What a call returned can be the whole argument again.
    fn from_call(&self, via: &[u32]) -> bool {
        via.iter().any(|at| {
            matches!(
                self.chunk.ops.get(*at as usize),
                Some(Op::Call(..) | Op::CallMut(..) | Op::CallValue(_))
            )
        })
    }

    /// Owning the whole argument covers its parts. Typed code can also copy just the part.
    fn settle_parts(&mut self) {
        for (p, via) in std::mem::take(&mut self.param_parts) {
            if self.flat.is_none() || self.from_call(&via) {
                self.marks.share_params.insert(p);
            } else if !self.marks.share_params.contains(&p) {
                self.mark(&via);
            }
        }
    }

    fn mark(&mut self, ops: &[u32]) {
        for op in ops {
            if *op == u32::MAX {
                continue;
            }
            self.marks.share.insert(*op as usize);
        }
    }

    /// `element` is plain data that typed code reads in its array: it gets a copy of that, which
    /// costs less than one of the array.
    fn detach(&mut self, element: &Val) {
        let toks = element.toks.iter().filter(|t| **t != u32::MAX);
        self.marks.detach.extend(toks.map(|t| *t as usize));
    }

    /// Every op that takes this operand throws it away.
    fn is_dropped(&self, v: &Val) -> bool {
        v.toks.iter().all(|t| {
            self.consumers.get(t).is_some_and(|c| {
                c.iter()
                    .all(|(pc, _)| matches!(self.chunk.ops[*pc], Op::Pop))
            })
        })
    }

    /// Path from a variable to the object that the op `tok` loads.
    fn path(&self, tok: u32) -> Option<(Base, Vec<PathStep>)> {
        let pc = tok as usize;
        let step = match self.chunk.ops.get(pc)? {
            Op::LoadLocal(s) => return Some((Base::Slot(*s), Vec::new())),
            Op::LoadGlobal(g) => return Some((Base::Global(*g), Vec::new())),
            Op::GetField(f) => PathStep::Field(*f),
            Op::IndexGet | Op::LoadSliceUnchecked => {
                PathStep::Index(*single(&self.operands.get(&pc)?.get(1)?.toks)?)
            }
            _ => return None,
        };
        let base = *single(&self.operands.get(&pc)?.first()?.toks)?;
        let (root, mut path) = self.path(base)?;
        path.push(step);
        Some((root, path))
    }

    /// The path `b`, which is worked out after `a`, leads to the same place.
    fn same_path(&self, a: &[PathStep], b: &[PathStep]) -> bool {
        a.len() == b.len()
            && a.iter().zip(b).all(|(a, b)| match (a, b) {
                (PathStep::Field(a), PathStep::Field(b)) => a == b,
                (PathStep::Index(a), PathStep::Index(b)) => self.same_value(*a, *b, 0),
                _ => false,
            })
    }

    /// No path from the op at `from` to the one at `to` gives the variable that both load another
    /// value.
    fn unchanged(&self, from: usize, to: usize, base: Base) -> bool {
        let Some(var) = self.var(base) else {
            return false;
        };
        let changes = |at: usize| {
            let op = &self.chunk.ops[at];
            let by_callee = |g: &SymId| {
                let written = Summary::touched(&self.summary.writes, &self.summary.callees(op));
                written.contains(&g)
            };
            self.defs(at).contains(&var)
                || matches!((op, base), (Op::LoopStep { counter, .. }, Base::Slot(s)) if *counter == s)
                || matches!(base, Base::Global(g) if by_callee(&g))
        };
        // Program points still to look at, and whether it has been changed on the way there.
        let next = |at: usize, changed: bool| {
            let after = self.flow.successors(self.chunk, at).into_iter();
            after.map(move |to| (to, changed))
        };
        let mut todo: Vec<(usize, bool)> = next(from, false).collect();
        let mut seen: HashSet<(usize, bool)> = HashSet::new();
        while let Some((at, changed)) = todo.pop() {
            if at == to && changed {
                return false;
            }
            if at == to || at == from || !seen.insert((at, changed)) {
                continue;
            }
            if seen.len() > 4096 {
                return false;
            }
            todo.extend(next(at, changed || changes(at)));
        }
        true
    }

    /// The op `b`, which runs after `a`, computes the same number from the same inputs.
    fn same_value(&self, a: u32, b: u32, depth: u32) -> bool {
        if a == b {
            return true;
        }
        let (Some(x), Some(y)) = (
            self.chunk.ops.get(a as usize),
            self.chunk.ops.get(b as usize),
        ) else {
            return false;
        };
        let same_op = match (x, y) {
            (Op::LoadConst(a), Op::LoadConst(b)) => {
                a == b
                    || matches!(
                        (&self.chunk.consts[*a as usize], &self.chunk.consts[*b as usize]),
                        (Value::Int(a), Value::Int(b)) if a == b
                    )
                    || matches!(
                        (&self.chunk.consts[*a as usize], &self.chunk.consts[*b as usize]),
                        (Value::Str(a), Value::Str(b)) if a == b
                    )
            }
            (Op::LoadLocal(s), Op::LoadLocal(t)) => {
                s == t && self.unchanged(a as usize, b as usize, Base::Slot(*s))
            }
            (Op::LoadGlobal(g), Op::LoadGlobal(h)) => {
                g == h && self.unchanged(a as usize, b as usize, Base::Global(*g))
            }
            (Op::GetField(a), Op::GetField(b)) => a == b,
            (Op::AddImm(a), Op::AddImm(b))
            | (Op::SubImm(a), Op::SubImm(b))
            | (Op::MulImm(a), Op::MulImm(b)) => a == b,
            (Op::CallHost(a, n), Op::CallHost(b, m)) => {
                let name = self.interner.resolve(*a);
                a == b
                    && n == m
                    && matches!(name, "sys_to_int" | "host.sys_to_int" | "__len" | "len")
            }
            (Op::IndexGet, Op::IndexGet)
            | (Op::Add, Op::Add)
            | (Op::Sub, Op::Sub)
            | (Op::Mul, Op::Mul)
            | (Op::Div, Op::Div)
            | (Op::Rem, Op::Rem)
            | (Op::BitAnd, Op::BitAnd)
            | (Op::BitOr, Op::BitOr)
            | (Op::BitXor, Op::BitXor)
            | (Op::Shl, Op::Shl)
            | (Op::Shr, Op::Shr)
            | (Op::UShr, Op::UShr) => true,
            _ => false,
        };
        let (Some(p), Some(q)) = (
            self.operands.get(&(a as usize)),
            self.operands.get(&(b as usize)),
        ) else {
            return false;
        };
        same_op
            && depth < 16
            && p.len() == q.len()
            && p.iter().zip(q).all(|(p, q)| {
                matches!((single(&p.toks), single(&q.toks)), (Some(a), Some(b))
                    if self.same_value(*a, *b, depth + 1))
            })
    }

    /// `store` puts the result of the op at `pc` where the ops `via` loaded the old object.
    fn is_store_back(&self, store: usize, pc: usize, via: &[u32]) -> bool {
        let Some(args) = self.operands.get(&store) else {
            return false;
        };
        let value = match &self.chunk.ops[store] {
            Op::SetField(_) => args.get(1),
            _ => args.get(2),
        };
        let from_here = value.is_some_and(|v| {
            v.origins.iter().any(|o| {
                !o.child
                    && matches!(o.base, Base::Made(at, _) | Base::Changed(at) if at as usize == pc)
            })
        });
        from_here && self.is_same_place(store, via)
    }

    /// The op at `pc` writes `arg` back to the place it was loaded from, and the variable there
    /// has not been given another object since.
    fn returns_to_place(&self, pc: usize, arg: &Val, origin: &Origin) -> bool {
        if !origin.child || origin.at.is_empty() {
            return false;
        }
        let Some(root) = self.place_root(pc, &origin.at) else {
            return false;
        };
        let past = match root {
            Base::Slot(s) => Base::PastSlot(s),
            Base::Global(g) => Base::PastGlobal(g),
            _ => return false,
        };
        let has = |base| arg.origins.iter().any(|o| o.base == base);
        has(root) && !has(past)
    }

    /// `value` is what the op at `pc` stores, and it is the element that was there.
    fn is_put_back(&self, pc: usize, value: &Val, origin: &Origin) -> bool {
        let stored = match &self.chunk.ops[pc] {
            Op::SetField(_) => 1,
            Op::IndexSet | Op::StoreSliceUnchecked => 2,
            _ => return false,
        };
        let stored = self.operands.get(&pc).and_then(|args| args.get(stored));
        stored.is_some_and(|v| v.toks == value.toks) && self.returns_to_place(pc, value, origin)
    }

    /// The ops `via` load from the place that `store` writes to.
    fn is_same_place(&self, store: usize, via: &[u32]) -> bool {
        self.place_root(store, via).is_some()
    }

    /// The variable around the place that `store` writes to, if the ops `via` load from there.
    fn place_root(&self, store: usize, via: &[u32]) -> Option<Base> {
        let args = self.operands.get(&store)?;
        let step = match &self.chunk.ops[store] {
            Op::SetField(f) => PathStep::Field(*f),
            Op::IndexSet | Op::StoreSliceUnchecked => PathStep::Index(*single(&args.get(1)?.toks)?),
            _ => return None,
        };
        let (root, mut path) = self.path(*single(&args.first()?.toks)?)?;
        path.push(step);
        let same = via.iter().all(|tok| {
            self.path(*tok)
                .is_some_and(|(r, p)| r == root && self.same_path(&p, &path))
        });
        same.then_some(root)
    }

    /// `held` and what `via` load are different fields of one object. An object that is stored in
    /// two places is marked when that happens.
    fn is_apart(&self, held: &Val, via: &[u32]) -> bool {
        self.all_apart(&held.toks, via, |_| true)
    }

    /// The two values, as far as they have these origins, were loaded out of different fields of
    /// the object that is in some variable now.
    fn are_apart(&self, (a, from): (&Val, &Origin), (b, other): (&Val, &Origin)) -> bool {
        let loaded = |v: &Val, base: Base, at: &[u32]| {
            let mut origins = v.origins.iter();
            origins.any(|o| o.base == base && o.child && o.at == at)
        };
        from.child
            && other.child
            && self.all_apart(&from.at, &other.at, |root| {
                loaded(a, root, &from.at) && loaded(b, root, &other.at)
            })
    }

    /// What the ops `a` load and what the ops `b` load are different fields of the object in one
    /// variable, which `known` accepts.
    fn all_apart(&self, a: &[u32], b: &[u32], known: impl Fn(Base) -> bool) -> bool {
        let apart = |a: u32, b: u32| {
            let (Some((root, p)), Some((other, q))) = (self.path(a), self.path(b)) else {
                return false;
            };
            let split = p.iter().zip(&q).position(|(p, q)| match (p, q) {
                (PathStep::Field(p), PathStep::Field(q)) => p != q,
                _ => true,
            });
            let field =
                |i: usize| matches!((&p[i], &q[i]), (PathStep::Field(_), PathStep::Field(_)));
            root == other && known(root) && split.is_some_and(field)
        };
        let mut pairs = a.iter().flat_map(|a| b.iter().map(move |b| (*a, *b)));
        !a.is_empty() && !b.is_empty() && pairs.all(|(a, b)| apart(a, b))
    }

    fn stores_over(&self, pc: usize, held: &Val, via: &[u32]) -> bool {
        held.toks.iter().all(|tok| {
            self.consumers.get(tok).is_some_and(|c| {
                c.iter()
                    .all(|(store, operand)| *operand == 0 && self.is_store_back(*store, pc, via))
            })
        })
    }

    /// The load only feeds the path of a write back into the same variable.
    fn is_spine(&self, tok: u32) -> bool {
        self.consumers.get(&tok).is_some_and(|uses| {
            uses.iter().all(|(pc, operand)| {
                *operand == 0
                    && match &self.chunk.ops[*pc] {
                        Op::SetField(_) | Op::IndexSet | Op::StoreSliceUnchecked => true,
                        Op::GetField(_) | Op::IndexGet | Op::LoadSliceUnchecked => {
                            self.is_spine(*pc as u32)
                        }
                        _ => false,
                    }
            })
        })
    }

    /// The op at `pc` changes the object that `via` loaded from inside `root`. True when its
    /// result goes back to the same place on every path, with nothing reading `root` in between.
    fn replaced(&self, pc: usize, via: &[u32], root: Base) -> bool {
        let first = via.first().and_then(|tok| self.path(*tok));
        let Some((_, path)) = first else {
            return false;
        };
        let next = |at: usize, found: bool| {
            let after = self.flow.successors(self.chunk, at).into_iter();
            after.map(move |to| (to, found))
        };
        // Program points still to look at, and whether the store into the place was seen.
        let mut todo: Vec<(usize, bool)> = next(pc, false).collect();
        let mut seen: HashSet<(usize, bool)> = HashSet::new();
        while let Some((at, mut found)) = todo.pop() {
            if !seen.insert((at, found)) {
                continue;
            }
            if seen.len() > 256 {
                return false;
            }
            match &self.chunk.ops[at] {
                Op::SetField(_) | Op::IndexSet | Op::StoreSliceUnchecked => {
                    found |= self.is_store_back(at, pc, via);
                }
                Op::StoreLocal(s) if Base::Slot(*s) == root => {
                    if !found {
                        return false;
                    }
                    continue;
                }
                Op::StoreGlobal(g) if Base::Global(*g) == root => {
                    if !found {
                        return false;
                    }
                    continue;
                }
                Op::LoadLocal(s) if Base::Slot(*s) == root => {
                    if !self.is_spine(at as u32) && !self.reads_elsewhere(at as u32, &path) {
                        return false;
                    }
                }
                Op::LoadGlobal(g) if Base::Global(*g) == root => {
                    if !self.is_spine(at as u32) && !self.reads_elsewhere(at as u32, &path) {
                        return false;
                    }
                }
                Op::Return | Op::Halt | Op::Panic => return false,
                op => {
                    if let Base::Global(g) = root
                        && self.summary.call_touches(op, g)
                    {
                        return false;
                    }
                }
            }
            todo.extend(next(at, found));
        }
        !seen.is_empty()
    }

    /// The load reads a field of the variable that is not the changed one.
    fn reads_elsewhere(&self, tok: u32, path: &[PathStep]) -> bool {
        let Some(PathStep::Field(changed)) = path.first() else {
            return false;
        };
        self.consumers.get(&tok).is_some_and(|uses| {
            uses.iter()
                .all(|(pc, _)| matches!(&self.chunk.ops[*pc], Op::GetField(f) if f != changed))
        })
    }

    /// Loads out of a container pass its shared mark on when the part is changed or kept.
    fn inherit(&mut self) {
        let pcs: Vec<usize> = self.operands.keys().copied().collect();
        let mut todo: Vec<usize> = Vec::new();
        for pc in &pcs {
            let is_load = matches!(
                self.chunk.ops[*pc],
                Op::GetField(_) | Op::IndexGet | Op::LoadSliceUnchecked | Op::PushIt
            );
            let uses = self.consumers.get(&(*pc as u32));
            let kept = uses.into_iter().flatten().any(|(c, i)| {
                self.operand_use(*c, *i) != Use::Read
                    || matches!(
                        self.chunk.ops[*c],
                        Op::StoreLocal(_)
                            | Op::Dup
                            | Op::IterBegin
                            | Op::OrElse
                            | Op::Await
                            | Op::Hold(..)
                    )
            });
            if is_load && (kept || self.marks.share.contains(pc)) {
                todo.push(*pc);
            }
        }
        while let Some(pc) = todo.pop() {
            if !self.marks.inherit.insert(pc) {
                continue;
            }
            let base = self.operands[&pc].first();
            for tok in base.map_or(&[][..], |v| &v.toks) {
                if matches!(
                    self.chunk.ops.get(*tok as usize),
                    Some(Op::GetField(_) | Op::IndexGet | Op::LoadSliceUnchecked)
                ) {
                    todo.push(*tok as usize);
                }
            }
        }
    }
}

/// Neither a container nor an array element.
fn is_plain(v: &Val) -> bool {
    v.scalar && v.place.is_empty()
}

fn single(toks: &[u32]) -> Option<&u32> {
    match toks {
        [one] => Some(one),
        _ => None,
    }
}

fn join_state(known: &mut State, new: &State) -> bool {
    let mut changed = false;
    let pairs = known.stack.iter_mut().zip(&new.stack);
    let pairs = pairs.chain(known.iters.iter_mut().zip(&new.iters));
    for (a, b) in pairs.chain(known.slots.iter_mut().zip(&new.slots)) {
        if Rc::ptr_eq(a, b) || **a == **b {
            continue;
        }
        let joined = a.join(b);
        if joined != **a {
            *a = Rc::new(joined);
            changed = true;
        }
    }
    changed
}
