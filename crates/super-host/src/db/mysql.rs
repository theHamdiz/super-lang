//! MySQL and MariaDB client: the 4.1+ protocol over TCP or TLS.
//!
//! Statements with parameters are prepared on the server and use the binary protocol, so values
//! never pass through SQL text. Types without a natural Super counterpart (decimal, dates, times)
//! arrive as the server's own exact text.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::thread::LocalKey;
use std::time::Duration;

use aws_lc_rs::rsa::{OAEP_SHA1_MGF1SHA1, OaepPublicEncryptingKey, PublicEncryptingKey};
use rustls::pki_types::SubjectPublicKeyInfoDer;
use rustls::pki_types::pem::PemObject;
use sha1::Sha1;
use sha2::{Digest, Sha256};
use super_runtime::{HostEnv, Value};

use super::pool::{Handles, Link};
use super::wire::{self, Fail, ServerError, Tls, Url, Wire, protocol};
use super::{Table, first_word, params, words};
use crate::host_sys::{Stream, arg_int, arg_str, cb, err_val, tls};

/// Largest message accepted from a server (the server's own ceiling for `max_allowed_packet`).
const MAX_MESSAGE: usize = 1 << 30;
const MAX_FRAME: usize = 0xff_ffff;
const STATEMENT_CACHE: usize = 256;
/// `utf8mb4_general_ci`, known to every MySQL and MariaDB version in use.
const UTF8MB4: u8 = 45;
/// Marks bytes that are not text.
const BINARY: u16 = 63;

mod cap {
    pub const LONG_PASSWORD: u32 = 1;
    /// `affected` counts matched rows, like the other databases, not only changed ones.
    pub const FOUND_ROWS: u32 = 1 << 1;
    pub const LONG_FLAG: u32 = 1 << 2;
    pub const CONNECT_WITH_DB: u32 = 1 << 3;
    pub const PROTOCOL_41: u32 = 1 << 9;
    pub const SSL: u32 = 1 << 11;
    pub const TRANSACTIONS: u32 = 1 << 13;
    pub const SECURE_CONNECTION: u32 = 1 << 15;
    pub const MULTI_STATEMENTS: u32 = 1 << 16;
    pub const MULTI_RESULTS: u32 = 1 << 17;
    pub const PS_MULTI_RESULTS: u32 = 1 << 18;
    pub const PLUGIN_AUTH: u32 = 1 << 19;
    pub const PLUGIN_AUTH_LENENC: u32 = 1 << 21;
    pub const DEPRECATE_EOF: u32 = 1 << 24;
}

const IN_TRANSACTION: u16 = 1;
const MORE_RESULTS: u16 = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    host: String,
    port: u16,
    user: String,
    password: String,
    dbname: String,
    tls: Tls,
    sslrootcert: String,
    connect_timeout: u64,
    pool_timeout: u64,
    statement_cache: usize,
    public_key_retrieval: bool,
}

impl Config {
    /// `mysql://user:password@host:port/db?sslmode=…&sslrootcert=…&connect_timeout=…`
    pub fn parse(url: &str) -> Result<Self, String> {
        let u = Url::parse(url, &["mysql", "mariadb"], 3306)?;
        let mut c = Self {
            host: u.host,
            port: u.port,
            user: if u.user.is_empty() {
                "root".into()
            } else {
                u.user
            },
            password: u.password,
            dbname: u.db,
            tls: Tls::Prefer,
            sslrootcert: String::new(),
            connect_timeout: 10,
            pool_timeout: 30,
            statement_cache: STATEMENT_CACHE,
            public_key_retrieval: false,
        };
        for (k, v) in u.params {
            match k.as_str() {
                "sslmode" | "ssl-mode" => c.tls = Tls::parse(&v)?,
                "sslrootcert" | "ssl-ca" => c.sslrootcert = v,
                "connect_timeout" => c.connect_timeout = wire::number(&k, &v)?.max(1),
                "pool_timeout" => c.pool_timeout = wire::number(&k, &v)?,
                "statement_cache" => c.statement_cache = wire::number(&k, &v)? as usize,
                "allow_public_key_retrieval" => {
                    c.public_key_retrieval = matches!(v.as_str(), "true" | "1");
                }
                _ => return Err(format!("unknown url parameter `{k}`")),
            }
        }
        Ok(c)
    }
}

/// Cursor over one message. Every read is bounds-checked: a hostile or buggy server can only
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

    /// Little-endian unsigned integer of `n` (at most 8) bytes.
    fn uint(&mut self, n: usize) -> Wire<u64> {
        Ok(self
            .take(n)?
            .iter()
            .rev()
            .fold(0, |acc, &b| acc << 8 | u64::from(b)))
    }

    fn u8(&mut self) -> Wire<u8> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Wire<u16> {
        Ok(self.uint(2)? as u16)
    }

    fn u32(&mut self) -> Wire<u32> {
        Ok(self.uint(4)? as u32)
    }

    fn lenenc(&mut self) -> Wire<u64> {
        match self.u8()? {
            n @ 0..=250 => Ok(u64::from(n)),
            0xfc => self.uint(2),
            0xfd => self.uint(3),
            0xfe => self.uint(8),
            _ => Err(protocol("bad length")),
        }
    }

    fn bytes(&mut self) -> Wire<&'a [u8]> {
        let n = usize::try_from(self.lenenc()?).map_err(|_| protocol("bad length"))?;
        self.take(n)
    }

    /// Up to the next zero byte, or everything that is left.
    fn cstr(&mut self) -> &'a [u8] {
        let end = self.0.iter().position(|&b| b == 0).unwrap_or(self.0.len());
        let s = &self.0[..end];
        self.0 = self.0.get(end + 1..).unwrap_or_default();
        s
    }
}

fn put_lenenc(b: &mut Vec<u8>, n: usize) {
    let n = n as u64;
    match n {
        0..=250 => b.push(n as u8),
        251..=0xffff => {
            b.push(0xfc);
            b.extend_from_slice(&n.to_le_bytes()[..2]);
        }
        0x1_0000..=0xff_ffff => {
            b.push(0xfd);
            b.extend_from_slice(&n.to_le_bytes()[..3]);
        }
        _ => {
            b.push(0xfe);
            b.extend_from_slice(&n.to_le_bytes());
        }
    }
}

