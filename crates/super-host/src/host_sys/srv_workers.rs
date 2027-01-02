//! Several server processes on one address (`ServeConfig.workers`).
//!
//! The first process becomes a supervisor: it starts the same program again, once per worker, and
//! never serves itself. Workers are separate processes, so they share no memory; what one handler
//! stores, the other workers do not see.
//!
//! Sharing the address: on Linux and FreeBSD every worker binds its own `SO_REUSEPORT` socket and
//! the system spreads new connections over them. Elsewhere, and for a single worker, the
//! supervisor's listener is passed on.
//!
//! Each worker's standard input is a pipe from the supervisor. Its end means "stop": the
//! supervisor closes it for a graceful stop, and the system closes it if the supervisor dies.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::TcpListener;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, Once, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use super_runtime::{HostEnv, Value};

use super::{arg_int, arg_str, cb, err_val, net_lock, signal_host, srv, waits};

pub(super) const INDEX: &str = "SUPER_HTTP_WORKER";
/// One line per shared address: `requested TAB bound TAB how`, where `how` is `reuse`, a
/// descriptor number, or `stdin`.
pub(super) const SOCKETS: &str = "SUPER_HTTP_SOCKETS";
/// Set to `inherit` to pass the listener on where `SO_REUSEPORT` would be used.
const SHARE: &str = "SUPER_HTTP_SHARE";

/// Set where several workers accept from one listener.
const TURNS: &str = "SUPER_HTTP_TURNS";

const POLL: Duration = Duration::from_millis(100);
const FIRST_DELAY: Duration = Duration::from_millis(100);
const MAX_DELAY: Duration = Duration::from_secs(5);
/// A worker that lived this long started properly.
const HEALTHY: Duration = Duration::from_secs(2);
const FAILED_STARTS: usize = 5;
/// Exit status of a worker whose program failed after its server was open.
const FAILED_WHILE_SERVING: i32 = 75;

/// Is this a worker whose listener other workers accept from too?
pub(super) fn takes_turns() -> bool {
    std::env::var_os(TURNS).is_some()
}

/// Lets one process at a time accept from a shared listener.
///
/// Only Windows needs it. There, `accept` first asks whether a client waits and then waits for one,
/// also on a socket that must not block. When another process takes the client in between, it
/// sleeps until the next one comes, and meanwhile nobody serves its other connections.
#[cfg(not(windows))]
pub(super) enum Gate {}

#[cfg(not(windows))]
impl Gate {
    pub(super) fn of(_shared: &std::net::SocketAddr) -> io::Result<Option<Self>> {
        Ok(None)
    }

    pub(super) fn enter(&self) -> Option<()> {
        match *self {}
    }
}

#[cfg(windows)]
pub(super) use gate::Gate;

#[cfg(windows)]
mod gate {
    use std::ffi::c_void;
    use std::io;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};

    /// How long another process may take to accept a client.
    const PATIENCE_MS: u32 = 10;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateMutexW(security: *const c_void, owned: i32, name: *const u16) -> RawHandle;
        fn WaitForSingleObject(handle: RawHandle, ms: u32) -> u32;
        fn ReleaseMutex(handle: RawHandle) -> i32;
    }

    /// A mutex that the system releases when its owner ends.
    pub struct Gate(OwnedHandle);

    pub struct Inside<'a>(&'a Gate);

    impl Gate {
        /// The same one in every process that serves `shared`.
        pub fn of(shared: &std::net::SocketAddr) -> io::Result<Option<Self>> {
            let name = format!("Local\\super-http-accept-{shared}\0");
            let name: Vec<u16> = name.encode_utf16().collect();
            // SAFETY: `name` ends with a zero, and no security attributes are given.
            let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: the handle is new and owned by nobody else.
            Ok(Some(Self(unsafe { OwnedHandle::from_raw_handle(handle) })))
        }

        /// `None` when another process stays inside for too long.
        pub fn enter(&self) -> Option<Inside<'_>> {
            const TAKEN: u32 = 0;
            const LEFT_BY_A_DEAD_OWNER: u32 = 0x80;
            // SAFETY: the handle is open as long as `self`.
            let got = unsafe { WaitForSingleObject(self.0.as_raw_handle(), PATIENCE_MS) };
            matches!(got, TAKEN | LEFT_BY_A_DEAD_OWNER).then(|| Inside(self))
        }
    }

    impl Drop for Inside<'_> {
        fn drop(&mut self) {
            // SAFETY: this thread took the mutex and has not released it.
            unsafe { ReleaseMutex(self.0.0.as_raw_handle()) };
        }
    }
}

/// Is this a worker whose listener stays open in the supervisor when it ends?
pub(super) fn has_inherited() -> bool {
    std::env::var(SOCKETS)
        .is_ok_and(|v| !v.is_empty() && !v.lines().any(|l| l.ends_with("\treuse")))
}

