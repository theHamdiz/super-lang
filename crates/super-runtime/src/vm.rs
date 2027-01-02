//! The bytecode VM: a `loop { match op }` over tagged values.
//!
//! It counts calls and rounds of loops, and hands what is hot to native code; see [`enter`] and
//! [`crate::jit`].
//! Concurrency opcodes (`Spawn`/`Await`/`Chan*`/`SelectWhen`/`ParEach`/`Shared*`)
//! run on the scheduler in [`crate::sched`]. A task is a VM of its own on the same code.

use crate::bytecode::{Chunk, ELSEWHERE, FunctionChunk, Op};
use crate::entries::{Case, Entries, Label};
use crate::fields::{self, Fields};
use crate::host::{ExtSliceBinding, HostEnv, ext_read, ext_write};
use crate::jit::JitOptions;
use crate::law_host::Buffers;
use crate::law_setup::{At, Setup, read_by};
use crate::places::{Key, Root, Step};
use crate::sched::{
    Channel, Scheduler, SelectArm, SharedCell, SharedInt, TaskHandle, duration_from_value, guarded,
    select,
};
use crate::text::Text;
use crate::value::{Floats, Value};

mod follow;

use std::cell::Cell;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::sync::atomic::{self, AtomicUsize};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use super_core::names::plain;
use super_core::{Held, Interner, Num, SourceFile, SymId};

mod enter;
use enter::Hot;

#[derive(Clone, Debug)]
pub enum VmError {
    Runtime(String),
    /// The two values that differ, as text.
    AssertFailed {
        left: String,
        right: String,
    },
    Panic(String),
    StackUnderflow,
}

pub type VmResult<T> = Result<T, VmError>;

impl std::fmt::Display for VmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Runtime(m) => f.write_str(m),
            Self::Panic(m) => write!(f, "panic: {m}"),
            Self::AssertFailed { left, right } => {
                write!(f, "assertion failed\n   left: {left}\n  right: {right}")
            }
            Self::StackUnderflow => f.write_str("internal error: operand stack underflow"),
        }
    }
}

impl std::error::Error for VmError {}

/// One step of the call chain that led to a runtime error.
#[derive(Clone, Debug)]
pub struct TraceFrame {
    /// `None` at module level and in `test` blocks.
    pub function: Option<String>,
    pub span: super_core::Span,
    /// The sources that `span` points into, for a program whose sources may have changed since.
    pub sources: Option<Arc<HashMap<u32, SourceFile>>>,
}

/// A runtime error with the source positions that led to it, innermost first.
#[derive(Clone, Debug)]
pub struct RunError {
    pub error: VmError,
    pub trace: Vec<TraceFrame>,
    /// The `test` block that was running, if any.
    pub test: Option<String>,
}

impl From<VmError> for RunError {
    fn from(error: VmError) -> Self {
        Self {
            error,
            trace: Vec::new(),
            test: None,
        }
    }
}

impl From<RunError> for VmError {
    fn from(e: RunError) -> Self {
        e.error
    }
}

pub struct Vm {
    chunk: Arc<Chunk>,
    interner: Arc<Interner>,
    names: KnownNames,
    stack: Vec<Value>,
    locals: Vec<Value>,
    globals: HashMap<SymId, Value>,
    /// Globals that were moved out for a statement that is about to replace them.
    lent: Vec<SymId>,
    /// So many of them were moved out by the calls that a host function calls back from.
    lent_outside: usize,
    /// Globals whose replacement never came, because the program failed in that statement.
    broken: Vec<SymId>,
    /// Kept for its storage.
    keys: Vec<Key>,
    call_frames: Vec<CallFrame>,
    ip: usize,
    iter_stack: Vec<IterState>,
    /// Shared with the tasks this VM starts.
    tests_passed: Arc<AtomicUsize>,
    /// In `host.sys_attempt`, which does not show what is printed.
    is_quiet: bool,
    /// Printed lines, when [`Vm::capture_output`] asked for them.
    output: Option<Arc<Mutex<Vec<String>>>>,
    sched: Arc<Scheduler>,
    /// Tasks started in each open `scope`, innermost last.
    scope_stack: Vec<Vec<TaskHandle>>,
    /// Where a task that this VM waited for stopped with an error.
    task_trace: Vec<TraceFrame>,
    host: Option<Arc<HostEnv>>,
    /// Set while running `#law` bodies; see [`LawMode`].
    law: Option<Box<LawMode>>,
    /// Native code, if it is on. Never in law mode, which has to see every op.
    hot: Option<Box<Hot>>,
    /// Set when the code of the program can be replaced while it runs.
    live: Option<Box<follow::Following>>,
}

/// Resource limits for one law run.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LawLimits {
    pub deadline: std::time::Instant,
    pub max_ops: u64,
    pub max_frames: usize,
}

/// Strict execution for `super verify`. A host function that is not registered
/// is an error instead of `none`, `print` is silent, and runs are bounded, so
/// that a law can only pass by really running to completion.
struct LawMode {
    limits: LawLimits,
    ops: u64,
    /// Bytes made since the memory was looked at.
    made: Cell<u64>,
    /// First host function called whose result is not a function of its
    /// arguments.
    impure: Arc<OnceLock<String>>,
    /// While the module is set up.
    setup: Option<Box<Setup>>,
    /// After a setup that asked the clock or the like: what it asked, and the names whose
    /// values may come of it.
    varying: Arc<(String, HashSet<SymId>)>,
    /// First error inside a task, which the law may never have waited for.
    fault: Arc<OnceLock<String>>,
    /// The buffers of the host that the run has made, and how many are of the setup.
    buffers: Arc<Buffers>,
    kept_buffers: usize,
    /// How many `LookBegin` are open, and how many buffers there were at the first of them.
    looks: u32,
    looked_from: usize,
    /// The channels and cells made since then. They do not outlive it.
    look_made: Vec<std::sync::Weak<dyn std::any::Any + Send + Sync>>,
}

impl LawMode {
    /// The mode of a task: bounded like the law, and reporting to it.
    fn for_task(&self) -> Self {
        Self {
            limits: self.limits,
            ops: 0,
            made: Cell::new(0),
            impure: Arc::clone(&self.impure),
            setup: None,
            varying: Arc::clone(&self.varying),
            fault: Arc::clone(&self.fault),
            buffers: Arc::clone(&self.buffers),
            kept_buffers: self.kept_buffers,
            looks: self.looks,
            looked_from: self.looked_from,
            look_made: Vec::new(),
        }
    }
}

/// The memory of a law run is looked at again after it has made so many bytes.
const LAW_LOOK: u64 = 1 << 28;
/// So many bytes may its values take.
const LAW_MEMORY: u64 = 1 << 30;

/// The bytes that `value` holds itself, without those that its parts hold.
fn own_bytes(value: &Value) -> u64 {
    const EACH: usize = size_of::<Value>();
    let bytes = match value {
        Value::Str(text) => text.len(),
        Value::Bytes(bytes) => bytes.len(),
        Value::Array(items) => items.len() * EACH,
        Value::ArrayI64(items) => items.len() * 8,
        Value::ArrayF64(items) => items.len() * 8,
        Value::Map(fields) | Value::Struct { fields, .. } | Value::Sum { fields, .. } => {
            fields.len() * EACH
        }
        _ => 0,
    };
    (EACH + bytes) as u64
}

/// The bytes that `values` hold together, or a number above `most`. What several hold counts once.
fn held_bytes<'a>(values: impl Iterator<Item = &'a Value>, most: u64) -> u64 {
    let mut todo: Vec<&Value> = values.collect();
    let mut seen = HashSet::new();
    let mut sum = 0;
    while let Some(value) = todo.pop() {
        let place = match value {
            Value::Str(text) => text.as_ptr() as usize,
            Value::Array(items) => items.as_ptr() as usize,
            Value::ArrayI64(items) => items.as_ptr() as usize,
            Value::ArrayF64(items) => items.as_ptr() as usize,
            Value::Map(fields) | Value::Struct { fields, .. } | Value::Sum { fields, .. } => fields
                .values()
                .next()
                .map_or(0, |first| std::ptr::from_ref(first) as usize),
            _ => 0,
        };
        if place != 0 && !seen.insert(place) {
            continue;
        }
        sum += own_bytes(value);
        if sum > most {
            return sum;
        }
        match value {
            Value::Array(items) => todo.extend(items.iter()),
            Value::Map(fields) | Value::Struct { fields, .. } | Value::Sum { fields, .. } => {
                todo.extend(fields.values());
            }
            Value::Optional(Some(inner)) => todo.push(inner),
            _ => {}
        }
    }
    sum
}

/// Message of the error a law run ends with at its deadline.
pub(crate) const TIMED_OUT: &str = "timed out";

/// Lines of `print` output kept from one law run, for failure reports.
const LAW_OUTPUT_LINES: usize = 256;

/// Fail unless a real implementation will answer this host call.
fn check_law_host(raw: &str, bare: &str, host: Option<&HostEnv>) -> VmResult<()> {
    let registered = host.is_some_and(|h| h.fns.contains_key(raw) || h.fns.contains_key(bare));
    if is_vm_fn(bare) || registered {
        Ok(())
    } else {
        Err(VmError::Runtime(format!(
            "host function `{raw}` is not available"
        )))
    }
}

/// Host functions whose result depends only on their arguments and that change
/// nothing outside it.
pub(crate) fn is_pure_host_fn(name: &str) -> bool {
    matches!(
        name,
        "sys_arr_new"
            | "sys_arr_len"
            | "sys_arr_set"
            | "sys_arr_push"
            | "sys_arr_pop"
            | "sys_arr_truncate"
            | "sys_map_has"
            | "sys_map_remove"
            | "sys_bytes_new"
            | "sys_bytes_concat"
            | "sys_bytes_find"
            | "sys_bytes_slice"
            | "sys_bytes_to_str"
            | "sys_str_to_bytes"
            | "sys_str_len"
            | "sys_str_find"
            | "sys_str_match_at"
            | "sys_chr"
            | "sys_ord"
            | "sys_byte_at"
            | "sys_byte_len"
            | "sys_byte_slice"
            | "sys_byte_find"
            | "sys_byte_find_limit"
            | "sys_byte_match_at"
            | "sys_byte_eq_range"
            | "sys_byte_eq_ranges"
            | "sys_be32_get"
            | "sys_to_int"
            | "sys_to_float"
            | "sys_floor"
            | "sys_ceil"
            | "sys_sqrt"
            | "sys_crc32"
            | "sys_sha256"
            | "sys_sha512"
            | "sys_hmac_sha256"
            | "sys_hex_encode"
            | "sys_hex_decode"
            | "sys_json_encode"
    )
}

/// Integer `/` and `%` trap on a zero divisor with a Super panic instead of aborting the host.
pub(crate) fn div_rem_values(a: &Value, b: &Value, rem: bool) -> VmResult<Value> {
    let op = if rem { "%" } else { "/" };
    if let Some(time) = duration_values(op, a, b) {
        return time;
    }
    numeric_operands(op, a, b)?;
    Ok(match (a, b) {
        (Value::Float(_), _) | (_, Value::Float(_)) => {
            let (x, y) = (a.as_float(), b.as_float());
            Value::Float(if rem { x % y } else { x / y })
        }
        _ => Value::Int(whole_div_rem(a.as_int(), b.as_int(), rem)?),
    })
}

/// Calls nested deeper than this stop the program; frames live on the heap, so runaway
/// recursion would otherwise consume all memory.
const MAX_CALL_DEPTH: usize = 200_000;

fn check_call_depth(depth: usize) -> VmResult<()> {
    if depth >= MAX_CALL_DEPTH {
        return Err(VmError::Panic("stack overflow".into()));
    }
    Ok(())
}

/// Arithmetic of a duration with another one or with a whole number. `None` if this is none.
fn duration_values(op: &str, a: &Value, b: &Value) -> Option<VmResult<Value>> {
    Some(Ok(match (op, a, b) {
        ("-", Value::Duration(x), Value::Duration(y)) => Value::Duration(x.wrapping_sub(*y)),
        ("*", Value::Duration(x), Value::Int(y)) | ("*", Value::Int(x), Value::Duration(y)) => {
            Value::Duration(x.wrapping_mul(*y))
        }
        ("/", Value::Duration(x), Value::Int(y))
        | ("%", Value::Duration(x), Value::Duration(y)) => match whole_div_rem(*x, *y, op == "%") {
            Ok(ns) => Value::Duration(ns),
            Err(e) => return Some(Err(e)),
        },
        ("/", Value::Duration(x), Value::Duration(y)) => match whole_div_rem(*x, *y, false) {
            Ok(times) => Value::Int(times),
            Err(e) => return Some(Err(e)),
        },
        _ => return None,
    }))
}

/// `x / y` or `x % y`, which stops the program when `y` is 0.
fn whole_div_rem(x: i64, y: i64, rem: bool) -> VmResult<i64> {
    if y == 0 {
        return Err(VmError::Panic(format!(
            "{} by zero ({x} {} 0)",
            if rem { "remainder" } else { "division" },
            if rem { '%' } else { '/' }
        )));
    }
    Ok(if rem {
        x.wrapping_rem(y)
    } else {
        x.wrapping_div(y)
    })
}

/// `-` and `*`: integers wrap at 64 bits, and either operand being a float makes
/// the operation a float one.
pub(crate) fn num_values(
    op: &str,
    a: &Value,
    b: &Value,
    int_op: fn(i64, i64) -> i64,
    float_op: fn(f64, f64) -> f64,
) -> VmResult<Value> {
    if let Some(time) = duration_values(op, a, b) {
        return time;
    }
    numeric_operands(op, a, b)?;
    Ok(match (a, b) {
        (Value::Float(_), _) | (_, Value::Float(_)) => {
            Value::Float(float_op(a.as_float(), b.as_float()))
        }
        _ => Value::Int(int_op(a.as_int(), b.as_int())),
    })
}

/// `a < b` and the other orderings; `holds` says which orders satisfy the operator.
/// Values of kinds that have no order between them stop the program.
pub(crate) fn cmp_values(
    op: &str,
    a: &Value,
    b: &Value,
    holds: fn(Ordering) -> bool,
) -> VmResult<bool> {
    if let (Value::Int(x), Value::Int(y)) = (a, b) {
        return Ok(holds(x.cmp(y)));
    }
    match crate::traits::order(a, b) {
        Ok(order) => Ok(order.is_some_and(holds)),
        Err(crate::traits::Unordered) => {
            let kind = |v| crate::traits::kind(Some(v));
            Err(VmError::Runtime(format!(
                "cannot compare {} {op} {}",
                kind(a),
                kind(b)
            )))
        }
    }
}

pub(crate) fn out_of_bounds(idx: i64, len: usize) -> VmError {
    VmError::Panic(format!("index {idx} is out of bounds for length {len}"))
}

/// The position that `index` stands for.
fn position(index: &Value) -> VmResult<i64> {
    crate::traits::position(index).ok_or_else(|| {
        let kind = crate::traits::kind(Some(index));
        VmError::Runtime(format!("an index is an integer, not {kind}"))
    })
}

/// `base[index]`: elements by position, map entries and struct fields by name.
/// An array index outside `0..len` stops the program; an absent map key is `none`.
pub(crate) fn index_get_value(base: Value, index: &Value) -> VmResult<Value> {
    if let (Value::Map(fields) | Value::Struct { fields, .. }, Value::Str(key)) = (&base, index) {
        return Ok(fields.get(key.as_str()).cloned().unwrap_or(Value::Null));
    }
    let i = position(index)?;
    let at = |len: usize| {
        usize::try_from(i)
            .ok()
            .filter(|&at| at < len)
            .ok_or_else(|| out_of_bounds(i, len))
    };
    Ok(match base {
        Value::Array(a) => a[at(a.len())?].clone(),
        Value::ArrayF64(a) => Value::Float(a[at(a.len())?]),
        Value::ArrayI64(a) => Value::Int(a[at(a.len())?]),
        Value::Range { start, .. } => {
            Value::Int(start.wrapping_add(at(crate::traits::list_len(&base))? as i64))
        }
        Value::Bytes(b) => Value::Int(i64::from(b[at(b.len())?])),
        Value::ExtSlice(slice) => Value::ExtRef {
            ptr: slice.ptr + at(slice.len)? * slice.view.size,
            view: Arc::clone(&slice.view),
        },
        // Character access past the end is the empty string, so scanners need no guard.
        Value::Str(s) => {
            let c = usize::try_from(i).ok().and_then(|i| s.char_at(i));
            Value::Str(c.map(Text::of_char).unwrap_or_default())
        }
        _ => Value::Null,
    })
}

