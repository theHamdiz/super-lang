//! Builtin witnesses for the language traits.
//!
//! The VM and the C23 backend both implement this
//! contract. Display, equality, ordering, and hashing of arrays, maps, and
//! structs go through here so a hole such as `"{scores}"` has one meaning on
//! every backend. A user type that declares `Display` (or `Eq`, `Add`, …)
//! replaces the witness with a direct call; this module is the fallback.

use crate::entries::Entries;
use crate::value::Value;
use crate::vm::VmError;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;
use super_core::names::plain;
use super_core::show::{fnv, push_float, push_quoted};

const DEPTH_LIMIT: u32 = 32;

pub fn display(value: &Value) -> String {
    let mut out = String::new();
    write_show(&mut out, value, false, 0);
    out
}

pub fn debug(value: &Value) -> String {
    let mut out = String::new();
    write_show(&mut out, value, true, 0);
    out
}

/// FNV-1a of the display text. Equal values display the same, so they hash
/// the same; the C backend hashes the same bytes.
pub fn hash_value(value: &Value) -> i64 {
    fnv(display(value).as_bytes()) as i64
}

/// `==`: floats compare exactly (IEEE 754).
pub fn eq(left: &Value, right: &Value) -> bool {
    same(left, right, false)
}

/// `assert_eq`: like `==`, but floats within `1e-9` of each other pass.
pub fn assert_equal(left: &Value, right: &Value) -> bool {
    same(left, right, true)
}

fn float_eq(x: f64, y: f64, close: bool) -> bool {
    x == y || (close && (x - y).abs() < 1e-9)
}

/// A list, however it is stored. A range is the list of its integers.
pub(crate) fn is_list(v: &Value) -> bool {
    matches!(
        v,
        Value::Array(_) | Value::ArrayI64(_) | Value::ArrayF64(_) | Value::Range { .. }
    )
}

/// The number of items of a list, or of bytes; 0 for other values.
pub(crate) fn list_len(list: &Value) -> usize {
    match list {
        Value::Array(a) => a.len(),
        Value::ArrayF64(a) => a.len(),
        Value::ArrayI64(a) => a.len(),
        Value::Bytes(b) => b.len(),
        Value::Range { start, end } if start < end => end.wrapping_sub(*start) as u64 as usize,
        _ => 0,
    }
}

/// The items of a list, one after the other.
fn items(list: &Value) -> impl Iterator<Item = Value> + '_ {
    let first = match list {
        Value::Range { start, .. } => *start,
        _ => 0,
    };
    (0..list_len(list)).map(move |i| match list {
        Value::Array(a) => a[i].clone(),
        Value::ArrayF64(a) => Value::Float(a[i]),
        Value::ArrayI64(a) => Value::Int(a[i]),
        _ => Value::Int(first.wrapping_add(i as i64)),
    })
}

/// A range that is about to be changed, or a part of one, becomes an ordinary list.
pub(crate) fn spell_out(list: &mut Value) -> Result<(), VmError> {
    let Value::Range { start, end } = *list else {
        return Ok(());
    };
    let len = list_len(list);
    let mut items = Vec::new();
    if items.try_reserve_exact(len).is_err() {
        let why = format!("cannot make an array of length {len}");
        return Err(VmError::Panic(why));
    }
    items.extend(start..end);
    *list = Value::ArrayI64(items.into());
    Ok(())
}

/// The two values are of kinds that have no order between them, as text and a number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unordered;

/// How `left` compares to `right`; `None` when a NaN decides it.
pub fn order(left: &Value, right: &Value) -> Result<Option<Ordering>, Unordered> {
    order_values(left, right)
}

pub fn add(left: &Value, right: &Value) -> Value {
    match (left, right) {
        (Value::Str(_), _) | (_, Value::Str(_)) | (Value::Bytes(_), _) | (_, Value::Bytes(_)) => {
            Value::Str(format!("{}{}", display(left), display(right)).into())
        }
        (a, b) if is_list(a) && is_list(b) => {
            let mut out = elements(Some(a));
            out.extend(elements(Some(b)));
            Value::Array(out.into())
        }
        (Value::Float(_), _) | (_, Value::Float(_)) => {
            Value::Float(left.as_float() + right.as_float())
        }
        (Value::Duration(a), Value::Duration(b)) => Value::Duration(a.wrapping_add(*b)),
        _ => Value::Int(left.as_int().wrapping_add(right.as_int())),
    }
}

