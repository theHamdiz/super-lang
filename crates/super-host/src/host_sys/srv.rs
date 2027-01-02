//! Event-driven HTTP connection kernel (`sys_srv_*`).
//!
//! One thread owns readiness for every connection: it accepts, runs TLS, reads until a whole
//! request is buffered, flushes responses and enforces the deadlines. The Super server loop asks
//! for the next complete request with [`Kernel::next`], so a connection that is idle, slow or not
//! reading never holds up another one. Parsing, routing and handlers stay in `std.net.http`.
//!
//! Bounds: a connection buffers at most one request plus what one read delivers behind it, and
//! one response. It is offered to the server again only once that response has left, so a client
//! that never reads cannot make memory grow.
//!
//! Lock order: a connection, then any one of `slots`, `ready`, `timers`, `resume`.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Shutdown, TcpListener, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mio::net::TcpStream;
use mio::{Events, Interest, Poll, Registry, Token, Waker};
use rustls::ServerConnection;
use super_runtime::fields::Fields;
use super_runtime::{HostEnv, Value};

use super::srv_frame::{self as frame, Chunks, Framing, Scan};
use super::{Stream, add_stream, arg_int, cb, err_val, pal, tls, waits};

const WAKE: Token = Token(0);
const STOP: Token = Token(1);
const LISTENERS: usize = 2;
const CONNS: usize = 16;

const READ_CHUNK: usize = 64 * 1024;
/// Bytes read from one connection before the others get a turn.
const READ_TURN: usize = 256 * 1024;
const ACCEPT_TURN: usize = 64;
/// Clients that may wait to be accepted; systems cap this (Linux: net.core.somaxconn).
const BACKLOG: i32 = 4096;
/// A transfer must move this much (or finish) per timeout window.
const MIN_PROGRESS: usize = 64 * 1024;
/// Buffers larger than this are given back when a connection goes idle.
const KEEP_CAPACITY: usize = 64 * 1024;
/// After an error reply, unread input is discarded for this long so the reply is not lost to a
/// connection reset.
const LINGER: Duration = Duration::from_secs(2);
const LINGER_BYTES: usize = 32 * 1024 * 1024;
/// Connections above the limit that may be told "503" at any one time; the rest are just closed.
const REFUSALS: usize = 128;
/// While stopping, how long a new connection may take to send its first request.
const DRAIN_IDLE: Duration = Duration::from_millis(500);
const ACCEPT_RETRY: Duration = Duration::from_millis(100);
/// How long a worker that has work leaves new clients to the others.
const TURN: Duration = Duration::from_millis(1);
/// The most that this grows to, for a worker that is stuck in one request or has no room.
const LONGEST_TURN: Duration = Duration::from_millis(100);
/// How often, in the time that clients are left to others, a worker looks whether any still wait.
const LOOKS: u32 = 8;
/// The shortest time between two of them.
const SHORTEST_STEP: Duration = Duration::from_millis(1);
/// How long a program that failed may take to answer the clients it still has.
const LAST_WORDS: Duration = Duration::from_secs(1);
const TLS_RELOAD_CHECK: Duration = Duration::from_secs(1);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What [`Kernel::next`] found.
#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    /// A connection with a complete request (or one the server has to refuse).
    Request(i64),
    Timeout,
    /// The stop descriptor fired. Reported once; answer with [`Kernel::stop`].
    StopRequested,
    /// Stopped, and every connection is finished.
    Finished,
}

/// PEM files behind an HTTPS listener. They are read again whenever they change.
#[derive(Debug, Clone, Default)]
pub struct TlsFiles {
    pub cert: String,
    pub key: String,
    /// CA that client certificates must chain to; empty = no client certificates.
    pub client_ca: String,
}

type Stamp = Vec<Option<(SystemTime, u64)>>;

impl TlsFiles {
    fn stamp(&self) -> Stamp {
        [&self.cert, &self.key, &self.client_ca]
            .iter()
            .map(|p| {
                let m = std::fs::metadata(p).ok()?;
                Some((m.modified().ok()?, m.len()))
            })
            .collect()
    }

    pub fn load(&self) -> Result<Arc<rustls::ServerConfig>, String> {
        let read = |what: &str, path: &str| {
            std::fs::read_to_string(path).map_err(|e| format!("tls: {what} file `{path}`: {e}"))
        };
        let ca = if self.client_ca.is_empty() {
            String::new()
        } else {
            read("client CA", &self.client_ca)?
        };
        let (cert, key) = (
            read("certificate", &self.cert)?,
            read("private key", &self.key)?,
        );
        tls::server_config(&cert, &key, "http/1.1", &ca)
            .map_err(|e| format!("{e} (certificate `{}`, key `{}`)", self.cert, self.key))
    }
}

#[derive(Debug, Clone)]
pub struct Options {
    pub max_connections: usize,
    pub max_header: usize,
    pub max_body: usize,
    /// Bytes buffered over all connections before large bodies are refused.
    pub max_buffered: usize,
    pub max_requests: usize,
    pub read_timeout: Duration,
    pub write_timeout: Duration,
    pub idle_timeout: Duration,
    /// A complete request that waited longer than this for the server is answered 503.
    pub queue_timeout: Duration,
    /// Pollable descriptor of a `Notify`, or negative.
    pub stop_fd: i64,
    pub tls: Option<TlsFiles>,
    /// Other processes accept from the same listener: while this one has work, a new client is
    /// left to them for so long, and longer if the work takes long or there is no room here.
    pub turn: Option<Duration>,
    /// The listener outlives this process, so after a crash its successor serves the clients that
    /// wait there.
    pub leaves_clients: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            max_connections: 10_000,
            max_header: 1 << 16,
            max_body: 10 << 20,
            max_buffered: 512 << 20,
            max_requests: 1000,
            read_timeout: Duration::from_secs(30),
            write_timeout: Duration::from_secs(30),
            idle_timeout: Duration::from_secs(60),
            queue_timeout: Duration::from_secs(10),
            stop_fd: -1,
            tls: None,
            turn: None,
            leaves_clients: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Handshake,
    /// Waiting for the first byte of a request.
    Idle,
    Head,
    Body,
    /// Complete; queued for the server.
    Ready,
    /// The server is working on it.
    Busy,
    /// A response is on its way out.
    Flush,
    /// Answered with an error: discard input until the peer is done.
    Linger,
    Closed,
}

struct Conn {
    id: i64,
    tag: i64,
    sock: Option<TcpStream>,
    tls: Option<Box<ServerConnection>>,
    peer: String,
    phase: Phase,
    input: Vec<u8>,
    /// Start of the next look for the end of the head.
    scanned: usize,
    /// End of the current message; `None` while incomplete or when it must be refused.
    end: Option<usize>,
    chunks: Option<Chunks>,
    output: Vec<u8>,
    written: usize,
    /// Socket input may be waiting (readiness is reported once per arrival).
    readable: bool,
    /// The peer has announced the end of its input.
    closing: bool,
    eof: bool,
    /// Something has come through the TLS session.
    begun: bool,
    close_after: bool,
    served: usize,
    /// Counted against `max_connections` (a refused connection is not).
    counted: bool,
    deadline: Option<Instant>,
    timer_at: Option<Instant>,
    /// Bytes moved since the current read or write deadline was set.
    moved: usize,
    discarded: usize,
    /// This connection's share of `Shared::buffered`.
    accounted: usize,
}