pub(crate) fn index_set_value(base: &mut Value, index: &Value, value: Value) -> VmResult<()> {
    if let (Some(name), Value::Str(_)) = (base.type_name(), index) {
        return Err(VmError::Runtime(set_by_index(name)));
    }
    if let (Value::Map(fields) | Value::Struct { fields, .. }, Value::Str(key)) =
        (&mut *base, index)
    {
        fields.insert(key, value);
        return Ok(());
    }
    let i = position(index)?;
    let at = |len: usize| {
        usize::try_from(i)
            .ok()
            .filter(|&at| at < len)
            .ok_or_else(|| out_of_bounds(i, len))
    };
    make_room_for(base, &value)?;
    match base {
        Value::Array(a) => {
            let at = at(a.len())?;
            a[at] = value;
        }
        Value::ArrayF64(a) => {
            let at = at(a.len())?;
            Arc::make_mut(a)[at] = value.as_float();
        }
        Value::ArrayI64(a) => {
            let at = at(a.len())?;
            Arc::make_mut(a)[at] = value.as_int();
        }
        Value::Bytes(b) => {
            let at = at(b.len())?;
            b[at] = match value {
                Value::Int(n) if let Ok(byte) = u8::try_from(n) => byte,
                other => return Err(not_held(&other, Held::Num(Num::U8), &Interner::default())),
            };
        }
        Value::Optional(Some(inner)) => return index_set_value(inner, index, value),
        Value::Map(_) | Value::Struct { label: None, .. } => {
            let kind = crate::traits::kind(Some(index));
            return Err(VmError::Runtime(format!(
                "the keys of a map are text, not {kind}: `m[\"{{key}}\"]`"
            )));
        }
        other => {
            let kind = crate::traits::kind(Some(other));
            return Err(VmError::Runtime(format!("cannot set an element of {kind}")));
        }
    }
    Ok(())
}

pub(crate) fn set_by_index(name: &str) -> String {
    let name = super_core::names::plain(name);
    format!("a field of a `{name}` is set by its name, as in `value.field = 1`")
}

/// `base.key = value`
pub(crate) fn set_field_value(base: &mut Value, key: &str, value: Value) -> VmResult<()> {
    match base {
        Value::Struct { fields, .. } | Value::Sum { fields, .. } | Value::Map(fields) => {
            match fields.get_mut(key) {
                Some(field) => *field = value,
                None => _ = fields.insert(key, value),
            }
        }
        Value::ExtRef { ptr, view } => {
            let field = view.fields.iter().find(|x| x.name == key);
            let field =
                field.ok_or_else(|| VmError::Runtime(format!("the host value has no `{key}`")))?;
            ext_write(*ptr, field, &value);
        }
        Value::Optional(Some(inner)) => return set_field_value(inner, key, value),
        other => {
            let kind = crate::traits::kind(Some(other));
            return Err(VmError::Runtime(format!("cannot set `{key}` of {kind}")));
        }
    }
    Ok(())
}

/// `base.key`; `none` when there is no such field.
pub(crate) fn field_value(base: Value, key: &str) -> Value {
    let found = match base {
        Value::Struct { fields, .. } | Value::Sum { fields, .. } | Value::Map(fields) => {
            fields.get(key).cloned()
        }
        Value::ExtRef { ptr, view } => {
            let field = view.fields.iter().find(|x| x.name == key);
            field.map(|field| ext_read(ptr, field))
        }
        _ => None,
    };
    found.unwrap_or_default()
}

/// Functions that the VM answers itself, without asking the host.
pub(crate) fn is_vm_fn(bare: &str) -> bool {
    crate::traits::is_intrinsic(bare)
        || is_array_fn(bare)
        || matches!(bare, "sys_arr_len" | "print" | "println")
}

/// Array and map operations the VM performs itself, because it can do them in place.
pub(crate) fn is_array_fn(name: &str) -> bool {
    matches!(
        name,
        "sys_arr_new"
            | "sys_arr_set"
            | "sys_arr_push"
            | "sys_arr_pop"
            | "sys_arr_truncate"
            | "sys_map_has"
            | "sys_map_remove"
    )
}

/// `sys_arr_new(n, v)`, `sys_arr_set(arr, i, v)`, `sys_arr_push(arr, v)`, `sys_arr_pop(arr)`,
/// `sys_arr_truncate(arr, n)`, `sys_map_has(map, key)` and `sys_map_remove(map, key)`. Those that
/// change their first argument work in place when it is uniquely owned (see [`crate::moves`]),
/// otherwise on one copy.
pub fn array_fn(name: &str, args: Vec<Value>) -> VmResult<Value> {
    let mut it = args.into_iter();
    let mut first = it.next().unwrap_or(Value::Null);
    let list = crate::traits::is_list(&first);
    match name {
        "sys_arr_new" => return array_new(first.as_int(), it.next().unwrap_or(Value::Int(0))),
        "sys_arr_set" if list || matches!(first, Value::Bytes(_)) => {
            let index = it.next().unwrap_or(Value::Null);
            index_set_value(&mut first, &index, it.next().unwrap_or(Value::Null))?;
        }
        "sys_arr_push" if list => {
            if let Some(value) = it.next() {
                make_room_for(&mut first, &value)?;
                match &mut first {
                    Value::Array(a) if a.is_empty() => first = list_of(vec![value]),
                    Value::Array(a) => a.push(value),
                    Value::ArrayF64(a) => Arc::make_mut(a).push(value.as_float()),
                    Value::ArrayI64(a) => Arc::make_mut(a).push(value.as_int()),
                    _ => {}
                }
            }
        }
        "sys_map_has" => {
            return Ok(Value::Bool(match (&first, it.next()) {
                (Value::Map(fields) | Value::Struct { fields, .. }, Some(Value::Str(key))) => {
                    fields.contains_key(key.as_str())
                }
                _ => false,
            }));
        }
        "sys_map_remove" => match (&mut first, it.next()) {
            (Value::Map(fields) | Value::Struct { fields, .. }, Some(Value::Str(key))) => {
                fields.remove(key.as_str());
            }
            (other, _) => {
                return Err(VmError::Runtime(format!(
                    "cannot remove a key from {}",
                    crate::traits::kind(Some(other))
                )));
            }
        },
        // One element less, or at most `n` of them.
        "sys_arr_pop" | "sys_arr_truncate" => {
            let len = match it.next() {
                Some(n) => usize::try_from(n.as_int()).unwrap_or(0),
                None => crate::traits::list_len(&first).saturating_sub(1),
            };
            crate::traits::spell_out(&mut first)?;
            match &mut first {
                Value::Array(a) if len < a.len() => a.truncate(len),
                Value::ArrayF64(a) if len < a.len() => Arc::make_mut(a).truncate(len),
                Value::ArrayI64(a) if len < a.len() => Arc::make_mut(a).truncate(len),
                Value::Bytes(b) => b.truncate(len),
                Value::Array(_) | Value::ArrayF64(_) | Value::ArrayI64(_) => {}
                other => {
                    return Err(VmError::Runtime(format!(
                        "cannot take elements from {}",
                        crate::traits::kind(Some(other))
                    )));
                }
            }
        }
        _ => {
            return Err(VmError::Runtime(format!(
                "cannot store an element in {}",
                crate::traits::kind(Some(&first))
            )));
        }
    }
    Ok(first)
}

/// `a + b`: what nobody else holds grows in place. `a` comes back when they cannot be added.
fn append(mut a: Value, b: &Value) -> Result<Value, (Value, VmError)> {
    match (&mut a, b) {
        (Value::Str(a), Value::Str(b)) => a.push_str(b),
        (Value::Str(a), b) => a.push_str(&crate::traits::display(b)),
        (Value::Array(a), Value::Array(b)) => a.extend_from_slice(b),
        (Value::ArrayI64(a), Value::ArrayI64(b)) => Arc::make_mut(a).extend_from_slice(b),
        (Value::ArrayF64(a), Value::ArrayF64(b)) => Arc::make_mut(a).extend_from_slice(b),
        _ => match add_values(&a, b) {
            Ok(sum) => a = sum,
            Err(e) => return Err((a, e)),
        },
    }
    Ok(a)
}

fn array_new(len: i64, fill: Value) -> VmResult<Value> {
    fn filled<T: Clone>(len: i64, fill: T) -> VmResult<Vec<T>> {
        let mut out = Vec::new();
        let room = usize::try_from(len).map(|n| out.try_reserve_exact(n).map(|()| n));
        let Ok(Ok(n)) = room else {
            return Err(VmError::Panic(format!(
                "cannot make an array of length {len}"
            )));
        };
        out.resize(n, fill);
        Ok(out)
    }
    Ok(match fill {
        Value::Float(f) => filled(len, f)?.into(),
        Value::Int(i) => Value::ArrayI64(filled(len, i)?.into()),
        other => Value::Array(filled(len, other)?.into()),
    })
}

/// A list of `items`, stored densely when they are all integers or all floats.
pub(crate) fn list_of(items: Vec<Value>) -> Value {
    match items.first() {
        Some(Value::Int(_)) if items.iter().all(|v| matches!(v, Value::Int(_))) => {
            Value::ArrayI64(Arc::new(items.iter().map(Value::as_int).collect()))
        }
        Some(Value::Float(_)) if items.iter().all(|v| matches!(v, Value::Float(_))) => {
            let floats = items.iter().map(Value::as_float).collect();
            Value::ArrayF64(Arc::new(Floats::of_list(floats)))
        }
        _ => Value::Array(items.into()),
    }
}

/// A dense number array that is given another kind of value becomes an ordinary one.
fn make_room_for(array: &mut Value, value: &Value) -> VmResult<()> {
    crate::traits::spell_out(array)?;
    let fits = match array {
        Value::ArrayI64(_) => matches!(value, Value::Int(_)),
        Value::ArrayF64(a) => {
            matches!(value, Value::Float(_)) || (!a.list && matches!(value, Value::Int(_)))
        }
        _ => true,
    };
    if !fits {
        *array = Value::Array(crate::traits::elements(Some(array)).into());
    }
    Ok(())
}

struct CallFrame {
    /// Its number.
    function: usize,
    return_ip: usize,
    locals_base: usize,
    /// Copy each `(caller_slot, param_idx)` from callee locals into the caller's frame on return.
    writebacks: Vec<(u16 /* caller_slot */, u16 /* param_idx */)>,
    /// `iter_stack` depth at call time: an early `return` from inside `for` must drop the
    /// loop states it abandoned, or they would corrupt the caller's enclosing loops.
    iter_depth: usize,
    /// Operand-stack height at call time: `return` drops anything the callee left above it
    /// (e.g. temporaries abandoned by an early `return` inside nested blocks).
    stack_base: usize,
    /// Open scopes at call time: `return` waits for the tasks of the scopes it leaves.
    scope_depth: usize,
}

/// Where a call started from.
struct Height {
    ip: usize,
    chunk: Arc<Chunk>,
    frames: usize,
    stack: usize,
    locals: usize,
    iters: usize,
    scopes: usize,
    lent_outside: usize,
}

/// The names of the types whose values the program has made. All those values share them.
#[derive(Clone, Default)]
struct KnownNames {
    labels: hashbrown::HashMap<SymId, Label>,
    cases: hashbrown::HashMap<(SymId, SymId), Case>,
}

impl KnownNames {
    fn label(&mut self, name: SymId, names: &Interner) -> Label {
        let known = self.labels.entry(name);
        known.or_insert_with(|| names.resolve(name).into()).clone()
    }

    fn case(&mut self, name: SymId, variant: SymId, names: &Interner) -> Case {
        let known = self.cases.entry((name, variant));
        let made = || Case::new(names.resolve(name), names.resolve(variant));
        known.or_insert_with(made).clone()
    }
}

#[derive(Default)]
struct IterState {
    /// The list, of any storage. For a channel, what has arrived.
    items: Value,
    index: usize,
    /// When set, iterate by `recv` until the channel closes.
    chan: Option<Arc<Channel>>,
    /// Zero-copy external slice iteration (avoids materializing all elements).
    ext: Option<(Arc<ExtSliceBinding>, usize)>,
    /// Half-open integer range `(cur, end, start)` — `PushIt` yields `cur` then advances.
    range: Option<(i64, i64, i64)>,
}

impl IterState {
    fn at(&self, i: usize) -> Value {
        match &self.items {
            Value::Array(a) => a.get(i).cloned(),
            Value::ArrayI64(a) => a.get(i).copied().map(Value::Int),
            Value::ArrayF64(a) => a.get(i).copied().map(Value::Float),
            _ => None,
        }
        .unwrap_or_default()
    }
}

impl Vm {
    pub fn new(mut chunk: Chunk, interner: &Interner) -> Self {
        crate::moves::mark_moves(&mut chunk, interner);
        let interner = Arc::new(interner.clone());
        let mut vm = Self::with_code(Arc::new(chunk), interner, Scheduler::for_this_machine());
        vm.set_jit(JitOptions::from_env());
        vm
    }

    fn with_code(chunk: Arc<Chunk>, interner: Arc<Interner>, sched: Arc<Scheduler>) -> Self {
        Self {
            chunk,
            interner,
            names: KnownNames::default(),
            stack: Vec::with_capacity(256),
            locals: Vec::with_capacity(64),
            globals: HashMap::new(),
            lent: Vec::new(),
            lent_outside: 0,
            broken: Vec::new(),
            keys: Vec::new(),
            call_frames: Vec::new(),
            ip: 0,
            iter_stack: Vec::new(),
            tests_passed: Arc::default(),
            is_quiet: false,
            output: None,
            sched,
            scope_stack: Vec::new(),
            task_trace: Vec::new(),
            host: None,
            law: None,
            hot: None,
            live: None,
        }
    }

    /// A VM in law mode. Every run is strict and bounded by `limits`.
    pub(crate) fn for_laws(
        mut chunk: Chunk,
        interner: Arc<Interner>,
        host: Option<Arc<HostEnv>>,
        limits: LawLimits,
    ) -> Self {
        crate::moves::mark_moves(&mut chunk, &interner);
        let mut vm = Self::with_code(Arc::new(chunk), interner, Scheduler::new(2));
        vm.host = host;
        vm.law = Some(Box::new(LawMode {
            limits,
            ops: 0,
            made: Cell::new(0),
            impure: Arc::default(),
            setup: Some(Box::default()),
            varying: Arc::default(),
            fault: Arc::default(),
            buffers: Arc::default(),
            kept_buffers: 0,
            looks: 0,
            looked_from: 0,
            look_made: Vec::new(),
        }));
        vm
    }

