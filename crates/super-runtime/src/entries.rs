//! Values by name: what a map holds, and the fields of a struct.
//!
//! The names stand in a block of their own, which all values made in the same place of the
//! program share. So a struct costs its values and not its field names, and a million of them
//! hold each name once.

use std::cell::RefCell;
use std::fmt;
use std::hash::{BuildHasher as _, Hasher as _, RandomState};
use std::ops::{Deref, Index};
use std::sync::{Arc, LazyLock};

use hashbrown::HashTable;

use crate::text::Text;
use crate::value::Value;

/// A name that many values share: of a type, or of a case of one.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Label(Arc<String>);

impl Deref for Label {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Label {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

impl fmt::Display for Label {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self)
    }
}

impl From<&str> for Label {
    fn from(name: &str) -> Self {
        name.to_owned().into()
    }
}

impl From<String> for Label {
    fn from(name: String) -> Self {
        Self(Arc::new(name))
    }
}

/// The names of a sum type and of one of its cases.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Case(Arc<(String, String)>);

impl Case {
    pub fn new(name: impl Into<String>, variant: impl Into<String>) -> Self {
        Self(Arc::new((name.into(), variant.into())))
    }

    pub fn name(&self) -> &str {
        &self.0.0
    }

    pub fn variant(&self) -> &str {
        &self.0.1
    }
}

/// Up to so many names are compared one by one. More of them have an index.
const FEW: usize = 8;

/// Keys can come from outside, so where they end up in the index must not be known.
static HASHING: LazyLock<RandomState> = LazyLock::new(RandomState::new);

fn hash_of(name: &str) -> u64 {
    HASHING.hash_one(name)
}

#[derive(Clone, Debug, Default)]
struct Names {
    list: Vec<Arc<str>>,
    /// The place of each name, once there are more than a `FEW`.
    index: HashTable<u32>,
}

impl Names {
    fn find(&self, name: &str) -> Option<usize> {
        if self.list.len() <= FEW {
            return self.list.iter().position(|n| **n == *name);
        }
        let is = |at: &u32| *self.list[*at as usize] == *name;
        self.index.find(hash_of(name), is).map(|at| *at as usize)
    }

    /// Add a name that is not there yet.
    fn push(&mut self, name: Arc<str>) {
        self.list.push(name);
        let (list, first) = (&self.list, self.list.len() - 1);
        // The index begins with the name that is one too many.
        let first = if list.len() == FEW + 1 { 0 } else { first };
        if list.len() > FEW {
            for at in first..list.len() {
                let hash = |at: &u32| hash_of(&list[*at as usize]);
                self.index
                    .insert_unique(hash(&(at as u32)), at as u32, hash);
            }
        }
    }

    /// The last name takes the place of the one that goes.
    fn remove(&mut self, at: usize) {
        let last = self.list.len() - 1;
        if self.list.len() > FEW {
            let hash = hash_of(&self.list[at]);
            if let Ok(entry) = self.index.find_entry(hash, |i| *i as usize == at) {
                entry.remove();
            }
            if at != last
                && let Some(moved) = self
                    .index
                    .find_mut(hash_of(&self.list[last]), |i| *i as usize == last)
            {
                *moved = at as u32;
            }
        }
        self.list.swap_remove(at);
        if self.list.len() == FEW {
            self.index = HashTable::new();
        }
    }
}

/// Values by name, in no order that a program may see.
#[derive(Clone, Default)]
pub struct Entries {
    names: Arc<Names>,
    values: Vec<Value>,
}

/// How many sets of names a thread remembers, to share them.
const REMEMBERED: usize = 256;
/// Larger sets are maps, whose names rarely come again.
const MOST_SHARED: usize = 32;

thread_local! {
    static SHARED: RefCell<Vec<Option<Arc<Names>>>> = const { RefCell::new(Vec::new()) };
}

impl Entries {
    pub fn new() -> Self {
        Self::default()
    }

    /// `parts` are names and values in turn. A name that comes twice has its last value.
    pub(crate) fn of_parts(parts: impl ExactSizeIterator<Item = Value>) -> Self {
        let mut names: Vec<Text> = Vec::with_capacity(parts.len() / 2);
        let mut values = Vec::with_capacity(parts.len() / 2);
        for (at, part) in parts.enumerate() {
            match part {
                _ if at % 2 == 1 => values.push(part),
                Value::Str(name) => names.push(name),
                other => names.push(other.as_str().into()),
            }
        }
        Self::shared(&names, values)
    }

