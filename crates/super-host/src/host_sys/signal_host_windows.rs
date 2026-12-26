//! Windows stop events for `std.sys.signal`.
//!
//! Windows has no signals for another process to send; it has console events. They are reported as
//! the signals programs already know: Ctrl-C and Ctrl-Break as SIGINT, closing the console,
//! logging off and shutting down as SIGTERM.
//!
//! `sys_signal_fd` is the handle of a UDP socket connected to itself. The event handler sends one
//! byte to it, so waiting for a stop works like waiting for any other socket.

use std::io::{self, IsTerminal};
use std::net::UdpSocket;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use super_runtime::{HostEnv, Value};

use super::{cb, err_val, net_lock, waits};

static LAST_SIGNAL: AtomicI32 = AtomicI32::new(0);

struct Notify {
    /// `(socket, its handle, requested signals)` while armed.
    armed: Mutex<Option<(Arc<UdpSocket>, i64, Vec<i32>)>>,
    changed: Condvar,
}

static NOTIFY: Notify = Notify {
    armed: Mutex::new(None),
    changed: Condvar::new(),
};

type Armed = Option<(Arc<UdpSocket>, i64, Vec<i32>)>;

fn armed() -> MutexGuard<'static, Armed> {
    NOTIFY.armed.lock().unwrap_or_else(PoisonError::into_inner)
}

unsafe extern "system" {
    fn SetConsoleCtrlHandler(
        handler: Option<unsafe extern "system" fn(u32) -> i32>,
        add: i32,
    ) -> i32;
}

