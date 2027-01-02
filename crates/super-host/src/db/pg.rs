//! PostgreSQL client: the v3 wire protocol over TCP or TLS.
//!
//! Values travel in text format both ways, so every server type works: the ones with a natural
//! Super counterpart (bool, integers, floats, bytea) are converted, all others (numeric, dates,
//! uuid, json, arrays …) arrive as PostgreSQL's own exact text.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::io;
use std::net::TcpStream;
use std::sync::{Arc, LazyLock};
use std::thread::LocalKey;
use std::time::{Duration, Instant};

use hmac::{Hmac, Mac};
use md5::Md5;
use sha2::{Digest, Sha256, Sha384, Sha512};
use super_runtime::{HostEnv, Value};

use super::pool::{Handles, Link};
use super::wire::{self, Fail, ServerError, Tls, Url, Wire, protocol};
use super::{Table, first_word, params, words};
use crate::host_sys::{Stream, arg_int, arg_str, base64_encode, cb, err_val, payload_bytes, tls};

/// Largest message accepted from a server (PostgreSQL's own limit is 1 GiB).
const MAX_MESSAGE: usize = 1 << 30;
const STATEMENT_CACHE: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    host: String,
    port: u16,
    user: String,
    password: String,
    dbname: String,
    tls: Tls,
    sslrootcert: String,
    /// Insist that the login is tied to this TLS session (`channel_binding=require`).
    bind: bool,
    application_name: String,
    options: String,
    connect_timeout: u64,
    pool_timeout: u64,
    statement_cache: usize,
}

impl Config {
    /// `postgres://user:password@host:port/db?sslmode=…&sslrootcert=…&connect_timeout=…`
    pub fn parse(url: &str) -> Result<Self, String> {
        let u = Url::parse(url, &["postgres", "postgresql"], 5432)?;
        let mut c = Self {
            host: u.host,
            port: u.port,
            user: u.user,
            password: u.password,
            dbname: u.db,
            tls: Tls::Prefer,
            sslrootcert: String::new(),
            bind: false,
            application_name: "super".into(),
            options: String::new(),
            connect_timeout: 10,
            pool_timeout: 30,
            statement_cache: STATEMENT_CACHE,
        };
        for (k, v) in u.params {
            match k.as_str() {
                "sslmode" => c.tls = Tls::parse(&v)?,
                "sslrootcert" => c.sslrootcert = v,
                "application_name" => c.application_name = v,
                "options" => c.options = v,
                "connect_timeout" => c.connect_timeout = wire::number(&k, &v)?.max(1),
                "pool_timeout" => c.pool_timeout = wire::number(&k, &v)?,
                "statement_cache" => c.statement_cache = wire::number(&k, &v)? as usize,
                "user" => c.user = v,
                "password" => c.password = v,
                "dbname" => c.dbname = v,
                // `prefer` needs no switch: binding is used whenever the server offers it.
                "channel_binding" => c.bind = v == "require",
                _ => return Err(format!("unknown url parameter `{k}`")),
            }
        }
        if c.user.is_empty() {
            c.user = std::env::var("USER").unwrap_or_else(|_| "postgres".into());
        }
        if c.dbname.is_empty() {
            c.dbname.clone_from(&c.user);
        }
        Ok(c)
    }
}

/// Cursor over one message body. Every read is bounds-checked: a hostile or buggy server can only
/// produce an error.
struct Body<'a>(&'a [u8]);

impl<'a> Body<'a> {
    fn take(&mut self, n: usize) -> Wire<&'a [u8]> {
        if n > self.0.len() {
            return Err(protocol("message is shorter than it claims"));
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }

    fn u8(&mut self) -> Wire<u8> {
        Ok(self.take(1)?[0])
    }

    fn i16(&mut self) -> Wire<i16> {
        let b = self.take(2)?;
        Ok(i16::from_be_bytes([b[0], b[1]]))
    }

