//! `std.sys.ffi`: functions of C libraries.
//!
//! A library is opened by the loader of the system. A function is called through one of a few
//! types that put every argument where the calling convention looks for it, so no code has to be
//! generated for a signature. That works because an integer or an address always takes a whole
//! integer register, a floating point number a whole floating point register, and what is left a
//! slot of eight bytes on the stack.
//!
//! C can call back: a parameter that is a function gets the address of one of `CALLBACKS` functions
//! that hand their arguments to the program. The program runs one thing at a time, so the C function
//! then runs on a thread of its own, and the program answers the calls until it returns.
//!
//! Elsewhere than on x86-64 and ARM64 a call is an error, and most of this is not used.

#![cfg_attr(
    not(any(target_arch = "x86_64", all(not(windows), target_arch = "aarch64"))),
    allow(dead_code)
)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use super_runtime::{HostEnv, Value};

use super::mem::{address, answer, text_at};
use super::{arg_int, arg_str, cb, waits};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn next_id() -> i64 {
    static NEXT: AtomicI64 = AtomicI64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// The loader of the system. An empty name is the program itself, with the libraries in it.
#[cfg(unix)]
mod loader {
    use std::ffi::{CStr, CString};

    fn why() -> String {
        // SAFETY: `dlerror` answers null or a text that is valid until the next call on this thread.
        let text = unsafe { libc::dlerror() };
        if text.is_null() {
            return "the system gives no reason".into();
        }
        // SAFETY: not null, see above.
        unsafe { CStr::from_ptr(text) }
            .to_string_lossy()
            .into_owned()
    }

    pub(super) fn open(name: &str) -> Result<usize, String> {
        let c_name = CString::new(name).map_err(|_| "the name has a NUL in it".to_owned())?;
        let at = if name.is_empty() {
            std::ptr::null()
        } else {
            c_name.as_ptr()
        };
        // SAFETY: `at` is null or a C string that lives until the end of this function. A library
        // may run code when it is loaded; asking for it is the decision of the program.
        let lib = unsafe { libc::dlopen(at, libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if lib.is_null() {
            return Err(why());
        }
        Ok(lib.expose_provenance())
    }

    pub(super) fn symbol(lib: usize, name: &str) -> Result<usize, String> {
        let name = CString::new(name).map_err(|_| "the name has a NUL in it".to_owned())?;
        // SAFETY: `lib` came from `open` and is not closed; `name` is a C string.
        let at = unsafe { libc::dlsym(std::ptr::with_exposed_provenance_mut(lib), name.as_ptr()) };
        if at.is_null() {
            return Err(why());
        }
        Ok(at.expose_provenance())
    }

    pub(super) fn close(lib: usize) {
        // SAFETY: `lib` came from `open`, and its owner gives it up here.
        unsafe { libc::dlclose(std::ptr::with_exposed_provenance_mut(lib)) };
    }
}

#[cfg(windows)]
mod loader {
    use std::ffi::c_void;
    use std::io::Error;

    unsafe extern "system" {
        fn LoadLibraryW(name: *const u16) -> *mut c_void;
        fn GetModuleHandleExW(flags: u32, name: *const u16, module: *mut *mut c_void) -> i32;
        fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
        fn FreeLibrary(module: *mut c_void) -> i32;
    }

    pub(super) fn open(name: &str) -> Result<usize, String> {
        if name.contains('\0') {
            return Err("the name has a NUL in it".into());
        }
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let mut lib = std::ptr::null_mut();
        // SAFETY: `wide` ends with 0 and `lib` is a place for one handle. A library may run code
        // when it is loaded; asking for it is the decision of the program.
        unsafe {
            if name.is_empty() {
                GetModuleHandleExW(0, std::ptr::null(), &raw mut lib);
            } else {
                lib = LoadLibraryW(wide.as_ptr());
            }
        }
        if lib.is_null() {
            return Err(Error::last_os_error().to_string());
        }
        Ok(lib.expose_provenance())
    }

    pub(super) fn symbol(lib: usize, name: &str) -> Result<usize, String> {
        if name.contains('\0') {
            return Err("the name has a NUL in it".into());
        }
        let name = format!("{name}\0");
        // SAFETY: `lib` came from `open` and is not closed; `name` ends with 0.
        let at =
            unsafe { GetProcAddress(std::ptr::with_exposed_provenance_mut(lib), name.as_ptr()) };
        if at.is_null() {
            return Err(Error::last_os_error().to_string());
        }
        Ok(at.expose_provenance())
    }

    pub(super) fn close(lib: usize) {
        // SAFETY: `lib` came from `open`, and its owner gives it up here.
        unsafe { FreeLibrary(std::ptr::with_exposed_provenance_mut(lib)) };
    }
}

#[cfg(not(any(unix, windows)))]
mod loader {
    const NONE: &str = "this system has no shared libraries";

    pub(super) fn open(_: &str) -> Result<usize, String> {
        Err(NONE.into())
    }

    pub(super) fn symbol(_: usize, _: &str) -> Result<usize, String> {
        Err(NONE.into())
    }

    pub(super) fn close(_: usize) {}
}

fn libraries() -> &'static Mutex<HashMap<i64, usize>> {
    static OPEN: OnceLock<Mutex<HashMap<i64, usize>>> = OnceLock::new();
    OPEN.get_or_init(Default::default)
}

fn open(name: &str) -> Result<Value, String> {
    let lib = loader::open(name).map_err(|why| format!("ffi: cannot open {name:?}: {why}"))?;
    let id = next_id();
    lock(libraries()).insert(id, lib);
    Ok(Value::Int(id))
}

fn symbol(id: i64, name: &str) -> Result<Value, String> {
    let open = lock(libraries());
    let lib = open.get(&id).ok_or("ffi: the library is closed")?;
    let at =
        loader::symbol(*lib, name).map_err(|why| format!("ffi: there is no `{name}`: {why}"))?;
    Ok(Value::Int(at as i64))
}

/// What a parameter or a result is, as the letters that `std.sys.ffi` makes of a declaration.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    None,
    Bool,
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    /// Also `u64` and addresses.
    I64,
    F32,
    F64,
    /// The address of a text that ends with 0, which must be there.
    Text,
    /// The same or nothing.
    MaybeText,
    /// The address of a function that hands its arguments to the program.
    Callback,
}

impl Kind {
    fn of(letter: char) -> Result<Self, String> {
        Ok(match letter {
            'v' => Self::None,
            '?' => Self::Bool,
            'b' => Self::I8,
            'B' => Self::U8,
            'h' => Self::I16,
            'H' => Self::U16,
            'i' => Self::I32,
            'I' => Self::U32,
            'l' => Self::I64,
            'f' => Self::F32,
            'd' => Self::F64,
            's' => Self::Text,
            'z' => Self::MaybeText,
            'c' => Self::Callback,
            other => return Err(format!("ffi: `{other}` is no kind of value")),
        })
    }

    fn all(letters: &str) -> Result<Vec<Self>, String> {
        letters.chars().map(Self::of).collect()
    }

    fn one(letters: &str) -> Result<Self, String> {
        letters.chars().next().map_or(Ok(Self::None), Self::of)
    }

    fn is_float(self) -> bool {
        matches!(self, Self::F32 | Self::F64)
    }

    /// Less than eight bytes. Apple puts such arguments on the stack without a gap.
    #[cfg(unix)]
    fn is_small(self) -> bool {
        !matches!(
            self,
            Self::I64 | Self::F64 | Self::Text | Self::MaybeText | Self::Callback | Self::None
        )
    }

    /// The register that a value of this kind goes into, as its bits. `texts` keeps the memory of
    /// texts until the call is over.
    fn to_bits(self, value: &Value, texts: &mut Vec<Vec<u8>>) -> Result<u64, String> {
        let value = match value {
            Value::Optional(Some(inner)) => inner,
            other => other,
        };
        let n = value.as_int();
        Ok(match self {
            Self::None => return Err("ffi: a parameter needs a type".into()),
            Self::Bool => value.as_bool().into(),
            Self::I8 => i64::from(n as i8) as u64,
            Self::U8 => u64::from(n as u8),
            Self::I16 => i64::from(n as i16) as u64,
            Self::U16 => u64::from(n as u16),
            Self::I32 => i64::from(n as i32) as u64,
            Self::U32 => u64::from(n as u32),
            Self::I64 | Self::Callback => n as u64,
            Self::F32 => u64::from((value.as_float() as f32).to_bits()),
            Self::F64 => value.as_float().to_bits(),
            Self::Text | Self::MaybeText => match value {
                Value::Null | Value::Optional(None) if self == Self::MaybeText => 0,
                Value::Str(text) => {
                    let mut bytes = text.as_bytes().to_vec();
                    if bytes.contains(&0) {
                        return Err("ffi: C would cut a text with a NUL in it".into());
                    }
                    bytes.push(0);
                    let at = bytes.as_ptr().expose_provenance() as u64;
                    texts.push(bytes);
                    at
                }
                _ => return Err("ffi: this parameter is a text".into()),
            },
        })
    }

    /// The value that C left in a register. The bits above a smaller number are not defined.
    fn read_bits(self, bits: u64) -> Result<Value, String> {
        Ok(match self {
            Self::None => Value::Null,
            Self::Bool => Value::Bool(bits as u8 != 0),
            Self::I8 => Value::Int((bits as i8).into()),
            Self::U8 => Value::Int((bits as u8).into()),
            Self::I16 => Value::Int((bits as i16).into()),
            Self::U16 => Value::Int((bits as u16).into()),
            Self::I32 => Value::Int((bits as i32).into()),
            Self::U32 => Value::Int((bits as u32).into()),
            Self::I64 | Self::Callback => Value::Int(bits as i64),
            Self::F32 => Value::Float(f32::from_bits(bits as u32).into()),
            Self::F64 => Value::Float(f64::from_bits(bits)),
            Self::Text if bits == 0 => return Err("ffi: C answered no text".into()),
            Self::MaybeText if bits == 0 => Value::Optional(None),
            Self::Text | Self::MaybeText => {
                // SAFETY: the declaration says that this is the address of a C string.
                let bytes = unsafe { text_at(bits as usize, usize::MAX) };
                let text = Value::from(String::from_utf8_lossy(&bytes).into_owned());
                match self {
                    Self::MaybeText => Value::Optional(Some(Box::new(text))),
                    _ => text,
                }
            }
        })
    }
}

/// Arguments after those in registers.
const ON_STACK: usize = 16;

/// Functions that C can call at the same time.
const CALLBACKS: usize = 64;

/// The calling convention of Linux, macOS and the BSDs: integers and floating point numbers are
/// counted apart, each in registers of their own.
#[cfg(all(not(windows), any(target_arch = "x86_64", target_arch = "aarch64")))]
mod convention {
    use super::{CALLBACKS, Kind, ON_STACK};

    /// Arguments where a function looks for them.
    pub(super) struct Arguments {
        ints: [i64; INTS],
        floats: [f64; 8],
        stack: [i64; ON_STACK],
    }

    impl Arguments {
        pub(super) fn place(slots: &[(Kind, u64)]) -> Result<Self, String> {
            let mut out = Self {
                ints: [0; INTS],
                floats: [0.0; 8],
                stack: [0; ON_STACK],
            };
            let (mut ints, mut floats, mut stack) = (0, 0, 0);
            for &(kind, bits) in slots {
                if kind.is_float() && floats < out.floats.len() {
                    out.floats[floats] = f64::from_bits(bits);
                    floats += 1;
                } else if !kind.is_float() && ints < INTS {
                    out.ints[ints] = bits as i64;
                    ints += 1;
                } else if stack == ON_STACK {
                    return Err("ffi: too many arguments".into());
                } else if cfg!(target_vendor = "apple") && kind.is_small() {
                    let why =
                        "ffi: here, an argument that is not in a register has to be 64 bits wide";
                    return Err(why.into());
                } else {
                    out.stack[stack] = bits as i64;
                    stack += 1;
                }
            }
            Ok(out)
        }
    }

    /// Where the parameters of a callback are, which all have to be in registers.
    pub(super) fn callback_fits(params: &[Kind]) -> Result<(), String> {
        let floats = params.iter().filter(|kind| kind.is_float()).count();
        if floats > 8 || params.len() - floats > INTS {
            return Err("ffi: a callback has too many parameters".into());
        }
        Ok(())
    }

    /// Picks the arguments of a callback out of the registers.
    fn arguments(params: &[Kind], ints: &[i64], floats: &[f64]) -> Vec<u64> {
        let (mut ints, mut floats) = (ints.iter(), floats.iter());
        params
            .iter()
            .map(|kind| {
                if kind.is_float() {
                    floats.next().map_or(0, |f| f.to_bits())
                } else {
                    ints.next().map_or(0, |n| *n as u64)
                }
            })
            .collect()
    }

    macro_rules! registers {
        ($count:literal: $($int:ident $i:literal),*) => {
            const INTS: usize = $count;

            type Function<R> = unsafe extern "C" fn(
                $(registers!(@type $int),)*
                f64, f64, f64, f64, f64, f64, f64, f64,
                i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64,
            ) -> R;

            impl Arguments {
                /// # Safety
                /// `at` must be a C function that takes these arguments and leaves its result in
                /// the register of an `R`.
                pub(super) unsafe fn call<R>(&self, at: usize) -> R {
                    let Self { ints: n, floats: f, stack: s } = self;
                    let at: *const () = std::ptr::with_exposed_provenance(at);
                    // SAFETY: a function does not look at registers and stack slots of arguments
                    // that it does not have, and the caller cleans the stack, so having more of
                    // them changes nothing. The rest is what the caller vouches for.
                    unsafe {
                        std::mem::transmute::<*const (), Function<R>>(at)(
                            $(n[$i],)*
                            f[0], f[1], f[2], f[3], f[4], f[5], f[6], f[7],
                            s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
                            s[8], s[9], s[10], s[11], s[12], s[13], s[14], s[15],
                        )
                    }
                }
            }

            extern "C" fn answers_int<const N: usize>(
                $($int: i64,)*
                f0: f64, f1: f64, f2: f64, f3: f64, f4: f64, f5: f64, f6: f64, f7: f64,
            ) -> i64 {
                super::called(N, |params| {
                    arguments(params, &[$($int),*], &[f0, f1, f2, f3, f4, f5, f6, f7])
                }) as i64
            }

            extern "C" fn answers_float<const N: usize>(
                $($int: i64,)*
                f0: f64, f1: f64, f2: f64, f3: f64, f4: f64, f5: f64, f6: f64, f7: f64,
            ) -> f64 {
                f64::from_bits(super::called(N, |params| {
                    arguments(params, &[$($int),*], &[f0, f1, f2, f3, f4, f5, f6, f7])
                }))
            }
        };
        (@type $int:ident) => { i64 };
    }

    #[cfg(target_arch = "x86_64")]
    registers!(6: n0 0, n1 1, n2 2, n3 3, n4 4, n5 5);
    #[cfg(target_arch = "aarch64")]
    registers!(8: n0 0, n1 1, n2 2, n3 3, n4 4, n5 5, n6 6, n7 7);

    super::callback_table!();
}

/// The calling convention of Windows: the first four arguments are in registers, each in the
/// integer or the floating point register of its place.
#[cfg(all(windows, target_arch = "x86_64"))]
mod convention {
    use super::{CALLBACKS, Kind, ON_STACK};

    pub(super) struct Arguments {
        first: [(bool, u64); 4],
        stack: [i64; ON_STACK],
    }

    impl Arguments {
        pub(super) fn place(slots: &[(Kind, u64)]) -> Result<Self, String> {
            let mut out = Self {
                first: [(false, 0); 4],
                stack: [0; ON_STACK],
            };
            for (i, &(kind, bits)) in slots.iter().enumerate() {
                if let Some(first) = out.first.get_mut(i) {
                    *first = (kind.is_float(), bits);
                } else {
                    let slot = out.stack.get_mut(i - 4);
                    *slot.ok_or("ffi: too many arguments")? = bits as i64;
                }
            }
            Ok(out)
        }

        /// # Safety
        /// `at` must be a C function that takes these arguments and leaves its result in the
        /// register of an `R`.
        pub(super) unsafe fn call<R>(&self, at: usize) -> R {
            let mask = (0..4).fold(0, |mask, i| mask | usize::from(self.first[i].0) << i);
            let n = |i: usize| self.first[i].1 as i64;
            let f = |i: usize| f64::from_bits(self.first[i].1);
            // SAFETY: `mask` says which of the four are floating point numbers, and the rest is
            // what the caller vouches for.
            unsafe {
                match mask {
                    0 => self.go(at, n(0), n(1), n(2), n(3)),
                    1 => self.go(at, f(0), n(1), n(2), n(3)),
                    2 => self.go(at, n(0), f(1), n(2), n(3)),
                    3 => self.go(at, f(0), f(1), n(2), n(3)),
                    4 => self.go(at, n(0), n(1), f(2), n(3)),
                    5 => self.go(at, f(0), n(1), f(2), n(3)),
                    6 => self.go(at, n(0), f(1), f(2), n(3)),
                    7 => self.go(at, f(0), f(1), f(2), n(3)),
                    8 => self.go(at, n(0), n(1), n(2), f(3)),
                    9 => self.go(at, f(0), n(1), n(2), f(3)),
                    10 => self.go(at, n(0), f(1), n(2), f(3)),
                    11 => self.go(at, f(0), f(1), n(2), f(3)),
                    12 => self.go(at, n(0), n(1), f(2), f(3)),
                    13 => self.go(at, f(0), n(1), f(2), f(3)),
                    14 => self.go(at, n(0), f(1), f(2), f(3)),
                    _ => self.go(at, f(0), f(1), f(2), f(3)),
                }
            }
        }

        /// # Safety
        /// As for `call`; `A` to `D` are `i64` or `f64`, as the function declares them.
        unsafe fn go<A, B, C, D, R>(&self, at: usize, a: A, b: B, c: C, d: D) -> R {
            type Function<A, B, C, D, R> = unsafe extern "C" fn(
                A,
                B,
                C,
                D,
                i64,
                i64,
                i64,
                i64,
                i64,
                i64,
                i64,
                i64,
                i64,
                i64,
                i64,
                i64,
                i64,
                i64,
                i64,
                i64,
            ) -> R;
            let at: *const () = std::ptr::with_exposed_provenance(at);
            let s = &self.stack;
            // SAFETY: a function does not look at stack slots of arguments that it does not have,
            // and the caller cleans the stack. The rest is what the caller vouches for.
            unsafe {
                std::mem::transmute::<*const (), Function<A, B, C, D, R>>(at)(
                    a, b, c, d, s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7], s[8], s[9], s[10],
                    s[11], s[12], s[13], s[14], s[15],
                )
            }
        }
    }

    /// A callback finds its arguments by their place, and only a function that is made for its
    /// types could tell which registers to read.
    pub(super) fn callback_fits(params: &[Kind]) -> Result<(), String> {
        if params.len() > 8 {
            return Err("ffi: a callback has too many parameters".into());
        }
        if params.iter().any(|kind| kind.is_float()) {
            return Err("ffi: on Windows a callback cannot take f32 or f64".into());
        }
        Ok(())
    }

    fn arguments(params: &[Kind], ints: [i64; 8]) -> Vec<u64> {
        ints.iter().take(params.len()).map(|n| *n as u64).collect()
    }

    extern "C" fn answers_int<const N: usize>(
        n0: i64,
        n1: i64,
        n2: i64,
        n3: i64,
        n4: i64,
        n5: i64,
        n6: i64,
        n7: i64,
    ) -> i64 {
        super::called(N, |params| {
            arguments(params, [n0, n1, n2, n3, n4, n5, n6, n7])
        }) as i64
    }

    extern "C" fn answers_float<const N: usize>(
        n0: i64,
        n1: i64,
        n2: i64,
        n3: i64,
        n4: i64,
        n5: i64,
        n6: i64,
        n7: i64,
    ) -> f64 {
        f64::from_bits(super::called(N, |params| {
            arguments(params, [n0, n1, n2, n3, n4, n5, n6, n7])
        }))
    }

    super::callback_table!();
}

