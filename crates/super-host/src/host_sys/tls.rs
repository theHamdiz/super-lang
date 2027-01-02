//! TLS 1.2 / 1.3 for Super sockets, backed by rustls.
//!
//! The protocol, record protection and certificate checks all belong to rustls; this module only
//! joins it to Super's socket handles. There is deliberately **no** switch that disables
//! certificate or host-name verification. A private CA is trusted by passing its PEM.

use std::collections::{HashMap, VecDeque};
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::server::WebPkiClientVerifier;
use rustls::{
    ClientConfig, ClientConnection, Connection, RootCertStore, ServerConfig, ServerConnection,
};
use super_runtime::{HostEnv, Value};

use super::waiting::Tcp;

use super::{
    Stream, add_stream, arg_int, arg_str, cb, err_val, listener_of, net_lock, ok_str, waits,
};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn bad_data(e: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("tls: {e}"))
}

/// Bounded pieces: rustls would otherwise keep a whole large body as ciphertext.
const SEALED_AT_ONCE: usize = 64 * 1024;
/// How long the last words may take when the peer reads nothing any more.
const GOODBYE: Duration = Duration::from_secs(1);

/// A blocking TLS stream. Reads and writes from different tasks may overlap: the session lock is
/// never held while waiting for the network.
pub struct TlsStream {
    sock: Tcp,
    conn: Mutex<Connection>,
    /// What the session had no room for. Holding it serialises readers, so ciphertext reaches the
    /// session in arrival order.
    reader: Mutex<VecDeque<u8>>,
    /// Sealed bytes that the socket has not taken yet. A write that fails half way leaves the rest
    /// here for the next one, as half a record would spoil all that follows. Holding it serialises
    /// writers, so records leave in the order in which they were sealed, and the data of one call
    /// stays together.
    sending: Mutex<VecDeque<u8>>,
}

/// A socket for a handshake that must be over at `end`. A limit for each read would let a peer that
/// sends one byte at a time stay for as long as it likes.
struct Hurried<'a> {
    sock: &'a TcpStream,
    end: Option<Instant>,
}

impl Hurried<'_> {
    fn within<T>(&mut self, f: impl FnOnce(&mut &TcpStream) -> io::Result<T>) -> io::Result<T> {
        if let Some(end) = self.end {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            self.sock.set_read_timeout(Some(left))?;
            self.sock.set_write_timeout(Some(left))?;
        }
        f(&mut self.sock)
    }
}

impl Read for Hurried<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.within(|s| s.read(buf))
    }
}

