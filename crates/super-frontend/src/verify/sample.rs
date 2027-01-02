//! Typed sample generation and counterexample shrinking.
//!
//! Generation is deterministic: the seed is the law's name, so a run can be
//! repeated exactly and CI does not flake.

use super::canon::Canon;
use super::exec::LawValue;
use crate::ast::{Expr, Item, Module, TypeExpr};
use super_core::{Interner, SymId};

/// What values a parameter's declared type admits.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Shape {
    Int {
        min: i64,
        max: i64,
    },
    Bool,
    Float,
    Str,
    Array(Box<Shape>),
    /// A map from texts.
    Map(Box<Shape>),
    Optional(Box<Shape>),
    /// Never a value. A type that holds itself ends in an empty list of these, or in `none`.
    Nothing,
    Struct {
        name: SymId,
        label: String,
        fields: Vec<(String, Shape)>,
    },
    Sum {
        name: SymId,
        label: String,
        variants: Vec<Variant>,
        /// Whether variants are left out because the type is inside itself too often here.
        cut: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Variant {
    pub tag: u32,
    pub name: String,
    pub fields: Vec<(String, Shape)>,
}

const I64: Shape = Shape::Int {
    min: i64::MIN,
    max: i64::MAX,
};

impl Shape {
    /// The structs and sums that a value of this shape can hold.
    pub(super) fn named_types(&self, out: &mut Vec<SymId>) {
        match self {
            Self::Array(item) | Self::Map(item) | Self::Optional(item) => item.named_types(out),
            Self::Struct { name, fields, .. } => {
                out.push(*name);
                fields.iter().for_each(|(_, field)| field.named_types(out));
            }
            Self::Sum { name, variants, .. } => {
                out.push(*name);
                let fields = variants.iter().flat_map(|variant| &variant.fields);
                fields.for_each(|(_, field)| field.named_types(out));
            }
            Self::Int { .. } | Self::Bool | Self::Float | Self::Str | Self::Nothing => {}
        }
    }
}

/// Nesting beyond this is taken to be a recursive type.
pub(super) const MAX_TYPE_DEPTH: usize = 8;
/// A type with more parts than this is not spelled out any further.
const MAX_PARTS: usize = 4_000;
/// Times that a type may be inside itself.
pub(super) const MAX_AGAIN: usize = 2;
const TOO_DEEP: &str = "the type is nested too deeply to sample";

/// Where a type is, among the types around it.
struct Place<'a> {
    module: &'a Module,
    interner: &'a Interner,
    around: Vec<SymId>,
    parts: usize,
}

impl Place<'_> {
    /// The shape of what a list, a map or an optional value holds, which need not be there.
    fn inner(&mut self, ty: &TypeExpr, depth: usize) -> Result<Box<Shape>, String> {
        match Shape::at_depth(ty, None, self, depth + 1) {
            Err(e) if e.ends_with(TOO_DEEP) => Ok(Box::new(Shape::Nothing)),
            shape => shape.map(Box::new),
        }
    }
}

impl Shape {
    pub fn of(ty: &TypeExpr, module: &Module, interner: &Interner) -> Result<Self, String> {
        let mut place = Place {
            module,
            interner,
            around: Vec::new(),
            parts: 0,
        };
        Self::at_depth(ty, None, &mut place, 0)
    }

