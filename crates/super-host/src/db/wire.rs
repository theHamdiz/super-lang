//! What the PostgreSQL and MySQL clients share below their protocols: connection urls, dialing,
//! and errors that say whether the session survived.

use std::io;
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use super_runtime::Value;

use super::record;

/// A server's refusal, with the fields it sent.
#[derive(Clone, Debug, Default)]
pub struct ServerError {
    /// SQLSTATE. `08006` when the connection itself failed, empty when nothing reached a server.
    pub code: String,
    /// The vendor's own error number (MySQL); 0 when there is none.
    pub number: i64,
    pub message: String,
    pub detail: String,
    pub hint: String,
    pub constraint: String,
    pub table: String,
    pub column: String,
}

impl ServerError {
    pub fn into_record(self) -> Value {
        record(vec![
            ("code", Value::Str(self.code.into())),
            ("number", Value::Int(self.number)),
            ("message", Value::Str(self.message.into())),
            ("detail", Value::Str(self.detail.into())),
            ("hint", Value::Str(self.hint.into())),
            ("constraint", Value::Str(self.constraint.into())),
            ("table", Value::Str(self.table.into())),
            ("column", Value::Str(self.column.into())),
        ])
    }
}

/// A failure, split by whether the connection can still be used.
#[derive(Debug)]
pub enum Fail {
    /// The server refused the statement; the session goes on.
    Server(Box<ServerError>),
    /// Refused before anything was sent.
    Client(String),
    /// The session is gone.
    Broken(String),
}

impl Fail {
    pub fn text(&self, driver: &str) -> String {
        match self {
            Self::Server(e) if e.number != 0 => {
                format!(
                    "{driver}: {}: {} (SQLSTATE {})",
                    e.number, e.message, e.code
                )
            }
            Self::Server(e) if e.detail.is_empty() => {
                format!("{driver}: {}: {}", e.code, e.message)
            }
            Self::Server(e) => format!("{driver}: {}: {} ({})", e.code, e.message, e.detail),
            Self::Client(m) | Self::Broken(m) => format!("{driver}: {m}"),
        }
    }

    pub fn into_error(self) -> ServerError {
        match self {
            Self::Server(e) => *e,
            Self::Client(message) => ServerError {
                message,
                ..ServerError::default()
            },
            Self::Broken(message) => ServerError {
                code: "08006".into(),
                message,
                ..ServerError::default()
            },
        }
    }
}

impl From<io::Error> for Fail {
    fn from(e: io::Error) -> Self {
        Self::Broken(format!("connection lost: {e}"))
    }
}

pub type Wire<T> = Result<T, Fail>;

pub fn protocol(m: impl std::fmt::Display) -> Fail {
    Fail::Broken(format!("protocol error: {m}"))
}

fn percent_decode(s: &str) -> Result<String, String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
                .ok_or("bad %-escape in the connection url")?;
            out.push(hex);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "the connection url is not UTF-8".to_string())
}

/// `scheme://user:password@host:port/db?key=value&…`, percent-decoded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Url {
    pub user: String,
    pub password: String,
    pub host: String,
    pub port: u16,
    pub db: String,
    pub params: Vec<(String, String)>,
}

impl Url {
    pub fn parse(url: &str, schemes: &[&str], default_port: u16) -> Result<Self, String> {
        let rest = url
            .split_once("://")
            .filter(|(s, _)| schemes.contains(s))
            .map(|(_, rest)| rest)
            .ok_or_else(|| format!("the url must start with {}://", schemes.join(":// or ")))?;
        let (rest, query) = rest.split_once('?').unwrap_or((rest, ""));
        let (authority, db) = rest.split_once('/').unwrap_or((rest, ""));
        let (login, address) = authority.rsplit_once('@').unwrap_or(("", authority));
        let (user, password) = login.split_once(':').unwrap_or((login, ""));
        let (host, port) = if let Some(v6) = address.strip_prefix('[') {
            let (h, tail) = v6.split_once(']').ok_or("unclosed `[` in the host")?;
            (h, tail.strip_prefix(':').unwrap_or(""))
        } else {
            address.split_once(':').unwrap_or((address, ""))
        };
        let mut params = Vec::new();
        for pair in query.split('&').filter(|p| !p.is_empty()) {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            params.push((k.to_string(), percent_decode(v)?));
        }
        Ok(Self {
            user: percent_decode(user)?,
            password: percent_decode(password)?,
            host: if host.is_empty() {
                "localhost".into()
            } else {
                percent_decode(host)?
            },
            port: if port.is_empty() {
                default_port
            } else {
                port.parse().map_err(|_| format!("bad port `{port}`"))?
            },
            db: percent_decode(db)?,
            params,
        })
    }
}