fn put_bytes(b: &mut Vec<u8>, s: &[u8]) {
    put_lenenc(b, s.len());
    b.extend_from_slice(s);
}

fn xor(a: impl IntoIterator<Item = u8>, b: impl IntoIterator<Item = u8>) -> Vec<u8> {
    a.into_iter().zip(b).map(|(a, b)| a ^ b).collect()
}

/// `mysql_native_password`: SHA1(p) ^ SHA1(nonce + SHA1(SHA1(p)))
fn native_password(password: &str, nonce: &[u8]) -> Vec<u8> {
    if password.is_empty() {
        return Vec::new();
    }
    let once = Sha1::digest(password.as_bytes());
    let twice = Sha1::digest(once);
    xor(
        once,
        Sha1::new()
            .chain_update(nonce)
            .chain_update(twice)
            .finalize(),
    )
}

/// `caching_sha2_password`: SHA256(p) ^ SHA256(SHA256(SHA256(p)) + nonce)
fn caching_sha2(password: &str, nonce: &[u8]) -> Vec<u8> {
    if password.is_empty() {
        return Vec::new();
    }
    let once = Sha256::digest(password.as_bytes());
    let twice = Sha256::digest(once);
    xor(
        once,
        Sha256::new()
            .chain_update(twice)
            .chain_update(nonce)
            .finalize(),
    )
}

/// The password under the server's RSA key, for a first login without TLS.
fn rsa_password(password: &str, nonce: &[u8], pem: &[u8]) -> Result<Vec<u8>, String> {
    let bad = |_| "the server sent an unusable RSA key".to_string();
    let der = SubjectPublicKeyInfoDer::from_pem_slice(pem)
        .map_err(|e| format!("the server's RSA key: {e}"))?;
    let key = PublicEncryptingKey::from_der(der.as_ref())
        .map_err(|e| format!("the server's RSA key: {e}"))?;
    let key = OaepPublicEncryptingKey::new(key).map_err(bad)?;
    let clear = xor(password.bytes().chain([0]), nonce.iter().copied().cycle());
    let mut out = vec![0; key.ciphertext_size()];
    let n = key
        .encrypt(&OAEP_SHA1_MGF1SHA1, &clear, &mut out, None)
        .map_err(bad)?
        .len();
    out.truncate(n);
    Ok(out)
}

#[derive(Clone, Debug)]
struct Column {
    name: String,
    kind: u8,
    binary: bool,
    unsigned: bool,
    /// `TINYINT(1)`, which is what `BOOLEAN` means here.
    boolean: bool,
    decimals: u8,
}

impl Column {
    fn parse(body: &[u8]) -> Wire<Self> {
        let mut b = Body(body);
        for _ in 0..4 {
            b.bytes()?;
        }
        let name = String::from_utf8_lossy(b.bytes()?).into_owned();
        b.bytes()?;
        b.lenenc()?;
        let charset = b.u16()?;
        let length = b.u32()?;
        let kind = b.u8()?;
        let flags = b.u16()?;
        let unsigned = flags & 32 != 0;
        Ok(Self {
            name,
            kind,
            binary: charset == BINARY,
            unsigned,
            boolean: kind == 1 && length == 1 && !unsigned,
            decimals: b.u8()?,
        })
    }

    fn integer(&self, n: i64) -> Value {
        match n {
            0 | 1 if self.boolean => Value::Bool(n == 1),
            n => Value::Int(n),
        }
    }

    /// A value sent as bytes: every cell of a text result, and the variable-size binary types.
    fn text_value(&self, raw: &[u8]) -> Value {
        let text = || String::from_utf8_lossy(raw).into_owned();
        match self.kind {
            // BIT
            16 if raw.len() <= 8 => {
                let n = raw.iter().fold(0u64, |acc, &b| acc << 8 | u64::from(b));
                i64::try_from(n).map_or_else(|_| Value::Str(n.to_string().into()), Value::Int)
            }
            1 | 2 | 3 | 8 | 9 | 13 => {
                let t = text();
                t.parse().map_or(Value::Str(t.into()), |n| self.integer(n))
            }
            4 | 5 => {
                let t = text();
                t.parse().map_or(Value::Str(t.into()), Value::Float)
            }
            // VECTOR and GEOMETRY are binary; the string and blob types say so by charset.
            242 | 255 => Value::from(raw.to_vec()),
            249..=254 if self.binary => Value::from(raw.to_vec()),
            _ => Value::Str(text().into()),
        }
    }

    fn fraction(&self, micros: u32) -> String {
        match usize::from(self.decimals) {
            n @ 1..=6 => format!(".{}", &format!("{micros:06}")[..n]),
            _ if micros > 0 => format!(".{micros:06}"),
            _ => String::new(),
        }
    }

