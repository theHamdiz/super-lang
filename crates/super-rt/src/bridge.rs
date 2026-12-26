//! Host calls from generated C (`crates/super-runtime/src/aot_host/rt_bridge.c`).
//!
//! Arguments and results travel as a flat byte string: a tag byte for each value, then its
//! payload in the machine's own byte order. Lengths and integers are 64 bits wide. U+0000 inside
//! text arrives as `C0 80`, because C strings end at a zero byte.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_int};
use std::sync::Arc;
use super_host::host_sys::srv;
use super_runtime::Value;

const NULL: u8 = 0;
const FALSE: u8 = 1;
const TRUE: u8 = 2;
const INT: u8 = 3;
const FLOAT: u8 = 4;
const STR: u8 = 5;
const BYTES: u8 = 6;
const ARRAY: u8 = 7;
const F64S: u8 = 8;
const I64S: u8 = 9;
const MAP: u8 = 10;
const STRUCT: u8 = 11;
const SUM: u8 = 12;
const RANGE: u8 = 13;
const DURATION: u8 = 14;
const ERROR: u8 = 15;

/// Largest reply buffer that is kept for the next call.
const KEEP_REPLY: usize = 1 << 20;

/// Called once, before the first host call.
///
/// # Safety
/// `argv` must point at `argc` NUL-terminated strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn super_rt_start(argc: c_int, argv: *const *const c_char) {
    // SAFETY: guaranteed by the caller.
    super_host::set_program_args(unsafe { crate::arguments(argc, argv) });
    super_host::ignore_broken_pipes();
}

/// The program has reported a panic and is about to exit.
#[unsafe(no_mangle)]
pub extern "C" fn super_rt_failed() {
    let _ = std::panic::catch_unwind(super_host::program_failed);
}

/// Call the host function `name`. The reply stays valid until the next call on this thread;
/// it is null when there is no such function.
///
/// # Safety
/// `name` must be NUL-terminated, `args` must point at `len` readable bytes that hold `nargs`
/// values, and `out_len` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn super_rt_call(
    name: *const c_char,
    args: *const u8,
    len: usize,
    nargs: c_int,
    out_len: *mut usize,
) -> *const u8 {
    thread_local! {
        static REPLY: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
        /// The argument list of the last call, empty, for the next one.
        static ARGS: Cell<Vec<Value>> = const { Cell::new(Vec::new()) };
    }
    // SAFETY: guaranteed by the caller (see above).
    let (name, bytes) = unsafe {
        let name = CStr::from_ptr(name).to_string_lossy();
        (name, std::slice::from_raw_parts(args, len))
    };
    let direct = REPLY.with_borrow_mut(|reply| {
        if reply.capacity() > KEEP_REPLY {
            *reply = Vec::new();
        }
        direct(&name, bytes, reply)?;
        // SAFETY: guaranteed by the caller.
        unsafe { *out_len = reply.len() };
        Some(reply.as_ptr())
    });
    if let Some(reply) = direct {
        return reply;
    }
    let call = || {
        let mut wire = Wire(bytes);
        let mut args = ARGS.take();
        args.extend((0..nargs).map(|_| wire.value()));
        let result = crate::host().call(&name, &args);
        args.clear();
        ARGS.set(args);
        result
    };
    let Ok(result) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(call)) else {
        // The panic hook has printed the message.
        super_host::program_failed();
        std::process::exit(1);
    };
    let _ = std::io::Write::flush(&mut std::io::stdout());
    let Some(result) = result else {
        return std::ptr::null();
    };
    REPLY.with_borrow_mut(|reply| {
        reply.clear();
        reply.shrink_to(KEEP_REPLY);
        write_value(reply, &result);
        // SAFETY: guaranteed by the caller.
        unsafe { *out_len = reply.len() };
        reply.as_ptr()
    })
}

/// The calls that carry a request in and its response out copy between the server's buffers and
/// `reply` or `args`, so that a request allocates nothing. `None` leaves the call, errors
/// included, to the host function of the same name.
fn direct(name: &str, args: &[u8], reply: &mut Vec<u8>) -> Option<()> {
    if !matches!(name, "sys_srv_data" | "sys_srv_peer" | "sys_srv_send") {
        return None;
    }
    let mut wire = Wire(args);
    let mut int = || (wire.take(1)[0] == INT).then(|| wire.int());
    let (server, id) = (srv::by_handle(int()?)?, int()?);
    match name {
        "sys_srv_data" => server.message(id, |bytes| {
            reply.clear();
            reply.push(BYTES);
            write_len(reply, bytes.len());
            reply.extend_from_slice(bytes);
        }),
        "sys_srv_peer" => server.peer(id, |peer| {
            reply.clear();
            reply.push(STR);
            write_text(reply, peer);
        }),
        _ => {
            let kind = wire.take(1)[0];
            if !matches!(kind, STR | BYTES) {
                return None;
            }
            let n = wire.len();
            let response = wire.take(n);
            // U+0000 is written differently in text.
            if kind == STR && std::str::from_utf8(response).is_err() {
                return None;
            }
            let close = match wire.take(1)[0] {
                TRUE => true,
                FALSE => false,
                _ => return None,
            };
            let sent = server.send(id, response, close);
            reply.clear();
            reply.push(if sent { TRUE } else { FALSE });
            Some(())
        }
    }
}

