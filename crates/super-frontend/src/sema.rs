//! Single-pass type inference and C-ABI layout resolution.

use crate::ast::*;
use crate::layout::Layouts;
use std::collections::{HashMap, HashSet};
use super_core::{
    Arena, DiagnosticKind, Diagnostics, Held, Interner, Num, Span, SymId, Test, TypeId, err,
};

mod calls;
pub(crate) use calls::LIST_STEPS;
mod changes;
pub use changes::may_replace;
pub(crate) use changes::more_than_a_look;
mod fit;
mod flow;
mod narrow;
mod ops;
mod refined;
mod told;
pub use refined::Refined;
mod twice;
mod values;
mod when;

use fit::Fit;
use flow::Results;

#[derive(Clone, Debug)]
pub enum TypeKind {
    Void,
    Bool,
    I8,
    I16,
    I32,
    I64,
    I128,
    U8,
    U16,
    U32,
    U64,
    F32,
    F64,
    Str,
    Optional(TypeId),
    Error(TypeId),
    Array(TypeId),
    Map {
        key: TypeId,
        value: TypeId,
    },
    Struct {
        name: SymId,
        fields: Vec<FieldLayout>,
        size: u32,
        align: u32,
    },
    Sum {
        name: SymId,
        variants: Vec<VariantLayout>,
        size: u32,
    },
    Func {
        params: Vec<TypeId>,
        ret: TypeId,
    },
    Named(SymId),
    /// Imported module namespace (`http` after `use std.net.http`).
    Module {
        name: SymId,
    },
    Infer,
    Never,
    /// Bounded channel of element type.
    Chan(TypeId),
    /// Task (result of `spawn`).
    Task(TypeId),
    /// `shared T` atomic value.
    Shared(TypeId),
    /// Duration (nanoseconds internally).
    Duration,
    /// Meta type parameter (`T: type`).
    TypeMeta,
    /// Quoted AST `Code[T]`.
    Code(TypeId),
    /// Trait-constrained generic parameter (`x: Matrix`) — monomorphized at call sites.
    TraitBound {
        name: SymId,
    },
}

impl TypeKind {
    /// The number type, if it is one of less than 64 bits.
    pub fn narrow(&self) -> Option<Num> {
        Some(match self {
            TypeKind::I8 => Num::I8,
            TypeKind::I16 => Num::I16,
            TypeKind::I32 => Num::I32,
            TypeKind::U8 => Num::U8,
            TypeKind::U16 => Num::U16,
            TypeKind::U32 => Num::U32,
            TypeKind::F32 => Num::F32,
            _ => return None,
        })
    }
}

/// Which values [`TypedModule::declared_shapes`] is asked about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Whole,
    /// Only where a list or map is declared.
    List,
    /// Only where something else is.
    Other,
}

#[derive(Clone, Debug)]
pub struct FieldLayout {
    pub name: SymId,
    pub ty: TypeId,
    pub offset: u32,
    pub private: bool,
    /// A literal has to give it: it has no default, and its type has no `none`.
    pub required: bool,
    /// The file that declares the field, as in [`Span::file_index`].
    pub file: u32,
    pub docs: SymId,
}

#[derive(Clone, Debug)]
pub struct VariantLayout {
    pub name: SymId,
    pub tag: u32,
    pub fields: Vec<(SymId, TypeId)>,
    pub docs: SymId,
}

#[derive(Clone, Debug, Default)]
pub struct TypedModule {
    pub types: Arena<TypeKind>,
    pub expr_types: HashMap<u64, TypeId>, // keyed by span lo|hi
    /// Integer expressions where a float is declared (argument, field, binding, result):
    /// the compiler converts the value. Same keys as `expr_types`.
    pub to_float: HashSet<u64>,
    /// Expressions that stand for a function of `it`: see [`crate::walk::write_out_steps`].
    pub steps: HashSet<u64>,
    /// Expressions of unknown type where a type is declared: the program tests the value. The
    /// flag allows `none` and errors. `None` when one source range stands for several types.
    pub held: HashMap<u64, Option<Test>>,
    /// What to test on the arguments of each function if the call shows only when it runs, because
    /// the type of `x` in `x.method(…)` is not known.
    pub taken: HashMap<DeclKey, Vec<Option<Test>>>,
    /// The same for functions without a name, by position. Whoever calls one may know nothing of it.
    pub taken_by_lambda: HashMap<u64, Vec<Option<Test>>>,
    /// What a step such as `half` in `xs.map(half)` has to test on each element, by its position.
    /// Nobody else calls it.
    pub taken_by_step: HashMap<u64, Vec<Option<Test>>>,
    /// The same for a place that a call gets with `@`, tested when the call is over.
    pub handed_back: HashMap<u64, Option<Test>>,
    /// What to test on the result of a call of a generic function, before the test in `held` for
    /// the place that it goes to.
    pub results: HashMap<u64, Option<Test>>,
    /// What to test on every message in a loop over a channel, by the expression of the channel.
    /// Code that knows nothing about the channel may have sent something else.
    pub messages: HashMap<u64, Option<Test>>,
    /// `Circle => …` and `Shape => …` in a `when`, by position: the types that are meant, which
    /// for a trait are all that have it.
    pub type_patterns: HashMap<u64, Vec<SymId>>,
    /// Where `Tree.Leaf` stands for a case of `Tree[i64]`: the name of that type.
    pub instances: HashMap<u64, SymId>,
    /// The types that the arguments of calls in [`crate::generics::Generics::open`] name.
    pub(crate) told: crate::generics::Finds,
    /// Those of calls with an argument whose type is not fully known.
    pub(crate) told_late: crate::generics::Finds,
    /// The names of the stand-ins in [`FunctionInfo::generics`].
    pub stand_ins: HashMap<TypeId, SymId>,
    /// The types with a condition. Each has the kind of its base.
    pub refined: HashMap<TypeId, Refined>,
    pub symbols: Vec<SymbolInfo>,
    pub symbol_references: Vec<SymbolReference>,
    pub bindings: HashMap<SymId, BindingInfo>,
    /// Documentation for module-level bindings and `state` items.
    pub binding_docs: HashMap<SymId, SymId>,
    /// The type of each `state`, declared or inferred.
    pub states: HashMap<SymId, TypeId>,
    /// Documentation for struct and sum types.
    pub type_docs: HashMap<SymId, SymId>,
    pub functions: HashMap<SymId, FunctionInfo>,
    /// All overloads sharing a function key (`FuncFamily`). Includes the primary in
    /// [`Self::functions`] plus any additional arity/type specializations.
    pub families: HashMap<SymId, Vec<FunctionInfo>>,
    pub structs: HashMap<SymId, TypeId>,
    pub sums: HashMap<SymId, TypeId>,
    /// Calls of a name with several candidates: call → the one the argument types select. `None`
    /// when one source range stands for calls of different functions, as in a macro body.
    pub callees: HashMap<u64, Option<Callee>>,
    /// Receivers of unknown type, by position, whose value may have a private method of that
    /// name in another file. The call does not reach it.
    pub strangers: HashSet<u64>,
    /// See [`Module::hidden`].
    pub hidden: crate::scopes::HiddenNames,
    /// Trait name → required method names, in declaration order.
    pub traits: HashMap<SymId, Vec<SymId>>,
    /// What stands for the `T` of `[T: Ord]` → the traits it has to declare.
    pub bounds: HashMap<TypeId, Vec<SymId>>,
    /// Trait name → one signature line per required method (`paint(self) : str`).
    pub trait_sigs: HashMap<SymId, Vec<String>>,
    /// Type name → traits it implements.
    pub impls: HashMap<SymId, Vec<SymId>>,
}

impl TypedModule {
    /// `[i64]` as `[i`: what `super_runtime::shapes` reads.
    pub fn shape_text(&self, ty: TypeId, names: &Interner) -> String {
        let kind = self.types.get_type(ty);
        match kind {
            TypeKind::Array(item) => format!("[{}", self.shape_text(*item, names)),
            TypeKind::Map { value, .. } => format!("{{{}", self.shape_text(*value, names)),
            TypeKind::Optional(inner) | TypeKind::Error(inner) => {
                format!("?{}", self.shape_text(*inner, names))
            }
            TypeKind::Bool => "b".into(),
            TypeKind::Str => "s".into(),
            TypeKind::Struct { name, .. } if names.resolve(*name).is_empty() => "*".into(),
            TypeKind::Struct { name, .. } | TypeKind::Sum { name, .. } => {
                format!("n{}", names.resolve(*name))
            }
            TypeKind::I64 | TypeKind::I128 | TypeKind::U64 => "i".into(),
            TypeKind::F64 => "f".into(),
            _ => kind.narrow().map_or("*".into(), |num| num.sign().into()),
        }
    }

    /// What may be stored in `holder.field`, `depth` lists or maps deep, by the type of the
    /// holder: a line for each type that declares the field, with the name of the type (or
    /// `Type.Case`), the shape and what to call it. A `value` of a known type is left out where
    /// it fits. Empty if there is nothing to test. If all of a field is replaced, `.field` comes
    /// first and no type is left out, for the test to find those that have no such field.
    pub fn declared_shapes(
        &self,
        field: SymId,
        (depth, part): (usize, Part),
        value: Option<TypeId>,
        names: &Interner,
    ) -> String {
        let value = value.map(|ty| self.shape_text(ty, names));
        let all = depth == 0 && part == Part::Whole;
        let line = |owner: String, mut ty: TypeId| {
            let present = |ty: TypeId| match self.types.get_type(ty) {
                TypeKind::Optional(inner) | TypeKind::Error(inner) => *inner,
                _ => ty,
            };
            for _ in 0..depth {
                ty = match self.types.get_type(present(ty)) {
                    TypeKind::Array(item) | TypeKind::Map { value: item, .. } => *item,
                    _ => return None,
                };
            }
            let list = matches!(
                self.types.get_type(present(ty)),
                TypeKind::Array(_) | TypeKind::Map { .. }
            );
            let wanted = match part {
                Part::Whole => true,
                Part::List => list,
                Part::Other => !list,
            };
            let shape = self.shape_text(ty, names);
            let free = shape.trim_start_matches('?').starts_with('*');
            let fits = value.as_ref().is_some_and(|value| *value == shape);
            let name = self.type_name(ty, names);
            if all && (free || fits) {
                return Some(format!("{owner}\t*\t{name}\n"));
            }
            (wanted && !free && !fits).then(|| format!("{owner}\t{shape}\t{name}\n"))
        };
        let mut lines = Vec::new();
        for (owner, ty) in &self.structs {
            if let TypeKind::Struct { fields, .. } = self.types.get_type(*ty) {
                let own = fields.iter().find(|f| f.name == field);
                lines.extend(own.and_then(|f| line(names.resolve(*owner).to_owned(), f.ty)));
            }
        }
        for (owner, ty) in &self.sums {
            if let TypeKind::Sum { variants, .. } = self.types.get_type(*ty) {
                let owner = names.resolve(*owner);
                let mut cases = Vec::new();
                for case in variants {
                    let own = case.fields.iter().find(|f| f.0 == field);
                    let name = format!("{owner}.{}", names.resolve(case.name));
                    cases.extend(own.map(|f| (name, f.1)));
                }
                match cases.first() {
                    Some((_, ty)) if cases.iter().all(|case| case.1 == *ty) => {
                        lines.extend(line(owner.to_owned(), *ty));
                    }
                    _ => lines.extend(cases.into_iter().filter_map(|(name, ty)| line(name, ty))),
                }
            }
        }
        lines.sort();
        lines.dedup();
        if all {
            lines.insert(0, format!(".{}\n", names.resolve(field)));
        }
        lines.concat()
    }

    /// The type as the source would write it.
    pub fn type_name(&self, tid: TypeId, names: &Interner) -> String {
        if let Some(name) = self.stand_ins.get(&tid) {
            return names.resolve(*name).to_owned();
        }
        if let Some(refined) = self.refined.get(&tid) {
            return names.resolve(refined.name).to_owned();
        }
        match self.types.get_type(tid) {
            TypeKind::Void => "void".into(),
            TypeKind::Bool => "bool".into(),
            TypeKind::I8 => "i8".into(),
            TypeKind::I16 => "i16".into(),
            TypeKind::I32 => "i32".into(),
            TypeKind::I64 => "i64".into(),
            TypeKind::I128 => "i128".into(),
            TypeKind::U8 => "u8".into(),
            TypeKind::U16 => "u16".into(),
            TypeKind::U32 => "u32".into(),
            TypeKind::U64 => "u64".into(),
            TypeKind::F32 => "f32".into(),
            TypeKind::F64 => "f64".into(),
            TypeKind::Str => "str".into(),
            TypeKind::Optional(t) if matches!(self.types.get_type(*t), TypeKind::Never) => {
                "none".into()
            }
            TypeKind::Optional(t) => format!("{}?", self.type_name(*t, names)),
            TypeKind::Error(t) => format!("{}!", self.type_name(*t, names)),
            TypeKind::Array(t) => format!("[{}]", self.type_name(*t, names)),
            TypeKind::Map { key, value } => {
                format!(
                    "{{{}: {}}}",
                    self.type_name(*key, names),
                    self.type_name(*value, names)
                )
            }
            TypeKind::Struct { name, .. } => {
                let n = names.resolve(*name);
                if n.is_empty() {
                    "{…}".into()
                } else {
                    n.into()
                }
            }
            TypeKind::Sum { name, .. } => names.resolve(*name).into(),
            TypeKind::Named(n) => {
                let name = names.resolve(*n);
                if let Some(tid) = self.structs.get(n).or_else(|| self.sums.get(n)) {
                    return self.type_name(*tid, names);
                }
                name.into()
            }
            TypeKind::Func { params, ret } => {
                let ps: Vec<_> = params.iter().map(|p| self.type_name(*p, names)).collect();
                format!("({}) → {}", ps.join(", "), self.type_name(*ret, names))
            }
            TypeKind::Module { name } => format!("module {}", names.resolve(*name)),
            TypeKind::Chan(t) => format!("chan[{}]", self.type_name(*t, names)),
            TypeKind::Task(t) => format!("task[{}]", self.type_name(*t, names)),
            TypeKind::Shared(t) => format!("shared {}", self.type_name(*t, names)),
            TypeKind::Duration => "duration".into(),
            TypeKind::TypeMeta => "type".into(),
            TypeKind::Code(t) => format!("Code[{}]", self.type_name(*t, names)),
            TypeKind::Infer => "_".into(),
            TypeKind::Never => "never".into(),
            TypeKind::TraitBound { name } => {
                format!("trait {}", names.resolve(*name))
            }
        }
    }
}

/// One declaration: its source range and the names of its parameters. A `#symmetric` function
/// and its mirror share the range.
pub type DeclKey = (u64, Vec<SymId>);

/// The overload that a call selects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Callee {
    pub function: DeclKey,
    /// `value.name(…)`: the receiver is the first argument.
    pub method: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StorageClass {
    Register,
    StackLocal,
    StackArray,
    ConstExpr,
    Param,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SymbolKind {
    Local,
    Param,
    Binding,
    Import,
    LoopBinder,
    Const,
}

#[derive(Clone, Debug)]
pub struct SymbolInfo {
    pub name: SymId,
    pub ty: TypeId,
    pub mutable: bool,
    pub storage: StorageClass,
    pub def_span: Span,
    pub kind: SymbolKind,
}

#[derive(Clone, Copy, Debug)]
pub struct SymbolReference {
    pub name: SymId,
    pub span: Span,
    pub def_span: Span,
}

#[derive(Clone, Debug)]
pub struct BindingInfo {
    pub ty: TypeId,
    pub exported: bool,
    pub mutable: bool,
    pub span: Span,
}

/// A call whose results are only what they should be if the function did not take a value of
/// unknown type for one of the type `T`.
struct GenericCall {
    function: Span,
    /// The function that calls it, where that hands on what it gets as a `T` of its own.
    caller: Option<Span>,
    result: Option<(u64, Test)>,
    handed_back: Vec<(u64, Test)>,
    /// The call, if what it gives has a function in it that would have to be tested.
    untested: Option<Span>,
}

#[derive(Clone, Debug)]
pub struct FunctionInfo {
    pub ty: TypeId,
    pub exported: bool,
    /// A method that only its own file and tests may call.
    pub private: bool,
    pub params: Vec<(SymId, TypeId, bool)>,
    /// Per-parameter trait constraint when the annotation named a `trait` (else `None`).
    pub trait_params: Vec<Option<SymId>>,
    /// Specificity ranks per parameter: 4 concrete, 3 variant, 2 trait, 1 unconstrained.
    pub param_ranks: Vec<u8>,
    pub span: Span,
    /// Owning type for nested methods; `None` for free functions.
    pub owner: Option<SymId>,
    pub docs: SymId,
    /// `t: type` parameters: index, and the placeholder that stands for `t` in the result type.
    pub type_params: Vec<(usize, TypeId)>,
    /// `[T: Ord]`: the stand-in for `T` in the types above, and what it has to declare.
    pub generics: Vec<(TypeId, Vec<SymId>)>,
}

/// The declaration of a type, as far as its methods are concerned.
struct TypeWithMethods<'a> {
    name: SymId,
    traits: &'a [SymId],
    methods: &'a [Function],
    span: Span,
}

impl<'a> TypeWithMethods<'a> {
    fn of(item: &'a Item) -> Option<Self> {
        let (name, traits, methods, span) = match item {
            Item::Struct(s) => (s.name, &s.traits, &s.methods, s.span),
            Item::Sum(s) => (s.name, &s.traits, &s.methods, s.span),
            _ => return None,
        };
        Some(Self {
            name,
            traits,
            methods,
            span,
        })
    }
}

/// Specificity ranking for multiple dispatch (Concrete > Variant > Trait > _).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum SpecRank {
    Unconstrained = 1,
    Trait = 2,
    Variant = 3,
    Concrete = 4,
}

/// One column of a tuple `when` arm, as precisely as overlap analysis can tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ArmCol {
    /// `_`: matches every value.
    Any,
    /// `Sum.Variant` (with or without payload bindings): matches exactly that variant.
    Variant(SymId, SymId),
    /// The name of a struct or sum.
    Type(SymId),
    /// The name of a trait: which types two of them share is not decided statically.
    Trait(SymId),
    /// A value or a condition. The first arm that fits runs, so none of these is ambiguous.
    Opaque,
}

/// Where two tuple arms can both match.
enum Overlap {
    Disjoint,
    At(Vec<ArmCol>),
    Unknown,
}

impl ArmCol {
    /// `has(trait, type)`: does the type have the trait?
    fn intersect(a: &[ArmCol], b: &[ArmCol], has: impl Fn(SymId, SymId) -> bool) -> Overlap {
        if a.len() != b.len() {
            return Overlap::Unknown;
        }
        if a.iter().chain(b).any(|col| *col == ArmCol::Opaque) {
            return Overlap::Disjoint;
        }
        let mut meet = Vec::with_capacity(a.len());
        for (&x, &y) in a.iter().zip(b) {
            meet.push(match (x, y) {
                (ArmCol::Any, c) | (c, ArmCol::Any) => c,
                (x, y) if x == y => x,
                (ArmCol::Trait(_), ArmCol::Trait(_)) => return Overlap::Unknown,
                (ArmCol::Trait(name), one @ (ArmCol::Type(ty) | ArmCol::Variant(ty, _)))
                | (one @ (ArmCol::Type(ty) | ArmCol::Variant(ty, _)), ArmCol::Trait(name))
                    if has(name, ty) =>
                {
                    one
                }
                (ArmCol::Type(ty), one @ ArmCol::Variant(sum, _))
                | (one @ ArmCol::Variant(sum, _), ArmCol::Type(ty))
                    if ty == sum =>
                {
                    one
                }
                _ => return Overlap::Disjoint,
            });
        }
        Overlap::At(meet)
    }

    /// Is `arm` exactly the overlap `meet` (an explicit arm claiming the shared cases)?
    fn owns(arm: &[ArmCol], meet: &[ArmCol]) -> bool {
        arm == meet
    }
}

/// Notes tests by position. Where a source range stands for several types, one without a test for
/// some of them keeps the test of the others.
fn merge_tests(notes: &mut HashMap<u64, Vec<Option<Test>>>, key: u64, tests: Vec<Option<Test>>) {
    let known = notes.entry(key).or_default();
    known.resize(known.len().max(tests.len()), None);
    for (known, test) in known.iter_mut().zip(tests) {
        *known = known.or(test);
    }
}

/// Pipeline stages the compiler lowers itself (never resolved as free-function UFCS).
/// Functions every file can call without an import.
pub(crate) fn is_prelude(name: &str) -> bool {
    matches!(
        name,
        "print" | "println" | "assert_eq" | "round" | "map" | "keep" | "group_by" | "sum"
    )
}

/// Names that mean something without any definition.
pub(crate) fn is_builtin_name(name: &str) -> bool {
    is_prelude(name)
        || is_pipeline_builtin(name)
        || matches!(
            name,
            "display" | "to_str" | "debug" | "hash" | "clone" | "eq" | "cmp" | "len" | "abs"
        )
}

