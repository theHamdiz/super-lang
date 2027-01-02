//! Bit-blasting of [`Bank`] terms to CNF, and the decision procedure on top.

use super::bv::{Bank, Model, Node, Term};
use super::hash::HashMap;
use super::parts::{conjuncts, groups, variables};
use super::sat::{Limits, Lit, SatResult, Solver};

mod float;

/// Whether a boolean term has a satisfying assignment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// A model, already confirmed by evaluating the term under it.
    Sat(Model),
    Unsat {
        /// The simplifier reduced the term to `false`; no search was needed.
        by_rewriting: bool,
    },
    Unknown,
}

/// Formulas past this many gates are given up on instead of exhausting memory.
const MAX_GATES: usize = 1_500_000;

/// Decide satisfiability of the boolean term `goal`.
pub fn decide(bank: &Bank, goal: Term, limits: Limits) -> Decision {
    match bank.as_bool(goal) {
        Some(false) => return Decision::Unsat { by_rewriting: true },
        Some(true) => return Decision::Sat(Model::default()),
        None => {}
    }
    let mut groups = groups(bank, &conjuncts(bank, &[goal]));
    if let [all] = &groups[..] {
        return decide_together(bank, all, limits);
    }
    // One that cannot hold is enough, so begin with the easy ones.
    groups.sort_by_cached_key(|g| bank.postorder(g).len());
    let (bvs, bools) = bank.var_counts();
    let mut whole = Model {
        bv: vec![0; bvs],
        bools: vec![false; bools],
    };
    let mut unknown = false;
    for group in &groups {
        let model = match decide_together(bank, group, limits) {
            Decision::Sat(model) => model,
            Decision::Unknown => {
                unknown = true;
                continue;
            }
            unsat @ Decision::Unsat { .. } => return unsat,
        };
        for v in variables(bank, group) {
            match bank.node(v) {
                Node::BoolVar(i) => whole.bools[*i as usize] = model.bools[*i as usize],
                Node::Var(i) | Node::Digit(i) => whole.bv[*i as usize] = model.bv[*i as usize],
                _ => {}
            }
        }
    }
    if !unknown && bank.eval(goal, &whole) == 1 {
        Decision::Sat(whole)
    } else {
        Decision::Unknown
    }
}

/// Whether all of `goals` can hold together.
fn decide_together(bank: &Bank, goals: &[Term], limits: Limits) -> Decision {
    let mut blaster = Blaster::new(bank);
    for goal in goals {
        let Some(root) = blaster.assert_goal(*goal, limits) else {
            return Decision::Unknown;
        };
        blaster.solver.add_clause(&[root]);
    }
    match blaster.solver.solve(limits) {
        SatResult::Unsat => Decision::Unsat {
            by_rewriting: false,
        },
        SatResult::Unknown => Decision::Unknown,
        SatResult::Sat(assignment) => {
            let model = blaster.model(&assignment);
            // The circuits and the evaluator are independent readings of each
            // operation. If they disagree, there is no answer to give.
            if goals.iter().all(|goal| bank.eval(*goal, &model) == 1) {
                Decision::Sat(model)
            } else {
                Decision::Unknown
            }
        }
    }
}

/// Circuits that stay from one question to the next, with what the solver learned about them.
#[derive(Default)]
pub struct Session {
    kept: Option<Circuits>,
}

/// Start over with circuits larger than this: every question propagates through all of them.
const MAX_KEPT: usize = 60_000;
const MAX_KEPT_CLAUSES: usize = 300_000;

impl Session {
    /// The same as [`decide`], and quicker for many questions with the same parts.
    pub fn decide(&mut self, bank: &Bank, goal: Term, limits: Limits) -> Decision {
        match bank.as_bool(goal) {
            Some(false) => return Decision::Unsat { by_rewriting: true },
            Some(true) => return Decision::Sat(Model::default()),
            None => {}
        }
        let kept = self
            .kept
            .take()
            .filter(|c| c.gates <= MAX_KEPT && c.solver.num_clauses() <= MAX_KEPT_CLAUSES);
        let mut blaster = match kept {
            Some(circuits) => Blaster { bank, circuits },
            None => Blaster::new(bank),
        };
        let answer = blaster.ask(goal, limits);
        self.kept = Some(blaster.circuits);
        answer
    }
}

struct Blaster<'a> {
    bank: &'a Bank,
    circuits: Circuits,
}

impl std::ops::Deref for Blaster<'_> {
    type Target = Circuits;

    fn deref(&self) -> &Circuits {
        &self.circuits
    }
}

impl std::ops::DerefMut for Blaster<'_> {
    fn deref_mut(&mut self) -> &mut Circuits {
        &mut self.circuits
    }
}

struct Circuits {
    solver: Solver,
    yes: Lit,
    ands: HashMap<(Lit, Lit), Lit>,
    xors: HashMap<(Lit, Lit), Lit>,
    gates: usize,
    /// The inputs of the gate that gives a variable its value.
    inputs: Vec<Option<(Lit, Lit)>>,
    bools: HashMap<Term, Lit>,
    bvs: HashMap<Term, Vec<Lit>>,
    bv_inputs: HashMap<u32, Vec<Lit>>,
    bool_inputs: HashMap<u32, Lit>,
}

