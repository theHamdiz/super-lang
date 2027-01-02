//! Calls that wait for a client or a datagram until another task closes the socket.
//!
//! On Linux, shutting a socket down wakes whoever waits in it. Other systems do that for connected
//! streams only, so there the wait looks now and then whether the socket is still open.

use std::io::{self, Read, Write};
use std::mem::MaybeUninit;
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};

use super::NetState;

/// A connected socket that knows whether its calls wait: Windows does not tell.
pub struct Tcp {
    socket: TcpStream,
    eager: AtomicBool,
}

impl Tcp {
    pub(super) fn set_nonblocking(&self, eager: bool) -> io::Result<()> {
        self.socket.set_nonblocking(eager)?;
        self.eager.store(eager, Ordering::Relaxed);
        Ok(())
    }
}

/// A socket whose calls wait, as every new one does.
impl From<TcpStream> for Tcp {
    fn from(socket: TcpStream) -> Self {
        Self {
            socket,
            eager: AtomicBool::new(false),
        }
    }
}

impl std::ops::Deref for Tcp {
    type Target = TcpStream;

    fn deref(&self) -> &TcpStream {
        &self.socket
    }
}

/// A listener or UDP socket was closed. `waited_in`: a call holds it too.
pub(super) fn wake(socket: socket2::SockRef<'_>, waited_in: bool) {
    if waited_in {
        // Without a peer this answers an error, and wakes the others all the same.
        let _ = socket.shutdown(std::net::Shutdown::Both);
    }
}

/// Shut a connected stream down and end the calls that wait in it.
pub(super) fn shutdown(stream: &TcpStream, how: std::net::Shutdown) -> io::Result<()> {
    let done = stream.shutdown(how);
    #[cfg(windows)]
    if !matches!(how, std::net::Shutdown::Write) {
        use std::os::windows::io::AsRawSocket;

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn CancelIoEx(file: *mut std::ffi::c_void, overlapped: *mut std::ffi::c_void) -> i32;
        }
        // Windows refuses later reads, but one that already waits goes on.
        // SAFETY: the socket is open as long as `stream` is, and null means all its calls.
        unsafe { CancelIoEx(stream.as_raw_socket() as *mut _, std::ptr::null_mut()) };
    }
    done
}

#[cfg(not(windows))]
pub(super) fn read(mut stream: &TcpStream, buf: &mut [u8]) -> io::Result<usize> {
    stream.read(buf)
}

#[cfg(not(windows))]
pub(super) fn write(stream: &Tcp, data: &[u8]) -> io::Result<usize> {
    (&stream.socket).write(data)
}

/// What Windows says to a call that `shutdown` has ended, and to one that comes after it.
#[cfg(windows)]
const CANCELLED: i32 = 10004;
#[cfg(windows)]
const SHUT_DOWN: i32 = 10058;

/// Nothing more comes from a stream that was shut down, as elsewhere.
#[cfg(windows)]
pub(super) fn read(mut stream: &TcpStream, buf: &mut [u8]) -> io::Result<usize> {
    let got = stream.read(buf);
    match got.as_ref().map_err(io::Error::raw_os_error) {
        Err(Some(CANCELLED | SHUT_DOWN)) => Ok(0),
        _ => got,
    }
}

/// Windows takes any number of bytes at once while its buffer has room for one. In pieces, a write
/// waits for a peer that reads too slowly, and its limit counts.
#[cfg(windows)]
pub(super) fn write(tcp: &Tcp, data: &[u8]) -> io::Result<usize> {
    const PIECE: usize = 64 * 1024;
    const TIMED_OUT: i32 = 10060;
    // After a write that runs out of time, nobody can tell how much of it has gone. So the limit
    // is for the wait before it.
    let mut stream = &tcp.socket;
    if !tcp.eager.load(Ordering::Relaxed)
        && let Some(limit) = stream.write_timeout()?
        && !super::pal::takes_bytes(stream, limit)?
    {
        return Err(io::Error::from_raw_os_error(TIMED_OUT));
    }
    let piece = &data[..data.len().min(PIECE)];
    let sent = stream.write(piece);
    match sent.as_ref().map_err(io::Error::raw_os_error) {
        // Why it was cancelled says the next one.
        Err(Some(CANCELLED)) => stream.write(piece),
        _ => sent,
    }
}

