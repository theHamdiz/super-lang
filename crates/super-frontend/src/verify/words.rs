//! Answers most questions about paths without a circuit.
//!
//! The conditions of a path say something about words: between which numbers they are, which bits
//! they have, which remainder is left. That goes from the conditions down to the inputs and up
//! again until nothing new comes out, or until some word has no value left. What is still open
//! then is tried: a few inputs that fit, and a few cases one after the other.

use super::blast::Decision;
use super::bv::{Bank, Model, Node, Term};
use super::facts::{Fact, Residue, Width, add_bits, scale_bits};
use super::hash::HashMap;

/// No value is left for some word.
struct Clash;

const NONE: Decision = Decision::Unsat {
    by_rewriting: false,
};

type Possible<T = ()> = Result<T, Clash>;

/// Remembers what holds for a term without any condition, from one question to the next.
#[derive(Default)]
pub struct Words {
    /// The place in `facts` of each term, counted from one.
    places: Vec<u32>,
    facts: Vec<Fact>,
}

impl Words {
    /// Whether all of `goals` can hold together. `effort` is how many cases it may try.
    pub fn decide(&mut self, bank: &Bank, goals: &[Term], effort: usize) -> Decision {
        let mut question = Question::new(bank, self);
        for goal in goals {
            if question
                .learn(*goal, Fact::truth(question.w, true))
                .is_err()
            {
                return NONE;
            }
        }
        if question.sink().is_err() {
            return NONE;
        }
        question.link(goals);
        if question.spread().is_err() {
            return NONE;
        }
        // A long question is read once or twice, not a hundred times.
        let most = 1 + MOST_READ / question.order.len().max(1);
        question.attempts = ATTEMPTS.min(most as u32);
        question.search(goals, effort.min(most))
    }

    fn get(&self, t: Term) -> Option<Fact> {
        let place = *self.places.get(t.index())?;
        self.facts.get((place as usize).checked_sub(1)?).copied()
    }

    fn always(&mut self, bank: &Bank, t: Term) -> Fact {
        if let Some(known) = self.get(t) {
            return known;
        }
        self.places.resize(bank.len(), 0);
        let any = Fact::any(Width(bank.width()));
        let mut open = vec![t];
        while let Some(&t) = open.last() {
            if self.places[t.index()] == 0 {
                let before = open.len();
                bank.children(t, |c| {
                    if self.places[c.index()] == 0 {
                        open.push(c);
                    }
                });
                if open.len() > before {
                    continue;
                }
                let fact = upwards(bank, t, |c| self.get(c).unwrap_or(any));
                self.facts.push(fact);
                self.places[t.index()] = self.facts.len() as u32;
            }
            open.pop();
        }
        self.get(t).unwrap_or(any)
    }
}

/// How many inputs are tried before the cases are split. Each costs as much as reading the goals.
const ATTEMPTS: u32 = 9;

/// About as many terms are read for one question.
const MOST_READ: usize = 100_000;

/// How often a word may change in one question. Loops of conditions can shave off one number at a
/// time.
const MOST_CHANGES: u32 = 24;

/// How many operands are looked at for one question before what is known has to do. A long sum is
/// computed again for each operand that changes.
const MOST_OPERANDS: usize = 4_000_000;

struct Question<'a> {
    bank: &'a Bank,
    words: &'a mut Words,
    w: Width,
    now: HashMap<Term, (Fact, u32)>,
    /// What to go back to when a case is closed.
    trail: Vec<(Term, Option<(Fact, u32)>)>,
    /// Terms whose operands may learn something.
    down: Vec<Term>,
    /// Terms whose operands have learned something.
    up: Vec<Term>,
    parents: HashMap<Term, Vec<Term>>,
    order: Vec<Term>,
    inputs: Vec<Term>,
    attempts: u32,
    /// Operands that were looked at.
    looked: usize,
    /// The same questions get the same attempts.
    random: u64,
}

impl<'a> Question<'a> {
    fn new(bank: &'a Bank, words: &'a mut Words) -> Self {
        Self {
            bank,
            words,
            w: Width(bank.width()),
            now: HashMap::default(),
            trail: Vec::new(),
            down: Vec::new(),
            up: Vec::new(),
            parents: HashMap::default(),
            order: Vec::new(),
            inputs: Vec::new(),
            attempts: ATTEMPTS,
            looked: 0,
            random: 0x9E37_79B9_7F4A_7C15,
        }
    }

    fn fact(&mut self, t: Term) -> Fact {
        match self.now.get(&t) {
            Some((known, _)) => *known,
            None => self.words.always(self.bank, t),
        }
    }

    /// `t` also has one of the values of `new`.
    fn learn(&mut self, t: Term, new: Fact) -> Possible {
        self.learn_up_to(MOST_CHANGES, t, new)
    }

    fn learn_up_to(&mut self, most: u32, t: Term, new: Fact) -> Possible {
        let old = self.now.get(&t).copied();
        let (known, changes) = match old {
            Some(known) => known,
            None => (self.words.always(self.bank, t), 0),
        };
        let both = known.both(&new, self.w).ok_or(Clash)?;
        if both == known || changes > most && both.known().is_none() {
            return Ok(());
        }
        self.trail.push((t, old));
        self.now.insert(t, (both, changes.saturating_add(1)));
        self.down.push(t);
        if let Some(parents) = self.parents.get(&t) {
            self.up.extend(parents);
        }
        Ok(())
    }

    /// From conditions to what they are about.
    fn sink(&mut self) -> Possible {
        while let Some(t) = self.down.pop() {
            self.downwards(t)?;
        }
        Ok(())
    }

    fn spread(&mut self) -> Possible {
        let outcome = self.try_spread();
        if outcome.is_err() {
            self.down.clear();
            self.up.clear();
        }
        outcome
    }

    fn try_spread(&mut self) -> Possible {
        loop {
            self.sink()?;
            if self.looked > MOST_OPERANDS {
                self.up.clear();
            }
            let Some(t) = self.up.pop() else {
                return Ok(());
            };
            let new = self.computed(t);
            self.learn(t, new)?;
            // A sibling may be the only one that is left to explain the value.
            if self.now.contains_key(&t) {
                self.downwards(t)?;
            }
        }
    }