impl Conn {
    /// Hand `bytes` to the socket; answers how many were taken before it would block.
    fn write_some(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let Some(sock) = self.sock.as_mut() else {
            return Err(ErrorKind::NotConnected.into());
        };
        let mut done = 0;
        loop {
            if let Some(tls) = self.tls.as_mut() {
                while tls.wants_write() {
                    match tls.write_tls(sock) {
                        Ok(0) => return Err(ErrorKind::WriteZero.into()),
                        Ok(n) => self.moved += n,
                        Err(e) if e.kind() == ErrorKind::Interrupted => {}
                        Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(done),
                        Err(e) => return Err(e),
                    }
                }
            }
            if done == bytes.len() {
                return Ok(done);
            }
            let r = match self.tls.as_mut() {
                Some(tls) => tls.writer().write(&bytes[done..]),
                None => sock.write(&bytes[done..]),
            };
            match r {
                Ok(0) => return Err(ErrorKind::WriteZero.into()),
                Ok(n) => {
                    done += n;
                    self.moved += n;
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(done),
                Err(e) => return Err(e),
            }
        }
    }

    /// Push queued output. True once nothing is left, ciphertext included.
    fn flush(&mut self) -> io::Result<bool> {
        let output = std::mem::take(&mut self.output);
        let r = self.write_some(&output[self.written..]);
        self.output = output;
        self.written += r?;
        let drained = self.written == self.output.len();
        if drained {
            self.output.clear();
            self.written = 0;
        }
        Ok(drained && !self.tls.as_ref().is_some_and(|t| t.wants_write()))
    }

    fn queue(&mut self, bytes: &[u8]) -> io::Result<()> {
        let sent = if self.output.is_empty() {
            self.write_some(bytes)?
        } else {
            0
        };
        self.output.extend_from_slice(&bytes[sent..]);
        Ok(())
    }

    /// One socket read into `input`. `Ok(None)` when nothing is waiting, `Ok(Some(0))` at the end.
    fn fill(&mut self, scratch: &mut [u8]) -> io::Result<Option<usize>> {
        let Some(sock) = self.sock.as_mut() else {
            return Err(ErrorKind::NotConnected.into());
        };
        let got = loop {
            match sock.read(scratch) {
                Ok(n) => break n,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(None),
                Err(e) => return Err(e),
            }
        };
        let Some(tls) = self.tls.as_mut() else {
            self.input.extend_from_slice(&scratch[..got]);
            return Ok(Some(got));
        };
        // A TLS record starts with 0x16; this is a request line. Later chunks may begin anywhere.
        if !self.begun && got > 0 && scratch[0].is_ascii_uppercase() {
            return Err(ErrorKind::Unsupported.into());
        }
        self.begun = true;
        let mut raw = &scratch[..got];
        while !raw.is_empty() {
            tls.read_tls(&mut raw)?;
            let state = match tls.process_new_packets() {
                Ok(s) => s,
                Err(e) => {
                    // Tell the peer why (alert) before giving up.
                    let _ = tls.write_tls(sock);
                    return Err(io::Error::new(ErrorKind::InvalidData, e));
                }
            };
            let at = self.input.len();
            self.input.resize(at + state.plaintext_bytes_to_read(), 0);
            tls.reader().read_exact(&mut self.input[at..])?;
            if state.peer_has_closed() {
                self.eof = true;
            }
        }
        Ok(Some(got))
    }

    fn unsent(&self) -> usize {
        self.output.len() - self.written
    }
}

struct Slot {
    generation: u32,
    conn: Option<Arc<Mutex<Conn>>>,
}

#[derive(Default)]
struct Slots {
    all: Vec<Slot>,
    free: Vec<usize>,
}

#[derive(Default)]
struct Ready {
    /// Complete requests, and since when they wait.
    queue: VecDeque<(i64, Instant)>,
    /// When the server took the request it is working on.
    working: Option<Instant>,
    /// The event thread leaves clients to other processes for now, because this one has work.
    holds_back: bool,
    stop: bool,
    finished: bool,
    failed: Option<String>,
}

#[derive(Default)]
struct Stats {
    accepted: AtomicU64,
    refused: AtomicU64,
    requests: AtomicU64,
    /// Requests refused because they had waited too long.
    shed: AtomicU64,
    timeouts: AtomicU64,
    tls_failures: AtomicU64,
    tls_reloads: AtomicU64,
    /// Times the event thread woke up; stays flat on an idle server.
    wakeups: AtomicU64,
}

/// `(deadline, connection)`, earliest first.
type Timers = BTreeSet<(Instant, i64)>;

struct Shared {
    opts: Options,
    start: Instant,
    registry: Registry,
    waker: Waker,
    slots: Mutex<Slots>,
    ready: Mutex<Ready>,
    ready_cv: Condvar,
    timers: Mutex<Timers>,
    /// When the event thread wakes by itself, in microseconds after `start`.
    wakes_at: AtomicU64,
    /// Connections whose socket may hold input nobody has been told about.
    resume: Mutex<Vec<i64>>,
    /// A stop was requested; responses from now on end their connections.
    stopping: AtomicBool,
    draining: AtomicBool,
    drain_until: Mutex<Option<Instant>>,
    freed: AtomicBool,
    /// The program has failed; clients not accepted yet are left to its successor.
    failing: AtomicBool,
    /// The port has been released.
    deaf: AtomicBool,
    open: AtomicUsize,
    refusing: AtomicUsize,
    buffered: AtomicUsize,
    tls: Mutex<Option<Arc<rustls::ServerConfig>>>,
    tls_error: Mutex<String>,
    stats: Stats,
}

fn unavailable(why: &str) -> Vec<u8> {
    plain_reply("503 Service Unavailable", "Retry-After: 1\r\n", why)
}

fn split_id(id: i64) -> Option<(usize, u32)> {
    let index = usize::try_from(id & 0xffff_ffff).ok()?.checked_sub(1)?;
    Some((index, u32::try_from(id >> 32).ok()?))
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn plain_reply(status: &str, extra: &str, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nDate: {}\r\n\
         {extra}Connection: close\r\n\r\n{body}",
        body.len(),
        frame::http_date(unix_now()),
    )
    .into_bytes()
}

impl Shared {
    fn conn(&self, id: i64) -> Option<Arc<Mutex<Conn>>> {
        let (index, generation) = split_id(id)?;
        let slots = lock(&self.slots);
        let slot = slots.all.get(index)?;
        if slot.generation != generation {
            return None;
        }
        slot.conn.clone()
    }

    fn conn_at(&self, index: usize) -> Option<Arc<Mutex<Conn>>> {
        lock(&self.slots).all.get(index)?.conn.clone()
    }

    fn live(&self) -> Vec<Arc<Mutex<Conn>>> {
        lock(&self.slots)
            .all
            .iter()
            .filter_map(|s| s.conn.clone())
            .collect()
    }

    /// Set (or clear) the deadline of `conn`. A timer is only added when no earlier one is
    /// pending, so keep-alive traffic does not touch the set.
    fn arm(&self, conn: &mut Conn, after: Option<Duration>) {
        conn.moved = 0;
        conn.deadline = after.map(|d| Instant::now() + d);
        let Some(at) = conn.deadline else { return };
        if conn.timer_at.is_some_and(|t| t <= at) {
            return;
        }
        let later = conn.timer_at.replace(at);
        let mut timers = lock(&self.timers);
        if let Some(later) = later {
            timers.remove(&(later, conn.id));
        }
        timers.insert((at, conn.id));
        let wakes_at = self.wakes_at.load(Ordering::SeqCst);
        drop(timers);
        if self.micros(at) < wakes_at {
            let _ = self.waker.wake();
        }
    }

    fn micros(&self, at: Instant) -> u64 {
        at.saturating_duration_since(self.start).as_micros() as u64
    }

    fn account(&self, conn: &mut Conn) {
        let now = conn.input.len() + conn.unsent();
        if now >= conn.accounted {
            self.buffered
                .fetch_add(now - conn.accounted, Ordering::Relaxed);
        } else {
            self.buffered
                .fetch_sub(conn.accounted - now, Ordering::Relaxed);
        }
        conn.accounted = now;
    }

    /// Forget `conn` and close its socket.
    fn remove(&self, conn: &mut Conn) -> Option<TcpStream> {
        if conn.phase == Phase::Closed {
            return None;
        }
        conn.phase = Phase::Closed;
        conn.input = Vec::new();
        conn.output = Vec::new();
        conn.written = 0;
        self.account(conn);
        if let Some(at) = conn.timer_at.take() {
            lock(&self.timers).remove(&(at, conn.id));
        }
        let mut sock = conn.sock.take();
        if let Some(s) = sock.as_mut() {
            let _ = self.registry.deregister(s);
        }
        if let Some((index, _)) = split_id(conn.id) {
            let mut slots = lock(&self.slots);
            let slot = &mut slots.all[index];
            slot.conn = None;
            slot.generation = slot.generation.wrapping_add(1) & 0x7fff_ffff;
            slots.free.push(index);
        }
        let count = if conn.counted {
            &self.open
        } else {
            &self.refusing
        };
        count.fetch_sub(1, Ordering::SeqCst);
        if self.draining.load(Ordering::SeqCst) {
            // The event thread decides when the last connection is gone.
            let _ = self.waker.wake();
        }
        sock
    }