    /// Run one law body from a clean state. Returns how many assertions it
    /// reached; all of them held.
    pub(crate) fn run_law(
        &mut self,
        idx: usize,
        args: Vec<Value>,
        globals: &HashMap<SymId, Value>,
        limits: LawLimits,
    ) -> VmResult<usize> {
        self.stack.clear();
        self.locals.clear();
        self.call_frames.clear();
        self.iter_stack.clear();
        self.scope_stack.clear();
        self.task_trace.clear();
        self.globals.clone_from(globals);
        let mut args = args;
        if !self.chunk.drops.kinds.is_empty() {
            // Of its own, so that `drop` runs when the law lets go of them.
            args = args.iter().map(|arg| self.owned(arg)).collect();
            self.globals = globals.iter().map(|(k, v)| (*k, self.owned(v))).collect();
        }
        self.lent.clear();
        self.lent_outside = 0;
        self.broken.clear();
        // Fresh ones, so that a task left over from an earlier run cannot be mistaken for this.
        self.output = Some(Arc::default());
        self.tests_passed = Arc::default();
        let fault = Arc::<OnceLock<String>>::default();
        let after_setup = self.law.as_ref().is_some_and(|law| law.setup.is_some());
        let varying = after_setup.then(|| self.law_varying());
        if let Some(law) = &mut self.law {
            if let Some(names) = varying {
                let asked = law.impure.get().map_or("a task", String::as_str);
                law.varying = Arc::new((asked.to_owned(), names));
            }
            if after_setup {
                law.kept_buffers = law.buffers.count();
            }
            law.buffers
                .end_after(law.kept_buffers, self.host.as_deref());
            law.impure = Arc::default();
            law.limits = limits;
            law.looks = 0;
            law.look_made.clear();
            law.ops = 0;
            law.made.set(0);
            law.fault = Arc::clone(&fault);
            law.setup = None;
        }
        self.call_index(idx, args)?;
        match fault.get() {
            Some(message) => Err(VmError::Runtime(format!("spawned task failed: {message}"))),
            None => Ok(self.tests_passed.load(atomic::Ordering::Relaxed)),
        }
    }

    /// The `n` entries on top of the stack, each a name and its value.
    fn pop_entries(&mut self, n: usize) -> VmResult<Entries> {
        let from = self.stack.len().checked_sub(2 * n);
        let from = from.ok_or_else(|| VmError::Runtime("stack underflow".into()))?;
        Ok(Entries::of_parts(self.stack.drain(from..)))
    }

    /// A copy of `value` in which every part with a `drop` method goes away by itself.
    fn owned(&self, value: &Value) -> Value {
        let parts = |fields: &Fields, label: Option<&str>, tag: Option<u32>| {
            let copy: Fields = fields.iter().map(|(k, v)| (k, self.owned(v))).collect();
            let mut kinds = self.chunk.drops.kinds.iter();
            let kind = kinds.find(|kind| {
                Some(kind.label.as_str()) == label
                    && kind.variant.as_ref().map(|(tag, _)| *tag) == tag
            });
            match kind {
                Some(kind) => copy.of_kind(kind, self.sched.program),
                None => copy,
            }
        };
        match value {
            Value::Array(items) => Value::Array(items.iter().map(|v| self.owned(v)).collect()),
            Value::Map(fields) => Value::Map(parts(fields, None, None)),
            Value::Struct { label, fields } => Value::Struct {
                label: label.clone(),
                fields: parts(fields, label.as_deref(), None),
            },
            Value::Sum { tag, case, fields } => Value::Sum {
                tag: *tag,
                case: case.clone(),
                fields: parts(fields, Some(case.name()), Some(*tag)),
            },
            Value::Optional(Some(inner)) => Value::Optional(Some(Box::new(self.owned(inner)))),
            other => other.clone(),
        }
    }

    /// The first host function called in this run that is not a pure function, or the one that
    /// something the run has read depends on.
    pub(crate) fn law_impurity(&self) -> Option<&str> {
        self.law
            .as_ref()
            .and_then(|l| l.impure.get().map(String::as_str))
    }

    /// The names that the setup of the module may give another value in another run.
    pub(crate) fn law_varying(&self) -> HashSet<SymId> {
        let setup = self.law.as_ref().and_then(|l| l.setup.as_ref());
        setup.map_or_else(HashSet::new, |s| s.varying(&self.globals))
    }

    pub(crate) fn globals(&self) -> &HashMap<SymId, Value> {
        &self.globals
    }

    /// Keep a printed line for the failure report instead of printing it.
    fn law_print(&self, line: String) {
        if let Some(out) = &self.output {
            let mut lines = out.lock().unwrap_or_else(PoisonError::into_inner);
            if lines.len() < LAW_OUTPUT_LINES {
                lines.push(line);
            }
        }
    }

    /// Bounds checks for one op in law mode.
    fn law_tick(&mut self) -> VmResult<()> {
        let frames = self.call_frames.len();
        let Some(law) = &mut self.law else {
            return Ok(());
        };
        law.ops += 1;
        if let (Some(setup), Some(op)) = (&mut law.setup, self.chunk.ops.get(self.ip)) {
            let top = frames == 0;
            let between = top && self.stack.is_empty() && self.iter_stack.is_empty();
            setup.step(op, At { top, between }, &self.chunk);
        }
        // Tasks run in any order.
        if law.setup.is_none()
            && let Some(Op::Spawn(_) | Op::ParEachBegin(_) | Op::SelectWhen(_)) =
                self.chunk.ops.get(self.ip)
        {
            let _ = law.impure.set("a task".to_owned());
        }
        if !law.varying.1.is_empty()
            && let Some(op) = self.chunk.ops.get(self.ip)
            && read_by(op, &self.chunk).is_some_and(|name| law.varying.1.contains(&name))
        {
            let _ = law.impure.set(law.varying.0.clone());
        }
        if law.ops > law.limits.max_ops {
            return Err(VmError::Runtime(format!(
                "gave up after {} instructions",
                law.limits.max_ops
            )));
        }
        if frames > law.limits.max_frames {
            return Err(VmError::Runtime(format!(
                "gave up at call depth {}",
                law.limits.max_frames
            )));
        }
        if law.ops.is_multiple_of(4096) {
            if std::time::Instant::now() >= law.limits.deadline {
                return Err(VmError::Runtime(TIMED_OUT.into()));
            }
            // An instruction can put a value into a list.
            return self.law_made(4096 * size_of::<Value>() as u64);
        }
        Ok(())
    }

    /// The program makes so many bytes in law mode. Stops it before it takes all the memory.
    fn law_made(&self, bytes: u64) -> VmResult<()> {
        let Some(law) = &self.law else {
            return Ok(());
        };
        law.made.set(law.made.get().saturating_add(bytes));
        if law.made.get() > LAW_LOOK {
            law.made.set(0);
            let iterated = self.iter_stack.iter().map(|iter| &iter.items);
            let values = self.stack.iter().chain(&self.locals);
            let values = values.chain(self.globals.values()).chain(iterated);
            let most = LAW_MEMORY.saturating_sub(bytes);
            if bytes > LAW_MEMORY || held_bytes(values, most) > most {
                return Err(VmError::Runtime(
                    "gave up: its values take more than 1 GB of memory".into(),
                ));
            }
        }
        Ok(())
    }

    /// A claim or a contract does something that the program, which has none, would not do.
    fn law_only_looks(&self, what: impl FnOnce() -> String) -> VmResult<()> {
        if self.law.as_ref().is_some_and(|law| law.looks > 0) {
            return Err(VmError::Panic(format!(
                "a claim or a contract {}, and the program does not do that",
                what()
            )));
        }
        Ok(())
    }

    /// The same for a change of a channel or a cell, unless it was made while looking.
    fn law_only_looks_at(&self, value: Option<&Value>, what: &str) -> VmResult<()> {
        let Some(law) = self.law.as_ref().filter(|law| law.looks > 0) else {
            return Ok(());
        };
        let place = match value {
            Some(Value::Chan(channel)) => Arc::as_ptr(channel).cast::<()>(),
            Some(Value::Shared(cell)) => Arc::as_ptr(cell).cast(),
            Some(Value::SharedInt(cell)) => Arc::as_ptr(cell).cast(),
            _ => return Ok(()),
        };
        let mut made = law.look_made.iter();
        if made.any(|made| made.as_ptr().cast::<()>() == place) {
            return Ok(());
        }
        self.law_only_looks(|| what.into())
    }

    /// Notes a channel or a cell that is made while looking.
    fn law_makes(&mut self, value: &Value) {
        let Some(law) = self.law.as_mut().filter(|law| law.looks > 0) else {
            return;
        };
        law.look_made.push(match value {
            Value::Chan(channel) => Arc::downgrade(channel) as _,
            Value::Shared(cell) => Arc::downgrade(cell) as _,
            Value::SharedInt(cell) => Arc::downgrade(cell) as _,
            _ => return,
        });
    }

    fn law_keeps_state(&self, global: SymId) -> VmResult<()> {
        self.law_only_looks(|| format!("changes `{}`", self.interner.resolve(global)))
    }

    /// Reject host calls a law cannot rely on, and note the impure ones.
    fn law_host_check(&self, raw: &str, bare: &str, args: &mut [Value]) -> VmResult<()> {
        let Some(law) = &self.law else {
            return Ok(());
        };
        let is_known = matches!(bare, "print" | "println")
            || crate::traits::is_intrinsic(bare)
            || is_pure_host_fn(bare)
            || crate::law_sym::is_computation(bare);
        let is_steady = law.setup.is_none() && law.buffers.is_steady(bare, args, law.kept_buffers);
        let is_own = law.looks > 0 && law.buffers.is_since(law.looked_from, bare, args);
        if !is_known && !is_own && !Buffers::only_reads(bare) {
            self.law_only_looks(|| format!("calls `host.{bare}`"))?;
        }
        law.buffers.enter(bare, args);
        if !is_known && !is_steady {
            let _ = law.impure.set(raw.to_owned());
            if let Some(setup) = &law.setup {
                setup.dirty.store(true, atomic::Ordering::Relaxed);
            }
        }
        check_law_host(raw, bare, self.host.as_deref())
    }

    pub fn with_host(mut self, host: Arc<HostEnv>) -> Self {
        self.set_host(host);
        self
    }

    pub fn set_host(&mut self, host: Arc<HostEnv>) {
        let same = self.host.as_ref().is_some_and(|h| Arc::ptr_eq(h, &host));
        self.host = Some(host);
        // Native code calls the functions of the host it was compiled with.
        if let Some(hot) = &self.hot
            && !same
        {
            self.set_jit(hot.options());
        }
    }

    pub fn tests_passed(&self) -> usize {
        self.tests_passed.load(atomic::Ordering::Relaxed)
    }

    /// Where execution stopped: the current op first, then each caller. An error that
    /// came out of a task starts with the task's own frames.
    fn trace(&self) -> Vec<TraceFrame> {
        let callers = self.call_frames.iter().rev().map(|f| f.return_ip);
        let depths = (0..=self.call_frames.len()).rev();
        let own = std::iter::once(self.ip)
            .chain(callers.take_while(|ip| *ip != usize::MAX))
            .zip(depths)
            .filter_map(|(ip, depth)| {
                let chunk = self.chunk_at(depth);
                let pc = ip.saturating_sub(1);
                Some(TraceFrame {
                    function: self.name_at(chunk, pc),
                    span: chunk.span_at(pc)?,
                    sources: (!chunk.sources.is_empty()).then(|| Arc::clone(&chunk.sources)),
                })
            });
        self.task_trace.iter().cloned().chain(own).collect()
    }

    /// Name of the function whose code contains `pc`.
    fn name_at(&self, chunk: &Chunk, pc: usize) -> Option<String> {
        let f = &chunk.functions[chunk.function_at(pc)?];
        let mut tests = chunk.tests.iter();
        let in_test = tests.any(|t| t.entry as usize <= pc && t.entry > f.entry);
        let name = self.interner.resolve(f.name);
        (!in_test && name != crate::compiler::MODULE_LEVEL)
            .then(|| super_core::names::plain(name).into_owned())
    }

    /// The op of the module or of a test that is running, whatever it has called.
    pub(crate) fn outermost_op(&self) -> usize {
        let next = self.call_frames.first().map_or(self.ip, |f| f.return_ip);
        next.saturating_sub(1)
    }

    /// Attach the source trace, and the failing test's name, to `error`.
    pub fn failure(&self, error: VmError) -> RunError {
        let outermost = self.outermost_op();
        let test = self
            .chunk
            .tests
            .iter()
            .filter(|t| t.entry as usize <= outermost)
            .max_by_key(|t| t.entry)
            .map(|t| self.interner.resolve(t.name).to_owned());
        RunError {
            error,
            trace: self.trace(),
            test,
        }
    }

    /// Entry of the first `test` block that starts after the current instruction, if any.
    fn next_test_entry(&self) -> Option<usize> {
        let cur = self.ip.saturating_sub(1) as u32;
        self.chunk
            .tests
            .iter()
            .map(|t| t.entry)
            .filter(|&e| e > cur)
            .min()
            .map(|e| e as usize)
    }

    /// Keep every printed line for [`Vm::output`].
    pub fn capture_output(&mut self) {
        self.output = Some(Arc::default());
    }

    /// Lines printed so far, if [`Vm::capture_output`] was called.
    pub fn output(&self) -> Vec<String> {
        let lines = |out: &Arc<Mutex<Vec<String>>>| {
            out.lock().unwrap_or_else(PoisonError::into_inner).clone()
        };
        self.output.as_ref().map(lines).unwrap_or_default()
    }

    fn print_line(&self, line: String) -> VmResult<()> {
        if self.is_quiet {
            return Ok(());
        }
        if let Err(e) = writeln!(std::io::stdout(), "{line}") {
            if e.kind() == std::io::ErrorKind::BrokenPipe {
                // The reader is gone (`super run app.sr | head`): stop like other tools do.
                std::process::exit(141);
            }
            return Err(VmError::Runtime(format!("cannot print: {e}")));
        }
        if let Some(out) = &self.output {
            out.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(line);
        }
        Ok(())
    }

    pub fn globals_mut(&mut self) -> &mut HashMap<SymId, Value> {
        &mut self.globals
    }

    pub fn run(&mut self) -> VmResult<Value> {
        self.in_program(Self::dispatch_safe)
    }

    /// Initialize top-level bindings without treating the result as a function return.
    pub fn run_init(&mut self) -> VmResult<()> {
        self.run().map(drop)
    }

    /// Call a compiled Super function by name with already-marshalled arguments.
    pub fn call_named(&mut self, name: &str, args: Vec<Value>) -> VmResult<Value> {
        let idx = self
            .function_named(name)
            .ok_or_else(|| VmError::Runtime(format!("unknown function '{name}'")))?;
        let takes = usize::from(self.chunk.functions[idx].arity);
        if args.len() != takes {
            let given = args.len();
            let why = format!("`{name}` takes {takes} arguments, not {given}");
            return Err(VmError::Runtime(why));
        }
        self.call_index(idx, args)
    }

    /// The function that a host means by `name`: the one of the entry file, if it has one.
    pub fn function_named(&self, name: &str) -> Option<usize> {
        let find = |name: &str| {
            let name = self.interner.lookup(name)?;
            // A method of some type is not a function of the program.
            let here =
                |f: &FunctionChunk| f.name == name && f.owner.is_none() && f.entry != ELSEWHERE;
            self.chunk.functions.iter().position(here)
        };
        let own = super_frontend::scopes::entry_name(name);
        find(&own).or_else(|| find(name)).or_else(|| {
            // What only one other file has.
            let mut others = (self.chunk.functions.iter().enumerate()).filter(|(_, f)| {
                let text = self.interner.resolve(f.name);
                f.owner.is_none() && f.entry != ELSEWHERE && plain(text) == name
            });
            // The overloads of one function are all called the same.
            let (first, f) = others.next()?;
            others
                .all(|(_, other)| other.name == f.name)
                .then_some(first)
        })
    }

    /// Call the function with this number. A host function may do so while the program runs: that
    /// goes on afterwards, also when the call failed.
    pub fn call_index(&mut self, idx: usize, args: Vec<Value>) -> VmResult<Value> {
        let outer = self.is_running().then(|| Height {
            ip: self.ip,
            chunk: Arc::clone(&self.chunk),
            frames: self.call_frames.len(),
            stack: self.stack.len(),
            locals: self.locals.len(),
            iters: self.iter_stack.len(),
            scopes: self.scope_stack.len(),
            lent_outside: std::mem::replace(&mut self.lent_outside, self.lent.len()),
        });
        self.in_program(|vm| {
            let result = vm.call_now(idx, args);
            if let Some(outer) = outer {
                vm.back_to(outer);
            }
            result
        })
    }

    /// Whether this VM is in the middle of a call.
    pub fn is_running(&self) -> bool {
        !self.call_frames.is_empty()
    }

    /// Whether values that go away may have a `drop` method.
    fn drops(&self) -> bool {
        // The next version of the program may have some.
        self.live.is_some() || !self.chunk.drops.kinds.is_empty()
    }