impl<'a> Blaster<'a> {
    fn new(bank: &'a Bank) -> Self {
        let mut solver = Solver::new();
        let yes = solver.new_var();
        solver.add_clause(&[yes]);
        let circuits = Circuits {
            solver,
            yes,
            ands: HashMap::default(),
            xors: HashMap::default(),
            gates: 0,
            inputs: Vec::new(),
            bools: HashMap::default(),
            bvs: HashMap::default(),
            bv_inputs: HashMap::default(),
            bool_inputs: HashMap::default(),
        };
        Self { bank, circuits }
    }

    fn ask(&mut self, goal: Term, limits: Limits) -> Decision {
        let Some(root) = self.assert_goal(goal, limits) else {
            return Decision::Unknown;
        };
        let cone = self.cone(root);
        match self.solver.solve_for(root, &cone, limits) {
            SatResult::Unsat => Decision::Unsat {
                by_rewriting: false,
            },
            SatResult::Unknown => Decision::Unknown,
            SatResult::Sat(assignment) => {
                let model = self.model(&assignment);
                // As in `decide`. Here it also stands for the check of all clauses.
                if self.bank.eval(goal, &model) == 1 {
                    Decision::Sat(model)
                } else {
                    Decision::Unknown
                }
            }
        }
    }

    /// Every variable that `root` depends on.
    fn cone(&self, root: Lit) -> Vec<u32> {
        let mut seen = vec![false; self.solver.num_vars()];
        let mut out = Vec::new();
        let mut open = vec![root];
        while let Some(l) = open.pop() {
            if std::mem::replace(&mut seen[l.var()], true) {
                continue;
            }
            out.push(l.var() as u32);
            if let Some(Some((a, b))) = self.inputs.get(l.var()) {
                open.extend([*a, *b]);
            }
        }
        out
    }

    /// A variable whose value follows from `a` and `b`.
    fn gate(&mut self, a: Lit, b: Lit) -> Lit {
        let o = self.solver.new_var();
        self.inputs.resize(o.var(), None);
        self.inputs.push(Some((a, b)));
        self.gates += 1;
        o
    }

    fn model(&self, assignment: &[bool]) -> Model {
        let value = |l: &Lit| assignment[l.var()] != l.negated();
        let (bvs, bools) = self.bank.var_counts();
        let mut model = Model {
            bv: vec![0; bvs],
            bools: vec![false; bools],
        };
        for (i, bits) in &self.bv_inputs {
            model.bv[*i as usize] = bits
                .iter()
                .enumerate()
                .fold(0, |acc, (k, l)| acc | u64::from(value(l)) << k);
        }
        for (i, l) in &self.bool_inputs {
            model.bools[*i as usize] = value(l);
        }
        model
    }

    /// The terms of `goal` without a circuit, children first.
    fn new_terms(&self, goal: Term) -> Vec<Term> {
        let known = |t: &Term| self.bools.contains_key(t) || self.bvs.contains_key(t);
        self.bank.postorder_except(&[goal], known)
    }

    /// The literal for `goal`, or `None` when a limit was hit.
    fn assert_goal(&mut self, goal: Term, limits: Limits) -> Option<Lit> {
        for t in self.new_terms(goal) {
            if self.gates > MAX_GATES
                || limits
                    .deadline
                    .is_some_and(|d| std::time::Instant::now() >= d)
            {
                return None;
            }
            if self.bank.is_bool(t) {
                let l = self.bool_term(t);
                self.bools.insert(t, l);
            } else {
                let bits = self.bv_term(t);
                self.bvs.insert(t, bits);
            }
        }
        Some(self.bools[&goal])
    }

    // ---- gates ----------------------------------------------------------

    fn and(&mut self, a: Lit, b: Lit) -> Lit {
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        if a == b || b == self.yes {
            return a;
        }
        if a == self.yes {
            return b;
        }
        if a == !b || a == !self.yes || b == !self.yes {
            return !self.yes;
        }
        if let Some(&o) = self.ands.get(&(a, b)) {
            return o;
        }
        let o = self.gate(a, b);
        self.solver.add_clause(&[!o, a]);
        self.solver.add_clause(&[!o, b]);
        self.solver.add_clause(&[o, !a, !b]);
        self.ands.insert((a, b), o);
        o
    }

    fn or(&mut self, a: Lit, b: Lit) -> Lit {
        !self.and(!a, !b)
    }

