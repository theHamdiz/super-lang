//! The entries of a map or the fields of a struct.

use std::cell::RefCell;
use std::num::NonZeroU64;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::bytecode::DropKind;
use crate::entries::{Case, Entries, IntoIter, Iter};
use crate::list::release;
use crate::value::Value;

/// Entries by name. Clones share their storage until one of them is changed, as arrays do.
///
/// It is used like the `HashMap` inside; borrowing that mutably makes this holder the only one.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(from = "Entries", into = "Entries")]
pub struct Fields(Arc<Body>);

#[derive(Clone, Debug, Default)]
struct Body {
    entries: Entries,
    tie: Option<Tie>,
}

/// What a value in a program with `Drop` carries besides its fields.
#[derive(Clone, Debug)]
enum Tie {
    /// A struct whose fields have to be dropped, in the order that its type declares them.
    Order(Arc<DropKind>),
    /// A value that has to be dropped itself. Changed copies of it share the guard.
    Guard(Arc<Guard>),
}

#[derive(Debug)]
struct Guard {
    kind: Arc<DropKind>,
    /// The program whose code `drop` is part of.
    program: NonZeroU64,
    done: AtomicBool,
}

/// A value that nobody holds any more, and whose `drop` method is to run now.
pub(crate) struct Pending {
    kind: Arc<DropKind>,
    program: NonZeroU64,
    entries: Entries,
}

/// The program that this thread runs, and what it has to drop.
#[derive(Default)]
pub(crate) struct Running {
    program: Option<NonZeroU64>,
    pending: Vec<Pending>,
}

thread_local! {
    static RUNNING: RefCell<Running> = const {
        RefCell::new(Running { program: None, pending: Vec::new() })
    };
}

/// From here on, values that go away on this thread are dropped by `program`. Returns what to
/// give to [`leave`], unless the thread runs that program already.
pub(crate) fn enter(program: NonZeroU64) -> Option<Running> {
    RUNNING.with_borrow_mut(|running| {
        let next = || Running {
            program: Some(program),
            pending: Vec::new(),
        };
        (running.program != Some(program)).then(|| std::mem::replace(running, next()))
    })
}

/// What the program did not get to drop, because it failed, only goes away.
pub(crate) fn leave(outer: Running) {
    drop(RUNNING.replace(outer));
}

pub(crate) fn has_pending() -> bool {
    RUNNING.with_borrow(|running| !running.pending.is_empty())
}

pub(crate) fn take_pending() -> Vec<Pending> {
    RUNNING.with_borrow_mut(|running| std::mem::take(&mut running.pending))
}

impl Pending {
    /// The `drop` method and its argument.
    pub fn into_call(self) -> (Option<u16>, Value) {
        let label = self.kind.label.clone();
        let (function, variant) = (self.kind.function, self.kind.variant.clone());
        let fields = Fields::from(self.entries).guarded(self.kind, self.program);
        let value = match variant {
            None => Value::Struct {
                label: Some(label.into()),
                fields,
            },
            Some((tag, variant)) => Value::Sum {
                tag,
                case: Case::new(label, variant),
                fields,
            },
        };
        (function, value)
    }
}

impl Body {
    fn release_in(&mut self, order: &[String]) {
        let mut entries = std::mem::take(&mut self.entries);
        let named: Vec<_> = order
            .iter()
            .filter_map(|name| entries.remove(name))
            .collect();
        release(named.into_iter().chain(entries.into_values()).collect());
    }
}

impl Drop for Body {
    fn drop(&mut self) {
        match self.tie.take() {
            Some(Tie::Guard(guard)) => {
                let kind = Arc::clone(&guard.kind);
                let last = Arc::into_inner(guard).filter(|g| !g.done.load(Ordering::Acquire));
                let running = |g: &Guard| {
                    RUNNING.try_with(|r| r.borrow().program == Some(g.program)) == Ok(true)
                };
                let Some(guard) = last.filter(running) else {
                    return self.release_in(&kind.fields);
                };
                let pending = Pending {
                    kind,
                    program: guard.program,
                    entries: std::mem::take(&mut self.entries),
                };
                RUNNING.with_borrow_mut(|running| running.pending.push(pending));
            }
            Some(Tie::Order(kind)) => self.release_in(&kind.fields),
            // Entries of a map have no order of their own.
            None if self.entries.len() > 1
                && RUNNING.try_with(|r| r.borrow().program.is_some()) == Ok(true) =>
            {
                let mut names: Vec<String> = self.entries.keys().map(str::to_owned).collect();
                names.sort_unstable();
                self.release_in(&names);
            }
            None if self.entries.is_empty() => {}
            None => release(std::mem::take(&mut self.entries).into_values().collect()),
        }
    }
}

