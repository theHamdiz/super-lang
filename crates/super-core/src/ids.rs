//! Arena-indexed handles used throughout the Super frontend and runtime.

use core::fmt;
use core::num::NonZeroU32;

/// Index into the AST node arena.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(transparent)]
pub struct NodeId(NonZeroU32);

impl NodeId {
    #[inline]
    pub const fn from_index(index: u32) -> Option<Self> {
        match NonZeroU32::new(index.wrapping_add(1)) {
            Some(n) => Some(Self(n)),
            None => None,
        }
    }

    #[inline]
    pub const fn index(self) -> u32 {
        self.0.get().wrapping_sub(1)
    }

    #[inline]
    pub const fn as_u32(self) -> u32 {
        self.0.get()
    }
}

impl fmt::Debug for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "NodeId({})", self.index())
    }
}

/// Index into the type table.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(transparent)]
pub struct TypeId(NonZeroU32);

impl TypeId {
    #[inline]
    pub const fn from_index(index: u32) -> Option<Self> {
        match NonZeroU32::new(index.wrapping_add(1)) {
            Some(n) => Some(Self(n)),
            None => None,
        }
    }

    #[inline]
    pub const fn index(self) -> u32 {
        self.0.get().wrapping_sub(1)
    }

    #[inline]
    pub const fn as_u32(self) -> u32 {
        self.0.get()
    }
}

impl fmt::Debug for TypeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TypeId({})", self.index())
    }
}

/// Deduplicated string / symbol identifier from the interner.
#[derive(
    Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[repr(transparent)]
pub struct SymId(NonZeroU32);

impl SymId {
    #[inline]
    pub const fn from_index(index: u32) -> Option<Self> {
        match NonZeroU32::new(index.wrapping_add(1)) {
            Some(n) => Some(Self(n)),
            None => None,
        }
    }

    #[inline]
    pub const fn index(self) -> u32 {
        self.0.get().wrapping_sub(1)
    }

    #[inline]
    pub const fn as_u32(self) -> u32 {
        self.0.get()
    }
}

impl fmt::Debug for SymId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SymId({})", self.index())
    }
}

/// A number type that takes less than the eight bytes a number has while it is computed with.
/// Fields and list elements are stored in its width, and hold only what fits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Num {
    I8,
    I16,
    I32,
    U8,
    U16,
    U32,
    F32,
}

impl Num {
    pub const ALL: [Num; 7] = [
        Num::I8,
        Num::I16,
        Num::I32,
        Num::U8,
        Num::U16,
        Num::U32,
        Num::F32,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Num::I8 => "i8",
            Num::I16 => "i16",
            Num::I32 => "i32",
            Num::U8 => "u8",
            Num::U16 => "u16",
            Num::U32 => "u32",
            Num::F32 => "f32",
        }
    }

    /// Its sign in the shape of a list or map; see `super_runtime::shapes`.
    pub fn sign(self) -> char {
        match self {
            Num::I8 => 'c',
            Num::I16 => 'h',
            Num::I32 => 'w',
            Num::U8 => 'C',
            Num::U16 => 'H',
            Num::U32 => 'W',
            Num::F32 => 'g',
        }
    }

    pub fn of_sign(sign: char) -> Option<Num> {
        Num::ALL.into_iter().find(|num| num.sign() == sign)
    }

    /// The smallest and the largest whole number; `None` for `f32`.
    pub fn bounds(self) -> Option<(i64, i64)> {
        Some(match self {
            Num::I8 => (i8::MIN.into(), i8::MAX.into()),
            Num::I16 => (i16::MIN.into(), i16::MAX.into()),
            Num::I32 => (i32::MIN.into(), i32::MAX.into()),
            Num::U8 => (0, u8::MAX.into()),
            Num::U16 => (0, u16::MAX.into()),
            Num::U32 => (0, u32::MAX.into()),
            Num::F32 => return None,
        })
    }

    /// Is the whole number `n` one of its values?
    pub fn has(self, n: i64) -> bool {
        self.bounds()
            .is_some_and(|(low, high)| (low..=high).contains(&n))
    }
}

/// What a value of unknown type is held to where a type is declared.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Held {
    Int,
    Float,
    /// A number of less than 64 bits. An `f32` is rounded, a whole number has to fit.
    Num(Num),
    Bool,
    Str,
    /// A struct or sum type.
    Named(SymId),
}

/// The test of a value where a type is declared.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Test {
    /// `true`: the value may also be absent.
    Held(Held, bool),
    /// A list or map with elements of a known type; see `super_runtime::shapes`.
    Shape { shape: SymId, name: SymId },
    /// The condition of the type `name`; see `super_frontend::refine`. `known`: the value has
    /// the type that the condition speaks about.
    Refined {
        name: SymId,
        known: bool,
        absent: bool,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_id_roundtrip() {
        let id = NodeId::from_index(0).unwrap();
        assert_eq!(id.index(), 0);
        let id = NodeId::from_index(42).unwrap();
        assert_eq!(id.index(), 42);
    }

    #[test]
    fn type_and_sym_ids_distinct_debug() {
        let t = TypeId::from_index(1).unwrap();
        let s = SymId::from_index(1).unwrap();
        assert_ne!(format!("{t:?}"), format!("{s:?}"));
    }
}