    fn i32(&mut self) -> Wire<i32> {
        let b = self.take(4)?;
        Ok(i32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn cstr(&mut self) -> Wire<String> {
        let end = self
            .0
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(|| protocol("unterminated string"))?;
        let s = String::from_utf8_lossy(&self.0[..end]).into_owned();
        self.0 = &self.0[end + 1..];
        Ok(s)
    }
}

/// Outgoing messages, assembled and sent together to save round trips.
#[derive(Default)]
struct Out(Vec<u8>);

impl Out {
    fn msg(&mut self, tag: u8, f: impl FnOnce(&mut Vec<u8>)) -> &mut Self {
        if tag != 0 {
            self.0.push(tag);
        }
        let at = self.0.len();
        self.0.extend_from_slice(&[0; 4]);
        f(&mut self.0);
        let len = u32::try_from(self.0.len() - at).unwrap_or(u32::MAX);
        self.0[at..at + 4].copy_from_slice(&len.to_be_bytes());
        self
    }
}

fn put_cstr(b: &mut Vec<u8>, s: &str) {
    b.extend_from_slice(s.as_bytes());
    b.push(0);
}

#[derive(Clone, Debug)]
struct Column {
    name: String,
    oid: i32,
}

pub struct Client {
    stream: Stream,
    buf: Vec<u8>,
    pos: usize,
    /// `I` idle, `T` in a transaction, `E` in a failed transaction.
    status: u8,
    broken: bool,
    parameters: HashMap<String, String>,
    pid: i32,
    encrypted: bool,
    notices: VecDeque<(String, String, i32)>,
    /// SQL text → (server-side name, last use).
    statements: HashMap<String, (String, u64)>,
    cache_limit: usize,
    clock: u64,
    /// The server knows the statement of the last Parse message.
    parsed: bool,
    /// Server-side names that are no longer used, to be closed with the next statement.
    stale: Vec<String>,
    /// The session carries settings, LISTENs or locks that must not reach its next user.
    dirty: bool,
    /// The user may have prepared statements of their own, with PREPARE.
    prepared: bool,
    /// How long a pool waits for an answer when it checks or cleans the connection.
    patience: Duration,
}

fn is_loopback(s: &Stream) -> bool {
    s.tcp().peer_addr().is_ok_and(|a| a.ip().is_loopback())
}

/// Ask for TLS on a fresh connection. `Ok(None)` means the server has none.
fn try_tls(c: &Config, sock: &TcpStream) -> Result<Option<Stream>, String> {
    use std::io::{Read, Write};
    let mut s = sock;
    s.write_all(&[0, 0, 0, 8, 4, 210, 22, 47])
        .map_err(|e| e.to_string())?;
    let mut answer = [0u8; 1];
    s.read_exact(&mut answer).map_err(|e| e.to_string())?;
    if answer[0] != b'S' {
        return Ok(None);
    }
    // Bytes that arrived before the handshake were not protected by it.
    if !matches!(wire::pending(sock), Ok(None)) {
        return Err("the server sent data before the TLS handshake".into());
    }
    let ca = wire::root_cert(&c.sslrootcert)?;
    let sock = sock.try_clone().map_err(|e| e.to_string())?;
    tls::connect(sock, &c.host, "", &ca, None)
        .map(|t| Some(Stream::Tls(Arc::new(t))))
        .map_err(|e| e.to_string())
}

fn open_stream(c: &Config) -> Result<(Stream, bool), String> {
    let dial = || wire::dial(&c.host, c.port, c.connect_timeout);
    let sock = dial()?;
    if c.tls == Tls::Disable {
        return Ok((Stream::plain(sock), false));
    }
    match try_tls(c, &sock) {
        Ok(Some(s)) => Ok((s, true)),
        Ok(None) if c.tls == Tls::Prefer => Ok((Stream::plain(sock), false)),
        Ok(None) => Err("the server does not offer TLS and sslmode=require needs it".into()),
        // `prefer` promises no protection, so it may go on without it; the password is still
        // never sent in the clear (see `authenticate`).
        Err(_) if c.tls == Tls::Prefer => Ok((Stream::plain(dial()?), false)),
        Err(e) => Err(format!(
            "{e} (sslmode=require verifies the certificate; pass sslrootcert=<file> for a private CA)"
        )),
    }
}

fn hmac256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut m = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts keys of any length");
    m.update(data);
    m.finalize().into_bytes().into()
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0);
    for b in s.trim_end_matches('=').bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = acc << 6 | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// `tls-server-end-point` channel binding (RFC 5929): the server certificate under the hash of its
/// own signature algorithm, SHA-256 at least. `None` when that algorithm has no such hash.
fn end_point(cert: &[u8]) -> Option<Vec<u8>> {
    /// Split the DER element at the front: `(content, rest)`.
    fn der(b: &[u8]) -> Option<(&[u8], &[u8])> {
        let first = usize::from(*b.get(1)?);
        let (len, head) = if first < 0x80 {
            (first, 2)
        } else {
            let n = first & 0x7f;
            let bytes = b.get(2..2 + n).filter(|_| (1..=4).contains(&n))?;
            (
                bytes.iter().fold(0, |acc, &x| acc << 8 | usize::from(x)),
                2 + n,
            )
        };
        Some((b.get(head..head.checked_add(len)?)?, &b[head + len..]))
    }
    let (body, _) = der(cert)?;
    let (_, rest) = der(body)?;
    let (algorithm, _) = der(rest)?;
    let (oid, parameters) = der(algorithm)?;
    // RSASSA-PSS names its hash in the parameters.
    let ends = |tail: &[u8]| oid.ends_with(tail);
    let has = |id: u8| {
        let hash = [0x60, 0x86, 0x48, 1, 0x65, 3, 4, 2, id];
        parameters.windows(hash.len()).any(|w| w == hash)
    };
    let rsa = oid.starts_with(&[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1]);
    let ecdsa = oid.starts_with(&[0x2a, 0x86, 0x48, 0xce, 0x3d, 4]);
    let pss = rsa && ends(&[10]);
    if (rsa && ends(&[12])) || (ecdsa && ends(&[3, 3])) || (pss && has(2)) {
        Some(Sha384::digest(cert).to_vec())
    } else if (rsa && ends(&[13])) || (ecdsa && ends(&[3, 4])) || (pss && has(3)) {
        Some(Sha512::digest(cert).to_vec())
    } else if rsa || ecdsa {
        Some(Sha256::digest(cert).to_vec())
    } else {
        None
    }
}

/// The client half of SCRAM-SHA-256 (RFC 5802 / 7677), free of IO so vectors can check it.
struct Scram {
    /// `n,,`, or `p=tls-server-end-point,,` when `binding` ties the login to the TLS session.
    header: &'static str,
    binding: Vec<u8>,
    nonce: String,
    first_bare: String,
    /// What the server has to answer; known once the password went into the exchange.
    server_signature: Option<[u8; 32]>,
}

impl Scram {
    fn new(user: &str, nonce: String, binding: Option<Vec<u8>>) -> Self {
        let user = user.replace('=', "=3D").replace(',', "=2C");
        Self {
            header: if binding.is_some() {
                "p=tls-server-end-point,,"
            } else {
                "n,,"
            },
            binding: binding.unwrap_or_default(),
            first_bare: format!("n={user},r={nonce}"),
            nonce,
            server_signature: None,
        }
    }

    fn first(&self) -> String {
        format!("{}{}", self.header, self.first_bare)
    }

    fn answer(&mut self, password: &str, challenge: &str) -> Result<String, String> {
        let field = |k: &str| {
            challenge
                .split(',')
                .find_map(|p| p.strip_prefix(k))
                .ok_or_else(|| format!("SCRAM challenge has no {k}"))
        };
        let nonce = field("r=")?;
        if !nonce.starts_with(&self.nonce) || nonce.len() == self.nonce.len() {
            return Err("SCRAM: the server did not extend our nonce".into());
        }
        let salt = base64_decode(field("s=")?).ok_or("SCRAM: bad salt")?;
        let rounds: u32 = field("i=")?
            .parse()
            .map_err(|_| "SCRAM: bad iteration count")?;
        if !(1..=10_000_000).contains(&rounds) {
            return Err("SCRAM: unreasonable iteration count".into());
        }
        let mut salted = [0u8; 32];
        pbkdf2::pbkdf2_hmac::<Sha256>(password.as_bytes(), &salt, rounds, &mut salted);
        let client_key = hmac256(&salted, b"Client Key");
        let stored = Sha256::digest(client_key);
        let bound = base64_encode(&[self.header.as_bytes(), &self.binding].concat());
        let bare = format!("c={bound},r={nonce}");
        let auth = format!("{},{challenge},{bare}", self.first_bare);
        let signature = hmac256(&stored, auth.as_bytes());
        let proof: Vec<u8> = client_key
            .iter()
            .zip(signature)
            .map(|(a, b)| a ^ b)
            .collect();
        self.server_signature = Some(hmac256(&hmac256(&salted, b"Server Key"), auth.as_bytes()));
        Ok(format!("{bare},p={}", base64_encode(&proof)))
    }

    /// The server must prove it knows the password too.
    fn verify(&self, last: &str) -> Result<(), String> {
        let expected = self
            .server_signature
            .ok_or("SCRAM: the server skipped the password")?;
        let sent = last
            .split(',')
            .find_map(|p| p.strip_prefix("v="))
            .and_then(base64_decode)
            .ok_or("SCRAM: no server signature")?;
        let same = sent.len() == 32
            && sent
                .iter()
                .zip(expected)
                .fold(0, |acc, (a, b)| acc | (a ^ b))
                == 0;
        if same {
            Ok(())
        } else {
            Err("SCRAM: the server's signature is wrong".into())
        }
    }
}

fn server_error(body: &[u8]) -> Wire<ServerError> {
    let mut b = Body(body);
    let mut e = ServerError::default();
    loop {
        let tag = b.u8()?;
        if tag == 0 {
            return Ok(e);
        }
        let v = b.cstr()?;
        match tag {
            b'C' => e.code = v,
            b'M' => e.message = v,
            b'D' => e.detail = v,
            b'H' => e.hint = v,
            b'n' => e.constraint = v,
            b't' => e.table = v,
            b'c' => e.column = v,
            _ => {}
        }
    }
}

/// Text form of an array element inside `{…}`.
fn array_element(v: &Value, out: &mut String) -> Result<(), String> {
    match v {
        Value::Array(_) | Value::ArrayI64(_) | Value::ArrayF64(_) => {
            out.push_str(&array_literal(&params(Some(v)))?);
        }
        _ => match encode(v)? {
            None => out.push_str("NULL"),
            Some(t) => {
                out.push('"');
                for c in t.chars() {
                    if c == '"' || c == '\\' {
                        out.push('\\');
                    }
                    out.push(c);
                }
                out.push('"');
            }
        },
    }
    Ok(())
}

fn array_literal(items: &[Value]) -> Result<String, String> {
    let mut s = String::from("{");
    for (i, v) in items.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        array_element(v, &mut s)?;
    }
    s.push('}');
    Ok(s)
}