/// Host entry for `value.display()`, `value.eq(other)`, and the other builtin
/// witnesses. `None` means the name is not a language-trait intrinsic.
pub fn host_call(name: &str, args: &[Value]) -> Option<Value> {
    let bare = bare_name(name);
    Some(match (bare, args) {
        ("display" | "to_str", [value, ..]) => Value::Str(display(value).into()),
        ("debug", [value, ..]) => Value::Str(debug(value).into()),
        ("hash", [value, ..]) => Value::Int(hash_value(value)),
        ("clone", [value, ..]) => value.clone(),
        ("eq", [left, right, ..]) => Value::Bool(eq(left, right)),
        // Without an order between them the caller has to stop.
        ("cmp", [left, right, ..]) => Value::Int(order(left, right).ok()?.map_or(0, |o| o as i64)),
        _ => return None,
    })
}

/// The name under which the runtime knows the host function `raw`: `host.sys_chr` is `sys_chr`.
/// `host.round` is a function that the embedding program registered, not the built-in `round`.
pub(crate) fn bare_name(raw: &str) -> &str {
    match raw.rsplit_once('.') {
        Some((_, bare)) if bare.starts_with("__") || !is_intrinsic(bare) => bare,
        _ => raw,
    }
}

/// Host functions of `std.diag.memory` and `#memory(…)`: with one of them, a program counts.
pub(crate) fn asks_for_the_heap(name: &str) -> bool {
    let name = bare_name(name);
    name.starts_with("sys_heap_") || is_of_a_limit(name)
}

/// What `#memory(…)` puts around a call. A law does not look at the limit.
pub(crate) fn is_of_a_limit(name: &str) -> bool {
    matches!(name, "sys_limit_from" | "sys_limit_most" | "sys_limit_over")
}

/// Functions the runtime itself provides without a `host.` prefix.
pub fn is_intrinsic(name: &str) -> bool {
    name.starts_with("__")
        || matches!(
            name,
            "display"
                | "to_str"
                | "debug"
                | "hash"
                | "clone"
                | "eq"
                | "cmp"
                | "round"
                | "sum"
                | "len"
                | "abs"
        )
}

/// `v.round(places)`
pub(crate) fn round(v: f64, places: i64) -> f64 {
    let factor = 10f64.powi(places as i32);
    (v * factor).round() / factor
}

/// Lists, texts, maps and records have a length; for other values `len` stops the program.
pub(crate) fn has_length(v: &Value) -> bool {
    matches!(
        v,
        Value::Array(_)
            | Value::ArrayF64(_)
            | Value::ArrayI64(_)
            | Value::Str(_)
            | Value::Bytes(_)
            | Value::Map(_)
            | Value::Range { .. }
            | Value::ExtSlice { .. }
            | Value::Struct { label: None, .. }
    )
}

