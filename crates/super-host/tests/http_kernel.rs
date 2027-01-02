//! The connection kernel against real sockets: slow, silent, broken and hostile clients.

use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super_host::host_sys::srv::{Kernel, Next, Options, TlsFiles};
use super_host::host_sys::tls;

const MS: fn(u64) -> Duration = Duration::from_millis;

struct Server {
    kernel: Arc<Kernel>,
    addr: SocketAddr,
    worker: Option<JoinHandle<usize>>,
}

impl Server {
    fn start(opts: Options) -> Self {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let kernel = Arc::new(Kernel::open(l, None, opts).expect("open"));
        let k = Arc::clone(&kernel);
        Self {
            kernel,
            addr,
            worker: Some(thread::spawn(move || serve(&k))),
        }
    }

    fn connect(&self) -> TcpStream {
        let s = TcpStream::connect(self.addr).unwrap();
        s.set_read_timeout(Some(MS(20_000))).unwrap();
        s
    }

    fn get(&self, path: &str) -> String {
        let mut s = self.connect();
        write!(
            s,
            "GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        text(&mut s)
    }

    /// Stop and answer how many requests were served.
    fn stop(mut self, drain: Duration) -> usize {
        self.kernel.stop(drain);
        self.worker.take().unwrap().join().unwrap()
    }

    fn settles(&self, what: &str, f: impl Fn(&Kernel) -> bool) {
        let t = Instant::now();
        while !f(&self.kernel) {
            assert!(
                t.elapsed() < MS(10_000),
                "never happened: {what}: {}",
                self.kernel.stats()
            );
            thread::sleep(MS(5));
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.kernel.stop(Duration::ZERO);
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

/// A small HTTP server in the shape of the Super one: one request at a time.
fn serve(k: &Kernel) -> usize {
    let mut served = 0;
    loop {
        let id = match k.next(MS(60_000)).expect("next") {
            Next::Request(id) => id,
            Next::Timeout | Next::StopRequested => continue,
            Next::Finished => return served,
        };
        served += 1;
        let msg = k.message(id, <[u8]>::to_vec).unwrap();
        let head_end = msg.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4);
        let head = String::from_utf8_lossy(&msg[..head_end.unwrap_or(0)]).into_owned();
        let path = head.split(' ').nth(1).unwrap_or("").to_string();
        let mut status = "200 OK";
        let mut body = b"hello".to_vec();
        if path == "/echo" {
            body = msg[head_end.unwrap()..].to_vec();
        } else if let Some(n) = path.strip_prefix("/big/") {
            body = vec![7; n.parse().unwrap()];
        } else if let Some(n) = path.strip_prefix("/slow/") {
            thread::sleep(MS(n.parse().unwrap()));
        } else if let Some(n) = path.strip_prefix("/n/") {
            body = n.as_bytes().to_vec();
        } else if path == "/upgrade" {
            let early = k.pending(id).unwrap();
            let stream = k.detach(id).expect("detach");
            thread::spawn(move || {
                stream
                    .write(b"HTTP/1.1 101 Switching Protocols\r\n\r\n")
                    .unwrap();
                stream.write(&early).unwrap();
                let mut buf = [0u8; 1024];
                while let Ok(n @ 1..) = stream.read(&mut buf) {
                    stream.write(&buf[..n]).unwrap();
                }
            });
            continue;
        }
        let mut keep = k.may_keep(id) && !head.contains("Connection: close");
        if !k.may_keep(id) && !head.contains("Connection: close") && head_end.is_none() {
            (status, keep) = ("431 Request Header Fields Too Large", false);
        } else if head.contains("reject-me") {
            (status, keep) = ("400 Bad Request", false);
        }
        let mut out = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\n{}\r\n",
            body.len(),
            if keep { "" } else { "Connection: close\r\n" }
        )
        .into_bytes();
        out.extend_from_slice(&body);
        k.send(id, &out, !keep);
    }
}

fn bytes(s: &mut impl Read) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = [0u8; 65536];
    loop {
        match s.read(&mut buf) {
            Ok(0) => return out,
            Ok(n) => out.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => panic!("read after {} bytes: {e}", out.len()),
        }
    }
}

fn text(s: &mut impl Read) -> String {
    String::from_utf8_lossy(&bytes(s)).into_owned()
}

/// Read one response that has a Content-Length.
fn response(s: &mut impl Read) -> (String, Vec<u8>) {
    let mut head = Vec::new();
    let mut b = [0u8];
    while !head.ends_with(b"\r\n\r\n") {
        assert_eq!(s.read(&mut b).expect("head"), 1, "eof in head");
        head.push(b[0]);
    }
    let head = String::from_utf8(head).unwrap();
    let n = head
        .lines()
        .find_map(|l| l.strip_prefix("Content-Length: "))
        .map_or(0, |v| v.parse().unwrap());
    let mut body = vec![0; n];
    s.read_exact(&mut body).unwrap();
    (head, body)
}

/// A process that shares its listener leaves new clients to the others while it has work. When it
/// runs out of work it takes them at once, however long it wanted to wait.
#[test]
fn a_process_without_work_takes_the_clients_it_left_to_others() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    let opts = Options {
        turn: Some(MS(60_000)),
        ..Options::default()
    };
    let k = Kernel::open(l, None, opts).unwrap();
    let ask = || {
        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(MS(20_000))).unwrap();
        s.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        s
    };
    let next = || match k.next(MS(20_000)).unwrap() {
        Next::Request(id) => id,
        other => panic!("{other:?}"),
    };
    let _first = ask();
    let id = next();
    // It works on the first request; the second client is left waiting.
    thread::sleep(MS(20));
    let _second = ask();
    thread::sleep(MS(200));
    let stats = k.stats().to_string();
    assert!(stats.contains("accepted: 1,"), "{stats}");
    assert!(k.send(id, b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n", false));
    let t = Instant::now();
    next();
    assert!(t.elapsed() < MS(10_000), "{:?}", t.elapsed());
    k.stop(Duration::ZERO);
}

fn stat(k: &Kernel, name: &str) -> u64 {
    let all = k.stats().to_string();
    let rest = all.split(&format!("{name}: ")).nth(1).expect(name);
    let digits = rest.split(|c: char| !c.is_ascii_digit());
    digits.into_iter().next().unwrap().parse().expect(name)
}

fn is_free(k: &Kernel) -> bool {
    matches!(k.next(MS(50)).unwrap(), Next::Timeout)
}

/// A process that leaves clients to others and then fails answers what it has and sleeps. It does
/// not go on asking whether it is its turn.
#[test]
fn a_failing_process_does_not_spin() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    let opts = Options {
        turn: Some(MS(50)),
        leaves_clients: true,
        ..Options::default()
    };
    let k = Kernel::open(l, None, opts).unwrap();
    let ask = || {
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        s
    };
    let _first = ask();
    assert!(matches!(k.next(MS(20_000)).unwrap(), Next::Request(_)));
    thread::sleep(MS(20));
    // A slow machine may sleep through the turn, and then it has taken the client.
    let mut left = Vec::new();
    loop {
        let taken = stat(&k, "accepted");
        left.push(ask());
        thread::sleep(MS(20));
        if stat(&k, "accepted") == taken {
            break;
        }
        assert!(left.len() < 100, "it never leaves a client to others");
    }
    let before = stat(&k, "wakeups");
    k.fail();
    let woken = stat(&k, "wakeups") - before;
    assert!(woken < 200, "{woken} times");
}