/// Send what the socket takes at once, however long its other calls may wait.
#[cfg(unix)]
pub(super) fn send_now(stream: &TcpStream, data: &[u8]) -> io::Result<usize> {
    #[cfg(target_os = "macos")]
    const QUIET: i32 = 0; // `std` has told the socket itself to raise no signal.
    #[cfg(not(target_os = "macos"))]
    const QUIET: i32 = libc::MSG_NOSIGNAL;
    socket2::SockRef::from(stream).send_with_flags(data, libc::MSG_DONTWAIT | QUIET)
}

#[cfg(windows)]
pub(super) fn send_now(stream: &Tcp, data: &[u8]) -> io::Result<usize> {
    if super::pal::takes_bytes(stream, std::time::Duration::ZERO)? {
        return write(stream, data);
    }
    Err(io::ErrorKind::WouldBlock.into())
}

/// `sys_socket_set_nonblock` on a listener or UDP socket.
pub(super) fn set_eager(state: &mut NetState, handle: i64, eager: bool) {
    if eager {
        state.eager.insert(handle);
    } else {
        state.eager.remove(&handle);
    }
}

#[cfg(target_os = "linux")]
pub(super) fn accept(handle: i64, listener: &TcpListener) -> io::Result<TcpStream> {
    let done = listener.accept().map(|(stream, _)| stream);
    done.map_err(|e| why_ended(e, |state| state.tcp_listen.contains_key(&handle)))
}

#[cfg(target_os = "linux")]
pub(super) fn recv_from(
    handle: i64,
    socket: &UdpSocket,
    buf: &mut [u8],
) -> io::Result<(usize, SocketAddr)> {
    let done = datagram(socket, buf);
    done.map_err(|e| why_ended(e, |state| state.udp.contains_key(&handle)))
}

/// What the system says about a call whose socket another task closed means nothing to a program.
#[cfg(target_os = "linux")]
fn why_ended(e: io::Error, open: impl Fn(&NetState) -> bool) -> io::Error {
    if open(&super::net_lock()) {
        return e;
    }
    closed()
}

/// The next datagram and its sender. A socket that another task closed while this waits gives an
/// empty one without a sender, for which `std` would make up an address.
fn datagram(socket: &UdpSocket, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
    // SAFETY: the two types have the same layout, and `recv_from` writes only bytes of the
    // datagram, so all of `buf` stays initialized.
    let room = unsafe {
        std::slice::from_raw_parts_mut(buf.as_mut_ptr().cast::<MaybeUninit<u8>>(), buf.len())
    };
    let (size, from) = socket2::SockRef::from(socket).recv_from(room)?;
    let from = from.as_socket().ok_or_else(closed)?;
    Ok((size, from))
}

fn closed() -> io::Error {
    io::Error::other("the socket was closed")
}

#[cfg(target_os = "linux")]
pub(super) fn send_to(
    _handle: i64,
    socket: &UdpSocket,
    data: &[u8],
    to: &str,
) -> io::Result<usize> {
    socket.send_to(data, to)
}

#[cfg(not(target_os = "linux"))]
pub(super) use elsewhere::{accept, recv_from, send_to};

#[cfg(not(target_os = "linux"))]
mod elsewhere {
    use std::sync::{Mutex, PoisonError};
    use std::time::{Duration, Instant};

    use super::super::net_lock;
    use super::*;

    /// How long a wait goes on after its socket was closed, at most.
    const SLICE: Duration = Duration::from_millis(50);