    /// One non-null cell of a binary-protocol row.
    fn binary_value(&self, b: &mut Body<'_>) -> Wire<Value> {
        Ok(match self.kind {
            1 | 2 | 3 | 8 | 9 | 13 => {
                let size = match self.kind {
                    1 => 1,
                    2 | 13 => 2,
                    8 => 8,
                    _ => 4,
                };
                let n = b.uint(size)?;
                if self.unsigned || self.kind == 13 {
                    i64::try_from(n).map_or_else(|_| Value::Str(n.to_string().into()), Value::Int)
                } else {
                    // Sign-extend from the column's width.
                    let shift = 64 - 8 * size as u32;
                    self.integer((n << shift).cast_signed() >> shift)
                }
            }
            4 => {
                // Through text, so 1.1 stored as FLOAT reads as 1.1.
                let f = f32::from_bits(b.u32()?);
                Value::Float(f.to_string().parse().unwrap_or_else(|_| f64::from(f)))
            }
            5 => Value::Float(f64::from_bits(b.uint(8)?)),
            // DATE, TIMESTAMP, DATETIME
            7 | 10 | 12 => {
                let mut d = Body(b.bytes()?);
                let (mut y, mut mo, mut da, mut h, mut mi, mut s, mut us) = (0, 0, 0, 0, 0, 0, 0);
                if !d.0.is_empty() {
                    (y, mo, da) = (d.u16()?, d.u8()?, d.u8()?);
                }
                if !d.0.is_empty() {
                    (h, mi, s) = (d.u8()?, d.u8()?, d.u8()?);
                }
                if !d.0.is_empty() {
                    us = d.u32()?;
                }
                let date = format!("{y:04}-{mo:02}-{da:02}");
                Value::Str(if self.kind == 10 {
                    date.into()
                } else {
                    format!("{date} {h:02}:{mi:02}:{s:02}{}", self.fraction(us)).into()
                })
            }
            // TIME
            11 => {
                let mut d = Body(b.bytes()?);
                let (mut minus, mut hours, mut mi, mut s, mut us) = (false, 0, 0, 0, 0);
                if !d.0.is_empty() {
                    minus = d.u8()? != 0;
                    let days = d.u32()?;
                    hours = u64::from(days) * 24 + u64::from(d.u8()?);
                    (mi, s) = (d.u8()?, d.u8()?);
                }
                if !d.0.is_empty() {
                    us = d.u32()?;
                }
                let sign = if minus { "-" } else { "" };
                Value::Str(format!("{sign}{hours:02}:{mi:02}:{s:02}{}", self.fraction(us)).into())
            }
            6 => super::NONE,
            _ => self.text_value(b.bytes()?),
        })
    }
}

/// Append a parameter's type and value. NULL has no value; the caller sets its bit.
fn encode(v: &Value, types: &mut Vec<u8>, data: &mut Vec<u8>) -> Result<bool, String> {
    let kind = match v {
        Value::Null | Value::Optional(None) => 6,
        Value::Optional(Some(v)) => return encode(v, types, data),
        Value::Bool(b) => {
            data.push(u8::from(*b));
            1
        }
        Value::Int(n) => {
            data.extend_from_slice(&n.to_le_bytes());
            8
        }
        Value::Float(f) if !f.is_finite() => return Err(format!("the server cannot store {f}")),
        Value::Float(f) => {
            data.extend_from_slice(&f.to_le_bytes());
            5
        }
        Value::Str(s) => {
            put_bytes(data, s.as_bytes());
            253
        }
        Value::Bytes(b) => {
            put_bytes(data, b);
            252
        }
        Value::Map(_)
        | Value::Struct { .. }
        | Value::Array(_)
        | Value::ArrayI64(_)
        | Value::ArrayF64(_) => {
            put_bytes(data, crate::encode_json_value(v).as_bytes());
            253
        }
        Value::Error(e) => return Err(format!("a parameter is an error value: {e}")),
        other => return Err(format!("cannot send {other:?}")),
    };
    types.extend_from_slice(&[kind, 0]);
    Ok(kind == 6)
}

fn server_error(body: &[u8]) -> Wire<ServerError> {
    let mut b = Body(body);
    b.u8()?;
    let number = i64::from(b.u16()?);
    let mut code = "HY000".to_string();
    if b.0.first() == Some(&b'#') {
        b.u8()?;
        code = String::from_utf8_lossy(b.take(5)?).into_owned();
    }
    Ok(ServerError {
        code,
        number,
        message: String::from_utf8_lossy(b.0).into_owned(),
        ..ServerError::default()
    })
}

fn refused(body: &[u8]) -> Fail {
    server_error(body).map_or_else(|e| e, |e| Fail::Server(Box::new(e)))
}

/// Statements whose effect would outlive the borrower of a pool connection: settings, variables,
/// locks, temporary tables, and whatever a procedure does.
fn changes_session(sql: &str) -> bool {
    let sql = sql.to_ascii_lowercase();
    let has = |w: &str| words(&sql).any(|x| x == w);
    sql.contains(":=")
        || sql.contains("get_lock")
        // Comments whose content the server runs.
        || sql.contains("/*!")
        || sql.contains("/*m!")
        || match first_word(&sql) {
            "set" | "use" | "lock" | "flush" | "call" | "prepare" | "handler" | "begin" | "xa" => {
                true
            }
            "create" => has("temporary"),
            "select" | "with" | "values" | "table" => sql.contains('@') && has("into"),
            _ => false,
        }
}

#[derive(Clone, Debug)]
struct Prepared {
    id: u32,
    params: usize,
    used: u64,
}

pub struct Client {
    stream: Stream,
    buf: Vec<u8>,
    pos: usize,
    seq: u8,
    caps: u32,
    status: u16,
    broken: bool,
    version: String,
    thread: u32,
    encrypted: bool,
    statements: HashMap<String, Prepared>,
    cache_limit: usize,
    clock: u64,
    /// The session carries settings or locks that must not reach its next user.
    dirty: bool,
    /// The one that the url names, or "".
    database: String,
    /// How long a pool waits for an answer when it checks or cleans the connection.
    patience: Duration,
}

struct Hello {
    version: String,
    thread: u32,
    nonce: Vec<u8>,
    caps: u32,
    plugin: String,
}

impl Hello {
    fn parse(body: &[u8]) -> Wire<Self> {
        if body.first() == Some(&0xff) {
            return Err(refused(body));
        }
        let mut b = Body(body);
        let v = b.u8()?;
        if v != 10 {
            return Err(protocol(format!("handshake version {v} is not supported")));
        }
        let version = String::from_utf8_lossy(b.cstr()).into_owned();
        let thread = b.u32()?;
        let mut nonce = b.take(8)?.to_vec();
        b.u8()?;
        let low = u32::from(b.u16()?);
        b.u8()?;
        b.u16()?;
        let caps = low | u32::from(b.u16()?) << 16;
        let len = usize::from(b.u8()?);
        b.take(10)?;
        nonce.extend_from_slice(b.take(len.saturating_sub(8).max(13))?);
        nonce.truncate(20);
        Ok(Self {
            version,
            thread,
            nonce,
            caps,
            plugin: String::from_utf8_lossy(b.cstr()).into_owned(),
        })
    }
}

