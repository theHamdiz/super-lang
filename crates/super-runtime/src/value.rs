//! Values of the bytecode VM.

use crate::fields::Fields;
use crate::list::List;
use crate::sched::{Channel, SharedCell, SharedInt, TaskHandle};
use crate::text::Text;
use std::fmt;
use std::sync::Arc;
use super_core::SymId;

/// C-ABI scalar kind for zero-copy external struct fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ExtKind {
    Bool,
    U8,
    U16,
    U32,
    U64,
    I8,
    I16,
    I32,
    I64,
    I128,
    F32,
    F64,
    Ptr,
}

/// Field metadata for an external `#[repr(C)]` struct view.
#[derive(Clone, Debug)]
pub struct ExtField {
    pub name: String,
    pub offset: u32,
    pub size: u32,
    pub kind: ExtKind,
}

#[derive(Default, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum Value {
    #[default]
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(Text),
    /// Embedded binary payload (`embed "file.bin"`).
    Bytes(Vec<u8>),
    /// Half-open integer range `start..end` (never materializes elements).
    Range {
        start: i64,
        end: i64,
    },
    /// Copy-on-write shared storage: clones are O(1); mutation copies what others still hold.
    Array(List),
    /// Dense f64 payload: `[0.0; N]`, and lists that hold only floats.
    ArrayF64(Arc<Floats>),
    /// Dense i64 payload: `[0; N]`, and lists that hold only integers.
    ArrayI64(Arc<Vec<i64>>),
    Map(Fields),
    Struct {
        name: Option<SymId>,
        /// Resolved type name. Anonymous records leave this empty. Equality and
        /// `Display` use it so the VM and the C backend agree on the witness.
        label: Option<String>,
        fields: Fields,
    },
    Sum {
        tag: u32,
        /// Type name; `variant` names the case.
        name: String,
        variant: String,
        fields: Fields,
    },
    Optional(Option<Box<Value>>),
    Error(String),
    /// Nanoseconds.
    Duration(i64),
    #[serde(skip)]
    Chan(Arc<Channel>),
    #[serde(skip)]
    Task(TaskHandle),
    /// Integer hardware atomic (`shared 0`).
    #[serde(skip)]
    SharedInt(Arc<SharedInt>),
    /// Aggregate behind a futex lock.
    #[serde(skip)]
    Shared(Arc<SharedCell>),
    /// Zero-copy view of a host `#[repr(C)]` element (pointer as usize).
    #[serde(skip)]
    ExtRef {
        ptr: usize,
        size: usize,
        fields: Arc<Vec<ExtField>>,
        /// Memory that this value keeps alive; without it the host does.
        own: Option<Arc<Vec<u64>>>,
    },
    /// Zero-copy host array/slice shared with Super.
    #[serde(skip)]
    ExtSlice {
        ptr: usize,
        len: usize,
        elem_size: usize,
        fields: Arc<Vec<ExtField>>,
    },
    /// First-class function (chunk function index).
    Func(u16),
    /// Lambda with by-value captures (`MakeClosure`).
    Closure {
        fn_idx: u16,
        env: List,
    },
}

impl Value {
    pub fn as_bool(&self) -> bool {
        match self {
            Value::Bool(b) => *b,
            Value::Null | Value::Optional(None) => false,
            Value::Int(0) => false,
            Value::Optional(Some(v)) => v.as_bool(),
            _ => true,
        }
    }

    pub fn as_int(&self) -> i64 {
        match self {
            Value::Int(n) => *n,
            Value::Float(f) => *f as i64,
            Value::Bool(b) => i64::from(*b),
            Value::Sum { tag, .. } => i64::from(*tag),
            Value::Optional(Some(v)) => v.as_int(),
            _ => 0,
        }
    }

    pub fn as_float(&self) -> f64 {
        match self {
            Value::Float(f) => *f,
            Value::Int(n) => *n as f64,
            Value::Optional(Some(v)) => v.as_float(),
            _ => self.as_int() as f64,
        }
    }

    /// The same as `as_str`, sharing the storage of a text.
    pub fn to_text(&self) -> Text {
        match self {
            Value::Str(s) => s.clone(),
            other => other.as_str().into(),
        }
    }

    pub fn as_str(&self) -> String {
        match self {
            Value::Str(s) => s.to_string(),
            Value::Bytes(b) => String::from_utf8_lossy(b).into_owned(),
            Value::Int(n) => n.to_string(),
            Value::Float(f) => f.to_string(),
            Value::Bool(b) => b.to_string(),
            Value::Optional(Some(v)) => v.as_str(),
            Value::Error(e) => e.clone(),
            Value::Array(_)
            | Value::ArrayF64(_)
            | Value::ArrayI64(_)
            | Value::Map(_)
            | Value::Struct { .. }
            | Value::Sum { .. }
            | Value::Range { .. }
            | Value::Duration(_) => crate::traits::display(self),
            _ => String::new(),
        }
    }

    pub fn truthy_eq(a: &Value, b: &Value) -> bool {
        crate::traits::eq(a, b)
    }

    pub fn is_absent(&self) -> bool {
        matches!(self, Value::Null | Value::Optional(None) | Value::Error(_))
    }
}

impl From<String> for Value {
    fn from(text: String) -> Self {
        Value::Str(text.into())
    }
}

/// The numbers of a dense float array.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Floats {
    items: Vec<f64>,
    /// It began as an ordinary list, so an integer stored in it stays an integer and makes it an
    /// ordinary list again. An array made of floats (`[0.0; N]`) turns the integer into a float.
    pub list: bool,
}

impl Floats {
    /// The floats of a list that holds nothing else.
    pub fn of_list(items: Vec<f64>) -> Self {
        Self { items, list: true }
    }

    /// `items` as an array of the same sort.
    pub fn with(&self, items: Vec<f64>) -> Self {
        Self {
            items,
            list: self.list,
        }
    }
}

impl From<Vec<f64>> for Floats {
    fn from(items: Vec<f64>) -> Self {
        Self { items, list: false }
    }
}

impl std::ops::Deref for Floats {
    type Target = Vec<f64>;

    fn deref(&self) -> &Vec<f64> {
        &self.items
    }
}

impl std::ops::DerefMut for Floats {
    fn deref_mut(&mut self) -> &mut Vec<f64> {
        &mut self.items
    }
}

impl From<Vec<f64>> for Value {
    fn from(items: Vec<f64>) -> Self {
        Self::ArrayF64(Arc::new(items.into()))
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&crate::traits::display(self))
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        Value::truthy_eq(self, other)
    }
}