/// One listener for two processes. The first is stuck in a request, or has no room: the second
/// gets the clients, also when it is busy itself for a moment.
#[test]
fn clients_go_where_they_are_served() {
    for full in [false, true] {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let open = |max_connections| {
            let opts = Options {
                turn: Some(MS(1)),
                max_connections,
                ..Options::default()
            };
            Kernel::open(l.try_clone().unwrap(), None, opts).unwrap()
        };
        let a = open(if full { 1 } else { 1_000 });
        let ask = || {
            let mut s = TcpStream::connect(addr).unwrap();
            s.set_read_timeout(Some(MS(20_000))).unwrap();
            s.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
            s
        };
        let reply = b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n";
        let mut first = ask();
        let Next::Request(id) = a.next(MS(20_000)).unwrap() else {
            panic!("no request");
        };
        if full {
            // Its only place is taken by a client that says nothing more.
            assert!(a.send(id, reply, false));
            response(&mut first);
            assert!(is_free(&a));
        } else {
            thread::sleep(MS(900));
        }
        let b = open(1_000);
        let done = std::sync::atomic::AtomicBool::new(false);
        thread::scope(|s| {
            s.spawn(|| {
                while !done.load(std::sync::atomic::Ordering::SeqCst) {
                    if let Next::Request(id) = b.next(MS(20)).unwrap() {
                        thread::sleep(MS(5));
                        b.send(id, reply, false);
                    }
                }
            });
            let clients: Vec<_> = (0..4)
                .map(|_| {
                    s.spawn(|| {
                        for _ in 0..10 {
                            assert!(response(&mut ask()).0.contains(" 200 "));
                        }
                    })
                })
                .collect();
            let all = clients.into_iter().map(|c| c.join());
            let bad = all.filter(Result::is_err).count();
            done.store(true, std::sync::atomic::Ordering::SeqCst);
            assert_eq!(bad, 0, "full: {full}");
        });
        assert_eq!(stat(&a, "accepted"), 1, "full: {full}");
        a.stop(Duration::ZERO);
        b.stop(Duration::ZERO);
    }
}

