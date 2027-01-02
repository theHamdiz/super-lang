//! What a circuit is bad at: products, remainders, and equations between them.
//!
//! An equation among the conditions says what a variable or a product is, so it can be put in
//! place of it everywhere else. That is linear algebra over the integers modulo a power of two,
//! where only odd numbers have an inverse. Afterwards much is equal on its face.
//!
//! For the rest, a product or a quotient becomes a new unknown with a few facts that hold for
//! every one, such as that a remainder is less than its divisor. If that cannot be, nor can the
//! original. The other way round nothing follows.

use super::bv::{Bank, Node, Poly, Term};
use super::hash::HashMap;
use super::parts::conjuncts;

/// Equations that are used, one after the other.
const MAX_STEPS: usize = 64;
/// Terms that are written anew for one question.
const MAX_REBUILT: usize = 200_000;
/// Unknown products that are compared with each other.
const MAX_ALIKE: usize = 24;

/// Conditions that hold together just when `goals` do, with the same values for the variables.
/// `None` if they say nothing new.
pub fn solve_equations(bank: &mut Bank, goals: &[Term]) -> Option<Vec<Term>> {
    let mut open = conjuncts(bank, goals);
    let implied = between(bank, &open);
    let mut changed = !implied.is_empty();
    open.extend(implied);
    // What was used of the equations. It has to stay for the values of the variables.
    let mut kept = Vec::new();
    let mut rebuilt = 0;
    for _ in 0..MAX_STEPS {
        let Some((at, v, is)) = definition(bank, &open) else {
            break;
        };
        kept.push(open.swap_remove(at));
        let mut known = HashMap::default();
        known.insert(v, is);
        rebuilt += rebuild(bank, &open, &mut known, &[]);
        for t in &mut open {
            *t = known[t];
        }
        open = conjuncts(bank, &open);
        changed = true;
        if rebuilt > MAX_REBUILT || open.iter().any(|t| bank.as_bool(*t) == Some(false)) {
            open.extend(kept);
            return Some(open);
        }
    }
    let rules = products(bank, &open);
    if !rules.is_empty() {
        let mut known = HashMap::default();
        for t in &open {
            // The equations are the reason for all else.
            if matches!(bank.node(*t), Node::Eq(..)) {
                known.insert(*t, *t);
            }
        }
        rebuild(bank, &open, &mut known, &rules);
        for t in &mut open {
            changed |= known[t] != *t;
            *t = known[t];
        }
    }
    open.extend(kept);
    changed.then_some(open)
}

/// Two questions that say together what `goals` say, because one of them assumes what the other
/// denies. Inside of a choice an equation is of no use. `None` if there is no choice.
pub fn cases(bank: &mut Bank, goals: &[Term]) -> Option<[Vec<Term>; 2]> {
    let either = goals.iter().find_map(|t| match *bank.node(*t) {
        Node::Not(both) => match *bank.node(both) {
            Node::And(a, _) => Some(a),
            _ => None,
        },
        _ => None,
    });
    let chosen = either.or_else(|| {
        let mut all = bank.postorder(goals).into_iter();
        all.find_map(|t| match *bank.node(t) {
            Node::Ite(condition, ..) => Some(condition),
            Node::BoolEq(a, _) => Some(a),
            _ => None,
        })
    })?;
    let denied = bank.not(chosen);
    Some([chosen, denied].map(|t| assume(bank, goals, t)))
}

/// `goals` and `fact`, which is put in wherever it is asked for.
fn assume(bank: &mut Bank, goals: &[Term], fact: Term) -> Vec<Term> {
    let facts = conjuncts(bank, &[fact]);
    let (yes, no) = (bank.boolean(true), bank.boolean(false));
    let mut known = HashMap::default();
    for t in &facts {
        known.insert(*t, yes);
        if let Node::Not(denied) = *bank.node(*t) {
            known.insert(denied, no);
        }
    }
    rebuild(bank, goals, &mut known, &[]);
    let mut out: Vec<Term> = goals.iter().map(|t| known[t]).collect();
    out.extend(facts);
    conjuncts(bank, &out)
}