    fn shared<N: AsRef<str>>(names: &[N], values: Vec<Value>) -> Self {
        if names.is_empty() {
            return Self::default();
        }
        if names.len() > MOST_SHARED {
            return Self::one_by_one(names, values);
        }
        let mut hash = std::hash::DefaultHasher::new();
        for name in names {
            hash.write(name.as_ref().as_bytes());
            hash.write_u8(0xFF);
        }
        let slot = hash.finish() as usize % REMEMBERED;
        let known = |known: &Arc<Names>| {
            known.list.len() == names.len()
                && known
                    .list
                    .iter()
                    .zip(names)
                    .all(|(a, b)| **a == *b.as_ref())
        };
        let found = SHARED.try_with(|shared| {
            let shared = shared.borrow();
            let found = shared.get(slot)?.as_ref().filter(|n| known(n))?;
            Some(Arc::clone(found))
        });
        if let Ok(Some(names)) = found {
            return Self { names, values };
        }
        let made = Self::one_by_one(names, values);
        // With a name that came twice, the next ones do not look like these.
        if made.len() == names.len() {
            let _ = SHARED.try_with(|shared| {
                let mut shared = shared.borrow_mut();
                shared.resize(REMEMBERED, None);
                shared[slot] = Some(Arc::clone(&made.names));
            });
        }
        made
    }

    fn one_by_one<N: AsRef<str>>(names: &[N], values: Vec<Value>) -> Self {
        let mut made = Self {
            names: Arc::default(),
            values: Vec::with_capacity(values.len()),
        };
        for (name, value) in names.iter().zip(values) {
            made.insert(name, value);
        }
        made
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    pub fn get(&self, name: &str) -> Option<&Value> {
        self.names.find(name).map(|at| &self.values[at])
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut Value> {
        self.names.find(name).map(|at| &mut self.values[at])
    }

    pub fn contains_key(&self, name: &str) -> bool {
        self.names.find(name).is_some()
    }

    /// Returns the value that `name` had.
    pub fn insert(&mut self, name: impl AsRef<str>, value: Value) -> Option<Value> {
        let name = name.as_ref();
        if let Some(old) = self.get_mut(name) {
            return Some(std::mem::replace(old, value));
        }
        Arc::make_mut(&mut self.names).push(name.into());
        self.values.push(value);
        None
    }

    pub fn remove(&mut self, name: &str) -> Option<Value> {
        let at = self.names.find(name)?;
        Arc::make_mut(&mut self.names).remove(at);
        Some(self.values.swap_remove(at))
    }

    pub fn keys(&self) -> impl ExactSizeIterator<Item = &str> + Clone {
        self.names.list.iter().map(|name| &**name)
    }

    pub fn values(&self) -> std::slice::Iter<'_, Value> {
        self.values.iter()
    }

    pub fn values_mut(&mut self) -> std::slice::IterMut<'_, Value> {
        self.values.iter_mut()
    }

    pub fn into_values(self) -> std::vec::IntoIter<Value> {
        self.values.into_iter()
    }

    pub fn iter(&self) -> Iter<'_> {
        self.names.list.iter().zip(&self.values).map(borrowed)
    }
}

pub type Iter<'a> = std::iter::Map<
    std::iter::Zip<std::slice::Iter<'a, Arc<str>>, std::slice::Iter<'a, Value>>,
    fn((&'a Arc<str>, &'a Value)) -> (&'a str, &'a Value),
>;

fn borrowed<'a>((name, value): (&'a Arc<str>, &'a Value)) -> (&'a str, &'a Value) {
    (name, value)
}

/// The entries of a value that is taken apart.
pub struct IntoIter {
    names: Arc<Names>,
    values: std::iter::Enumerate<std::vec::IntoIter<Value>>,
}

impl Iterator for IntoIter {
    type Item = (String, Value);

    fn next(&mut self) -> Option<Self::Item> {
        let (at, value) = self.values.next()?;
        Some((self.names.list[at].to_string(), value))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.values.size_hint()
    }
}

impl ExactSizeIterator for IntoIter {}

impl IntoIterator for Entries {
    type Item = (String, Value);
    type IntoIter = IntoIter;

