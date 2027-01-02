//! Every input up to a size, instead of some of all inputs.
//!
//! What a law says about code that has no encoding for the solver, because it calls a host function
//! or its paths are too many, can still be run on each input of a small domain. Most mistakes show
//! there. The domain is stated with the result. Laws about floats are left out: a few of them say
//! nothing about those between.

use super::exec::LawValue;
use super::sample::{MAX_AGAIN, MAX_TYPE_DEPTH, Shape};
use std::collections::BTreeSet;
use std::fmt::Write as _;

/// The inputs that are run.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Small {
    /// Integers from `-number` to `number`, and floats in steps of a quarter.
    number: i64,
    /// Elements of a list, characters of a text, keys of a map.
    length: usize,
    /// The characters of a text, of which the first `used` are.
    letters: Vec<char>,
    used: usize,
}

const NUMBERS: [i64; 21] = [
    1, 2, 3, 4, 6, 8, 12, 16, 24, 32, 48, 64, 96, 128, 256, 512, 1024, 4096, 16384, 65536, 262_144,
];
const MAX_LENGTH: usize = 8;
const LETTERS: [char; 8] = ['a', '0', ' ', '"', 'é', '/', '-', 'B'];
/// What does not come in steps: the zero below zero and what is no number at all.
const FLOATS: [f64; 4] = [-0.0, f64::INFINITY, f64::NEG_INFINITY, f64::NAN];
/// Below these, a domain says too little to be worth a claim.
const LEAST_NUMBER: i64 = 1;
const LEAST_LENGTH: usize = 2;

impl Small {
    /// The next shorter length of lists and texts, if there is one that says enough.
    pub fn shorter(&self) -> Option<usize> {
        (self.length > LEAST_LENGTH).then(|| self.length - 1)
    }

    /// The largest domain with at most `most` inputs, or `None` if even a small one has more.
    /// `texts` are those that the law mentions: their characters matter to it.
    pub fn with(shapes: &[Shape], texts: &BTreeSet<String>, most: u64) -> Option<Self> {
        Self::up_to(MAX_LENGTH, shapes, texts, most)
    }

    /// The same with lists and texts of at most `longest`, which leaves more room for numbers.
    pub fn up_to(
        longest: usize,
        shapes: &[Shape],
        texts: &BTreeSet<String>,
        most: u64,
    ) -> Option<Self> {
        let mut letters = vec![LETTERS[0]];
        let special = texts.iter().flat_map(|text| text.chars());
        let special = special.filter(|c| !c.is_alphanumeric());
        for c in special.take(3).chain(LETTERS) {
            if !letters.contains(&c) {
                letters.push(c);
            }
        }
        letters.truncate(LETTERS.len());
        let mut best = Self {
            number: LEAST_NUMBER,
            length: LEAST_LENGTH,
            letters,
            used: 2,
        };
        if best.count(shapes) > most {
            return None;
        }
        // Each in turn, so that none gets everything.
        let mut turns_without = 0;
        for turn in 0.. {
            let mut next = best.clone();
            let grown = match turn % 3 {
                0 => NUMBERS
                    .iter()
                    .find(|n| **n > best.number)
                    .map(|n| next.number = *n),
                1 => (best.length < longest.min(MAX_LENGTH)).then(|| next.length += 1),
                _ => (best.used < best.letters.len()).then(|| next.used += 1),
            };
            let count = next.count(shapes);
            if grown.is_some() && count <= most && count > best.count(shapes) {
                best = next;
                turns_without = 0;
            } else {
                turns_without += 1;
            }
            if turns_without == 3 {
                break;
            }
        }
        Some(best)
    }

    /// How many inputs there are.
    pub fn count(&self, shapes: &[Shape]) -> u64 {
        shapes
            .iter()
            .fold(1, |all: u64, shape| all.saturating_mul(self.of(shape)))
    }