/// Equations that follow from two conditions: `a <= b` and `b <= a`, or `a < b` and `b <= a + 1`.
fn between(bank: &mut Bank, conditions: &[Term]) -> Vec<Term> {
    let (mut less, mut most) = (Vec::new(), Vec::new());
    for t in conditions {
        match *bank.node(*t) {
            Node::Slt(a, b) => less.push((a, b)),
            // `b <= a`
            Node::Not(inner) => {
                if let Node::Slt(a, b) = *bank.node(inner) {
                    most.push((b, a));
                }
            }
            _ => {}
        }
    }
    if most.len() > 64 || less.len() > 64 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (i, (a, b)) in most.iter().enumerate() {
        if most[i + 1..].contains(&(*b, *a)) {
            out.push(bank.eq(*a, *b));
        }
        // `below < above` leaves room for one more, so this does not go around.
        for (below, above) in &less {
            if a == above {
                let gap = bank.sub(*b, *below);
                if bank.as_const(gap) == Some(1) {
                    out.push(bank.eq(*a, *b));
                }
            } else if b == below {
                let gap = bank.sub(*above, *a);
                if bank.as_const(gap) == Some(1) {
                    out.push(bank.eq(*a, *b));
                }
            }
        }
    }
    out.retain(|t| bank.as_bool(*t).is_none());
    out
}

/// An equation that says what some variable is, by things without that variable.
fn definition(bank: &mut Bank, conditions: &[Term]) -> Option<(usize, Term, Term)> {
    for (at, t) in conditions.iter().enumerate() {
        let Node::Eq(a, b) = *bank.node(*t) else {
            continue;
        };
        let difference = bank.sub(a, b);
        let Some(poly) = bank.poly(difference) else {
            continue;
        };
        // The newest first: they stand for a round of a loop, the oldest are the inputs.
        let mut candidates: Vec<(Term, u64)> = poly
            .iter()
            .filter(|(_, k)| *k % 2 == 1)
            .filter_map(|(m, k)| match m[..] {
                [v] if matches!(bank.node(v), Node::Var(_)) => Some((v, *k)),
                _ => None,
            })
            .collect();
        candidates.sort_unstable();
        for (v, k) in candidates.into_iter().rev() {
            let others: Vec<Term> = (poly.keys())
                .filter(|m| m[..] != [v])
                .flat_map(|m| m.iter().copied())
                .collect();
            if bank.postorder(&others).contains(&v) {
                continue;
            }
            let is = rest(bank, &poly, &[v], k);
            let is = term(bank, &is);
            return Some((at, v, is));
        }
    }
    None
}

/// What the monomial `lead` is if `poly`, where it has the odd coefficient `k`, is zero.
fn rest(bank: &Bank, poly: &Poly, lead: &[Term], k: u64) -> Poly {
    let mask = bank.mask();
    let factor = inverse(k).wrapping_neg();
    (poly.iter())
        .filter(|(m, _)| m[..] != *lead)
        .map(|(m, c)| (m.clone(), c.wrapping_mul(factor) & mask))
        .filter(|(_, c)| *c != 0)
        .collect()
}

/// `k * inverse(k)` is one, modulo 2^64. `k` is odd.
fn inverse(k: u64) -> u64 {
    // Each round doubles the number of bits that are right, from three.
    let mut x = k;
    for _ in 0..5 {
        x = x.wrapping_mul(2u64.wrapping_sub(k.wrapping_mul(x)));
    }
    x
}

fn term(bank: &mut Bank, poly: &Poly) -> Term {
    let mut sum = bank.constant(0);
    for (monomial, k) in poly {
        let mut product = bank.constant(*k as i64);
        for (i, atom) in monomial.iter().enumerate() {
            product = match i {
                0 => *atom,
                _ => bank.mul(product, *atom),
            };
        }
        if !monomial.is_empty() {
            let k = bank.constant(*k as i64);
            product = bank.mul(k, product);
        }
        sum = bank.add(sum, product);
    }
    sum
}

type Rule = (Vec<Term>, Poly);