    fn at_depth(
        ty: &TypeExpr,
        default: Option<&Expr>,
        place: &mut Place<'_>,
        depth: usize,
    ) -> Result<Self, String> {
        place.parts += 1;
        if depth > MAX_TYPE_DEPTH || place.parts > MAX_PARTS {
            return Err(TOO_DEEP.into());
        }
        let interner = place.interner;
        let name = match ty {
            TypeExpr::Named(name, _) => *name,
            TypeExpr::Path(path, _) if !path.is_empty() => path[path.len() - 1],
            TypeExpr::Optional(inner, _) => return Ok(Self::Optional(place.inner(inner, depth)?)),
            TypeExpr::List(inner, _) => return Ok(Self::Array(place.inner(inner, depth)?)),
            TypeExpr::Map(_, value, _) => return Ok(Self::Map(place.inner(value, depth)?)),
            _ => return Err("values of this type cannot be generated".into()),
        };
        let int = |min: i64, max: i64| Ok(Self::Int { min, max });
        match interner.resolve(name) {
            "i64" | "int" => return Ok(I64),
            // The VM carries these in the same 64-bit word, so every bit
            // pattern is a value a program can pass.
            "u64" => return Ok(I64),
            "i32" => return int(i32::MIN.into(), i32::MAX.into()),
            "i16" => return int(i16::MIN.into(), i16::MAX.into()),
            "i8" => return int(i8::MIN.into(), i8::MAX.into()),
            "u32" => return int(0, u32::MAX.into()),
            "u16" => return int(0, u16::MAX.into()),
            "u8" => return int(0, u8::MAX.into()),
            "bool" => return Ok(Self::Bool),
            "f64" | "f32" => return Ok(Self::Float),
            "str" => return Ok(Self::Str),
            "_" => return Self::untyped(default),
            _ => {}
        }
        if place.around.iter().filter(|n| **n == name).count() > MAX_AGAIN {
            return Err(TOO_DEEP.into());
        }
        place.around.push(name);
        let shape = Self::declared(name, place, depth);
        place.around.pop();
        shape
    }

    /// The shape of a struct or a sum type.
    fn declared(name: SymId, place: &mut Place<'_>, depth: usize) -> Result<Self, String> {
        let (module, interner) = (place.module, place.interner);
        for item in &module.items {
            match item {
                Item::Struct(def) if def.name == name => {
                    let fields = def
                        .fields
                        .iter()
                        .map(|f| {
                            Self::at_depth(&f.ty, f.default.as_ref(), place, depth + 1)
                                .map(|s| (interner.resolve(f.name).to_owned(), s))
                                .map_err(|e| format!("field `{}`: {e}", interner.resolve(f.name)))
                        })
                        .collect::<Result<_, _>>()?;
                    return Ok(Self::Struct {
                        name,
                        label: interner.resolve(name).to_owned(),
                        fields,
                    });
                }
                Item::Sum(def) if def.name == name => {
                    let mut variants = Vec::with_capacity(def.variants.len());
                    let mut cut = false;
                    for (tag, v) in def.variants.iter().enumerate() {
                        let fields: Result<Vec<_>, String> = v
                            .fields
                            .iter()
                            .map(|(n, t)| {
                                Self::at_depth(t, None, place, depth + 1)
                                    .map(|s| (interner.resolve(*n).to_owned(), s))
                            })
                            .collect();
                        match fields {
                            // Deep inside, a tree ends in the variants without branches.
                            Err(e) if e.ends_with(TOO_DEEP) => cut = true,
                            fields => variants.push(Variant {
                                tag: tag as u32,
                                name: interner.resolve(v.name).to_owned(),
                                fields: fields?,
                            }),
                        }
                    }
                    if variants.is_empty() {
                        return Err(TOO_DEEP.into());
                    }
                    return Ok(Self::Sum {
                        name,
                        label: interner.resolve(name).to_owned(),
                        variants,
                        cut,
                    });
                }
                _ => {}
            }
        }
        Err(format!(
            "values of type `{}` cannot be generated",
            interner.resolve(name)
        ))
    }

    /// `_` stands for an array. Its elements are like those of a field's default
    /// (`xs: _ = [0.0]`), or else `i64`.
    fn untyped(default: Option<&Expr>) -> Result<Self, String> {
        let first = match default {
            Some(Expr::Array(items, _)) => items.first(),
            Some(Expr::ArrayRepeat { value, .. }) => Some(value.as_ref()),
            _ => None,
        };
        let elem = match first {
            Some(Expr::Float(..)) => Self::Float,
            Some(Expr::Bool(..)) => Self::Bool,
            Some(Expr::String(..) | Expr::Text(..)) => Self::Str,
            Some(Expr::Array(..)) => Self::Array(Box::new(I64)),
            _ => I64,
        };
        Ok(Self::Array(Box::new(elem)))
    }

