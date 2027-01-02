//! Everything unsafe about native code: the memory it runs from, the call into it, arrays as
//! plain words in its frames, and the functions it calls back.
//!
//! The rest of the JIT is safe code that decides which bytes to put here. What it has to get
//! right is stated once, at [`run`].

use std::alloc::{GlobalAlloc as _, Layout, System, handle_alloc_error};
use std::ops::{Deref, DerefMut};
use std::ptr::NonNull;
use std::sync::Arc;

use super::types::Kind;
use crate::value::{Floats, Value};

/// Whether this build can run the code it emits.
pub const SUPPORTED: bool = cfg!(any(
    all(
        any(
            target_os = "linux",
            target_os = "macos",
            target_os = "freebsd"
        ),
        any(target_arch = "x86_64", target_arch = "aarch64")
    ),
    all(windows, target_arch = "x86_64")
));

/// Memory that is writable until [`ExecutableBuffer::new`] returns and executable from then on,
/// never both. It is unmapped when dropped.
pub struct ExecutableBuffer {
    ptr: NonNull<u8>,
    len: usize,
}

// SAFETY: the memory is owned by this value and nobody writes to it after `new`.
unsafe impl Send for ExecutableBuffer {}
// SAFETY: as above; shared access only reads or runs it.
unsafe impl Sync for ExecutableBuffer {}

impl ExecutableBuffer {
    /// Map a copy of `code`. `None` when the system refuses, as a hardened one may.
    pub fn new(code: &[u8]) -> Option<Self> {
        if code.is_empty() || !SUPPORTED {
            return None;
        }
        let ptr = os::map(code.len())?;
        // SAFETY: `ptr` is a fresh writable mapping of at least `code.len()` bytes.
        unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), ptr.as_ptr(), code.len()) };
        let buffer = Self {
            ptr,
            len: code.len(),
        };
        if !os::make_executable(ptr, code.len()) {
            return None;
        }
        sync_instructions(ptr, code.len());
        Some(buffer)
    }

    /// Address of the byte at `offset`.
    pub fn address(&self, offset: usize) -> usize {
        assert!(offset < self.len);
        self.ptr.as_ptr() as usize + offset
    }
}