pub(crate) fn is_pipeline_builtin(name: &str) -> bool {
    matches!(
        name,
        "keep"
            | "map"
            | "sum"
            | "product"
            | "min"
            | "max"
            | "any"
            | "all"
            | "mean"
            | "variance"
            | "reduce"
            | "par_sum"
            | "par_product"
            | "par_min"
            | "par_max"
            | "par_mean"
            | "par_variance"
            | "par_reduce"
            | "group_by"
            | "send"
            | "try_send"
            | "recv"
            | "try_recv"
            | "close"
            | "load"
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UsageKind {
    Local,
    Parameter,
    Import,
}

#[derive(Clone, Copy, Debug)]
struct UsageInfo {
    span: Span,
    kind: UsageKind,
    used: bool,
}

pub struct SemanticAnalyzer<'a> {
    interner: &'a mut Interner,
    diagnostics: &'a mut Diagnostics,
    typed: TypedModule,
    /// Is it a copy of a generic function for some types that is being checked?
    in_copy: bool,
    scopes: Vec<HashMap<SymId, BindingInfo>>,
    usage_scopes: Vec<HashMap<SymId, UsageInfo>>,
    /// Integer values stored so far in each local, by the span that introduced it.
    int_values: HashMap<Span, Vec<(u64, TypeId)>>,
    builtins: HashMap<&'static str, TypeId>,
    in_test: bool,
    /// See [`Module::constants`].
    constants: HashSet<SymId>,
    /// See [`Module::computed`].
    computed: HashSet<u64>,
    /// The files that have a private method of this name.
    private_methods: HashMap<SymId, HashSet<u32>>,
    /// Names imported from `use std.net.http` / `use std.game.ecs` / …
    std_imports: HashSet<String>,
    /// Imported symbol → import declaration group used for E0305 accounting.
    import_uses: HashMap<SymId, Vec<SymId>>,
    /// Nested `scope { … }` depth — enables cross-spawn `@` race checks.
    scope_depth: u32,
    /// Mutable `@` captures taken by `spawn` bodies inside the current scope.
    scope_mut_captures: Vec<HashSet<SymId>>,
    /// `state` bindings and other module-root mutables (lifetime checked on return).
    root_mutable: HashSet<SymId>,
    /// Method calls whose receiver has a leading `@`: `@u.pay(5)`, and every call of the chain
    /// in `@u.pay(5).round()`.
    marked_calls: HashSet<Span>,
    /// First module item originating in the entry file after dependency merging.
    local_item_start: usize,
    /// `t: type` parameters of the signature being declared.
    type_vars: HashMap<SymId, TypeId>,
    /// The stand-ins of [`crate::generics::Generics::any`].
    any: HashMap<SymId, TypeId>,
    /// What the parameters of generic functions have to declare.
    bounds: HashMap<TypeId, Vec<SymId>>,
    /// The function whose body is checked.
    body_of: Span,
    /// The type whose method that is.
    method_of: Option<SymId>,
    /// Generic functions that take a value of unknown type for a `T`, and the calls of all.
    trusting: HashSet<Span>,
    generic_calls: Vec<GenericCall>,
    /// Lists in locals without a declared type.
    inferred_lists: HashSet<Span>,
    /// Those of them that hold anything. Known from the run before.
    loose: HashSet<Span>,
    /// Macros visible in the analyzed module, for `#name` migration hints.
    macro_names: Vec<SymId>,
    /// Where the assignment being checked names its variable.
    changed_name: Option<Span>,
    tracking_enabled: bool,
    /// Functions that repeat the parameter types of an earlier one (E0206).
    duplicates: HashSet<Span>,
    /// When true (release builds), E0303 and E0304 are errors; else warnings (A7).
    unused_as_error: bool,
    /// The same for imports that nothing needs. They change nothing, so a release build accepts them.
    imports_as_error: bool,
    /// The directory of the entry file, where `embed` starts to look. `None`: it does not matter.
    embed_from: Option<std::path::PathBuf>,
    /// Declared types of the `T?` locals that are known to be present here.
    optionals: HashMap<(SymId, Span), TypeId>,
    /// Blocks of `if`s without `else` that control does not go past.
    leaving: HashSet<Span>,
    /// Result types of trait methods, by trait and method.
    trait_methods: HashMap<(SymId, SymId), FunctionInfo>,
    generics: crate::generics::Generics,
    results: Results,
    /// Expressions that read a place of a type with a condition, or are a constant for which it
    /// holds: that type. `None` when one source range stands for several.
    exact: HashMap<u64, Option<TypeId>>,
    /// For each loop around the current statement: does a `break` leave it?
    loops: Vec<bool>,
    /// Result types of route handlers, with what to call the handler in an error.
    routes: HashMap<TypeId, String>,
    /// Calls in [`crate::generics::Generics::open`] that turned out to mean something else.
    no_open_calls: HashSet<u64>,
    /// Route handlers that are already checked against their request and response types.
    route_handlers: HashMap<Span, TypeId>,
    /// Arithmetic with a float whose other side is unknown.
    fractions: HashSet<u64>,
    /// Names of all methods, whichever type declares them.
    methods: HashSet<SymId>,
    /// Expressions that already have a type error.
    reported: HashSet<Span>,
    layouts: Layouts,
}

impl<'a> SemanticAnalyzer<'a> {
    fn arm_col(&self, pat: &WhenPattern) -> ArmCol {
        match pat {
            WhenPattern::Expr(Expr::Ident(n, _)) if self.interner.resolve(*n) == "_" => ArmCol::Any,
            WhenPattern::Expr(e) if let Some((name, is_trait)) = self.type_pattern(e) => {
                match is_trait {
                    true => ArmCol::Trait(name),
                    false => ArmCol::Type(name),
                }
            }
            WhenPattern::Expr(Expr::NamedVariant {
                sum, variant, args, ..
            }) if args.is_empty() => ArmCol::Variant(*sum, *variant),
            WhenPattern::Expr(Expr::Field { base, field, .. }) => match base.as_ref() {
                Expr::Ident(sum, _) if self.typed.sums.contains_key(sum) => {
                    ArmCol::Variant(*sum, *field)
                }
                _ => ArmCol::Opaque,
            },
            WhenPattern::VariantBind { sum, variant, .. } => ArmCol::Variant(*sum, *variant),
            _ => ArmCol::Opaque,
        }
    }

    pub fn new(interner: &'a mut Interner, diagnostics: &'a mut Diagnostics) -> Self {
        super_core::traits::intern_core(interner);
        let mut typed = TypedModule::default();
        let mut builtins = HashMap::new();
        let void = typed.types.alloc_type(TypeKind::Void);
        let bool_t = typed.types.alloc_type(TypeKind::Bool);
        let i8_t = typed.types.alloc_type(TypeKind::I8);
        let i16_t = typed.types.alloc_type(TypeKind::I16);
        let i32_t = typed.types.alloc_type(TypeKind::I32);
        let i64_t = typed.types.alloc_type(TypeKind::I64);
        let i128_t = typed.types.alloc_type(TypeKind::I128);
        let u8_t = typed.types.alloc_type(TypeKind::U8);
        let u16_t = typed.types.alloc_type(TypeKind::U16);
        let u32_t = typed.types.alloc_type(TypeKind::U32);
        let u64_t = typed.types.alloc_type(TypeKind::U64);
        let f32_t = typed.types.alloc_type(TypeKind::F32);
        let f64_t = typed.types.alloc_type(TypeKind::F64);
        let str_t = typed.types.alloc_type(TypeKind::Str);
        let infer = typed.types.alloc_type(TypeKind::Infer);
        // Not names in the source: `(` and `!` cannot start one.
        builtins.insert("()", void);
        builtins.insert("!", typed.types.alloc_type(TypeKind::Never));
        builtins.insert("bool", bool_t);
        builtins.insert("i8", i8_t);
        builtins.insert("i16", i16_t);
        builtins.insert("i32", i32_t);
        builtins.insert("i64", i64_t);
        builtins.insert("int", i64_t);
        builtins.insert("i128", i128_t);
        builtins.insert("u8", u8_t);
        builtins.insert("u16", u16_t);
        builtins.insert("u32", u32_t);
        builtins.insert("u64", u64_t);
        builtins.insert("f32", f32_t);
        builtins.insert("f64", f64_t);
        builtins.insert("str", str_t);
        builtins.insert("_", infer);
        builtins.insert("duration", typed.types.alloc_type(TypeKind::Duration));
        Self {
            interner,
            diagnostics,
            typed,
            in_copy: false,
            scopes: vec![HashMap::new()],
            usage_scopes: vec![HashMap::new()],
            int_values: HashMap::new(),
            builtins,
            in_test: false,
            constants: HashSet::new(),
            computed: HashSet::new(),
            private_methods: HashMap::new(),
            std_imports: HashSet::new(),
            import_uses: HashMap::new(),
            scope_depth: 0,
            scope_mut_captures: Vec::new(),
            root_mutable: HashSet::new(),
            marked_calls: HashSet::new(),
            local_item_start: 0,
            type_vars: HashMap::new(),
            any: HashMap::new(),
            bounds: HashMap::new(),
            body_of: Span::default(),
            method_of: None,
            trusting: HashSet::new(),
            generic_calls: Vec::new(),
            inferred_lists: HashSet::new(),
            loose: HashSet::new(),
            macro_names: Vec::new(),
            changed_name: None,
            tracking_enabled: true,
            duplicates: HashSet::new(),
            unused_as_error: false,
            imports_as_error: false,
            embed_from: None,
            optionals: HashMap::new(),
            leaving: HashSet::new(),
            trait_methods: HashMap::new(),
            generics: Default::default(),
            results: Results::default(),
            exact: HashMap::new(),
            loops: Vec::new(),
            routes: HashMap::new(),
            no_open_calls: HashSet::new(),
            route_handlers: HashMap::new(),
            fractions: HashSet::new(),
            methods: HashSet::new(),
            reported: HashSet::new(),
            layouts: Layouts::default(),
        }
    }

    /// Release builds promote unused locals and params to errors (A7).
    pub fn set_unused_as_error(&mut self, yes: bool) {
        self.unused_as_error = yes;
    }

    /// `SUPER_DENY_UNUSED=1` promotes unused imports too.
    pub fn set_imports_as_error(&mut self, yes: bool) {
        self.imports_as_error = yes;
    }

    pub fn set_std_imports(&mut self, imports: HashSet<String>) {
        self.std_imports = imports;
    }

    /// Whether item `index` comes from the entry file rather than an import or the compiler.
    fn is_local(&self, index: usize, item: &Item) -> bool {
        let generated =
            matches!(item, Item::Function(f) if f.span.file_index() == Span::GENERATED_FILE);
        index >= self.local_item_start && !generated
    }

    pub fn set_local_item_start(&mut self, start: usize) {
        self.local_item_start = start;
    }

    pub fn analyze(self, module: &Module) -> TypedModule {
        let before = self.diagnostics.len();
        let mut loose = HashSet::new();
        loop {
            let mut run = SemanticAnalyzer::new(&mut *self.interner, &mut *self.diagnostics);
            run.std_imports.clone_from(&self.std_imports);
            run.local_item_start = self.local_item_start;
            run.unused_as_error = self.unused_as_error;
            run.imports_as_error = self.imports_as_error;
            run.embed_from.clone_from(&self.embed_from);
            run.loose.clone_from(&loose);
            let (typed, found) = run.analyze_once(module);
            if found == loose {
                return typed;
            }
            // What was checked before the value was found has to be checked again.
            loose = found;
            self.diagnostics.truncate(before);
        }
    }

    fn analyze_once(mut self, module: &Module) -> (TypedModule, HashSet<Span>) {
        self.macro_names.clone_from(&module.macros);
        self.typed.hidden.clone_from(&module.hidden);
        self.generics.clone_from(&module.generics);
        self.constants.clone_from(&module.constants);
        self.computed.clone_from(&module.computed);
        self.layouts = Layouts::new(module);
        for param in std::mem::take(&mut self.generics.any) {
            let stand_in = self.typed.types.alloc_type(TypeKind::Infer);
            self.typed.stand_ins.insert(stand_in, param.name);
            self.any.insert(param.name, stand_in);
            self.typed.bounds.insert(stand_in, param.bounds.clone());
            self.bounds.insert(stand_in, param.bounds);
        }
        // What an earlier pass has reported needs no second error.
        let earlier = self.diagnostics.iter();
        self.reported = earlier
            .filter(|d| d.severity == super_core::Severity::Error)
            .map(|d| d.span)
            .collect();
        for (index, item) in module.items.iter().enumerate() {
            self.tracking_enabled = self.is_local(index, item);
            let Item::Use(import) = item else { continue };
            if let Some(&group) = import.path.last() {
                let local = import.alias.unwrap_or(group);
                // What is exported again is there for others.
                if !import.exported {
                    self.track_definition(local, import.span, UsageKind::Import);
                }
                let ty = self.builtin("_");
                self.record_symbol(
                    local,
                    ty,
                    false,
                    StorageClass::ConstExpr,
                    import.span,
                    SymbolKind::Import,
                );
                self.import_uses.entry(local).or_default().push(local);
                let brought: Vec<SymId> = if !import.bindings.is_empty() {
                    import.bindings.clone()
                } else {
                    import.selectors.clone().unwrap_or_default()
                };
                for binding in brought {
                    let visible = import
                        .renames
                        .iter()
                        .find(|(from, _)| *from == binding)
                        .map(|(_, to)| *to)
                        .unwrap_or(binding);
                    self.record_symbol(
                        visible,
                        ty,
                        false,
                        StorageClass::ConstExpr,
                        import.span,
                        SymbolKind::Import,
                    );
                    self.import_uses.entry(binding).or_default().push(local);
                    if visible != binding {
                        self.import_uses.entry(visible).or_default().push(local);
                    }
                }
            }
        }
        for item in &module.items[self.local_item_start..] {
            if let Item::Use(import) = item
                && ((import.files.iter()).any(|file| module.macro_files.contains(file))
                    || (import.bindings.iter()).any(|name| module.used.contains(name)))
                && let Some(local) = import.alias.or(import.path.last().copied())
            {
                self.mark_import(local);
            }
        }
        // Bind imported std namespaces (`http`, `ecs`, …) before name resolution.
        for ns in self.std_imports.clone() {
            if ns == "*" {
                continue;
            }
            let sym = self.interner.intern(&ns);
            let tid = self.typed.types.alloc_type(TypeKind::Module { name: sym });
            let span = self
                .typed
                .symbols
                .iter()
                .find(|symbol| symbol.name == sym && symbol.kind == SymbolKind::Import)
                .map_or_else(Span::default, |symbol| symbol.def_span);
            if let Some(symbol) = self
                .typed
                .symbols
                .iter_mut()
                .find(|symbol| symbol.name == sym && symbol.kind == SymbolKind::Import)
            {
                symbol.ty = tid;
            }
            let info = BindingInfo {
                ty: tid,
                exported: false,
                mutable: false,
                span,
            };
            self.typed.bindings.insert(sym, info.clone());
            self.scopes[0].insert(sym, info);
        }
        self.check_definitions(module);
        // Pass 1: register type names
        for (index, item) in module.items.iter().enumerate() {
            self.tracking_enabled = self.is_local(index, item);
            match item {
                Item::Struct(s) => {
                    let tid = self.alloc_struct_placeholder(s);
                    self.typed.structs.insert(s.name, tid);
                }
                Item::Sum(s) => {
                    let tid = self.alloc_sum_placeholder(s);
                    self.typed.sums.insert(s.name, tid);
                }
                _ => {}
            }
        }
        // Trait names, so `x: Trait` resolves in fields and parameters, and who declares them.
        for (index, item) in module.items.iter().enumerate() {
            self.tracking_enabled = self.is_local(index, item);
            match item {
                Item::Trait(tr) => {
                    let names = tr.methods.iter().map(|method| method.name);
                    self.typed.traits.insert(tr.name, names.collect());
                    let lines = tr.methods.iter().map(|m| self.trait_method_line(m));
                    self.typed.trait_sigs.insert(tr.name, lines.collect());
                }
                _ => {
                    if let Some(owner) = TypeWithMethods::of(item).filter(|t| !t.traits.is_empty())
                    {
                        self.typed.impls.insert(owner.name, owner.traits.to_vec());
                    }
                }
            }
        }
        // Pass 2: fill layouts
        for (index, item) in module.items.iter().enumerate() {
            self.tracking_enabled = self.is_local(index, item);
            match item {
                Item::Struct(s) if s.refinement.is_none() => self.define_struct(s),
                Item::Sum(s) => self.define_sum(s),
                _ => {}
            }
        }
        self.define_refined(module);
        self.tracking_enabled = false;
        self.check_bounds();
        // Pass 3: signatures first, so bindings and bodies may use functions declared later.
        for (index, item) in module.items.iter().enumerate() {
            self.tracking_enabled = self.is_local(index, item);
            match item {
                Item::Function(f) => self.declare_function(f),
                Item::Struct(StructDef { methods, .. }) | Item::Sum(SumDef { methods, .. }) => {
                    for m in methods {
                        self.declare_function(m);
                    }
                }
                _ => {}
            }
        }
        for item in &module.items {
            let Item::Trait(tr) = item else { continue };
            let own = TypeKind::TraitBound { name: tr.name };
            let own = self.typed.types.alloc_type(own);
            for method in &tr.methods {
                let mut info =
                    self.signature(&[], &method.params, method.ret.as_ref(), method.span);
                if let Some((_, receiver, _)) = info.params.first_mut() {
                    *receiver = own;
                }
                (info.private, info.owner) = (method.private, Some(tr.name));
                self.trait_methods.insert((tr.name, method.name), info);
            }
        }
        // Pass 3b: bindings
        for (index, item) in module.items.iter().enumerate() {
            self.tracking_enabled = self.is_local(index, item);
            match item {
                Item::Binding(b) => {
                    let ty = self.check_binding(b);
                    self.record_symbol(
                        b.name,
                        ty,
                        b.mutable,
                        if b.comptime {
                            StorageClass::ConstExpr
                        } else {
                            self.storage_for_type(ty, false)
                        },
                        b.span,
                        if b.comptime {
                            SymbolKind::Const
                        } else {
                            SymbolKind::Binding
                        },
                    );
                    self.note_binding_docs(b.name, b.docs);
                    self.typed.bindings.insert(
                        b.name,
                        BindingInfo {
                            ty,
                            exported: b.exported,
                            mutable: b.mutable,
                            span: b.span,
                        },
                    );
                    self.scopes[0].insert(
                        b.name,
                        BindingInfo {
                            ty,
                            exported: b.exported,
                            mutable: b.mutable,
                            span: b.span,
                        },
                    );
                }
                Item::Struct(s) => self.check_field_defaults(s),
                Item::State(s) => {
                    let declared = s.ty.as_ref().map(|t| self.resolve_type_expr(t));
                    let mut ty = self.check_expr(&s.value, declared);
                    if let Some(declared) = declared {
                        ty = declared;
                    } else if matches!(s.value, Expr::None(_)) {
                        // `state db = none`: whatever is stored later.
                        ty = self.typed.types.alloc_type(TypeKind::Infer);
                    } else {
                        ty = self.inferred(s.span, ty);
                    }
                    self.note_binding_docs(s.name, s.docs);
                    self.typed.states.insert(s.name, ty);
                    self.root_mutable.insert(s.name);
                    self.record_symbol(
                        s.name,
                        ty,
                        true,
                        StorageClass::StackLocal,
                        s.span,
                        SymbolKind::Binding,
                    );
                    self.scopes[0].insert(
                        s.name,
                        BindingInfo {
                            ty,
                            exported: true,
                            mutable: true,
                            span: s.span,
                        },
                    );
                }
                _ => {}
            }
        }
        // Pass 4: function / method bodies
        for (index, item) in module.items.iter().enumerate() {
            self.tracking_enabled = self.is_local(index, item);
            match item {
                Item::Function(f) => {
                    // A law is a test that has parameters.
                    self.in_test = f.is_verify_only();
                    self.check_function_body(f);
                    self.in_test = false;
                }
                Item::Struct(s) => {
                    for m in &s.methods {
                        self.check_function_body(m);
                    }
                }
                Item::Sum(s) => {
                    for m in &s.methods {
                        self.check_function_body(m);
                    }
                }
                Item::Trait(tr) => self.check_unused_trait(tr),
                Item::Test(t) => {
                    self.in_test = true;
                    self.check_block(&t.body);
                    self.in_test = false;
                }
                _ => {}
            }
        }
        self.tracking_enabled = true;
        self.test_generic_calls();
        self.check_init_order(module);
        self.check_trait_impls(module);
        self.check_language_traits(module);
        self.finish_usage_scope(0);
        self.note_taken();
        (self.typed, self.loose)
    }

    /// `Heap[Task]` where `Heap[T: Ord]` is declared: `Task` has to declare `Ord`.
    fn check_bounds(&mut self) {
        for bound in std::mem::take(&mut self.generics.bounds) {
            let ty = self.resolve_type_expr(&bound.arg);
            if self.check_bound_name(bound.wants, bound.span) {
                self.check_bound(ty, bound.wants, &bound.given, &bound.by, bound.span);
            }
        }
    }

    fn check_bound_name(&mut self, wants: SymId, span: Span) -> bool {
        self.mark_used(wants);
        let label = self.interner.resolve(wants);
        let label = super_core::names::plain(label).into_owned();
        let known = self.typed.traits.contains_key(&wants)
            || self.generics.is_pattern_of_trait(wants)
            || super_core::traits::core_trait(&label).is_some();
        if !known && !self.report_hidden(wants, span) {
            let message = format!("unknown trait `{label}`");
            let help = "declare it with `Name = trait { … }`, or import it";
            self.report_type(span, err::E0203, message, help);
        }
        known
    }

    fn check_bound(&mut self, ty: TypeId, wants: SymId, given: &[TypeExpr], by: &str, span: Span) {
        if !self.conforms_with(ty, wants, given) {
            let name = self.type_name(ty);
            let label = self.interner.resolve(wants);
            let mut label = super_core::names::plain(label).into_owned();
            if !given.is_empty() {
                let given: Vec<_> = given.iter().map(|ty| ty.text(self.interner)).collect();
                label = format!("{label}[{}]", given.join(", "));
                label = super_core::names::plain(&label).into_owned();
            }
            let message = format!("`{name}` does not declare `{label}`");
            let own = matches!(
                self.kind(ty),
                TypeKind::Struct { .. } | TypeKind::Sum { .. }
            );
            let help = match own {
                true => format!("`{by}` needs it: write `{name}: {label} = {{ … }}`"),
                false if self.is_stand_in(ty) => match name.rsplit_once('.') {
                    Some((_, item)) => {
                        format!(
                            "`{by}` needs it: ask for it in the trait, `{item}: type + {label}`"
                        )
                    }
                    None => {
                        format!("`{by}` needs it: ask for it here too, as in `{name}: {label}`")
                    }
                },
                false => format!("`{by}` needs it, and only a type of your own can declare it"),
            };
            self.report_type(span, err::E0203, message, help);
            return;
        }
        // `a + b` of two `T: Add` is taken to be a `T`.
        let label = super_core::names::plain(self.interner.resolve(wants)).into_owned();
        let method = match label.as_str() {
            "Add" => "add",
            "Sub" => "sub",
            "Mul" => "mul",
            "Div" => "div",
            "Rem" => "rem",
            "Neg" => "neg",
            _ => return,
        };
        let (TypeKind::Struct { name, .. } | TypeKind::Sum { name, .. }) = *self.kind(ty) else {
            return;
        };
        if self.typed.traits.contains_key(&wants) {
            return;
        }
        if let Some(gives) = self.method_result(name, method)
            && self.is_known(gives)
            && self.fit(gives, ty) == Fit::No
        {
            let (name, gives) = (self.type_name(ty), self.type_name(gives));
            let message = format!("`{method}` of `{name}` gives `{gives}`");
            let help = format!("`{by}` needs one that gives a `{name}`");
            self.report_type(span, err::E0203, message, help);
        }
    }

    /// The type that a bare `Tree` stands for next to a value of type `near`.
    fn instance_of(&mut self, name: SymId, near: Option<TypeId>, span: Span) -> SymId {
        if !self.generics.is_pattern(name) {
            return name;
        }
        let mut near = near;
        while let Some(ty) = near {
            match *self.kind(ty) {
                TypeKind::Optional(inner) | TypeKind::Error(inner) => near = Some(inner),
                TypeKind::Sum { name: own, .. } => {
                    if self.generics.origin.get(&own) == Some(&name) {
                        self.typed.instances.insert(span_key(span), own);
                        return own;
                    }
                    break;
                }
                _ => break,
            }
        }
        let label = self.interner.resolve(name);
        let label = super_core::names::plain(label).into_owned();
        self.report_type(
            span,
            err::E0203,
            format!("`{label}` is generic, and it is not known for which type"),
            format!("write the types, as in `{label}[i64]`"),
        );
        name
    }

    /// Every `: Trait` in the header of a type must name a trait and supply each required method.
    ///
    /// Arity, receiver mutability, parameter types, and the return type all
    /// have to match. The receiver's type is the owner on each side, so it is
    /// not compared. A trait parameter typed `_` accepts any implementation type.
    fn check_trait_impls(&mut self, module: &Module) {
        let mut required: HashMap<SymId, Vec<TraitMethod>> = HashMap::new();
        for item in &module.items {
            if let Item::Trait(tr) = item {
                required.insert(tr.name, tr.methods.clone());
            }
        }
        for (index, item) in module.items.iter().enumerate() {
            let Some(owner) = TypeWithMethods::of(item) else {
                continue;
            };
            self.tracking_enabled = self.is_local(index, item);
            for trait_name in owner.traits {
                self.mark_used(*trait_name);
                let Some(methods) = required.get(trait_name) else {
                    let trait_label = self.interner.resolve(*trait_name).to_string();
                    if super_core::traits::core_trait(&trait_label).is_some() {
                        self.check_core_impl(&owner, &trait_label);
                        continue;
                    }
                    if self.report_hidden(*trait_name, owner.span) {
                        continue;
                    }
                    self.diagnostics.error_code_help(
                        DiagnosticKind::Type,
                        owner.span,
                        err::E0203,
                        format!("unknown trait `{trait_label}`"),
                        "declare it with `+Name = trait { … }` before the type",
                    );
                    continue;
                };
                let type_label = self.interner.resolve(owner.name).to_string();
                let trait_label = self.interner.resolve(*trait_name).to_string();
                for need in methods {
                    let method_label = self.interner.resolve(need.name).to_string();
                    let Some(method) = owner.methods.iter().find(|method| method.name == need.name)
                    else {
                        self.diagnostics.error_code_help(
                            DiagnosticKind::Type,
                            owner.span,
                            err::E0203,
                            format!(
                                "`{type_label}` does not satisfy `{trait_label}`: missing `{method_label}`"
                            ),
                            format!(
                                "add `+{}`",
                                self.trait_method_line(need)
                            ),
                        );
                        continue;
                    };
                    if method.params.len() != need.params.len() {
                        self.diagnostics.error_code_help(
                            DiagnosticKind::Type,
                            method.span,
                            err::E0203,
                            format!(
                                "`{type_label}.{method_label}` has {} parameter(s); `{trait_label}` requires {}",
                                method.params.len(),
                                need.params.len()
                            ),
                            format!("write `+{}`", self.trait_method_line(need)),
                        );
                        continue;
                    }
                    self.check_trait_signature(
                        &type_label,
                        &trait_label,
                        &method_label,
                        need,
                        method,
                    );
                }
            }
        }
    }

    /// Language traits are ambient. A definition that drifts from the compiler
    /// table, or a method that matches one and is not declared, is `E0204`.
    fn check_language_traits(&mut self, module: &Module) {
        for item in &module.items {
            if let Item::Trait(tr) = item {
                let name = self.interner.resolve(tr.name).to_string();
                if let Some(expected) = super_core::traits::core_trait(&name) {
                    self.check_core_definition(tr, expected);
                }
            }
        }
        for item in &module.items {
            let Some(owner) = TypeWithMethods::of(item) else {
                continue;
            };
            for method in owner.methods {
                let method_name = self.interner.resolve(method.name).to_string();
                let Some((expected_trait, expected)) =
                    super_core::traits::core_method(&method_name)
                else {
                    continue;
                };
                if !self.method_matches_core(method, expected) {
                    continue;
                }
                // A trait of the program may ask for a method of this name too.
                let declared = owner.traits.iter().any(|name| {
                    self.interner.resolve(*name) == expected_trait.name
                        || self.trait_methods.contains_key(&(*name, method.name))
                });
                if declared {
                    continue;
                }
                let type_label = self.interner.resolve(owner.name).to_string();
                self.diagnostics.error_code_help(
                    DiagnosticKind::Type,
                    method.span,
                    err::E0204,
                    format!(
                        "`{type_label}.{method_name}` implements `{0}` but `{type_label}` does not declare it",
                        expected_trait.name
                    ),
                    format!(
                        "write `+{type_label}: {0}` so `+`, `==`, `\"{{…}}\"`, and the other witnesses call this method",
                        expected_trait.name
                    ),
                );
            }
        }
    }

    fn check_core_definition(
        &mut self,
        tr: &crate::ast::TraitDef,
        expected: &super_core::traits::CoreTrait,
    ) {
        if tr.methods.len() != expected.methods.len() {
            self.diagnostics.error_code_help(
                DiagnosticKind::Type,
                tr.span,
                err::E0204,
                format!(
                    "`{}` is a language trait and must declare exactly {} method(s)",
                    expected.name,
                    expected.methods.len()
                ),
                "match `std.core.traits`; the compiler witness and the source must agree",
            );
            return;
        }
        for need in expected.methods {
            let Some(got) = tr
                .methods
                .iter()
                .find(|method| self.interner.resolve(method.name) == need.name)
            else {
                self.diagnostics.error_code_help(
                    DiagnosticKind::Type,
                    tr.span,
                    err::E0204,
                    format!("`{}` is missing `{}`", expected.name, need.name),
                    "the language trait table is the witness used by every backend",
                );
                continue;
            };
            if !self.trait_method_matches_core(got, need) {
                self.diagnostics.error_code_help(
                    DiagnosticKind::Type,
                    got.span,
                    err::E0204,
                    format!(
                        "`{}.{}` does not match the language witness",
                        expected.name, need.name
                    ),
                    self.core_method_hint(need),
                );
            }
        }
    }

    fn check_core_impl(&mut self, owner: &TypeWithMethods, trait_label: &str) {
        let Some(expected) = super_core::traits::core_trait(trait_label) else {
            return;
        };
        let type_label = self.interner.resolve(owner.name);
        for need in expected.methods {
            let Some(method) = owner
                .methods
                .iter()
                .find(|method| self.interner.resolve(method.name) == need.name)
            else {
                self.diagnostics.error_code_help(
                    DiagnosticKind::Type,
                    owner.span,
                    err::E0203,
                    format!(
                        "`{type_label}` does not satisfy `{trait_label}`: missing `{}`",
                        need.name
                    ),
                    self.core_method_hint(need),
                );
                continue;
            };
            if !self.method_matches_core(method, need) {
                self.diagnostics.error_code_help(
                    DiagnosticKind::Type,
                    method.span,
                    err::E0203,
                    format!(
                        "`{type_label}.{}` does not match `{trait_label}`",
                        need.name
                    ),
                    self.core_method_hint(need),
                );
            }
        }
    }

    fn method_matches_core(
        &self,
        method: &Function,
        expected: &super_core::traits::CoreMethod,
    ) -> bool {
        if method.params.len() != expected.params as usize {
            return false;
        }
        let receiver = method.params.first();
        let is_self = receiver.is_some_and(|param| self.interner.resolve(param.name) == "self");
        if expected.has_self != is_self {
            return false;
        }
        if expected.has_self && receiver.is_some_and(|param| param.mutable) != expected.mutable_self
        {
            return false;
        }
        match expected.ret {
            Some(ret) => method
                .ret
                .as_ref()
                .is_some_and(|got| self.format_type_expr(got) == ret),
            None => true,
        }
    }

    fn trait_method_matches_core(
        &self,
        method: &crate::ast::TraitMethod,
        expected: &super_core::traits::CoreMethod,
    ) -> bool {
        if method.params.len() != expected.params as usize {
            return false;
        }
        let receiver = method.params.first();
        let is_self = receiver.is_some_and(|param| self.interner.resolve(param.name) == "self");
        if expected.has_self != is_self {
            return false;
        }
        if expected.has_self && receiver.is_some_and(|param| param.mutable) != expected.mutable_self
        {
            return false;
        }
        match expected.ret {
            Some(ret) => method
                .ret
                .as_ref()
                .is_some_and(|got| self.format_type_expr(got) == ret),
            None => true,
        }
    }

    fn core_method_hint(&self, method: &super_core::traits::CoreMethod) -> String {
        let mut line = String::new();
        if method.mutable_self {
            line.push('@');
        }
        if method.has_self {
            line.push_str("self");
            if method.params > 1 {
                line.push_str(", ");
                line.push_str("other");
            }
        } else if method.params == 1 {
            line.push_str("value");
        }
        let mut text = format!("+{}({line})", method.name);
        if let Some(ret) = method.ret {
            text.push_str(" : ");
            text.push_str(ret);
        }
        format!("write `{text}`")
    }

    fn check_trait_signature(
        &mut self,
        type_label: &str,
        trait_label: &str,
        method_label: &str,
        need: &TraitMethod,
        method: &Function,
    ) {
        for (need_param, got_param) in need.params.iter().zip(method.params.iter()) {
            if need_param.mutable != got_param.mutable {
                let expected = if need_param.mutable { "@self" } else { "self" };
                let found = if got_param.mutable { "@self" } else { "self" };
                self.diagnostics.error_code_help(
                    DiagnosticKind::Type,
                    got_param.span,
                    err::E0203,
                    format!(
                        "`{type_label}.{method_label}` takes `{found}`; `{trait_label}` requires `{expected}`"
                    ),
                    format!("write `+{}`", self.trait_method_line(need)),
                );
            }
            let receiver = self.interner.resolve(need_param.name) == "self";
            if !receiver && !self.type_expr_satisfies(&need_param.ty, &got_param.ty) {
                self.diagnostics.error_code_help(
                    DiagnosticKind::Type,
                    got_param.span,
                    err::E0203,
                    format!(
                        "`{type_label}.{method_label}` parameter `{}` is `{}`; `{trait_label}` requires `{}`",
                        self.interner.resolve(need_param.name),
                        self.format_type_expr(&got_param.ty),
                        self.format_type_expr(&need_param.ty)
                    ),
                    format!("write `+{}`", self.trait_method_line(need)),
                );
            }
        }
        if let Some(need_ret) = &need.ret {
            let matches = method
                .ret
                .as_ref()
                .is_some_and(|got| self.type_expr_satisfies(need_ret, got));
            if !matches {
                let found = method
                    .ret
                    .as_ref()
                    .map(|ty| self.format_type_expr(ty))
                    .unwrap_or_else(|| "no return type".to_string());
                self.diagnostics.error_code_help(
                    DiagnosticKind::Type,
                    method.span,
                    err::E0203,
                    format!(
                        "`{type_label}.{method_label}` returns `{found}`; `{trait_label}` requires `{}`",
                        self.format_type_expr(need_ret)
                    ),
                    format!("write `+{}`", self.trait_method_line(need)),
                );
            }
        }
    }

    fn trait_method_line(&self, method: &TraitMethod) -> String {
        let params: Vec<String> = method
            .params
            .iter()
            .map(|param| {
                let mut piece = String::new();
                if param.mutable {
                    piece.push('@');
                }
                let name = self.interner.resolve(param.name);
                piece.push_str(name);
                if name != "self" {
                    let ty = self.format_type_expr(&param.ty);
                    if ty != "_" {
                        piece.push_str(": ");
                        piece.push_str(&ty);
                    }
                }
                piece
            })
            .collect();
        let mut line = format!(
            "{}({})",
            self.interner.resolve(method.name),
            params.join(", ")
        );
        if let Some(ret) = &method.ret {
            line.push_str(" : ");
            line.push_str(&self.format_type_expr(ret));
        }
        line
    }

    fn format_type_expr(&self, ty: &TypeExpr) -> String {
        ty.text(self.interner)
    }

    /// A trait type of `_` accepts whatever the method wrote. Every other form must match.
    fn type_expr_satisfies(&self, required: &TypeExpr, got: &TypeExpr) -> bool {
        if let TypeExpr::Named(name, _) = required
            && self.interner.resolve(*name) == "_"
        {
            return true;
        }
        required.text(self.interner) == got.text(self.interner)
    }

    fn alloc_struct_placeholder(&mut self, s: &StructDef) -> TypeId {
        self.typed.types.alloc_type(TypeKind::Struct {
            name: s.name,
            fields: vec![],
            size: 0,
            align: 8,
        })
    }

    fn alloc_sum_placeholder(&mut self, s: &SumDef) -> TypeId {
        self.typed.types.alloc_type(TypeKind::Sum {
            name: s.name,
            variants: vec![],
            size: 16,
        })
    }

    /// Defaults may call functions and use constants, so this runs after those are declared.
    fn check_field_defaults(&mut self, s: &StructDef) {
        for f in &s.fields {
            if let Some(default) = &f.default {
                let ty = self.resolve_type_expr(&f.ty);
                let _ = self.check_expr(default, Some(ty));
            }
        }
    }

    fn define_struct(&mut self, s: &StructDef) {
        let Some(&tid) = self.typed.structs.get(&s.name) else {
            return;
        };
        let types: Vec<TypeExpr> = s.fields.iter().map(|f| f.ty.clone()).collect();
        let (offsets, whole) = self.layouts.place_all(&types, self.interner);
        let mut fields = Vec::new();
        for (f, offset) in s.fields.iter().zip(offsets) {
            let ty = self.resolve_type_expr(&f.ty);
            fields.push(FieldLayout {
                name: f.name,
                ty,
                offset,
                private: f.private,
                required: f.default.is_none()
                    && !matches!(self.kind(ty), TypeKind::Infer | TypeKind::Optional(_)),
                file: s.span.file_index(),
                docs: f.docs,
            });
        }
        self.note_type_docs(s.name, s.docs);
        *self.typed.types.get_type_mut(tid) = TypeKind::Struct {
            name: s.name,
            fields,
            size: whole.size,
            align: whole.align,
        };
    }

    fn define_sum(&mut self, s: &SumDef) {
        let Some(&tid) = self.typed.sums.get(&s.name) else {
            return;
        };
        let whole = self.layouts.of_name(s.name, self.interner);
        let mut variants = Vec::new();
        for (i, v) in s.variants.iter().enumerate() {
            let mut fields = Vec::new();
            for (n, te) in &v.fields {
                let ty = self.resolve_type_expr(te);
                fields.push((*n, ty));
            }
            variants.push(VariantLayout {
                name: v.name,
                tag: i as u32,
                fields,
                docs: v.docs,
            });
        }
        self.note_type_docs(s.name, s.docs);
        *self.typed.types.get_type_mut(tid) = TypeKind::Sum {
            name: s.name,
            variants,
            size: whole.map_or(0, |whole| whole.size),
        };
    }

    /// Free functions key by short name; methods by `Type.method`.
    fn function_key(&mut self, f: &Function) -> SymId {
        match f.owner {
            Some(owner) => {
                let q = format!(
                    "{}.{}",
                    self.interner.resolve(owner),
                    self.interner.resolve(f.name)
                );
                self.interner.intern(&q)
            }
            None => f.name,
        }
    }

    fn is_module_binding(&self, name: SymId) -> bool {
        self.typed.bindings.get(&name).is_some_and(|info| {
            matches!(self.typed.types.get_type(info.ty), TypeKind::Module { .. })
        })
    }

    /// What a declaration says, before anything is known about its owner.
    fn signature(
        &mut self,
        own: &[TypeParam],
        takes: &[Param],
        ret: Option<&TypeExpr>,
        span: Span,
    ) -> FunctionInfo {
        let mut generics = Vec::with_capacity(own.len());
        for param in own {
            let stand_in = self.typed.types.alloc_type(TypeKind::Infer);
            self.typed.stand_ins.insert(stand_in, param.name);
            self.type_vars.insert(param.name, stand_in);
            for bound in &param.bounds {
                self.check_bound_name(*bound, param.span);
            }
            self.typed.bounds.insert(stand_in, param.bounds.clone());
            self.bounds.insert(stand_in, param.bounds.clone());
            generics.push((stand_in, param.bounds.clone()));
        }
        let mut params = Vec::new();
        let mut param_tys = Vec::new();
        let mut trait_params = Vec::new();
        let mut param_ranks = Vec::new();
        let mut type_params = Vec::new();
        for (i, p) in takes.iter().enumerate() {
            if matches!(p.ty, TypeExpr::Type(_)) {
                let stand_in = self.typed.types.alloc_type(TypeKind::Infer);
                self.type_vars.insert(p.name, stand_in);
                type_params.push((i, stand_in));
            }
            let (ty, trait_bound, rank) = self.resolve_param_type(&p.ty);
            params.push((p.name, ty, p.mutable));
            param_tys.push(ty);
            trait_params.push(trait_bound);
            param_ranks.push(rank as u8);
        }
        let ret = match ret {
            Some(ty) => self.resolve_type_expr(ty),
            None => self.builtin("_"),
        };
        self.type_vars.clear();
        let ty = self.typed.types.alloc_type(TypeKind::Func {
            params: param_tys,
            ret,
        });
        FunctionInfo {
            ty,
            exported: false,
            private: false,
            params,
            trait_params,
            param_ranks,
            span,
            owner: None,
            docs: self.interner.intern(""),
            type_params,
            generics,
        }
    }

    fn declare_function(&mut self, f: &Function) {
        let key = self.function_key(f);
        let takes_self = f
            .params
            .first()
            .is_some_and(|p| self.interner.resolve(p.name) == "self");
        if f.owner.is_some() && takes_self {
            self.methods.insert(f.name);
            if f.private {
                let files = self.private_methods.entry(f.name).or_default();
                files.insert(f.span.file_index());
            }
        }
        let info = FunctionInfo {
            exported: f.exported,
            private: f.private,
            owner: f.owner,
            docs: f.docs,
            ..self.signature(&f.generics, &f.params, f.ret.as_ref(), f.span)
        };
        // E0206: identical canonical parameter types + @ flags in the same family.
        // Cross-module imports often export the same host wrapper (`sha256_hex` in both
        // `std.sec.hash` and `std.sec.crypto`); keep the first binding and skip the
        // duplicate. Same-file / local redefinitions still error (`tracking_enabled`).
        if let Some(family) = self.typed.families.get(&key) {
            for prior in family {
                if Self::same_overload_signature(prior, &info) {
                    if !self.tracking_enabled {
                        return;
                    }
                    self.duplicates.insert(f.span);
                    self.diagnostics.error_code_help(
                        DiagnosticKind::Type,
                        f.span,
                        err::E0206,
                        format!(
                            "duplicate overload `{}` with identical parameter types",
                            self.interner.resolve(f.name)
                        ),
                        "change a parameter type, arity, trait bound, or `@` mutability",
                    );
                    // Still record secondary span on the prior definition.
                    self.diagnostics.error_code_help(
                        DiagnosticKind::Type,
                        prior.span,
                        err::E0206,
                        format!(
                            "previous definition of `{}` here",
                            self.interner.resolve(f.name)
                        ),
                        "overloads must differ in arity, types, traits, or `@`",
                    );
                    return;
                }
            }
        }
        self.typed
            .families
            .entry(key)
            .or_default()
            .push(info.clone());
        // Primary slot: keep the first overload for hover / single-lookup paths.
        self.typed.functions.entry(key).or_insert(info);
    }

    fn same_overload_signature(a: &FunctionInfo, b: &FunctionInfo) -> bool {
        if a.params.len() != b.params.len() {
            return false;
        }
        a.params
            .iter()
            .zip(b.params.iter())
            .all(|((_, ta, ma), (_, tb, mb))| ta == tb && ma == mb)
            && a.trait_params == b.trait_params
    }

    /// Resolve a parameter type annotation, detecting trait constraints.
    fn resolve_param_type(&mut self, te: &TypeExpr) -> (TypeId, Option<SymId>, SpecRank) {
        match te {
            TypeExpr::Named(name, _) => {
                let s = self.interner.resolve(*name);
                if s == "_" {
                    let ty = self.typed.types.alloc_type(TypeKind::Infer);
                    return (ty, None, SpecRank::Unconstrained);
                }
                // A type parameter hides a trait of the same name.
                if self.typed.traits.contains_key(name) && !self.type_vars.contains_key(name) {
                    let ty = self
                        .typed
                        .types
                        .alloc_type(TypeKind::TraitBound { name: *name });
                    return (ty, Some(*name), SpecRank::Trait);
                }
                if let Some(ty) = self.lookup_named_type(*name) {
                    let rank = match self.typed.types.get_type(ty) {
                        TypeKind::Sum { .. } => SpecRank::Variant,
                        TypeKind::Infer if self.bounds.get(&ty).is_some_and(|b| !b.is_empty()) => {
                            SpecRank::Trait
                        }
                        TypeKind::Infer => SpecRank::Unconstrained,
                        _ => SpecRank::Concrete,
                    };
                    return (ty, None, rank);
                }
                (self.resolve_type_expr(te), None, SpecRank::Concrete)
            }
            _ => {
                let ty = self.resolve_type_expr(te);
                let rank = match self.typed.types.get_type(ty) {
                    TypeKind::Infer => SpecRank::Unconstrained,
                    TypeKind::TraitBound { .. } => SpecRank::Trait,
                    TypeKind::Sum { .. } => SpecRank::Variant,
                    _ => SpecRank::Concrete,
                };
                (ty, None, rank)
            }
        }
    }

    fn note_type_docs(&mut self, name: SymId, docs: SymId) {
        if !self.interner.resolve(docs).is_empty() {
            self.typed.type_docs.insert(name, docs);
        }
    }

    fn note_binding_docs(&mut self, name: SymId, docs: SymId) {
        if !self.interner.resolve(docs).is_empty() {
            self.typed.binding_docs.insert(name, docs);
        }
    }

    /// Each type with the trait has the methods that the trait gives a body, and they are checked
    /// there. As long as there is no such type, all that is known of `self` is the trait.
    fn check_unused_trait(&mut self, tr: &TraitDef) {
        if self.typed.impls.values().any(|t| t.contains(&tr.name)) {
            return;
        }
        for method in &tr.methods {
            let Some(body) = &method.body else { continue };
            let Some(info) = self.trait_methods.get(&(tr.name, method.name)).cloned() else {
                continue;
            };
            let f = Function {
                exported: tr.exported,
                private: false,
                name: method.name,
                owner: Some(tr.name),
                generics: Vec::new(),
                params: method.params.clone(),
                ret: method.ret.clone(),
                body: body.clone(),
                span: method.span,
                attrs: Vec::new(),
                docs: method.docs,
            };
            self.push_scope();
            self.check_body_with(&f, info);
            self.pop_scope();
        }
    }

    fn check_function_body(&mut self, f: &Function) {
        if self.duplicates.contains(&f.span) {
            // Its parameters were not recorded, so every use of one would be reported too.
            return;
        }
        self.push_scope();
        let key = self.function_key(f);
        let body_info = self
            .typed
            .families
            .get(&key)
            .and_then(|fam| fam.iter().find(|i| i.span == f.span).cloned())
            .or_else(|| self.typed.functions.get(&key).cloned());
        // The names of copies have the types in them, as in `top[i64]` and `Stack[i64].push`.
        self.in_copy = self.interner.resolve(key).contains('[');
        if let Some(info) = body_info {
            self.check_body_with(f, info);
        }
        self.in_copy = false;
        self.pop_scope();
    }

    fn check_body_with(&mut self, f: &Function, info: FunctionInfo) {
        for (name, ty, mutable) in info.params {
            let param = f.params.iter().find(|p| p.name == name);
            let span = param.map_or(f.span, |p| p.span);
            self.scopes.last_mut().unwrap().insert(
                name,
                BindingInfo {
                    ty,
                    exported: false,
                    mutable,
                    span,
                },
            );
            let comptime = f.params.iter().any(|p| p.name == name && p.comptime);
            self.record_symbol(
                name,
                ty,
                mutable,
                if comptime {
                    StorageClass::ConstExpr
                } else {
                    StorageClass::Param
                },
                span,
                if comptime {
                    SymbolKind::Const
                } else {
                    SymbolKind::Param
                },
            );
            self.track_definition(name, span, UsageKind::Parameter);
        }
        let ret = match self.typed.types.get_type(info.ty) {
            TypeKind::Func { ret, .. } => *ret,
            _ => self.builtin("_"),
        };
        let own = f.generics.iter().zip(&info.generics);
        self.type_vars = own.map(|(p, (stand_in, _))| (p.name, *stand_in)).collect();
        let outer = std::mem::replace(&mut self.body_of, f.span);
        let outer_type = std::mem::replace(&mut self.method_of, f.owner);
        let _ = self.check_body(&f.body, Some(ret), f.span);
        self.body_of = outer;
        self.method_of = outer_type;
        self.type_vars.clear();
    }

    fn report_no_loop(&mut self, word: &str, span: Span) {
        self.report_type(
            span,
            err::E0001,
            format!("`{word}` outside of a loop"),
            "a function ends with `return`",
        );
    }

    /// Returns the type of the variable: the one written down, or that of its value.
    fn check_binding(&mut self, b: &Binding) -> TypeId {
        match &b.ty {
            Some(declared) => {
                let ty = self.resolve_type_expr(declared);
                let _ = self.check_expr(&b.value, Some(ty));
                ty
            }
            None => {
                let ty = self.check_expr(&b.value, None);
                self.held(&b.value, ty)
            }
        }
    }

    /// Returns whether control never goes on to the next statement.
    fn check_stmt(&mut self, stmt: &Stmt) -> bool {
        match stmt {
            Stmt::Binding(b) => {
                // `name = value` updates a local; a module-level name or an import gets hidden
                // by a new local.
                if let Some(local) = self.find_local(b.name) {
                    let local = self.as_declared(b.name, local);
                    if let Some(declared) = &b.ty {
                        let ty = self.resolve_type_expr(declared);
                        self.expect(ty, local.ty, b.span);
                    }
                    self.record_reference(b.name, b.span, local.span);
                    self.store_local(b.name, &local, &b.value);
                    self.forget_present(b.name);
                } else {
                    let mut ty = self.check_binding(b);
                    self.int_values.remove(&b.span);
                    if b.ty.is_none() {
                        self.note_int_value(b.span, b.value.span(), ty);
                        ty = self.inferred(b.span, ty);
                    }
                    let kind = if b.comptime {
                        SymbolKind::Const
                    } else {
                        SymbolKind::Local
                    };
                    self.bind_local(b.name, ty, b.mutable, b.span, kind);
                }
            }
            Stmt::Destructure {
                fields,
                value,
                span,
            } => {
                let ty = self.check_expr(value, None);
                for (src, local) in fields {
                    let ty = self.field_type(ty, *src, *span);
                    let ty = self.plain(ty);
                    // Like `a, b = …`, it changes the variables that are there.
                    if let Some(known) = self.find_local(*local) {
                        self.forget_present(*local);
                        self.mark_set(*local, &known);
                        self.record_reference(*local, *span, known.span);
                        self.expect(ty, known.ty, *span);
                    } else {
                        self.bind_local(*local, ty, false, *span, SymbolKind::Local);
                    }
                }
            }
            Stmt::Expr(e) => {
                let ty = self.check_unused(e);
                if let Expr::If {
                    cond,
                    then_block,
                    else_block: None,
                    ..
                } = e
                    && self.leaving.remove(&then_block.span)
                {
                    self.assume(cond, false);
                }
                return self.is_never(ty);
            }
            Stmt::Return(value, span) => {
                self.check_return(value.as_ref(), *span);
                return true;
            }
            Stmt::Ensure {
                cond, else_block, ..
            } => {
                self.check_condition(cond);
                if self.assuming(cond, false, |sema| sema.check_block(else_block)) {
                    self.assume(cond, true);
                }
            }
            Stmt::While { cond, body, .. } => {
                self.forget_changed(body);
                self.check_condition(cond);
                let broken = self.assuming(cond, true, |sema| sema.check_loop_body(body));
                return matches!(cond, Expr::Bool(true, _)) && !broken;
            }
            Stmt::Loop { body, .. } => {
                self.forget_changed(body);
                return !self.check_loop_body(body);
            }
            Stmt::Break(span) => {
                match self.loops.last_mut() {
                    Some(broken) => *broken = true,
                    None => self.report_no_loop("break", *span),
                }
                return true;
            }
            Stmt::Continue(span) => {
                if self.loops.is_empty() {
                    self.report_no_loop("continue", *span);
                }
                return true;
            }
            Stmt::MultiAssign {
                targets,
                values,
                span,
            } => self.check_multi_assign(targets, values, *span),
            Stmt::Guarded { stmt, cond, .. } => {
                self.check_condition(cond);
                if self.assuming(cond, true, |sema| sema.check_stmt(stmt)) {
                    self.assume(cond, false);
                }
            }
            Stmt::Each {
                iter,
                body,
                bindings,
                span,
                mutable,
                ..
            } => {
                let iter_ty = self.check_expr(iter, None);
                let unknown = self.builtin("_");
                self.push_scope();
                let elem = if bindings.iter().any(|b| b.component) {
                    self.check_component_loop(iter, iter_ty, bindings);
                    self.builtin("_")
                } else {
                    let elem = self.element_type(iter, iter_ty);
                    if matches!(self.kind(iter_ty), TypeKind::Chan(_))
                        && let Some(test) = self.test_of(unknown, elem)
                    {
                        fit::note(&mut self.typed.messages, span_key(iter.span()), test);
                    }
                    // An element that is not written back may become anything of the plain type.
                    match *mutable {
                        true => elem,
                        false => self.plain(elem),
                    }
                };
                if *mutable && self.made_by_next(iter_ty).is_some() {
                    self.report_type(
                        iter.span(),
                        err::E0301,
                        "elements that `next` makes cannot be changed in place".to_string(),
                        "leave the `@` out",
                    );
                } else if *mutable && !self.has_elements(iter_ty) {
                    let ty = self.type_name(iter_ty);
                    self.report_type(
                        iter.span(),
                        err::E0301,
                        format!("the parts of a `{ty}` cannot be changed in place"),
                        "`for @` changes the elements of a list",
                    );
                } else if *mutable && is_place(iter) {
                    self.check_not_constant(iter);
                } else if *mutable {
                    self.report_type(
                        iter.span(),
                        err::E0301,
                        "nothing keeps the changed elements".to_string(),
                        "`for @` changes a variable, a field or an element; store the array in one first",
                    );
                }
                self.forget_changed(body);
                let it = self.interner.intern("it");
                let index = self.interner.intern("index");
                let int = self.builtin("i64");
                self.bind(it, elem, true, iter.span());
                self.bind(index, int, false, iter.span());
                for b in bindings {
                    let named = b.ty.and_then(|n| self.lookup_named_type(n));
                    let ty = named.unwrap_or(elem);
                    let storage = self.storage_for_type(ty, false);
                    let kind = SymbolKind::LoopBinder;
                    self.record_symbol(b.name, ty, b.mutable, storage, *span, kind);
                    self.bind(b.name, ty, b.mutable, *span);
                    self.track_definition(b.name, iter.span(), UsageKind::Local);
                }
                self.loops.push(false);
                self.check_block(body);
                self.loops.pop();
                self.pop_scope();
            }
            Stmt::When {
                subjects,
                arms,
                span,
            } => {
                let ty = self.check_when(subjects, arms, *span, None);
                return self.is_never(ty);
            }
            Stmt::Scope { body, .. } => return self.in_scope(|sema| sema.check_block(body)),
            Stmt::Fail(e, span) => {
                self.check_fail(*span);
                self.check_message(e);
                return true;
            }
            Stmt::Panic(message, _) => {
                if let Some(e) = message {
                    self.check_message(e);
                }
                return true;
            }
            Stmt::Claim {
                claim, value, span, ..
            } => self.check_claim(*claim, value, *span),
            Stmt::Comptime(_) => {}
        }
        false
    }

    /// `#invariant(cond)` or `#decreases(value)`. A program does not run it, so it changes nothing.
    fn check_claim(&mut self, claim: Claim, value: &Expr, span: Span) {
        if self.loops.is_empty() {
            self.report_no_loop(&format!("#{}", claim.name()), span);
        }
        match claim {
            Claim::Invariant => self.check_condition(value),
            Claim::Decreases => {
                let ty = self.check_expr(value, None);
                let int = self.builtin("i64");
                self.expect(ty, int, value.span());
            }
        }
        if let Some(what) = more_than_a_look(value, false) {
            self.report_type(
                value.span(),
                err::E0001,
                format!("`#{}` {what}", claim.name()),
                "only `super verify` looks at it, so the program would do something else there",
            );
        }
    }

    /// What `fail` and `panic` say: a text, or a value of a type that declares `Error`.
    fn check_message(&mut self, e: &Expr) {
        let ty = self.check_expr(e, None);
        if self.trait_result(ty, "Error", "message").is_none() {
            let text = self.builtin("str");
            self.expect(ty, text, e.span());
        }
    }

    /// Returns whether a `break` leaves the loop.
    fn check_loop_body(&mut self, body: &Block) -> bool {
        self.loops.push(false);
        self.check_block(body);
        self.loops.pop().unwrap_or(false)
    }

    /// Type of the elements that `for … in iter` goes through.
    fn element_type(&mut self, iter: &Expr, ty: TypeId) -> TypeId {
        let unknown = self.builtin("_");
        match *self.kind(ty) {
            TypeKind::Chan(item) | TypeKind::Array(item) => item,
            TypeKind::Str => ty,
            // Maps and records are looped over by key.
            TypeKind::Map { .. } => self.builtin("str"),
            TypeKind::Struct { name, .. } if self.is_anonymous(name) => self.builtin("str"),
            TypeKind::Optional(inner) | TypeKind::Error(inner) => {
                self.expect(ty, inner, iter.span());
                unknown
            }
            TypeKind::Struct { .. } | TypeKind::Sum { .. } => match self.made_by_next(ty) {
                Some(item) => item,
                None => self.report_not_iterable(ty, iter.span()),
            },
            TypeKind::Bool | TypeKind::Void | TypeKind::Func { .. } | TypeKind::Duration => {
                self.report_not_iterable(ty, iter.span())
            }
            _ if self.is_numeric(ty) => self.report_not_iterable(ty, iter.span()),
            _ => {
                self.need(ty, "Iter", iter.span());
                unknown
            }
        }
    }

    /// Type of the elements that the `next` of a type with `Iter` gives.
    fn made_by_next(&mut self, ty: TypeId) -> Option<TypeId> {
        let item = self.trait_result(ty, "Iter", "next")?;
        Some(match *self.kind(item) {
            TypeKind::Optional(item) => item,
            _ => self.builtin("_"),
        })
    }

    pub(crate) fn report_not_iterable(&mut self, ty: TypeId, span: Span) -> TypeId {
        let message = format!("cannot loop over `{}`", self.type_name(ty));
        let help = "loop over a range `0..n`, an array, a map, a `str`, a channel, or a type that declares `Iter`";
        self.report_type(span, err::E0201, message, help);
        self.builtin("_")
    }

    /// Is `base` a variable, or a field of one, whose type has a `method` of its own? Such a
    /// method gets values: the `it` in its arguments is the one around the call.
    fn declares(&self, base: &Expr, method: SymId) -> bool {
        self.type_at_hand(base)
            .and_then(|ty| self.owner_of(ty))
            .is_some_and(|owner| self.method_family(owner, method).is_some())
    }

    /// The type of a variable or a field, without a look at anything else.
    fn type_at_hand(&self, expr: &Expr) -> Option<TypeId> {
        match expr {
            Expr::Ident(name, _) => match self.find_local(*name) {
                Some(local) => Some(local.ty),
                None => self.find_binding(*name).map(|binding| binding.ty),
            },
            Expr::Field { base, field, .. } => match self.kind(self.type_at_hand(base)?) {
                TypeKind::Struct { fields, .. } => {
                    fields.iter().find(|f| f.name == *field).map(|f| f.ty)
                }
                _ => None,
            },
            Expr::Unary {
                op: UnOp::MutRef,
                expr,
                ..
            } => self.type_at_hand(expr),
            _ => None,
        }
    }

    /// Does `expr`, where a function of one value is wanted, name that value `it`?
    fn is_step(&self, expr: &Expr) -> bool {
        !matches!(expr, Expr::Lambda { .. }) && self.names_element(expr)
    }

    /// Is there an `it` in `expr` that comes from outside it?
    fn names_element(&self, expr: &Expr) -> bool {
        let binds = |base: &Expr, method| {
            let name = self.interner.resolve(method);
            (is_pipeline_builtin(name) || calls::LIST_STEPS.contains(&name))
                && !self.declares(base, method)
        };
        crate::walk::names_element(expr, &binds)
    }

    fn check_expr(&mut self, expr: &Expr, expected: Option<TypeId>) -> TypeId {
        if let Some(want) = expected
            && matches!(self.kind(want), TypeKind::Func { params, .. } if params.len() == 1)
            && self.is_step(expr)
        {
            let it = self.interner.intern("it");
            let key = span_key(expr.span());
            // `run(it.handler)` in a loop passes a function that the element holds.
            let holds_function = self.find_local(it).is_some()
                && matches!(
                    expr,
                    Expr::It(_)
                        | Expr::Field { .. }
                        | Expr::Index { .. }
                        | Expr::Call { .. }
                        | Expr::Pipeline { .. }
                );
            if self.typed.steps.contains(&key) || !holds_function {
                self.typed.steps.insert(key);
                let any = self.interner.intern("_");
                let function = crate::walk::step_function(expr.clone(), it, any);
                return self.check_expr(&function, expected);
            }
        }
        if let Some(ty) = self.check_open_call(expr, expected) {
            return ty;
        }
        let ty = match expr {
            Expr::Int(_, _) => self.builtin("i64"),
            Expr::Float(_, _) => self.builtin("f64"),
            Expr::Bool(_, _) => self.builtin("bool"),
            Expr::String(..) => self.builtin("str"),
            Expr::Text(parts, _) => {
                for part in parts {
                    let ty = self.check_expr(part, None);
                    if matches!(self.kind(ty), TypeKind::Void) {
                        let message = "this has no value to put in the text";
                        self.report_type(part.span(), err::E0201, message, "");
                    }
                }
                self.builtin("str")
            }
            Expr::None(span) => {
                let unknown = self.builtin("_");
                let nothing = self.never();
                let none = self.typed.types.alloc_type(TypeKind::Optional(nothing));
                match expected.filter(|want| self.fit(none, *want) != Fit::Yes) {
                    Some(want) => {
                        let want = self.type_name(want);
                        self.report_type(
                            *span,
                            err::E0201,
                            format!("expected `{want}`, found `none`"),
                            format!("declare the type `{want}?` if the value may be missing"),
                        );
                        unknown
                    }
                    None => expected.unwrap_or(none),
                }
            }
            Expr::Ident(name, span) => self.lookup_binding(*name, *span),
            Expr::It(span) | Expr::IndexIdent(span) | Expr::ErrIdent(span) => {
                let name = match expr {
                    Expr::It(_) => "it",
                    Expr::IndexIdent(_) => "index",
                    _ => "err",
                };
                let sym = self.interner.intern(name);
                self.lookup_binding(sym, *span)
            }
            Expr::Binary {
                op,
                left,
                right,
                span,
            } => self.check_binary(*op, left, right, *span),
            Expr::Unary {
                op, expr: inner, ..
            } => match op {
                UnOp::Not => {
                    let ty = self.check_expr(inner, None);
                    match self.trait_result(ty, "Not", "not") {
                        Some(result) => result,
                        None => {
                            let bool_t = self.builtin("bool");
                            self.expect(ty, bool_t, inner.span());
                            bool_t
                        }
                    }
                }
                UnOp::Neg | UnOp::BitNot => {
                    let ty = self.check_expr(inner, None);
                    let ty = self.check_number(inner, ty, *op == UnOp::BitNot);
                    self.wide(ty)
                }
                UnOp::Look => {
                    if let Some(what) = more_than_a_look(inner, false) {
                        self.report_type(
                            inner.span(),
                            err::E0001,
                            format!("a condition of a contract {what}, but it only looks at values"),
                            "only `super verify` evaluates `#ensures`, so the program would do something else",
                        );
                    }
                    self.check_expr(inner, None)
                }
                UnOp::MutRef => {
                    if let Expr::Pipeline { base, span, .. } = inner.as_ref() {
                        self.marked_calls.insert(*span);
                        self.check_not_constant(base);
                    } else {
                        self.check_not_constant(inner);
                    }
                    let ty = self.check_expr(inner, None);
                    self.place_type(inner).unwrap_or(ty)
                }
            },
            Expr::Call {
                callee, args, span, ..
            } => match callee.as_ref() {
                Expr::Field { base, field, .. } => {
                    self.check_member_call(base, (*field, *field), args, *span)
                }
                _ => self.check_plain_call(callee, args, *span),
            },
            Expr::Slice {
                base, start, end, ..
            } => self.check_slice(base, start, end),
            Expr::Field { base, field, span } => self.check_field(base, *field, *span),
            Expr::Pipeline {
                base,
                method,
                free,
                args,
                span,
            } => {
                let free = free.unwrap_or(*method);
                self.check_member_call(base, (*method, free), args, *span)
            }
            Expr::Index { base, index, .. } => self.check_index(base, index),
            Expr::Assign {
                op, target, value, ..
            } => self.check_assign(*op, target, value, expr.span()),
            Expr::Array(elems, _) => self.check_array(elems, expected),
            Expr::ArrayRepeat { value, len, .. } => {
                let wanted = expected.and_then(|t| self.wanted_item(t));
                let mut elem_ty = self.check_expr(value, wanted);
                if !wanted.is_some_and(|t| self.is_known(t)) {
                    elem_ty = self.wide(elem_ty);
                }
                let elem_ty = self.wanted_condition(wanted).unwrap_or(elem_ty);
                let _ = self.check_expr(len, Some(self.builtin("i64")));
                self.typed.types.alloc_type(TypeKind::Array(elem_ty))
            }
            Expr::Ternary {
                cond,
                then_expr,
                else_expr,
                ..
            } => {
                self.check_condition(cond);
                // `ok ? tree : Tree.Empty`: the other side says which `Tree`.
                let (mut then_ty, mut else_ty) = (None, None);
                if expected.is_some() || !self.is_bare_case(then_expr) {
                    let ty = self.assuming(cond, true, |s| s.check_expr(then_expr, expected));
                    then_ty = Some(ty);
                }
                if then_ty.is_none() || !self.is_bare_case(else_expr) {
                    let ty = self.assuming(cond, false, |s| s.check_expr(else_expr, expected));
                    else_ty = Some(ty);
                }
                let want = expected.or(else_ty);
                let then_ty = then_ty.unwrap_or_else(|| {
                    self.assuming(cond, true, |s| s.check_expr(then_expr, want))
                });
                let want = expected.or(Some(then_ty));
                let else_ty = else_ty.unwrap_or_else(|| {
                    self.assuming(cond, false, |s| s.check_expr(else_expr, want))
                });
                let mut tails = Vec::new();
                flow::expr_tail(then_expr, &mut tails);
                flow::expr_tail(else_expr, &mut tails);
                let branches = [(then_ty, then_expr.span()), (else_ty, else_expr.span())];
                self.join_branches(&branches, &tails, expected)
            }
            Expr::Map(entries, _) => {
                let names = entries.iter().filter_map(|e| match &e.key {
                    MapKey::Ident(name) | MapKey::String(name) => Some((*name, e.value.span())),
                    MapKey::Expr(_) => None,
                });
                self.report_twice("this map has the key", names);
                let wanted = self.wanted_value(expected);
                for e in entries {
                    if let MapKey::Expr(k) = &e.key {
                        let _ = self.check_expr(k, None);
                    }
                    let _ = self.check_expr(&e.value, wanted);
                }
                let key = self.builtin("str");
                let value = wanted.unwrap_or_else(|| self.builtin("_"));
                self.typed.types.alloc_type(TypeKind::Map { key, value })
            }
            // `{}` says nothing about its entries.
            Expr::Record(fields, _) if fields.is_empty() => {
                let key = self.builtin("str");
                let wanted = self.wanted_value(expected);
                let value = wanted.unwrap_or_else(|| self.builtin("_"));
                self.typed.types.alloc_type(TypeKind::Map { key, value })
            }
            Expr::Record(fields, _) if let Some(value) = self.wanted_value(expected) => {
                for field in fields {
                    let _ = self.check_expr(&field.value, Some(value));
                    self.check_root_escape(&field.value, field.span);
                }
                let key = self.builtin("str");
                self.typed.types.alloc_type(TypeKind::Map { key, value })
            }
            Expr::Record(fields, _) => self.check_record(fields),
            Expr::InferredStruct { fields, span } => {
                self.check_inferred_struct(fields, *span, expected)
            }
            Expr::StructLit {
                name, fields, span, ..
            } => self.check_struct_literal(*name, fields, *span),
            Expr::Range { start, end, .. } => {
                let _ = self.check_expr(start, Some(self.builtin("i64")));
                let _ = self.check_expr(end, Some(self.builtin("i64")));
                self.typed
                    .types
                    .alloc_type(TypeKind::Array(self.builtin("i64")))
            }
            Expr::If {
                cond,
                then_block,
                else_block,
                span,
            } => self.check_if(cond, then_block, else_block.as_ref(), *span, Some(expected)),
            Expr::Block(b) => self.check_branch(b, Some(expected)),
            Expr::Or { left, right, .. } => self.check_or(left, right, expected, expr.span()),
            Expr::OrErr { left, body, .. } => {
                self.check_or_err(left, body, Some(expected), expr.span())
            }
            Expr::Await(inner, _) => {
                let t = self.check_expr(inner, None);
                match self.typed.types.get_type(t) {
                    TypeKind::Task(inner) => *inner,
                    _ => t,
                }
            }
            Expr::Spawn { body, span } => {
                let mut_caps = changes::Changes::of_expr(body).lent;
                if let Some(set) = self.scope_mut_captures.last_mut() {
                    for name in &mut_caps {
                        if set.contains(name) {
                            let n = self.interner.resolve(*name).to_owned();
                            self.diagnostics.error_code_help(
                                DiagnosticKind::Mutation,
                                *span,
                                err::E0302,
                                format!(
                                    "cannot capture `@{n}` mutably in multiple spawned tasks in the same scope"
                                ),
                                format!(
                                    "wrap `@{n}` with `shared(...)` for cross-task mutation, or pass it immutably"
                                ),
                            );
                        } else {
                            set.insert(*name);
                        }
                    }
                }
                // The task has its own `return`, and no `break` reaches a loop outside.
                let results = std::mem::take(&mut self.results);
                let loops = std::mem::take(&mut self.loops);
                let ret = self.check_expr(body, None);
                self.results = results;
                self.loops = loops;
                // Spawn must not capture a stack borrow from the parent frame.
                self.check_spawn_escape(body, *span);
                self.typed.types.alloc_type(TypeKind::Task(ret))
            }
            Expr::Chan {
                elem_ty, capacity, ..
            } => {
                let _ = self.check_expr(capacity, Some(self.builtin("i64")));
                let et = self.resolve_type_expr(elem_ty);
                self.typed.types.alloc_type(TypeKind::Chan(et))
            }
            Expr::Shared { value, .. } => {
                let vt = self.check_expr(value, None);
                self.typed.types.alloc_type(TypeKind::Shared(vt))
            }
            Expr::Duration { value, .. } => {
                let ty = self.check_expr(value, None);
                if self.is_known(ty) && !self.is_numeric(ty) {
                    let int = self.builtin("i64");
                    self.report_mismatch(ty, int, value.span());
                }
                self.builtin("duration")
            }
            Expr::Embed { path, span } => {
                self.check_embedded(*path, *span);
                // Embedded files are `str` when UTF-8, otherwise opaque bytes → use str for now.
                self.builtin("str")
            }
            Expr::NamedVariant {
                sum,
                variant,
                args,
                span,
            } => self.check_named_variant(*sum, *variant, args, *span, expected),
            // Replaced by ordinary code before types are checked.
            Expr::Applied { .. }
            | Expr::Quote { .. }
            | Expr::Splice { .. }
            | Expr::ComptimeRef { .. }
            | Expr::ComptimeBlock { .. }
            | Expr::ComptimeIf { .. }
            | Expr::ComptimeEach { .. }
            | Expr::GoalType(_)
            | Expr::ComptimeField { .. } => self.builtin("_"),
            Expr::Lambda {
                params,
                ret,
                body,
                captures: _,
                span,
            } => {
                self.check_parameters(params);
                if let Some(ty) = self.route_handlers.get(span) {
                    return *ty;
                }
                let expected_sig = expected.and_then(|ty| match self.typed.types.get_type(ty) {
                    TypeKind::Func { params, ret } => Some((params.clone(), *ret)),
                    _ => None,
                });
                if let Some((expected_params, ret)) = &expected_sig
                    && expected_params.len() != params.len()
                {
                    let route = self.routes.get(ret);
                    let who = route.map_or("this function", String::as_str);
                    let count = expected_params.len();
                    let plural = if count == 1 { "" } else { "s" };
                    let message = format!(
                        "{who} takes {count} parameter{plural}, found {}",
                        params.len()
                    );
                    self.diagnostics.error_code_help(
                        DiagnosticKind::Type,
                        *span,
                        err::E0201,
                        message,
                        "write one name between the bars for each parameter: `|a, b| { … }`",
                    );
                    self.reported.insert(*span);
                }
                self.push_scope();
                let mut param_tys = Vec::new();
                for (index, p) in params.iter().enumerate() {
                    let inferred = matches!(
                        &p.ty,
                        TypeExpr::Named(name, _) if self.interner.resolve(*name) == "_"
                    );
                    let ty = if inferred {
                        expected_sig
                            .as_ref()
                            .and_then(|(expected_params, _)| expected_params.get(index).copied())
                            // No condition is written here, so none is checked at the start.
                            .map(|ty| self.plain(ty))
                            .unwrap_or_else(|| self.resolve_type_expr(&p.ty))
                    } else {
                        let ty = self.resolve_type_expr(&p.ty);
                        if let Some(expected_ty) = expected_sig
                            .as_ref()
                            .and_then(|(expected_params, _)| expected_params.get(index))
                        {
                            self.expect(*expected_ty, ty, p.span);
                        }
                        ty
                    };
                    param_tys.push(ty);
                    self.record_symbol(
                        p.name,
                        ty,
                        p.mutable,
                        StorageClass::Param,
                        p.span,
                        SymbolKind::Param,
                    );
                    self.scopes.last_mut().unwrap().insert(
                        p.name,
                        BindingInfo {
                            ty,
                            exported: false,
                            mutable: p.mutable,
                            span: p.span,
                        },
                    );
                }
                let declared_ret = ret
                    .as_ref()
                    .map(|ty| self.resolve_type_expr(ty))
                    .or_else(|| expected_sig.as_ref().map(|(_, ret)| *ret));
                let given = self.check_body(body, declared_ret, *span);
                let ret_ty = match declared_ret {
                    // Nothing is asked of the result, so the body says what it is.
                    Some(want)
                        if ret.is_none() && !self.is_known(want) && !self.is_stand_in(want) =>
                    {
                        match self.is_void(given) || self.is_never(given) {
                            true => want,
                            false => given,
                        }
                    }
                    Some(want) => want,
                    None => given,
                };
                self.pop_scope();
                let declared = params.iter().zip(&param_tys).map(|(p, ty)| {
                    let unknown = self.builtin("_");
                    let inferred = matches!(&p.ty, TypeExpr::Named(name, _)
                        if self.interner.resolve(*name) == "_");
                    self.test_of(unknown, *ty).filter(|_| !inferred)
                });
                let declared = declared.collect();
                merge_tests(&mut self.typed.taken_by_lambda, span_key(*span), declared);
                self.typed.types.alloc_type(TypeKind::Func {
                    params: param_tys,
                    ret: ret_ty,
                })
            }
            Expr::Panic { message, .. } => {
                if let Some(m) = message {
                    let _ = self.check_expr(m, Some(self.builtin("str")));
                }
                self.never()
            }
            Expr::MacroCall(call) => {
                let name = self.interner.resolve(call.name).to_string();
                self.diagnostics.error(
                    DiagnosticKind::Syntax,
                    call.span,
                    format!("macro `#{name}` was not expanded before type checking"),
                );
                self.builtin("_")
            }
        };
        let ty = self.read(span_key(expr.span()), ty);
        self.typed.expr_types.insert(span_key(expr.span()), ty);
        match expected {
            Some(want) => self.settle(ty, want, expr),
            None => ty,
        }
    }

    /// What the handlers of an `App` take and give. Several files may have a `Response`.
    fn route_types(&mut self, verb: &str) -> Option<(TypeId, TypeId)> {
        let method = format!("App.{verb}");
        let of_app = (self.typed.families.iter())
            .filter(|(name, _)| super_core::names::plain(self.interner.resolve(**name)) == method)
            .flat_map(|(_, family)| family)
            .filter_map(
                |info| match self.typed.types.get_type(info.params.last()?.1) {
                    TypeKind::Func { params, ret } if params.len() == 1 => Some((params[0], *ret)),
                    _ => None,
                },
            );
        let is_named = |name: &str, ty: TypeId| match self.typed.types.get_type(ty) {
            TypeKind::Struct { name: own, .. } => {
                super_core::names::plain(self.interner.resolve(*own)) == name
            }
            _ => false,
        };
        let mut found = of_app.filter(|(request, response)| {
            is_named("Request", *request) && is_named("Response", *response)
        });
        if let (Some(types), None) = (found.next(), found.next()) {
            return Some(types);
        }
        let [request, response] = ["Request", "Response"].map(|n| self.interner.intern(n));
        Some((
            self.lookup_named_type(request)?,
            self.lookup_named_type(response)?,
        ))
    }

    /// `app.get("/path", |req| { … })`: the handler takes a request and gives a response,
    /// whatever `app` is.
    pub(super) fn check_routes(&mut self, verb: &str, args: &[Expr]) {
        let handler_at = match verb {
            "get" | "post" | "put" | "patch" | "delete" | "head" | "options" | "any" => 1,
            "mount" => 2,
            _ => return,
        };
        let Some(handler @ Expr::Lambda { span, .. }) = args.get(handler_at) else {
            return;
        };
        let Some((request, response)) = self.route_types(verb) else {
            return;
        };
        let path = match &args[handler_at - 1] {
            Expr::String(value, _) => self.interner.resolve(*value),
            _ => "<dynamic path>",
        };
        let route = format!("handler for route \"{path}\" (App.{verb})");
        // A type of its own, so that a mismatch with it is one about the handler's result.
        let result = self.kind(response).clone();
        let result = self.typed.types.alloc_type(result);
        self.routes.insert(result, route);
        let handler_ty = self.typed.types.alloc_type(TypeKind::Func {
            params: vec![request],
            ret: result,
        });
        let ty = self.check_expr(handler, Some(handler_ty));
        self.route_handlers.insert(*span, ty);
    }

    /// A `-field` is visible in the file that declares it, and in tests.
    fn is_hidden(&self, field: &FieldLayout, at: Span) -> bool {
        field.private && !self.in_test && !Self::is_in(field.file, at)
    }

    fn is_in(file: u32, at: Span) -> bool {
        at.file_index() == file || at.file_index() == Span::GENERATED_FILE
    }

    /// The value of a constant is built into the code that uses it.
    fn check_not_constant(&mut self, place: &Expr) {
        let mut root = place;
        while let Expr::Field { base: inner, .. }
        | Expr::Index { base: inner, .. }
        | Expr::Unary { expr: inner, .. } = root
        {
            root = inner;
        }
        if let Expr::Ident(name, _) = root
            && self.constants.contains(name)
            && self.find_local(*name).is_none()
        {
            let name = super_core::names::plain(self.interner.resolve(*name)).into_owned();
            self.report_type(
                place.span(),
                err::E0301,
                format!("`{name}` is a constant, whose value never changes"),
                format!("copy it into a variable first: `own = {name}`"),
            );
        }
    }

    /// Is this the body of a method that a trait gives the type of `picked`, and does the trait
    /// ask for `method` too? Then it is called through the trait.
    fn is_supplied_beside(&self, method: SymId, picked: &FunctionInfo) -> bool {
        let place = |span: Span| (span.file_index(), span.lo, span.hi);
        let here = place(self.body_of);
        let traits = picked.owner.and_then(|owner| self.typed.impls.get(&owner));
        traits.into_iter().flatten().any(|of| {
            self.trait_methods.contains_key(&(*of, method))
                && (self.trait_methods.iter())
                    .any(|((name, _), info)| name == of && place(info.span) == here)
        })
    }

    fn check_method_is_visible(&mut self, method: SymId, picked: &FunctionInfo, at: Span) {
        if !picked.private
            || self.in_test
            || Self::is_in(picked.span.file_index(), at)
            || self.is_supplied_beside(method, picked)
        {
            return;
        }
        let owner = picked.owner.unwrap_or(method);
        let [method, owner] = [method, owner].map(|name| self.interner.resolve(name));
        self.diagnostics.error_code_help(
            DiagnosticKind::Type,
            at,
            err::E0104,
            format!("method '{method}' on '{owner}' is file-private (marked with '-')"),
            "private methods are visible only in the file of their type and in `test` blocks",
        );
    }

    fn check_named_variant(
        &mut self,
        sum: SymId,
        variant: SymId,
        args: &[Expr],
        span: Span,
        expected: Option<TypeId>,
    ) -> TypeId {
        let sum = self.instance_of(sum, expected, span);
        let Some(&tid) = self.typed.sums.get(&sum) else {
            if self.report_hidden(sum, span) {
                return self.builtin("_");
            }
            let sname = self.interner.resolve(sum).to_owned();
            self.report_type(
                span,
                err::E0101,
                format!("unknown sum type `{sname}`"),
                "declare the sum type before constructing its variants",
            );
            return self.builtin("_");
        };
        let TypeKind::Sum { variants, .. } = self.typed.types.get_type(tid).clone() else {
            return tid;
        };
        let Some(v) = variants.iter().find(|v| v.name == variant) else {
            let sname = self.interner.resolve(sum).to_owned();
            let vname = self.interner.resolve(variant).to_owned();
            self.diagnostics.error_code_help(
                DiagnosticKind::Type,
                span,
                err::E0103,
                format!("unknown variant `{vname}` on `{sname}`"),
                "hover the sum type to see its variants",
            );
            return tid;
        };
        // Empty-arg form is valid as a `when` tag pattern even for payload variants.
        if !args.is_empty() {
            if args.len() != v.fields.len() {
                let vname = self.interner.resolve(variant).to_owned();
                self.diagnostics.error_code_help(
                    DiagnosticKind::Type,
                    span,
                    err::E0201,
                    format!(
                        "variant `{vname}` expects {} field(s), found {}",
                        v.fields.len(),
                        args.len()
                    ),
                    "pass one argument per payload field, in declaration order",
                );
            }
            for (arg, (_, fty)) in args.iter().zip(v.fields.iter()) {
                let _ = self.check_expr(arg, Some(*fty));
            }
            for arg in args.iter().skip(v.fields.len()) {
                let _ = self.check_expr(arg, None);
            }
        } else if !v.fields.is_empty() {
            // Unit construction of a payload variant is only legal as a when pattern;
            // as a value it would be incomplete. Soft-allow when expected is the sum
            // (pattern context) — construction sites typically pass no expected.
            if expected.is_none() {
                let vname = self.interner.resolve(variant).to_owned();
                self.diagnostics.error_code_help(
                    DiagnosticKind::Type,
                    span,
                    err::E0201,
                    format!(
                        "variant `{vname}` requires {} payload field(s)",
                        v.fields.len()
                    ),
                    "write `Sum.Variant(args…)` or use the bare name only inside `when` arms",
                );
            }
        }
        tid
    }

    fn resolve_type_expr(&mut self, te: &TypeExpr) -> TypeId {
        match te {
            TypeExpr::Named(name, span) => self.resolve_type_name(*name, *span),
            TypeExpr::Member(_, name, span) => self.resolve_type_name(*name, *span),
            TypeExpr::Path(path, span) => match path.last() {
                Some(name) => self.resolve_type_name(*name, *span),
                None => self.builtin("_"),
            },
            TypeExpr::Optional(inner, _) => {
                let t = self.resolve_type_expr(inner);
                self.typed.types.alloc_type(TypeKind::Optional(t))
            }
            TypeExpr::Error(inner, _) => {
                let t = self.resolve_type_expr(inner);
                self.typed.types.alloc_type(TypeKind::Error(t))
            }
            TypeExpr::Chan(inner, _) => {
                let t = self.resolve_type_expr(inner);
                self.typed.types.alloc_type(TypeKind::Chan(t))
            }
            TypeExpr::Type(_) => self.typed.types.alloc_type(TypeKind::TypeMeta),
            TypeExpr::List(item, _) => {
                let item = self.resolve_type_expr(item);
                self.typed.types.alloc_type(TypeKind::Array(item))
            }
            TypeExpr::Map(key, value, _) => {
                let name = self.resolve_type_expr(key);
                if !matches!(self.kind(name), TypeKind::Str | TypeKind::Infer) {
                    let found = self.type_name(name);
                    self.report_type(
                        key.span(),
                        err::E0201,
                        format!("the keys of a map are `str`, not `{found}`"),
                        "`Dict[K, V]` of `std.core.collections` takes keys of any type",
                    );
                }
                let value = self.resolve_type_expr(value);
                let key = self.builtin("str");
                self.typed.types.alloc_type(TypeKind::Map { key, value })
            }
            TypeExpr::Code(inner, _) => {
                let t = self.resolve_type_expr(inner);
                self.typed.types.alloc_type(TypeKind::Code(t))
            }
            TypeExpr::Apply {
                name, args, span, ..
            } => {
                let label = self.interner.resolve(*name).to_string();
                let user_type =
                    self.typed.structs.contains_key(name) || self.typed.sums.contains_key(name);
                match BuiltinTypeConstructor::from_name(&label).filter(|_| !user_type) {
                    Some(BuiltinTypeConstructor::Fn) => {
                        let Some((ret, params)) = args.split_last() else {
                            self.diagnostics.error(
                                DiagnosticKind::Type,
                                *span,
                                "`Fn[...]` requires at least a return type",
                            );
                            return self.builtin("_");
                        };
                        let params = params
                            .iter()
                            .map(|param| self.resolve_type_expr(param))
                            .collect();
                        let ret = self.resolve_type_expr(ret);
                        self.typed.types.alloc_type(TypeKind::Func { params, ret })
                    }
                    None if self.lookup_named_type(*name).is_none()
                        && !self.typed.traits.contains_key(name) =>
                    {
                        self.resolve_type_name(*name, *span)
                    }
                    None => {
                        self.diagnostics.error_code_help(
                            DiagnosticKind::Type,
                            *span,
                            err::E0203,
                            format!("`{label}` takes no types"),
                            "a type takes arguments if it is declared with parameters, as in `Stack[T] = { … }`",
                        );
                        self.builtin("_")
                    }
                }
            }
        }
    }

    /// Say why the file cannot use `name`, if that is known.
    fn report_hidden(&mut self, name: SymId, span: Span) -> bool {
        let Some(problem) = self.typed.hidden.get(&name).cloned() else {
            return false;
        };
        self.report_type(span, problem.code, problem.message, problem.help);
        true
    }

    fn resolve_type_name(&mut self, name: SymId, span: Span) -> TypeId {
        if let Some(ty) = self.lookup_named_type(name) {
            return ty;
        }
        if self.report_hidden(name, span) {
            return self.builtin("_");
        }
        if self.typed.traits.contains_key(&name) {
            return self.typed.types.alloc_type(TypeKind::TraitBound { name });
        }
        let name = self.interner.resolve(name).to_string();
        // `Nest[[i64]]` is not there if making it has failed, and that is reported already.
        if !name.contains('[') {
            self.report_type(
                span,
                err::E0101,
                format!("undefined type `{name}`"),
                "check the spelling, or import the module that declares it",
            );
        }
        self.builtin("_")
    }

    /// Result type of a call: each `t: type` parameter named in it becomes the type passed.
    fn call_result(&mut self, info: &FunctionInfo, args: &[Expr], skip: usize) -> Option<TypeId> {
        let TypeKind::Func { ret, .. } = *self.typed.types.get_type(info.ty) else {
            return None;
        };
        let mut result = ret;
        for (index, stand_in) in &info.type_params {
            let Some(arg) = index.checked_sub(skip).and_then(|i| args.get(i)) else {
                continue;
            };
            let passed = self.typed.expr_types.get(&span_key(arg.span())).copied();
            let kind = passed.map(|t| self.typed.types.get_type(t).clone());
            let of = match kind {
                Some(TypeKind::Func { ret, .. }) => match *self.typed.types.get_type(ret) {
                    TypeKind::Error(inner) => Some(inner),
                    _ => None,
                },
                // Another function's own `t: type` parameter, passed along.
                Some(TypeKind::TypeMeta) => Some(self.builtin("_")),
                _ => None,
            };
            let Some(of) = of else {
                self.diagnostics.error_code_help(
                    DiagnosticKind::Type,
                    arg.span(),
                    err::E0202,
                    "expected a struct or enum type",
                    "pass the type's name, as in `req.json(CreateOrder)`",
                );
                continue;
            };
            result = self.replace_type(result, *stand_in, of);
        }
        Some(result)
    }

    fn replace_type(&mut self, ty: TypeId, from: TypeId, to: TypeId) -> TypeId {
        if ty == from {
            return to;
        }
        let rebuilt = match *self.typed.types.get_type(ty) {
            TypeKind::Error(t) => TypeKind::Error(self.replace_type(t, from, to)),
            TypeKind::Optional(t) => TypeKind::Optional(self.replace_type(t, from, to)),
            TypeKind::Array(t) => TypeKind::Array(self.replace_type(t, from, to)),
            TypeKind::Chan(t) => TypeKind::Chan(self.replace_type(t, from, to)),
            TypeKind::Shared(t) => TypeKind::Shared(self.replace_type(t, from, to)),
            TypeKind::Task(t) => TypeKind::Task(self.replace_type(t, from, to)),
            TypeKind::Map { key, value } => TypeKind::Map {
                key,
                value: self.replace_type(value, from, to),
            },
            TypeKind::Func { ref params, ret } => {
                let params = params.clone().into_iter();
                TypeKind::Func {
                    params: params.map(|t| self.replace_type(t, from, to)).collect(),
                    ret: self.replace_type(ret, from, to),
                }
            }
            _ => return ty,
        };
        self.typed.types.alloc_type(rebuilt)
    }

    fn lookup_named_type(&mut self, name: SymId) -> Option<TypeId> {
        if let Some(t) = self.type_vars.get(&name) {
            return Some(*t);
        }
        if let Some(t) = self.any.get(&name) {
            return Some(*t);
        }
        self.mark_used(name);
        let s = self.interner.resolve(name);
        if let Some(t) = self.builtins.get(s) {
            return Some(*t);
        }
        if let Some(t) = self.typed.structs.get(&name) {
            return Some(*t);
        }
        if let Some(t) = self.typed.sums.get(&name) {
            return Some(*t);
        }
        None
    }

    /// The type of a generic function that is used as a value: it takes anything.
    fn opened(&mut self, ty: TypeId, generics: &[(TypeId, Vec<SymId>)]) -> TypeId {
        let any = self.builtin("_");
        let open = generics.iter();
        open.fold(ty, |ty, (stand_in, _)| {
            self.replace_type(ty, *stand_in, any)
        })
    }

    fn lookup_binding(&mut self, name: SymId, span: Span) -> TypeId {
        // Discard binding `_` is always in scope (when arms, destructuring, etc.).
        if self.interner.resolve(name) == "_" {
            return self.builtin("_");
        }
        self.mark_used(name);
        if let Some(info) = self.find_binding(name) {
            self.record_reference(name, span, info.span);
            return info.ty;
        }
        if let Some(f) = self.typed.functions.get(&name) {
            let (ty, open) = (f.ty, f.generics.clone());
            let def_span = f.span;
            self.record_reference(name, span, def_span);
            return self.opened(ty, &open);
        }
        // Type names are first-class for `req.json(CreateTask)` etc.
        if self.typed.structs.contains_key(&name) || self.typed.sums.contains_key(&name) {
            let shown = self.interner.resolve(name).to_owned();
            self.report_type(
                span,
                err::E0201,
                format!("`{shown}` is a type, not a value"),
                "write a value of it, or declare the parameter that takes a type as `t: type`",
            );
            return self.builtin("_");
        }
        if self.generics.function(name).is_some() {
            let (message, help) = self.generics.bare(name, self.interner);
            self.report_type(span, err::E0203, message, help);
            return self.builtin("_");
        }
        if self.report_hidden(name, span) {
            return self.builtin("_");
        }
        // Language prelude only — http/ecs/db require `use std.*`.
        let n = self.interner.resolve(name);
        if self.changed_name == Some(span) {
            self.diagnostics.error_code_help(
                DiagnosticKind::Type,
                span,
                err::E0101,
                format!("undefined name `{n}`"),
                format!("`@` changes a variable that exists: make it first with `{n} = …`"),
            );
            return self.builtin("_");
        }
        if n == "__kind" && span.file_index() == Span::GENERATED_FILE {
            return self.builtin("_");
        }
        if is_prelude(n) {
            return self.builtin("_");
        }
        if let Some(manifest) = match n {
            "http" => Some("std.net.http"),
            "ecs" => Some("std.game.ecs"),
            "db" => Some("std.db.sql"),
            "collections" => Some("std.core.collections"),
            _ => None,
        } {
            self.diagnostics.error_code_help(
                DiagnosticKind::Type,
                span,
                err::E0102,
                format!("`{n}` is not in scope"),
                format!("add `use {manifest}` at the top of this file"),
            );
            return self.builtin("_");
        }
        // Embed host namespace is always available for `host.fn(...)` FFI calls.
        if n == "host" {
            let name = self.interner.intern("host");
            return self.typed.types.alloc_type(TypeKind::Module { name });
        }
        if self.macro_names.contains(&name) {
            self.diagnostics.error_code_help(
                DiagnosticKind::Type,
                span,
                err::E0101,
                format!("undefined name `{n}`"),
                format!("`{n}` is a macro: write `#{n}(…)` or `#{n} {{ … }}`"),
            );
            return self.builtin("_");
        }
        let elsewhere = self
            .typed
            .functions
            .keys()
            .chain(self.typed.bindings.keys());
        let mut elsewhere = elsewhere.chain(self.typed.structs.keys());
        let marked = format!("{n}{}", super_core::names::SCOPE_MARK);
        let help = if elsewhere.any(|k| self.interner.resolve(*k).starts_with(&marked)) {
            "other files have one: name its module, `module.name`, and export it there with `+`"
        } else {
            "check spelling, or import it with `use std.…` if it lives in the standard library"
        };
        let message = format!("undefined name `{n}`");
        self.report_type(span, err::E0101, message, help);
        self.builtin("_")
    }

    fn find_binding(&self, name: SymId) -> Option<BindingInfo> {
        for scope in self.scopes.iter().rev() {
            if let Some(b) = scope.get(&name) {
                return Some(b.clone());
            }
        }
        self.typed.bindings.get(&name).cloned()
    }

    fn type_name(&self, tid: TypeId) -> String {
        self.typed.type_name(tid, self.interner)
    }

    fn dominates(a: &FunctionInfo, b: &FunctionInfo) -> bool {
        if a.param_ranks.len() != b.param_ranks.len() {
            return false;
        }
        let mut strict = false;
        for (ra, rb) in a.param_ranks.iter().zip(b.param_ranks.iter()) {
            if ra < rb {
                return false;
            }
            if ra > rb {
                strict = true;
            }
        }
        strict
    }

    /// The name of a declared type.
    fn type_name_of(&self, ty: TypeId) -> Option<SymId> {
        match *self.typed.types.get_type(ty) {
            TypeKind::Struct { name, .. } | TypeKind::Sum { name, .. } | TypeKind::Named(name) => {
                Some(name)
            }
            _ => None,
        }
    }

    fn format_fn_sig(&self, info: &FunctionInfo) -> String {
        let params: Vec<String> = info
            .params
            .iter()
            .zip(info.trait_params.iter())
            .map(|((name, ty, mutable), tr)| {
                let n = self.interner.resolve(*name);
                let at = if *mutable { "@" } else { "" };
                let t = if let Some(tr) = tr {
                    self.interner.resolve(*tr).to_string()
                } else {
                    self.type_name(*ty)
                };
                format!("{at}{n}: {t}")
            })
            .collect();
        format!("({})", params.join(", "))
    }

    fn check_inout_call(
        &mut self,
        info: &FunctionInfo,
        receiver: Option<&Expr>,
        args: &[Expr],
        span: Span,
    ) {
        for (i, (_pname, _pty, mut_ref)) in info.params.iter().enumerate() {
            if !*mut_ref {
                let first = i == 0 && self.marked_calls.contains(&span);
                if let Some(receiver) = receiver.filter(|on| first && !self.arg_is_mut_ref(on)) {
                    self.diagnostics.error_code_help(
                        DiagnosticKind::Mutation,
                        receiver.span(),
                        err::E0301,
                        "this call cannot change what stands before it",
                        "the function takes a copy: leave the `@` out, or declare its first parameter with `@`",
                    );
                }
                continue;
            }
            let arg = if i == 0 {
                receiver.or_else(|| args.first())
            } else if receiver.is_some() {
                args.get(i - 1)
            } else {
                args.get(i)
            };
            let Some(arg) = arg else { continue };
            if i == 0 && receiver.is_some() && self.marked_calls.contains(&span) {
                continue;
            }
            if !self.arg_is_mut_ref(arg) {
                self.diagnostics.error_code_help(
                    DiagnosticKind::Mutation,
                    arg.span(),
                    err::E0301,
                    "cannot mutate without `@`",
                    "prefix the in-place argument with `@`, e.g. `@u.discount(...)`",
                );
            }
        }
    }

    fn arg_is_mut_ref(&self, expr: &Expr) -> bool {
        matches!(
            expr,
            Expr::Unary {
                op: UnOp::MutRef,
                ..
            }
        )
    }

    /// `@count`: the place itself, where plain `count` is its value.
    fn root_mut_sym(expr: &Expr) -> Option<SymId> {
        let Expr::Unary {
            op: UnOp::MutRef,
            expr,
            ..
        } = expr
        else {
            return None;
        };
        match expr.as_ref() {
            Expr::Ident(name, _) => Some(*name),
            _ => None,
        }
    }

    fn check_root_escape(&mut self, expr: &Expr, span: Span) {
        let Some(name) = Self::root_mut_sym(expr) else {
            return;
        };
        let hidden = self.scopes[1..].iter().any(|s| s.contains_key(&name));
        if !self.root_mutable.contains(&name) || hidden {
            return;
        }
        let owner = self.interner.resolve(name);
        self.diagnostics.error_code_help(
            DiagnosticKind::Lifetime,
            span,
            err::E0401,
            format!("the place `@{owner}` cannot be returned or stored"),
            format!("use its value: `{owner}` without the `@`"),
        );
    }

    /// True when `ty` is a struct or sum that declares a method named `method`.
    fn reject_function_operand(&mut self, ty: TypeId, operand: &Expr) {
        if matches!(self.typed.types.get_type(ty), TypeKind::Func { .. })
            && matches!(operand, Expr::Ident(..) | Expr::Lambda { .. })
        {
            self.diagnostics.error_code_help(
                DiagnosticKind::Type,
                operand.span(),
                err::E0201,
                "a function cannot be an operand of arithmetic",
                "call it: add `()` with its arguments",
            );
        }
    }

    /// Type of `left op right`: a float on either side makes the result a float, a string on
    /// either side of `+` makes it a string.
    fn arithmetic_type(&self, op: BinOp, left: TypeId, right: TypeId) -> TypeId {
        let is_float = |t| matches!(self.typed.types.get_type(t), TypeKind::F32 | TypeKind::F64);
        let int = |t| self.is_numeric(t) && !is_float(t);
        let text = |t| matches!(self.typed.types.get_type(t), TypeKind::Str);
        let promotes = matches!(
            op,
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem
        );
        if promotes && int(left) && is_float(right) {
            return right;
        }
        if op == BinOp::Add && text(right) && !text(left) {
            return right;
        }
        // The other side decides, and nothing is known about it.
        let open = |t| matches!(self.typed.types.get_type(t), TypeKind::Infer);
        let list = matches!(self.typed.types.get_type(left), TypeKind::Array(_));
        let joins = op == BinOp::Add && (is_float(left) || list);
        if promotes && open(right) && (int(left) || joins) {
            return right;
        }
        left
    }

    /// May `for @` change the elements of such a value?
    fn has_elements(&self, ty: TypeId) -> bool {
        match *self.kind(ty) {
            TypeKind::Optional(of) | TypeKind::Error(of) | TypeKind::Shared(of) => {
                self.has_elements(of)
            }
            TypeKind::Str | TypeKind::Map { .. } | TypeKind::Struct { .. } => false,
            _ => true,
        }
    }

    /// `for @(pos: Pos), (vel: Vel) in world`: `world` finds entities by component name.
    fn check_component_loop(&mut self, world: &Expr, ty: TypeId, parts: &[EachBinding]) {
        for part in parts {
            let known = part
                .ty
                .is_some_and(|name| self.typed.structs.contains_key(&name));
            if !known {
                let name = self.interner.resolve(part.name).to_owned();
                self.diagnostics.error_code_help(
                    DiagnosticKind::Type,
                    world.span(),
                    err::E0201,
                    format!("the component `{name}` needs a struct type"),
                    format!("write `({name}: Pos)` with the struct that was given to `world.add`"),
                );
            }
        }
        if matches!(
            self.typed.types.get_type(ty),
            TypeKind::Infer | TypeKind::Named(_)
        ) {
            return;
        }
        let methods = ["query", "get", "replace"].map(|name| self.interner.intern(name));
        if !methods.iter().all(|m| self.receiver_defines_method(ty, *m)) {
            self.diagnostics.error_code_help(
                DiagnosticKind::Type,
                world.span(),
                err::E0201,
                "a component loop needs an ECS world",
                "loop over a `World` from `std.game.ecs`, or write `for x in xs` for a collection",
            );
        }
    }

    fn receiver_defines_method(&mut self, ty: TypeId, method: SymId) -> bool {
        let (TypeKind::Struct { name: owner, .. } | TypeKind::Sum { name: owner, .. }) =
            self.typed.types.get_type(ty).clone()
        else {
            return false;
        };
        let key = format!(
            "{}.{}",
            self.interner.resolve(owner),
            self.interner.resolve(method)
        );
        let key = self.interner.intern(&key);
        self.typed.functions.contains_key(&key)
    }

    fn check_spawn_escape(&mut self, expr: &Expr, span: Span) {
        match expr {
            Expr::Block(b) => {
                for stmt in &b.stmts {
                    match stmt {
                        Stmt::Expr(e) | Stmt::Return(Some(e), _) | Stmt::Fail(e, _) => {
                            self.check_spawn_escape(e, span);
                        }
                        Stmt::Binding(b) => self.check_spawn_escape(&b.value, span),
                        _ => {}
                    }
                }
            }
            other => self.check_root_escape(other, span),
        }
    }

    fn is_numeric(&self, t: TypeId) -> bool {
        matches!(
            self.typed.types.get_type(t),
            TypeKind::I8
                | TypeKind::I16
                | TypeKind::I32
                | TypeKind::I64
                | TypeKind::I128
                | TypeKind::U8
                | TypeKind::U16
                | TypeKind::U32
                | TypeKind::U64
                | TypeKind::F32
                | TypeKind::F64
        )
    }

    /// `-x` and `~x`.
    fn check_number(&mut self, operand: &Expr, ty: TypeId, whole: bool) -> TypeId {
        let fits = if whole {
            self.is_int(ty)
        } else {
            self.is_numeric(ty) || matches!(self.kind(ty), TypeKind::Duration)
        };
        if self.is_stand_in(ty) {
            match whole {
                true => {
                    let int = self.builtin("i64");
                    self.report_mismatch(ty, int, operand.span());
                }
                false => self.need(ty, "Neg", operand.span()),
            }
            return ty;
        }
        if fits || !self.is_known(ty) || self.is_never(ty) {
            return ty;
        }
        if !whole
            && let TypeKind::Struct { name, .. } = *self.kind(ty)
            && let Some(ret) = self.method_result(name, "neg")
        {
            return ret;
        }
        let int = self.builtin("i64");
        if self.expect(ty, int, operand.span()) == ty {
            // `-Level.Low`: the case counts as its position.
            return int;
        }
        self.builtin("_")
    }

    fn check_field(&mut self, base: &Expr, field: SymId, span: Span) -> TypeId {
        let ty = self.check_expr(base, None);
        let is_len = self.interner.resolve(field) == "len";
        // A record is a map: it has a length unless a field of that name says otherwise.
        let own = match self.kind(ty) {
            TypeKind::Struct { name, fields, .. } => {
                !self.is_anonymous(*name) || fields.iter().any(|f| f.name == field)
            }
            TypeKind::Sum { .. } => true,
            _ => false,
        };
        if is_len && !own {
            self.reject_absent(base, ty);
            return self.builtin("i64");
        }
        self.field_type(ty, field, span)
    }

    fn check_slice(&mut self, base: &Expr, start: &Expr, end: &Expr) -> TypeId {
        let ty = self.check_expr(base, None);
        let int = self.builtin("i64");
        let _ = self.check_expr(start, Some(int));
        let _ = self.check_expr(end, Some(int));
        self.reject_absent(base, ty);
        match self.kind(ty) {
            TypeKind::Str | TypeKind::Array(_) => ty,
            _ => self.builtin("_"),
        }
    }

    /// `[a, b]` has the type its elements share; elements of several kinds make it dynamic.
    fn wanted_item(&self, expected: TypeId) -> Option<TypeId> {
        match *self.kind(expected) {
            TypeKind::Array(item) => Some(item),
            TypeKind::Optional(inner) | TypeKind::Error(inner) => self.wanted_item(inner),
            _ => None,
        }
    }

    /// Type of the values where a map with values of a known type is expected.
    fn wanted_value(&self, expected: Option<TypeId>) -> Option<TypeId> {
        match *self.kind(expected?) {
            TypeKind::Map { value, .. } => Some(value).filter(|v| self.is_known(*v)),
            TypeKind::Optional(inner) | TypeKind::Error(inner) => self.wanted_value(Some(inner)),
            _ => None,
        }
    }

    fn check_array(&mut self, elems: &[Expr], expected: Option<TypeId>) -> TypeId {
        let wanted = expected.and_then(|t| self.wanted_item(t));
        let mut elem = self.never();
        let mut mixed = false;
        for e in elems {
            // `.{…}` takes its type from the elements before it.
            let literal = matches!(e, Expr::InferredStruct { .. }) || self.is_bare_case(e);
            let hint = literal.then_some(elem);
            let ty = self.check_expr(e, wanted.or(hint.filter(|t| !self.is_never(*t))));
            match self.join(elem, ty) {
                Some(joined) if !self.is_void(ty) => elem = joined,
                _ => mixed = true,
            }
        }
        if mixed || self.is_never(elem) {
            elem = wanted.unwrap_or_else(|| self.builtin("_"));
        } else if self.is_float(elem) {
            // `[1, 2.5]` holds floats.
            for e in elems {
                let key = span_key(e.span());
                if let Some(&ty) = self.typed.expr_types.get(&key) {
                    self.note_to_float(key, ty, elem);
                }
            }
        }
        if !wanted.is_some_and(|t| self.is_known(t)) {
            elem = self.wide(elem);
        }
        let elem = self.wanted_condition(wanted).unwrap_or(elem);
        self.typed.types.alloc_type(TypeKind::Array(elem))
    }

    /// Remember an integer stored in the local bound at `local`, in case it becomes a float.
    fn note_int_value(&mut self, local: Span, value: Span, ty: TypeId) {
        if self.is_numeric(ty) && !self.is_float(ty) {
            self.int_values
                .entry(local)
                .or_default()
                .push((span_key(value), ty));
        }
    }

    /// Remember that the integer expression `key` lands in a place declared as a float.
    fn note_to_float(&mut self, key: u64, got: TypeId, expected: TypeId) {
        let maybe_int = matches!(self.typed.types.get_type(got), TypeKind::Infer)
            || self.is_numeric(got) && !self.is_float(got);
        if maybe_int && self.is_float(expected) {
            self.typed.to_float.insert(key);
        }
    }

    /// `f32`, `f64`, and their optional or fallible forms.
    fn is_float(&self, t: TypeId) -> bool {
        match self.typed.types.get_type(t) {
            TypeKind::F32 | TypeKind::F64 => true,
            TypeKind::Optional(inner) | TypeKind::Error(inner) => self.is_float(*inner),
            _ => false,
        }
    }

    fn builtin(&self, name: &str) -> TypeId {
        *self.builtins.get(name).expect("builtin")
    }

    fn storage_for_type(&self, ty: TypeId, parameter: bool) -> StorageClass {
        if parameter {
            return StorageClass::Param;
        }
        match self.typed.types.get_type(ty) {
            TypeKind::Array(_) | TypeKind::Map { .. } => StorageClass::StackArray,
            TypeKind::Struct { .. } | TypeKind::Sum { .. } => StorageClass::StackLocal,
            _ => StorageClass::Register,
        }
    }

    fn record_symbol(
        &mut self,
        name: SymId,
        ty: TypeId,
        mutable: bool,
        storage: StorageClass,
        def_span: Span,
        kind: SymbolKind,
    ) {
        if !self.tracking_enabled {
            return;
        }
        if self
            .typed
            .symbols
            .iter()
            .any(|symbol| symbol.name == name && symbol.def_span == def_span && symbol.kind == kind)
        {
            return;
        }
        self.typed.symbols.push(SymbolInfo {
            name,
            ty,
            mutable,
            storage,
            def_span,
            kind,
        });
    }

    fn record_reference(&mut self, name: SymId, span: Span, def_span: Span) {
        if self.tracking_enabled {
            self.typed.symbol_references.push(SymbolReference {
                name,
                span,
                def_span,
            });
        }
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
        self.usage_scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        let index = self.usage_scopes.len() - 1;
        self.finish_usage_scope(index);
        self.usage_scopes.pop();
        self.scopes.pop();
    }

    fn track_definition(&mut self, name: SymId, span: Span, kind: UsageKind) {
        if !self.tracking_enabled || self.interner.resolve(name).starts_with('_') {
            return;
        }
        self.usage_scopes.last_mut().expect("usage scope").insert(
            name,
            UsageInfo {
                span,
                kind,
                used: false,
            },
        );
    }

    fn mark_used(&mut self, name: SymId) {
        if !self.tracking_enabled {
            // An imported file that uses its own functions does not use the import.
            return;
        }
        // A local hides an imported function of the same name.
        let nearest = self
            .usage_scopes
            .iter_mut()
            .rev()
            .find_map(|s| s.get_mut(&name));
        if let Some(info) = nearest.filter(|info| info.kind != UsageKind::Import) {
            info.used = true;
            return;
        }
        // `Box[i64]` uses the import of `Box`.
        let name = self.generics.origin.get(&name).copied().unwrap_or(name);
        let mut names = self.import_uses.get(&name).cloned().unwrap_or_default();
        if names.is_empty() {
            names.push(name);
        }
        for name in names {
            self.mark_import(name);
        }
    }

    /// The caller sees what an `@` parameter is set to, so setting it is a use.
    fn mark_set(&mut self, name: SymId, local: &BindingInfo) {
        let nearest = self
            .usage_scopes
            .iter_mut()
            .rev()
            .find_map(|s| s.get_mut(&name));
        if let Some(info) = nearest
            && local.mutable
            && info.kind == UsageKind::Parameter
        {
            info.used = true;
        }
    }

    /// The import `name` is used. A parameter may have the same name.
    fn mark_import(&mut self, name: SymId) {
        let mut found = self
            .usage_scopes
            .iter_mut()
            .filter_map(|s| s.get_mut(&name));
        if let Some(info) = found.find(|info| info.kind == UsageKind::Import) {
            info.used = true;
        }
    }

    pub fn set_embed_from(&mut self, dir: std::path::PathBuf) {
        self.embed_from = Some(dir);
    }

    fn check_embedded(&mut self, path: SymId, span: Span) {
        let Some(from) = &self.embed_from else { return };
        let path = self.interner.resolve(path);
        let file = crate::embed::resolve_embed_path(from, path);
        // Unix opens a directory like a file, and Windows only says that access is denied.
        let why = if file.is_dir() {
            "it is a directory".to_string()
        } else {
            match std::fs::File::open(&file) {
                Ok(_) => return,
                Err(why) => why.to_string(),
            }
        };
        self.diagnostics.error_code_help(
            DiagnosticKind::Other,
            span,
            err::E0102,
            format!("cannot read `{path}`: {why}"),
            "the path starts at the entry file, or at the directory of `Pod.toml`",
        );
    }

    fn finish_usage_scope(&mut self, index: usize) {
        let mut unused: Vec<_> = self.usage_scopes[index]
            .iter()
            .filter_map(|(&name, info)| (!info.used).then_some((name, *info)))
            .collect();
        unused.sort_by_key(|(name, info)| (info.span.lo, name.index()));
        for (name, info) in unused {
            let hides_binding = info.kind == UsageKind::Local && self.scopes[0].contains_key(&name);
            let name = self.interner.resolve(name);
            if name == "self" {
                // A receiver has to be there even if the method ignores it.
                continue;
            }
            if info.kind == UsageKind::Local && info.span.expansion_mark() != 0 {
                // Written by a macro or by compile-time code, where it may well be used.
                continue;
            }
            let (code, noun) = match info.kind {
                UsageKind::Local => (err::E0303, "variable"),
                UsageKind::Parameter => (err::E0304, "parameter"),
                UsageKind::Import => (err::E0305, "import"),
            };
            let message = format!("unused {noun} '{name}'");
            let help = if hides_binding {
                format!(
                    "this is a new variable; `state {name} = …` makes the module's `{name}` changeable"
                )
            } else if info.kind == UsageKind::Import {
                "remove it".to_owned()
            } else {
                format!("prefix it with an underscore: `_{name}`")
            };
            let refuse = match info.kind {
                UsageKind::Import => self.imports_as_error,
                UsageKind::Local | UsageKind::Parameter => self.unused_as_error,
            };
            if refuse {
                self.diagnostics.error_code_help(
                    DiagnosticKind::Other,
                    info.span,
                    code,
                    message,
                    help,
                );
            } else {
                self.diagnostics.warn_code_help(
                    DiagnosticKind::Other,
                    info.span,
                    code,
                    message,
                    help,
                );
            }
        }
    }
}

/// Builtin type constructors: names in the type namespace that take `[…]`
/// arguments. A user type of the same name shadows them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BuiltinTypeConstructor {
    /// `Fn[Params…, Ret]` — callable signature.
    Fn,
}