    fn xor(&mut self, a: Lit, b: Lit) -> Lit {
        // Normalise to positive inputs so sharing sees through negation.
        let flip = a.negated() != b.negated();
        let (a, b) = (
            if a.negated() { !a } else { a },
            if b.negated() { !b } else { b },
        );
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        let o = if a == b {
            !self.yes
        } else if a == self.yes {
            !b
        } else if b == self.yes {
            !a
        } else if let Some(&o) = self.xors.get(&(a, b)) {
            o
        } else {
            let o = self.gate(a, b);
            self.solver.add_clause(&[!o, a, b]);
            self.solver.add_clause(&[!o, !a, !b]);
            self.solver.add_clause(&[o, !a, b]);
            self.solver.add_clause(&[o, a, !b]);
            self.xors.insert((a, b), o);
            o
        };
        if flip { !o } else { o }
    }

    fn mux(&mut self, c: Lit, a: Lit, b: Lit) -> Lit {
        if a == b {
            return a;
        }
        let x = self.and(c, a);
        let y = self.and(!c, b);
        self.or(x, y)
    }

    fn mux_bits(&mut self, c: Lit, a: &[Lit], b: &[Lit]) -> Vec<Lit> {
        a.iter().zip(b).map(|(x, y)| self.mux(c, *x, *y)).collect()
    }

    /// `a + b + carry`, with the carry out.
    fn adder(&mut self, a: &[Lit], b: &[Lit], mut carry: Lit) -> (Vec<Lit>, Lit) {
        let mut out = Vec::with_capacity(a.len());
        for (&x, &y) in a.iter().zip(b) {
            let half = self.xor(x, y);
            out.push(self.xor(half, carry));
            let both = self.and(x, y);
            let through = self.and(half, carry);
            carry = self.or(both, through);
        }
        (out, carry)
    }

    fn negate_if(&mut self, c: Lit, a: &[Lit]) -> Vec<Lit> {
        let flipped: Vec<Lit> = a.iter().map(|x| self.xor(*x, c)).collect();
        let zero = vec![!self.yes; a.len()];
        self.adder(&flipped, &zero, c).0
    }

    fn const_bits(&self, v: u64) -> Vec<Lit> {
        (0..self.bank.width())
            .map(|i| if v >> i & 1 == 1 { self.yes } else { !self.yes })
            .collect()
    }

    fn shifted_left(&self, a: &[Lit], k: usize) -> Vec<Lit> {
        let mut out = vec![!self.yes; k];
        out.extend_from_slice(&a[..a.len() - k]);
        out
    }

    fn multiply(&mut self, a: &[Lit], b: &[Lit]) -> Vec<Lit> {
        let mut acc = self.const_bits(0);
        for (k, &bit) in b.iter().enumerate() {
            if bit == !self.yes {
                continue;
            }
            let row: Vec<Lit> = self
                .shifted_left(a, k)
                .into_iter()
                .map(|x| self.and(x, bit))
                .collect();
            let no = !self.yes;
            acc = self.adder(&acc, &row, no).0;
        }
        acc
    }

    /// Unsigned restoring division. A zero divisor gives quotient all-ones and
    /// remainder `a`, matching `Bank::eval`.
    fn divide(&mut self, a: &[Lit], b: &[Lit]) -> (Vec<Lit>, Vec<Lit>) {
        let w = a.len();
        let mut wide_b = b.to_vec();
        wide_b.push(!self.yes);
        let not_b: Vec<Lit> = wide_b.iter().map(|x| !*x).collect();
        let mut rem = vec![!self.yes; w + 1];
        let mut quot = vec![!self.yes; w];
        for i in (0..w).rev() {
            rem.pop();
            rem.insert(0, a[i]);
            let yes = self.yes;
            let (diff, no_borrow) = self.adder(&rem, &not_b, yes);
            quot[i] = no_borrow;
            rem = self.mux_bits(no_borrow, &diff, &rem);
        }
        rem.truncate(w);
        (quot, rem)
    }

    /// The same for a divisor that is known. The remainder is never wider than the divisor.
    fn divide_by(&mut self, a: &[Lit], k: u64) -> (Vec<Lit>, Vec<Lit>) {
        let (no, w) = (!self.yes, a.len());
        if k.is_power_of_two() {
            let k = k.trailing_zeros() as usize;
            let mut quot = a[k..].to_vec();
            quot.resize(w, no);
            let mut rem = a[..k].to_vec();
            rem.resize(w, no);
            return (quot, rem);
        }
        let bits = (u64::BITS - k.leading_zeros()) as usize;
        let not_k: Vec<Lit> = (0..=bits)
            .map(|i| {
                if k.checked_shr(i as u32).unwrap_or(0) & 1 == 1 {
                    no
                } else {
                    self.yes
                }
            })
            .collect();
        let mut rem = vec![no; bits + 1];
        let mut quot = vec![no; w];
        for i in (0..w).rev() {
            // It was less than `k`, so its highest bit is zero.
            rem.pop();
            rem.insert(0, a[i]);
            let yes = self.yes;
            let (diff, no_borrow) = self.adder(&rem, &not_k, yes);
            quot[i] = no_borrow;
            rem = self.mux_bits(no_borrow, &diff, &rem);
        }
        rem.resize(w, no);
        (quot, rem)
    }

