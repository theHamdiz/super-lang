//! File descriptors, socket handles and ring buffers: the part of `std.io` every platform has.
//! io_uring itself lives in `io_host` (Linux only).

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use super_runtime::{HostEnv, Value};

use super::rbuf::RingBuf;
use super::{arg_int, arg_str, cb, err_val, net, payload_bytes, socket_raw_handle, waiting};

const MAX_IO_LEN: i64 = 1 << 26;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// File behind `handle`. The registry lock is released, so slow IO blocks only its caller.
fn file_of(handle: i64) -> Option<Arc<File>> {
    lock(net()).files.get(&handle).cloned()
}

fn len_arg(args: &[Value], i: usize) -> usize {
    arg_int(args, i).clamp(1, MAX_IO_LEN) as usize
}

#[cfg(unix)]
fn read_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(file, buf, offset)
}

#[cfg(unix)]
fn write_all_at(file: &File, data: &[u8], offset: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::write_all_at(file, data, offset)
}

#[cfg(windows)]
fn read_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(file, buf, offset)
}

#[cfg(windows)]
fn write_all_at(file: &File, mut data: &[u8], mut offset: u64) -> io::Result<()> {
    while !data.is_empty() {
        match std::os::windows::fs::FileExt::seek_write(file, data, offset)? {
            0 => return Err(io::ErrorKind::WriteZero.into()),
            n => {
                data = &data[n..];
                offset += n as u64;
            }
        }
    }
    Ok(())
}

fn open_mode(mode: &str) -> Option<OpenOptions> {
    let mut o = OpenOptions::new();
    match mode {
        "r" => o.read(true),
        "w" => o.write(true).create(true).truncate(true),
        "a" => o.append(true).create(true),
        "rw" => o.read(true).write(true).create(true),
        "w+" => o.read(true).write(true).create(true).truncate(true),
        "x" => o.read(true).write(true).create_new(true),
        _ => return None,
    };
    Some(o)
}