    /// Run a piece of the program for the host, and drop what it leaves behind.
    fn in_program<R>(&mut self, run: impl FnOnce(&mut Self) -> VmResult<R>) -> VmResult<R> {
        if !self.drops() {
            return run(self);
        }
        let outer = fields::enter(self.sched.program);
        let result = run(self).and_then(|result| {
            self.run_drops()?;
            Ok(result)
        });
        if let Some(outer) = outer {
            fields::leave(outer);
        }
        result
    }

    /// Run `drop` for the values that nobody holds any more, in the order in which they were let
    /// go. What a value held goes right after it.
    #[cold]
    fn run_drops(&mut self) -> VmResult<()> {
        let ip = self.ip;
        let mut todo = Vec::new();
        loop {
            todo.extend(fields::take_pending().into_iter().rev());
            let Some(next) = todo.pop() else { break };
            let (method, value) = next.into_call();
            // Code that a newer version of the program does not have is gone at some point.
            if let Some(method) = method.map(usize::from)
                && self.home(method).is_ok()
            {
                drop(self.call_now(method, vec![value])?);
            }
        }
        self.ip = ip;
        Ok(())
    }

    fn call_now(&mut self, idx: usize, mut args: Vec<Value>) -> VmResult<Value> {
        self.go_to(idx, 0)?;
        let func = self
            .chunk
            .functions
            .get(idx)
            .cloned()
            .ok_or_else(|| VmError::Runtime(format!("bad function index {idx}")))?;
        if args.len() > func.arity as usize {
            return Err(VmError::Runtime(format!(
                "arity mismatch for {}: got {}, expected {}",
                self.interner.resolve(func.name),
                args.len(),
                func.arity
            )));
        }
        while args.len() < func.arity as usize {
            args.push(Value::Null);
        }
        let locals_base = self.locals.len();
        self.locals.extend(args);
        while self.locals.len() < locals_base + func.local_count as usize {
            self.locals.push(Value::Null);
        }
        // Sentinel return_ip: `Op::Return` yields out of dispatch.
        check_call_depth(self.call_frames.len())?;
        self.call_frames.push(CallFrame {
            function: idx,
            return_ip: usize::MAX,
            locals_base,
            writebacks: Vec::new(),
            iter_depth: self.iter_stack.len(),
            stack_base: self.stack.len(),
            scope_depth: self.scope_stack.len(),
        });
        self.ip = func.entry as usize;
        self.at_entry();
        self.dispatch_safe()
    }

    /// Safe register-style dispatch (ip locked in loop local; acc on stack top).
    fn dispatch_safe(&mut self) -> VmResult<Value> {
        let result = match (self.law.is_some(), self.drops()) {
            (false, false) => self.dispatch::<false, false>(),
            (false, true) => self.dispatch::<false, true>(),
            (true, false) => self.dispatch::<true, false>(),
            (true, true) => self.dispatch::<true, true>(),
        };
        if result.is_err() {
            let own = self.lent_outside.min(self.lent.len());
            self.broken.extend(self.lent.drain(own..));
        }
        result
    }

    /// Fails for a global that was lost when an earlier call into this VM failed.
    fn check_whole(&self, global: SymId) -> VmResult<()> {
        if self
            .lent
            .iter()
            .take(self.lent_outside)
            .any(|g| *g == global)
        {
            return Err(VmError::Runtime(format!(
                "`{}` is being changed by the call that this one comes from",
                super_core::names::plain(self.interner.resolve(global))
            )));
        }
        if self.broken.contains(&global) {
            return Err(VmError::Runtime(format!(
                "`{}` was being changed when the program failed; assign it again first",
                super_core::names::plain(self.interner.resolve(global))
            )));
        }
        Ok(())
    }

    fn load_global(&self, s: SymId) -> VmResult<Value> {
        self.check_whole(s)?;
        if let Some(v) = self.globals.get(&s) {
            return Ok(v.clone());
        }
        let host = self.host.as_ref();
        let slice = host.and_then(|h| h.slice(self.interner.resolve(s)));
        Ok(slice.map_or(Value::Null, |b| b.as_value()))
    }