    fn computed(&mut self, t: Term) -> Fact {
        let bank = self.bank;
        bank.children(t, |c| {
            self.looked += 1;
            self.fact(c);
        });
        // Now each of them has a fact, here or without conditions.
        let any = Fact::any(self.w);
        upwards(bank, t, |c| match self.now.get(&c) {
            Some((known, _)) => *known,
            None => self.words.get(c).unwrap_or(any),
        })
    }

    /// Who is made of whom, from here on.
    fn link(&mut self, goals: &[Term]) {
        let bank = self.bank;
        self.order = bank.postorder(goals);
        for t in &self.order {
            if matches!(
                bank.node(*t),
                Node::Var(_) | Node::Digit(_) | Node::BoolVar(_)
            ) {
                self.inputs.push(*t);
            }
            bank.children(*t, |c| self.parents.entry(c).or_default().push(*t));
        }
        for t in &self.order {
            if self.now.contains_key(t)
                && let Some(parents) = self.parents.get(t)
            {
                self.up.extend(parents);
            }
        }
    }

    /// `k` of the operands of a sum is what the others leave over.
    fn operand(&mut self, terms: &[(Term, u64)], c: u64, i: usize, sum: &Fact) -> Possible {
        let w = self.w;
        let (t, k) = (terms[i].0, w.signed(terms[i].1));
        let mut rest = Sum::new(w, c);
        for (j, (t, k)) in terms.iter().enumerate() {
            if i != j {
                rest.add(&self.fact(*t), *k);
            }
        }
        let own = self.fact(t);
        // Bits: `k * t = sum - rest`, whether or not it overflows.
        let minus = scale_bits(w, (rest.zeros, rest.ones), w.mask());
        let (zeros, ones) = add_bits(w, (sum.zeros, sum.ones), minus);
        let shift = k.trailing_zeros().min(w.0 - 1);
        let odd = k >> shift;
        // The low bits of a product tell the low bits of the factor.
        let low = (zeros | ones).trailing_ones().min(w.0);
        if low < shift && ones & ((1 << low) - 1) != 0
            || low >= shift && ones & ((1 << shift) - 1) != 0
        {
            return Err(Clash);
        }
        let (zeros, ones) = match odd {
            1 => (zeros >> shift, ones >> shift),
            -1 if shift == 0 => scale_bits(w, (zeros, ones), w.mask()),
            _ if low > shift => {
                let left = low - shift;
                let mask = u64::MAX >> (64 - left);
                let factor = (ones >> shift).wrapping_mul(inverse_bits(odd as u64)) & mask;
                (!factor & mask, factor)
            }
            _ => (0, 0),
        };
        if zeros | ones != 0 {
            self.learn(t, Fact::bits(w, zeros, ones).ok_or(Clash)?)?;
        }
        // The rest is about whole numbers, so nothing may overflow.
        let mut all = rest;
        all.add(&own, terms[i].1);
        if !all.exact(w) {
            return Ok(());
        }
        let (lo, hi) = (i128::from(sum.lo) - rest.hi, i128::from(sum.hi) - rest.lo);
        let wide = i128::from(k);
        let (lo, hi) = match k {
            0.. => (ceiling(lo, wide), lo_floor(hi, wide)),
            _ => (ceiling(-hi, -wide), lo_floor(-lo, -wide)),
        };
        let lo = lo.max(i128::from(w.min()));
        let hi = hi.min(i128::from(w.max()));
        if lo > hi {
            return Err(Clash);
        }
        let new = Fact::between(w, lo as i64, hi as i64).ok_or(Clash)?;
        let residue = sum.residue().plus(rest.residue.times(-1));
        let residue = residue.divided(k).ok_or(Clash)?;
        self.learn(t, new.with_residue(w, residue).ok_or(Clash)?)
    }

