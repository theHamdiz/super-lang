//! Bitvector and boolean terms for the symbolic tier of `super verify`.
//!
//! Terms are hash-consed and simplified as they are built. Arithmetic wraps at
//! the bank's width, exactly as the VM's `i64` operations do. Sums are kept in
//! a canonical linear form, and equalities are also compared as polynomials
//! over Z/2^w, so ring identities are closed by rewriting instead of by search.
//!
//! The width is a parameter only so tests can check the same code exhaustively
//! at 4 and 8 bits. Laws always use 64.

use super::float::Format;
use super::hash::HashMap;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Term(u32);

impl Term {
    pub(super) fn index(self) -> usize {
        self.0 as usize
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Node {
    // Booleans.
    True,
    False,
    BoolVar(u32),
    Not(Term),
    And(Term, Term),
    BoolEq(Term, Term),
    Eq(Term, Term),
    Slt(Term, Term),
    // Bitvectors.
    Var(u32),
    /// A variable with one of the values 0 to 9. It has a number like the others.
    Digit(u32),
    /// `constant + Σ coefficient * atom`; atoms ascending, coefficients non-zero.
    Lin(Box<[(Term, u64)]>, u64),
    Mul(Term, Term),
    /// Truncating signed division. Division by zero yields the all-ones
    /// magnitude; callers must guard it, because the VM panics there.
    Sdiv(Term, Term),
    Srem(Term, Term),
    BvAnd(Term, Term),
    BvOr(Term, Term),
    BvXor(Term, Term),
    /// Shift amounts are taken modulo the width.
    Shl(Term, Term),
    Lshr(Term, Term),
    Ashr(Term, Term),
    /// The sort is that of the two branches.
    Ite(Term, Term, Term),
    // Floats, as their bits. No operation tells one NaN from another.
    FFromInt(Term),
    FAdd(Term, Term),
    FMul(Term, Term),
    FDiv(Term, Term),
    FLt(Term, Term),
    FEq(Term, Term),
}

/// Values for the variables, indexed by variable number.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Model {
    pub bv: Vec<u64>,
    pub bools: Vec<bool>,
}

/// A model that remembers the values of terms, which never change.
pub struct Witness {
    model: Model,
    /// Each value with the round in which it was found.
    known: Vec<(u32, u64)>,
    round: u32,
}

impl Witness {
    pub fn new(model: Model) -> Self {
        Self {
            model,
            known: Vec::new(),
            round: 1,
        }
    }

    /// Another model, in the memory of this one.
    pub fn replace(&mut self, model: Model) {
        self.model = model;
        self.round = self.round.wrapping_add(1);
        if self.round == 0 {
            self.known.fill((0, 0));
            self.round = 1;
        }
    }

    fn get(&self, t: Term) -> Option<u64> {
        let (round, value) = self.known[t.0 as usize];
        (round == self.round).then_some(value)
    }