#[cfg(not(any(
    all(not(windows), any(target_arch = "x86_64", target_arch = "aarch64")),
    all(windows, target_arch = "x86_64")
)))]
mod convention {
    use super::Kind;

    const NONE: &str =
        "ffi: C functions can be called on x86-64 and, but for Windows, on 64-bit ARM";

    pub(super) struct Arguments;

    impl Arguments {
        pub(super) fn place(_: &[(Kind, u64)]) -> Result<Self, String> {
            Err(NONE.into())
        }

        /// # Safety
        /// There is no way to get here, because `place` always fails.
        pub(super) unsafe fn call<R>(&self, _: usize) -> R {
            unreachable!("{NONE}")
        }
    }

    pub(super) fn callback_fits(_: &[Kind]) -> Result<(), String> {
        Err(NONE.into())
    }

    pub(super) fn callback(_: usize, _: bool) -> usize {
        0
    }
}

/// The address of callback `n`, which has to be a function of its own for every `n`.
#[cfg(any(target_arch = "x86_64", all(not(windows), target_arch = "aarch64")))]
macro_rules! callback_table {
    () => {
        pub(super) fn callback(n: usize, float: bool) -> usize {
            macro_rules! rows {
                ($name:ident) => {
                    rows!($name 0 8 16 24 32 40 48 56)
                };
                ($name:ident $row:literal) => {
                    [
                        $name::<{ $row }> as *const (),
                        $name::<{ $row + 1 }> as *const (),
                        $name::<{ $row + 2 }> as *const (),
                        $name::<{ $row + 3 }> as *const (),
                        $name::<{ $row + 4 }> as *const (),
                        $name::<{ $row + 5 }> as *const (),
                        $name::<{ $row + 6 }> as *const (),
                        $name::<{ $row + 7 }> as *const (),
                    ]
                };
                ($name:ident $row:literal $more:literal $rest:tt $rest2:tt $rest3:tt $rest4:tt $rest5:tt $rest6:tt) => {
                    [
                        rows!($name $row),
                        rows!($name $more),
                        rows!($name $rest),
                        rows!($name $rest2),
                        rows!($name $rest3),
                        rows!($name $rest4),
                        rows!($name $rest5),
                        rows!($name $rest6),
                    ]
                };
            }
            let ints: [[*const (); 8]; CALLBACKS / 8] = rows!(answers_int);
            let floats: [[*const (); 8]; CALLBACKS / 8] = rows!(answers_float);
            let table = if float { floats } else { ints };
            table[n / 8][n % 8].expose_provenance()
        }
    };
}
#[cfg(any(target_arch = "x86_64", all(not(windows), target_arch = "aarch64")))]
use callback_table;