impl Client {
    fn login(c: &Config) -> Wire<Self> {
        let dial = || -> Wire<(Self, Hello)> {
            let sock = wire::dial(&c.host, c.port, c.connect_timeout).map_err(Fail::Broken)?;
            let mut me = Self {
                stream: Stream::plain(sock),
                buf: Vec::new(),
                pos: 0,
                seq: 0,
                caps: 0,
                status: 0,
                broken: false,
                version: String::new(),
                thread: 0,
                encrypted: false,
                statements: HashMap::new(),
                cache_limit: c.statement_cache,
                clock: 0,
                dirty: false,
                database: c.dbname.clone(),
                patience: Duration::from_secs(c.connect_timeout),
            };
            let hello = Hello::parse(&me.recv()?)?;
            Ok((me, hello))
        };
        let (mut me, mut hello) = dial()?;
        if c.tls != Tls::Disable {
            match me.start_tls(c, &hello) {
                Ok(()) => {}
                // `prefer` promises no protection, so it may go on without it; the password is
                // still never sent in the clear (see `authenticate`).
                Err(_) if c.tls == Tls::Prefer => (me, hello) = dial()?,
                Err(e) => return Err(Fail::Broken(e)),
            }
        }
        me.authenticate(c, hello)?;
        let _ = me.stream.tcp().set_read_timeout(None);
        let _ = me.stream.tcp().set_write_timeout(None);
        Ok(me)
    }

    /// Capabilities to use, given what the server can do.
    fn wanted(&self, c: &Config, hello: &Hello) -> u32 {
        let optional = cap::FOUND_ROWS
            | cap::LONG_FLAG
            | cap::TRANSACTIONS
            | cap::MULTI_STATEMENTS
            | cap::MULTI_RESULTS
            | cap::PS_MULTI_RESULTS
            | cap::PLUGIN_AUTH
            | cap::PLUGIN_AUTH_LENENC
            | cap::DEPRECATE_EOF
            // MariaDB clears this bit to announce itself.
            | cap::LONG_PASSWORD;
        let mut caps = cap::PROTOCOL_41 | cap::SECURE_CONNECTION | optional & hello.caps;
        if !c.dbname.is_empty() {
            caps |= cap::CONNECT_WITH_DB;
        }
        if self.encrypted {
            caps |= cap::SSL;
        }
        caps
    }

    fn greeting(caps: u32) -> Vec<u8> {
        let mut b = caps.to_le_bytes().to_vec();
        b.extend_from_slice(&(MAX_MESSAGE as u32).to_le_bytes());
        b.push(UTF8MB4);
        b.extend_from_slice(&[0; 23]);
        b
    }

    fn start_tls(&mut self, c: &Config, hello: &Hello) -> Result<(), String> {
        if hello.caps & cap::SSL == 0 {
            return if c.tls == Tls::Prefer {
                Ok(())
            } else {
                Err("the server does not offer TLS and sslmode=require needs it".into())
            };
        }
        let ca = wire::root_cert(&c.sslrootcert)?;
        let text = |e: Fail| e.text("tls");
        self.encrypted = true;
        self.send(&Self::greeting(self.wanted(c, hello)))
            .map_err(text)?;
        // Bytes that arrived before the handshake were not protected by it.
        if self.pos != self.buf.len() || !matches!(wire::pending(self.stream.tcp()), Ok(None)) {
            return Err("the server sent data before the TLS handshake".into());
        }
        let sock = self.stream.tcp().try_clone().map_err(|e| e.to_string())?;
        let t = tls::connect(sock, &c.host, "", &ca, None).map_err(|e| {
            format!(
                "{e} (sslmode=require verifies the certificate; pass sslrootcert=<file> for a private CA)"
            )
        })?;
        self.stream = Stream::Tls(Arc::new(t));
        Ok(())
    }

    fn authenticate(&mut self, c: &Config, hello: Hello) -> Wire<()> {
        if hello.caps & cap::PROTOCOL_41 == 0 {
            return Err(Fail::Broken(format!("server {} is too old", hello.version)));
        }
        let mut plugin = hello.plugin.clone();
        let mut nonce = hello.nonce.clone();
        if !matches!(
            plugin.as_str(),
            "mysql_native_password" | "caching_sha2_password"
        ) {
            // The server will name the account's real method after this first try.
            plugin = "mysql_native_password".into();
        }
        self.caps = self.wanted(c, &hello);
        let scramble = |plugin: &str, nonce: &[u8]| match plugin {
            "mysql_native_password" => Ok(native_password(&c.password, nonce)),
            "caching_sha2_password" => Ok(caching_sha2(&c.password, nonce)),
            other => Err(Fail::Broken(format!(
                "login method `{other}` is not supported"
            ))),
        };
        let mut b = Self::greeting(self.caps);
        b.extend_from_slice(c.user.as_bytes());
        b.push(0);
        let answer = scramble(&plugin, &nonce)?;
        b.push(answer.len() as u8);
        b.extend_from_slice(&answer);
        if self.caps & cap::CONNECT_WITH_DB != 0 {
            b.extend_from_slice(c.dbname.as_bytes());
            b.push(0);
        }
        if self.caps & cap::PLUGIN_AUTH != 0 {
            b.extend_from_slice(plugin.as_bytes());
            b.push(0);
        }
        self.send(&b)?;
        self.version = hello.version;
        self.thread = hello.thread;
        loop {
            let body = self.recv()?;
            match body.first() {
                Some(0x00) => {
                    self.ok(&body)?;
                    return Ok(());
                }
                Some(0xff) => return Err(refused(&body)),
                Some(0xfe) => {
                    let mut b = Body(&body[1..]);
                    plugin = String::from_utf8_lossy(b.cstr()).into_owned();
                    nonce = b.0.strip_suffix(&[0]).unwrap_or(b.0).to_vec();
                    self.send(&scramble(&plugin, &nonce)?)?;
                }
                Some(0x01) if plugin == "caching_sha2_password" => match body.get(1) {
                    // The server knew the password hash already; OK follows.
                    Some(3) => {}
                    Some(4) => self.full_sha2(c, &nonce)?,
                    _ => return Err(protocol("unexpected login step")),
                },
                _ => return Err(protocol("unexpected message during login")),
            }
        }
    }