    /// `LAW` and `DROPS` are constants so that ordinary programs pay nothing for the checks.
    fn dispatch<const LAW: bool, const DROPS: bool>(&mut self) -> VmResult<Value> {
        loop {
            if LAW {
                self.law_tick()?;
            }
            // The values that the last op released.
            if DROPS && fields::has_pending() {
                self.run_drops()?;
            }
            if self.ip >= self.chunk.ops.len() {
                return Ok(self.stack.pop().unwrap_or(Value::Null));
            }
            // Copy op to avoid borrow issues
            let op = self.chunk.ops[self.ip].clone();
            self.ip += 1;
            match op {
                Op::Halt => return Ok(self.stack.pop().unwrap_or(Value::Null)),
                Op::Nop => {}
                Op::LoadConst(i) => {
                    self.stack.push(self.chunk.consts[i as usize].clone());
                }
                Op::LoadLocal(i) => {
                    let base = self.locals_base();
                    let v = self
                        .locals
                        .get(base + i as usize)
                        .cloned()
                        .unwrap_or(Value::Null);
                    self.stack.push(v);
                }
                Op::TakeLocal(i) => {
                    let at = self.locals_base() + i as usize;
                    let v = self.locals.get_mut(at).map(std::mem::take);
                    self.stack.push(v.unwrap_or_default());
                }
                Op::StoreLocal(i) => {
                    let v = self.pop()?;
                    let base = self.locals_base();
                    let idx = base + i as usize;
                    if idx >= self.locals.len() {
                        self.locals.resize(idx + 1, Value::Null);
                    }
                    self.locals[idx] = v;
                }
                Op::Release(i) => {
                    let at = self.locals_base() + usize::from(i);
                    if let Some(v) = self.locals.get_mut(at) {
                        *v = Value::Null;
                    }
                }
                Op::BeginDrop => {
                    let first = match self.locals.get(self.locals_base()) {
                        Some(Value::Struct { fields, .. } | Value::Sum { fields, .. }) => {
                            fields.begin_drop()
                        }
                        _ => true,
                    };
                    self.stack.push(Value::Bool(first));
                }
                Op::LoadGlobal(s) => {
                    let v = self.load_global(s)?;
                    self.stack.push(v);
                }
                Op::TakeGlobal(s) if self.must_copy_global() => {
                    let v = self.load_global(s)?;
                    self.stack.push(v);
                }
                Op::TakeGlobal(s) => {
                    self.check_whole(s)?;
                    let v = match self.globals.get_mut(&s) {
                        Some(v) => std::mem::take(v),
                        None => self.load_global(s)?,
                    };
                    self.lent.push(s);
                    self.stack.push(v);
                }
                Op::TakeGlobalField(s, f) if self.must_copy_global() => {
                    let v = field_value(self.load_global(s)?, self.interner.resolve(f));
                    self.stack.push(v);
                }
                Op::TakeGlobalField(s, f) => {
                    self.check_whole(s)?;
                    let key = self.interner.resolve(f);
                    let v = match self.globals.get_mut(&s) {
                        Some(v) => take_field(v, key),
                        None => field_value(self.load_global(s)?, key),
                    };
                    self.lent.push(s);
                    self.stack.push(v);
                }
                Op::PlaceTake(at) => {
                    let (root, keys) = self.place(at)?;
                    let names = Arc::clone(&self.interner);
                    let value = match root {
                        Root::Global(global) if self.must_copy_global() => {
                            let mut held = self.load_global(global)?;
                            crate::places::take(&mut held, &keys, &names)?
                        }
                        Root::Global(global) => {
                            let value = crate::places::take(self.root(root)?, &keys, &names)?;
                            self.lent.push(global);
                            value
                        }
                        Root::Local(_) => crate::places::take(self.root(root)?, &keys, &names)?,
                    };
                    self.keys = keys;
                    self.stack.push(value);
                }
                Op::PlaceSet(at, _) => {
                    let mut value = self.pop()?;
                    if self.outdated() {
                        value = self.arrive(value);
                    }
                    let (root, keys) = self.place(at)?;
                    if LAW && let Root::Global(global) = root {
                        self.law_keeps_state(global)?;
                    }
                    let names = Arc::clone(&self.interner);
                    crate::places::put(self.root(root)?, &keys, value, &names)?;
                    if let Root::Global(global) = root {
                        self.lent.retain(|g| *g != global);
                    }
                    self.keys = keys;
                }
                Op::PlaceSetIt(at) => {
                    let mut value = self.pop()?;
                    if self.outdated() {
                        value = self.arrive(value);
                    }
                    let (root, keys) = self.place(at)?;
                    if LAW && let Root::Global(global) = root {
                        self.law_keeps_state(global)?;
                    }
                    let names = Arc::clone(&self.interner);
                    // What the place holds is replaced. Most often it is the array of the last
                    // round, and dropping it first leaves the iterator as the only owner.
                    drop(crate::places::take(self.root(root)?, &keys, &names)?);
                    let array = self.set_element(value)?;
                    crate::places::put(self.root(root)?, &keys, array, &names)?;
                    self.keys = keys;
                }
                Op::StoreGlobal(s) => {
                    if LAW {
                        self.law_keeps_state(s)?;
                    }
                    let mut v = self.pop()?;
                    if self.outdated() {
                        v = self.arrive(v);
                    }
                    self.lent.retain(|g| *g != s);
                    self.broken.retain(|g| *g != s);
                    self.globals.insert(s, v);
                }
                Op::Move(dst, src) => {
                    let base = self.locals_base();
                    let v = self
                        .locals
                        .get(base + src as usize)
                        .cloned()
                        .unwrap_or(Value::Null);
                    let idx = base + dst as usize;
                    if idx >= self.locals.len() {
                        self.locals.resize(idx + 1, Value::Null);
                    }
                    self.locals[idx] = v;
                }
                Op::Add => self.bin_add()?,
                Op::Sub => self.bin_num("-", i64::wrapping_sub, |a, b| a - b)?,
                Op::Mul => self.bin_num("*", i64::wrapping_mul, |a, b| a * b)?,
                Op::Div => self.div_rem(false)?,
                Op::Rem => self.div_rem(true)?,
                Op::BitAnd => {
                    let (a, b) = self.pop_ints("&")?;
                    self.stack.push(Value::Int(a & b));
                }
                Op::BitOr => {
                    let (a, b) = self.pop_ints("|")?;
                    self.stack.push(Value::Int(a | b));
                }
                Op::BitXor => {
                    let (a, b) = self.pop_ints("^")?;
                    self.stack.push(Value::Int(a ^ b));
                }
                Op::Shl => {
                    let (a, b) = self.pop_ints("<<")?;
                    self.stack.push(Value::Int(a.wrapping_shl((b as u32) & 63)));
                }
                Op::Shr => {
                    let (a, b) = self.pop_ints(">>")?;
                    self.stack.push(Value::Int(a.wrapping_shr((b as u32) & 63)));
                }
                Op::UShr => {
                    let (a, b) = self.pop_ints(">>>")?;
                    let a = a as u64;
                    self.stack
                        .push(Value::Int((a.wrapping_shr((b as u32) & 63)) as i64));
                }
                Op::BitNot => {
                    let a = self.pop()?;
                    numeric_operands("~", &Value::Int(0), &a)?;
                    self.stack.push(Value::Int(!a.as_int()));
                }
                Op::AddImm(imm) => {
                    let a = self.pop()?;
                    self.stack.push(match a {
                        Value::Int(n) => Value::Int(n.wrapping_add(imm)),
                        other => add_values(&other, &Value::Int(imm))?,
                    });
                }
                Op::SubImm(imm) => {
                    let a = self.pop()?;
                    numeric_operands("-", &a, &Value::Int(imm))?;
                    self.stack.push(match a {
                        Value::Float(f) => Value::Float(f - imm as f64),
                        other => Value::Int(other.as_int().wrapping_sub(imm)),
                    });
                }
                Op::MulImm(imm) => {
                    let a = self.pop()?;
                    if !matches!(a, Value::Duration(_)) {
                        numeric_operands("*", &a, &Value::Int(imm))?;
                    }
                    self.stack.push(match a {
                        Value::Duration(ns) => Value::Duration(ns.wrapping_mul(imm)),
                        Value::Float(f) => Value::Float(f * imm as f64),
                        other => Value::Int(other.as_int().wrapping_mul(imm)),
                    });
                }
                Op::Hold(held, absent) => {
                    if let Some(v) = self.stack.last_mut() {
                        hold(v, held, absent, &self.interner)?;
                    }
                }
                Op::ToFloat => {
                    if let Some(v) = self.stack.last_mut()
                        && let Value::Int(n) = *v
                    {
                        *v = Value::Float(n as f64);
                    }
                }
                Op::Neg => {
                    let v = self.pop()?;
                    self.stack.push(match v {
                        Value::Int(n) => Value::Int(n.wrapping_neg()),
                        Value::Float(f) => Value::Float(-f),
                        Value::Duration(ns) => Value::Duration(ns.wrapping_neg()),
                        other => {
                            numeric_operands("-", &Value::Int(0), &other)?;
                            Value::Int(other.as_int().wrapping_neg())
                        }
                    });
                }
                Op::Not => {
                    let v = self.pop()?;
                    self.stack.push(Value::Bool(!v.as_bool()));
                }
                Op::Eq => {
                    let b = self.pop()?;
                    let a = self.pop()?;
                    self.stack.push(Value::Bool(Value::truthy_eq(&a, &b)));
                }
                Op::Ne => {
                    let b = self.pop()?;
                    let a = self.pop()?;
                    self.stack.push(Value::Bool(!Value::truthy_eq(&a, &b)));
                }
                Op::Lt => self.cmp("<", Ordering::is_lt)?,
                Op::Le => self.cmp("<=", Ordering::is_le)?,
                Op::Gt => self.cmp(">", Ordering::is_gt)?,
                Op::Ge => self.cmp(">=", Ordering::is_ge)?,
                Op::And => {
                    let b = self.pop()?;
                    let a = self.pop()?;
                    self.stack.push(Value::Bool(a.as_bool() && b.as_bool()));
                }
                Op::OrLog => {
                    let b = self.pop()?;
                    let a = self.pop()?;
                    self.stack.push(Value::Bool(a.as_bool() || b.as_bool()));
                }
                Op::Jump(t) => self.jump::<LAW>(t),
                Op::JumpIfFalse(t) => {
                    let v = self.pop()?;
                    if !v.as_bool() {
                        self.jump::<LAW>(t);
                    }
                }
                Op::JumpIfTrue(t) => {
                    let v = self.pop()?;
                    if v.as_bool() {
                        self.jump::<LAW>(t);
                    }
                }
                Op::JumpIfLt(t) => {
                    let b = self.pop()?;
                    let a = self.pop()?;
                    if cmp_values("<", &a, &b, Ordering::is_lt)? {
                        self.jump::<LAW>(t);
                    }
                }
                Op::JumpIfGe(t) => {
                    let b = self.pop()?;
                    let a = self.pop()?;
                    if cmp_values(">=", &a, &b, Ordering::is_ge)? {
                        self.jump::<LAW>(t);
                    }
                }
                Op::JumpIfEq(t) => {
                    let b = self.pop()?;
                    let a = self.pop()?;
                    if Value::truthy_eq(&a, &b) {
                        self.jump::<LAW>(t);
                    }
                }
                Op::JumpIfNe(t) => {
                    let b = self.pop()?;
                    let a = self.pop()?;
                    if !Value::truthy_eq(&a, &b) {
                        self.jump::<LAW>(t);
                    }
                }
                Op::Call(idx, arity) => {
                    self.call_fn(idx as usize, arity, Vec::new())?;
                    self.at_entry();
                }
                Op::CallMut(idx, arity, wb_id) => {
                    let wbs = self
                        .chunk
                        .mut_writebacks
                        .get(wb_id as usize)
                        .cloned()
                        .unwrap_or_default();
                    self.call_fn(idx as usize, arity, wbs)?;
                    self.at_entry();
                }
                Op::MakeFn(idx) => self.stack.push(Value::Func(idx)),
                Op::MakeClosure(idx, n) => {
                    let mut env = Vec::with_capacity(n as usize);
                    for _ in 0..n {
                        env.push(self.pop()?);
                    }
                    env.reverse();
                    self.stack.push(Value::Closure {
                        fn_idx: idx,
                        env: env.into(),
                    });
                }
                Op::CallValue(arity) => {
                    self.call_value(arity)?;
                    self.at_entry();
                }
                Op::CallHost(name, arity) => self.call_host(name, arity)?,
                Op::Return => {
                    let scopes = self.call_frames.last().map_or(0, |f| f.scope_depth);
                    while self.scope_stack.len() > scopes {
                        self.leave_scope()?;
                    }
                    let ret = self.stack.pop().unwrap_or(Value::Null);
                    if let Some(frame) = self.call_frames.pop() {
                        let writebacks: Vec<(u16, Value)> = frame
                            .writebacks
                            .iter()
                            .map(|(slot, param_idx)| {
                                (
                                    *slot,
                                    self.locals
                                        .get(frame.locals_base + *param_idx as usize)
                                        .cloned()
                                        .unwrap_or(Value::Null),
                                )
                            })
                            .collect();
                        // `@` arguments go back to the caller, who may not want them.
                        let _lent = if DROPS {
                            self.take_lent(&frame)
                        } else {
                            Vec::new()
                        };
                        self.stack.truncate(frame.stack_base);
                        self.iter_stack.truncate(frame.iter_depth);
                        self.locals.truncate(frame.locals_base);
                        let crossed = self.come_back();
                        let ret = if crossed { self.arrive(ret) } else { ret };
                        if frame.return_ip == usize::MAX {
                            return Ok(ret);
                        }
                        self.ip = frame.return_ip;
                        let base = self.locals_base();
                        for (slot, val) in writebacks {
                            let val = if crossed { self.arrive(val) } else { val };
                            let idx = base + slot as usize;
                            if idx >= self.locals.len() {
                                self.locals.resize(idx + 1, Value::Null);
                            }
                            self.locals[idx] = val;
                        }
                        self.stack.push(ret);
                    } else if let Some(next) = self.next_test_entry() {
                        // `return` inside a `test` block ends that test only.
                        self.stack.clear();
                        self.iter_stack.clear();
                        self.ip = next;
                    } else {
                        return Ok(ret);
                    }
                }
                Op::Pop => {
                    let _ = self.pop()?;
                }
                Op::Dup => {
                    let v = self.stack.last().cloned().unwrap_or(Value::Null);
                    self.stack.push(v);
                }
                Op::MakeArray(n) => {
                    let mut arr = Vec::with_capacity(n as usize);
                    for _ in 0..n {
                        arr.push(self.pop()?);
                    }
                    arr.reverse();
                    self.stack.push(list_of(arr));
                }
                Op::MakeMap(n) => {
                    let entries = self.pop_entries(n as usize)?;
                    self.stack.push(Value::Map(entries.into()));
                }
                Op::MakeStruct(name, n) => {
                    let mut fields = Fields::from(self.pop_entries(n as usize)?);
                    let label = name.map(|name| self.names.label(name, &self.interner));
                    if DROPS
                        && let Some(name) = name
                        && let Some(kind) = self.chunk.drops.kind(name, None)
                    {
                        fields = fields.of_kind(kind, self.sched.program);
                    }
                    self.stack.push(Value::Struct { label, fields });
                }
                Op::MakeSum {
                    name,
                    variant,
                    tag,
                    n_fields,
                } => {
                    let mut fields = Fields::from(self.pop_entries(n_fields as usize)?);
                    let case = self.names.case(name, variant, &self.interner);
                    if DROPS && let Some(kind) = self.chunk.drops.kind(name, Some(tag)) {
                        fields = fields.of_kind(kind, self.sched.program);
                    }
                    self.stack.push(Value::Sum { tag, case, fields });
                }
                Op::IsVariant(tag) => {
                    let v = self.pop()?;
                    let ok = match v {
                        Value::Sum { tag: t, .. } => t == tag,
                        Value::Int(n) => n == i64::from(tag),
                        _ => false,
                    };
                    self.stack.push(Value::Bool(ok));
                }
                Op::SumTag => {
                    let v = self.pop()?;
                    let tag = match v {
                        Value::Sum { tag, .. } => i64::from(tag),
                        Value::Int(n) => n,
                        _ => 0,
                    };
                    self.stack.push(Value::Int(tag));
                }
                Op::GetField(f) => {
                    let base = self.pop()?;
                    self.stack.push(field_value(base, self.interner.resolve(f)));
                }
                Op::TakeField(slot, f) => {
                    let at = self.locals_base() + slot as usize;
                    let key = self.interner.resolve(f);
                    let place = self.locals.get_mut(at);
                    let v = place.map_or(Value::Null, |v| take_field(v, key));
                    self.stack.push(v);
                }
                Op::SetField(f) => {
                    let value = self.pop()?;
                    let mut base = self.pop()?;
                    set_field_value(&mut base, self.interner.resolve(f), value)?;
                    // Leave updated aggregate on the stack (for write-back).
                    self.stack.push(base);
                }
                Op::IndexGet => {
                    let idx = self.pop()?;
                    let base = self.pop()?;
                    self.stack.push(index_get_value(base, &idx)?);
                }
                Op::LoadSliceUnchecked => {
                    let idx = self.pop()?;
                    let base = self.pop()?;
                    self.stack.push(index_get_value(base, &idx)?);
                }
                Op::IndexSet => {
                    let value = self.pop()?;
                    let idx = self.pop()?;
                    let mut base = self.pop()?;
                    index_set_value(&mut base, &idx, value)?;
                    self.stack.push(base);
                }
                Op::StoreSliceUnchecked => {
                    let value = self.pop()?;
                    let idx = self.pop()?;
                    let mut base = self.pop()?;
                    index_set_value(&mut base, &idx, value)?;
                    self.stack.push(base);
                }
                Op::LoopStep {
                    counter,
                    limit,
                    body,
                } => {
                    let base = self.locals_base();
                    let cidx = base + counter as usize;
                    let lidx = base + limit as usize;
                    if cidx >= self.locals.len() {
                        self.locals.resize(cidx + 1, Value::Null);
                    }
                    let cur = self.locals[cidx].as_int().wrapping_add(1);
                    self.locals[cidx] = Value::Int(cur);
                    let lim = self
                        .locals
                        .get(lidx)
                        .cloned()
                        .unwrap_or(Value::Null)
                        .as_int();
                    if cur < lim {
                        self.jump::<LAW>(body);
                    }
                }
                Op::MakeRange => {
                    let end = self.pop()?.as_int();
                    let start = self.pop()?.as_int();
                    self.stack.push(Value::Range { start, end });
                }
                Op::IterBegin => {
                    let coll = self.pop()?;
                    if LAW {
                        self.law_only_looks_at(Some(&coll), "uses a channel")?;
                    }
                    let mut iter = IterState::default();
                    match coll {
                        Value::Chan(c) => {
                            iter.chan = Some(c);
                            iter.items = Value::Array(Default::default());
                        }
                        Value::Range { start, end } => iter.range = Some((start, end, start)),
                        list @ (Value::Array(_) | Value::ArrayF64(_) | Value::ArrayI64(_)) => {
                            iter.items = list;
                        }
                        Value::Bytes(b) => {
                            let ints = b.iter().map(|x| i64::from(*x));
                            iter.items = Value::ArrayI64(Arc::new(ints.collect()));
                        }
                        Value::Str(s) => {
                            let chars = s.chars().map(|c| Value::Str(Text::of_char(c)));
                            iter.items = Value::Array(chars.collect());
                        }
                        Value::Map(m)
                        | Value::Struct {
                            label: None,
                            fields: m,
                            ..
                        } => {
                            let mut keys: Vec<_> = m.keys().collect();
                            keys.sort_unstable();
                            let keys = keys.into_iter().map(|key| Value::Str(key.into())).collect();
                            iter.items = Value::Array(keys);
                        }
                        Value::ExtSlice(slice) => iter.ext = Some((slice, 0)),
                        other => {
                            return Err(VmError::Runtime(format!(
                                "cannot loop over {}",
                                crate::traits::kind(Some(&other))
                            )));
                        }
                    }
                    self.iter_stack.push(iter);
                }
                Op::IterPop => {
                    let _ = self.iter_stack.pop();
                }
                Op::IterNext(done) => {
                    let mut received = false;
                    let jump = if let Some(it) = self.iter_stack.last_mut() {
                        if let Some(ch) = it.chan.clone() {
                            match ch.recv() {
                                Some(v) => {
                                    received = true;
                                    it.items = Value::Array(vec![v].into());
                                    false
                                }
                                None => {
                                    self.iter_stack.pop();
                                    true
                                }
                            }
                        } else if let Some((slice, at)) = &it.ext {
                            if *at >= slice.len {
                                self.iter_stack.pop();
                                true
                            } else {
                                false
                            }
                        } else if let Some((cur, end, _)) = it.range {
                            if cur >= end {
                                self.iter_stack.pop();
                                true
                            } else {
                                false
                            }
                        } else if it.index >= crate::traits::list_len(&it.items) {
                            self.iter_stack.pop();
                            true
                        } else {
                            false
                        }
                    } else {
                        true
                    };
                    if jump {
                        self.ip = done as usize;
                    }
                    if received && self.live.is_some() {
                        self.arrive_in_loop();
                    }
                }
                Op::PushIt => {
                    let v = if let Some(it) = self.iter_stack.last_mut() {
                        if it.chan.is_some() {
                            // What `IterNext` received.
                            it.index += 1;
                            match &mut it.items {
                                Value::Array(items) => items.pop(),
                                _ => None,
                            }
                            .unwrap_or_default()
                        } else if let Some((slice, at)) = it.ext.as_mut() {
                            let element = slice.element_at(*at).unwrap_or_default();
                            *at += 1;
                            it.index = *at;
                            element
                        } else if let Some((cur, _end, start)) = it.range.as_mut() {
                            let v = Value::Int(*cur);
                            *cur += 1;
                            it.index = (*cur - *start) as usize;
                            v
                        } else {
                            let v = it.at(it.index);
                            it.index += 1;
                            v
                        }
                    } else {
                        Value::Null
                    };
                    self.stack.push(v);
                }
                Op::PushIndex => {
                    let idx = self
                        .iter_stack
                        .last()
                        .map(|it| it.index.saturating_sub(1) as i64)
                        .unwrap_or(0);
                    self.stack.push(Value::Int(idx));
                }
                Op::IterSetIt => {
                    let value = self.pop()?;
                    let array = self.set_element(value)?;
                    self.stack.push(array);
                }
                Op::IsAbsent => {
                    let absent = self.stack.last().map(Value::is_absent).unwrap_or(true);
                    self.stack.push(Value::Bool(absent));
                }
                Op::IsFn => {
                    let top = self.stack.last();
                    let function = matches!(top, Some(Value::Func(_) | Value::Closure { .. }));
                    self.stack.push(Value::Bool(function));
                }
                Op::OrElse => {
                    let v = self.pop()?;
                    let unwrapped = match v {
                        Value::Optional(Some(inner)) => *inner,
                        Value::Optional(None) => Value::Null,
                        Value::Error(_) => Value::Null,
                        other => other,
                    };
                    self.stack.push(unwrapped);
                }
                Op::Fail => {
                    let msg = self.pop()?.as_str();
                    self.stack.push(Value::Error(msg.into()));
                }
                Op::Panic => {
                    let msg = self.pop()?.as_str();
                    return Err(VmError::Panic(msg.to_string()));
                }
                Op::AssertEq => {
                    let right = self.pop()?;
                    let left = self.pop()?;
                    if !crate::traits::assert_equal(&left, &right) {
                        let [left, right] = [left, right].map(|v| crate::traits::debug(&v));
                        return Err(VmError::AssertFailed { left, right });
                    }
                    // One in a claim says nothing about what the law asserts.
                    if !LAW || self.law.as_ref().is_none_or(|law| law.looks == 0) {
                        self.tests_passed.fetch_add(1, atomic::Ordering::Relaxed);
                    }
                    self.stack.push(Value::Bool(true));
                }
                Op::ClaimBegin | Op::ClaimEnd(_) => {}
                Op::LookBegin => {
                    if let Some(law) = &mut self.law {
                        if law.looks == 0 {
                            law.looked_from = law.buffers.count();
                        }
                        law.looks += 1;
                    }
                }
                Op::LookEnd => {
                    if let Some(law) = &mut self.law {
                        law.looks = law.looks.saturating_sub(1);
                        if law.looks == 0 {
                            law.look_made.clear();
                            // The buffers of the program have the numbers that they have without
                            // it. Tasks may have made some meanwhile.
                            if Arc::strong_count(&law.buffers) == 1 {
                                law.buffers.end_after(law.looked_from, self.host.as_deref());
                            }
                        }
                    }
                }
                Op::Invariant(text) => {
                    if !self.pop()?.as_bool() {
                        let text = self.chunk.consts[text as usize].as_str();
                        return Err(VmError::Panic(format!("`#{text}` is false")));
                    }
                }
                Op::Decreases => {
                    self.pop()?;
                }
                Op::Print => {
                    let v = self.pop()?;
                    if LAW {
                        self.law_print(v.to_string());
                    } else {
                        self.print_line(v.to_string())?;
                    }
                    self.stack.push(Value::Null);
                }
                Op::ScopeEnter => {
                    self.scope_stack.push(Vec::new());
                }
                Op::ScopeExit => self.leave_scope()?,
                Op::Spawn(idx) => {
                    if LAW {
                        self.law_only_looks(|| "starts a task".into())?;
                    }
                    let handle = self.spawn_thunk(idx as usize)?;
                    if let Some(scope) = self.scope_stack.last_mut() {
                        scope.push(handle.clone());
                    }
                    self.stack.push(Value::Task(handle));
                }
                Op::Await => {
                    let v = self.pop()?;
                    if LAW && matches!(v, Value::Task(_)) {
                        self.law_only_looks(|| "waits for a task".into())?;
                    }
                    let result = match v {
                        Value::Task(t) => {
                            let v = self.wait_for(&t)?;
                            self.arrive(v)
                        }
                        other => other,
                    };
                    self.stack.push(result);
                }
                Op::ChanNew => {
                    let cap = self.pop()?.as_int().max(1) as usize;
                    let channel = Value::Chan(Channel::with_capacity(cap));
                    if LAW {
                        self.law_makes(&channel);
                    }
                    self.stack.push(channel);
                }
                Op::ChanSend => {
                    if LAW {
                        let channel = self.stack.iter().rev().nth(1);
                        self.law_only_looks_at(channel, "uses a channel")?;
                    }
                    let val = self.pop()?;
                    let ch = self.pop()?;
                    match ch {
                        Value::Chan(c) => self.stack.push(Value::Bool(c.send(val).is_ok())),
                        _ => self.stack.push(Value::Bool(false)),
                    }
                }
                Op::ChanTrySend => {
                    if LAW {
                        let channel = self.stack.iter().rev().nth(1);
                        self.law_only_looks_at(channel, "uses a channel")?;
                    }
                    let val = self.pop()?;
                    let sent = match self.pop()? {
                        Value::Chan(c) => c.try_send(val).is_ok(),
                        _ => false,
                    };
                    self.stack.push(Value::Bool(sent));
                }
                Op::ChanRecv => {
                    if LAW {
                        let channel = self.stack.iter().rev().nth(0);
                        self.law_only_looks_at(channel, "uses a channel")?;
                    }
                    let ch = self.pop()?;
                    let v = match ch {
                        Value::Chan(c) => self.arrive(c.recv().unwrap_or(Value::Null)),
                        _ => Value::Null,
                    };
                    self.stack.push(v);
                }
                Op::ChanTryRecv => {
                    if LAW {
                        let channel = self.stack.iter().rev().nth(0);
                        self.law_only_looks_at(channel, "uses a channel")?;
                    }
                    let ch = self.pop()?;
                    let v = match ch {
                        Value::Chan(c) => self.arrive(c.try_recv().unwrap_or(Value::Null)),
                        _ => Value::Null,
                    };
                    self.stack.push(v);
                }
                Op::ChanClose => {
                    if LAW {
                        let channel = self.stack.iter().rev().nth(0);
                        self.law_only_looks_at(channel, "uses a channel")?;
                    }
                    let ch = self.pop()?;
                    if let Value::Chan(c) = ch {
                        c.close();
                    }
                    self.stack.push(Value::Null);
                }
                Op::SharedNew => {
                    let v = self.pop()?;
                    let shared = match v {
                        Value::Int(n) => Value::SharedInt(Arc::new(SharedInt::new(n))),
                        other => Value::Shared(Arc::new(SharedCell::new(other))),
                    };
                    if LAW {
                        self.law_makes(&shared);
                    }
                    self.stack.push(shared);
                }
                Op::SharedLoad => {
                    let v = self.pop()?;
                    let out = match v {
                        Value::SharedInt(s) => Value::Int(s.load()),
                        Value::Shared(s) => self.arrive(s.load()),
                        other => other,
                    };
                    self.stack.push(out);
                }
                Op::SharedAdd => {
                    if LAW {
                        let cell = self.stack.iter().rev().nth(1);
                        self.law_only_looks_at(cell, "changes a `shared` cell")?;
                    }
                    let delta = self.pop()?;
                    let cell = self.pop()?;
                    match cell {
                        Value::SharedInt(s) => {
                            let prev = s.fetch_add(delta.as_int());
                            self.stack
                                .push(Value::Int(prev.wrapping_add(delta.as_int())));
                        }
                        Value::Shared(s) if crate::own::reaches(&delta, &s) => {
                            return Err(VmError::Runtime(
                                "a shared cell cannot hold itself".into(),
                            ));
                        }
                        Value::Shared(s) => {
                            let sum = s.with_mut(|cur| {
                                let held = std::mem::take(cur);
                                match append(held, &delta) {
                                    Ok(sum) => {
                                        *cur = sum;
                                        Ok(cur.clone())
                                    }
                                    Err((held, e)) => {
                                        *cur = held;
                                        Err(e)
                                    }
                                }
                            })?;
                            self.stack.push(sum);
                        }
                        other => {
                            return Err(VmError::Runtime(format!(
                                "`@x += …` adds to a `shared` cell, not to {}",
                                crate::traits::kind(Some(&other))
                            )));
                        }
                    }
                }
                Op::MakeDuration(unit) => {
                    let v = self.pop()?.as_float();
                    let ns = match unit {
                        0 => (v * 1_000_000.0) as i64,     // ms
                        1 => (v * 1_000.0) as i64,         // us
                        2 => (v * 1_000_000_000.0) as i64, // s
                        _ => v as i64,
                    };
                    self.stack.push(Value::Duration(ns));
                }
                // The iterations run in order here; native code may split them up.
                Op::ParEachBegin(_) => {}
                Op::SelectWhen(n) => {
                    let n = n as usize;
                    let mut kinds = Vec::with_capacity(n);
                    let mut vals = Vec::with_capacity(n);
                    for _ in 0..n {
                        vals.push(self.pop()?);
                        kinds.push(self.pop()?);
                    }
                    kinds.reverse();
                    vals.reverse();
                    let mut arms = Vec::with_capacity(n);
                    for (kind, value) in kinds.iter().zip(vals) {
                        if LAW {
                            self.law_only_looks_at(Some(&value), "uses a channel")?;
                        }
                        arms.push(match (kind.as_int(), value) {
                            (0, Value::Chan(channel)) => SelectArm::Recv(channel),
                            (0, other) => {
                                return Err(VmError::Runtime(format!(
                                    "select needs a channel, found {}",
                                    crate::traits::kind(Some(&other))
                                )));
                            }
                            (1, time) => SelectArm::After(duration_from_value(&time)),
                            _ => SelectArm::Else,
                        });
                    }
                    let selected = select(&arms);
                    let (idx, value) = (selected.index, selected.value.unwrap_or(Value::Null));
                    let value = self.arrive(value);
                    self.stack
                        .push(Value::Array(vec![Value::Int(idx as i64), value].into()));
                }
            }
        }
    }