    fn of(&self, shape: &Shape) -> u64 {
        let sequences = |each: u64| {
            (0..=self.length as u32)
                .fold(0, |all: u64, n| all.saturating_add(each.saturating_pow(n)))
        };
        let fields = |fields: &[(String, Shape)]| {
            fields
                .iter()
                .fold(1, |all: u64, (_, field)| all.saturating_mul(self.of(field)))
        };
        match shape {
            Shape::Int { min, max } => {
                let (low, high) = self.range(*min, *max);
                u64::try_from(high - low + 1).unwrap_or(0)
            }
            Shape::Bool => 2,
            Shape::Float => 8 * self.number as u64 + 1 + FLOATS.len() as u64,
            Shape::Str => sequences(self.used as u64),
            Shape::Array(item) if **item == Shape::Nothing => 1,
            Shape::Array(item) => sequences(self.of(item)),
            Shape::Map(value) if **value == Shape::Nothing => 1,
            Shape::Map(value) => self
                .of(value)
                .saturating_add(1)
                .saturating_pow(self.length as u32),
            Shape::Optional(inner) if **inner == Shape::Nothing => 1,
            Shape::Optional(inner) => self.of(inner).saturating_add(1),
            Shape::Nothing => 1,
            Shape::Struct { fields: all, .. } => fields(all),
            Shape::Sum { variants, .. } => variants
                .iter()
                .fold(0, |all: u64, v| all.saturating_add(fields(&v.fields))),
        }
    }

    fn range(&self, min: i64, max: i64) -> (i64, i64) {
        (min.max(-self.number), max.min(self.number))
    }

    /// Whether these are all values that the type has.
    fn covers(&self, shape: &Shape) -> bool {
        let all = |fields: &[(String, Shape)]| fields.iter().all(|(_, field)| self.covers(field));
        match shape {
            Shape::Int { min, max } => self.range(*min, *max) == (*min, *max),
            Shape::Bool => true,
            Shape::Optional(inner) => self.covers(inner),
            Shape::Struct { fields, .. } => all(fields),
            Shape::Sum { variants, cut, .. } => !cut && variants.iter().all(|v| all(&v.fields)),
            // Where `Nothing` stands, the type goes on.
            Shape::Nothing | Shape::Float | Shape::Str | Shape::Array(_) | Shape::Map(_) => false,
        }
    }

    pub fn covers_all(&self, shapes: &[Shape]) -> bool {
        shapes.iter().all(|shape| self.covers(shape))
    }

    /// Every value of the shape, the simple ones first.
    pub fn values(&self, shape: &Shape) -> Vec<LawValue> {
        match shape {
            Shape::Int { min, max } => {
                let (low, high) = self.range(*min, *max);
                let mut all: Vec<i64> = (low..=high).collect();
                all.sort_by_key(|n| (n.abs(), *n < 0));
                all.into_iter().map(LawValue::Int).collect()
            }
            Shape::Bool => vec![LawValue::Bool(false), LawValue::Bool(true)],
            Shape::Float => {
                let mut all: Vec<i64> = (-4 * self.number..=4 * self.number).collect();
                all.sort_by_key(|n| (n.abs(), *n < 0));
                let steps = all.into_iter().map(|n| n as f64 / 4.0);
                steps.chain(FLOATS).map(LawValue::Float).collect()
            }
            Shape::Str => self
                .sequences(&self.letters[..self.used])
                .into_iter()
                .map(|letters| LawValue::Str(letters.into_iter().collect()))
                .collect(),
            Shape::Array(item) if **item == Shape::Nothing => vec![LawValue::Array(Vec::new())],
            Shape::Array(item) => self
                .sequences(&self.values(item))
                .into_iter()
                .map(LawValue::Array)
                .collect(),
            Shape::Map(value) => {
                let values = match **value {
                    Shape::Nothing => Vec::new(),
                    _ => self.values(value),
                };
                let mut all = vec![Vec::new()];
                for key in self.keys() {
                    let with = all.iter().flat_map(|entries| {
                        values.iter().map(|value| {
                            let entry = (key.to_string(), value.clone());
                            [&entries[..], &[entry]].concat()
                        })
                    });
                    let with: Vec<_> = with.collect();
                    all.extend(with);
                }
                all.into_iter().map(LawValue::Map).collect()
            }
            Shape::Optional(inner) => {
                let mut all = vec![LawValue::None];
                if **inner != Shape::Nothing {
                    all.extend(self.values(inner));
                }
                all
            }
            Shape::Nothing => vec![LawValue::None],
            Shape::Struct {
                name,
                label,
                fields,
            } => self
                .fields(fields)
                .into_iter()
                .map(|fields| LawValue::Struct {
                    name: *name,
                    label: label.clone(),
                    fields,
                })
                .collect(),
            Shape::Sum {
                name,
                label,
                variants,
                ..
            } => variants
                .iter()
                .flat_map(|variant| {
                    let all = self.fields(&variant.fields).into_iter();
                    all.map(|fields| LawValue::Sum {
                        name: *name,
                        label: label.clone(),
                        tag: variant.tag,
                        variant: variant.name.clone(),
                        fields,
                    })
                })
                .collect(),
        }
    }