    pub fn is_array(&self) -> bool {
        matches!(self, Self::Array(_))
    }

    pub fn is_text(&self) -> bool {
        matches!(self, Self::Str)
    }

    /// Arrays and texts in a value of this shape, without those inside an array.
    pub fn sized_parts(&self) -> usize {
        match self {
            Self::Array(_) | Self::Str => 1,
            Self::Struct { fields, .. } => fields.iter().map(|(_, s)| s.sized_parts()).sum(),
            _ => 0,
        }
    }

    /// Whether this or a field of it, at any depth, is `kind`.
    pub fn has_part(&self, kind: fn(&Self) -> bool) -> bool {
        kind(self)
            || matches!(self, Self::Struct { fields, .. } if fields.iter().any(|(_, s)| s.has_part(kind)))
    }

    /// Short description, for reports about what was sampled.
    pub fn describe(&self) -> String {
        match self {
            Self::Int { min, max } if (*min, *max) == (i64::MIN, i64::MAX) => "i64".into(),
            Self::Int { min, max } => format!("integers in {min}..={max}"),
            Self::Bool => "bool".into(),
            Self::Float => "f64".into(),
            Self::Str => "str".into(),
            Self::Array(e) => format!("arrays of {}", e.describe()),
            Self::Map(e) => format!("maps to {}", e.describe()),
            Self::Optional(e) => format!("{}?", e.describe()),
            Self::Nothing => "nothing".into(),
            Self::Struct { label, .. } | Self::Sum { label, .. } => label.clone(),
        }
    }

    /// The simplest value of the shape.
    pub fn simplest(&self) -> LawValue {
        match self {
            Self::Int { min, max } => LawValue::Int(0.clamp(*min, *max)),
            Self::Bool => LawValue::Bool(false),
            Self::Float => LawValue::Float(0.0),
            Self::Str => LawValue::Str(String::new()),
            Self::Array(_) => LawValue::Array(Vec::new()),
            Self::Map(_) => LawValue::Map(Vec::new()),
            Self::Optional(_) | Self::Nothing => LawValue::None,
            Self::Struct {
                name,
                label,
                fields,
            } => LawValue::Struct {
                name: *name,
                label: label.clone(),
                fields: simplest_fields(fields),
            },
            Self::Sum {
                name,
                label,
                variants,
                ..
            } => LawValue::Sum {
                name: *name,
                label: label.clone(),
                tag: variants[0].tag,
                variant: variants[0].name.clone(),
                fields: simplest_fields(&variants[0].fields),
            },
        }
    }
}

fn simplest_fields(fields: &[(String, Shape)]) -> Vec<(String, LawValue)> {
    fields
        .iter()
        .map(|(n, s)| (n.clone(), s.simplest()))
        .collect()
}

const INTS: &[i64] = &[
    0,
    1,
    -1,
    2,
    -2,
    3,
    5,
    7,
    8,
    10,
    -10,
    15,
    16,
    31,
    32,
    33,
    63,
    64,
    65,
    100,
    127,
    128,
    -128,
    -129,
    255,
    256,
    1000,
    32767,
    -32768,
    65535,
    65536,
    2147483647,
    2147483648,
    -2147483648,
    -2147483649,
    4294967295,
    4294967296,
    i64::MIN,
    i64::MIN + 1,
    i64::MAX,
    i64::MAX - 1,
];