    /// Start the function `idx` as a task. It gets a copy of the locals and globals it can
    /// see here, so the two sides share nothing but channels and `shared` cells.
    fn spawn_thunk(&mut self, idx: usize) -> VmResult<TaskHandle> {
        let (chunk, live) = self.follow_too(idx)?;
        let func = chunk
            .functions
            .get(idx)
            .ok_or_else(|| VmError::Runtime(format!("bad spawn thunk {idx}")))?;
        let parent = &self.locals[self.locals_base()..];
        let mut locals = match &func.captures {
            None => parent.to_vec(),
            // The rest is none of its business, and it must not keep it alive.
            Some(captures) => {
                let captured = |slot| captures.contains(&(slot as u16));
                let copies = parent.iter().enumerate();
                copies
                    .map(|(at, v)| if captured(at) { v.clone() } else { Value::Null })
                    .collect()
            }
        };
        locals.resize(locals.len().max(func.local_count as usize), Value::Null);
        let names = Arc::clone(&self.interner);
        let sched = Arc::clone(&self.sched);
        let globals = self.globals.clone();
        let host = self.host.clone();
        let output = self.output.clone();
        let tests_passed = Arc::clone(&self.tests_passed);
        let is_quiet = self.is_quiet;
        let law = self.law.as_ref().map(|l| Box::new(l.for_task()));
        let hot = self.hot.as_ref().map(|h| Box::new(h.for_task()));
        Ok(self.sched.spawn_job(move |task| {
            let mut vm = Vm::with_code(chunk, names, sched);
            vm.globals = globals;
            vm.host = host;
            vm.output = output;
            vm.tests_passed = tests_passed;
            vm.is_quiet = is_quiet;
            vm.law = law;
            vm.hot = hot;
            vm.live = live.map(Box::new);
            let outer = vm
                .drops()
                .then(|| fields::enter(vm.sched.program))
                .flatten();
            let result = guarded(|| {
                let mut result = vm.run_task(idx, locals).map_err(|e| vm.failure(e));
                if vm.drops()
                    && let Err(e) = vm.let_go()
                {
                    result = result.and_then(|_| Err(vm.failure(e)));
                }
                if let (Some(law), Err(failed)) = (&vm.law, &result) {
                    let _ = law.fault.set(format!("{:?}", failed.error));
                }
                result
            });
            task.complete(result);
            // If nobody can ask for the result any more, it went away here.
            if vm.drops() {
                report(vm.run_drops());
            }
            if let Some(outer) = outer {
                fields::leave(outer);
            }
        }))
    }

    /// At the end of a task, also of one that failed: release everything that it holds.
    fn let_go(&mut self) -> VmResult<()> {
        self.clear();
        self.run_drops()?;
        for at in 0..self.chunk.drops.globals.len() {
            drop(self.globals.remove(&self.chunk.drops.globals[at]));
        }
        self.run_drops()
    }

    fn run_task(&mut self, idx: usize, locals: Vec<Value>) -> VmResult<Value> {
        self.locals = locals;
        self.call_frames.push(CallFrame {
            function: idx,
            return_ip: usize::MAX,
            locals_base: 0,
            writebacks: Vec::new(),
            iter_depth: 0,
            stack_base: 0,
            scope_depth: 0,
        });
        self.ip = self.chunk.functions[idx].entry as usize;
        self.at_entry();
        self.dispatch_safe()
    }

    /// The task's value. Its error becomes an error here, with the task's trace.
    fn wait_for(&mut self, task: &TaskHandle) -> VmResult<Value> {
        task.await_result().map_err(|e| {
            self.task_trace = e.trace;
            e.error
        })
    }

    /// Wait for every task of the innermost scope, then report the first that failed.
    fn leave_scope(&mut self) -> VmResult<()> {
        let tasks = self.scope_stack.pop().unwrap_or_default();
        let mut outcome = Ok(());
        for task in &tasks {
            let result = self.wait_for(task);
            if outcome.is_ok() {
                outcome = result.map(drop);
            }
        }
        outcome
    }

    fn call_fn(&mut self, idx: usize, arity: u8, writebacks: Vec<(u16, u16)>) -> VmResult<()> {
        self.go_to(idx, usize::from(arity))?;
        let func = self
            .chunk
            .functions
            .get(idx)
            .ok_or_else(|| VmError::Runtime(format!("bad function index {idx}")))?
            .clone();
        let mut args = Vec::with_capacity(arity as usize);
        for _ in 0..arity {
            args.push(self.pop()?);
        }
        args.reverse();
        let locals_base = self.locals.len();
        self.locals.extend(args);
        while self.locals.len() < locals_base + func.local_count as usize {
            self.locals.push(Value::Null);
        }
        check_call_depth(self.call_frames.len())?;
        self.call_frames.push(CallFrame {
            function: idx,
            return_ip: self.ip,
            locals_base,
            writebacks,
            iter_depth: self.iter_stack.len(),
            stack_base: self.stack.len(),
            scope_depth: self.scope_stack.len(),
        });
        self.ip = func.entry as usize;
        Ok(())
    }

    /// The `@` arguments of a call that is about to end.
    fn take_lent(&mut self, frame: &CallFrame) -> Vec<Value> {
        let function = self.chunk.functions.get(frame.function);
        let params = function.map_or(&[][..], |f| &f.mut_params);
        let lent = params.iter().enumerate().filter(|(_, lent)| **lent);
        lent.filter_map(|(i, _)| {
            self.locals
                .get_mut(frame.locals_base + i)
                .map(std::mem::take)
        })
        .collect()
    }

    /// A function value takes as many arguments as it declares, after what it captured.
    fn takes(&self, function: u16, captured: usize, given: usize) -> VmResult<()> {
        let Some(f) = self.chunk.functions.get(usize::from(function)) else {
            return Ok(());
        };
        let wants = usize::from(f.arity).saturating_sub(captured);
        if wants == given {
            return Ok(());
        }
        Err(VmError::Runtime(format!(
            "this function takes {wants} argument{}, not {given}",
            if wants == 1 { "" } else { "s" }
        )))
    }

    fn call_value(&mut self, arity: u8) -> VmResult<()> {
        let mut args = Vec::with_capacity(arity as usize);
        for _ in 0..arity {
            args.push(self.pop()?);
        }
        args.reverse();
        let callable = self.pop()?;
        match callable {
            Value::Func(idx) => {
                self.takes(idx, 0, args.len())?;
                self.stack.extend(args);
                self.call_fn(idx as usize, arity, Vec::new())
            }
            Value::Closure { fn_idx, env } => {
                self.takes(fn_idx, env.len(), args.len())?;
                let taken = env.len() + args.len();
                self.stack.extend(env.iter().cloned());
                self.stack.extend(args);
                self.go_to(usize::from(fn_idx), taken)?;
                let func = self
                    .chunk
                    .functions
                    .get(fn_idx as usize)
                    .ok_or_else(|| VmError::Runtime(format!("bad closure index {fn_idx}")))?
                    .clone();
                let locals_base = self.locals.len();
                let first = self.stack.len() - taken;
                self.locals.extend(self.stack.drain(first..));
                while self.locals.len() < locals_base + func.local_count as usize {
                    self.locals.push(Value::Null);
                }
                check_call_depth(self.call_frames.len())?;
                self.call_frames.push(CallFrame {
                    function: usize::from(fn_idx),
                    return_ip: self.ip,
                    locals_base,
                    writebacks: Vec::new(),
                    iter_depth: self.iter_stack.len(),
                    stack_base: self.stack.len(),
                    scope_depth: self.scope_stack.len(),
                });
                self.ip = func.entry as usize;
                Ok(())
            }
            other => Err(VmError::Runtime(format!(
                "CallValue on non-callable: {other:?}"
            ))),
        }
    }

