//! A small CDCL SAT solver for the symbolic tier of `super verify`.
//!
//! Two-watched-literal propagation, first-UIP learning with clause
//! minimisation, VSIDS decisions with phase saving, Luby restarts, and
//! activity/LBD based deletion of learned clauses. A `Sat` model is re-evaluated
//! against the original clauses before it is returned. The tests also have
//! `Unsat` answers emit a RUP derivation, replayed by an independent propagator.

use std::time::Instant;

/// A literal: variable index shifted left by one, low bit set when negated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Lit(u32);

impl Lit {
    pub fn pos(var: u32) -> Self {
        Self(var << 1)
    }

    pub fn var(self) -> usize {
        (self.0 >> 1) as usize
    }

    pub fn negated(self) -> bool {
        self.0 & 1 == 1
    }

    fn idx(self) -> usize {
        self.0 as usize
    }
}

impl std::ops::Not for Lit {
    type Output = Lit;
    fn not(self) -> Lit {
        Lit(self.0 ^ 1)
    }
}

/// Resource limits. Exceeding either yields [`SatResult::Unknown`].
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub deadline: Option<Instant>,
    pub max_conflicts: u64,
}

impl Limits {
    pub fn unlimited() -> Self {
        Self {
            deadline: None,
            max_conflicts: u64::MAX,
        }
    }

    pub fn until(deadline: Instant) -> Self {
        Self {
            deadline: Some(deadline),
            max_conflicts: u64::MAX,
        }
    }