    /// The server has not cached this account's hash and needs the password itself.
    fn full_sha2(&mut self, c: &Config, nonce: &[u8]) -> Wire<()> {
        if self.encrypted {
            let mut p = c.password.as_bytes().to_vec();
            p.push(0);
            return self.send(&p);
        }
        // Without TLS the key itself is unauthenticated: someone in the middle could offer theirs.
        let local = self
            .stream
            .tcp()
            .peer_addr()
            .is_ok_and(|a| a.ip().is_loopback());
        if !local && !c.public_key_retrieval {
            return Err(Fail::Broken(
                "refusing to send the password without TLS; use sslmode=require, or \
                 allow_public_key_retrieval=true on a network you trust"
                    .into(),
            ));
        }
        self.send(&[2])?;
        let key = self.recv()?;
        match key.first() {
            Some(1) => {
                let sealed = rsa_password(&c.password, nonce, &key[1..]).map_err(Fail::Broken)?;
                self.send(&sealed)
            }
            Some(0xff) => Err(refused(&key)),
            _ => Err(protocol("no RSA key")),
        }
    }

    /// Send one message, split into frames.
    fn send(&mut self, body: &[u8]) -> Wire<()> {
        let mut out = Vec::with_capacity(body.len() + 4);
        let mut rest = body;
        loop {
            let (part, tail) = rest.split_at(rest.len().min(MAX_FRAME));
            out.extend_from_slice(&(part.len() as u32).to_le_bytes()[..3]);
            out.push(self.seq);
            self.seq = self.seq.wrapping_add(1);
            out.extend_from_slice(part);
            rest = tail;
            // A full last frame is followed by an empty one.
            if part.len() < MAX_FRAME {
                break;
            }
        }
        self.stream.write(&out).map(|_| ()).map_err(|e| {
            self.broken = true;
            e.into()
        })
    }

    fn command(&mut self, code: u8, f: impl FnOnce(&mut Vec<u8>)) -> Wire<()> {
        self.seq = 0;
        let mut b = vec![code];
        f(&mut b);
        self.send(&b)
    }

    fn fill(&mut self, need: usize) -> Wire<()> {
        if self.pos > 0 {
            self.buf.drain(..self.pos);
            self.pos = 0;
        }
        while self.buf.len() < need {
            let at = self.buf.len();
            self.buf.resize(at + 32 * 1024, 0);
            let r = self.stream.read(&mut self.buf[at..]);
            self.buf.truncate(at + *r.as_ref().unwrap_or(&0));
            match r {
                Ok(0) => {
                    self.broken = true;
                    return Err(Fail::Broken("the server closed the connection".into()));
                }
                Ok(_) => {}
                Err(e) => {
                    self.broken = true;
                    return Err(e.into());
                }
            }
        }
        Ok(())
    }

    fn recv(&mut self) -> Wire<Vec<u8>> {
        let mut body = Vec::new();
        loop {
            if self.buf.len() - self.pos < 4 {
                self.fill(4)?;
            }
            let h = &self.buf[self.pos..self.pos + 4];
            let len = u32::from_le_bytes([h[0], h[1], h[2], 0]) as usize;
            let seq = h[3];
            if seq != self.seq || body.len() + len > MAX_MESSAGE {
                self.broken = true;
                return Err(protocol("message out of order"));
            }
            self.seq = seq.wrapping_add(1);
            if self.buf.len() - self.pos < 4 + len {
                self.fill(4 + len)?;
            }
            body.extend_from_slice(&self.buf[self.pos + 4..self.pos + 4 + len]);
            self.pos += 4 + len;
            if len < MAX_FRAME {
                return Ok(body);
            }
        }
    }

    /// Read an OK message: `(affected, last id)`.
    fn ok(&mut self, body: &[u8]) -> Wire<(i64, i64)> {
        let mut b = Body(body);
        b.u8()?;
        let affected = b.lenenc()?;
        let id = b.lenenc()?;
        self.status = b.u16()?;
        Ok((
            i64::try_from(affected).unwrap_or(i64::MAX),
            i64::try_from(id).unwrap_or(i64::MAX),
        ))
    }

    fn old_eof(&self) -> bool {
        self.caps & cap::DEPRECATE_EOF == 0
    }

    fn columns(&mut self, n: usize) -> Wire<Vec<Column>> {
        let mut cols = Vec::with_capacity(n.min(4096));
        for _ in 0..n {
            cols.push(Column::parse(&self.recv()?)?);
        }
        if n > 0 && self.old_eof() {
            self.recv()?;
        }
        Ok(cols)
    }

    /// Read every result of a command. Answers the last one that had columns.
    fn results(&mut self, binary: bool) -> Wire<Table> {
        let r = self.read_results(binary);
        if matches!(r, Err(Fail::Broken(_))) {
            // Mid-message there is no way back to a known state.
            self.broken = true;
        }
        r
    }

    fn read_results(&mut self, binary: bool) -> Wire<Table> {
        let mut t = Table::default();
        loop {
            let body = self.recv()?;
            match body.first() {
                Some(0x00) => {
                    let (affected, id) = self.ok(&body)?;
                    t.affected = t.affected.saturating_add(affected);
                    if id != 0 {
                        t.last_id = id;
                    }
                }
                Some(0xff) => return Err(refused(&body)),
                // LOCAL INFILE: the server asks for one of our files. Never offered, never sent.
                Some(0xfb) => return Err(protocol("the server asked for a local file")),
                None => return Err(protocol("empty message")),
                Some(_) => {
                    let n = Body(&body).lenenc()? as usize;
                    let cols = self.columns(n)?;
                    t.rows.clear();
                    self.rows(&cols, binary, &mut t)?;
                    t.cols = cols.into_iter().map(|c| c.name).collect();
                }
            }
            if self.status & MORE_RESULTS == 0 {
                return Ok(t);
            }
        }
    }