fn register_fd_intrinsics(env: &mut HostEnv) {
    env.register_fn(
        "sys_fd_open",
        cb(|args| {
            let mode = arg_str(args, 1);
            let mode = if mode.is_empty() {
                "r".to_string()
            } else {
                mode.to_string()
            };
            let Some(opts) = open_mode(&mode) else {
                return err_val(format!("bad open mode '{mode}'"));
            };
            match opts.open(arg_str(args, 0)) {
                Ok(file) => {
                    let mut state = lock(net());
                    let handle = state.alloc();
                    state.files.insert(handle, Arc::new(file));
                    Value::Int(handle)
                }
                Err(e) => err_val(e.to_string()),
            }
        }),
    );
    env.register_fn(
        "sys_fd_close",
        cb(|args| Value::Bool(close(arg_int(args, 0)))),
    );
    // sys_fd_close_after(fd, task): close `fd` once `task` has ended, also when it panicked.
    env.register_fn(
        "sys_fd_close_after",
        cb(|args| {
            let handle = arg_int(args, 0);
            if let Some(Value::Task(task)) = args.get(1) {
                task.when_done(move || _ = close(handle));
            }
            Value::Null
        }),
    );
    env.register_fn(
        "sys_fd_size",
        cb(|args| {
            let Some(file) = file_of(arg_int(args, 0)) else {
                return err_val("bad file fd");
            };
            match file.metadata() {
                Ok(m) => Value::Int(i64::try_from(m.len()).unwrap_or(i64::MAX)),
                Err(e) => err_val(e.to_string()),
            }
        }),
    );
    env.register_fn(
        "sys_fd_read",
        cb(|args| {
            let n = len_arg(args, 1);
            let offset = arg_int(args, 2);
            let Some(file) = file_of(arg_int(args, 0)) else {
                return err_val("bad file fd");
            };
            let mut buf = vec![0u8; n];
            let got = if offset < 0 {
                (&*file).read(&mut buf)
            } else {
                read_at(&file, &mut buf, offset as u64)
            };
            match got {
                Ok(got) => {
                    buf.truncate(got);
                    Value::Bytes(buf)
                }
                Err(e) => err_val(e.to_string()),
            }
        }),
    );
    env.register_fn(
        "sys_fd_write",
        cb(|args| {
            let data = payload_bytes(args.get(1));
            let offset = arg_int(args, 2);
            let Some(file) = file_of(arg_int(args, 0)) else {
                return err_val("bad file fd");
            };
            let wrote = if offset < 0 {
                (&*file).write_all(&data)
            } else {
                write_all_at(&file, &data, offset as u64)
            };
            match wrote {
                Ok(()) => Value::Int(data.len() as i64),
                Err(e) => err_val(e.to_string()),
            }
        }),
    );
    env.register_fn(
        "sys_fd_sync",
        cb(|args| {
            let Some(file) = file_of(arg_int(args, 0)) else {
                return err_val("bad file fd");
            };
            match file.sync_all() {
                Ok(()) => Value::Bool(true),
                Err(e) => err_val(e.to_string()),
            }
        }),
    );
    env.register_fn(
        "sys_fd_truncate",
        cb(|args| {
            let Some(file) = file_of(arg_int(args, 0)) else {
                return err_val("bad file fd");
            };
            match file.set_len(arg_int(args, 1).max(0) as u64) {
                Ok(()) => Value::Bool(true),
                Err(e) => err_val(e.to_string()),
            }
        }),
    );
    env.register_fn(
        "sys_fd_local_addr",
        cb(|args| {
            let handle = arg_int(args, 0);
            let state = lock(net());
            let addr = state
                .tcp_listen
                .get(&handle)
                .map(|s| s.local_addr())
                .or_else(|| state.tcp.get(&handle).map(|s| s.tcp().local_addr()))
                .or_else(|| state.udp.get(&handle).map(|s| s.local_addr()));
            match addr {
                Some(Ok(a)) => Value::Str(a.to_string().into()),
                Some(Err(e)) => err_val(e.to_string()),
                None => err_val("bad socket fd"),
            }
        }),
    );
    env.register_fn(
        "sys_fd_raw",
        cb(|args| {
            socket_raw_handle(&lock(net()), arg_int(args, 0))
                .map_or_else(|| err_val("bad fd"), Value::Int)
        }),
    );
}

type RbufTable = Mutex<HashMap<i64, RingBuf>>;

fn rbufs() -> &'static RbufTable {
    static RBUFS: OnceLock<RbufTable> = OnceLock::new();
    RBUFS.get_or_init(Default::default)
}

fn with_rbuf(handle: i64, f: impl FnOnce(&mut RingBuf) -> Value) -> Value {
    match lock(rbufs()).get_mut(&handle) {
        Some(rb) => f(rb),
        None => err_val("bad ring buffer"),
    }
}

