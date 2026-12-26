//! The entries of a map, in the order in which they were added.

use super::CtValue;
use std::collections::HashMap;
use std::ops::Deref;

/// From so many entries on, a key is looked up instead of searched.
const MANY: usize = 16;

#[derive(Clone, Debug, Default)]
pub struct Entries {
    list: Vec<(String, CtValue)>,
    /// Where each key is, once there are [`MANY`].
    places: HashMap<String, usize>,
}

impl Entries {
    fn place(&self, key: &str) -> Option<usize> {
        if self.list.len() < MANY {
            return self.list.iter().position(|(name, _)| name == key);
        }
        self.places.get(key).copied()
    }

    pub fn get(&self, key: &str) -> Option<&CtValue> {
        self.place(key).map(|at| &self.list[at].1)
    }

    /// The value of `key`, which is `none` if the entry is new.
    pub fn entry(&mut self, key: &str) -> &mut CtValue {
        let at = match self.place(key) {
            Some(at) => at,
            None => {
                self.list.push((key.to_owned(), CtValue::Null));
                let at = self.list.len() - 1;
                if self.list.len() == MANY {
                    self.index();
                } else if self.list.len() > MANY {
                    self.places.insert(key.to_owned(), at);
                }
                at
            }
        };
        &mut self.list[at].1
    }

    pub fn insert(&mut self, key: &str, value: CtValue) {
        *self.entry(key) = value;
    }

    pub fn remove(&mut self, key: &str) {
        if let Some(at) = self.place(key) {
            self.list.remove(at);
            self.index();
        }
    }

    fn index(&mut self) {
        self.places.clear();
        if self.list.len() >= MANY {
            let names = self.list.iter().enumerate();
            self.places = names.map(|(at, (name, _))| (name.clone(), at)).collect();
        }
    }
}

impl Deref for Entries {
    type Target = [(String, CtValue)];

    fn deref(&self) -> &Self::Target {
        &self.list
    }
}

/// The last value of a key counts.
impl FromIterator<(String, CtValue)> for Entries {
    fn from_iter<I: IntoIterator<Item = (String, CtValue)>>(entries: I) -> Self {
        let mut out = Self::default();
        for (key, value) in entries {
            out.insert(&key, value);
        }
        out
    }
}

impl IntoIterator for Entries {
    type Item = (String, CtValue);
    type IntoIter = std::vec::IntoIter<(String, CtValue)>;

    fn into_iter(self) -> Self::IntoIter {
        self.list.into_iter()
    }
}