    fn close(&self, conn: &mut Conn) {
        if conn.phase == Phase::Closed {
            return;
        }
        let mut polite = false;
        if let Some(tls) = conn.tls.as_mut()
            && !tls.is_handshaking()
        {
            tls.send_close_notify();
            polite = true;
        }
        if polite {
            let _ = conn.flush();
        }
        drop(self.remove(conn));
    }

    /// Finish the sending side, then read and drop what the peer still sends for a moment. Closing
    /// with unread input would reset the connection and could destroy the reply in flight.
    fn linger(&self, conn: &mut Conn) {
        if let Some(tls) = conn.tls.as_mut() {
            tls.send_close_notify();
        }
        let _ = conn.flush();
        if let Some(s) = conn.sock.as_ref() {
            let _ = s.shutdown(Shutdown::Write);
        }
        conn.phase = Phase::Linger;
        conn.input = Vec::new();
        conn.discarded = 0;
        self.arm(conn, Some(LINGER));
        self.resume_later(conn);
    }

    /// Ask the event thread to read `conn` again: its input may have been announced already.
    fn resume_later(&self, conn: &Conn) {
        if conn.readable {
            lock(&self.resume).push(conn.id);
            let _ = self.waker.wake();
        }
    }

    /// Queue a reply produced by the kernel itself and close afterwards.
    fn refuse(&self, conn: &mut Conn, reply: &[u8]) {
        conn.end = None;
        conn.close_after = true;
        self.respond(conn, reply);
    }

    /// Refuse a request that waited too long. The connection stays open where that is certain to be
    /// understood, because connecting again costs more than the refusal.
    fn shed(&self, conn: &mut Conn) {
        let stay = conn.end.is_some()
            && conn.served + 1 < self.opts.max_requests
            && !conn.eof
            && !self.stopping.load(Ordering::SeqCst)
            && frame::plainly_persistent(&conn.input);
        if !stay {
            self.refuse(conn, &unavailable("server is overloaded"));
            return self.account(conn);
        }
        conn.served += 1;
        conn.close_after = false;
        let date = frame::http_date(unix_now());
        let reply = format!(
            "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nDate: {date}\r\n\
             Retry-After: 1\r\n\r\n"
        );
        self.respond(conn, reply.as_bytes());
        self.account(conn);
    }

    fn respond(&self, conn: &mut Conn, bytes: &[u8]) {
        conn.phase = Phase::Flush;
        conn.moved = 0;
        if conn.queue(bytes).is_err() {
            return drop(self.remove(conn));
        }
        self.after_write(conn);
    }

    /// Continue once the response has (or has not yet) left.
    fn after_write(&self, conn: &mut Conn) {
        match conn.flush() {
            Err(_) => return drop(self.remove(conn)),
            Ok(false) => {
                self.account(conn);
                if conn.deadline.is_none() || conn.moved >= MIN_PROGRESS {
                    self.arm(conn, Some(self.opts.write_timeout));
                }
                return;
            }
            Ok(true) => {}
        }
        let refused = conn.end.is_none();
        let end = conn.end.take().unwrap_or(0);
        conn.input.drain(..end.min(conn.input.len()));
        conn.scanned = 0;
        conn.chunks = None;
        if conn.close_after {
            if conn.eof {
                self.close(conn);
            } else if refused || !conn.input.is_empty() || conn.readable {
                self.linger(conn);
            } else {
                self.close(conn);
            }
            return;
        }
        if conn.output.capacity() > KEEP_CAPACITY {
            conn.output = Vec::new();
        }
        if conn.input.capacity() > KEEP_CAPACITY && conn.input.len() < KEEP_CAPACITY / 2 {
            conn.input.shrink_to(KEEP_CAPACITY);
        }
        self.begin_request(conn);
        if conn.phase != Phase::Closed && conn.phase != Phase::Ready {
            self.resume_later(conn);
        }
    }

    /// Look at what is buffered as the start of a new request.
    fn begin_request(&self, conn: &mut Conn) {
        conn.phase = Phase::Idle;
        conn.scanned = 0;
        self.advance(conn);
        let partial = matches!(conn.phase, Phase::Head | Phase::Body);
        if conn.eof && (partial || conn.phase == Phase::Idle) {
            return self.close(conn);
        }
        if conn.phase == Phase::Idle {
            if conn.served > 0 && self.draining.load(Ordering::SeqCst) {
                return self.close(conn);
            }
            let wait = self.idle_wait(conn);
            self.arm(conn, Some(wait));
        }
    }

    /// How long `conn` may take to begin a request.
    fn idle_wait(&self, conn: &Conn) -> Duration {
        if self.draining.load(Ordering::SeqCst) {
            DRAIN_IDLE
        } else if conn.served == 0 {
            self.opts.read_timeout
        } else {
            self.opts.idle_timeout
        }
    }

    /// Move the request in `input` forward as far as the buffered bytes allow.
    fn advance(&self, conn: &mut Conn) {
        if conn.phase == Phase::Idle {
            // Blank lines before a request line are ignored (RFC 9112 section 2.2).
            while conn.input.starts_with(b"\r\n") {
                conn.input.drain(..2);
            }
            if !conn.input.is_empty() && conn.input != b"\r" {
                conn.phase = Phase::Head;
                conn.scanned = 0;
                self.arm(conn, Some(self.opts.read_timeout));
            }
        }
        if conn.phase == Phase::Head {
            let Some(at) = frame::find(&conn.input, b"\r\n\r\n", conn.scanned) else {
                conn.scanned = conn.input.len().saturating_sub(3);
                if conn.input.len() > self.opts.max_header {
                    self.offer(conn, None);
                }
                return;
            };
            if at > self.opts.max_header {
                return self.offer(conn, None);
            }
            let head = frame::read_head(&conn.input[..at]);
            let start = at + 4;
            conn.scanned = start;
            match head.framing {
                Framing::Reject => return self.offer(conn, None),
                Framing::Length(n) if n > self.opts.max_body => return self.offer(conn, None),
                Framing::Length(n) => {
                    conn.chunks = None;
                    conn.scanned = start + n;
                }
                Framing::Chunked => conn.chunks = Some(Chunks::new(start)),
            }
            conn.phase = Phase::Body;
            let waiting = conn.chunks.is_some() || conn.input.len() < conn.scanned;
            if head.expects_continue
                && waiting
                && conn.input.len() == start
                && conn.queue(b"HTTP/1.1 100 Continue\r\n\r\n").is_err()
            {
                return drop(self.remove(conn));
            }
            if waiting {
                self.arm(conn, Some(self.opts.read_timeout));
            }
        }
        if conn.phase == Phase::Body {
            match conn.chunks.as_mut() {
                None if conn.input.len() >= conn.scanned => {
                    let end = conn.scanned;
                    self.offer(conn, Some(end));
                }
                None => {}
                Some(chunks) => match chunks.advance(&conn.input, self.opts.max_body, None) {
                    Scan::Done(end) => self.offer(conn, Some(end)),
                    Scan::Bad(_) => self.offer(conn, None),
                    // Framing overhead counts too, or one-byte chunks would buffer without limit.
                    Scan::More if conn.input.len() > self.wire_limit() => self.offer(conn, None),
                    Scan::More => {}
                },
            }
        }
        if conn.phase == Phase::Body && conn.moved >= MIN_PROGRESS {
            self.arm(conn, Some(self.opts.read_timeout));
        }
    }

    fn wire_limit(&self) -> usize {
        self.opts.max_header + self.opts.max_body.saturating_mul(2) + READ_CHUNK
    }

    /// Hand `conn` to the server. `end` is `None` when the message has to be refused.
    fn offer(&self, conn: &mut Conn, end: Option<usize>) {
        conn.end = end;
        conn.phase = Phase::Ready;
        conn.deadline = None;
        match conn.flush() {
            Ok(true) => self.enqueue(conn),
            // An interim reply is still queued; `drive` enqueues once it has left.
            Ok(false) => self.arm(conn, Some(self.opts.write_timeout)),
            Err(_) => drop(self.remove(conn)),
        }
    }

    fn enqueue(&self, conn: &Conn) {
        lock(&self.ready).queue.push_back((conn.id, Instant::now()));
        self.ready_cv.notify_one();
    }