/// A process that has work, or no room, and nobody else to take the clients it leaves to others:
/// it takes them itself after a while, or tells them that there is no room.
#[test]
fn clients_that_nobody_takes_are_not_forgotten() {
    for full in [false, true] {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let opts = Options {
            turn: Some(MS(1)),
            max_connections: if full { 1 } else { 1_000 },
            ..Options::default()
        };
        let k = Kernel::open(l, None, opts).unwrap();
        let ask = || {
            let mut s = TcpStream::connect(addr).unwrap();
            s.set_read_timeout(Some(MS(20_000))).unwrap();
            s.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
            s
        };
        let _first = ask();
        assert!(matches!(k.next(MS(20_000)).unwrap(), Next::Request(_)));
        for nth in 2..5 {
            thread::sleep(MS(30));
            let mut other = ask();
            if full {
                assert!(response(&mut other).0.contains(" 503 "));
            }
            let t = Instant::now();
            while stat(&k, "accepted") < nth {
                assert!(t.elapsed() < MS(10_000), "full: {full}, client {nth}");
                thread::sleep(MS(2));
            }
        }
        k.stop(Duration::ZERO);
    }
}

/// Four processes on one listener, all with a little to do. A client that arrives when two of them
/// want it is served by one, and the other does not wait inside the system for the next client.
#[test]
fn nobody_waits_for_a_client_that_another_took() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    let open = |_| {
        let opts = Options {
            turn: Some(MS(1)),
            ..Options::default()
        };
        Kernel::open(l.try_clone().unwrap(), None, opts).unwrap()
    };
    let kernels: Vec<_> = (0..4).map(open).collect();
    let done = std::sync::atomic::AtomicBool::new(false);
    let lost = thread::scope(|s| {
        for (i, k) in (1..).zip(&kernels) {
            let done = &done;
            s.spawn(move || {
                let mut n: u64 = i;
                while !done.load(Ordering::SeqCst) {
                    let Next::Request(id) = k.next(MS(100)).unwrap() else {
                        continue;
                    };
                    n = n
                        .wrapping_mul(6_364_136_223_846_793_005)
                        .wrapping_add(1_442_695_040_888_963_407);
                    let (t, work) = (Instant::now(), Duration::from_micros((n >> 33) % 3000));
                    while t.elapsed() < work {
                        std::hint::spin_loop();
                    }
                    k.send(id, b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n", false);
                }
            });
        }
        let ask = || {
            let mut c = TcpStream::connect(addr).unwrap();
            c.set_read_timeout(Some(MS(10_000))).unwrap();
            c.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
            // Nobody else comes until all of them have their answers.
            let answered = matches!(c.read(&mut [0; 200]), Ok(n) if n > 0);
            // Resets the connection. A system keeps the port of one that ends properly for a while,
            // and this test would use up all of them.
            let _ = socket2::SockRef::from(&c).set_linger(Some(Duration::ZERO));
            answered
        };
        let (start, mut lost) = (Instant::now(), 0);
        for _ in 0..400 {
            if start.elapsed() > MS(10_000) || lost > 0 {
                break;
            }
            let all: Vec<_> = (0..8).map(|_| s.spawn(ask)).collect();
            lost += all
                .into_iter()
                .map(|t| t.join())
                .filter(|r| !matches!(r, Ok(true)))
                .count();
        }
        done.store(true, Ordering::SeqCst);
        lost
    });
    if lost > 0 {
        // One that waits inside the system cannot be stopped.
        std::mem::forget(kernels);
        panic!("{lost} clients got no answer");
    }
}

#[test]
fn idle_and_half_sent_clients_do_not_delay_others() {
    let srv = Server::start(Options::default());
    let mut quiet: Vec<_> = (0..300).map(|_| srv.connect()).collect();
    for s in quiet.iter_mut().take(100) {
        s.write_all(b"GET / HT").unwrap();
    }
    for s in quiet.iter_mut().skip(200) {
        s.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        response(s);
    }
    let t = Instant::now();
    for _ in 0..20 {
        assert!(srv.get("/").ends_with("hello"));
    }
    assert!(t.elapsed() < MS(1500), "20 requests took {:?}", t.elapsed());
    srv.settles("only the quiet ones left", |k| k.open_connections() == 300);
}

