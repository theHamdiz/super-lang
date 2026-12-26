//! The storage of a list, and letting go of values that are nested very deep.

use std::cell::{Cell, RefCell};
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use crate::value::Value;

/// Values in order. Clones share their storage until one of them is changed.
///
/// It is used like the `Vec` inside; borrowing that mutably makes this holder the only one.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(from = "Vec<Value>", into = "Vec<Value>")]
pub struct List(Arc<Items>);

#[derive(Clone, Debug, Default)]
struct Items(Vec<Value>);

/// Values within values that go away by calls within calls. A list that links a hundred
/// thousand nodes would need more stack than there is, so what lies deeper has to wait.
const MOST_NESTED: u32 = 64;

thread_local! {
    static DEPTH: Cell<u32> = const { Cell::new(0) };
    static WAITING: RefCell<Vec<Vec<Value>>> = const { RefCell::new(Vec::new()) };
}

/// Let go of `values`, the first one first.
pub(crate) fn release(values: Vec<Value>) {
    if values.iter().all(is_flat) {
        return;
    }
    let depth = DEPTH.try_with(Cell::get).unwrap_or(0);
    if depth >= MOST_NESTED {
        WAITING.with_borrow_mut(|waiting| waiting.push(values));
        return;
    }
    let at = |depth| _ = DEPTH.try_with(|d| d.set(depth));
    at(depth + 1);
    drop(values);
    if depth == 0 {
        while let Ok(Some(values)) = WAITING.try_with(|waiting| waiting.borrow_mut().pop()) {
            drop(values);
        }
    }
    at(depth);
}

/// Whether nothing lies within `value` that has to go away on its own.
fn is_flat(value: &Value) -> bool {
    matches!(
        value,
        Value::Null
            | Value::Bool(_)
            | Value::Int(_)
            | Value::Float(_)
            | Value::Str(_)
            | Value::Duration(_)
            | Value::Range { .. }
            | Value::ArrayI64(_)
            | Value::ArrayF64(_)
    )
}

impl Drop for Items {
    fn drop(&mut self) {
        if !self.0.is_empty() {
            release(std::mem::take(&mut self.0));
        }
    }
}

impl List {
    /// Whether both are the same storage.
    pub fn ptr_eq(a: &Self, b: &Self) -> bool {
        Arc::ptr_eq(&a.0, &b.0)
    }

    /// The items themselves, copied only when someone else still holds them.
    pub fn into_inner(mut self) -> Vec<Value> {
        match Arc::get_mut(&mut self.0) {
            Some(items) => std::mem::take(&mut items.0),
            None => self.0.0.clone(),
        }
    }
}

impl Deref for List {
    type Target = Vec<Value>;

    fn deref(&self) -> &Vec<Value> {
        &self.0.0
    }
}

impl DerefMut for List {
    fn deref_mut(&mut self) -> &mut Vec<Value> {
        &mut Arc::make_mut(&mut self.0).0
    }
}

impl From<Vec<Value>> for List {
    fn from(items: Vec<Value>) -> Self {
        Self(Arc::new(Items(items)))
    }
}

impl From<List> for Vec<Value> {
    fn from(list: List) -> Self {
        list.into_inner()
    }
}

impl FromIterator<Value> for List {
    fn from_iter<I: IntoIterator<Item = Value>>(items: I) -> Self {
        Vec::from_iter(items).into()
    }
}

impl<'a> IntoIterator for &'a List {
    type Item = &'a Value;
    type IntoIter = std::slice::Iter<'a, Value>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::Fields;

    #[test]
    fn deep_values_go_away_without_deep_calls() {
        let lists = |n: u32| (0..n).fold(Value::Null, |inner, _| Value::Array(vec![inner].into()));
        let maps = |n: u32| {
            (0..n).fold(Value::Null, |next, _| {
                Value::Map(Fields::from([("next".to_owned(), next)]))
            })
        };
        let small = std::thread::Builder::new().stack_size(256 << 10);
        let done = small.spawn(move || {
            drop(lists(300_000));
            drop(maps(300_000));
            WAITING.with_borrow(Vec::is_empty) && DEPTH.get() == 0
        });
        assert!(done.unwrap().join().unwrap());
    }

    #[test]
    fn a_copy_is_made_when_one_of_two_holders_changes_it() {
        let mut a = List::from(vec![Value::Int(1)]);
        let b = a.clone();
        assert!(List::ptr_eq(&a, &b));
        a.push(Value::Int(2));
        assert_eq!((a.len(), b.len()), (2, 1));
    }
}