    /// Run `conn` as far as it goes without blocking.
    fn drive(&self, conn: &mut Conn, scratch: &mut [u8]) {
        match conn.phase {
            Phase::Closed | Phase::Busy => return,
            Phase::Flush => self.after_write(conn),
            Phase::Ready => {
                // Only waiting for an interim reply to leave (see `offer`).
                if conn.deadline.is_some() {
                    let end = conn.end;
                    self.offer(conn, end);
                }
                return;
            }
            _ => {
                if (conn.unsent() > 0 || conn.tls.as_ref().is_some_and(|t| t.wants_write()))
                    && conn.flush().is_err()
                {
                    return drop(self.remove(conn));
                }
            }
        }
        let mut turn = 0;
        while conn.readable
            && matches!(
                conn.phase,
                Phase::Handshake | Phase::Idle | Phase::Head | Phase::Body | Phase::Linger
            )
        {
            if turn >= READ_TURN {
                lock(&self.resume).push(conn.id);
                break;
            }
            match conn.fill(scratch) {
                Ok(None) => conn.readable = false,
                Ok(Some(0)) => {
                    conn.readable = false;
                    conn.eof = true;
                }
                Ok(Some(n)) => {
                    // epoll announces every arrival, so a short read has emptied the socket. Other
                    // systems need the read that would block before they report again.
                    if cfg!(target_os = "linux") && n < scratch.len() && !conn.closing {
                        conn.readable = false;
                    }
                    turn += n;
                    conn.moved += n;
                }
                Err(e) => {
                    if conn.phase == Phase::Handshake {
                        self.stats.tls_failures.fetch_add(1, Ordering::Relaxed);
                    }
                    if e.kind() == ErrorKind::Unsupported && conn.tls.take().is_some() {
                        let r = plain_reply("400 Bad Request", "", "this port speaks HTTPS");
                        return self.refuse(conn, &r);
                    }
                    return drop(self.remove(conn));
                }
            }
            self.received(conn);
        }
        self.account(conn);
    }

    /// React to new input or the end of it.
    fn received(&self, conn: &mut Conn) {
        match conn.phase {
            Phase::Linger => {
                conn.discarded += conn.input.len();
                conn.input.clear();
                if conn.eof || conn.discarded > LINGER_BYTES {
                    self.close(conn);
                }
                return;
            }
            Phase::Handshake => {
                if conn.flush().is_err() {
                    return drop(self.remove(conn));
                }
                if conn.tls.as_ref().is_some_and(|t| t.is_handshaking()) {
                    if conn.eof {
                        self.stats.tls_failures.fetch_add(1, Ordering::Relaxed);
                        self.close(conn);
                    }
                    return;
                }
                return self.begin_request(conn);
            }
            _ => {}
        }
        self.advance(conn);
        if matches!(conn.phase, Phase::Idle | Phase::Head | Phase::Body) {
            if conn.eof {
                // Half a request is not a request.
                self.close(conn);
            } else if conn.phase == Phase::Body && conn.input.len() > READ_CHUNK {
                self.account(conn);
                if self.buffered.load(Ordering::Relaxed) > self.opts.max_buffered {
                    self.stats.refused.fetch_add(1, Ordering::Relaxed);
                    let r = unavailable("server is out of request buffer space");
                    self.refuse(conn, &r);
                }
            }
        }
    }

    /// The deadline of `conn` has passed.
    fn expire(&self, conn: &mut Conn) {
        conn.deadline = None;
        if !matches!(conn.phase, Phase::Idle | Phase::Linger) {
            self.stats.timeouts.fetch_add(1, Ordering::Relaxed);
        }
        match conn.phase {
            Phase::Head | Phase::Body => {
                let r = plain_reply("408 Request Timeout", "", "request timeout");
                self.refuse(conn, &r);
            }
            Phase::Idle => self.close(conn),
            // Not reading, not shaking hands, or not leaving: nothing useful can be said.
            _ => drop(self.remove(conn)),
        }
    }

    fn insert(&self, mut sock: TcpStream, peer: String, tag: i64, tls: bool, counted: bool) {
        let session = if tls {
            let config = lock(&self.tls).clone();
            match config.map(ServerConnection::new) {
                Some(Ok(c)) => Some(Box::new(c)),
                _ => return,
            }
        } else {
            None
        };
        let _ = sock.set_nodelay(true);
        let mut slots = lock(&self.slots);
        let index = slots.free.pop().unwrap_or_else(|| {
            slots.all.push(Slot {
                generation: 0,
                conn: None,
            });
            slots.all.len() - 1
        });
        let interest = Interest::READABLE | Interest::WRITABLE;
        if self
            .registry
            .register(&mut sock, Token(CONNS + index), interest)
            .is_err()
        {
            slots.free.push(index);
            return;
        }
        let id = (i64::from(slots.all[index].generation) << 32) | (index as i64 + 1);
        let conn = Arc::new(Mutex::new(Conn {
            id,
            tag,
            sock: Some(sock),
            phase: if tls { Phase::Handshake } else { Phase::Idle },
            tls: session,
            peer,
            input: Vec::new(),
            scanned: 0,
            end: None,
            chunks: None,
            output: Vec::new(),
            written: 0,
            readable: false,
            closing: false,
            eof: false,
            begun: false,
            close_after: false,
            served: 0,
            counted,
            deadline: None,
            timer_at: None,
            moved: 0,
            discarded: 0,
            accounted: 0,
        }));
        slots.all[index].conn = Some(Arc::clone(&conn));
        drop(slots);
        let count = if counted { &self.open } else { &self.refusing };
        count.fetch_add(1, Ordering::SeqCst);
        let mut conn = lock(&conn);
        self.arm(&mut conn, Some(self.opts.read_timeout));
        if !counted {
            self.refuse(&mut conn, &unavailable("too many connections"));
        }
    }

    fn finish(&self, failed: Option<String>) {
        let mut ready = lock(&self.ready);
        ready.finished = true;
        ready.failed = ready.failed.take().or(failed);
        drop(ready);
        self.ready_cv.notify_all();
    }
}

struct Listener {
    sock: mio::net::TcpListener,
    tls: bool,
    tag: i64,
    /// Connections may be waiting that were announced already.
    pending: bool,
    /// Held while accepting, where processes that share a listener must not do so at once.
    gate: Option<super::srv_workers::Gate>,
}

impl Listener {
    /// Does any client wait to be accepted? Where that cannot be found out, one may.
    fn has_clients(&self) -> bool {
        #[cfg(unix)]
        let raw = i64::from(std::os::fd::AsRawFd::as_raw_fd(&self.sock));
        #[cfg(windows)]
        let raw = std::os::windows::io::AsRawSocket::as_raw_socket(&self.sock) as i64;
        let ready = pal::Poller::new().and_then(|poller| {
            poller.ctl(pal::CTL_ADD, raw, pal::READ, 0)?;
            poller.wait(1, 0)
        });
        ready.map_or(true, |ready| !ready.is_empty())
    }
}

/// New clients are left to other processes for a while. Whether one of them has been waiting all
/// that time cannot be asked, only whether any waits now. So this looks several times: when none
/// waits, the others keep up, and the time starts again with the next client. The looks count, not
/// the clock, which also goes on while the whole machine stands still.
struct Hold {
    looks_left: u128,
    /// Time between two looks.
    step: Duration,
    look_at: Instant,
}

impl Hold {
    fn new(time: Duration) -> Self {
        let step = (time / LOOKS).max(SHORTEST_STEP);
        Self {
            looks_left: (time.as_micros() / step.as_micros()).max(1),
            step,
            look_at: Instant::now() + step,
        }
    }
}

/// State only the event thread touches.
struct EventLoop {
    poll: Poll,
    shared: Arc<Shared>,
    listeners: Vec<Listener>,
    accept_retry: Option<Instant>,
    hold: Option<Hold>,
    tls_check: Option<(Instant, Stamp)>,
    _stop: StopWatch,
}

impl EventLoop {
    fn run(mut self) {
        /// Unblocks the server loop if this thread ever unwinds.
        struct Unwound(Arc<Shared>);
        impl Drop for Unwound {
            fn drop(&mut self) {
                let why = std::thread::panicking()
                    .then(|| "http: the connection thread failed".to_string());
                self.0.finish(why);
            }
        }
        let shared = Arc::clone(&self.shared);
        let _guard = Unwound(Arc::clone(&shared));
        let mut events = Events::with_capacity(1024);
        let mut scratch = vec![0u8; READ_CHUNK];
        let mut resumed = Vec::new();
        loop {
            let timeout = self.timeout();
            if let Err(e) = self.poll.poll(&mut events, timeout)
                && e.kind() != ErrorKind::Interrupted
            {
                return shared.finish(Some(format!("http: poll: {e}")));
            }
            // Awake: deadlines set from here on are seen by the next `timeout`.
            shared.wakes_at.store(0, Ordering::SeqCst);
            shared.stats.wakeups.fetch_add(1, Ordering::Relaxed);
            for ev in &events {
                match ev.token() {
                    WAKE => {}
                    STOP => {
                        shared.stopping.store(true, Ordering::SeqCst);
                        lock(&shared.ready).stop = true;
                        shared.ready_cv.notify_all();
                    }
                    Token(t) if t < CONNS => {
                        if let Some(l) = self.listeners.get_mut(t - LISTENERS) {
                            l.pending = true;
                        }
                    }
                    Token(t) => {
                        if let Some(conn) = shared.conn_at(t - CONNS) {
                            let mut conn = lock(&conn);
                            conn.closing |= ev.is_read_closed();
                            conn.readable |= ev.is_readable() || conn.closing || ev.is_error();
                            shared.drive(&mut conn, &mut scratch);
                        }
                    }
                }
            }
            self.accept();
            std::mem::swap(&mut resumed, &mut lock(&shared.resume));
            for id in resumed.drain(..) {
                if let Some(conn) = shared.conn(id) {
                    shared.drive(&mut lock(&conn), &mut scratch);
                }
            }
            self.expire();
            self.reload_tls();
            if shared.freed.load(Ordering::SeqCst) || self.drained() {
                for conn in shared.live() {
                    shared.close(&mut lock(&conn));
                }
                return;
            }
        }
    }

