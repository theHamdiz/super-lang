//! The boundary between the verifier and whatever can run Super code.
//!
//! This crate knows what a law claims; it does not know how to execute one.
//! `super-runtime` implements [`LawExecutor`] over the bytecode the compiler
//! really emits, so laws are judged by the semantics programs run with.

use super::bv::{Bank, Term};
use std::fmt;
use std::time::Instant;
use super_core::SymId;

/// A concrete argument for a law parameter.
#[derive(Clone, Debug, PartialEq)]
pub enum LawValue {
    Int(i64),
    Bool(bool),
    Float(f64),
    Str(String),
    Array(Vec<LawValue>),
    Map(Vec<(String, LawValue)>),
    Struct {
        name: SymId,
        /// The type's name, for display.
        label: String,
        fields: Vec<(String, LawValue)>,
    },
    Sum {
        name: SymId,
        label: String,
        tag: u32,
        variant: String,
        fields: Vec<(String, LawValue)>,
    },
    None,
}

impl fmt::Display for LawValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fn fields(f: &mut fmt::Formatter<'_>, fields: &[(String, LawValue)]) -> fmt::Result {
            for (i, (name, value)) in fields.iter().enumerate() {
                let sep = if i == 0 { "" } else { ", " };
                write!(f, "{sep}{name}: {value}")?;
            }
            Ok(())
        }
        match self {
            Self::Int(n) => write!(f, "{n}"),
            Self::Bool(b) => write!(f, "{b}"),
            Self::Float(x) => write!(f, "{x:?}"),
            Self::Str(s) => write!(f, "{s:?}"),
            Self::Array(items) => {
                write!(f, "[")?;
                for (i, item) in items.iter().enumerate() {
                    write!(f, "{}{item}", if i == 0 { "" } else { ", " })?;
                }
                write!(f, "]")
            }
            Self::Map(entries) => {
                write!(f, "{{")?;
                for (i, (key, value)) in entries.iter().enumerate() {
                    write!(f, "{}{key:?}: {value}", if i == 0 { "" } else { ", " })?;
                }
                write!(f, "}}")
            }
            Self::Struct {
                label, fields: fs, ..
            } => {
                write!(f, "{label}{{")?;
                fields(f, fs)?;
                write!(f, "}}")
            }
            Self::Sum {
                label,
                variant,
                fields: fs,
                ..
            } => {
                write!(f, "{label}.{variant}")?;
                if fs.is_empty() {
                    return Ok(());
                }
                write!(f, "(")?;
                fields(f, fs)?;
                write!(f, ")")
            }
            Self::None => write!(f, "none"),
        }
    }
}

/// How one concrete run of a law ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunOutcome {
    /// Ran to completion; every assertion it reached held. Zero assertions
    /// means a precondition returned early, or that the law asserts nothing.
    Completed { asserts: usize },
    /// An assertion was reached and was false.
    AssertFailed { detail: String },
    /// The code under the law panicked.
    Panicked { detail: String },
    /// The run says nothing about the law: something it needs is missing.
    Stuck { reason: String },
    /// The deadline passed first.
    TimedOut,
}

/// Repeated runs of one law from the same initial module state.
pub trait LawSession {
    fn run(&mut self, args: &[LawValue]) -> RunOutcome;
    /// A host function that a run has called and that does not always give the same.
    fn impure(&self) -> Option<String>;
}

/// A law parameter as the symbolic tier sees it.
#[derive(Clone, Debug)]
pub enum SymInput {
    Int(Term),
    Bool(Term),
    /// The bits of a float.
    Float(Term),
    Struct {
        name: SymId,
        fields: Vec<(String, SymInput)>,
    },
    /// An array of this many elements.
    Array(Vec<SymInput>),
    /// A text of this many ASCII characters. `assume` says that they are.
    Text(Vec<Term>),
    /// A value with no bitvector encoding. Using it stops symbolic execution;
    /// the string says what it is.
    Opaque {
        what: String,
        /// The structs and sums that can be in it.
        types: Vec<SymId>,
    },
}

/// One thing that must hold on every path that reaches it.
#[derive(Clone, Debug)]
pub struct Obligation {
    /// The conditions under which this point is reached.
    pub path: Term,
    pub claim: Term,
    /// `None` for an assertion; otherwise the panic that must not happen.
    pub panic: Option<String>,
    /// Which assertion of the law's own body this is, in program order.
    pub site: Option<usize>,
}

/// Everything symbolic execution established about a law's body.
#[derive(Clone, Debug, Default)]
pub struct SymRun {
    pub obligations: Vec<Obligation>,
    /// Number of assertion sites in the law's own body.
    pub sites: usize,
    /// Why execution stopped before covering every path. The obligations found
    /// so far may still yield a counterexample, but never a proof.
    pub stuck: Option<String>,
    /// Why a model of the obligations may not be an input for which the program does what it says:
    /// a function stands there without what it computes, or a loop with what it says about its
    /// rounds. A proof still is one.
    pub guess: Option<String>,
    /// Whether one state stands for all rounds of some loop.
    pub cut: bool,
}

/// How symbolic execution goes through a law.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Explore {
    /// All paths, merged where they meet. What stops one path does not stop the others, because
    /// they may have a counterexample.
    Paths,
    /// The same, but a loop with `#invariant` is one state for any of its rounds.
    Rounds,
    /// As `Paths`, but only for a proof: the first obstacle ends it.
    Proof,
    /// A run of its own for each value of the numbers that can have few values, as in
    /// `n % 200` or after `ensure port < 65536`. Everything that depends on them alone is
    /// computed as the program would.
    Cases,
}

pub trait LawExecutor: Send + Sync {
    /// Whether some loop says what holds in its rounds.
    fn has_claims(&self) -> bool {
        false
    }

    /// Whether the function at `item` uses what a program has only once, such as its input or its
    /// window. Then no other law may run at the same time.
    fn is_alone(&self, _item: usize) -> bool {
        false
    }

    /// Run `f` with a session for the function at `item` in the module's items.
    fn with_session(
        &self,
        item: usize,
        deadline: Instant,
        f: &mut dyn FnMut(&mut dyn LawSession),
    ) -> Result<(), String>;

    /// Execute the function at `item` for all inputs at once. `assume` holds on
    /// entry.
    fn symbolic(
        &self,
        item: usize,
        inputs: &[SymInput],
        assume: Term,
        bank: &mut Bank,
        how: Explore,
        deadline: Instant,
    ) -> SymRun;
}