    fn keys(&self) -> impl Iterator<Item = char> {
        ('a'..='z').take(self.length)
    }

    /// Every list of up to `length` of these.
    fn sequences<T: Clone>(&self, items: &[T]) -> Vec<Vec<T>> {
        let mut all = vec![Vec::new()];
        let mut from = 0;
        for _ in 0..self.length {
            let to = all.len();
            for at in from..to {
                for item in items {
                    let mut longer = all[at].clone();
                    longer.push(item.clone());
                    all.push(longer);
                }
            }
            from = to;
        }
        all
    }

    fn fields(&self, fields: &[(String, Shape)]) -> Vec<Vec<(String, LawValue)>> {
        let mut all = vec![Vec::new()];
        for (name, shape) in fields {
            let values = self.values(shape);
            all = all
                .iter()
                .flat_map(|before: &Vec<_>| {
                    values.iter().map(|value| {
                        let mut with = before.clone();
                        with.push((name.clone(), value.clone()));
                        with
                    })
                })
                .collect();
        }
        all
    }

    /// The domain in words: "integers from -8 to 8 and texts of up to 3 of the characters `a0`".
    pub fn describe(&self, shapes: &[Shape]) -> String {
        let has = |kind: fn(&Shape) -> bool| shapes.iter().any(|shape| holds(shape, kind));
        let (number, length) = (self.number, self.length);
        let mut parts = Vec::new();
        if shapes.iter().any(|shape| self.cuts_numbers(shape)) {
            parts.push(format!("integers from -{number} to {number}"));
        }
        if has(|s| matches!(s, Shape::Float)) {
            parts.push(format!(
                "floats in quarters from -{number} to {number}, -0, the infinities and nan"
            ));
        }
        if has(|s| matches!(s, Shape::Str)) {
            let letters: String = self.letters[..self.used].iter().collect();
            parts.push(format!(
                "texts of up to {length} of the characters {letters:?}"
            ));
        }
        if has(|s| matches!(s, Shape::Array(_))) {
            parts.push(format!("lists of up to {length} elements"));
        }
        if has(|s| matches!(s, Shape::Map(_))) {
            let last = self.keys().last().unwrap_or('a');
            parts.push(format!("maps with keys from \"a\" to \"{last}\""));
        }
        if has(|s| matches!(s, Shape::Nothing | Shape::Sum { cut: true, .. })) {
            parts.push(format!(
                "nothing below the {MAX_TYPE_DEPTH}th type inside of another, or the {MAX_AGAIN}nd inside of itself"
            ));
        }
        let mut text = String::new();
        for (i, part) in parts.iter().enumerate() {
            let before = match i {
                0 => "",
                _ if i + 1 == parts.len() => " and ",
                _ => ", ",
            };
            let _ = write!(text, "{before}{part}");
        }
        text
    }

    fn cuts_numbers(&self, shape: &Shape) -> bool {
        parts(shape)
            .into_iter()
            .any(|part| matches!(part, Shape::Int { .. }) && !self.covers(part))
    }
}

/// The shape and everything in it.
fn parts(shape: &Shape) -> Vec<&Shape> {
    let mut all = vec![shape];
    let mut at = 0;
    while at < all.len() {
        match all[at] {
            Shape::Array(inner) | Shape::Map(inner) | Shape::Optional(inner) => all.push(inner),
            Shape::Struct { fields, .. } => all.extend(fields.iter().map(|(_, field)| field)),
            Shape::Sum { variants, .. } => {
                let fields = variants.iter().flat_map(|variant| &variant.fields);
                all.extend(fields.map(|(_, field)| field));
            }
            _ => {}
        }
        at += 1;
    }
    all
}

fn holds(shape: &Shape, kind: fn(&Shape) -> bool) -> bool {
    parts(shape).into_iter().any(kind)
}