/// Intrinsics that the VM and compile-time code share.
pub fn intrinsic(name: &str, args: &[Value]) -> Option<Value> {
    Some(match name {
        "round" => {
            let places = args.get(1).map_or(0, Value::as_int);
            Value::Float(round(args.first().map_or(0.0, Value::as_float), places))
        }
        "__is_err" => Value::Bool(matches!(args.first(), Some(Value::Error(_)))),
        "__err_text" => match args.first() {
            Some(Value::Error(s)) => Value::Str(s.as_str().into()),
            Some(Value::Str(s)) => Value::Str(s.clone()),
            _ => Value::Str(String::new().into()),
        },
        "__len" | "len" | "sys_arr_len" => Value::Int(match args.first() {
            // The caller reports it.
            Some(v) if !has_length(v) => return None,
            Some(Value::Array(a)) => a.len(),
            Some(Value::ArrayF64(a)) => a.len(),
            Some(Value::ArrayI64(a)) => a.len(),
            Some(Value::Str(s)) => s.len(),
            Some(Value::Bytes(b)) => b.len(),
            Some(range @ Value::Range { .. }) => list_len(range),
            Some(Value::ExtSlice(slice)) => slice.len,
            Some(
                Value::Map(m)
                | Value::Struct {
                    label: None,
                    fields: m,
                    ..
                },
            ) => m.len(),
            _ => 0,
        } as i64),
        // `x.len` where the type of `x` is not known: a field of that name comes first.
        "__field_len" => match args.first() {
            Some(Value::Map(fields) | Value::Struct { fields, .. })
                if let Some(own) = fields.get("len") =>
            {
                own.clone()
            }
            _ => return intrinsic("__len", args),
        },
        // `x.to_int()` where the type of `x` is not known. The caller reports what is no number.
        "__to_int" => Value::Int(match args.first() {
            Some(Value::Int(n)) => *n,
            Some(n @ (Value::Float(_) | Value::Bool(_))) => n.as_float() as i64,
            _ => return None,
        }),
        "__to_float" => match args.first() {
            Some(n @ (Value::Int(_) | Value::Float(_) | Value::Bool(_))) => {
                Value::Float(n.as_float())
            }
            _ => return None,
        },
        "__abs" | "abs" => match args.first() {
            Some(Value::Float(f)) => Value::Float(f.abs()),
            Some(Value::Duration(ns)) => Value::Duration(ns.wrapping_abs()),
            Some(v) => Value::Int(v.as_int().wrapping_abs()),
            None => Value::Int(0),
        },
        "__group" => group(args.first(), args.get(1)),
        // The caller reports what cannot be sliced.
        "__slice" => return slice(args).ok(),
        "__kind" => Value::Str(kind(args.first()).into()),
        "__is_a" => Value::Bool(match (args.first(), args.get(1)) {
            // `stdlib/core/list.sr`
            (Some(value), Some(Value::Str(owner))) if owner == "__Array" => is_list(value),
            (Some(Value::Map(_) | Value::Struct { label: None, .. }), Some(Value::Str(owner))) => {
                owner == "__Map"
            }
            (Some(value), Some(Value::Str(owner))) => value.type_name() == Some(owner.as_str()),
            _ => false,
        }),
        _ => return crate::own::intrinsic(name, args),
    })
}

/// What a decoder can tell apart in untyped data.
pub(crate) fn kind(v: Option<&Value>) -> &'static str {
    match v {
        None | Some(Value::Null | Value::Optional(None)) => "none",
        Some(Value::Optional(Some(inner))) => kind(Some(inner)),
        Some(Value::Bool(_)) => "bool",
        Some(Value::Int(_)) => "i64",
        Some(Value::Float(_)) => "f64",
        Some(Value::Str(_)) => "str",
        Some(Value::Bytes(_)) => "bytes",
        Some(Value::Array(_) | Value::ArrayF64(_) | Value::ArrayI64(_)) => "array",
        Some(Value::Map(_) | Value::Struct { label: None, .. }) => "map",
        Some(Value::Struct { .. }) => "struct",
        Some(Value::Sum { .. }) => "enum",
        Some(Value::Range { .. }) => "range",
        Some(Value::Duration(_)) => "duration",
        Some(Value::Shared(_) | Value::SharedInt(_)) => "shared cell",
        Some(Value::Chan(_)) => "channel",
        Some(Value::Task(_)) => "task",
        Some(Value::Error(_)) => "error",
        Some(_) => "function",
    }
}

/// What an index or a bound of a slice says: an integer, or a variant that stands for one.
pub(crate) fn position(v: &Value) -> Option<i64> {
    match v {
        Value::Int(n) => Some(*n),
        Value::Sum { tag, .. } => Some(i64::from(*tag)),
        Value::Optional(Some(v)) => position(v),
        _ => None,
    }
}