impl Default for Fields {
    /// All empty ones of a thread share their storage: a variant without fields takes none.
    fn default() -> Self {
        thread_local! {
            static NONE: Arc<Body> = Arc::default();
        }
        Self(NONE.try_with(Arc::clone).unwrap_or_default())
    }
}

impl Fields {
    pub fn new() -> Self {
        Self::default()
    }

    fn tied(mut self, tie: Tie) -> Self {
        match Arc::get_mut(&mut self.0) {
            Some(body) => body.tie = Some(tie),
            None => {
                self.0 = Arc::new(Body {
                    entries: self.0.entries.clone(),
                    tie: Some(tie),
                });
            }
        }
        self
    }

    fn guarded(self, kind: Arc<DropKind>, program: NonZeroU64) -> Self {
        self.tied(Tie::Guard(Arc::new(Guard {
            kind,
            program,
            done: AtomicBool::new(false),
        })))
    }

    /// The fields of a new value of `kind`.
    pub(crate) fn of_kind(self, kind: &Arc<DropKind>, program: NonZeroU64) -> Self {
        if kind.function.is_some() {
            self.guarded(Arc::clone(kind), program)
        } else {
            self.tied(Tie::Order(Arc::clone(kind)))
        }
    }

    /// Note that `drop` runs for this value. False when it already did.
    pub(crate) fn begin_drop(&self) -> bool {
        match &self.0.tie {
            Some(Tie::Guard(guard)) => !guard.done.swap(true, Ordering::AcqRel),
            _ => true,
        }
    }

    /// The method that will run when this value goes away.
    pub(crate) fn drop_method(&self) -> Option<u16> {
        match &self.0.tie {
            Some(Tie::Guard(guard)) => guard.kind.function,
            _ => None,
        }
    }

    /// The entries themselves, copied only when someone else still holds them or when the value
    /// has to be dropped with them.
    pub fn into_inner(mut self) -> Entries {
        match Arc::get_mut(&mut self.0) {
            Some(body) if body.tie.is_none() => std::mem::take(&mut body.entries),
            _ => self.0.entries.clone(),
        }
    }
}

impl PartialEq for Fields {
    fn eq(&self, other: &Self) -> bool {
        self.0.entries == other.0.entries
    }
}

impl Deref for Fields {
    type Target = Entries;

    fn deref(&self) -> &Entries {
        &self.0.entries
    }
}

impl DerefMut for Fields {
    fn deref_mut(&mut self) -> &mut Entries {
        &mut Arc::make_mut(&mut self.0).entries
    }
}

impl From<Entries> for Fields {
    fn from(entries: Entries) -> Self {
        if entries.is_empty() {
            return Self::default();
        }
        Self(Arc::new(Body { entries, tie: None }))
    }
}

impl From<Fields> for Entries {
    fn from(fields: Fields) -> Self {
        fields.into_inner()
    }
}

impl<N: AsRef<str>, S> From<std::collections::HashMap<N, Value, S>> for Fields {
    fn from(entries: std::collections::HashMap<N, Value, S>) -> Self {
        Entries::from(entries).into()
    }
}

impl<K: AsRef<str>, const N: usize> From<[(K, Value); N]> for Fields {
    fn from(entries: [(K, Value); N]) -> Self {
        Entries::from(entries).into()
    }
}

impl<N: AsRef<str>> FromIterator<(N, Value)> for Fields {
    fn from_iter<I: IntoIterator<Item = (N, Value)>>(entries: I) -> Self {
        Entries::from_iter(entries).into()
    }
}

impl IntoIterator for Fields {
    type Item = (String, Value);
    type IntoIter = IntoIter;

    fn into_iter(self) -> Self::IntoIter {
        self.into_inner().into_iter()
    }
}

impl<'a> IntoIterator for &'a Fields {
    type Item = (&'a str, &'a Value);
    type IntoIter = Iter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.entries.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_is_made_when_one_of_two_holders_changes_it() {
        let mut a = Fields::from([("n".to_owned(), Value::Int(1))]);
        let b = a.clone();
        assert!(Arc::ptr_eq(&a.0, &b.0));
        a.insert("n", Value::Int(2));
        assert_eq!((a["n"].as_int(), b["n"].as_int()), (2, 1));
        // `a` is alone now: the next change happens in place.
        let at = Arc::as_ptr(&a.0);
        a.insert("m", Value::Int(3));
        assert_eq!(Arc::as_ptr(&a.0), at);
    }
}