    fn signed_divide_by(&mut self, a: &[Lit], k: i64, want_rem: bool) -> Vec<Lit> {
        let sign = a[a.len() - 1];
        let size = self.negate_if(sign, a);
        let (q, r) = self.divide_by(&size, k.unsigned_abs());
        if want_rem {
            self.negate_if(sign, &r)
        } else {
            self.negate_if(if k < 0 { !sign } else { sign }, &q)
        }
    }

    fn signed_divide(&mut self, a: &[Lit], b: &[Lit], want_rem: bool) -> Vec<Lit> {
        let (sa, sb) = (a[a.len() - 1], b[b.len() - 1]);
        let (ma, mb) = (self.negate_if(sa, a), self.negate_if(sb, b));
        let (q, r) = self.divide(&ma, &mb);
        if want_rem {
            self.negate_if(sa, &r)
        } else {
            let sign = self.xor(sa, sb);
            self.negate_if(sign, &q)
        }
    }

    /// Barrel shifter. `fill` is shifted in; `left` picks the direction.
    fn shift(&mut self, a: &[Lit], s: &[Lit], fill: Lit, left: bool) -> Vec<Lit> {
        let w = a.len();
        let mut cur = a.to_vec();
        for (stage, &bit) in s.iter().enumerate().take(w.trailing_zeros() as usize) {
            let k = 1usize << stage;
            let moved: Vec<Lit> = (0..w)
                .map(|i| {
                    if left {
                        if i >= k { cur[i - k] } else { fill }
                    } else if i + k < w {
                        cur[i + k]
                    } else {
                        fill
                    }
                })
                .collect();
            cur = self.mux_bits(bit, &moved, &cur);
        }
        cur
    }

    // ---- terms ----------------------------------------------------------

    fn bool_term(&mut self, t: Term) -> Lit {
        match self.bank.node(t).clone() {
            Node::True => self.yes,
            Node::False => !self.yes,
            Node::BoolVar(i) => {
                let l = self.solver.new_var();
                self.bool_inputs.insert(i, l);
                l
            }
            Node::Not(a) => !self.bools[&a],
            Node::And(a, b) => self.and(self.bools[&a], self.bools[&b]),
            Node::BoolEq(a, b) => !self.xor(self.bools[&a], self.bools[&b]),
            Node::Eq(a, b) => {
                let (a, b) = (self.bvs[&a].clone(), self.bvs[&b].clone());
                let mut acc = self.yes;
                for (x, y) in a.into_iter().zip(b) {
                    let same = !self.xor(x, y);
                    acc = self.and(acc, same);
                }
                acc
            }
            Node::Slt(a, b) => {
                let (mut a, b) = (self.bvs[&a].clone(), self.bvs[&b].clone());
                let mut nb: Vec<Lit> = b.iter().map(|x| !*x).collect();
                // Flip the sign bits to compare as unsigned; then `a < b` is a
                // borrow out of `a - b`.
                let top = a.len() - 1;
                a[top] = !a[top];
                nb[top] = !nb[top];
                let yes = self.yes;
                let (_, no_borrow) = self.adder(&a, &nb, yes);
                !no_borrow
            }
            Node::Ite(c, a, b) => self.mux(self.bools[&c], self.bools[&a], self.bools[&b]),
            Node::FLt(a, b) => {
                let (a, b) = (self.bvs[&a].clone(), self.bvs[&b].clone());
                self.float_less(&a, &b)
            }
            Node::FEq(a, b) => {
                let (a, b) = (self.bvs[&a].clone(), self.bvs[&b].clone());
                self.float_equal(&a, &b)
            }
            other => unreachable!("not a boolean term: {other:?}"),
        }
    }