/// `base[start..end]`, with the bounds clamped to the length. Strings count characters.
pub(crate) fn slice(args: &[Value]) -> Result<Value, String> {
    for bound in args.iter().skip(1) {
        if position(bound).is_none() {
            let kind = kind(Some(bound));
            return Err(format!("the bounds of a slice are integers, not {kind}"));
        }
    }
    let bound = |i: usize| {
        args.get(i)
            .and_then(position)
            .map_or(0, |n| n.max(0) as usize)
    };
    let range = |len: usize| {
        let lo = bound(1).min(len);
        lo..bound(2).min(len).max(lo)
    };
    Ok(match args.first() {
        Some(Value::Str(s)) => Value::Str(s.part(bound(1)..bound(2)).into()),
        Some(Value::Bytes(b)) => b[range(b.len())].to_vec().into(),
        Some(Value::Array(a)) => Value::Array(a[range(a.len())].to_vec().into()),
        Some(Value::ArrayI64(a)) => Value::ArrayI64(a[range(a.len())].to_vec().into()),
        Some(Value::ArrayF64(a)) => Value::ArrayF64(a.with(a[range(a.len())].to_vec()).into()),
        Some(v @ Value::Range { start, .. }) => {
            let part = range(list_len(v));
            let at = |i: usize| start.wrapping_add(i as i64);
            Value::ArrayI64((at(part.start)..at(part.end)).collect::<Vec<_>>().into())
        }
        other => return Err(format!("cannot take a part of {}", kind(other))),
    })
}

pub(crate) fn elements(v: Option<&Value>) -> Vec<Value> {
    match v {
        Some(Value::Array(a)) => a.to_vec(),
        Some(Value::ArrayF64(a)) => a.iter().copied().map(Value::Float).collect(),
        Some(Value::ArrayI64(a)) => a.iter().copied().map(Value::Int).collect(),
        Some(range @ Value::Range { .. }) => items(range).collect(),
        _ => Vec::new(),
    }
}

fn group(keys: Option<&Value>, items: Option<&Value>) -> Value {
    let mut out: HashMap<String, Vec<Value>> = HashMap::new();
    for (k, v) in elements(keys).iter().zip(elements(items)) {
        out.entry(display(k)).or_default().push(v);
    }
    Value::Map(
        out.into_iter()
            .map(|(k, v)| (k, Value::Array(v.into())))
            .collect(),
    )
}

/// What is still to be compared. Values can be nested deeper than calls can.
type Pairs<'a> = Vec<(&'a Value, &'a Value)>;

fn same(left: &Value, right: &Value, close: bool) -> bool {
    let mut todo = Vec::new();
    let mut next = Some((left, right));
    while let Some((left, right)) = next {
        if !same_here(left, right, close, &mut todo) {
            return false;
        }
        next = todo.pop();
    }
    true
}

/// Whether a value has parts that are compared on their own.
fn has_parts(v: &Value) -> bool {
    matches!(
        v,
        Value::Array(_)
            | Value::Map(_)
            | Value::Struct { .. }
            | Value::Sum { .. }
            | Value::Optional(Some(_))
            | Value::Closure { .. }
    )
}

fn part<'a>(left: &'a Value, right: &'a Value, close: bool, todo: &mut Pairs<'a>) -> bool {
    if has_parts(left) && has_parts(right) {
        todo.push((left, right));
        return true;
    }
    same_here(left, right, close, todo)
}

