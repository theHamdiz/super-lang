//! The test of a list or map that reaches a place declared as `[i64]` or `{str: User}`.
//!
//! A shape is written from the outside in, one sign for each layer: `[` a list, `{` a map, `?`
//! what may be absent, and then `i`, `f`, `b`, `s`, `n` with the name of a type, or `*` for
//! anything. A number of fewer bits has the sign of [`Num`]; an `f32` is rounded, and a whole
//! number has to fit. `=` in front says that everything fits: the C backends have the list
//! stored as the rest of the shape says, and there is nothing to test. So `[i64]` is `[i`, and `{str: [User]?}` is `{?[nUser`.

use std::sync::Arc;

use crate::list::List;
use crate::value::{Floats, Value};
use super_core::Num;

/// `value`, with integers turned into floats where the shape has floats. Fails with the kind of
/// the part that does not fit, and whether that is the value itself.
pub(crate) fn fit(value: Value, shape: &str) -> Result<Value, (String, bool)> {
    match test(&value, shape) {
        Ok(false) => Ok(value),
        Ok(true) => Ok(convert(value, shape)),
        Err(part) => match part {
            Some(Bad::Part(part)) => Err((describe(part, shape), false)),
            Some(Bad::Number(n)) => Err((n.to_string(), false)),
            None => Err((describe(&value, shape), true)),
        },
    }
}

/// The shape that a type declares for a field, and what to call it. `all` has a line for each
/// type: its name, or `Type.Case`, the shape and the name. Fails if `all` starts with `.field`
/// and the type is not among them.
pub(crate) fn declared<'a>(
    owner: &str,
    case: Option<&str>,
    all: &'a str,
) -> Result<Option<(&'a str, &'a str)>, String> {
    let (field, all) = match all.strip_prefix('.').and_then(|all| all.split_once('\n')) {
        Some((field, all)) => (Some(field), all),
        None => (None, all),
    };
    let found = all.lines().find_map(|line| {
        let (name, rest) = line.split_once('\t')?;
        let this =
            name == owner || case.is_some_and(|case| name.split_once('.') == Some((owner, case)));
        this.then(|| rest.split_once('\t')).flatten()
    });
    match field {
        Some(field) if found.is_none() => {
            let name = super_core::names::plain(owner);
            Err(format!("a `{name}` has no field `{field}`"))
        }
        _ => Ok(found),
    }
}

/// [`declared`] for the field of `holder`.
pub(crate) fn declared_in<'a>(
    holder: &Value,
    all: &'a str,
) -> Result<Option<(&'a str, &'a str)>, String> {
    let case = match holder {
        Value::Sum { case, .. } => Some(case.variant()),
        Value::Optional(Some(present)) => return declared_in(present, all),
        _ => None,
    };
    match holder.type_name() {
        Some(name) => declared(name, case, all),
        None => Ok(None),
    }
}

/// What does not fit, if that is not the value itself.
enum Bad<'v> {
    Part(&'v Value),
    /// A number in a dense list.
    Number(i64),
}

fn number(shape: &str) -> Option<Num> {
    shape.chars().next().and_then(Num::of_sign)
}

fn describe(value: &Value, shape: &str) -> String {
    if let (Value::Int(n), Some(_)) = (value, number(shape.trim_start_matches(['?', '[', '{']))) {
        return n.to_string();
    }
    match value.type_name() {
        Some(name) => super_core::names::plain(name).into_owned(),
        None => crate::traits::kind(Some(value)).to_owned(),
    }
}

