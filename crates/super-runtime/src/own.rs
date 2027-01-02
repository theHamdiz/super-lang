//! What `stdlib/core/own.sr` asks about values, so that a type's own `display`, `eq` or `cmp`
//! also counts where the value is part of another one.

use crate::sched::SharedCell;
use crate::traits::{assert_equal, debug, elements, eq, is_list, order};
use crate::value::Value;
use std::sync::Arc;
use super_core::names::plain;

pub fn intrinsic(name: &str, args: &[Value]) -> Option<Value> {
    let text = |s: &str| Value::Str(s.to_owned().into());
    let list = |values: Vec<Value>| Value::Array(values.into());
    Some(match (name, args) {
        ("__plain", values) => Value::Bool(values.iter().all(is_plain)),
        ("__bare", [value]) => Value::Bool(value.type_name().is_none()),
        ("__of_type", [value, Value::Str(types)]) => Value::Bool(is_one_of(value, types)),
        ("__holds", [value, Value::Str(types)]) => Value::Int(holds(value, types)),
        ("__type", [value]) => text(value.type_name().unwrap_or("")),
        ("__alike", [a, b]) => Value::Bool(alike(a, b)),
        ("__parts", [value]) => list(parts(value).into_iter().map(|(_, part)| part).collect()),
        ("__names", [value]) => list(
            parts(value)
                .into_iter()
                .filter_map(|(name, _)| name.map(Value::from))
                .collect(),
        ),
        ("__brackets", [value]) => {
            let (open, close) = brackets(value);
            list(vec![Value::Str(open.into()), text(close)])
        }
        ("__written", [value]) => Value::Str(debug(value).into()),
        ("__equal", [a, b, Value::Bool(close)]) => {
            Value::Bool(if *close { assert_equal(a, b) } else { eq(a, b) })
        }
        // Without an order between them the caller has to stop.
        ("__order", [a, b]) => Value::Int(order(a, b).ok()?.map_or(0, |o| o as i64)),
        _ => return None,
    })
}

/// Is `value` neither of a named type nor able to hold one that is?
fn is_plain(value: &Value) -> bool {
    !matches!(
        value,
        Value::Array(_)
            | Value::Map(_)
            | Value::Struct { .. }
            | Value::Sum { .. }
            | Value::Shared(_)
            | Value::Optional(Some(_))
    )
}

/// Is the type of `value` itself one of `types`, as `|A|B|`?
fn is_one_of(value: &Value, types: &str) -> bool {
    let name = value.type_name();
    name.is_some_and(|name| types.split('|').any(|t| t == name))
}

/// 2 if the type of `value` is one of `types` (`|A|B|`), 1 if a part of it has such a type.
fn holds(value: &Value, types: &str) -> i64 {
    let wanted = |v: &Value| is_one_of(v, types);
    if types.is_empty() {
        return 0;
    }
    if wanted(value) {
        return 2;
    }
    // Values can be nested deeper than calls can.
    let mut todo = vec![value];
    while let Some(value) = todo.pop() {
        if wanted(value) {
            return 1;
        }
        match value {
            Value::Array(items) => todo.extend(items.iter().filter(|v| !is_plain(v))),
            Value::Map(fields) | Value::Struct { fields, .. } | Value::Sum { fields, .. } => {
                todo.extend(fields.values().filter(|v| !is_plain(v)));
            }
            Value::Optional(Some(value)) => todo.push(value),
            Value::Shared(cell) if holds(&cell.load(), types) > 0 => return 1,
            _ => {}
        }
    }
    0
}

/// Whether `cell` can be reached from `value`. If it could be put there, it would never go away.
pub(crate) fn reaches(value: &Value, cell: &Arc<SharedCell>) -> bool {
    let mut todo = vec![value.clone()];
    let mut seen: Vec<Arc<SharedCell>> = Vec::new();
    let nested = |v: &&Value| !is_plain(v) || matches!(v, Value::Closure { .. });
    while let Some(value) = todo.pop() {
        match value {
            Value::Array(items) => todo.extend(items.iter().filter(nested).cloned()),
            Value::Map(fields) | Value::Struct { fields, .. } | Value::Sum { fields, .. } => {
                todo.extend(fields.values().filter(nested).cloned());
            }
            Value::Closure { env, .. } => todo.extend(env.iter().filter(nested).cloned()),
            Value::Optional(Some(value)) => todo.push(*value),
            Value::Shared(inner) if Arc::ptr_eq(&inner, cell) => return true,
            Value::Shared(inner) if !seen.iter().any(|s| Arc::ptr_eq(s, &inner)) => {
                todo.push(inner.load());
                seen.push(inner);
            }
            _ => {}
        }
    }
    false
}

/// The values inside `value`, fields in the order of their names.
fn parts(value: &Value) -> Vec<(Option<String>, Value)> {
    match value {
        Value::Map(fields) | Value::Struct { fields, .. } | Value::Sum { fields, .. } => {
            let mut parts: Vec<_> = fields
                .iter()
                .map(|(k, v)| (Some(k.to_owned()), v.clone()))
                .collect();
            parts.sort_by(|a, b| a.0.cmp(&b.0));
            parts
        }
        Value::Optional(Some(value)) => vec![(None, (**value).clone())],
        Value::Shared(cell) => vec![(None, cell.load())],
        list if is_list(list) => elements(Some(list))
            .into_iter()
            .map(|v| (None, v))
            .collect(),
        _ => Vec::new(),
    }
}

/// What stands around the parts in the text of `value`.
fn brackets(value: &Value) -> (String, &'static str) {
    match value {
        Value::Map(_) => ("{".into(), "}"),
        Value::Struct { label, .. } => {
            (format!("{}{{", plain(label.as_deref().unwrap_or(""))), "}")
        }
        Value::Sum { case, .. } => (format!("{}.{}{{", plain(case.name()), case.variant()), "}"),
        Value::Shared(_) => ("shared(".into(), ")"),
        list if is_list(list) => ("[".into(), "]"),
        _ => (String::new(), ""),
    }
}

/// Do both have the same type, and parts of the same number and names?
fn alike(a: &Value, b: &Value) -> bool {
    let names = |v| -> Vec<_> { parts(v).into_iter().map(|(name, _)| name).collect() };
    let same_kind = match (a, b) {
        (Value::Sum { tag: x, .. }, Value::Sum { tag: y, .. }) => x == y,
        // A map can be a record without a name; the names are compared below.
        (Value::Map(_) | Value::Struct { .. }, Value::Map(_) | Value::Struct { .. }) => true,
        (a, b) => is_list(a) && is_list(b),
    };
    same_kind && a.type_name() == b.type_name() && names(a) == names(b)
}
