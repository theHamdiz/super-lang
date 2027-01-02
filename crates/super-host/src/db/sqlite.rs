//! SQLite: the real engine, bundled, so files are ordinary `.db` files any tool can open.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rusqlite::types::{Value as Sql, ValueRef};
use rusqlite::{Connection, ErrorCode, OpenFlags, Statement};
use super_runtime::{HostEnv, Value};

use super::{Table, lock, params};
use crate::host_sys::{arg_int, arg_str, cb, err_val};

type Conn = Arc<Mutex<Connection>>;

fn conns() -> &'static Mutex<HashMap<i64, Conn>> {
    static CONNS: OnceLock<Mutex<HashMap<i64, Conn>>> = OnceLock::new();
    CONNS.get_or_init(Default::default)
}

fn conn_of(handle: i64) -> Result<Conn, String> {
    lock(conns())
        .get(&handle)
        .cloned()
        .ok_or_else(|| "sqlite: the connection is closed".to_string())
}

fn msg(e: rusqlite::Error) -> String {
    format!("sqlite: {e}")
}

/// How long to wait for another connection's lock.
const BUSY: Duration = Duration::from_secs(5);

/// `mode`: `rwc` (create when missing), `rw` (must exist) or `ro`.
fn open(path: &str, mode: &str) -> Result<i64, String> {
    let flags = match mode {
        "" | "rwc" => OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
        "rw" => OpenFlags::SQLITE_OPEN_READ_WRITE,
        "ro" => OpenFlags::SQLITE_OPEN_READ_ONLY,
        other => return Err(format!("sqlite: open mode `{other}` is not rwc, rw or ro")),
    } | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let memory = path.is_empty() || path == ":memory:";
    let c = if memory {
        Connection::open_in_memory()
    } else {
        Connection::open_with_flags(path, flags)
    }
    .map_err(msg)?;
    c.busy_timeout(BUSY).map_err(msg)?;
    c.set_prepared_statement_cache_capacity(128);
    c.pragma_update(None, "foreign_keys", true).map_err(msg)?;
    if !memory && mode != "ro" {
        // WAL lets readers run beside a writer; NORMAL stays consistent across a crash with it.
        // SQLite does not wait for the lock when it changes the journal mode, so connections that
        // open a new file at the same moment have to try again themselves.
        let deadline = Instant::now() + BUSY;
        while let Err(e) = c.pragma_update_and_check(None, "journal_mode", "WAL", |_| Ok(())) {
            if e.sqlite_error_code() != Some(ErrorCode::DatabaseBusy) || Instant::now() > deadline {
                return Err(msg(e));
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        c.pragma_update(None, "synchronous", "NORMAL")
            .map_err(msg)?;
    }
    static NEXT: AtomicI64 = AtomicI64::new(1);
    let handle = NEXT.fetch_add(1, Ordering::Relaxed);
    lock(conns()).insert(handle, Arc::new(Mutex::new(c)));
    Ok(handle)
}

fn to_sql(v: &Value) -> Result<Sql, String> {
    Ok(match v {
        Value::Null | Value::Optional(None) => Sql::Null,
        Value::Optional(Some(v)) => to_sql(v)?,
        Value::Bool(b) => Sql::Integer(i64::from(*b)),
        Value::Int(n) => Sql::Integer(*n),
        Value::Float(f) => Sql::Real(*f),
        Value::Str(s) => Sql::Text(s.to_string()),
        Value::Bytes(b) => Sql::Blob(b.to_vec()),
        Value::Error(e) => return Err(format!("sqlite: a parameter is an error value: {e}")),
        Value::Map(_)
        | Value::Struct { .. }
        | Value::Array(_)
        | Value::ArrayI64(_)
        | Value::ArrayF64(_) => Sql::Text(crate::encode_json_value(v)),
        other => return Err(format!("sqlite: cannot bind {other:?}")),
    })
}

fn from_sql(v: ValueRef<'_>, boolean: bool) -> Value {
    match v {
        ValueRef::Null => super::NONE,
        ValueRef::Integer(n @ (0 | 1)) if boolean => Value::Bool(n == 1),
        ValueRef::Integer(n) => Value::Int(n),
        ValueRef::Real(f) => Value::Float(f),
        ValueRef::Text(t) => match std::str::from_utf8(t) {
            Ok(s) => Value::Str(s.to_string().into()),
            Err(_) => Value::from(t.to_vec()),
        },
        ValueRef::Blob(b) => Value::from(b.to_vec()),
    }
}

/// Bind an array by position (`?`, or `$2` for its second value), or a map by name (`:name`, `@name`, `$name`).
fn bind(st: &mut Statement<'_>, args: Option<&Value>) -> Result<(), String> {
    let named = match args {
        Some(Value::Map(m)) => Some(m),
        Some(Value::Struct { fields, .. }) => Some(fields),
        _ => None,
    };
    let want = st.parameter_count();
    if let Some(named) = named {
        for i in 1..=want {
            let name = st
                .parameter_name(i)
                .ok_or("sqlite: named parameters were given but the SQL uses `?`")?
                .to_string();
            let v = named
                .get(&name[1..])
                .ok_or_else(|| format!("sqlite: no value for parameter {name}"))?;
            st.raw_bind_parameter(i, to_sql(v)?).map_err(msg)?;
        }
        return Ok(());
    }
    let list = params(args);
    // To SQLite `$2` is only a name, which it counts by where it first appears.
    let places: Vec<usize> = (1..=want)
        .map(|i| {
            let number = st.parameter_name(i).and_then(|n| n.strip_prefix('$'));
            number.and_then(|n| n.parse().ok()).unwrap_or(i)
        })
        .collect();
    let want = places.iter().copied().max().unwrap_or(0);
    if list.len() != want || places.contains(&0) {
        return Err(format!(
            "sqlite: the statement takes {want} parameter(s), got {}",
            list.len()
        ));
    }
    for (i, place) in places.into_iter().enumerate() {
        st.raw_bind_parameter(i + 1, to_sql(&list[place - 1])?)
            .map_err(msg)?;
    }
    Ok(())
}

/// The names of the columns, and which of them are declared as `bool`.
fn columns_of(st: &rusqlite::Statement<'_>) -> (Vec<String>, Vec<bool>) {
    let is_boolean = |declared: &str| {
        declared.eq_ignore_ascii_case("boolean") || declared.eq_ignore_ascii_case("bool")
    };
    st.columns()
        .map(|c| (c.name().to_owned(), c.decl_type().is_some_and(is_boolean)))
        .unzip()
}

fn query(handle: i64, sql: &str, args: Option<&Value>) -> Result<Table, String> {
    let conn = conn_of(handle)?;
    let conn = lock(&conn);
    let mut st = conn.prepare_cached(sql).map_err(msg)?;
    bind(&mut st, args)?;
    let mut boolean = Vec::new();
    let mut t = Table::default();
    let before = conn.total_changes();
    let mut rows = st.raw_query();
    // The first step takes notice of tables that have changed since the statement was prepared, so
    // columns are of use after it only.
    while let Some(row) = rows.next().map_err(msg)? {
        if t.rows.is_empty() {
            (t.cols, boolean) = columns_of(row.as_ref());
        }
        let mut out = Vec::with_capacity(boolean.len());
        for (i, b) in boolean.iter().enumerate() {
            out.push(from_sql(row.get_ref(i).map_err(msg)?, *b));
        }
        t.rows.push(out);
    }
    drop(rows);
    if t.rows.is_empty() {
        t.cols = columns_of(&st).0;
    }
    // `changes` stays at what the last INSERT, UPDATE or DELETE did when this was another statement.
    if conn.total_changes() != before {
        t.affected = i64::try_from(conn.changes()).unwrap_or(i64::MAX);
    }
    Ok(t)
}

/// Copy the live database to `path` with SQLite's online backup, safe while it is in use.
fn backup(handle: i64, path: &str) -> Result<(), String> {
    let conn = conn_of(handle)?;
    let conn = lock(&conn);
    let mut dst = Connection::open(Path::new(path)).map_err(msg)?;
    let b = rusqlite::backup::Backup::new(&conn, &mut dst).map_err(msg)?;
    b.run_to_completion(256, Duration::from_millis(5), None)
        .map_err(msg)
}

fn answer(r: Result<Value, String>) -> Value {
    r.unwrap_or_else(err_val)
}

pub(super) fn register(env: &mut HostEnv) {
    env.register_fn(
        "sys_sqlite_open",
        cb(|a| answer(open(&arg_str(a, 0), &arg_str(a, 1)).map(Value::Int))),
    );
    env.register_fn(
        "sys_sqlite_close",
        cb(|a| Value::Bool(lock(conns()).remove(&arg_int(a, 0)).is_some())),
    );
    // Any number of `;`-separated statements, no parameters.
    env.register_fn(
        "sys_sqlite_exec",
        cb(|a| {
            answer(conn_of(arg_int(a, 0)).and_then(|c| {
                lock(&c)
                    .execute_batch(&arg_str(a, 1))
                    .map(|()| Value::Bool(true))
                    .map_err(msg)
            }))
        }),
    );
    env.register_fn(
        "sys_sqlite_query",
        cb(|a| answer(query(arg_int(a, 0), &arg_str(a, 1), a.get(2)).map(Table::into_maps))),
    );
    env.register_fn(
        "sys_sqlite_table",
        cb(|a| answer(query(arg_int(a, 0), &arg_str(a, 1), a.get(2)).map(Table::into_record))),
    );
    env.register_fn(
        "sys_sqlite_run",
        cb(|a| {
            answer(query(arg_int(a, 0), &arg_str(a, 1), a.get(2)).map(|t| Value::Int(t.affected)))
        }),
    );
    env.register_fn(
        "sys_sqlite_status",
        cb(|a| {
            answer(conn_of(arg_int(a, 0)).map(|c| {
                let c = lock(&c);
                Value::record([
                    ("last_id", Value::Int(c.last_insert_rowid())),
                    (
                        "changes",
                        Value::Int(i64::try_from(c.changes()).unwrap_or(i64::MAX)),
                    ),
                    ("in_tx", Value::Bool(!c.is_autocommit())),
                    (
                        "version",
                        Value::Str(rusqlite::version().to_string().into()),
                    ),
                ])
            }))
        }),
    );
    env.register_fn(
        "sys_sqlite_busy_timeout",
        cb(|a| {
            answer(conn_of(arg_int(a, 0)).and_then(|c| {
                lock(&c)
                    .busy_timeout(Duration::from_millis(arg_int(a, 1).max(0) as u64))
                    .map(|()| Value::Bool(true))
                    .map_err(msg)
            }))
        }),
    );
    env.register_fn(
        "sys_sqlite_backup",
        cb(|a| answer(backup(arg_int(a, 0), &arg_str(a, 1)).map(|()| Value::Bool(true)))),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &str) -> Value {
        Value::Str(v.into())
    }

    fn arr(v: Vec<Value>) -> Value {
        Value::Array(v.into())
    }

    fn run(h: i64, sql: &str, p: Vec<Value>) -> Table {
        query(h, sql, Some(&arr(p))).unwrap_or_else(|e| panic!("{sql}: {e}"))
    }

    fn exec(h: i64, sql: &str) {
        lock(&conn_of(h).unwrap()).execute_batch(sql).unwrap();
    }

    #[test]
    fn data_survives_closing_and_reopening_the_file() {
        let path = std::env::temp_dir().join(format!("super-sqlite-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let p = path.to_str().unwrap();
        let h = open(p, "").unwrap();
        exec(
            h,
            "CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE, ok BOOLEAN, raw BLOB, x REAL)",
        );
        let t = run(
            h,
            "INSERT INTO t (name, ok, raw, x) VALUES (?, ?, ?, ?)",
            vec![
                s("O'Hara; DROP TABLE t"),
                Value::Bool(true),
                Value::from(vec![0, 1, 0, 255]),
                Value::Float(1.5),
            ],
        );
        assert_eq!(t.affected, 1);
        lock(conns()).remove(&h);
        assert!(query(h, "SELECT 1", None).unwrap_err().contains("closed"));

        let h = open(p, "ro").unwrap();
        let t = run(h, "SELECT * FROM t WHERE name LIKE ?1", vec![s("O'%")]);
        assert_eq!(t.cols, ["id", "name", "ok", "raw", "x"]);
        assert_eq!(t.rows.len(), 1);
        assert!(matches!(&t.rows[0][1], Value::Str(n) if n == "O'Hara; DROP TABLE t"));
        assert!(matches!(t.rows[0][2], Value::Bool(true)));
        assert!(matches!(&t.rows[0][3], Value::Bytes(b) if b == &[0, 1, 0, 255]));
        assert!(
            query(h, "DELETE FROM t", None)
                .unwrap_err()
                .contains("readonly")
        );
        lock(conns()).remove(&h);
        for ext in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{p}{ext}"));
        }
    }

    #[test]
    fn a_new_file_can_be_opened_by_many_at_once() {
        for round in 0..20 {
            let path = std::env::temp_dir().join(format!(
                "super-sqlite-{}-race-{round}.db",
                std::process::id()
            ));
            let start = std::sync::Barrier::new(8);
            std::thread::scope(|s| {
                for _ in 0..8 {
                    s.spawn(|| {
                        start.wait();
                        let h = open(path.to_str().unwrap(), "rwc").unwrap();
                        conns().lock().unwrap().remove(&h);
                    });
                }
            });
            for end in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{end}", path.display()));
            }
        }
    }

    #[test]
    fn constraints_parameters_and_transactions() {
        let h = open(":memory:", "").unwrap();
        exec(
            h,
            "CREATE TABLE a (id INTEGER PRIMARY KEY); CREATE TABLE b (a INTEGER REFERENCES a(id))",
        );
        assert!(
            query(h, "INSERT INTO b VALUES (9)", None)
                .unwrap_err()
                .contains("FOREIGN KEY")
        );
        assert!(
            query(h, "SELECT ?", None)
                .unwrap_err()
                .contains("takes 1 parameter")
        );
        let named = Value::Map(HashMap::from([("n".to_string(), Value::Int(4))]).into());
        assert_eq!(
            query(h, "SELECT :n * 2 AS v", Some(&named)).unwrap().rows[0][0].as_int(),
            8
        );
        exec(h, "BEGIN; INSERT INTO a VALUES (1); ROLLBACK");
        assert_eq!(
            run(h, "SELECT count(*) FROM a", vec![]).rows[0][0].as_int(),
            0
        );
        assert!(
            query(h, "SELEC 1", None)
                .unwrap_err()
                .contains("syntax error")
        );
        lock(conns()).remove(&h);
    }

    #[test]
    fn returning_rows_and_backup() {
        let h = open("", "").unwrap();
        exec(h, "CREATE TABLE t (id INTEGER PRIMARY KEY, v)");
        let t = run(
            h,
            "INSERT INTO t (v) VALUES (?), (?) RETURNING id",
            vec![Value::Null, Value::Int(i64::MIN)],
        );
        assert_eq!((t.rows.len(), t.affected), (2, 2));
        for (sql, count) in [
            ("CREATE TABLE u (v)", 0),
            ("CREATE TABLE log (v)", 0),
            ("CREATE INDEX i ON t (v)", 0),
            ("ALTER TABLE u ADD COLUMN w DEFAULT 1", 0),
            (
                "CREATE TRIGGER g AFTER INSERT ON u BEGIN INSERT INTO log VALUES (1), (2); END",
                0,
            ),
            ("INSERT INTO u (v) VALUES (1)", 1),
            ("UPDATE u SET v = 2 WHERE v = 9", 0),
            ("SELECT * FROM u", 0),
            ("PRAGMA user_version = 3", 0),
            ("BEGIN", 0),
            ("DELETE FROM log", 2),
            ("COMMIT", 0),
            ("DROP TABLE log", 0),
        ] {
            assert_eq!(run(h, sql, vec![]).affected, count, "{sql}");
        }
        let path = std::env::temp_dir().join(format!("super-sqlite-bk-{}.db", std::process::id()));
        backup(h, path.to_str().unwrap()).unwrap();
        let b = open(path.to_str().unwrap(), "ro").unwrap();
        assert_eq!(
            run(b, "SELECT v FROM t WHERE id = 2", vec![]).rows[0][0].as_int(),
            i64::MIN
        );
        lock(conns()).remove(&b);
        let _ = std::fs::remove_file(path);
    }
}