const FLOATS: &[f64] = &[
    0.0,
    -0.0,
    1.0,
    -1.0,
    0.5,
    -0.5,
    0.1,
    2.0,
    3.0,
    1e-9,
    1e-10,
    1e10,
    1e300,
    -1e300,
    9007199254740993.0,
    f64::MIN_POSITIVE,
    5e-324,
    f64::EPSILON,
    f64::MAX,
    f64::MIN,
    f64::INFINITY,
    f64::NEG_INFINITY,
    f64::NAN,
];

const STRINGS: &[&str] = &[
    "",
    "a",
    " ",
    "0",
    "-1",
    "abc",
    "Hello, World!",
    "  padded  ",
    "é",
    "日本語",
    "a🦀b",
    "e\u{301}",
    "line\nbreak\r\n",
    "tab\there",
    "\"quoted\\\"",
    "\0",
    "<b>&'\"</b>",
    "a,b,,c",
    "key=value;k2=v2",
    "{\"k\": [1, 2]}",
    "12345678901234567890",
    "3.14",
    "\u{feff}bom",
    "%20+&?#",
];

pub(super) struct Sampler {
    state: u64,
    ints: Vec<i64>,
    strings: Vec<String>,
    round: usize,
}

impl Sampler {
    /// `text` is the law's own source: literals it mentions, and their
    /// neighbours, are where its edge cases are.
    pub fn new(seed: &str, text: &Canon) -> Self {
        // The same samples whatever else in the program has the name of the law.
        let state = super_core::names::plain(seed)
            .bytes()
            .fold(0xcbf2_9ce4_8422_2325, |h: u64, b| {
                (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
            });
        let mut ints = INTS.to_vec();
        for n in &text.ints {
            for v in [*n, n.wrapping_add(1), n.wrapping_sub(1), n.wrapping_neg()] {
                if !ints.contains(&v) {
                    ints.push(v);
                }
            }
        }
        let mut strings: Vec<String> = STRINGS.iter().map(|s| (*s).to_owned()).collect();
        strings.push("x".repeat(300));
        strings.push("ab ñ".repeat(50));
        for s in &text.strings {
            if !strings.contains(s) {
                strings.push(s.clone());
            }
        }
        Self {
            state,
            ints,
            strings,
            round: 0,
        }
    }

    fn bits(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.bits() % n.max(1) as u64) as usize
    }

    /// Arguments for the next run: first each boundary value for every
    /// parameter at once, then independent mixtures.
    pub fn next(&mut self, shapes: &[Shape]) -> Vec<LawValue> {
        let sweep = self.round;
        self.round += 1;
        shapes
            .iter()
            .map(|s| {
                let at = (sweep < self.ints.len()).then_some(sweep);
                self.value(s, at, 0)
            })
            .collect()
    }

    fn value(&mut self, shape: &Shape, at: Option<usize>, depth: usize) -> LawValue {
        match shape {
            Shape::Int { min, max } => LawValue::Int(self.int(*min, *max, at)),
            Shape::Bool => LawValue::Bool(match at {
                Some(i) => i % 2 == 0,
                None => self.below(2) == 0,
            }),
            Shape::Float => {
                let i = at.filter(|i| *i < FLOATS.len());
                LawValue::Float(match (i, self.below(4)) {
                    (Some(i), _) => FLOATS[i],
                    (None, 0) => FLOATS[self.below(FLOATS.len())],
                    (None, 1) => self.below(2001) as f64 - 1000.0,
                    (None, 2) => (self.bits() as i64 as f64) / (1u64 << 40) as f64,
                    (None, _) => f64::from_bits(self.bits()),
                })
            }
            Shape::Str => LawValue::Str(self.string(at)),
            Shape::Array(elem) => {
                let len = self.length(elem, at, depth);
                LawValue::Array(
                    (0..len)
                        .map(|_| self.value(elem, None, depth + 1))
                        .collect(),
                )
            }
            Shape::Map(value) => {
                let len = self.length(value, at, depth).min(12);
                let mut entries: Vec<(String, LawValue)> = Vec::with_capacity(len);
                for _ in 0..len {
                    let key = self.string(None);
                    if entries.iter().all(|(k, _)| *k != key) {
                        entries.push((key, self.value(value, None, depth + 1)));
                    }
                }
                LawValue::Map(entries)
            }
            Shape::Nothing => LawValue::None,
            Shape::Optional(inner) => match self.below(3) {
                0 => LawValue::None,
                _ => self.value(inner, at, depth + 1),
            },
            Shape::Struct {
                name,
                label,
                fields,
            } => LawValue::Struct {
                name: *name,
                label: label.clone(),
                fields: self.fields(fields, at, depth),
            },
            Shape::Sum {
                name,
                label,
                variants,
                ..
            } => {
                let variant = match at {
                    Some(i) => &variants[i % variants.len()],
                    None => &variants[self.below(variants.len())],
                };
                LawValue::Sum {
                    name: *name,
                    label: label.clone(),
                    tag: variant.tag,
                    variant: variant.name.clone(),
                    fields: self.fields(&variant.fields, None, depth),
                }
            }
        }
    }