    fn rows(&mut self, cols: &[Column], binary: bool, t: &mut Table) -> Wire<()> {
        loop {
            let body = self.recv()?;
            match body.first() {
                Some(0xff) => return Err(refused(&body)),
                // End of rows. A longer message starting 0xfe is a row with a huge first cell.
                Some(0xfe) if body.len() < MAX_FRAME => {
                    if self.old_eof() {
                        let mut b = Body(&body);
                        b.take(3)?;
                        self.status = b.u16()?;
                    } else {
                        self.ok(&body)?;
                    }
                    return Ok(());
                }
                _ => {}
            }
            let mut b = Body(&body);
            let mut row = Vec::with_capacity(cols.len());
            if binary {
                b.u8()?;
                let nulls = b.take((cols.len() + 9) / 8)?;
                for (i, c) in cols.iter().enumerate() {
                    let null = nulls[(i + 2) / 8] >> ((i + 2) % 8) & 1 == 1;
                    row.push(if null {
                        super::NONE
                    } else {
                        c.binary_value(&mut b)?
                    });
                }
            } else {
                for c in cols {
                    row.push(if b.0.first() == Some(&0xfb) {
                        b.u8()?;
                        super::NONE
                    } else {
                        c.text_value(b.bytes()?)
                    });
                }
            }
            t.rows.push(row);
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

    /// `;`-separated statements without parameters, as text.
    fn simple(&mut self, sql: &str) -> Wire<Table> {
        self.dirty |= changes_session(sql) || sql.contains(';');
        self.command(3, |b| b.extend_from_slice(sql.as_bytes()))?;
        self.results(false)
    }

    fn forget(&mut self, id: u32) -> Wire<()> {
        self.command(0x19, |b| b.extend_from_slice(&id.to_le_bytes()))
    }

    fn prepare(&mut self, sql: &str) -> Wire<Prepared> {
        self.command(0x16, |b| b.extend_from_slice(sql.as_bytes()))?;
        let body = self.recv()?;
        if body.first() == Some(&0xff) {
            return Err(refused(&body));
        }
        let mut b = Body(&body);
        b.u8()?;
        let id = b.u32()?;
        let cols = usize::from(b.u16()?);
        let params = usize::from(b.u16()?);
        self.columns(params)?;
        self.columns(cols)?;
        Ok(Prepared {
            id,
            params,
            used: 0,
        })
    }

    fn statement(&mut self, sql: &str) -> Wire<Prepared> {
        self.clock += 1;
        if let Some(p) = self.statements.get_mut(sql) {
            p.used = self.clock;
            return Ok(p.clone());
        }
        let mut p = self.prepare(sql).inspect_err(|e| {
            self.broken |= matches!(e, Fail::Broken(_));
        })?;
        p.used = self.clock;
        if self.cache_limit > 0 {
            if self.statements.len() >= self.cache_limit
                && let Some(oldest) = self
                    .statements
                    .iter()
                    .min_by_key(|(_, p)| p.used)
                    .map(|(k, _)| k.clone())
                && let Some(old) = self.statements.remove(&oldest)
            {
                self.forget(old.id)?;
            }
            self.statements.insert(sql.to_string(), p.clone());
        }
        Ok(p)
    }

    fn query(&mut self, sql: &str, args: &[Value]) -> Wire<Table> {
        let p = match self.statement(sql) {
            // "This command is not supported in the prepared statement protocol yet"
            Err(Fail::Server(e)) if e.number == 1295 && args.is_empty() => return self.simple(sql),
            r => r?,
        };
        let r = self.execute(&p, sql, args);
        if self.cache_limit == 0 && !self.broken {
            self.forget(p.id)?;
        }
        r
    }

    fn execute(&mut self, p: &Prepared, sql: &str, args: &[Value]) -> Wire<Table> {
        if args.len() != p.params {
            return Err(Fail::Client(format!(
                "the statement takes {} parameter(s), got {}",
                p.params,
                args.len()
            )));
        }
        let mut nulls = vec![0u8; args.len().div_ceil(8)];
        let (mut types, mut data) = (Vec::new(), Vec::new());
        for (i, v) in args.iter().enumerate() {
            if encode(v, &mut types, &mut data).map_err(Fail::Client)? {
                nulls[i / 8] |= 1 << (i % 8);
            }
        }
        self.dirty |= changes_session(sql);
        self.command(0x17, |b| {
            b.extend_from_slice(&p.id.to_le_bytes());
            b.push(0);
            b.extend_from_slice(&1u32.to_le_bytes());
            if !args.is_empty() {
                b.extend_from_slice(&nulls);
                b.push(1);
                b.extend_from_slice(&types);
                b.extend_from_slice(&data);
            }
        })?;
        self.results(true)
    }
}

thread_local! {
    static LAST: RefCell<ServerError> = RefCell::new(ServerError::default());
}

impl Link for Client {
    const DRIVER: &'static str = "mysql";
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
            // Anything waiting on an idle session is a farewell: ping finds out.
            _ => self
                .within_patience(|c| {
                    c.command(0x0e, |_| {})?;
                    c.results(false).map(|_| ())
                })
                .is_ok(),
        }
    }

    fn reset(&mut self, pinned: bool) -> Wire<()> {
        let open = self.status & IN_TRANSACTION != 0;
        if !pinned && !self.dirty && !open {
            return Ok(());
        }
        self.within_patience(|c| {
            if !pinned && !c.dirty {
                return c.simple("ROLLBACK").map(|_| ());
            }
            // COM_RESET_CONNECTION rolls back, and drops settings, locks and prepared statements.
            c.command(0x1f, |_| {})?;
            c.results(false)?;
            c.statements.clear();
            // It also puts the server's own character set in place of the one of the login.
            c.simple("SET NAMES utf8mb4")?;
            c.dirty = false;
            // The database stays the one that the last user has chosen.
            if c.database.is_empty() {
                let chosen = c.simple("SELECT DATABASE()")?;
                if chosen.rows.first().and_then(|row| row.first()) != Some(&Value::Null) {
                    return Err(Fail::Broken(
                        "the session cannot go back to no database".into(),
                    ));
                }
            } else {
                let database = c.database.clone();
                c.command(2, |b| b.extend_from_slice(database.as_bytes()))?;
                c.results(false)?;
            }
            Ok(())
        })
    }