    fn into_iter(self) -> IntoIter {
        IntoIter {
            names: self.names,
            values: self.values.into_iter().enumerate(),
        }
    }
}

impl<'a> IntoIterator for &'a Entries {
    type Item = (&'a str, &'a Value);
    type IntoIter = Iter<'a>;

    fn into_iter(self) -> Iter<'a> {
        self.iter()
    }
}

impl<N: AsRef<str>> FromIterator<(N, Value)> for Entries {
    fn from_iter<I: IntoIterator<Item = (N, Value)>>(entries: I) -> Self {
        let (names, values): (Vec<N>, Vec<Value>) = entries.into_iter().unzip();
        let names: Vec<&str> = names.iter().map(AsRef::as_ref).collect();
        Self::shared(&names, values)
    }
}

impl<N: AsRef<str>, const L: usize> From<[(N, Value); L]> for Entries {
    fn from(entries: [(N, Value); L]) -> Self {
        entries.into_iter().collect()
    }
}

impl<N: AsRef<str>, S> From<std::collections::HashMap<N, Value, S>> for Entries {
    fn from(entries: std::collections::HashMap<N, Value, S>) -> Self {
        // In one order, so that the names are shared.
        let mut entries: Vec<_> = entries.into_iter().collect();
        entries.sort_unstable_by(|a, b| a.0.as_ref().cmp(b.0.as_ref()));
        entries.into_iter().collect()
    }
}

impl Index<&str> for Entries {
    type Output = Value;

    fn index(&self, name: &str) -> &Value {
        self.get(name).expect("the entry is there")
    }
}

impl PartialEq for Entries {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().all(|(k, v)| other.get(k) == Some(v))
    }
}

impl fmt::Debug for Entries {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.iter()).finish()
    }
}

impl serde::Serialize for Entries {
    fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.collect_seq(self.iter())
    }
}

impl<'de> serde::Deserialize<'de> for Entries {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        Vec::<(String, Value)>::deserialize(from).map(|all| all.into_iter().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn a_value_is_small() {
        assert_eq!(size_of::<Value>(), 24);
    }

    #[test]
    fn values_of_a_kind_share_their_names() {
        let point = |x| Entries::from([("x", Value::Int(x)), ("y", Value::Int(0))]);
        let (mut a, b) = (point(1), point(2));
        assert!(Arc::ptr_eq(&a.names, &b.names));
        a.insert("x", Value::Int(5));
        assert!(Arc::ptr_eq(&a.names, &b.names));
        // Another name is for this value only.
        a.insert("z", Value::Int(3));
        assert_eq!((a.len(), b.len()), (3, 2));
        assert_eq!((a["x"].as_int(), b["x"].as_int()), (5, 2));
        assert!(b.get("z").is_none());
    }

    #[test]
    fn the_last_value_of_a_name_counts() {
        let parts = ["a", "b", "a"].map(|n| [Value::Str(n.into()), Value::Int(n.len() as i64)]);
        let mut parts = parts.concat();
        parts[5] = Value::Int(9);
        let made = Entries::of_parts(parts.into_iter());
        assert_eq!((made.len(), made["a"].as_int()), (2, 9));
    }

    /// Against the map of the standard library, across the size where the index begins and ends.
    #[test]
    fn changes_do_what_a_map_does() {
        let (mut mine, mut theirs) = (Entries::new(), HashMap::new());
        let mut at = 7_u64;
        for step in 0..20_000 {
            at = at.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            // The keys spread over more and fewer names in turn.
            let spread = [4, 12, 300][step / 500 % 3];
            let name = format!("k{}", (at >> 33) % spread);
            if at >> 62 == 0 {
                let (a, b) = (mine.remove(&name), theirs.remove(&name));
                assert_eq!(a, b);
            } else {
                let value = Value::Int(step as i64);
                let (a, b) = (
                    mine.insert(&name, value.clone()),
                    theirs.insert(name, value),
                );
                assert_eq!(a, b);
            }
            assert_eq!(mine.len(), theirs.len());
            if step % 97 == 0 {
                assert!(theirs.iter().all(|(k, v)| mine.get(k) == Some(v)));
                assert!(mine.iter().all(|(k, v)| theirs.get(k) == Some(v)));
            }
        }
    }
}