/// Rows (arrays of cells) in COPY's text format.
fn copy_text(rows: &Value) -> Result<Vec<u8>, String> {
    let mut out = String::new();
    for row in params(Some(rows)) {
        if !matches!(
            row,
            Value::Array(_) | Value::ArrayI64(_) | Value::ArrayF64(_)
        ) {
            return Err("copy_rows takes an array of arrays".into());
        }
        for (i, cell) in params(Some(&row)).iter().enumerate() {
            if i > 0 {
                out.push('\t');
            }
            let Some(text) = encode(cell)? else {
                out.push_str("\\N");
                continue;
            };
            for c in text.chars() {
                match c {
                    '\\' => out.push_str("\\\\"),
                    '\t' => out.push_str("\\t"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    c => out.push(c),
                }
            }
        }
        out.push('\n');
    }
    Ok(out.into_bytes())
}

/// Text form of a parameter; `None` is SQL NULL.
fn encode(v: &Value) -> Result<Option<String>, String> {
    Ok(Some(match v {
        Value::Null | Value::Optional(None) => return Ok(None),
        Value::Optional(Some(v)) => return encode(v),
        Value::Bool(b) => if *b { "t" } else { "f" }.to_string(),
        Value::Int(n) => n.to_string(),
        Value::Float(f) if f.is_nan() => "NaN".into(),
        Value::Float(f) if f.is_infinite() => {
            if *f > 0.0 { "Infinity" } else { "-Infinity" }.into()
        }
        Value::Float(f) => f.to_string(),
        Value::Str(s) if s.contains('\0') => {
            return Err("text cannot contain a zero byte; send bytes to a bytea column".into());
        }
        Value::Str(s) => s.to_string(),
        Value::Bytes(b) => {
            let mut s = String::with_capacity(2 + b.len() * 2);
            s.push_str("\\x");
            for x in b.iter() {
                s.push(char::from(b"0123456789abcdef"[usize::from(x >> 4)]));
                s.push(char::from(b"0123456789abcdef"[usize::from(x & 15)]));
            }
            s
        }
        Value::Array(_) | Value::ArrayI64(_) | Value::ArrayF64(_) => {
            array_literal(&params(Some(v)))?
        }
        Value::Map(_) | Value::Struct { .. } => crate::encode_json_value(v),
        Value::Error(e) => return Err(format!("a parameter is an error value: {e}")),
        other => return Err(format!("cannot send {other:?}")),
    }))
}

fn decode(oid: i32, raw: &[u8]) -> Value {
    let text = String::from_utf8_lossy(raw);
    match oid {
        16 => return Value::Bool(raw == b"t"),
        20 | 21 | 23 | 26 => {
            if let Ok(n) = text.parse() {
                return Value::Int(n);
            }
        }
        700 | 701 => {
            // Rust reads PostgreSQL's NaN / Infinity spellings.
            if let Ok(f) = text.parse() {
                return Value::Float(f);
            }
        }
        17 => {
            if let Some(hex) = raw.strip_prefix(b"\\x") {
                let nibble = |c: u8| char::from(c).to_digit(16).unwrap_or(0) as u8;
                let bytes: Vec<u8> = hex
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|p| nibble(p[0]) << 4 | nibble(p[1]))
                    .collect();
                return bytes.into();
            }
        }
        _ => {}
    }
    Value::Str(text.into_owned().into())
}

/// Rows named by a command tag such as `INSERT 0 3` or `UPDATE 7`.
fn tag_count(tag: &str) -> i64 {
    match tag.split(' ').next() {
        Some("INSERT" | "UPDATE" | "DELETE" | "MERGE" | "COPY") => tag
            .rsplit(' ')
            .next()
            .and_then(|n| n.parse().ok())
            .unwrap_or(0),
        _ => 0,
    }
}

/// `DISCARD ALL` except for the prepared statements, which only this client uses.
const FORGET_SESSION: &str = "CLOSE ALL; SET SESSION AUTHORIZATION DEFAULT; RESET ALL; UNLISTEN *; \
     SELECT pg_advisory_unlock_all(); DISCARD TEMP; DISCARD SEQUENCES";

/// Statements whose effect would outlive the borrower of a pool connection and that their command
/// tag does not show: `set_config`, session locks and temporary tables.
fn changes_session(sql: &str) -> bool {
    let sql = sql.to_ascii_lowercase();
    let temp = |w: &str| w == "temp" || w == "temporary";
    sql.contains("set_config")
        || sql.contains("advisory_lock")
        || sql.contains("pg_temp")
        || first_word(&sql) == "create" && words(&sql).any(temp)
        || words(&sql)
            .zip(words(&sql).skip(1))
            .any(|(a, b)| a == "into" && temp(b))
}

impl Client {
    fn login(c: &Config) -> Wire<Self> {
        let (stream, encrypted) = open_stream(c).map_err(Fail::Broken)?;
        let mut me = Self {
            stream,
            buf: Vec::new(),
            pos: 0,
            status: b'I',
            broken: false,
            parameters: HashMap::new(),
            pid: 0,
            encrypted,
            notices: VecDeque::new(),
            statements: HashMap::new(),
            cache_limit: c.statement_cache,
            clock: 0,
            parsed: false,
            stale: Vec::new(),
            dirty: false,
            prepared: false,
            patience: Duration::from_secs(c.connect_timeout),
        };
        me.start(c)?;
        let _ = me.stream.tcp().set_read_timeout(None);
        let _ = me.stream.tcp().set_write_timeout(None);
        Ok(me)
    }

    fn send(&mut self, out: &Out) -> Wire<()> {
        self.stream.write(&out.0).map(|_| ()).map_err(|e| {
            self.broken = true;
            e.into()
        })
    }

