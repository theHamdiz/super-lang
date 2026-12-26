//! Calls that wait for a client or a datagram until another task closes the socket.
//!
//! On Linux, shutting a socket down wakes whoever waits in it. Other systems do that for connected
//! streams only, so there the wait looks now and then whether the socket is still open.

use std::io;
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};

use super::NetState;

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

/// `sys_socket_set_nonblock` on a listener or UDP socket.
pub(super) fn set_eager(state: &mut NetState, handle: i64, eager: bool) {
    if eager {
        state.eager.insert(handle);
    } else {
        state.eager.remove(&handle);
    }
}

#[cfg(target_os = "linux")]
pub(super) fn accept(_handle: i64, listener: &TcpListener) -> io::Result<TcpStream> {
    listener.accept().map(|(stream, _)| stream)
}

#[cfg(target_os = "linux")]
pub(super) fn recv_from(
    _handle: i64,
    socket: &UdpSocket,
    buf: &mut [u8],
) -> io::Result<(usize, SocketAddr)> {
    socket.recv_from(buf)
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
    use std::time::{Duration, Instant};

    use super::super::net_lock;
    use super::*;

    /// How long a wait goes on after its socket was closed, at most.
    const SLICE: Duration = Duration::from_millis(50);

    pub fn accept(handle: i64, listener: &TcpListener) -> io::Result<TcpStream> {
        listener.set_nonblocking(true)?;
        let open = |state: &NetState| state.tcp_listen.contains_key(&handle);
        let (stream, _) = until(handle, raw(listener), None, open, || listener.accept())?;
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
        until(handle, raw(socket), limit, open, || socket.recv_from(buf))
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
                return Err(io::ErrorKind::WouldBlock.into());
            }
            readable(socket, left.map_or(SLICE, |left| left.min(SLICE)))?;
            if !open(&net_lock()) {
                return Err(io::Error::other("the socket was closed"));
            }
        }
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
}