/// How much TLS a connection insists on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tls {
    Disable,
    /// Use it when the server offers it with a certificate that verifies, else go without.
    Prefer,
    /// Always, with the certificate and host name verified.
    Require,
}

impl Tls {
    pub fn parse(mode: &str) -> Result<Self, String> {
        match mode.to_ascii_lowercase().replace('_', "-").as_str() {
            "disable" | "disabled" => Ok(Self::Disable),
            "prefer" | "preferred" => Ok(Self::Prefer),
            "require" | "required" | "verify-ca" | "verify-full" | "verify-identity" => {
                Ok(Self::Require)
            }
            _ => Err(format!("unknown sslmode `{mode}`")),
        }
    }
}

pub fn number(k: &str, v: &str) -> Result<u64, String> {
    v.parse().map_err(|_| format!("{k}={v} is not a number"))
}

/// Connect with `secs` as the limit for this step and, until the caller lifts it, each handshake read.
pub fn dial(host: &str, port: u16, secs: u64) -> Result<TcpStream, String> {
    let at = format!("{host}:{port}");
    let limit = Duration::from_secs(secs);
    let mut last = format!("{at}: no address found");
    for addr in (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("{at}: {e}"))?
    {
        match TcpStream::connect_timeout(&addr, limit) {
            Ok(s) => {
                let _ = s.set_nodelay(true);
                let keep = socket2::TcpKeepalive::new().with_time(Duration::from_secs(60));
                let _ = socket2::SockRef::from(&s).set_tcp_keepalive(&keep);
                let _ = s.set_read_timeout(Some(limit));
                let _ = s.set_write_timeout(Some(limit));
                return Ok(s);
            }
            Err(e) => last = format!("connect {addr}: {e}"),
        }
    }
    Err(last)
}

/// What is waiting on an idle socket: `None` for nothing, `Some(0)` for end of stream.
pub fn pending(s: &TcpStream) -> io::Result<Option<usize>> {
    s.set_nonblocking(true)?;
    let r = s.peek(&mut [0u8; 1]);
    s.set_nonblocking(false)?;
    match r {
        Ok(n) => Ok(Some(n)),
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
        Err(e) => Err(e),
    }
}

/// The CA bundle named by `sslrootcert`; empty means the system's roots.
pub fn root_cert(path: &str) -> Result<String, String> {
    if path.is_empty() || path == "system" {
        return Ok(String::new());
    }
    std::fs::read_to_string(path).map_err(|e| format!("sslrootcert {path}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_parts_are_decoded() {
        let u = Url::parse("x://u%40a:p%3Aw@db:6543/shop?a=1%262&flag", &["x"], 1).unwrap();
        assert_eq!(
            (u.user.as_str(), u.password.as_str(), u.host.as_str()),
            ("u@a", "p:w", "db")
        );
        assert_eq!((u.port, u.db.as_str()), (6543, "shop"));
        assert_eq!(
            u.params,
            [("a".into(), "1&2".into()), ("flag".into(), String::new())]
        );
        let v6 = Url::parse("x://[::1]", &["x"], 7).unwrap();
        assert_eq!((v6.host.as_str(), v6.port), ("::1", 7));
        for bad in ["y://h", "x://h:99999", "x://%zz@h", "x://[::1", "h"] {
            assert!(Url::parse(bad, &["x"], 1).is_err(), "{bad}");
        }
    }
}