/// What the equations among `conditions` say about products. No rule mentions what another one
/// replaces.
fn products(bank: &mut Bank, conditions: &[Term]) -> Vec<Rule> {
    let mut rules: Vec<Rule> = Vec::new();
    for t in conditions {
        let Node::Eq(a, b) = *bank.node(*t) else {
            continue;
        };
        if rules.len() == MAX_STEPS {
            break;
        }
        let difference = bank.sub(a, b);
        let Some(mut poly) = bank.poly(difference) else {
            continue;
        };
        reduce(bank, &mut poly, &rules);
        let odd = poly.iter().filter(|(m, k)| !m.is_empty() && *k % 2 == 1);
        let Some((lead, k)) = odd.max_by_key(|(m, _)| m.len()) else {
            continue;
        };
        let (lead, k) = (lead.clone(), *k);
        let new = (lead.clone(), rest(bank, &poly, &lead, k));
        for (_, poly) in &mut rules {
            reduce(bank, poly, std::slice::from_ref(&new));
        }
        rules.push(new);
    }
    rules
}

/// Apply the rules to `poly`. Gives whether one did.
fn reduce(bank: &Bank, poly: &mut Poly, rules: &[Rule]) -> bool {
    let mut any = false;
    for (lead, is) in rules {
        if let Some(k) = poly.remove(lead) {
            super::bv::accumulate(poly, is, k, bank.mask());
            any = true;
        }
    }
    any
}

/// Write `roots` anew with what is in `known` in place of its keys, and with the rules applied
/// where numbers are compared. All of it is in `known` afterwards. Gives how many terms that were.
fn rebuild(
    bank: &mut Bank,
    roots: &[Term],
    known: &mut HashMap<Term, Term>,
    rules: &[Rule],
) -> usize {
    let order = bank.postorder_except(roots, |t| known.contains_key(t));
    let count = order.len();
    for t in order {
        let new = |x: Term| known.get(&x).copied().unwrap_or(x);
        let node = bank.node(t).clone();
        let by_rules = |bank: &mut Bank, x: Term| {
            if rules.is_empty() {
                return x;
            }
            let Some(mut poly) = bank.poly(x) else {
                return x;
            };
            match reduce(bank, &mut poly, rules) {
                true => term(bank, &poly),
                false => x,
            }
        };
        let made = match node {
            Node::True | Node::False | Node::BoolVar(_) | Node::Var(_) | Node::Digit(_) => t,
            Node::Not(a) => bank.not(new(a)),
            Node::And(a, b) => bank.and(new(a), new(b)),
            Node::BoolEq(a, b) => bank.bool_eq(new(a), new(b)),
            Node::Eq(a, b) => {
                // The difference may be simple where both sides are not.
                let difference = bank.sub(new(a), new(b));
                let reduced = by_rules(bank, difference);
                if reduced == difference {
                    bank.eq(new(a), new(b))
                } else {
                    let zero = bank.constant(0);
                    bank.eq(reduced, zero)
                }
            }
            Node::Slt(a, b) => {
                let (a, b) = (by_rules(bank, new(a)), by_rules(bank, new(b)));
                bank.slt(a, b)
            }
            Node::Lin(terms, c) => {
                let mut sum = bank.constant(c as i64);
                for (x, k) in terms {
                    let k = bank.constant(k as i64);
                    let part = bank.mul(k, new(x));
                    sum = bank.add(sum, part);
                }
                sum
            }
            Node::Mul(a, b) => bank.mul(new(a), new(b)),
            Node::Sdiv(a, b) => bank.sdiv(new(a), new(b)),
            Node::Srem(a, b) => bank.srem(new(a), new(b)),
            Node::BvAnd(a, b) => bank.bv_and(new(a), new(b)),
            Node::BvOr(a, b) => bank.bv_or(new(a), new(b)),
            Node::BvXor(a, b) => bank.bv_xor(new(a), new(b)),
            Node::Shl(a, b) => bank.shl(new(a), new(b)),
            Node::Lshr(a, b) => bank.lshr(new(a), new(b)),
            Node::Ashr(a, b) => bank.ashr(new(a), new(b)),
            Node::Ite(c, a, b) => bank.ite(new(c), new(a), new(b)),
            Node::FFromInt(a) => bank.float_from_int(new(a)),
            Node::FAdd(a, b) => bank.float_add(new(a), new(b)),
            Node::FMul(a, b) => bank.float_mul(new(a), new(b)),
            Node::FDiv(a, b) => bank.float_div(new(a), new(b)),
            Node::FLt(a, b) => bank.float_lt(new(a), new(b)),
            Node::FEq(a, b) => bank.float_eq(new(a), new(b)),
        };
        known.insert(t, made);
    }
    count
}