thread_local! {
    /// `errno`, or `GetLastError` on Windows, right after the last call.
    static LAST_ERROR: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };
}

/// # Safety
/// `at` must be a C function that takes `args` and answers a `kind`.
unsafe fn call(at: usize, args: &convention::Arguments, kind: Kind) -> (u64, i32) {
    // SAFETY: the same promise. A floating point result has a register of its own, whose lower half
    // is an `f32`. Without a result, the integer register holds something that nobody reads.
    let bits = unsafe {
        if kind.is_float() {
            args.call::<f64>(at).to_bits()
        } else {
            args.call::<i64>(at) as u64
        }
    };
    let error = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
    (bits, error)
}

fn items(list: Option<&Value>) -> Vec<Value> {
    match list {
        Some(Value::Array(a)) => a.to_vec(),
        Some(Value::ArrayI64(a)) => a.iter().map(|n| Value::Int(*n)).collect(),
        Some(Value::ArrayF64(a)) => a.iter().map(|f| Value::Float(*f)).collect(),
        _ => Vec::new(),
    }
}

/// A call that is ready to be made. `texts` is what some of its arguments point to.
struct Ready {
    at: usize,
    args: convention::Arguments,
    texts: Vec<Vec<u8>>,
    result: Kind,
}

impl Ready {
    /// From the address, the letters of the parameters, the letter of the result and the values.
    fn new(args: &[Value], callbacks: &[usize]) -> Result<Self, String> {
        let at = address(args, 0, 1)?;
        let (params, result) = (Kind::all(&arg_str(args, 1))?, Kind::one(&arg_str(args, 2))?);
        let values = items(args.get(3));
        if params.len() != values.len() {
            return Err(format!(
                "ffi: {} arguments for a function that takes {}",
                values.len(),
                params.len()
            ));
        }
        let (mut texts, mut callbacks) = (Vec::new(), callbacks.iter());
        let mut slots = Vec::with_capacity(params.len());
        for (kind, value) in params.into_iter().zip(&values) {
            let bits = if kind == Kind::Callback {
                *callbacks.next().ok_or("ffi: a callback is missing")? as u64
            } else {
                kind.to_bits(value, &mut texts)?
            };
            slots.push((kind, bits));
        }
        let args = convention::Arguments::place(&slots)?;
        Ok(Self {
            at,
            args,
            texts,
            result,
        })
    }