impl Drop for ExecutableBuffer {
    fn drop(&mut self) {
        os::unmap(self.ptr, self.len);
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
mod os {
    use std::ffi::c_int;
    use std::ptr::NonNull;

    unsafe extern "C" {
        fn mmap(
            addr: *mut u8,
            len: usize,
            prot: c_int,
            flags: c_int,
            fd: c_int,
            offset: i64,
        ) -> *mut u8;
        fn mprotect(addr: *mut u8, len: usize, prot: c_int) -> c_int;
        fn munmap(addr: *mut u8, len: usize) -> c_int;
    }

    const READ: c_int = 1;
    const WRITE: c_int = 2;
    const EXEC: c_int = 4;
    const PRIVATE_ANONYMOUS: c_int = if cfg!(target_os = "linux") {
        0x22
    } else {
        0x1002
    };

    pub fn map(len: usize) -> Option<NonNull<u8>> {
        // SAFETY: a new anonymous mapping touches no memory of ours.
        let ptr = unsafe {
            mmap(
                std::ptr::null_mut(),
                len,
                READ | WRITE,
                PRIVATE_ANONYMOUS,
                -1,
                0,
            )
        };
        NonNull::new(ptr).filter(|p| p.as_ptr() as isize != -1)
    }

    pub fn make_executable(ptr: NonNull<u8>, len: usize) -> bool {
        // SAFETY: `ptr` and `len` name a mapping made by `map`.
        unsafe { mprotect(ptr.as_ptr(), len, READ | EXEC) == 0 }
    }

    pub fn unmap(ptr: NonNull<u8>, len: usize) {
        // SAFETY: `ptr` and `len` name a mapping made by `map`, whose owner is being dropped.
        unsafe { munmap(ptr.as_ptr(), len) };
    }
}

#[cfg(windows)]
mod os {
    use std::ffi::c_void;
    use std::ptr::NonNull;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn VirtualAlloc(addr: *mut c_void, len: usize, kind: u32, protect: u32) -> *mut c_void;
        fn VirtualProtect(addr: *mut c_void, len: usize, protect: u32, old: *mut u32) -> i32;
        fn VirtualFree(addr: *mut c_void, len: usize, kind: u32) -> i32;
        fn GetCurrentProcess() -> *mut c_void;
        fn FlushInstructionCache(process: *mut c_void, addr: *const c_void, len: usize) -> i32;
    }

    const COMMIT_RESERVE: u32 = 0x3000;
    const RELEASE: u32 = 0x8000;
    const READ_WRITE: u32 = 0x04;
    const EXECUTE_READ: u32 = 0x20;

    pub fn map(len: usize) -> Option<NonNull<u8>> {
        // SAFETY: a new allocation touches no memory of ours.
        let ptr = unsafe { VirtualAlloc(std::ptr::null_mut(), len, COMMIT_RESERVE, READ_WRITE) };
        NonNull::new(ptr.cast())
    }

    pub fn make_executable(ptr: NonNull<u8>, len: usize) -> bool {
        let mut old = 0;
        // SAFETY: `ptr` and `len` name an allocation made by `map`.
        unsafe {
            VirtualProtect(ptr.as_ptr().cast(), len, EXECUTE_READ, &mut old) != 0
                && FlushInstructionCache(GetCurrentProcess(), ptr.as_ptr().cast(), len) != 0
        }
    }

    pub fn unmap(ptr: NonNull<u8>, _len: usize) {
        // SAFETY: `ptr` came from `map`, and its owner is being dropped.
        unsafe { VirtualFree(ptr.as_ptr().cast(), 0, RELEASE) };
    }
}

#[cfg(not(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "freebsd",
    windows
)))]
mod os {
    use std::ptr::NonNull;

    pub fn map(_len: usize) -> Option<NonNull<u8>> {
        None
    }

    pub fn make_executable(_ptr: NonNull<u8>, _len: usize) -> bool {
        false
    }

    pub fn unmap(_ptr: NonNull<u8>, _len: usize) {}
}

/// Make the processor fetch the new instructions instead of what it cached for this address.
#[cfg(all(target_arch = "aarch64", target_os = "macos"))]
fn sync_instructions(ptr: NonNull<u8>, len: usize) {
    unsafe extern "C" {
        fn sys_icache_invalidate(start: *const u8, len: usize);
    }
    // SAFETY: cache maintenance on memory that is mapped and readable.
    unsafe { sys_icache_invalidate(ptr.as_ptr(), len) };
}

/// Make the processor fetch the new instructions instead of what it cached for this address.
#[cfg(all(target_arch = "aarch64", not(target_os = "macos")))]
fn sync_instructions(ptr: NonNull<u8>, len: usize) {
    use std::arch::asm;
    let start = ptr.as_ptr() as usize;
    let end = start + len;
    let sizes: usize;
    // SAFETY: reads a register that user code may read and does cache maintenance on memory that
    // is mapped and readable.
    unsafe {
        asm!("mrs {}, ctr_el0", out(reg) sizes);
        let data_line = 4 << ((sizes >> 16) & 15);
        let instruction_line = 4 << (sizes & 15);
        for line in (start & !(data_line - 1)..end).step_by(data_line) {
            asm!("dc cvau, {}", in(reg) line);
        }
        asm!("dsb ish");
        for line in (start & !(instruction_line - 1)..end).step_by(instruction_line) {
            asm!("ic ivau, {}", in(reg) line);
        }
        asm!("dsb ish", "isb");
    }
}

/// x86 keeps instruction and data caches in step by itself.
#[cfg(not(target_arch = "aarch64"))]
fn sync_instructions(_ptr: NonNull<u8>, _len: usize) {}

/// Calls that native code can nest before it hands its frames to the VM, which keeps them on the
/// heap. Each takes 16 bytes of the thread's stack.
pub const MAX_DEPTH: usize = 1024;