    fn bv_term(&mut self, t: Term) -> Vec<Lit> {
        let get = |s: &Self, t: Term| s.bvs[&t].clone();
        match self.bank.node(t).clone() {
            Node::Digit(i) => {
                let mut bits: Vec<Lit> = (0..4).map(|_| self.solver.new_early_var()).collect();
                self.solver.add_clause(&[!bits[3], !bits[2]]);
                self.solver.add_clause(&[!bits[3], !bits[1]]);
                bits.resize(self.bank.width() as usize, !self.yes);
                self.bv_inputs.insert(i, bits.clone());
                bits
            }
            Node::Var(i) => {
                let bits: Vec<Lit> = (0..self.bank.width())
                    .map(|_| self.solver.new_var())
                    .collect();
                self.bv_inputs.insert(i, bits.clone());
                bits
            }
            Node::Lin(terms, c) => self.linear(&terms, c),
            Node::Mul(a, b) => {
                let (a, b) = (get(self, a), get(self, b));
                self.multiply(&a, &b)
            }
            Node::Sdiv(a, b) => {
                if let Some(k @ (..=-1 | 1..)) = self.bank.as_const(b) {
                    let a = get(self, a);
                    return self.signed_divide_by(&a, k, false);
                }
                let (a, b) = (get(self, a), get(self, b));
                self.signed_divide(&a, &b, false)
            }
            Node::Srem(a, b) => {
                if let Some(k @ (..=-1 | 1..)) = self.bank.as_const(b) {
                    let a = get(self, a);
                    return self.signed_divide_by(&a, k, true);
                }
                let (a, b) = (get(self, a), get(self, b));
                self.signed_divide(&a, &b, true)
            }
            Node::BvAnd(a, b) => {
                let (a, b) = (get(self, a), get(self, b));
                a.iter().zip(&b).map(|(x, y)| self.and(*x, *y)).collect()
            }
            Node::BvOr(a, b) => {
                let (a, b) = (get(self, a), get(self, b));
                a.iter().zip(&b).map(|(x, y)| self.or(*x, *y)).collect()
            }
            Node::BvXor(a, b) => {
                let (a, b) = (get(self, a), get(self, b));
                a.iter().zip(&b).map(|(x, y)| self.xor(*x, *y)).collect()
            }
            Node::Shl(a, s) => {
                let (a, s) = (get(self, a), get(self, s));
                self.shift(&a, &s, !self.yes, true)
            }
            Node::Lshr(a, s) => {
                let (a, s) = (get(self, a), get(self, s));
                self.shift(&a, &s, !self.yes, false)
            }
            Node::Ashr(a, s) => {
                let (a, s) = (get(self, a), get(self, s));
                let sign = a[a.len() - 1];
                self.shift(&a, &s, sign, false)
            }
            Node::Ite(c, a, b) => {
                let (c, a, b) = (self.bools[&c], get(self, a), get(self, b));
                self.mux_bits(c, &a, &b)
            }
            Node::FFromInt(a) => {
                let a = get(self, a);
                self.float_of_int(&a)
            }
            Node::FAdd(a, b) => {
                let (a, b) = (get(self, a), get(self, b));
                self.float_add(&a, &b)
            }
            Node::FMul(a, b) => {
                let (a, b) = (get(self, a), get(self, b));
                self.float_mul(&a, &b)
            }
            Node::FDiv(a, b) => {
                let (a, b) = (get(self, a), get(self, b));
                self.float_div(&a, &b)
            }
            other => unreachable!("not a bitvector term: {other:?}"),
        }
    }

    fn linear(&mut self, terms: &[(Term, u64)], constant: u64) -> Vec<Lit> {
        let mask = self.bank.mask();
        let mut left: Vec<(Term, u64)> = terms.to_vec();
        let mut rows = Vec::new();
        // Digits of a number: every step of `(a * 10 + b) * 10 + c` is only two additions.
        while let Some((t, k)) = left.pop() {
            let mut chain = vec![(t, k)];
            for up in [false, true] {
                while let Some(&(_, k)) = if up { chain.last() } else { chain.first() } {
                    let next = left.iter().position(|(_, other)| match up {
                        true => *other == k.wrapping_mul(10) & mask,
                        false => other.wrapping_mul(10) & mask == k,
                    });
                    match next.map(|at| left.swap_remove(at)) {
                        Some(next) if up => chain.push(next),
                        Some(next) => chain.insert(0, next),
                        None => break,
                    }
                }
            }
            if chain.len() < 3 {
                rows.extend(chain.iter().map(|(t, k)| (self.bvs[t].clone(), *k)));
                continue;
            }
            let no = !self.yes;
            let mut acc = self.bvs[&chain[chain.len() - 1].0].clone();
            for (t, _) in chain.iter().rev().skip(1) {
                let (eight, two) = (self.shifted_left(&acc, 3), self.shifted_left(&acc, 1));
                let ten = self.adder(&eight, &two, no).0;
                let digit = self.bvs[t].clone();
                acc = self.adder(&ten, &digit, no).0;
            }
            rows.push((acc, chain[0].1));
        }
        self.scaled_sum(&rows, constant & mask)
    }