    /// `host.sys_attempt(work)`: how a call of `work` ends. Nothing that it prints is shown.
    fn attempt(&mut self, work: Value) -> &'static str {
        let (idx, args) = match work {
            Value::Func(idx) => (idx, Vec::new()),
            Value::Closure { fn_idx, env } => (fn_idx, env.to_vec()),
            _ => return "!",
        };
        let was_quiet = std::mem::replace(&mut self.is_quiet, true);
        let result = self.call_index(usize::from(idx), args);
        self.is_quiet = was_quiet;
        match result {
            Ok(value) if value.as_bool() => "",
            Ok(_) => "-",
            Err(_) => "!",
        }
    }

    /// `host.sys_byte_at(text, i)` and `host.sys_byte_len(text)`, which a scanner calls for every
    /// byte: without a list of arguments and without a search for the function.
    fn read_text(&self, name: SymId, arity: u8) -> Option<Value> {
        let name = self.interner.resolve(name).strip_prefix("host.sys_byte_")?;
        let args = &self.stack[self.stack.len().checked_sub(usize::from(arity))?..];
        Some(Value::Int(match (name, args) {
            ("at", [Value::Str(text), Value::Int(at)]) => usize::try_from(*at)
                .ok()
                .and_then(|at| text.as_bytes().get(at))
                .map_or(-1, |byte| i64::from(*byte)),
            ("len", [Value::Str(text)]) => text.len() as i64,
            _ => return None,
        }))
    }

    fn call_host(&mut self, name: SymId, arity: u8) -> VmResult<()> {
        if self.law.is_none()
            && let Some(value) = self.read_text(name, arity)
        {
            self.stack.truncate(self.stack.len() - usize::from(arity));
            self.stack.push(value);
            return Ok(());
        }
        let mut args = Vec::with_capacity(arity as usize);
        for _ in 0..arity {
            args.push(self.pop()?);
        }
        args.reverse();
        let raw = self.interner.resolve(name);
        // `http.ok` / `host.fn` may be qualified; builtins match the bare name.
        let n = crate::traits::bare_name(raw);
        if let Some(value) =
            crate::traits::host_call(n, &args).or_else(|| crate::traits::intrinsic(n, &args))
        {
            self.stack.push(value);
            return Ok(());
        }
        if let ("cmp", [left, right, ..]) = (n, args.as_slice()) {
            cmp_values("with", left, right, |_| false)?;
        }
        if let ("__differ", [Value::Str(left), Value::Str(right)]) = (n, args.as_slice()) {
            let (left, right) = (left.clone(), right.clone());
            return Err(VmError::AssertFailed {
                left: left.to_string(),
                right: right.to_string(),
            });
        }
        if let ("__len" | "len" | "sys_arr_len", [value]) = (n, args.as_slice())
            && !crate::traits::has_length(value)
        {
            return Err(no_method(&[value.clone(), Value::Str("len".into())]));
        }
        if n == "__field_len" && crate::traits::intrinsic(n, &args).is_none() {
            return Err(no_method(&[args[0].clone(), Value::Str("len".into())]));
        }
        if matches!(n, "__to_int" | "__to_float") && crate::traits::intrinsic(n, &args).is_none() {
            let name = n.trim_start_matches('_').into();
            return Err(no_method(&[args[0].clone(), Value::Str(name)]));
        }
        if n == "__fits"
            && let [_, Value::Str(shape), Value::Str(name)] = args.as_slice()
        {
            let (shape, name) = (shape.clone(), name.clone());
            let value = args.swap_remove(0);
            self.stack
                .push(fitted(value, shape.as_str(), name.as_str())?);
            return Ok(());
        }
        if n == "__held_in"
            && let [_, holder, Value::Str(all)] = args.as_slice()
        {
            let all = all.clone();
            let declared = crate::shapes::declared_in(holder, all.as_str());
            let declared = declared.map_err(VmError::Runtime)?;
            let mut value = args.swap_remove(0);
            if let Some((shape, name)) = declared {
                value = fitted(value, shape, name)?;
            }
            self.stack.push(value);
            return Ok(());
        }
        if n == "__slice"
            && let Err(why) = crate::traits::slice(&args)
        {
            return Err(VmError::Runtime(why));
        }
        if let ("__uncaught", [why]) = (n, args.as_slice()) {
            return Err(VmError::Runtime(why.to_string()));
        }
        if let ("sys_attempt", [work], None) = (n, args.as_slice(), &self.law) {
            let ended = self.attempt(work.clone());
            self.stack.push(Value::Str(ended.into()));
            return Ok(());
        }
        if self.law.is_some() {
            if crate::traits::is_of_a_limit(n) {
                self.stack.push(Value::Int(0));
                return Ok(());
            }
            self.law_host_check(raw, n, &mut args)?;
            if let ("sys_arr_new" | "sys_bytes_new", Some(Value::Int(len))) = (n, args.first()) {
                let len = u64::try_from(*len).unwrap_or(0);
                self.law_made(len.saturating_mul(size_of::<Value>() as u64))?;
            }
            if matches!(n, "print" | "println") {
                self.stack.push(Value::Null);
                return Ok(());
            }
        }
        let result = match n {
            // `x = host.sys_arr_set(x, i, v)` / `x = host.sys_arr_push(x, v)`: when the result is
            // stored straight back into the local that holds the array, drop that alias so the
            // copy-on-write array is uniquely owned and mutated in place (O(1) instead of O(n)).
            _ if is_array_fn(n) => array_fn(n, args)?,
            _ => match self.host.as_ref().and_then(|h| {
                let bare = || raw.rsplit_once('.').map_or(raw, |(_, bare)| bare);
                h.call(raw, &args).or_else(|| h.call(bare(), &args))
            }) {
                Some(v) => v,
                None if n == "__no_method" => return Err(no_method(&args)),
                None => return Err(unknown_function(raw)),
            },
        };
        let result = match &self.law {
            Some(law) => law.buffers.leave(n, result),
            None => result,
        };
        if self.law.is_some() {
            self.law_made(own_bytes(&result))?;
        }
        self.stack.push(result);
        Ok(())
    }

    fn bin_add(&mut self) -> VmResult<()> {
        let b = self.pop()?;
        let a = self.pop()?;
        if self.law.is_some() {
            self.law_made(own_bytes(&a) + own_bytes(&b))?;
        }
        // `"{text}…"` begins like this. The text itself can grow, a copy would be made each time.
        if matches!((&a, &b), (Value::Str(a), Value::Str(_)) if a.is_empty()) {
            self.stack.push(b);
            return Ok(());
        }
        self.stack.push(append(a, &b).map_err(|(_, e)| e)?);
        Ok(())
    }

    fn div_rem(&mut self, rem: bool) -> VmResult<()> {
        let b = self.pop()?;
        let a = self.pop()?;
        self.stack.push(div_rem_values(&a, &b, rem)?);
        Ok(())
    }

    fn pop_ints(&mut self, op: &str) -> VmResult<(i64, i64)> {
        let b = self.pop()?;
        let a = self.pop()?;
        numeric_operands(op, &a, &b)?;
        Ok((a.as_int(), b.as_int()))
    }

    fn bin_num(
        &mut self,
        op: &str,
        int_op: fn(i64, i64) -> i64,
        float_op: fn(f64, f64) -> f64,
    ) -> VmResult<()> {
        let b = self.pop()?;
        let a = self.pop()?;
        self.stack.push(num_values(op, &a, &b, int_op, float_op)?);
        Ok(())
    }

    /// Ordered comparison; `Int` vs `Int` is exact (no lossy f64 round-trip above 2^53).
    fn cmp(&mut self, op: &str, holds: fn(Ordering) -> bool) -> VmResult<()> {
        let b = self.pop()?;
        let a = self.pop()?;
        self.stack.push(Value::Bool(cmp_values(op, &a, &b, holds)?));
        Ok(())
    }

    fn pop(&mut self) -> VmResult<Value> {
        self.stack.pop().ok_or(VmError::StackUnderflow)
    }

    /// Store the element that the innermost loop is at, and return its array.
    fn set_element(&mut self, value: Value) -> VmResult<Value> {
        let Some(it) = self.iter_stack.last_mut() else {
            return Ok(Value::Null);
        };
        // The elements of a host array have been changed where they are.
        if let Some((slice, _)) = &it.ext {
            return Ok(Value::ExtSlice(Arc::clone(slice)));
        }
        // The loop goes over the numbers that the range had, and builds the list beside them.
        if let (Some((_, end, start)), Value::Null) = (it.range, &it.items) {
            it.items = Value::Range { start, end };
        }
        let idx = it.index.saturating_sub(1);
        if it.chan.is_none() && it.ext.is_none() && idx < crate::traits::list_len(&it.items) {
            index_set_value(&mut it.items, &Value::Int(idx as i64), value)?;
        }
        Ok(it.items.clone())
    }

    /// `chunk.places[at]` with its indexes, which may be on the stack.
    fn place(&mut self, at: u32) -> VmResult<(Root, Vec<Key>)> {
        let at = at as usize;
        let mut keys = std::mem::take(&mut self.keys);
        keys.clear();
        for i in (0..self.chunk.places[at].steps.len()).rev() {
            keys.push(match self.chunk.places[at].steps[i] {
                Step::Field(name) => Key::Field(name),
                Step::Stack => Key::At(self.pop()?),
                Step::Local(slot) => {
                    let local = self.locals.get(self.locals_base() + usize::from(slot));
                    Key::At(local.cloned().unwrap_or_default())
                }
                Step::Const(value) => Key::At(self.chunk.consts[value as usize].clone()),
            });
        }
        keys.reverse();
        Ok((self.chunk.places[at].root, keys))
    }

    /// The element that a loop over a channel just received.
    fn arrive_in_loop(&mut self) {
        let Some(it) = self.iter_stack.last_mut() else {
            return;
        };
        let last = match &mut it.items {
            Value::Array(items) => items.pop(),
            _ => None,
        };
        if let Some(v) = last {
            let v = self.arrive(v);
            if let Some(it) = self.iter_stack.last_mut() {
                it.items = Value::Array(vec![v].into());
            }
        }
    }

    fn root(&mut self, root: Root) -> VmResult<&mut Value> {
        match root {
            Root::Local(slot) => {
                let at = self.locals_base() + usize::from(slot);
                if at >= self.locals.len() {
                    self.locals.resize(at + 1, Value::Null);
                }
                Ok(&mut self.locals[at])
            }
            Root::Global(global) => {
                self.check_whole(global)?;
                if !self.globals.contains_key(&global) {
                    let value = self.load_global(global)?;
                    self.globals.insert(global, value);
                }
                Ok(self.globals.entry(global).or_insert(Value::Null))
            }
        }
    }

    /// Go to `target`. Going back begins another round of a loop.
    #[inline]
    fn jump<const LAW: bool>(&mut self, target: u32) {
        let back = (target as usize) < self.ip;
        self.ip = target as usize;
        if back && !LAW {
            self.at_loop();
        }
    }

    fn locals_base(&self) -> usize {
        self.call_frames.last().map(|f| f.locals_base).unwrap_or(0)
    }
}

/// `+` joins text or arrays and adds numbers. Nothing else can be added.
/// Move the field `key` out of `place`, which is about to get a new one.
fn take_field(place: &mut Value, key: &str) -> Value {
    match place {
        Value::Struct { fields, .. } | Value::Sum { fields, .. } | Value::Map(fields) => {
            fields.get_mut(key).map(std::mem::take).unwrap_or_default()
        }
        other => field_value(other.clone(), key),
    }
}

/// Nobody waits for the outcome of a `drop` that runs after its program or task has ended.
fn report(dropped: VmResult<()>) {
    if let Err(e) = dropped {
        eprintln!("error: a `drop` method failed: {e}");
    }
}

pub(crate) fn add_values(a: &Value, b: &Value) -> VmResult<Value> {
    let joins = |v: &Value| matches!(v, Value::Str(_) | Value::Bytes(_));
    let arrays = crate::traits::is_list(a) && crate::traits::is_list(b);
    let durations = matches!((a, b), (Value::Duration(_), Value::Duration(_)));
    if !joins(a) && !joins(b) && !arrays && !durations {
        numeric_operands("+", a, b)?;
    }
    Ok(crate::traits::add(a, b))
}

/// Reject arithmetic on anything but numbers, bools and enum tags.
pub(crate) fn numeric_operands(op: &str, a: &Value, b: &Value) -> VmResult<()> {
    fn numeric(v: &Value) -> bool {
        match v {
            Value::Int(_) | Value::Float(_) | Value::Bool(_) | Value::Sum { .. } => true,
            Value::Optional(Some(inner)) => numeric(inner),
            _ => false,
        }
    }
    if numeric(a) && numeric(b) {
        return Ok(());
    }
    let kind = |v| crate::traits::kind(Some(v));
    Err(VmError::Runtime(format!(
        "cannot compute {} {op} {}",
        kind(a),
        kind(b)
    )))
}

/// `Op::Hold`: `v` reaches a place declared as `held`.
#[inline]
pub(crate) fn hold(v: &mut Value, held: Held, absent: bool, names: &Interner) -> VmResult<()> {
    let fits = match (&*v, held) {
        (Value::Int(n), Held::Float) => {
            *v = Value::Float(*n as f64);
            true
        }
        (Value::Int(_) | Value::Float(_), Held::Num(num)) => match narrowed(v, num) {
            Some(fitting) => {
                *v = fitting;
                true
            }
            None => false,
        },
        (Value::Int(_), Held::Int)
        | (Value::Float(_), Held::Float)
        | (Value::Bool(_), Held::Bool)
        | (Value::Str(_), Held::Str) => true,
        // A case without payload stands for its position.
        (Value::Sum { tag, fields, .. }, Held::Int | Held::Num(_)) if fields.is_empty() => {
            *v = Value::Int(i64::from(*tag));
            true
        }
        (Value::Struct { label: Some(l), .. }, Held::Named(name)) => **l == *names.resolve(name),
        (Value::Sum { case, .. }, Held::Named(name)) => case.name() == names.resolve(name),
        (Value::Null | Value::Optional(None) | Value::Error(_), _) => absent,
        _ => false,
    };
    if fits {
        Ok(())
    } else {
        Err(not_held(v, held, names))
    }
}

/// `value` as a place of the type `name` keeps it, which `shape` describes.
fn fitted(value: Value, shape: &str, name: &str) -> VmResult<Value> {
    crate::shapes::fit(value, shape).map_err(|(found, whole)| {
        let but = if whole { "found" } else { "but it holds" };
        let name = super_core::names::plain(name);
        VmError::Runtime(format!("expected `{name}`, {but} `{found}`"))
    })
}

/// The number `v` as a place of the type `num` keeps it; `None` if it does not fit.
pub(crate) fn narrowed(v: &Value, num: Num) -> Option<Value> {
    match (v, num) {
        (Value::Int(n), Num::F32) => Some(Value::Float(f64::from(*n as f32))),
        (Value::Float(x), Num::F32) => Some(Value::Float(f64::from(*x as f32))),
        (Value::Int(n), _) if num.has(*n) => Some(Value::Int(*n)),
        _ => None,
    }
}

#[cold]
fn not_held(v: &Value, held: Held, names: &Interner) -> VmError {
    let found = match v {
        Value::Int(n) if matches!(held, Held::Num(_)) => n.to_string(),
        Value::Struct { label: Some(l), .. } => super_core::names::plain(l).into_owned(),
        Value::Sum { case, .. } => super_core::names::plain(case.name()).into_owned(),
        _ => crate::traits::kind(Some(v)).to_owned(),
    };
    VmError::Runtime(format!(
        "expected `{}`, found `{found}`",
        held_name(held, names)
    ))
}

/// The name of the type as the source writes it.
pub(crate) fn held_name(held: Held, names: &Interner) -> std::borrow::Cow<'_, str> {
    match held {
        Held::Int => "i64".into(),
        Held::Float => "f64".into(),
        Held::Num(num) => num.name().into(),
        Held::Bool => "bool".into(),
        Held::Str => "str".into(),
        Held::Named(name) => super_core::names::plain(names.resolve(name)),
    }
}

fn no_method(args: &[Value]) -> VmError {
    let name = args.last().map(Value::to_string).unwrap_or_default();
    let on = crate::traits::kind(args.first());
    VmError::Runtime(format!("no method `{name}` on {on}"))
}

