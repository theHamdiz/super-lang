//! HTTP/1.1 load generator for `scripts/bench_http.sh`. A development tool, not part of the CLI.
//!
//! ```text
//! http_load ADDR [options]
//!   --mode closed    every connection sends its next request when the last one is answered
//!   --mode rate      requests start at fixed times (--rate per second in total); latency counts
//!                    from the time a request was due, so a stalled server cannot hide the
//!                    requests it delayed (no coordinated omission)
//!   --mode hold      open all connections, then send one request on each, twice
//!   --connections N  --seconds S  --warmup S  --rate R  --threads T  --path /ping
//!   --tls NAME  --ca FILE      HTTPS; NAME must match the certificate
//!   --sources K                spread connections over 127.0.0.1 … 127.0.0.K
//!   --dribble N                N more clients that send one byte of a request per second
//!   --unread N                 N more clients that ask for --big and never read the answer
//!   --big PATH                 what the --unread clients ask for
//! ```
//!
//! Prints one line of `key=value` pairs; latencies are in milliseconds.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::{Duration, Instant};

use mio::net::TcpStream;
use mio::{Events, Interest, Poll, Token};
use rustls::ClientConnection;
use socket2::{Domain, Protocol, Socket, Type};
use super_host::host_sys::tls;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Closed,
    Rate,
    Hold,
}

#[derive(Clone)]
struct Config {
    addr: SocketAddr,
    mode: Mode,
    connections: usize,
    threads: usize,
    seconds: f64,
    warmup: f64,
    rate: f64,
    request: Arc<[u8]>,
    tls: Option<(String, String)>,
    sources: usize,
    dribble: usize,
    unread: usize,
    big: String,
}

fn main() {
    if let Err(e) = run() {
        eprintln!("http_load: {e}");
        std::process::exit(1);
    }
}

fn parse() -> Result<Config, String> {
    let mut args = std::env::args().skip(1);
    let addr = args
        .next()
        .ok_or("usage: http_load ADDR [--option value]…")?;
    let mut o: HashMap<String, String> = HashMap::new();
    while let Some(k) = args.next() {
        let name = k.strip_prefix("--").ok_or(format!("unexpected `{k}`"))?;
        o.insert(
            name.to_string(),
            args.next().ok_or(format!("{k} needs a value"))?,
        );
    }
    let mut take =
        |name: &str, default: &str| o.remove(name).unwrap_or_else(|| default.to_string());
    fn num<T: std::str::FromStr>(name: &str, v: String) -> Result<T, String> {
        v.parse().map_err(|_| format!("--{name}: bad number `{v}`"))
    }
    let connections: usize = num("connections", take("connections", "64"))?;
    let default_threads = connections.clamp(1, 8).to_string();
    let path = take("path", "/ping");
    let (tls_name, ca) = (take("tls", ""), take("ca", ""));
    let config = Config {
        addr: addr.parse().map_err(|_| format!("bad address `{addr}`"))?,
        mode: match take("mode", "closed").as_str() {
            "closed" => Mode::Closed,
            "rate" => Mode::Rate,
            "hold" => Mode::Hold,
            m => return Err(format!("unknown mode `{m}`")),
        },
        connections,
        threads: num::<usize>("threads", take("threads", &default_threads))?
            .clamp(1, connections.max(1)),
        seconds: num("seconds", take("seconds", "5"))?,
        warmup: num("warmup", take("warmup", "1"))?,
        rate: num("rate", take("rate", "1000"))?,
        request: format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\n\r\n")
            .into_bytes()
            .into(),
        tls: if tls_name.is_empty() {
            None
        } else {
            Some((
                tls_name,
                std::fs::read_to_string(&ca).map_err(|e| format!("--ca {ca}: {e}"))?,
            ))
        },
        sources: num::<usize>("sources", take("sources", "1"))?.clamp(1, 254),
        dribble: num("dribble", take("dribble", "0"))?,
        unread: num("unread", take("unread", "0"))?,
        big: take("big", "/big/1000000"),
    };
    if let Some(k) = o.keys().next() {
        return Err(format!("unknown option --{k}"));
    }
    Ok(config)
}