    pub fn accept(handle: i64, listener: &TcpListener) -> io::Result<TcpStream> {
        listener.set_nonblocking(true)?;
        let open = |state: &NetState| state.tcp_listen.contains_key(&handle);
        // On Windows, `accept` may wait after all when another task takes the client that it has
        // just seen. With one task at a time, none does.
        static ONE: Mutex<()> = Mutex::new(());
        let next = || {
            let _alone = ONE.lock().unwrap_or_else(PoisonError::into_inner);
            listener.accept()
        };
        let (stream, _) = until(handle, raw(listener), None, open, next)?;
        // It takes after the listener on these systems.
        stream.set_nonblocking(false)?;
        Ok(stream)
    }

    pub fn recv_from(
        handle: i64,
        socket: &UdpSocket,
        buf: &mut [u8],
    ) -> io::Result<(usize, SocketAddr)> {
        socket.set_nonblocking(true)?;
        let open = |state: &NetState| state.udp.contains_key(&handle);
        let limit = socket.read_timeout()?;
        until(handle, raw(socket), limit, open, || datagram(socket, buf))
    }

    pub fn send_to(handle: i64, socket: &UdpSocket, data: &[u8], to: &str) -> io::Result<usize> {
        loop {
            match socket.send_to(data, to) {
                // The program did not ask for that; `recv_from` made the socket so.
                Err(e)
                    if e.kind() == io::ErrorKind::WouldBlock
                        && !net_lock().eager.contains(&handle) =>
                {
                    std::thread::sleep(Duration::from_millis(1));
                }
                sent => return sent,
            }
        }
    }

    /// Repeat a call that does not wait until it has something, `limit` is over or the socket is
    /// closed.
    fn until<T>(
        handle: i64,
        socket: i64,
        limit: Option<Duration>,
        open: impl Fn(&NetState) -> bool,
        mut call: impl FnMut() -> io::Result<T>,
    ) -> io::Result<T> {
        let end = limit.map(|limit| Instant::now() + limit);
        loop {
            match call() {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                done => return done,
            }
            let left = end.map(|end| end.saturating_duration_since(Instant::now()));
            if net_lock().eager.contains(&handle) || left.is_some_and(|left| left.is_zero()) {
                return Err(nothing_yet());
            }
            readable(socket, left.map_or(SLICE, |left| left.min(SLICE)))?;
            if !open(&net_lock()) {
                return Err(closed());
            }
        }
    }

    /// In the words of the system, as a call that waits in it says so.
    fn nothing_yet() -> io::Error {
        #[cfg(unix)]
        return io::Error::from_raw_os_error(libc::EAGAIN);
        #[cfg(not(unix))]
        io::ErrorKind::WouldBlock.into()
    }

    #[cfg(unix)]
    fn raw(socket: &impl std::os::fd::AsRawFd) -> i64 {
        socket.as_raw_fd().into()
    }

    #[cfg(windows)]
    fn raw(socket: &impl std::os::windows::io::AsRawSocket) -> i64 {
        socket.as_raw_socket() as i64
    }