#[test]
fn an_idle_server_sleeps() {
    let srv = Server::start(Options::default());
    let mut held: Vec<_> = (0..50).map(|_| srv.connect()).collect();
    for s in &mut held {
        s.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        response(s);
    }
    thread::sleep(MS(50));
    let before = srv.kernel.wakeups();
    thread::sleep(MS(600));
    let woke = srv.kernel.wakeups() - before;
    assert!(woke <= 2, "{woke} wake-ups while nothing happened");
}

#[test]
fn a_dripping_client_gets_408_and_a_silent_one_is_closed() {
    let srv = Server::start(Options {
        read_timeout: MS(400),
        idle_timeout: MS(400),
        ..Options::default()
    });
    // One byte at a time never extends the deadline of the request head.
    let mut slow = srv.connect();
    let t = Instant::now();
    let drip = slow.try_clone().unwrap();
    let dripper = thread::spawn(move || {
        for b in b"GET / HTTP/1.1\r\nHost: x\r\nX-Long: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" {
            if (&drip).write_all(&[*b]).is_err() {
                return;
            }
            thread::sleep(MS(50));
        }
    });
    let reply = text(&mut slow);
    assert!(reply.starts_with("HTTP/1.1 408 "), "{reply}");
    assert!(t.elapsed() < MS(1500), "{:?}", t.elapsed());
    drop(slow);
    dripper.join().unwrap();
    // Nothing sent at all, or nothing after a response: closed without a word.
    assert_eq!(text(&mut srv.connect()), "");
    let mut s = srv.connect();
    s.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    assert_eq!(text(&mut s).matches("HTTP/1.1").count(), 1);
    // A body that stalls.
    let mut s = srv.connect();
    s.write_all(b"POST /echo HTTP/1.1\r\nHost: x\r\nContent-Length: 10\r\n\r\nabc")
        .unwrap();
    assert!(text(&mut s).starts_with("HTTP/1.1 408 "));
    srv.settles("all closed", |k| k.open_connections() == 0);
}

#[test]
fn a_client_that_never_reads_is_bounded_and_dropped() {
    let srv = Server::start(Options {
        write_timeout: MS(500),
        ..Options::default()
    });
    let mut s = srv.connect();
    // Twenty pipelined 8 MiB responses; only the first may ever be produced.
    for _ in 0..20 {
        s.write_all(b"GET /big/8388608 HTTP/1.1\r\nHost: x\r\n\r\n")
            .unwrap();
    }
    srv.settles("response queued", |k| k.buffered() > 1 << 20);
    assert!(
        srv.get("/").ends_with("hello"),
        "others are served meanwhile"
    );
    assert!(srv.kernel.buffered() < 9 << 20, "{}", srv.kernel.buffered());
    srv.settles("dropped", |k| {
        k.open_connections() == 0 && k.buffered() == 0
    });
}

