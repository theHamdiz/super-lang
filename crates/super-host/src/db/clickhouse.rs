//! ClickHouse values for `std.db.clickhouse`, which talks to the server's HTTP interface itself:
//! results (`FORMAT JSONCompact`) to values by column type, and parameters to the server's text form.

use std::fmt::Write;

use serde_json::Value as Json;
use super_runtime::{HostEnv, Value};

use super::{NONE, Table, params};
use crate::host_sys::{arg_str, cb, err_val};

/// Split `s` at the commas outside parentheses and quotes.
fn split(s: &str) -> Vec<&str> {
    let (mut depth, mut quoted, mut escaped, mut from) = (0, false, false, 0);
    let mut out = Vec::new();
    for (i, c) in s.char_indices() {
        if quoted {
            quoted = escaped || c != '\'';
            escaped = !escaped && c == '\\';
            continue;
        }
        match c {
            '\'' => quoted = true,
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                out.push(s[from..i].trim());
                from = i + 1;
            }
            _ => {}
        }
    }
    out.push(s[from..].trim());
    out
}

/// The arguments of `name(…)`.
fn inside<'a>(ty: &'a str, name: &str) -> Option<&'a str> {
    ty.strip_prefix(name)?.strip_prefix('(')?.strip_suffix(')')
}

/// Element types of a tuple, without the names of a named one.
fn tuple(args: &str) -> Vec<(Option<&str>, &str)> {
    split(args)
        .into_iter()
        .map(|e| match e.split_once(' ') {
            Some((name, ty)) if !name.contains('(') => (Some(name.trim_matches('`')), ty),
            _ => (None, e),
        })
        .collect()
}

/// `v` as a value: objects are maps, and integers beyond `i64` their digits.
pub(super) fn plain(v: Json) -> Value {
    match v {
        Json::Null => NONE,
        Json::Bool(b) => Value::Bool(b),
        Json::Number(n) => match n.as_i64() {
            Some(i) => Value::Int(i),
            None if n.is_u64() => Value::Str(n.to_string().into()),
            None => Value::Float(n.as_f64().unwrap_or(f64::NAN)),
        },
        Json::String(s) => Value::Str(s.into()),
        Json::Array(a) => Value::Array(a.into_iter().map(plain).collect::<Vec<_>>().into()),
        Json::Object(o) => Value::Map(o.into_iter().map(|(k, v)| (k, plain(v))).collect()),
    }
}

/// `v` as a value of ClickHouse type `ty`. Integers and decimals arrive quoted, so none lost digits.
fn typed(v: Json, ty: &str) -> Value {
    if v.is_null() {
        return NONE;
    }
    for wrapper in ["Nullable", "LowCardinality"] {
        if let Some(inner) = inside(ty, wrapper) {
            return typed(v, inner);
        }
    }
    if let Some(args) = inside(ty, "SimpleAggregateFunction") {
        return typed(v, split(args).get(1).copied().unwrap_or(""));
    }
    match v {
        Json::String(s) if ty.starts_with("Int") || ty.starts_with("UInt") => {
            s.parse().map_or(Value::Str(s.into()), Value::Int)
        }
        Json::String(s) if ty.starts_with("Float") => {
            s.parse().map_or(Value::Str(s.into()), Value::Float)
        }
        Json::Number(n) if ty.starts_with("Float") || ty == "BFloat16" => {
            Value::Float(n.as_f64().unwrap_or(f64::NAN))
        }
        Json::Array(a) => {
            let items: Vec<Value> = if let Some(inner) = inside(ty, "Array") {
                a.into_iter().map(|x| typed(x, inner)).collect()
            } else if let Some(args) = inside(ty, "Tuple") {
                let types = tuple(args);
                let ty = |i: usize| types.get(i).map_or("", |t| t.1);
                a.into_iter()
                    .enumerate()
                    .map(|(i, x)| typed(x, ty(i)))
                    .collect()
            } else {
                a.into_iter().map(plain).collect()
            };
            Value::Array(items.into())
        }
        Json::Object(o) => {
            let map = inside(ty, "Map").map(split);
            let named = inside(ty, "Tuple").map(tuple);
            let of = |key: &str| match (&map, &named) {
                (Some(kv), _) => kv.get(1).copied().unwrap_or(""),
                (_, Some(t)) => t.iter().find(|e| e.0 == Some(key)).map_or("", |e| e.1),
                _ => "",
            };
            Value::Map(
                o.into_iter()
                    .map(|(k, v)| {
                        let v = typed(v, of(&k));
                        (k, v)
                    })
                    .collect(),
            )
        }
        other => plain(other),
    }
}

fn decode(body: &str) -> Result<Table, String> {
    let bad = || "clickhouse: the reply is not JSONCompact".to_string();
    let mut reply: Json = serde_json::from_str(body).map_err(|e| format!("clickhouse: {e}"))?;
    let mut part = |k: &str| match reply.get_mut(k).map(Json::take) {
        Some(Json::Array(a)) => Ok(a),
        _ => Err(bad()),
    };
    let (meta, data) = (part("meta")?, part("data")?);
    let field = |c: &Json, k: &str| c[k].as_str().unwrap_or_default().to_string();
    let types: Vec<String> = meta.iter().map(|c| field(c, "type")).collect();
    let mut rows = Vec::with_capacity(data.len());
    for row in data {
        let Json::Array(cells) = row else {
            return Err(bad());
        };
        rows.push(
            cells
                .into_iter()
                .zip(&types)
                .map(|(v, t)| typed(v, t))
                .collect(),
        );
    }
    Ok(Table {
        cols: meta.iter().map(|c| field(c, "name")).collect(),
        rows,
        ..Table::default()
    })
}

fn escape(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            c => out.push(c),
        }
    }
}