impl Write for Hurried<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.within(|s| s.write(buf))
    }

    fn write_vectored(&mut self, parts: &[io::IoSlice<'_>]) -> io::Result<usize> {
        self.within(|s| s.write_vectored(parts))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Goes on until both sides are ready, or fails.
fn shake(conn: &mut Connection, sock: &mut Hurried) -> io::Result<()> {
    loop {
        while conn.wants_write() {
            if conn.write_tls(sock)? == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
        }
        if !conn.is_handshaking() {
            return Ok(());
        }
        let is_over = conn.read_tls(sock)? == 0;
        if let Err(e) = conn.process_new_packets() {
            // Tell the peer why (alert) before giving up.
            while conn.wants_write() && conn.write_tls(sock).is_ok_and(|n| n > 0) {}
            return Err(bad_data(e));
        }
        if is_over && conn.is_handshaking() {
            return Err(bad_data("peer closed the connection during the handshake"));
        }
    }
}

impl TlsStream {
    /// Complete the handshake over `sock`, within `limit` if there is one.
    pub fn handshake(
        sock: TcpStream,
        conn: Connection,
        limit: Option<Duration>,
    ) -> io::Result<Self> {
        let end = limit.map(|limit| Instant::now() + limit);
        let this = Self::established(sock, conn);
        let mut sock = Hurried {
            sock: &this.sock,
            end,
        };
        if let Err(e) = shake(&mut lock(&this.conn), &mut sock) {
            return Err(match e.kind() {
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut if end.is_some() => {
                    bad_data("the handshake took too long")
                }
                _ => e,
            });
        }
        if end.is_some() {
            this.sock.set_read_timeout(None)?;
            this.sock.set_write_timeout(None)?;
        }
        Ok(this)
    }

    /// Continue a session whose handshake is already done.
    pub fn established(sock: TcpStream, conn: Connection) -> Self {
        Self {
            sock: sock.into(),
            conn: Mutex::new(conn),
            reader: Mutex::default(),
            sending: Mutex::default(),
        }
    }

    pub fn tcp(&self) -> &Tcp {
        &self.sock
    }

    /// Put what the session has to say behind what is still to be sent.
    fn seal(conn: &mut Connection, unsent: &mut VecDeque<u8>) -> io::Result<()> {
        while conn.wants_write() {
            conn.write_tls(unsent)?;
        }
        Ok(())
    }

    /// Give the socket all of `unsent`, or what it takes until `end`. The session is free meanwhile.
    fn push(&self, unsent: &mut VecDeque<u8>, end: Option<Instant>) -> io::Result<()> {
        while !unsent.is_empty() {
            if end.is_some_and(|end| Instant::now() >= end) {
                return Err(io::ErrorKind::TimedOut.into());
            }
            match super::waiting::write(&self.sock, unsent.as_slices().0) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => drop(unsent.drain(..n)),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Send what the session answers to the peer, such as a refusal, as far as the socket takes it
    /// at once: waiting here could be for a peer that waits for this very task. Whoever is in the
    /// middle of a write does this afterwards.
    fn answer(&self) {
        while lock(&self.conn).wants_write() {
            let mut unsent = match self.sending.try_lock() {
                Ok(unsent) => unsent,
                Err(TryLockError::Poisoned(e)) => e.into_inner(),
                Err(TryLockError::WouldBlock) => return,
            };
            if Self::seal(&mut lock(&self.conn), &mut unsent).is_err() {
                return;
            }
            while !unsent.is_empty() {
                match super::waiting::send_now(&self.sock, unsent.as_slices().0) {
                    Ok(n) if n > 0 => drop(unsent.drain(..n)),
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    // The next write takes it along, or fails for the same reason.
                    _ => return,
                }
            }
        }
    }

    /// Read decrypted bytes; `Ok(0)` only after the peer's authenticated `close_notify`.
    /// A bare TCP close is an error, because it may be an attacker truncating the stream.
    pub fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        let mut waiting = lock(&self.reader);
        let mut raw = [0u8; 16 * 1024 + 512];
        loop {
            if !waiting.is_empty() {
                return waiting.read(buf);
            }
            match lock(&self.conn).reader().read(buf) {
                Ok(n) => return Ok(n),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e),
            }
            let got = match super::waiting::read(&self.sock, &mut raw) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                r => r?,
            };
            let taken = Self::take(&mut lock(&self.conn), &raw[..got], &mut waiting);
            // The peer learns, too, why its bytes were refused.
            self.answer();
            taken?;
        }
    }

    /// Give the session what came from the network.
    fn take(conn: &mut Connection, mut bytes: &[u8], waiting: &mut VecDeque<u8>) -> io::Result<()> {
        loop {
            // A zero-length read tells rustls about end of stream.
            conn.read_tls(&mut bytes)?;
            let state = conn.process_new_packets().map_err(bad_data)?;
            if bytes.is_empty() {
                return Ok(());
            }
            // The session takes nothing more while it holds this much.
            let mut plain = vec![0; state.plaintext_bytes_to_read()];
            conn.reader().read_exact(&mut plain)?;
            waiting.extend(plain);
        }
    }

    pub fn write_all(&self, data: &[u8]) -> io::Result<()> {
        let done = self.write_alone(data);
        self.answer();
        done
    }

    fn write_alone(&self, data: &[u8]) -> io::Result<()> {
        let mut unsent = lock(&self.sending);
        self.push(&mut unsent, None)?;
        for mut part in data.chunks(SEALED_AT_ONCE) {
            while !part.is_empty() {
                {
                    let mut conn = lock(&self.conn);
                    // Takes less where the session has something of its own to say.
                    let taken = conn.writer().write(part)?;
                    Self::seal(&mut conn, &mut unsent)?;
                    if taken == 0 && unsent.is_empty() {
                        return Err(io::ErrorKind::WriteZero.into());
                    }
                    part = &part[taken..];
                }
                self.push(&mut unsent, None)?;
            }
        }
        Ok(())
    }

    /// Say that nothing more comes. Where another task is in the middle of a write, its data would
    /// be cut anyway, so nothing is said.
    pub fn close_notify(&self) {
        let mut unsent = match self.sending.try_lock() {
            Ok(unsent) => unsent,
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
            Err(TryLockError::WouldBlock) => return,
        };
        {
            let mut conn = lock(&self.conn);
            conn.send_close_notify();
            let _ = Self::seal(&mut conn, &mut unsent);
        }
        let limit = self.sock.write_timeout().ok().flatten();
        let short = limit.map_or(GOODBYE, |own| own.min(GOODBYE));
        let _ = self.sock.set_write_timeout(Some(short));
        let _ = self.push(&mut unsent, Some(Instant::now() + GOODBYE));
        let _ = self.sock.set_write_timeout(limit);
    }

    /// The peer's own certificate, in DER.
    pub fn peer_certificate(&self) -> Option<Vec<u8>> {
        lock(&self.conn)
            .peer_certificates()
            .and_then(|chain| chain.first())
            .map(|c| c.to_vec())
    }

    /// `(version, cipher suite, negotiated ALPN protocol)`.
    pub fn info(&self) -> (String, String, String) {
        let conn = lock(&self.conn);
        session_info(&conn)
    }
}

/// `(version, cipher suite, negotiated ALPN protocol)` of a session.
pub fn session_info(conn: &Connection) -> (String, String, String) {
    let version = match conn.protocol_version() {
        Some(rustls::ProtocolVersion::TLSv1_3) => "TLSv1.3",
        Some(rustls::ProtocolVersion::TLSv1_2) => "TLSv1.2",
        _ => "",
    };
    let cipher = conn
        .negotiated_cipher_suite()
        .map(|c| format!("{:?}", c.suite()))
        .unwrap_or_default();
    let alpn = conn
        .alpn_protocol()
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .unwrap_or_default();
    (version.into(), cipher, alpn)
}

fn alpn_list(csv: &str) -> Vec<Vec<u8>> {
    csv.split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| p.as_bytes().to_vec())
        .collect()
}