    fn run(self) -> (Result<Value, String>, i32) {
        // SAFETY: the program declared the function; that is the contract of `std.sys.ffi`.
        let (bits, error) = unsafe { call(self.at, &self.args, self.result) };
        // A result may point into an argument, so the texts have to be there until it is read.
        let value = self.result.read_bits(bits);
        drop(self.texts);
        (value, error)
    }
}

fn call_now(args: &[Value]) -> Result<Value, String> {
    let (value, error) = Ready::new(args, &[])?.run();
    LAST_ERROR.set(error);
    value
}

/// What happens while a C function with callbacks runs.
enum Event {
    /// C called callback `which` of the call, and waits for the bits of its answer.
    Called {
        which: usize,
        args: Result<Vec<Value>, String>,
        answer: Sender<u64>,
    },
    Done(Result<Value, String>, i32),
}

/// A callback that C may call.
struct Listening {
    which: usize,
    params: Vec<Kind>,
    result: Kind,
    to: Sender<Event>,
}

static LISTENING: [Mutex<Option<Listening>>; CALLBACKS] = [const { Mutex::new(None) }; CALLBACKS];

/// C called callback `n`. It may do so on any thread. After its call is over nobody is there to
/// answer, and it gets 0.
fn called(n: usize, arguments: impl FnOnce(&[Kind]) -> Vec<u64>) -> u64 {
    let (answer, wait) = channel();
    {
        let listening = lock(&LISTENING[n]);
        let Some(callback) = listening.as_ref() else {
            return 0;
        };
        let bits = arguments(&callback.params);
        let args = callback.params.iter().zip(bits);
        let args = args.map(|(kind, bits)| kind.read_bits(bits)).collect();
        let event = Event::Called {
            which: callback.which,
            args,
            answer,
        };
        if callback.to.send(event).is_err() {
            return 0;
        }
    }
    wait.recv().unwrap_or(0)
}

