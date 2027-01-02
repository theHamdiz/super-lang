//! Request and connection scopes as the VM sees them.
//!
//! In native programs `sys_req_*` and `sys_conn_*` open and empty data stacks: `mmap` arenas with
//! a cursor that goes back at the end (`c_emit/runtime.c`). VM values own their memory and go
//! when their last holder lets go, so here a scope only knows whether it is open: a server is
//! written once and runs on both.

use crate::value::Value;
use std::cell::RefCell;
use std::collections::HashMap;

/// What entering a scope answers when one is already open.
const NESTED: i64 = -1;

#[derive(Default)]
struct Scope {
    open: bool,
    entered: i64,
    left: i64,
}

impl Scope {
    fn enter(&mut self) -> i64 {
        self.entered += 1;
        if self.open {
            return NESTED;
        }
        self.open = true;
        0
    }

    fn leave(&mut self, mark: i64) {
        if mark != NESTED && self.open {
            self.open = false;
            self.left += 1;
        }
    }
}

thread_local! {
    static REQUEST: RefCell<Scope> = RefCell::default();
    static CONNECTION: RefCell<Scope> = RefCell::default();
}

pub fn req_enter() -> i64 {
    REQUEST.with_borrow_mut(Scope::enter)
}

pub fn req_leave(mark: i64) {
    REQUEST.with_borrow_mut(|s| s.leave(mark));
}

pub fn conn_enter() -> i64 {
    CONNECTION.with_borrow_mut(Scope::enter)
}

pub fn conn_leave(mark: i64) {
    CONNECTION.with_borrow_mut(|s| s.leave(mark));
}

/// The fields that native programs report. The VM has no arena to measure.
pub fn req_stats() -> Value {
    stats(&["arena_bytes", "promoted_objs", "stay_objs"], &[])
}

pub fn conn_stats() -> Value {
    let (entered, left) = CONNECTION.with_borrow(|s| (s.entered, s.left));
    stats(
        &["arena_bytes", "reclaimed_bytes"],
        &[("enter_count", entered), ("leave_count", left)],
    )
}

fn stats(zero: &[&str], counted: &[(&str, i64)]) -> Value {
    let zero = zero.iter().map(|name| (*name, 0));
    let all = zero.chain(counted.iter().copied());
    let fields: HashMap<String, Value> = all.map(|(k, n)| (k.into(), Value::Int(n))).collect();
    Value::Map(fields.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_outer_scope_closes() {
        let mut scope = Scope::default();
        let outer = scope.enter();
        let inner = scope.enter();
        assert_eq!((outer, inner), (0, NESTED));
        scope.leave(inner);
        assert!(scope.open);
        scope.leave(outer);
        assert!(!scope.open);
        assert_eq!((scope.entered, scope.left), (2, 1));
    }
}