/// A parameter the way the server reads `{name:Type}` values. Text is quoted inside containers.
fn encode(v: &Value, nested: bool, out: &mut String) -> Result<(), String> {
    match v {
        Value::Null | Value::Optional(None) => out.push_str(if nested { "NULL" } else { "\\N" }),
        Value::Optional(Some(v)) => encode(v, nested, out)?,
        Value::Int(i) => _ = write!(out, "{i}"),
        Value::Float(f) if f.is_nan() => out.push_str("nan"),
        Value::Float(f) if f.is_infinite() => out.push_str(if *f > 0.0 { "inf" } else { "-inf" }),
        Value::Float(f) => _ = write!(out, "{f:?}"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Str(s) if nested => {
            out.push('\'');
            escape(s, out);
            out.push('\'');
        }
        Value::Str(s) => escape(s, out),
        Value::Array(_) | Value::ArrayI64(_) | Value::ArrayF64(_) => {
            out.push('[');
            for (i, item) in params(Some(v)).iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                encode(item, true, out)?;
            }
            out.push(']');
        }
        Value::Map(m) | Value::Struct { fields: m, .. } => {
            out.push('{');
            for (i, (k, item)) in m.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push('\'');
                escape(k, out);
                out.push_str("':");
                encode(item, true, out)?;
            }
            out.push('}');
        }
        _ => return Err("clickhouse: this kind of value cannot be a parameter".into()),
    }
    Ok(())
}

fn url_params(v: &Value) -> Result<Vec<Value>, String> {
    let mut pairs: Vec<(&str, &Value)> = match v {
        Value::Map(m) => m.iter().collect(),
        Value::Struct { fields, .. } => fields.iter().collect(),
        _ => return Err("clickhouse: parameters are a map, as in {id: 7}".into()),
    };
    pairs.sort_by_key(|p| p.0);
    let mut out = Vec::with_capacity(pairs.len() * 2);
    for (name, v) in pairs {
        let mut text = String::new();
        encode(v, false, &mut text)?;
        out.extend([
            Value::Str(format!("param_{name}").into()),
            Value::Str(text.into()),
        ]);
    }
    Ok(out)
}

pub fn register(env: &mut HostEnv) {
    // sys_clickhouse_query(body) -> array of maps
    env.register_fn(
        "sys_clickhouse_query",
        cb(|a| decode(&arg_str(a, 0)).map_or_else(err_val, Table::into_maps)),
    );
    // sys_clickhouse_table(body) -> {cols, rows, …}
    env.register_fn(
        "sys_clickhouse_table",
        cb(|a| decode(&arg_str(a, 0)).map_or_else(err_val, Table::into_record)),
    );
    // sys_clickhouse_params(map) -> [name, text, …], names as the server wants them
    env.register_fn(
        "sys_clickhouse_params",
        cb(|a| match a.first().map_or(Ok(Vec::new()), url_params) {
            Ok(pairs) => Value::Array(pairs.into()),
            Err(e) => err_val(e),
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(ty: &str, json: &str) -> String {
        format!("{:?}", typed(serde_json::from_str(json).unwrap(), ty))
    }

    #[test]
    fn values_follow_the_column_type() {
        assert_eq!(one("UInt64", "\"42\""), "Int(42)");
        assert_eq!(
            one("UInt64", "\"18446744073709551615\""),
            "Str(\"18446744073709551615\")"
        );
        assert_eq!(one("LowCardinality(Nullable(Int64))", "\"-1\""), "Int(-1)");
        assert_eq!(one("String", "\"42\""), "Str(\"42\")");
        assert_eq!(one("Decimal(18, 4)", "\"1.2500\""), "Str(\"1.2500\")");
        assert_eq!(one("Float64", "2"), "Float(2.0)");
        assert_eq!(one("Float64", "\"-inf\""), "Float(-inf)");
        assert_eq!(
            one("Array(Array(Int64))", "[[\"1\"],[]]")
                .matches("Int(1)")
                .count(),
            1
        );
        assert!(one("Map(String, Array(UInt64))", "{\"k\":[\"7\"]}").contains("Int(7)"));
        assert!(
            one(
                "Tuple(a Decimal(9, 2), b Int64)",
                "{\"a\":\"1.10\",\"b\":\"7\"}"
            )
            .contains("Int(7)")
        );
        let t = one(
            "Tuple(Enum8('a, (b' = 1), Nullable(Int64))",
            "[\"a, (b\",\"7\"]",
        );
        assert!(t.contains("Int(7)"), "{t}");
    }

    #[test]
    fn replies_that_are_not_tables_are_errors() {
        for body in [
            "",
            "[]",
            "{}",
            "{\"meta\":[]}",
            "{\"meta\":[],\"data\":[1]}",
        ] {
            assert!(decode(body).is_err(), "{body}");
        }
    }

    #[test]
    fn parameters_are_escaped() {
        let text = |v: Value| {
            let mut out = String::new();
            encode(&v, false, &mut out).unwrap();
            out
        };
        assert_eq!(text(Value::Str("it's\t\\".into())), "it\\'s\\t\\\\");
        let list = vec![Value::Str("a','b".into()), NONE, Value::Int(1)];
        assert_eq!(text(Value::Array(list.into())), "['a\\',\\'b',NULL,1]");
        assert_eq!(text(NONE), "\\N");
        let map = Value::Map([("b", Value::Int(1)), ("a", NONE)].into());
        let pairs: Vec<String> = url_params(&map)
            .unwrap()
            .iter()
            .map(Value::as_str)
            .collect();
        assert_eq!(pairs, ["param_a", "\\N", "param_b", "1"]);
        assert!(url_params(&Value::Int(1)).is_err());
    }
}