/// The places in `LISTENING` that a call uses. They are free again when it is over.
struct Taken(Vec<usize>);

impl Taken {
    fn take(&mut self, callback: Listening) -> Result<usize, String> {
        for (n, place) in LISTENING.iter().enumerate() {
            let mut place = lock(place);
            if place.is_none() {
                let at = convention::callback(n, callback.result.is_float());
                *place = Some(callback);
                self.0.push(n);
                return Ok(at);
            }
        }
        Err(format!("ffi: more than {CALLBACKS} callbacks at a time"))
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        for n in &self.0 {
            *lock(&LISTENING[*n]) = None;
        }
    }
}

/// A C function with callbacks that runs on its own thread.
struct Running {
    events: Receiver<Event>,
    results: Vec<Kind>,
    /// The callback that waits for its answer.
    asked: Option<(usize, Sender<u64>)>,
}

fn running() -> &'static Mutex<HashMap<i64, Running>> {
    static RUNNING: OnceLock<Mutex<HashMap<i64, Running>>> = OnceLock::new();
    RUNNING.get_or_init(Default::default)
}

/// Starts a function with callbacks. After the values come the declarations of the callbacks, two
/// texts of letters for each: its parameters and its result.
fn start(args: &[Value]) -> Result<Value, String> {
    let (to, events) = channel();
    let declared = items(args.get(4));
    let (mut taken, mut at, mut results) = (Taken(Vec::new()), Vec::new(), Vec::new());
    for (which, pair) in declared.chunks(2).enumerate() {
        let [params, result] = pair else {
            return Err("ffi: a callback needs its parameters and its result".into());
        };
        let (params, result) = (Kind::all(&params.to_text())?, Kind::one(&result.to_text())?);
        convention::callback_fits(&params)?;
        if matches!(result, Kind::Text | Kind::MaybeText | Kind::Callback) {
            return Err("ffi: a callback cannot answer a text, which nobody would own".into());
        }
        results.push(result);
        at.push(taken.take(Listening {
            which,
            params,
            result,
            to: to.clone(),
        })?);
    }
    let ready = Ready::new(args, &at)?;
    std::thread::Builder::new()
        .name("ffi".into())
        .stack_size(8 << 20)
        .spawn(move || {
            let (value, error) = ready.run();
            drop(taken);
            // When nobody listens any more, nobody wants to know.
            _ = to.send(Event::Done(value, error));
        })
        .map_err(|why| format!("ffi: {why}"))?;
    let id = next_id();
    let call = Running {
        events,
        results,
        asked: None,
    };
    lock(running()).insert(id, call);
    Ok(Value::Int(id))
}