    /// Time until something has to happen without an event.
    fn timeout(&self) -> Option<Duration> {
        let s = &self.shared;
        let now = Instant::now();
        let held = self.accept_retry.or(self.hold.as_ref().map(|h| h.look_at));
        if self.listeners.iter().any(|l| l.pending) && held.is_none() {
            return Some(Duration::ZERO);
        }
        let mut at = held;
        let mut sooner = |t: Option<Instant>| {
            if let Some(t) = t {
                at = Some(at.map_or(t, |a| a.min(t)));
            }
        };
        sooner(self.tls_check.as_ref().map(|c| c.0));
        sooner(*lock(&s.drain_until));
        let timers = lock(&s.timers);
        sooner(timers.first().map(|t| t.0));
        // Published under the lock, so `arm` on another thread knows whether to wake us.
        s.wakes_at
            .store(at.map_or(u64::MAX, |a| s.micros(a)), Ordering::SeqCst);
        drop(timers);
        if !lock(&s.resume).is_empty() {
            return Some(Duration::ZERO);
        }
        at.map(|a| a.saturating_duration_since(now))
    }

    /// How many clients to accept now. The system tells every process that shares a listener of
    /// a new client, and the first one gets it, which should not be one that is busy.
    fn turn(&mut self) -> usize {
        let s = &self.shared;
        let turn = s.opts.turn.filter(|_| {
            !s.draining.load(Ordering::SeqCst) && self.listeners.iter().any(|l| l.pending)
        });
        let Some(turn) = turn else {
            self.hold = None;
            return ACCEPT_TURN;
        };
        let waiting = {
            let mut ready = lock(&s.ready);
            let since = ready.queue.front().map(|(_, at)| *at);
            let busy = [since, ready.working].into_iter().flatten();
            // Work that is done in no time does not count.
            let busy = busy.min().map(|at| at.elapsed()).filter(|t| *t > TURN);
            ready.holds_back = busy.is_some();
            match busy {
                // Who has been at it for long will not be done soon.
                Some(time) => Some((ready.queue.len(), (time / 8).min(LONGEST_TURN))),
                // Here it would only be told that there is no room.
                None if s.open.load(Ordering::SeqCst) >= s.opts.max_connections => {
                    Some((ACCEPT_TURN * 2, LONGEST_TURN))
                }
                None => None,
            }
        };
        let Some((waiting, longer)) = waiting else {
            self.hold = None;
            return ACCEPT_TURN;
        };
        let hold = self.hold.get_or_insert_with(|| Hold::new(turn.max(longer)));
        if Instant::now() < hold.look_at {
            return 0;
        }
        for l in self.listeners.iter_mut().filter(|l| l.pending) {
            if !l.has_clients() {
                // The system announces the next one only if it is asked to.
                let token = Token(LISTENERS + l.tag as usize);
                let asked = s
                    .registry
                    .reregister(&mut l.sock, token, Interest::READABLE);
                l.pending = asked.is_err();
            }
        }
        if !self.listeners.iter().any(|l| l.pending) {
            self.hold = None;
            return 0;
        }
        hold.looks_left -= 1;
        hold.look_at = Instant::now() + hold.step;
        if hold.looks_left > 0 {
            return 0;
        }
        // Nobody else took them. The more wait here, the more of them must be told so soon.
        self.hold = None;
        (1 + waiting / 2).min(ACCEPT_TURN)
    }

    /// Has this process failed, with another one to come that gets the same listener?
    fn leaves_clients(&self) -> bool {
        self.shared.opts.leaves_clients && self.shared.failing.load(Ordering::SeqCst)
    }

    fn accept(&mut self) {
        let s = Arc::clone(&self.shared);
        if self.leaves_clients() {
            for l in &mut self.listeners {
                l.pending = false;
            }
            // Nothing is left to come back for.
            (self.hold, self.accept_retry) = (None, None);
            return;
        }
        if self.accept_retry.is_some_and(|t| Instant::now() < t) {
            return;
        }
        self.accept_retry = None;
        let turn = self.turn();
        for l in &mut self.listeners {
            for _ in 0..turn {
                if !l.pending {
                    break;
                }
                let next = {
                    let alone = l.gate.as_ref().map(super::srv_workers::Gate::enter);
                    if matches!(alone, Some(None)) {
                        self.accept_retry = Some(Instant::now() + SHORTEST_STEP);
                        // These clients have been left to others for long enough.
                        self.hold = Some(Hold::new(SHORTEST_STEP));
                        return;
                    }
                    l.sock.accept()
                };
                match next {
                    Ok((sock, peer)) => {
                        s.stats.accepted.fetch_add(1, Ordering::Relaxed);
                        let full = s.open.load(Ordering::SeqCst) >= s.opts.max_connections;
                        if full {
                            s.stats.refused.fetch_add(1, Ordering::Relaxed);
                            // A TLS client cannot be told anything before a handshake.
                            if l.tls || s.refusing.load(Ordering::SeqCst) >= REFUSALS {
                                continue;
                            }
                        }
                        s.insert(sock, peer.to_string(), l.tag, l.tls, !full);
                    }
                    Err(e) => match e.kind() {
                        ErrorKind::WouldBlock => l.pending = false,
                        ErrorKind::Interrupted
                        | ErrorKind::ConnectionAborted
                        | ErrorKind::ConnectionReset
                        | ErrorKind::HostUnreachable
                        | ErrorKind::NetworkUnreachable => {}
                        // Not from the system: the client was gone before it was accepted, and
                        // its socket (closed by now) had no peer address. Only that one is lost.
                        _ if e.raw_os_error().is_none() => {}
                        // Out of descriptors or memory: let some connections finish first.
                        _ => {
                            self.accept_retry = Some(Instant::now() + ACCEPT_RETRY);
                            return;
                        }
                    },
                }
            }
        }
    }

    fn expire(&mut self) {
        let now = Instant::now();
        loop {
            let due = {
                let mut timers = lock(&self.shared.timers);
                match timers.first() {
                    Some((at, _)) if *at <= now => timers.pop_first(),
                    _ => return,
                }
            };
            let Some((at, id)) = due else { return };
            let Some(conn) = self.shared.conn(id) else {
                continue;
            };
            let mut conn = lock(&conn);
            // Changed since it was taken from the set.
            if conn.timer_at != Some(at) {
                continue;
            }
            conn.timer_at = None;
            match conn.deadline {
                Some(d) if d > now => {
                    conn.timer_at = Some(d);
                    lock(&self.shared.timers).insert((d, id));
                }
                Some(_) => self.shared.expire(&mut conn),
                None => {}
            }
        }
    }