/// Tell the supervisor, if there is one, that this worker had started properly before it failed.
/// The reason has been printed.
pub(super) fn end_after_failure() {
    if index().is_some() {
        std::process::exit(FAILED_WHILE_SERVING);
    }
}

fn reuse_port() -> bool {
    cfg!(any(target_os = "linux", target_os = "freebsd"))
        && std::env::var(SHARE).map_or(true, |v| v != "inherit")
}

struct Shared {
    socket: socket2::Socket,
    line: String,
}

/// Claim `addr` for the workers, which also reports a bad or busy address before any starts.
fn claim(addr: &str, workers: usize) -> Result<Shared, String> {
    // The listener of a single worker stays open here, so that clients wait while it restarts.
    let reuse = workers > 1 && reuse_port();
    let socket = srv::bind(addr, reuse, !reuse)?;
    let bound = socket
        .local_addr()
        .ok()
        .and_then(|a| a.as_socket())
        .ok_or_else(|| format!("bind {addr}: no local address"))?;
    let how = if reuse {
        "reuse".to_string()
    } else {
        pass_on(&socket).map_err(|e| format!("share {addr}: {e}"))?
    };
    Ok(Shared {
        socket,
        line: format!("{addr}\t{bound}\t{how}"),
    })
}

/// Let children inherit the listener.
#[cfg(unix)]
fn pass_on(socket: &socket2::Socket) -> io::Result<String> {
    use std::os::fd::AsRawFd;
    socket.set_cloexec(false)?;
    Ok(socket.as_raw_fd().to_string())
}

/// Windows sockets are not inherited reliably; each worker gets a duplicate through its pipe.
#[cfg(windows)]
fn pass_on(_socket: &socket2::Socket) -> io::Result<String> {
    Ok("stdin".into())
}

struct Worker {
    child: Child,
    stdin: Option<ChildStdin>,
    started: Instant,
}