    /// How many parts a list or a map gets.
    fn length(&mut self, part: &Shape, at: Option<usize>, depth: usize) -> usize {
        match at {
            _ if *part == Shape::Nothing => 0,
            Some(i) if i < 5 => i,
            _ => match self.below(10) {
                0 => 0,
                1 if depth == 0 => 40 + self.below(60),
                _ if depth > 2 => self.below(3),
                _ => self.below(9),
            },
        }
    }

    fn fields(
        &mut self,
        fields: &[(String, Shape)],
        at: Option<usize>,
        depth: usize,
    ) -> Vec<(String, LawValue)> {
        fields
            .iter()
            .map(|(n, s)| (n.clone(), self.value(s, at, depth + 1)))
            .collect()
    }

    fn int(&mut self, min: i64, max: i64, at: Option<usize>) -> i64 {
        let ok = |v: &i64| (min..=max).contains(v);
        if let Some(v) = at.map(|i| self.ints[i]).filter(ok) {
            return v;
        }
        match self.below(10) {
            0..=3 => {
                let i = self.below(self.ints.len());
                if ok(&self.ints[i]) {
                    return self.ints[i];
                }
            }
            4..=6 => {
                let v = self.below(41) as i64 - 20;
                if ok(&v) {
                    return v;
                }
            }
            _ => {}
        }
        // A uniform bit width, so small and large magnitudes are both common.
        let v = (self.bits() >> self.below(64)) as i64;
        let v = if self.below(2) == 0 {
            v
        } else {
            v.wrapping_neg()
        };
        if ok(&v) {
            return v;
        }
        let span = (max as i128 - min as i128 + 1) as u128;
        (min as i128 + (u128::from(self.bits()) % span) as i128) as i64
    }

    fn string(&mut self, at: Option<usize>) -> String {
        if let Some(i) = at.filter(|i| *i < self.strings.len()) {
            return self.strings[i].clone();
        }
        const ALPHABET: &[char] = &[
            'a', 'b', 'c', 'x', 'Z', '0', '1', '9', ' ', '-', '_', '.', ',', ':', ';', '/', '\\',
            '"', '\'', '<', '>', '&', '=', '{', '}', '[', ']', '(', ')', '%', '+', '\n', '\t', 'é',
            'ß', '語', '🦀',
        ];
        match self.below(4) {
            0 => {
                let i = self.below(self.strings.len());
                self.strings[i].clone()
            }
            1 => {
                let (i, j) = (
                    self.below(self.strings.len()),
                    self.below(self.strings.len()),
                );
                format!("{}{}", self.strings[i], self.strings[j])
            }
            _ => {
                let len = self.below(24);
                (0..len)
                    .map(|_| ALPHABET[self.below(ALPHABET.len())])
                    .collect()
            }
        }
    }
}