/// Whether something has to be converted. Fails with the part that does not fit; `None` stands
/// for the value itself, or a number of a dense list.
fn test<'v>(value: &'v Value, shape: &str) -> Result<bool, Option<Bad<'v>>> {
    let inner = shape.get(1..).unwrap_or_default();
    let fits = |ok: bool| if ok { Ok(false) } else { Err(None) };
    let parts = |parts: &mut dyn Iterator<Item = &'v Value>| {
        let mut change = false;
        for part in parts {
            change |= test(part, inner).map_err(|e| Some(e.unwrap_or(Bad::Part(part))))?;
        }
        Ok(change)
    };
    match (shape.as_bytes().first(), value) {
        (Some(b'*' | b'=') | None, _) => Ok(false),
        (Some(b'?'), Value::Null | Value::Optional(None) | Value::Error(_)) => Ok(false),
        (Some(b'?'), _) => test(value, inner),
        (_, Value::Optional(Some(present))) => test(present, shape).map(|_| true),
        (Some(sign), Value::Sum { fields, .. })
            if fields.is_empty() && (*sign == b'i' || number(shape).is_some()) =>
        {
            Ok(true)
        }
        (Some(b'i'), _) => fits(matches!(value, Value::Int(_))),
        (Some(b'f'), Value::Int(_)) => Ok(true),
        (Some(b'f'), _) => fits(matches!(value, Value::Float(_))),
        (_, value) if let Some(num) = number(shape) => match value {
            Value::Int(_) | Value::Float(_) => {
                let kept = crate::vm::narrowed(value, num).ok_or(None)?;
                Ok(num == Num::F32 && !same_bits(&kept, value))
            }
            _ => Err(None),
        },
        (Some(b'b'), _) => fits(matches!(value, Value::Bool(_))),
        (Some(b's'), _) => fits(matches!(value, Value::Str(_))),
        (Some(b'n'), Value::Struct { label: Some(_), .. } | Value::Sum { .. }) => {
            fits(value.type_name() == Some(inner))
        }
        (Some(b'['), Value::Array(_) | Value::ArrayI64(_) | Value::ArrayF64(_))
            if inner.starts_with('*') =>
        {
            Ok(false)
        }
        (Some(b'['), Value::Array(items)) => parts(&mut items.iter()),
        (Some(b'['), Value::ArrayI64(items)) if items.is_empty() => Ok(false),
        (Some(b'['), Value::ArrayF64(items)) if items.is_empty() => Ok(false),
        (Some(b'['), Value::ArrayI64(_) | Value::Range { .. }) => match leaf(inner) {
            'f' | 'g' => Ok(true),
            of => match (Num::of_sign(of), value) {
                (Some(num), Value::ArrayI64(items)) => first_misfit(items.iter().copied(), num),
                (Some(num), Value::Range { start, end }) if start < end => {
                    first_misfit([*start, *end - 1].into_iter(), num)
                }
                (Some(_), _) => Ok(false),
                (None, _) => fits(matches!(of, 'i' | '*')),
            },
        },
        (Some(b'['), Value::ArrayF64(_)) => match leaf(inner) {
            'g' => Ok(true),
            of => fits(matches!(of, 'f' | '*')),
        },
        (Some(b'['), Value::ExtSlice { .. }) => Ok(false),
        // Binary data becomes a list, which numbers of any size fit in.
        (Some(b'['), Value::Bytes(bytes)) => match leaf(inner) {
            '*' => Ok(false),
            'i' | 'f' | 'g' => Ok(true),
            of => match Num::of_sign(of) {
                Some(num) => {
                    first_misfit(bytes.iter().map(|byte| i64::from(*byte)), num).map(|_| true)
                }
                None => Err(None),
            },
        },
        (
            Some(b'{'),
            Value::Map(fields)
            | Value::Struct {
                label: None,
                fields,
                ..
            },
        ) => parts(&mut fields.values()),
        _ => Err(None),
    }
}

fn first_misfit<'v>(
    mut items: impl Iterator<Item = i64>,
    num: Num,
) -> Result<bool, Option<Bad<'v>>> {
    match items.find(|n| !num.has(*n)) {
        Some(n) => Err(Some(Bad::Number(n))),
        None => Ok(false),
    }
}

fn same_bits(a: &Value, b: &Value) -> bool {
    matches!((a, b), (Value::Float(a), Value::Float(b)) if a.to_bits() == b.to_bits())
}

/// The kind that a number has to be, where one may stand.
fn leaf(shape: &str) -> char {
    let bare = shape.trim_start_matches('?');
    bare.chars().next().unwrap_or('*')
}

