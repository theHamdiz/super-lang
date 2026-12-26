//! Database kernels behind `std.db`.
//!
//! These talk to real databases: SQLite is the bundled C library (through `rusqlite`), and the
//! others are clients for the servers' own wire protocols.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use super_runtime::{HostEnv, Value};

use crate::host_sys::{arg_str, cb, err_val};

mod clickhouse;
pub mod mysql;
pub mod pg;
mod pool;
mod shelf;
pub mod sqlite;
mod wire;

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// SQL NULL as `.sr` code sees it: equal to the literal `none`, which `Value::Null` is not.
pub(crate) const NONE: Value = Value::Optional(None);

/// The words of an SQL text, inside comments and strings too.
fn words(sql: &str) -> impl Iterator<Item = &str> {
    sql.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .filter(|w| !w.is_empty())
}

/// The first word of a statement, after any comments.
fn first_word(sql: &str) -> &str {
    let mut rest = sql;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '(' || c == ';');
        let end = if rest.starts_with("--") || rest.starts_with('#') {
            rest.find('\n')
        } else if rest.starts_with("/*") {
            rest.find("*/").map(|i| i + 2)
        } else {
            return words(rest).next().unwrap_or("");
        };
        rest = end.map_or("", |i| &rest[i..]);
    }
}

/// A result set in column order.
#[derive(Debug, Default)]
pub struct Table {
    pub cols: Vec<String>,
    pub rows: Vec<Vec<Value>>,
    /// Rows changed by the statement.
    pub affected: i64,
    /// The last `AUTO_INCREMENT` value generated (MySQL); 0 when there is none.
    pub last_id: i64,
}

pub(crate) fn record(fields: Vec<(&str, Value)>) -> Value {
    Value::Struct {
        name: None,
        label: None,
        fields: fields
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    }
}

impl Table {
    /// One map per row, keyed by column name.
    fn into_maps(self) -> Value {
        let cols = self.cols;
        Value::Array(
            self.rows
                .into_iter()
                .map(|row| {
                    Value::Map(
                        cols.iter()
                            .cloned()
                            .zip(row)
                            .collect::<HashMap<_, _>>()
                            .into(),
                    )
                })
                .collect::<Vec<_>>()
                .into(),
        )
    }

    /// `{cols, rows, affected, last_id}` with positional rows: keeps column order and duplicate names.
    fn into_record(self) -> Value {
        record(vec![
            (
                "cols",
                Value::Array(
                    self.cols
                        .into_iter()
                        .map(Value::from)
                        .collect::<Vec<_>>()
                        .into(),
                ),
            ),
            (
                "rows",
                Value::Array(
                    self.rows
                        .into_iter()
                        .map(|r| Value::Array(r.into()))
                        .collect::<Vec<_>>()
                        .into(),
                ),
            ),
            ("affected", Value::Int(self.affected)),
            ("last_id", Value::Int(self.last_id)),
        ])
    }
}

/// Positional parameters from a Super array of any storage kind.
pub(crate) fn params(v: Option<&Value>) -> Vec<Value> {
    match v {
        Some(Value::Array(a)) => a.to_vec(),
        Some(Value::ArrayI64(a)) => a.iter().copied().map(Value::Int).collect(),
        Some(Value::ArrayF64(a)) => a.iter().copied().map(Value::Float).collect(),
        None | Some(Value::Null | Value::Optional(None)) => Vec::new(),
        Some(one) => vec![one.clone()],
    }
}

pub fn register(env: &mut HostEnv) {
    // sys_text_or_bytes(b) -> text when `b` is UTF-8, else `b`: what a string column or a Redis
    // reply is to `.sr` code.
    env.register_fn(
        "sys_text_or_bytes",
        cb(|a| match a.first() {
            Some(Value::Bytes(b)) => text_or_bytes(b.clone()),
            Some(v) => v.clone(),
            None => NONE,
        }),
    );
    // sys_db_url(url, schemes) -> {scheme, user, password, host, port, db, params}, decoded. `schemes`
    // is a comma-separated list; `port` is 0 when the url has none.
    env.register_fn(
        "sys_db_url",
        cb(|a| parse_url(&arg_str(a, 0), &arg_str(a, 1)).unwrap_or_else(err_val)),
    );
    // sys_json_value(text) -> the value: objects are maps, integers beyond `i64` their digits.
    env.register_fn(
        "sys_json_value",
        cb(|a| match serde_json::from_str(&arg_str(a, 0)) {
            Ok(v) => clickhouse::plain(v),
            Err(e) => err_val(format!("json: {e}")),
        }),
    );
    sqlite::register(env);
    pg::register(env);
    mysql::register(env);
    shelf::register(env);
    clickhouse::register(env);
}

fn parse_url(url: &str, schemes: &str) -> Result<Value, String> {
    let u = wire::Url::parse(url, &schemes.split(',').collect::<Vec<_>>(), 0)?;
    let scheme = url.split_once("://").map_or("", |p| p.0);
    let params = u.params.into_iter().map(|(k, v)| (k, Value::Str(v.into())));
    Ok(record(vec![
        ("scheme", Value::Str(scheme.into())),
        ("user", Value::Str(u.user.into())),
        ("password", Value::Str(u.password.into())),
        ("host", Value::Str(u.host.into())),
        ("port", Value::Int(u.port.into())),
        ("db", Value::Str(u.db.into())),
        ("params", Value::Map(params.collect())),
    ]))
}

fn text_or_bytes(b: Vec<u8>) -> Value {
    String::from_utf8(b).map_or_else(|e| Value::Bytes(e.into_bytes()), Value::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_word_comes_after_comments() {
        assert_eq!(first_word(" (select 1)"), "select");
        assert_eq!(first_word("-- a\n# b\n/* set */ use x"), "use");
        assert_eq!(first_word("/* open"), "");
        assert_eq!(words("a.b_c('d')").collect::<Vec<_>>(), ["a", "b_c", "d"]);
    }

    #[test]
    fn bytes_become_text_only_when_nothing_is_lost() {
        assert!(matches!(text_or_bytes("é\0".into()), Value::Str(s) if s == "é\0"));
        assert!(matches!(text_or_bytes(vec![0xc3]), Value::Bytes(b) if b == [0xc3]));
    }
}