/// Whether both agree as far as this shows without their parts, which go to `todo`.
fn same_here<'a>(left: &'a Value, right: &'a Value, close: bool, todo: &mut Pairs<'a>) -> bool {
    match (left, right) {
        (Value::Int(x), Value::Int(y)) => x == y,
        (Value::Float(x), Value::Float(y)) => float_eq(*x, *y, close),
        (Value::Int(x), Value::Float(y)) | (Value::Float(y), Value::Int(x)) => {
            float_eq(*x as f64, *y, close)
        }
        (Value::Str(x), Value::Str(y)) => x == y,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        // Both spell `none`: the literal, and an absent map key.
        (Value::Null | Value::Optional(None), Value::Null | Value::Optional(None)) => true,
        (Value::Optional(Some(x)), Value::Optional(Some(y))) => part(x, y, close, todo),
        (Value::Error(x), Value::Error(y)) => x == y,
        (Value::Duration(x), Value::Duration(y)) => x == y,
        (Value::Bytes(x), Value::Bytes(y)) => x == y,
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| part(x, y, close, todo))
        }
        (Value::ArrayI64(a), Value::ArrayI64(b)) => a == b,
        (Value::Range { start: a, .. }, Value::Range { start: c, .. }) => {
            let len = list_len(left);
            len == list_len(right) && (len == 0 || a == c)
        }
        // However they are stored, lists are one type to the program. At least one of these
        // holds only numbers, so nothing here goes deeper.
        (a, b) if is_list(a) && is_list(b) => {
            let flat = |(x, y): (Value, Value)| same_here(&x, &y, close, &mut Vec::new());
            list_len(a) == list_len(b) && items(a).zip(items(b)).all(flat)
        }
        (Value::Chan(a), Value::Chan(b)) => Arc::ptr_eq(a, b),
        // `{a: 1}` makes a record without a name, `{"a b": 1}` a map: both are maps to the program.
        (
            Value::Map(a)
            | Value::Struct {
                label: None,
                fields: a,
                ..
            },
            Value::Map(b)
            | Value::Struct {
                label: None,
                fields: b,
                ..
            },
        ) => same_fields(a, b, close, todo),
        (
            Value::Struct {
                label: la,
                fields: fa,
                ..
            },
            Value::Struct {
                label: lb,
                fields: fb,
                ..
            },
        ) => la == lb && same_fields(fa, fb, close, todo),
        (
            Value::Sum {
                tag: ta,
                case: ca,
                fields: fa,
            },
            Value::Sum {
                tag: tb,
                case: cb,
                fields: fb,
            },
        ) => {
            // Tag-only pattern: empty fields on either side match by discriminant.
            ta == tb
                && ca.name() == cb.name()
                && (fa.is_empty() || fb.is_empty() || same_fields(fa, fb, close, todo))
        }
        (Value::Int(n), Value::Sum { tag, .. }) | (Value::Sum { tag, .. }, Value::Int(n)) => {
            *n == i64::from(*tag)
        }
        (Value::SharedInt(a), Value::SharedInt(b)) => a.load() == b.load(),
        (Value::Shared(a), Value::Shared(b)) => {
            Arc::ptr_eq(a, b) || same(&a.load(), &b.load(), close)
        }
        (Value::Task(a), Value::Task(b)) => a.is(b),
        (Value::Func(a), Value::Func(b)) => a == b,
        (Value::Closure { fn_idx: f, env: a }, Value::Closure { fn_idx: g, env: b }) => {
            f == g && a.len() == b.len() && a.iter().zip(b).all(|(x, y)| part(x, y, close, todo))
        }
        _ => false,
    }
}

fn same_fields<'a>(
    left: &'a Entries,
    right: &'a Entries,
    close: bool,
    todo: &mut Pairs<'a>,
) -> bool {
    left.len() == right.len()
        && left.iter().all(|(key, value)| {
            right
                .get(key)
                .is_some_and(|other| part(value, other, close, todo))
        })
}

/// The present value inside `v`.
fn unwrapped(mut v: &Value) -> &Value {
    while let Value::Optional(Some(inner)) = v {
        v = inner;
    }
    v
}

/// The first difference decides. `open` holds the lists around the values at hand, with the
/// place of the next pair in each.
fn order_values(left: &Value, right: &Value) -> Result<Option<Ordering>, Unordered> {
    let mut open: Vec<(&[Value], &[Value], usize)> = Vec::new();
    let mut now = Some((left, right));
    loop {
        if let Some((a, b)) = now.take() {
            match (unwrapped(a), unwrapped(b)) {
                (Value::Array(a), Value::Array(b)) => open.push((a, b, 0)),
                (a, b) => match order_flat(a, b)? {
                    Some(Ordering::Equal) => {}
                    decided => return Ok(decided),
                },
            }
        }
        let Some((a, b, at)) = open.last_mut() else {
            return Ok(Some(Ordering::Equal));
        };
        if let (Some(x), Some(y)) = (a.get(*at), b.get(*at)) {
            *at += 1;
            now = Some((x, y));
        } else {
            let lengths = a.len().cmp(&b.len());
            if lengths.is_ne() {
                return Ok(Some(lengths));
            }
            open.pop();
        }
    }
}

