//! `std.sys.mem`: memory at an address.
//!
//! The addresses come from C, from a mapped file or from a data sheet. Nothing here can tell
//! whether one is right, so a wrong address ends the program or changes something else. Only the
//! page at 0 is refused.
//!
//! Every access is volatile: it happens exactly once and in the order of the program.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use super_runtime::{HostEnv, Value};

use super::{arg_int, arg_str, cb, err_val, payload_ref};

/// No system puts anything there, and it is what C answers for "nothing".
const FIRST_ADDRESS: usize = 4096;

/// The largest single copy, so that a wrong length fails instead of filling the memory.
#[cfg(target_pointer_width = "64")]
const LONGEST: usize = 1 << 32;
#[cfg(not(target_pointer_width = "64"))]
const LONGEST: usize = isize::MAX as usize;

/// A number as C stores it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    I64,
    F32,
    F64,
}

impl Kind {
    fn of(name: &str) -> Result<Self, String> {
        Ok(match name {
            "i8" => Self::I8,
            "u8" => Self::U8,
            "i16" => Self::I16,
            "u16" => Self::U16,
            "i32" => Self::I32,
            "u32" => Self::U32,
            // A number of 64 bits without a sign keeps its bits.
            "i64" | "u64" => Self::I64,
            "f32" => Self::F32,
            "f64" => Self::F64,
            other => return Err(format!("mem: `{other}` is no kind of number")),
        })
    }

    fn size(self) -> usize {
        match self {
            Self::I8 | Self::U8 => 1,
            Self::I16 | Self::U16 => 2,
            Self::I32 | Self::U32 | Self::F32 => 4,
            Self::I64 | Self::F64 => 8,
        }
    }

    /// Registers of a device answer only to an access of their own width, which has to be aligned.
    fn aligned(self, address: usize) -> Result<(), String> {
        if address.is_multiple_of(self.size()) {
            Ok(())
        } else {
            Err(format!(
                "mem: {address:#x} is not a multiple of {}",
                self.size()
            ))
        }
    }

    /// # Safety
    /// `address` must be readable for `self.size()` bytes.
    unsafe fn load(self, address: usize) -> Value {
        let at = std::ptr::with_exposed_provenance::<u8>(address);
        // SAFETY: the caller vouches for the address, and `aligned` was asked.
        unsafe {
            match self {
                Self::I8 => Value::Int(at.cast::<i8>().read_volatile().into()),
                Self::U8 => Value::Int(at.read_volatile().into()),
                Self::I16 => Value::Int(at.cast::<i16>().read_volatile().into()),
                Self::U16 => Value::Int(at.cast::<u16>().read_volatile().into()),
                Self::I32 => Value::Int(at.cast::<i32>().read_volatile().into()),
                Self::U32 => Value::Int(at.cast::<u32>().read_volatile().into()),
                Self::I64 => Value::Int(at.cast::<i64>().read_volatile()),
                Self::F32 => Value::Float(at.cast::<f32>().read_volatile().into()),
                Self::F64 => Value::Float(at.cast::<f64>().read_volatile()),
            }
        }
    }

    /// # Safety
    /// `address` must be writable for `self.size()` bytes.
    unsafe fn store(self, address: usize, value: &Value) {
        let at = std::ptr::with_exposed_provenance_mut::<u8>(address);
        let n = value.as_int();
        // SAFETY: the caller vouches for the address, and `aligned` was asked.
        unsafe {
            match self {
                Self::I8 | Self::U8 => at.write_volatile(n as u8),
                Self::I16 | Self::U16 => at.cast::<u16>().write_volatile(n as u16),
                Self::I32 | Self::U32 => at.cast::<u32>().write_volatile(n as u32),
                Self::I64 => at.cast::<i64>().write_volatile(n),
                Self::F32 => at.cast::<f32>().write_volatile(value.as_float() as f32),
                Self::F64 => at.cast::<f64>().write_volatile(value.as_float()),
            }
        }
    }
}

/// The address in argument `i`, unless `size` bytes from there cannot be memory.
pub(super) fn address(args: &[Value], i: usize, size: usize) -> Result<usize, String> {
    let address = arg_int(args, i) as usize;
    if address < FIRST_ADDRESS {
        return Err(format!("mem: {address:#x} is no address"));
    }
    address
        .checked_add(size)
        .map(|_| address)
        .ok_or_else(|| format!("mem: {size} bytes at {address:#x} pass the end of the memory"))
}

fn length(args: &[Value], i: usize) -> Result<usize, String> {
    let n = arg_int(args, i);
    usize::try_from(n)
        .ok()
        .filter(|n| *n <= LONGEST)
        .ok_or_else(|| format!("mem: {n} is no length"))
}