/// `value`, which passed the test, with every number as the shape says.
fn convert(value: Value, shape: &str) -> Value {
    let inner = shape.get(1..).unwrap_or_default();
    match (shape.as_bytes().first(), value) {
        (Some(b'?'), Value::Null | Value::Optional(None)) => Value::Null,
        (Some(b'?'), failed @ Value::Error(_)) => failed,
        (Some(b'?'), value) => convert(value, inner),
        (_, Value::Optional(Some(present))) => convert(*present, shape),
        (Some(_), Value::Sum { tag, fields, .. })
            if fields.is_empty() && (shape.starts_with('i') || number(shape).is_some()) =>
        {
            Value::Int(i64::from(tag))
        }
        (Some(b'f'), Value::Int(n)) => Value::Float(n as f64),
        (Some(b'g'), number @ (Value::Int(_) | Value::Float(_))) => {
            crate::vm::narrowed(&number, Num::F32).unwrap_or(number)
        }
        (Some(b'['), Value::Array(items)) => {
            let items = items.into_inner().into_iter();
            let items: Vec<Value> = items.map(|item| convert(item, inner)).collect();
            floats(&items).unwrap_or_else(|| Value::Array(List::from(items)))
        }
        (Some(b'['), Value::ArrayI64(items)) if let Some(kept) = float_kept(inner) => {
            let items = items.iter().map(|n| kept(*n as f64)).collect();
            Value::ArrayF64(Arc::new(Floats::of_list(items)))
        }
        (Some(b'['), Value::ArrayF64(items)) if leaf(inner) == 'g' => {
            let items = items.iter().map(|x| rounded(*x)).collect();
            Value::ArrayF64(Arc::new(Floats::of_list(items)))
        }
        (Some(b'['), Value::Bytes(bytes)) if leaf(inner) != '*' => match float_kept(inner) {
            Some(kept) => {
                let items = bytes.iter().map(|byte| kept(f64::from(*byte))).collect();
                Value::ArrayF64(Arc::new(Floats::of_list(items)))
            }
            None => {
                let items = bytes.iter().map(|byte| i64::from(*byte));
                Value::ArrayI64(Arc::new(items.collect()))
            }
        },
        (Some(b'['), Value::Range { start, end }) if let Some(kept) = float_kept(inner) => {
            let items = (start..end).map(|n| kept(n as f64)).collect();
            Value::ArrayF64(Arc::new(Floats::of_list(items)))
        }
        (Some(b'{'), Value::Map(mut fields)) => {
            for part in fields.values_mut() {
                *part = convert(std::mem::take(part), inner);
            }
            Value::Map(fields)
        }
        (Some(b'{'), Value::Struct { label, mut fields }) => {
            for part in fields.values_mut() {
                *part = convert(std::mem::take(part), inner);
            }
            Value::Struct { label, fields }
        }
        (_, value) => value,
    }
}

/// What a list with elements of this shape keeps of a float; `None` for whole numbers.
fn float_kept(shape: &str) -> Option<fn(f64) -> f64> {
    match leaf(shape) {
        'f' => Some(|x| x),
        'g' => Some(rounded),
        _ => None,
    }
}

fn rounded(x: f64) -> f64 {
    f64::from(x as f32)
}

/// A list of nothing but floats is stored densely.
fn floats(items: &[Value]) -> Option<Value> {
    let numbers = items.iter().map(|item| match item {
        Value::Float(x) => Some(*x),
        _ => None,
    });
    let numbers: Vec<f64> = numbers.collect::<Option<_>>()?;
    (!numbers.is_empty()).then(|| Value::ArrayF64(Arc::new(Floats::of_list(numbers))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::Fields;

    fn list(items: Vec<Value>) -> Value {
        Value::Array(items.into())
    }

    #[test]
    fn a_list_fits_by_its_elements() {
        let texts = list(vec![Value::Str("a".into()), Value::Str("b".into())]);
        assert!(fit(texts.clone(), "[s").is_ok());
        assert_eq!(fit(texts, "[i"), Err(("str".into(), false)));
        assert_eq!(fit(Value::Int(1), "[i"), Err(("i64".into(), true)));
        assert!(fit(list(vec![]), "[nUser").is_ok());
        assert!(fit(Value::Range { start: 0, end: 3 }, "[i").is_ok());
        assert!(fit(list(vec![Value::Null, Value::Int(1)]), "[?i").is_ok());
        assert!(fit(list(vec![Value::Null, Value::Int(1)]), "[i").is_err());
    }

    #[test]
    fn integers_become_floats() {
        let ints = Value::ArrayI64(Arc::new(vec![1, 2]));
        let Ok(Value::ArrayF64(got)) = fit(ints, "[f") else {
            panic!("a dense list of floats")
        };
        assert_eq!(**got, vec![1.0, 2.0]);
        let mixed = list(vec![Value::Int(1), Value::Float(2.5)]);
        assert!(matches!(fit(mixed, "[f"), Ok(Value::ArrayF64(_))));
        let map = Value::Map(Fields::from([("a".to_owned(), Value::Int(1))]));
        let Ok(Value::Map(got)) = fit(map, "{f") else {
            panic!("a map")
        };
        assert_eq!(got["a"], Value::Float(1.0));
    }

    #[test]
    fn layers_are_read_from_the_outside_in() {
        let inner = Value::ArrayI64(Arc::new(vec![1]));
        assert!(fit(list(vec![inner.clone()]), "[[i").is_ok());
        assert_eq!(
            fit(list(vec![inner.clone()]), "[[s"),
            Err(("array".into(), false))
        );
        let map = Value::Map(Fields::from([("a".to_owned(), inner)]));
        assert!(fit(map.clone(), "{?[i").is_ok());
        assert!(fit(map, "{i").is_err());
    }
}