fn start(index: usize, count: usize, sockets: &[Shared]) -> io::Result<Worker> {
    let mut args = std::env::args_os();
    let program = std::env::current_exe().or_else(|e| args.next().map(Into::into).ok_or(e))?;
    let lines: Vec<&str> = sockets.iter().map(|s| s.line.as_str()).collect();
    let mut command = Command::new(program);
    if count > 1 && !lines.iter().any(|line| line.ends_with("\treuse")) {
        command.env(TURNS, "1");
    }
    let mut child = command
        .args(std::env::args_os().skip(1))
        .env(INDEX, index.to_string())
        .env(SOCKETS, lines.join("\n"))
        .stdin(Stdio::piped())
        .spawn()?;
    let mut stdin = child.stdin.take();
    if let Some(pipe) = stdin.as_mut() {
        for s in sockets.iter().filter(|s| s.line.ends_with("\tstdin")) {
            let sent = duplicate_for(&s.socket, child.id()).and_then(|info| pipe.write_all(&info));
            if let Err(e) = sent {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        }
    }
    Ok(Worker {
        child,
        stdin,
        started: Instant::now(),
    })
}

/// Run `count` workers until a stop signal. Crashed workers are started again, waiting a little
/// longer each time they fail quickly.
pub fn supervise(count: usize, addrs: &[String], drain: Duration) -> Result<(), String> {
    let sockets = addrs
        .iter()
        .map(|a| claim(a, count))
        .collect::<Result<Vec<_>, _>>()?;
    enum Slot {
        Running(Worker),
        Waiting(Instant),
    }
    let mut slots: Vec<(Slot, Duration)> = (0..count)
        .map(|_| (Slot::Waiting(Instant::now()), FIRST_DELAY))
        .collect();
    let mut proven = false;
    let mut failures = 0;
    let mut problem = None;
    while !signal_host::signaled() && problem.is_none() {
        for (i, (slot, delay)) in slots.iter_mut().enumerate() {
            let why = match slot {
                Slot::Waiting(at) if Instant::now() < *at => continue,
                Slot::Waiting(_) => match start(i, count, &sockets) {
                    Ok(w) => {
                        *slot = Slot::Running(w);
                        continue;
                    }
                    Err(e) => format!("did not start: {e}"),
                },
                Slot::Running(w) => match w.child.try_wait() {
                    Ok(None) => {
                        if w.started.elapsed() > HEALTHY {
                            proven = true;
                            *delay = FIRST_DELAY;
                        }
                        continue;
                    }
                    Ok(Some(status)) if status.code() == Some(FAILED_WHILE_SERVING) => {
                        proven = true;
                        "failed".to_string()
                    }
                    Ok(Some(status)) => format!("ended: {status}"),
                    Err(e) => format!("lost: {e}"),
                },
            };
            // A stop signal that reached the whole process group ends workers too.
            if signal_host::signaled() {
                break;
            }
            failures += 1;
            if !proven && failures >= FAILED_STARTS * count {
                problem = Some(format!(
                    "http: workers keep failing at start; the last one {why}"
                ));
                break;
            }
            eprintln!(
                "http: worker {i} {why}; starting another in {} ms",
                delay.as_millis()
            );
            *slot = Slot::Waiting(Instant::now() + *delay);
            *delay = (*delay * 2).min(MAX_DELAY);
        }
        thread::sleep(POLL);
    }
    let mut running: Vec<Worker> = slots
        .into_iter()
        .filter_map(|(s, _)| match s {
            Slot::Running(w) => Some(w),
            Slot::Waiting(_) => None,
        })
        .collect();
    // The port must not stay open here once the workers have closed it.
    drop(sockets);
    for w in &mut running {
        w.stdin = None;
    }
    let give_up = Instant::now() + drain + HEALTHY;
    for w in &mut running {
        while matches!(w.child.try_wait(), Ok(None)) {
            if Instant::now() >= give_up {
                let _ = w.child.kill();
                let _ = w.child.wait();
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
    problem.map_or(Ok(()), Err)
}

/// Index of this process among the workers, or `None` when it is not one.
fn index() -> Option<i64> {
    std::env::var(INDEX).ok()?.parse().ok()
}

/// The listener for `addr` in a worker process.
fn listener(addr: &str, drain: Duration) -> Result<TcpListener, String> {
    let sockets = inherited(drain)?;
    let mut sockets = sockets.lock().unwrap_or_else(PoisonError::into_inner);
    // Handed over for good, so that closing the server releases the port.
    sockets.remove(addr).ok_or_else(|| {
        format!("http: worker asked for `{addr}`, which the supervisor does not share (any more)")
    })
}

type Listeners = Arc<Mutex<HashMap<String, TcpListener>>>;

/// Adopt the shared sockets once and start watching for the end of the supervisor.
fn inherited(drain: Duration) -> Result<Listeners, String> {
    static ONCE: Once = Once::new();
    static RESULT: Mutex<Option<Result<Listeners, String>>> = Mutex::new(None);
    ONCE.call_once(|| {
        let adopted = adopt().map(|m| Arc::new(Mutex::new(m)));
        *RESULT.lock().unwrap_or_else(PoisonError::into_inner) = Some(adopted);
        thread::spawn(move || {
            let mut rest = [0u8; 64];
            while matches!(io::stdin().read(&mut rest), Ok(n) if n > 0) {}
            // Stop like on SIGTERM; the server may still be starting.
            while signal_host::inject(15).is_err() {
                thread::sleep(Duration::from_millis(50));
            }
            thread::sleep(drain + HEALTHY);
            std::process::exit(1);
        });
    });
    let result = RESULT.lock().unwrap_or_else(PoisonError::into_inner);
    result
        .clone()
        .unwrap_or_else(|| Err("http: worker setup failed".into()))
}

fn adopt() -> Result<HashMap<String, TcpListener>, String> {
    let mut all = HashMap::new();
    for line in std::env::var(SOCKETS).unwrap_or_default().lines() {
        let mut parts = line.split('\t');
        let (Some(addr), Some(bound), Some(how)) = (parts.next(), parts.next(), parts.next())
        else {
            return Err("http: malformed worker environment".into());
        };
        let l = match how {
            "reuse" => srv::bind(bound, true, true)?.into(),
            how => take_over(how, bound).map_err(|e| format!("share {addr}: {e}"))?,
        };
        all.insert(addr.to_string(), l);
    }
    Ok(all)
}

#[cfg(unix)]
fn take_over(how: &str, bound: &str) -> io::Result<TcpListener> {
    use std::os::fd::{FromRawFd, OwnedFd};
    let fd: i32 = how.parse().map_err(io::Error::other)?;
    // SAFETY: the supervisor passed this open descriptor to us, and `adopt` runs once.
    let socket = socket2::Socket::from(unsafe { OwnedFd::from_raw_fd(fd) });
    // A wrong number must not go unnoticed.
    let at = socket.local_addr().ok().and_then(|a| a.as_socket());
    if at.is_none_or(|a| a.to_string() != bound) {
        std::mem::forget(socket);
        return Err(io::Error::other(format!(
            "the inherited descriptor is not bound to {bound}"
        )));
    }
    socket.set_cloexec(true)?;
    Ok(socket.into())
}

#[cfg(unix)]
fn duplicate_for(_socket: &socket2::Socket, _pid: u32) -> io::Result<Vec<u8>> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(windows)]
mod winsock {
    use std::io;
    use std::os::windows::io::{AsRawSocket, FromRawSocket, OwnedSocket, RawSocket};

    /// `WSAPROTOCOL_INFOW` (628 bytes), only passed through.
    #[repr(C)]
    pub struct Info([u32; 157]);

    pub const INFO_BYTES: usize = std::mem::size_of::<Info>();

    #[link(name = "ws2_32")]
    unsafe extern "system" {
        fn WSADuplicateSocketW(s: RawSocket, pid: u32, info: *mut Info) -> i32;
        fn WSASocketW(
            af: i32,
            ty: i32,
            proto: i32,
            info: *mut Info,
            g: u32,
            flags: u32,
        ) -> RawSocket;
    }

    pub fn export(socket: &impl AsRawSocket, pid: u32) -> io::Result<Vec<u8>> {
        let mut info = Info([0; 157]);
        // SAFETY: `info` has the size and alignment of WSAPROTOCOL_INFOW.
        if unsafe { WSADuplicateSocketW(socket.as_raw_socket(), pid, &mut info) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(info.0.iter().flat_map(|w| w.to_ne_bytes()).collect())
    }

    pub fn import(bytes: &[u8; INFO_BYTES]) -> io::Result<OwnedSocket> {
        const FROM_PROTOCOL_INFO: i32 = -1;
        const WSA_FLAG_OVERLAPPED: u32 = 1;
        const WSA_FLAG_NO_HANDLE_INHERIT: u32 = 0x80;
        let mut info = Info([0; 157]);
        for (w, b) in info.0.iter_mut().zip(bytes.as_chunks::<4>().0) {
            *w = u32::from_ne_bytes(*b);
        }
        let any = FROM_PROTOCOL_INFO;
        // SAFETY: `info` was produced for this process by WSADuplicateSocketW; the socket
        // returned is new and owned by nobody else.
        unsafe {
            let flags = WSA_FLAG_OVERLAPPED | WSA_FLAG_NO_HANDLE_INHERIT;
            let s = WSASocketW(any, any, any, &mut info, 0, flags);
            if s == RawSocket::MAX {
                return Err(io::Error::last_os_error());
            }
            Ok(OwnedSocket::from_raw_socket(s))
        }
    }
}

#[cfg(windows)]
fn duplicate_for(socket: &socket2::Socket, pid: u32) -> io::Result<Vec<u8>> {
    winsock::export(socket, pid)
}

#[cfg(windows)]
fn take_over(_how: &str, _bound: &str) -> io::Result<TcpListener> {
    // Winsock has to be running before a socket can be imported; any bind starts it.
    drop(std::net::UdpSocket::bind("127.0.0.1:0")?);
    let mut info = [0u8; winsock::INFO_BYTES];
    io::stdin().read_exact(&mut info)?;
    Ok(winsock::import(&info)?.into())
}

pub(super) fn register(env: &mut HostEnv) {
    // sys_srv_worker() -> index of this worker process, or -1.
    env.register_fn("sys_srv_worker", cb(|_| Value::Int(index().unwrap_or(-1))));
    // sys_srv_supervise(count, addrs, drain_ms): run workers until a stop signal. 0 = one per CPU.
    env.register_fn(
        "sys_srv_supervise",
        waits(|args| {
            let count = match arg_int(args, 0) {
                n if n > 0 => n as usize,
                _ => thread::available_parallelism().map_or(1, usize::from),
            };
            let addrs: Vec<String> = match args.get(1) {
                Some(Value::Array(a)) => a.iter().map(Value::as_str).collect(),
                _ => vec![arg_str(args, 1).to_string()],
            };
            let drain = Duration::from_millis(arg_int(args, 2).max(0) as u64);
            match supervise(count, &addrs, drain) {
                Ok(()) => Value::Bool(true),
                Err(e) => err_val(e),
            }
        }),
    );
    // sys_srv_worker_listen(addr, drain_ms) -> listener fd shared with the other workers.
    env.register_fn(
        "sys_srv_worker_listen",
        cb(|args| {
            let drain = Duration::from_millis(arg_int(args, 1).max(0) as u64);
            match listener(&arg_str(args, 0), drain) {
                Ok(l) => {
                    let mut net = net_lock();
                    let fd = net.alloc();
                    net.tcp_listen.insert(fd, Arc::new(l));
                    Value::Int(fd)
                }
                Err(e) => err_val(e),
            }
        }),
    );
    // sys_srv_check_tls(cert_path, key_path, client_ca_path): true, or why the files do not work.
    env.register_fn(
        "sys_srv_check_tls",
        cb(|args| {
            let files = srv::TlsFiles {
                cert: arg_str(args, 0).to_string(),
                key: arg_str(args, 1).to_string(),
                client_ca: arg_str(args, 2).to_string(),
            };
            match files.load() {
                Ok(_) => Value::Bool(true),
                Err(e) => err_val(e),
            }
        }),
    );
}