/// Largest frame of one function, in words.
pub const MAX_FRAME: usize = 512;

/// What native code shares with the VM besides its frames. The emitter knows the offsets.
#[repr(C)]
pub struct Context {
    /// Calls that may still be nested.
    pub depth_left: i64,
    /// The result: an integer or a bool, a float, or an array.
    pub int: u64,
    pub float: u64,
    pub array: [u64; ARRAY_WORDS],
    /// Assertions that held.
    pub asserts: u64,
    /// How many of `sites` are filled in.
    pub unwound: u64,
    /// Where each frame stopped, innermost first, when native code gives up.
    pub sites: [u64; MAX_DEPTH + 1],
}

/// Offsets of the fields of [`Context`], in bytes.
pub mod ctx {
    use super::Context;
    use std::mem::offset_of;

    pub const DEPTH_LEFT: u32 = offset_of!(Context, depth_left) as u32;
    pub const INT: u32 = offset_of!(Context, int) as u32;
    pub const FLOAT: u32 = offset_of!(Context, float) as u32;
    pub const ARRAY: u32 = offset_of!(Context, array) as u32;
    pub const ASSERTS: u32 = offset_of!(Context, asserts) as u32;
    pub const UNWOUND: u32 = offset_of!(Context, unwound) as u32;
    pub const SITES: u32 = offset_of!(Context, sites) as u32;
}

/// The memory one VM lends to native code.
pub struct Memory {
    pub context: Box<Context>,
    frames: Frames,
}

/// Room for the frames of native code. It belongs to the machine and not to the program, so it
/// comes from the system directly: what a program asks about its memory does not count it.
struct Frames(NonNull<[u64]>);

// SAFETY: this is the only pointer to the memory, as in a box.
unsafe impl Send for Frames {}
// SAFETY: as above; it is written to through `&mut` only.
unsafe impl Sync for Frames {}

impl Frames {
    const LEN: usize = (MAX_DEPTH + 2) * MAX_FRAME;
    const LAYOUT: Layout = Layout::new::<[u64; Self::LEN]>();

    fn new() -> Self {
        // Zeroed memory of this size comes from the system page by page as it is touched.
        // SAFETY: the layout has a size.
        let words = unsafe { System.alloc_zeroed(Self::LAYOUT) }.cast::<u64>();
        let Some(words) = NonNull::new(words) else {
            handle_alloc_error(Self::LAYOUT);
        };
        Self(NonNull::slice_from_raw_parts(words, Self::LEN))
    }
}

impl Drop for Frames {
    fn drop(&mut self) {
        // SAFETY: `new` allocated it with this layout.
        unsafe { System.dealloc(self.0.as_ptr().cast(), Self::LAYOUT) }
    }
}

impl Deref for Frames {
    type Target = [u64];

    fn deref(&self) -> &[u64] {
        // SAFETY: `new` made so many zeroed words, which live as long as this.
        unsafe { self.0.as_ref() }
    }
}

impl DerefMut for Frames {
    fn deref_mut(&mut self) -> &mut [u64] {
        // SAFETY: as in `deref`; nobody else has a pointer.
        unsafe { self.0.as_mut() }
    }
}

impl Memory {
    pub fn new() -> Self {
        Self {
            context: Box::new(Context {
                depth_left: 0,
                int: 0,
                float: 0,
                array: [0; ARRAY_WORDS],
                asserts: 0,
                unwound: 0,
                sites: [0; MAX_DEPTH + 1],
            }),
            frames: Frames::new(),
        }
    }

    /// Write `value` at `at`. An array moves into the frame, which owns it from then on.
    pub fn put(&mut self, at: usize, value: Value) {
        match value {
            Value::Bool(b) => self.frames[at] = u64::from(b),
            Value::Int(n) => self.frames[at] = n as u64,
            Value::Float(f) => self.frames[at] = f.to_bits(),
            Value::ArrayI64(a) => self.frames[at..at + ARRAY_WORDS].copy_from_slice(&into_words(a)),
            Value::ArrayF64(a) => self.frames[at..at + ARRAY_WORDS].copy_from_slice(&into_words(a)),
            _ => {}
        }
    }

