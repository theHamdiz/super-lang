//! What a law may ask the host such that another run gets the same answers.
//!
//! Buffers in memory are as steady as any other value, but the numbers they are known by are not:
//! other runs take some, too. So a run counts its own from the start, and the host sees the real
//! ones only.

use crate::host::HostEnv;
use crate::value::Value;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The numbers in a run begin here, where no host function has any.
const FIRST: i64 = 1 << 52;

/// The buffers that a run has made.
#[derive(Default)]
pub(crate) struct Buffers {
    real: Mutex<Vec<Buffer>>,
}

#[derive(Clone, Copy)]
struct Buffer {
    number: i64,
    /// The host function that ends it.
    end: &'static str,
}

fn end_of_new(name: &str) -> Option<&'static str> {
    match name {
        "sys_rbuf_new" => Some("sys_rbuf_close"),
        "sys_sb_new" | "sys_sb_stack" => Some("sys_sb_free"),
        _ => None,
    }
}

fn is_of_buffers(name: &str) -> bool {
    end_of_new(name).is_some() || buffers_of(name) > 0
}

/// How many of its first arguments are buffers. All others are numbers of the program, which may
/// look like one.
fn buffers_of(name: &str) -> usize {
    match name {
        "sys_rbuf_new" | "sys_sb_new" | "sys_sb_stack" => 0,
        "sys_sb_cat" => 2,
        "sys_crc32_sb"
        | "sys_hmac_sha256_sig8_into_range"
        | "sys_hmac_sha256_sig8_forged_into_range" => 1,
        _ => usize::from(name.starts_with("sys_rbuf_") || name.starts_with("sys_sb_")),
    }
}

/// Asked of a handle that nobody ever has, these always give the same mistake.
fn never_has_one(name: &str, handle: i64) -> Option<bool> {
    let of_database = |kind: &str| {
        let name = name.strip_prefix(kind);
        name.is_some_and(|name| {
            matches!(
                name,
                "acquire"
                    | "close"
                    | "copy_in"
                    | "copy_out"
                    | "copy_rows"
                    | "exec"
                    | "query"
                    | "run"
                    | "status"
                    | "table"
                    | "wait_notify"
            )
        })
    };
    if ["sys_pg_", "sys_mysql_", "sys_sqlite_"]
        .into_iter()
        .any(of_database)
    {
        return Some(handle <= 0);
    }
    let of_system = matches!(
        name,
        "sys_fd_close"
            | "sys_fd_read"
            | "sys_fd_write"
            | "sys_tcp_read"
            | "sys_tcp_write"
            | "sys_tcp_shutdown"
            | "sys_epoll_ctl"
            | "sys_epoll_wait"
            | "sys_epoll_close"
            | "sys_udp_recv_from"
            | "sys_udp_send_to"
    );
    // The first three are always open.
    of_system.then_some(handle < 0)
}

/// Whether a database refuses this before it looks for a server.
fn is_refused(name: &str, args: &[Value]) -> bool {
    let schemes: &[&str] = match name {
        "sys_pg_connect" | "sys_pg_pool" => &["postgres://", "postgresql://"],
        "sys_mysql_connect" | "sys_mysql_pool" => &["mysql://", "mariadb://"],
        _ => return false,
    };
    let is_foreign = match args.first() {
        Some(Value::Str(url)) => {
            let url = url.as_str().to_ascii_lowercase();
            !schemes.iter().any(|scheme| url.starts_with(scheme))
        }
        _ => false,
    };
    let is_empty = name.ends_with("_pool") && matches!(args.get(1), Some(Value::Int(..=0)));
    is_foreign || is_empty
}

impl Buffers {
    fn all(&self) -> MutexGuard<'_, Vec<Buffer>> {
        self.real.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How many there are. The setup of a module leaves its own to every run.
    pub(crate) fn count(&self) -> usize {
        self.all().len()
    }

    /// Ends all but the first `kept`.
    pub(crate) fn end_after(&self, kept: usize, host: Option<&HostEnv>) {
        let gone = {
            let mut all = self.all();
            let kept = kept.min(all.len());
            all.split_off(kept)
        };
        for Buffer { number, end } in gone {
            _ = host.and_then(|h| h.call(end, &[Value::Int(number)]));
        }
    }

    /// Whether this call gives the same in every run. `kept` buffers are older than the run,
    /// which may find something else in them than the one before.
    pub(crate) fn is_steady(&self, name: &str, args: &[Value], kept: usize) -> bool {
        let first = match args.first() {
            Some(Value::Int(n)) => Some(*n),
            _ => None,
        };
        if is_refused(name, args) {
            return true;
        }
        if let Some(never) = first.and_then(|handle| never_has_one(name, handle)) {
            return never;
        }
        if end_of_new(name).is_some() {
            return true;
        }
        let is_old =
            |arg: &Value| matches!(arg, Value::Int(n) if (FIRST..FIRST + kept as i64).contains(n));
        is_of_buffers(name) && first.is_some() && !args.iter().take(buffers_of(name)).any(is_old)
    }

    /// Whether this makes a buffer, or is about one that is younger than the first `from`.
    pub(crate) fn is_since(&self, from: usize, name: &str, args: &[Value]) -> bool {
        let is_young = || matches!(args.first(), Some(Value::Int(n)) if *n >= FIRST + from as i64);
        end_of_new(name).is_some() || is_of_buffers(name) && is_young()
    }

    /// Whether this only asks what is in a buffer.
    pub(crate) fn only_reads(name: &str) -> bool {
        matches!(
            name,
            "sys_crc32_sb"
                | "sys_rbuf_cap"
                | "sys_rbuf_find"
                | "sys_rbuf_free"
                | "sys_rbuf_free_segments"
                | "sys_rbuf_len"
                | "sys_rbuf_peek"
                | "sys_rbuf_segments"
                | "sys_sb_len"
        )
    }

    /// Puts the real numbers into the arguments.
    pub(crate) fn enter(&self, name: &str, args: &mut [Value]) {
        for arg in args.iter_mut().take(buffers_of(name)) {
            let Value::Int(n) = arg else { continue };
            let at = n.checked_sub(FIRST).and_then(|at| usize::try_from(at).ok());
            // Someone else may have a buffer of a number that is none of this run.
            *n = at.map_or(-1, |at| self.all().get(at).map_or(-1, |b| b.number));
        }
    }

    /// Gives a new buffer its number in this run.
    pub(crate) fn leave(&self, name: &str, result: Value) -> Value {
        match (end_of_new(name), result) {
            (Some(end), Value::Int(number)) => {
                let mut all = self.all();
                all.push(Buffer { number, end });
                Value::Int(FIRST + all.len() as i64 - 1)
            }
            (_, result) => result,
        }
    }
}
