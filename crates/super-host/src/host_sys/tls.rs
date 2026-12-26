//! TLS 1.2 / 1.3 for Super sockets, backed by rustls.
//!
//! The protocol, record protection and certificate checks all belong to rustls; this module only
//! joins it to Super's socket handles. There is deliberately **no** switch that disables
//! certificate or host-name verification. A private CA is trusted by passing its PEM.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::server::WebPkiClientVerifier;
use rustls::{
    ClientConfig, ClientConnection, Connection, RootCertStore, ServerConfig, ServerConnection,
};
use super_runtime::{HostEnv, Value};

use super::{
    Stream, add_stream, arg_int, arg_str, cb, err_val, listener_of, net_lock, ok_str, waits,
};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn bad_data(e: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("tls: {e}"))
}

/// A blocking TLS stream. Reads and writes from different tasks may overlap: the session lock is
/// never held while waiting for bytes from the peer.
pub struct TlsStream {
    sock: TcpStream,
    conn: Mutex<Connection>,
    /// Serialises readers, so ciphertext reaches the session in arrival order.
    reader: Mutex<()>,
}

impl TlsStream {
    /// Complete the handshake over `sock`.
    pub fn handshake(sock: TcpStream, conn: Connection) -> io::Result<Self> {
        let this = Self::established(sock, conn);
        {
            let mut conn = lock(&this.conn);
            while conn.is_handshaking() {
                let mut sock = &this.sock;
                if let Err(e) = conn.complete_io(&mut sock) {
                    // Tell the peer why (alert) before giving up.
                    let _ = conn.write_tls(&mut sock);
                    return Err(match e.kind() {
                        io::ErrorKind::InvalidData => bad_data(e),
                        io::ErrorKind::UnexpectedEof => {
                            bad_data("peer closed the connection during the handshake")
                        }
                        _ => e,
                    });
                }
            }
        }
        Ok(this)
    }

    /// Continue a session whose handshake is already done.
    pub fn established(sock: TcpStream, conn: Connection) -> Self {
        Self {
            sock,
            conn: Mutex::new(conn),
            reader: Mutex::new(()),
        }
    }

    pub fn tcp(&self) -> &TcpStream {
        &self.sock
    }

    fn flush(&self, conn: &mut Connection) -> io::Result<()> {
        let mut sock = &self.sock;
        while conn.wants_write() {
            match conn.write_tls(&mut sock) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Read decrypted bytes; `Ok(0)` only after the peer's authenticated `close_notify`.
    /// A bare TCP close is an error, because it may be an attacker truncating the stream.
    pub fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        let _turn = lock(&self.reader);
        let mut raw = [0u8; 16 * 1024 + 512];
        loop {
            match lock(&self.conn).reader().read(buf) {
                Ok(n) => return Ok(n),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e),
            }
            let mut sock = &self.sock;
            let got = match sock.read(&mut raw) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                r => r?,
            };
            let mut conn = lock(&self.conn);
            let mut bytes = &raw[..got];
            loop {
                // A zero-length read tells rustls about end of stream.
                conn.read_tls(&mut bytes)?;
                conn.process_new_packets().map_err(bad_data)?;
                if bytes.is_empty() {
                    break;
                }
            }
            self.flush(&mut conn)?;
        }
    }

    pub fn write_all(&self, data: &[u8]) -> io::Result<()> {
        let mut conn = lock(&self.conn);
        // Bounded pieces: rustls would otherwise buffer a whole large body as ciphertext.
        for part in data.chunks(64 * 1024) {
            conn.writer().write_all(part)?;
            self.flush(&mut conn)?;
        }
        Ok(())
    }

    pub fn close_notify(&self) {
        let mut conn = lock(&self.conn);
        conn.send_close_notify();
        let _ = self.flush(&mut conn);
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
pub fn connect(sock: TcpStream, name: &str, alpn: &str, ca_pem: &str) -> Result<TlsStream, String> {
    let bare = name
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string();
    let server = ServerName::try_from(bare)
        .map_err(|_| format!("tls: `{name}` is not a valid server name"))?;
    let conn = ClientConnection::new(client_config(alpn, ca_pem)?, server)
        .map_err(|e| format!("tls: {e}"))?;
    TlsStream::handshake(sock, conn.into()).map_err(|e| e.to_string())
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
    // sys_tcp_read / write. The time limit covers connecting and each step of the handshake.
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
            let _ = sock.set_read_timeout(limit);
            let _ = sock.set_write_timeout(limit);
            let done = connect(sock, &name, &arg_str(args, 2), &arg_str(args, 3));
            if let Ok(t) = &done {
                let _ = t.tcp().set_read_timeout(None);
                let _ = t.tcp().set_write_timeout(None);
            }
            tls_value(done)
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
            let limit = super::time_limit(args, 2).or(Some(std::time::Duration::from_secs(10)));
            let _ = sock.set_read_timeout(limit);
            let _ = sock.set_write_timeout(limit);
            let done = TlsStream::handshake(sock, conn.into()).map_err(|e| e.to_string());
            if let Ok(t) = &done {
                let _ = t.tcp().set_read_timeout(None);
                let _ = t.tcp().set_write_timeout(None);
            }
            tls_value(done)
        }),
    );
    // sys_tls_info(fd) -> {version, cipher, alpn}
    env.register_fn(
        "sys_tls_info",
        cb(|args| match super::stream_of(arg_int(args, 0)) {
            Some(Stream::Tls(t)) => {
                let (version, cipher, alpn) = t.info();
                Value::Struct {
                    name: None,
                    label: None,
                    fields: HashMap::from([
                        ("version".to_string(), ok_str(version)),
                        ("cipher".to_string(), ok_str(cipher)),
                        ("alpn".to_string(), ok_str(alpn)),
                    ])
                    .into(),
                }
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
