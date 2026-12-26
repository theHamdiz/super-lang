//! The C functions as an embedding program uses them.

use std::ffi::{CStr, CString, c_void};

use super_ffi::SuperEngine;
use super_ffi::c_api::*;

struct Host {
    engine: *mut SuperEngine,
    _dir: tempfile::TempDir,
}

type Callback = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void);

fn c(text: &str) -> CString {
    CString::new(text).unwrap()
}

impl Host {
    fn new(source: &str, functions: &[(&str, Callback, &str)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.sr");
        std::fs::write(&path, source).unwrap();
        let engine = super_engine_new();
        let host = Self { engine, _dir: dir };
        for (name, f, sig) in functions {
            let (name, sig) = (c(name), c(sig));
            let data = engine.cast();
            let bound = super_bind_fn(
                engine,
                c"".as_ptr(),
                name.as_ptr(),
                Some(*f),
                data,
                sig.as_ptr(),
            );
            assert_eq!(bound, 0, "{}", host.error());
        }
        let path = c(path.to_str().unwrap());
        let loaded = super_load_file(engine, path.as_ptr());
        assert_eq!(loaded, 0, "{}", host.error());
        host
    }

    fn error(&self) -> String {
        let text = super_last_error(self.engine);
        assert!(!text.is_null(), "a failure without a message");
        // SAFETY: a text of the engine, which is alive.
        unsafe { CStr::from_ptr(text) }
            .to_string_lossy()
            .into_owned()
    }

    fn call<R: Default>(&self, name: &str) -> Result<R, String> {
        call(self.engine, name).ok_or_else(|| self.error())
    }
}

fn call<R: Default>(engine: *mut SuperEngine, name: &str) -> Option<R> {
    let mut out = R::default();
    let name = c(name);
    let to = (&raw mut out).cast();
    let code = super_call(
        engine,
        c"".as_ptr(),
        name.as_ptr(),
        std::ptr::null_mut(),
        to,
    );
    (code == 0).then_some(out)
}

impl Drop for Host {
    fn drop(&mut self) {
        super_engine_free(self.engine);
    }
}

/// Calls `inner` of the program that is calling it; -1 when that fails.
unsafe extern "C" fn call_back(data: *mut c_void, _: *mut c_void, ret: *mut c_void) {
    let result = call::<i64>(data.cast(), "inner").unwrap_or(-1);
    // SAFETY: the signature says `i64`.
    unsafe { ret.cast::<i64>().write(result) };
}

#[test]
fn a_host_function_can_call_the_program_that_called_it() {
    let source = "state n = 0\n\
        +inner() : i64 { n += 1\n  for 0..3 { if it == 1 { return n * 10 } }\n  0 }\n\
        +outer() : i64 { sum = 0\n  for [1, 2, 3] { sum += host.back() + it }\n  sum }\n";
    let host = Host::new(source, &[("back", call_back, "->i64")]);
    assert_eq!(host.call::<i64>("outer"), Ok(66));
    assert_eq!(host.call::<i64>("outer"), Ok(156));
}

#[test]
fn the_program_goes_on_when_a_call_from_within_fails() {
    let source = "state n = 0\n\
        +inner() : i64 { n += 1\n  xs = [n]\n  for xs { ensure n % 2 == 0 else { panic \"odd\" } }\n  n }\n\
        +outer() : i64 { sum = 0\n  for [100, 200] { sum += host.back() + it }\n  sum }\n";
    let host = Host::new(source, &[("back", call_back, "->i64")]);
    // -1 for the call that fails, 2 for the other one.
    assert_eq!(host.call::<i64>("outer"), Ok(301));
    assert_eq!(host.call::<i64>("outer"), Ok(303));
}

unsafe extern "C" fn half(_: *mut c_void, args: *mut c_void, ret: *mut c_void) {
    // SAFETY: the signature says `f64->f64`.
    unsafe {
        let x = args.cast::<f64>().read();
        ret.cast::<f64>().write(x / 2.0);
    }
}

#[test]
fn a_host_function_may_have_the_name_of_a_built_in_one() {
    let source = "+both() : f64 => host.round(9.0) + 7.4.round(0)\n";
    let host = Host::new(source, &[("round", half, "f64->f64")]);
    assert_eq!(host.call::<f64>("both"), Ok(11.5));
}

#[test]
fn an_integer_that_does_not_fit_is_an_error() {
    let source = "+wide() : i64 => 300\n+small() : u8 => 200\n+below() : i64 => -1\n";
    let host = Host::new(source, &[]);
    let with = |name: &str, sig: &str| {
        let (mut out, name, sig) = (0u8, c(name), c(sig));
        let code = super_call_sig(
            host.engine,
            c"".as_ptr(),
            name.as_ptr(),
            std::ptr::null_mut(),
            (&raw mut out).cast(),
            sig.as_ptr(),
        );
        if code == 0 {
            Ok(out)
        } else {
            Err(host.error())
        }
    };
    assert_eq!(with("small", "->u8"), Ok(200));
    assert_eq!(with("wide", "->u8"), Err("300 does not fit in `u8`".into()));
    assert_eq!(with("below", "->u8"), Err("-1 does not fit in `u8`".into()));
    assert_eq!(with("below", "->i8"), Ok(255));
}

#[test]
fn a_layout_must_fit_into_the_element() {
    let source =
        "+total() : f64 { sum = 0.0\n  for @points { sum += it.x }\n  sum + points.len() }\n";
    let source = format!("state points: _ = []\n{source}");
    let host = Host::new(&source, &[]);
    let mut points = [1.0f32, 2.0, 3.0, 4.0];
    let mut bind = |layout: &str| {
        let layout = c(layout);
        let at = points.as_mut_ptr().cast();
        super_bind_slice_ex(host.engine, c"points".as_ptr(), at, 2, 8, layout.as_ptr())
    };
    assert_eq!(bind("x:f32,y:f32"), 0);
    assert_ne!(bind("x:f32,y:f32,z:f32"), 0);
    assert!(host.error().contains("takes 12 bytes"), "{}", host.error());
    assert_eq!(host.call::<f64>("total"), Ok(6.0));
}

#[test]
fn a_message_with_a_zero_byte_is_still_a_message() {
    let host = Host::new("+stop() { panic \"a\\x00b\" }\n", &[]);
    assert!(host.call::<i64>("stop").unwrap_err().contains('b'));
}

/// Returns 16 bytes; the buffer for them is gone after the call.
unsafe extern "C" fn make(_: *mut c_void, _: *mut c_void, ret: *mut c_void) {
    // SAFETY: the signature says 16 bytes.
    unsafe { ret.cast::<[u64; 2]>().write_unaligned([7, 35]) };
}

unsafe extern "C" fn sum(_: *mut c_void, args: *mut c_void, ret: *mut c_void) {
    // SAFETY: the signature says 16 bytes and `i64`.
    unsafe {
        let [a, b] = args.cast::<[u64; 2]>().read_unaligned();
        ret.cast::<i64>().write((a + b) as i64);
    }
}

#[test]
fn bytes_of_the_host_live_as_long_as_the_value() {
    let source = "+twice() : i64 { made = [host.make(), host.make(), host.make()]\n  \
        noise = [0; 64]\n  host.sum(made[0]) + host.sum(made[2]) + noise[1] }\n";
    let functions: [(&str, Callback, &str); 2] =
        [("make", make, "->Pair:16"), ("sum", sum, "Pair:16->i64")];
    let host = Host::new(source, &functions);
    assert_eq!(host.call::<i64>("twice"), Ok(84));
}
