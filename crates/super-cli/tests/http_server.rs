//! `App.serve` and the HTTP client from outside: real processes, `curl`, `openssl s_client`, raw
//! sockets. Tests that need a tool which is not installed say so and pass.

use std::collections::{BTreeMap, HashSet};
#[cfg(unix)]
use std::io::{BufRead, BufReader};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::Mutex;
#[cfg(unix)]
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};

const MS: fn(u64) -> Duration = Duration::from_millis;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixture(name: &str) -> PathBuf {
    repo()
        .join("crates/super-cli/tests/fixtures/http")
        .join(name)
}

/// Runs a fixture. `HTTP_TEST_SERVER` may name a native build of `server.sr` to test instead.
fn super_run(program: &str) -> Command {
    if let Some(native) = std::env::var_os("HTTP_TEST_SERVER").filter(|_| program == "server.sr") {
        return Command::new(native);
    }
    let mut c = Command::new(env!("CARGO_BIN_EXE_super"));
    c.env("SUPER_STD", repo().join("stdlib"))
        .arg("run")
        .arg(fixture(program))
        .arg("--");
    c
}

/// An unused port below those the system gives to outgoing connections, which could otherwise
/// take it before the server does.
fn free_addr() -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    loop {
        let n = std::process::id().wrapping_mul(16) + NEXT.fetch_add(1, Ordering::Relaxed);
        let addr = format!("127.0.0.1:{}", 20_000 + n % 12_000);
        // Asked by connecting: a listener opened here could live on for a moment in a process that
        // another test starts, and take connections meant for the server.
        if TcpStream::connect(&addr).is_err() {
            return addr;
        }
    }
}

fn has(tool: &str) -> bool {
    let found = Command::new(tool).arg("version").output().is_ok();
    if !found {
        eprintln!("skipping: `{tool}` is not installed");
    }
    found
}

struct Server {
    child: Child,
    addr: String,
}

impl Server {
    fn start(options: &[&str]) -> Self {
        Self::start_with(options, &[])
    }

    fn start_with(options: &[&str], env: &[(&str, &str)]) -> Self {
        let addr = free_addr();
        let child = super_run("server.sr")
            .envs(env.iter().copied())
            .arg(&addr)
            .args(options)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .expect("start server");
        let mut s = Self { child, addr };
        let t = Instant::now();
        while TcpStream::connect(&s.addr).is_err() {
            assert!(s.child.try_wait().unwrap().is_none(), "server ended early");
            assert!(t.elapsed() < MS(60_000), "server did not start");
            thread::sleep(MS(20));
        }
        s
    }

    fn connect(&self) -> TcpStream {
        let s = TcpStream::connect(&self.addr).unwrap();
        s.set_read_timeout(Some(MS(30_000))).unwrap();
        s
    }