fn unknown_function(name: &str) -> VmError {
    VmError::Runtime(format!("no function or method named `{name}`"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler::Compiler;
    use super_core::{Diagnostics, Interner, SourceFile};
    use super_frontend::{Lexer, Parser, SemanticAnalyzer};

    fn run_src(src: &str) -> VmResult<Value> {
        let source = SourceFile::new("t.sr", src);
        let mut interner = Interner::new();
        let mut diags = Diagnostics::new();
        let tokens = Lexer::new(&source.text, &mut interner, &mut diags).tokenize();
        let mut parser = Parser::new(&tokens, &source.text, &mut interner, &mut diags);
        let mut module = parser.parse_module();
        super_frontend::macros::expand_module(&mut module, &mut interner, &mut diags);
        let typed = SemanticAnalyzer::new(&mut interner, &mut diags).analyze(&module);
        let chunk = Compiler::new(&mut interner, &typed, false).compile(&module);
        let mut vm = Vm::new(chunk, &interner);
        vm.run()
    }

    #[test]
    fn runs_arithmetic() {
        let src = r#"
main() {
    print(1 + 2 * 3)
}
"#;
        let v = run_src(src).expect("run");
        let _ = v;
    }

    #[test]
    fn sum_methods_and_payload_destructure() {
        let src = r#"
+Status = {
    Pending
    Paid(amount: f64)
    Failed(reason: str)

    is_ok(self) : bool {
        when self {
            Status.Failed => false
            else => true
        }
    }

    amount_or(self, fallback: f64) : f64 {
        when self {
            Status.Paid { amount } => amount
            else => fallback
        }
    }
}
main() {
    a = Status.Pending
    b = Status.Paid(49.95)
    c = Status.Failed("nope")
    #assert(a.is_ok())
    #assert(b.is_ok())
    #assert(!(c.is_ok()))
    assert_eq(b.amount_or(0.0), 49.95)
    assert_eq(a.amount_or(1.5), 1.5)
    got = 0.0
    when b {
        Status.Paid { amount: x } => got = x
        else => got = -1.0
    }
    assert_eq(got, 49.95)
}
"#;
        run_src(src).expect("sum methods + destructure");
    }

    #[test]
    fn sum_variants_construct_match_and_coerce_to_i64() {
        let out = run_capture(
            r#"
+Status = {
    Pending
    Paid(amount: f64)
    Failed(reason: str)
}

+fee(s: Status) : f64 {
    rate = 0.0
    when s {
        Status.Paid => rate = 0.02
        Status.Failed => rate = 0.5
        Status.Pending => rate = 0.0
    }
    rate
}

+main() {
    a = Status.Pending
    b = Status.Paid(49.95)
    c = Status.Failed("nope")
    print(fee(a))
    print(fee(b))
    print(fee(c))
    print(a == Status.Pending)
    print(b == 1)
    print(1 == Status.Paid(0.0))
}

test "unit variant is a tiny tagged object" {
    #assert(Status.Pending == Status.Pending)
    #assert(!(Status.Pending == Status.Failed("x")))
    #assert(Status.Paid(10.0) == Status.Paid(10.0))
}
"#,
        );
        assert_eq!(
            out,
            ["0", "0.02", "0.5", "true", "true", "true"],
            "got {out:?}"
        );
        assert_eq!(
            run_asserts(
                r#"
+Status = {
    Pending
    Paid(amount: f64)
    Failed(reason: str)
}
test "unit variant is a tiny tagged object" {
    #assert(Status.Pending == Status.Pending)
    #assert(!(Status.Pending == Status.Failed("x")))
    #assert(Status.Paid(10.0) == Status.Paid(10.0))
}
"#,
            ),
            3
        );
    }

    #[test]
    fn keep_map_sum_pipeline_filters_and_reduces() {
        let src = r#"
main() {
    scores = [10, 20, 30, 40, 50, 5, 15]
    assert_eq(scores.keep(it >= 25).map(it * 2).sum(), 240)
    assert_eq([10, 20, 30, 40].keep(it >= 25).map(it * 2).sum(), 140)
}
"#;
        run_src(src).expect("keep/map/sum pipeline");
    }

    #[test]
    fn pipeline_reduction_builtins_and_fused_map_sum() {
        let src = r#"
main() {
    xs = [1, 2, 3, 4, 5]
  assert_eq(xs.sum(), 15)
    assert_eq(xs.product(), 120)
    assert_eq(xs.min(), 1)
    assert_eq(xs.max(), 5)
    assert_eq(xs.mean(), 3.0)
    assert_eq(xs.map(it * 2).sum(), 30)
    assert_eq([2, 4, 6].sum(), 12)
    assert_eq(xs.keep(it > 3).sum(), 9)
}
"#;
        run_src(src).expect("pipeline reductions");
    }

    #[test]
    fn type_methods_static_immut_mut() {
        let src = r#"
+App = {
    n: i64 = 0
    +new(x: i64) : App => App.{n: x}
    value(self) : i64 => self.n
    bump(@self, d: i64) : i64 {
        self.n = self.n + d
        self.n
    }
}
main() {
    a = App.new(10)
    assert_eq(a.value(), 10)
    assert_eq(@a.bump(5), 15)
    assert_eq(a.value(), 15)
    assert_eq(App.bump(a, 1), 16)
}
"#;
        run_src(src).expect("type methods run");
    }

    #[test]
    fn free_fn_at_param_writeback_scalar_and_array() {
        let src = r#"
+inc(@x: i64) : i64 {
    x = x + 1
    x
}
+lcg(@rng: _) : i64 {
    v = (rng[0] * 1103515245 + 12345) % 2147483648
    rng = host.sys_arr_set(rng, 0, v)
    v
}
+add2(@a: i64, @b: i64, x: i64) : i64 {
    a = a + x
    b = b + x
    a + b
}
+bump(@keys: _, @counts: _, key: i64, add: i64) : i64 {
    if keys[0] == key {
        counts = host.sys_arr_set(counts, 0, counts[0] + add)
        return counts[0]
    }
    if keys[1] == key {
        counts = host.sys_arr_set(counts, 1, counts[1] + add)
        return counts[1]
    }
    keys = host.sys_arr_push(keys, key)
    counts = host.sys_arr_push(counts, add)
    add
}
main() {
    n = 10
    assert_eq(inc(@n), 11)
    assert_eq(n, 11)
    assert_eq(inc(@n), 12)
    assert_eq(n, 12)
    r = [10846167]
    a = lcg(@r)
    assert_eq(a, 716513476)
    assert_eq(r[0], 716513476)
    b = lcg(@r)
    #assert(b != a)
    assert_eq(r[0], b)
    x = 1
    y = 2
    assert_eq(add2(@x, @y, 10), 23)
    assert_eq(x, 11)
    assert_eq(y, 12)
    keys = [1, 2]
    counts = [10, 20]
    assert_eq(bump(@keys, @counts, 2, 5), 25)
    assert_eq(counts[1], 25)
    assert_eq(bump(@keys, @counts, 9, 3), 3)
    assert_eq(keys[2], 9)
    assert_eq(counts[2], 3)
}
"#;
        run_src(src).expect("@param writeback");
    }

    #[test]
    fn ambiguous_method_name_disambiguated_by_arity() {
        // World.has(e, name) vs Store.has(idx) share a short name; UFCS arity picks the right one.
        let src = r#"
+Store = {
    n: i64 = 0
    has(self, idx: i64) : bool => idx < self.n
}
+World = {
    st: Store = Store.{n: 1}
    has(self, e: i64, name: str) : bool {
        ensure e >= 0 else { return false }
        self.st.has(e)
    }
}
main() {
    w = World.{st: Store.{n: 3}}
    assert_eq(w.has(1, "x"), true)
    assert_eq(w.has(5, "x"), false)
}
"#;
        run_src(src).expect("arity-disambiguated has");
    }

    #[test]
    fn same_arity_methods_disambiguated_via_or_err_binding() {
        // Ipv4/Ipv6 both expose is_loopback(self); `or err` must keep the unwrapped
        // receiver type so UFCS picks the matching owner (not CallHost → Null).
        let src = r#"
Ipv4 = {
    bits: i64 = 0
    +parse(s: str) : Ipv4! => Ipv4.{bits: 127 * 16777216}
    is_loopback(self) : bool {
        if self.bits / 16777216 == 127 { return true }
        false
    }
}
Ipv6 = {
    h7: i64 = 1
    is_loopback(self) : bool {
        if self.h7 == 1 { return true }
        false
    }
}
main() {
    lo = Ipv4.parse("127.0.0.1") or err { return }
    #assert(lo.is_loopback())
    v6 = Ipv6.{h7: 1}
    #assert(v6.is_loopback())
}
"#;
        run_src(src).expect("or-err owner-aware UFCS");
    }

    /// Compile `src`, run `main`, and return every line `print`/`println` emitted.
    fn run_capture(src: &str) -> Vec<String> {
        let (res, out) = run_outcome(src);
        res.expect("run");
        out
    }

    fn run_outcome(src: &str) -> (VmResult<Value>, Vec<String>) {
        let source = SourceFile::new("t.sr", src);
        let mut interner = Interner::new();
        let mut diags = Diagnostics::new();
        let tokens = Lexer::new(&source.text, &mut interner, &mut diags).tokenize();
        let mut parser = Parser::new(&tokens, &source.text, &mut interner, &mut diags);
        let mut module = parser.parse_module();
        super_frontend::macros::expand_module(&mut module, &mut interner, &mut diags);
        assert!(!diags.has_errors(), "{:?}", diags.into_vec());
        let typed = SemanticAnalyzer::new(&mut interner, &mut diags).analyze(&module);
        assert!(!diags.has_errors(), "{:?}", diags.into_vec());
        let chunk = Compiler::new(&mut interner, &typed, false).compile(&module);
        let mut vm = Vm::new(chunk, &interner);
        vm.capture_output();
        let res = vm.run();
        (res, vm.output())
    }

    const DIVIDE: &str = "div(a: i64, b: i64) : i64 => a / b\nrem(a: i64, b: i64) : i64 => a % b\n";

    #[test]
    fn integer_division_by_zero_is_a_super_panic_not_a_host_abort() {
        for (call, what) in [
            ("div(7, zs[0])", "division"),
            ("rem(7, zs[0])", "remainder"),
        ] {
            let src = format!(
                "{DIVIDE}main() {{\n    zs = [0]\n    print(\"before\")\n    print({call})\n}}\n"
            );
            let (res, out) = run_outcome(&src);
            assert_eq!(out, ["before"]);
            match res {
                Err(VmError::Panic(msg)) => {
                    assert!(msg.contains(what) && msg.contains("by zero"), "{msg}")
                }
                other => panic!("expected a division panic, got {other:?}"),
            }
        }
    }

    #[test]
    fn integer_division_still_truncates_and_min_over_minus_one_wraps() {
        let out = run_capture(&format!(
            "{DIVIDE}main() {{\n    print(div(-7, 2))\n    print(rem(-7, 2))\n    m = -9223372036854775807 - 1\n    print(div(m, -1) == m)\n    print(rem(m, -1))\n    print(7.0 / 2.0)\n}}\n"
        ));
        assert_eq!(out, ["-3", "-1", "true", "0", "3.5"]);
    }

    /// Compile and run only the `test` blocks of `src`; returns the passing assertion count.
    fn run_asserts(src: &str) -> usize {
        let source = SourceFile::new("t.sr", src);
        let mut interner = Interner::new();
        let mut diags = Diagnostics::new();
        let tokens = Lexer::new(&source.text, &mut interner, &mut diags).tokenize();
        let mut parser = Parser::new(&tokens, &source.text, &mut interner, &mut diags);
        let mut module = parser.parse_module();
        super_frontend::macros::expand_module(&mut module, &mut interner, &mut diags);
        assert!(!diags.has_errors(), "{:?}", diags.into_vec());
        let typed = SemanticAnalyzer::new(&mut interner, &mut diags).analyze(&module);
        assert!(!diags.has_errors(), "{:?}", diags.into_vec());
        let chunk = Compiler::new(&mut interner, &typed, false).compile_tests(&module);
        let mut vm = Vm::new(chunk, &interner);
        vm.run().expect("tests");
        vm.tests_passed()
    }

    /// Pure-Super stand-ins for the stdlib wrappers (the VM unit tests have no host env).
    const UFCS_PRELUDE: &str = r#"
sqrt(x: f64) : f64 {
    r = x
    for 0..60 { r = (r + x / r) / 2.0 }
    r
}
half(x: f64) : f64 => x / 2.0
sq(x: f64) : f64 => x * x
byte_len(s: str) : i64 => s.len
first(a: _)  => a[0]
double(n: i64) : i64 => n * 2
add(n: i64, m: i64) : i64 => n + m
shout(s: str) : str => s + "!"
"#;

    #[test]
    fn return_inside_a_test_ends_only_that_test() {
        let src = r#"
test "early exit" {
    assert_eq(1, 1)
    if 1 == 1 { return }
    assert_eq(1, 2)
}

test "early exit from a loop" {
    for 0..5 {
        #assert(it < 3)
        if it == 2 { return }
    }
    assert_eq(1, 2)
}

test "still runs after both" {
    assert_eq(2, 2)
    assert_eq(3, 3)
}
"#;
        // 1 + 3 + 2: every block ran and none of the unreachable assertions did.
        assert_eq!(run_asserts(src), 6);
    }

    #[test]
    fn ufcs_float_chain_matches_nested_calls() {
        let src = format!(
            r#"{UFCS_PRELUDE}
test "float chain" {{
    assert_eq(49.0.sqrt().half().sq(), sq(half(sqrt(49.0))))
    assert_eq(49.0.sqrt().half().sq(), 12.25)
    x = 64.0
    assert_eq(x.sqrt().half(), half(sqrt(x)))
    assert_eq(x.half().half().half(), 8.0)
    assert_eq(x.sq().sqrt(), 64.0)
}}
"#
        );
        assert_eq!(run_asserts(&src), 5);
    }

    #[test]
    fn ufcs_string_chain_matches_nested_calls() {
        let src = format!(
            r#"{UFCS_PRELUDE}
test "string chain" {{
    assert_eq("Hi".byte_len(), 2)
    assert_eq("Hi".byte_len(), byte_len("Hi"))
    s = "hello"
    assert_eq(s.byte_len(), 5)
    assert_eq(s.shout().byte_len(), 6)
    assert_eq(s.shout().shout(), "hello!!")
    assert_eq("".byte_len(), 0)
    assert_eq("ab".shout().byte_len().double(), 6)
}}
"#
        );
        assert_eq!(run_asserts(&src), 7);
    }

    #[test]
    fn ufcs_array_chain_matches_nested_calls() {
        let src = format!(
            r#"{UFCS_PRELUDE}
test "array chain" {{
    assert_eq([1, 2, 3].len(), 3)
    xs = [10, 20, 30, 40]
    assert_eq(xs.len(), len(xs))
    assert_eq(xs.first().double(), 20)
    assert_eq(xs.first().double().add(1), 21)
    assert_eq(xs.len().double().double(), 16)
    empty = xs[4..4]
    assert_eq(empty.len(), 0)
}}
"#
        );
        assert_eq!(run_asserts(&src), 6);
    }

    #[test]
    fn ufcs_free_function_beats_ambiguous_type_method_for_primitives() {
        // `add` is both a free function and `Bag.add`; the receiver type decides.
        let src = format!(
            r#"{UFCS_PRELUDE}
Bag: Add = {{
    total: i64 = 0
    add(self, v: i64) : i64 => self.total + v
}}
test "overloaded short names" {{
    assert_eq(3.add(4), 7)
    assert_eq(3.double().add(1), 7)
    b = Bag.{{total: 10}}
    assert_eq(b.add(5), 15)
    assert_eq(add(3, 4), 7)
}}
"#
        );
        assert_eq!(run_asserts(&src), 4);
    }

    #[test]
    fn ufcs_struct_receiver_chains_into_scalar_stages() {
        let src = format!(
            r#"{UFCS_PRELUDE}
Pt = {{
    x: f64
    y: f64
}}
len2(p: Pt) : f64 => p.x * p.x + p.y * p.y
scale(p: Pt, k: f64) : Pt => Pt.{{x: p.x * k, y: p.y * k}}
test "struct chain" {{
    p = Pt.{{x: 3.0, y: 4.0}}
    assert_eq(p.len2().sqrt(), 5.0)
    assert_eq(p.scale(2.0).len2().sqrt(), 10.0)
    assert_eq(p.scale(2.0).len2(), len2(scale(p, 2.0)))
}}
"#
        );
        assert_eq!(run_asserts(&src), 3);
    }

    #[test]
    fn println_and_print_both_end_lines() {
        let out = run_capture(
            r#"
main() {
    print("a")
    println("b")
    println()
    print()
    println(1 + 2)
    "ufcs".println()
    "dot".print()
    xs = [1, 2]
    xs.println()
}
"#,
        );
        assert_eq!(out, ["a", "b", "", "", "3", "ufcs", "dot", "[1, 2]"]);
    }

    #[test]
    fn user_defined_println_takes_precedence() {
        let out = run_capture(
            r#"
println(s: str) : str {
    print("custom:" + s)
    s
}
main() {
    println("x")
    "y".println()
}
"#,
        );
        assert_eq!(out, ["custom:x", "custom:y"]);
    }

    #[test]
    fn string_escapes_decode() {
        let cases: [(&str, &str); 12] = [
            (r#"print("a\nb")"#, "a\nb"),
            (r#"print("a\rb")"#, "a\rb"),
            (r#"print("a\tb")"#, "a\tb"),
            (r#"print("a\\b")"#, "a\\b"),
            (r#"print("a\"b")"#, "a\"b"),
            (r#"print("a\0b")"#, "a\0b"),
            (r#"print("\x41\x7a")"#, "Az"),
            (r#"print("\u{41}\u{e9}\u{1F600}")"#, "A\u{e9}\u{1F600}"),
            (r#"print("it\'s")"#, "it's"),
            (r#"print("\{not a hole\}")"#, "{not a hole}"),
            (r#"print("\\n is not a newline")"#, "\\n is not a newline"),
            (r#"print("tab\there\nnext")"#, "tab\there\nnext"),
        ];
        for (stmt, expected) in cases {
            let out = run_capture(&format!("main() {{\n    {stmt}\n}}\n"));
            assert_eq!(out, [expected], "{stmt}");
        }
    }

    #[test]
    fn escapes_compose_with_interpolation() {
        let out = run_capture(
            r#"
main() {
    n = 7
    print("n=\t{n}\n")
    print("{n}\"q\"{n}")
    print("\{n\} = {n}")
}
"#,
        );
        assert_eq!(out, ["n=\t7\n", "7\"q\"7", "{n} = 7"]);
    }

    #[test]
    fn raw_strings_keep_backslashes_and_braces() {
        let cases: [(&str, &str); 7] = [
            (
                r##"print(r"C:\Users\admin\notes.txt")"##,
                r"C:\Users\admin\notes.txt",
            ),
            (r##"print(r"^\d+\.\d+$")"##, r"^\d+\.\d+$"),
            (r###"print(r#"say "hi" \d+"#)"###, r#"say "hi" \d+"#),
            (r##"print(r"{name} {1 + 2} \n")"##, r"{name} {1 + 2} \n"),
            (r##"print(r"\u{41} \x41 \q")"##, r"\u{41} \x41 \q"),
            (r####"print(r##"a "# b"##)"####, r##"a "# b"##),
            (r##"print(r"")"##, ""),
        ];
        for (stmt, expected) in cases {
            let out = run_capture(&format!("main() {{\n    {stmt}\n}}\n"));
            assert_eq!(out, [expected], "{stmt}");
        }
    }

    #[test]
    fn raw_string_multiline_and_ufcs() {
        let out = run_capture(
            "byte_len(s: str) : i64 => s.len\nmain() {\n    p = r\"a\\\nb\"\n    print(p)\n    print(r\"\\\\\".byte_len())\n}\n",
        );
        assert_eq!(out, ["a\\\nb", "2"]);
    }
}