/// `goals` with an unknown for each product, quotient and remainder of two inputs, and what is
/// always so for them. If these cannot hold together, neither can `goals`. `None` if there is
/// nothing of that kind.
pub fn without_products(bank: &mut Bank, goals: &[Term]) -> Option<Vec<Term>> {
    let hard = |bank: &Bank, t: &Term| match *bank.node(*t) {
        Node::Mul(..) => true,
        Node::Sdiv(_, b) | Node::Srem(_, b) => bank.as_const(b).is_none(),
        _ => false,
    };
    let order = bank.postorder(goals);
    let found: Vec<Term> = order.into_iter().filter(|t| hard(bank, t)).collect();
    if found.is_empty() {
        return None;
    }
    let mut known = HashMap::default();
    let mut facts = Vec::new();
    let mut products: Vec<(Term, Term, Term)> = Vec::new();
    for t in found {
        // Its operands first, as they may have others in them.
        let node = bank.node(t).clone();
        let (Node::Mul(a, b) | Node::Sdiv(a, b) | Node::Srem(a, b)) = node else {
            continue;
        };
        rebuild(bank, &[a, b], &mut known, &[]);
        let (a, b) = (known[&a], known[&b]);
        match node {
            Node::Mul(..) => {
                let made = product(bank, a, b, &mut products, &mut facts);
                known.insert(t, made);
            }
            Node::Sdiv(..) => {
                let (q, _) = division(bank, a, b, &mut products, &mut facts);
                known.insert(t, q);
            }
            _ => {
                let (_, r) = division(bank, a, b, &mut products, &mut facts);
                known.insert(t, r);
            }
        }
    }
    rebuild(bank, goals, &mut known, &[]);
    let mut out: Vec<Term> = goals.iter().map(|t| known[t]).collect();
    out.append(&mut facts);
    Some(conjuncts(bank, &out))
}

/// An unknown for `a * b`.
fn product(
    bank: &mut Bank,
    a: Term,
    b: Term,
    products: &mut Vec<(Term, Term, Term)>,
    facts: &mut Vec<Term>,
) -> Term {
    if bank.as_const(a).is_some() || bank.as_const(b).is_some() {
        return bank.mul(a, b);
    }
    let same = |(x, y, _): &&(Term, Term, Term)| (*x, *y) == (a, b) || (*x, *y) == (b, a);
    if let Some((.., p)) = products.iter().find(same) {
        return *p;
    }
    let p = bank.var();
    let (zero, one) = (bank.constant(0), bank.constant(1));
    for (x, y) in [(a, b), (b, a)] {
        let (none, once) = (bank.eq(x, zero), bank.eq(x, one));
        let (nothing, itself) = (bank.eq(p, zero), bank.eq(p, y));
        facts.push(bank.implies(none, nothing));
        facts.push(bank.implies(once, itself));
    }
    for (x, y, q) in products.iter().rev().take(MAX_ALIKE) {
        let (left, right) = (bank.eq(*x, a), bank.eq(*y, b));
        let alike = bank.and(left, right);
        let equal = bank.eq(*q, p);
        facts.push(bank.implies(alike, equal));
    }
    products.push((a, b, p));
    p
}