    fn close(&mut self) {
        let _ = self.command(1, |_| {});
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
        "sys_mysql_connect",
        cb(|a| {
            answer(
                HANDLES
                    .connect(Config::parse(&arg_str(a, 0)))
                    .map(Value::Int),
            )
        }),
    );
    env.register_fn(
        "sys_mysql_pool",
        cb(|a| {
            answer(
                HANDLES
                    .pool(Config::parse(&arg_str(a, 0)), arg_int(a, 1))
                    .map(Value::Int),
            )
        }),
    );
    // sys_mysql_acquire(pool, wait_ms) -> a pinned session. A negative wait means the pool's own
    // limit.
    env.register_fn(
        "sys_mysql_acquire",
        cb(|a| {
            let wait = u64::try_from(arg_int(a, 1)).ok().map(Duration::from_millis);
            answer(HANDLES.acquire(arg_int(a, 0), wait).map(Value::Int))
        }),
    );
    env.register_fn(
        "sys_mysql_close",
        cb(|a| Value::Bool(HANDLES.close(arg_int(a, 0)))),
    );
    env.register_fn(
        "sys_mysql_query",
        cb(|a| answer(statement(a).map(Table::into_maps))),
    );
    env.register_fn(
        "sys_mysql_table",
        cb(|a| answer(statement(a).map(Table::into_record))),
    );
    env.register_fn(
        "sys_mysql_run",
        cb(|a| answer(statement(a).map(|t| Value::Int(t.affected)))),
    );
    // Any number of `;`-separated statements, no parameters.
    env.register_fn(
        "sys_mysql_exec",
        cb(|a| {
            answer(
                HANDLES
                    .with(arg_int(a, 0), |c| c.simple(&arg_str(a, 1)))
                    .map(|t| Value::Int(t.affected)),
            )
        }),
    );
    env.register_fn(
        "sys_mysql_last_error",
        cb(|_| Handles::<Client>::last_error()),
    );
    env.register_fn(
        "sys_mysql_status",
        cb(|a| {
            answer(HANDLES.with(arg_int(a, 0), |c| {
                Ok(Value::record([
                    ("in_tx", Value::Bool(c.status & IN_TRANSACTION != 0)),
                    ("tls", Value::Bool(c.encrypted)),
                    ("thread_id", Value::Int(i64::from(c.thread))),
                    ("version", Value::Str(c.version.clone().into())),
                ]))
            }))
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        let c = Config::parse("mysql://app:p%40w@db:3307/shop?ssl-mode=REQUIRED&pool_timeout=2")
            .unwrap();
        assert_eq!((c.user.as_str(), c.password.as_str()), ("app", "p@w"));
        assert_eq!((c.port, c.tls, c.pool_timeout), (3307, Tls::Require, 2));
        assert_eq!(Config::parse("mariadb://h").unwrap().user, "root");
        for bad in [
            "postgres://h",
            "mysql://h/d?sslmode=maybe",
            "mysql://h/d?slmode=require",
        ] {
            assert!(Config::parse(bad).is_err(), "{bad}");
        }
    }

    /// `n` nonce bytes and the answers computed with Python's hashlib from the published formulas.
    #[test]
    fn scrambles_match_reference_values() {
        let nonce: Vec<u8> = (1..=20).collect();
        let hex = |b: Vec<u8>| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        assert_eq!(
            hex(native_password("secret", &nonce)),
            "b32bb3a583e1340c0a1108d58b1be49781ad8c2f"
        );
        assert_eq!(
            hex(caching_sha2("secret", &nonce)),
            "746ebe205d56a0707acb3e796e834e0dd7b1d61743b26bd5202c7a623230c7c9"
        );
        assert!(native_password("", &nonce).is_empty() && caching_sha2("", &nonce).is_empty());
    }

    #[test]
    fn lengths_round_trip() {
        for n in [0, 250, 251, 0xffff, 0x1_0000, 0xff_ffff, 0x100_0000] {
            let mut b = Vec::new();
            put_lenenc(&mut b, n);
            assert_eq!(Body(&b).lenenc().unwrap(), n as u64);
        }
        assert!(Body(&[0xfe, 1]).lenenc().is_err());
        assert!(Body(&[5, 1]).bytes().is_err());
    }

    fn col(kind: u8, unsigned: bool, boolean: bool, decimals: u8) -> Column {
        Column {
            name: String::new(),
            kind,
            binary: true,
            unsigned,
            boolean,
            decimals,
        }
    }

    #[test]
    fn binary_cells_decode_by_type() {
        let get = |c: Column, raw: &[u8]| c.binary_value(&mut Body(raw)).unwrap();
        assert!(matches!(
            get(col(1, false, false, 0), &[0xff]),
            Value::Int(-1)
        ));
        assert!(matches!(
            get(col(1, true, false, 0), &[0xff]),
            Value::Int(255)
        ));
        assert!(matches!(
            get(col(1, false, true, 0), &[1]),
            Value::Bool(true)
        ));
        assert!(matches!(
            get(col(8, false, false, 0), &i64::MIN.to_le_bytes()),
            Value::Int(i64::MIN)
        ));
        assert!(
            matches!(get(col(8, true, false, 0), &[0xff; 8]), Value::Str(s) if s == "18446744073709551615")
        );
        assert!(
            matches!(get(col(4, false, false, 0), &1.1f32.to_le_bytes()), Value::Float(f) if f == 1.1)
        );
        assert!(
            matches!(get(col(12, false, false, 3), &[11, 0xea, 7, 12, 23, 1, 2, 3, 0x40, 0xe2, 1, 0]),
            Value::Str(s) if s == "2026-12-23 01:02:03.123")
        );
        assert!(
            matches!(get(col(10, false, false, 0), &[4, 0xea, 7, 2, 3]), Value::Str(s) if s == "2026-02-03")
        );
        assert!(
            matches!(get(col(11, false, false, 0), &[8, 1, 1, 0, 0, 0, 2, 3, 4]), Value::Str(s) if s == "-26:03:04")
        );
        assert!(
            matches!(get(col(252, false, false, 0), &[2, 0, 255]), Value::Bytes(b) if b == [0, 255])
        );
    }

    #[test]
    fn a_lying_server_only_causes_errors() {
        use std::io::{Read, Write};
        for reply in [
            &b""[..],
            b"\x01\0\0\0\x09",
            b"\x05\0\0\0\x0a8.4\0",
            b"\xff\xff\xff\0",
            b"\x01\0\0\x07\x0a",
            b"\x09\0\0\0\xff\x15\x04#28000",
        ] {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = l.local_addr().unwrap().port();
            let reply = reply.to_vec();
            let h = std::thread::spawn(move || {
                let (mut s, _) = l.accept().unwrap();
                let _ = s.write_all(&reply);
                let _ = s.shutdown(std::net::Shutdown::Write);
                let _ = s.read(&mut [0u8; 64]);
            });
            let c = Config::parse(&format!(
                "mysql://u@127.0.0.1:{port}/d?sslmode=disable&connect_timeout=2"
            ))
            .unwrap();
            assert!(Client::login(&c).is_err());
            h.join().unwrap();
        }
    }

    #[test]
    fn session_changes_are_noticed() {
        assert!(changes_session("  set time_zone = '+00:00'"));
        assert!(changes_session("SELECT get_lock('a', 1)"));
        assert!(changes_session("/* tag */ SET sql_mode = ''"));
        assert!(changes_session("-- why\nUSE other"));
        assert!(changes_session("SELECT @n := 5"));
        assert!(changes_session("SELECT 5 INTO @n"));
        assert!(changes_session("CREATE\nTemporary TABLE t (a INT)"));
        assert!(changes_session("CALL p()"));
        assert!(changes_session("/*!50000 SET sql_mode = '' */"));
        assert!(!changes_session(
            "UPDATE users SET mail = 'a@b' WHERE temporary = 1"
        ));
        assert!(!changes_session("INSERT INTO users (mail) VALUES ('a@b')"));
        assert!(!changes_session("SELECT 1"));
    }

    /// A server for tests that answers every command with OK and notes it as `code text`. After
    /// `quiet` commands it stops answering, with the connection open.
    fn fake_server(quiet: usize) -> (Config, Arc<std::sync::Mutex<Vec<String>>>) {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let log = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = Arc::clone(&log);
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let caps = cap::PROTOCOL_41 | cap::SECURE_CONNECTION | cap::PLUGIN_AUTH;
            let mut hello = b"\x0a8.4\0\x01\0\0\0abcdefgh\0".to_vec();
            hello.extend_from_slice(&caps.to_le_bytes()[..2]);
            hello.extend_from_slice(&[45, 2, 0]);
            hello.extend_from_slice(&caps.to_le_bytes()[2..]);
            hello.extend_from_slice(
                b"\x15\0\0\0\0\0\0\0\0\0\0ijklmnopqrst\0mysql_native_password\0",
            );
            let mut frame = vec![hello.len() as u8, 0, 0, 0];
            frame.extend_from_slice(&hello);
            s.write_all(&frame).unwrap();
            for n in 0.. {
                let mut head = [0u8; 4];
                if s.read_exact(&mut head).is_err() {
                    return;
                }
                let mut body = vec![0; usize::from(head[0]) | usize::from(head[1]) << 8];
                s.read_exact(&mut body).unwrap();
                if n > 0 {
                    let text = String::from_utf8_lossy(&body[1..]).into_owned();
                    super::super::lock(&seen).push(format!("{} {text}", body[0]));
                }
                if n <= quiet {
                    let ok = [7, 0, 0, head[3] + 1, 0, 0, 0, 2, 0, 0, 0];
                    s.write_all(&ok).unwrap();
                }
            }
        });
        let url = format!("mysql://u@127.0.0.1:{port}/d?sslmode=disable&connect_timeout=1");
        (Config::parse(&url).unwrap(), log)
    }