/// The order of two values that are not both boxed lists.
fn order_flat(left: &Value, right: &Value) -> Result<Option<Ordering>, Unordered> {
    match (left, right) {
        (Value::Str(x), Value::Str(y)) => Ok(Some(x.cmp(y))),
        (Value::Bytes(x), Value::Bytes(y)) => Ok(Some(x.cmp(y))),
        (Value::Duration(x), Value::Duration(y)) => Ok(Some(x.cmp(y))),
        (Value::ArrayI64(a), Value::ArrayI64(b)) => Ok(Some(a[..].cmp(&b[..]))),
        (Value::Range { start: a, .. }, Value::Range { start: b, .. }) => {
            let (x, y) = (list_len(left), list_len(right));
            let starts = if x.min(y) > 0 {
                a.cmp(b)
            } else {
                Ordering::Equal
            };
            Ok(Some(starts.then(x.cmp(&y))))
        }
        (a, b) if is_list(a) && is_list(b) => {
            for (x, y) in items(a).zip(items(b)) {
                match order_flat(unwrapped(&x), unwrapped(&y))? {
                    Some(Ordering::Equal) => {}
                    decided => return Ok(decided),
                }
            }
            Ok(Some(list_len(a).cmp(&list_len(b))))
        }
        (a, b) if is_number(a) && is_number(b) => {
            if matches!(a, Value::Float(_)) || matches!(b, Value::Float(_)) {
                Ok(a.as_float().partial_cmp(&b.as_float()))
            } else {
                Ok(Some(a.as_int().cmp(&b.as_int())))
            }
        }
        _ => Err(Unordered),
    }
}

/// Numbers, booleans, and enum cases without a payload, which count as their position.
fn is_number(v: &Value) -> bool {
    match v {
        Value::Int(_) | Value::Float(_) | Value::Bool(_) => true,
        Value::Sum { fields, .. } => fields.is_empty(),
        _ => false,
    }
}

fn write_show(out: &mut String, value: &Value, quote: bool, depth: u32) {
    if depth > DEPTH_LIMIT {
        out.push_str("...");
        return;
    }
    match value {
        Value::Null | Value::Optional(None) => out.push_str("none"),
        Value::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
        Value::Int(value) => out.push_str(&value.to_string()),
        Value::Float(value) => push_float(out, *value),
        Value::Str(value) if quote => push_quoted(out, value),
        Value::Str(value) => out.push_str(value),
        Value::Bytes(value) => {
            out.push_str("bytes[");
            out.push_str(&value.len().to_string());
            out.push(']');
        }
        Value::Range { start, end } => {
            out.push_str(&start.to_string());
            out.push_str("..");
            out.push_str(&end.to_string());
        }
        Value::Array(values) => write_list(out, values.iter(), depth),
        Value::ArrayI64(values) => {
            out.push('[');
            for (i, value) in values.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(&value.to_string());
            }
            out.push(']');
        }
        Value::ArrayF64(values) => {
            out.push('[');
            for (i, value) in values.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                push_float(out, *value);
            }
            out.push(']');
        }
        Value::Map(fields) => write_fields(out, None, fields, depth),
        Value::Struct { label, fields, .. } => write_fields(out, label.as_deref(), fields, depth),
        Value::Sum { case, fields, .. } => {
            let case = format!("{}.{}", plain(case.name()), case.variant());
            if fields.is_empty() {
                out.push_str(&case);
            } else {
                write_fields(out, Some(&case), fields, depth);
            }
        }
        Value::Optional(Some(value)) => write_show(out, value, quote, depth + 1),
        Value::Error(message) => {
            out.push_str("error(");
            push_quoted(out, message);
            out.push(')');
        }
        Value::Duration(ns) => {
            out.push_str(&ns.to_string());
            out.push_str("ns");
        }
        Value::Chan(channel) => {
            out.push_str("chan(len=");
            out.push_str(&channel.len().to_string());
            out.push(')');
        }
        Value::Task(task) => {
            out.push_str("task(");
            out.push_str(&task.id.to_string());
            out.push(')');
        }
        Value::SharedInt(cell) => {
            out.push_str("shared(");
            out.push_str(&cell.load().to_string());
            out.push(')');
        }
        Value::Shared(cell) => {
            out.push_str("shared(");
            write_show(out, &cell.load(), true, depth + 1);
            out.push(')');
        }
        Value::ExtRef { ptr, view } => {
            out.push_str("extref(");
            out.push_str(&format!("{ptr:#x},{}", view.size));
            out.push(')');
        }
        Value::ExtSlice(slice) => {
            out.push_str("extslice[");
            out.push_str(&slice.len.to_string());
            out.push('x');
            out.push_str(&slice.view.size.to_string());
            out.push(']');
        }
        Value::Func(idx) => {
            out.push_str("fn#");
            out.push_str(&idx.to_string());
        }
        Value::Closure { fn_idx, env } => {
            out.push_str("closure#");
            out.push_str(&fn_idx.to_string());
            out.push('[');
            out.push_str(&env.len().to_string());
            out.push(']');
        }
    }
}