    fn expired(&self) -> bool {
        self.deadline.is_some_and(|d| Instant::now() >= d)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SatResult {
    /// Satisfiable, with one value per variable.
    Sat(Vec<bool>),
    Unsat,
    Unknown,
}

const UNDEF: u8 = 2;
const NO_REASON: u32 = u32::MAX;

/// What is known about a learned clause.
struct Learned {
    clause: u32,
    lbd: u32,
    activity: f64,
}

/// All clauses, one after the other: two words about each, then its literals. A clause is known by
/// where it starts.
#[derive(Default)]
struct Clauses {
    /// First the length, then the place in `learned`, or [`GIVEN`].
    words: Vec<u32>,
    learned: Vec<Learned>,
    count: usize,
}

const GIVEN: u32 = u32::MAX;
const HEAD: usize = 2;

impl Clauses {
    fn add(&mut self, lits: &[Lit], learned: Option<(u32, f64)>) -> u32 {
        let clause = self.words.len() as u32;
        let about = learned.map_or(GIVEN, |(lbd, activity)| {
            self.learned.push(Learned {
                clause,
                lbd,
                activity,
            });
            self.learned.len() as u32 - 1
        });
        self.words.extend([lits.len() as u32, about]);
        self.words.extend(lits.iter().map(|l| l.0));
        self.count += 1;
        clause
    }

    fn lits(&self, clause: u32) -> impl ExactSizeIterator<Item = Lit> {
        let at = clause as usize;
        let len = self.words[at] as usize;
        self.words[at + HEAD..at + HEAD + len]
            .iter()
            .map(|l| Lit(*l))
    }

    fn learned(&mut self, clause: u32) -> Option<&mut Learned> {
        self.learned
            .get_mut(self.words[clause as usize + 1] as usize)
    }

    /// Keep only the learned clauses that `keep` names by their place in `learned`, and all given
    /// ones. The result says where every clause went, in the order in which they were.
    fn retain(&mut self, keep: &[bool]) -> Vec<(u32, u32)> {
        let mut moved = Vec::with_capacity(self.count);
        let (mut from, mut to) = (0, 0);
        while from < self.words.len() {
            let size = HEAD + self.words[from] as usize;
            let about = self.words[from + 1];
            if about == GIVEN || keep[about as usize] {
                self.words.copy_within(from..from + size, to);
                moved.push((from as u32, to as u32));
                to += size;
            }
            from += size;
        }
        self.words.truncate(to);
        self.count = moved.len();
        let mut place = 0;
        self.learned.retain(|_| {
            place += 1;
            keep[place - 1]
        });
        for (place, l) in self.learned.iter_mut().enumerate() {
            // Both are in the order in which they were added.
            let i = moved.partition_point(|(from, _)| *from < l.clause);
            l.clause = moved[i].1;
            self.words[l.clause as usize + 1] = place as u32;
        }
        moved
    }
}

#[derive(Clone, Copy)]
struct Watch {
    /// Twice the clause, and one more if it has only two literals. Then `blocker` is the other
    /// one, and the clause itself needs no visit.
    clause: u32,
    /// Some other literal of the clause; when true the clause needs no visit.
    blocker: Lit,
}

impl Watch {
    fn new(clause: u32, blocker: Lit, short: bool) -> Self {
        Self {
            clause: clause << 1 | u32::from(short),
            blocker,
        }
    }

    fn clause(self) -> u32 {
        self.clause >> 1
    }

    fn short(self) -> bool {
        self.clause & 1 == 1
    }
}

pub struct Solver {
    clauses: Clauses,
    /// Watch lists indexed by the literal that became false.
    watches: Vec<Vec<Watch>>,
    /// Per literal: 1 true, 0 false, 2 unassigned.
    values: Vec<u8>,
    level: Vec<u32>,
    reason: Vec<u32>,
    phase: Vec<bool>,
    activity: Vec<f64>,
    heap: VarHeap,
    trail: Vec<Lit>,
    trail_lim: Vec<usize>,
    qhead: usize,
    var_inc: f64,
    clause_inc: f64,
    seen: Vec<bool>,
    /// The formula is already unsatisfiable at level zero.
    broken: bool,
    /// The clauses as given, one after the other, and where each ends.
    original: Vec<Lit>,
    original_ends: Vec<u32>,
    proof: Option<Vec<Vec<Lit>>>,
    /// The variables that `solve_for` may decide, if not all of them.
    chosen: Option<Vec<bool>>,
    /// Learned clauses, more or less, before half of them are forgotten for the first time.
    learned_cap: usize,
    #[cfg(test)]
    reductions: usize,
    /// Room for the clause that is being added.
    adding: Vec<Lit>,
}

impl Default for Solver {
    fn default() -> Self {
        Self::new()
    }
}

impl Solver {
    pub fn new() -> Self {
        Self {
            clauses: Clauses::default(),
            watches: Vec::new(),
            values: Vec::new(),
            level: Vec::new(),
            reason: Vec::new(),
            phase: Vec::new(),
            activity: Vec::new(),
            heap: VarHeap::default(),
            trail: Vec::new(),
            trail_lim: Vec::new(),
            qhead: 0,
            var_inc: 1.0,
            clause_inc: 1.0,
            seen: Vec::new(),
            broken: false,
            original: Vec::new(),
            original_ends: Vec::new(),
            proof: None,
            chosen: None,
            learned_cap: 4000,
            #[cfg(test)]
            reductions: 0,
            adding: Vec::new(),
        }
    }

    #[cfg(test)]
    /// Record learned clauses so an `Unsat` answer can be checked independently.
    pub fn log_proof(&mut self) {
        self.proof = Some(Vec::new());
    }

    #[cfg(test)]
    pub fn proof(&self) -> Option<&[Vec<Lit>]> {
        self.proof.as_deref()
    }

    #[cfg(test)]
    pub fn clauses(&self) -> Vec<Vec<Lit>> {
        self.given().map(<[Lit]>::to_vec).collect()
    }

    /// The clauses as they were added.
    fn given(&self) -> impl Iterator<Item = &[Lit]> {
        let mut from = 0;
        self.original_ends.iter().map(move |end| {
            let to = *end as usize;
            let clause = &self.original[from..to];
            from = to;
            clause
        })
    }

    /// Clauses, given and learned.
    pub fn num_clauses(&self) -> usize {
        self.clauses.count
    }

    pub fn num_vars(&self) -> usize {
        self.level.len()
    }

    pub fn new_var(&mut self) -> Lit {
        let v = self.level.len() as u32;
        self.watches.push(Vec::new());
        self.watches.push(Vec::new());
        self.values.push(UNDEF);
        self.values.push(UNDEF);
        self.level.push(0);
        self.reason.push(NO_REASON);
        self.phase.push(false);
        self.activity.push(0.0);
        self.seen.push(false);
        self.heap.insert(v, &self.activity);
        Lit::pos(v)
    }

    /// A variable to decide early, because others follow from it.
    pub fn new_early_var(&mut self) -> Lit {
        let l = self.new_var();
        self.bump_var(l.var());
        l
    }

    pub fn add_clause(&mut self, lits: &[Lit]) {
        self.original.extend_from_slice(lits);
        self.original_ends.push(self.original.len() as u32);
        if self.broken {
            return;
        }
        debug_assert!(self.trail_lim.is_empty());
        let mut c = std::mem::take(&mut self.adding);
        c.clear();
        c.extend_from_slice(lits);
        c.sort_unstable();
        c.dedup();
        let holds =
            c.windows(2).any(|w| w[0] == !w[1]) || c.iter().any(|l| self.values[l.idx()] == 1);
        if !holds {
            c.retain(|l| self.values[l.idx()] != 0);
            self.add_open(&c);
        }
        self.adding = c;
    }

    /// Add a clause of which nothing is decided yet.
    fn add_open(&mut self, c: &[Lit]) {
        match c.len() {
            0 => self.broken = true,
            1 => {
                self.enqueue(c[0], NO_REASON);
                if self.propagate().is_some() {
                    self.broken = true;
                }
            }
            _ => {
                self.attach(c, None);
            }
        }
    }

    /// Add a clause, with the levels it spans if it was learned.
    fn attach(&mut self, lits: &[Lit], lbd: Option<u32>) -> u32 {
        let id = self
            .clauses
            .add(lits, lbd.map(|lbd| (lbd, self.clause_inc)));
        assert!(id < u32::MAX >> 1, "too many clauses");
        let short = lits.len() == 2;
        self.watches[(!lits[0]).idx()].push(Watch::new(id, lits[1], short));
        self.watches[(!lits[1]).idx()].push(Watch::new(id, lits[0], short));
        id
    }

    fn enqueue(&mut self, l: Lit, reason: u32) {
        self.values[l.idx()] = 1;
        self.values[(!l).idx()] = 0;
        let v = l.var();
        self.level[v] = self.trail_lim.len() as u32;
        self.reason[v] = reason;
        self.trail.push(l);
    }

    fn propagate(&mut self) -> Option<u32> {
        while self.qhead < self.trail.len() {
            let p = self.trail[self.qhead];
            self.qhead += 1;
            // `!p` just became false; its watchers are filed under `p`.
            let mut list = std::mem::take(&mut self.watches[p.idx()]);
            let mut keep = 0;
            let mut i = 0;
            let mut conflict = None;
            while i < list.len() {
                let w = list[i];
                i += 1;
                if self.values[w.blocker.idx()] == 1 {
                    list[keep] = w;
                    keep += 1;
                    continue;
                }
                let (first, watch) = if w.short() {
                    (w.blocker, w)
                } else {
                    let at = w.clause() as usize;
                    let len = self.clauses.words[at] as usize;
                    let lits = &mut self.clauses.words[at + HEAD..at + HEAD + len];
                    if lits[0] == (!p).0 {
                        lits.swap(0, 1);
                    }
                    let first = Lit(lits[0]);
                    let watch = Watch {
                        clause: w.clause,
                        blocker: first,
                    };
                    if self.values[first.idx()] == 1 {
                        list[keep] = watch;
                        keep += 1;
                        continue;
                    }
                    let values = &self.values;
                    if let Some(k) = lits[2..].iter().position(|l| values[*l as usize] != 0) {
                        lits.swap(1, k + 2);
                        let other = Lit(lits[1]);
                        self.watches[(!other).idx()].push(watch);
                        continue;
                    }
                    (first, watch)
                };
                list[keep] = watch;
                keep += 1;
                if self.values[first.idx()] == 0 {
                    conflict = Some(w.clause());
                    list.copy_within(i.., keep);
                    keep += list.len() - i;
                    break;
                }
                self.enqueue(first, w.clause());
            }
            list.truncate(keep);
            self.watches[p.idx()] = list;
            if conflict.is_some() {
                self.qhead = self.trail.len();
                return conflict;
            }
        }
        None
    }

    fn bump_var(&mut self, v: usize) {
        self.activity[v] += self.var_inc;
        if self.activity[v] > 1e100 {
            for a in &mut self.activity {
                *a *= 1e-100;
            }
            self.var_inc *= 1e-100;
        }
        self.heap.update(v as u32, &self.activity);
    }

    fn bump_clause(&mut self, c: u32) {
        let inc = self.clause_inc;
        let Some(clause) = self.clauses.learned(c) else {
            return;
        };
        clause.activity += inc;
        if clause.activity > 1e20 {
            for c in &mut self.clauses.learned {
                c.activity *= 1e-20;
            }
            self.clause_inc *= 1e-20;
        }
    }

    /// First-UIP conflict analysis: the learned clause (asserting literal
    /// first) and the level to return to.
    fn analyze(&mut self, conflict: u32) -> (Vec<Lit>, usize) {
        let current = self.trail_lim.len() as u32;
        let mut learned = vec![Lit(0)];
        let mut open = 0usize;
        let mut index = self.trail.len();
        let mut clause = conflict;
        let mut pivot: Option<Lit> = None;
        let mut touched: Vec<usize> = Vec::new();
        loop {
            self.bump_clause(clause);
            let at = clause as usize + HEAD;
            for k in at..at + self.clauses.words[clause as usize] as usize {
                let q = Lit(self.clauses.words[k]);
                if Some(q) == pivot {
                    continue;
                }
                let v = q.var();
                if self.seen[v] || self.level[v] == 0 {
                    continue;
                }
                self.seen[v] = true;
                touched.push(v);
                self.bump_var(v);
                if self.level[v] == current {
                    open += 1;
                } else {
                    learned.push(q);
                }
            }
            let p = loop {
                index -= 1;
                let l = self.trail[index];
                if self.seen[l.var()] {
                    break l;
                }
            };
            open -= 1;
            if open == 0 {
                learned[0] = !p;
                break;
            }
            pivot = Some(p);
            clause = self.reason[p.var()];
        }
        // Drop literals implied by the rest of the clause (local minimisation).
        let mut out = vec![learned[0]];
        for &l in &learned[1..] {
            let r = self.reason[l.var()];
            let redundant = r != NO_REASON
                && self
                    .clauses
                    .lits(r)
                    .all(|q| q.var() == l.var() || self.seen[q.var()] || self.level[q.var()] == 0);
            if !redundant {
                out.push(l);
            }
        }
        for v in touched {
            self.seen[v] = false;
        }
        let mut back = 0;
        if out.len() > 1 {
            let mut max = 1;
            for i in 2..out.len() {
                if self.level[out[i].var()] > self.level[out[max].var()] {
                    max = i;
                }
            }
            out.swap(1, max);
            back = self.level[out[1].var()] as usize;
        }
        (out, back)
    }

    fn backtrack(&mut self, level: usize) {
        if self.trail_lim.len() <= level {
            return;
        }
        let keep = self.trail_lim[level];
        for i in (keep..self.trail.len()).rev() {
            let l = self.trail[i];
            let v = l.var();
            self.values[l.idx()] = UNDEF;
            self.values[(!l).idx()] = UNDEF;
            self.phase[v] = !l.negated();
            self.reason[v] = NO_REASON;
            if self.chosen.as_ref().is_none_or(|c| c[v]) {
                self.heap.insert(v as u32, &self.activity);
            }
        }
        self.trail.truncate(keep);
        self.trail_lim.truncate(level);
        self.qhead = keep;
    }

    fn lbd(&self, lits: &[Lit]) -> u32 {
        let mut levels: Vec<u32> = lits.iter().map(|l| self.level[l.var()]).collect();
        levels.sort_unstable();
        levels.dedup();
        levels.len() as u32
    }

    /// Forget half of the learned clauses. Nothing is decided at that time.
    fn reduce_learned(&mut self) {
        debug_assert!(self.trail_lim.is_empty());
        #[cfg(test)]
        {
            self.reductions += 1;
        }
        // What holds without a decision needs no reason.
        for l in &self.trail {
            self.reason[l.var()] = NO_REASON;
        }
        let learned = &self.clauses.learned;
        let mut ids: Vec<usize> = (0..learned.len()).filter(|i| learned[*i].lbd > 2).collect();
        ids.sort_by(|&a, &b| {
            let (x, y) = (&learned[a], &learned[b]);
            y.lbd.cmp(&x.lbd).then(x.activity.total_cmp(&y.activity))
        });
        let mut keep = vec![true; learned.len()];
        for &i in &ids[..ids.len() / 2] {
            keep[i] = false;
        }
        let moved = self.clauses.retain(&keep);
        for list in &mut self.watches {
            list.retain_mut(|w| {
                let found = moved.binary_search_by_key(&w.clause(), |(from, _)| *from);
                if let Ok(i) = found {
                    *w = Watch::new(moved[i].1, w.blocker, w.short());
                }
                found.is_ok()
            });
        }
    }

    pub fn solve(&mut self, limits: Limits) -> SatResult {
        self.search(None, limits)
    }

    /// Whether the clauses and `goal` can hold together. What is learned stays for the next
    /// question.
    ///
    /// Only the variables of `cone` are decided. All others must follow from them, or be free
    /// whatever values those have. The answer has values for `cone` alone.
    pub fn solve_for(&mut self, goal: Lit, cone: &[u32], limits: Limits) -> SatResult {
        let mut chosen = vec![false; self.num_vars()];
        self.heap.clear();
        for v in cone {
            chosen[*v as usize] = true;
            self.heap.insert(*v, &self.activity);
        }
        self.chosen = Some(chosen);
        let answer = self.search(Some(goal), limits);
        self.chosen = None;
        answer
    }

    fn search(&mut self, goal: Option<Lit>, limits: Limits) -> SatResult {
        if self.broken {
            return self.refuted();
        }
        let mut conflicts = 0u64;
        let mut restart = 1u32;
        let mut until_restart = 100 * luby(restart);
        let mut live_learned = 0usize;
        let mut decisions = 0u32;
        let mut learned_cap = self.learned_cap + self.clauses.count / 4;
        loop {
            if let Some(conflict) = self.propagate() {
                conflicts += 1;
                if self.trail_lim.is_empty() {
                    return self.refuted();
                }
                let (clause, back) = self.analyze(conflict);
                let lbd = self.lbd(&clause);
                self.backtrack(back);
                if let Some(proof) = &mut self.proof {
                    proof.push(clause.clone());
                }
                let first = clause[0];
                if clause.len() == 1 {
                    self.enqueue(first, NO_REASON);
                } else {
                    let id = self.attach(&clause, Some(lbd));
                    self.enqueue(first, id);
                    live_learned += 1;
                }
                self.var_inc /= 0.95;
                self.clause_inc /= 0.999;
                until_restart = until_restart.saturating_sub(1);
                if conflicts >= limits.max_conflicts
                    || (conflicts.is_multiple_of(64) && limits.expired())
                {
                    self.backtrack(0);
                    return SatResult::Unknown;
                }
                continue;
            }
            if until_restart == 0 {
                restart += 1;
                until_restart = 100 * luby(restart);
                self.backtrack(0);
                if limits.expired() {
                    return SatResult::Unknown;
                }
                if live_learned > learned_cap {
                    self.reduce_learned();
                    live_learned /= 2;
                    learned_cap += learned_cap / 10;
                }
                continue;
            }
            // The goal is the first decision, every time that nothing is decided.
            if let Some(goal) = goal
                && self.trail_lim.is_empty()
            {
                match self.values[goal.idx()] {
                    // It cannot hold, but other goals may.
                    0 => return SatResult::Unsat,
                    1 => self.trail_lim.push(self.trail.len()),
                    _ => {
                        self.trail_lim.push(self.trail.len());
                        self.enqueue(goal, NO_REASON);
                    }
                }
                continue;
            }
            let next = loop {
                match self.heap.pop(&self.activity) {
                    Some(v) if self.values[(v as usize) << 1] == UNDEF => break Some(v),
                    Some(_) => {}
                    None => break None,
                }
            };
            let Some(v) = next else {
                let model: Vec<bool> = (0..self.num_vars())
                    .map(|v| self.values[v << 1] == 1)
                    .collect();
                // The answer is only as good as the bookkeeping above: check it.
                // Without all values, only the caller can.
                let ok = goal.is_some()
                    || self
                        .given()
                        .all(|c| c.iter().any(|l| model[l.var()] != l.negated()));
                self.backtrack(0);
                return if ok {
                    SatResult::Sat(model)
                } else {
                    SatResult::Unknown
                };
            };
            // A large formula can go a long time without a conflict.
            decisions = decisions.wrapping_add(1);
            if decisions.is_multiple_of(4096) && limits.expired() {
                self.backtrack(0);
                return SatResult::Unknown;
            }
            let l = Lit::pos(v);
            let l = if self.phase[v as usize] { l } else { !l };
            self.trail_lim.push(self.trail.len());
            self.enqueue(l, NO_REASON);
        }
    }

    fn refuted(&mut self) -> SatResult {
        self.broken = true;
        if let Some(proof) = &mut self.proof {
            proof.push(Vec::new());
        }
        SatResult::Unsat
    }
}

/// The Luby restart sequence 1, 1, 2, 1, 1, 2, 4, …
fn luby(i: u32) -> u64 {
    let mut i = u64::from(i);
    loop {
        let k = 64 - i.leading_zeros();
        if i == (1u64 << k) - 1 {
            return 1u64 << (k - 1);
        }
        i -= (1u64 << (k - 1)) - 1;
    }
}

/// Binary max-heap of variables ordered by activity.
#[derive(Default)]
struct VarHeap {
    heap: Vec<u32>,
    /// Position + 1 of each variable, 0 when absent.
    pos: Vec<u32>,
}

impl VarHeap {
    fn clear(&mut self) {
        for v in self.heap.drain(..) {
            self.pos[v as usize] = 0;
        }
    }

    fn insert(&mut self, v: u32, act: &[f64]) {
        if self.pos.len() <= v as usize {
            self.pos.resize(v as usize + 1, 0);
        }
        if self.pos[v as usize] != 0 {
            return;
        }
        self.heap.push(v);
        self.pos[v as usize] = self.heap.len() as u32;
        self.up(self.heap.len() - 1, act);
    }

    fn update(&mut self, v: u32, act: &[f64]) {
        if let Some(&p) = self.pos.get(v as usize)
            && p != 0
        {
            self.up(p as usize - 1, act);
        }
    }

    fn pop(&mut self, act: &[f64]) -> Option<u32> {
        let top = *self.heap.first()?;
        self.pos[top as usize] = 0;
        let last = self.heap.pop()?;
        if !self.heap.is_empty() {
            self.heap[0] = last;
            self.pos[last as usize] = 1;
            self.down(0, act);
        }
        Some(top)
    }

    fn up(&mut self, mut i: usize, act: &[f64]) {
        while i > 0 {
            let parent = (i - 1) / 2;
            if act[self.heap[i] as usize] <= act[self.heap[parent] as usize] {
                break;
            }
            self.swap(i, parent);
            i = parent;
        }
    }

    fn down(&mut self, mut i: usize, act: &[f64]) {
        loop {
            let mut best = i;
            for c in [2 * i + 1, 2 * i + 2] {
                if c < self.heap.len() && act[self.heap[c] as usize] > act[self.heap[best] as usize]
                {
                    best = c;
                }
            }
            if best == i {
                return;
            }
            self.swap(i, best);
            i = best;
        }
    }

    fn swap(&mut self, a: usize, b: usize) {
        self.heap.swap(a, b);
        self.pos[self.heap[a] as usize] = a as u32 + 1;
        self.pos[self.heap[b] as usize] = b as u32 + 1;
    }
}

#[cfg(test)]
/// Check a refutation by reverse unit propagation: every step must follow from
/// the clauses before it, and the last step must be the empty clause. The
/// propagator is deliberately naive and shares nothing with [`Solver`].
pub fn check_rup(num_vars: usize, clauses: &[Vec<Lit>], proof: &[Vec<Lit>]) -> bool {
    let mut db: Vec<Vec<Lit>> = clauses.to_vec();
    for step in proof {
        let mut value: Vec<Option<bool>> = vec![None; num_vars];
        for l in step {
            value[l.var()] = Some(l.negated());
        }
        let mut conflict = false;
        let mut changed = true;
        while changed && !conflict {
            changed = false;
            for c in &db {
                let mut free = None;
                let mut free_count = 0;
                let mut satisfied = false;
                for l in c {
                    match value[l.var()] {
                        Some(v) if v != l.negated() => {
                            satisfied = true;
                            break;
                        }
                        Some(_) => {}
                        None if free != Some(*l) => {
                            free = Some(*l);
                            free_count += 1;
                        }
                        None => {}
                    }
                }
                if satisfied {
                    continue;
                }
                match (free, free_count) {
                    (None, _) => {
                        conflict = true;
                        break;
                    }
                    (Some(l), 1) => {
                        value[l.var()] = Some(!l.negated());
                        changed = true;
                    }
                    _ => {}
                }
            }
        }
        if !conflict {
            return false;
        }
        db.push(step.clone());
    }
    proof.last().is_some_and(Vec::is_empty)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
    }

    fn solver(vars: usize, clauses: &[Vec<Lit>]) -> Solver {
        let mut s = Solver::new();
        s.log_proof();
        for _ in 0..vars {
            s.new_var();
        }
        for c in clauses {
            s.add_clause(c);
        }
        s
    }

    #[test]
    fn luby_prefix() {
        let got: Vec<u64> = (1..=15).map(luby).collect();
        assert_eq!(got, [1, 1, 2, 1, 1, 2, 4, 1, 1, 2, 1, 1, 2, 4, 8]);
    }

    #[test]
    fn empty_formula_and_empty_clause() {
        assert_eq!(
            solver(0, &[]).solve(Limits::unlimited()),
            SatResult::Sat(vec![])
        );
        let mut s = solver(1, &[vec![]]);
        assert_eq!(s.solve(Limits::unlimited()), SatResult::Unsat);
        assert!(check_rup(1, &s.clauses(), s.proof().unwrap()));
    }

    #[test]
    fn random_3sat_agrees_with_brute_force_and_refutations_check() {
        let mut rng = Rng(0x5EED);
        let (mut sat, mut unsat) = (0, 0);
        for round in 0..1500 {
            let vars = 3 + rng.below(9) as usize;
            // Around the 4.26 clauses/variable threshold, both answers are common.
            let n = vars * (3 + (round % 4)) + rng.below(4) as usize;
            let clauses: Vec<Vec<Lit>> = (0..n)
                .map(|_| {
                    // Mostly ternary, with some units, binaries and wider clauses.
                    let width = if rng.below(12) == 0 {
                        1 + rng.below(5)
                    } else {
                        3
                    };
                    (0..width)
                        .map(|_| {
                            let l = Lit::pos(rng.below(vars as u64) as u32);
                            if rng.below(2) == 0 { l } else { !l }
                        })
                        .collect()
                })
                .collect();
            let brute = (0..1u32 << vars).any(|m| {
                clauses
                    .iter()
                    .all(|c| c.iter().any(|l| (m >> l.var() & 1 == 1) != l.negated()))
            });
            let mut s = solver(vars, &clauses);
            match s.solve(Limits::unlimited()) {
                SatResult::Sat(model) => {
                    assert!(brute, "solver found a model brute force did not");
                    assert!(
                        clauses
                            .iter()
                            .all(|c| c.iter().any(|l| model[l.var()] != l.negated()))
                    );
                    sat += 1;
                }
                SatResult::Unsat => {
                    assert!(!brute, "UNSAT answer on a satisfiable formula: {clauses:?}");
                    assert!(check_rup(vars, &s.clauses(), s.proof().unwrap()));
                    unsat += 1;
                }
                SatResult::Unknown => panic!("no limit was set"),
            }
        }
        assert!(sat > 200 && unsat > 200, "sat={sat} unsat={unsat}");
    }

    fn pigeonhole(pigeons: usize, holes: usize) -> (usize, Vec<Vec<Lit>>) {
        let at = |p: usize, h: usize| Lit::pos((p * holes + h) as u32);
        let mut clauses: Vec<Vec<Lit>> = (0..pigeons)
            .map(|p| (0..holes).map(|h| at(p, h)).collect())
            .collect();
        for h in 0..holes {
            for a in 0..pigeons {
                for b in a + 1..pigeons {
                    clauses.push(vec![!at(a, h), !at(b, h)]);
                }
            }
        }
        (pigeons * holes, clauses)
    }

    #[test]
    fn pigeonhole_is_unsat_with_a_checked_refutation() {
        // Resolution needs exponentially many steps here, so learning, restarts,
        // and clause deletion are all exercised.
        for n in 2..=6 {
            let (vars, clauses) = pigeonhole(n + 1, n);
            let mut s = solver(vars, &clauses);
            assert_eq!(s.solve(Limits::unlimited()), SatResult::Unsat, "PHP({n})");
            assert!(
                check_rup(vars, &s.clauses(), s.proof().unwrap()),
                "PHP({n})"
            );
        }
        let (vars, clauses) = pigeonhole(7, 7);
        assert!(matches!(
            solver(vars, &clauses).solve(Limits::unlimited()),
            SatResult::Sat(_)
        ));
    }

    #[test]
    fn forgetting_clauses_changes_no_answer() {
        let mut rng = Rng(77);
        let mut reductions = 0;
        for round in 0..40 {
            let vars = 100;
            let clauses: Vec<Vec<Lit>> = (0..370 + 2 * round)
                .map(|_| {
                    let width = if rng.below(8) == 0 { 2 } else { 3 };
                    let lit = |rng: &mut Rng| {
                        let l = Lit::pos(rng.below(vars) as u32);
                        if rng.below(2) == 0 { l } else { !l }
                    };
                    (0..width).map(|_| lit(&mut rng)).collect()
                })
                .collect();
            let known = solver(vars as usize, &clauses).solve(Limits::unlimited());
            let mut s = solver(vars as usize, &clauses);
            // Nothing is kept for long, not even for the length of the formula.
            s.learned_cap = 0;
            let mut max_conflicts = 0;
            let answer = loop {
                max_conflicts += 20;
                let limits = Limits {
                    deadline: None,
                    max_conflicts,
                };
                // Each time from the start, with what is still there of the learned clauses.
                match s.solve(limits) {
                    SatResult::Unknown => {}
                    answer => break answer,
                }
                s.reduce_learned();
            };
            match (&known, &answer) {
                (SatResult::Sat(_), SatResult::Sat(_)) => {}
                (SatResult::Unsat, SatResult::Unsat) => {
                    assert!(check_rup(vars as usize, &s.clauses(), s.proof().unwrap()));
                }
                other => panic!("{other:?}"),
            }
            reductions += s.reductions;
        }
        let (vars, clauses) = pigeonhole(8, 7);
        let mut s = solver(vars, &clauses);
        s.learned_cap = 0;
        assert_eq!(s.solve(Limits::unlimited()), SatResult::Unsat);
        reductions += s.reductions;
        assert!(reductions > 40, "{reductions}");
    }

    #[test]
    fn parity_chain_is_unsat() {
        // x0 ^ x1 ^ … = 0 and = 1 through two independently ordered chains.
        let n = 14;
        let mut s = Solver::new();
        s.log_proof();
        let xs: Vec<Lit> = (0..n).map(|_| s.new_var()).collect();
        let chain = |s: &mut Solver, order: &[Lit]| {
            let mut acc = order[0];
            for &x in &order[1..] {
                let o = s.new_var();
                s.add_clause(&[!o, acc, x]);
                s.add_clause(&[!o, !acc, !x]);
                s.add_clause(&[o, !acc, x]);
                s.add_clause(&[o, acc, !x]);
                acc = o;
            }
            acc
        };
        let a = chain(&mut s, &xs);
        let shuffled: Vec<Lit> = (0..n).map(|i| xs[(i * 5 + 3) % n]).collect();
        let b = chain(&mut s, &shuffled);
        s.add_clause(&[a]);
        s.add_clause(&[!b]);
        assert_eq!(s.solve(Limits::unlimited()), SatResult::Unsat);
        assert!(check_rup(s.num_vars(), &s.clauses(), s.proof().unwrap()));
    }

    #[test]
    fn rup_checker_rejects_a_bogus_refutation() {
        let clauses = vec![vec![Lit::pos(0), Lit::pos(1)]];
        assert!(!check_rup(2, &clauses, &[vec![]]));
        assert!(!check_rup(2, &clauses, &[vec![Lit::pos(0)], vec![]]));
        assert!(!check_rup(2, &clauses, &[]));
    }

    #[test]
    fn limits_yield_unknown_not_an_answer() {
        let (vars, clauses) = pigeonhole(10, 9);
        let mut s = solver(vars, &clauses);
        let limits = Limits {
            deadline: None,
            max_conflicts: 50,
        };
        assert_eq!(s.solve(limits), SatResult::Unknown);
    }
}