struct Wire<'a>(&'a [u8]);

impl<'a> Wire<'a> {
    fn take(&mut self, n: usize) -> &'a [u8] {
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        head
    }

    fn word(&mut self) -> [u8; 8] {
        let (head, rest) = self.0.split_first_chunk().expect("a complete word");
        self.0 = rest;
        *head
    }

    fn len(&mut self) -> usize {
        u64::from_ne_bytes(self.word()) as usize
    }

    fn int(&mut self) -> i64 {
        i64::from_ne_bytes(self.word())
    }

    fn text(&mut self) -> String {
        let n = self.len();
        let bytes = self.take(n);
        if let Ok(text) = std::str::from_utf8(bytes) {
            return text.to_owned();
        }
        let mut out = Vec::with_capacity(n);
        let mut rest = bytes;
        while let Some((&first, tail)) = rest.split_first() {
            if let [0xC0, 0x80, tail @ ..] = rest {
                out.push(0);
                rest = tail;
            } else {
                out.push(first);
                rest = tail;
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    fn fields(&mut self) -> HashMap<String, Value> {
        (0..self.len())
            .map(|_| (self.text(), self.value()))
            .collect()
    }

    fn value(&mut self) -> Value {
        match self.take(1)[0] {
            FALSE => Value::Bool(false),
            TRUE => Value::Bool(true),
            INT => Value::Int(self.int()),
            FLOAT => Value::Float(f64::from_ne_bytes(self.word())),
            STR => Value::Str(self.text().into()),
            BYTES => {
                let n = self.len();
                Value::Bytes(self.take(n).to_vec())
            }
            ARRAY => {
                let items: Vec<Value> = (0..self.len()).map(|_| self.value()).collect();
                Value::Array(items.into())
            }
            F64S => {
                let items = (0..self.len()).map(|_| f64::from_ne_bytes(self.word()));
                items.collect::<Vec<_>>().into()
            }
            I64S => {
                let items = (0..self.len()).map(|_| self.int());
                Value::ArrayI64(Arc::new(items.collect()))
            }
            MAP => Value::Map(self.fields().into()),
            STRUCT => Value::Struct {
                name: None,
                label: Some(self.text()),
                fields: self.fields().into(),
            },
            SUM => Value::Sum {
                name: self.text(),
                variant: self.text(),
                tag: self.int() as u32,
                fields: self.fields().into(),
            },
            RANGE => Value::Range {
                start: self.int(),
                end: self.int(),
            },
            DURATION => Value::Duration(self.int()),
            ERROR => Value::Error(self.text()),
            _ => Value::Null,
        }
    }
}

fn write_len(out: &mut Vec<u8>, n: usize) {
    out.extend_from_slice(&(n as u64).to_ne_bytes());
}

fn write_int(out: &mut Vec<u8>, tag: u8, n: i64) {
    out.push(tag);
    out.extend_from_slice(&n.to_ne_bytes());
}

fn write_text(out: &mut Vec<u8>, text: &str) {
    write_len(out, text.len());
    out.extend_from_slice(text.as_bytes());
}

fn write_fields(out: &mut Vec<u8>, fields: &HashMap<String, Value>) {
    let mut fields: Vec<_> = fields.iter().collect();
    fields.sort_unstable_by_key(|(key, _)| *key);
    write_len(out, fields.len());
    for (key, value) in fields {
        write_text(out, key);
        write_value(out, value);
    }
}

fn write_value(out: &mut Vec<u8>, value: &Value) {
    match value {
        Value::Bool(b) => out.push(if *b { TRUE } else { FALSE }),
        Value::Int(n) => write_int(out, INT, *n),
        Value::Float(f) => {
            out.push(FLOAT);
            out.extend_from_slice(&f.to_ne_bytes());
        }
        Value::Str(text) => {
            out.push(STR);
            write_text(out, text);
        }
        Value::Bytes(bytes) => {
            out.push(BYTES);
            write_len(out, bytes.len());
            out.extend_from_slice(bytes);
        }
        Value::Array(items) => {
            out.push(ARRAY);
            write_len(out, items.len());
            for item in items.iter() {
                write_value(out, item);
            }
        }
        Value::ArrayF64(items) => {
            out.push(F64S);
            write_len(out, items.len());
            out.extend(items.iter().flat_map(|x| x.to_ne_bytes()));
        }
        Value::ArrayI64(items) => {
            out.push(I64S);
            write_len(out, items.len());
            out.extend(items.iter().flat_map(|x| x.to_ne_bytes()));
        }
        Value::Map(fields)
        | Value::Struct {
            label: None,
            fields,
            ..
        } => {
            out.push(MAP);
            write_fields(out, fields);
        }
        Value::Struct {
            label: Some(label),
            fields,
            ..
        } => {
            out.push(STRUCT);
            write_text(out, label);
            write_fields(out, fields);
        }
        Value::Sum {
            tag,
            name,
            variant,
            fields,
        } => {
            out.push(SUM);
            write_text(out, name);
            write_text(out, variant);
            write_len(out, *tag as usize);
            write_fields(out, fields);
        }
        Value::Range { start, end } => {
            write_int(out, RANGE, *start);
            out.extend_from_slice(&end.to_ne_bytes());
        }
        Value::Duration(ns) => write_int(out, DURATION, *ns),
        Value::Error(text) => {
            out.push(ERROR);
            write_text(out, text);
        }
        Value::Optional(Some(inner)) => write_value(out, inner),
        // Channels, tasks and views of host memory only exist in programs that run on the VM.
        _ => out.push(NULL),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_of_value_survives_the_trip() {
        let fields = HashMap::from([
            ("a".to_owned(), Value::Int(-1)),
            ("é".to_owned(), Value::Null),
        ]);
        let value = Value::Array(super_runtime::list::List::from(vec![
            Value::Null,
            Value::Bool(true),
            Value::Bool(false),
            Value::Int(i64::MIN),
            Value::Float(-0.5),
            Value::Str("añb".into()),
            Value::Bytes(vec![0, 255, 10]),
            vec![1.5, 2.5].into(),
            Value::ArrayI64(Arc::new(vec![i64::MAX, 0])),
            Value::Map(fields.clone().into()),
            Value::Struct {
                name: None,
                label: Some("Point".into()),
                fields: fields.clone().into(),
            },
            Value::Sum {
                tag: 3,
                name: "Status".into(),
                variant: "Paid".into(),
                fields: fields.into(),
            },
            Value::Range { start: -2, end: 9 },
            Value::Duration(16),
            Value::Error("no".into()),
        ]));
        let mut out = Vec::new();
        write_value(&mut out, &value);
        let mut wire = Wire(&out);
        assert_eq!(wire.value(), value);
        assert!(wire.0.is_empty());
    }

    #[test]
    fn a_zero_character_arrives_from_c_as_two_bytes() {
        let mut out = Vec::new();
        write_len(&mut out, 5);
        out.extend_from_slice(b"a\xC0\x80\xC3\xB1");
        assert_eq!(Wire(&out).text(), "a\0ñ");
    }

    #[test]
    fn a_call_the_short_path_cannot_answer_goes_to_the_host() {
        let mut args = Vec::new();
        for value in [Value::Int(-7), Value::Int(1)] {
            write_value(&mut args, &value);
        }
        let mut reply = vec![1];
        assert_eq!(direct("sys_srv_data", &args, &mut reply), None);
        assert_eq!(direct("sys_srv_keep", &args, &mut reply), None);
        assert_eq!(reply, [1]);
        let mut len = 0;
        // SAFETY: the arguments describe live buffers.
        let reply = unsafe {
            let at = super_rt_call(
                c"sys_srv_data".as_ptr(),
                args.as_ptr(),
                args.len(),
                2,
                &mut len,
            );
            assert!(!at.is_null());
            std::slice::from_raw_parts(at, len)
        };
        assert_eq!(Wire(reply).value(), Value::Error("bad request id".into()));
    }

    #[test]
    fn calls_reach_the_host_and_unknown_names_do_not() {
        let mut args = Vec::new();
        write_value(&mut args, &Value::Str("abc".into()));
        let mut len = 0;
        // SAFETY: the arguments describe live buffers.
        let reply = unsafe {
            let at = super_rt_call(
                c"sys_hex_encode".as_ptr(),
                args.as_ptr(),
                args.len(),
                1,
                &mut len,
            );
            assert!(!at.is_null());
            std::slice::from_raw_parts(at, len)
        };
        assert_eq!(Wire(reply).value(), Value::Str("616263".into()));
        // SAFETY: as above.
        let missing =
            unsafe { super_rt_call(c"sys_nope".as_ptr(), args.as_ptr(), args.len(), 1, &mut len) };
        assert!(missing.is_null());
    }
}