fn write_list<'a, I>(out: &mut String, values: I, depth: u32)
where
    I: Iterator<Item = &'a Value>,
{
    out.push('[');
    for (i, value) in values.enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        write_show(out, value, true, depth + 1);
    }
    out.push(']');
}

fn write_fields(out: &mut String, label: Option<&str>, fields: &Entries, depth: u32) {
    if let Some(label) = label.filter(|label| !label.is_empty()) {
        out.push_str(&plain(label));
    }
    out.push('{');
    let mut entries: Vec<(&str, &Value)> = fields.iter().collect();
    entries.sort_unstable_by_key(|entry| entry.0);
    for (i, (key, value)) in entries.into_iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str(key);
        out.push_str(": ");
        write_show(out, value, true, depth + 1);
    }
    out.push('}');
}

#[cfg(test)]
mod tests {
    use super::*;

    fn array(values: Vec<Value>) -> Value {
        Value::Array(values.into())
    }

    #[test]
    fn display_renders_arrays_maps_and_structs() {
        let scores = array(vec![Value::Int(10), Value::Int(20), Value::Int(30)]);
        assert_eq!(display(&scores), "[10, 20, 30]");
        let mut ports = HashMap::new();
        ports.insert("https", Value::Int(443));
        ports.insert("http", Value::Int(80));
        assert_eq!(display(&Value::Map(ports.into())), "{http: 80, https: 443}");
        let mut fields = HashMap::new();
        fields.insert("name", Value::Str("Amina".into()));
        fields.insert("id", Value::Int(7));
        let user = Value::Struct {
            label: Some("User".into()),
            fields: fields.into(),
        };
        assert_eq!(display(&user), r#"User{id: 7, name: "Amina"}"#);
        assert_eq!(debug(&Value::Str("hi".into())), r#""hi""#);
        assert_eq!(display(&Value::Str("hi".into())), "hi");
    }

    #[test]
    fn eq_is_reflexive_and_hash_follows_display() {
        let scores = array(vec![Value::Int(1), Value::Int(2)]);
        let again = array(vec![Value::Int(1), Value::Int(2)]);
        let other = array(vec![Value::Int(1), Value::Int(3)]);
        assert!(eq(&scores, &scores));
        assert!(eq(&scores, &again));
        assert!(!eq(&scores, &other));
        assert_eq!(hash_value(&scores), hash_value(&again));
        assert_ne!(hash_value(&scores), hash_value(&other));
        let text = |s: &str| Value::Str(s.into());
        let less = Ok(Some(Ordering::Less));
        assert_eq!(order(&text("a"), &text("b")), less);
        assert_eq!(order(&Value::Bool(false), &Value::Bool(true)), less);
        assert_eq!(order(&Value::Int(1), &Value::Float(1.5)), less);
        assert_eq!(order(&Value::Int(1), &Value::Float(f64::NAN)), Ok(None));
        assert_eq!(order(&text("a"), &Value::Int(1)), Err(Unordered));
        assert_eq!(order(&Value::Null, &Value::Int(1)), Err(Unordered));
        let mixed = |x: Value| array(vec![Value::Int(1), x]);
        assert_eq!(
            order(&mixed(Value::Float(2.5)), &mixed(Value::Int(3))),
            less
        );
    }

    #[test]
    fn string_plus_array_uses_display() {
        let scores = array(vec![Value::Int(1), Value::Int(2)]);
        let text = add(&Value::Str("scores ".into()), &scores);
        assert_eq!(text, Value::Str("scores [1, 2]".into()));
    }
}