/// Runs on a thread the system creates, so locks are allowed here.
unsafe extern "system" fn on_event(event: u32) -> i32 {
    const CTRL_C: u32 = 0;
    const CTRL_BREAK: u32 = 1;
    let terminal = !matches!(event, CTRL_C | CTRL_BREAK);
    let signal = if terminal { 15 } else { 2 };
    if !raise(signal, true) {
        return 0;
    }
    if terminal {
        // The process is ended as soon as this returns (and after about five seconds anyway), so
        // use that time to let the program finish.
        let mut g = armed();
        let mut left = 45;
        while g.is_some() && left > 0 {
            left -= 1;
            g = NOTIFY
                .changed
                .wait_timeout(g, Duration::from_millis(100))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
    1
}

/// Deliver `signal`. False when nobody listens (`from_system`: or did not ask for it).
fn raise(signal: i32, from_system: bool) -> bool {
    let g = armed();
    let Some((sock, _, wanted)) = g.as_ref() else {
        return false;
    };
    if from_system && !wanted.contains(&signal) {
        return false;
    }
    LAST_SIGNAL.store(signal, Ordering::SeqCst);
    let _ = sock.send(&[signal as u8]);
    NOTIFY.changed.notify_all();
    true
}

/// Same as a console event, from inside the process.
pub(super) fn inject(signal: i64) -> Result<bool, String> {
    if raise(signal as i32, false) {
        Ok(true)
    } else {
        Err("signal not armed".into())
    }
}

pub(super) fn signaled() -> bool {
    LAST_SIGNAL.load(Ordering::SeqCst) != 0
}

fn arm(signals: Vec<i32>) -> io::Result<i64> {
    let sock = UdpSocket::bind("127.0.0.1:0")?;
    // Connected to itself: datagrams from anywhere else are discarded.
    sock.connect(sock.local_addr()?)?;
    sock.set_nonblocking(true)?;
    // A process inherits from its parent whether Ctrl-C is ignored, and service managers and CI
    // runners do ignore it. This program asks for it.
    let wants_ctrl_c = signals.contains(&2);
    // SAFETY: registers a handler that lives as long as the process; adding it twice is harmless
    // because it is removed first. Without a handler the call only clears the inherited flag.
    let ok = unsafe {
        if wants_ctrl_c {
            SetConsoleCtrlHandler(None, 0);
        }
        SetConsoleCtrlHandler(Some(on_event), 0);
        SetConsoleCtrlHandler(Some(on_event), 1)
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let sock = Arc::new(sock);
    let handle = {
        let mut net = net_lock();
        let handle = net.alloc();
        net.udp.insert(handle, Arc::clone(&sock));
        handle
    };
    close();
    *armed() = Some((sock, handle, signals));
    Ok(handle)
}

fn close() -> bool {
    LAST_SIGNAL.store(0, Ordering::SeqCst);
    let old = armed().take();
    NOTIFY.changed.notify_all();
    if let Some((_, handle, _)) = &old {
        let mut net = net_lock();
        super::fd_host::forget(&net, *handle);
        net.udp.remove(handle);
    }
    old.is_some()
}

/// Wait for a signal and take its byte off the socket.
fn recv() -> Result<i64, String> {
    let mut g = armed();
    loop {
        let Some((sock, _, _)) = g.as_ref() else {
            return Err("signal not armed".into());
        };
        let mut b = [0u8];
        if let Ok(1) = sock.recv(&mut b) {
            return Ok(i64::from(b[0]));
        }
        g = NOTIFY
            .changed
            .wait_timeout(g, Duration::from_millis(250))
            .unwrap_or_else(PoisonError::into_inner)
            .0;
    }
}

pub(super) fn register(env: &mut HostEnv) {
    env.register_fn(
        "sys_signal_arm",
        cb(|args| {
            let signals: Vec<i32> = match args.first() {
                Some(Value::Array(a)) => a.iter().map(|v| v.as_int() as i32).collect(),
                Some(Value::ArrayI64(a)) => a.iter().map(|&v| v as i32).collect(),
                Some(v) => vec![v.as_int() as i32],
                None => Vec::new(),
            };
            let signals = if signals.is_empty() {
                vec![2, 15]
            } else {
                signals
            };
            match arm(signals) {
                Ok(fd) => Value::Int(fd),
                Err(e) => err_val(e.to_string()),
            }
        }),
    );
    env.register_fn(
        "sys_signal_fd",
        cb(|_| Value::Int(armed().as_ref().map_or(-1, |a| a.1))),
    );
    env.register_fn(
        "sys_signal_recv",
        waits(|_| match recv() {
            Ok(s) => Value::Int(s),
            Err(e) => err_val(e),
        }),
    );
    env.register_fn("sys_signal_signaled", cb(|_| Value::Bool(signaled())));
    env.register_fn(
        "sys_signal_last",
        cb(|_| Value::Int(i64::from(LAST_SIGNAL.load(Ordering::SeqCst)))),
    );
    env.register_fn("sys_signal_close", cb(|_| Value::Bool(close())));
    env.register_fn(
        "sys_signal_inject",
        cb(
            |args| match inject(args.first().map_or(15, Value::as_int)) {
                Ok(b) => Value::Bool(b),
                Err(e) => err_val(e),
            },
        ),
    );
    env.register_fn(
        "sys_wants_color",
        cb(|_| {
            let forced = std::env::var("FORCE_COLOR").is_ok_and(|v| !v.is_empty() && v != "0");
            let disabled = std::env::var_os("NO_COLOR").is_some();
            Value::Bool(forced || (!disabled && io::stderr().is_terminal()))
        }),
    );
    env.register_fn(
        "sys_isatty_fd",
        cb(|args| {
            let fd = args.first().map(Value::as_int).unwrap_or(2);
            Value::Bool(match fd {
                0 => io::stdin().is_terminal(),
                1 => io::stdout().is_terminal(),
                _ => io::stderr().is_terminal(),
            })
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "system" {
        fn GenerateConsoleCtrlEvent(event: u32, group: u32) -> i32;
    }

    /// One test: the notify state belongs to the process. It runs in a process with a console of
    /// its own, because Ctrl-C reaches every program on a console, `cargo` included.
    #[test]
    fn signals_are_observable_and_pollable() {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const PRIVATE: &str = "SUPER_TEST_PRIVATE_CONSOLE";
        if std::env::var_os(PRIVATE).is_none() {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["signals_are_observable_and_pollable", "--nocapture"])
                .env(PRIVATE, "1")
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            let ok = out.status.success() && text.contains("1 passed");
            assert!(ok, "{text}{}", String::from_utf8_lossy(&out.stderr));
            return;
        }
        let mut env = HostEnv::new();
        register(&mut env);
        let call = |f: &str, args: &[Value]| env.call(f, args).unwrap();
        let fd = call(
            "sys_signal_arm",
            &[Value::Array(vec![Value::Int(2), Value::Int(15)].into())],
        );
        assert!(fd.as_int() > 0, "{fd}");
        assert!(!call("sys_signal_signaled", &[]).as_bool());
        assert!(call("sys_signal_inject", &[Value::Int(15)]).as_bool());
        assert!(call("sys_signal_signaled", &[]).as_bool());
        assert_eq!(call("sys_signal_recv", &[]).as_int(), 15);
        // A real Ctrl-C event.
        // SAFETY: plain value arguments.
        assert_ne!(unsafe { GenerateConsoleCtrlEvent(0, 0) }, 0);
        assert_eq!(call("sys_signal_recv", &[]).as_int(), 2);
        assert!(call("sys_signal_close", &[]).as_bool());
        assert!(!call("sys_signal_close", &[]).as_bool());
    }
}