#[derive(Default)]
struct Tally {
    connected: usize,
    /// Latencies in microseconds.
    latency: Vec<u32>,
    /// Could not connect, or not in time.
    unconnected: usize,
    /// The connection ended before the answer (holding: at any time).
    broken: usize,
    /// No answer in time.
    unanswered: usize,
    not_ok: usize,
    /// Hold mode: connections answered in both rounds.
    held: usize,
}

struct Conn {
    sock: TcpStream,
    tls: Option<Box<ClientConnection>>,
    /// Plain bytes still to send.
    out: Vec<u8>,
    input: Vec<u8>,
    /// When the request in flight was due; `None` while idle.
    due: Option<Instant>,
    /// Rate mode: when the next request is due.
    next: Instant,
    answered: usize,
    dead: bool,
    ready: bool,
}

/// Status, size, and whether the server closes afterwards, once `buf` holds a whole response.
fn complete(buf: &[u8]) -> Option<(u16, usize, bool)> {
    let end = buf.windows(4).position(|w| w == b"\r\n\r\n")? + 4;
    let head = std::str::from_utf8(&buf[..end]).ok()?;
    let status = head.get(9..12)?.parse().ok()?;
    let body = head
        .lines()
        .find_map(|l| {
            l.split_once(':')
                .filter(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        })
        .map_or(Some(0), |(_, v)| v.trim().parse::<usize>().ok())?;
    let last = head
        .to_ascii_lowercase()
        .contains("\r\nconnection: close\r\n");
    (buf.len() >= end + body).then_some((status, end + body, last))
}

impl Conn {
    fn open(c: &Config, n: usize) -> io::Result<Self> {
        let s = Socket::new(
            Domain::for_address(c.addr),
            Type::STREAM,
            Some(Protocol::TCP),
        )?;
        s.set_nonblocking(true)?;
        s.set_tcp_nodelay(true)?;
        if c.sources > 1 {
            let ip = Ipv4Addr::new(127, 0, 0, (n % c.sources) as u8 + 1);
            s.bind(&SocketAddr::from((ip, 0)).into())?;
        }
        match s.connect(&c.addr.into()) {
            Err(e)
                if e.kind() != io::ErrorKind::WouldBlock
                    && e.raw_os_error() != Some(in_progress()) =>
            {
                return Err(e);
            }
            _ => {}
        }
        let tls = match &c.tls {
            None => None,
            Some((name, ca)) => {
                let config = tls::client_config("http/1.1", ca).map_err(io::Error::other)?;
                let name = name.clone().try_into().map_err(io::Error::other)?;
                Some(Box::new(
                    ClientConnection::new(config, name).map_err(io::Error::other)?,
                ))
            }
        };
        Ok(Self {
            sock: TcpStream::from_std(s.into()),
            tls,
            out: Vec::new(),
            input: Vec::new(),
            due: None,
            next: Instant::now(),
            answered: 0,
            dead: false,
            ready: false,
        })
    }

    fn request(&mut self, c: &Config, due: Instant) {
        self.due = Some(due);
        self.out.extend_from_slice(&c.request);
        self.flush();
    }

    /// Send as much as the socket takes.
    fn flush(&mut self) {
        let r = (|| -> io::Result<()> {
            if let Some(t) = &mut self.tls {
                if !self.out.is_empty() && !t.is_handshaking() {
                    t.writer().write_all(&self.out)?;
                    self.out.clear();
                }
                while t.wants_write() {
                    t.write_tls(&mut self.sock)?;
                }
            } else {
                while !self.out.is_empty() {
                    let n = self.sock.write(&self.out)?;
                    self.out.drain(..n);
                }
            }
            Ok(())
        })();
        self.note(r);
    }

    fn note(&mut self, r: io::Result<()>) {
        match r {
            Err(e)
                if !matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::NotConnected
                ) =>
            {
                self.dead = true
            }
            _ => {}
        }
    }

    fn receive(&mut self, scratch: &mut [u8]) {
        let r = (|| -> io::Result<()> {
            loop {
                if let Some(t) = &mut self.tls {
                    if t.read_tls(&mut self.sock)? == 0 {
                        return Err(io::ErrorKind::UnexpectedEof.into());
                    }
                    let state = t.process_new_packets().map_err(io::Error::other)?;
                    let n = state.plaintext_bytes_to_read();
                    if n > 0 {
                        let at = self.input.len();
                        self.input.resize(at + n, 0);
                        t.reader().read_exact(&mut self.input[at..])?;
                    }
                } else {
                    match self.sock.read(scratch)? {
                        0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                        n => self.input.extend_from_slice(&scratch[..n]),
                    }
                }
            }
        })();
        self.note(r);
    }

    fn handshaking(&self) -> bool {
        self.tls.as_ref().is_some_and(|t| t.is_handshaking())
    }
}