    /// Wait until `socket` has something, or `time` is over.
    #[cfg(unix)]
    fn readable(socket: i64, time: Duration) -> io::Result<()> {
        let mut fd = libc::pollfd {
            fd: socket as libc::c_int,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: `fd` is one initialized entry, and the caller holds the socket open.
        let count = unsafe { libc::poll(&mut fd, 1, time.as_millis().max(1) as i32) };
        match io::Error::last_os_error() {
            e if count < 0 && e.kind() != io::ErrorKind::Interrupted => Err(e),
            _ => Ok(()),
        }
    }

    #[cfg(windows)]
    fn readable(socket: i64, time: Duration) -> io::Result<()> {
        use super::super::pal;
        let poller = pal::Poller::new()?;
        poller.ctl(pal::CTL_ADD, socket, pal::READ, 1)?;
        poller.wait(1, time.as_millis().max(1) as i32)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::mpsc::channel;
    use std::thread;
    use std::time::Duration;

    use super::super::{Stream, add_stream, fd_host, net_lock};
    use super::*;

    /// `wait` in a task of its own must end soon after `handle` is closed.
    fn ends(handle: i64, wait: impl FnOnce() -> bool + Send + 'static) {
        let (done, ended) = channel();
        thread::spawn(move || done.send(wait()));
        assert!(ended.recv_timeout(Duration::from_millis(200)).is_err());
        assert!(fd_host::close(handle));
        assert_eq!(ended.recv_timeout(Duration::from_secs(5)), Ok(true));
    }

    /// Several tasks accept from one listener. No client waits because the task that nearly had
    /// the one before it does not come back, and a close ends all of them.
    #[test]
    fn tasks_share_a_listener() {
        let listener = Arc::new(TcpListener::bind("127.0.0.1:0").unwrap());
        let addr = listener.local_addr().unwrap();
        let mut net = net_lock();
        let handle = net.alloc();
        net.tcp_listen.insert(handle, Arc::clone(&listener));
        drop(net);
        let (accepted, clients) = channel();
        let (done, ended) = channel();
        for _ in 0..4 {
            let (listener, accepted, done) = (listener.clone(), accepted.clone(), done.clone());
            thread::spawn(move || {
                while let Ok(client) = accept(handle, &listener) {
                    accepted.send(client).unwrap();
                }
                done.send(()).unwrap();
            });
        }
        for _ in 0..500 {
            let client = TcpStream::connect(addr).unwrap();
            let server = clients.recv_timeout(Duration::from_secs(10)).unwrap();
            // Without this, the port of each would stay in use for a while.
            let _ = socket2::SockRef::from(&client).set_linger(Some(Duration::ZERO));
            drop((client, server));
        }
        assert!(fd_host::close(handle));
        for _ in 0..4 {
            ended.recv_timeout(Duration::from_secs(5)).unwrap();
        }
    }

    #[test]
    fn a_close_ends_the_calls_that_wait() {
        let listener = Arc::new(TcpListener::bind("127.0.0.1:0").unwrap());
        let addr = listener.local_addr().unwrap();
        let mut net = net_lock();
        let handle = net.alloc();
        net.tcp_listen.insert(handle, Arc::clone(&listener));
        drop(net);
        let client = TcpStream::connect(addr).unwrap();
        let server = accept(handle, &listener).unwrap();
        ends(handle, move || accept(handle, &listener).is_err());

        let stream = add_stream(Stream::plain(server));
        let reader = super::super::stream_of(stream).unwrap();
        ends(
            stream,
            move || !matches!(reader.read(&mut [0; 8]), Ok(n) if n > 0),
        );
        drop(client);

        let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
        let mut net = net_lock();
        let handle = net.alloc();
        net.udp.insert(handle, Arc::clone(&socket));
        drop(net);
        let to = socket.local_addr().unwrap().to_string();
        assert_eq!(send_to(handle, &socket, b"hello", &to).unwrap(), 5);
        assert_eq!(recv_from(handle, &socket, &mut [0; 8]).unwrap().0, 5);
        socket
            .set_read_timeout(Some(Duration::from_millis(30)))
            .unwrap();
        assert!(recv_from(handle, &socket, &mut [0; 8]).is_err());
        socket.set_read_timeout(None).unwrap();
        ends(handle, move || {
            recv_from(handle, &socket, &mut [0; 8]).map_or(true, |(n, _)| n == 0)
        });
    }

    /// A limit is for calls that wait. Whoever asked for none gets the answer at once.
    #[test]
    fn a_socket_that_does_not_wait_ignores_its_limit() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let _silent = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let stream = Stream::plain(listener.accept().unwrap().0);
        let limit = Duration::from_secs(20);
        stream.tcp().set_nonblocking(true).unwrap();
        stream.tcp().set_write_timeout(Some(limit)).unwrap();
        let start = std::time::Instant::now();
        let piece = vec![7; 1 << 20];
        // The peer reads nothing, so at some point the socket is full.
        let full = (0..1000).find_map(|_| stream.write(&piece).err());
        assert_eq!(full.unwrap().kind(), io::ErrorKind::WouldBlock);
        assert!(start.elapsed() < limit / 2, "{:?}", start.elapsed());
    }
}