    fn fill(&mut self) -> Wire<()> {
        if self.pos > 0 {
            self.buf.drain(..self.pos);
            self.pos = 0;
        }
        let at = self.buf.len();
        self.buf.resize(at + 32 * 1024, 0);
        match self.stream.read(&mut self.buf[at..]) {
            Ok(0) => {
                self.buf.truncate(at);
                self.broken = true;
                Err(Fail::Broken("the server closed the connection".into()))
            }
            Ok(n) => {
                self.buf.truncate(at + n);
                Ok(())
            }
            Err(e) => {
                self.buf.truncate(at);
                // A timed-out wait leaves the session intact; anything else ends it.
                if !matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) {
                    self.broken = true;
                }
                Err(e.into())
            }
        }
    }

    /// Next message that belongs to the current exchange.
    fn recv(&mut self) -> Wire<(u8, Vec<u8>)> {
        loop {
            if let Some(m) = self.message()? {
                return Ok(m);
            }
        }
    }

    /// Read one message. `None` for the kinds that may appear at any time, once dealt with.
    fn message(&mut self) -> Wire<Option<(u8, Vec<u8>)>> {
        while self.buf.len() - self.pos < 5 {
            self.fill()?;
        }
        let h = &self.buf[self.pos..self.pos + 5];
        let tag = h[0];
        let len = u32::from_be_bytes([h[1], h[2], h[3], h[4]]) as usize;
        if !(4..=MAX_MESSAGE).contains(&len) {
            self.broken = true;
            return Err(protocol(format!("message length {len}")));
        }
        while self.buf.len() - self.pos < 1 + len {
            self.fill()?;
        }
        let body = self.buf[self.pos + 5..self.pos + 1 + len].to_vec();
        self.pos += 1 + len;
        let mut b = Body(&body);
        match tag {
            b'N' => return Ok(None),
            b'S' => {
                let (k, v) = (b.cstr()?, b.cstr()?);
                self.parameters.insert(k, v);
                return Ok(None);
            }
            b'A' => {
                let pid = b.i32()?;
                let (channel, payload) = (b.cstr()?, b.cstr()?);
                self.notices.push_back((channel, payload, pid));
                return Ok(None);
            }
            b'Z' => self.status = body.first().copied().unwrap_or(b'I'),
            _ => {}
        }
        Ok(Some((tag, body)))
    }

    fn start(&mut self, c: &Config) -> Wire<()> {
        let mut out = Out::default();
        out.msg(0, |b| {
            b.extend_from_slice(&196_608i32.to_be_bytes());
            for (k, v) in [
                ("user", c.user.as_str()),
                ("database", &c.dbname),
                ("application_name", &c.application_name),
                ("client_encoding", "UTF8"),
                ("options", &c.options),
            ] {
                if !v.is_empty() {
                    put_cstr(b, k);
                    put_cstr(b, v);
                }
            }
            b.push(0);
        });
        self.send(&out)?;
        self.authenticate(c)?;
        loop {
            match self.recv()? {
                (b'K', body) => self.pid = Body(&body).i32()?,
                (b'Z', _) => return Ok(()),
                (b'E', body) => return Err(Fail::Server(Box::new(server_error(&body)?))),
                (t, _) => {
                    return Err(protocol(format!(
                        "unexpected `{}` at startup",
                        char::from(t)
                    )));
                }
            }
        }
    }

    fn authenticate(&mut self, c: &Config) -> Wire<()> {
        let mut scram: Option<Scram> = None;
        let mut verified = false;
        loop {
            let (tag, body) = self.recv()?;
            if tag == b'E' {
                return Err(Fail::Server(Box::new(server_error(&body)?)));
            }
            if tag != b'R' {
                return Err(protocol(format!(
                    "unexpected `{}` during login",
                    char::from(tag)
                )));
            }
            let mut b = Body(&body);
            let password = |b: &mut Vec<u8>, s: &str| put_cstr(b, s);
            let mut out = Out::default();
            let step = b.i32()?;
            if c.bind && matches!(step, 3 | 5) {
                return Err(protocol(
                    "the server asked for the password without channel binding",
                ));
            }
            match step {
                0 => {
                    if c.bind && scram.is_none() {
                        return Err(protocol("login accepted without channel binding"));
                    }
                    if scram.is_some() && !verified {
                        return Err(protocol("login accepted without the server proving itself"));
                    }
                    return Ok(());
                }
                3 => {
                    if !self.encrypted && !is_loopback(&self.stream) {
                        return Err(Fail::Broken(
                            "refusing to send the password unencrypted; use sslmode=require".into(),
                        ));
                    }
                    out.msg(b'p', |b| password(b, &c.password));
                }
                5 => {
                    let salt = b.take(4)?;
                    let hex = |d: &[u8]| d.iter().map(|x| format!("{x:02x}")).collect::<String>();
                    let inner = hex(&Md5::digest(format!("{}{}", c.password, c.user)));
                    let digest = hex(&Md5::digest([inner.as_bytes(), salt].concat()));
                    out.msg(b'p', |b| password(b, &format!("md5{digest}")));
                }
                10 => {
                    let mut offered = Vec::new();
                    loop {
                        let m = b.cstr()?;
                        if m.is_empty() {
                            break;
                        }
                        offered.push(m);
                    }
                    let binding = match &self.stream {
                        Stream::Tls(t) if offered.iter().any(|m| m == "SCRAM-SHA-256-PLUS") => {
                            t.peer_certificate().and_then(|c| end_point(&c))
                        }
                        _ => None,
                    };
                    if c.bind && binding.is_none() {
                        return Err(Fail::Broken(
                            "channel_binding=require, but this connection cannot be bound to TLS"
                                .into(),
                        ));
                    }
                    let method = if binding.is_some() {
                        "SCRAM-SHA-256-PLUS"
                    } else {
                        "SCRAM-SHA-256"
                    };
                    if !offered.iter().any(|m| m == method) {
                        return Err(Fail::Broken(format!(
                            "no supported login method in {offered:?}"
                        )));
                    }
                    let mut raw = [0u8; 18];
                    getrandom::fill(&mut raw).map_err(|e| Fail::Broken(e.to_string()))?;
                    // The user name travels in the startup message; PostgreSQL ignores this one.
                    let s = Scram::new("", base64_encode(&raw), binding);
                    let first = s.first();
                    scram = Some(s);
                    verified = false;
                    out.msg(b'p', |b| {
                        put_cstr(b, method);
                        b.extend_from_slice(&(first.len() as i32).to_be_bytes());
                        b.extend_from_slice(first.as_bytes());
                    });
                }
                11 => {
                    let s = scram
                        .as_mut()
                        .ok_or_else(|| protocol("SCRAM out of order"))?;
                    let reply = s
                        .answer(&c.password, &String::from_utf8_lossy(b.0))
                        .map_err(Fail::Broken)?;
                    out.msg(b'p', |b| b.extend_from_slice(reply.as_bytes()));
                }
                12 => {
                    let s = scram
                        .as_ref()
                        .ok_or_else(|| protocol("SCRAM out of order"))?;
                    s.verify(&String::from_utf8_lossy(b.0))
                        .map_err(Fail::Broken)?;
                    verified = true;
                    continue;
                }
                n => return Err(Fail::Broken(format!("login method {n} is not supported"))),
            }
            self.send(&out)?;
        }
    }

    /// Read to the end of the exchange, collecting rows. The first server error is reported once
    /// the server is ready again, so the session stays usable.
    fn collect(
        &mut self,
        extended: bool,
        copy: Option<&[u8]>,
        copied: Option<&mut Vec<u8>>,
    ) -> Wire<Table> {
        let r = self.read_results(extended, copy, copied);
        if matches!(r, Err(Fail::Broken(_))) {
            // The rest of this exchange would be taken for the answer to the next statement.
            self.broken = true;
        }
        r
    }

    fn read_results(
        &mut self,
        extended: bool,
        mut copy: Option<&[u8]>,
        mut copied: Option<&mut Vec<u8>>,
    ) -> Wire<Table> {
        let mut t = Table::default();
        let mut cols: Vec<Column> = Vec::new();
        let mut failed: Option<Fail> = None;
        loop {
            let (tag, body) = match self.recv() {
                Ok(m) => m,
                // The server says why before it hangs up; that beats "connection closed".
                Err(e) => {
                    return Err(match failed {
                        Some(Fail::Server(why)) => {
                            Fail::Broken(format!("{}: {}", why.code, why.message))
                        }
                        _ => e,
                    });
                }
            };
            match tag {
                b'T' => {
                    let mut b = Body(&body);
                    let n = b.i16()?.max(0);
                    cols.clear();
                    for _ in 0..n {
                        let name = b.cstr()?;
                        b.take(6)?;
                        let oid = b.i32()?;
                        b.take(8)?;
                        cols.push(Column { name, oid });
                    }
                    t.cols = cols.iter().map(|c| c.name.clone()).collect();
                    t.rows.clear();
                }
                b'D' => {
                    let mut b = Body(&body);
                    let n = b.i16()?.max(0) as usize;
                    if n != cols.len() {
                        return Err(protocol(format!(
                            "a row with {n} values for {} columns",
                            cols.len()
                        )));
                    }
                    let mut row = Vec::with_capacity(n);
                    for i in 0..n {
                        let len = b.i32()?;
                        row.push(if len < 0 {
                            super::NONE
                        } else {
                            decode(cols.get(i).map_or(0, |c| c.oid), b.take(len as usize)?)
                        });
                    }
                    t.rows.push(row);
                }
                b'C' => {
                    let tag = Body(&body).cstr()?;
                    self.dirty |= matches!(
                        tag.as_str(),
                        "SET" | "LISTEN" | "PREPARE" | "LOAD" | "DO" | "CALL" | "DECLARE CURSOR"
                    );
                    self.prepared |= matches!(tag.as_str(), "PREPARE" | "DO" | "CALL");
                    t.affected += tag_count(&tag);
                }
                b'G' => {
                    let mut out = Out::default();
                    match copy.take() {
                        Some(data) => {
                            for part in data.chunks(64 * 1024) {
                                out.msg(b'd', |b| b.extend_from_slice(part));
                            }
                            out.msg(b'c', |_| {});
                        }
                        None => {
                            // The Sync that came with the statement was swallowed by copy mode.
                            out.msg(b'f', |b| put_cstr(b, "use copy_in for COPY … FROM STDIN"));
                            if extended {
                                out.msg(b'S', |_| {});
                            }
                        }
                    }
                    self.send(&out)?;
                }
                b'd' => {
                    if let Some(sink) = copied.as_deref_mut() {
                        sink.extend_from_slice(&body);
                    }
                }
                b'E' => {
                    let e = server_error(&body)?;
                    if failed.is_none() {
                        failed = Some(Fail::Server(Box::new(e)));
                    }
                }
                b'Z' => return failed.map_or(Ok(t), Err),
                b'1' => self.parsed = true,
                // Bind / close complete, no data, empty query, parameters, COPY framing.
                b'2' | b'3' | b'n' | b'I' | b't' | b's' | b'H' | b'c' => {}
                other => {
                    self.broken = true;
                    return Err(protocol(format!("unexpected `{}`", char::from(other))));
                }
            }
        }
    }

    /// Run `f` with a limit on each wait for the server. Afterwards the connection is either in
    /// order or broken.
    fn within_patience(&mut self, f: impl FnOnce(&mut Self) -> Wire<()>) -> Wire<()> {
        let limit = |c: &Self, t| {
            let _ = c.stream.tcp().set_read_timeout(t);
            let _ = c.stream.tcp().set_write_timeout(t);
        };
        limit(self, Some(self.patience));
        let r = f(self);
        limit(self, None);
        r
    }

    /// Several `;`-separated statements without parameters; answers the last result set.
    fn simple(
        &mut self,
        sql: &str,
        copy: Option<&[u8]>,
        copied: Option<&mut Vec<u8>>,
    ) -> Wire<Table> {
        if sql.contains('\0') {
            return Err(Fail::Client("SQL cannot contain a zero byte".into()));
        }
        self.dirty |= changes_session(sql);
        let mut out = Out::default();
        out.msg(b'Q', |b| put_cstr(b, sql));
        self.send(&out)?;
        self.collect(false, copy, copied)
    }

    fn query(&mut self, sql: &str, args: &[Value]) -> Wire<Table> {
        match self.extended(sql, args) {
            // The table changed under a cached plan, or a pooler gave us another backend. Outside
            // a transaction nothing has run yet, so preparing again is safe.
            Err(Fail::Server(e))
                if self.status == b'I'
                    && (e.code == "26000"
                        || (e.code == "0A000" && e.message.contains("cached plan"))) =>
            {
                self.stale
                    .extend(self.statements.remove(sql).map(|(name, _)| name));
                self.extended(sql, args)
            }
            r => r,
        }
    }

    /// Parse (first use only), bind, describe and execute in one round trip.
    fn extended(&mut self, sql: &str, args: &[Value]) -> Wire<Table> {
        if sql.contains('\0') {
            return Err(Fail::Client("SQL cannot contain a zero byte".into()));
        }
        if args.len() > 65_535 {
            return Err(Fail::Client(
                "a statement takes at most 65535 parameters".into(),
            ));
        }
        let texts = args
            .iter()
            .map(encode)
            .collect::<Result<Vec<_>, _>>()
            .map_err(Fail::Client)?;
        self.dirty |= changes_session(sql);
        self.clock += 1;
        let mut out = Out::default();
        let cached = self.statements.get_mut(sql).map(|(name, used)| {
            *used = self.clock;
            name.clone()
        });
        let fresh = cached.is_none();
        let name = cached.unwrap_or_else(|| {
            if self.cache_limit == 0 {
                String::new()
            } else {
                format!("s{}", self.clock)
            }
        });
        if fresh {
            if self.statements.len() >= self.cache_limit
                && let Some(oldest) = self
                    .statements
                    .iter()
                    .min_by_key(|(_, (_, used))| *used)
                    .map(|(k, _)| k.clone())
                && let Some((old, _)) = self.statements.remove(&oldest)
            {
                self.stale.push(old);
            }
            for old in self.stale.drain(..) {
                out.msg(b'C', |b| {
                    b.push(b'S');
                    put_cstr(b, &old);
                });
            }
            out.msg(b'P', |b| {
                put_cstr(b, &name);
                put_cstr(b, sql);
                b.extend_from_slice(&[0, 0]);
            });
        }
        out.msg(b'B', |b| {
            put_cstr(b, "");
            put_cstr(b, &name);
            b.extend_from_slice(&[0, 0]);
            b.extend_from_slice(&(texts.len() as u16).to_be_bytes());
            for t in &texts {
                match t {
                    None => b.extend_from_slice(&(-1i32).to_be_bytes()),
                    Some(t) => {
                        b.extend_from_slice(&(t.len() as i32).to_be_bytes());
                        b.extend_from_slice(t.as_bytes());
                    }
                }
            }
            b.extend_from_slice(&[0, 0]);
        })
        .msg(b'D', |b| {
            b.push(b'P');
            b.push(0);
        })
        .msg(b'E', |b| {
            b.push(0);
            b.extend_from_slice(&[0; 4]);
        })
        .msg(b'S', |_| {});
        self.parsed = false;
        self.send(&out)?;
        let r = self.collect(true, None, None);
        // The server keeps a statement it has parsed, also when running it failed.
        if fresh && self.parsed && !name.is_empty() {
            self.statements.insert(sql.to_string(), (name, self.clock));
        }
        r
    }

    /// Wait up to `ms` for a NOTIFY on a channel this session listens to.
    fn wait_notice(&mut self, ms: i64) -> Wire<Option<(String, String, i32)>> {
        let until = Instant::now() + Duration::from_millis(ms.max(0) as u64);
        loop {
            if let Some(n) = self.notices.pop_front() {
                return Ok(Some(n));
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            let _ = self
                .stream
                .tcp()
                .set_read_timeout(Some(left.max(Duration::from_millis(1))));
            let r = self.message();
            let _ = self.stream.tcp().set_read_timeout(None);
            match r {
                Err(e) if self.broken => return Err(e),
                _ => {}
            }
        }
    }
}

