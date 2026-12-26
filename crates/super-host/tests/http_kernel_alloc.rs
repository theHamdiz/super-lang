//! A keep-alive GET must not allocate inside the kernel once the connection is warm.
//! One test per binary: the allocator counts every thread.

use std::alloc::{GlobalAlloc, Layout, System};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use super_host::host_sys::srv::{Kernel, Next, Options};

struct Counting;
static ALLOCS: AtomicU64 = AtomicU64::new(0);

// SAFETY: every call is forwarded unchanged to the system allocator.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

#[test]
fn a_warm_keep_alive_get_does_not_allocate() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut c = TcpStream::connect(l.local_addr().unwrap()).unwrap();
    let opts = Options {
        max_requests: usize::MAX,
        ..Options::default()
    };
    let k = Kernel::open(l, None, opts).unwrap();
    let mut buf = [0u8; 4096];
    let mut run = |n: usize| {
        for _ in 0..n {
            c.write_all(b"GET /ping HTTP/1.1\r\nHost: probe\r\n\r\n")
                .unwrap();
            let Next::Request(id) = k.next(Duration::from_secs(10)).unwrap() else {
                panic!("no request");
            };
            assert_eq!(k.message(id, <[u8]>::len), Some(35));
            assert!(k.send(
                id,
                b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\npong",
                false
            ));
            assert_eq!(c.read(&mut buf).unwrap(), 42);
        }
    };
    run(100);
    let before = ALLOCS.load(Ordering::Relaxed);
    run(2000);
    let n = ALLOCS.load(Ordering::Relaxed) - before;
    assert!(n < 10, "{n} allocations in 2000 requests");
}