    /// Pick up a renewed certificate. New connections use it; existing ones are not disturbed.
    /// Files that do not load (half written, mismatched) leave the current certificate in place.
    fn reload_tls(&mut self) {
        let Some((at, seen)) = self.tls_check.as_mut() else {
            return;
        };
        let now = Instant::now();
        if now < *at {
            return;
        }
        *at = now + TLS_RELOAD_CHECK;
        let s = &self.shared;
        let Some(files) = s.opts.tls.as_ref() else {
            return;
        };
        let stamp = files.stamp();
        if stamp == *seen {
            return;
        }
        match files.load() {
            Ok(config) => {
                *lock(&s.tls) = Some(config);
                *seen = stamp;
                lock(&s.tls_error).clear();
                s.stats.tls_reloads.fetch_add(1, Ordering::Relaxed);
            }
            Err(e) => *lock(&s.tls_error) = e,
        }
    }

    /// While stopping: refuse new work, and report whether everything is finished.
    fn drained(&mut self) -> bool {
        let s = Arc::clone(&self.shared);
        if !s.draining.load(Ordering::SeqCst) {
            return false;
        }
        if !self.listeners.is_empty() {
            // Clients the system already connected are served; then the port is released.
            for l in &mut self.listeners {
                l.pending = true;
            }
            self.accept_retry = None;
            while self.listeners.iter().any(|l| l.pending) && self.accept_retry.is_none() {
                self.accept();
            }
            for mut l in self.listeners.drain(..) {
                let _ = s.registry.deregister(&mut l.sock);
            }
            s.deaf.store(true, Ordering::SeqCst);
            self.accept_retry = None;
            for conn in s.live() {
                let mut conn = lock(&conn);
                if conn.phase == Phase::Idle {
                    if conn.served > 0 {
                        s.close(&mut conn);
                    } else {
                        s.arm(&mut conn, Some(DRAIN_IDLE));
                    }
                }
            }
        }
        let late = lock(&s.drain_until).is_some_and(|t| Instant::now() >= t);
        late || s.open.load(Ordering::SeqCst) == 0
    }
}

/// A running server kernel.
pub struct Kernel {
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Kernel {
    /// Serve `listener`. A second plain listener may be added whose requests carry tag 1.
    pub fn open(
        listener: TcpListener,
        plain: Option<TcpListener>,
        opts: Options,
    ) -> Result<Self, String> {
        let config = opts
            .tls
            .as_ref()
            .map(|t| Ok::<_, String>((t.stamp(), t.load()?)));
        let config = config.transpose()?;
        let start = || -> io::Result<_> {
            let poll = Poll::new()?;
            let registry = poll.registry().try_clone()?;
            let waker = Waker::new(&registry, WAKE)?;
            let stop = register_stop(&registry, opts.stop_fd)?;
            let mut listeners = Vec::new();
            for (tag, sock) in [Some(listener), plain].into_iter().flatten().enumerate() {
                sock.set_nonblocking(true)?;
                // A longer queue than the default 128, so that a burst of clients does not have to
                // retry after a second. Where a listener cannot be changed any more, it stays.
                let _ = socket2::SockRef::from(&sock).listen(BACKLOG);
                let mut sock = mio::net::TcpListener::from_std(sock);
                registry.register(&mut sock, Token(LISTENERS + tag), Interest::READABLE)?;
                let gate = match opts.turn {
                    Some(_) => super::srv_workers::Gate::of(&sock.local_addr()?)?,
                    None => None,
                };
                listeners.push(Listener {
                    gate,
                    sock,
                    tls: tag == 0 && config.is_some(),
                    tag: tag as i64,
                    pending: true,
                });
            }
            Ok((poll, registry, waker, listeners, stop))
        };
        let (poll, registry, waker, listeners, stop) = start().map_err(|e| format!("http: {e}"))?;
        raise_descriptor_limit(opts.max_connections);
        let now = Instant::now();
        let (stamp, config) = config.unzip();
        let shared = Arc::new(Shared {
            opts,
            start: now,
            registry,
            waker,
            slots: Mutex::default(),
            ready: Mutex::default(),
            ready_cv: Condvar::new(),
            timers: Mutex::default(),
            wakes_at: AtomicU64::new(0),
            resume: Mutex::default(),
            stopping: AtomicBool::new(false),
            draining: AtomicBool::new(false),
            drain_until: Mutex::new(None),
            freed: AtomicBool::new(false),
            failing: AtomicBool::new(false),
            deaf: AtomicBool::new(false),
            open: AtomicUsize::new(0),
            refusing: AtomicUsize::new(0),
            buffered: AtomicUsize::new(0),
            tls: Mutex::new(config),
            tls_error: Mutex::default(),
            stats: Stats::default(),
        });
        let events = EventLoop {
            poll,
            shared: Arc::clone(&shared),
            listeners,
            accept_retry: None,
            hold: None,
            tls_check: stamp.map(|s| (now + TLS_RELOAD_CHECK, s)),
            _stop: stop,
        };
        let thread = std::thread::Builder::new()
            .name("super-http".into())
            .spawn(move || events.run())
            .map_err(|e| format!("http: {e}"))?;
        Ok(Self {
            shared,
            thread: Mutex::new(Some(thread)),
        })
    }

    /// Wait up to `wait` for a complete request. Connections are served in arrival order; a
    /// connection with more pipelined requests goes to the back of the queue after each one.
    /// Requests that waited longer than `queue_timeout` are refused on the way, so that a server
    /// with too much to do still answers in time what it answers.
    ///
    /// One thread of a process calls this. When it asks for more, its last request is done.
    pub fn next(&self, wait: Duration) -> Result<Next, String> {
        let until = Instant::now() + wait;
        let mut ready = lock(&self.shared.ready);
        ready.working = None;
        loop {
            // Before the queue: under load it may never be empty.
            if std::mem::take(&mut ready.stop) {
                return Ok(Next::StopRequested);
            }
            while let Some((id, since)) = ready.queue.pop_front() {
                drop(ready);
                if let Some(conn) = self.shared.conn(id) {
                    let mut conn = lock(&conn);
                    let late = since.elapsed() > self.shared.opts.queue_timeout;
                    if conn.phase == Phase::Ready && late {
                        self.shared.stats.shed.fetch_add(1, Ordering::Relaxed);
                        self.shared.shed(&mut conn);
                    } else if conn.phase == Phase::Ready {
                        conn.phase = Phase::Busy;
                        self.shared.stats.requests.fetch_add(1, Ordering::Relaxed);
                        drop(conn);
                        lock(&self.shared.ready).working = Some(Instant::now());
                        return Ok(Next::Request(id));
                    }
                }
                ready = lock(&self.shared.ready);
            }
            if ready.finished {
                return ready.failed.clone().map_or(Ok(Next::Finished), Err);
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(Next::Timeout);
            }
            // Out of work: the clients it left to others are welcome now, not when its turn comes.
            if std::mem::take(&mut ready.holds_back) {
                let _ = self.shared.waker.wake();
            }
            ready = self
                .shared
                .ready_cv
                .wait_timeout(ready, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Look at the connection `id` while the server is working on it.
    fn busy<R>(&self, id: i64, f: impl FnOnce(&mut Conn) -> R) -> Option<R> {
        let conn = self.shared.conn(id)?;
        let mut conn = lock(&conn);
        (conn.phase == Phase::Busy).then(|| f(&mut conn))
    }

    /// The current message. When it must be refused, as much as an error needs.
    pub fn message<R>(&self, id: i64, f: impl FnOnce(&[u8]) -> R) -> Option<R> {
        let cap = self.shared.opts.max_header + READ_CHUNK;
        self.busy(id, |c| {
            f(&c.input[..c.end.unwrap_or(c.input.len().min(cap))])
        })
    }

    /// Bytes that arrived behind the current message.
    pub fn pending(&self, id: i64) -> Option<Vec<u8>> {
        self.busy(id, |c| c.input[c.end.unwrap_or(c.input.len())..].to_vec())
    }

    pub fn peer<R>(&self, id: i64, f: impl FnOnce(&str) -> R) -> Option<R> {
        self.busy(id, |c| f(&c.peer))
    }

    /// 0 for the main listener, 1 for the additional plain one.
    pub fn tag(&self, id: i64) -> Option<i64> {
        self.busy(id, |c| c.tag)
    }

    /// Whether the connection may stay open after this response.
    pub fn may_keep(&self, id: i64) -> bool {
        let s = &self.shared;
        self.busy(id, |c| {
            c.end.is_some()
                && !(c.eof && c.end == Some(c.input.len()))
                && c.served + 1 < s.opts.max_requests
                && !s.stopping.load(Ordering::SeqCst)
        })
        .unwrap_or(false)
    }

    /// Send the complete response to the current request. What the socket does not take now is
    /// kept and flushed in the background. False when the connection is gone.
    pub fn send(&self, id: i64, bytes: &[u8], close: bool) -> bool {
        self.busy(id, |c| {
            c.served += 1;
            c.close_after = close || c.end.is_none();
            self.shared.respond(c, bytes);
            self.shared.account(c);
            c.phase != Phase::Closed || c.close_after
        })
        .unwrap_or(false)
    }

    /// Take the connection away as an ordinary blocking stream (upgrade, streaming response).
    /// Read [`Self::pending`] first.
    pub fn detach(&self, id: i64) -> Result<Stream, String> {
        self.busy(id, |c| {
            let session = c.tls.take();
            let sock = self.shared.remove(c).ok_or("http: connection is closed")?;
            blocking(sock, session, &self.shared.opts).map_err(|e| format!("http: detach: {e}"))
        })
        .unwrap_or_else(|| Err("http: no such request".into()))
    }

    /// Stop accepting, finish the requests that have begun, and give up after `drain`.
    pub fn stop(&self, drain: Duration) {
        *lock(&self.shared.drain_until) = Some(Instant::now() + drain);
        self.shared.stopping.store(true, Ordering::SeqCst);
        self.shared.draining.store(true, Ordering::SeqCst);
        let _ = self.shared.waker.wake();
    }

    /// The program has failed and is about to exit: tell the clients whose requests it had, and
    /// let the responses that are on their way arrive.
    pub fn fail(&self) {
        let s = &self.shared;
        s.failing.store(true, Ordering::SeqCst);
        self.stop(LAST_WORDS);
        // A client that connects after an answer from here must reach the successor.
        let until = Instant::now() + LAST_WORDS;
        while !s.deaf.load(Ordering::SeqCst) && !lock(&s.ready).finished && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(1));
        }
        for conn in s.live() {
            let mut conn = lock(&conn);
            let reply = match conn.phase {
                Phase::Busy => {
                    plain_reply("500 Internal Server Error", "", "internal server error")
                }
                Phase::Ready => unavailable("server is restarting"),
                _ => continue,
            };
            s.refuse(&mut conn, &reply);
        }
        let mut ready = lock(&s.ready);
        let until = Instant::now() + LAST_WORDS + DRAIN_IDLE;
        while !ready.finished {
            // Requests that were still being read are complete now.
            let late: Vec<i64> = ready.queue.drain(..).map(|(id, _)| id).collect();
            drop(ready);
            for conn in late.into_iter().filter_map(|id| s.conn(id)) {
                let mut conn = lock(&conn);
                if conn.phase == Phase::Ready {
                    s.refuse(&mut conn, &unavailable("server is restarting"));
                }
            }
            ready = lock(&s.ready);
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            if !ready.finished && ready.queue.is_empty() {
                ready = s
                    .ready_cv
                    .wait_timeout(ready, left)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
        }
    }

    pub fn open_connections(&self) -> usize {
        self.shared.open.load(Ordering::SeqCst)
    }

    /// Bytes held for all connections: requests not yet answered and responses not yet sent.
    pub fn buffered(&self) -> usize {
        self.shared.buffered.load(Ordering::Relaxed)
    }

    pub fn wakeups(&self) -> u64 {
        self.shared.stats.wakeups.load(Ordering::Relaxed)
    }

    pub fn stats(&self) -> Value {
        let s = &self.shared;
        let count = |c: &AtomicU64| Value::Int(c.load(Ordering::Relaxed) as i64);
        let ready = lock(&s.ready).queue.len();
        Value::record([
            ("open", Value::Int(self.open_connections() as i64)),
            ("ready", Value::Int(ready as i64)),
            ("buffered", Value::Int(self.buffered() as i64)),
            ("accepted", count(&s.stats.accepted)),
            ("refused", count(&s.stats.refused)),
            ("requests", count(&s.stats.requests)),
            ("shed", count(&s.stats.shed)),
            ("timeouts", count(&s.stats.timeouts)),
            ("tls_failures", count(&s.stats.tls_failures)),
            ("tls_reloads", count(&s.stats.tls_reloads)),
            ("wakeups", count(&s.stats.wakeups)),
            ("tls_error", Value::Str(lock(&s.tls_error).clone().into())),
        ])
    }
}

impl Drop for Kernel {
    fn drop(&mut self) {
        self.shared.freed.store(true, Ordering::SeqCst);
        let _ = self.shared.waker.wake();
        if let Some(t) = lock(&self.thread).take() {
            let _ = t.join();
        }
    }
}

fn blocking(
    sock: TcpStream,
    session: Option<Box<ServerConnection>>,
    opts: &Options,
) -> io::Result<Stream> {
    #[cfg(unix)]
    let sock = std::net::TcpStream::from(std::os::fd::OwnedFd::from(sock));
    #[cfg(windows)]
    let sock = std::net::TcpStream::from(std::os::windows::io::OwnedSocket::from(sock));
    sock.set_nonblocking(false)?;
    sock.set_read_timeout(Some(opts.read_timeout))?;
    sock.set_write_timeout(Some(opts.write_timeout))?;
    Ok(match session {
        Some(s) => Stream::Tls(Arc::new(tls::TlsStream::established(sock, (*s).into()))),
        None => Stream::plain(sock),
    })
}

/// Keeps the watch on the stop descriptor alive.
struct StopWatch {
    #[cfg(windows)]
    _socket: Option<mio::net::UdpSocket>,
}

/// Watch the descriptor of a `Notify`. Only its readiness is used; the byte stays unread.
#[cfg(unix)]
fn register_stop(registry: &Registry, fd: i64) -> io::Result<StopWatch> {
    if fd >= 0 {
        let fd = std::os::fd::RawFd::try_from(fd).map_err(io::Error::other)?;
        registry.register(&mut mio::unix::SourceFd(&fd), STOP, Interest::READABLE)?;
    }
    Ok(StopWatch {})
}

#[cfg(windows)]
fn register_stop(registry: &Registry, handle: i64) -> io::Result<StopWatch> {
    let Some(sock) = super::net_lock().udp.get(&handle).cloned() else {
        return Ok(StopWatch { _socket: None });
    };
    let mut sock = mio::net::UdpSocket::from_std(sock.try_clone()?);
    registry.register(&mut sock, STOP, Interest::READABLE)?;
    Ok(StopWatch {
        _socket: Some(sock),
    })
}

/// Every connection needs a descriptor, and many systems start programs with a soft limit of 1024.
#[cfg(unix)]
fn raise_descriptor_limit(connections: usize) {
    let want = connections as libc::rlim_t + 256;
    let mut lim = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: both calls only read or write the local `lim`.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) == 0 && lim.rlim_cur < want {
            lim.rlim_cur = want.min(lim.rlim_max);
            libc::setrlimit(libc::RLIMIT_NOFILE, &lim);
        }
    }
}

#[cfg(not(unix))]
fn raise_descriptor_limit(_connections: usize) {}

/// Bind and listen. With `reuse_port` several processes may listen on one address and the system
/// spreads new connections over them.
pub fn bind(addr: &str, reuse_port: bool, listen: bool) -> Result<socket2::Socket, String> {
    use socket2::{Domain, Protocol, Socket, Type};
    let fail = |e: io::Error| format!("bind {addr}: {e}");
    let one = |at: std::net::SocketAddr| -> io::Result<Socket> {
        let s = Socket::new(Domain::for_address(at), Type::STREAM, Some(Protocol::TCP))?;
        #[cfg(unix)]
        s.set_reuse_address(true)?;
        if reuse_port {
            #[cfg(target_os = "freebsd")]
            s.set_reuse_port_lb(true)?;
            #[cfg(all(unix, not(target_os = "freebsd")))]
            s.set_reuse_port(true)?;
        }
        s.bind(&at.into())?;
        if listen {
            s.listen(BACKLOG)?;
        }
        Ok(s)
    };
    let mut last = io::Error::from(ErrorKind::AddrNotAvailable);
    for at in addr.to_socket_addrs().map_err(fail)? {
        match one(at) {
            Ok(s) => return Ok(s),
            Err(e) => last = e,
        }
    }
    Err(fail(last))
}

fn kernels() -> &'static Mutex<HashMap<i64, Arc<Kernel>>> {
    static ALL: OnceLock<Mutex<HashMap<i64, Arc<Kernel>>>> = OnceLock::new();
    ALL.get_or_init(Default::default)
}

/// The server behind a handle from `sys_srv_open`.
pub fn by_handle(handle: i64) -> Option<Arc<Kernel>> {
    lock(kernels()).get(&handle).cloned()
}

/// Answer the clients of all servers before a program ends because of a panic.
pub fn program_failed() {
    let all: Vec<_> = lock(kernels()).drain().map(|(_, k)| k).collect();
    for kernel in &all {
        kernel.fail();
    }
    if !all.is_empty() {
        super::srv_workers::end_after_failure();
    }
}

fn kernel(args: &[Value]) -> Option<Arc<Kernel>> {
    by_handle(arg_int(args, 0))
}

fn options(v: Option<&Value>) -> (Options, i64) {
    let none = Fields::new();
    let fields = match v {
        Some(Value::Struct { fields, .. } | Value::Map(fields)) => fields,
        _ => &none,
    };
    let d = Options::default();
    let int = |k: &str, default: i64| fields.get(k).map_or(default, Value::as_int);
    let size = |k: &str, default: usize| match int(k, 0) {
        n if n > 0 => n as usize,
        _ => default,
    };
    let time = |k: &str, default: Duration| match int(k, 0) {
        n if n > 0 => Duration::from_millis(n as u64),
        _ => default,
    };
    let text = |k: &str| fields.get(k).map(Value::as_str).unwrap_or_default();
    let files = TlsFiles {
        cert: text("tls_cert"),
        key: text("tls_key"),
        client_ca: text("tls_client_ca"),
    };
    let opts = Options {
        max_connections: size("max_connections", d.max_connections),
        max_header: size("max_header_bytes", d.max_header),
        max_body: size("max_body_bytes", d.max_body),
        max_buffered: size("max_buffered_bytes", d.max_buffered),
        max_requests: size("max_requests", d.max_requests),
        read_timeout: time("read_timeout_ms", d.read_timeout),
        write_timeout: time("write_timeout_ms", d.write_timeout),
        idle_timeout: time("idle_timeout_ms", d.idle_timeout),
        queue_timeout: time("queue_timeout_ms", d.queue_timeout),
        stop_fd: int("stop_fd", -1),
        turn: super::srv_workers::takes_turns().then_some(TURN),
        leaves_clients: super::srv_workers::has_inherited(),
        tls: (!files.cert.is_empty() || !files.key.is_empty()).then_some(files),
    };
    (opts, int("plain_listener", -1))
}

pub(super) fn register(env: &mut HostEnv) {
    // sys_srv_open(listener, options) -> server handle. The listeners belong to the server from
    // here on, so that the port is released as soon as it stops accepting.
    env.register_fn(
        "sys_srv_open",
        cb(|args| {
            let (opts, plain) = options(args.get(1));
            let listener = |fd: i64| {
                let l = super::net_lock()
                    .tcp_listen
                    .remove(&fd)
                    .ok_or("bad listen fd")?;
                Arc::try_unwrap(l)
                    .or_else(|l| l.try_clone())
                    .map_err(|e| e.to_string())
            };
            let open = || {
                let main = listener(arg_int(args, 0))?;
                let plain = (plain >= 0).then(|| listener(plain)).transpose()?;
                Kernel::open(main, plain, opts)
            };
            match open() {
                Ok(k) => {
                    let handle = super::net_lock().alloc();
                    lock(kernels()).insert(handle, Arc::new(k));
                    Value::Int(handle)
                }
                Err(e) => err_val(e),
            }
        }),
    );
    // sys_srv_next(srv, wait_ms) -> request id, 0 = timed out, -1 = finished, -2 = stop requested.
    env.register_fn(
        "sys_srv_next",
        waits(|args| {
            let Some(k) = kernel(args) else {
                return err_val("bad server handle");
            };
            let wait = Duration::from_millis(arg_int(args, 1).clamp(0, 86_400_000) as u64);
            match k.next(wait) {
                Ok(Next::Request(id)) => Value::Int(id),
                Ok(Next::Timeout) => Value::Int(0),
                Ok(Next::Finished) => Value::Int(-1),
                Ok(Next::StopRequested) => Value::Int(-2),
                Err(e) => err_val(e),
            }
        }),
    );
    // sys_srv_data(srv, id) -> bytes of the request.
    env.register_fn(
        "sys_srv_data",
        cb(|args| {
            kernel(args)
                .and_then(|k| k.message(arg_int(args, 1), <[u8]>::to_vec))
                .map_or_else(|| err_val("bad request id"), Value::from)
        }),
    );
    // sys_srv_pending(srv, id) -> bytes received after the request.
    env.register_fn(
        "sys_srv_pending",
        cb(|args| {
            kernel(args)
                .and_then(|k| k.pending(arg_int(args, 1)))
                .map_or_else(|| err_val("bad request id"), Value::from)
        }),
    );
    env.register_fn(
        "sys_srv_peer",
        cb(|args| {
            kernel(args)
                .and_then(|k| k.peer(arg_int(args, 1), str::to_owned))
                .map_or_else(|| err_val("bad request id"), Value::from)
        }),
    );
    env.register_fn(
        "sys_srv_tag",
        cb(|args| {
            let tag = kernel(args).and_then(|k| k.tag(arg_int(args, 1)));
            Value::Int(tag.unwrap_or(-1))
        }),
    );
    // sys_srv_keep(srv, id): may the connection stay open after this response?
    env.register_fn(
        "sys_srv_keep",
        cb(|args| Value::Bool(kernel(args).is_some_and(|k| k.may_keep(arg_int(args, 1))))),
    );
    // sys_srv_send(srv, id, bytes, close): the complete response; consumes the request.
    env.register_fn(
        "sys_srv_send",
        cb(|args| {
            let Some(k) = kernel(args) else {
                return err_val("bad server handle");
            };
            let (id, close) = (arg_int(args, 1), super::arg_bool(args, 3));
            Value::Bool(k.send(id, &super::payload_ref(args.get(2)), close))
        }),
    );
    // sys_srv_detach(srv, id) -> ordinary socket fd.
    env.register_fn(
        "sys_srv_detach",
        cb(
            |args| match kernel(args).map(|k| k.detach(arg_int(args, 1))) {
                Some(Ok(stream)) => Value::Int(add_stream(stream)),
                Some(Err(e)) => err_val(e),
                None => err_val("bad server handle"),
            },
        ),
    );
    // sys_srv_stop(srv, drain_ms): stop accepting, finish what has begun.
    env.register_fn(
        "sys_srv_stop",
        cb(|args| {
            let k = kernel(args);
            if let Some(k) = &k {
                k.stop(Duration::from_millis(arg_int(args, 1).max(0) as u64));
            }
            Value::Bool(k.is_some())
        }),
    );
    env.register_fn(
        "sys_srv_stats",
        cb(|args| kernel(args).map_or_else(|| err_val("bad server handle"), |k| k.stats())),
    );
    env.register_fn(
        "sys_srv_free",
        cb(|args| Value::Bool(lock(kernels()).remove(&arg_int(args, 0)).is_some())),
    );
    // sys_http_dechunk(buf, from, max_body) -> {stage, why, body, end}: 0 = complete, 1 = more
    // bytes needed, 2 = malformed or too large.
    env.register_fn(
        "sys_http_dechunk",
        cb(|args| {
            let buf = super::payload_ref(args.first());
            let from = (arg_int(args, 1).max(0) as usize).min(buf.len());
            let mut body = Vec::new();
            let max = arg_int(args, 2).max(0) as usize;
            let (stage, why, end) = match Chunks::new(from).advance(&buf, max, Some(&mut body)) {
                Scan::Done(end) => (0, "", end),
                Scan::More => (1, "", 0),
                Scan::Bad(why) => (2, why, 0),
            };
            if stage != 0 {
                body.clear();
            }
            Value::record([
                ("stage", Value::Int(stage)),
                ("why", Value::Str(why.into())),
                ("body", Value::from(body)),
                ("end", Value::Int(end as i64)),
            ])
        }),
    );
}