    /// Read a value of `kind` back. An array moves out of the frame.
    ///
    /// # Safety
    ///
    /// The words at `at` hold a value of this kind, and nothing else will take the same array.
    pub unsafe fn take(&self, at: usize, kind: Kind) -> Value {
        // SAFETY: passed on.
        unsafe { from_words(&self.frames[at..], kind) }
    }

    /// The result that native code left in the context.
    ///
    /// # Safety
    ///
    /// Native code has just returned a value of `kind`.
    pub unsafe fn result(&self, kind: Kind) -> Value {
        let context = &self.context;
        let words = match kind {
            Kind::Float => std::slice::from_ref(&context.float),
            Kind::Ints | Kind::Floats | Kind::FloatList => &context.array,
            _ => std::slice::from_ref(&context.int),
        };
        // SAFETY: passed on.
        unsafe { from_words(words, kind) }
    }
}

macro_rules! abi_fn {
    ($(#[$meta:meta])* fn $name:ident($($arg:ident: $ty:ty),*) $(-> $ret:ty)? $body:block) => {
        $(#[$meta])*
        #[cfg(target_arch = "x86_64")]
        unsafe extern "sysv64" fn $name($($arg: $ty),*) $(-> $ret)? $body

        $(#[$meta])*
        #[cfg(not(target_arch = "x86_64"))]
        unsafe extern "C" fn $name($($arg: $ty),*) $(-> $ret)? $body
    };
}

/// The code that saves the registers of the caller and enters a function.
#[cfg(target_arch = "x86_64")]
type Trampoline = unsafe extern "sysv64" fn(usize, *mut u64, *mut Context) -> u64;
#[cfg(not(target_arch = "x86_64"))]
type Trampoline = unsafe extern "C" fn(usize, *mut u64, *mut Context) -> u64;

/// Run the function at `entry` with its frame at the start of `memory`. True when it returned
/// and false when it gave up.
///
/// # Safety
///
/// `trampoline` and `entry` are addresses of the code that [`super::emit`] made for these jobs,
/// in buffers that are still alive, and the frame holds arguments of the kinds that `entry` was
/// compiled for.
pub unsafe fn run(trampoline: usize, entry: usize, memory: &mut Memory) -> bool {
    memory.context.unwound = 0;
    memory.context.asserts = 0;
    // SAFETY: the caller vouches for the code. It stays inside its frame, and the frames of all
    // the calls it can nest fit into `frames`.
    unsafe {
        let enter = std::mem::transmute::<usize, Trampoline>(trampoline);
        enter(entry, memory.frames.as_mut_ptr(), &raw mut *memory.context) == 0
    }
}

/// An array in a frame: the `Arc` as a raw pointer, the address of its elements, their number,
/// and whether this is known to be the only reference, so that elements can be changed in place.
pub const ARRAY_WORDS: usize = 4;
pub const DATA: u32 = 8;
pub const LEN: u32 = 16;
pub const UNIQUE: u32 = 24;

#[cfg(test)]
thread_local! {
    /// How many arrays the frames of this thread own.
    pub static OWNED: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
}

/// Tests check that native code loses no array and drops none twice.
fn count_owned(_change: i64) {
    #[cfg(test)]
    OWNED.set(OWNED.get() + _change);
}

/// What an `Arc` in a frame points to.
trait Items: Clone {
    type Item: Copy;
    fn items(&self) -> &Vec<Self::Item>;
    fn items_mut(&mut self) -> &mut Vec<Self::Item>;
}

impl Items for Vec<i64> {
    type Item = i64;
    fn items(&self) -> &Vec<i64> {
        self
    }
    fn items_mut(&mut self) -> &mut Vec<i64> {
        self
    }
}

impl Items for Floats {
    type Item = f64;
    fn items(&self) -> &Vec<f64> {
        self
    }
    fn items_mut(&mut self) -> &mut Vec<f64> {
        self
    }
}

fn into_words<A: Items>(array: Arc<A>) -> [u64; ARRAY_WORDS] {
    count_owned(1);
    let (data, len) = (array.items().as_ptr() as u64, array.items().len() as u64);
    [Arc::into_raw(array) as u64, data, len, 0]
}

/// # Safety
///
/// `words` starts with a value of `kind`. An array is moved out.
unsafe fn from_words(words: &[u64], kind: Kind) -> Value {
    count_owned(-i64::from(kind.is_array()));
    match kind {
        Kind::Null => Value::Null,
        Kind::Bool => Value::Bool(words[0] != 0),
        Kind::Int => Value::Int(words[0] as i64),
        Kind::Float => Value::Float(f64::from_bits(words[0])),
        // SAFETY: the first word came from `Arc::into_raw` in `into_words` or a helper below.
        Kind::Ints => Value::ArrayI64(unsafe { Arc::from_raw(words[0] as *const Vec<i64>) }),
        // SAFETY: as above.
        Kind::Floats | Kind::FloatList => {
            Value::ArrayF64(unsafe { Arc::from_raw(words[0] as *const Floats) })
        }
    }
}

/// Change the array at `at`, on a copy if it is shared.
///
/// # Safety
///
/// `at` points to the words of an array of type `A`.
unsafe fn change<A: Items>(at: *mut [u64; ARRAY_WORDS], f: impl FnOnce(&mut Vec<A::Item>)) {
    // SAFETY: the words are valid and own one reference, which is put back below.
    unsafe {
        let mut array = Arc::from_raw((*at)[0] as *const A);
        count_owned(-1);
        f(Arc::make_mut(&mut array).items_mut());
        *at = into_words(array);
        (*at)[UNIQUE as usize / 8] = 1;
    }
}

/// # Safety
///
/// `len` came from the program; `fill` is any value. `at` is free for an array.
unsafe fn make<A>(len: i64, fill: A::Item, at: *mut [u64; ARRAY_WORDS]) -> u64
where
    A: Items + From<Vec<A::Item>>,
{
    let mut array = Vec::new();
    let Ok(len) = usize::try_from(len) else {
        return 1;
    };
    if array.try_reserve_exact(len).is_err() {
        return 1;
    }
    array.resize(len, fill);
    // SAFETY: `at` points to free words of the frame.
    unsafe {
        *at = into_words(Arc::new(A::from(array)));
        (*at)[UNIQUE as usize / 8] = 1;
    }
    0
}

/// The functions that native code calls. All of them take and return words, follow the calling
/// convention of the emitter, and are called only with operands of the kinds they are for.
pub mod helpers {
    use super::*;

    type Words = *mut [u64; ARRAY_WORDS];

    abi_fn! {
        /// Drop the array whose first word is `array`.
        fn drop_ints(array: u64) {
            count_owned(-1);
            // SAFETY: the emitter gives up the reference that it passes.
            drop(unsafe { Arc::from_raw(array as *const Vec<i64>) });
        }
    }
    abi_fn! {
        fn drop_floats(array: u64) {
            count_owned(-1);
            // SAFETY: as above.
            drop(unsafe { Arc::from_raw(array as *const Floats) });
        }
    }
    abi_fn! {
        /// A second reference to the array at `from`, for `to`. Neither may be changed in place.
        fn share_ints(from: Words, to: Words) {
            count_owned(1);
            // SAFETY: `from` holds an array and `to` is free.
            unsafe {
                Arc::increment_strong_count((*from)[0] as *const Vec<i64>);
                (*from)[UNIQUE as usize / 8] = 0;
                *to = *from;
            }
        }
    }
    abi_fn! {
        fn share_floats(from: Words, to: Words) {
            count_owned(1);
            // SAFETY: as above.
            unsafe {
                Arc::increment_strong_count((*from)[0] as *const Floats);
                (*from)[UNIQUE as usize / 8] = 0;
                *to = *from;
            }
        }
    }
    abi_fn! {
        /// Make the array at `at` the only reference, by copying it if it is not.
        fn own_ints(at: Words) {
            // SAFETY: `at` holds an array of this kind.
            unsafe { change::<Vec<i64>>(at, |_| ()) }
        }
    }
    abi_fn! {
        fn own_floats(at: Words) {
            // SAFETY: as above.
            unsafe { change::<Floats>(at, |_| ()) }
        }
    }
    abi_fn! {
        fn push_int(at: Words, value: u64) {
            // SAFETY: as above.
            unsafe { change::<Vec<i64>>(at, |a| a.push(value as i64)) }
        }
    }
    abi_fn! {
        fn push_float(at: Words, value: u64) {
            // SAFETY: as above.
            unsafe { change::<Floats>(at, |a| a.push(f64::from_bits(value))) }
        }
    }
    abi_fn! {
        /// An array of `len` times `fill`. 1 when it cannot be made.
        fn new_ints(len: u64, fill: u64, at: Words) -> u64 {
            // SAFETY: `at` is free.
            unsafe { make::<Vec<i64>>(len as i64, fill as i64, at) }
        }
    }
    abi_fn! {
        fn new_floats(len: u64, fill: u64, at: Words) -> u64 {
            // SAFETY: `at` is free.
            unsafe { make::<Floats>(len as i64, f64::from_bits(fill), at) }
        }
    }
    abi_fn! {
        fn float_rem(a: u64, b: u64) -> u64 {
            (f64::from_bits(a) % f64::from_bits(b)).to_bits()
        }
    }
    abi_fn! {
        fn float_to_int(a: u64) -> u64 {
            f64::from_bits(a) as i64 as u64
        }
    }
    abi_fn! {
        fn round(value: u64, places: u64) -> u64 {
            crate::traits::round(f64::from_bits(value), places as i64).to_bits()
        }
    }
    abi_fn! {
        /// Call the host's math function at `f`.
        fn math_one(f: u64, a: u64) -> u64 {
            // SAFETY: the emitter passes a `fn(f64) -> f64` of the host environment.
            let f = unsafe { std::mem::transmute::<usize, fn(f64) -> f64>(f as usize) };
            f(f64::from_bits(a)).to_bits()
        }
    }
    abi_fn! {
        fn math_two(f: u64, a: u64, b: u64) -> u64 {
            // SAFETY: the emitter passes a `fn(f64, f64) -> f64` of the host environment.
            let f = unsafe { std::mem::transmute::<usize, fn(f64, f64) -> f64>(f as usize) };
            f(f64::from_bits(a), f64::from_bits(b)).to_bits()
        }
    }

    /// Names for the functions above, as the emitter asks for them.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Helper {
        Drop(Kind),
        Share(Kind),
        Own(Kind),
        Push(Kind),
        New(Kind),
        FloatRem,
        FloatToInt,
        Round,
        MathOne,
        MathTwo,
    }

    impl Helper {
        pub fn address(self) -> usize {
            let floats = Kind::has_floats;
            match self {
                Helper::Drop(k) if floats(k) => drop_floats as *const () as usize,
                Helper::Drop(_) => drop_ints as *const () as usize,
                Helper::Share(k) if floats(k) => share_floats as *const () as usize,
                Helper::Share(_) => share_ints as *const () as usize,
                Helper::Own(k) if floats(k) => own_floats as *const () as usize,
                Helper::Own(_) => own_ints as *const () as usize,
                Helper::Push(k) if floats(k) => push_float as *const () as usize,
                Helper::Push(_) => push_int as *const () as usize,
                Helper::New(k) if floats(k) => new_floats as *const () as usize,
                Helper::New(_) => new_ints as *const () as usize,
                Helper::FloatRem => float_rem as *const () as usize,
                Helper::FloatToInt => float_to_int as *const () as usize,
                Helper::Round => round as *const () as usize,
                Helper::MathOne => math_one as *const () as usize,
                Helper::MathTwo => math_two as *const () as usize,
            }
        }
    }
}