thread_local! {
    static LAST: RefCell<ServerError> = RefCell::new(ServerError::default());
}

impl Link for Client {
    const DRIVER: &'static str = "pg";
    type Config = Config;

    fn connect(c: &Config) -> Wire<Self> {
        Self::login(c)
    }

    fn patience(c: &Config) -> Duration {
        Duration::from_secs(c.pool_timeout)
    }

    fn broken(&self) -> bool {
        self.broken
    }

    fn alive(&mut self, idle: Duration) -> bool {
        match wire::pending(self.stream.tcp()) {
            // Long idle connections may have been dropped by a firewall without a word.
            Ok(None) if idle < Duration::from_secs(30) => true,
            Ok(Some(0)) | Err(_) => false,
            _ => self
                .within_patience(|c| c.simple("", None, None).map(|_| ()))
                .is_ok(),
        }
    }

    fn reset(&mut self, pinned: bool) -> Wire<()> {
        if self.status == b'I' && !self.dirty && !pinned {
            return Ok(());
        }
        self.within_patience(|c| {
            if c.status != b'I' {
                c.simple("ROLLBACK", None, None)?;
            }
            if !c.dirty && !pinned {
                return Ok(());
            }
            // Servers that speak this protocol without knowing all of that get the short form.
            if c.prepared || c.simple(FORGET_SESSION, None, None).is_err() {
                c.simple("DISCARD ALL", None, None)?;
                c.statements.clear();
                c.stale.clear();
            }
            c.notices.clear();
            c.dirty = false;
            c.prepared = false;
            Ok(())
        })
    }

