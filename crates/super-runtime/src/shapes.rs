//! The test of a list or map that reaches a place declared as `[i64]` or `{str: User}`.
//!
//! A shape is written from the outside in, one sign for each layer: `[` a list, `{` a map, `?`
//! what may be absent, and then `i`, `f`, `b`, `s`, `n` with the name of a type, or `*` for
//! anything. So `[i64]` is `[i`, and `{str: [User]?}` is `{?[nUser`.

use std::sync::Arc;

use crate::list::List;
use crate::value::{Floats, Value};

/// `value`, with integers turned into floats where the shape has floats. Fails with the kind of
/// the part that does not fit, and whether that is the value itself.
pub(crate) fn fit(value: Value, shape: &str) -> Result<Value, (String, bool)> {
    match test(&value, shape) {
        Ok(false) => Ok(value),
        Ok(true) => Ok(convert(value, shape)),
        Err(part) => Err((describe(part.unwrap_or(&value)), part.is_none())),
    }
}

fn describe(value: &Value) -> String {
    match value {
        Value::Struct { label: Some(l), .. } => super_core::names::plain(l).into_owned(),
        Value::Sum { name, .. } => super_core::names::plain(name).into_owned(),
        _ => crate::traits::kind(Some(value)).to_owned(),
    }
}

/// Whether something has to be converted. Fails with the part that does not fit; `None` stands
/// for the value itself, or a number of a dense list.
fn test<'v>(value: &'v Value, shape: &str) -> Result<bool, Option<&'v Value>> {
    let inner = shape.get(1..).unwrap_or_default();
    let fits = |ok: bool| if ok { Ok(false) } else { Err(None) };
    let parts = |parts: &mut dyn Iterator<Item = &'v Value>| {
        let mut change = false;
        for part in parts {
            change |= test(part, inner).map_err(|e| Some(e.unwrap_or(part)))?;
        }
        Ok(change)
    };
    match (shape.as_bytes().first(), value) {
        (Some(b'*') | None, _) => Ok(false),
        (Some(b'?'), Value::Null | Value::Optional(None) | Value::Error(_)) => Ok(false),
        (Some(b'?'), _) => test(value, inner),
        (_, Value::Optional(Some(present))) => test(present, shape).map(|_| true),
        (Some(b'i'), Value::Sum { fields, .. }) if fields.is_empty() => Ok(true),
        (Some(b'i'), _) => fits(matches!(value, Value::Int(_))),
        (Some(b'f'), Value::Int(_)) => Ok(true),
        (Some(b'f'), _) => fits(matches!(value, Value::Float(_))),
        (Some(b'b'), _) => fits(matches!(value, Value::Bool(_))),
        (Some(b's'), _) => fits(matches!(value, Value::Str(_))),
        (Some(b'n'), Value::Struct { label: Some(l), .. } | Value::Sum { name: l, .. }) => {
            fits(l == inner)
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
            'f' => Ok(true),
            of => fits(matches!(of, 'i' | '*')),
        },
        (Some(b'['), Value::ArrayF64(_)) => fits(matches!(leaf(inner), 'f' | '*')),
        (Some(b'['), Value::ExtSlice { .. }) => Ok(false),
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
        (Some(b'i'), Value::Sum { tag, .. }) => Value::Int(i64::from(tag)),
        (Some(b'f'), Value::Int(n)) => Value::Float(n as f64),
        (Some(b'['), Value::Array(items)) => {
            let items = items.into_inner().into_iter();
            let items: Vec<Value> = items.map(|item| convert(item, inner)).collect();
            floats(&items).unwrap_or_else(|| Value::Array(List::from(items)))
        }
        (Some(b'['), Value::ArrayI64(items)) if leaf(inner) == 'f' => {
            let items = items.iter().map(|n| *n as f64).collect();
            Value::ArrayF64(Arc::new(Floats::of_list(items)))
        }
        (Some(b'['), Value::Range { start, end }) if leaf(inner) == 'f' => {
            let items = (start..end).map(|n| n as f64).collect();
            Value::ArrayF64(Arc::new(Floats::of_list(items)))
        }
        (Some(b'{'), Value::Map(mut fields)) => {
            for part in fields.values_mut() {
                *part = convert(std::mem::take(part), inner);
            }
            Value::Map(fields)
        }
        (
            Some(b'{'),
            Value::Struct {
                name,
                label,
                mut fields,
            },
        ) => {
            for part in fields.values_mut() {
                *part = convert(std::mem::take(part), inner);
            }
            Value::Struct {
                name,
                label,
                fields,
            }
        }
        (_, value) => value,
    }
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
