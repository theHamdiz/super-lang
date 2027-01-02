//! Conditions that share no variable have nothing to do with each other: all of them can hold
//! together if each of them can.

use super::bv::{Bank, Node, Term};
use super::hash::{HashMap, HashSet};
use std::collections::hash_map::Entry;
use std::rc::Rc;

/// Takes conjunctions apart, and remembers the variables of each condition.
#[derive(Default)]
pub struct Parts {
    variables: HashMap<Term, Rc<[Term]>>,
}

/// The conditions that `goals` consist of, each of them once, in order.
pub fn conjuncts(bank: &Bank, goals: &[Term]) -> Vec<Term> {
    let mut out = Vec::new();
    let mut seen = HashSet::default();
    let mut open: Vec<Term> = goals.iter().rev().copied().collect();
    while let Some(t) = open.pop() {
        if !seen.insert(t) {
            continue;
        }
        match bank.node(t) {
            Node::And(a, b) => open.extend([*b, *a]),
            Node::True => {}
            _ => out.push(t),
        }
    }
    out
}

impl Parts {
    pub fn variables(&mut self, bank: &Bank, t: Term) -> Rc<[Term]> {
        let known = self.variables.entry(t);
        let known = known.or_insert_with(|| variables(bank, &[t]).into());
        Rc::clone(known)
    }

    /// `conditions` in groups, so that no variable is in two of them. The order stays, and the
    /// group of the first condition is the first.
    pub fn groups(&mut self, bank: &Bank, conditions: &[Term]) -> Vec<Vec<Term>> {
        let mut groups = Groups::new(conditions.len());
        let mut owner: HashMap<Term, usize> = HashMap::default();
        for (i, t) in conditions.iter().enumerate() {
            for v in self.variables(bank, *t).iter() {
                groups.join(*owner.entry(*v).or_insert(i), i);
            }
        }
        groups.collect(conditions)
    }
}

/// [`Parts::groups`] for conditions that nobody asks about again. It looks at every term once,
/// however many of the conditions contain it.
pub fn groups(bank: &Bank, conditions: &[Term]) -> Vec<Vec<Term>> {
    let mut groups = Groups::new(conditions.len());
    let mut owner: HashMap<Term, usize> = HashMap::default();
    let mut open = Vec::new();
    for (i, t) in conditions.iter().enumerate() {
        open.push(*t);
        while let Some(t) = open.pop() {
            if bank.as_const(t).is_some() || bank.as_bool(t).is_some() {
                continue;
            }
            match owner.entry(t) {
                // What is below it was seen from there.
                Entry::Occupied(other) => groups.join(*other.get(), i),
                Entry::Vacant(free) => {
                    free.insert(i);
                    bank.children(t, |c| open.push(c));
                }
            }
        }
    }
    groups.collect(conditions)
}

/// The variables of all of `conditions`.
pub fn variables(bank: &Bank, conditions: &[Term]) -> Vec<Term> {
    let mut all = bank.postorder(conditions);
    all.retain(|t| {
        matches!(
            bank.node(*t),
            Node::Var(_) | Node::Digit(_) | Node::BoolVar(_)
        )
    });
    all
}

/// Each condition leads to an earlier one of its group, or to itself.
struct Groups(Vec<usize>);

impl Groups {
    fn new(len: usize) -> Self {
        Self((0..len).collect())
    }

    fn first(&mut self, mut i: usize) -> usize {
        let leads = &mut self.0;
        while leads[i] != i {
            leads[i] = leads[leads[i]];
            i = leads[i];
        }
        i
    }

    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.first(a), self.first(b));
        self.0[a.max(b)] = a.min(b);
    }

    fn collect(mut self, conditions: &[Term]) -> Vec<Vec<Term>> {
        let mut place: HashMap<usize, usize> = HashMap::default();
        let mut out: Vec<Vec<Term>> = Vec::new();
        for (i, t) in conditions.iter().enumerate() {
            let at = *place.entry(self.first(i)).or_insert_with(|| {
                out.push(Vec::new());
                out.len() - 1
            });
            out[at].push(*t);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conditions_are_grouped_by_the_variables_they_share() {
        let mut b = Bank::new(64);
        let [x, y, z, w] = [0; 4].map(|_| b.var());
        let p = b.bool_var();
        let (xy, zw, wy, w1) = (b.slt(x, y), b.slt(z, w), b.slt(w, y), b.eq(w, z));
        let yes = b.boolean(true);
        let mut parts = Parts::default();
        assert_eq!(
            parts.groups(&b, &[xy, zw, p, w1]),
            [vec![xy], vec![zw, w1], vec![p]]
        );
        // The last one brings both together.
        assert_eq!(
            parts.groups(&b, &[zw, p, xy, wy]),
            [vec![zw, xy, wy], vec![p]]
        );
        for conditions in [&[xy, zw, p, w1][..], &[zw, p, xy, wy], &[], &[p, p]] {
            assert_eq!(groups(&b, conditions), parts.groups(&b, conditions));
        }
        let (some, more) = (b.and(xy, p), b.and(yes, zw));
        let all = b.and(some, more);
        let mut found = conjuncts(&b, &[all, p]);
        found.sort_unstable();
        let mut each = [xy, zw, p];
        each.sort_unstable();
        assert_eq!(found, each);
    }

    /// One look at each of them would be 50 million terms, and once took minutes.
    #[test]
    fn conditions_within_conditions_are_looked_at_once() {
        let mut b = Bank::new(64);
        let (mut t, seven) = (b.var(), b.constant(7));
        let mut conditions = Vec::new();
        for _ in 0..10_000 {
            let mixed = b.bv_xor(t, seven);
            t = b.shl(mixed, seven);
            conditions.push(b.slt(t, seven));
        }
        let start = std::time::Instant::now();
        assert_eq!(groups(&b, &conditions).len(), 1);
        assert!(start.elapsed().as_secs() < 5);
    }
}