const NOT_RUNNING: &str = "ffi: this call is over";

/// Waits until C calls back or returns: a list of the callback and its arguments, or of the result
/// alone.
fn next(id: i64) -> Result<Value, String> {
    let mut call = lock(running()).remove(&id).ok_or(NOT_RUNNING)?;
    match call.events.recv() {
        Ok(Event::Called {
            which,
            args,
            answer,
        }) => {
            call.asked = Some((which, answer));
            lock(running()).insert(id, call);
            let args = Value::Array(args?.into());
            Ok(Value::Array(vec![Value::Int(which as i64), args].into()))
        }
        Ok(Event::Done(value, error)) => {
            LAST_ERROR.set(error);
            Ok(Value::Array(vec![value?].into()))
        }
        Err(_) => Err(NOT_RUNNING.into()),
    }
}

fn reply(id: i64, value: &Value) -> Result<Value, String> {
    let mut running = lock(running());
    let call = running.get_mut(&id).ok_or(NOT_RUNNING)?;
    let (which, answer) = call.asked.take().ok_or("ffi: C waits for no answer")?;
    let bits = match call.results[which] {
        Kind::None => 0,
        kind => kind.to_bits(value, &mut Vec::new())?,
    };
    _ = answer.send(bits);
    Ok(Value::Bool(true))
}