#[test]
fn a_slow_but_steady_reader_gets_everything() {
    let srv = Server::start(Options {
        write_timeout: MS(400),
        ..Options::default()
    });
    let mut s = srv.connect();
    s.write_all(b"GET /big/20000000 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
        .unwrap();
    let (mut got, mut buf) = (0, vec![0u8; 1 << 20]);
    let t = Instant::now();
    loop {
        match s.read(&mut buf).expect("read") {
            0 => break,
            n => got += n,
        }
        thread::sleep(MS(20));
    }
    assert!(got > 20_000_000, "{got}");
    assert!(
        t.elapsed() > MS(400),
        "must outlast one write window to prove anything"
    );
}

#[test]
fn oversized_headers_are_answered_not_reset() {
    let srv = Server::start(Options {
        max_header: 8192,
        ..Options::default()
    });
    let mut s = srv.connect();
    s.write_all(b"GET / HTTP/1.1\r\nHost: x\r\nX: ").unwrap();
    // Keep sending after the limit: the reply must survive the unread input.
    let _ = s.write_all(&vec![b'a'; 2_000_000]);
    let reply = text(&mut s);
    assert!(reply.starts_with("HTTP/1.1 431 "), "{reply}");
}

#[test]
fn pipelined_requests_are_answered_in_order_and_do_not_starve_others() {
    let srv = Server::start(Options::default());
    let mut wire = Vec::new();
    for i in 0..200 {
        write!(wire, "GET /n/{i} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    }
    let mut s = srv.connect();
    s.write_all(&wire).unwrap();
    for i in 0..200 {
        assert_eq!(response(&mut s).1, i.to_string().as_bytes());
    }
    // The same bytes cut into tiny pieces.
    let mut s = srv.connect();
    s.set_nodelay(true).unwrap();
    for part in wire[..600].chunks(1) {
        s.write_all(part).unwrap();
    }
    for i in 0..10 {
        assert_eq!(response(&mut s).1, i.to_string().as_bytes());
    }
    // Thirty slow requests from one client take 600 ms; a second client waits for one of them.
    let mut hog = srv.connect();
    hog.write_all(
        "GET /slow/20 HTTP/1.1\r\nHost: x\r\n\r\n"
            .repeat(30)
            .as_bytes(),
    )
    .unwrap();
    thread::sleep(MS(30));
    let t = Instant::now();
    assert!(srv.get("/").ends_with("hello"));
    assert!(t.elapsed() < MS(200), "starved for {:?}", t.elapsed());
}

#[test]
fn abrupt_resets_leak_nothing() {
    let srv = Server::start(Options::default());
    for i in 0..300 {
        let mut s = srv.connect();
        if i % 3 > 0 {
            s.write_all(b"GET /big/100000 HTTP/1.1\r\nHost: x\r\n\r\n")
                .unwrap();
        }
        if i % 3 > 1 {
            s.write_all(b"POST /echo HTTP/1.1\r\nContent-Length: 99\r\n\r\n")
                .unwrap();
        }
        // Zero linger turns close into a reset.
        socket2::SockRef::from(&s)
            .set_linger(Some(Duration::ZERO))
            .unwrap();
    }
    srv.settles("no connections", |k| {
        k.open_connections() == 0 && k.buffered() == 0
    });
    assert!(srv.get("/").ends_with("hello"));
}

#[test]
fn expect_continue_is_sent_before_the_body() {
    let srv = Server::start(Options::default());
    let mut s = srv.connect();
    s.write_all(
        b"POST /echo HTTP/1.1\r\nHost: x\r\nExpect: 100-continue\r\nContent-Length: 4\r\n\r\n",
    )
    .unwrap();
    assert!(response(&mut s).0.starts_with("HTTP/1.1 100 Continue"));
    s.write_all(b"\0\x01\xff\n").unwrap();
    assert_eq!(response(&mut s).1, b"\0\x01\xff\n");
}

#[test]
fn large_binary_bodies_arrive_whole() {
    let srv = Server::start(Options::default());
    let data: Vec<u8> = (0..9_000_000u32)
        .map(|i| (i.wrapping_mul(31) >> 3) as u8)
        .collect();
    let mut s = srv.connect();
    write!(
        s,
        "POST /echo HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n",
        data.len()
    )
    .unwrap();
    s.write_all(&data).unwrap();
    assert!(response(&mut s).1 == data);
    // Chunked, with the wire form echoed by this test server.
    s.write_all(b"POST /echo HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n")
        .unwrap();
    let mut wire = Vec::new();
    for part in data[..3_000_000].chunks(9973) {
        write!(wire, "{:x}\r\n", part.len()).unwrap();
        wire.extend_from_slice(part);
        wire.extend_from_slice(b"\r\n");
    }
    wire.extend_from_slice(b"0\r\n\r\n");
    s.write_all(&wire).unwrap();
    assert!(response(&mut s).1 == wire);
}

#[test]
fn one_byte_chunks_cannot_buffer_without_limit() {
    let srv = Server::start(Options {
        max_header: 4096,
        max_body: 100_000,
        ..Options::default()
    });
    let mut s = srv.connect();
    s.write_all(b"POST /echo?reject-me HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n")
        .unwrap();
    let _ = s.write_all(&b"1\r\na\r\n".repeat(90_000));
    assert!(text(&mut s).starts_with("HTTP/1.1 400 "));
}

#[test]
fn half_closed_clients_still_get_their_answers() {
    let srv = Server::start(Options::default());
    let mut s = srv.connect();
    s.write_all(b"GET /n/1 HTTP/1.1\r\nHost: x\r\n\r\nGET /n/2 HTTP/1.1\r\nHost: x\r\n\r\nGET /n")
        .unwrap();
    s.shutdown(Shutdown::Write).unwrap();
    let all = text(&mut s);
    assert_eq!(all.matches("HTTP/1.1 200").count(), 2, "{all}");
    srv.settles("closed", |k| k.open_connections() == 0);
}

#[test]
fn above_the_connection_limit_clients_are_told_and_later_recover() {
    let srv = Server::start(Options {
        max_connections: 10,
        ..Options::default()
    });
    let mut held: Vec<_> = (0..10).map(|_| srv.connect()).collect();
    for s in &mut held {
        s.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        response(s);
    }
    let reply = srv.get("/");
    assert!(
        reply.starts_with("HTTP/1.1 503 ") && reply.contains("Retry-After"),
        "{reply}"
    );
    drop(held);
    srv.settles("slots free", |k| k.open_connections() == 0);
    assert!(srv.get("/").starts_with("HTTP/1.1 200 "));
}

#[test]
fn total_buffer_space_is_limited() {
    let srv = Server::start(Options {
        max_buffered: 4 << 20,
        ..Options::default()
    });
    let refused = AtomicU32::new(0);
    thread::scope(|t| {
        for _ in 0..12 {
            t.spawn(|| {
                let mut s = srv.connect();
                s.write_all(b"POST /echo HTTP/1.1\r\nHost: x\r\nContent-Length: 9000000\r\n\r\n")
                    .unwrap();
                let _ = s.write_all(&vec![1; 1_000_000]);
                thread::sleep(MS(300));
                s.set_nonblocking(true).unwrap();
                let mut b = [0u8; 12];
                if s.read(&mut b).is_ok() && &b == b"HTTP/1.1 503" {
                    refused.fetch_add(1, Ordering::SeqCst);
                }
            });
        }
    });
    let n = refused.load(Ordering::SeqCst);
    assert!((1..12).contains(&n), "{n} of 12 refused");
}

#[test]
fn stop_finishes_what_has_begun() {
    let srv = Server::start(Options::default());
    let mut idle = srv.connect();
    idle.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n")
        .unwrap();
    response(&mut idle);
    // A handler is running, more requests are queued, and one is only half received.
    let mut busy: Vec<_> = (0..5).map(|_| srv.connect()).collect();
    for s in &mut busy {
        s.write_all(b"GET /slow/300 HTTP/1.1\r\nHost: x\r\n\r\n")
            .unwrap();
    }
    let mut half = srv.connect();
    half.write_all(b"GET /n/9 HTTP/1.1\r\nHost: x\r\n").unwrap();
    thread::sleep(MS(40));
    let addr = srv.addr;
    let done = thread::spawn(move || srv.stop(MS(20_000)));
    assert_eq!(text(&mut idle), "", "idle connection closed at once");
    half.write_all(b"\r\n").unwrap();
    for s in busy.iter_mut().chain([&mut half]) {
        let r = text(s);
        assert!(
            r.starts_with("HTTP/1.1 200 ") && r.contains("Connection: close"),
            "{r}"
        );
    }
    assert_eq!(done.join().unwrap(), 7);
    assert!(TcpStream::connect(addr).is_err(), "the port is released");
}

#[test]
fn requests_that_waited_too_long_are_refused() {
    let srv = Server::start(Options {
        queue_timeout: MS(150),
        ..Options::default()
    });
    let mut all: Vec<_> = (0..10).map(|_| srv.connect()).collect();
    for s in &mut all {
        s.write_all(b"GET /slow/60 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
            .unwrap();
    }
    let got: Vec<_> = all.iter_mut().map(text).collect();
    let refused: Vec<_> = got.iter().filter(|r| r.contains(" 503 ")).collect();
    // A machine that oversleeps serves fewer in time, but always the first.
    assert!((3..=9).contains(&refused.len()), "{got:?}");
    for r in &refused {
        assert!(
            r.contains("Retry-After: 1") && r.ends_with("overloaded"),
            "{r}"
        );
    }
    let served = got.iter().filter(|r| r.contains(" 200 ")).count();
    assert_eq!(served + refused.len(), 10);
    // Persistent connections survive the refusal, pipelined requests and HEAD included.
    let mut busy = srv.connect();
    busy.write_all(b"GET /slow/400 HTTP/1.1\r\nHost: x\r\n\r\n")
        .unwrap();
    thread::sleep(MS(50));
    let mut kept = srv.connect();
    kept.write_all(b"HEAD / HTTP/1.1\r\nHost: x\r\n\r\nGET /n/7 HTTP/1.1\r\nHost: x\r\n\r\n")
        .unwrap();
    let (head, body) = response(&mut kept);
    assert!(
        head.starts_with("HTTP/1.1 503 ") && !head.contains("close") && body.is_empty(),
        "{head}"
    );
    assert_eq!(response(&mut kept).1, b"7");
    // Once the load is gone everything is served again.
    assert!(srv.get("/").contains(" 200 "));
}

#[test]
fn a_failed_program_answers_the_clients_it_has() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    let kernel = Kernel::open(l, None, Options::default()).unwrap();
    let send = |wire: &[u8]| {
        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(MS(20_000))).unwrap();
        s.write_all(wire).unwrap();
        s
    };
    let whole = b"GET / HTTP/1.1\r\nHost: x\r\n\r\n";
    let mut crashed = send(whole);
    assert!(matches!(kernel.next(MS(5000)), Ok(Next::Request(_))));
    let mut queued = send(whole);
    let mut idle = send(b"");
    let mut half = send(b"GET / HT");
    let t = Instant::now();
    while kernel.open_connections() < 4 {
        assert!(t.elapsed() < MS(5000));
        thread::sleep(MS(5));
    }
    thread::sleep(MS(50));
    let t = Instant::now();
    kernel.fail();
    assert!(t.elapsed() < MS(2500), "{:?}", t.elapsed());
    assert!(text(&mut crashed).starts_with("HTTP/1.1 500 "));
    let r = text(&mut queued);
    assert!(
        r.starts_with("HTTP/1.1 503 ") && r.contains("Retry-After"),
        "{r}"
    );
    drop(kernel);
    for s in [&mut idle, &mut half] {
        let mut end = Vec::new();
        let _ = s.read_to_end(&mut end);
        assert!(!end.starts_with(b"HTTP/1.1 200"));
    }
    assert!(TcpStream::connect(addr).is_err(), "the port is released");
}

#[test]
fn stop_gives_up_at_the_deadline() {
    let srv = Server::start(Options::default());
    let mut s = srv.connect();
    s.write_all(b"GET / HTTP/1.1\r\n").unwrap();
    srv.settles("accepted", |k| k.open_connections() == 1);
    let t = Instant::now();
    srv.stop(MS(200));
    assert!(
        (MS(190)..MS(1500)).contains(&t.elapsed()),
        "{:?}",
        t.elapsed()
    );
}

#[test]
fn a_detached_connection_leaves_the_loop_free() {
    let srv = Server::start(Options::default());
    let mut s = srv.connect();
    s.write_all(b"GET /upgrade HTTP/1.1\r\nHost: x\r\n\r\nearly")
        .unwrap();
    let mut buf = [0u8; 38];
    s.read_exact(&mut buf[..36]).unwrap();
    s.read_exact(&mut buf[..5]).unwrap();
    assert_eq!(&buf[..5], b"early");
    assert!(srv.get("/").ends_with("hello"));
    s.write_all(b"later").unwrap();
    s.read_exact(&mut buf[..5]).unwrap();
    assert_eq!(&buf[..5], b"later");
    srv.settles("nothing left in the kernel", |k| k.open_connections() == 0);
}

// --- TLS ---------------------------------------------------------------------------------------

struct Pki {
    dir: PathBuf,
    ca: rcgen::CertifiedIssuer<'static, rcgen::KeyPair>,
}

impl Pki {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("super-srv-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut p = rcgen::CertificateParams::new(vec![]).unwrap();
        p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let key = rcgen::KeyPair::generate().unwrap();
        let ca = rcgen::CertifiedIssuer::self_signed(p, key).unwrap();
        std::fs::write(dir.join("ca.pem"), ca.pem()).unwrap();
        Self { dir, ca }
    }

    fn path(&self, file: &str) -> String {
        self.dir.join(file).to_str().unwrap().to_string()
    }

    fn issue(&self, name: &str) {
        let key = rcgen::KeyPair::generate().unwrap();
        let p = rcgen::CertificateParams::new(vec![name.to_string()]).unwrap();
        let cert = p.signed_by(&key, &self.ca).unwrap();
        std::fs::write(self.dir.join("cert.pem"), cert.pem()).unwrap();
        std::fs::write(self.dir.join("key.pem"), key.serialize_pem()).unwrap();
    }

    fn files(&self) -> TlsFiles {
        TlsFiles {
            cert: self.path("cert.pem"),
            key: self.path("key.pem"),
            client_ca: String::new(),
        }
    }

    fn dial(&self, srv: &Server, name: &str) -> Result<tls::TlsStream, String> {
        tls::connect(srv.connect(), name, "http/1.1", &self.ca.pem(), None)
    }
}

impl Drop for Pki {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct Tls(tls::TlsStream);

impl Read for Tls {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buf)
    }
}

fn tls_server(pki: &Pki) -> Server {
    Server::start(Options {
        tls: Some(pki.files()),
        ..Options::default()
    })
}

#[test]
fn https_serves_keep_alive_pipelining_large_bodies_and_upgrades() {
    let pki = Pki::new("https");
    pki.issue("localhost");
    let srv = tls_server(&pki);
    // Connections that never finish the handshake are in nobody's way.
    let _stuck: Vec<_> = (0..50).map(|_| srv.connect()).collect();
    let mut c = Tls(pki.dial(&srv, "localhost").expect("handshake"));
    assert_eq!(c.0.info().2, "http/1.1");
    c.0.write_all(b"GET /n/1 HTTP/1.1\r\nHost: x\r\n\r\nGET /n/2 HTTP/1.1\r\nHost: x\r\n\r\n")
        .unwrap();
    assert_eq!(response(&mut c).1, b"1");
    assert_eq!(response(&mut c).1, b"2");
    let data: Vec<u8> = (0..5_000_000u32).map(|i| (i % 253) as u8).collect();
    let head = format!(
        "POST /echo HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n",
        data.len()
    );
    c.0.write_all(head.as_bytes()).unwrap();
    c.0.write_all(&data).unwrap();
    assert!(response(&mut c).1 == data);
    c.0.write_all(b"GET /upgrade HTTP/1.1\r\nHost: x\r\n\r\nearly")
        .unwrap();
    let mut buf = [0u8; 36];
    c.read_exact(&mut buf).unwrap();
    c.read_exact(&mut buf[..5]).unwrap();
    assert_eq!(&buf[..5], b"early");
    c.0.write_all(b"later").unwrap();
    c.read_exact(&mut buf[..5]).unwrap();
    assert_eq!(&buf[..5], b"later");
}

#[test]
fn a_connection_close_over_tls_ends_cleanly() {
    let pki = Pki::new("close");
    pki.issue("localhost");
    let srv = tls_server(&pki);
    let mut c = Tls(pki.dial(&srv, "localhost").unwrap());
    c.0.write_all(b"GET /big/300000 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
        .unwrap();
    // `text` panics on a stream that ends without close_notify.
    assert!(text(&mut c).len() > 300_000);
}

#[test]
fn plain_http_on_the_https_port_is_explained() {
    let pki = Pki::new("plain");
    pki.issue("localhost");
    let srv = tls_server(&pki);
    let r = srv.get("/");
    assert!(
        r.starts_with("HTTP/1.1 400 ") && r.ends_with("this port speaks HTTPS"),
        "{r}"
    );
}

#[test]
fn a_renewed_certificate_is_picked_up_and_a_broken_one_ignored() {
    let pki = Pki::new("reload");
    pki.issue("one.test");
    let srv = tls_server(&pki);
    let mut old = Tls(pki.dial(&srv, "one.test").expect("first certificate"));
    pki.issue("second.test");
    srv.settles("reload", |_| pki.dial(&srv, "second.test").is_ok());
    assert!(pki.dial(&srv, "one.test").is_err());
    old.0
        .write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n")
        .unwrap();
    assert_eq!(
        response(&mut old).1,
        b"hello",
        "open connections are not disturbed"
    );
    std::fs::write(pki.path("cert.pem"), "garbage").unwrap();
    srv.settles("error recorded", |k| {
        k.stats().to_string().contains("no CERTIFICATE")
    });
    assert!(
        pki.dial(&srv, "second.test").is_ok(),
        "the last good certificate stays"
    );
}

#[test]
fn bad_tls_files_are_reported_by_name() {
    let pki = Pki::new("bad");
    pki.issue("localhost");
    let open = |files: TlsFiles| {
        let opts = Options {
            tls: Some(files),
            ..Options::default()
        };
        Kernel::open(TcpListener::bind("127.0.0.1:0").unwrap(), None, opts)
            .err()
            .expect("must fail")
    };
    let missing = open(TlsFiles {
        cert: "/no/such.pem".into(),
        ..pki.files()
    });
    assert!(
        missing.contains("certificate file `/no/such.pem`"),
        "{missing}"
    );
    let swapped = open(TlsFiles {
        cert: pki.path("key.pem"),
        ..pki.files()
    });
    assert!(
        swapped.contains("no CERTIFICATE block") && swapped.contains("key.pem"),
        "{swapped}"
    );
    let mismatch = open(TlsFiles {
        cert: pki.path("ca.pem"),
        ..pki.files()
    });
    assert!(
        mismatch.contains("certificate and private key"),
        "{mismatch}"
    );
}