/// Every choice of one from each list, the first ones first. Stops when `run` gives false.
pub(super) fn combinations(lists: &[Vec<LawValue>], mut run: impl FnMut(&[LawValue]) -> bool) {
    if lists.iter().any(Vec::is_empty) {
        return;
    }
    let mut at = vec![0; lists.len()];
    let mut args: Vec<LawValue> = lists.iter().map(|list| list[0].clone()).collect();
    loop {
        if !run(&args) {
            return;
        }
        let mut place = 0;
        loop {
            if place == lists.len() {
                return;
            }
            at[place] += 1;
            if at[place] < lists[place].len() {
                args[place] = lists[place][at[place]].clone();
                break;
            }
            at[place] = 0;
            args[place] = lists[place][0].clone();
            place += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    const I64: Shape = Shape::Int {
        min: i64::MIN,
        max: i64::MAX,
    };

    fn shapes() -> Vec<Shape> {
        let list = |item| Shape::Array(Box::new(item));
        vec![
            I64,
            Shape::Int { min: 0, max: 255 },
            Shape::Bool,
            Shape::Str,
            Shape::Float,
            list(I64),
            list(Shape::Str),
            list(Shape::Nothing),
            Shape::Map(Box::new(Shape::Bool)),
            Shape::Optional(Box::new(I64)),
            Shape::Struct {
                name: super_core::Interner::new().intern("Pair"),
                label: "Pair".into(),
                fields: vec![("a".into(), I64), ("b".into(), list(Shape::Bool))],
            },
        ]
    }

    #[test]
    fn the_count_is_the_number_of_different_values() {
        for shape in shapes() {
            let small =
                Small::with(std::slice::from_ref(&shape), &BTreeSet::new(), 20_000).unwrap();
            let values = small.values(&shape);
            assert_eq!(values.len() as u64, small.of(&shape), "{shape:?}");
            let texts: HashSet<String> = values.iter().map(ToString::to_string).collect();
            assert_eq!(texts.len(), values.len(), "{shape:?}");
        }
    }

    #[test]
    fn a_domain_grows_with_the_time_there_is() {
        for shape in shapes() {
            let shape = [shape];
            let (few, many) = [3_000, 60_000]
                .map(|n| Small::with(&shape, &BTreeSet::new(), n))
                .into();
            let (few, many) = (few.unwrap(), many.unwrap());
            assert!(few.count(&shape) <= 3_000 && many.count(&shape) <= 60_000);
            assert!(few.count(&shape) <= many.count(&shape), "{shape:?}");
        }
        assert_eq!(
            Small::with(&[const { I64 }; 7], &BTreeSet::new(), 1_000),
            None
        );
    }

    #[test]
    fn floats_come_in_quarters_and_never_cover_the_type() {
        let float = [Shape::Float];
        let small = Small::with(&float, &BTreeSet::new(), 100).unwrap();
        let values = small.values(&Shape::Float).into_iter();
        let values: Vec<f64> = values
            .map(|value| match value {
                LawValue::Float(x) => x,
                other => panic!("{other:?}"),
            })
            .collect();
        assert!(values.contains(&0.25) && values.contains(&-1.75) && values[0] == 0.0);
        assert!(values.iter().any(|x| x.is_nan()) && values.contains(&f64::INFINITY));
        assert!(values.iter().any(|x| *x == 0.0 && x.is_sign_negative()));
        assert!(
            !small.covers_all(&float) && small.describe(&float).starts_with("floats in quarters")
        );
    }

    #[test]
    fn a_type_with_few_values_is_covered() {
        let byte = [Shape::Int { min: 0, max: 255 }, Shape::Bool];
        assert!(
            Small::with(&byte, &BTreeSet::new(), 512)
                .unwrap()
                .covers_all(&byte)
        );
        assert!(
            !Small::with(&byte, &BTreeSet::new(), 511)
                .unwrap()
                .covers_all(&byte)
        );
        let list = [Shape::Array(Box::new(Shape::Bool))];
        assert!(
            !Small::with(&list, &BTreeSet::new(), 1 << 20)
                .unwrap()
                .covers_all(&list)
        );
    }

    #[test]
    fn the_domain_is_told_in_words() {
        let small = Small::with(&[Shape::Str, I64], &BTreeSet::from(["a:b".into()]), 500).unwrap();
        let text = small.describe(&[Shape::Str, I64]);
        assert!(text.starts_with("integers from -"), "{text}");
        assert!(
            text.contains(" and texts of up to ") && text.contains("\"a:"),
            "{text}"
        );
    }

    #[test]
    fn combinations_are_all_and_can_end_early() {
        let small = Small::with(&[Shape::Bool, Shape::Bool], &BTreeSet::new(), 4).unwrap();
        let lists = vec![small.values(&Shape::Bool), small.values(&Shape::Bool)];
        let mut seen = HashSet::new();
        combinations(&lists, |args| seen.insert(format!("{args:?}")));
        assert_eq!(seen.len(), 4);
        let mut runs = 0;
        combinations(&lists, |_| {
            runs += 1;
            runs < 3
        });
        assert_eq!(runs, 3);
    }
}