#[cfg(unix)]
fn in_progress() -> i32 {
    libc::EINPROGRESS
}

#[cfg(windows)]
fn in_progress() -> i32 {
    10035
}

struct Worker {
    c: Config,
    /// Numbers of this worker's connections: `first, first + step, …`.
    first: usize,
    step: usize,
}

impl Worker {
    fn run(&self, connected: &Barrier) -> io::Result<Tally> {
        let c = &self.c;
        let mut poll = Poll::new()?;
        let mut events = Events::with_capacity(4096);
        let mut scratch = vec![0u8; 64 * 1024];
        let mut tally = Tally::default();
        let mut conns: Vec<Option<Conn>> = Vec::new();
        // Connect a few at a time so that the listener's queue does not overflow.
        const AT_ONCE: usize = 64;
        let numbers: Vec<usize> = (self.first..c.connections).step_by(self.step).collect();
        let (mut opened, mut pending) = (0, 0);
        let give_up = Instant::now() + Duration::from_secs(60);
        while (opened < numbers.len() || pending > 0) && Instant::now() < give_up {
            while opened < numbers.len() && pending < AT_ONCE {
                match Conn::open(c, numbers[opened]) {
                    Ok(mut conn) => {
                        let token = Token(conns.len());
                        poll.registry().register(
                            &mut conn.sock,
                            token,
                            Interest::READABLE | Interest::WRITABLE,
                        )?;
                        conns.push(Some(conn));
                        pending += 1;
                    }
                    Err(e) => {
                        if tally.unconnected == 0 {
                            eprintln!("connect: {e}");
                        }
                        tally.unconnected += 1;
                    }
                }
                opened += 1;
            }
            poll.poll(&mut events, Some(Duration::from_millis(100)))?;
            for e in &events {
                let slot = &mut conns[e.token().0];
                let Some(conn) = slot else { continue };
                if conn.ready {
                    continue;
                }
                if e.is_error() || conn.sock.take_error()?.is_some() {
                    conn.dead = true;
                }
                conn.flush();
                if conn.tls.is_some() && e.is_readable() {
                    conn.receive(&mut scratch);
                    conn.flush();
                }
                if conn.dead {
                    tally.unconnected += 1;
                    pending -= 1;
                    *slot = None;
                } else if conn.sock.peer_addr().is_ok() && !conn.handshaking() {
                    conn.ready = true;
                    tally.connected += 1;
                    pending -= 1;
                }
            }
        }
        tally.unconnected += pending;
        connected.wait();

        let start = Instant::now();
        let warm = start + Duration::from_secs_f64(c.warmup);
        let end = warm + Duration::from_secs_f64(c.seconds);
        // Rate mode: each connection's share, staggered over all connections.
        let period = Duration::from_secs_f64(c.connections as f64 / c.rate.max(0.001));
        let live = conns.len();
        for (i, conn) in conns.iter_mut().enumerate() {
            let Some(conn) = conn else { continue };
            let number = numbers[i.min(numbers.len() - 1)];
            conn.next = start + period.mul_f64(number as f64 / c.connections as f64);
        }
        let mut round = 0;
        let mut to_send = 0;
        let mut in_flight = 0usize;
        let mut answered = 0usize;
        let drain_until = end + Duration::from_secs(10);
        loop {
            let now = Instant::now();
            let mut wait = Duration::from_millis(50);
            match c.mode {
                Mode::Closed if now < end => {
                    if round == 0 {
                        round = 1;
                        for conn in conns.iter_mut().flatten().filter(|x| x.ready) {
                            conn.request(c, now);
                            in_flight += 1;
                        }
                    }
                }
                Mode::Rate if now < end => {
                    let mut soonest = end;
                    for conn in conns.iter_mut().flatten().filter(|x| x.ready) {
                        if conn.due.is_none() && conn.next <= now {
                            let due = conn.next;
                            conn.next += period;
                            conn.request(c, due);
                            in_flight += 1;
                        }
                        if conn.due.is_none() {
                            soonest = soonest.min(conn.next);
                        }
                    }
                    wait = soonest.saturating_duration_since(Instant::now()).min(wait);
                }
                Mode::Hold => {
                    // At most 100 requests in flight per thread: this measures how many
                    // connections are served, not how a burst queues.
                    while to_send < live && in_flight < 100 {
                        if let Some(conn) = conns[to_send].as_mut().filter(|x| x.ready) {
                            conn.request(c, now);
                            in_flight += 1;
                        }
                        to_send += 1;
                    }
                    if to_send == live && in_flight == 0 {
                        round += 1;
                        to_send = 0;
                        if round == 2 {
                            tally.held = conns.iter().flatten().filter(|x| x.answered == 2).count();
                            break;
                        }
                        thread::sleep(Duration::from_secs_f64(c.warmup));
                        continue;
                    }
                }
                _ if in_flight == 0 => break,
                _ => {}
            }
            if c.mode != Mode::Hold && now > drain_until {
                break;
            }
            poll.poll(&mut events, Some(wait))?;
            for e in &events {
                let slot = &mut conns[e.token().0];
                let Some(conn) = slot else { continue };
                if e.is_writable() {
                    conn.flush();
                }
                if e.is_readable() || e.is_read_closed() {
                    conn.receive(&mut scratch);
                }
                if let Some((status, used, last)) = complete(&conn.input) {
                    conn.input.drain(..used);
                    let now = Instant::now();
                    if let Some(due) = conn.due.take() {
                        in_flight -= 1;
                        conn.answered += 1;
                        if status != 200 {
                            tally.not_ok += 1;
                        } else if c.mode == Mode::Hold || (due >= warm && due < end) {
                            tally
                                .latency
                                .push((now - due).as_micros().min(u128::from(u32::MAX)) as u32);
                            answered += 1;
                        }
                    }
                    conn.dead |= last;
                    if c.mode == Mode::Closed && now < end && !conn.dead {
                        conn.request(c, now);
                        in_flight += 1;
                    }
                }
                if conn.dead {
                    if conn.due.is_some() {
                        in_flight -= 1;
                        tally.broken += 1;
                    } else if c.mode == Mode::Hold {
                        tally.broken += 1;
                    }
                    let next = conn.next;
                    // The server ends connections after a number of requests; go on with a new one.
                    *slot = None;
                    if c.mode != Mode::Hold {
                        let mut again = Conn::open(c, e.token().0)?;
                        again.ready = true;
                        again.next = next;
                        poll.registry().register(
                            &mut again.sock,
                            e.token(),
                            Interest::READABLE | Interest::WRITABLE,
                        )?;
                        if c.mode == Mode::Closed && Instant::now() < end {
                            again.request(c, Instant::now());
                            in_flight += 1;
                        }
                        *slot = Some(again);
                    }
                }
            }
        }
        // Requests that were due but never answered count as failures.
        tally.unanswered += in_flight;
        debug_assert_eq!(answered, tally.latency.len());
        Ok(tally)
    }
}