    fn scaled_sum(&mut self, terms: &[(Vec<Lit>, u64)], constant: u64) -> Vec<Lit> {
        let mask = self.bank.mask();
        let mut constant = constant;
        let mut acc: Option<Vec<Lit>> = None;
        for (bits, k) in terms {
            let mut bits = bits.clone();
            let mut k = *k;
            // `-m * x == m * !x + m`, which is far fewer partial products.
            let minus = k.wrapping_neg() & mask;
            if minus.count_ones() < k.count_ones() {
                bits.iter_mut().for_each(|b| *b = !*b);
                constant = constant.wrapping_add(minus) & mask;
                k = minus;
            }
            for i in 0..self.bank.width() as usize {
                if k >> i & 1 == 0 {
                    continue;
                }
                let row = self.shifted_left(&bits, i);
                acc = Some(match acc {
                    None => row,
                    Some(prev) => {
                        let no = !self.yes;
                        self.adder(&prev, &row, no).0
                    }
                });
            }
        }
        match acc {
            None => self.const_bits(constant),
            Some(acc) if constant == 0 => acc,
            Some(acc) => {
                let (c, no) = (self.const_bits(constant), !self.yes);
                self.adder(&acc, &c, no).0
            }
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub struct Rng(pub u64);
    impl Rng {
        pub fn below(&mut self, n: u64) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            (z ^ (z >> 31)) % n
        }
    }

    fn valid(b: &mut Bank, claim: Term) -> Decision {
        let negated = b.not(claim);
        decide(b, negated, Limits::unlimited())
    }

    /// Reference semantics written directly over `i64`, sharing no code with
    /// the bank: what the VM would compute at this width.
    #[derive(Clone, Debug)]
    enum Tree {
        X,
        Y,
        K(i64),
        Bin(u8, Box<Tree>, Box<Tree>),
        If(Box<Cond>, Box<Tree>, Box<Tree>),
    }

    #[derive(Clone, Debug)]
    struct Cond(u8, Tree, Tree);

    fn wrap(v: i64, w: u32) -> i64 {
        let s = 64 - w;
        (v << s) >> s
    }

    fn tree(r: &mut Rng, depth: u32) -> Tree {
        match r.below(if depth == 0 { 3 } else { 10 }) {
            0 => Tree::X,
            1 => Tree::Y,
            2 => Tree::K(r.below(16) as i64 - 8),
            3 => Tree::If(
                Box::new(cond(r, depth - 1)),
                Box::new(tree(r, depth - 1)),
                Box::new(tree(r, depth - 1)),
            ),
            _ => Tree::Bin(
                r.below(11) as u8,
                Box::new(tree(r, depth - 1)),
                Box::new(tree(r, depth - 1)),
            ),
        }
    }

    fn cond(r: &mut Rng, depth: u32) -> Cond {
        Cond(r.below(4) as u8, tree(r, depth), tree(r, depth))
    }

    /// `None` when a division by zero is evaluated.
    fn run(t: &Tree, x: i64, y: i64, w: u32) -> Option<i64> {
        Some(match t {
            Tree::X => x,
            Tree::Y => y,
            Tree::K(k) => wrap(*k, w),
            Tree::If(c, a, b) => {
                // Both sides are evaluated so that a zero divisor anywhere is
                // reported, as the guard term below does.
                let (c, a, b) = (holds(c, x, y, w)?, run(a, x, y, w)?, run(b, x, y, w)?);
                if c { a } else { b }
            }
            Tree::Bin(op, a, b) => {
                let (a, b) = (run(a, x, y, w)?, run(b, x, y, w)?);
                let s = b as u32 & (w - 1);
                let ua = a as u64 & (u64::MAX >> (64 - w));
                wrap(
                    match op {
                        0 => a.wrapping_add(b),
                        1 => a.wrapping_sub(b),
                        2 => a.wrapping_mul(b),
                        3 if b == 0 => return None,
                        3 => a.wrapping_div(b),
                        4 if b == 0 => return None,
                        4 => a.wrapping_rem(b),
                        5 => a & b,
                        6 => a | b,
                        7 => a ^ b,
                        8 => a << s,
                        9 => (ua >> s) as i64,
                        _ => a >> s,
                    },
                    w,
                )
            }
        })
    }

    fn holds(c: &Cond, x: i64, y: i64, w: u32) -> Option<bool> {
        let (a, b) = (run(&c.1, x, y, w)?, run(&c.2, x, y, w)?);
        Some(match c.0 {
            0 => a == b,
            1 => a != b,
            2 => a < b,
            _ => a <= b,
        })
    }

    fn build(b: &mut Bank, t: &Tree, x: Term, y: Term, guard: &mut Term) -> Term {
        match t {
            Tree::X => x,
            Tree::Y => y,
            Tree::K(k) => b.constant(*k),
            Tree::If(c, p, q) => {
                let c = build_cond(b, c, x, y, guard);
                let p = build(b, p, x, y, guard);
                let q = build(b, q, x, y, guard);
                b.ite(c, p, q)
            }
            Tree::Bin(op, p, q) => {
                let p = build(b, p, x, y, guard);
                let q = build(b, q, x, y, guard);
                if matches!(op, 3 | 4) {
                    let zero = b.constant(0);
                    let is_zero = b.eq(q, zero);
                    let ok = b.not(is_zero);
                    *guard = b.and(*guard, ok);
                }
                match op {
                    0 => b.add(p, q),
                    1 => b.sub(p, q),
                    2 => b.mul(p, q),
                    3 => b.sdiv(p, q),
                    4 => b.srem(p, q),
                    5 => b.bv_and(p, q),
                    6 => b.bv_or(p, q),
                    7 => b.bv_xor(p, q),
                    8 => b.shl(p, q),
                    9 => b.lshr(p, q),
                    _ => b.ashr(p, q),
                }
            }
        }
    }

    fn build_cond(b: &mut Bank, c: &Cond, x: Term, y: Term, guard: &mut Term) -> Term {
        let p = build(b, &c.1, x, y, guard);
        let q = build(b, &c.2, x, y, guard);
        match c.0 {
            0 => b.eq(p, q),
            1 => {
                let e = b.eq(p, q);
                b.not(e)
            }
            2 => b.slt(p, q),
            _ => b.sle(p, q),
        }
    }

    /// A condition over two terms, for other tests.
    pub fn random_cond(b: &mut Bank, r: &mut Rng, x: Term, y: Term) -> Term {
        let c = cond(r, 2);
        let mut guard = b.boolean(true);
        build_cond(b, &c, x, y, &mut guard)
    }

    #[test]
    fn random_formulas_agree_with_brute_force_at_narrow_widths() {
        let mut r = Rng(0xD1FF);
        let (mut sat, mut unsat) = (0, 0);
        for round in 0..1200 {
            let w = if round % 6 == 0 { 8 } else { 4 };
            let c = cond(&mut r, 3);
            let mut b = Bank::new(w);
            let (x, y) = (b.var(), b.var());
            let mut guard = b.boolean(true);
            let claim = build_cond(&mut b, &c, x, y, &mut guard);
            let goal = b.and(guard, claim);
            let half = 1i64 << (w - 1);
            let brute = (-half..half)
                .flat_map(|x| (-half..half).map(move |y| (x, y)))
                .find(|&(x, y)| holds(&c, x, y, w) == Some(true));
            match decide(&b, goal, Limits::unlimited()) {
                Decision::Sat(m) => {
                    let (x, y) = (
                        b.signed(m.bv.first().copied().unwrap_or(0)),
                        b.signed(m.bv.get(1).copied().unwrap_or(0)),
                    );
                    assert_eq!(holds(&c, x, y, w), Some(true), "bad model for {c:?} at {w}");
                    sat += 1;
                }
                Decision::Unsat { .. } => {
                    assert_eq!(brute, None, "wrong UNSAT for {c:?} at width {w}");
                    unsat += 1;
                }
                Decision::Unknown => panic!("circuit and evaluator disagree on {c:?}"),
            }
        }
        assert!(sat > 100 && unsat > 100, "sat={sat} unsat={unsat}");
    }

    #[test]
    fn a_session_answers_every_question_like_a_new_solver() {
        let mut r = Rng(0x5E55);
        let (mut sat, mut unsat) = (0, 0);
        for _ in 0..60 {
            let w = 4;
            let mut b = Bank::new(w);
            let (x, y) = (b.var(), b.var());
            let mut session = Session::default();
            let mut path: Vec<(Cond, Term)> = Vec::new();
            for _ in 0..40 {
                let c = cond(&mut r, 2);
                let mut guard = b.boolean(true);
                let claim = build_cond(&mut b, &c, x, y, &mut guard);
                path.push((c, b.and(guard, claim)));
                let goal = path
                    .iter()
                    .fold(b.boolean(true), |all, (_, t)| b.and(all, *t));
                let holds = |x, y| path.iter().all(|(c, _)| holds(c, x, y, w) == Some(true));
                let any = (-8..8).any(|x| (-8..8).any(|y| holds(x, y)));
                match session.decide(&b, goal, Limits::unlimited()) {
                    Decision::Sat(m) => {
                        let v = |i: usize| b.signed(m.bv.get(i).copied().unwrap_or(0));
                        assert!(holds(v(0), v(1)));
                        sat += 1;
                    }
                    Decision::Unsat { .. } => {
                        assert!(!any, "wrong UNSAT for {path:?}");
                        unsat += 1;
                    }
                    Decision::Unknown => panic!("circuit and evaluator disagree on {path:?}"),
                }
                // Go back to an earlier point now and then, as other paths do.
                if !any || r.below(5) == 0 {
                    path.truncate(r.below(path.len() as u64) as usize);
                }
            }
        }
        assert!(sat > 500 && unsat > 100, "sat={sat} unsat={unsat}");
    }

    #[test]
    fn division_by_a_constant_agrees_with_the_evaluator() {
        for width in [4, 8] {
            let half = 1i64 << (width - 1);
            for k in (-half..half).filter(|k| *k != 0) {
                let mut b = Bank::new(width);
                let x = b.var();
                let by = b.constant(k);
                let (q, r) = (b.sdiv(x, by), b.srem(x, by));
                for n in (-half..half).step_by(if width == 4 { 1 } else { 13 }) {
                    let value = b.constant(n);
                    let (rq, rr) = (b.sdiv(value, by), b.srem(value, by));
                    let is_n = b.eq(x, value);
                    let (same_q, same_r) = (b.eq(q, rq), b.eq(r, rr));
                    let same = b.and(same_q, same_r);
                    let (good, wrong) = (b.and(is_n, same), b.not(same));
                    let bad = b.and(is_n, wrong);
                    let limits = Limits::unlimited();
                    assert!(matches!(decide(&b, good, limits), Decision::Sat(_)));
                    assert!(matches!(decide(&b, bad, limits), Decision::Unsat { .. }));
                }
            }
        }
    }

    #[test]
    fn division_by_a_constant_agrees_with_the_machine() {
        let mut r = Rng(0xD14);
        let limits = [i64::MIN, i64::MIN + 1, i64::MAX, -1, 0, 1];
        for round in 0..400 {
            let [n, k] = [0; 2].map(|_| match r.below(3) {
                0 => limits[r.below(6) as usize],
                1 => (1i64 << r.below(63)) + r.below(3) as i64 - 1,
                _ => r.below(u64::MAX) as i64 >> r.below(64),
            });
            let k = if k == 0 { 3 } else { k };
            let mut b = Bank::new(64);
            let x = b.var();
            let (value, by) = (b.constant(n), b.constant(k));
            let (q, r) = (b.sdiv(x, by), b.srem(x, by));
            let (quotient, rest) = (b.constant(n.wrapping_div(k)), b.constant(n.wrapping_rem(k)));
            let is_n = b.eq(x, value);
            let (same_q, same_r) = (b.eq(q, quotient), b.eq(r, rest));
            let same = b.and(same_q, same_r);
            let claim = b.implies(is_n, same);
            let answer = valid(&mut b, claim);
            assert!(matches!(answer, Decision::Unsat { .. }), "{round}: {n} {k}");
            let good = b.and(is_n, same);
            let answer = decide(&b, good, Limits::unlimited());
            assert!(matches!(answer, Decision::Sat(_)), "{round}: {n} {k}");
        }
    }

    #[test]
    fn evaluator_matches_reference_semantics() {
        let mut r = Rng(0xE7A1);
        for round in 0..4000 {
            let w = [4, 8, 64][round % 3];
            let t = tree(&mut r, 4);
            let mut b = Bank::new(w);
            let (x, y) = (b.var(), b.var());
            let mut guard = b.boolean(true);
            let term = build(&mut b, &t, x, y, &mut guard);
            for _ in 0..8 {
                let pick = |r: &mut Rng| match r.below(6) {
                    0 => i64::MIN,
                    1 => i64::MAX,
                    2 => r.below(9) as i64 - 4,
                    _ => r.below(u64::MAX) as i64,
                };
                let (vx, vy) = (wrap(pick(&mut r), w), wrap(pick(&mut r), w));
                let model = Model {
                    bv: vec![vx as u64 & b.mask(), vy as u64 & b.mask()],
                    bools: vec![],
                };
                match run(&t, vx, vy, w) {
                    Some(v) => {
                        assert_eq!(b.signed(b.eval(term, &model)), v, "{t:?} {vx} {vy}");
                        let (lo, hi) = b.range(term);
                        assert!(
                            (lo..=hi).contains(&v),
                            "{v} is outside of {lo}..={hi}: {t:?}"
                        );
                    }
                    None => assert_eq!(b.eval(guard, &model), 0, "{t:?} {vx} {vy}"),
                }
            }
        }
    }

    #[test]
    fn proves_64_bit_facts_that_need_search() {
        let mut b = Bank::new(64);
        let (x, y) = (b.var(), b.var());
        // x + y == (x ^ y) + 2 * (x & y)
        let sum = b.add(x, y);
        let (xor, and) = (b.bv_xor(x, y), b.bv_and(x, y));
        let two = b.constant(2);
        let twice = b.mul(two, and);
        let other = b.add(xor, twice);
        let claim = b.eq(sum, other);
        assert_eq!(
            valid(&mut b, claim),
            Decision::Unsat {
                by_rewriting: false
            }
        );
        // clamping into [0, 255] lands in [0, 255]
        let (lo, hi) = (b.constant(0), b.constant(255));
        let (neg, big) = (b.slt(x, lo), b.slt(hi, x));
        let inner = b.ite(big, hi, x);
        let clamped = b.ite(neg, lo, inner);
        let (p, q) = (b.sle(lo, clamped), b.sle(clamped, hi));
        let claim = b.and(p, q);
        assert!(matches!(valid(&mut b, claim), Decision::Unsat { .. }));
    }

    #[test]
    fn finds_the_overflow_counterexamples() {
        let mut b = Bank::new(64);
        let x = b.var();
        let one = b.constant(1);
        let x1 = b.add(x, one);
        let claim = b.slt(x, x1);
        match valid(&mut b, claim) {
            Decision::Sat(m) => assert_eq!(m.bv[0] as i64, i64::MAX),
            other => panic!("{other:?}"),
        }
        // abs(x) >= 0 fails only at the minimum
        let zero = b.constant(0);
        let (neg, minus) = (b.slt(x, zero), b.neg(x));
        let abs = b.ite(neg, minus, x);
        let claim = b.sle(zero, abs);
        match valid(&mut b, claim) {
            Decision::Sat(m) => assert_eq!(m.bv[0] as i64, i64::MIN),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_deadline_in_the_past_is_unknown() {
        let mut b = Bank::new(64);
        let (x, y) = (b.var(), b.var());
        let (xy, k) = (b.mul(x, y), b.constant(1_000_003 * 999_983));
        let hit = b.eq(xy, k);
        let limits = Limits::until(std::time::Instant::now());
        assert_eq!(decide(&b, hit, limits), Decision::Unknown);
    }
}