    /// Booleans are 0 or 1. Iterative, because path conditions of long executions nest deeply.
    pub fn eval(&mut self, bank: &Bank, root: Term) -> u64 {
        self.known.resize(bank.len(), (0, 0));
        let mut open = vec![root];
        while let Some(&t) = open.last() {
            if self.get(t).is_none() {
                let before = open.len();
                bank.children(t, |c| {
                    if self.get(c).is_none() {
                        open.push(c);
                    }
                });
                if open.len() > before {
                    continue;
                }
                let value = |c: &Term| self.get(*c).unwrap_or(0);
                let value = bank.value(t, &self.model, value);
                self.known[t.0 as usize] = (self.round, value);
            }
            open.pop();
        }
        self.get(root).unwrap_or(0)
    }
}

pub(super) type Poly = BTreeMap<Vec<Term>, u64>;

const MAX_MONOMIALS: usize = 256;
const MAX_DEGREE: usize = 8;

pub struct Bank {
    width: u32,
    nodes: Vec<Node>,
    index: HashMap<Node, Term>,
    is_bool: Vec<bool>,
    polys: HashMap<Term, Option<Poly>>,
    ranges: HashMap<Term, (i64, i64)>,
    bv_vars: u32,
    bool_vars: u32,
}

impl Bank {
    /// `width` must be a power of two no greater than 64.
    pub fn new(width: u32) -> Self {
        assert!(width.is_power_of_two() && width <= 64);
        Self {
            width,
            nodes: Vec::new(),
            index: HashMap::default(),
            is_bool: Vec::new(),
            polys: HashMap::default(),
            ranges: HashMap::default(),
            bv_vars: 0,
            bool_vars: 0,
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn node(&self, t: Term) -> &Node {
        &self.nodes[t.0 as usize]
    }

    pub fn is_bool(&self, t: Term) -> bool {
        self.is_bool[t.0 as usize]
    }

    pub fn mask(&self) -> u64 {
        if self.width == 64 {
            u64::MAX
        } else {
            (1 << self.width) - 1
        }
    }

    /// Sign-extend a masked value.
    pub fn signed(&self, v: u64) -> i64 {
        let s = 64 - self.width;
        ((v << s) as i64) >> s
    }

    fn min_value(&self) -> u64 {
        1 << (self.width - 1)
    }

    fn mk(&mut self, node: Node) -> Term {
        if let Some(&t) = self.index.get(&node) {
            return t;
        }
        let is_bool = match &node {
            Node::True
            | Node::False
            | Node::BoolVar(_)
            | Node::Not(_)
            | Node::And(..)
            | Node::BoolEq(..)
            | Node::Eq(..)
            | Node::Slt(..)
            | Node::FLt(..)
            | Node::FEq(..) => true,
            Node::Ite(_, a, _) => self.is_bool(*a),
            _ => false,
        };
        let t = Term(self.nodes.len() as u32);
        self.nodes.push(node.clone());
        self.is_bool.push(is_bool);
        self.index.insert(node, t);
        t
    }

    // ---- bitvectors -----------------------------------------------------

    pub fn var(&mut self) -> Term {
        self.bv_vars += 1;
        self.mk(Node::Var(self.bv_vars - 1))
    }

    /// A new variable for a decimal digit.
    pub fn digit(&mut self) -> Term {
        debug_assert!(self.width >= 5);
        self.bv_vars += 1;
        self.mk(Node::Digit(self.bv_vars - 1))
    }

    pub fn constant(&mut self, v: i64) -> Term {
        let v = v as u64 & self.mask();
        self.mk(Node::Lin(Box::new([]), v))
    }

    pub fn as_const(&self, t: Term) -> Option<i64> {
        match self.node(t) {
            Node::Lin(terms, c) if terms.is_empty() => Some(self.signed(*c)),
            _ => None,
        }
    }

    fn lin_parts(&self, t: Term) -> (Vec<(Term, u64)>, u64) {
        match self.node(t) {
            Node::Lin(terms, c) => (terms.to_vec(), *c),
            _ => (vec![(t, 1)], 0),
        }
    }

    fn mk_lin(&mut self, terms: Vec<(Term, u64)>, c: u64) -> Term {
        if c == 0 && terms.len() == 1 && terms[0].1 == 1 {
            return terms[0].0;
        }
        self.mk(Node::Lin(terms.into(), c))
    }

    /// `a + k * b`
    fn add_scaled(&mut self, a: Term, k: u64, b: Term) -> Term {
        let mask = self.mask();
        let (xs, c) = self.lin_parts(a);
        let (ys, d) = self.lin_parts(b);
        let mut sum: BTreeMap<Term, u64> = xs.into_iter().collect();
        for (t, m) in ys {
            let e = sum.entry(t).or_insert(0);
            *e = e.wrapping_add(m.wrapping_mul(k)) & mask;
        }
        let terms = sum.into_iter().filter(|(_, m)| *m != 0).collect();
        self.mk_lin(terms, c.wrapping_add(d.wrapping_mul(k)) & mask)
    }

    pub fn add(&mut self, a: Term, b: Term) -> Term {
        self.add_scaled(a, 1, b)
    }

    pub fn sub(&mut self, a: Term, b: Term) -> Term {
        let k = self.mask();
        self.add_scaled(a, k, b)
    }

    pub fn neg(&mut self, a: Term) -> Term {
        let zero = self.constant(0);
        self.sub(zero, a)
    }

    pub fn bv_not(&mut self, a: Term) -> Term {
        let m1 = self.constant(-1);
        self.sub(m1, a)
    }

    pub fn mul(&mut self, a: Term, b: Term) -> Term {
        let zero = self.constant(0);
        match (self.as_const(a), self.as_const(b)) {
            (Some(k), _) => return self.add_scaled(zero, k as u64, b),
            (_, Some(k)) => return self.add_scaled(zero, k as u64, a),
            _ => {}
        }
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        self.mk(Node::Mul(a, b))
    }

    pub fn sdiv(&mut self, a: Term, b: Term) -> Term {
        match (self.as_const(a), self.as_const(b)) {
            (Some(x), Some(y)) => {
                let v = self.eval_sdiv(x as u64 & self.mask(), y as u64 & self.mask());
                self.constant(v as i64)
            }
            (_, Some(1)) => a,
            (_, Some(-1)) => self.neg(a),
            _ => self.mk(Node::Sdiv(a, b)),
        }
    }

    pub fn srem(&mut self, a: Term, b: Term) -> Term {
        match (self.as_const(a), self.as_const(b)) {
            (Some(x), Some(y)) => {
                let v = self.eval_srem(x as u64 & self.mask(), y as u64 & self.mask());
                self.constant(v as i64)
            }
            (_, Some(1 | -1)) => self.constant(0),
            _ => self.mk(Node::Srem(a, b)),
        }
    }

    pub fn bv_and(&mut self, a: Term, b: Term) -> Term {
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        if a == b {
            return a;
        }
        for (x, y) in [(a, b), (b, a)] {
            match self.as_const(x) {
                Some(0) => return x,
                Some(-1) => return y,
                Some(k) => {
                    if let Some(j) = self.as_const(y) {
                        return self.constant(k & j);
                    }
                }
                None => {}
            }
        }
        if self.bv_not(a) == b {
            return self.constant(0);
        }
        self.mk(Node::BvAnd(a, b))
    }

    pub fn bv_or(&mut self, a: Term, b: Term) -> Term {
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        if a == b {
            return a;
        }
        for (x, y) in [(a, b), (b, a)] {
            match self.as_const(x) {
                Some(0) => return y,
                Some(-1) => return x,
                Some(k) => {
                    if let Some(j) = self.as_const(y) {
                        return self.constant(k | j);
                    }
                }
                None => {}
            }
        }
        if self.bv_not(a) == b {
            return self.constant(-1);
        }
        self.mk(Node::BvOr(a, b))
    }

    pub fn bv_xor(&mut self, a: Term, b: Term) -> Term {
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        if a == b {
            return self.constant(0);
        }
        for (x, y) in [(a, b), (b, a)] {
            match self.as_const(x) {
                Some(0) => return y,
                Some(-1) => return self.bv_not(y),
                Some(k) => {
                    if let Some(j) = self.as_const(y) {
                        return self.constant(k ^ j);
                    }
                }
                None => {}
            }
        }
        if self.bv_not(a) == b {
            return self.constant(-1);
        }
        self.mk(Node::BvXor(a, b))
    }

    pub fn shl(&mut self, a: Term, s: Term) -> Term {
        if let Some(k) = self.as_const(s) {
            let k = k as u64 & u64::from(self.width - 1);
            let factor = self.constant((1u64 << k) as i64);
            return self.mul(a, factor);
        }
        if self.as_const(a) == Some(0) {
            return a;
        }
        self.mk(Node::Shl(a, s))
    }

    pub fn lshr(&mut self, a: Term, s: Term) -> Term {
        if let Some(k) = self.as_const(s) {
            let k = k as u64 & u64::from(self.width - 1);
            if k == 0 {
                return a;
            }
            if let Some(x) = self.as_const(a) {
                return self.constant(((x as u64 & self.mask()) >> k) as i64);
            }
            let k = self.constant(k as i64);
            return self.mk(Node::Lshr(a, k));
        }
        if self.as_const(a) == Some(0) {
            return a;
        }
        self.mk(Node::Lshr(a, s))
    }

    pub fn ashr(&mut self, a: Term, s: Term) -> Term {
        if let Some(k) = self.as_const(s) {
            let k = k as u64 & u64::from(self.width - 1);
            if k == 0 {
                return a;
            }
            if let Some(x) = self.as_const(a) {
                return self.constant(x >> k);
            }
            let k = self.constant(k as i64);
            return self.mk(Node::Ashr(a, k));
        }
        if matches!(self.as_const(a), Some(0 | -1)) {
            return a;
        }
        self.mk(Node::Ashr(a, s))
    }

    // ---- floats ---------------------------------------------------------

    /// The bits of the nearest float.
    pub fn float_from_int(&mut self, a: Term) -> Term {
        match self.as_const(a) {
            Some(n) => self.float(n as f64),
            None => self.mk(Node::FFromInt(a)),
        }
    }

    pub fn float(&mut self, x: f64) -> Term {
        let bits = Format::of(self.width).encode(x);
        self.constant(bits as i64)
    }

    pub fn as_float(&self, t: Term) -> Option<f64> {
        let bits = self.as_const(t)? as u64 & self.mask();
        Some(Format::of(self.width).decode(bits))
    }

    fn float_op(
        &mut self,
        a: Term,
        b: Term,
        known: fn(f64, f64) -> f64,
        node: fn(Term, Term) -> Node,
    ) -> Term {
        match (self.as_float(a), self.as_float(b)) {
            (Some(x), Some(y)) => self.float(known(x, y)),
            _ => self.mk(node(a, b)),
        }
    }

    pub fn float_add(&mut self, a: Term, b: Term) -> Term {
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        self.float_op(a, b, |x, y| x + y, Node::FAdd)
    }

    pub fn float_sub(&mut self, a: Term, b: Term) -> Term {
        let b = self.float_neg(b);
        self.float_add(a, b)
    }

    pub fn float_mul(&mut self, a: Term, b: Term) -> Term {
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        self.float_op(a, b, |x, y| x * y, Node::FMul)
    }

    pub fn float_div(&mut self, a: Term, b: Term) -> Term {
        self.float_op(a, b, |x, y| x / y, Node::FDiv)
    }

    pub fn float_neg(&mut self, a: Term) -> Term {
        let sign = self.constant(self.min_value() as i64);
        self.bv_xor(a, sign)
    }

    pub fn float_abs(&mut self, a: Term) -> Term {
        let size = self.constant((self.min_value() - 1) as i64);
        self.bv_and(a, size)
    }

    pub fn float_lt(&mut self, a: Term, b: Term) -> Term {
        match (self.as_float(a), self.as_float(b)) {
            (Some(x), Some(y)) => self.boolean(x < y),
            _ if a == b => self.boolean(false),
            _ => self.mk(Node::FLt(a, b)),
        }
    }

    pub fn float_eq(&mut self, a: Term, b: Term) -> Term {
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        match (self.as_float(a), self.as_float(b)) {
            (Some(x), Some(y)) => self.boolean(x == y),
            _ => self.mk(Node::FEq(a, b)),
        }
    }

    // ---- ranges ---------------------------------------------------------

    /// Two numbers that the signed value is never outside of, as far as the term itself tells.
    pub fn range(&mut self, t: Term) -> (i64, i64) {
        self.range_within(t, 0)
    }

    fn wide_range(&mut self, t: Term, depth: usize) -> (i128, i128) {
        let (lo, hi) = self.range_within(t, depth);
        (i128::from(lo), i128::from(hi))
    }

    fn range_within(&mut self, t: Term, depth: usize) -> (i64, i64) {
        let limits = (
            self.signed(self.min_value()),
            self.signed(self.min_value() - 1),
        );
        if depth > 100 {
            return limits;
        }
        if let Some(known) = self.ranges.get(&t) {
            return *known;
        }
        let of_corners = |xs: [i128; 4]| {
            let least = xs.iter().copied().fold(i128::MAX, i128::min);
            (least, xs.iter().copied().fold(i128::MIN, i128::max))
        };
        let all = (i128::from(limits.0), i128::from(limits.1));
        let (lo, hi) = match self.nodes[t.0 as usize].clone() {
            Node::Digit(_) => (0, 9),
            Node::Lin(terms, c) => {
                let mut sum = (i128::from(self.signed(c)), i128::from(self.signed(c)));
                for (atom, k) in terms {
                    let (lo, hi) = self.wide_range(atom, depth + 1);
                    let k = i128::from(self.signed(k));
                    sum.0 += (lo * k).min(hi * k);
                    sum.1 += (lo * k).max(hi * k);
                    if sum.0 < all.0 || sum.1 > all.1 {
                        break;
                    }
                }
                sum
            }
            Node::Mul(a, b) => {
                let ((a, b), (c, d)) =
                    (self.wide_range(a, depth + 1), self.wide_range(b, depth + 1));
                of_corners([a * c, a * d, b * c, b * d])
            }
            Node::Sdiv(a, b) => match (self.wide_range(a, depth + 1), self.as_const(b)) {
                (_, None | Some(0 | -1)) => all,
                ((lo, hi), Some(k)) => {
                    let k = i128::from(k);
                    of_corners([lo / k, hi / k, lo / k, hi / k])
                }
            },
            Node::Srem(a, b) => {
                let (lo, hi) = self.wide_range(a, depth + 1);
                let most = match self.as_const(b) {
                    None | Some(0) => all.1,
                    Some(k) => i128::from(k.unsigned_abs()) - 1,
                };
                (lo.min(0).max(-most), hi.max(0).min(most))
            }
            Node::BvAnd(a, b) => {
                match (self.wide_range(a, depth + 1), self.wide_range(b, depth + 1)) {
                    ((0.., p), (0.., q)) => (0, p.min(q)),
                    ((0.., p), _) | (_, (0.., p)) => (0, p),
                    _ => all,
                }
            }
            Node::BvOr(a, b) | Node::BvXor(a, b) => {
                match (self.wide_range(a, depth + 1), self.wide_range(b, depth + 1)) {
                    ((0.., p), (0.., q)) => {
                        (0, (p.max(q) as u128 + 1).next_power_of_two() as i128 - 1)
                    }
                    _ => all,
                }
            }
            Node::Lshr(a, s) => match (self.wide_range(a, depth + 1), self.as_const(s)) {
                ((lo @ 0.., hi), Some(k)) => (lo >> k, hi >> k),
                (_, Some(k)) => (0, i128::from(self.mask() >> k)),
                ((0.., hi), None) => (0, hi),
                _ => all,
            },
            Node::Ashr(a, s) => match (self.wide_range(a, depth + 1), self.as_const(s)) {
                ((lo, hi), Some(k)) => (lo >> k, hi >> k),
                ((lo, hi), None) => (lo.min(0), hi.max(0)),
            },
            Node::Ite(_, a, b) => {
                let ((a, b), (c, d)) =
                    (self.wide_range(a, depth + 1), self.wide_range(b, depth + 1));
                (a.min(c), b.max(d))
            }
            _ => all,
        };
        // Beyond the limits the value has wrapped around, and may be anything.
        let range = if lo < all.0 || hi > all.1 {
            limits
        } else {
            (lo as i64, hi as i64)
        };
        self.ranges.insert(t, range);
        range
    }

    // ---- booleans -------------------------------------------------------

    pub fn bool_var(&mut self) -> Term {
        self.bool_vars += 1;
        self.mk(Node::BoolVar(self.bool_vars - 1))
    }

    pub fn boolean(&mut self, b: bool) -> Term {
        self.mk(if b { Node::True } else { Node::False })
    }

    pub fn as_bool(&self, t: Term) -> Option<bool> {
        match self.node(t) {
            Node::True => Some(true),
            Node::False => Some(false),
            _ => None,
        }
    }

    pub fn not(&mut self, a: Term) -> Term {
        match *self.node(a) {
            Node::True => self.boolean(false),
            Node::False => self.boolean(true),
            Node::Not(x) => x,
            _ => self.mk(Node::Not(a)),
        }
    }

    pub fn and(&mut self, a: Term, b: Term) -> Term {
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        if a == b {
            return a;
        }
        for (x, y) in [(a, b), (b, a)] {
            match self.as_bool(x) {
                Some(true) => return y,
                Some(false) => return x,
                None => {}
            }
        }
        if self.not(a) == b {
            return self.boolean(false);
        }
        self.mk(Node::And(a, b))
    }

    pub fn or(&mut self, a: Term, b: Term) -> Term {
        let (x, y) = (self.not(a), self.not(b));
        let both = self.and(x, y);
        self.not(both)
    }

    pub fn implies(&mut self, a: Term, b: Term) -> Term {
        let na = self.not(a);
        self.or(na, b)
    }

    pub fn bool_eq(&mut self, a: Term, b: Term) -> Term {
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        if a == b {
            return self.boolean(true);
        }
        for (x, y) in [(a, b), (b, a)] {
            match self.as_bool(x) {
                Some(true) => return y,
                Some(false) => return self.not(y),
                None => {}
            }
        }
        if self.not(a) == b {
            return self.boolean(false);
        }
        self.mk(Node::BoolEq(a, b))
    }

    /// Equality of two bitvectors, decided here when the polynomial difference
    /// is a constant.
    pub fn eq(&mut self, a: Term, b: Term) -> Term {
        if a == b {
            return self.boolean(true);
        }
        let diff = self.sub(a, b);
        if let Some(c) = self.as_const(diff) {
            return self.boolean(c == 0);
        }
        if let Some(p) = self.poly(diff) {
            if p.is_empty() {
                return self.boolean(true);
            }
            if p.len() == 1 && p.contains_key(&Vec::new()) {
                return self.boolean(false);
            }
        }
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        self.mk(Node::Eq(a, b))
    }

    pub fn slt(&mut self, a: Term, b: Term) -> Term {
        if a == b {
            return self.boolean(false);
        }
        let (x, y) = (self.as_const(a), self.as_const(b));
        if let (Some(x), Some(y)) = (x, y) {
            return self.boolean(x < y);
        }
        let (min, max) = (
            self.signed(self.min_value()),
            self.signed(self.min_value() - 1),
        );
        if y == Some(min) || x == Some(max) {
            return self.boolean(false);
        }
        let ((least, most), (low, high)) = (self.range(a), self.range(b));
        if most < low || least >= high {
            return self.boolean(most < low);
        }
        self.mk(Node::Slt(a, b))
    }

    pub fn sle(&mut self, a: Term, b: Term) -> Term {
        let gt = self.slt(b, a);
        self.not(gt)
    }

    /// If-then-else over two bitvectors or two booleans.
    pub fn ite(&mut self, c: Term, a: Term, b: Term) -> Term {
        if a == b {
            return a;
        }
        match *self.node(c) {
            Node::True => return a,
            Node::False => return b,
            Node::Not(d) => return self.ite(d, b, a),
            _ => {}
        }
        if self.is_bool(a) {
            let then = self.implies(c, a);
            let nc = self.not(c);
            let other = self.implies(nc, b);
            return self.and(then, other);
        }
        self.mk(Node::Ite(c, a, b))
    }

    // ---- polynomials ----------------------------------------------------

    /// The term as a polynomial over its non-arithmetic subterms, or `None`
    /// when expanding it would exceed the size limits.
    pub(super) fn poly(&mut self, t: Term) -> Option<Poly> {
        if let Some(p) = self.polys.get(&t) {
            return p.clone();
        }
        let p = self.poly_uncached(t);
        self.polys.insert(t, p.clone());
        p
    }

    fn poly_uncached(&mut self, t: Term) -> Option<Poly> {
        let mask = self.mask();
        match self.node(t).clone() {
            Node::Lin(terms, c) => {
                let mut out = Poly::new();
                if c != 0 {
                    out.insert(Vec::new(), c);
                }
                for (atom, k) in terms {
                    let p = self.poly(atom)?;
                    accumulate(&mut out, &p, k, mask);
                    if out.len() > MAX_MONOMIALS {
                        return None;
                    }
                }
                Some(out)
            }
            Node::Mul(a, b) => {
                let (p, q) = (self.poly(a)?, self.poly(b)?);
                if p.len() * q.len() > MAX_MONOMIALS {
                    return None;
                }
                let mut out = Poly::new();
                for (m, j) in &p {
                    for (n, k) in &q {
                        if m.len() + n.len() > MAX_DEGREE {
                            return None;
                        }
                        let mut mono = [m.as_slice(), n.as_slice()].concat();
                        mono.sort_unstable();
                        let one = Poly::from([(mono, 1)]);
                        accumulate(&mut out, &one, j.wrapping_mul(*k), mask);
                    }
                }
                Some(out)
            }
            // `a % b == a - (a / b) * b`, also under this module's reading of
            // division by zero.
            Node::Srem(a, b) => {
                let q = self.sdiv(a, b);
                let qb = self.mul(q, b);
                let r = self.sub(a, qb);
                self.poly(r)
            }
            _ => Some(Poly::from([(vec![t], 1)])),
        }
    }

    // ---- evaluation -----------------------------------------------------

    fn eval_sdiv(&self, x: u64, y: u64) -> u64 {
        let (q, _) = self.divide_magnitudes(x, y);
        if (self.signed(x) < 0) != (self.signed(y) < 0) {
            q.wrapping_neg() & self.mask()
        } else {
            q
        }
    }

    fn eval_srem(&self, x: u64, y: u64) -> u64 {
        let (_, r) = self.divide_magnitudes(x, y);
        if self.signed(x) < 0 {
            r.wrapping_neg() & self.mask()
        } else {
            r
        }
    }

    fn divide_magnitudes(&self, x: u64, y: u64) -> (u64, u64) {
        let (x, y) = (
            self.signed(x).unsigned_abs() & self.mask(),
            self.signed(y).unsigned_abs() & self.mask(),
        );
        match x.checked_div(y) {
            Some(q) => (q, x % y),
            None => (self.mask(), x),
        }
    }

    /// Evaluate under a model; booleans are 0 or 1.
    pub fn eval(&self, root: Term, model: &Model) -> u64 {
        Witness::new(model.clone()).eval(self, root)
    }

    /// The value of `t`, given those of its children.
    pub(super) fn value(&self, t: Term, model: &Model, g: impl Fn(&Term) -> u64) -> u64 {
        let sh = |s: &Term| g(s) & u64::from(self.width - 1);
        let f = || Format::of(self.width);
        match self.node(t) {
            Node::True => 1,
            Node::False => 0,
            Node::BoolVar(i) => u64::from(model.bools.get(*i as usize).copied().unwrap_or(false)),
            Node::Var(i) => model.bv.get(*i as usize).copied().unwrap_or(0) & self.mask(),
            Node::Digit(i) => model.bv.get(*i as usize).copied().unwrap_or(0) % 10,
            Node::Not(a) => 1 - g(a),
            Node::And(a, b) => g(a) & g(b),
            Node::BoolEq(a, b) | Node::Eq(a, b) => u64::from(g(a) == g(b)),
            Node::Slt(a, b) => u64::from(self.signed(g(a)) < self.signed(g(b))),
            Node::Lin(terms, c) => terms.iter().fold(*c, |acc, (t, k)| {
                acc.wrapping_add(g(t).wrapping_mul(*k)) & self.mask()
            }),
            Node::Mul(a, b) => g(a).wrapping_mul(g(b)) & self.mask(),
            Node::Sdiv(a, b) => self.eval_sdiv(g(a), g(b)),
            Node::Srem(a, b) => self.eval_srem(g(a), g(b)),
            Node::BvAnd(a, b) => g(a) & g(b),
            Node::BvOr(a, b) => g(a) | g(b),
            Node::BvXor(a, b) => g(a) ^ g(b),
            Node::Shl(a, s) => (g(a) << sh(s)) & self.mask(),
            Node::Lshr(a, s) => g(a) >> sh(s),
            Node::Ashr(a, s) => (self.signed(g(a)) >> sh(s)) as u64 & self.mask(),
            Node::Ite(c, a, b) => {
                if g(c) == 1 {
                    g(a)
                } else {
                    g(b)
                }
            }
            Node::FFromInt(a) => f().encode(self.signed(g(a)) as f64),
            Node::FAdd(a, b) => f().encode(f().decode(g(a)) + f().decode(g(b))),
            Node::FMul(a, b) => f().encode(f().decode(g(a)) * f().decode(g(b))),
            Node::FDiv(a, b) => f().encode(f().decode(g(a)) / f().decode(g(b))),
            Node::FLt(a, b) => u64::from(f().decode(g(a)) < f().decode(g(b))),
            Node::FEq(a, b) => u64::from(f().decode(g(a)) == f().decode(g(b))),
        }
    }

    /// The value of `t` if `facts`, the values of some terms, settle it. Large terms are not
    /// looked through.
    pub fn settled(&self, t: Term, facts: &HashMap<Term, u64>) -> Option<u64> {
        const LARGEST: usize = 400;
        let nothing = Model::default();
        let mut found: HashMap<Term, u64> = HashMap::default();
        let mut open = vec![t];
        let mut steps = 0;
        while let Some(&t) = open.last() {
            steps += 1;
            if steps > LARGEST {
                return None;
            }
            let get = |c: &Term| facts.get(c).or_else(|| found.get(c)).copied();
            if get(&t).is_none() {
                if matches!(
                    self.node(t),
                    Node::Var(_) | Node::Digit(_) | Node::BoolVar(_)
                ) {
                    return None;
                }
                let before = open.len();
                self.children(t, |c| {
                    if get(&c).is_none() {
                        open.push(c);
                    }
                });
                if open.len() > before {
                    continue;
                }
                let value = self.value(t, &nothing, |c| get(c).unwrap_or(0));
                found.insert(t, value);
            }
            open.pop();
        }
        facts.get(&t).or_else(|| found.get(&t)).copied()
    }

    /// Two numbers that `t` lies between where all of `path` holds: what the term itself tells,
    /// and the comparisons with constants.
    pub fn bounds(&mut self, t: Term, path: &[Term]) -> (i64, i64) {
        let (mut lo, mut hi) = self.range(t);
        let mut open: Vec<Term> = path.to_vec();
        while let Some(c) = open.pop() {
            let (c, holds) = match *self.node(c) {
                Node::Not(c) => (c, false),
                _ => (c, true),
            };
            match *self.node(c) {
                Node::And(a, b) if holds => open.extend([a, b]),
                Node::Eq(a, b) if holds => {
                    let other = if a == t { b } else { a };
                    if (a == t || b == t)
                        && let Some(k) = self.as_const(other)
                    {
                        (lo, hi) = (lo.max(k), hi.min(k));
                    }
                }
                Node::Slt(a, b) if a == t => {
                    if let Some(k) = self.as_const(b) {
                        match holds {
                            true => hi = hi.min(k.saturating_sub(1)),
                            false => lo = lo.max(k),
                        }
                    }
                }
                Node::Slt(a, b) if b == t => {
                    if let Some(k) = self.as_const(a) {
                        match holds {
                            true => lo = lo.max(k.saturating_add(1)),
                            false => hi = hi.min(k),
                        }
                    }
                }
                _ => {}
            }
        }
        (lo, hi)
    }

    /// Every subterm of `roots`, children first, each once.
    pub fn postorder(&self, roots: &[Term]) -> Vec<Term> {
        self.postorder_except(roots, |_| false)
    }

    /// Without the terms that are `known`, and what only they are made of.
    pub fn postorder_except(&self, roots: &[Term], known: impl Fn(&Term) -> bool) -> Vec<Term> {
        let mut seen = super::hash::HashSet::default();
        let mut out = Vec::new();
        let mut stack: Vec<(Term, bool)> = roots.iter().rev().map(|t| (*t, false)).collect();
        while let Some((t, done)) = stack.pop() {
            if done {
                out.push(t);
                continue;
            }
            if known(&t) || !seen.insert(t) {
                continue;
            }
            stack.push((t, true));
            self.children(t, |c| stack.push((c, false)));
        }
        out
    }

    pub(super) fn children(&self, t: Term, mut child: impl FnMut(Term)) {
        {
            let mut child = |c: &Term| child(*c);
            match self.node(t) {
                Node::True | Node::False | Node::BoolVar(_) | Node::Var(_) | Node::Digit(_) => {}
                Node::Not(a) | Node::FFromInt(a) => child(a),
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
                | Node::FEq(a, b) => {
                    child(a);
                    child(b);
                }
                Node::Lin(terms, _) => terms.iter().for_each(|(t, _)| child(t)),
                Node::Ite(c, a, b) => {
                    child(c);
                    child(a);
                    child(b);
                }
            }
        }
    }

    pub fn var_counts(&self) -> (usize, usize) {
        (self.bv_vars as usize, self.bool_vars as usize)
    }
}

pub(super) fn accumulate(out: &mut Poly, p: &Poly, k: u64, mask: u64) {
    for (mono, c) in p {
        let sum = out
            .get(mono)
            .copied()
            .unwrap_or(0)
            .wrapping_add(c.wrapping_mul(k))
            & mask;
        if sum == 0 {
            out.remove(mono);
        } else {
            out.insert(mono.clone(), sum);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_identities_close_by_rewriting() {
        let mut b = Bank::new(64);
        let (x, y, z) = (b.var(), b.var(), b.var());
        // (x + y) * (x - y) == x*x - y*y
        let (s, d) = (b.add(x, y), b.sub(x, y));
        let l = b.mul(s, d);
        let (xx, yy) = (b.mul(x, x), b.mul(y, y));
        let r = b.sub(xx, yy);
        let e = b.eq(l, r);
        assert_eq!(b.as_bool(e), Some(true));
        // x * (y + z) == x*y + x*z
        let yz = b.add(y, z);
        let l = b.mul(x, yz);
        let (xy, xz) = (b.mul(x, y), b.mul(x, z));
        let r = b.add(xy, xz);
        let e = b.eq(l, r);
        assert_eq!(b.as_bool(e), Some(true));
        // … and an off-by-one variant is refuted, not left open.
        let one = b.constant(1);
        let r1 = b.add(r, one);
        let e = b.eq(l, r1);
        assert_eq!(b.as_bool(e), Some(false));
        // (x / y) * y + x % y == x
        let (q, m) = (b.sdiv(x, y), b.srem(x, y));
        let qy = b.mul(q, y);
        let l = b.add(qy, m);
        let e = b.eq(l, x);
        assert_eq!(b.as_bool(e), Some(true));
    }

    #[test]
    fn another_model_leaves_no_values_behind() {
        let mut b = Bank::new(64);
        let (x, seven) = (b.var(), b.constant(7));
        let t = b.srem(x, seven);
        let model = |n| Model {
            bv: vec![n],
            bools: Vec::new(),
        };
        let mut witness = Witness::new(model(8));
        assert_eq!(witness.eval(&b, t), 1);
        // The rounds are counted from the start again after the last one.
        for (round, n) in [(1, 9), (u32::MAX - 1, 10), (u32::MAX, 11), (1, 12)] {
            witness.round = round;
            witness.replace(model(n));
            assert_eq!(witness.eval(&b, t), n % 7);
            let more = b.add(t, x);
            assert_eq!(witness.eval(&b, more), n + n % 7);
        }
    }

    #[test]
    fn false_identities_are_not_rewritten_to_true() {
        let mut b = Bank::new(64);
        let (x, y) = (b.var(), b.var());
        let (xy, yx) = (b.sub(x, y), b.sub(y, x));
        let e = b.eq(xy, yx);
        assert_eq!(b.as_bool(e), None);
        // Wraparound: x < x + 1 is false at the maximum, so it must stay open.
        let one = b.constant(1);
        let x1 = b.add(x, one);
        let lt = b.slt(x, x1);
        assert_eq!(b.as_bool(lt), None);
    }

    #[test]
    fn constants_match_vm_arithmetic() {
        let mut b = Bank::new(64);
        let (min, m1, sixty_five) = (b.constant(i64::MIN), b.constant(-1), b.constant(65));
        let q = b.sdiv(min, m1);
        assert_eq!(b.as_const(q), Some(i64::MIN));
        let r = b.srem(min, m1);
        assert_eq!(b.as_const(r), Some(0));
        let s = b.shl(m1, sixty_five);
        assert_eq!(b.as_const(s), Some(-2));
        let u = b.lshr(m1, sixty_five);
        assert_eq!(b.as_const(u), Some(i64::MAX));
        let (a, c) = (b.constant(-7), b.constant(2));
        let (q, r) = (b.sdiv(a, c), b.srem(a, c));
        assert_eq!((b.as_const(q), b.as_const(r)), (Some(-3), Some(-1)));
    }
}