/// Clients that behave badly for as long as the test runs.
fn misbehave(c: &Config, started: &AtomicUsize) {
    let open = |request: &[u8]| -> Option<std::net::TcpStream> {
        let mut s = std::net::TcpStream::connect(c.addr).ok()?;
        s.write_all(request).ok()?;
        started.fetch_add(1, Ordering::Relaxed);
        Some(s)
    };
    let ask = format!("GET {} HTTP/1.1\r\nHost: x\r\n\r\n", c.big);
    let _unread: Vec<_> = (0..c.unread).map(|_| open(ask.as_bytes())).collect();
    let mut dribble: Vec<_> = (0..c.dribble)
        .map(|_| open(b"GET / HTTP/1.1\r\nX: "))
        .collect();
    loop {
        thread::sleep(Duration::from_secs(1));
        for s in &mut dribble {
            if s.as_mut().is_none_or(|s| s.write_all(b"a").is_err()) {
                *s = open(b"GET / HTTP/1.1\r\nX: ");
            }
        }
    }
}

fn run() -> Result<(), String> {
    let c = parse()?;
    if c.dribble + c.unread > 0 {
        let (bad, started) = (c.clone(), Arc::new(AtomicUsize::new(0)));
        let count = Arc::clone(&started);
        thread::spawn(move || misbehave(&bad, &count));
        let t = Instant::now();
        while started.load(Ordering::Relaxed) < c.dribble + c.unread {
            if t.elapsed() > Duration::from_secs(20) {
                return Err("the slow clients could not connect".into());
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
    let barrier = Arc::new(Barrier::new(c.threads + 1));
    let t0 = Instant::now();
    let threads: Vec<_> = (0..c.threads)
        .map(|i| {
            let w = Worker {
                c: c.clone(),
                first: i,
                step: c.threads,
            };
            let barrier = Arc::clone(&barrier);
            thread::spawn(move || w.run(&barrier))
        })
        .collect();
    barrier.wait();
    let connect = t0.elapsed();
    let began = Instant::now();
    let mut all = Tally::default();
    for t in threads {
        let one = t
            .join()
            .map_err(|_| "a worker crashed")?
            .map_err(|e| e.to_string())?;
        all.connected += one.connected;
        all.latency.extend(one.latency);
        all.unconnected += one.unconnected;
        all.broken += one.broken;
        all.unanswered += one.unanswered;
        all.not_ok += one.not_ok;
        all.held += one.held;
    }
    all.latency.sort_unstable();
    let at = |q: f64| {
        let n = all.latency.len();
        let i = ((n as f64 * q).ceil() as usize).clamp(1, n.max(1)) - 1;
        all.latency.get(i).map_or(0.0, |&us| f64::from(us) / 1000.0)
    };
    let spent = match c.mode {
        Mode::Hold => began.elapsed().as_secs_f64(),
        _ => c.seconds,
    };
    print!(
        "connected={} connect_s={:.2} ",
        all.connected,
        connect.as_secs_f64()
    );
    if c.mode == Mode::Hold {
        print!("held={} ", all.held);
    }
    println!(
        "ok={} rps={:.0} failed={} (unconnected={} broken={} unanswered={}) not_200={} p50={:.2} p90={:.2} p99={:.2} p99.9={:.2} max={:.2}",
        all.latency.len(),
        all.latency.len() as f64 / spent,
        all.unconnected + all.broken + all.unanswered,
        all.unconnected,
        all.broken,
        all.unanswered,
        all.not_ok,
        at(0.50),
        at(0.90),
        at(0.99),
        at(0.999),
        at(1.0),
    );
    Ok(())
}