fn register_rbuf_intrinsics(env: &mut HostEnv) {
    env.register_fn(
        "sys_rbuf_new",
        cb(|args| {
            let cap = arg_int(args, 0).clamp(1, MAX_IO_LEN) as usize;
            let handle = lock(net()).alloc();
            lock(rbufs()).insert(handle, RingBuf::new(cap));
            Value::Int(handle)
        }),
    );
    env.register_fn(
        "sys_rbuf_close",
        cb(|args| Value::Bool(lock(rbufs()).remove(&arg_int(args, 0)).is_some())),
    );
    env.register_fn(
        "sys_rbuf_put",
        cb(|args| {
            let data = payload_bytes(args.get(1));
            with_rbuf(arg_int(args, 0), |rb| Value::Int(rb.put(&data) as i64))
        }),
    );
    env.register_fn(
        "sys_rbuf_take",
        cb(|args| {
            let n = arg_int(args, 1).max(0) as usize;
            with_rbuf(arg_int(args, 0), |rb| Value::Bytes(rb.take(n)))
        }),
    );
    env.register_fn(
        "sys_rbuf_peek",
        cb(|args| {
            let n = arg_int(args, 1).max(0) as usize;
            with_rbuf(arg_int(args, 0), |rb| Value::Bytes(rb.peek(n)))
        }),
    );
    env.register_fn(
        "sys_rbuf_consume",
        cb(|args| {
            let n = arg_int(args, 1).max(0) as usize;
            with_rbuf(arg_int(args, 0), |rb| Value::Int(rb.consume(n) as i64))
        }),
    );
    env.register_fn(
        "sys_rbuf_find",
        cb(|args| {
            let byte = arg_int(args, 1) as u8;
            with_rbuf(arg_int(args, 0), |rb| {
                Value::Int(rb.find(byte).map_or(-1, |i| i as i64))
            })
        }),
    );
    env.register_fn(
        "sys_rbuf_len",
        cb(|args| with_rbuf(arg_int(args, 0), |rb| Value::Int(rb.len() as i64))),
    );
    env.register_fn(
        "sys_rbuf_cap",
        cb(|args| with_rbuf(arg_int(args, 0), |rb| Value::Int(rb.capacity() as i64))),
    );
    env.register_fn(
        "sys_rbuf_free",
        cb(|args| with_rbuf(arg_int(args, 0), |rb| Value::Int(rb.free() as i64))),
    );
    env.register_fn(
        "sys_rbuf_clear",
        cb(|args| {
            with_rbuf(arg_int(args, 0), |rb| {
                rb.clear();
                Value::Bool(true)
            })
        }),
    );
    // Readable bytes as up to two contiguous chunks, ready for `writev`.
    env.register_fn(
        "sys_rbuf_segments",
        cb(|args| {
            with_rbuf(arg_int(args, 0), |rb| {
                let (a, b) = rb.readable();
                let mut parts = vec![Value::Bytes(a.to_vec())];
                if !b.is_empty() {
                    parts.push(Value::Bytes(b.to_vec()));
                }
                Value::Array(parts.into())
            })
        }),
    );
    // Free space as contiguous segment lengths, ready for `readv`.
    env.register_fn(
        "sys_rbuf_free_segments",
        cb(|args| {
            with_rbuf(arg_int(args, 0), |rb| {
                let (a, b) = rb.writable_lens();
                let lens: Vec<i64> = [a, b]
                    .into_iter()
                    .filter(|&n| n > 0)
                    .map(|n| n as i64)
                    .collect();
                Value::ArrayI64(lens.into())
            })
        }),
    );
    // Binary-safe bridges between host byte payloads and `.sr` byte arrays.
    env.register_fn(
        "sys_io_bytes_to_array",
        cb(|args| {
            let bytes: Vec<i64> = payload_bytes(args.first())
                .into_iter()
                .map(i64::from)
                .collect();
            Value::ArrayI64(bytes.into())
        }),
    );
    env.register_fn(
        "sys_io_array_to_bytes",
        cb(|args| Value::Bytes(payload_bytes(args.first()))),
    );
}

/// Take a socket out of all pollers. The system may give its number to another one after the close.
pub(super) fn forget(state: &super::NetState, handle: i64) {
    if !state.pollers.is_empty()
        && let Some(socket) = socket_raw_handle(state, handle)
    {
        for poller in state.pollers.values() {
            poller.forget(socket);
        }
    }
}

/// Close a file or socket. False when `handle` is not open.
pub(super) fn close(handle: i64) -> bool {
    let mut state = lock(net());
    forget(&state, handle);
    if let Some(stream) = state.tcp.remove(&handle) {
        // Released first: a TLS close writes to the peer.
        drop(state);
        stream.close();
        return true;
    }
    state.eager.remove(&handle);
    if let Some(listener) = state.tcp_listen.remove(&handle) {
        waiting::wake((&*listener).into(), Arc::strong_count(&listener) > 1);
        return true;
    }
    if let Some(socket) = state.udp.remove(&handle) {
        waiting::wake((&*socket).into(), Arc::strong_count(&socket) > 1);
        return true;
    }
    state.files.remove(&handle).is_some()
}

pub(super) fn register(env: &mut HostEnv) {
    register_fd_intrinsics(env);
    register_rbuf_intrinsics(env);
}
