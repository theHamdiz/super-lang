//! How much memory a program holds, counted as the allocator hands it out.
//!
//! A program that never asks pays for one look at a flag. From the first question on, every block
//! is counted with the size that the allocator has set aside for it, which is what
//! `docs/MEMORY_MODEL.md` calculates and what `std.diag.memory` compares it with.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

use super_runtime::apart::{is_apart, own_counts, set_own_counts};

static ON: AtomicBool = AtomicBool::new(false);
static LIVE: AtomicI64 = AtomicI64::new(0);
static PEAK: AtomicI64 = AtomicI64::new(0);

/// The allocator of the system, which counts while somebody wants to know. The programs that run
/// Super code install it: `#[global_allocator] static HEAP: Counting = Counting;`.
pub struct Counting;

/// The bytes that the allocator has set aside for a block, which are a few more than were asked.
fn room(at: *mut u8, layout: Layout) -> i64 {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    // SAFETY: `at` is a live block of the system's allocator, which is `malloc` here.
    let size = unsafe { libc::malloc_usable_size(at.cast()) };
    #[cfg(target_os = "macos")]
    // SAFETY: as above.
    let size = unsafe { libc::malloc_size(at.cast()) };
    #[cfg(not(any(target_os = "linux", target_os = "freebsd", target_os = "macos")))]
    let size = {
        let _ = at;
        layout.size()
    };
    i64::try_from(size.max(layout.size())).unwrap_or(i64::MAX)
}

fn count(more: i64) {
    if is_apart() {
        return;
    }
    if let Some((live, peak)) = own_counts() {
        let live = live + more;
        set_own_counts(live, peak.max(live));
        return;
    }
    let live = LIVE.fetch_add(more, Ordering::Relaxed) + more;
    if more > 0 {
        PEAK.fetch_max(live, Ordering::Relaxed);
    }
}

// SAFETY: every call goes to the system's allocator unchanged; counting touches no block.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let at = unsafe { System.alloc(layout) };
        if ON.load(Ordering::Relaxed) && !at.is_null() {
            count(room(at, layout));
        }
        at
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let at = unsafe { System.alloc_zeroed(layout) };
        if ON.load(Ordering::Relaxed) && !at.is_null() {
            count(room(at, layout));
        }
        at
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        if ON.load(Ordering::Relaxed) {
            count(-room(at, layout));
        }
        unsafe { System.dealloc(at, layout) }
    }

    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        if !ON.load(Ordering::Relaxed) {
            return unsafe { System.realloc(at, layout, size) };
        }
        let before = room(at, layout);
        let new = unsafe { System.realloc(at, layout, size) };
        if !new.is_null() {
            // SAFETY: the new size fits the old alignment, or the call would have failed.
            let layout = unsafe { Layout::from_size_align_unchecked(size, layout.align()) };
            count(room(new, layout) - before);
        }
        new
    }
}

/// Bytes in use, counted from the first question on.
pub fn live() -> i64 {
    ON.store(true, Ordering::Relaxed);
    own_counts().map_or_else(|| LIVE.load(Ordering::Relaxed), |(live, _)| live)
}

/// The most that was in use at once since `mark`.
pub fn peak() -> i64 {
    live().max(own_counts().map_or_else(|| PEAK.load(Ordering::Relaxed), |(_, peak)| peak))
}

/// The VM keeps every value in 24 bytes and what is larger behind a pointer. In the worst case,
/// a struct of a single byte, that is so many times what the value takes in native code.
const VM_FOLD: i64 = 128;

/// What was in use at once since `mark` gave `from`, if that is more than `limit` allows, or 0.
/// The peak becomes `most` again if that was higher, for whoever measures around this.
///
/// Limits are about native code. Here they find what grows faster than it should.
pub fn over(limit: i64, from: i64, most: i64) -> i64 {
    let used = peak() - from;
    raise(most);
    if used > limit.saturating_mul(VM_FOLD) {
        used
    } else {
        0
    }
}

/// The peak is at least `most`: what a measurement gives back to the one around it.
pub fn raise(most: i64) -> i64 {
    match own_counts() {
        Some((live, peak)) => set_own_counts(live, peak.max(most)),
        None => _ = PEAK.fetch_max(most, Ordering::Relaxed),
    }
    peak()
}

/// Forget the peak so far, and give what is in use now.
pub fn mark() -> i64 {
    let now = live();
    match own_counts() {
        Some(_) => set_own_counts(now, now),
        None => PEAK.store(now, Ordering::Relaxed),
    }
    now
}