/// Reduce a failing input: repeatedly take the first simpler candidate that
/// still fails.
pub(super) fn shrink(
    args: Vec<LawValue>,
    shapes: &[Shape],
    mut fails: impl FnMut(&[LawValue]) -> bool,
) -> Vec<LawValue> {
    let mut best = args;
    let mut budget = 2000;
    'again: loop {
        for i in 0..best.len() {
            for candidate in simpler(&best[i], &shapes[i]) {
                if budget == 0 {
                    return best;
                }
                budget -= 1;
                let mut trial = best.clone();
                trial[i] = candidate;
                if fails(&trial) {
                    best = trial;
                    continue 'again;
                }
            }
        }
        return best;
    }
}

/// Strictly simpler values, most aggressive first.
fn simpler(value: &LawValue, shape: &Shape) -> Vec<LawValue> {
    match (value, shape) {
        (LawValue::Int(n), Shape::Int { min, max }) => {
            let mut out = Vec::new();
            if *n < 0
                && let Some(p) = n.checked_neg()
            {
                out.push(p);
            }
            let mut step = *n;
            while step != 0 {
                out.push(n - step);
                step /= 2;
            }
            out.retain(|v| (min..=max).contains(&v) && v != n);
            out.into_iter().map(LawValue::Int).collect()
        }
        (LawValue::Bool(true), _) => vec![LawValue::Bool(false)],
        (LawValue::Float(x), _) => {
            let mut out = Vec::new();
            if x.to_bits() != 0 {
                out.push(0.0);
                if *x != 1.0 {
                    out.push(1.0);
                    if x.is_finite() && x.trunc() != *x {
                        out.push(x.trunc());
                    }
                    if x.is_finite() && x.abs() > 2.0 {
                        out.push((x / 2.0).trunc());
                    }
                }
            }
            out.into_iter().map(LawValue::Float).collect()
        }
        (LawValue::Str(s), _) => {
            let chars: Vec<char> = s.chars().collect();
            let mut out: Vec<LawValue> = without_chunks(&chars)
                .into_iter()
                .map(|c| LawValue::Str(c.into_iter().collect()))
                .collect();
            for i in 0..chars.len() {
                if chars[i] != 'a' {
                    let mut c = chars.clone();
                    c[i] = 'a';
                    out.push(LawValue::Str(c.into_iter().collect()));
                }
            }
            out
        }
        (LawValue::Array(items), Shape::Array(elem)) => {
            let mut out: Vec<LawValue> = without_chunks(items)
                .into_iter()
                .map(LawValue::Array)
                .collect();
            for (i, item) in items.iter().enumerate() {
                for s in simpler(item, elem) {
                    let mut c = items.clone();
                    c[i] = s;
                    out.push(LawValue::Array(c));
                }
            }
            out
        }
        (LawValue::Map(entries), Shape::Map(value)) => {
            let mut out: Vec<LawValue> = without_chunks(entries)
                .into_iter()
                .map(LawValue::Map)
                .collect();
            for (i, (key, item)) in entries.iter().enumerate() {
                for s in simpler(item, value) {
                    let mut c = entries.clone();
                    c[i] = (key.clone(), s);
                    out.push(LawValue::Map(c));
                }
            }
            out
        }
        (LawValue::None, _) => Vec::new(),
        (v, Shape::Optional(inner)) => {
            let mut out = vec![LawValue::None];
            out.extend(simpler(v, inner));
            out
        }
        (
            LawValue::Struct {
                name,
                label,
                fields,
            },
            Shape::Struct { fields: shapes, .. },
        ) => simpler_fields(fields, shapes)
            .into_iter()
            .map(|fields| LawValue::Struct {
                name: *name,
                label: label.clone(),
                fields,
            })
            .collect(),
        (
            LawValue::Sum {
                name,
                label,
                tag,
                variant,
                fields,
            },
            Shape::Sum { variants, .. },
        ) => variants
            .iter()
            .find(|v| v.tag == *tag)
            .map(|v| simpler_fields(fields, &v.fields))
            .unwrap_or_default()
            .into_iter()
            .map(|fields| LawValue::Sum {
                name: *name,
                label: label.clone(),
                tag: *tag,
                variant: variant.clone(),
                fields,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn simpler_fields(
    fields: &[(String, LawValue)],
    shapes: &[(String, Shape)],
) -> Vec<Vec<(String, LawValue)>> {
    let mut out = Vec::new();
    for (i, ((_, value), (_, shape))) in fields.iter().zip(shapes).enumerate() {
        for s in simpler(value, shape) {
            let mut c = fields.to_vec();
            c[i].1 = s;
            out.push(c);
        }
    }
    out
}

/// The sequence with one run of elements removed, larger runs first.
fn without_chunks<T: Clone>(items: &[T]) -> Vec<Vec<T>> {
    let mut out = Vec::new();
    let mut size = items.len();
    while size > 0 {
        for start in (0..items.len()).step_by(size) {
            let end = (start + size).min(items.len());
            out.push([&items[..start], &items[end..]].concat());
        }
        size /= 2;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sampler() -> Sampler {
        Sampler::new("law", &Canon::default())
    }

    #[test]
    fn sampling_is_deterministic() {
        let shapes = [I64, Shape::Str, Shape::Array(Box::new(Shape::Float))];
        let (mut a, mut b) = (sampler(), sampler());
        for _ in 0..200 {
            assert_eq!(
                format!("{:?}", a.next(&shapes)),
                format!("{:?}", b.next(&shapes))
            );
        }
    }

    #[test]
    fn samples_stay_in_range_and_reach_the_edges() {
        let u8s = Shape::Int { min: 0, max: 255 };
        let mut s = sampler();
        let seen: Vec<i64> = (0..400)
            .map(|_| match s.next(std::slice::from_ref(&u8s))[0] {
                LawValue::Int(n) => n,
                ref other => panic!("{other}"),
            })
            .collect();
        assert!(seen.iter().all(|n| (0..=255).contains(n)));
        assert!(seen.contains(&0) && seen.contains(&255));
    }

    #[test]
    fn floats_include_the_special_values() {
        let mut s = sampler();
        let seen: Vec<f64> = (0..60)
            .map(|_| match s.next(&[Shape::Float])[0] {
                LawValue::Float(x) => x,
                ref other => panic!("{other}"),
            })
            .collect();
        assert!(seen.iter().any(|x| x.is_nan()));
        assert!(seen.contains(&f64::INFINITY) && seen.contains(&f64::NEG_INFINITY));
        assert!(seen.iter().any(|x| *x == 0.0 && x.is_sign_negative()));
    }

    #[test]
    fn strings_cover_empty_ascii_multibyte_and_long() {
        let mut s = sampler();
        let seen: Vec<String> = (0..80)
            .map(|_| match &s.next(&[Shape::Str])[0] {
                LawValue::Str(x) => x.clone(),
                other => panic!("{other}"),
            })
            .collect();
        assert!(seen.iter().any(String::is_empty));
        assert!(seen.iter().any(|x| x.len() >= 300));
        assert!(seen.iter().any(|x| !x.is_ascii()));
    }

    #[test]
    fn shrinking_finds_small_witnesses() {
        let got = shrink(
            vec![LawValue::Int(987_654)],
            &[I64],
            |a| matches!(a[0], LawValue::Int(n) if n > 1000),
        );
        assert_eq!(got, vec![LawValue::Int(1001)]);
        let got = shrink(
            vec![LawValue::Str("q".repeat(77) + "語")],
            &[Shape::Str],
            |a| matches!(&a[0], LawValue::Str(s) if s.contains('語')),
        );
        assert_eq!(got, vec![LawValue::Str("語".into())]);
    }
}