/// The bytes at `address`, copied.
///
/// # Safety
/// `address` must be readable for `n` bytes.
pub(super) unsafe fn copy_from(address: usize, n: usize) -> Vec<u8> {
    let at = std::ptr::with_exposed_provenance::<u8>(address);
    // SAFETY: the caller vouches for the address.
    unsafe { std::slice::from_raw_parts(at, n) }.to_vec()
}

/// # Safety
/// `address` must be writable for all of `bytes`.
pub(super) unsafe fn copy_to(address: usize, bytes: &[u8]) {
    let at = std::ptr::with_exposed_provenance_mut::<u8>(address);
    // SAFETY: the caller vouches for the address, and `bytes` belongs to this function.
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), at, bytes.len()) }
}

/// The bytes from `address` up to the first 0, at most `most`.
///
/// # Safety
/// `address` must be readable up to the first 0 or for `most` bytes.
pub(super) unsafe fn text_at(address: usize, most: usize) -> Vec<u8> {
    let at = std::ptr::with_exposed_provenance::<u8>(address);
    let mut out = Vec::new();
    while out.len() < most {
        // SAFETY: every byte before this one was not 0, so the text goes on here.
        match unsafe { at.add(out.len()).read() } {
            0 => break,
            byte => out.push(byte),
        }
    }
    out
}

pub(super) fn answer(r: Result<Value, String>) -> Value {
    r.unwrap_or_else(err_val)
}

fn load(args: &[Value]) -> Result<Value, String> {
    let kind = Kind::of(&arg_str(args, 1))?;
    let at = address(args, 0, kind.size())?;
    kind.aligned(at)?;
    // SAFETY: the program vouches for its addresses; that is the contract of `std.sys.mem`.
    Ok(unsafe { kind.load(at) })
}

fn store(args: &[Value]) -> Result<Value, String> {
    let kind = Kind::of(&arg_str(args, 1))?;
    let at = address(args, 0, kind.size())?;
    kind.aligned(at)?;
    // SAFETY: as in `load`.
    unsafe { kind.store(at, args.get(2).unwrap_or(&Value::Null)) };
    Ok(Value::Bool(true))
}

fn read(args: &[Value]) -> Result<Value, String> {
    let n = length(args, 1)?;
    let at = address(args, 0, n)?;
    // SAFETY: as in `load`.
    Ok(Value::from(unsafe { copy_from(at, n) }))
}

fn write(args: &[Value]) -> Result<Value, String> {
    let bytes = payload_ref(args.get(1));
    let at = address(args, 0, bytes.len())?;
    // SAFETY: as in `load`.
    unsafe { copy_to(at, &bytes) };
    Ok(Value::Bool(true))
}

fn text(args: &[Value]) -> Result<Value, String> {
    let at = address(args, 0, 1)?;
    // SAFETY: as in `load`.
    let bytes = unsafe { text_at(at, LONGEST) };
    Ok(Value::from(String::from_utf8_lossy(&bytes).into_owned()))
}

/// Blocks that programs own: `std.sys.mem.MemBuffer`. Boxes of 16 bytes have the alignment that C
/// expects of any memory.
fn blocks() -> MutexGuard<'static, HashMap<usize, Box<[u128]>>> {
    static BLOCKS: OnceLock<Mutex<HashMap<usize, Box<[u128]>>>> = OnceLock::new();
    let blocks = BLOCKS.get_or_init(Default::default);
    blocks.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The address of a new block of zeros.
fn new_block(args: &[Value]) -> Result<Value, String> {
    let size = length(args, 0)?;
    let mut block = vec![0_u128; size.div_ceil(16).max(1)].into_boxed_slice();
    let at = block.as_mut_ptr().expose_provenance();
    blocks().insert(at, block);
    Ok(Value::Int(at as i64))
}

pub(super) fn register(env: &mut HostEnv) {
    env.register_fn("sys_mem_new", cb(|a| answer(new_block(a))));
    env.register_fn(
        "sys_mem_free",
        cb(|a| Value::Bool(blocks().remove(&(arg_int(a, 0) as usize)).is_some())),
    );
    env.register_fn("sys_mem_load", cb(|a| answer(load(a))));
    env.register_fn("sys_mem_store", cb(|a| answer(store(a))));
    env.register_fn("sys_mem_read", cb(|a| answer(read(a))));
    env.register_fn("sys_mem_write", cb(|a| answer(write(a))));
    env.register_fn("sys_mem_text", cb(|a| answer(text(a))));
}