impl BuiltinTypeConstructor {
    fn from_name(name: &str) -> Option<Self> {
        match name {
            "Fn" => Some(Self::Fn),
            _ => None,
        }
    }
}

fn span_key(span: Span) -> u64 {
    crate::meta::span_key(span)
}

/// Can `expr` be stored to?
fn is_place(expr: &Expr) -> bool {
    match expr {
        Expr::Ident(..) | Expr::It(_) | Expr::IndexIdent(_) | Expr::ErrIdent(_) => true,
        Expr::Field { base, .. } | Expr::Index { base, .. } => is_place(base),
        Expr::Unary {
            op: UnOp::MutRef,
            expr,
            ..
        } => is_place(expr),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::Lexer;
    use crate::parser::Parser;

    fn analyze_src(src: &str) -> (TypedModule, Diagnostics) {
        analyze_src_opts(src, false)
    }

    fn analyze_src_opts(src: &str, unused_as_error: bool) -> (TypedModule, Diagnostics) {
        let mut interner = Interner::new();
        let mut diags = Diagnostics::new();
        let tokens = Lexer::new(src, &mut interner, &mut diags).tokenize();
        let mut parser = Parser::new(&tokens, src, &mut interner, &mut diags);
        let module = parser.parse_module();
        let mut sema = SemanticAnalyzer::new(&mut interner, &mut diags);
        sema.set_unused_as_error(unused_as_error);
        let typed = sema.analyze(&module);
        (typed, diags)
    }

    #[test]
    fn callable_context_infers_lambda_and_rejects_bad_route_return() {
        let (_, diagnostics) = analyze_src(
            r#"
Request = { path: str = "" }
Response = { status: i64 = 200 }
App = { get(@self, pattern: str, handler: Fn[Request, Response]) : App { self } }
main() {
    app = App{}
    app.get("/ping", |_req| => "pong")
}
"#,
        );
        assert!(diagnostics.has_errors());
        let messages = diagnostics
            .into_vec()
            .into_iter()
            .map(|diagnostic| diagnostic.message)
            .collect::<Vec<_>>();
        assert!(
            messages.iter().any(|message| {
                message.contains("route \"/ping\" (App.get)")
                    && message.contains("Response")
                    && message.contains("str")
            }),
            "{messages:?}"
        );
    }

    #[test]
    fn callable_context_accepts_typed_route_response() {
        let (_, diagnostics) = analyze_src(
            r#"
Request = { path: str = "" }
Response = { status: i64 = 200 }
App = { get(@self, pattern: str, handler: Fn[Request, Response]) : App { self } }
main() {
    app = App{}
    @app.get("/ping", |_req| => Response.{status: 200})
}
"#,
        );
        assert!(!diagnostics.has_errors(), "{:?}", diagnostics.into_vec());
    }

    #[test]
    fn callable_context_rejects_wrong_route_arity() {
        let (_, diagnostics) = analyze_src(
            r#"
Request = { path: str = "" }
Response = { status: i64 = 200 }
App = { get(@self, pattern: str, handler: Fn[Request, Response]) : App { self } }
main() {
    app = App{}
    app.get("/ping", |_req, extra| => Response.{status: 200})
}
"#,
        );
        let messages = diagnostics
            .into_vec()
            .into_iter()
            .map(|diagnostic| diagnostic.message)
            .collect::<Vec<_>>();
        assert!(
            messages.iter().any(|message| {
                message.contains("route \"/ping\" (App.get)") && message.contains("parameter")
            }),
            "{messages:?}"
        );
    }

    #[test]
    fn every_callable_route_registration_enforces_response_return() {
        let cases = [
            ("get", "GET", false),
            ("post", "POST", false),
            ("put", "PUT", false),
            ("patch", "PATCH", false),
            ("delete", "DELETE", false),
            ("head", "HEAD", false),
            ("options", "OPTIONS", false),
            ("any", "ANY", false),
            ("mount", "CUSTOM", true),
        ];
        for (registration, _method, mounted) in cases {
            let params = if mounted {
                "method: str, pattern: str, handler: Fn[Request, Response]"
            } else {
                "pattern: str, handler: Fn[Request, Response]"
            };
            let args = if mounted {
                "\"CUSTOM\", \"/probe\", |_req| => 7"
            } else {
                "\"/probe\", |_req| => 7"
            };
            let source = format!(
                r#"
Request = {{ path: str = "" }}
Response = {{ status: i64 = 200 }}
App = {{
    {registration}(@self, {params}) : App {{ self }}
}}
main() {{
    app = App{{}}
    app.{registration}({args})
}}
"#
            );
            let (_, diagnostics) = analyze_src(&source);
            let messages = diagnostics
                .into_vec()
                .into_iter()
                .map(|diagnostic| diagnostic.message)
                .collect::<Vec<_>>();
            assert!(
                messages.iter().any(|message| {
                    message.contains(&format!("route \"/probe\" (App.{registration})"))
                        && message.contains("Response")
                        && message.contains("i64")
                }),
                "{registration}: {messages:?}"
            );
        }
    }

    #[test]
    fn route_handler_rejects_unit_and_accepts_response_twin() {
        let (_, bad) = analyze_src(
            r#"
Request = { path: str = "" }
Response = { status: i64 = 200 }
App = { post(@self, pattern: str, handler: Fn[Request, Response]) : App { self } }
main() {
    app = App{}
    @app.post("/unit", |_req| {})
}
"#,
        );
        assert!(
            bad.into_vec()
                .iter()
                .any(|diagnostic| diagnostic.message.contains("found `void`"))
        );

        let (_, good) = analyze_src(
            r#"
Request = { path: str = "" }
Response = { status: i64 = 200 }
App = { post(@self, pattern: str, handler: Fn[Request, Response]) : App { self } }
main() {
    app = App{}
    @app.post("/unit", |_req| => Response.{status: 201})
}
"#,
        );
        assert!(!good.has_errors(), "{:?}", good.into_vec());
    }

    #[test]
    fn app_get_and_map_get_coexist() {
        let (_, diagnostics) = analyze_src(
            r#"
Request = { path: str = "" }
Response = { status: i64 = 200 }
Map = {
    value: i64 = 0
    get(self, key: str) : i64 => self.value
}
App = { get(@self, path: str, handler: Fn[Request, Response]) : App { self } }
main() {
    values = Map.{value: 7}
    found = values.get("answer")
    app = App{}
    @app.get("/ping", |_req| => Response.{status: 200})
}
"#,
        );
        assert!(!diagnostics.has_errors(), "{:?}", diagnostics.into_vec());
    }

    #[test]
    fn inline_trait_requires_every_method() {
        let (typed, d) = analyze_src(
            r#"
+Widget = trait {
    +paint(self) : str
}
+Badge: Widget = {
    label: str = ""
    +paint(self) : str => self.label
}
+Bare: Widget = {
    label: str = ""
}
"#,
        );
        assert!(d.has_errors());
        let messages: Vec<_> = d.into_vec().into_iter().map(|diag| diag.message).collect();
        assert!(
            messages
                .iter()
                .any(|message| message.contains("E0203") || message.contains("Bare")),
            "{messages:?}"
        );
        assert!(typed.impls.values().any(|names| !names.is_empty()));
        assert!(
            typed
                .trait_sigs
                .values()
                .any(|lines| lines.iter().any(|line| line.contains("paint(self) : str")))
        );
    }

    #[test]
    fn undeclared_add_is_a_language_trait_witness_error() {
        let (_typed, d) = analyze_src(
            r#"
+Vec2 = {
    x: f64 = 0.0
    +add(self, other: Vec2) : Vec2 => self
}
"#,
        );
        assert!(d.has_errors());
        let codes: Vec<_> = d
            .into_vec()
            .into_iter()
            .filter_map(|diag| diag.code)
            .collect();
        assert!(codes.contains(&"E0204"), "{codes:?}");
    }

    #[test]
    fn drifted_core_trait_is_rejected() {
        let (_typed, d) = analyze_src(
            r#"
+Eq = trait { +eq(self) : str }
"#,
        );
        assert!(d.has_errors());
        let codes: Vec<_> = d
            .into_vec()
            .into_iter()
            .filter_map(|diag| diag.code)
            .collect();
        assert!(codes.contains(&"E0204"), "{codes:?}");
    }

    #[test]
    fn undefined_string_interpolation_is_an_error() {
        // `"/{id}"` interpolates `id`; route patterns must use raw `r"/{id}"`.
        let (_typed, d) = analyze_src("+pattern() : str => \"/tasks/{id}\"\n");
        assert!(d.has_errors());
        let joined: String = d
            .into_vec()
            .into_iter()
            .map(|diag| diag.message)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains("undefined name `id`"), "{joined}");
        let (_typed, d2) = analyze_src("+pattern() : str => r\"/tasks/{id}\"\n");
        assert!(!d2.has_errors(), "{:?}", d2.into_vec());
    }

    #[test]
    fn declared_add_matches_the_language_witness() {
        let (_typed, d) = analyze_src(
            r#"
+Vec2: Add = {
    x: f64 = 0.0
    +add(self, other: Vec2) : Vec2 => Vec2.{x: self.x + other.x}
}
"#,
        );
        assert!(!d.has_errors(), "{:?}", d.into_vec());
    }

    #[test]
    fn inline_trait_rejects_a_different_signature() {
        let (_typed, d) = analyze_src(
            r#"
+Widget = trait {
    +paint(self) : str
    +nudge(@self, by: i64) : i64
}
+Badge: Widget = {
    label: str = ""
    +paint(@self) : i64 => 1
    +nudge(self, by: str) : str => by
}
"#,
        );
        assert!(d.has_errors());
        let messages: Vec<_> = d.into_vec().into_iter().map(|diag| diag.message).collect();
        let joined = messages.join("\n");
        assert!(joined.contains("requires `self`"), "{messages:?}");
        assert!(joined.contains("requires `str`"), "{messages:?}");
        assert!(joined.contains("requires `i64`"), "{messages:?}");
    }

    #[test]
    fn layouts_struct_fields() {
        let (typed, d) = analyze_src(
            r#"
+User = {
    id: i64
    name: str
    balance: f64 = 0.0
}
"#,
        );
        assert!(!d.has_errors());
        assert!(!typed.structs.is_empty());
    }

    #[test]
    fn http_requires_std_import() {
        let (_typed, d) = analyze_src(
            r#"
main() {
    x = http.ok("hi")
}
"#,
        );
        assert!(d.has_errors());
        let msg = format!("{}", d.iter().next().unwrap());
        assert!(
            msg.contains("use std.net.http"),
            "expected import hint, got: {msg}"
        );
    }

    #[test]
    fn type_methods_declare() {
        let (typed, d) = analyze_src(
            r#"
+Enemy = {
    hp: i64 = 3
    damage(@self, amount: i64) : i64 {
        self.hp = self.hp - amount
        return self.hp
    }
}
"#,
        );
        assert!(!d.has_errors(), "{:?}", d.iter().collect::<Vec<_>>());
        assert!(!typed.functions.is_empty());
    }

    #[test]
    fn type_methods_static_and_instance_typecheck() {
        let (_typed, d) = analyze_src(
            r#"
+App = {
    name: str = ""
    n: i64 = 0
    +new(name: str, x: i64) : App => App.{name, n: x}
    value(self) : i64 => self.n
    bump(@self, d: i64) : i64 {
        self.n = self.n + d
        self.n
    }
}
main() {
    a = App.new("api", 10)
    _g = a.value()
    _b = @a.bump(1)
    _c = App.bump(@a, 2)
}
"#,
        );
        assert!(!d.has_errors(), "{:?}", d.iter().collect::<Vec<_>>());
    }

    #[test]
    fn a_leading_at_covers_its_own_receiver_only() {
        let source = |body: &str| {
            format!(
                "Pot = {{\n    n: i64 = 0\n    add(@self, by: i64) : i64 {{\n        self.n += by\n        self.n\n    }}\n    pour(@self, @into: Pot) : i64 {{\n        into.n += self.n\n        into.n\n    }}\n}}\nbump(@i: i64) : i64 {{\n    i += 1\n    i\n}}\nmain() {{\n    a = Pot{{}}\n    b = Pot{{}}\n    i = 0\n    print(a.n + b.n + i)\n    {body}\n}}\n"
            )
        };
        for good in ["@a.add(bump(@i))", "@a.add(@b.add(1))", "@a.pour(@b)"] {
            let (_typed, d) = analyze_src(&source(good));
            assert!(!d.has_errors(), "{good}: {d:?}");
        }
        for bad in ["@a.add(b.add(1))", "@a.pour(b)", "a.add(bump(@i))"] {
            let (_typed, d) = analyze_src(&source(bad));
            assert!(
                d.iter().any(|d| d.code == Some("E0301")),
                "{bad} must need an `@`"
            );
        }
    }

    #[test]
    fn missing_at_diagnostic_has_code() {
        let (_typed, d) = analyze_src(
            r#"
+User = {
    balance: f64 = 0.0
    discount(@self, percent: f64) : f64 {
        self.balance + percent
    }
}
main() {
    u = User.{}
    u.discount(10.0)
}
"#,
        );
        assert!(d.has_errors());
        let msg = format!("{}", d.iter().next().unwrap());
        assert!(msg.contains("E0301"), "got: {msg}");
        assert!(msg.contains("cannot mutate without `@`"), "got: {msg}");
    }

    #[test]
    fn private_methods_stay_in_their_file() {
        let own = "+Vault = {\n    n: i64 = 1\n    -turn(self) : i64 => self.n\n    open(self) : i64 => self.turn()\n}\n+Door = {\n    Shut\n    -push(self) : i64 => 1\n}\n";
        let dir = std::env::temp_dir().join(format!("super_methods_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("vault.sr"), own).unwrap();
        for (body, hidden) in [
            ("f(v: Vault) : i64 => v.open()", false),
            ("f(v: Vault) : i64 => v.turn()", true),
            ("f() : [i64] => [Vault{}].map(it.turn())", true),
            ("f(d: Door) : i64 => d.push()", true),
            ("test \"t\" { assert_eq(Vault{}.turn(), 1) }", false),
            (
                "#law(\"it opens\")\nl(n: i64) { #assert(Vault{n}.turn() == n) }",
                false,
            ),
        ] {
            let main = format!("use vault.{{Vault, Door}}\n\n{body}\n");
            let result = crate::analyze_project_text(&dir.join("main.sr"), main);
            let errors: Vec<_> = (result.diagnostics.iter())
                .filter(|d| d.severity == super_core::Severity::Error)
                .map(|d| d.code)
                .collect();
            let expected: &[_] = if hidden { &[Some("E0104")] } else { &[] };
            assert_eq!(errors, expected, "{body}: {:?}", result.diagnostics);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn nothing_reaches_a_private_method_from_another_file() {
        let own = "+Vault = {\n    n: i64 = 1\n    -seal: i64 = 2\n    -turn(self) : i64 => self.n\n    open(self) : i64 => self.turn() + self.seal\n    -fresh() : i64 => 6\n    sealed() : Vault => Vault{seal: 3}\n}\n+Loud = trait {\n    -hint(self) : i64 => 7\n    shout(self) : i64 => self.hint()\n}\n+any(x) => x.turning()\n+Other = { -turning(self) : i64 => 1 }\n";
        let dir = std::env::temp_dir().join(format!("super_reach_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("vault.sr"), own).unwrap();
        for (body, message) in [
            ("#N = Vault{}.open()\nf() : i64 => N", ""),
            (
                "#N = Vault{}.turn()\nf() : i64 => N",
                "method 'turn' on 'Vault' is file-private",
            ),
            (
                "#N = Vault{}.seal\nf() : i64 => N",
                "field 'seal' on 'Vault' is file-private",
            ),
            (
                "K = {\n x: i64\n N = Vault{}.turn()\n}",
                "method 'turn' on 'Vault' is file-private",
            ),
            (
                "f() {\n #if Vault{}.turn() == 1 { print(1) }\n}",
                "method 'turn' on 'Vault' is file-private",
            ),
            (
                "test \"t\" {\n #N = Vault{}.turn()\n assert_eq(N, 1)\n}",
                "",
            ),
            ("A: Loud = { x: i64 }\nf(a: A) : i64 => a.shout()", ""),
            (
                "A: Loud = { x: i64 }\nf(a: A) : i64 => a.hint()",
                "method 'hint' on 'A' is file-private",
            ),
            (
                "f(a: Loud) : i64 => a.hint()",
                "method 'hint' on 'Loud' is file-private",
            ),
            (
                "#N = Vault.fresh()\nf() : i64 => N",
                "method 'fresh' on 'Vault' is file-private",
            ),
            ("#V = Vault.sealed()\nf() : i64 => V.open()", ""),
            (
                "f() : i64 => Vault{seal: 3}.open()",
                "field 'seal' on 'Vault' is file-private",
            ),
        ] {
            let main = format!("use vault.{{Vault, Loud}}\n\n{body}\n");
            let result = crate::analyze_project_text(&dir.join("main.sr"), main);
            let errors: Vec<_> = (result.diagnostics.iter())
                .filter(|d| d.severity == super_core::Severity::Error)
                .map(|d| d.message.clone())
                .collect();
            match message {
                "" => assert!(errors.is_empty(), "{body}: {errors:?}"),
                _ => assert!(
                    errors.len() == 1 && errors[0].starts_with(message),
                    "{body}: {errors:?}"
                ),
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn private_field_diagnostic_is_friendly() {
        let own = "+User = { -secret: str = \"x\" }\n+secret_len(u: User) : i64 => u.secret.len\n";
        let dir = std::env::temp_dir().join(format!("super_private_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("vault.sr"), own).unwrap();
        let main = "use vault.{User}\n\nmain() {\n    u = User.{}\n    print(u.secret)\n}\n";
        let result = crate::analyze_project_text(&dir.join("main.sr"), main);
        std::fs::remove_dir_all(&dir).unwrap();
        let d = result.diagnostics;
        assert_eq!(d.iter().count(), 1, "{d:?}");
        let msg = format!("{}", d.iter().next().unwrap());
        assert!(msg.contains("E0104"), "got: {msg}");
        assert!(msg.contains("file-private"), "got: {msg}");
    }

    #[test]
    fn e0201_rejects_str_passed_as_i64() {
        let (_typed, d) = analyze_src(
            r#"
take(n: i64) : i64 => n
main() {
    take("nope")
}
"#,
        );
        assert!(d.has_errors(), "str→i64 must be a hard type error");
        let msgs: Vec<String> = d.iter().map(|e| format!("{e}")).collect();
        assert!(
            msgs.iter().any(|m| m.contains("E0201")),
            "expected E0201, got: {msgs:?}"
        );
    }

    #[test]
    fn mixed_array_literals_are_dynamic() {
        let (_typed, d) = analyze_src(
            r#"
Pt = { x: i64 = 0, y: i64 = 0 }
use_all(xs) => xs
main() {
    use_all(["a", true, 1, Pt.{x: 1, y: 2}])
    ps = [Pt.{x: 1, y: 1}, .{x: 2, y: 2}]
    use_all(ps)
}
"#,
        );
        assert!(!d.has_errors(), "{:?}", d.iter().collect::<Vec<_>>());
    }

    #[test]
    fn e0202_rejects_optional_without_or() {
        let (_typed, d) = analyze_src(
            r#"
find() : i64? => none
main() {
    x: i64 = find()
}
"#,
        );
        assert!(d.has_errors(), "T? assigned to T must error");
        let msgs: Vec<String> = d.iter().map(|e| format!("{e}")).collect();
        assert!(
            msgs.iter()
                .any(|m| m.contains("E0202") && m.contains("optional")),
            "expected optional E0202, got: {msgs:?}"
        );
    }

    #[test]
    fn e0201_rejects_wrong_struct_field_type() {
        let (_typed, d) = analyze_src(
            r#"
+Pt = { x: i64 = 0, y: i64 = 0 }
main() {
    p: Pt = Pt.{x: "bad", y: 1}
}
"#,
        );
        assert!(d.has_errors(), "str field into i64 must error");
        let msgs: Vec<String> = d.iter().map(|e| format!("{e}")).collect();
        assert!(
            msgs.iter().any(|m| m.contains("E0201")),
            "expected E0201, got: {msgs:?}"
        );
    }

    #[test]
    fn unused_local_warns_in_dev() {
        let (_typed, d) = analyze_src(
            r#"
main() {
    x = 1
}
"#,
        );
        let messages: Vec<_> = d.iter().map(ToString::to_string).collect();
        assert!(
            messages
                .iter()
                .any(|message| message.contains("E0303") && message.contains("unused variable 'x'")),
            "expected unused-local diagnostic, got: {messages:?}"
        );
        assert!(!d.has_errors(), "dev unused should be warning-only");
    }

    #[test]
    fn unused_local_errors_in_release() {
        let (_typed, d) = analyze_src_opts(
            r#"
main() {
    x = 1
}
"#,
            true,
        );
        assert!(d.has_errors(), "release unused must be a hard error");
    }

    #[test]
    fn unused_local_fails() {
        let (_typed, d) = analyze_src_opts(
            r#"
main() {
    x = 1
}
"#,
            true,
        );
        let messages: Vec<_> = d.iter().map(ToString::to_string).collect();
        assert!(
            messages
                .iter()
                .any(|message| message.contains("E0303") && message.contains("unused variable 'x'")),
            "expected unused-local diagnostic, got: {messages:?}"
        );
    }

    #[test]
    fn a_slice_is_a_value_and_may_go_anywhere() {
        let (_typed, d) = analyze_src(
            r#"
+Wrap = { data: _ }
+first() {
    xs = [1, 2, 3]
    return xs[0..1]
}
+row() {
    xs = [[1, 2], [3, 4]]
    xs[0]
}
+stored() {
    xs = [1, 2, 3]
    Wrap.{data: xs[0..2]}
}
+sent(out: chan[_]) {
    xs = [1, 2, 3]
    out.send(xs[0..1])
    spawn { xs[0..1] }
}
"#,
        );
        assert!(!d.has_errors(), "{:?}", d.iter().collect::<Vec<_>>());
    }

    #[test]
    fn underscore_local_silences_unused() {
        let (_typed, d) = analyze_src(
            r#"
main() {
    _x = 1
}
"#,
        );
        assert!(!d.has_errors(), "{:?}", d.iter().collect::<Vec<_>>());
    }

    #[test]
    fn unused_parameter_fails() {
        let (_typed, d) = analyze_src_opts("+constant(value: i64) : i64 => 1", true);
        let messages: Vec<_> = d.iter().map(ToString::to_string).collect();
        assert!(
            messages
                .iter()
                .any(|message| message.contains("E0304")
                    && message.contains("unused parameter 'value'")),
            "expected unused-parameter diagnostic, got: {messages:?}"
        );
    }

    #[test]
    fn used_variable_passes() {
        let (_typed, d) = analyze_src(
            r#"
main() : i64 {
    x = 1
    return x
}
"#,
        );
        assert!(!d.has_errors(), "{:?}", d.iter().collect::<Vec<_>>());
    }

    #[test]
    fn symbol_index_covers_declarations_and_reads() {
        let (typed, d) = analyze_src(
            r#"
#Limit = 4
compute(@seed: i64) : i64 {
    local = seed + Limit
    return local
}
"#,
        );
        assert!(!d.has_errors(), "{:?}", d.iter().collect::<Vec<_>>());
        assert!(
            typed
                .symbols
                .iter()
                .any(|symbol| symbol.kind == SymbolKind::Const
                    && symbol.storage == StorageClass::ConstExpr)
        );
        assert!(typed.symbols.iter().any(|symbol| {
            symbol.kind == SymbolKind::Param
                && symbol.storage == StorageClass::Param
                && symbol.mutable
        }));
        assert!(
            typed
                .symbols
                .iter()
                .any(|symbol| symbol.kind == SymbolKind::Local
                    && symbol.storage == StorageClass::Register)
        );
        assert!(
            typed.symbol_references.len() >= 3,
            "expected indexed reads, got {:?}",
            typed.symbol_references
        );
    }

    #[test]
    fn loop_and_closure_reads_count_as_uses() {
        let (_typed, d) = analyze_src(
            r#"
count_up(n: i64) : i64 {
    count = 0
    for 0..n {
        count += 1
    }
    count
}
capture(n: i64) : i64 {
    value = n
    task = spawn value
    await task
}
"#,
        );
        assert!(!d.has_errors(), "{:?}", d.iter().collect::<Vec<_>>());
    }

    #[test]
    fn ufcs_chain_types_follow_free_function_returns() {
        // Each stage's declared return type becomes the next receiver's type.
        let (_t, d) = analyze_src(
            r#"
half(x: f64) : f64 => x / 2.0
byte_len(s: str) : i64 => s.len
label(_n: i64) : str => "n"
main() {
    a: f64 = 8.0.half().half()
    n: i64 = "Hi".byte_len()
    s: str = "Hi".byte_len().label()
    println("{a} {n} {s}")
}
"#,
        );
        assert!(!d.has_errors(), "{:?}", d.into_vec());
    }

    #[test]
    fn ufcs_chain_expression_types_are_recorded() {
        let src = r#"
half(x: f64) : f64 => x / 2.0
byte_len(s: str) : i64 => s.len
label(_n: i64) : str => "n"
fa() : f64 {
    x = 8.0.half().half()
    x
}
fb() : i64 {
    x = "Hi".byte_len()
    x
}
fc() : str {
    x = "Hi".byte_len().label()
    x
}
main() {
    println("{fa()} {fb()} {fc()}")
}
"#;
        let mut interner = Interner::new();
        let mut diags = Diagnostics::new();
        let tokens = Lexer::new(src, &mut interner, &mut diags).tokenize();
        let module = Parser::new(&tokens, src, &mut interner, &mut diags).parse_module();
        let typed = SemanticAnalyzer::new(&mut interner, &mut diags).analyze(&module);
        assert!(!diags.has_errors(), "{:?}", diags.into_vec());
        let body_ty = |name: &str| {
            let f = module
                .items
                .iter()
                .find_map(|i| match i {
                    Item::Function(f) if interner.resolve(f.name) == name => Some(f),
                    _ => None,
                })
                .expect("function");
            let FnBody::Block(b) = &f.body else {
                panic!("block body")
            };
            let Stmt::Binding(bind) = &b.stmts[0] else {
                panic!("binding stmt")
            };
            let tid = typed.expr_types[&span_key(bind.value.span())];
            typed.types.get_type(tid).clone()
        };
        assert!(matches!(body_ty("fa"), TypeKind::F64));
        assert!(matches!(body_ty("fb"), TypeKind::I64));
        assert!(matches!(body_ty("fc"), TypeKind::Str));
    }

    #[test]
    fn a_declared_len_method_keeps_its_own_return_type() {
        let src = r#"
V = {
    x: f64
    len(self) : f64 => self.x
}
fa(v: V) : f64 {
    n = v.len()
    n
}
fb(s: str) : i64 {
    n = s.len()
    n
}
main() {
    println(fa(V{x: 1.5}))
    println(fb("ab"))
}
"#;
        let mut interner = Interner::new();
        let mut diags = Diagnostics::new();
        let tokens = Lexer::new(src, &mut interner, &mut diags).tokenize();
        let module = Parser::new(&tokens, src, &mut interner, &mut diags).parse_module();
        let typed = SemanticAnalyzer::new(&mut interner, &mut diags).analyze(&module);
        assert!(!diags.has_errors(), "{:?}", diags.into_vec());
        let first_binding_ty = |name: &str| {
            let f = module
                .items
                .iter()
                .find_map(|i| match i {
                    Item::Function(f) if interner.resolve(f.name) == name => Some(f),
                    _ => None,
                })
                .expect("function");
            let FnBody::Block(b) = &f.body else {
                panic!("block body")
            };
            let Stmt::Binding(bind) = &b.stmts[0] else {
                panic!("binding stmt")
            };
            typed
                .types
                .get_type(typed.expr_types[&span_key(bind.value.span())])
                .clone()
        };
        assert!(matches!(first_binding_ty("fa"), TypeKind::F64));
    }

    #[test]
    fn println_is_in_the_language_prelude() {
        let (_t, d) =
            analyze_src("main() {\n    println(\"hi\")\n    println()\n    \"x\".println()\n}\n");
        assert!(!d.has_errors(), "{:?}", d.into_vec());
    }

    const KIND_SUM: &str = "Kind = {\n    Var\n    Con\n    Arrow\n}\n";

    fn tuple_when(arms: &str) -> Diagnostics {
        let src = format!(
            "{KIND_SUM}pick(a: i64, b: i64) : i64 {{\n    when (a, b) {{\n{arms}        else => {{ return 0 }}\n    }}\n}}\n"
        );
        analyze_src(&src).1
    }

    fn has_e0205(d: Diagnostics) -> bool {
        d.into_vec()
            .iter()
            .any(|x| x.message.contains("neither dominates"))
    }

    #[test]
    fn mirrored_wildcard_arms_are_fine_when_an_earlier_arm_owns_the_overlap() {
        let d = tuple_when(
            "        (Kind.Var, Kind.Var) => { return 1 }\n        (Kind.Var, _) => { return 2 }\n        (_, Kind.Var) => { return 3 }\n",
        );
        assert!(!has_e0205(d));
    }

    #[test]
    fn mirrored_wildcard_arms_without_an_owner_stay_ambiguous() {
        let d = tuple_when(
            "        (Kind.Var, _) => { return 2 }\n        (_, Kind.Var) => { return 3 }\n",
        );
        assert!(has_e0205(d));
    }

    #[test]
    fn wildcard_arms_on_distinct_variants_never_meet() {
        let d = tuple_when(
            "        (Kind.Con, _) => { return 2 }\n        (_, Kind.Var) => { return 3 }\n",
        );
        assert!(has_e0205(d), "Con/_ and _/Var meet at (Con, Var)");
        let d = tuple_when(
            "        (Kind.Con, Kind.Arrow) => { return 1 }\n        (Kind.Var, _) => { return 2 }\n",
        );
        assert!(
            !has_e0205(d),
            "rank-incomparable but disjoint arms are not ambiguous"
        );
    }

    #[test]
    fn a_value_is_no_place() {
        let refused = |line: &str| {
            let (_, d) = analyze_src(&format!(
                "f() : i64 => 3\nmain() {{\n    a = 1\n    xs = [1]\n    {line}\n    print(\"{{a}}{{xs}}\")\n}}\n"
            ));
            d.iter().any(|d| d.code == Some("E0301"))
        };
        for line in [
            "none = 5",
            "5 = 3",
            "f() = 3",
            "none += 1",
            "a, none = 1, 2",
            "-a = 3",
        ] {
            assert!(refused(line), "`{line}` is accepted");
        }
        for line in ["a = 5", "xs[0] = 3", "xs[0] += 1", "a, b = 1, 2"] {
            assert!(!refused(line), "`{line}` is refused");
        }
    }

    /// `@` in front of a call whose function gets a copy promises a change that cannot happen.
    #[test]
    fn a_marked_call_needs_a_function_that_changes() {
        let refused = |line: &str| {
            let (_, d) = analyze_src(&format!(
                "R = {{\n    n: i64 = 0\n    show(self) : i64 => self.n\n    grow(@self) : i64 {{\n        self.n += 1\n        self.n\n    }}\n}}\ntwice(n: i64) : i64 => n * 2\nmain() {{\n    r = R{{}}\n    print(\"{{r}}\")\n    {line}\n}}\n"
            ));
            d.iter().any(|d| d.code == Some("E0301"))
        };
        for line in ["@r.show()", "print(@r.show())", "@r.n.twice()"] {
            assert!(refused(line), "`{line}` is accepted");
        }
        for line in ["r.show()", "@r.grow()", "@r.grow().twice()"] {
            assert!(!refused(line), "`{line}` is refused");
        }
    }
}