    /// Send raw bytes and read until the server closes.
    fn raw(&self, wire: &[u8]) -> String {
        let mut s = self.connect();
        s.write_all(wire).unwrap();
        let mut out = Vec::new();
        if let Err(e) = s.read_to_end(&mut out) {
            let (wire, out) = (String::from_utf8_lossy(wire), String::from_utf8_lossy(&out));
            panic!("{e} after {out:?} for {wire:.300?}");
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }

    #[cfg(unix)]
    fn signal(&self, name: &str) {
        signal(self.child.id(), name);
    }

    /// Wait for the end; answers what it printed.
    fn ended(mut self) -> String {
        let t = Instant::now();
        let status = loop {
            if let Some(s) = self.child.try_wait().unwrap() {
                break s;
            }
            assert!(t.elapsed() < MS(30_000), "server did not stop");
            thread::sleep(MS(10));
        };
        let mut out = String::new();
        self.child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut out)
            .unwrap();
        assert!(status.success(), "{status}: {out}");
        out
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(unix)]
fn signal(pid: u32, name: &str) {
    let ok = Command::new("kill")
        .arg(format!("-{name}"))
        .arg(pid.to_string())
        .status()
        .unwrap();
    assert!(ok.success());
}

/// Schannel, which the `curl` of Windows uses, cannot check a CA without a revocation list.
fn curl_command() -> Command {
    let mut curl = Command::new("curl");
    if cfg!(windows) {
        curl.arg("--ssl-no-revoke");
    }
    curl
}

const NOWHERE: &str = if cfg!(windows) { "NUL" } else { "/dev/null" };

fn curl(args: &[&str]) -> Output {
    let out = curl_command()
        .args(["-sS", "--max-time", "30"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "curl {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

fn curl_text(args: &[&str]) -> String {
    String::from_utf8_lossy(&curl(args).stdout).into_owned()
}

/// Certificates made on the spot by the `openssl` command.
struct Pki {
    dir: tempfile::TempDir,
}

impl Pki {
    fn new() -> Self {
        let p = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        p.make("ca", "/CN=test ca", &[]);
        p.issue("leaf", "DNS:localhost,IP:127.0.0.1");
        p
    }

    fn path(&self, name: &str) -> String {
        self.dir.path().join(name).to_str().unwrap().to_string()
    }

    fn make(&self, name: &str, subject: &str, more: &[&str]) {
        let out = Command::new("openssl")
            .args([
                "req",
                "-x509",
                "-newkey",
                "ec",
                "-pkeyopt",
                "ec_paramgen_curve:prime256v1",
            ])
            .args(["-nodes", "-days", "2", "-subj", subject])
            .args(["-keyout", &self.path(&format!("{name}.key"))])
            .args(["-out", &self.path(&format!("{name}.pem"))])
            .args(more)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn issue(&self, name: &str, alt_names: &str) {
        let (san, ca, key) = (
            format!("subjectAltName={alt_names}"),
            self.path("ca.pem"),
            self.path("ca.key"),
        );
        let plain = "basicConstraints=critical,CA:FALSE";
        let more = [
            "-addext", &san, "-addext", plain, "-CA", &ca, "-CAkey", &key,
        ];
        self.make(name, "/CN=leaf", &more);
    }

    fn options(&self) -> [String; 2] {
        [
            format!("cert={}", self.path("leaf.pem")),
            format!("key={}", self.path("leaf.key")),
        ]
    }
}

#[test]
fn curl_talks_to_the_server_while_others_dawdle() {
    if !has("curl") {
        return;
    }
    let srv = Server::start(&["read=2000"]);
    let mut idle: Vec<_> = (0..200).map(|_| srv.connect()).collect();
    for s in idle.iter_mut().take(100) {
        s.write_all(b"GET /ping HT").unwrap();
    }
    let t = Instant::now();
    assert_eq!(curl_text(&[&srv.url("/ping")]), "pong");
    assert!(t.elapsed() < MS(1500), "blocked for {:?}", t.elapsed());

    // Binary bodies in both framings; curl waits for `100 Continue` before the larger one.
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("data");
    let data: Vec<u8> = (0..3_000_000u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect();
    std::fs::write(&file, &data).unwrap();
    let body = format!("@{}", file.display());
    let echo = srv.url("/echo");
    let binary = "Content-Type: application/octet-stream";
    let out = curl(&[
        "-H",
        binary,
        "--data-binary",
        &body,
        "-v",
        "--expect100-timeout",
        "20",
        &echo,
    ]);
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(out.stdout == data, "{} bytes back\n{log}", out.stdout.len());
    assert!(log.contains("< HTTP/1.1 100 Continue"), "{log}");
    let chunked = curl(&[
        "-H",
        "Transfer-Encoding: chunked",
        "-H",
        binary,
        "--data-binary",
        &body,
        &echo,
    ]);
    assert!(chunked.stdout == data);
    assert_eq!(curl(&[&srv.url("/big/8000000")]).stdout.len(), 8_000_000);

    // Two transfers on one connection, HEAD, and a missing page.
    let ping = srv.url("/ping");
    let twice = curl_text(&["-w", "%{num_connects} ", &ping, &ping]);
    assert_eq!(twice, "pong1 pong0 ");
    let head = curl_text(&["-I", &ping]);
    assert!(
        head.starts_with("HTTP/1.1 200 OK\r\n") && head.contains("Content-Length: 4\r\n"),
        "{head}"
    );
    assert_eq!(
        curl_text(&["-o", NOWHERE, "-w", "%{http_code}", &srv.url("/none")]),
        "404"
    );

    // An event stream runs for 450 ms beside other requests.
    let events = srv.url("/events");
    let stream = thread::spawn(move || curl_text(&["-N", &events]));
    thread::sleep(MS(100));
    let t = Instant::now();
    assert_eq!(curl_text(&[&ping]), "pong");
    assert!(t.elapsed() < MS(300) || !stream.is_finished());
    assert_eq!(stream.join().unwrap().matches("event: tick\n").count(), 3);
}

/// Handlers that own their connection wait without keeping others from starting.
#[test]
fn many_takeover_handlers_wait_at_once() {
    let srv = Server::start(&[]);
    let mut open: Vec<_> = (0..300).map(|_| srv.connect()).collect();
    for s in &mut open {
        s.write_all(
            b"GET /ws HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
              Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n",
        )
        .unwrap();
    }
    // All are answered while none has ended.
    for s in &mut open {
        let mut head = [0u8; 12];
        s.read_exact(&mut head).unwrap();
        assert_eq!(&head, b"HTTP/1.1 101");
    }
    let events = srv.raw(b"GET /events HTTP/1.1\r\nHost: x\r\n\r\n");
    assert!(events.contains("data: n 2"), "{events}");
    // A failing one ends its connection and nothing else.
    assert_eq!(srv.raw(b"GET /lost HTTP/1.1\r\nHost: x\r\n\r\n"), "");
    assert!(
        srv.raw(b"GET /ping HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
            .ends_with("pong")
    );
}

/// Every client of a server that crashes gets an answer, and with `restart_on_crash` the next
/// ones wait for the new server instead of finding the port closed.
#[test]
fn a_crash_is_answered_and_the_server_starts_again() {
    let get = |s: &mut TcpStream, path: &str| {
        write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    };
    let rest = |mut s: TcpStream| {
        let mut text = String::new();
        s.read_to_string(&mut text).unwrap();
        text
    };
    let mut alone = Server::start(&[]);
    let mut s = alone.connect();
    get(&mut s, "/crash");
    assert!(rest(s).starts_with("HTTP/1.1 500 "));
    assert!(!alone.child.wait().unwrap().success());

    let srv = Server::start(&["restart=1"]);
    let supervisor = srv.child.id().to_string();
    let mut before = String::new();
    // More often than a server may fail before it has started once.
    for round in 0..7 {
        let pid = curl_text(&[&srv.url("/pid")]);
        assert!(pid != before && pid != supervisor, "{pid}");
        before = pid;
        let mut slow = srv.connect();
        get(&mut slow, "/slow/300");
        thread::sleep(MS(100));
        let (mut crash, mut queued) = (srv.connect(), srv.connect());
        get(&mut crash, if round % 3 == 1 { "/deep" } else { "/crash" });
        thread::sleep(MS(50));
        get(&mut queued, "/ping");
        assert!(rest(crash).starts_with("HTTP/1.1 500 "));
        let queued = rest(queued);
        assert!(queued.starts_with("HTTP/1.1 503 "), "{queued}");
        drop(slow);
        // Connects at once, although the new server may not run yet.
        assert_eq!(curl_text(&[&srv.url("/ping")]), "pong");
    }
}

/// How many requests with work in them each worker answers in `time`, counted from when all of them
/// have started. The port is open before that.
fn work_done(workers: usize, time: Duration, share: &str) -> Vec<usize> {
    let srv = Server::start_with(
        &[&format!("workers={workers}")],
        &[("SUPER_HTTP_SHARE", share)],
    );
    let ask = |n: usize| {
        // A connection each: that is what the system spreads over the workers.
        let r = srv.raw(
            format!("GET /work/{n} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").as_bytes(),
        );
        assert!(r.starts_with("HTTP/1.1 200 "), "{r}");
        let body = r.rsplit("\r\n\r\n").next().unwrap();
        body.split(' ').next().unwrap().to_owned()
    };
    let (started, mut answered) = (Instant::now(), HashSet::new());
    while answered.len() < workers {
        assert!(started.elapsed() < MS(60_000), "{answered:?}");
        thread::scope(|s| {
            let all: Vec<_> = (0..workers * 2).map(|_| s.spawn(|| ask(300_000))).collect();
            answered.extend(all.into_iter().map(|t| t.join().unwrap()));
        });
    }
    let until = Instant::now() + time;
    let done = Mutex::new(BTreeMap::<String, usize>::new());
    thread::scope(|s| {
        for _ in 0..workers * 4 {
            s.spawn(|| {
                while Instant::now() < until {
                    let pid = ask(3_000_000);
                    *done.lock().unwrap().entry(pid).or_default() += 1;
                }
            });
        }
    });
    done.into_inner().unwrap().into_values().collect()
}

/// How many times the arithmetic of one thread `threads` of them do on this machine right now,
/// without a server.
fn machine_gives(threads: usize) -> f64 {
    let work = |threads: usize| -> u64 {
        let until = Instant::now() + MS(700);
        thread::scope(|s| {
            let all: Vec<_> = (0..threads)
                .map(|_| {
                    s.spawn(move || {
                        let (mut x, mut rounds) = (1u64, 0);
                        while Instant::now() < until {
                            for i in 0..100_000u64 {
                                x = std::hint::black_box(x.wrapping_mul(31).wrapping_add(i));
                            }
                            rounds += 1;
                        }
                        rounds
                    })
                })
                .collect();
            all.into_iter().map(|t| t.join().unwrap()).sum()
        })
    };
    let one = work(1).max(1);
    work(threads) as f64 / one as f64
}

/// Measures speed, so it only runs when asked for (as CI does). Other programs can take processors
/// away, also from a virtual machine that does not see them. So the workers are compared with what
/// the machine gives to plain threads, measured before and after each round, and one lucky round is
/// not enough. Nothing can be said only if the machine does not even give those a second core.
#[test]
#[ignore = "measures speed"]
fn workers_use_several_cores() {
    let cores = thread::available_parallelism().map_or(1, usize::from);
    let workers = cores.min(4);
    // With a listener each, where the system spreads clients over them, and with one for all.
    for share in ["", "inherit"] {
        let (mut good, mut slow) = (0, 0);
        let mut before = machine_gives(workers);
        for _ in 0..12 {
            let one: usize = work_done(1, MS(4000), share).iter().sum();
            let each = work_done(workers, MS(4000), share);
            let all: usize = each.iter().sum();
            let times = all as f64 / one as f64;
            let after = machine_gives(workers);
            println!(
                "{cores} cores: 1 worker {one} requests, {workers} workers {all} {each:?}: \
                 {times:.2} times, plain threads {before:.2} and {after:.2} {share}"
            );
            let gives = before.min(after).min(workers as f64);
            before = after;
            if gives > workers as f64 * 0.7 {
                assert_eq!(each.len(), workers, "{each:?}");
                // The system does the spreading in the other case.
                let fair = all / workers;
                assert!(
                    share != "inherit" || each.iter().all(|n| *n > fair / 2),
                    "{each:?}"
                );
            }
            if times > gives * 0.7 && times > 1.4 {
                good += 1;
            } else if gives > 1.5 {
                slow += 1;
            }
            if good == 2 || slow == 4 {
                break;
            }
        }
        if good < 2 && slow < 2 {
            println!("NOT MEASURED: this machine does not have a second core to give {share}");
            continue;
        }
        assert!(
            good == 2,
            "too slow for {workers} workers in {slow} rounds, and fast enough in {good}"
        );
    }
}

#[test]
fn too_much_load_is_refused_in_time() {
    let srv = Server::start(&["queue=200"]);
    let mut all: Vec<_> = (0..12).map(|_| srv.connect()).collect();
    for s in &mut all {
        s.write_all(b"GET /slow/100 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
            .unwrap();
    }
    let mut counts = [0; 2];
    for mut s in all {
        let mut text = String::new();
        s.read_to_string(&mut text).unwrap();
        counts[usize::from(text.starts_with("HTTP/1.1 503 "))] += 1;
    }
    // The first one is served at once; a slow machine may not come to the second in time.
    assert!(counts[0] >= 1 && counts[1] >= 5, "{counts:?}");
}

#[test]
fn ambiguous_messages_are_refused_and_never_split() {
    let srv = Server::start(&["header=8192", "body=1000"]);
    let hidden = "GET /n/hidden HTTP/1.1\r\nHost: x\r\n\r\n";
    let cases = [
        (
            "both framings",
            "Content-Length: 4\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
        ),
        (
            "two lengths",
            "Content-Length: 0\r\nContent-Length: 5\r\n\r\n",
        ),
        (
            "same length twice",
            "Content-Length: 0\r\nContent-Length: 0\r\n\r\n",
        ),
        ("length list", "Content-Length: 0, 5\r\n\r\n"),
        ("signed length", "Content-Length: +0\r\n\r\n"),
        ("negative length", "Content-Length: -1\r\n\r\n"),
        ("hex length", "Content-Length: 0x5\r\n\r\n"),
        (
            "two codings",
            "Transfer-Encoding: chunked\r\nTransfer-Encoding: identity\r\n\r\n0\r\n\r\n",
        ),
        (
            "coding list",
            "Transfer-Encoding: gzip, chunked\r\n\r\n0\r\n\r\n",
        ),
        (
            "empty coding",
            "Transfer-Encoding:\r\nContent-Length: 3\r\n\r\nabc",
        ),
        (
            "space before colon",
            "Transfer-Encoding : chunked\r\n\r\n0\r\n\r\n",
        ),
        (
            "chunk size sign",
            "Transfer-Encoding: chunked\r\n\r\n+0\r\n\r\n",
        ),
        (
            "chunk size prefix",
            "Transfer-Encoding: chunked\r\n\r\n0x0\r\n\r\n",
        ),
        (
            "chunk size too big",
            "Transfer-Encoding: chunked\r\n\r\nffffffffffffffff1\r\n\r\n",
        ),
        (
            "chunk without end",
            "Transfer-Encoding: chunked\r\n\r\n1\r\nabc\r\n0\r\n\r\n",
        ),
        (
            "chunk line feed",
            "Transfer-Encoding: chunked\r\n\r\n0\n\r\n",
        ),
        ("folded header", "X: a\r\n Content-Length: 5\r\n\r\n"),
        ("lone line feed", "X: a\nContent-Length: 5\r\n\r\n"),
        ("lone return", "X: a\rContent-Length: 5\r\n\r\n"),
        ("nul", "X: a\0b\r\n\r\n"),
        ("no colon", "nonsense\r\n\r\n"),
        ("second host", "Host: y\r\n\r\n"),
    ];
    for (what, rest) in cases {
        let r = srv.raw(format!("POST /echo HTTP/1.1\r\nHost: x\r\n{rest}{hidden}").as_bytes());
        assert!(
            r.starts_with("HTTP/1.1 400 ") || r.starts_with("HTTP/1.1 501 "),
            "{what}: {r}"
        );
        assert_eq!(r.matches("HTTP/1.1 ").count(), 1, "{what}: {r}");
        assert!(
            r.contains("Connection: close") && !r.contains("hidden"),
            "{what}: {r}"
        );
    }
    let status = |wire: String| {
        srv.raw(wire.as_bytes())
            .split(' ')
            .nth(1)
            .unwrap_or("")
            .to_string()
    };
    assert_eq!(status("GET /ping HTTP/1.1\r\n\r\n".into()), "400");
    assert_eq!(
        status("GET /ping HTTP/3.0\r\nHost: x\r\n\r\n".into()),
        "505"
    );
    assert_eq!(status("GET /a b HTTP/1.1\r\nHost: x\r\n\r\n".into()), "400");
    let long = "a".repeat(20_000);
    assert_eq!(
        status(format!(
            "GET /ping HTTP/1.1\r\nHost: x\r\nX: {long}\r\n\r\n"
        )),
        "431"
    );
    assert_eq!(
        status("POST /echo HTTP/1.1\r\nHost: x\r\nContent-Length: 1001\r\n\r\n".into()),
        "413"
    );
    let chunk = format!("400\r\n{}\r\n0\r\n\r\n", "b".repeat(1024));
    let head = "POST /echo HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n";
    assert_eq!(status(format!("{head}{chunk}")), "413");

    // Correct messages, sent together, are all answered in order.
    let good = format!(
        "GET /n/1 HTTP/1.1\r\nHost: x\r\n\r\n{head}3;ext=1\r\nabc\r\n0\r\nTrailer: t\r\n\r\n\
         POST /echo HTTP/1.1\r\nHost: x\r\nContent-Length: 2\r\n\r\nde\
         GET /n/4 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n{hidden}"
    );
    let r = srv.raw(good.as_bytes());
    let bodies: Vec<_> = r
        .split("\r\n\r\n")
        .skip(1)
        .map(|b| b.split("HTTP/1.1").next().unwrap())
        .collect();
    assert_eq!(bodies, ["1", "abc", "de", "4"], "{r}");
}

#[cfg(unix)]
#[test]
fn a_stop_signal_finishes_running_requests() {
    let srv = Server::start(&[]);
    let mut idle = srv.connect();
    let mut running = srv.connect();
    running
        .write_all(b"GET /slow/2000 HTTP/1.1\r\nHost: x\r\n\r\n")
        .unwrap();
    let mut queued = srv.connect();
    queued
        .write_all(b"GET /n/7 HTTP/1.1\r\nHost: x\r\n\r\n")
        .unwrap();
    thread::sleep(MS(200));
    let t = Instant::now();
    srv.signal("TERM");
    let mut text = String::new();
    running.read_to_string(&mut text).unwrap();
    assert!(
        text.ends_with("slept") && text.contains("Connection: close"),
        "{text}"
    );
    text.clear();
    queued.read_to_string(&mut text).unwrap();
    assert!(text.ends_with("\r\n\r\n7"), "{text}");
    text.clear();
    let _ = idle.read_to_string(&mut text);
    assert_eq!(text, "");
    assert_eq!(srv.ended(), "handled 2\n");
    assert!(t.elapsed() < MS(5000), "{:?}", t.elapsed());
}

#[cfg(unix)]
#[test]
fn a_stop_under_load_loses_no_accepted_request() {
    let srv = Server::start(&[]);
    let addr = srv.addr.clone();
    let stopped = Arc::new(AtomicBool::new(false));
    let clients: Vec<_> = (0..16)
        .map(|_| {
            let (addr, stopped) = (addr.clone(), Arc::clone(&stopped));
            thread::spawn(move || {
                let mut done = 0;
                let ask = b"GET /ping HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n";
                while let Ok(mut s) = TcpStream::connect(&addr) {
                    let mut r = String::new();
                    if s.write_all(ask).is_err()
                        || s.read_to_string(&mut r).is_err()
                        || r.is_empty()
                    {
                        // The system had completed this connection, but the server closed the port
                        // before accepting it.
                        assert!(
                            stopped.load(Ordering::SeqCst),
                            "lost a request after {done}"
                        );
                        break;
                    }
                    assert!(r.ends_with("pong"), "after {done}: {r:?}");
                    done += 1;
                }
                done
            })
        })
        .collect();
    thread::sleep(MS(700));
    stopped.store(true, Ordering::SeqCst);
    let t = Instant::now();
    srv.signal("INT");
    let served: usize = clients.into_iter().map(|c| c.join().unwrap()).sum();
    assert!(served > 50);
    assert!(t.elapsed() < MS(5000), "stopping took {:?}", t.elapsed());
    assert_eq!(srv.ended(), format!("handled {served}\n"));
}

#[test]
fn https_with_curl_openssl_and_the_super_client() {
    if !has("curl") || !has("openssl") {
        return;
    }
    let pki = Pki::new();
    let [cert, key] = pki.options();
    let plain = free_addr();
    let srv = Server::start(&[&cert, &key, &format!("redirect={plain}")]);
    let port = srv.addr.rsplit_once(':').unwrap().1.to_string();
    let base = format!("https://localhost:{port}");
    let ca = pki.path("ca.pem");
    let https = [
        "--cacert",
        &ca,
        "--resolve",
        &format!("localhost:{port}:127.0.0.1"),
    ];

    let who = curl_text(&[&https[..], &[&format!("{base}/who")]].concat());
    assert!(who.starts_with("https 127.0.0.1:"), "{who}");
    let refused = curl_command()
        .args(["-sS", &format!("https://{}/ping", srv.addr)])
        .output()
        .unwrap();
    assert!(
        !refused.status.success(),
        "curl must not trust an unknown authority"
    );
    // Plain HTTP on the second port leads to the same path over HTTPS.
    let from = format!(
        "http://localhost:{}/n/5?a=b",
        plain.rsplit_once(':').unwrap().1
    );
    let args = [
        &https[..],
        &["-L", "-w", " %{num_redirects} %{scheme}", &from],
    ]
    .concat();
    assert_eq!(curl_text(&args).to_lowercase(), "5 1 https");

    let mut s_client = Command::new("openssl")
        .args([
            "s_client",
            "-connect",
            &srv.addr,
            "-servername",
            "localhost",
            "-CAfile",
            &ca,
        ])
        .args(["-verify_return_error", "-alpn", "h2,http/1.1", "-ign_eof"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let ask = b"GET /ping HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";
    s_client.stdin.as_mut().unwrap().write_all(ask).unwrap();
    let out = s_client.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("ALPN protocol: http/1.1"), "{text}");
    assert!(
        text.contains("TLSv1.3") && text.contains("Verify return code: 0 (ok)"),
        "{text}"
    );
    assert!(text.contains("\r\n\r\npong"), "{text}");

    // Super's own client: verified by an extra CA, refused without it, wss, connection reuse.
    let wss = format!("wss://localhost:{port}/ws");
    let ping = format!("{base}/ping");
    let run = |ca: &str, urls: &[&str]| {
        let out = super_run("client.sr").arg(ca).args(urls).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr)
    };
    let big = format!("{base}/big/3000000");
    let out = run(&ca, &[&ping, &big, &from, &wss]);
    assert_eq!(
        out,
        "200 4 pong\n200 3000000 …\n200 1 5\nhttps:grüße 3\nidle 2\n"
    );
    let out = run("-", &[&ping, &wss]);
    assert_eq!(out.matches("UnknownIssuer").count(), 2, "{out}");
}

#[test]
fn https_client_certificates_and_renewal() {
    if !has("openssl") {
        return;
    }
    let pki = Pki::new();
    pki.issue("alice", "DNS:alice");
    let [cert, key] = pki.options();
    let ca = pki.path("ca.pem");
    let srv = Server::start(&[&cert, &key, &format!("client_ca={ca}")]);
    let (crt, own) = (pki.path("alice.pem"), pki.path("alice.key"));
    // The answer to a request for `/ping` from a server that must be `name`.
    let ping = |name: &str, identity: &[&str]| {
        let mut client = Command::new("openssl")
            .args(["s_client", "-quiet", "-connect", &srv.addr, "-CAfile", &ca])
            .args(["-servername", name, "-verify_hostname", name])
            .arg("-verify_return_error")
            .args(identity)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let ask = b"GET /ping HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n";
        // It may have given up already.
        let _ = client.stdin.as_mut().unwrap().write_all(ask);
        let out = client.wait_with_output().unwrap().stdout;
        String::from_utf8_lossy(&out).into_owned()
    };
    let alice = ["-cert", &crt, "-key", &own];
    let answer = ping("localhost", &alice);
    assert!(answer.ends_with("\r\n\r\npong"), "{answer}");
    assert_eq!(
        ping("localhost", &[]),
        "",
        "a client certificate is required"
    );
    assert_eq!(ping("renewed.test", &alice), "", "not yet its name");

    // Renewed for another name: picked up within seconds, no restart.
    pki.issue("leaf", "DNS:renewed.test");
    let t = Instant::now();
    while !ping("renewed.test", &alice).ends_with("pong") {
        assert!(t.elapsed() < MS(10_000), "the new certificate is not used");
        thread::sleep(MS(100));
    }
}

#[test]
fn unusable_tls_files_stop_the_start() {
    let out = super_run("server.sr")
        .args([&free_addr(), "cert=/no/such.pem", "key=/no/such.key"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("failed: http: ") && text.contains("/no/such.pem"),
        "{text}"
    );
}

/// Process ids that answer, over many connections. Those of a dying worker may break off.
fn pids(srv: &Server) -> HashSet<String> {
    let ask = b"GET /pid HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n";
    let one = |_| {
        let mut r = String::new();
        let mut s = TcpStream::connect(&srv.addr).ok()?;
        s.write_all(ask).ok()?;
        s.read_to_string(&mut r).ok()?;
        Some(r.rsplit_once("\r\n")?.1.to_string())
    };
    (0..200).filter_map(one).collect()
}

fn until(what: &str, f: impl Fn() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < MS(60_000), "never happened: {what}");
        thread::sleep(MS(50));
    }
}

#[cfg(unix)]
mod workers {
    use super::*;

    fn alive(pid: &str) -> bool {
        let out = Command::new("ps").args(["-o", "stat=", "-p", pid]).output();
        let state = out.unwrap().stdout;
        // `Z`: ended, and its parent has not looked yet.
        !state.is_empty() && !state.starts_with(b"Z")
    }

    #[test]
    fn share_the_port_replace_the_dead_and_stop_together() {
        for share in ["reuse", "inherit"] {
            // Set in this process only for the child: see `SHARE` in srv_workers.rs.
            let addr = free_addr();
            let mut cmd = super_run("server.sr");
            cmd.arg(&addr)
                .arg("workers=3")
                .env("SUPER_HTTP_SHARE", share);
            let child = cmd
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let mut srv = Server { child, addr };
            let mut log = BufReader::new(srv.child.stderr.take().unwrap());
            until("three workers", || {
                TcpStream::connect(&srv.addr).is_ok() && pids(&srv).len() == 3
            });
            let first = pids(&srv);
            let supervisor = srv.child.id().to_string();
            assert!(
                !first.contains(&supervisor),
                "the supervisor does not serve"
            );

            // One is killed, another one crashes in a handler.
            let victim = first.iter().next().unwrap();
            signal(victim.parse().unwrap(), "KILL");
            let mut line = String::new();
            log.read_line(&mut line).unwrap();
            assert!(
                line.contains("signal: 9") && line.contains("starting another"),
                "{line}"
            );
            until("replacement", || {
                let now = pids(&srv);
                now.len() == 3 && !now.contains(victim)
            });
            let before = pids(&srv);
            let mut s = srv.connect();
            s.write_all(b"GET /crash HTTP/1.1\r\nHost: x\r\n\r\n")
                .unwrap();
            assert_ne!(pids(&srv), HashSet::new(), "the others answer meanwhile");
            until("replacement after a crash", || {
                pids(&srv).difference(&before).count() == 1
            });
            thread::spawn(move || std::io::copy(&mut log, &mut std::io::sink()));

            // A graceful stop reaches every worker.
            let last = pids(&srv);
            let mut slow = srv.connect();
            slow.write_all(b"GET /slow/400 HTTP/1.1\r\nHost: x\r\n\r\n")
                .unwrap();
            thread::sleep(MS(100));
            srv.signal("TERM");
            let mut text = String::new();
            slow.read_to_string(&mut text).unwrap();
            assert!(text.ends_with("slept"), "{text}");
            let out = srv.ended();
            assert!(out.ends_with("handled 0\n"), "{out}");
            assert!(last.iter().all(|p| !alive(p)), "workers left behind");
        }
    }

    #[test]
    fn end_when_the_supervisor_dies() {
        let mut srv = Server::start(&["workers=2"]);
        until("two workers", || pids(&srv).len() == 2);
        let left = pids(&srv);
        srv.child.kill().unwrap();
        until("workers gone", || left.iter().all(|p| !alive(p)));
        assert!(TcpStream::connect(&srv.addr).is_err());
    }

    #[test]
    fn that_cannot_start_are_not_retried_forever() {
        let taken = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = taken.local_addr().unwrap().to_string();
        let out = super_run("server.sr")
            .args([&addr, "workers=2"])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            text.contains("failed: ") && text.contains("in use"),
            "{text}"
        );
    }
}

/// Stopping and workers where there are no signals: console events and an inherited socket.
#[cfg(windows)]
mod console {
    use super::*;
    use std::os::windows::process::CommandExt;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CTRL_C: u32 = 0;
    const PRIVATE: &str = "SUPER_TEST_PRIVATE_CONSOLE";

    unsafe extern "system" {
        fn GenerateConsoleCtrlEvent(event: u32, group: u32) -> i32;
        fn SetConsoleCtrlHandler(
            handler: Option<unsafe extern "system" fn(u32) -> i32>,
            add: i32,
        ) -> i32;
    }

    unsafe extern "system" fn ignore(_event: u32) -> i32 {
        1
    }

    /// Ctrl-C reaches every program on a console, so each test runs again in a process with a
    /// console of its own. True in that process.
    fn on_private_console(test: &str) -> bool {
        if std::env::var_os(PRIVATE).is_some() {
            // SAFETY: the handler only returns a constant.
            assert_ne!(unsafe { SetConsoleCtrlHandler(Some(ignore), 1) }, 0);
            return true;
        }
        let out = Command::new(std::env::current_exe().unwrap())
            .args([&format!("console::{test}"), "--exact", "--nocapture"])
            .env(PRIVATE, "1")
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        let ok = out.status.success() && text.contains("1 passed");
        assert!(ok, "{text}{}", String::from_utf8_lossy(&out.stderr));
        false
    }

    fn stops_after_finishing(srv: Server) -> String {
        let mut slow = srv.connect();
        slow.write_all(b"GET /slow/600 HTTP/1.1\r\nHost: x\r\n\r\n")
            .unwrap();
        thread::sleep(MS(200));
        // SAFETY: plain value arguments.
        let sent = unsafe { GenerateConsoleCtrlEvent(CTRL_C, 0) };
        assert_ne!(sent, 0, "{}", std::io::Error::last_os_error());
        let mut text = String::new();
        slow.read_to_string(&mut text).unwrap();
        assert!(text.ends_with("slept"), "{text}");
        let addr = srv.addr.clone();
        let out = srv.ended();
        assert!(TcpStream::connect(addr).is_err(), "the port is still open");
        out
    }

    #[test]
    fn ctrl_c_finishes_running_requests_and_stops() {
        if on_private_console("ctrl_c_finishes_running_requests_and_stops") {
            let out = stops_after_finishing(Server::start(&[]));
            assert!(out.ends_with("handled 1\n"), "{out}");
        }
    }

    #[test]
    fn workers_are_replaced_and_stop_together() {
        if !on_private_console("workers_are_replaced_and_stop_together") {
            return;
        }
        let srv = Server::start(&["workers=3"]);
        until("three workers", || pids(&srv).len() == 3);
        let before = pids(&srv);
        assert!(
            !before.contains(&srv.child.id().to_string()),
            "the supervisor does not serve"
        );
        srv.connect()
            .write_all(b"GET /crash HTTP/1.1\r\nHost: x\r\n\r\n")
            .unwrap();
        until("replacement after a crash", || {
            let now = pids(&srv);
            now.len() == 3 && now.difference(&before).count() == 1
        });
        let out = stops_after_finishing(srv);
        assert!(out.ends_with("handled 0\n"), "{out}");
    }

    #[test]
    fn workers_end_when_the_supervisor_dies() {
        let mut srv = Server::start(&["workers=2"]);
        until("two workers", || pids(&srv).len() == 2);
        srv.child.kill().unwrap();
        until("workers gone", || TcpStream::connect(&srv.addr).is_err());
    }
}

/// A server that answers each connection with the next canned response.
fn canned(replies: Vec<Vec<u8>>) -> (String, thread::JoinHandle<Vec<String>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap().to_string();
    let t = thread::spawn(move || {
        let mut seen = Vec::new();
        for reply in replies {
            let (mut s, _) = l.accept().unwrap();
            let mut head = Vec::new();
            let mut b = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") && s.read(&mut b).unwrap_or(0) == 1 {
                head.push(b[0]);
            }
            let _ = s.write_all(&reply);
            seen.push(String::from_utf8_lossy(&head).into_owned());
        }
        seen
    });
    (addr, t)
}

#[test]
fn the_client_handles_odd_servers() {
    let (other, there) = canned(vec![
        b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nthere".to_vec(),
    ]);
    let mut chunks = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
    for _ in 0..3000 {
        chunks.extend_from_slice(b"400\r\n");
        chunks.extend_from_slice(&[0xff; 1024]);
        chunks.extend_from_slice(b"\r\n");
    }
    chunks.extend_from_slice(b"0\r\nX-Check: 1\r\n\r\n");
    let (addr, here) = canned(vec![
        chunks,
        // Announces keep-alive but closes: the next request must not fail because of it.
        b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\na".to_vec(),
        b"HTTP/1.1 200 OK\r\n\r\nuntil the end".to_vec(),
        b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\ncut".to_vec(),
        format!("HTTP/1.1 302 Found\r\nLocation: http://{other}/\r\nContent-Length: 0\r\n\r\n")
            .into_bytes(),
        b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".to_vec(),
    ]);
    let url = format!("http://{addr}/");
    let out = super_run("client.sr")
        .arg("-")
        .args([&url; 6])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines[0], "200 3072000 …");
    assert_eq!(lines[1], "200 1 a");
    assert_eq!(lines[2], "200 13 until the end");
    assert_eq!(lines[3], "error: 502 truncated response body");
    assert_eq!(lines[4], "200 5 there");
    assert_eq!(lines[5], "200 2 ok");
    let (here, there) = (here.join().unwrap(), there.join().unwrap());
    assert!(here[4].contains("Authorization: secret"), "{}", here[4]);
    assert!(
        !there[0].contains("Authorization"),
        "credentials crossed hosts: {}",
        there[0]
    );
}
