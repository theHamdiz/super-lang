//! A shelf of values that tasks take from and put back, with a limit on how long a taker waits. The
//! pools written in `.sr` (`std.db.redis`) keep their idle connections on one.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, LazyLock, Mutex};
use std::time::{Duration, Instant};

use super_runtime::{HostEnv, Value};

use super::lock;
use crate::host_sys::{arg_int, cb, err_val};

#[derive(Default)]
struct Shelf {
    /// The values, last in first out, and whether the shelf is closed.
    state: Mutex<(Vec<Value>, bool)>,
    changed: Condvar,
}

impl Shelf {
    fn put(&self, v: Value) -> bool {
        let mut s = lock(&self.state);
        if s.1 {
            return false;
        }
        s.0.push(v);
        self.changed.notify_one();
        true
    }

    /// `None` waits as long as it takes.
    fn take(&self, wait: Option<Duration>) -> Result<Value, &'static str> {
        let until = wait.map(|w| Instant::now() + w);
        let mut s = lock(&self.state);
        loop {
            if s.1 {
                return Err("closed");
            }
            if let Some(v) = s.0.pop() {
                return Ok(v);
            }
            s = match until {
                None => self.changed.wait(s).unwrap_or_else(|e| e.into_inner()),
                Some(at) => {
                    let left = at.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err("busy");
                    }
                    let r = self.changed.wait_timeout(s, left);
                    r.unwrap_or_else(|e| e.into_inner()).0
                }
            };
        }
    }

    /// Wake every taker with an error and answer what was left.
    fn close(&self) -> Vec<Value> {
        let mut s = lock(&self.state);
        s.1 = true;
        self.changed.notify_all();
        std::mem::take(&mut s.0)
    }
}

#[derive(Default)]
struct Shelves {
    last: i64,
    open: HashMap<i64, Arc<Shelf>>,
}

static SHELVES: LazyLock<Mutex<Shelves>> = LazyLock::new(Mutex::default);

fn shelf(h: i64) -> Option<Arc<Shelf>> {
    lock(&SHELVES).open.get(&h).cloned()
}

pub fn register(env: &mut HostEnv) {
    // sys_shelf_new() -> handle
    env.register_fn(
        "sys_shelf_new",
        cb(|_| {
            let mut all = lock(&SHELVES);
            all.last += 1;
            let h = all.last;
            all.open.insert(h, Arc::default());
            Value::Int(h)
        }),
    );
    // sys_shelf_put(h, value) -> false when the shelf is closed.
    env.register_fn(
        "sys_shelf_put",
        cb(|a| {
            let v = a.get(1).cloned().unwrap_or(super::NONE);
            Value::Bool(shelf(arg_int(a, 0)).is_some_and(|s| s.put(v)))
        }),
    );
    // sys_shelf_take(h, ms) -> the value put last. Fails with `busy` after `ms` milliseconds
    // (negative: never) and with `closed`.
    env.register_fn(
        "sys_shelf_take",
        cb(|a| {
            let wait = u64::try_from(arg_int(a, 1)).ok().map(Duration::from_millis);
            match shelf(arg_int(a, 0)).map_or(Err("closed"), |s| s.take(wait)) {
                Ok(v) => v,
                Err(e) => err_val(e),
            }
        }),
    );
    // sys_shelf_close(h) -> the values that were still on it.
    env.register_fn(
        "sys_shelf_close",
        cb(|a| {
            let gone = lock(&SHELVES).open.remove(&arg_int(a, 0));
            Value::Array(gone.map(|s| s.close()).unwrap_or_default().into())
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn takers_wait_time_out_and_wake() {
        let s = Arc::new(Shelf::default());
        assert_eq!(s.take(Some(Duration::from_millis(10))).err(), Some("busy"));
        let taker = {
            let s = Arc::clone(&s);
            thread::spawn(move || s.take(Some(Duration::from_secs(20))).unwrap().as_int())
        };
        thread::sleep(Duration::from_millis(20));
        assert!(s.put(Value::Int(7)));
        assert_eq!(taker.join().unwrap(), 7);
        let blocked = {
            let s = Arc::clone(&s);
            thread::spawn(move || s.take(None).err())
        };
        thread::sleep(Duration::from_millis(20));
        assert!(s.close().is_empty());
        assert_eq!(blocked.join().unwrap(), Some("closed"));
        assert!(!s.put(Value::Int(1)));
    }
}