    #[test]
    fn nothing_of_a_session_reaches_its_next_user() {
        let (config, log) = fake_server(100);
        let pool = HANDLES.pool(Ok(config), 1).unwrap();
        let reset = ["31 ", "3 SET NAMES utf8mb4", "2 d"];
        let after = |h: i64, sql: &str| {
            HANDLES.with(h, |c| c.simple(sql)).unwrap();
            std::mem::take(&mut *super::super::lock(&log)).split_off(1)
        };
        assert!(after(pool, "UPDATE t SET a = 1").is_empty());
        assert_eq!(after(pool, "/* x */ SET @a = 1"), reset);
        assert_eq!(after(pool, "SELECT @a := 1"), reset);
        // A function may change anything, so a session that was held is always cleaned.
        let session = HANDLES.acquire(pool, None).unwrap();
        assert!(after(session, "SELECT my_function()").is_empty());
        HANDLES.close(session);
        assert_eq!(*super::super::lock(&log), reset);
        HANDLES.close(pool);
    }

    #[test]
    fn a_silent_server_does_not_hold_the_pool() {
        let long = Duration::from_secs(60);
        let (config, _) = fake_server(1);
        let mut c = Client::connect(&config).unwrap();
        assert!(c.alive(long));
        let since = std::time::Instant::now();
        assert!(!c.alive(long));
        assert!(c.broken());
        assert!(since.elapsed() < Duration::from_secs(5));
        let (config, _) = fake_server(0);
        let mut c = Client::connect(&config).unwrap();
        assert!(c.reset(true).is_err() && c.broken());
    }
}