/// Unknowns for `a / b` and `a % b`.
fn division(
    bank: &mut Bank,
    a: Term,
    b: Term,
    products: &mut Vec<(Term, Term, Term)>,
    facts: &mut Vec<Term>,
) -> (Term, Term) {
    if bank.as_const(b).is_some() {
        return (bank.sdiv(a, b), bank.srem(a, b));
    }
    let (q, zero, two) = (bank.var(), bank.constant(0), bank.constant(2));
    // `a == q * b + r` whatever `b` is; see `Bank::sdiv`.
    let qb = product(bank, q, b, products, facts);
    let r = bank.sub(a, qb);
    let (from_zero, to_zero) = (bank.sle(zero, a), bank.sle(a, zero));
    let (up, down) = (bank.slt(zero, b), bank.slt(b, zero));
    let all = |bank: &mut Bank, parts: [Term; 3]| {
        let some = bank.and(parts[0], parts[1]);
        bank.and(some, parts[2])
    };
    // The remainder has the sign of `a` and is nearer to zero than `a` and `b`.
    let (least, most, below) = (bank.sle(zero, r), bank.sle(r, a), bank.slt(r, b));
    let claim = all(bank, [least, most, below]);
    let when = bank.and(from_zero, up);
    facts.push(bank.implies(when, claim));
    let minus = bank.neg(b);
    let (least, most, above) = (bank.sle(a, r), bank.sle(r, zero), bank.slt(minus, r));
    let claim = all(bank, [least, most, above]);
    let when = bank.and(to_zero, up);
    facts.push(bank.implies(when, claim));
    // `-r` cannot go around, and `-b` could.
    let (least, most, above) = (bank.sle(zero, r), bank.sle(r, a), {
        let other = bank.neg(r);
        bank.slt(b, other)
    });
    let claim = all(bank, [least, most, above]);
    let when = bank.and(from_zero, down);
    facts.push(bank.implies(when, claim));
    // So is the quotient, for a divisor above zero.
    let (least, most) = (bank.sle(zero, q), bank.sle(q, a));
    let claim = bank.and(least, most);
    let when = bank.and(from_zero, up);
    facts.push(bank.implies(when, claim));
    let (least, most) = (bank.sle(a, q), bank.sle(q, zero));
    let claim = bank.and(least, most);
    let when = bank.and(to_zero, up);
    facts.push(bank.implies(when, claim));
    let (some, several) = (bank.slt(zero, a), bank.sle(two, b));
    let less = bank.slt(q, a);
    let when = bank.and(some, several);
    facts.push(bank.implies(when, less));
    (q, r)
}

#[cfg(test)]
mod tests {
    use super::super::blast::{Decision, decide};
    use super::super::bv::Model;
    use super::super::sat::Limits;
    use super::*;

    fn all(bank: &mut Bank, goals: &[Term]) -> Term {
        let mut out = bank.boolean(true);
        for t in goals {
            out = bank.and(out, *t);
        }
        out
    }

    #[test]
    fn odd_numbers_have_an_inverse() {
        for k in [1, 3, 5, 0xDEAD_BEEF, u64::MAX, u64::MAX - 2] {
            assert_eq!(k.wrapping_mul(inverse(k)), 1);
        }
    }

    #[test]
    fn two_cases_are_the_whole() {
        let mut r = super::super::blast::tests::Rng(77);
        for _ in 0..200 {
            let mut b = Bank::new(8);
            let vars = [b.var(), b.var()];
            let mut goals = Vec::new();
            for _ in 0..3 {
                let mut atom = |b: &mut Bank| {
                    let k = b.constant(r.below(5) as i64 - 2);
                    let x = b.mul(vars[r.below(2) as usize], vars[r.below(2) as usize]);
                    match r.below(2) {
                        0 => b.slt(x, k),
                        _ => b.eq(vars[0], k),
                    }
                };
                let (p, q, s) = (atom(&mut b), atom(&mut b), atom(&mut b));
                let one = b.ite(p, vars[0], vars[1]);
                let two = b.eq(one, vars[1]);
                let other = b.or(q, s);
                goals.push(b.or(two, other));
            }
            let Some(two) = cases(&mut b, &goals) else {
                continue;
            };
            for _ in 0..40 {
                let model = Model {
                    bv: vec![r.below(256), r.below(256)],
                    bools: Vec::new(),
                };
                let holds = |goals: &[Term]| goals.iter().all(|t| b.eval(*t, &model) == 1);
                let count = two.iter().filter(|part| holds(part)).count();
                assert_eq!(count, usize::from(holds(&goals)));
            }
        }
    }

