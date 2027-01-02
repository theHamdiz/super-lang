//! Values of the bytecode VM.

use crate::entries::{Case, Label};
use crate::fields::Fields;
use crate::host::ExtSliceBinding;
use crate::list::List;
use crate::sched::{Channel, SharedCell, SharedInt, TaskHandle};
use crate::text::Text;
use std::fmt;
use std::sync::Arc;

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

/// What the elements of a piece of host memory have in common.
#[derive(Clone, Debug)]
pub struct ExtView {
    pub size: usize,
    pub fields: Vec<ExtField>,
    /// Memory that its elements keep alive; without it the host does.
    pub own: Option<Arc<Vec<u64>>>,
}

/// Raw bytes. Clones share their storage until one of them is changed.
///
/// It is used like the `Vec` inside; borrowing that mutably makes this holder the only one.
#[derive(
    Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct Blob(Arc<Vec<u8>>);

impl Blob {
    /// The bytes themselves, copied only when someone else still holds them.
    pub fn into_vec(self) -> Vec<u8> {
        Arc::unwrap_or_clone(self.0)
    }
}

impl std::ops::Deref for Blob {
    type Target = Vec<u8>;

    fn deref(&self) -> &Vec<u8> {
        &self.0
    }
}

impl std::ops::DerefMut for Blob {
    fn deref_mut(&mut self) -> &mut Vec<u8> {
        Arc::make_mut(&mut self.0)
    }
}

impl<const N: usize> PartialEq<[u8; N]> for Blob {
    fn eq(&self, other: &[u8; N]) -> bool {
        **self == other[..]
    }
}

impl From<Vec<u8>> for Blob {
    fn from(bytes: Vec<u8>) -> Self {
        Self(Arc::new(bytes))
    }
}

/// A value takes 24 bytes where it stands, whatever it is. What is larger is behind a pointer.
#[derive(Default, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum Value {
    #[default]
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(Text),
    /// Embedded binary payload (`embed "file.bin"`).
    Bytes(Blob),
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
        /// The name of the type. Anonymous records have none. Equality and `Display` use it so
        /// the VM and the C backend agree on the witness.
        label: Option<Label>,
        fields: Fields,
    },
    Sum {
        tag: u32,
        case: Case,
        fields: Fields,
    },
    Optional(Option<Box<Value>>),
    Error(Text),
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
        view: Arc<ExtView>,
    },
    /// Zero-copy host array/slice shared with Super.
    #[serde(skip)]
    ExtSlice(Arc<ExtSliceBinding>),
    /// First-class function (chunk function index).
    Func(u16),
    /// Lambda with by-value captures (`MakeClosure`).
    Closure {
        fn_idx: u16,
        env: List,
    },
}

impl Value {
    /// A record: a struct whose type has no name.
    pub fn record<N: AsRef<str>>(fields: impl IntoIterator<Item = (N, Value)>) -> Self {
        Value::Struct {
            label: None,
            fields: fields.into_iter().collect(),
        }
    }

    /// The name of the struct or sum type that this is a value of.
    pub fn type_name(&self) -> Option<&str> {
        match self {
            Value::Struct { label, .. } => label.as_deref(),
            Value::Sum { case, .. } => Some(case.name()),
            _ => None,
        }
    }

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
            Value::Error(e) => e.to_string(),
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

impl From<Vec<u8>> for Value {
    fn from(bytes: Vec<u8>) -> Self {
        Value::Bytes(bytes.into())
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