    /// What the value of `t` tells about its operands.
    fn downwards(&mut self, t: Term) -> Possible {
        let w = self.w;
        let value = self.fact(t);
        let bank = self.bank;
        match bank.node(t) {
            Node::True
            | Node::False
            | Node::BoolVar(_)
            | Node::Var(_)
            | Node::Digit(_)
            | Node::Shl(..)
            | Node::FFromInt(_)
            | Node::FAdd(..)
            | Node::FMul(..)
            | Node::FDiv(..)
            | Node::FLt(..)
            | Node::FEq(..) => {}
            Node::Not(a) => {
                if let Some(holds) = value.as_truth() {
                    self.learn(*a, Fact::truth(w, !holds))?;
                }
            }
            Node::And(a, b) => match value.as_truth() {
                Some(true) => {
                    self.learn(*a, value)?;
                    self.learn(*b, value)?;
                }
                Some(false) => {
                    for (a, b) in [(*a, *b), (*b, *a)] {
                        if self.fact(a).as_truth() == Some(true) {
                            self.learn(b, value)?;
                        }
                    }
                }
                None => {}
            },
            Node::BoolEq(a, b) => {
                if let Some(same) = value.as_truth() {
                    for (a, b) in [(*a, *b), (*b, *a)] {
                        if let Some(a) = self.fact(a).as_truth() {
                            self.learn(b, Fact::truth(w, a == same))?;
                        }
                    }
                }
            }
            Node::Eq(a, b) => {
                let (x, y) = (self.fact(*a), self.fact(*b));
                match value.as_truth() {
                    Some(true) => {
                        self.learn(*a, y)?;
                        self.learn(*b, x)?;
                    }
                    Some(false) => {
                        for (t, own, other) in [(*a, x, y), (*b, y, x)] {
                            if let Some(n) = other.known() {
                                self.learn(t, own.without(w, n).ok_or(Clash)?)?;
                            }
                        }
                    }
                    None => {}
                }
            }
            Node::Slt(a, b) => {
                let (x, y) = (self.fact(*a), self.fact(*b));
                let (below, above) = match value.as_truth() {
                    Some(true) => (
                        (w.min(), y.hi.checked_sub(1).ok_or(Clash)?),
                        (x.lo.checked_add(1).ok_or(Clash)?, w.max()),
                    ),
                    Some(false) => ((y.lo, w.max()), (w.min(), x.hi)),
                    None => return Ok(()),
                };
                self.learn(*a, Fact::between(w, below.0, below.1).ok_or(Clash)?)?;
                self.learn(*b, Fact::between(w, above.0, above.1).ok_or(Clash)?)?;
            }
            Node::Lin(terms, c) => {
                // Long sums are about counting, and each operand costs as much as the sum.
                if terms.len() <= 24 {
                    self.looked += terms.len() * terms.len();
                    for i in 0..terms.len() {
                        self.operand(terms, *c, i, &value)?;
                    }
                }
            }
            Node::Ite(c, a, b) => {
                let (x, y) = (self.fact(*a), self.fact(*b));
                match self.fact(*c).as_truth() {
                    Some(true) => self.learn(*a, value)?,
                    Some(false) => self.learn(*b, value)?,
                    None => {
                        let (x, y) = (x.both(&value, w), y.both(&value, w));
                        match (x.is_some(), y.is_some()) {
                            (true, true) => {}
                            (false, false) => return Err(Clash),
                            (first, _) => {
                                self.learn(*c, Fact::truth(w, first))?;
                                self.learn(if first { *a } else { *b }, value)?;
                            }
                        }
                    }
                }
            }
            Node::BvAnd(a, b) => {
                for (a, b) in [(*a, *b), (*b, *a)] {
                    let other = self.fact(b);
                    let new = Fact::bits(w, value.zeros & other.ones, value.ones).ok_or(Clash)?;
                    self.learn(a, new)?;
                }
            }
            Node::BvOr(a, b) => {
                for (a, b) in [(*a, *b), (*b, *a)] {
                    let other = self.fact(b);
                    let new = Fact::bits(w, value.zeros, value.ones & other.zeros).ok_or(Clash)?;
                    self.learn(a, new)?;
                }
            }
            Node::BvXor(a, b) => {
                for (a, b) in [(*a, *b), (*b, *a)] {
                    let o = self.fact(b);
                    let zeros = value.zeros & o.zeros | value.ones & o.ones;
                    let ones = value.ones & o.zeros | value.zeros & o.ones;
                    self.learn(a, Fact::bits(w, zeros, ones).ok_or(Clash)?)?;
                }
            }
            Node::Mul(a, b) => {
                for (a, b) in [(*a, *b), (*b, *a)] {
                    self.choose(t, a, b, &value)?;
                }
            }
            Node::Lshr(a, s) | Node::Ashr(a, s) => {
                let Some(s) = self.fact(*s).known() else {
                    return Ok(());
                };
                let s = s as u64 & u64::from(w.0 - 1);
                let new = Fact::bits(w, value.zeros << s, value.ones << s).ok_or(Clash)?;
                self.learn(*a, new)?;
                let own = self.fact(*a);
                if own.lo < 0 && matches!(bank.node(t), Node::Lshr(..)) {
                    return Ok(());
                }
                let (lo, hi) = (i128::from(value.lo) << s, i128::from(value.hi) << s);
                let hi = (hi + (1 << s) - 1).min(i128::from(w.max()));
                let lo = lo.max(i128::from(w.min()));
                if lo > hi {
                    return Err(Clash);
                }
                self.learn(*a, Fact::between(w, lo as i64, hi as i64).ok_or(Clash)?)?;
                self.dividend(*a, 1 << s, &value)?;
            }
            Node::Sdiv(a, b) => {
                let Some(k @ 1..) = self.fact(*b).known() else {
                    return Ok(());
                };
                let wide = i128::from(k);
                let (lo, hi) = (i128::from(value.lo) * wide, i128::from(value.hi) * wide);
                let lo = if value.lo > 0 { lo } else { lo - (wide - 1) };
                let hi = if value.hi < 0 { hi } else { hi + (wide - 1) };
                let lo = lo.max(i128::from(w.min()));
                let hi = hi.min(i128::from(w.max()));
                if lo > hi {
                    return Err(Clash);
                }
                self.learn(*a, Fact::between(w, lo as i64, hi as i64).ok_or(Clash)?)?;
                if self.fact(*a).lo >= 0 {
                    self.dividend(*a, wide, &value)?;
                }
            }
            Node::Srem(a, b) => {
                let Some(k) = self.fact(*b).known().filter(|k| *k != 0) else {
                    return Ok(());
                };
                let k = i128::from(k).abs();
                let own = Fact::any(w);
                let own = if value.lo > 0 {
                    Fact::between(w, value.lo, w.max())
                } else if value.hi < 0 {
                    Fact::between(w, w.min(), value.hi)
                } else {
                    Some(own)
                };
                let own = own.ok_or(Clash)?;
                let residue = value.residue().plus(Residue::new(k, 0));
                self.learn(*a, own.with_residue(w, residue).ok_or(Clash)?)?;
            }
        }
        // Whatever the operation is: some of the few values of an operand may not fit.
        if value.known().is_some() || value.few().len() > 1 {
            match bank.node(t) {
                Node::Srem(a, b) | Node::Sdiv(a, b) => {
                    self.choose(t, *a, *b, &value)?;
                    self.choose(t, *b, *a, &value)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// `a` divided by `k`, rounded down, is `quotient`.
    fn dividend(&mut self, a: Term, k: i128, quotient: &Fact) -> Possible {
        let own = self.fact(a);
        let Some(over) = remainder(own.residue(), k) else {
            return Ok(());
        };
        let q = quotient.residue();
        let (Some(d), Some(r)) = (q.divisor.checked_mul(k), q.rest.checked_mul(k)) else {
            return Ok(());
        };
        let own = Fact::any(self.w).with_residue(self.w, Residue::new(d, r + over));
        self.learn(a, own.ok_or(Clash)?)
    }

    /// Keep those of the few values of `a` with which `t` can have its value.
    fn choose(&mut self, t: Term, a: Term, b: Term, value: &Fact) -> Possible {
        let (x, y) = (self.fact(a), self.fact(b));
        if x.few().len() < 2 || a == b {
            return Ok(());
        }
        let (bank, w) = (self.bank, self.w);
        let mut kept = x.few().to_vec();
        kept.retain(|n| {
            let one = Fact::one(w, *n);
            let get = |c: Term| if c == a { one } else { y };
            upwards(bank, t, get).both(value, w).is_some()
        });
        self.learn(a, Fact::of(w, &mut kept).ok_or(Clash)?)
    }

    // ---- cases ----------------------------------------------------------

    fn search(&mut self, goals: &[Term], effort: usize) -> Decision {
        let mut left = effort;
        match self.cases(goals, &mut left, 0) {
            Some(model) => Decision::Sat(model),
            None if left == 0 => Decision::Unknown,
            None => NONE,
        }
    }

    /// A model, or `None`. If `left` is not zero then, there is none.
    fn cases(&mut self, goals: &[Term], left: &mut usize, depth: usize) -> Option<Model> {
        for how in 0..self.attempts {
            if let Some(model) = self.attempt(goals, how) {
                return Some(model);
            }
        }
        *left = left.saturating_sub(1);
        if *left == 0 {
            return None;
        }
        // The input with the fewest values left.
        let mut open: Vec<(u32, Term, Fact)> = Vec::new();
        for t in self.inputs.clone() {
            let fact = self.fact(t);
            if fact.known().is_none() {
                open.push((fact.size(self.w), t, fact));
            }
        }
        let Some((_, t, fact)) = open.into_iter().min_by_key(|(size, t, _)| (*size, *t)) else {
            // All inputs are known, and they are not a model.
            return None;
        };
        if depth > 80 {
            *left = 0;
            return None;
        }
        for case in split(&fact, self.w) {
            let mark = self.trail.len();
            if self.learn_up_to(u32::MAX, t, case).is_ok() && self.spread().is_ok() {
                if let Some(model) = self.cases(goals, left, depth + 1) {
                    return Some(model);
                }
                if *left == 0 {
                    return None;
                }
            }
            self.down.clear();
            self.up.clear();
            while self.trail.len() > mark {
                let Some((t, old)) = self.trail.pop() else {
                    break;
                };
                match old {
                    Some(old) => self.now.insert(t, old),
                    None => self.now.remove(&t),
                };
            }
        }
        None
    }

    /// Whether some inputs that fit what is known make the goals true. The first attempts use
    /// small numbers and the least ones, the others any.
    fn attempt(&mut self, goals: &[Term], how: u32) -> Option<Model> {
        let (bvs, bools) = self.bank.var_counts();
        let mut model = Model {
            bv: vec![0; bvs],
            bools: vec![false; bools],
        };
        for t in self.inputs.clone() {
            let fact = self.fact(t);
            let from = match how {
                0 => 0,
                1 => 1,
                2 => i64::MIN,
                _ => {
                    self.random = self
                        .random
                        .wrapping_mul(0x5851_F42D_4C95_7F2D)
                        .wrapping_add(1);
                    let far = (i128::from(fact.hi) - i128::from(fact.lo)) as u64;
                    let step = (self.random >> 7).checked_rem(far.wrapping_add(1));
                    fact.lo.wrapping_add(step.unwrap_or(self.random) as i64)
                }
            };
            let value = fact.near(self.w, from);
            match self.bank.node(t) {
                Node::BoolVar(i) => model.bools[*i as usize] = value == 1,
                Node::Var(i) | Node::Digit(i) => {
                    model.bv[*i as usize] = value as u64 & self.w.mask();
                }
                _ => {}
            }
        }
        let mut values: HashMap<Term, u64> = HashMap::default();
        for t in &self.order {
            let get = |c: &Term| values.get(c).copied().unwrap_or(0);
            let value = self.bank.value(*t, &model, get);
            values.insert(*t, value);
        }
        let holds = goals.iter().all(|t| values.get(t) == Some(&1));
        holds.then_some(model)
    }
}

/// Two parts of the values of `fact`, which has more than one. Together they are all of them.
fn split(fact: &Fact, w: Width) -> Vec<Fact> {
    if !fact.few().is_empty() {
        return fact.few().iter().map(|n| Fact::one(w, *n)).collect();
    }
    let free = !(fact.zeros | fact.ones) & w.mask();
    let distance = i128::from(fact.hi) - i128::from(fact.lo);
    let halves = if free.count_ones() + 4 < 128 - (distance as u128).leading_zeros() || free == 0 {
        None
    } else {
        // The lowest open bit: remainders and masks depend on it.
        let bit = free.isolate_lowest_one();
        Some([Fact::bits(w, bit, 0), Fact::bits(w, 0, bit)])
    };
    let halves = halves.unwrap_or_else(|| {
        let middle = (i128::from(fact.lo) + distance / 2) as i64;
        [
            Fact::between(w, fact.lo, middle),
            Fact::between(w, middle + 1, fact.hi),
        ]
    });
    halves.into_iter().flatten().collect()
}

fn ceiling(a: i128, k: i128) -> i128 {
    -(-a).div_euclid(k)
}

fn lo_floor(a: i128, k: i128) -> i128 {
    a.div_euclid(k)
}

/// The number whose product with the odd `k` has the bits of 1.
fn inverse_bits(k: u64) -> u64 {
    // Each step doubles the number of bits that are right, and three are to begin with.
    (0..5).fold(k, |x, _| {
        x.wrapping_mul(2u64.wrapping_sub(k.wrapping_mul(x)))
    })
}

/// What a number with this residue leaves over when divided by `k`, if that is always the same.
fn remainder(residue: Residue, k: i128) -> Option<i128> {
    (residue.divisor % k == 0).then(|| residue.rest.rem_euclid(k))
}

/// A sum of words, as whole numbers and as bits.
#[derive(Clone, Copy)]
struct Sum {
    w: Width,
    lo: i128,
    hi: i128,
    zeros: u64,
    ones: u64,
    residue: Residue,
    /// Whether some part went beyond what is counted here. Then the whole numbers say nothing.
    lost: bool,
}

impl Sum {
    fn new(w: Width, c: u64) -> Self {
        let n = w.signed(c);
        Self {
            w,
            lo: i128::from(n),
            hi: i128::from(n),
            zeros: !c & w.mask(),
            ones: c & w.mask(),
            residue: Residue::exactly(n),
            lost: false,
        }
    }

    fn add(&mut self, x: &Fact, k: u64) {
        let bits = scale_bits(self.w, (x.zeros, x.ones), k);
        (self.zeros, self.ones) = add_bits(self.w, (self.zeros, self.ones), bits);
        let k = self.w.signed(k);
        let (a, b) = (
            i128::from(x.lo) * i128::from(k),
            i128::from(x.hi) * i128::from(k),
        );
        // Each product is at most this far from zero. Later ones may lead back from beyond it, so
        // it is not enough to stop there.
        const FAR: i128 = 1 << 126;
        self.lo = self.lo.saturating_add(a.min(b));
        self.hi = self.hi.saturating_add(a.max(b));
        self.lost |= self.lo < -FAR || self.hi > FAR;
        self.residue = self.residue.plus(x.residue().times(k));
    }

    /// Whether the sum always fits in a word.
    fn exact(&self, w: Width) -> bool {
        !self.lost && self.lo >= i128::from(w.min()) && self.hi <= i128::from(w.max())
    }
}

/// What the operands of `t` tell about its value.
fn upwards(bank: &Bank, t: Term, get: impl Fn(Term) -> Fact) -> Fact {
    let w = Width(bank.width());
    let any = Fact::any(w);
    let either_truth = || Fact::of(w, &mut vec![0, 1]).unwrap_or(any);
    if let Some(all) = one_by_one(bank, t, &get) {
        return all;
    }
    match bank.node(t) {
        Node::True => Fact::truth(w, true),
        Node::False => Fact::truth(w, false),
        Node::Digit(_) => Fact::between(w, 0, 9).unwrap_or(any),
        Node::Var(_) => any,
        Node::And(a, b) => {
            let (a, b) = (get(*a).as_truth(), get(*b).as_truth());
            match (a, b) {
                (Some(false), _) | (_, Some(false)) => Fact::truth(w, false),
                (Some(true), Some(true)) => Fact::truth(w, true),
                _ => either_truth(),
            }
        }
        Node::Eq(a, b) => match get(*a).both(&get(*b), w) {
            None => Fact::truth(w, false),
            Some(_) => either_truth(),
        },
        Node::Slt(a, b) => {
            let (a, b) = (get(*a), get(*b));
            if a.hi < b.lo {
                Fact::truth(w, true)
            } else if a.lo >= b.hi {
                Fact::truth(w, false)
            } else {
                either_truth()
            }
        }
        Node::BoolVar(_) | Node::Not(_) | Node::BoolEq(..) | Node::FLt(..) | Node::FEq(..) => {
            either_truth()
        }
        Node::Ite(c, a, b) => match get(*c).as_truth() {
            Some(true) => get(*a),
            Some(false) => get(*b),
            None => get(*a).either(&get(*b), w),
        },
        Node::Lin(terms, c) => {
            let mut sum = Sum::new(w, *c);
            let mut few = Some(vec![w.signed(*c)]);
            for (t, k) in terms {
                let x = get(*t);
                sum.add(&x, *k);
                few = few.and_then(|few| sums(w, &few, x.few(), *k));
            }
            if let Some(all) = few.and_then(|mut few| Fact::of(w, &mut few)) {
                return all;
            }
            let bits = Fact::bits(w, sum.zeros, sum.ones).unwrap_or(any);
            if !sum.exact(w) {
                return bits;
            }
            let all = bits.both(&Fact::between_wide(w, sum.lo, sum.hi), w);
            let all = all.and_then(|all| all.with_residue(w, sum.residue));
            all.unwrap_or(any)
        }
        Node::Mul(a, b) => {
            let (x, y) = (get(*a), get(*b));
            let corners = [(x.lo, y.lo), (x.lo, y.hi), (x.hi, y.lo), (x.hi, y.hi)]
                .map(|(a, b)| i128::from(a) * i128::from(b));
            let least = corners.iter().copied().fold(i128::MAX, i128::min);
            let most = corners.iter().copied().fold(i128::MIN, i128::max);
            let low = |f: &Fact| (f.zeros | f.ones).trailing_ones();
            let bits = low(&x).min(low(&y)).min(w.0);
            let mask = if bits == 0 {
                0
            } else {
                u64::MAX >> (64 - bits)
            };
            // The factors of two of both come together.
            let twos = x.zeros.trailing_ones() + y.zeros.trailing_ones();
            let twos = if twos >= w.0 {
                w.mask()
            } else {
                (1 << twos) - 1
            };
            let product = x.ones.wrapping_mul(y.ones);
            let bits = Fact::bits(w, !product & mask | twos, product & mask & !twos);
            let all = bits.and_then(|b| b.both(&Fact::between_wide(w, least, most), w));
            all.unwrap_or(any)
        }
        Node::Sdiv(a, b) => {
            let (x, y) = (get(*a), get(*b));
            let Some(k) = y.known().filter(|k| *k != 0) else {
                // Dividing by one or more brings a number that is not negative nearer to zero.
                return match x.lo >= 0 && y.lo > 0 {
                    true => Fact::between(w, 0, x.hi).unwrap_or(any),
                    false => any,
                };
            };
            let (p, q) = (
                i128::from(x.lo) / i128::from(k),
                i128::from(x.hi) / i128::from(k),
            );
            let all = Fact::between_wide(w, p.min(q), p.max(q));
            if k > 0 && x.lo >= 0 {
                quotient(w, all, x.residue(), k)
            } else {
                all
            }
        }
        Node::Srem(a, b) => {
            let (x, y) = (get(*a), get(*b));
            if y.lo <= 0 && y.hi >= 0 {
                return any;
            }
            let most = i128::from(y.lo).abs().max(i128::from(y.hi).abs()) - 1;
            let lo = i128::from(x.lo.min(0)).max(-most);
            let hi = i128::from(x.hi.max(0)).min(most);
            let all = Fact::between_wide(w, lo, hi);
            let Some(k) = y.known() else {
                return all;
            };
            let k = i128::from(k).abs();
            if -k < i128::from(x.lo) && i128::from(x.hi) < k {
                return x;
            }
            // It differs from the dividend by a multiple of the divisor.
            let residue = x.residue().plus(Residue::new(k, 0));
            all.with_residue(w, residue).unwrap_or(any)
        }
        Node::BvAnd(a, b) => {
            let (x, y) = (get(*a), get(*b));
            let all = Fact::bits(w, x.zeros | y.zeros, x.ones & y.ones).unwrap_or(any);
            let most = match (x.lo >= 0, y.lo >= 0) {
                (true, true) => x.hi.min(y.hi),
                (true, false) => x.hi,
                (false, true) => y.hi,
                (false, false) => return all,
            };
            let under = Fact::between(w, 0, most).unwrap_or(any);
            all.both(&under, w).unwrap_or(any)
        }
        Node::BvOr(a, b) => {
            let (x, y) = (get(*a), get(*b));
            let all = Fact::bits(w, x.zeros & y.zeros, x.ones | y.ones).unwrap_or(any);
            if x.lo < 0 || y.lo < 0 {
                return all;
            }
            let over = Fact::between(w, x.lo.max(y.lo), w.max()).unwrap_or(any);
            all.both(&over, w).unwrap_or(any)
        }
        Node::BvXor(a, b) => {
            let (x, y) = (get(*a), get(*b));
            let zeros = x.zeros & y.zeros | x.ones & y.ones;
            let ones = x.zeros & y.ones | x.ones & y.zeros;
            Fact::bits(w, zeros, ones).unwrap_or(any)
        }
        Node::Lshr(a, s) => {
            let (x, s) = (get(*a), get(*s));
            let Some(s) = s.known() else {
                return match x.lo >= 0 {
                    true => Fact::between(w, 0, x.hi).unwrap_or(any),
                    false => any,
                };
            };
            let s = s as u64 & u64::from(w.0 - 1);
            let above = !(w.mask() >> s) & w.mask();
            let all = Fact::bits(w, x.zeros >> s | above, x.ones >> s).unwrap_or(any);
            if x.lo < 0 {
                return all;
            }
            let range = Fact::between(w, x.lo >> s, x.hi >> s).unwrap_or(any);
            let all = all.both(&range, w).unwrap_or(any);
            shifted(w, all, x.residue(), s)
        }
        Node::Ashr(a, s) => {
            let (x, s) = (get(*a), get(*s));
            let Some(s) = s.known() else {
                return Fact::between(w, x.lo.min(0), x.hi.max(0)).unwrap_or(any);
            };
            let s = s as u64 & u64::from(w.0 - 1);
            let above = !(w.mask() >> s) & w.mask();
            let fill = |bits: u64| {
                let sign = bits & (1 << (w.0 - 1)) != 0;
                bits >> s | if sign { above } else { 0 }
            };
            let all = Fact::bits(w, fill(x.zeros), fill(x.ones)).unwrap_or(any);
            let range = Fact::between(w, x.lo >> s, x.hi >> s).unwrap_or(any);
            let all = all.both(&range, w).unwrap_or(any);
            shifted(w, all, x.residue(), s)
        }
        Node::Shl(..) | Node::FFromInt(_) | Node::FAdd(..) | Node::FMul(..) | Node::FDiv(..) => any,
    }
}

fn shifted(w: Width, all: Fact, residue: Residue, s: u64) -> Fact {
    if s >= 62 {
        return all;
    }
    quotient(w, all, residue, 1 << s)
}

/// `all` of the numbers with `residue`, divided by `k` and rounded down.
fn quotient(w: Width, all: Fact, residue: Residue, k: i64) -> Fact {
    let residue = residue.quotient(k);
    all.with_residue(w, residue).unwrap_or(all)
}

/// All sums of one of `few` and `k` times one of `more`, if there are not too many.
fn sums(w: Width, few: &[i64], more: &[i64], k: u64) -> Option<Vec<i64>> {
    if more.is_empty() {
        return None;
    }
    let mut all = Vec::with_capacity(few.len() * more.len());
    for a in few {
        for b in more {
            let sum = (*a as u64).wrapping_add((*b as u64).wrapping_mul(k));
            all.push(w.signed(sum & w.mask()));
        }
    }
    all.sort_unstable();
    all.dedup();
    (all.len() <= 4 * super::facts::FEW).then_some(all)
}

/// The value for every choice of the operands, if they have few values each.
fn one_by_one(bank: &Bank, t: Term, get: &impl Fn(Term) -> Fact) -> Option<Fact> {
    let (a, b) = match bank.node(t) {
        Node::Not(a) | Node::FFromInt(a) => (*a, *a),
        Node::And(a, b)
        | Node::BoolEq(a, b)
        | Node::Eq(a, b)
        | Node::Slt(a, b)
        | Node::Mul(a, b)
        | Node::Sdiv(a, b)
        | Node::Srem(a, b)
        | Node::BvAnd(a, b)
        | Node::BvOr(a, b)
        | Node::BvXor(a, b)
        | Node::Shl(a, b)
        | Node::Lshr(a, b)
        | Node::Ashr(a, b)
        | Node::FAdd(a, b)
        | Node::FMul(a, b)
        | Node::FDiv(a, b)
        | Node::FLt(a, b)
        | Node::FEq(a, b) => (*a, *b),
        _ => return None,
    };
    let w = Width(bank.width());
    let (xs, ys) = (get(a), get(b));
    let (xs, ys) = (xs.few(), ys.few());
    if xs.is_empty() || ys.is_empty() {
        return None;
    }
    let nothing = Model::default();
    let bits = |n: i64| n as u64 & w.mask();
    let mut values = Vec::new();
    for x in xs {
        for y in ys {
            if a == b && x != y {
                continue;
            }
            let value = bank.value(t, &nothing, |c| bits(if *c == a { *x } else { *y }));
            values.push(w.signed(value));
        }
    }
    Fact::of(w, &mut values)
}

#[cfg(test)]
mod tests {
    use super::super::blast::tests::{Rng, random_cond};
    use super::*;

    #[test]
    fn remainders_and_long_quotients_need_no_circuit() {
        let mut b = Bank::new(64);
        let x = b.var();
        let (two, three) = (b.constant(2), b.constant(3));
        let mut quotient = x;
        for _ in 0..12 {
            quotient = b.sdiv(quotient, two);
        }
        let value = b.constant(-21031);
        let goal = b.eq(quotient, value);
        let mut words = Words::default();
        assert!(matches!(words.decide(&b, &[goal], 1), Decision::Sat(_)));
        // `x` leaves 1 and ends in 00101, so `x >> 5` leaves 1 too: 32 * 1 + 5 = 37.
        let (five, low, one) = (b.constant(5), b.constant(31), b.constant(1));
        let (rest, ends) = (b.srem(x, three), b.bv_and(x, low));
        let (above, zero) = (b.ashr(x, five), b.constant(0));
        let above = b.srem(above, three);
        let (rest, ends) = (b.eq(rest, one), b.eq(ends, five));
        let (right, positive) = (b.eq(above, one), b.slt(zero, x));
        let wrong = b.not(right);
        let goals = [rest, ends, positive, wrong];
        assert_eq!(words.decide(&b, &goals, 1), NONE);
        assert!(matches!(words.decide(&b, &goals[..3], 1), Decision::Sat(_)));
    }

    /// The same at full width, where nothing can be enumerated: conditions that some inputs meet are
    /// never impossible, and the values that these inputs give are never excluded.
    #[test]
    fn inputs_that_meet_the_conditions_are_never_excluded() {
        let mut r = Rng(0x64B1);
        let interesting = |r: &mut Rng| {
            let n = 1i64 << r.below(63);
            match r.below(6) {
                0 => n,
                1 => -n,
                2 => n - 1,
                3 => r.below(100) as i64 - 50,
                4 => [i64::MIN, i64::MAX, 0, -1][r.below(4) as usize],
                _ => (r.below(1 << 62) as i64).wrapping_mul(n | 5),
            }
        };
        let mut found = 0;
        for round in 0..60_000 {
            let mut b = Bank::new(64);
            let vars = [b.var(), b.var()];
            let model = Model {
                bv: vec![interesting(&mut r) as u64, interesting(&mut r) as u64],
                bools: Vec::new(),
            };
            // Words that have large factors, divisors, masks and shifts in them.
            let mut words = vars.to_vec();
            for _ in 0..4 {
                let (x, k) = (
                    words[r.below(words.len() as u64) as usize],
                    interesting(&mut r),
                );
                let k = b.constant(if k == 0 { 3 } else { k });
                let small = b.constant(r.below(64) as i64);
                let y = words[r.below(words.len() as u64) as usize];
                let word = match r.below(9) {
                    0 => b.mul(x, k),
                    1 => b.sdiv(x, k),
                    2 => b.srem(x, k),
                    3 => b.bv_and(x, k),
                    4 => b.lshr(x, small),
                    5 => b.ashr(x, small),
                    6 => b.add(x, y),
                    7 => b.mul(x, y),
                    _ => b.bv_or(x, k),
                };
                words.push(word);
            }
            let mut goals = Vec::new();
            for i in 0..2 + round % 4 {
                let (x, y) = (words[words.len() - 1 - i % 5], words[r.below(6) as usize]);
                let goal = match r.below(3) {
                    0 => random_cond(&mut b, &mut r, x, y),
                    1 => {
                        let value = b.constant(b.eval(x, &model) as i64);
                        b.eq(x, value)
                    }
                    _ => {
                        let limit = b.constant(interesting(&mut r));
                        b.slt(x, limit)
                    }
                };
                goals.push(match b.eval(goal, &model) {
                    1 => goal,
                    _ => b.not(goal),
                });
            }
            let mut known = Words::default();
            let mut q = Question::new(&b, &mut known);
            for goal in &goals {
                assert!(
                    q.learn(*goal, Fact::truth(q.w, true)).is_ok(),
                    "round {round}"
                );
            }
            assert!(q.sink().is_ok(), "round {round}");
            q.link(&goals);
            assert!(q.spread().is_ok(), "round {round}");
            for t in q.order.clone() {
                let (fact, value) = (q.fact(t), q.w.signed(b.eval(t, &model)));
                assert!(
                    fact.has(q.w, value),
                    "round {round}: {value} of {:?}",
                    b.node(t)
                );
            }
            match known.decide(&b, &goals, 20) {
                Decision::Sat(m) => {
                    assert!(goals.iter().all(|g| b.eval(*g, &m) == 1));
                    found += 1;
                }
                Decision::Unsat { .. } => panic!("round {round}: the inputs exist"),
                Decision::Unknown => {}
            }
        }
        assert!(found > 20_000, "{found}");
    }

    /// Every value that is possible stays possible, and the verdict is that of brute force.
    #[test]
    fn verdicts_agree_with_brute_force() {
        let mut r = Rng(0xFAC7);
        let (mut sat, mut unsat, mut early) = (0, 0, 0);
        for round in 0..60_000 {
            // Wider words leave more room for ranges, and one input is enough for them.
            let width = if round % 2 == 0 { 4 } else { 8 };
            let mut b = Bank::new(width);
            let x = b.var();
            let y = if width == 4 {
                b.var()
            } else {
                let more = b.constant(r.below(256) as i64);
                b.add(x, more)
            };
            let goals: Vec<Term> = (0..1 + round % 4)
                .map(|_| random_cond(&mut b, &mut r, x, y))
                .collect();
            let model = |n: u64| Model {
                bv: if width == 4 {
                    vec![n & 15, n >> 4]
                } else {
                    vec![n]
                },
                bools: Vec::new(),
            };
            let holds = |n: &u64| goals.iter().all(|g| b.eval(*g, &model(*n)) == 1);
            let all: Vec<u64> = (0..256).filter(holds).collect();
            let mut words = Words::default();
            let mut q = Question::new(&b, &mut words);
            let mut possible = goals
                .iter()
                .all(|g| q.learn(*g, Fact::truth(q.w, true)).is_ok())
                && q.sink().is_ok();
            q.link(&goals);
            possible = possible && q.spread().is_ok();
            assert!(
                possible || all.is_empty(),
                "round {round}: a value was lost"
            );
            if possible {
                for t in q.order.clone() {
                    let fact = q.fact(t);
                    for n in &all {
                        let value = q.w.signed(b.eval(t, &model(*n)));
                        assert!(
                            fact.has(q.w, value),
                            "round {round}: {value} of {:?} is not in {fact:?}",
                            b.node(t)
                        );
                    }
                }
            }
            early += usize::from(!possible);
            match words.decide(&b, &goals, 1000) {
                Decision::Sat(m) => {
                    assert!(goals.iter().all(|g| b.eval(*g, &m) == 1));
                    sat += 1;
                }
                Decision::Unsat { .. } => {
                    assert!(all.is_empty(), "round {round}");
                    unsat += 1;
                }
                Decision::Unknown => panic!("round {round}: 256 inputs are not too many"),
            }
        }
        assert!(
            sat > 1000 && unsat > 1000 && early > 1000,
            "{sat} {unsat} {early}"
        );
    }

    /// Parts of a sum that go beyond every word, and others that lead back. A false law was proved
    /// when what was counted stopped at some limit in between.
    #[test]
    fn ranges_of_sums_that_were_too_far_away_say_nothing() {
        let mut b = Bank::new(64);
        let parts = [
            (i64::MIN, i64::MAX - 20, i64::MAX - 2),
            (i64::MIN + 1, i64::MIN, i64::MIN),
            (i64::MIN, 1 << 62, (1 << 62) + 20),
        ];
        let zero = b.constant(0);
        let (mut sum, mut goals, mut model) = (zero, Vec::new(), Model::default());
        for (k, least, value) in parts {
            let x = b.var();
            let [k, least, most] = [k, least, least + 20].map(|n| b.constant(n));
            let part = b.mul(x, k);
            sum = b.add(sum, part);
            goals.extend([b.sle(least, x), b.sle(x, most)]);
            model.bv.push(value as u64);
        }
        goals.push(b.eq(sum, zero));
        assert!(goals.iter().all(|g| b.eval(*g, &model) == 1));
        assert_ne!(Words::default().decide(&b, &goals, 16), NONE);
    }

    /// A sum is computed again for each of its parts that changes, and once each part was looked
    /// for among all the others. This took ten seconds.
    #[test]
    fn long_sums_do_not_take_long() {
        let mut b = Bank::new(64);
        let (zero, one) = (b.constant(0), b.constant(1));
        let (mut sum, mut goals) = (zero, Vec::new());
        for i in 0..4000 {
            let (x, limit) = (b.var(), b.constant(i));
            let below = b.slt(x, limit);
            let counted = b.ite(below, one, zero);
            sum = b.add(sum, counted);
            goals.push(below);
        }
        let count = b.constant(3999);
        goals.push(b.eq(sum, count));
        goals.reverse();
        let start = std::time::Instant::now();
        let _ = Words::default().decide(&b, &goals, 16);
        assert!(start.elapsed().as_secs() < 5);
    }

    /// A number near a limit, near a power of two, small, or any.
    fn edge(r: &mut Rng, w: Width) -> i64 {
        let power = 1i64 << r.below(u64::from(w.0) - 1);
        let near = r.below(30) as i64;
        let n = match r.below(7) {
            0 => power,
            1 => -power,
            2 => power - 1,
            3 => near - 15,
            4 => w.max() - near,
            5 => w.min() + near,
            _ => (r.below(u64::MAX) as i64).wrapping_mul(power | 5),
        };
        w.signed(n as u64 & w.mask())
    }

    /// Something that is true of `n`, of every kind that a fact can tell.
    fn about(r: &mut Rng, w: Width, n: i64) -> Fact {
        let mut all = Fact::any(w);
        let mut also = |new: Option<Fact>| {
            all = new.and_then(|new| all.both(&new, w)).expect("`n` is left");
        };
        if r.below(4) == 0 {
            let mut few: Vec<i64> = (0..r.below(6)).map(|_| edge(r, w)).collect();
            few.push(n);
            also(Fact::of(w, &mut few));
        }
        if r.below(2) == 0 {
            let (a, b) = (edge(r, w), n.saturating_add(r.below(30) as i64));
            also(Fact::between(w, a.min(n), b.min(w.max())));
        }
        if r.below(3) == 0 {
            let some = r.below(u64::MAX) & r.below(u64::MAX);
            also(Fact::bits(w, !n as u64 & some, n as u64 & some));
        }
        if r.below(3) == 0 {
            let divisor = [1 + r.below(12), 1 << r.below(63), 1 + r.below(1 << 62)];
            let divisor = i128::from(divisor[r.below(3) as usize]);
            let residue = Residue::new(divisor, i128::from(n));
            also(Fact::any(w).with_residue(w, residue));
        }
        all
    }

    /// Every operation, with facts about its operands and its result that some inputs meet.
    #[test]
    fn no_rule_excludes_the_inputs_that_the_facts_are_about() {
        let mut r = Rng(0xABCD);
        for round in 0..300_000 {
            let w = Width([64, 64, 16, 8][r.below(4) as usize]);
            let mut b = Bank::new(w.0);
            let (mut words, choice) = (vec![b.var(), b.var(), b.var()], b.bool_var());
            let model = Model {
                bv: (0..3).map(|_| edge(&mut r, w) as u64 & w.mask()).collect(),
                bools: vec![r.below(2) == 1],
            };
            let mut asked = Vec::new();
            for _ in 0..1 + r.below(3) {
                let [x, y, z] = [0; 3].map(|_| match r.below(4) {
                    0 => b.constant(edge(&mut r, w)),
                    _ => words[r.below(words.len() as u64) as usize],
                });
                let new = match r.below(14) {
                    0 => b.mul(x, y),
                    1 => b.sdiv(x, y),
                    2 => b.srem(x, y),
                    3 => b.bv_and(x, y),
                    4 => b.bv_or(x, y),
                    5 => b.bv_xor(x, y),
                    6 => b.shl(x, y),
                    7 => b.lshr(x, y),
                    8 => b.ashr(x, y),
                    9 => b.ite(choice, x, y),
                    10 => b.eq(x, y),
                    11 => b.slt(x, y),
                    _ => [x, y, z].into_iter().fold(z, |sum, t| {
                        let k = b.constant(edge(&mut r, w));
                        let part = b.mul(t, k);
                        b.add(sum, part)
                    }),
                };
                asked.push(new);
                if !b.is_bool(new) {
                    words.push(new);
                }
            }
            asked.extend(&words[..3]);
            let mut known = Words::default();
            let mut q = Question::new(&b, &mut known);
            q.link(&asked);
            for t in &asked {
                let value = w.signed(b.eval(*t, &model));
                let fact = match b.is_bool(*t) {
                    true => Fact::truth(w, value == 1),
                    false => about(&mut r, w, value),
                };
                assert!(q.learn(*t, fact).is_ok(), "round {round}");
            }
            assert!(q.spread().is_ok(), "round {round}: {:?}", b.node(asked[0]));
            for t in q.order.clone() {
                let (fact, value) = (q.fact(t), w.signed(b.eval(t, &model)));
                let cases = match fact.known() {
                    Some(_) => vec![fact],
                    None => split(&fact, w),
                };
                assert!(
                    fact.has(w, value) && cases.iter().any(|c| c.has(w, value)),
                    "round {round}: {value} of {:?} is not in {fact:?}",
                    b.node(t)
                );
            }
        }
    }
}
