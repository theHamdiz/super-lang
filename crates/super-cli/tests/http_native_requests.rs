//! Thousands of requests against a native server whose application is also held elsewhere: what a
//! request stores must outlive both the request and the connection it came in on.
#![cfg(target_os = "linux")]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

const CONNECTIONS: usize = 1500;
const PER_CONNECTION: usize = 3;

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn build(dir: &Path, program: &str) -> PathBuf {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let source = dir.join("server.sr");
    std::fs::write(&source, program).unwrap();
    let out = dir.join("server");
    let built = Command::new(env!("CARGO_BIN_EXE_super"))
        .args(["build", "--release"])
        .arg(&source)
        .arg("-o")
        .arg(&out)
        .current_dir(dir)
        .env("SUPER_STD", repo.join("stdlib"))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&built.stderr);
    assert!(built.status.success(), "build failed:\n{text}");
    out
}

fn connect(server: &mut Server, addr: &str) -> TcpStream {
    for _ in 0..200 {
        if let Ok(stream) = TcpStream::connect(addr) {
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            return stream;
        }
        if let Some(status) = server.0.try_wait().unwrap() {
            panic!("the server stopped: {status}");
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("the server does not listen on {addr}");
}

/// Status line and body of one reply.
fn reply(stream: &mut TcpStream) -> (String, String) {
    let mut data = Vec::new();
    let mut part = [0u8; 4096];
    loop {
        if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&data[..end]).to_string();
            let length = head
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .map_or(0, |(_, value)| value.trim().parse::<usize>().unwrap());
            if data.len() >= end + 4 + length {
                let body = String::from_utf8_lossy(&data[end + 4..end + 4 + length]);
                return (head.lines().next().unwrap().to_string(), body.to_string());
            }
        }
        let n = stream.read(&mut part).expect("read the reply");
        assert!(n > 0, "the connection closed before a whole reply");
        data.extend_from_slice(&part[..n]);
    }
}

/// Runs `program` as a native server and hands over its process and address.
fn with_server(name: &str, program: &str, run: impl FnOnce(&mut Server, &str)) {
    if Command::new("cc").arg("--version").output().is_err() {
        eprintln!("skipping: no C compiler");
        return;
    }
    let dir = std::env::temp_dir().join(format!("super-http-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let binary = build(&dir, program);
    let port = TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .unwrap()
        .port();
    let addr = format!("127.0.0.1:{port}");
    let mut server = Server(
        Command::new(binary)
            .env("SUPER_ADDR", &addr)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    run(&mut server, &addr);
    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

/// One connection with `PER_CONNECTION` requests; `check` gets each body and its answer.
fn talk(server: &mut Server, addr: &str, c: usize, mut check: impl FnMut(String, String)) {
    let mut stream = connect(server, addr);
    for r in 0..PER_CONNECTION {
        let body = format!("{c}.{r}{}", "x".repeat(c % 300));
        let close = if r + 1 == PER_CONNECTION {
            "Connection: close\r\n"
        } else {
            ""
        };
        let request = format!(
            "POST /echo HTTP/1.1\r\nHost: t\r\nContent-Length: {}\r\n{close}\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).unwrap();
        let (status, got) = reply(&mut stream);
        assert!(status.starts_with("HTTP/1.1 200"), "{c}.{r}: {status}");
        check(body, got);
    }
}

fn resident_kib(server: &Server) -> usize {
    let status = std::fs::read_to_string(format!("/proc/{}/status", server.0.id())).unwrap();
    let line = status.lines().find(|l| l.starts_with("VmRSS")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

#[test]
fn a_native_server_survives_thousands_of_requests() {
    let program = include_str!("fixtures/requests.sr");
    with_server("requests", program, |server, addr| {
        let mut previous = String::new();
        for c in 0..CONNECTIONS {
            talk(server, addr, c, |body, got| {
                assert_eq!(got, format!("{previous}|0.0"), "after {previous}");
                previous = body;
            });
        }
    });
}

/// The limiter is taken out of the application, changed, and put back on every request.
#[test]
fn a_rate_limited_server_does_not_grow() {
    let program = include_str!("fixtures/limited.sr");
    with_server("limited", program, |server, addr| {
        let run = |server: &mut Server| {
            for c in 0..CONNECTIONS / 2 {
                talk(server, addr, c, |body, got| assert_eq!(got, body));
            }
            resident_kib(server)
        };
        let before = run(server);
        let after = run(server);
        assert!(after < before + 1024, "grew from {before} to {after} KiB");
    });
}