/// Lets C run to its end when the program gave up on the call: its callbacks answer 0. What the
/// arguments point to must not go away before that.
fn finish(id: i64) -> bool {
    let Some(call) = lock(running()).remove(&id) else {
        return false;
    };
    drop(call.asked);
    while let Ok(event) = call.events.recv() {
        if matches!(event, Event::Done(..)) {
            break;
        }
    }
    true
}

pub(super) fn register(env: &mut HostEnv) {
    env.register_fn("sys_ffi_open", cb(|a| answer(open(&arg_str(a, 0)))));
    env.register_fn(
        "sys_ffi_symbol",
        cb(|a| answer(symbol(arg_int(a, 0), &arg_str(a, 1)))),
    );
    env.register_fn(
        "sys_ffi_close",
        cb(|a| {
            let lib = lock(libraries()).remove(&arg_int(a, 0));
            Value::Bool(lib.map(loader::close).is_some())
        }),
    );
    // What C waits for may be another task of this program.
    env.register_fn("sys_ffi_call", waits(|a| answer(call_now(a))));
    env.register_fn("sys_ffi_error", cb(|_| Value::Int(LAST_ERROR.get().into())));
    env.register_fn("sys_ffi_start", cb(|a| answer(start(a))));
    env.register_fn("sys_ffi_next", waits(|a| answer(next(arg_int(a, 0)))));
    env.register_fn(
        "sys_ffi_reply",
        cb(|a| answer(reply(arg_int(a, 0), a.get(1).unwrap_or(&Value::Null)))),
    );
    env.register_fn(
        "sys_ffi_finish",
        waits(|a| Value::Bool(finish(arg_int(a, 0)))),
    );
}