fn certs(pem: &str, what: &str) -> Result<Vec<CertificateDer<'static>>, String> {
    let list = CertificateDer::pem_slice_iter(pem.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("tls: {what}: {e}"))?;
    if list.is_empty() {
        return Err(format!("tls: {what}: no CERTIFICATE block in the PEM"));
    }
    Ok(list)
}

/// Roots for verifying servers: the operating system's store (honours `SSL_CERT_FILE`), or the
/// bundled Mozilla set on a machine that has none, plus any extra CA given as PEM.
fn root_store(extra_ca_pem: &str) -> Result<RootCertStore, String> {
    static SYSTEM: OnceLock<RootCertStore> = OnceLock::new();
    let mut roots = SYSTEM
        .get_or_init(|| {
            let mut store = RootCertStore::empty();
            store.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
            if store.is_empty() {
                store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            }
            store
        })
        .clone();
    if !extra_ca_pem.is_empty() {
        for cert in certs(extra_ca_pem, "ca")? {
            roots.add(cert).map_err(|e| format!("tls: ca: {e}"))?;
        }
    }
    Ok(roots)
}

fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    static P: OnceLock<Arc<rustls::crypto::CryptoProvider>> = OnceLock::new();
    Arc::clone(P.get_or_init(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider())))
}

/// Client settings, cached per `(alpn, ca)` so sessions resume across connections.
pub fn client_config(alpn: &str, ca_pem: &str) -> Result<Arc<ClientConfig>, String> {
    type Cache = Mutex<HashMap<(String, String), Arc<ClientConfig>>>;
    static CACHE: OnceLock<Cache> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let key = (alpn.to_string(), ca_pem.to_string());
    if let Some(c) = lock(cache).get(&key) {
        return Ok(Arc::clone(c));
    }
    let mut config = ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("tls: {e}"))?
        .with_root_certificates(root_store(ca_pem)?)
        .with_no_client_auth();
    config.alpn_protocols = alpn_list(alpn);
    let config = Arc::new(config);
    lock(cache).insert(key, Arc::clone(&config));
    Ok(config)
}

