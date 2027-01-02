//! Memory that the machine needs for itself.
//!
//! `std.diag.memory` tells a program what its values take. Native code that is made in the middle
//! of a call, and the tables for that, belong to the machine: they are not counted.
//!
//! `super verify` decides several laws at the same time, each on a thread. Such a thread has
//! counters of its own, so that a law measures only what it does itself.

use std::cell::Cell;

thread_local! {
    static APART: Cell<bool> = const { Cell::new(false) };
    /// The bytes in use and their peak, while this thread counts for itself.
    static OWN: Cell<Option<(i64, i64)>> = const { Cell::new(None) };
}

/// Run `work` with counters of its own. Tasks that it starts count with the rest of the program.
pub(crate) fn counting_alone<T>(work: impl FnOnce() -> T) -> T {
    struct Back(Option<(i64, i64)>);
    impl Drop for Back {
        fn drop(&mut self) {
            OWN.set(self.0);
        }
    }
    let _back = Back(OWN.replace(Some((0, 0))));
    work()
}

/// The bytes in use and their peak, if this thread counts for itself.
pub fn own_counts() -> Option<(i64, i64)> {
    OWN.try_with(Cell::get).ok().flatten()
}

/// Change what `own_counts` gives. For the allocator, which counts.
pub fn set_own_counts(live: i64, peak: i64) {
    let _ = OWN.try_with(|own| own.set(Some((live, peak))));
}

/// Run `work`. What this thread allocates and frees meanwhile is the machine's.
pub(crate) fn apart<T>(work: impl FnOnce() -> T) -> T {
    struct Back(bool);
    impl Drop for Back {
        fn drop(&mut self) {
            APART.set(self.0);
        }
    }
    let _back = Back(APART.replace(true));
    work()
}

/// Whether this thread is at work for the machine. For the allocator, which counts.
pub fn is_apart() -> bool {
    APART.try_with(Cell::get).unwrap_or(false)
}