    fn close(&mut self) {
        let mut out = Out::default();
        out.msg(b'X', |_| {});
        let _ = self.stream.write(&out.0);
        self.broken = true;
    }

    fn last_error() -> &'static LocalKey<RefCell<ServerError>> {
        &LAST
    }
}

static HANDLES: LazyLock<Handles<Client>> = LazyLock::new(Handles::new);

fn answer(r: Result<Value, String>) -> Value {
    r.unwrap_or_else(err_val)
}

fn statement(a: &[Value]) -> Result<Table, String> {
    HANDLES.with(arg_int(a, 0), |c| {
        c.query(&arg_str(a, 1), &params(a.get(2)))
    })
}

pub(super) fn register(env: &mut HostEnv) {
    env.register_fn(
        "sys_pg_connect",
        cb(|a| {
            answer(
                HANDLES
                    .connect(Config::parse(&arg_str(a, 0)))
                    .map(Value::Int),
            )
        }),
    );
    env.register_fn(
        "sys_pg_pool",
        cb(|a| {
            answer(
                HANDLES
                    .pool(Config::parse(&arg_str(a, 0)), arg_int(a, 1))
                    .map(Value::Int),
            )
        }),
    );
    // sys_pg_acquire(pool, wait_ms) -> a pinned session, for transactions and LISTEN. A negative
    // wait means the pool's own limit.
    env.register_fn(
        "sys_pg_acquire",
        cb(|a| {
            let wait = u64::try_from(arg_int(a, 1)).ok().map(Duration::from_millis);
            answer(HANDLES.acquire(arg_int(a, 0), wait).map(Value::Int))
        }),
    );
    env.register_fn(
        "sys_pg_close",
        cb(|a| Value::Bool(HANDLES.close(arg_int(a, 0)))),
    );
    env.register_fn(
        "sys_pg_query",
        cb(|a| answer(statement(a).map(Table::into_maps))),
    );
    env.register_fn(
        "sys_pg_table",
        cb(|a| answer(statement(a).map(Table::into_record))),
    );
    env.register_fn(
        "sys_pg_run",
        cb(|a| answer(statement(a).map(|t| Value::Int(t.affected)))),
    );
    env.register_fn("sys_pg_last_error", cb(|_| Handles::<Client>::last_error()));
    env.register_fn(
        "sys_pg_exec",
        cb(|a| {
            answer(
                HANDLES
                    .with(arg_int(a, 0), |c| c.simple(&arg_str(a, 1), None, None))
                    .map(|t| Value::Int(t.affected)),
            )
        }),
    );
    env.register_fn(
        "sys_pg_copy_in",
        cb(|a| {
            let data = payload_bytes(a.get(2));
            answer(
                HANDLES
                    .with(arg_int(a, 0), |c| {
                        c.simple(&arg_str(a, 1), Some(&data), None)
                    })
                    .map(|t| Value::Int(t.affected)),
            )
        }),
    );
    // sys_pg_copy_rows(h, sql, rows) -> count: `rows` is an array of arrays.
    env.register_fn(
        "sys_pg_copy_rows",
        cb(|a| {
            answer(
                HANDLES
                    .with(arg_int(a, 0), |c| {
                        let data =
                            copy_text(a.get(2).unwrap_or(&super::NONE)).map_err(Fail::Client)?;
                        c.simple(&arg_str(a, 1), Some(&data), None)
                    })
                    .map(|t| Value::Int(t.affected)),
            )
        }),
    );
    env.register_fn(
        "sys_pg_copy_out",
        cb(|a| {
            answer(HANDLES.with(arg_int(a, 0), |c| {
                let mut out = Vec::new();
                c.simple(&arg_str(a, 1), None, Some(&mut out))?;
                Ok(Value::from(out))
            }))
        }),
    );
    // sys_pg_wait_notify(h, ms) -> every notification at hand, once one arrives; [] on timeout.
    env.register_fn(
        "sys_pg_wait_notify",
        cb(|a| {
            answer(HANDLES.with(arg_int(a, 0), |c| {
                let mut all = Vec::new();
                let mut wait = arg_int(a, 1);
                while let Some((channel, payload, pid)) = c.wait_notice(wait)? {
                    all.push(Value::record([
                        ("channel", Value::Str(channel.into())),
                        ("payload", Value::Str(payload.into())),
                        ("pid", Value::Int(i64::from(pid))),
                    ]));
                    wait = 0;
                }
                Ok(Value::Array(all.into()))
            }))
        }),
    );
    env.register_fn(
        "sys_pg_status",
        cb(|a| {
            answer(HANDLES.with(arg_int(a, 0), |c| {
                let text = |s: &str| Value::Str(s.to_string().into());
                Ok(Value::record([
                    (
                        "tx",
                        text(match c.status {
                            b'T' => "active",
                            b'E' => "failed",
                            _ => "idle",
                        }),
                    ),
                    ("tls", Value::Bool(c.encrypted)),
                    ("pid", Value::Int(i64::from(c.pid))),
                    (
                        "version",
                        text(
                            c.parameters
                                .get("server_version")
                                .map_or("", String::as_str),
                        ),
                    ),
                ]))
            }))
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::super::lock;
    use super::*;

    #[test]
    fn urls() {
        let c = Config::parse(
            "postgres://u%40x:p%3Aw@db.example:6543/shop?sslmode=require&connect_timeout=3",
        )
        .unwrap();
        assert_eq!((c.user.as_str(), c.password.as_str()), ("u@x", "p:w"));
        assert_eq!(
            (c.host.as_str(), c.port, c.dbname.as_str()),
            ("db.example", 6543, "shop")
        );
        assert_eq!((c.tls, c.connect_timeout), (Tls::Require, 3));
        let c = Config::parse("postgresql://bob@[::1]").unwrap();
        assert_eq!(
            (c.host.as_str(), c.port, c.dbname.as_str()),
            ("::1", 5432, "bob")
        );
        for bad in [
            "mysql://x",
            "postgres://h:99999/d",
            "postgres://h/d?sslmode=maybe",
            "postgres://h/d?slmode=require",
            "postgres://%zz@h",
        ] {
            assert!(Config::parse(bad).is_err(), "{bad}");
        }
    }

    /// The exchange printed in RFC 7677 §3.
    #[test]
    fn scram_matches_the_rfc_vector() {
        let mut s = Scram::new("user", "rOprNGfwEbeRWgbNEkqO".into(), None);
        assert_eq!(s.first(), "n,,n=user,r=rOprNGfwEbeRWgbNEkqO");
        let reply = s
            .answer("pencil", "r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096")
            .unwrap();
        assert_eq!(
            reply,
            "c=biws,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,p=dHzbZapWIk4jUhN+Ute9ytag9zjfMHgsqmmiz7AndVQ="
        );
        s.verify("v=6rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4=")
            .unwrap();
        assert!(
            s.verify("v=7rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4=")
                .is_err()
        );
        assert!(s.answer("pencil", "r=other,s=AA==,i=4096").is_err());
        assert!(
            s.answer("pencil", "r=rOprNGfwEbeRWgbNEkqO,s=AA==,i=4096")
                .is_err()
        );
    }

    #[test]
    fn channel_binding_hashes_by_signature_algorithm() {
        // A certificate reduced to its frame: SEQUENCE { tbs, SEQUENCE { OID }, BIT STRING }.
        let cert = |oid: &[u8]| {
            let mut alg = vec![0x06, oid.len() as u8];
            alg.extend_from_slice(oid);
            let mut body = vec![0x30, 0, 0x30, alg.len() as u8];
            body.extend_from_slice(&alg);
            body.extend_from_slice(&[3, 1, 0]);
            let mut c = vec![0x30, body.len() as u8];
            c.extend_from_slice(&body);
            c
        };
        let size = |oid: &[u8]| end_point(&cert(oid)).map(|h| h.len());
        assert_eq!(
            size(&[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, 11]),
            Some(32)
        );
        assert_eq!(
            size(&[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, 13]),
            Some(64)
        );
        assert_eq!(size(&[0x2a, 0x86, 0x48, 0xce, 0x3d, 4, 3, 3]), Some(48));
        assert_eq!(size(&[0x2b, 0x65, 0x70]), None);
        assert_eq!(end_point(&[0x30, 0x84, 0xff]), None);
    }

    #[test]
    fn values_encode_to_postgres_text() {
        let t = |v: Value| encode(&v).unwrap().unwrap();
        assert_eq!(t(Value::from(vec![0, 255, 16])), "\\x00ff10");
        assert_eq!(t(Value::ArrayI64(vec![1, -2].into())), "{\"1\",\"-2\"}");
        assert_eq!(
            t(Value::Array(
                vec![Value::Str("a\"b\\c,}".into()), Value::Null].into()
            )),
            "{\"a\\\"b\\\\c,}\",NULL}"
        );
        assert_eq!(t(Value::Float(f64::NEG_INFINITY)), "-Infinity");
        assert!(encode(&Value::Null).unwrap().is_none());
        assert!(encode(&Value::Str("a\0b".into())).is_err());
        assert!(encode(&Value::Error("x".into())).is_err());
    }

    #[test]
    fn copy_rows_escape_what_copy_gives_a_meaning() {
        let row = |v: Vec<Value>| Value::Array(v.into());
        let rows = row(vec![
            row(vec![Value::Str("a\tb\\N\r\n".into()), Value::Null]),
            row(vec![Value::from(vec![0, 9]), Value::Bool(true)]),
        ]);
        assert_eq!(
            copy_text(&rows).unwrap(),
            b"a\\tb\\\\N\\r\\n\t\\N\n\\\\x0009\tt\n"
        );
        assert!(copy_text(&row(vec![Value::Int(1), Value::Bool(true)])).is_err());
    }

    #[test]
    fn values_decode_by_type() {
        assert!(matches!(decode(16, b"t"), Value::Bool(true)));
        assert!(matches!(
            decode(20, b"-9223372036854775808"),
            Value::Int(i64::MIN)
        ));
        assert!(matches!(decode(701, b"NaN"), Value::Float(f) if f.is_nan()));
        assert!(matches!(decode(17, b"\\x00ff"), Value::Bytes(b) if b == [0, 255]));
        assert!(matches!(decode(1700, b"12.3400"), Value::Str(s) if s == "12.3400"));
    }

    #[test]
    fn a_lying_server_only_causes_errors() {
        use std::io::{Read, Write};
        for reply in [
            &b"R\0\0\0\x08\0\0\0\x0b"[..],
            b"R\x7f\xff\xff\xff",
            b"R\0\0\0\x03",
            b"E\0\0\0\x06Cx",
            b"?\0\0\0\x04",
            b"R\0\0\0\x0c\0\0\0\x05ab",
            b"",
        ] {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = l.local_addr().unwrap().port();
            let reply = reply.to_vec();
            let h = std::thread::spawn(move || {
                let (mut s, _) = l.accept().unwrap();
                let mut b = [0u8; 512];
                let _ = s.read(&mut b);
                let _ = s.write_all(&reply);
            });
            let c = Config::parse(&format!(
                "postgres://u@127.0.0.1:{port}/d?sslmode=disable&connect_timeout=2"
            ))
            .unwrap();
            assert!(Client::connect(&c).is_err());
            h.join().unwrap();
        }
    }

    #[test]
    fn session_changes_are_noticed() {
        assert!(changes_session("SELECT set_config('a.b', 'c', false)"));
        assert!(changes_session("SELECT PG_TRY_ADVISORY_LOCK(1)"));
        assert!(changes_session("/* x */ CREATE LOCAL TEMP TABLE t (a int)"));
        assert!(changes_session("SELECT 1 AS a INTO TEMPORARY t"));
        assert!(!changes_session("SELECT temp FROM sensors"));
        assert!(!changes_session("CREATE TABLE template (a int)"));
    }

    /// What the fake server below was asked, as `kind text`.
    type Log = Arc<std::sync::Mutex<Vec<String>>>;

    /// A server for tests on a free port. It serves any number of connections: it runs no SQL, but
    /// answers each statement with one row that holds the text of the statement.
    ///
    /// * `INSERT …` is refused, as by a unique constraint
    /// * `SELECT garbled` gets a row that is shorter than it claims
    /// * `SELECT silence` makes it stop answering, with the connection open
    fn fake_server(login: Vec<Vec<u8>>) -> (u16, Log) {
        use std::io::{Read, Write};
        fn msg(tag: u8, body: &[u8]) -> Vec<u8> {
            let mut o = Out::default();
            o.msg(tag, |b| b.extend_from_slice(body));
            o.0
        }
        fn result(sql: &str) -> Vec<u8> {
            let done = |tag: &str| msg(b'C', &[tag.as_bytes(), b"\0"].concat());
            let verb = first_word(sql).to_ascii_uppercase();
            match verb.as_str() {
                "" => msg(b'I', b""),
                "INSERT" => msg(b'E', b"SERROR\0C23505\0Mduplicate key\0\0"),
                "SELECT" if sql.contains("garbled") => {
                    [msg(b'D', b"\0\x01\0\0\x01\xf4short"), done("SELECT 1")].concat()
                }
                "SELECT" => {
                    let mut row = vec![0, 1];
                    row.extend_from_slice(&(sql.len() as i32).to_be_bytes());
                    row.extend_from_slice(sql.as_bytes());
                    [msg(b'D', &row), done("SELECT 1")].concat()
                }
                _ => done(&verb),
            }
        }
        fn serve(mut s: TcpStream, login: &[Vec<u8>], log: &Log) -> io::Result<()> {
            let columns = msg(b'T', b"\0\x01x\0\0\0\0\0\0\0\0\0\0\x19\0\0\0\0\0\0\0\0");
            let ready = msg(b'Z', b"I");
            let mut len = [0u8; 4];
            s.read_exact(&mut len)?;
            s.read_exact(&mut vec![0; u32::from_be_bytes(len) as usize - 4])?;
            for m in login {
                s.write_all(&msg(b'R', m))?;
            }
            s.write_all(&[msg(b'R', &[0; 4]), ready.clone()].concat())?;
            let mut known = HashMap::new();
            let (mut sql, mut failed) = (String::new(), false);
            loop {
                let mut head = [0u8; 5];
                s.read_exact(&mut head)?;
                let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
                let mut body = vec![0; len - 4];
                s.read_exact(&mut body)?;
                let mut b = Body(&body);
                let mut text = || b.cstr().unwrap_or_default();
                let reply = match head[0] {
                    b'Q' => {
                        let q = text();
                        lock(log).push(format!("Q {q}"));
                        [columns.clone(), result(&q), ready.clone()].concat()
                    }
                    b'S' => {
                        failed = false;
                        ready.clone()
                    }
                    _ if failed => continue,
                    b'P' => {
                        let (name, q) = (text(), text());
                        lock(log).push(format!("P {name} {q}"));
                        known.insert(name, q);
                        msg(b'1', b"")
                    }
                    b'C' => {
                        let name = text()[1..].to_string();
                        lock(log).push(format!("C {name}"));
                        known.remove(&name);
                        msg(b'3', b"")
                    }
                    b'B' => {
                        text();
                        sql.clone_from(&known[&text()]);
                        msg(b'2', b"")
                    }
                    b'D' => columns.clone(),
                    b'E' => {
                        lock(log).push(format!("E {sql}"));
                        failed = sql.starts_with("INSERT");
                        result(&sql)
                    }
                    _ => return Ok(()),
                };
                if lock(log).last().is_some_and(|q| q.ends_with("silence")) {
                    // Hold the connection until the client gives up.
                    s.read_to_end(&mut Vec::new())?;
                    return Ok(());
                }
                s.write_all(&reply)?;
            }
        }
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let log = Log::default();
        let seen = Arc::clone(&log);
        std::thread::spawn(move || {
            while let Ok((s, _)) = l.accept() {
                let (login, seen) = (login.clone(), Arc::clone(&seen));
                std::thread::spawn(move || serve(s, &login, &seen));
            }
        });
        (port, log)
    }

    fn fake_config(port: u16, more: &str) -> Config {
        let url = format!("postgres://u:pw@127.0.0.1:{port}/d?connect_timeout=1{more}");
        Config::parse(&format!("{url}&sslmode=disable")).unwrap()
    }

    fn ask(h: i64, sql: &str) -> Result<String, String> {
        HANDLES
            .with(h, |c| c.query(sql, &[]))
            .map(|t| t.rows.first().map_or(String::new(), |r| r[0].as_str()))
    }

    #[test]
    fn a_server_that_skips_the_password_is_refused() {
        let scram = b"\0\0\0\x0aSCRAM-SHA-256\0\0".to_vec();
        let zeros = format!("v={}", base64_encode(&[0; 32]));
        let last = [&b"\0\0\0\x0c"[..], zeros.as_bytes()].concat();
        for (login, why) in [
            (vec![scram.clone(), last], "skipped the password"),
            (vec![scram], "without the server proving itself"),
        ] {
            let (port, _) = fake_server(login);
            let e = Client::connect(&fake_config(port, "")).err().unwrap();
            assert!(e.text("pg").contains(why), "{e:?}");
        }
        for step in [vec![0, 0, 0, 3], vec![0, 0, 0, 5, 1, 2, 3, 4]] {
            let (port, _) = fake_server(vec![step]);
            let c = fake_config(port, "&channel_binding=require");
            let e = Client::connect(&c).err().unwrap();
            assert!(e.text("pg").contains("without channel binding"), "{e:?}");
        }
    }

    #[test]
    fn a_garbled_answer_ends_the_session() {
        let (port, _) = fake_server(vec![]);
        let pool = HANDLES.pool(Ok(fake_config(port, "")), 1).unwrap();
        assert_eq!(ask(pool, "SELECT 1").unwrap(), "SELECT 1");
        assert!(ask(pool, "SELECT garbled").is_err());
        for sql in ["SELECT 2", "SELECT 3"] {
            assert_eq!(ask(pool, sql).unwrap(), sql);
        }
        HANDLES.close(pool);
        let one = HANDLES.connect(Ok(fake_config(port, ""))).unwrap();
        assert!(ask(one, "SELECT garbled").is_err());
        assert!(ask(one, "SELECT 2").unwrap_err().contains("closed"));
        HANDLES.close(one);
    }

    #[test]
    fn a_refused_statement_is_prepared_once() {
        let (port, log) = fake_server(vec![]);
        let h = HANDLES
            .connect(Ok(fake_config(port, "&statement_cache=2")))
            .unwrap();
        for _ in 0..5 {
            assert!(ask(h, "INSERT 1").unwrap_err().contains("23505"));
        }
        let count = |kind: &str| lock(&log).iter().filter(|q| q.starts_with(kind)).count();
        assert_eq!((count("P "), count("E ")), (1, 5));
        for n in 2..12 {
            assert!(ask(h, &format!("INSERT {n}")).is_err());
        }
        assert_eq!(count("P ") - count("C "), 2);
        HANDLES.close(h);
    }

    #[test]
    fn nothing_of_a_session_reaches_its_next_user() {
        let (port, log) = fake_server(vec![]);
        let pool = HANDLES.pool(Ok(fake_config(port, "")), 1).unwrap();
        let forgets = || {
            let mut log = lock(&log);
            let n = log
                .iter()
                .filter(|q| q.contains(FORGET_SESSION) || q.contains("DISCARD ALL"));
            let n = n.count();
            log.clear();
            n
        };
        ask(pool, "SELECT 1").unwrap();
        ask(pool, "UPDATE t SET a = 1").unwrap();
        assert_eq!(forgets(), 0);
        for sql in [
            "SELECT set_config('app.user', '7', false)",
            "/* x */ SET app.user = 7",
            "select Pg_Advisory_Lock(1)",
            "CREATE TEMP TABLE t (a int)",
            "PREPARE p AS SELECT 1",
        ] {
            ask(pool, sql).unwrap();
            assert_eq!(forgets(), 1, "{sql}");
        }
        // A function may change anything, so a session that was held is always cleaned.
        let session = HANDLES.acquire(pool, None).unwrap();
        ask(session, "SELECT my_function()").unwrap();
        assert_eq!(forgets(), 0);
        HANDLES.close(session);
        assert_eq!(forgets(), 1);
        HANDLES.close(pool);
    }

    #[test]
    fn a_silent_server_does_not_hold_the_pool() {
        let (port, _) = fake_server(vec![]);
        let mut c = Client::connect(&fake_config(port, "")).unwrap();
        assert!(c.alive(Duration::from_secs(60)));
        c.dirty = true;
        assert!(c.reset(false).is_ok());
        let mut out = Out::default();
        out.msg(b'Q', |b| put_cstr(b, "SELECT silence"));
        c.send(&out).unwrap();
        let since = Instant::now();
        assert!(!c.alive(Duration::from_secs(60)));
        assert!(c.broken());
        assert!(since.elapsed() < Duration::from_secs(5));
    }
}