/// Run a client handshake on a connected socket. `name` is what the certificate must match.
pub fn connect(
    sock: TcpStream,
    name: &str,
    alpn: &str,
    ca_pem: &str,
    limit: Option<Duration>,
) -> Result<TlsStream, String> {
    let bare = name
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string();
    let server = ServerName::try_from(bare)
        .map_err(|_| format!("tls: `{name}` is not a valid server name"))?;
    let conn = ClientConnection::new(client_config(alpn, ca_pem)?, server)
        .map_err(|e| format!("tls: {e}"))?;
    TlsStream::handshake(sock, conn.into(), limit).map_err(|e| e.to_string())
}

/// Server settings from PEM text. A non-empty `client_ca_pem` makes client certificates mandatory.
pub fn server_config(
    cert_pem: &str,
    key_pem: &str,
    alpn: &str,
    client_ca_pem: &str,
) -> Result<Arc<ServerConfig>, String> {
    let chain = certs(cert_pem, "certificate")?;
    let key = PrivateKeyDer::from_pem_slice(key_pem.as_bytes())
        .map_err(|e| format!("tls: private key: {e}"))?;
    let builder = ServerConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("tls: {e}"))?;
    let builder = if client_ca_pem.is_empty() {
        builder.with_no_client_auth()
    } else {
        let mut roots = RootCertStore::empty();
        for cert in certs(client_ca_pem, "client ca")? {
            roots
                .add(cert)
                .map_err(|e| format!("tls: client ca: {e}"))?;
        }
        let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider())
            .build()
            .map_err(|e| format!("tls: client ca: {e}"))?;
        builder.with_client_cert_verifier(verifier)
    };
    let mut config = builder
        .with_single_cert(chain, key)
        .map_err(|e| format!("tls: certificate and private key: {e}"))?;
    config.alpn_protocols = alpn_list(alpn);
    Ok(Arc::new(config))
}

fn configs() -> &'static Mutex<HashMap<i64, Arc<ServerConfig>>> {
    static CONFIGS: OnceLock<Mutex<HashMap<i64, Arc<ServerConfig>>>> = OnceLock::new();
    CONFIGS.get_or_init(Default::default)
}

/// Server settings registered by `sys_tls_server`.
pub fn config_of(handle: i64) -> Option<Arc<ServerConfig>> {
    lock(configs()).get(&handle).cloned()
}

/// `example.com:443` / `[::1]:443` → host part.
fn host_of(addr: &str) -> &str {
    addr.rsplit_once(':').map_or(addr, |(h, _)| h)
}

fn tls_value(r: Result<TlsStream, String>) -> Value {
    match r {
        Ok(t) => Value::Int(add_stream(Stream::Tls(Arc::new(t)))),
        Err(e) => err_val(e),
    }
}

/// Take the plain socket behind `fd` out of the registry to upgrade it in place.
fn take_plain(fd: i64) -> Result<TcpStream, String> {
    let mut g = net_lock();
    if matches!(g.tcp.get(&fd), Some(Stream::Plain(_))) {
        super::fd_host::forget(&g, fd);
    }
    match g.tcp.remove(&fd) {
        Some(Stream::Plain(s)) => s.try_clone().map_err(|e| e.to_string()),
        Some(tls) => {
            g.tcp.insert(fd, tls);
            Err("tls: the connection is already encrypted".into())
        }
        None => Err("bad tcp fd".into()),
    }
}