    #[test]
    fn a_sum_follows_from_the_one_before() {
        let mut b = Bank::new(64);
        let (s, i, one, two) = (b.var(), b.var(), b.constant(1), b.constant(2));
        let double = |b: &mut Bank, s, i| {
            let (twice, less) = (b.mul(s, two), b.sub(i, one));
            let product = b.mul(i, less);
            b.eq(twice, product)
        };
        let before = double(&mut b, s, i);
        let (t, j) = (b.add(s, i), b.add(i, one));
        let after = double(&mut b, t, j);
        let wrong = b.not(after);
        let goals = solve_equations(&mut b, &[before, wrong]).unwrap();
        assert!(goals.iter().any(|t| b.as_bool(*t) == Some(false)));
        // And not from just any equation.
        let other = b.eq(s, two);
        let goals = solve_equations(&mut b, &[other, wrong]).unwrap();
        assert!(goals.iter().all(|t| b.as_bool(*t) != Some(false)));
    }

    /// Small words, so that every pair of values can be tried.
    #[test]
    fn the_facts_hold_for_all_values() {
        for (name, op) in [
            ("mul", Bank::mul as fn(&mut Bank, Term, Term) -> Term),
            ("div", Bank::sdiv),
            ("rem", Bank::srem),
        ] {
            let mut b = Bank::new(4);
            let (x, y, z) = (b.var(), b.var(), b.var());
            let value = op(&mut b, x, y);
            let goal = b.eq(value, z);
            let loose = without_products(&mut b, &[goal]).unwrap();
            let loose = all(&mut b, &loose);
            for (m, n) in (0..16).flat_map(|m| (0..16).map(move |n| (m, n))) {
                let model = Model {
                    bv: vec![m, n, 0],
                    bools: Vec::new(),
                };
                let is = b.eval(value, &model);
                let mut fixed = Vec::new();
                for (v, k) in [(x, m), (y, n), (z, is)] {
                    let k = b.constant(k as i64);
                    fixed.push(b.eq(v, k));
                }
                fixed.push(loose);
                let whole = all(&mut b, &fixed);
                let answer = decide(&b, whole, Limits::unlimited());
                assert!(matches!(answer, Decision::Sat(_)), "{name} {m} {n}");
            }
        }
    }

    /// The new conditions have the models of the old ones, no more and no fewer.
    #[test]
    fn equations_change_no_model() {
        let mut r = super::super::blast::tests::Rng(7);
        for round in 0..300 {
            let mut b = Bank::new(4);
            let vars = [b.var(), b.var(), b.var()];
            let goals: Vec<Term> = (0..4)
                .map(|i: u64| {
                    let mut x = vars[r.below(3) as usize];
                    let mut y = vars[r.below(3) as usize];
                    for _ in 0..2 {
                        let k = b.constant(r.below(16) as i64);
                        let v = vars[r.below(3) as usize];
                        x = match r.below(4) {
                            0 => b.add(x, k),
                            1 => b.mul(x, v),
                            2 => b.sub(x, v),
                            _ => b.mul(x, k),
                        };
                        y = b.add(y, k);
                    }
                    let c = match (i + r.below(2)) % 3 {
                        0 => b.eq(x, y),
                        1 => b.slt(x, y),
                        _ => b.sle(x, y),
                    };
                    match r.below(4) {
                        0 => b.not(c),
                        _ => c,
                    }
                })
                .collect();
            let Some(new) = solve_equations(&mut b, &goals) else {
                continue;
            };
            let (old, new) = (all(&mut b, &goals), all(&mut b, &new));
            for n in 0..4096u64 {
                let model = Model {
                    bv: vec![n & 15, n >> 4 & 15, n >> 8],
                    bools: Vec::new(),
                };
                let (x, y) = (b.eval(old, &model), b.eval(new, &model));
                assert_eq!(x, y, "round {round}, model {n}");
            }
        }
    }
}