pub(super) fn register(env: &mut HostEnv) {
    // sys_tls_connect(addr, server_name, alpn_csv, ca_pem[, timeout_ms]) -> fd for
    // sys_tcp_read / write. The time limit covers connecting, and again the handshake.
    env.register_fn(
        "sys_tls_connect",
        waits(|args| {
            let addr = arg_str(args, 0);
            let mut name = arg_str(args, 1);
            if name.is_empty() {
                name = host_of(&addr).to_string().into();
            }
            let limit = super::time_limit(args, 4);
            let sock = match super::dial(&addr, limit) {
                Ok(s) => s,
                Err(e) => return err_val(format!("connect {addr}: {e}")),
            };
            tls_value(connect(
                sock,
                &name,
                &arg_str(args, 2),
                &arg_str(args, 3),
                limit,
            ))
        }),
    );
    // sys_tls_upgrade(fd, server_name, alpn_csv, ca_pem): STARTTLS. The old fd is consumed.
    env.register_fn(
        "sys_tls_upgrade",
        waits(|args| match take_plain(arg_int(args, 0)) {
            Ok(sock) => tls_value(connect(
                sock,
                &arg_str(args, 1),
                &arg_str(args, 2),
                &arg_str(args, 3),
                None,
            )),
            Err(e) => err_val(e),
        }),
    );
    // sys_tls_server(cert_pem, key_pem, alpn_csv, client_ca_pem) -> settings handle.
    env.register_fn(
        "sys_tls_server",
        cb(|args| {
            match server_config(
                &arg_str(args, 0),
                &arg_str(args, 1),
                &arg_str(args, 2),
                &arg_str(args, 3),
            ) {
                Ok(c) => {
                    let handle = net_lock().alloc();
                    lock(configs()).insert(handle, c);
                    Value::Int(handle)
                }
                Err(e) => err_val(e),
            }
        }),
    );
    env.register_fn(
        "sys_tls_server_free",
        cb(|args| Value::Bool(lock(configs()).remove(&arg_int(args, 0)).is_some())),
    );
    // sys_tls_accept(listener, settings[, timeout_ms]) -> fd, once the handshake has finished.
    // The handshake may take 10 s unless a limit is given.
    env.register_fn(
        "sys_tls_accept",
        waits(|args| {
            let Some(listener) = listener_of(arg_int(args, 0)) else {
                return err_val("bad listen fd");
            };
            let Some(config) = config_of(arg_int(args, 1)) else {
                return err_val("tls: bad server settings handle");
            };
            let sock = match listener.accept() {
                Ok((s, _)) => s,
                Err(e) => return err_val(e.to_string()),
            };
            let conn = match ServerConnection::new(config) {
                Ok(c) => c,
                Err(e) => return err_val(format!("tls: {e}")),
            };
            // One client must not be able to hold up `accept` for good.
            let limit = super::time_limit(args, 2).or(Some(Duration::from_secs(10)));
            tls_value(TlsStream::handshake(sock, conn.into(), limit).map_err(|e| e.to_string()))
        }),
    );
    // sys_tls_info(fd) -> {version, cipher, alpn}
    env.register_fn(
        "sys_tls_info",
        cb(|args| match super::stream_of(arg_int(args, 0)) {
            Some(Stream::Tls(t)) => {
                let (version, cipher, alpn) = t.info();
                Value::record([
                    ("version", ok_str(version)),
                    ("cipher", ok_str(cipher)),
                    ("alpn", ok_str(alpn)),
                ])
            }
            Some(Stream::Plain(_)) => err_val("tls: the connection is not encrypted"),
            None => err_val("bad tcp fd"),
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Shutdown, TcpListener};
    use std::process::Command;
    use std::thread;

    struct Pki {
        ca: String,
        cert: String,
        key: String,
        expired: String,
    }

    /// Throwaway CA and leaf certificates from the `openssl` command, so the peer's idea of a
    /// valid certificate does not come from the code under test.
    fn pki() -> Option<&'static Pki> {
        static PKI: OnceLock<Option<Pki>> = OnceLock::new();
        PKI.get_or_init(|| {
            let dir = std::env::temp_dir().join(format!("super-tls-{}", std::process::id()));
            std::fs::create_dir_all(&dir).ok()?;
            let run = |a: &[&str]| {
                Command::new("openssl")
                    .args(a)
                    .current_dir(&dir)
                    .output()
                    .ok()
                    .filter(|o| o.status.success())
            };
            let curve = "ec_paramgen_curve:prime256v1";
            run(&[
                "req",
                "-x509",
                "-newkey",
                "ec",
                "-pkeyopt",
                curve,
                "-nodes",
                "-keyout",
                "ca.key",
                "-out",
                "ca.pem",
                "-days",
                "30",
                "-subj",
                "/CN=Super Test CA",
            ])?;
            run(&[
                "req",
                "-newkey",
                "ec",
                "-pkeyopt",
                curve,
                "-nodes",
                "-keyout",
                "leaf.key",
                "-out",
                "leaf.csr",
                "-subj",
                "/CN=localhost",
            ])?;
            std::fs::write(
                dir.join("ext"),
                "subjectAltName=DNS:localhost,IP:127.0.0.1\nbasicConstraints=CA:FALSE\n",
            )
            .ok()?;
            let sign = |out: &str, dates: &[&str]| {
                let mut a = vec![
                    "x509",
                    "-req",
                    "-in",
                    "leaf.csr",
                    "-CA",
                    "ca.pem",
                    "-CAkey",
                    "ca.key",
                    "-CAcreateserial",
                    "-extfile",
                    "ext",
                    "-out",
                    out,
                ];
                a.extend_from_slice(dates);
                run(&a)
            };
            sign("leaf.pem", &["-days", "30"])?;
            sign(
                "old.pem",
                &[
                    "-not_before",
                    "20200101000000Z",
                    "-not_after",
                    "20200201000000Z",
                ],
            )?;
            let read = |f: &str| std::fs::read_to_string(dir.join(f)).ok();
            let p = Pki {
                ca: read("ca.pem")?,
                cert: read("leaf.pem")?,
                key: read("leaf.key")?,
                expired: read("old.pem")?,
            };
            let _ = std::fs::remove_dir_all(&dir);
            Some(p)
        })
        .as_ref()
    }

    /// Serve one connection with `f`; answers the port.
    fn serve(
        cert: &str,
        key: &str,
        f: impl FnOnce(io::Result<TlsStream>) + Send + 'static,
    ) -> (u16, thread::JoinHandle<()>) {
        let config = server_config(cert, key, "h2,http/1.1", "").expect("server settings");
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let h = thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            f(TlsStream::handshake(
                s,
                ServerConnection::new(config).unwrap().into(),
                None,
            ));
        });
        (port, h)
    }

    fn dial(port: u16, name: &str, ca: &str) -> Result<TlsStream, String> {
        connect(
            TcpStream::connect(("127.0.0.1", port)).unwrap(),
            name,
            "http/1.1",
            ca,
            None,
        )
    }

    #[test]
    fn round_trip_with_binary_and_large_payloads() {
        let Some(p) = pki() else { return };
        let (port, h) = serve(&p.cert, &p.key, |t| {
            let t = t.expect("handshake");
            let mut all = Vec::new();
            let mut buf = [0u8; 9000];
            loop {
                match t.read(&mut buf).expect("read") {
                    0 => break,
                    n => all.extend_from_slice(&buf[..n]),
                }
            }
            t.write_all(&all).unwrap();
            t.close_notify();
        });
        let c = dial(port, "localhost", &p.ca).expect("verified connection");
        assert_eq!(c.info().0, "TLSv1.3");
        assert_eq!(c.info().2, "http/1.1");
        let data: Vec<u8> = (0..700_000u32).map(|i| (i * 31 % 256) as u8).collect();
        c.write_all(&data).unwrap();
        c.close_notify();
        let mut back = Vec::new();
        let mut buf = [0u8; 40_000];
        loop {
            match c.read(&mut buf).unwrap() {
                0 => break,
                n => back.extend_from_slice(&buf[..n]),
            }
        }
        assert!(back == data, "echo must be byte-exact, zeros included");
        h.join().unwrap();
    }

    /// The reader takes little at a time while much more has come.
    #[test]
    fn a_large_answer_waits_until_it_is_read() {
        let Some(p) = pki() else { return };
        let (port, h) = serve(&p.cert, &p.key, |t| {
            let t = t.expect("handshake");
            t.write_all(&vec![7; 20_000_000]).unwrap();
            t.close_notify();
        });
        let c = dial(port, "localhost", &p.ca).expect("verified connection");
        let mut buf = vec![0; 1 << 20];
        let mut got = 0;
        loop {
            match c.read(&mut buf).unwrap() {
                0 => break,
                n => got += n,
            }
        }
        assert_eq!(got, 20_000_000);
        h.join().unwrap();
    }

    #[test]
    fn a_handshake_has_one_limit_for_all_of_it() {
        let Some(p) = pki() else { return };
        let config = server_config(&p.cert, &p.key, "", "").expect("server settings");
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut slow = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let (s, _) = l.accept().unwrap();
        let writer = thread::spawn(move || {
            for byte in [22u8, 3, 1, 2, 0, 1, 0, 1] {
                if slow.write_all(&[byte]).is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
        });
        let conn = ServerConnection::new(config).unwrap();
        let limit = Some(Duration::from_millis(300));
        let err = TlsStream::handshake(s, conn.into(), limit).err().unwrap();
        assert!(err.to_string().contains("took too long"), "{err}");
        writer.join().unwrap();
    }

    #[test]
    fn untrusted_wrong_name_and_expired_certificates_are_refused() {
        let Some(p) = pki() else { return };
        for (cert, name, ca, want) in [
            (&p.cert, "localhost", "", "UnknownIssuer"),
            (&p.cert, "evil.example", p.ca.as_str(), "not valid for name"),
            (&p.expired, "localhost", p.ca.as_str(), "expired"),
        ] {
            let (port, h) = serve(cert, &p.key, |t| assert!(t.is_err(), "server saw success"));
            let err = dial(port, name, ca).err().expect("must fail closed");
            assert!(err.contains(want), "{name}: wanted `{want}`, got `{err}`");
            h.join().unwrap();
        }
    }

    #[test]
    fn a_truncated_stream_is_an_error_not_an_end() {
        let Some(p) = pki() else { return };
        let (port, h) = serve(&p.cert, &p.key, |t| {
            let t = t.unwrap();
            t.write_all(b"half").unwrap();
            t.tcp().shutdown(Shutdown::Both).unwrap();
        });
        let c = dial(port, "localhost", &p.ca).unwrap();
        let mut buf = [0u8; 16];
        assert_eq!(c.read(&mut buf).unwrap(), 4);
        assert!(
            c.read(&mut buf).is_err(),
            "missing close_notify must not look like EOF"
        );
        h.join().unwrap();
    }

    #[test]
    fn a_blocked_reader_does_not_block_a_writer() {
        let Some(p) = pki() else { return };
        let (port, h) = serve(&p.cert, &p.key, |t| {
            let t = t.unwrap();
            let mut buf = [0u8; 16];
            let n = t.read(&mut buf).unwrap();
            t.write_all(&buf[..n]).unwrap();
            t.close_notify();
        });
        let c = Arc::new(dial(port, "localhost", &p.ca).unwrap());
        let r = Arc::clone(&c);
        let reader = thread::spawn(move || {
            let mut buf = [0u8; 16];
            let n = r.read(&mut buf).unwrap();
            buf[..n].to_vec()
        });
        thread::sleep(std::time::Duration::from_millis(100));
        c.write_all(b"ping").unwrap();
        assert_eq!(reader.join().unwrap(), b"ping");
        h.join().unwrap();
    }

    /// Both sides send more than fits on the way, so the writer only gets on if the reader does.
    #[test]
    fn a_blocked_writer_does_not_block_a_reader() {
        const SIZE: usize = 60_000_000;
        let Some(p) = pki() else { return };
        let (port, h) = serve(&p.cert, &p.key, |t| {
            let t = t.unwrap();
            let mut buf = vec![0; 50_000];
            loop {
                match t.read(&mut buf).unwrap() {
                    0 => break,
                    n => t.write_all(&buf[..n]).unwrap(),
                }
            }
            t.close_notify();
        });
        let c = Arc::new(dial(port, "localhost", &p.ca).unwrap());
        let w = Arc::clone(&c);
        let (done, ended) = std::sync::mpsc::channel();
        thread::spawn(move || {
            w.write_all(&vec![3; SIZE]).unwrap();
            w.close_notify();
        });
        thread::spawn(move || {
            let mut buf = vec![0; 100_000];
            let mut got = 0;
            loop {
                match c.read(&mut buf).unwrap() {
                    0 => break,
                    n => {
                        assert!(buf[..n].iter().all(|byte| *byte == 3));
                        got += n;
                    }
                }
            }
            done.send(got).unwrap();
        });
        assert_eq!(ended.recv_timeout(Duration::from_secs(60)), Ok(SIZE));
        h.join().unwrap();
    }

    /// The peer takes nothing any more, and one task waits for it in a write.
    #[test]
    fn saying_goodbye_does_not_wait_for_a_blocked_writer() {
        let Some(p) = pki() else { return };
        let (hold, held) = std::sync::mpsc::channel::<()>();
        let (port, h) = serve(&p.cert, &p.key, move |t| {
            let _open = t.unwrap();
            let _ = held.recv();
        });
        let c = Arc::new(dial(port, "localhost", &p.ca).unwrap());
        let w = Arc::clone(&c);
        let writer = thread::spawn(move || w.write_all(&vec![3; 60_000_000]).is_err());
        thread::sleep(Duration::from_millis(300));
        let start = Instant::now();
        c.close_notify();
        c.tcp().shutdown(Shutdown::Both).unwrap();
        assert!(writer.join().unwrap(), "the write must fail");
        assert!(start.elapsed() < Duration::from_secs(5));
        drop(hold);
        h.join().unwrap();
    }

    /// The goodbye waits for a peer that takes nothing. Calls about other sockets do not.
    #[test]
    fn a_shutdown_does_not_hold_up_other_sockets() {
        let Some(p) = pki() else { return };
        let (hold, held) = std::sync::mpsc::channel::<()>();
        let (port, h) = serve(&p.cert, &p.key, move |t| {
            let _open = t.unwrap();
            let _ = held.recv();
        });
        let c = dial(port, "localhost", &p.ca).unwrap();
        c.tcp()
            .set_write_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        assert!(c.write_all(&vec![3; 60_000_000]).is_err());
        c.tcp().set_write_timeout(None).unwrap();
        let fd = add_stream(Stream::Tls(Arc::new(c)));
        let start = Instant::now();
        let ends = thread::spawn(move || {
            let host = crate::host_sys::default_host_env();
            host.call("sys_tcp_shutdown", &[Value::Int(fd), Value::Int(2)]);
        });
        let mut longest = Duration::ZERO;
        while !ends.is_finished() {
            let asked = Instant::now();
            drop(net_lock());
            longest = longest.max(asked.elapsed());
            thread::sleep(Duration::from_millis(5));
        }
        ends.join().unwrap();
        assert!(
            start.elapsed() > Duration::from_millis(500),
            "it must have waited"
        );
        assert!(longest < Duration::from_millis(400), "{longest:?}");
        crate::host_sys::fd_host::close(fd);
        drop(hold);
        h.join().unwrap();
    }

    /// What a write that ran out of time leaves behind must not spoil the next one.
    #[test]
    fn a_write_after_one_that_took_too_long_arrives_whole() {
        const SIZE: usize = 30_000_000;
        let Some(p) = pki() else { return };
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let (port, h) = serve(&p.cert, &p.key, move |t| {
            let t = t.unwrap();
            wait.recv().unwrap();
            let (mut buf, mut all) = (vec![0; 100_000], Vec::new());
            loop {
                match t.read(&mut buf).unwrap() {
                    0 => return assert!(all.len() < SIZE && all.ends_with(b"3THE END")),
                    n => all.extend_from_slice(&buf[..n]),
                }
            }
        });
        let c = dial(port, "localhost", &p.ca).unwrap();
        let short = Some(Duration::from_millis(200));
        c.tcp().set_write_timeout(short).unwrap();
        assert!(c.write_all(&vec![b'3'; SIZE]).is_err());
        c.tcp().set_write_timeout(None).unwrap();
        go.send(()).unwrap();
        c.write_all(b"THE END").unwrap();
        c.close_notify();
        h.join().unwrap();
    }

    /// An answer that the session owes the peer takes room from the data that comes next.
    #[test]
    fn a_large_write_goes_on_after_new_keys_of_the_peer() {
        const SIZE: usize = 500_000;
        let Some(p) = pki() else { return };
        let (port, h) = serve(&p.cert, &p.key, |t| {
            let t = t.unwrap();
            let mut buf = vec![0; 1000];
            for _ in 0..3 {
                assert!(t.read(&mut buf).unwrap() > 0);
                t.write_all(&vec![5; SIZE]).unwrap();
            }
            t.close_notify();
        });
        let c = dial(port, "localhost", &p.ca).unwrap();
        for _ in 0..3 {
            lock(&c.conn).refresh_traffic_keys().unwrap();
            c.write_all(b"more").unwrap();
            let (mut buf, mut got) = (vec![0; 100_000], 0);
            while got < SIZE {
                got += c.read(&mut buf).unwrap();
            }
            assert_eq!(got, SIZE);
        }
        h.join().unwrap();
    }

    #[test]
    fn bad_pem_is_reported() {
        assert!(
            server_config("", "", "", "")
                .unwrap_err()
                .contains("no CERTIFICATE")
        );
        let Some(p) = pki() else { return };
        assert!(
            server_config(&p.cert, "junk", "", "")
                .unwrap_err()
                .contains("private key")
        );
        assert!(
            server_config(&p.ca, &p.key, "", "").is_err(),
            "key must match the certificate"
        );
    }
}
