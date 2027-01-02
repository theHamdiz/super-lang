//! AST → bytecode compiler with destination-driven construction support.

const ARGS: &str = "arguments in one call";
const PARAMS: &str = "parameters and captured variables of one function";

/// An operand that the bytecode keeps in fewer bits than `usize`. `scopes.rs` reports the limits
/// that source text can reach; this keeps any other one from wrapping around.
fn narrow<T: TryFrom<usize>>(n: usize, what: &str) -> T {
    T::try_from(n).unwrap_or_else(|_| panic!("{n} {what} are more than the bytecode can hold"))
}

use crate::bytecode::{CTag, Chunk, DeclaredField, FunctionChunk, Op, TestChunk};
use crate::opt::{self, OptMeta};
use crate::places::Root;
use crate::value::Value;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use super_core::names::result_so_far;
use super_core::traits::same_core_trait;
use super_core::{Held, Interner, Num, Span, SymId, Test};
use super_frontend::ast::*;
pub use super_frontend::embed::resolve_embed_path;
use super_frontend::sema::{DeclKey, FunctionInfo, Part, TypeKind, TypedModule};
use super_frontend::walk::{Rewrite, walk_expr, walk_stmt};

pub struct Compiler<'a> {
    interner: &'a mut Interner,
    /// Used for C-ABI field ordering on named struct literals and call arity checks.
    typed: &'a TypedModule,
    strip_tests: bool,
    chunk: Chunk,
    locals: Vec<HashMap<SymId, u16>>,
    /// Local / param types for owner-aware UFCS (`c.db.insert` when `insert` is ambiguous).
    local_types: Vec<HashMap<SymId, super_core::TypeId>>,
    local_count: u16,
    /// Recycled virtual registers freed when a scope ends (liveness recycling).
    free_regs: Vec<u16>,
    /// Places of unknown type that a method of lists changes, which stores nothing there but what
    /// was tested before. By their spans, as in `expr_types`.
    tested_parts: HashSet<u64>,
    /// Arguments of such methods: the place, and how much deeper than it they are stored.
    goes_into: HashMap<u64, (Expr, usize)>,
    /// Number of [`Self::alloc_anon`] slots so far; names them apart.
    anon_count: u32,
    loop_depth: u16,
    /// The loops around the current statement, innermost last.
    break_stack: Vec<LoopFrame>,
    /// `scope` blocks open around the current statement.
    open_scopes: usize,
    /// Directory of the entry `.sr` file. `embed` also searches the package
    /// root and its `assets/` directory when a `Pod.toml` is above this path.
    base_dir: PathBuf,
    /// AST-level optimizer metadata (spans that need no bounds check, …).
    opt_meta: OptMeta,
    /// Next index into `opt_meta.escape_classes` for MakeMap/MakeStruct/MakeSum.
    escape_cursor: usize,
    /// True while compiling a function body that mentions request-enter/promote.
    /// Inside of what `#assert` prints when it fails.
    in_report: bool,
    in_request_escape_fn: bool,
    /// Module functions reachable from HTTP route lambdas (interprocedural escape).
    request_reachable_fns: HashSet<String>,
    /// True while compiling args of `App.get` / `post` / … so nested lambdas
    /// are tagged as request-scoped escape units.
    compiling_route_handler_arg: bool,
    /// Struct field defaults, so `Board{}` fills `title: str = "ops"`.
    field_defaults: HashMap<SymId, Vec<(SymId, Expr)>>,
    /// Declared struct return type of the function being compiled (`f() : User => .{…}`).
    ret_struct: Option<SymId>,
    /// Expected struct for the very next `compile_expr` (consumed on entry), so an inferred
    /// `.{…}` in return / typed-binding position is built as that struct, defaults included.
    infer_hint: Option<SymId>,
    /// The function of each declaration, for overloads the checker selected.
    decls: HashMap<DeclKey, usize>,
    /// Private methods, with the file that may call them.
    private_fns: HashMap<usize, u32>,
    /// Lambda bodies compiled out-of-line after the enclosing function so
    /// `[entry, next.entry)` ranges stay contiguous for the C23 emitter.
    pending_lambdas: Vec<PendingLambda>,
    /// The functions that test the arguments of others, which are values somewhere.
    guards: HashMap<u16, u16>,
    pending_guards: Vec<(u16, Vec<Option<Test>>, Span)>,
    /// See `own_len`.
    own_len: Option<u16>,
    own_len_pending: bool,
    /// `spawn` thunks — same out-of-line rule as lambdas. Inlining a Jump + body
    /// mid-function made `fn_range` / boxed C emit cut the parent at the thunk
    /// entry and emit `goto L_after` with no label (`await spawn` / `spawn`+`await`).
    pending_spawns: Vec<PendingSpawn>,
    /// Free functions with trait-constrained params — specialized per concrete arg types.
    trait_templates: HashMap<(SymId, Option<SymId>), Function>,
    /// `(name, concrete owner SymIds per arg)` → specialized function index.
    /// Struct/sum receivers share `CTag::Dyn`, so owners distinguish Dense vs Diag.
    trait_specs: HashMap<(SymId, Vec<Option<SymId>>), usize>,
    /// Trait specializations waiting for out-of-line body emission.
    pending_trait_specs: Vec<PendingTraitSpec>,
    /// Bindings and `state` of the module.
    module_values: HashSet<SymId>,
    /// Whether to write [`Op::Release`]. Only a program with values that have a `drop` method
    /// needs that; see [`Self::twice`].
    drops: bool,
    /// The variables of every open block of the function, in the order of their declaration.
    held: Vec<Vec<u16>>,
    /// The variables that there were before each open block, by name.
    outer_names: Vec<HashMap<SymId, u16>>,
    /// For every scope in `locals`: the slots of variables whose block has ended.
    left_names: Vec<HashMap<SymId, u16>>,
    /// `@` parameters. The caller gets them back.
    lent: Vec<u16>,
    /// The types that declare a trait of the language, `|A|B|`, by the method of the trait.
    /// Empty when no function would ask for it.
    own: HashMap<&'static str, String>,
    /// True inside `stdlib/core/own.sr`, where operators mean the plain ones.
    in_own: bool,
}

/// What [`Compiler::compile_live`] makes of a program.
pub(crate) struct LiveCode {
    pub chunk: Chunk,
    /// The signature of each function that has a name of its own. The rest are lambdas, bodies
    /// of `spawn` and copies made for a trait parameter.
    pub declared: HashMap<u16, String>,
    /// Bindings and `state`, in the order in which they are computed.
    pub inits: Vec<Init>,
    /// Functions for the default of a struct field.
    pub defaults: HashMap<(SymId, SymId), u16>,
    pub embeds: Vec<PathBuf>,
}

pub(crate) struct Init {
    pub name: SymId,
    pub state: bool,
    pub function: u16,
}

/// Name of the functions that compute module values. No source text can spell it.
pub(crate) const MODULE_LEVEL: &str = "<module>";

struct PendingTraitSpec {
    idx: usize,
    template: Function,
    owners: Vec<Option<SymId>>,
    tags: Vec<CTag>,
}

/// Pushed call arguments that `@` obliges the caller to store back.
#[derive(Default)]
struct MutArgs {
    /// Slots whose values are tested when they come back.
    tests: Vec<(u16, Test)>,
    /// `(caller_slot, param_index)` for `CallMut`.
    writebacks: Vec<(u16, u16)>,
    /// `(temp_slot, place)` still to be stored after the call.
    temps: Vec<(u16, Expr)>,
}

#[derive(Default)]
struct LoopFrame {
    /// First op of the loop. The operand stack is as high here as at the end of the body.
    start: u32,
    breaks: Vec<u32>,
    continues: Vec<u32>,
    pops_iter: bool,
    /// `scope` blocks open around the loop.
    scopes: usize,
    /// Position in [`Compiler::held`] of the variables of one round.
    level: usize,
    writeback: Option<Writeback>,
}

enum EachSource {
    /// The collection is on the stack.
    Items,
    /// Gives the next element, or `none` at the end. The slot holds what it is taken from.
    Steps(Expr, u16),
}

/// What an iteration may have changed.
#[derive(Clone)]
enum Writeback {
    /// `for @xs`: the iterated place, and the slot of the element.
    Element(Expr, u16),
    /// `for @(pos: Pos) in world`: the world, the slot of the entity, and the type and slot of
    /// each `@` component.
    Components(Expr, u16, Vec<(SymId, u16)>),
}

/// Slots that names had before inner bindings took them over.
#[must_use]
struct Shadowed {
    names: Vec<(SymId, Option<u16>)>,
    /// How many blocks were open.
    blocks: usize,
}

/// Deferred `|params| body` waiting for out-of-line emission.
struct PendingLambda {
    idx: u16,
    /// What the arguments have to be.
    tests: Vec<Option<Test>>,
    params: Vec<Param>,
    body: FnBody,
    captures: Vec<LambdaCapture>,
    /// True for HTTP route handlers (`App.get` / `#routes`) — escape tagging
    /// must match [`opt::collect_request_alloc_sites`] request-scoped units.
    request_scoped: bool,
}

/// Deferred `spawn` body; compiled with a snapshot of the parent's locals so
/// channels / bindings capture the same slots the fiber seeds at runtime.
struct PendingSpawn {
    idx: u16,
    body: Expr,
    locals: Vec<HashMap<SymId, u16>>,
    local_types: Vec<HashMap<SymId, super_core::TypeId>>,
    local_count: u16,
    /// The variables that the task gets a copy of.
    held: Vec<u16>,
}

/// Which functions of a chunk run without a call in it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Entries {
    /// None: the program starts at the top.
    Main,
    /// The host may call any of them.
    Any,
}

/// Report every call in `module`, its tests and laws included, that names no function, method or intrinsic, and every
/// `host.…` call `known_host` rejects.
pub fn check_calls(
    module: &Module,
    typed: &TypedModule,
    interner: &mut Interner,
    diagnostics: &mut super_core::Diagnostics,
    known_host: &dyn Fn(&str) -> bool,
    rules: &crate::services::Rules,
) {
    let mut module = module.clone();
    crate::law_exec::laws_as_functions(&mut module, interner);
    let chunk = Compiler::new(interner, typed, false).with_tests(&module);
    check_tasks(&chunk, typed, interner, diagnostics);
    crate::services::check(&chunk, typed, interner, rules, diagnostics);
    for (name, span) in chunk.unresolved {
        if let Some(problem) = typed.hidden.get(&name) {
            diagnostics.error_code_help(
                super_core::DiagnosticKind::Type,
                span,
                problem.code,
                problem.message.clone(),
                problem.help.clone(),
            );
            continue;
        }
        let name = interner.resolve(name);
        diagnostics.error_code_help(
            super_core::DiagnosticKind::Type,
            span,
            super_core::err::E0101,
            format!("no function or method named `{name}`"),
            "check the spelling and the number of arguments, or import the module that declares it",
        );
    }
    for (name, span, _) in chunk.host_calls {
        let name = interner.resolve(name);
        let bare = name.strip_prefix("host.").unwrap_or(name);
        if !is_host_intrinsic(crate::traits::bare_name(name)) && !known_host(bare) {
            diagnostics.error_code_help(
                super_core::DiagnosticKind::Type,
                span,
                super_core::err::E0101,
                format!("the host has no function `{bare}`"),
                "`super mcp` and docs/platform.md list the host functions",
            );
        }
    }
}

/// Report calls in tasks of functions that change a `state`. Every task works on its own copy of the
/// module's values, so nobody else would see the change.
fn check_tasks(
    chunk: &Chunk,
    typed: &TypedModule,
    interner: &Interner,
    diagnostics: &mut super_core::Diagnostics,
) {
    // Per function: what it calls, and the first `state` that it changes itself.
    let mut calls: Vec<Vec<(usize, usize)>> = vec![Vec::new(); chunk.functions.len()];
    let mut stores: Vec<Option<(SymId, usize)>> = vec![None; chunk.functions.len()];
    let mut tasks = Vec::new();
    // Where the code of each function and test begins.
    let functions = chunk.functions.iter().enumerate();
    let mut begins: Vec<(usize, Option<usize>)> = functions
        .map(|(f, function)| (function.entry as usize, Some(f)))
        .chain(chunk.tests.iter().map(|test| (test.entry as usize, None)))
        .collect();
    // The first op leads to the code of the module itself.
    if let Some(Op::Jump(module)) = chunk.ops.first() {
        begins.push((*module as usize, None));
    }
    begins.sort_by_key(|(entry, _)| *entry);
    for (pc, op) in chunk.ops.iter().enumerate() {
        let begun = begins.partition_point(|(entry, _)| *entry <= pc);
        let at = begun.checked_sub(1).and_then(|i| begins[i].1);
        let stored = match op {
            Op::StoreGlobal(name) => Some(*name),
            Op::PlaceSet(place, _) | Op::PlaceSetIt(place) => {
                match chunk.places[*place as usize].root {
                    Root::Global(name) => Some(name),
                    Root::Local(_) => None,
                }
            }
            Op::Spawn(task) => {
                tasks.push(usize::from(*task));
                None
            }
            _ => None,
        };
        let Some(at) = at else { continue };
        if let Some(name) = stored.filter(|name| typed.states.contains_key(name)) {
            stores[at].get_or_insert((name, pc));
        }
        // A function that is written here most likely runs here as well.
        if let Op::Call(f, _) | Op::CallMut(f, _, _) | Op::MakeClosure(f, _) = op {
            calls[at].push((usize::from(*f), pc));
        }
    }
    let changed_by = |first: usize| {
        let (mut seen, mut todo) = (HashSet::from([first]), vec![first]);
        while let Some(f) = todo.pop() {
            if let Some((name, _)) = stores[f] {
                return Some(name);
            }
            todo.extend(calls[f].iter().map(|(f, _)| *f).filter(|f| seen.insert(*f)));
        }
        None
    };
    for task in tasks {
        let own = stores[task].map(|(name, pc)| (name, pc, None));
        let called = calls[task].iter().filter_map(|(f, pc)| {
            let name = changed_by(*f)?;
            Some((name, *pc, Some(chunk.functions[*f].name)))
        });
        for (state, pc, function) in own.into_iter().chain(called) {
            let plain = |name| super_core::names::plain(interner.resolve(name));
            let state = plain(state);
            let why = match function.map(plain) {
                // A closure has no name of its own.
                Some(f) if f.starts_with(|c: char| c.is_alphabetic()) => {
                    format!(
                        "`{f}` changes the state `{state}`, but this task works on a copy of it"
                    )
                }
                _ => format!("a task cannot change the state `{state}`: it works on a copy"),
            };
            diagnostics.error_code_help(
                super_core::DiagnosticKind::Mutation,
                chunk.span_at(pc).unwrap_or_default(),
                super_core::err::E0302,
                why,
                "send the value through a channel, return it from the task, or use a `shared` cell",
            );
        }
    }
}

/// Host names the runtime implements itself, next to the registered ones.
fn is_host_intrinsic(name: &str) -> bool {
    matches!(
        name,
        "sys_arr_set" | "sys_arr_push" | "sys_arr_len" | "print" | "println"
    ) || crate::traits::is_intrinsic(name)
}

/// Does a file say `host.name(…)`? What the compiler made is in no file, and in what a macro made, `host`
/// covers as many bytes as the whole call: those of the code that it was made for.
fn is_written(host: Span, call: Span) -> bool {
    host.file_index() != Span::GENERATED_FILE && (host.lo, host.hi) != (call.lo, call.hi)
}

impl<'a> Compiler<'a> {
    pub fn new(interner: &'a mut Interner, typed: &'a TypedModule, strip_tests: bool) -> Self {
        Self::with_base(interner, typed, strip_tests, PathBuf::from("."))
    }

    pub fn with_base(
        interner: &'a mut Interner,
        typed: &'a TypedModule,
        strip_tests: bool,
        base_dir: impl Into<PathBuf>,
    ) -> Self {
        for s in [
            "main",
            "it",
            "index",
            "err",
            "apply",
            "__is_err",
            "print",
            "println",
            "assert_eq",
            "__slice",
        ] {
            interner.intern(s);
        }
        Self {
            interner,
            typed,
            strip_tests,
            chunk: Chunk::default(),
            locals: vec![HashMap::new()],
            local_types: vec![HashMap::new()],
            local_count: 0,
            free_regs: Vec::new(),
            anon_count: 0,
            loop_depth: 0,
            break_stack: Vec::new(),
            open_scopes: 0,
            base_dir: base_dir.into(),
            opt_meta: OptMeta::default(),
            escape_cursor: 0,
            in_report: false,
            in_request_escape_fn: false,
            request_reachable_fns: HashSet::new(),
            compiling_route_handler_arg: false,
            field_defaults: HashMap::new(),
            ret_struct: None,
            infer_hint: None,
            tested_parts: HashSet::new(),
            goes_into: HashMap::new(),
            decls: HashMap::new(),
            private_fns: HashMap::new(),
            pending_lambdas: Vec::new(),
            guards: HashMap::new(),
            pending_guards: Vec::new(),
            own_len: None,
            own_len_pending: false,
            pending_spawns: Vec::new(),
            trait_templates: HashMap::new(),
            trait_specs: HashMap::new(),
            pending_trait_specs: Vec::new(),
            module_values: HashSet::new(),
            drops: false,
            held: vec![Vec::new()],
            outer_names: Vec::new(),
            left_names: vec![HashMap::new()],
            lent: Vec::new(),
            own: HashMap::new(),
            in_own: false,
        }
    }

    /// Compile with `run`. When it turns out that the program makes values with a `drop` method,
    /// compile again with the ops that release variables where their block ends, and keep them
    /// for the variables that may hold such a value.
    fn twice<T>(
        mut self,
        run: impl Fn(&mut Self) -> T,
        chunk: impl Fn(&mut T) -> &mut Chunk,
        entries: Entries,
    ) -> T {
        let (base_dir, opt_meta) = (self.base_dir.clone(), self.opt_meta.clone());
        let mut out = run(&mut self);
        let Self {
            interner,
            typed,
            strip_tests,
            ..
        } = self;
        let made = |chunk: &Chunk, names: &Interner, plain: &HashSet<SymId>| {
            crate::drops::Marks::of(chunk, names, typed, entries, plain)
        };
        if made(chunk(&mut out), interner, &HashSet::new()).is_some() {
            let mut again = Self::with_base(interner, typed, strip_tests, base_dir);
            again = again.with_opt_meta(opt_meta);
            again.drops = true;
            let mut with_drops = run(&mut again);
            let (code, names) = (chunk(&mut with_drops), &*again.interner);
            let mut plain = HashSet::new();
            if entries == Entries::Main {
                let methods = crate::drops::methods(code, names, typed);
                plain = crate::plain_drops::settle(code, names, &methods);
            }
            match made(code, names, &plain) {
                Some(marks) => marks.apply(code),
                None => code.ops.iter_mut().for_each(|op| {
                    if matches!(op, Op::Release(_)) {
                        *op = Op::Nop;
                    }
                }),
            }
            out = with_drops;
        }
        opt::peephole(chunk(&mut out));
        out
    }

    // --- blocks and their variables --------------------------------------------------------------

    /// Begin the code of a function. `held` are its parameters without `@`.
    fn enter_frame(&mut self, held: Vec<u16>, lent: Vec<u16>) -> (Vec<Vec<u16>>, Vec<u16>) {
        let outer = std::mem::replace(&mut self.held, vec![held]);
        (outer, std::mem::replace(&mut self.lent, lent))
    }

    /// The same for a function whose parameters are the first slots, and are `mutable` or not.
    fn enter_function(&mut self, mutable: impl Iterator<Item = bool>) -> (Vec<Vec<u16>>, Vec<u16>) {
        let params = mutable.zip(0u16..);
        let (lent, held): (Vec<_>, Vec<_>) = params.partition(|(mutable, _)| *mutable);
        let slots = |of: Vec<(bool, u16)>| of.into_iter().map(|(_, slot)| slot).collect();
        self.enter_frame(slots(held), slots(lent))
    }

    fn leave_frame(&mut self, (held, lent): (Vec<Vec<u16>>, Vec<u16>)) {
        self.held = held;
        self.lent = lent;
    }

    fn open_block(&mut self) {
        self.held.push(Vec::new());
        self.outer_names
            .push(self.locals.last().cloned().unwrap_or_default());
    }

    /// The names that the innermost block declared mean something else after it, or nothing. A
    /// name that comes again gets its slot back.
    fn forget_names(&mut self) {
        let outer = self.outer_names.pop().unwrap_or_default();
        let (Some(names), Some(left)) = (self.locals.last_mut(), self.left_names.last_mut()) else {
            return;
        };
        names.retain(|name, slot| {
            let stays = outer.contains_key(name);
            if !stays {
                left.insert(*name, *slot);
                if let Some(types) = self.local_types.last_mut() {
                    types.remove(name);
                }
            }
            stays
        });
    }

    /// The end of the innermost block, whose value may be on the stack.
    fn close_block(&mut self) {
        let slots = self.held.pop().unwrap_or_default();
        self.release(&slots);
        self.forget_names();
    }

    /// `slot` belongs to a variable of the innermost block, unless one around it declared it.
    fn hold(&mut self, slot: u16) {
        if !self.lent.contains(&slot) && !self.held.iter().flatten().any(|s| *s == slot) {
            self.held.last_mut().expect("an open block").push(slot);
        }
    }

    /// The slot of the variable `name`, declared here if it is new.
    fn bind_local(&mut self, name: SymId) -> u16 {
        let slot = self.alloc_local(name);
        self.hold(slot);
        slot
    }

    /// The last variable goes first.
    fn release(&mut self, slots: &[u16]) {
        if self.drops {
            for slot in slots.iter().rev() {
                self.chunk.push(Op::Release(*slot));
                for _ in 0..crate::plain_drops::ROOM {
                    self.chunk.push(Op::Nop);
                }
            }
        }
    }

    /// Release the variables of the blocks from `level` on, which control is about to leave.
    fn release_from(&mut self, level: usize, end: usize) {
        for level in (level..end).rev() {
            let slots = self.held[level].clone();
            self.release(&slots);
        }
    }

    /// Before leaving the innermost `loops` loops early: store the elements that their bodies may
    /// have changed, and release what they hold. With `all`, the function ends.
    fn unwind(&mut self, loops: usize, all: bool) {
        if !self.drops {
            return self.write_back_elements(loops);
        }
        let mut end = self.held.len();
        let outermost = self.break_stack.len() - loops;
        for at in (outermost..self.break_stack.len()).rev() {
            let frame = &self.break_stack[at];
            let (level, pops_iter) = (frame.level, frame.pops_iter);
            let writeback = frame.writeback.clone();
            self.release_from(level + 1, end);
            self.write_back(writeback);
            self.release_from(level, level + 1);
            end = level;
            if pops_iter && (all || at > outermost) {
                self.chunk.push(Op::IterPop);
            }
        }
        if all {
            self.release_from(0, end);
        }
    }

    /// Leave the function with the value on the stack.
    fn push_return(&mut self) {
        self.unwind(self.break_stack.len(), true);
        self.chunk.push(Op::Return);
    }

    /// Leave the function with the message on the stack as its error. Native code returns at the
    /// `Fail`, so nothing comes between the two.
    fn push_fail(&mut self) {
        self.unwind(self.break_stack.len(), true);
        self.chunk.push(Op::Fail);
        self.chunk.push(Op::Return);
    }

    /// `drop(@self)` of a type that declares `Drop` runs once for every value.
    fn begin_drop(&mut self, f: &Function) {
        let of_trait = |owner| {
            let traits = self.typed.impls.get(&owner);
            traits.is_some_and(|t| {
                t.iter()
                    .any(|t| same_core_trait(self.interner.resolve(*t), "Drop"))
            })
        };
        if !self.drops
            || self.interner.resolve(f.name) != "drop"
            || f.params.len() != 1
            || !f.owner.is_some_and(of_trait)
        {
            return;
        }
        self.chunk.push(Op::BeginDrop);
        let first = self.chunk.push(Op::JumpIfTrue(0));
        let null = self.chunk.add_const(Value::Null);
        self.chunk.push(Op::LoadConst(null));
        self.push_return();
        let body = self.chunk.ops.len() as u32;
        self.chunk.patch_jump(first, body);
    }

    /// Note what later code needs to know about the module's items.
    fn collect_items(&mut self, module: &Module) {
        self.collect_own_traits();
        for item in &module.items {
            let s = match item {
                Item::Struct(s) => s,
                Item::Binding(b) => {
                    self.module_values.insert(b.name);
                    continue;
                }
                Item::State(s) => {
                    self.module_values.insert(s.name);
                    continue;
                }
                _ => continue,
            };
            let mut defaults = Vec::new();
            for field in &s.fields {
                let named = |ty: &TypeExpr| matches!(ty, TypeExpr::Named(name, _) if self.interner.resolve(*name) == "_");
                match &field.default {
                    Some(expr) => defaults.push((field.name, expr.clone())),
                    // One that a literal may leave out is `none` then.
                    None if matches!(field.ty, TypeExpr::Optional(..)) || named(&field.ty) => {
                        defaults.push((field.name, Expr::None(field.span)));
                    }
                    None => {}
                }
            }
            if !defaults.is_empty() {
                self.field_defaults.insert(s.name, defaults);
            }
        }
    }

    /// Attach optimizer metadata produced by [`opt::optimize_module`].
    pub fn with_opt_meta(mut self, meta: OptMeta) -> Self {
        self.opt_meta = meta;
        self.escape_cursor = 0;
        self
    }

    /// The op at `pc` stores into the list `list`, or lends it.
    fn note_open_store(&mut self, pc: u32, list: &Expr) {
        let list = match list {
            Expr::Unary {
                op: UnOp::MutRef,
                expr,
                ..
            } => expr.as_ref(),
            other => other,
        };
        let key = super_frontend::meta::span_key(list.span());
        let kind = |ty: &super_core::TypeId| self.typed.types.get_type(*ty);
        let known = match self.typed.expr_types.get(&key).map(kind) {
            Some(TypeKind::Array(item)) => {
                !matches!(kind(item), TypeKind::Infer) || self.typed.stand_ins.contains_key(item)
            }
            Some(TypeKind::Infer) | None => false,
            Some(_) => true,
        };
        if !known {
            self.chunk.open_stores.push(pc);
        }
    }

    /// The call that was just compiled got these arguments.
    fn note_lent(&mut self, args: &[&Expr]) {
        let pc = self.chunk.ops.len() as u32 - 1;
        let lent = |arg: &&&Expr| {
            matches!(
                arg,
                Expr::Unary {
                    op: UnOp::MutRef,
                    ..
                }
            )
        };
        for arg in args.iter().filter(lent) {
            self.note_open_store(pc, arg);
        }
    }

    /// Record the escape-analysis birth region for the Make* op at `pc`.
    /// Only consumes classifier output inside request-enter functions so the
    /// cursor stays aligned with [`opt::collect_request_alloc_sites`].
    fn tag_escape_birth(&mut self, pc: u32) {
        if !self.in_request_escape_fn {
            return;
        }
        if let Some(site) = self.opt_meta.escape_classes.get(self.escape_cursor) {
            let region = opt::escape_birth_region(site.class);
            self.chunk.escape_birth.push((pc, region));
            self.escape_cursor += 1;
        }
    }

    /// The functions and methods of the program, and a jump over them.
    fn compile_functions(&mut self, module: &Module) {
        for f in declared_functions(module) {
            self.predeclare_function(f);
        }
        let skip = self.chunk.push(Op::Jump(0));
        for f in declared_functions(module) {
            self.compile_function(f);
        }
        let after = self.chunk.ops.len() as u32;
        self.chunk.patch_jump(skip, after);
    }

    /// `module` with `|it| => it > 3` where only `it > 3` is written.
    fn with_functions<'m>(&mut self, module: &'m Module) -> Cow<'m, Module> {
        if self.typed.steps.is_empty() {
            return Cow::Borrowed(module);
        }
        let [it, any] = ["it", "_"].map(|name| self.interner.intern(name));
        let steps = &self.typed.steps;
        Cow::Owned(super_frontend::walk::write_out_steps(
            module, steps, it, any,
        ))
    }

    pub fn compile(mut self, module: &Module) -> Chunk {
        let module = &self.with_functions(module);
        self.twice(|c| c.whole_program(module), |chunk| chunk, Entries::Main)
    }

    fn whole_program(&mut self, module: &Module) -> Chunk {
        self.collect_items(module);
        self.request_reachable_fns = opt::request_reachable_fn_names(module, self.interner);
        self.compile_functions(module);

        // Emit top-level bindings and state
        for item in &module.items {
            match item {
                Item::Binding(b) => {
                    self.compile_binding_value(b);
                }
                Item::State(s) => self.compile_state(s),
                Item::Test(t) if !self.strip_tests => {
                    let _ = t;
                }
                _ => {}
            }
        }

        self.flush_top_level_lambdas();

        // Call main if present (embed mode uses `compile_embed` instead).
        let main = self.interner.intern("main");
        if self.chunk.functions.iter().any(|f| f.name == main) {
            let idx = self
                .chunk
                .functions
                .iter()
                .position(|f| f.name == main)
                .unwrap() as u16;
            self.chunk.push(Op::Call(idx, 0));
            // An error that nothing handled stops the program.
            let [is_err, text, stop] =
                ["__is_err", "__err_text", "__uncaught"].map(|name| self.interner.intern(name));
            self.chunk.push(Op::Dup);
            self.chunk.push(Op::CallHost(is_err, 1));
            let fine = self.chunk.push(Op::JumpIfFalse(0));
            self.chunk.push(Op::CallHost(text, 1));
            self.chunk.push(Op::CallHost(stop, 1));
            let end = self.chunk.ops.len() as u32;
            self.chunk.patch_jump(fine, end);
            let status = self.chunk.functions[usize::from(idx)].ret_tag == CTag::I64;
            if self.drops && !status {
                // Nobody uses the result. One that has a `drop` method does not outlive this.
                self.chunk.push(Op::Pop);
                let null = self.chunk.add_const(Value::Null);
                self.chunk.push(Op::LoadConst(null));
            }
        }
        self.chunk.push(Op::Halt);
        self.finish()
    }

    /// Compile a module for embedding: top-level bindings run, `main` is not auto-called.
    pub fn compile_embed(mut self, module: &Module) -> Chunk {
        let module = &self.with_functions(module);
        self.twice(|c| c.embedded(module), |chunk| chunk, Entries::Any)
    }

    fn embedded(&mut self, module: &Module) -> Chunk {
        self.collect_items(module);
        self.compile_functions(module);

        for item in &module.items {
            match item {
                Item::Binding(b) => {
                    self.compile_binding_value(b);
                }
                Item::State(s) => self.compile_state(s),
                _ => {}
            }
        }
        self.flush_top_level_lambdas();
        self.chunk.push(Op::Halt);
        self.finish()
    }

    /// Compile a program whose code can be replaced while it runs. Nothing runs from top to
    /// bottom here: each binding and `state` gets a function that computes its first value.
    /// `wanted` says for which struct fields the default is needed on its own.
    pub(crate) fn compile_live(
        mut self,
        module: &Module,
        wanted: &dyn Fn(SymId, SymId) -> bool,
    ) -> LiveCode {
        let module = &self.with_functions(module);
        let run = |c: &mut Self| c.replaceable(module, wanted);
        self.twice(run, |live| &mut live.chunk, Entries::Any)
    }

    fn replaceable(&mut self, module: &Module, wanted: &dyn Fn(SymId, SymId) -> bool) -> LiveCode {
        self.collect_items(module);
        self.request_reachable_fns = opt::request_reachable_fn_names(module, self.interner);
        self.compile_functions(module);
        let mut declared = HashMap::new();
        for f in declared_functions(module) {
            if let Some(slot) = self.function_chunk_slot(f) {
                declared.insert(slot as u16, signature(f, self.interner));
            }
        }
        let mut inits = Vec::new();
        for item in &module.items {
            let (name, state) = match item {
                Item::Binding(b) => (b.name, false),
                Item::State(s) => (s.name, true),
                _ => continue,
            };
            let function = self.compile_thunk(|c| match item {
                Item::Binding(b) => c.binding_value(b),
                Item::State(s) => {
                    c.compile_expecting(&s.value, c.struct_of_type(s.ty.as_ref()));
                }
                _ => {}
            });
            inits.push(Init {
                name,
                state,
                function,
            });
        }
        let mut defaults = HashMap::new();
        for (owner, fields) in self.field_defaults.clone() {
            for (field, value) in fields {
                if wanted(owner, field) {
                    let function = self.compile_thunk(|c| c.compile_expr(&value));
                    defaults.insert((owner, field), function);
                }
            }
        }
        for ((name, owners), idx) in &self.trait_specs {
            let template = self.trait_templates.get(&(*name, None));
            let own = |o: &Option<SymId>| o.map_or("_", |o| self.interner.resolve(o));
            let owners: Vec<&str> = owners.iter().map(own).collect();
            let of = template.map(|f| signature(f, self.interner));
            let text = format!("{} for {}", of.unwrap_or_default(), owners.join(", "));
            declared.insert(*idx as u16, text);
        }
        self.chunk.push(Op::Halt);
        // A lambda with a name is found by it, like a function.
        for item in &module.items {
            if let Item::Binding(b) = item
                && let Some(at) = (self.chunk.functions.iter())
                    .position(|f| f.name == b.name && f.owner.is_none())
            {
                let arity = self.chunk.functions[at].arity;
                let name = self.interner.resolve(b.name);
                declared
                    .entry(at as u16)
                    .or_insert_with(|| format!("{name} = |{arity}|"));
            }
        }
        let embeds = std::mem::take(&mut self.chunk.embeds);
        LiveCode {
            chunk: self.finish(),
            declared,
            inits,
            defaults,
            embeds,
        }
    }

    /// A function without parameters that computes one value of the module.
    fn compile_thunk(&mut self, value: impl FnOnce(&mut Self)) -> u16 {
        let idx = self.chunk.functions.len();
        let name = self.interner.intern(MODULE_LEVEL);
        let entry = self.chunk.ops.len() as u32;
        self.chunk
            .functions
            .push(FunctionChunk::untyped(name, None, 0, 0, entry));
        self.push_scope();
        self.local_count = 0;
        self.free_regs.clear();
        let outer = self.enter_frame(Vec::new(), Vec::new());
        value(self);
        self.push_return();
        self.leave_frame(outer);
        self.chunk.functions[idx].local_count = self.local_count;
        self.pop_scope();
        self.flush_pending_out_of_line();
        narrow(idx, "functions")
    }

    /// Compile a module so that single functions can be called by the verifier.
    /// `#law` / `#proof` items must already have been turned into ordinary
    /// functions; this is the only path on which their bodies become bytecode.
    pub(crate) fn compile_laws(self, module: &Module) -> Chunk {
        self.compile_embed(module)
    }

    /// Bindings whose value is a lambda are registered under the binding name
    /// so `#get` / direct calls resolve like ordinary functions.
    fn compile_binding_value(&mut self, b: &Binding) {
        self.binding_value(b);
        self.chunk.push(Op::StoreGlobal(b.name));
    }

    fn binding_value(&mut self, b: &Binding) {
        if let Expr::Lambda {
            params,
            body,
            captures,
            span,
            ..
        } = &b.value
        {
            let caps = if captures.is_empty() {
                self.discover_captures(params, body.as_ref(), *span)
            } else {
                captures.clone()
            };
            let idx = self.compile_lambda_fn(
                (Some(b.name), *span),
                params,
                body.as_ref(),
                &caps,
                self.compiling_route_handler_arg,
            );
            for cap in &caps {
                if let Some(slot) = self.find_local(cap.name) {
                    self.chunk.push(Op::LoadLocal(slot));
                } else {
                    self.chunk.push(Op::LoadGlobal(cap.name));
                }
            }
            if caps.is_empty() {
                self.chunk.push(Op::MakeFn(idx));
            } else {
                self.chunk
                    .push(Op::MakeClosure(idx, narrow(caps.len(), PARAMS)));
            }
            return;
        }
        self.compile_expr(&b.value);
    }

    fn predeclare_function(&mut self, f: &Function) {
        self.decls.insert(decl_key(f), self.chunk.functions.len());
        if f.private {
            let file = f.span.file_index();
            self.private_fns.insert(self.chunk.functions.len(), file);
        }
        let (param_tags, local_tags, ret_tag) = self.function_tags(f);
        self.chunk.functions.push(FunctionChunk {
            name: f.name,
            owner: f.owner,
            arity: narrow(f.params.len(), PARAMS),
            local_count: narrow(f.params.len(), PARAMS),
            entry: 0,
            param_names: f.params.iter().map(|p| p.name).collect(),
            mut_params: f.params.iter().map(|p| p.mutable).collect(),
            always_inline: function_always_inline(f),
            live_intervals: Vec::new(),
            param_tags,
            row_params: self.row_params(&f.params),
            local_tags,
            ret_tag,
            drops: false,
            captures: None,
        });
    }

    /// Resolve a free function or type method. Prefers `(owner, name)` when owner is known.
    fn is_module_name(&self, name: SymId) -> bool {
        // A local named `cmd` shadows `use std.cli.cmd`. The module binding stays
        // in the typed module, so the call `cmd.parse(argv)` must follow the local.
        if self.find_local(name).is_some() {
            return false;
        }
        self.typed.bindings.get(&name).is_some_and(|info| {
            matches!(self.typed.types.get_type(info.ty), TypeKind::Module { .. })
        })
    }

    fn find_fn_idx(&self, name: SymId, owner: Option<SymId>) -> Option<usize> {
        self.find_fn_idx_arity(name, owner, None, None)
    }

    /// C-ABI tag of a call-site argument (literals first, then sema `expr_types`).
    fn expr_c_tag(&self, expr: &Expr) -> CTag {
        match expr {
            Expr::Unary {
                op: UnOp::MutRef,
                expr: inner,
                ..
            } => self.expr_c_tag(inner),
            Expr::Float(..) => CTag::F64,
            Expr::Int(..) => CTag::I64,
            Expr::Bool(..) => CTag::Bool,
            Expr::String(..) | Expr::Text(..) => CTag::Str,
            _ => self
                .type_of_expr(expr)
                .map(|t| self.c_tag_of_type(t))
                .unwrap_or(CTag::Dyn),
        }
    }

    /// Rank a `FuncFamily` candidate against concrete argument tags.
    /// Exact tag match scores highest; `Dyn` is a soft match; incompatible → `None`.
    fn overload_score(&self, fi: usize, arg_tags: &[CTag]) -> Option<i32> {
        let f = &self.chunk.functions[fi];
        if f.arity as usize != arg_tags.len() {
            return None;
        }
        let mut score = 0i32;
        for (i, at) in arg_tags.iter().enumerate() {
            let pt = f.param_tags.get(i).copied().unwrap_or(CTag::Dyn);
            if pt == *at && pt != CTag::Dyn {
                score += 4;
            } else if pt == CTag::Dyn || *at == CTag::Dyn {
                score += 1;
            } else {
                let numeric = |t: CTag| matches!(t, CTag::I64 | CTag::F64);
                if numeric(pt) && numeric(*at) {
                    score += 2;
                } else {
                    return None;
                }
            }
        }
        Some(score)
    }

    /// Pick the highest-scoring overload; ties keep declaration order.
    fn pick_best_overload(&self, candidates: &[usize], arg_tags: &[CTag]) -> Option<usize> {
        if candidates.is_empty() {
            return None;
        }
        if arg_tags.is_empty() {
            return candidates.first().copied();
        }
        let mut best: Option<(i32, usize)> = None;
        for &fi in candidates {
            let Some(score) = self.overload_score(fi, arg_tags) else {
                continue;
            };
            match best {
                None => best = Some((score, fi)),
                Some((bs, _)) if score > bs => best = Some((score, fi)),
                _ => {}
            }
        }
        best.map(|(_, fi)| fi)
            .or_else(|| candidates.first().copied())
    }

    /// The function that the checker selected for `call` among several candidates, and whether
    /// the receiver is its first argument.
    fn chosen_overload(&self, call: &Expr) -> Option<(usize, bool)> {
        self.chosen_at(call.span())
    }

    /// [`Self::chosen_overload`] for an operator, which is a call as well.
    fn chosen_at(&self, span: Span) -> Option<(usize, bool)> {
        let key = super_frontend::meta::span_key(span);
        let callee = self.typed.callees.get(&key)?.as_ref()?;
        let idx = *self.decls.get(&callee.function)?;
        Some((idx, callee.method))
    }

    fn param_is_trait(&self, te: &TypeExpr) -> bool {
        match te {
            TypeExpr::Named(n, _) => self.typed.traits.contains_key(n),
            TypeExpr::Path(path, _) => path
                .last()
                .is_some_and(|n| self.typed.traits.contains_key(n)),
            _ => false,
        }
    }

    fn fn_has_trait_params(&self, f: &Function) -> bool {
        f.params.iter().any(|p| self.param_is_trait(&p.ty))
    }

    /// Specialize a trait-parameter template for concrete argument types at a call site.
    fn ensure_trait_specialization(&mut self, name: SymId, args: &[Expr]) -> Option<usize> {
        let template = self.trait_templates.get(&(name, None))?.clone();
        if !self.fn_has_trait_params(&template) {
            return None;
        }
        let tags: Vec<CTag> = args.iter().map(|e| self.expr_c_tag(e)).collect();
        if tags.len() != template.params.len() {
            return None;
        }
        let owners: Vec<Option<SymId>> = args.iter().map(|e| self.expr_struct_owner(e)).collect();
        let key = (name, owners.clone());
        if let Some(&idx) = self.trait_specs.get(&key) {
            return Some(idx);
        }
        let ready = owners
            .iter()
            .zip(template.params.iter())
            .all(|(o, p)| !self.param_is_trait(&p.ty) || o.is_some())
            && owners
                .iter()
                .zip(template.params.iter())
                .any(|(o, p)| self.param_is_trait(&p.ty) && o.is_some());
        if !ready {
            return None;
        }
        let idx = self.chunk.functions.len();
        self.chunk.functions.push(FunctionChunk {
            name: template.name,
            owner: template.owner,
            arity: narrow(template.params.len(), PARAMS),
            local_count: narrow(template.params.len(), PARAMS),
            entry: 0,
            param_names: template.params.iter().map(|p| p.name).collect(),
            mut_params: template.params.iter().map(|p| p.mutable).collect(),
            always_inline: function_always_inline(&template),
            live_intervals: Vec::new(),
            param_tags: tags.clone(),
            row_params: self.row_params(&template.params),
            local_tags: tags.clone(),
            ret_tag: template
                .ret
                .as_ref()
                .map(|te| self.type_expr_c_tag(te))
                .unwrap_or(CTag::Dyn),
            drops: false,
            captures: None,
        });
        self.trait_specs.insert(key, idx);
        self.pending_trait_specs.push(PendingTraitSpec {
            idx,
            template,
            owners,
            tags,
        });
        Some(idx)
    }

    fn flush_pending_trait_specs(&mut self) {
        while let Some(spec) = self.pending_trait_specs.pop() {
            let entry = self.chunk.ops.len() as u32;
            if let Some(fc) = self.chunk.functions.get_mut(spec.idx) {
                fc.entry = entry;
                fc.param_tags = spec.tags.clone();
                fc.local_tags = spec.tags.clone();
            }
            self.push_scope();
            self.local_count = 0;
            self.free_regs.clear();
            for (i, p) in spec.template.params.iter().enumerate() {
                let slot = self.local_count;
                self.local_count += 1;
                self.locals.last_mut().unwrap().insert(p.name, slot);
                // One that gets another value may hold another type then.
                if let Some(owner) = spec.owners.get(i).copied().flatten()
                    && !super_frontend::sema::may_replace(&spec.template.body, p.name)
                    && let Some(tid) = self
                        .typed
                        .structs
                        .get(&owner)
                        .or_else(|| self.typed.sums.get(&owner))
                {
                    self.set_local_type(p.name, *tid);
                    continue;
                }
                if let Some(tid) = self.resolve_param_type(&p.ty) {
                    self.set_local_type(p.name, tid);
                }
            }
            let saved_ret = self.ret_struct;
            self.ret_struct = self.struct_of_type(spec.template.ret.as_ref());
            let outer = self.enter_function(spec.template.params.iter().map(|p| p.mutable));
            match &spec.template.body {
                FnBody::Expr(e) => {
                    self.compile_expecting(e, self.ret_struct);
                    self.push_return();
                }
                FnBody::Block(b) => self.compile_block_as_return(b),
            }
            self.leave_frame(outer);
            self.ret_struct = saved_ret;
            if let Some(fc) = self.chunk.functions.get_mut(spec.idx) {
                fc.local_count = self.local_count.max(fc.local_count);
                let n = fc.local_count as usize;
                if fc.local_tags.len() < n {
                    fc.local_tags.resize(n, CTag::Dyn);
                }
            }
            self.pop_scope();
        }
    }

    /// Locate the predeclared chunk slot for `f` by name/owner/`param_tags`.
    /// Same-name overloads and `#symmetric` mirrors each own a distinct slot.
    fn function_chunk_slot(&mut self, f: &Function) -> Option<usize> {
        let declared = self.decls.get(&decl_key(f)).copied();
        if let Some(i) = declared.filter(|&i| {
            let slot = &self.chunk.functions[i];
            slot.name == f.name && slot.owner == f.owner
        }) {
            return Some(i);
        }
        let (tags, _, _) = self.function_tags(f);
        if let Some(i) = self
            .chunk
            .functions
            .iter()
            .position(|x| x.name == f.name && x.owner == f.owner && x.param_tags == tags)
        {
            return Some(i);
        }
        // Untyped / Dyn-tagged duplicates: first still-unpatched stub.
        self.chunk
            .functions
            .iter()
            .position(|x| x.name == f.name && x.owner == f.owner && x.entry == 0)
    }

    /// `ufcs_args` = call-site args excluding the UFCS receiver (`recv.m(a,b)` → 2).
    /// When set, ambiguous short names are narrowed by arity (`Store.has` vs `World.has`).
    /// `prefer_free` is for bare `reader(data)` calls that share a name with `ByteBuf.reader`.
    /// `arg_exprs` ranks same-arity `FuncFamily` / `#symmetric` mirrors by parameter tags.
    fn find_fn_idx_arity(
        &self,
        name: SymId,
        owner: Option<SymId>,
        ufcs_args: Option<usize>,
        arg_exprs: Option<&[Expr]>,
    ) -> Option<usize> {
        let arg_tags: Option<Vec<CTag>> =
            arg_exprs.map(|args| args.iter().map(|e| self.expr_c_tag(e)).collect());
        if let Some(o) = owner {
            let owned: Vec<usize> = self
                .chunk
                .functions
                .iter()
                .enumerate()
                .filter(|(_, f)| f.name == name && f.owner == Some(o))
                .map(|(i, _)| i)
                .collect();
            if let Some(tags) = arg_tags.as_deref() {
                if let Some(idx) = self.pick_best_overload(&owned, tags) {
                    return Some(idx);
                }
            } else {
                // Methods may be overloaded by the number of arguments.
                let fits = |i: &usize| {
                    ufcs_args.is_none_or(|n| self.chunk.functions[*i].arity as usize == n + 1)
                };
                let best = owned.iter().copied().find(fits);
                if let Some(idx) = best.or(owned.first().copied()) {
                    return Some(idx);
                }
            }
            // UFCS fallback: free `+name(@recv: T, …)` with matching arity.
            if let Some(n_args) = ufcs_args {
                let want_arity = n_args + 1;
                let free: Vec<usize> = self
                    .chunk
                    .functions
                    .iter()
                    .enumerate()
                    .filter(|(_, f)| {
                        f.name == name && f.owner.is_none() && f.arity as usize == want_arity
                    })
                    .map(|(i, _)| i)
                    .collect();
                if let Some(tags) = arg_tags.as_deref() {
                    return self.pick_best_overload(&free, tags);
                }
                if free.len() == 1 {
                    return Some(free[0]);
                }
            }
            return None;
        }
        // A method is never meant: that is called on a value, or through its type.
        let free: Vec<usize> = (self.chunk.functions.iter().enumerate())
            .filter(|(_, f)| f.name == name && f.owner.is_none())
            .map(|(i, _)| i)
            .collect();
        if free.len() <= 1 {
            return free.first().copied();
        }
        let fits = |i: &usize| {
            let arity = self.chunk.functions[*i].arity as usize;
            ufcs_args.is_none_or(|n| arity == n || arity == n + 1)
        };
        let mut fitting: Vec<usize> = free.iter().copied().filter(fits).collect();
        if fitting.is_empty() {
            fitting = free;
        }
        if fitting.len() > 1
            && let Some(tags) = arg_tags.as_deref()
            && let Some(idx) = self.pick_best_overload(&fitting, tags)
        {
            return Some(idx);
        }
        fitting.first().copied()
    }

    /// The function that `base.method(args…)` calls: the method of the receiver's type, or else a
    /// function whose first argument is the receiver. `names`: of the method, and of the function.
    ///
    /// Without a type nothing but the function is found. The caller has the running program test
    /// for the types that have such a method.
    fn resolve_ufcs(
        &self,
        base: &Expr,
        (method, free): (SymId, SymId),
        n_args: usize,
    ) -> Option<usize> {
        if self.promises(base, method) {
            return None;
        }
        let functions = || self.chunk.functions.iter().enumerate();
        let owner = self.receiver_owner(base);
        if owner.is_some() {
            let own = || functions().filter(|(_, f)| f.name == method && f.owner == owner);
            // Methods may be overloaded by the number of arguments.
            let fitting = own().find(|(_, f)| f.arity as usize == n_args + 1);
            if let Some((idx, _)) = fitting.or_else(|| own().next()) {
                return Some(idx);
            }
        }
        let free: Vec<usize> = functions()
            .filter(|(_, f)| f.name == free && f.owner.is_none() && f.arity as usize == n_args + 1)
            .map(|(i, _)| i)
            .collect();
        if owner.is_some() {
            return (free.len() == 1).then(|| free[0]);
        }
        let tag = self.receiver_tag(base);
        let first = |i: &usize| self.chunk.functions[*i].param_tags.first();
        let mut exact = free.iter().filter(|i| first(i) == Some(&tag));
        match (exact.next(), exact.next()) {
            (Some(only), None) if tag != CTag::Dyn => Some(*only),
            _ => free.first().copied(),
        }
    }

    fn receiver_tag(&self, base: &Expr) -> CTag {
        match base {
            Expr::String(..) | Expr::Text(..) => CTag::Str,
            Expr::Float(..) => CTag::F64,
            Expr::Int(..) => CTag::I64,
            Expr::Bool(..) => CTag::Bool,
            _ => {
                let ty = self.type_of_expr(base);
                ty.map_or(CTag::Dyn, |t| self.c_tag_of_type(t))
            }
        }
    }

    /// Does no function, method or trait of the program claim `base.method(…)`?
    fn means_builtin(&self, base: &Expr, names: (SymId, SymId), n_args: usize) -> bool {
        !self.promises(base, names.0) && self.resolve_ufcs(base, names, n_args).is_none()
    }

    fn method_has_self_receiver(&self, idx: usize) -> bool {
        self.chunk.functions[idx]
            .param_names
            .first()
            .is_some_and(|n| self.interner.resolve(*n) == "self")
    }

    fn lookup_qualified_fn(
        &self,
        owner: SymId,
        method: SymId,
    ) -> Option<&super_frontend::sema::FunctionInfo> {
        let want = format!(
            "{}.{}",
            self.interner.resolve(owner),
            self.interner.resolve(method)
        );
        self.typed.functions.iter().find_map(|(k, info)| {
            if self.interner.resolve(*k) == want {
                Some(info)
            } else {
                None
            }
        })
    }

    fn func_ret_type(
        &self,
        info: &super_frontend::sema::FunctionInfo,
    ) -> Option<super_core::TypeId> {
        match self.typed.types.get_type(info.ty) {
            TypeKind::Func { ret, .. } => Some(*ret),
            _ => None,
        }
    }

    fn is_number(&self, expr: &Expr) -> bool {
        use TypeKind::*;
        self.type_of_expr(expr).is_some_and(|ty| {
            matches!(
                self.typed.types.get_type(ty),
                I8 | I16 | I32 | I64 | I128 | U8 | U16 | U32 | U64 | F32 | F64
            )
        })
    }

    fn type_of_expr(&self, expr: &Expr) -> Option<super_core::TypeId> {
        let key = super_frontend::meta::span_key(expr.span());
        if let Some(tid) = self.typed.expr_types.get(&key) {
            return Some(*tid);
        }
        match expr {
            Expr::Ident(name, _) => {
                for scope in self.local_types.iter().rev() {
                    if let Some(tid) = scope.get(name) {
                        return Some(*tid);
                    }
                }
                if let Some(info) = self.typed.bindings.get(name) {
                    return Some(info.ty);
                }
                self.typed.structs.get(name).copied()
            }
            Expr::Field { base, field, .. } => {
                let bt = self.type_of_expr(base)?;
                match self.typed.types.get_type(bt) {
                    TypeKind::Struct { fields, .. } => {
                        fields.iter().find(|f| f.name == *field).map(|f| f.ty)
                    }
                    _ => None,
                }
            }
            Expr::Unary {
                op: UnOp::MutRef,
                expr: inner,
                ..
            } => self.type_of_expr(inner),
            // `Set.new()` / `a.add(3)` — recover return type when expr_types miss.
            Expr::Pipeline { base, method, .. } => {
                if let Expr::Ident(ns, _) = base.as_ref()
                    && self.names_type(*ns)
                {
                    if let Some(info) = self.lookup_qualified_fn(*ns, *method) {
                        return self.func_ret_type(info);
                    }
                    if self.interner.resolve(*method) == "new" {
                        return self.typed.structs.get(ns).copied();
                    }
                }
                let owner = self.expr_struct_owner(base)?;
                let info = self.lookup_qualified_fn(owner, *method)?;
                self.func_ret_type(info)
            }
            Expr::Call { callee, .. } => {
                if let Expr::Field { base, field, .. } = callee.as_ref()
                    && let Expr::Ident(ns, _) = base.as_ref()
                    && self.names_type(*ns)
                {
                    if let Some(info) = self.lookup_qualified_fn(*ns, *field) {
                        return self.func_ret_type(info);
                    }
                    if self.interner.resolve(*field) == "new" {
                        return self.typed.structs.get(ns).copied();
                    }
                }
                None
            }
            // `x = Type.parse(...) or err { … }` / `or fallback` — unwrap ?/! so
            // UFCS can resolve ambiguous same-arity methods via receiver owner.
            Expr::Or { left, right, .. } => {
                if let Some(rt) = self.type_of_expr(right) {
                    return Some(rt);
                }
                let lt = self.type_of_expr(left)?;
                Some(match self.typed.types.get_type(lt) {
                    TypeKind::Optional(inner) | TypeKind::Error(inner) => *inner,
                    _ => lt,
                })
            }
            Expr::OrErr { left, .. } => {
                let lt = self.type_of_expr(left)?;
                Some(match self.typed.types.get_type(lt) {
                    TypeKind::Optional(inner) | TypeKind::Error(inner) => *inner,
                    _ => lt,
                })
            }
            Expr::StructLit { name, .. } => name.and_then(|n| self.typed.structs.get(&n).copied()),
            _ => None,
        }
    }

    fn expr_struct_owner(&self, expr: &Expr) -> Option<SymId> {
        let tid = self.type_of_expr(expr)?;
        match self.typed.types.get_type(tid) {
            TypeKind::Struct { name, .. } | TypeKind::Sum { name, .. } => Some(*name),
            TypeKind::Named(name) => Some(*name),
            _ => None,
        }
    }

    /// The fields of named types that are declared with fewer than 64 bits.
    fn declared_fields(&self) -> Vec<DeclaredField> {
        let mut types: Vec<_> = self.typed.structs.iter().collect();
        types.sort_by_key(|(name, _)| self.interner.resolve(**name));
        let mut all = Vec::new();
        for (owner, ty) in types {
            let TypeKind::Struct { fields, .. } = self.typed.types.get_type(*ty) else {
                continue;
            };
            all.extend(fields.iter().map(|field| {
                let held = match self.typed.types.get_type(field.ty) {
                    TypeKind::Bool => Some(Held::Bool),
                    TypeKind::Str => Some(Held::Str),
                    TypeKind::F64 => Some(Held::Float),
                    TypeKind::I64 => Some(Held::Int),
                    kind => kind.narrow().map(Held::Num),
                };
                DeclaredField {
                    owner: *owner,
                    name: field.name,
                    held,
                    class: self.c_tag_of_type(field.ty),
                }
            }));
        }
        all
    }

    /// Map a sema type to the C value class the AOT emitter can unbox.
    fn c_tag_of_type(&self, tid: super_core::TypeId) -> CTag {
        match self.typed.types.get_type(tid) {
            TypeKind::I8
            | TypeKind::I16
            | TypeKind::I32
            | TypeKind::I64
            | TypeKind::I128
            | TypeKind::U8
            | TypeKind::U16
            | TypeKind::U32
            | TypeKind::U64 => CTag::I64,
            TypeKind::F64 | TypeKind::F32 => CTag::F64,
            TypeKind::Bool => CTag::Bool,
            TypeKind::Str => CTag::Str,
            TypeKind::Void => CTag::Unit,
            TypeKind::Array(elem) => match self.typed.types.get_type(*elem) {
                TypeKind::I64 | TypeKind::I128 | TypeKind::U64 => CTag::ArrI64,
                TypeKind::F64 => CTag::ArrF64,
                item => item.narrow().map_or(CTag::Dyn, CTag::ArrNum),
            },
            _ => CTag::Dyn,
        }
    }

    fn row_params(&self, params: &[Param]) -> Vec<u16> {
        let rows = params.iter().zip(0..).filter(|(p, _)| {
            matches!(&p.ty, TypeExpr::List(row, _)
                if matches!(self.type_expr_c_tag(row), CTag::ArrNum(_)))
        });
        rows.map(|(_, i)| i).collect()
    }

    /// Map an AST type annotation to a C-ABI tag (used for `FuncFamily` slot identity).
    fn type_expr_c_tag(&self, te: &TypeExpr) -> CTag {
        match te {
            TypeExpr::Named(name, _) => {
                let n = self.interner.resolve(*name);
                match n {
                    "i64" | "int" | "u8" | "u16" | "u32" | "u64" | "i8" | "i16" | "i32"
                    | "i128" => CTag::I64,
                    "f64" | "f32" | "float" => CTag::F64,
                    "bool" => CTag::Bool,
                    "str" | "string" => CTag::Str,
                    _ => self
                        .typed
                        .structs
                        .get(name)
                        .or_else(|| self.typed.sums.get(name))
                        .map(|tid| self.c_tag_of_type(*tid))
                        .unwrap_or(CTag::Dyn),
                }
            }
            TypeExpr::Member(..) => CTag::Dyn,
            TypeExpr::Path(path, _) => {
                let Some(name) = path.last() else {
                    return CTag::Dyn;
                };
                let n = self.interner.resolve(*name);
                match n {
                    "i64" | "int" | "u8" | "u16" | "u32" | "u64" | "i8" | "i16" | "i32"
                    | "i128" => CTag::I64,
                    "f64" | "f32" | "float" => CTag::F64,
                    "bool" => CTag::Bool,
                    "str" | "string" => CTag::Str,
                    _ => self
                        .typed
                        .structs
                        .get(name)
                        .or_else(|| self.typed.sums.get(name))
                        .map(|tid| self.c_tag_of_type(*tid))
                        .unwrap_or(CTag::Dyn),
                }
            }
            TypeExpr::List(item, _) => match (&**item, self.type_expr_c_tag(item)) {
                (TypeExpr::Named(name, _), CTag::I64 | CTag::F64)
                    if let Some(num) = Num::ALL
                        .into_iter()
                        .find(|num| num.name() == self.interner.resolve(*name)) =>
                {
                    CTag::ArrNum(num)
                }
                (TypeExpr::Named(..), CTag::I64) => CTag::ArrI64,
                (TypeExpr::Named(..), CTag::F64) => CTag::ArrF64,
                _ => CTag::Dyn,
            },
            // The value may be absent, or an error, which a plain number or list cannot say.
            TypeExpr::Optional(..)
            | TypeExpr::Error(..)
            | TypeExpr::Map(..)
            | TypeExpr::Chan(_, _)
            | TypeExpr::Type(_)
            | TypeExpr::Code(_, _)
            | TypeExpr::Apply { .. } => CTag::Dyn,
        }
    }

    /// The checker's record of the declaration `f`, and not of another overload.
    fn checked_info(&self, f: &Function) -> Option<&FunctionInfo> {
        let name = self.interner.resolve(f.name);
        let key = match f.owner {
            Some(owner) => format!("{}.{name}", self.interner.resolve(owner)),
            None => name.to_owned(),
        };
        let family = self.typed.families.get(&self.interner.lookup(&key)?)?;
        family.iter().find(|info| {
            let names = info.params.iter().map(|(name, ..)| *name);
            info.span == f.span && names.eq(f.params.iter().map(|p| p.name))
        })
    }

    /// Declared `(param_tags, local_tags, ret_tag)` for `f`.
    ///
    /// Tags come from the AST parameter annotations first so same-name
    /// `FuncFamily` overloads and `#symmetric` mirrors each get a distinct
    /// chunk slot. `TypedModule.functions` only keeps the primary overload.
    fn function_tags(&self, f: &Function) -> (Vec<CTag>, Vec<CTag>, CTag) {
        let mut param_tags: Vec<CTag> = f
            .params
            .iter()
            .map(|p| self.type_expr_c_tag(&p.ty))
            .collect();
        // What the checker knows about this very declaration fills the holes.
        let exact = self.checked_info(f);
        if let Some(info) = exact {
            for (tag, (_, ty, _)) in param_tags.iter_mut().zip(&info.params) {
                if *tag == CTag::Dyn {
                    *tag = self.c_tag_of_type(*ty);
                }
            }
        } else if let Some(family) = self.typed.families.get(&f.name) {
            let ast_key = param_tags.clone();
            if let Some(info) = family.iter().find(|info| {
                info.owner == f.owner
                    && info.params.len() == f.params.len()
                    && info.params.iter().enumerate().all(|(i, (_, tid, _))| {
                        let tag = self.c_tag_of_type(*tid);
                        ast_key.get(i) == Some(&CTag::Dyn) || ast_key.get(i) == Some(&tag)
                    })
            }) {
                for (i, (_, tid, _)) in info.params.iter().enumerate() {
                    if param_tags.get(i) == Some(&CTag::Dyn) {
                        param_tags[i] = self.c_tag_of_type(*tid);
                    }
                }
            }
        } else if param_tags.iter().all(|t| *t == CTag::Dyn)
            && let Some(info) = self
                .typed
                .functions
                .get(&f.name)
                .filter(|i| i.owner == f.owner)
                .or_else(|| f.owner.and_then(|o| self.lookup_qualified_fn(o, f.name)))
        {
            for (i, (_, tid, _)) in info.params.iter().enumerate() {
                if let Some(slot) = param_tags.get_mut(i) {
                    *slot = self.c_tag_of_type(*tid);
                }
            }
        }
        // Without a declared type the inferred one is only a guess (`_` counts as an integer).
        let declared = f.ret.as_ref().map(|te| self.type_expr_c_tag(te));
        let ret_tag = match declared {
            Some(CTag::Dyn) => {
                let same_params = |info: &&FunctionInfo| {
                    info.owner == f.owner
                        && info.params.len() == f.params.len()
                        && info.params.iter().enumerate().all(|(i, (_, tid, _))| {
                            Some(&self.c_tag_of_type(*tid)) == param_tags.get(i)
                        })
                };
                let family = self.typed.families.get(&f.name);
                let one = || {
                    let info = self.typed.functions.get(&f.name);
                    info.filter(|i| i.owner == f.owner)
                };
                exact
                    .or_else(|| family.and_then(|fam| fam.iter().find(same_params)))
                    .or_else(one)
                    .and_then(|i| self.func_ret_type(i))
                    .map_or(CTag::Dyn, |t| self.c_tag_of_type(t))
            }
            tag => tag.unwrap_or(CTag::Dyn),
        };
        let mut local_tags = param_tags.clone();
        local_tags.resize(f.params.len().max(local_tags.len()), CTag::Dyn);
        (param_tags, local_tags, ret_tag)
    }

    fn resolve_param_type(&self, te: &TypeExpr) -> Option<super_core::TypeId> {
        match te {
            TypeExpr::Named(name, _) => self
                .typed
                .structs
                .get(name)
                .copied()
                .or_else(|| self.typed.sums.get(name).copied()),
            TypeExpr::Path(path, _) => path.last().and_then(|n| self.typed.structs.get(n).copied()),
            _ => None,
        }
    }

    pub fn compile_tests(mut self, module: &Module) -> Chunk {
        let module = &self.with_functions(module);
        self.twice(|c| c.with_tests(module), |chunk| chunk, Entries::Main)
    }

    pub(crate) fn with_tests(&mut self, module: &Module) -> Chunk {
        self.collect_items(module);
        self.compile_functions(module);

        // Emit top-level bindings used by tests, then test bodies.
        for item in &module.items {
            match item {
                Item::Binding(b) => {
                    self.compile_expr(&b.value);
                    self.chunk.push(Op::StoreGlobal(b.name));
                }
                Item::State(s) => self.compile_state(s),
                _ => {}
            }
        }

        for item in &module.items {
            if let Item::Test(t) = item {
                let entry = self.chunk.ops.len() as u32;
                self.push_scope();
                self.local_count = 0;
                self.free_regs.clear();
                // Every test starts with fresh state.
                for item in &module.items {
                    if let Item::State(s) = item {
                        self.compile_state(s);
                    }
                }
                let outer = self.enter_frame(Vec::new(), Vec::new());
                self.open_block();
                for stmt in &t.body.stmts {
                    self.compile_stmt(stmt);
                }
                self.close_block();
                self.leave_frame(outer);
                self.pop_scope();
                // Jump over out-of-line lambda bodies so falling through a test
                // does not execute them; CallValue still targets their entries.
                let skip_lambdas = self.chunk.push(Op::Jump(0));
                self.flush_pending_lambdas();
                let after = self.chunk.ops.len() as u32;
                self.chunk.patch_jump(skip_lambdas, after);
                self.chunk.tests.push(TestChunk {
                    name: t.name,
                    entry,
                });
            }
        }
        self.flush_top_level_lambdas();
        self.chunk.push(Op::Halt);
        self.finish()
    }

    fn compile_state(&mut self, s: &super_frontend::ast::StateDef) {
        self.compile_expecting(&s.value, self.struct_of_type(s.ty.as_ref()));
        self.chunk.push(Op::StoreGlobal(s.name));
    }

    fn compile_function(&mut self, f: &Function) {
        let uses = f.attrs.iter().find_map(|attr| match attr.kind {
            MetaAttrKind::Uses(services) => Some(services),
            _ => None,
        });
        if self.fn_has_trait_params(f) && f.owner.is_none() {
            self.trait_templates.insert((f.name, f.owner), f.clone());
        }
        let entry = self.chunk.ops.len() as u32;
        let (param_tags, local_tags, ret_tag) = self.function_tags(f);
        let param_names: Vec<SymId> = f.params.iter().map(|p| p.name).collect();
        let slot = self.function_chunk_slot(f);
        if let Some(uses) = uses {
            let slot = slot.unwrap_or(self.chunk.functions.len());
            self.chunk.uses.push((narrow(slot, "functions"), uses));
        }
        if let Some(slot) = slot {
            let fc = &mut self.chunk.functions[slot];
            fc.entry = entry;
            fc.param_names = param_names;
            fc.mut_params = f.params.iter().map(|p| p.mutable).collect();
            fc.always_inline = function_always_inline(f);
            fc.param_tags = param_tags.clone();
            fc.ret_tag = ret_tag;
            if fc.local_tags.len() < param_tags.len() {
                fc.local_tags = local_tags.clone();
            }
        } else {
            self.chunk.functions.push(FunctionChunk {
                name: f.name,
                owner: f.owner,
                arity: narrow(f.params.len(), PARAMS),
                local_count: narrow(f.params.len(), PARAMS),
                entry,
                param_names,
                mut_params: f.params.iter().map(|p| p.mutable).collect(),
                always_inline: function_always_inline(f),
                live_intervals: Vec::new(),
                param_tags,
                row_params: self.row_params(&f.params),
                local_tags,
                ret_tag,
                drops: false,
                captures: None,
            });
        }
        self.push_scope();
        self.local_count = 0;
        self.free_regs.clear();
        for p in &f.params {
            let slot = self.local_count;
            self.local_count += 1;
            self.locals.last_mut().unwrap().insert(p.name, slot);
            if let Some(tid) = self.resolve_param_type(&p.ty) {
                self.set_local_type(p.name, tid);
            } else if self.interner.resolve(p.name) == "self"
                && let Some(owner) = f.owner
                && let Some(tid) = self
                    .typed
                    .structs
                    .get(&owner)
                    .or_else(|| self.typed.sums.get(&owner))
            {
                self.set_local_type(p.name, *tid);
            }
        }
        let saved_ret = self.ret_struct;
        self.ret_struct = self.struct_of_type(f.ret.as_ref());
        self.in_own = f
            .owner
            .is_some_and(|owner| self.interner.resolve(owner) == "__Own");
        let saved_escape = self.in_request_escape_fn;
        // Match opt::collect_request_alloc_sites: req-enter mention, route lambdas
        // (`PendingLambda::request_scoped`), and in-module callees reachable from routes.
        let fname = self.interner.resolve(f.name);
        self.in_request_escape_fn = self.request_reachable_fns.contains(fname)
            || match &f.body {
                FnBody::Block(b) => opt::block_mentions_req_enter(b, self.interner),
                FnBody::Expr(_) => false,
            };
        let outer = self.enter_function(f.params.iter().map(|p| p.mutable));
        self.begin_drop(f);
        match &f.body {
            FnBody::Expr(e) => {
                self.compile_expecting(e, self.ret_struct);
                self.push_return();
            }
            FnBody::Block(b) => {
                // Last expression/statement is the implicit return value (no `return` needed).
                self.compile_block_as_return(b);
            }
        }
        self.leave_frame(outer);
        self.in_request_escape_fn = saved_escape;
        self.ret_struct = saved_ret;
        self.in_own = false;
        // Record final local_count on the function chunk (param-tag slot, not first name).
        if let Some(slot) = self.function_chunk_slot(f) {
            let fc = &mut self.chunk.functions[slot];
            fc.local_count = self.local_count.max(fc.local_count);
            let n = fc.local_count as usize;
            if fc.local_tags.len() < n {
                fc.local_tags.resize(n, CTag::Dyn);
            }
        }
        self.pop_scope();
        // Emit any `|…|` / `spawn` bodies referenced inside this function after
        // its contiguous range (C23 `fn_range` assumes no interleaved entries).
        self.flush_pending_out_of_line();
    }

    /// Compile deferred lambda / spawn bodies out-of-line (may enqueue nested ones).
    fn flush_pending_lambdas(&mut self) {
        self.flush_pending_out_of_line();
    }

    /// Emit the bodies of lambdas in bindings and `state`, with a jump over them: the code
    /// around them runs from top to bottom.
    fn flush_top_level_lambdas(&mut self) {
        let skip = self.chunk.push(Op::Jump(0));
        self.flush_pending_lambdas();
        let after = self.chunk.ops.len() as u32;
        self.chunk.patch_jump(skip, after);
    }

    fn flush_pending_out_of_line(&mut self) {
        let saved_ret = self.ret_struct.take();
        loop {
            if let Some(pending) = self.pending_lambdas.pop() {
                self.emit_lambda_body(pending);
                continue;
            }
            if let Some(pending) = self.pending_spawns.pop() {
                self.emit_spawn_body(pending);
                continue;
            }
            if let Some(pending) = self.pending_guards.pop() {
                self.emit_guard(pending);
                continue;
            }
            if !self.pending_trait_specs.is_empty() {
                self.flush_pending_trait_specs();
                continue;
            }
            if std::mem::take(&mut self.own_len_pending) {
                self.emit_own_len();
                continue;
            }
            break;
        }
        self.ret_struct = saved_ret;
    }

    fn emit_lambda_body(&mut self, pending: PendingLambda) {
        let PendingLambda {
            idx,
            tests,
            params,
            body,
            captures,
            request_scoped,
        } = pending;
        let entry = self.chunk.ops.len() as u32;
        self.chunk.functions[idx as usize].entry = entry;
        self.push_scope();
        let saved_count = self.local_count;
        let saved_free = std::mem::take(&mut self.free_regs);
        let saved_escape = self.in_request_escape_fn;
        if request_scoped {
            self.in_request_escape_fn = true;
        }
        self.local_count = 0;
        for cap in &captures {
            let _ = self.alloc_local(cap.name);
        }
        for p in &params {
            let _ = self.alloc_local(p.name);
        }
        let mutable = captures.iter().map(|c| c.mutable);
        let outer = self.enter_function(mutable.chain(params.iter().map(|p| p.mutable)));
        for (at, test) in tests.into_iter().enumerate() {
            let Some(test) = test else { continue };
            self.test_handed_back(&[((captures.len() + at) as u16, test)]);
        }
        match &body {
            FnBody::Expr(e) => {
                self.compile_expr(e);
                self.push_return();
            }
            FnBody::Block(b) => self.compile_block_as_return(b),
        }
        self.leave_frame(outer);
        self.chunk.functions[idx as usize].local_count = self.local_count.max(1);
        self.pop_scope();
        self.free_regs = saved_free;
        self.local_count = saved_count;
        self.in_request_escape_fn = saved_escape;
        // Nested lambdas inside this body were queued during compile_expr —
        // keep them pending so the outer flush loop emits them next (still
        // after this body's contiguous range).
    }

    /// Compile `spawn` body into a zero-arity thunk; returns function index.
    ///
    /// The thunk is queued for out-of-line emission (like lambdas) so the parent
    /// function's `[entry, next.entry)` range stays contiguous for the C23 emitter.
    /// A snapshot of the parent locals map is restored when the body is emitted so
    /// captured bindings (channels, etc.) resolve to the same slots the fiber seeds.
    fn compile_spawn_thunk(&mut self, body: &Expr) -> u16 {
        let name = self
            .interner
            .intern(&format!("__spawn_{}", self.chunk.functions.len()));
        let idx = narrow(self.chunk.functions.len(), "functions");
        let parent_locals = self.local_count;
        self.chunk.functions.push(FunctionChunk {
            name,
            owner: None,
            arity: 0,
            local_count: parent_locals.max(8),
            entry: 0,
            param_names: vec![],
            mut_params: vec![],
            always_inline: false,
            live_intervals: Vec::new(),
            param_tags: vec![],
            row_params: vec![],
            local_tags: vec![],
            ret_tag: CTag::Dyn,
            drops: false,
            captures: self.drops.then(|| (0..parent_locals).collect()),
        });
        self.pending_spawns.push(PendingSpawn {
            idx,
            body: body.clone(),
            locals: self.locals.clone(),
            local_types: self.local_types.clone(),
            local_count: self.local_count,
            held: [&self.lent, &self.held.concat()]
                .into_iter()
                .flatten()
                .copied()
                .collect(),
        });
        idx
    }

    fn emit_spawn_body(&mut self, pending: PendingSpawn) {
        let PendingSpawn {
            idx,
            body,
            locals,
            local_types,
            local_count,
            held,
        } = pending;
        let entry = self.chunk.ops.len() as u32;
        self.chunk.functions[idx as usize].entry = entry;
        let left = vec![HashMap::new(); locals.len()];
        let saved_left = std::mem::replace(&mut self.left_names, left);
        let saved_locals = std::mem::replace(&mut self.locals, locals);
        let saved_types = std::mem::replace(&mut self.local_types, local_types);
        let saved_count = self.local_count;
        let saved_free = std::mem::take(&mut self.free_regs);
        self.local_count = local_count;
        let outer = self.enter_frame(held, Vec::new());
        match &body {
            Expr::Block(b) => self.compile_block_as_return(b),
            other => {
                self.compile_expr(other);
                self.push_return();
            }
        }
        self.leave_frame(outer);
        self.chunk.functions[idx as usize].local_count = self.local_count.max(local_count).max(1);
        self.locals = saved_locals;
        self.left_names = saved_left;
        self.local_types = saved_types;
        self.local_count = saved_count;
        self.free_regs = saved_free;
    }

    /// Compile a block so the last expression (or explicit `return`) becomes the return value.
    fn compile_block_as_return(&mut self, block: &Block) {
        self.open_block();
        match block.stmts.split_last() {
            None => {
                let c = self.chunk.add_const(Value::Null);
                self.chunk.push(Op::LoadConst(c));
                self.push_return();
            }
            Some((last, rest)) => {
                for stmt in rest {
                    self.compile_stmt(stmt);
                }
                self.compile_tail_stmt(last);
            }
        }
        // Every way out has released its variables.
        self.held.pop();
        self.forget_names();
    }

    /// `e` as a statement. The branches of an `if` leave nothing on the stack then: they need not
    /// agree on a kind of value, which would keep the JIT from compiling a loop around it.
    fn compile_unused(&mut self, e: &Expr) {
        match e {
            Expr::If {
                cond,
                then_block,
                else_block,
                ..
            } => {
                self.compile_expr(cond);
                let skip = self.chunk.push(Op::JumpIfFalse(0));
                self.compile_stmts(then_block);
                if let Some(other) = else_block {
                    let end = self.chunk.push(Op::Jump(0));
                    let here = self.chunk.ops.len() as u32;
                    self.chunk.patch_jump(skip, here);
                    self.compile_stmts(other);
                    let here = self.chunk.ops.len() as u32;
                    self.chunk.patch_jump(end, here);
                } else {
                    let here = self.chunk.ops.len() as u32;
                    self.chunk.patch_jump(skip, here);
                }
            }
            Expr::Block(block) => self.compile_stmts(block),
            _ => {
                self.compile_expr(e);
                self.chunk.push(Op::Pop);
            }
        }
    }

    fn compile_stmts(&mut self, block: &Block) {
        self.open_block();
        for stmt in &block.stmts {
            self.compile_stmt(stmt);
        }
        self.close_block();
    }

    /// Leave the block's last expression value on the stack (used by `if` / block exprs).
    /// Explicit `return` / `fail` still exit the enclosing function.
    fn compile_block_value(&mut self, block: &Block) {
        self.open_block();
        match block.stmts.split_last() {
            None => {
                let c = self.chunk.add_const(Value::Null);
                self.chunk.push(Op::LoadConst(c));
            }
            Some((last, rest)) => {
                for stmt in rest {
                    self.compile_stmt(stmt);
                }
                match last {
                    Stmt::Expr(e) => self.compile_expr(e),
                    // These leave the block, so it has no value.
                    Stmt::Return(..) | Stmt::Fail(..) | Stmt::Panic(..) => self.compile_stmt(last),
                    Stmt::When { .. } => self.compile_when_value(last),
                    other => {
                        self.compile_stmt(other);
                        let c = self.chunk.add_const(Value::Null);
                        self.chunk.push(Op::LoadConst(c));
                    }
                }
            }
        }
        self.close_block();
    }

    /// Tail position: leave a value on the stack and emit `Return` (or diverge via `fail`).
    fn compile_tail_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Expr(e) => {
                self.compile_expecting(e, self.ret_struct);
                self.push_return();
            }
            Stmt::Return(v, _) => {
                if let Some(e) = v {
                    self.compile_expecting(e, self.ret_struct);
                } else {
                    let c = self.chunk.add_const(Value::Null);
                    self.chunk.push(Op::LoadConst(c));
                }
                self.push_return();
            }
            Stmt::Fail(e, _) => {
                self.compile_message(e);
                self.push_fail();
            }
            Stmt::Panic(msg, _) => {
                self.compile_panic_msg(msg.as_ref());
                self.chunk.push(Op::Panic);
                // Never runs. It says that no variable is given up before the panic.
                self.release_from(0, self.held.len());
            }
            Stmt::Scope { body, .. } => {
                self.chunk.push(Op::ScopeEnter);
                self.open_block();
                match body.stmts.split_last() {
                    None => {
                        let c = self.chunk.add_const(Value::Null);
                        self.chunk.push(Op::LoadConst(c));
                    }
                    Some((last, rest)) => {
                        for s in rest {
                            self.compile_stmt(s);
                        }
                        match last {
                            Stmt::Expr(e) => self.compile_expr(e),
                            Stmt::Return(Some(e), _) => self.compile_expr(e),
                            Stmt::Return(None, _) => {
                                let c = self.chunk.add_const(Value::Null);
                                self.chunk.push(Op::LoadConst(c));
                            }
                            Stmt::When { .. } => self.compile_when_value(last),
                            other => {
                                self.compile_stmt(other);
                                let c = self.chunk.add_const(Value::Null);
                                self.chunk.push(Op::LoadConst(c));
                            }
                        }
                    }
                }
                self.chunk.push(Op::ScopeExit);
                self.close_block();
                self.push_return();
            }
            Stmt::When { .. } => {
                self.compile_when_value(stmt);
                self.push_return();
            }
            other => {
                self.compile_stmt(other);
                let c = self.chunk.add_const(Value::Null);
                self.chunk.push(Op::LoadConst(c));
                self.push_return();
            }
        }
    }

    /// `select { x = ch.recv() => … after 16.ms => … }`. `valued` leaves the arm's value on the
    /// stack.
    fn compile_select(&mut self, arms: &[WhenArm], valued: bool) {
        for arm in arms {
            match &arm.pattern {
                WhenPattern::After(d) => {
                    let c = self.chunk.add_const(Value::Int(1));
                    self.chunk.push(Op::LoadConst(c));
                    self.compile_expr(d);
                }
                WhenPattern::Expr(e) => {
                    let c = self.chunk.add_const(Value::Int(0));
                    self.chunk.push(Op::LoadConst(c));
                    self.compile_select_channel(e);
                }
                WhenPattern::Else => {
                    let c = self.chunk.add_const(Value::Int(2));
                    self.chunk.push(Op::LoadConst(c));
                    let n = self.chunk.add_const(Value::Null);
                    self.chunk.push(Op::LoadConst(n));
                }
                WhenPattern::VariantBind { .. } | WhenPattern::Tuple { .. } => {
                    // Subject-form only; multiplex ignores payload/tuple binds.
                    let c = self.chunk.add_const(Value::Int(2));
                    self.chunk.push(Op::LoadConst(c));
                    let n = self.chunk.add_const(Value::Null);
                    self.chunk.push(Op::LoadConst(n));
                }
            }
        }
        self.chunk
            .push(Op::SelectWhen(narrow(arms.len(), "arms in one `select`")));
        let idx_sym = self.interner.intern("__select_idx");
        let val_sym = self.interner.intern("__select_val");
        let idx_slot = self.alloc_local(idx_sym);
        let val_slot = self.alloc_local(val_sym);
        // SelectWhen leaves [index, value] array
        self.chunk.push(Op::Dup);
        let zero = self.chunk.add_const(Value::Int(0));
        self.chunk.push(Op::LoadConst(zero));
        self.chunk.push(Op::IndexGet);
        self.chunk.push(Op::StoreLocal(idx_slot));
        let one = self.chunk.add_const(Value::Int(1));
        self.chunk.push(Op::LoadConst(one));
        self.chunk.push(Op::IndexGet);
        self.chunk.push(Op::StoreLocal(val_slot));
        let mut end_jumps = Vec::new();
        for (i, arm) in arms.iter().enumerate() {
            self.chunk.push(Op::LoadLocal(idx_slot));
            let c = self.chunk.add_const(Value::Int(i as i64));
            self.chunk.push(Op::LoadConst(c));
            self.chunk.push(Op::Eq);
            let jf = self.chunk.push(Op::JumpIfFalse(0));
            let mut names = Vec::new();
            if let WhenPattern::Expr(source) = &arm.pattern {
                let message = match source {
                    Expr::Assign { value, .. } => value.span(),
                    _ => source.span(),
                };
                let key = super_frontend::meta::span_key(message);
                if let Some(Some(test)) = self.typed.results.get(&key) {
                    self.chunk.push(Op::LoadLocal(val_slot));
                    self.emit_test(*test);
                    self.chunk.push(Op::StoreLocal(val_slot));
                }
                names.push(self.interner.intern("it"));
                if let Expr::Assign { target, .. } = source
                    && let Expr::Ident(name, _) = target.as_ref()
                {
                    names.push(*name);
                }
            }
            let bound = self.shadow(names.iter().copied());
            self.open_block();
            for name in names {
                self.chunk.push(Op::LoadLocal(val_slot));
                let slot = self.bind_local(name);
                self.chunk.push(Op::StoreLocal(slot));
            }
            self.compile_expr(&arm.body);
            self.unshadow(bound);
            if !valued {
                self.chunk.push(Op::Pop);
            }
            self.close_block();
            end_jumps.push(self.chunk.push(Op::Jump(0)));
            let next = self.chunk.ops.len() as u32;
            self.chunk.patch_jump(jf, next);
        }
        if valued {
            // One arm always runs; this only keeps the stack even.
            let none = self.chunk.add_const(Value::Null);
            self.chunk.push(Op::LoadConst(none));
        }
        let end = self.chunk.ops.len() as u32;
        for j in end_jumps {
            self.chunk.patch_jump(j, end);
        }
    }

    /// A `when` or `select` that leaves the matched arm's value on the stack.
    fn compile_when_value(&mut self, stmt: &Stmt) {
        let Stmt::When { subjects, arms, .. } = stmt else {
            let c = self.chunk.add_const(Value::Null);
            self.chunk.push(Op::LoadConst(c));
            return;
        };
        if subjects.is_empty() {
            self.compile_select(arms, true);
            return;
        }
        if subjects.len() >= 2 {
            self.compile_multi_when_value(subjects, arms);
            return;
        }
        let subj = &subjects[0];
        self.compile_expr(subj);
        let it = self.interner.intern("it");
        let outer = self.shadow([it]);
        self.open_block();
        let slot = self.bind_local(it);
        self.chunk.push(Op::Dup);
        self.chunk.push(Op::StoreLocal(slot));
        let mut end_jumps = Vec::new();
        for arm in arms {
            match &arm.pattern {
                WhenPattern::Else => {
                    self.compile_expr(&arm.body);
                    // Leave value; fall through to end after popping subject below.
                    end_jumps.push(self.chunk.push(Op::Jump(0)));
                }
                WhenPattern::Expr(cond) => {
                    if let Some(tag) = self.variant_tag_of(cond) {
                        self.chunk.push(Op::Dup);
                        self.chunk.push(Op::IsVariant(tag));
                    } else if let Some(types) = self.type_pattern(cond) {
                        self.chunk.push(Op::Dup);
                        self.emit_is_type(&types);
                    } else if self.pattern_is_value_match(cond) {
                        self.chunk.push(Op::Dup);
                        self.compile_expr(cond);
                        self.emit_equal(cond);
                    } else {
                        self.compile_expr(cond);
                    }
                    let jf = self.chunk.push(Op::JumpIfFalse(0));
                    self.compile_expr(&arm.body);
                    end_jumps.push(self.chunk.push(Op::Jump(0)));
                    let next = self.chunk.ops.len() as u32;
                    self.chunk.patch_jump(jf, next);
                }
                WhenPattern::VariantBind {
                    sum,
                    variant,
                    fields,
                    ..
                } => {
                    let tag = self
                        .typed
                        .sums
                        .get(sum)
                        .and_then(|tid| match self.typed.types.get_type(*tid) {
                            TypeKind::Sum { variants, .. } => {
                                variants.iter().find(|v| v.name == *variant).map(|v| v.tag)
                            }
                            _ => None,
                        })
                        .unwrap_or(0);
                    self.chunk.push(Op::Dup);
                    self.chunk.push(Op::IsVariant(tag));
                    let jf = self.chunk.push(Op::JumpIfFalse(0));
                    let bound = self.shadow(fields.iter().map(|(_, local)| *local));
                    self.open_block();
                    for (payload, local) in fields {
                        self.chunk.push(Op::Dup);
                        self.chunk.push(Op::GetField(*payload));
                        let slot = self.bind_local(*local);
                        self.chunk.push(Op::StoreLocal(slot));
                    }
                    self.compile_expr(&arm.body);
                    self.close_block();
                    self.unshadow(bound);
                    end_jumps.push(self.chunk.push(Op::Jump(0)));
                    let next = self.chunk.ops.len() as u32;
                    self.chunk.patch_jump(jf, next);
                }
                WhenPattern::After(_) => {}
                WhenPattern::Tuple { .. } => {}
            }
        }
        // No arm matched: null
        let c = self.chunk.add_const(Value::Null);
        self.chunk.push(Op::LoadConst(c));
        let end = self.chunk.ops.len() as u32;
        for j in end_jumps {
            self.chunk.patch_jump(j, end);
        }
        // Stack: [subject, arm_value] → keep arm_value only.
        let tmp = self.interner.intern("__when_val");
        let tmp_slot = self.alloc_local(tmp);
        self.chunk.push(Op::StoreLocal(tmp_slot));
        self.chunk.push(Op::Pop); // subject
        self.chunk.push(Op::LoadLocal(tmp_slot));
        self.close_block();
        self.unshadow(outer);
    }

    /// Multi-subject `when (a, b, …)` value form — linear arm matching for now;
    /// Mode 2 packed tag switch is emitted when all subjects are sums.
    fn compile_multi_when_value(&mut self, subjects: &[Expr], arms: &[WhenArm]) {
        let mut subj_slots = Vec::with_capacity(subjects.len());
        self.open_block();
        for (i, subj) in subjects.iter().enumerate() {
            self.compile_expr(subj);
            let name = self.interner.intern(&format!("__when_s{i}"));
            let slot = self.bind_local(name);
            self.chunk.push(Op::StoreLocal(slot));
            subj_slots.push(slot);
        }
        let mut end_jumps = Vec::new();
        for arm in arms {
            match &arm.pattern {
                WhenPattern::Else => {
                    self.compile_expr(&arm.body);
                    end_jumps.push(self.chunk.push(Op::Jump(0)));
                }
                WhenPattern::Tuple { elems, .. } => {
                    let mut fail_jumps = Vec::new();
                    let bound = elems.iter().flat_map(|elem| match elem {
                        WhenPattern::VariantBind { fields, .. } => fields.as_slice(),
                        _ => &[],
                    });
                    let bound: Vec<_> = bound.map(|(_, local)| *local).collect();
                    let bound = self.shadow(bound);
                    for (i, elem) in elems.iter().enumerate() {
                        let Some(&slot) = subj_slots.get(i) else {
                            break;
                        };
                        match elem {
                            WhenPattern::Expr(cond) => {
                                if let Expr::Ident(n, _) = cond
                                    && self.interner.resolve(*n) == "_"
                                {
                                    // Wildcard — always matches.
                                } else if let Some(tag) = self.variant_tag_of(cond) {
                                    self.chunk.push(Op::LoadLocal(slot));
                                    self.chunk.push(Op::IsVariant(tag));
                                    fail_jumps.push(self.chunk.push(Op::JumpIfFalse(0)));
                                } else if let Some(types) = self.type_pattern(cond) {
                                    self.chunk.push(Op::LoadLocal(slot));
                                    self.emit_is_type(&types);
                                    fail_jumps.push(self.chunk.push(Op::JumpIfFalse(0)));
                                } else if self.pattern_is_value_match(cond) {
                                    self.chunk.push(Op::LoadLocal(slot));
                                    self.compile_expr(cond);
                                    self.emit_equal(cond);
                                    fail_jumps.push(self.chunk.push(Op::JumpIfFalse(0)));
                                } else {
                                    self.compile_expr(cond);
                                    fail_jumps.push(self.chunk.push(Op::JumpIfFalse(0)));
                                }
                            }
                            WhenPattern::VariantBind {
                                sum,
                                variant,
                                fields,
                                ..
                            } => {
                                let tag = self
                                    .typed
                                    .sums
                                    .get(sum)
                                    .and_then(|tid| match self.typed.types.get_type(*tid) {
                                        TypeKind::Sum { variants, .. } => variants
                                            .iter()
                                            .find(|v| v.name == *variant)
                                            .map(|v| v.tag),
                                        _ => None,
                                    })
                                    .unwrap_or(0);
                                self.chunk.push(Op::LoadLocal(slot));
                                self.chunk.push(Op::IsVariant(tag));
                                fail_jumps.push(self.chunk.push(Op::JumpIfFalse(0)));
                                for (payload, local) in fields {
                                    self.chunk.push(Op::LoadLocal(slot));
                                    self.chunk.push(Op::GetField(*payload));
                                    let lslot = self.bind_local(*local);
                                    self.chunk.push(Op::StoreLocal(lslot));
                                }
                            }
                            _ => {}
                        }
                    }
                    self.compile_expr(&arm.body);
                    self.unshadow(bound);
                    end_jumps.push(self.chunk.push(Op::Jump(0)));
                    let next = self.chunk.ops.len() as u32;
                    for jf in fail_jumps {
                        self.chunk.patch_jump(jf, next);
                    }
                }
                _ => {}
            }
        }
        let c = self.chunk.add_const(Value::Null);
        self.chunk.push(Op::LoadConst(c));
        let end = self.chunk.ops.len() as u32;
        for j in end_jumps {
            self.chunk.patch_jump(j, end);
        }
        self.close_block();
    }

    fn compile_stmt(&mut self, stmt: &Stmt) {
        let span = match stmt {
            Stmt::Binding(b) => b.span,
            Stmt::Expr(e) => e.span(),
            Stmt::Destructure { span, .. }
            | Stmt::Return(_, span)
            | Stmt::Ensure { span, .. }
            | Stmt::Each { span, .. }
            | Stmt::MultiAssign { span, .. }
            | Stmt::Fail(_, span)
            | Stmt::Claim { span, .. }
            | Stmt::Panic(_, span) => *span,
            _ => self.chunk.cur_span,
        };
        let outer = std::mem::replace(&mut self.chunk.cur_span, span);
        self.compile_stmt_ops(stmt);
        self.chunk.cur_span = outer;
    }

    /// Does `block` say why an `#assert` failed? It begins with `print("assertion failed …")`.
    fn is_assert_report(&self, block: &Block) -> bool {
        let Some(Stmt::Expr(Expr::Call { callee, args, .. })) = block.stmts.first() else {
            return false;
        };
        let print = matches!(callee.as_ref(), Expr::Ident(name, _) if self.interner.resolve(*name) == "print");
        let report = |text: &str| {
            text.starts_with("assertion failed at ")
                || text.starts_with("assertion failed: expected error at ")
        };
        print
            && matches!(args.first(), Some(Expr::String(text, _)) if report(self.interner.resolve(*text)))
    }

    fn compile_stmt_ops(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Binding(b) => {
                self.compile_expecting(&b.value, self.struct_of_type(b.ty.as_ref()));
                self.seed_binding_type(b);
                let slot = self.alloc_local(b.name);
                self.chunk.push(Op::StoreLocal(slot));
                if self.interner.resolve(b.name) == "_" {
                    self.release(&[slot]);
                } else {
                    self.hold(slot);
                }
            }
            Stmt::Destructure { fields, value, .. } => {
                self.compile_expr(value);
                for (src, local) in fields {
                    self.chunk.push(Op::Dup);
                    self.chunk.push(Op::GetField(*src));
                    let slot = self.bind_local(*local);
                    self.chunk.push(Op::StoreLocal(slot));
                }
                self.chunk.push(Op::Pop);
            }
            Stmt::Expr(e) => self.compile_unused(e),
            Stmt::Return(v, _) => {
                if let Some(e) = v {
                    self.compile_expecting(e, self.ret_struct);
                } else {
                    let c = self.chunk.add_const(Value::Null);
                    self.chunk.push(Op::LoadConst(c));
                }
                self.push_return();
            }
            Stmt::Ensure {
                cond, else_block, ..
            } => {
                self.compile_expr(cond);
                let jf = self.chunk.push(Op::JumpIfFalse(0));
                let jend = self.chunk.push(Op::Jump(0));
                let else_pc = self.chunk.ops.len() as u32;
                self.chunk.patch_jump(jf, else_pc);
                self.open_block();
                let is_report = self.is_assert_report(else_block);
                let outer = std::mem::replace(&mut self.in_report, is_report);
                for s in &else_block.stmts {
                    self.compile_stmt(s);
                }
                self.in_report = outer;
                self.close_block();
                let end = self.chunk.ops.len() as u32;
                self.chunk.patch_jump(jend, end);
            }
            Stmt::While { cond, body, .. } => {
                let start = self.chunk.ops.len() as u32;
                self.compile_expr(cond);
                let exit = self.chunk.push(Op::JumpIfFalse(0));
                self.compile_loop_body(start, body);
                let end = self.chunk.ops.len() as u32;
                self.chunk.patch_jump(exit, end);
            }
            Stmt::Loop { body, .. } => {
                let start = self.chunk.ops.len() as u32;
                self.compile_loop_body(start, body);
            }
            Stmt::Break(_) => {
                if self.break_stack.is_empty() {
                    self.chunk.push(Op::Halt);
                    return;
                }
                self.leave_loop_body();
                self.unwind(1, false);
                if self.break_stack.last().is_some_and(|f| f.pops_iter) {
                    self.chunk.push(Op::IterPop);
                }
                let jump = self.chunk.push(Op::Jump(0));
                if let Some(frame) = self.break_stack.last_mut() {
                    frame.breaks.push(jump);
                }
            }
            Stmt::Continue(_) => {
                if self.break_stack.is_empty() {
                    self.chunk.push(Op::Halt);
                    return;
                }
                self.leave_loop_body();
                let level = self.break_stack.last().map_or(0, |f| f.level);
                self.release_from(level + 1, self.held.len());
                let jump = self.chunk.push(Op::Jump(0));
                if let Some(frame) = self.break_stack.last_mut() {
                    frame.continues.push(jump);
                }
            }
            Stmt::MultiAssign {
                targets, values, ..
            } => {
                // Fast path: `a, b = 0.0, 0.0` / `x, y = 1, 2` — emit direct
                // LoadConst→StoreLocal so C-AOT float/int slot seeding still fires
                // (temps would hide the const from peeps).
                let all_ident_targets = targets.iter().all(|t| matches!(t, Expr::Ident(_, _)));
                let all_lit_values = values
                    .iter()
                    .all(|v| matches!(v, Expr::Int(_, _) | Expr::Float(_, _) | Expr::Bool(_, _)));
                if all_ident_targets && all_lit_values && targets.len() == values.len() {
                    for (t, v) in targets.iter().zip(values.iter()) {
                        let Expr::Ident(name, _) = t else {
                            unreachable!()
                        };
                        let dst = self
                            .find_local(*name)
                            .unwrap_or_else(|| self.alloc_local(*name));
                        self.hold(dst);
                        self.compile_expr(v);
                        self.chunk.push(Op::StoreLocal(dst));
                    }
                } else {
                    // Evaluate all RHS into temps, then store L→R into targets. The temp of a name
                    // that is new here (`a, b = f(), 1`) becomes its variable, so that a value which
                    // has a `drop` keeps a single holder.
                    let nothing = self.interner.intern("_");
                    let mut new: Vec<Option<SymId>> = Vec::with_capacity(targets.len());
                    for t in targets {
                        new.push(match t {
                            Expr::Ident(name, _)
                                if self.find_local(*name).is_none()
                                    && (*name == nothing || !new.contains(&Some(*name))) =>
                            {
                                Some(*name)
                            }
                            _ => None,
                        });
                    }
                    let mut temps = Vec::with_capacity(values.len());
                    for (i, v) in values.iter().enumerate() {
                        self.compile_expr(v);
                        let slot = self.alloc_anon();
                        self.chunk.push(Op::StoreLocal(slot));
                        if new.get(i).is_some_and(|n| n.is_some_and(|n| n != nothing)) {
                            self.hold(slot);
                        }
                        temps.push(slot);
                    }
                    for ((t, new), slot) in targets.iter().zip(new).zip(temps) {
                        if new == Some(nothing) {
                            self.release(&[slot]);
                            continue;
                        }
                        if let Some(name) = new {
                            let scope = self.locals.last_mut().expect("an open block");
                            scope.retain(|_, held| *held != slot);
                            scope.insert(name, slot);
                            continue;
                        }
                        self.chunk.push(Op::LoadLocal(slot));
                        self.compile_assign_from_tos(t);
                    }
                }
            }
            Stmt::Guarded { stmt, cond, .. } => {
                self.compile_expr(cond);
                let skip = self.chunk.push(Op::JumpIfFalse(0));
                self.compile_stmt(stmt);
                let end = self.chunk.ops.len() as u32;
                self.chunk.patch_jump(skip, end);
            }
            Stmt::Each {
                iter,
                body,
                mutable,
                parallel,
                bindings,
                ..
            } => {
                let mut place;
                let iter = if *mutable || bindings.iter().any(|b| b.component && b.mutable) {
                    // Written back after every iteration.
                    place = self.settle_place(iter, true);
                    self.fix_root(&mut place, bindings);
                    &place
                } else {
                    iter
                };
                if bindings.iter().any(|b| b.component) {
                    self.compile_component_loop(iter, bindings, body);
                    return;
                }
                let source = self.compile_source(iter);
                let items = matches!(source, EachSource::Items);
                if *mutable && items && self.is_open(iter) {
                    // Only the elements of a list can be changed in place.
                    let [shape, name] = ["[*", "[_]"].map(|text| self.interner.intern(text));
                    self.emit_test(Test::Shape { shape, name });
                }
                let begin = (*parallel && items).then(|| self.chunk.push(Op::ParEachBegin(0)));
                let place = mutable.then(|| iter.clone());
                let key = super_frontend::meta::span_key(iter.span());
                let test = self.typed.messages.get(&key).copied().flatten();
                self.compile_each(source, bindings, place, |c, message| {
                    if let Some(test) = test {
                        c.chunk.push(Op::LoadLocal(message));
                        c.emit_test(test);
                        c.chunk.push(Op::StoreLocal(message));
                    }
                    for s in &body.stmts {
                        c.compile_stmt(s);
                    }
                });
                if let Some(begin) = begin {
                    let end = self.chunk.ops.len() as u32;
                    self.chunk.patch_jump(begin, end);
                }
            }
            Stmt::When { subjects, arms, .. } => {
                if subjects.len() >= 2 {
                    self.compile_multi_when_value(subjects, arms);
                    self.chunk.push(Op::Pop);
                } else if let Some(subj) = subjects.first() {
                    self.compile_expr(subj);
                    let it = self.interner.intern("it");
                    let outer = self.shadow([it]);
                    self.open_block();
                    let slot = self.bind_local(it);
                    self.chunk.push(Op::Dup);
                    self.chunk.push(Op::StoreLocal(slot));
                    let mut end_jumps = Vec::new();
                    for arm in arms {
                        match &arm.pattern {
                            WhenPattern::Else => {
                                self.compile_expr(&arm.body);
                                self.chunk.push(Op::Pop);
                            }
                            WhenPattern::Expr(cond) => {
                                if let Some(tag) = self.variant_tag_of(cond) {
                                    // `when s { Status.Paid => … }` — tag match.
                                    self.chunk.push(Op::Dup);
                                    self.chunk.push(Op::IsVariant(tag));
                                } else if let Some(types) = self.type_pattern(cond) {
                                    self.chunk.push(Op::Dup);
                                    self.emit_is_type(&types);
                                } else if self.pattern_is_value_match(cond) {
                                    self.chunk.push(Op::Dup);
                                    self.compile_expr(cond);
                                    self.emit_equal(cond);
                                } else {
                                    self.compile_expr(cond);
                                }
                                let jf = self.chunk.push(Op::JumpIfFalse(0));
                                self.compile_expr(&arm.body);
                                self.chunk.push(Op::Pop);
                                end_jumps.push(self.chunk.push(Op::Jump(0)));
                                let next = self.chunk.ops.len() as u32;
                                self.chunk.patch_jump(jf, next);
                            }
                            WhenPattern::VariantBind {
                                sum,
                                variant,
                                fields,
                                ..
                            } => {
                                let tag = self
                                    .typed
                                    .sums
                                    .get(sum)
                                    .and_then(|tid| match self.typed.types.get_type(*tid) {
                                        TypeKind::Sum { variants, .. } => variants
                                            .iter()
                                            .find(|v| v.name == *variant)
                                            .map(|v| v.tag),
                                        _ => None,
                                    })
                                    .unwrap_or(0);
                                self.chunk.push(Op::Dup);
                                self.chunk.push(Op::IsVariant(tag));
                                let jf = self.chunk.push(Op::JumpIfFalse(0));
                                let bound = self.shadow(fields.iter().map(|(_, local)| *local));
                                self.open_block();
                                for (payload, local) in fields {
                                    self.chunk.push(Op::Dup);
                                    self.chunk.push(Op::GetField(*payload));
                                    let slot = self.bind_local(*local);
                                    self.chunk.push(Op::StoreLocal(slot));
                                }
                                self.compile_expr(&arm.body);
                                self.unshadow(bound);
                                self.chunk.push(Op::Pop);
                                self.close_block();
                                end_jumps.push(self.chunk.push(Op::Jump(0)));
                                let next = self.chunk.ops.len() as u32;
                                self.chunk.patch_jump(jf, next);
                            }
                            WhenPattern::After(_) | WhenPattern::Tuple { .. } => {
                                // Ignored in single-subject form; multiplex uses SelectWhen.
                            }
                        }
                    }
                    let end = self.chunk.ops.len() as u32;
                    for j in end_jumps {
                        self.chunk.patch_jump(j, end);
                    }
                    self.chunk.push(Op::Pop); // subject
                    self.close_block();
                    self.unshadow(outer);
                } else {
                    self.compile_select(arms, false);
                }
            }
            Stmt::Scope { body, .. } => {
                self.chunk.push(Op::ScopeEnter);
                self.open_scopes += 1;
                self.open_block();
                for s in &body.stmts {
                    self.compile_stmt(s);
                }
                self.open_scopes -= 1;
                self.chunk.push(Op::ScopeExit);
                self.close_block();
            }
            Stmt::Fail(e, _) => {
                // `fail` leaves the function. The error value is what `or err` matches.
                self.compile_message(e);
                self.push_fail();
            }
            Stmt::Panic(msg, _) => {
                self.compile_panic_msg(msg.as_ref());
                self.chunk.push(Op::Panic);
            }
            Stmt::Claim {
                claim, value, text, ..
            } => {
                // Several in a row are about the same moment.
                let first = match self.chunk.ops.last() {
                    Some(Op::ClaimEnd(first)) => *first,
                    _ => self.chunk.ops.len() as u32,
                };
                self.chunk.push(Op::ClaimBegin);
                self.chunk.push(Op::LookBegin);
                self.compile_expr(value);
                self.chunk.push(Op::LookEnd);
                let op = match claim {
                    Claim::Decreases => Op::Decreases,
                    Claim::Invariant => {
                        let text = self.interner.resolve(*text).to_owned();
                        Op::Invariant(self.chunk.add_const(Value::Str(text.into())))
                    }
                };
                self.chunk.push(op);
                self.chunk.push(Op::ClaimEnd(first));
            }
            Stmt::Comptime(_) => {
                unreachable!("compile-time code is replaced before a program is compiled")
            }
        }
    }

    /// The text of `fail` and `panic`. A type that declares `Error` has it from its `message`.
    fn compile_message(&mut self, e: &Expr) {
        self.compile_expr(e);
        if let Some(idx) = self.trait_method(e, "Error", "message") {
            self.emit_trait_call(idx, 1, "Error");
        }
    }

    fn compile_panic_msg(&mut self, msg: Option<&Expr>) {
        if let Some(e) = msg {
            self.compile_message(e);
        } else {
            let c = self.chunk.add_const(Value::Str("panic".into()));
            self.chunk.push(Op::LoadConst(c));
        }
    }

    /// Give `names` fresh slots until [`Self::unshadow`], so that binding them leaves
    /// variables of the same name outside alone.
    fn shadow(&mut self, names: impl IntoIterator<Item = SymId>) -> Shadowed {
        let scope = self.locals.last_mut().expect("function scope");
        let names = names.into_iter();
        Shadowed {
            names: names.map(|name| (name, scope.remove(&name))).collect(),
            blocks: self.outer_names.len(),
        }
    }

    fn unshadow(&mut self, Shadowed { names, blocks }: Shadowed) {
        let scope = self.locals.last_mut().expect("function scope");
        // In reverse, so that a name listed twice gets its first slot back.
        for (name, slot) in names.into_iter().rev() {
            match slot {
                Some(slot) => {
                    // The blocks since then may end after this: the name is not one of theirs.
                    for outer in self.outer_names.iter_mut().skip(blocks) {
                        outer.insert(name, slot);
                    }
                    scope.insert(name, slot)
                }
                None => scope.remove(&name),
            };
        }
    }

    /// Store the current element in `it`, its position in `index`, and the element in each of
    /// `bindings`. Returns the slot of the element.
    /// `made`: the slots that hold the element and its position already.
    fn emit_each_iter_locals(&mut self, bindings: &[EachBinding], made: Option<(u16, u16)>) -> u16 {
        let (element, position) = match made {
            Some((item, count)) => (Op::LoadLocal(item), Op::LoadLocal(count)),
            None => (Op::PushIt, Op::PushIndex),
        };
        self.chunk.push(element);
        let it = self.interner.intern("it");
        let slot = self.bind_local(it);
        self.chunk.push(Op::StoreLocal(slot));
        self.chunk.push(position);
        let index = self.interner.intern("index");
        let islot = self.bind_local(index);
        self.chunk.push(Op::StoreLocal(islot));
        let mut element = slot;
        for b in bindings {
            self.chunk.push(Op::LoadLocal(slot));
            let bslot = self.bind_local(b.name);
            self.chunk.push(Op::StoreLocal(bslot));
            if !b.component {
                element = bslot;
            }
        }
        element
    }

    /// The collection of a loop, or for a type with a `next` of its own the call that gives the
    /// next element. The loop works on its own copy, so `x` in `for x` is as it was afterwards.
    fn compile_source(&mut self, source: &Expr) -> EachSource {
        self.compile_expr(source);
        if self.trait_method(source, "Iter", "next").is_none() {
            return EachSource::Items;
        }
        let slot = self.alloc_anon();
        self.chunk.push(Op::StoreLocal(slot));
        let steps = self.slot_expr(slot, source);
        if let (Expr::Ident(name, _), Some(ty)) = (&steps, self.type_of_expr(source)) {
            self.set_local_type(*name, ty);
        }
        let at = generated_at(source);
        let next = Expr::Pipeline {
            base: Box::new(steps),
            method: self.interner.intern("next"),
            free: None,
            args: Vec::new(),
            span: at,
        };
        let next = Expr::Unary {
            op: UnOp::MutRef,
            expr: Box::new(next),
            span: at,
        };
        EachSource::Steps(next, slot)
    }

    /// Loop over what [`Self::compile_source`] has prepared. `body` is emitted once and gets the
    /// slot of the element: `it`, or the name that the loop gives it.
    /// `place` is the collection of a `for @xs`, which receives the changed elements.
    fn compile_each(
        &mut self,
        source: EachSource,
        bindings: &[EachBinding],
        place: Option<Expr>,
        body: impl FnOnce(&mut Self, u16),
    ) {
        let writeback = |_: &mut Self, it| place.map(|place| Writeback::Element(place, it));
        self.compile_each_with(source, bindings, writeback, body);
    }

    /// [`Self::compile_each`], where `prepare` runs at the start of every iteration and says
    /// what to write back at its end.
    fn compile_each_with(
        &mut self,
        source: EachSource,
        bindings: &[EachBinding],
        prepare: impl FnOnce(&mut Self, u16) -> Option<Writeback>,
        body: impl FnOnce(&mut Self, u16),
    ) {
        // What a type with `next` made for this iteration, and how many came before.
        let mut made = None;
        self.open_block();
        if let EachSource::Steps(_, slot) = source {
            self.hold(slot);
            made = Some((self.alloc_anon(), self.accumulator(Value::Int(-1))));
        } else {
            self.chunk.push(Op::IterBegin);
        }
        let start = self.chunk.ops.len() as u32;
        let exit = match (&source, made) {
            (EachSource::Steps(next, _), Some((item, count))) => {
                self.compile_expr(next);
                self.chunk.push(Op::StoreLocal(item));
                self.chunk.push(Op::LoadLocal(item));
                let none = self.chunk.add_const(Value::Null);
                self.chunk.push(Op::LoadConst(none));
                self.chunk.push(Op::Eq);
                let exit = self.chunk.push(Op::JumpIfTrue(0));
                self.emit_incr_local(count);
                exit
            }
            _ => self.chunk.push(Op::IterNext(0)),
        };
        let implicit = [self.interner.intern("it"), self.interner.intern("index")];
        let outer = self.shadow(implicit.into_iter().chain(bindings.iter().map(|b| b.name)));
        self.open_block();
        if let Some((item, _)) = made {
            self.hold(item);
        }
        let it_slot = self.emit_each_iter_locals(bindings, made);
        let writeback = prepare(self, it_slot);
        self.compile_loop(
            LoopFrame {
                start,
                pops_iter: made.is_none(),
                writeback,
                ..LoopFrame::default()
            },
            |c| body(c, it_slot),
        );
        self.unshadow(outer);
        let end = self.chunk.ops.len() as u32;
        self.chunk.patch_jump(exit, end);
        self.close_block();
    }

    fn compile_loop_body(&mut self, start: u32, body: &Block) {
        let frame = LoopFrame {
            start,
            ..LoopFrame::default()
        };
        self.open_block();
        self.compile_loop(frame, |c| {
            for s in &body.stmts {
                c.compile_stmt(s);
            }
        });
    }

    /// The body of a loop, the jump back to its start, and the targets of `break` and `continue`.
    /// The block with the variables of one round is open.
    fn compile_loop(&mut self, mut frame: LoopFrame, body: impl FnOnce(&mut Self)) {
        let start = frame.start;
        frame.scopes = self.open_scopes;
        frame.level = self.held.len() - 1;
        self.loop_depth += 1;
        self.break_stack.push(frame);
        body(self);
        let next = self.chunk.ops.len() as u32;
        self.write_back_elements(1);
        self.close_block();
        self.loop_depth -= 1;
        self.chunk.push(Op::Jump(start));
        let end = self.chunk.ops.len() as u32;
        let frame = self.break_stack.pop().unwrap_or_default();
        for jump in frame.continues {
            self.chunk.patch_jump(jump, next);
        }
        for jump in frame.breaks {
            self.chunk.patch_jump(jump, end);
        }
    }

    /// Before leaving the innermost `loops` loops early, or going to the next element: store
    /// the elements their bodies may have changed.
    fn write_back_elements(&mut self, loops: usize) {
        let first = self.break_stack.len().saturating_sub(loops);
        let frames = &self.break_stack[first..];
        if frames.iter().all(|f| f.writeback.is_none()) {
            return;
        }
        let frames: Vec<_> = frames
            .iter()
            .map(|f| (f.pops_iter, f.writeback.clone()))
            .collect();
        for (depth, (pops_iter, writeback)) in frames.into_iter().enumerate().rev() {
            self.write_back(writeback);
            // The next loop's iterator is below this one.
            if pops_iter && depth > 0 {
                self.chunk.push(Op::IterPop);
            }
        }
    }

    fn write_back(&mut self, writeback: Option<Writeback>) {
        match writeback {
            Some(Writeback::Element(place, slot)) => self.emit_each_it_writeback(&place, slot),
            Some(Writeback::Components(world, entity, parts)) => {
                for (ty, slot) in parts {
                    let value = self.slot_expr(slot, &world);
                    let changed = Expr::Unary {
                        op: UnOp::MutRef,
                        span: value.span(),
                        expr: Box::new(self.world_call(
                            &world,
                            "replace",
                            entity,
                            Some(ty),
                            Some(value),
                        )),
                    };
                    self.compile_expr(&changed);
                    self.chunk.push(Op::Pop);
                }
            }
            None => {}
        }
    }

    /// Before `break` or `continue`: drop the operands of an unfinished expression, as in
    /// `f(1, x or { continue })`, and wait for the scopes opened inside the loop.
    fn leave_loop_body(&mut self) {
        let Some(frame) = self.break_stack.last() else {
            return;
        };
        let start = frame.start as usize;
        let ops = &self.chunk.ops[start..];
        // Heights relative to the start of the body. Only forward jumps matter: a jump back
        // finds the height the loop started with.
        let mut heights: Vec<Option<usize>> = vec![None; ops.len() + 1];
        heights[0] = Some(0);
        for (at, op) in ops.iter().enumerate() {
            let Some(height) = heights[at] else {
                continue;
            };
            let (pops, pushes) = op.stack_effect();
            let after = height.saturating_sub(pops) + pushes;
            let target = op.jump_target().map(|t| t as usize);
            if let Some(to) = target.and_then(|t| t.checked_sub(start))
                && to > at
                && to < heights.len()
            {
                heights[to] = Some(after);
            }
            if !matches!(op, Op::Jump(_) | Op::Return | Op::Panic | Op::Halt) {
                heights[at + 1] = Some(after);
            }
        }
        let scopes = self.open_scopes - frame.scopes;
        for _ in 0..heights[ops.len()].unwrap_or(0) {
            self.chunk.push(Op::Pop);
        }
        for _ in 0..scopes {
            self.chunk.push(Op::ScopeExit);
        }
    }

    /// `for @arr { it += 1 }` / `for @w.bodies { it.f = … }` — write `it` into the live
    /// iterator slot, then sync the array place (`arr`, `w.bodies`, …).
    fn emit_each_it_writeback(&mut self, iter: &Expr, it_slot: u16) {
        let place = match iter {
            Expr::Unary {
                op: UnOp::MutRef,
                expr,
                ..
            } => expr.as_ref(),
            other => other,
        };
        if self.place_root_ident(place).is_none() {
            return;
        }
        self.chunk.push(Op::LoadLocal(it_slot));
        self.test_stored(place, (1, Part::Whole), None);
        self.chunk.push(Op::IterSetIt);
        // IterSetIt leaves the (possibly COW-updated) array on the stack — write it back.
        self.chunk.push(Op::Dup);
        self.store_back_place(place);
        self.chunk.push(Op::Pop);
    }

    /// Whether `expr` holds a `shared` cell, as far as its type tells.
    fn may_be_shared(&self, expr: &Expr) -> bool {
        self.type_of_expr(expr).is_none_or(|ty| {
            matches!(
                self.typed.types.get_type(ty),
                TypeKind::Shared(_) | TypeKind::Infer
            )
        })
    }

    fn assign_base_ident(&mut self, expr: &Expr) -> Option<SymId> {
        match expr {
            Expr::Ident(name, _) => Some(*name),
            // `it`, `index` and `err` are locals with these names, whoever gave them.
            Expr::It(_) => Some(self.interner.intern("it")),
            Expr::IndexIdent(_) => Some(self.interner.intern("index")),
            Expr::ErrIdent(_) => Some(self.interner.intern("err")),
            Expr::Unary {
                op: UnOp::MutRef,
                expr,
                ..
            } => self.assign_base_ident(expr),
            _ => None,
        }
    }

    /// An `@` argument is the place itself, so the call has to see what the arguments after it
    /// changed there: `@xs.push(@xs.pop() or 0)`. When one of them may change such a place, all
    /// are worked out here, in order, and the places are read last. The same when one of them
    /// only reads the variable, as in `@self.items.push(self.next)`: a place that is read last
    /// can be moved out for the call, and the push needs no copy. `None`: nothing to do.
    fn settle_args(&mut self, args: &[&Expr]) -> Option<Vec<Expr>> {
        let used_later = args.iter().enumerate().any(|(i, arg)| {
            let later = &args[i + 1..];
            let constant = |a: &&Expr| matches!(a, Expr::Int(..) | Expr::Bool(..) | Expr::None(_));
            if later.iter().all(constant) {
                return false;
            }
            let Some(root) = changed_place(arg).and_then(|p| self.place_root_ident(p)) else {
                return false;
            };
            let global = self.find_local(root).is_none();
            later.iter().any(|a| {
                let key = super_frontend::meta::span_key(a.span());
                names(a, root)
                    || self.goes_into.contains_key(&key)
                    || !only_reads(a) && Changes::may(a, root, global)
            })
        });
        used_later.then(|| {
            let settle = |arg: &&Expr| {
                if changed_place(arg).is_some_and(|p| self.place_root_ident(p).is_some()) {
                    return self.settle_place(arg, true);
                }
                self.compile_expr(arg);
                let slot = self.alloc_anon();
                self.chunk.push(Op::StoreLocal(slot));
                self.slot_expr(slot, arg)
            };
            args.iter().map(settle).collect()
        })
    }

    /// Push call arguments and collect what `CallMut` has to write back afterwards:
    /// `(caller_local_slot, param_index)` for every `@local`. Any other `@place` (`@self.out`,
    /// `@g.rows[i]`, a module-level `@state`) goes through a temp slot; the returned
    /// `(temp, place)` pairs are stored by [`Self::store_place_temps`] after the call.
    fn compile_mut_args(&mut self, args: &[&Expr], route: bool) -> MutArgs {
        if let Some(settled) = self.settle_args(args) {
            return self.push_mut_args(&settled.iter().collect::<Vec<_>>(), route);
        }
        self.push_mut_args(args, route)
    }

    fn push_mut_args(&mut self, args: &[&Expr], route: bool) -> MutArgs {
        let mut out = MutArgs::default();
        for (i, a) in args.iter().enumerate() {
            let key = super_frontend::meta::span_key(a.span());
            let test = self.typed.handed_back.get(&key).copied().flatten();
            let place = match a {
                Expr::Unary {
                    op: UnOp::MutRef,
                    expr,
                    ..
                } => Some(expr.as_ref()),
                _ => None,
            };
            let name = place.and_then(|place| self.assign_base_ident(place));
            let local = name.and_then(|name| self.find_local(name));
            if let Some(slot) = local {
                out.writebacks.push((slot, i as u16));
                out.tests.extend(test.map(|test| (slot, test)));
                self.compile_expr(a);
            } else if let Some(place) = place
                && matches!(
                    place,
                    Expr::Ident(..)
                        | Expr::It(_)
                        | Expr::IndexIdent(_)
                        | Expr::ErrIdent(_)
                        | Expr::Field { .. }
                        | Expr::Index { .. }
                )
                && self.place_root_ident(place).is_some()
            {
                let place = self.settle_place(place, true);
                self.compile_expr(&place);
                // What the parameter asks for is noted at `@place`, not at the place in it.
                if let Some(Some(test)) = self.typed.held.get(&key) {
                    self.emit_test(*test);
                }
                let tmp = self.alloc_anon();
                self.chunk.push(Op::StoreLocal(tmp));
                self.chunk.push(Op::LoadLocal(tmp));
                out.writebacks.push((tmp, i as u16));
                out.tests.extend(test.map(|test| (tmp, test)));
                out.temps.push((tmp, place));
            } else {
                self.with_route_handler_args(route && i > 0, |c| c.compile_expr(a));
            }
        }
        out
    }

    /// Call function `idx` with `args`, writing every `@` argument back into its place.
    fn emit_fn_call(&mut self, idx: usize, args: &[&Expr], route: bool) {
        let MutArgs {
            tests,
            writebacks,
            temps,
        } = self.compile_mut_args(args, route);
        self.emit_call_or_mut(idx as u16, narrow(args.len(), ARGS), writebacks);
        self.note_lent(args);
        self.test_handed_back(&tests);
        self.store_place_temps(temps);
    }

    fn test_handed_back(&mut self, tests: &[(u16, Test)]) {
        for (slot, test) in tests {
            self.chunk.push(Op::LoadLocal(*slot));
            self.emit_test(*test);
            self.chunk.push(Op::StoreLocal(*slot));
        }
    }

    /// The field of a value of unknown type that `place` is, or is a part of, with the number of
    /// lists and maps between them. Nobody but the value itself knows what may be stored there.
    fn open_field<'e>(&self, place: &'e Expr) -> Option<(&'e Expr, SymId, usize)> {
        match place {
            Expr::Field { base, field, .. } => {
                self.is_open(base).then_some((base.as_ref(), *field, 0))
            }
            Expr::Index { base, .. } => {
                let (holder, field, depth) = self.open_field(base)?;
                Some((holder, field, depth + 1))
            }
            Expr::Unary {
                op: UnOp::MutRef,
                expr,
                ..
            } => self.open_field(expr),
            _ => None,
        }
    }

    /// The text that says which types declare the open field `place`, and as what. `None` if
    /// anything may be stored there. `value` is known to be stored `deeper` than the place.
    fn declared_for(
        &mut self,
        place: &Expr,
        (deeper, part): (usize, Part),
        value: Option<&Expr>,
    ) -> Option<SymId> {
        let (_, field, depth) = self.open_field(place)?;
        let known = value.and_then(|value| self.type_of_expr(value));
        let at = (depth + deeper, part);
        let shapes = self.typed.declared_shapes(field, at, known, self.interner);
        (!shapes.is_empty()).then(|| self.interner.intern(&shapes))
    }

    /// The value on top of the stack is about to be stored in `place`, whose indexes are worked
    /// out already.
    fn test_stored(&mut self, place: &Expr, at: (usize, Part), value: Option<&Expr>) {
        let Some(shapes) = self.declared_for(place, at, value) else {
            return;
        };
        let (holder, ..) = self.open_field(place).expect("it has such a field");
        self.compile_expr(holder);
        let shapes = self.interner.resolve(shapes).to_owned();
        let shapes = self.chunk.add_const(Value::Str(shapes.into()));
        self.chunk.push(Op::LoadConst(shapes));
        let test = self.interner.intern("__held_in");
        self.chunk.push(Op::CallHost(test, 3));
    }

    /// `@node.items.push(value)`: test the value and not the whole list.
    fn note_parts(&mut self, place: &Expr, method: SymId, args: &[Expr]) {
        let stored = match (self.interner.resolve(method), args) {
            ("push", [value]) | ("insert", [_, value]) => Some((value, 1)),
            ("extend", [list]) => Some((list, 0)),
            ("pop" | "clear" | "reverse" | "sort", [])
            | ("remove" | "truncate" | "sort_by", [_])
            | ("swap", [_, _]) => None,
            _ => return,
        };
        let holder = self.open_field(place).map(|(holder, ..)| holder);
        if !holder.is_some_and(only_reads) {
            return;
        }
        let key = |e: &Expr| super_frontend::meta::span_key(e.span());
        self.tested_parts.insert(key(place));
        if let Some((value, deeper)) = stored {
            self.goes_into.insert(key(value), (place.clone(), deeper));
        }
    }

    fn store_place_temps(&mut self, temps: Vec<(u16, Expr)>) {
        for (tmp, place) in temps {
            self.chunk.push(Op::LoadLocal(tmp));
            let key = super_frontend::meta::span_key(place.span());
            let part = match self.tested_parts.contains(&key) {
                true => Part::Other,
                false => Part::Whole,
            };
            self.test_stored(&place, (0, part), None);
            self.store_back_place(&place);
        }
    }

    fn emit_call_or_mut(&mut self, idx: u16, arity: u8, mut writebacks: Vec<(u16, u16)>) {
        // A parameter without `@` is the function's own copy: nothing comes back.
        let params = &self.chunk.functions[usize::from(idx)].mut_params;
        writebacks.retain(|(_, param)| params.get(usize::from(*param)) != Some(&false));
        if writebacks.is_empty() {
            self.chunk.push(Op::Call(idx, arity));
        } else {
            let wb_id = narrow(
                self.chunk.mut_writebacks.len(),
                "calls that change an argument",
            );
            self.chunk.mut_writebacks.push(writebacks);
            self.chunk.push(Op::CallMut(idx, arity, wb_id));
        }
    }

    fn alloc_anon(&mut self) -> u16 {
        self.anon_count += 1;
        let name = self.interner.intern(&format!("__t{}", self.anon_count));
        self.alloc_local(name)
    }

    /// Write the updated (copy-on-write) aggregate on TOS back into the place `place`
    /// (`x`, `@x`, `x.f`, `x[i]`, and nestings such as `self.nodes`), consuming it.
    /// Returns `false` (TOS popped) when `place` is not a writable path.
    fn store_back_place(&mut self, place: &Expr) -> bool {
        match place {
            Expr::Ident(name, _) => {
                if let Some(slot) = self.find_local(*name) {
                    self.chunk.push(Op::StoreLocal(slot));
                } else {
                    self.chunk.push(Op::StoreGlobal(*name));
                }
                true
            }
            Expr::It(_) | Expr::IndexIdent(_) | Expr::ErrIdent(_) => {
                let Some(name) = self.assign_base_ident(place) else {
                    return false;
                };
                if let Some(slot) = self.find_local(name) {
                    self.chunk.push(Op::StoreLocal(slot));
                } else {
                    self.chunk.push(Op::StoreGlobal(name));
                }
                true
            }
            Expr::Unary {
                op: UnOp::MutRef,
                expr,
                ..
            } => self.store_back_place(expr),
            Expr::Field { base, field, .. } if self.place_root_ident(base).is_some() => {
                let tmp = self.alloc_anon();
                self.chunk.push(Op::StoreLocal(tmp));
                self.compile_expr(base);
                self.chunk.push(Op::LoadLocal(tmp));
                self.chunk.push(Op::SetField(*field));
                self.store_back_place(base)
            }
            Expr::Index { base, index, .. } if self.place_root_ident(base).is_some() => {
                let tmp = self.alloc_anon();
                self.chunk.push(Op::StoreLocal(tmp));
                self.compile_expr(base);
                self.compile_expr(index);
                self.chunk.push(Op::LoadLocal(tmp));
                let at = self.chunk.push(Op::IndexSet);
                self.note_open_store(at, base);
                self.store_back_place(base)
            }
            _ => {
                self.chunk.push(Op::Pop);
                false
            }
        }
    }

    /// `place` with every index in it computed once, now: the place is read and then written
    /// through the same expression, so `xs[next()].f = v` would call `next` twice, and the list at
    /// `grid[i % 2]` could not be taken out of its place. With `fix_all` an index that is a
    /// variable is kept as well, because something runs in between that may change it.
    fn settle_place(&mut self, place: &Expr, fix_all: bool) -> Expr {
        match place {
            Expr::Unary {
                op: UnOp::MutRef,
                expr,
                span,
            } => Expr::Unary {
                op: UnOp::MutRef,
                expr: Box::new(self.settle_place(expr, fix_all)),
                span: *span,
            },
            Expr::Field { base, field, span } => Expr::Field {
                base: Box::new(self.settle_place(base, fix_all)),
                field: *field,
                span: *span,
            },
            Expr::Index { base, index, span } => {
                let base = Box::new(self.settle_place(base, fix_all));
                let index = index.as_ref();
                let constant = matches!(index, Expr::Int(..) | Expr::String(..));
                let named = matches!(index, Expr::Ident(..) | Expr::It(_) | Expr::IndexIdent(_));
                let index = if constant || (!fix_all && named) {
                    Box::new(index.clone())
                } else {
                    self.compile_expr(index);
                    let slot = self.alloc_anon();
                    self.chunk.push(Op::StoreLocal(slot));
                    Box::new(self.slot_expr(slot, index))
                };
                Expr::Index {
                    base,
                    index,
                    span: *span,
                }
            }
            other => other.clone(),
        }
    }

    /// The loop over `place` gives its own meaning to `it`, `index` and the names it binds; when
    /// the place starts at one of them, it means the one outside.
    fn fix_root(&mut self, place: &mut Expr, bindings: &[EachBinding]) {
        match place {
            Expr::Field { base, .. } | Expr::Index { base, .. } => self.fix_root(base, bindings),
            Expr::Unary {
                op: UnOp::MutRef,
                expr,
                ..
            } => self.fix_root(expr, bindings),
            Expr::It(_) | Expr::IndexIdent(_) | Expr::Ident(..) => {
                let hidden = match place {
                    Expr::Ident(name, _) => bindings.iter().any(|b| b.name == *name),
                    _ => true,
                };
                let slot = self
                    .assign_base_ident(place)
                    .and_then(|name| self.find_local(name));
                if let Some(slot) = slot.filter(|_| hidden) {
                    *place = self.slot_expr(slot, place);
                }
            }
            _ => {}
        }
    }

    /// Root local/global of a place path `x.f[i].g`, if the path is writable.
    fn place_root_ident(&mut self, expr: &Expr) -> Option<SymId> {
        match expr {
            Expr::Field { base, .. } | Expr::Index { base, .. } => self.place_root_ident(base),
            other => self.assign_base_ident(other),
        }
    }

    /// Index of the free function `name` when it is used as a value.
    /// The function `idx` as a value, at `at`: whoever calls it may know nothing about it, so that
    /// its arguments are tested first if it declares what they are.
    fn guarded(&mut self, idx: u16, at: Span) -> u16 {
        if let Some(known) = self.guards.get(&idx) {
            return *known;
        }
        let tests = self.tests_of(idx as usize);
        if tests.iter().all(Option::is_none) {
            return idx;
        }
        let function = &self.chunk.functions[idx as usize];
        let guard = narrow(self.chunk.functions.len(), "functions");
        let untyped = vec![CTag::Dyn; function.param_names.len()];
        self.chunk.functions.push(FunctionChunk {
            name: function.name,
            owner: None,
            arity: function.arity,
            local_count: function.arity.into(),
            entry: 0,
            param_names: function.param_names.clone(),
            mut_params: function.mut_params.clone(),
            always_inline: false,
            live_intervals: Vec::new(),
            param_tags: untyped.clone(),
            row_params: vec![],
            local_tags: untyped,
            ret_tag: CTag::Dyn,
            drops: false,
            captures: None,
        });
        self.guards.insert(idx, guard);
        self.pending_guards.push((idx, tests, at));
        guard
    }

    fn emit_guard(&mut self, (idx, tests, at): (u16, Vec<Option<Test>>, Span)) {
        let guard = self.guards[&idx] as usize;
        self.chunk.functions[guard].entry = self.chunk.ops.len() as u32;
        let changes = self.chunk.functions[guard].mut_params.clone();
        let count = tests.len() as u16;
        let outer_span = std::mem::replace(&mut self.chunk.cur_span, at);
        self.push_scope();
        let saved_count = std::mem::replace(&mut self.local_count, count);
        let saved_free = std::mem::take(&mut self.free_regs);
        let outer = self.enter_function(changes.iter().copied());
        for (slot, test) in (0..count).zip(tests) {
            self.chunk.push(Op::LoadLocal(slot));
            if let Some(test) = test {
                self.emit_test(test);
            }
        }
        let changed = (0..count).zip(&changes).filter(|(_, changes)| **changes);
        let changed = changed.map(|(slot, _)| (slot, slot)).collect();
        self.emit_call_or_mut(idx, narrow(usize::from(count), ARGS), changed);
        self.push_return();
        self.leave_frame(outer);
        self.chunk.functions[guard].local_count = self.local_count;
        self.pop_scope();
        self.free_regs = saved_free;
        self.local_count = saved_count;
        self.chunk.cur_span = outer_span;
    }

    /// What the arguments of the function `idx` have to be.
    fn tests_of(&self, idx: usize) -> Vec<Option<Test>> {
        let tests = self.info_of(idx).and_then(|info| {
            let names = info.params.iter().map(|(name, ..)| *name).collect();
            let key = (super_frontend::meta::span_key(info.span), names);
            self.typed.taken.get(&key).cloned()
        });
        tests.unwrap_or_default()
    }

    fn function_value(&self, name: SymId) -> Option<u16> {
        if self.typed.bindings.contains_key(&name) {
            return None;
        }
        let functions = self.chunk.functions.iter();
        let index = functions
            .zip(0u16..)
            .find(|(f, _)| f.name == name && f.owner.is_none());
        index.map(|(_, i)| i)
    }

    /// Store TOS into `target` (ident / index / field), leaving no value.
    fn compile_assign_from_tos(&mut self, target: &Expr) {
        match target {
            Expr::Ident(name, _) => {
                if let Some(slot) = self.find_local(*name) {
                    self.chunk.push(Op::StoreLocal(slot));
                    self.hold(slot);
                } else {
                    self.chunk.push(Op::StoreGlobal(*name));
                }
            }
            Expr::Index { base, index, span } => {
                let val = self.alloc_anon();
                self.chunk.push(Op::StoreLocal(val));
                let idx = self.alloc_anon();
                let base = &self.settle_place(base, false);
                self.compile_expr(index);
                self.chunk.push(Op::StoreLocal(idx));
                if self.declared_for(target, (0, Part::Whole), None).is_some() {
                    self.chunk.push(Op::LoadLocal(val));
                    self.test_stored(base, (1, Part::Whole), None);
                    self.chunk.push(Op::StoreLocal(val));
                }
                self.compile_expr(base);
                self.chunk.push(Op::LoadLocal(idx));
                self.chunk.push(Op::LoadLocal(val));
                let key = super_frontend::meta::span_key(*span);
                let at = if self.opt_meta.unchecked_index.contains(&key) {
                    self.chunk.push(Op::StoreSliceUnchecked)
                } else {
                    self.chunk.push(Op::IndexSet)
                };
                self.note_open_store(at, base);
                // IndexSet leaves the (COW-updated) array on the stack — write it back.
                self.store_back_place(base);
            }
            // `p.x, p.y = …` / `@w.f, … = …`: write the TOS value through the place path
            // (pops it when the target is not writable).
            other => {
                let val = self.alloc_anon();
                self.chunk.push(Op::StoreLocal(val));
                let place = self.settle_place(other, false);
                self.chunk.push(Op::LoadLocal(val));
                self.test_stored(&place, (0, Part::Whole), None);
                self.store_back_place(&place);
            }
        }
    }

    /// Lower `par/for … (+) { … }` to an accumulating loop; result discarded as stmt.
    /// `for @(pos: Pos), (vel: Vel) in world`: every entity that has all the components, with
    /// the `@` ones stored back at the end of each iteration.
    fn compile_component_loop(&mut self, world: &Expr, parts: &[EachBinding], body: &Block) {
        let world = match world {
            Expr::Unary {
                op: UnOp::MutRef,
                expr,
                ..
            } => expr.as_ref(),
            other => other,
        };
        // A world knows a component by the name its type has in the source.
        let parts: Vec<EachBinding> = parts
            .iter()
            .map(|part| {
                let ty = part.ty.map(|ty| {
                    let name = super_core::names::plain(self.interner.resolve(ty)).into_owned();
                    self.interner.intern(&name)
                });
                EachBinding { ty, ..part.clone() }
            })
            .collect();
        let parts = parts.as_slice();
        let at = generated_at(world);
        let names = parts.iter().filter_map(|p| p.ty);
        let names = names.map(|ty| Expr::String(ty, at)).collect();
        let query = Expr::Pipeline {
            base: Box::new(world.clone()),
            method: self.interner.intern("query"),
            free: None,
            args: vec![Expr::Array(names, at)],
            span: at,
        };
        self.compile_expr(&query);
        let prepare = |c: &mut Self, entity: u16| {
            let mut changed = Vec::new();
            for part in parts {
                let Some(ty) = part.ty else { continue };
                let value = c.world_call(world, "get", entity, Some(ty), None);
                c.compile_expr(&value);
                let slot = c.bind_local(part.name);
                c.chunk.push(Op::StoreLocal(slot));
                if part.mutable {
                    changed.push((ty, slot));
                }
            }
            let store = !changed.is_empty();
            store.then(|| Writeback::Components(world.clone(), entity, changed))
        };
        self.compile_each_with(EachSource::Items, parts, prepare, |c, _| {
            for s in &body.stmts {
                c.compile_stmt(s);
            }
        });
    }

    /// A name for `slot`, whatever the names in scope are.
    fn slot_expr(&mut self, slot: u16, near: &Expr) -> Expr {
        let name = self.interner.intern(&format!("__slot{slot}"));
        self.locals
            .last_mut()
            .expect("function scope")
            .insert(name, slot);
        Expr::Ident(name, generated_at(near))
    }

    /// `world.method(entity, "Component", value)`.
    fn world_call(
        &mut self,
        world: &Expr,
        method: &str,
        entity: u16,
        component: Option<SymId>,
        value: Option<Expr>,
    ) -> Expr {
        let at = generated_at(world);
        let mut args = vec![self.slot_expr(entity, world)];
        args.extend(component.map(|name| Expr::String(name, at)));
        args.extend(value);
        Expr::Pipeline {
            base: Box::new(world.clone()),
            method: self.interner.intern(method),
            free: None,
            args,
            span: at,
        }
    }

    fn compile_select_channel(&mut self, expr: &Expr) {
        match expr {
            Expr::Assign { value, .. } => self.compile_select_channel(value),
            Expr::Pipeline {
                base, method, args, ..
            } if self.interner.resolve(*method) == "recv" && args.is_empty() => {
                self.compile_expr(base);
            }
            Expr::Call { callee, args, .. } if args.is_empty() => {
                if let Expr::Field { base, field, .. } = callee.as_ref()
                    && self.interner.resolve(*field) == "recv"
                {
                    self.compile_expr(base);
                    return;
                }
                self.compile_expr(expr);
            }
            other => self.compile_expr(other),
        }
    }

    fn compile_expecting(&mut self, expr: &Expr, want: Option<SymId>) {
        self.infer_hint = want;
        self.compile_expr(expr);
    }

    /// Is `base` statically a struct with a field named `field`?
    fn declares_field(&self, base: &Expr, field: SymId) -> bool {
        self.type_of_expr(base).is_some_and(|tid| {
            matches!(
                self.typed.types.get_type(tid),
                TypeKind::Struct { fields, .. } if fields.iter().any(|f| f.name == field)
            )
        })
    }

    /// Struct named by a declared type (`User`, `User?`, `User!`), if any.
    fn struct_of_type(&self, ty: Option<&TypeExpr>) -> Option<SymId> {
        match ty? {
            TypeExpr::Named(sym, _) => self.typed.structs.contains_key(sym).then_some(*sym),
            TypeExpr::Optional(inner, _) | TypeExpr::Error(inner, _) => {
                self.struct_of_type(Some(inner))
            }
            _ => None,
        }
    }

    fn compile_expr(&mut self, expr: &Expr) {
        let outer = std::mem::replace(&mut self.chunk.cur_span, expr.span());
        let key = super_frontend::meta::span_key(expr.span());
        match expr {
            Expr::Int(..) | Expr::Float(..)
                if let Some(Some(Test::Held(Held::Num(Num::F32), _))) =
                    self.typed.held.get(&key) =>
            {
                let x = match expr {
                    Expr::Float(x, _) => *x as f32,
                    Expr::Int(n, _) => *n as f32,
                    _ => unreachable!("only numbers get here"),
                };
                let c = self.chunk.add_const(Value::Float(f64::from(x)));
                self.chunk.push(Op::LoadConst(c));
            }
            Expr::Int(n, _) if self.typed.to_float.contains(&key) => {
                let c = self.chunk.add_const(Value::Float(*n as f64));
                self.chunk.push(Op::LoadConst(c));
                if let Some(Some(test @ Test::Refined { .. })) = self.typed.held.get(&key) {
                    self.emit_test(*test);
                }
            }
            _ => {
                self.compile_expr_ops(expr);
                self.mark_width(expr);
                if let Some(Some(test)) = self.typed.results.get(&key) {
                    self.emit_test(*test);
                }
                if matches!(expr, Expr::Assign { .. }) {
                    // Tested before it was stored.
                } else if let Some(Some(test)) = self.typed.held.get(&key) {
                    self.emit_test(*test);
                } else if self.typed.to_float.contains(&key) {
                    self.chunk.push(Op::ToFloat);
                }
            }
        }
        if let Some((place, deeper)) = self.goes_into.remove(&key) {
            let part = if deeper == 0 { Part::List } else { Part::Whole };
            self.test_stored(&place, (deeper, part), Some(expr));
        }
        self.chunk.cur_span = outer;
    }

    /// `place += value` where nothing is known about the value: test what will be stored.
    fn test_combined(&mut self, assign: &Expr) {
        let key = super_frontend::meta::span_key(assign.span());
        if let Some(Some(test)) = self.typed.held.get(&key) {
            self.emit_test(*test);
        }
    }

    /// The new value of `place` is on top of the stack: a `value`, or what the operator made. A
    /// list that grew is not tested again, as [`Self::compile_combined`] tested what was added.
    fn test_result(&mut self, place: &Expr, combine: Option<&Op>, value: Option<&Expr>) {
        let part = match combine {
            Some(Op::Add) => Part::Other,
            _ => Part::Whole,
        };
        self.test_stored(place, (0, part), value);
    }

    /// The list on top of the stack was made by `expr`: say so if it is a list of numbers of
    /// fewer bits, for the C backends to store it as one.
    fn mark_width(&mut self, expr: &Expr) {
        let makes = matches!(
            expr,
            Expr::Array(..)
                | Expr::ArrayRepeat { .. }
                | Expr::Call { .. }
                | Expr::Pipeline { .. }
                | Expr::Slice { .. }
                | Expr::Binary { .. }
        );
        let key = super_frontend::meta::span_key(expr.span());
        let Some(ty) = self.typed.expr_types.get(&key).filter(|_| makes) else {
            return;
        };
        let mut shape = String::from("=");
        let mut ty = *ty;
        while let TypeKind::Array(item) = self.typed.types.get_type(ty) {
            shape.push('[');
            ty = *item;
        }
        if let Some(num) = self
            .typed
            .types
            .get_type(ty)
            .narrow()
            .filter(|_| shape.len() > 1)
        {
            shape.push(num.sign());
            let shape = self.interner.intern(&shape);
            self.emit_test(Test::Shape { shape, name: shape });
        }
    }

    /// Test the value on top of the stack.
    fn emit_test(&mut self, test: Test) {
        match test {
            Test::Held(held, absent) => _ = self.chunk.push(Op::Hold(held, absent)),
            Test::Shape { shape, name } => {
                for text in [shape, name] {
                    let text = self.interner.resolve(text).to_owned();
                    let text = self.chunk.add_const(Value::Str(text.into()));
                    self.chunk.push(Op::LoadConst(text));
                }
                let fits = self.interner.intern("__fits");
                self.chunk.push(Op::CallHost(fits, 3));
            }
            Test::Refined {
                name,
                known,
                absent,
            } => {
                use super_frontend::refine::{MUST, OPEN};
                let method = self.interner.intern(if known { MUST } else { OPEN });
                let check = self
                    .find_fn_idx(method, Some(name))
                    .expect("`refine` adds the functions of the type");
                let present = absent.then(|| {
                    self.chunk.push(Op::Dup);
                    self.chunk.push(Op::IsAbsent);
                    let present = self.chunk.push(Op::JumpIfFalse(0));
                    self.chunk.push(Op::Pop);
                    let end = self.chunk.push(Op::Jump(0));
                    let here = self.chunk.ops.len() as u32;
                    self.chunk.patch_jump(present, here);
                    self.chunk.push(Op::Pop);
                    end
                });
                self.chunk.push(Op::Call(check as u16, 1));
                if let Some(end) = present {
                    let here = self.chunk.ops.len() as u32;
                    self.chunk.patch_jump(end, here);
                }
            }
        }
    }

    fn compile_expr_ops(&mut self, expr: &Expr) {
        let hint = self.infer_hint.take();
        match expr {
            Expr::Applied { .. } => unreachable!("`generics` replaces them"),
            Expr::Int(n, _) => {
                let c = self.chunk.add_const(Value::Int(*n));
                self.chunk.push(Op::LoadConst(c));
            }
            Expr::Float(f, _) => {
                let c = self.chunk.add_const(Value::Float(*f));
                self.chunk.push(Op::LoadConst(c));
            }
            Expr::Bool(b, _) => {
                let c = self.chunk.add_const(Value::Bool(*b));
                self.chunk.push(Op::LoadConst(c));
            }
            Expr::String(text, _) => {
                let text = super_frontend::text::value(*text, self.interner);
                let c = self.chunk.add_const(Value::Str(text.into()));
                self.chunk.push(Op::LoadConst(c));
            }
            Expr::Text(parts, _) => self.compile_text(parts),
            Expr::Embed { path, .. } => {
                let rel = self.interner.resolve(*path).to_owned();
                let full = resolve_embed_path(&self.base_dir, &rel);
                self.chunk.embeds.push(full.clone());
                // The checker reports a file that is not there.
                let data = std::fs::read(&full).unwrap_or_default();
                let v = match String::from_utf8(data.clone()) {
                    Ok(s) => Value::Str(s.into()),
                    Err(_) => data.into(),
                };
                let c = self.chunk.add_const(v);
                self.chunk.push(Op::LoadConst(c));
            }
            Expr::None(_) => {
                let c = self.chunk.add_const(Value::Optional(None));
                self.chunk.push(Op::LoadConst(c));
            }
            Expr::Ident(_, _) | Expr::It(_) | Expr::IndexIdent(_) | Expr::ErrIdent(_) => {
                let sym = match expr {
                    Expr::Ident(n, _) => *n,
                    Expr::It(_) => self.interner.intern("it"),
                    Expr::IndexIdent(_) => self.interner.intern("index"),
                    Expr::ErrIdent(_) => self.interner.intern("err"),
                    _ => unreachable!(),
                };
                if let Some(slot) = self.find_local(sym) {
                    self.chunk.push(Op::LoadLocal(slot));
                } else if let Some(f) = self.function_value(sym) {
                    let f = self.guarded(f, expr.span());
                    self.chunk.push(Op::MakeFn(f));
                } else {
                    self.chunk.push(Op::LoadGlobal(sym));
                }
            }
            Expr::Binary {
                op: op @ (BinOp::And | BinOp::Or),
                left,
                right,
                ..
            } => self.compile_logical(*op == BinOp::And, left, right),
            Expr::Binary {
                op,
                left,
                right,
                span,
            } => {
                if !self.compile_operator_trait(left, right, op, *span)
                    && !self.compile_own_operator(left, right, *op)
                {
                    self.compile_expr(left);
                    self.compile_expr(right);
                    self.chunk.push(plain_op(*op));
                }
            }
            Expr::Unary { op, expr: e, .. } => {
                match op {
                    UnOp::Neg => {
                        if let Some(idx) = self.trait_method(e, "Neg", "neg") {
                            self.compile_expr(e);
                            self.emit_trait_call(idx, 1, "Neg");
                        } else if self.is_open(e) && self.own_types("neg") {
                            self.compile_own("neg", &[e], |c| _ = c.chunk.push(Op::Neg));
                        } else {
                            self.compile_expr(e);
                            self.chunk.push(Op::Neg);
                        }
                    }
                    UnOp::Not => {
                        if let Some(idx) = self.trait_method(e, "Not", "not") {
                            self.compile_expr(e);
                            self.emit_trait_call(idx, 1, "Not");
                            return;
                        }
                        self.compile_expr(e);
                        self.chunk.push(Op::Not);
                    }
                    UnOp::BitNot => {
                        self.compile_expr(e);
                        self.chunk.push(Op::BitNot);
                    }
                    UnOp::Look => {
                        self.chunk.push(Op::LookBegin);
                        self.compile_expr(e);
                        self.chunk.push(Op::LookEnd);
                    }
                    UnOp::MutRef => {
                        // `@e.method(args)` parses as MutRef(Pipeline(e, ...))
                        if let Expr::Pipeline {
                            base,
                            method,
                            free,
                            args,
                            ..
                        } = e.as_ref()
                            && !self.is_namespace(base)
                        {
                            let chosen = self.chosen_overload(e).filter(|(_, method)| *method);
                            let resolved = match chosen {
                                Some((idx, _)) => Some(idx),
                                None => {
                                    let names = (*method, free.unwrap_or(*method));
                                    self.resolve_ufcs(base, names, args.len())
                                }
                            };
                            self.note_parts(base, *method, args);
                            let route = Self::is_http_route_verb(self.interner.resolve(*method));
                            let receiver = Expr::Unary {
                                op: UnOp::MutRef,
                                expr: base.clone(),
                                span: base.span(),
                            };
                            // Only a place can be written back; `@T.new().m()` borrows a temporary.
                            let receiver = if self.place_root_ident(base).is_some() {
                                &receiver
                            } else {
                                base.as_ref()
                            };
                            let call: Vec<&Expr> = std::iter::once(receiver).chain(args).collect();
                            let is_method =
                                |(idx, _): (usize, bool)| self.chunk.functions[idx].owner.is_some();
                            if !chosen.is_some_and(is_method) {
                                let owners = self.possible_owners(base, *method, resolved, &call);
                                if !owners.is_empty() {
                                    self.compile_dynamic_method(&call, *method, &owners, resolved);
                                    return;
                                }
                            }
                            if let Some(idx) = resolved {
                                self.emit_fn_call(idx, &call, route);
                            } else if is_loop_step(self.interner.resolve(*method), args.len()) {
                                self.compile_expr(e);
                            } else {
                                for a in &call {
                                    self.compile_expr(a);
                                }
                                // The type of an untyped receiver may live in a module that only
                                // the caller imports, so this can be known to fail only when the
                                // type is. The runtime reports the other case.
                                let arity = narrow(call.len(), ARGS);
                                if self.receiver_owner(base).is_some()
                                    || self.has_builtin_type(base)
                                {
                                    self.push_method_call(*method, *free, arity, expr.span());
                                } else {
                                    self.chunk.push(Op::CallHost(*method, arity));
                                }
                            }
                        } else {
                            self.compile_expr(e);
                        }
                    }
                }
            }
            Expr::Call { callee, args, .. } => {
                if let Some((idx, _)) = self.chosen_overload(expr) {
                    self.emit_fn_call(idx, &args.iter().collect::<Vec<_>>(), false);
                    return;
                }
                if let Expr::Ident(name, _) = callee.as_ref() {
                    // A local that holds a function hides every other meaning of the name.
                    if let Some(slot) = self.find_local(*name) {
                        self.chunk.push(Op::LoadLocal(slot));
                        for a in args {
                            self.compile_expr(a);
                        }
                        self.chunk.push(Op::CallValue(narrow(args.len(), ARGS)));
                        return;
                    }
                    // So does one of the module's own values: `double = |x| { x * 2 }`.
                    let called = *name;
                    if self.module_values.contains(&called)
                        && self.find_fn_idx(called, None).is_none()
                    {
                        self.compile_expr(callee);
                        for a in args {
                            self.compile_expr(a);
                        }
                        self.chunk.push(Op::CallValue(narrow(args.len(), ARGS)));
                        return;
                    }
                    let n = self.interner.resolve(*name);
                    // `print` / `println` both emit a trailing newline (`println` is the
                    // explicit alias). A user-defined `println` takes precedence.
                    if n == "print"
                        || (n == "println"
                            && self
                                .find_fn_idx_arity(*name, None, Some(args.len()), Some(args))
                                .is_none())
                    {
                        for a in args {
                            self.compile_expr(a);
                            self.promote_display(a);
                        }
                        if args.is_empty() {
                            // `println()` → bare newline.
                            let c = self.chunk.add_const(Value::Str(String::new().into()));
                            self.chunk.push(Op::LoadConst(c));
                        }
                        let at = self.chunk.push(Op::Print);
                        if self.in_report {
                            self.chunk.reports.push(at);
                        }
                        return;
                    }
                    if n == "assert_eq" {
                        let own = args.iter().any(|a| self.may_hold(a, &["eq", "debug"]));
                        for a in args {
                            self.compile_expr(a);
                        }
                        if own {
                            // It stops the program unless they are equal.
                            self.call_own("check", 2);
                            let yes = self.chunk.add_const(Value::Bool(true));
                            self.chunk.push(Op::LoadConst(yes));
                        }
                        self.chunk.push(Op::AssertEq);
                        return;
                    }
                    // Built-in `abs(x)` → branchless int / float abs.
                    if n == "abs" && args.len() == 1 && self.function_value(*name).is_none() {
                        self.compile_expr(&args[0]);
                        let abs = self.interner.intern("__abs");
                        self.chunk.push(Op::CallHost(abs, 1));
                        return;
                    }
                    // Built-in `len(x)`; only a free user `len` shadows it.
                    if n == "len" && args.len() == 1 && self.function_value(*name).is_none() {
                        self.compile_len(&args[0], *name);
                        return;
                    }
                    let call_name = *name;
                    if let Some(idx) =
                        self.ensure_trait_specialization(call_name, args)
                            .or_else(|| {
                                self.find_fn_idx_arity(
                                    call_name,
                                    None,
                                    Some(args.len()),
                                    Some(args),
                                )
                            })
                    {
                        let refs: Vec<&Expr> = args.iter().collect();
                        let MutArgs {
                            tests,
                            writebacks,
                            temps,
                        } = self.compile_mut_args(&refs, false);
                        self.emit_call_or_mut(idx as u16, narrow(args.len(), ARGS), writebacks);
                        self.note_lent(&refs);
                        self.test_handed_back(&tests);
                        self.store_place_temps(temps);
                        return;
                    }
                    let call: Vec<&Expr> = args.iter().collect();
                    if self.compile_own_method(*name, &call) {
                        return;
                    }
                    for a in args {
                        self.compile_expr(a);
                    }
                    self.push_bare_call(*name, narrow(args.len(), ARGS), expr.span());
                    return;
                }
                // `Type.method(...)` / `Alias.Type.method(...)` / `http.ok(...)` / `ecs.…`
                if let Expr::Field { base, field, .. } = callee.as_ref() {
                    if let Expr::Field {
                        base: mid,
                        field: type_name,
                        ..
                    } = base.as_ref()
                        && let Expr::Ident(ns, _) = mid.as_ref()
                        && self.is_module_name(*ns)
                    {
                        let owner = *type_name;
                        if self.is_type_owner(owner)
                            && let Some(idx) = self.find_fn_idx(*field, Some(owner))
                        {
                            self.emit_fn_call(idx, &args.iter().collect::<Vec<_>>(), false);
                            return;
                        }
                    }
                    if let Expr::Ident(ns, at) = base.as_ref() {
                        if self.is_module_name(*ns) {
                            let fname = *field;
                            if let Some(idx) =
                                self.find_fn_idx_arity(fname, None, Some(args.len()), Some(args))
                            {
                                self.emit_fn_call(idx, &args.iter().collect::<Vec<_>>(), false);
                                return;
                            }
                        }
                        let ns_name = self.interner.resolve(*ns);
                        if ns_name == "host" && self.find_local(*ns).is_none() {
                            let field_name = self.interner.resolve(*field).to_owned();
                            if self.compile_types_with(&field_name, args) {
                                return;
                            }
                            let ns_name = "host";
                            let qual_name = format!("{ns_name}.{field_name}");
                            for a in args {
                                self.compile_expr(a);
                            }
                            let qual = self.interner.intern(&qual_name);
                            self.chunk.host_calls.push((
                                qual,
                                expr.span(),
                                is_written(*at, expr.span()),
                            ));
                            let at = self
                                .chunk
                                .push(Op::CallHost(qual, narrow(args.len(), ARGS)));
                            if let Some(list) = args.first() {
                                self.note_open_store(at, list);
                            }
                            return;
                        }
                        // `Gui.new(...)` and `use std.gui.{Gui as Desk}` → `Desk.new(...)`.
                        let owner = *ns;
                        if self.names_type(*ns)
                            && let Some(idx) = self.find_fn_idx(*field, Some(owner))
                        {
                            self.emit_fn_call(idx, &args.iter().collect::<Vec<_>>(), false);
                            return;
                        }
                    }
                }
                // Dynamic callable (lambda / closure / first-class fn value).
                self.compile_expr(callee);
                for a in args {
                    self.compile_expr(a);
                }
                self.chunk.push(Op::CallValue(narrow(args.len(), ARGS)));
            }
            Expr::Slice {
                base, start, end, ..
            } => {
                self.compile_expr(base);
                self.compile_expr(start);
                self.compile_expr(end);
                self.chunk
                    .push(Op::CallHost(self.interner.intern("__slice"), 3));
            }
            Expr::Pipeline {
                base,
                method,
                free,
                args,
                ..
            } => {
                let names = (*method, free.unwrap_or(*method));
                let m = self.interner.resolve(*method).to_owned();
                if let Some((idx, with_receiver)) = self.chosen_overload(expr) {
                    let receiver = with_receiver.then_some(base.as_ref());
                    let call: Vec<&Expr> = receiver.into_iter().chain(args).collect();
                    if with_receiver && self.chunk.functions[idx].owner.is_none() {
                        let owners = self.possible_owners(base, *method, Some(idx), &call);
                        if !owners.is_empty() {
                            self.compile_dynamic_method(&call, *method, &owners, Some(idx));
                            return;
                        }
                    }
                    let route = with_receiver && Self::is_http_route_verb(&m);
                    self.emit_fn_call(idx, &call, route);
                    return;
                }
                // A type's own method wins over the pipeline stage or channel operation of
                // the same name. If the type is unknown, the receiver decides at run time.
                let owner = self.receiver_owner(base);
                let own = owner.is_some_and(|o| self.find_fn_idx(*method, Some(o)).is_some());
                if owner.is_none() && is_value_stage(&m, args.len()) && !self.has_builtin_type(base)
                {
                    let owners = self.owners_of_method(*method, args.len() + 1, Some(base));
                    if !owners.is_empty() {
                        let call: Vec<&Expr> = std::iter::once(base.as_ref()).chain(args).collect();
                        self.compile_dynamic_method(&call, *method, &owners, None);
                        return;
                    }
                }
                match if own { "" } else { m.as_str() } {
                    // Collection pipelines: lower to loops so `it` predicates/mappers work.
                    // (Host stubs previously ignored closures and returned the receiver.)
                    "keep" if args.len() == 1 => {
                        self.compile_pipeline_keep(base, &args[0]);
                    }
                    "map" if args.len() == 1 => {
                        self.compile_pipeline_map(base, &args[0]);
                    }
                    "group_by" if args.len() == 1 && self.means_builtin(base, names, 1) => {
                        self.compile_pipeline_group_by(base, &args[0]);
                    }
                    // `par_sum` and the others name the same loops; the C23 back end may split
                    // the ones that have no effects over several cores.
                    "reduce" | "par_reduce" if args.len() == 2 => {
                        let reduce = ReduceCombiner {
                            init: &args[0],
                            combiner: &args[1],
                        };
                        let kind = PipelineReduce::Reduce;
                        self.compile_pipeline_reduce(base, kind, None, Some(reduce));
                    }
                    "any" | "all" if args.len() <= 1 => {
                        let kind = PipelineReduce::named(&m).expect("a reduction");
                        self.compile_pipeline_reduce(base, kind, args.first(), None);
                    }
                    name if args.is_empty() && PipelineReduce::named(name).is_some() => {
                        let kind = PipelineReduce::named(name).expect("a reduction");
                        if matches!(kind, PipelineReduce::Sum | PipelineReduce::Product)
                            && self.sums_own(expr)
                        {
                            self.compile_own_sum(base, kind, expr);
                            return;
                        }
                        self.compile_pipeline_reduce(base, kind, None, None);
                    }
                    "send" if args.len() == 1 => {
                        self.compile_expr(base);
                        self.compile_expr(&args[0]);
                        self.chunk.push(Op::ChanSend);
                    }
                    "try_send" if args.len() == 1 => {
                        self.compile_expr(base);
                        self.compile_expr(&args[0]);
                        self.chunk.push(Op::ChanTrySend);
                    }
                    "recv" if args.is_empty() => {
                        self.compile_expr(base);
                        self.chunk.push(Op::ChanRecv);
                    }
                    "try_recv" if args.is_empty() => {
                        self.compile_expr(base);
                        self.chunk.push(Op::ChanTryRecv);
                    }
                    "close" if args.is_empty() => {
                        self.compile_expr(base);
                        self.chunk.push(Op::ChanClose);
                    }
                    "load" if args.is_empty() => {
                        self.compile_expr(base);
                        self.chunk.push(Op::SharedLoad);
                    }
                    // Scalar conversions — only when no type/UFCS method wins (e.g. IntCol.to_float).
                    "to_float" if args.is_empty() && self.means_builtin(base, names, 0) => {
                        self.compile_expr(base);
                        if self.is_open(base) && !self.in_own {
                            // What is no number stops the program.
                            let convert = self.interner.intern("__to_float");
                            self.chunk.push(Op::CallHost(convert, 1));
                        } else {
                            self.emit_to_float_top();
                        }
                    }
                    "to_int" if args.is_empty() && self.means_builtin(base, names, 0) => {
                        self.compile_expr(base);
                        let open = self.is_open(base) && !self.in_own;
                        let host = if open { "__to_int" } else { "sys_to_int" };
                        let host = self.interner.intern(host);
                        self.chunk.push(Op::CallHost(host, 1));
                    }
                    // Universal UFCS onto language builtins: `x.print()` ≡ `print(x)`,
                    // `a.assert_eq(b)`, `n.abs()`. User-defined free functions of the
                    // same name still win (resolved by the generic arm below).
                    "print" | "println" | "assert_eq" | "abs"
                        if !matches!(base.as_ref(), Expr::Ident(ns, _) if self.names_type(*ns))
                            && self.means_builtin(base, names, args.len()) =>
                    {
                        let mut call_args = Vec::with_capacity(args.len() + 1);
                        call_args.push(base.as_ref().clone());
                        call_args.extend(args.iter().cloned());
                        let call = Expr::Call {
                            callee: Box::new(Expr::Ident(*method, expr.span())),
                            args: call_args,
                            punning: false,
                            span: expr.span(),
                        };
                        self.compile_expr(&call);
                    }
                    _ => {
                        // `host.fn(args)` / `http.ok(...)` — namespace call, no receiver arg.
                        if let Expr::Ident(ns, at) = base.as_ref() {
                            let ns_name = self.interner.resolve(*ns);
                            if ns_name == "host" && self.find_local(*ns).is_none() {
                                if self.compile_types_with(&m, args) {
                                    return;
                                }
                                let ns_name = "host";
                                let qual_name = format!("{ns_name}.{m}");
                                for a in args {
                                    self.compile_expr(a);
                                }
                                let qual = self.interner.intern(&qual_name);
                                self.chunk.host_calls.push((
                                    qual,
                                    expr.span(),
                                    is_written(*at, expr.span()),
                                ));
                                let at = self
                                    .chunk
                                    .push(Op::CallHost(qual, narrow(args.len(), ARGS)));
                                if let Some(list) = args.first() {
                                    self.note_open_store(at, list);
                                }
                                return;
                            }
                            if self.is_module_name(*ns) {
                                let fname = *method;
                                if let Some(idx) = self.find_fn_idx_arity(
                                    fname,
                                    None,
                                    Some(args.len()),
                                    Some(args),
                                ) {
                                    self.emit_fn_call(idx, &args.iter().collect::<Vec<_>>(), false);
                                    return;
                                }
                            }
                            // `Gui.new` and `use std.gui.{Gui as Desk}` → `Desk.new`.
                            let owner = *ns;
                            if self.names_type(*ns)
                                && let Some(idx) = self.find_fn_idx(*method, Some(owner))
                            {
                                self.emit_fn_call(idx, &args.iter().collect::<Vec<_>>(), false);
                                return;
                            }
                        }
                        if let Expr::Field {
                            base: mid,
                            field: type_name,
                            ..
                        } = base.as_ref()
                            && let Expr::Ident(ns, _) = mid.as_ref()
                            && self.is_module_name(*ns)
                        {
                            let owner = *type_name;
                            if self.is_type_owner(owner)
                                && let Some(idx) = self.find_fn_idx(*method, Some(owner))
                            {
                                self.emit_fn_call(idx, &args.iter().collect::<Vec<_>>(), false);
                                return;
                            }
                        }
                        // Universal collection/string length is intrinsic when
                        // the receiver is not a known nominal type. This must
                        // precede UFCS fallback so an unconstrained `_`
                        // parameter cannot bind to an unrelated owner method
                        // such as `StrBuilder.len`.
                        if self.interner.resolve(*method) == "len"
                            && args.is_empty()
                            && self.receiver_owner(base).is_none()
                        {
                            self.compile_len(base, *method);
                            return;
                        }
                        let call: Vec<&Expr> = std::iter::once(base.as_ref()).chain(args).collect();
                        let resolved = self.resolve_ufcs(base, names, args.len());
                        if resolved.is_none() && self.compile_own_method(*method, &call) {
                            return;
                        }
                        let owners = self.possible_owners(base, *method, resolved, &call);
                        if !owners.is_empty() {
                            self.compile_dynamic_method(&call, *method, &owners, resolved);
                            return;
                        }
                        let route = Self::is_http_route_verb(self.interner.resolve(*method));
                        if let Some(idx) = resolved {
                            self.emit_fn_call(idx, &call, route);
                        } else if self.promises(base, *method) {
                            // No type of this program has the trait, so nobody can call this.
                            let span = expr.span();
                            self.compile_expr(&Expr::Panic {
                                message: None,
                                span,
                            });
                        } else {
                            self.compile_expr(base);
                            self.with_route_handler_args(route, |c| {
                                for a in args {
                                    c.compile_expr(a);
                                }
                            });
                            let arity = narrow(args.len() + 1, ARGS);
                            self.push_method_call(*method, *free, arity, expr.span());
                        }
                    }
                }
            }
            Expr::Field { base, field, .. } => {
                // `arr.len` / `str.len` — intrinsic length (no heap, no host.sys_* boilerplate),
                // unless the receiver is a struct that declares its own `len` field.
                if self.interner.resolve(*field) == "len" && !self.declares_field(base, *field) {
                    self.compile_expr(base);
                    let len = if self.is_open(base) {
                        "__field_len"
                    } else {
                        "__len"
                    };
                    let len = self.interner.intern(len);
                    self.chunk.push(Op::CallHost(len, 1));
                    return;
                }
                self.compile_expr(base);
                if let Some(off) = self.field_byte_offset(base, *field) {
                    // Annotate disasm with C-ABI offset while keeping GetField semantics.
                    self.chunk.note(
                        self.chunk.ops.len() as u32,
                        crate::bytecode::OptNoteKind::Fused,
                        format!("field off +{off}"),
                    );
                }
                self.chunk.push(Op::GetField(*field));
            }
            Expr::Index { base, index, span } => {
                if let Some(idx) = self.trait_method(base, "Index", "index") {
                    self.compile_expr(base);
                    self.compile_expr(index);
                    self.emit_trait_call(idx, 2, "Index");
                    return;
                }
                if self.is_open(base) && self.own_types("index") {
                    let plain = |c: &mut Self| _ = c.chunk.push(Op::IndexGet);
                    self.compile_own("at", &[base, index], plain);
                    return;
                }
                self.compile_expr(base);
                self.compile_expr(index);
                let key = super_frontend::meta::span_key(*span);
                // BCE: emit unchecked only when the optimizer recorded this span.
                if self.opt_meta.unchecked_index.contains(&key) {
                    self.chunk.push(Op::LoadSliceUnchecked);
                    self.chunk.note(
                        self.chunk.ops.len() as u32 - 1,
                        crate::bytecode::OptNoteKind::BoundsCheckElim,
                        "LoadSliceUnchecked",
                    );
                } else {
                    self.chunk.push(Op::IndexGet);
                }
            }
            Expr::Assign {
                op, target, value, ..
            } => {
                // `@hits += 1` and `@hits -= 1` on a shared atomic → SharedAdd
                if let (
                    AssignOp::With(sign @ (BinOp::Add | BinOp::Sub)),
                    Expr::Unary {
                        op: UnOp::MutRef,
                        expr,
                        ..
                    },
                ) = (op, target.as_ref())
                    && let Expr::Ident(name, _) = expr.as_ref()
                    && self.may_be_shared(expr)
                {
                    if let Some(slot) = self.find_local(*name) {
                        self.chunk.push(Op::LoadLocal(slot));
                    } else {
                        self.chunk.push(Op::LoadGlobal(*name));
                    }
                    self.compile_expr(value);
                    if *sign == BinOp::Sub {
                        self.chunk.push(Op::Neg);
                    }
                    self.chunk.push(Op::SharedAdd);
                    return;
                }
                let target = match target.as_ref() {
                    Expr::Unary {
                        op: UnOp::MutRef,
                        expr,
                        ..
                    } => expr,
                    _ => target,
                };
                if self.compile_own_assign(expr, op, target, value) {
                    return;
                }
                match target.as_ref() {
                    // `it` / `index` are keywords that lower to dedicated locals in `for`.
                    Expr::It(_) | Expr::IndexIdent(_) => {
                        let name = match target.as_ref() {
                            Expr::It(_) => self.interner.intern("it"),
                            _ => self.interner.intern("index"),
                        };
                        if let Some(combine) = compound_op(op) {
                            if let Some(slot) = self.find_local(name) {
                                self.chunk.push(Op::LoadLocal(slot));
                            } else {
                                self.chunk.push(Op::LoadGlobal(name));
                            }
                            self.compile_combined(target, value);
                            self.chunk.push(combine);
                            self.test_combined(expr);
                        } else {
                            self.compile_expr(value);
                        }
                        if let Some(slot) = self.find_local(name) {
                            self.chunk.push(Op::Dup);
                            self.chunk.push(Op::StoreLocal(slot));
                        } else {
                            self.chunk.push(Op::Dup);
                            self.chunk.push(Op::StoreGlobal(name));
                        }
                    }
                    Expr::Ident(name, _) => {
                        if let Some(combine) = compound_op(op) {
                            // `total += xs.sum()` adds after the loop over `xs`, so that the
                            // back end sees a sum. Another function may change a `state` meanwhile.
                            let late = self.find_local(*name).is_some()
                                && *op == AssignOp::With(BinOp::Add)
                                && self.is_number(target)
                                && reduces(value, self.interner)
                                && !names(value, *name);
                            if late {
                                self.compile_combined(target, value);
                            }
                            if let Some(slot) = self.find_local(*name) {
                                self.chunk.push(Op::LoadLocal(slot));
                            } else {
                                self.chunk.push(Op::LoadGlobal(*name));
                            }
                            if !late {
                                self.compile_combined(target, value);
                            }
                            self.chunk.push(combine);
                            self.test_combined(expr);
                        } else {
                            self.compile_expr(value);
                        }
                        if let Some(slot) = self.find_local(*name) {
                            self.chunk.push(Op::Dup);
                            self.chunk.push(Op::StoreLocal(slot));
                            self.hold(slot);
                        } else {
                            self.chunk.push(Op::Dup);
                            self.chunk.push(Op::StoreGlobal(*name));
                        }
                    }
                    Expr::Field { base, field, .. } => {
                        // The value may run code that changes the place it is stored into
                        // (`self.a = @self.next()`), so then it is computed first.
                        let combine = compound_op(op);
                        // `self.out += line` moves the text out of its field to append to it, so
                        // the base is loaded again for the store.
                        let grows = matches!(combine, Some(Op::Add)) && !self.is_number(target);
                        let known = combine.is_none().then_some(value.as_ref());
                        let at = (0, Part::Whole);
                        let tested = self.declared_for(target, at, known).is_some();
                        let quiet = only_reads(value) && !grows && !self.forks(value) && !tested;
                        let base = &self.settle_place(base, !quiet);
                        if quiet || combine.is_some() {
                            self.compile_expr(base);
                        }
                        if let Some(combine) = &combine {
                            if quiet {
                                self.chunk.push(Op::Dup);
                            }
                            self.chunk.push(Op::GetField(*field));
                            self.compile_combined(target, value);
                            self.chunk.push(combine.clone());
                            self.test_combined(expr);
                        } else {
                            self.compile_expr(value);
                        }
                        if !quiet {
                            if tested {
                                let place = Expr::Field {
                                    base: Box::new(base.clone()),
                                    field: *field,
                                    span: target.span(),
                                };
                                self.test_result(&place, combine.as_ref(), known);
                            }
                            let tmp = self.alloc_anon();
                            self.chunk.push(Op::StoreLocal(tmp));
                            self.compile_expr(base);
                            self.chunk.push(Op::LoadLocal(tmp));
                        }
                        self.chunk.push(Op::SetField(*field));
                        // Write the updated aggregate back through the full place path
                        // (`b.f =`, `w.bodies[i].f =`, `@w.bodies[i].f =`, …). Ident-only
                        // writeback left indexed/field bases as silent no-ops.
                        if self.place_root_ident(base).is_some() {
                            self.chunk.push(Op::Dup);
                            self.store_back_place(base);
                        }
                    }
                    Expr::Index { base, index, span } => {
                        let combine = compound_op(op);
                        let known = combine.is_none().then_some(value.as_ref());
                        let at = (0, Part::Whole);
                        let tested = self.declared_for(target, at, known).is_some();
                        let quiet = only_reads(value);
                        let base = &self.settle_place(base, !quiet || tested);
                        let idx_slot = self.alloc_anon();
                        self.compile_expr(index);
                        self.chunk.push(Op::StoreLocal(idx_slot));

                        let key = super_frontend::meta::span_key(*span);
                        let unchecked = self.opt_meta.unchecked_index.contains(&key);
                        let set_op = if unchecked {
                            Op::StoreSliceUnchecked
                        } else {
                            Op::IndexSet
                        };

                        if quiet && combine.is_none() && !self.forks(value) && !tested {
                            self.compile_expr(base);
                            self.chunk.push(Op::LoadLocal(idx_slot));
                            self.compile_expr(value);
                        } else {
                            if let Some(combine) = &combine {
                                self.compile_expr(base);
                                self.chunk.push(Op::LoadLocal(idx_slot));
                                self.chunk.push(if unchecked {
                                    Op::LoadSliceUnchecked
                                } else {
                                    Op::IndexGet
                                });
                                self.compile_combined(target, value);
                                self.chunk.push(combine.clone());
                                self.test_combined(expr);
                            } else {
                                self.compile_expr(value);
                            }
                            if tested {
                                let place = Expr::Index {
                                    base: Box::new(base.clone()),
                                    index: index.clone(),
                                    span: *span,
                                };
                                self.test_result(&place, combine.as_ref(), known);
                            }
                            let val_slot = self.alloc_anon();
                            self.chunk.push(Op::StoreLocal(val_slot));
                            self.compile_expr(base);
                            self.chunk.push(Op::LoadLocal(idx_slot));
                            self.chunk.push(Op::LoadLocal(val_slot));
                        }
                        let at = self.chunk.push(set_op);
                        self.note_open_store(at, base);
                        if self.place_root_ident(base).is_some() {
                            self.chunk.push(Op::Dup);
                            self.store_back_place(base);
                        }
                    }
                    _ => {
                        self.compile_expr(value);
                    }
                }
            }
            Expr::Array(elems, _) => {
                for e in elems {
                    self.compile_expr(e);
                }
                self.chunk.push(Op::MakeArray(elems.len() as u32));
            }
            Expr::ArrayRepeat { value, len, span } => {
                // Always lower `[val; N]` through `host.sys_arr_new` so C-AOT gets
                // dense `f64`/`i64` stack storage (`kind=1/2`) — never boxed SuperVal
                // item arrays from MakeArray, which kill dense peeps / auto-vectorization.
                let host = self.interner.intern("host");
                let fname = self.interner.intern("sys_arr_new");
                self.compile_expr(&Expr::Call {
                    callee: Box::new(Expr::Field {
                        base: Box::new(Expr::Ident(host, *span)),
                        field: fname,
                        span: *span,
                    }),
                    args: vec![len.as_ref().clone(), value.as_ref().clone()],
                    punning: false,
                    span: *span,
                });
            }
            Expr::Ternary {
                cond,
                then_expr,
                else_expr,
                ..
            } => {
                self.compile_expr(cond);
                let jf = self.chunk.push(Op::JumpIfFalse(0));
                self.compile_expr(then_expr);
                let jend = self.chunk.push(Op::Jump(0));
                let else_pc = self.chunk.ops.len() as u32;
                self.chunk.patch_jump(jf, else_pc);
                self.compile_expr(else_expr);
                let end = self.chunk.ops.len() as u32;
                self.chunk.patch_jump(jend, end);
            }
            Expr::Map(entries, _) => {
                for e in entries {
                    match &e.key {
                        MapKey::Ident(s) | MapKey::String(s) => {
                            let text = self.interner.resolve(*s).to_owned();
                            let c = self.chunk.add_const(Value::Str(text.into()));
                            self.chunk.push(Op::LoadConst(c));
                        }
                        MapKey::Expr(ex) => self.compile_expr(ex),
                    }
                    self.compile_expr(&e.value);
                }
                // Maps are not escape-classified sites (structs/records only); Auto region.
                self.chunk.push(Op::MakeMap(entries.len() as u32));
            }
            Expr::Record(fields, _)
            | Expr::InferredStruct { fields, .. }
            | Expr::StructLit { fields, .. } => {
                let name = match expr {
                    Expr::StructLit { name, .. } => *name,
                    Expr::InferredStruct { .. } => hint.or_else(|| self.expected_struct(expr)),
                    _ => None,
                };
                // Prefer C-ABI layout order from sema when the struct type is known.
                let ordered: Vec<&RecordField> = if let Some(sym) = name {
                    if let Some(tid) = self.typed.structs.get(&sym) {
                        if let TypeKind::Struct { fields: layout, .. } =
                            self.typed.types.get_type(*tid)
                        {
                            let mut by_name: HashMap<SymId, &RecordField> = HashMap::new();
                            for f in fields {
                                if let Some(n) = f.name {
                                    by_name.insert(n, f);
                                }
                            }
                            let mut out = Vec::with_capacity(layout.len());
                            for lf in layout {
                                if let Some(f) = by_name.remove(&lf.name) {
                                    out.push(f);
                                }
                            }
                            // Keep any extra/punning fields not in the layout.
                            for f in fields {
                                if let Some(n) = f.name {
                                    if by_name.contains_key(&n) {
                                        out.push(f);
                                    }
                                } else {
                                    out.push(f);
                                }
                            }
                            out
                        } else {
                            fields.iter().collect()
                        }
                    } else {
                        fields.iter().collect()
                    }
                } else {
                    fields.iter().collect()
                };
                let defaults = name.and_then(|sym| self.field_defaults.get(&sym).cloned());
                let mut extra = 0u16;
                for f in &ordered {
                    let key = f
                        .name
                        .map(|n| self.interner.resolve(n).to_owned())
                        .unwrap_or_else(|| "field".into());
                    let c = self.chunk.add_const(Value::Str(key.into()));
                    self.chunk.push(Op::LoadConst(c));
                    self.compile_expr(&f.value);
                }
                if let Some(defaults) = defaults {
                    for (fname, expr) in defaults {
                        if ordered.iter().any(|f| f.name == Some(fname)) {
                            continue;
                        }
                        let key = self.interner.resolve(fname).to_owned();
                        let c = self.chunk.add_const(Value::Str(key.into()));
                        self.chunk.push(Op::LoadConst(c));
                        self.compile_default(&expr);
                        extra += 1;
                    }
                }
                let pc = self.chunk.push(Op::MakeStruct(
                    name,
                    narrow(ordered.len() + usize::from(extra), "fields"),
                ));
                self.tag_escape_birth(pc);
            }
            Expr::Range { start, end, .. } => {
                self.compile_expr(start);
                self.compile_expr(end);
                self.chunk.push(Op::MakeRange);
            }
            Expr::If {
                cond,
                then_block,
                else_block,
                ..
            } => {
                self.compile_expr(cond);
                let jf = self.chunk.push(Op::JumpIfFalse(0));
                self.compile_block_value(then_block);
                let jend = self.chunk.push(Op::Jump(0));
                let else_pc = self.chunk.ops.len() as u32;
                self.chunk.patch_jump(jf, else_pc);
                if let Some(eb) = else_block {
                    self.compile_block_value(eb);
                } else {
                    let c = self.chunk.add_const(Value::Null);
                    self.chunk.push(Op::LoadConst(c));
                }
                let end = self.chunk.ops.len() as u32;
                self.chunk.patch_jump(jend, end);
            }
            Expr::Block(b) => {
                self.compile_block_value(b);
            }
            Expr::Or { left, right, .. } => {
                // Stack discipline:
                //   left; Dup; IsAbsent; JumpIfFalse(keep)
                //   absent: Pop; Pop; right; Jump(end)
                //   keep:   Pop          // drop Dup, leave original left
                self.compile_expr(left);
                self.chunk.push(Op::Dup);
                self.chunk.push(Op::IsAbsent);
                let jf = self.chunk.push(Op::JumpIfFalse(0)); // present → keep left
                self.chunk.push(Op::Pop); // drop Dup copy
                self.chunk.push(Op::Pop); // drop absent left
                self.compile_expr(right);
                let jend = self.chunk.push(Op::Jump(0));
                let keep = self.chunk.ops.len() as u32;
                self.chunk.patch_jump(jf, keep);
                self.chunk.push(Op::Pop); // drop Dup; original left remains
                let end = self.chunk.ops.len() as u32;
                self.chunk.patch_jump(jend, end);
            }
            Expr::OrErr { left, body, .. } => {
                self.compile_expr(left);
                self.chunk.push(Op::Dup);
                let is_err_host = self.interner.intern("__is_err");
                self.chunk.push(Op::CallHost(is_err_host, 1));
                let jf = self.chunk.push(Op::JumpIfFalse(0));
                // Stack holds the error. Bind its text to `err`, then yield the handler value.
                let err_text = self.interner.intern("__err_text");
                self.chunk.push(Op::CallHost(err_text, 1));
                let err_name = self.interner.intern("err");
                let outer = self.shadow([err_name]);
                let err_slot = self.alloc_local(err_name);
                self.chunk.push(Op::StoreLocal(err_slot));
                self.compile_block_value(body);
                self.unshadow(outer);
                let jend = self.chunk.push(Op::Jump(0));
                let ok = self.chunk.ops.len() as u32;
                self.chunk.patch_jump(jf, ok);
                self.chunk.push(Op::OrElse);
                let end = self.chunk.ops.len() as u32;
                self.chunk.patch_jump(jend, end);
            }
            Expr::Await(inner, _) => {
                self.compile_expr(inner);
                self.chunk.push(Op::Await);
            }
            Expr::Spawn { body, .. } => {
                let thunk = self.compile_spawn_thunk(body);
                self.chunk.push(Op::Spawn(thunk));
            }
            Expr::Chan { capacity, .. } => {
                self.compile_expr(capacity);
                self.chunk.push(Op::ChanNew);
            }
            Expr::Shared { value, .. } => {
                self.compile_expr(value);
                self.chunk.push(Op::SharedNew);
            }
            Expr::Duration { value, unit, .. } => {
                if let (DurationUnit::Ns, Expr::Int(ns, _)) = (unit, value.as_ref()) {
                    let c = self.chunk.add_const(Value::Duration(*ns));
                    self.chunk.push(Op::LoadConst(c));
                    return;
                }
                self.compile_expr(value);
                let tag = match unit {
                    DurationUnit::Ms => 0,
                    DurationUnit::Us => 1,
                    DurationUnit::S => 2,
                    DurationUnit::Ns => 3,
                };
                self.chunk.push(Op::MakeDuration(tag));
            }
            Expr::NamedVariant {
                sum, variant, args, ..
            } => {
                self.compile_named_variant(*sum, *variant, args);
            }
            Expr::Quote { .. }
            | Expr::Splice { .. }
            | Expr::ComptimeRef { .. }
            | Expr::ComptimeBlock { .. }
            | Expr::ComptimeIf { .. }
            | Expr::ComptimeEach { .. }
            | Expr::GoalType(_)
            | Expr::ComptimeField { .. } => {
                unreachable!("compile-time code is replaced before a program is compiled")
            }
            Expr::Lambda {
                params,
                body,
                captures,
                span,
                ..
            } => {
                let caps = if captures.is_empty() {
                    self.discover_captures(params, body.as_ref(), *span)
                } else {
                    captures.clone()
                };
                let idx = self.compile_lambda_fn(
                    (None, *span),
                    params,
                    body.as_ref(),
                    &caps,
                    self.compiling_route_handler_arg,
                );
                for cap in &caps {
                    if let Some(slot) = self.find_local(cap.name) {
                        self.chunk.push(Op::LoadLocal(slot));
                    } else {
                        self.chunk.push(Op::LoadGlobal(cap.name));
                    }
                }
                if caps.is_empty() {
                    self.chunk.push(Op::MakeFn(idx));
                } else {
                    self.chunk
                        .push(Op::MakeClosure(idx, narrow(caps.len(), PARAMS)));
                }
            }
            Expr::Panic { message, .. } => {
                self.compile_panic_msg(message.as_deref());
                self.chunk.push(Op::Panic);
            }
            // Sema rejects unexpanded macro calls; keep the stack balanced anyway.
            Expr::MacroCall(_) => {
                let c = self.chunk.add_const(Value::Optional(None));
                self.chunk.push(Op::LoadConst(c));
            }
        }
    }

    fn discover_captures(&self, params: &[Param], body: &FnBody, span: Span) -> Vec<LambdaCapture> {
        let mentioned = super_frontend::modules::mentioned_names(body, self.interner);
        let locals = self.locals.iter().flatten().map(|(name, _)| *name);
        let mut names: Vec<SymId> = locals
            .filter(|name| {
                !params.iter().any(|p| p.name == *name)
                    && mentioned.contains(self.interner.resolve(*name))
            })
            .collect();
        names.sort_unstable();
        names.dedup();
        let capture = |name| LambdaCapture {
            name,
            mutable: false,
            span,
        };
        names.into_iter().map(capture).collect()
    }

    /// Reserve a chunk function for `|params| body` and queue the body for
    /// out-of-line emission. Capture names become leading locals; CallValue
    /// seeds the env then pops user args. Bodies are not inlined into the
    /// caller so C23 `fn_range` stays a contiguous `[entry, next.entry)`.
    fn compile_lambda_fn(
        &mut self,
        (name, at): (Option<SymId>, Span),
        params: &[Param],
        body: &FnBody,
        captures: &[LambdaCapture],
        request_scoped: bool,
    ) -> u16 {
        let name = name.unwrap_or_else(|| {
            self.interner
                .intern(&format!("__lambda_{}", self.chunk.functions.len()))
        });
        let idx = narrow(self.chunk.functions.len(), "functions");
        // Layout: [capture0.., param0..]; CallValue seeds env then pops user args.
        self.chunk.functions.push(FunctionChunk {
            name,
            owner: None,
            arity: narrow(params.len() + captures.len(), PARAMS),
            local_count: narrow(params.len() + captures.len(), PARAMS),
            entry: 0,
            param_names: {
                let mut names = captures.iter().map(|c| c.name).collect::<Vec<_>>();
                names.extend(params.iter().map(|p| p.name));
                names
            },
            mut_params: {
                let mut m = captures.iter().map(|c| c.mutable).collect::<Vec<_>>();
                m.extend(params.iter().map(|p| p.mutable));
                m
            },
            always_inline: false,
            live_intervals: Vec::new(),
            param_tags: vec![CTag::Dyn; params.len() + captures.len()],
            row_params: vec![],
            local_tags: vec![CTag::Dyn; params.len() + captures.len()],
            ret_tag: CTag::Dyn,
            drops: false,
            captures: None,
        });
        let key = super_frontend::meta::span_key(at);
        let tests = match self.typed.taken_by_step.contains_key(&key) {
            true => None,
            false => self.typed.taken_by_lambda.get(&key).cloned(),
        };
        self.pending_lambdas.push(PendingLambda {
            idx,
            tests: tests.unwrap_or_default(),
            params: params.to_vec(),
            body: body.clone(),
            captures: captures.to_vec(),
            request_scoped,
        });
        idx
    }

    fn is_http_route_verb(name: &str) -> bool {
        matches!(
            name,
            "get"
                | "post"
                | "put"
                | "patch"
                | "delete"
                | "head"
                | "options"
                | "route"
                | "connect"
                | "trace"
        )
    }

    fn with_route_handler_args<R>(&mut self, route: bool, f: impl FnOnce(&mut Self) -> R) -> R {
        let saved = self.compiling_route_handler_arg;
        if route {
            self.compiling_route_handler_arg = true;
        }
        let out = f(self);
        self.compiling_route_handler_arg = saved;
        out
    }

    /// `"hello {name}"`: a chain of joins, left to right.
    fn compile_text(&mut self, parts: &[Expr]) {
        // A literal in front makes the first join one of text, so a lone hole turns into text.
        if !matches!(parts.first(), Some(Expr::String(..))) {
            let empty = self.chunk.add_const(Value::Str(String::new().into()));
            self.chunk.push(Op::LoadConst(empty));
        }
        for (at, part) in parts.iter().enumerate() {
            self.compile_expr(part);
            if !matches!(part, Expr::String(..)) {
                self.promote_display(part);
            } else if at == 0 {
                continue;
            }
            self.chunk.push(Op::Add);
        }
    }

    fn alloc_local(&mut self, name: SymId) -> u16 {
        if let Some(slot) = self.locals.last().and_then(|m| m.get(&name).copied()) {
            return slot;
        }
        if let Some(slot) = self.left_names.last_mut().and_then(|m| m.remove(&name)) {
            self.locals.last_mut().unwrap().insert(name, slot);
            return slot;
        }
        // Prefer a recycled slot from a prior scope in this function, else bump.
        let slot = if let Some(s) = self.free_regs.pop() {
            self.chunk.note(
                self.chunk.ops.len() as u32,
                crate::bytecode::OptNoteKind::RegRecycle,
                format!("reuse r{s} for {}", self.interner.resolve(name)),
            );
            self.local_count = self.local_count.max(s.saturating_add(1));
            s
        } else {
            let s = self.local_count;
            self.local_count = narrow(usize::from(s) + 1, "local variables");
            s
        };
        self.locals.last_mut().unwrap().insert(name, slot);
        slot
    }

    fn find_local(&self, name: SymId) -> Option<u16> {
        for scope in self.locals.iter().rev() {
            if let Some(&s) = scope.get(&name) {
                return Some(s);
            }
        }
        None
    }

    fn push_scope(&mut self) {
        self.locals.push(HashMap::new());
        self.left_names.push(HashMap::new());
        self.local_types.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        if let Some(scope) = self.locals.pop() {
            // Free registers whose live range ended with this scope.
            let left = self.left_names.pop().unwrap_or_default();
            for slot in scope.values().chain(left.values()) {
                if !self.free_regs.contains(slot) {
                    self.free_regs.push(*slot);
                }
            }
        }
        self.local_types.pop();
    }

    fn seed_binding_type(&mut self, b: &Binding) {
        // `x = y` again: `x` keeps its type. One that may hold values of several types has none,
        // whichever of them comes last in the source.
        if self.find_local(b.name).is_some() {
            return;
        }
        let mut seeded = false;
        if let Some(te) = &b.ty {
            if let Some(tid) = self.resolve_param_type(te) {
                self.set_local_type(b.name, tid);
            }
            seeded = true;
        }
        let pipe = match &b.value {
            Expr::Unary {
                op: UnOp::MutRef,
                expr,
                ..
            } => expr.as_ref(),
            other => other,
        };
        if !seeded
            && let Expr::Pipeline { base, method, .. } = pipe
            && self.interner.resolve(*method) == "new"
            && let Expr::Ident(ns, _) = base.as_ref()
            && let Some(tid) = self.typed.structs.get(ns)
        {
            self.set_local_type(b.name, *tid);
            seeded = true;
        }
        if !seeded && let Some(tid) = self.type_of_expr(&b.value) {
            self.set_local_type(b.name, tid);
        }
    }

    /// What runs for each element: an expression, or a function that gets the locals `takes`.
    fn compile_step(&mut self, step: &Expr, takes: &[&str]) {
        if !super_frontend::walk::may_be_function(step) {
            return self.compile_expr(step);
        }
        let key = super_frontend::meta::span_key(step.span());
        let tests = self.typed.taken_by_step.get(&key).cloned();
        let test_at = |at: usize| tests.as_ref().and_then(|tests| *tests.get(at)?);
        let ty = self.type_of_expr(step);
        let function = matches!(step, Expr::Lambda { .. })
            || ty.is_some_and(|ty| matches!(self.typed.types.get_type(ty), TypeKind::Func { .. }));
        let named = matches!(step, Expr::Lambda { .. } | Expr::Ident(..));
        if !function || !named {
            // Only the value itself can tell whether it is a function.
            let open = !function && self.is_open(step);
            self.compile_expr(step);
            if !function && !open {
                return;
            }
            let value = open.then(|| {
                self.chunk.push(Op::IsFn);
                self.chunk.push(Op::JumpIfFalse(0))
            });
            for (at, name) in takes.iter().enumerate() {
                let name = self.interner.intern(name);
                let slot = self.find_local(name).expect("the loop binds it");
                self.chunk.push(Op::LoadLocal(slot));
                if let Some(test) = test_at(at) {
                    self.emit_test(test);
                }
            }
            self.chunk.push(Op::CallValue(narrow(takes.len(), ARGS)));
            if let Some(value) = value {
                let next = self.chunk.ops.len() as u32;
                self.chunk.patch_jump(value, next);
            }
            return;
        }
        let at = generated_at(step);
        let mut args = Vec::with_capacity(takes.len());
        for (number, name) in takes.iter().enumerate() {
            let name = self.interner.intern(name);
            let Some(test) = test_at(number) else {
                args.push(Expr::Ident(name, at));
                continue;
            };
            let slot = self.find_local(name).expect("the loop binds it");
            self.chunk.push(Op::LoadLocal(slot));
            self.emit_test(test);
            let slot = self.alloc_anon();
            self.chunk.push(Op::StoreLocal(slot));
            args.push(self.slot_expr(slot, step));
        }
        let call = Expr::Call {
            callee: Box::new(step.clone()),
            args,
            punning: false,
            span: at,
        };
        self.compile_expr(&call);
    }

    /// `xs.keep(pred)` → new array of elements where `pred` (may use `it`) is true.
    fn compile_pipeline_keep(&mut self, base: &Expr, pred: &Expr) {
        let out = self.alloc_anon();
        // MakeArray(0) is a growable boxed array on both VM and C23 (not a null const).
        self.chunk.push(Op::MakeArray(0));
        self.chunk.push(Op::StoreLocal(out));
        let source = self.compile_source(base);
        let push = self.interner.intern("sys_arr_push");
        self.compile_each(source, &[], None, |c, it| {
            c.compile_step(pred, &["it"]);
            let skip = c.chunk.push(Op::JumpIfFalse(0));
            c.chunk.push(Op::LoadLocal(out));
            c.chunk.push(Op::LoadLocal(it));
            c.chunk.push(Op::CallHost(push, 2));
            c.chunk.push(Op::StoreLocal(out));
            let next = c.chunk.ops.len() as u32;
            c.chunk.patch_jump(skip, next);
        });
        self.chunk.push(Op::LoadLocal(out));
    }

    /// `xs.group_by(key)` → a map from the text of each key to its elements, in order.
    /// Keys and elements are gathered in two arrays first, so grouping stays linear.
    fn compile_pipeline_group_by(&mut self, base: &Expr, key: &Expr) {
        let keys = self.alloc_anon();
        let items = self.alloc_anon();
        for slot in [keys, items] {
            self.chunk.push(Op::MakeArray(0));
            self.chunk.push(Op::StoreLocal(slot));
        }
        let source = self.compile_source(base);
        let push = self.interner.intern("sys_arr_push");
        self.compile_each(source, &[], None, |c, it| {
            c.chunk.push(Op::LoadLocal(keys));
            c.compile_step(key, &["it"]);
            c.promote_display(key);
            c.chunk.push(Op::CallHost(push, 2));
            c.chunk.push(Op::StoreLocal(keys));
            c.chunk.push(Op::LoadLocal(items));
            c.chunk.push(Op::LoadLocal(it));
            c.chunk.push(Op::CallHost(push, 2));
            c.chunk.push(Op::StoreLocal(items));
        });
        self.chunk.push(Op::LoadLocal(keys));
        self.chunk.push(Op::LoadLocal(items));
        let group = self.interner.intern("__group");
        self.chunk.push(Op::CallHost(group, 2));
    }

    /// `left && right` / `left || right`: the right side runs only when the left side does
    /// not already decide the result.
    fn compile_logical(&mut self, and: bool, left: &Expr, right: &Expr) {
        self.compile_expr(left);
        let skip = self.chunk.push(if and {
            Op::JumpIfFalse(0)
        } else {
            Op::JumpIfTrue(0)
        });
        self.compile_expr(right);
        let first = skip as usize + 1;
        // `x != none && x > 1`: where `x` is `none`, there is nothing to compare.
        let orders = !asks_none(left) && self.has_known_orders(right);
        let harmless = |op: &Op| match op {
            Op::Lt | Op::Le | Op::Gt | Op::Ge => orders,
            _ => matches!(
                op,
                Op::LoadConst(_)
                    | Op::LoadLocal(_)
                    | Op::Eq
                    | Op::Ne
                    | Op::Not
                    | Op::And
                    | Op::OrLog
                    | Op::Nop
            ),
        };
        if self.chunk.ops[first..].iter().all(harmless) {
            // Nothing on the right can fail or have an effect: evaluate it without a branch.
            self.chunk.ops[skip as usize] = Op::Nop;
            self.chunk.push(if and { Op::And } else { Op::OrLog });
            return;
        }
        // With a jump inside, the last op need not have produced the value.
        let straight = !self.chunk.ops[first..]
            .iter()
            .any(|op| matches!(op, Op::Jump(_) | Op::JumpIfFalse(_) | Op::JumpIfTrue(_)));
        let is_bool = straight
            && matches!(
                self.chunk.ops.last(),
                Some(
                    Op::Eq
                        | Op::Ne
                        | Op::Lt
                        | Op::Le
                        | Op::Gt
                        | Op::Ge
                        | Op::Not
                        | Op::And
                        | Op::OrLog
                )
            );
        if !is_bool {
            self.chunk.push(Op::Not);
            self.chunk.push(Op::Not);
        }
        let end_jump = self.chunk.push(Op::Jump(0));
        let decided = self.chunk.ops.len() as u32;
        self.chunk.patch_jump(skip, decided);
        let c = self.chunk.add_const(Value::Bool(!and));
        self.chunk.push(Op::LoadConst(c));
        let end = self.chunk.ops.len() as u32;
        self.chunk.patch_jump(end_jump, end);
    }

    /// Whether the types of `cond` say that each `<` in it has an answer.
    fn has_known_orders(&self, cond: &Expr) -> bool {
        match cond {
            Expr::Unary { expr, .. } => self.has_known_orders(expr),
            Expr::Binary {
                op, left, right, ..
            } => {
                let orders = matches!(op, BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge);
                [left, right].into_iter().all(|side| {
                    self.has_known_orders(side) && (!orders || self.has_scalar_type(side))
                })
            }
            _ => true,
        }
    }

    fn has_scalar_type(&self, expr: &Expr) -> bool {
        use TypeKind::*;
        let ty = self.type_of_expr(expr);
        ty.map_or(matches!(expr, Expr::Int(..) | Expr::Float(..)), |ty| {
            matches!(
                self.typed.types.get_type(ty),
                I8 | I16 | I32 | I64 | I128 | U8 | U16 | U32 | U64 | F32 | F64 | Str
            )
        })
    }

    /// Every `(owner, function)` that declares `method` with `arity` parameters, `self` included.
    fn owners_of_method(
        &self,
        method: SymId,
        arity: usize,
        receiver: Option<&Expr>,
    ) -> Vec<(SymId, usize)> {
        self.chunk
            .functions
            .iter()
            .enumerate()
            .filter(|(i, f)| {
                f.name == method && f.arity as usize == arity && self.method_has_self_receiver(*i)
            })
            .filter(|(i, _)| !receiver.is_some_and(|on| self.is_out_of_reach(*i, on)))
            .filter_map(|(i, f)| f.owner.map(|owner| (owner, i)))
            .collect()
    }

    /// Is `idx` a method that is private in another file than `receiver.method()`, where nothing
    /// says which type `receiver` has?
    fn is_out_of_reach(&self, idx: usize, receiver: &Expr) -> bool {
        let at = receiver.span();
        self.private_fns
            .get(&idx)
            .is_some_and(|file| *file != at.file_index())
            && self
                .typed
                .strangers
                .contains(&super_frontend::meta::span_key(at))
    }

    /// `len(value)` and `value.len()`. A type may declare a `len` of its own; `name` is that word.
    fn compile_len(&mut self, value: &Expr, name: SymId) {
        let own = self.receiver_owner(value);
        let own = own.and_then(|owner| self.find_fn_idx(name, Some(owner)));
        if let Some(idx) = own {
            return self.emit_fn_call(idx, &[value], false);
        }
        let len = self.interner.intern("__len");
        let owners = if self.receiver_owner(value).is_some() || self.has_builtin_type(value) {
            Vec::new()
        } else {
            let mut owners = self.owners_of_method(name, 1, Some(value));
            owners.retain(|(owner, _)| !self.interner.resolve(*owner).starts_with("__"));
            owners
        };
        self.compile_expr(value);
        if owners.is_empty() {
            self.chunk.push(Op::CallHost(len, 1));
            return;
        }
        let slot = self.alloc_anon();
        self.chunk.push(Op::StoreLocal(slot));
        self.chunk.push(Op::LoadLocal(slot));
        let bare = self.interner.intern("__bare");
        self.chunk.push(Op::CallHost(bare, 1));
        let named = self.chunk.push(Op::JumpIfFalse(0));
        self.chunk.push(Op::LoadLocal(slot));
        self.chunk.push(Op::CallHost(len, 1));
        let done = self.chunk.push(Op::Jump(0));
        let here = self.chunk.ops.len() as u32;
        self.chunk.patch_jump(named, here);
        self.chunk.push(Op::LoadLocal(slot));
        let own_len = self.own_len();
        self.chunk.push(Op::Call(own_len, 1));
        let end = self.chunk.ops.len() as u32;
        self.chunk.patch_jump(done, end);
    }

    /// The function that finds the type whose `len` a value of unknown type needs. The program
    /// has one of them, however often it asks.
    fn own_len(&mut self) -> u16 {
        if let Some(idx) = self.own_len {
            return idx;
        }
        let idx = narrow(self.chunk.functions.len(), "functions");
        let value = self.interner.intern("value");
        self.chunk.functions.push(FunctionChunk {
            name: self.interner.intern("__own_len"),
            owner: None,
            arity: 1,
            local_count: 1,
            entry: 0,
            param_names: vec![value],
            mut_params: vec![false],
            always_inline: false,
            live_intervals: Vec::new(),
            param_tags: vec![CTag::Dyn],
            row_params: vec![],
            local_tags: vec![CTag::Dyn],
            ret_tag: CTag::Dyn,
            drops: false,
            captures: None,
        });
        self.own_len = Some(idx);
        self.own_len_pending = true;
        idx
    }

    fn emit_own_len(&mut self) {
        let idx = self.own_len.expect("called for");
        self.chunk.functions[idx as usize].entry = self.chunk.ops.len() as u32;
        self.push_scope();
        let saved_count = std::mem::take(&mut self.local_count);
        let saved_free = std::mem::take(&mut self.free_regs);
        let value = self.interner.intern("value");
        let slot = self.alloc_local(value);
        let outer = self.enter_function(std::iter::once(false));
        let len = self.interner.intern("len");
        let is_a = self.interner.intern("__is_a");
        for (owner, idx) in self.owners_of_method(len, 1, None) {
            let owner = self.interner.resolve(owner).to_string();
            if owner.starts_with("__") {
                continue;
            }
            self.chunk.push(Op::LoadLocal(slot));
            let owner = self.chunk.add_const(Value::Str(owner.into()));
            self.chunk.push(Op::LoadConst(owner));
            self.chunk.push(Op::CallHost(is_a, 2));
            let next = self.chunk.push(Op::JumpIfFalse(0));
            self.call_with_slots(idx, &[], &[slot], &[]);
            self.push_return();
            let here = self.chunk.ops.len() as u32;
            self.chunk.patch_jump(next, here);
        }
        // A type without one: this stops the program.
        self.chunk.push(Op::LoadLocal(slot));
        let len = self.interner.intern("__len");
        self.chunk.push(Op::CallHost(len, 1));
        self.push_return();
        self.leave_frame(outer);
        self.chunk.functions[idx as usize].local_count = self.local_count.max(1);
        self.pop_scope();
        self.free_regs = saved_free;
        self.local_count = saved_count;
    }

    /// `byte_at(s, i) => host.sys_byte_at(s, i)` costs a call for every byte of a text. A call of
    /// such a function calls the host function itself, which always gives an integer.
    fn see_through_wrappers(&self, chunk: &mut Chunk) {
        let wrapped = |f: &FunctionChunk| {
            let arity = usize::from(f.arity);
            let ops = chunk.ops.get(f.entry as usize..)?;
            let mut loads = ops.get(..arity)?.iter().enumerate();
            if !loads.all(|(i, op)| matches!(op, Op::LoadLocal(slot) if usize::from(*slot) == i)) {
                return None;
            }
            let (Op::CallHost(name, args), Op::Hold(Held::Int, _), Op::Return) =
                (ops.get(arity)?, ops.get(arity + 1)?, ops.get(arity + 2)?)
            else {
                return None;
            };
            let known = matches!(
                self.interner.resolve(*name),
                "host.sys_byte_at" | "host.sys_byte_len"
            );
            (known && *args == f.arity).then_some(Op::CallHost(*name, *args))
        };
        let wrapped: Vec<Option<Op>> = chunk.functions.iter().map(wrapped).collect();
        for op in &mut chunk.ops {
            if let Op::Call(to, _) = op
                && let Some(Some(host)) = wrapped.get(usize::from(*to))
            {
                *op = host.clone();
            }
        }
    }

    /// The finished chunk. A small function that can reach itself through others is no longer one
    /// to be put in place of its calls.
    fn finish(&mut self) -> Chunk {
        let mut chunk = std::mem::take(&mut self.chunk);
        chunk.declared_fields = self.declared_fields();
        self.see_through_wrappers(&mut chunk);
        let mut starts: Vec<(usize, usize)> = (chunk.functions.iter().enumerate())
            .map(|(i, f)| (f.entry as usize, i))
            .collect();
        starts.sort_unstable();
        let mut calls = vec![Vec::new(); chunk.functions.len()];
        for (at, (entry, f)) in starts.iter().enumerate() {
            let end = starts.get(at + 1).map_or(chunk.ops.len(), |next| next.0);
            for op in &chunk.ops[*entry..end.max(*entry)] {
                if let Op::Call(to, _) | Op::CallMut(to, _, _) = op {
                    calls[*f].push(usize::from(*to));
                }
            }
        }
        for f in 0..chunk.functions.len() {
            if !chunk.functions[f].always_inline {
                continue;
            }
            let mut seen = HashSet::new();
            let mut todo = calls[f].clone();
            while let Some(next) = todo.pop() {
                if seen.insert(next) {
                    todo.extend(calls[next].iter().copied());
                }
            }
            chunk.functions[f].always_inline = !seen.contains(&f);
        }
        chunk
    }

    /// The types whose `method` a receiver of unknown type may turn out to need. `free` is the
    /// function of that name, if there is one: only a text or number function leaves arrays and
    /// maps to their own methods.
    fn possible_owners(
        &self,
        base: &Expr,
        method: SymId,
        free: Option<usize>,
        call: &[&Expr],
    ) -> Vec<(SymId, usize)> {
        if self.receiver_owner(base).is_some() || self.has_builtin_type(base) {
            return Vec::new();
        }
        let mut owners = self.owners_of_method(method, call.len(), Some(base));
        if let Some(free) = free {
            let free = &self.chunk.functions[free];
            let takes_one_kind = matches!(
                free.param_tags.first(),
                Some(CTag::I64 | CTag::F64 | CTag::Bool | CTag::Str)
            );
            if let Some(only) = free.owner {
                // The only type with this method. Its arguments select one of several.
                owners.retain(|(owner, _)| *owner == only);
                return if owners.len() > 1 { owners } else { Vec::new() };
            }
            if self.receiver_tag(base) != CTag::Dyn {
                return Vec::new();
            }
            // A type's own method comes before the function, and the function before those of
            // arrays and maps, unless it is for something else.
            let of_lists = |owner: &SymId| self.interner.resolve(*owner).starts_with("__");
            owners.retain(|(owner, _)| takes_one_kind || !of_lists(owner));
        }
        owners
    }

    /// Is `method` one that the trait of `base` declares? Then a function of that name is not
    /// meant.
    fn promises(&self, base: &Expr, method: SymId) -> bool {
        // In a copy of the function for one type, that type is known.
        let open = self.receiver_owner(base).is_none();
        let asks = |name: &SymId| {
            let names = self.typed.traits.get(name);
            names.is_some_and(|names| names.contains(&method))
        };
        open && self.type_of_expr(base).is_some_and(|tid| {
            matches!(self.typed.types.get_type(tid), TypeKind::TraitBound { name } if asks(name))
                || (self.typed.bounds.get(&tid)).is_some_and(|bounds| bounds.iter().any(asks))
        })
    }

    /// Is `base` known to be a channel, a shared cell or a collection?
    fn has_builtin_type(&self, base: &Expr) -> bool {
        self.type_of_expr(base).is_some_and(|tid| {
            matches!(
                self.typed.types.get_type(tid),
                TypeKind::Chan(_)
                    | TypeKind::Shared(_)
                    | TypeKind::Task(_)
                    | TypeKind::Array(_)
                    | TypeKind::Map { .. }
                    | TypeKind::Str
            )
        })
    }

    /// `x.method(…)` where the static type of `x` is unknown and several types declare
    /// `method`: pick the function by the type the receiver has at run time.
    /// Without a match, the function `free` gets the receiver.
    fn compile_dynamic_method(
        &mut self,
        args: &[&Expr],
        method: SymId,
        owners: &[(SymId, usize)],
        free: Option<usize>,
    ) {
        let settled = self.settle_args(args);
        let settled = settled.as_ref().map(|args| args.iter().collect::<Vec<_>>());
        let args = settled.as_deref().unwrap_or(args);
        let mut slots = Vec::with_capacity(args.len());
        let mut wbs = Vec::new();
        let mut places = Vec::new();
        let mut tests = Vec::new();
        for (i, e) in args.iter().enumerate() {
            let key = super_frontend::meta::span_key(e.span());
            let back = self.typed.handed_back.get(&key).copied().flatten();
            // An `@` local is changed where it is: a second holder would make every change copy.
            if let Expr::Unary {
                op: UnOp::MutRef,
                expr,
                ..
            } = e
                && let Expr::Ident(name, _) = expr.as_ref()
                && let Some(slot) = self.find_local(*name)
            {
                slots.push(slot);
                wbs.push((slot, i as u16));
                tests.extend(back.map(|test| (slot, test)));
                continue;
            }
            let place = match e {
                Expr::Unary {
                    op: UnOp::MutRef,
                    expr,
                    ..
                } if self.place_root_ident(expr).is_some() => Some(self.settle_place(expr, true)),
                _ => None,
            };
            self.compile_expr(place.as_ref().unwrap_or(e));
            let slot = self.alloc_anon();
            self.chunk.push(Op::StoreLocal(slot));
            slots.push(slot);
            if let Some(place) = place {
                wbs.push((slot, i as u16));
                tests.extend(back.map(|test| (slot, test)));
                places.push((slot, place));
            }
        }
        let is_a = self.interner.intern("__is_a");
        let mut exits = Vec::with_capacity(owners.len());
        // A number or a text is of none of these types, which the JIT knows without a test.
        let of_lists = |owner: &SymId| self.interner.resolve(*owner).starts_with("__");
        let named = free.is_some() && !owners.iter().any(|(owner, _)| of_lists(owner));
        let bare = named.then(|| {
            let bare = self.interner.intern("__bare");
            self.chunk.push(Op::LoadLocal(slots[0]));
            self.chunk.push(Op::CallHost(bare, 1));
            let named = self.chunk.push(Op::JumpIfFalse(0));
            let bare = self.chunk.push(Op::Jump(0));
            let here = self.chunk.ops.len() as u32;
            self.chunk.patch_jump(named, here);
            bare
        });
        for (at, (owner, idx)) in owners.iter().enumerate() {
            let same = |other: &&(SymId, usize)| other.0 == *owner;
            if owners[..at].iter().any(|other| same(&other)) {
                continue;
            }
            self.chunk.push(Op::LoadLocal(slots[0]));
            let name = self.interner.resolve(*owner).to_string();
            let name = self.chunk.add_const(Value::Str(name.into()));
            self.chunk.push(Op::LoadConst(name));
            self.chunk.push(Op::CallHost(is_a, 2));
            let next = self.chunk.push(Op::JumpIfFalse(0));
            let mut last = *idx;
            if owners.iter().filter(same).count() > 1 {
                for (tests, idx) in self.overload_tests(*owner, method, slots.len()) {
                    if tests.is_empty() {
                        last = idx;
                        break;
                    }
                    let mut others = Vec::with_capacity(tests.len());
                    for (param, test) in tests {
                        self.push_kind_test(slots[param], &test);
                        others.push(self.chunk.push(Op::JumpIfFalse(0)));
                    }
                    self.call_with_slots(idx, args, &slots, &wbs);
                    exits.push(self.chunk.push(Op::Jump(0)));
                    let here = self.chunk.ops.len() as u32;
                    for other in others {
                        self.chunk.patch_jump(other, here);
                    }
                }
            }
            self.call_with_slots(last, args, &slots, &wbs);
            exits.push(self.chunk.push(Op::Jump(0)));
            let here = self.chunk.ops.len() as u32;
            self.chunk.patch_jump(next, here);
        }
        if let Some(bare) = bare {
            let here = self.chunk.ops.len() as u32;
            self.chunk.patch_jump(bare, here);
        }
        if let Some(free) = free {
            self.call_with_slots(free, args, &slots, &wbs);
        } else {
            self.call_builtin_with_slots(method, args, &slots);
        }
        let end = self.chunk.ops.len() as u32;
        for exit in exits {
            self.chunk.patch_jump(exit, end);
        }
        self.test_handed_back(&tests);
        self.store_place_temps(places);
    }

    /// The overloads of `owner.method` with `arity` parameters, each with what its arguments have
    /// to be, by the number of the parameter. The ones that say more come first.
    fn overload_tests(
        &mut self,
        owner: SymId,
        method: SymId,
        arity: usize,
    ) -> Vec<(Vec<(usize, KindTest)>, usize)> {
        let (owner, method) = (self.interner.resolve(owner), self.interner.resolve(method));
        let key = self.interner.lookup(&format!("{owner}.{method}"));
        let family = key.and_then(|key| self.typed.families.get(&key));
        let mut found = Vec::new();
        for info in family
            .into_iter()
            .flatten()
            .filter(|f| f.params.len() == arity)
        {
            let names = info.params.iter().map(|(name, ..)| *name).collect();
            let key = (super_frontend::meta::span_key(info.span), names);
            let Some(idx) = self.decls.get(&key) else {
                continue;
            };
            // How many arguments are not told apart, and how many are converted.
            let mut rows = vec![((0, 0), Vec::new())];
            for (at, (_, ty, _)) in info.params.iter().enumerate().skip(1) {
                let name = |name| KindTest::IsA(self.interner.resolve(name).to_owned());
                let test = match *self.typed.types.get_type(*ty) {
                    TypeKind::Struct { name: n, .. } | TypeKind::Sum { name: n, .. } => name(n),
                    TypeKind::I64 => KindTest::Kind("i64"),
                    TypeKind::F64 => KindTest::Kind("f64"),
                    TypeKind::Bool => KindTest::Kind("bool"),
                    TypeKind::Str => KindTest::Kind("str"),
                    TypeKind::Array(_) => KindTest::Kind("array"),
                    TypeKind::Map { .. } => KindTest::Kind("map"),
                    _ => {
                        rows.iter_mut().for_each(|row| row.0.0 += 1);
                        continue;
                    }
                };
                if test == KindTest::Kind("f64") {
                    // An integer becomes a float.
                    let mut converted = rows.clone();
                    for (rank, tests) in &mut converted {
                        rank.1 += 1;
                        tests.push((at, KindTest::Kind("i64")));
                    }
                    rows.iter_mut()
                        .for_each(|row| row.1.push((at, test.clone())));
                    rows.extend(converted);
                } else {
                    rows.iter_mut()
                        .for_each(|row| row.1.push((at, test.clone())));
                }
            }
            found.extend(rows.into_iter().map(|(rank, tests)| (rank, tests, *idx)));
        }
        found.sort_by_key(|(rank, ..)| *rank);
        found
            .into_iter()
            .map(|(_, tests, idx)| (tests, idx))
            .collect()
    }

    /// Is the value in `slot` what `test` says?
    fn push_kind_test(&mut self, slot: u16, test: &KindTest) {
        self.chunk.push(Op::LoadLocal(slot));
        let (function, wanted) = match test {
            KindTest::Kind(kind) => ("__kind", (*kind).to_owned()),
            KindTest::IsA(name) => ("__is_a", name.clone()),
        };
        let function = self.interner.intern(function);
        let wanted = self.chunk.add_const(Value::Str(wanted.into()));
        if matches!(test, KindTest::Kind(_)) {
            self.chunk.push(Op::CallHost(function, 1));
            self.chunk.push(Op::LoadConst(wanted));
            self.chunk.push(Op::Eq);
        } else {
            self.chunk.push(Op::LoadConst(wanted));
            self.chunk.push(Op::CallHost(function, 2));
        }
    }

    /// What the checker knows about the function.
    fn info_of(&self, idx: usize) -> Option<&super_frontend::sema::FunctionInfo> {
        let function = &self.chunk.functions[idx];
        let key = match function.owner {
            Some(owner) => {
                let [owner, name] = [owner, function.name].map(|name| self.interner.resolve(name));
                self.interner.lookup(&format!("{owner}.{name}"))?
            }
            None => function.name,
        };
        let family = self.typed.families.get(&key)?;
        family.iter().find(|info| {
            let names = info.params.iter().map(|(name, ..)| *name).collect();
            let key = (super_frontend::meta::span_key(info.span), names);
            self.decls.get(&key) == Some(&idx)
        })
    }

    /// Call a function whose parameters the checker could not compare with the arguments.
    /// Test them now.
    fn call_with_slots(
        &mut self,
        idx: usize,
        args: &[&Expr],
        slots: &[u16],
        writebacks: &[(u16, u16)],
    ) {
        let info = self.info_of(idx);
        let params: Vec<super_core::TypeId> = info.map_or_else(Vec::new, |info| {
            info.params.iter().map(|(_, ty, _)| *ty).collect()
        });
        let tests = info.is_some().then(|| self.tests_of(idx));
        for (i, slot) in slots.iter().enumerate() {
            self.chunk.push(Op::LoadLocal(*slot));
            if let Some(tests) = &tests {
                // The receiver of a method was asked for its type.
                let receiver = i == 0 && self.chunk.functions[idx].owner.is_some();
                let shape = |ty: super_core::TypeId| self.typed.shape_text(ty, self.interner);
                let given = args.get(i).and_then(|arg| self.type_of_expr(arg));
                let known = given.is_some_and(|ty| shape(ty) == shape(params[i]));
                let refined = self.typed.refined.contains_key(&params[i]);
                if let Some(test) = tests[i].filter(|_| !receiver && (!known || refined)) {
                    self.emit_test(test);
                }
                continue;
            }
            let held = match self.chunk.functions[idx].param_tags.get(i) {
                Some(CTag::I64) => Held::Int,
                Some(CTag::F64) => Held::Float,
                Some(CTag::Bool) => Held::Bool,
                Some(CTag::Str) => Held::Str,
                _ => continue,
            };
            self.chunk.push(Op::Hold(held, false));
        }
        self.emit_call_or_mut(idx as u16, narrow(slots.len(), ARGS), writebacks.to_vec());
        self.chunk.open_stores.push(self.chunk.ops.len() as u32 - 1);
    }

    /// The built-in operation `method` on the receiver in the first slot, or the error that
    /// there is none.
    fn call_builtin_with_slots(&mut self, method: SymId, args: &[&Expr], slots: &[u16]) {
        let name = self.interner.resolve(method);
        let builtin = crate::traits::is_intrinsic(name) || is_value_stage(name, args.len() - 1);
        // Without a builtin of that name, only the receiver matters: the message names its kind.
        let used = if builtin { slots.len() } else { 1 };
        for slot in &slots[..used] {
            self.chunk.push(Op::LoadLocal(*slot));
        }
        match self.interner.resolve(method) {
            "send" => _ = self.chunk.push(Op::ChanSend),
            "try_send" => _ = self.chunk.push(Op::ChanTrySend),
            "recv" => _ = self.chunk.push(Op::ChanRecv),
            "try_recv" => _ = self.chunk.push(Op::ChanTryRecv),
            "close" => _ = self.chunk.push(Op::ChanClose),
            "load" => _ = self.chunk.push(Op::SharedLoad),
            stage if is_value_stage(stage, args.len() - 1) => {
                // The receiver is on the stack; run the stage on it.
                let hidden = self.interner.intern("__receiver");
                let bound = self.shadow([hidden]);
                let slot = self.alloc_local(hidden);
                self.chunk.push(Op::StoreLocal(slot));
                let kind = PipelineReduce::named(self.interner.resolve(method));
                let kind = kind.expect("the other stages have arms of their own");
                let receiver = Expr::Ident(hidden, args[0].span());
                self.compile_pipeline_reduce(&receiver, kind, None, None);
                self.unshadow(bound);
            }
            name if crate::traits::is_intrinsic(name) => {
                self.chunk
                    .push(Op::CallHost(method, narrow(slots.len(), ARGS)));
            }
            // No type matched: the program stops here.
            name => {
                let name = self.chunk.add_const(Value::Str(name.to_string().into()));
                self.chunk.push(Op::LoadConst(name));
                let report = self.interner.intern("__no_method");
                self.chunk.push(Op::CallHost(report, 2));
            }
        }
    }

    /// [`Self::push_bare_call`] for `value.name(…)`.
    fn push_method_call(&mut self, name: SymId, free: Option<SymId>, arity: u8, span: Span) {
        let before = self.chunk.unresolved.len();
        self.push_bare_call(name, arity, span);
        // The file may see no function of this name, and it is known why.
        if let (Some((name, _)), Some(free)) = (self.chunk.unresolved.get_mut(before), free) {
            *name = free;
        }
    }

    /// Call something that is neither a Super function nor `host.…`. Runtime intrinsics are the
    /// only valid targets; anything else is recorded so the build can reject it.
    fn push_bare_call(&mut self, name: SymId, arity: u8, span: super_core::Span) {
        let known = crate::traits::is_intrinsic(self.interner.resolve(name));
        if !known && self.in_own {
            // No type of this program has the method, so `own.sr` does not get here.
            let missing = self.interner.resolve(name).to_owned();
            let missing = self.chunk.add_const(Value::Str(missing.into()));
            self.chunk.push(Op::LoadConst(missing));
            let report = self.interner.intern("__no_method");
            self.chunk.push(Op::CallHost(report, arity + 1));
            return;
        }
        if !known {
            self.chunk.unresolved.push((name, span));
        }
        self.chunk.push(Op::CallHost(name, arity));
    }

    /// `xs.map(mapper)` → new array of `mapper` values (`it` bound per element).
    fn compile_pipeline_map(&mut self, base: &Expr, mapper: &Expr) {
        let out = self.alloc_anon();
        self.chunk.push(Op::MakeArray(0));
        self.chunk.push(Op::StoreLocal(out));
        let source = self.compile_source(base);
        let push = self.interner.intern("sys_arr_push");
        self.compile_each(source, &[], None, |c, _| {
            c.chunk.push(Op::LoadLocal(out));
            c.compile_step(mapper, &["it"]);
            c.chunk.push(Op::CallHost(push, 2));
            c.chunk.push(Op::StoreLocal(out));
        });
        self.chunk.push(Op::LoadLocal(out));
    }

    /// Take the `keep` and `map` steps off `base`, so that they run in the loop of the reduction
    /// `last` is the step that is not one of them: what `any(…)` tests or `reduce(…)` combines.
    fn peel_stages<'b>(&mut self, mut base: &'b Expr, last: Option<&Expr>) -> Chain<'b> {
        let mut stages = Vec::new();
        while let Expr::Pipeline {
            base: inner,
            method,
            args,
            ..
        } = base
        {
            let [arg] = args.as_slice() else { break };
            let owner = self.receiver_owner(inner);
            if owner.is_some_and(|o| self.find_fn_idx(*method, Some(o)).is_some()) {
                break;
            }
            let stage = match self.interner.resolve(*method) {
                "keep" => Stage::Keep(arg),
                "map" => Stage::Map(arg),
                _ => break,
            };
            stages.push((stage, base));
            base = inner;
        }
        stages.reverse();
        // `index` counts what the steps before it have kept. The loop does not know that number,
        // so the kept elements become an array first.
        let mut source = base;
        let kept = |(stage, _): &(Stage, _)| matches!(stage, Stage::Keep(_));
        let mut asks = last.is_some_and(uses_index);
        for at in (0..stages.len()).rev() {
            if asks && kept(&stages[at]) {
                source = stages[at].1;
                stages.drain(..=at);
                break;
            }
            let (Stage::Keep(arg) | Stage::Map(arg)) = stages[at].0;
            asks = asks || stages[..at].iter().any(kept) && uses_index(arg);
        }
        Chain {
            source,
            stages: stages.into_iter().map(|(stage, _)| stage).collect(),
        }
    }

    /// Promote stack-top numeric to float (`int * 1.0` or passthrough float).
    fn emit_to_float_top(&mut self) {
        let one = self.chunk.add_const(Value::Float(1.0));
        self.chunk.push(Op::LoadConst(one));
        self.chunk.push(Op::Mul);
    }

    fn emit_incr_local(&mut self, slot: u16) {
        self.chunk.push(Op::LoadLocal(slot));
        let one = self.chunk.add_const(Value::Int(1));
        self.chunk.push(Op::LoadConst(one));
        self.chunk.push(Op::Add);
        self.chunk.push(Op::StoreLocal(slot));
    }

    /// A new hidden local that starts with `value`.
    fn accumulator(&mut self, value: Value) -> u16 {
        let slot = self.alloc_anon();
        let value = self.chunk.add_const(value);
        self.chunk.push(Op::LoadConst(value));
        self.chunk.push(Op::StoreLocal(slot));
        slot
    }

    /// `sum`, `product`, `min`, `max`, `any`, `all`, `mean`, `variance` and `reduce`. The `keep`
    /// and `map` steps before them run in the same loop, without arrays in between: every
    /// element goes through all steps before the next one starts.
    /// `pred` is what `any` and `all` test; without it the elements are the tests.
    fn compile_pipeline_reduce(
        &mut self,
        base: &Expr,
        kind: PipelineReduce,
        pred: Option<&Expr>,
        reduce: Option<ReduceCombiner<'_>>,
    ) {
        let last = pred.or(reduce.as_ref().map(|r| r.combiner));
        let chain = self.peel_stages(base, last);
        let n_slot = self.accumulator(Value::Int(0));
        let named = result_so_far(matches!(last, Some(Expr::Lambda { .. })));
        let takes = [&*named, "it"];
        let named = self.interner.intern(&named);
        let mut outer = None;
        let acc = match (kind, &reduce) {
            (PipelineReduce::Reduce, Some(reduce)) => {
                self.compile_expr(reduce.init);
                outer = Some(self.shadow([named]));
                self.open_block();
                let slot = self.bind_local(named);
                self.chunk.push(Op::StoreLocal(slot));
                slot
            }
            // The result has the type of the elements, also for an empty list.
            (PipelineReduce::Sum, _) if self.lists_floats(base) => {
                self.accumulator(Value::Float(0.0))
            }
            (PipelineReduce::Product, _) if self.lists_floats(base) => {
                self.accumulator(Value::Float(1.0))
            }
            (PipelineReduce::Product, _) => self.accumulator(Value::Int(1)),
            (PipelineReduce::Any, _) => self.accumulator(Value::Bool(false)),
            (PipelineReduce::All, _) => self.accumulator(Value::Bool(true)),
            (PipelineReduce::Mean | PipelineReduce::Variance, _) => {
                self.accumulator(Value::Float(0.0))
            }
            (PipelineReduce::Sum, _) if self.sums_durations(base) => {
                self.accumulator(Value::Duration(0))
            }
            _ => self.accumulator(Value::Int(0)),
        };
        let m2 =
            matches!(kind, PipelineReduce::Variance).then(|| self.accumulator(Value::Float(0.0)));

        let source = self.compile_source(chain.source);
        self.compile_each(source, &[], None, |c, it_slot| {
            let it = c.interner.intern("it");
            let own_order = match chain.stages.last() {
                Some(Stage::Map(mapper)) => c.may_hold(mapper, &["cmp"]),
                _ => c.may_hold(chain.source, &["cmp"]),
            };
            let mut element = Some(it_slot);
            let mut skips = Vec::new();
            for (at, stage) in chain.stages.iter().enumerate() {
                match stage {
                    Stage::Keep(pred) => {
                        c.compile_step(pred, &["it"]);
                        skips.push(c.chunk.push(Op::JumpIfFalse(0)));
                    }
                    Stage::Map(mapper) => {
                        c.compile_step(mapper, &["it"]);
                        // The last result stays on the stack unless `it` has to mean it.
                        if at + 1 == chain.stages.len() && last.is_none() {
                            element = None;
                            break;
                        }
                        let slot = c.alloc_anon();
                        c.hold(slot);
                        c.chunk.push(Op::StoreLocal(slot));
                        c.locals
                            .last_mut()
                            .expect("function scope")
                            .insert(it, slot);
                        element = Some(slot);
                    }
                }
            }
            match (last, element) {
                (Some(last), _) => {
                    let combines = matches!(kind, PipelineReduce::Reduce);
                    let takes = if combines { &takes[..] } else { &["it"] };
                    c.compile_step(last, takes);
                }
                (None, Some(slot)) => _ = c.chunk.push(Op::LoadLocal(slot)),
                (None, None) => {}
            }

            match kind {
                PipelineReduce::Sum | PipelineReduce::Product => {
                    c.chunk.push(Op::LoadLocal(acc));
                    c.chunk.push(match kind {
                        PipelineReduce::Sum => Op::Add,
                        _ => Op::Mul,
                    });
                    c.chunk.push(Op::StoreLocal(acc));
                }
                PipelineReduce::Min => c.emit_extremum_update(acc, n_slot, true, own_order),
                PipelineReduce::Max => c.emit_extremum_update(acc, n_slot, false, own_order),
                PipelineReduce::Any | PipelineReduce::All => {
                    let any = matches!(kind, PipelineReduce::Any);
                    let undecided = c.chunk.push(if any {
                        Op::JumpIfFalse(0)
                    } else {
                        Op::JumpIfTrue(0)
                    });
                    let decided = c.chunk.add_const(Value::Bool(any));
                    c.chunk.push(Op::LoadConst(decided));
                    c.chunk.push(Op::StoreLocal(acc));
                    c.compile_stmt(&Stmt::Break(generated_at(base)));
                    skips.push(undecided);
                }
                PipelineReduce::Mean | PipelineReduce::Variance => {
                    c.emit_to_float_top();
                    c.emit_welford_step(n_slot, acc, m2);
                }
                PipelineReduce::Reduce => _ = c.chunk.push(Op::StoreLocal(acc)),
            }
            let next = c.chunk.ops.len() as u32;
            for skip in skips {
                c.chunk.patch_jump(skip, next);
            }
        });
        if let Some(outer) = outer {
            self.unshadow(outer);
        }

        match (kind, m2) {
            (PipelineReduce::Min | PipelineReduce::Max, _) => {
                self.emit_empty_or_primary(n_slot, acc)
            }
            (PipelineReduce::Mean, _) => self.emit_empty_or_float(n_slot, acc),
            (PipelineReduce::Variance, Some(m2)) => self.emit_variance_result(n_slot, m2),
            // `+` joins texts, which is not their sum: that has no `-`.
            (PipelineReduce::Sum, _)
                if self
                    .type_of_expr(base)
                    .is_none_or(|ty| self.may_hold_text(ty)) =>
            {
                self.chunk.push(Op::LoadLocal(acc));
                let zero = self.chunk.add_const(Value::Int(0));
                self.chunk.push(Op::LoadConst(zero));
                self.chunk.push(Op::Sub);
            }
            _ => _ = self.chunk.push(Op::LoadLocal(acc)),
        }
        if reduce.is_some() {
            self.close_block();
        }
    }

    /// Does the `xs.sum()` in `whole` add values of a type with its own `add`, or may it?
    /// The checker gives such a sum the type `T?`: there is none of no values.
    /// May a list of type `ty` hold texts, as far as the checker knows?
    fn may_hold_text(&self, ty: super_core::TypeId) -> bool {
        match *self.typed.types.get_type(ty) {
            TypeKind::Array(item) => matches!(self.typed.types.get_type(item), TypeKind::Infer),
            ref kind => matches!(kind, TypeKind::Infer),
        }
    }

    /// Does `list` hold durations?
    fn sums_durations(&self, list: &Expr) -> bool {
        matches!(self.element_kind(list), Some(TypeKind::Duration))
    }

    fn lists_floats(&self, list: &Expr) -> bool {
        matches!(self.element_kind(list), Some(TypeKind::F64 | TypeKind::F32))
    }

    /// What the elements of a list are.
    fn element_kind(&self, list: &Expr) -> Option<&TypeKind> {
        match *self.typed.types.get_type(self.type_of_expr(list)?) {
            TypeKind::Array(item) => Some(self.typed.types.get_type(item)),
            _ => None,
        }
    }

    fn sums_own(&self, whole: &Expr) -> bool {
        let open = self.is_open(whole);
        let optional = self
            .type_of_expr(whole)
            .is_some_and(|ty| matches!(self.typed.types.get_type(ty), TypeKind::Optional(_)));
        optional || (open && (self.own_types("add") || self.own_types("mul")))
    }

    /// `xs.sum()` and `xs.product()` where `add` and `mul` of a type do the work.
    fn compile_own_sum(&mut self, base: &Expr, kind: PipelineReduce, whole: &Expr) {
        let function = match kind {
            PipelineReduce::Sum => "add",
            _ => "mul",
        };
        let chain = self.peel_stages(base, None);
        let n_slot = self.accumulator(Value::Int(0));
        let acc = self.accumulator(Value::Null);
        let source = self.compile_source(chain.source);
        self.compile_each(source, &[], None, |c, it_slot| {
            let it = c.interner.intern("it");
            let mut element = it_slot;
            let mut skips = Vec::new();
            for stage in &chain.stages {
                match stage {
                    Stage::Keep(pred) => {
                        c.compile_step(pred, &["it"]);
                        skips.push(c.chunk.push(Op::JumpIfFalse(0)));
                    }
                    Stage::Map(mapper) => {
                        c.compile_step(mapper, &["it"]);
                        element = c.alloc_anon();
                        c.hold(element);
                        c.chunk.push(Op::StoreLocal(element));
                        c.locals
                            .last_mut()
                            .expect("function scope")
                            .insert(it, element);
                    }
                }
            }
            c.emit_incr_local(n_slot);
            c.chunk.push(Op::LoadLocal(n_slot));
            let one = c.chunk.add_const(Value::Int(1));
            c.chunk.push(Op::LoadConst(one));
            c.chunk.push(Op::Eq);
            let first = c.chunk.push(Op::JumpIfTrue(0));
            c.chunk.push(Op::LoadLocal(acc));
            c.chunk.push(Op::LoadLocal(element));
            c.call_own(function, 2);
            c.chunk.push(Op::StoreLocal(acc));
            let done = c.chunk.push(Op::Jump(0));
            let here = c.chunk.ops.len() as u32;
            c.chunk.patch_jump(first, here);
            c.chunk.push(Op::LoadLocal(element));
            c.chunk.push(Op::StoreLocal(acc));
            let next = c.chunk.ops.len() as u32;
            c.chunk.patch_jump(done, next);
            for skip in skips {
                c.chunk.patch_jump(skip, next);
            }
        });
        // Numbers behind an unknown type keep their sum of nothing.
        if self.is_open(whole) {
            let nothing = i64::from(matches!(kind, PipelineReduce::Product));
            self.chunk.push(Op::LoadLocal(n_slot));
            let zero = self.chunk.add_const(Value::Int(0));
            self.chunk.push(Op::LoadConst(zero));
            self.chunk.push(Op::Eq);
            let some = self.chunk.push(Op::JumpIfFalse(0));
            let nothing = self.chunk.add_const(Value::Int(nothing));
            self.chunk.push(Op::LoadConst(nothing));
            self.chunk.push(Op::StoreLocal(acc));
            let here = self.chunk.ops.len() as u32;
            self.chunk.patch_jump(some, here);
        }
        self.chunk.push(Op::LoadLocal(acc));
    }

    /// `own`: the elements may have an order of their own.
    fn emit_extremum_update(&mut self, acc: u16, n_slot: u16, min: bool, own: bool) {
        let val_tmp = self.alloc_anon();
        self.chunk.push(Op::StoreLocal(val_tmp));
        self.emit_incr_local(n_slot);
        self.chunk.push(Op::LoadLocal(n_slot));
        let one = self.chunk.add_const(Value::Int(1));
        self.chunk.push(Op::LoadConst(one));
        self.chunk.push(Op::Eq);
        let is_first = self.chunk.push(Op::JumpIfTrue(0));
        let (function, plain) = match min {
            true => ("more", Op::Gt),
            false => ("less", Op::Lt),
        };
        self.chunk.push(Op::LoadLocal(acc));
        self.chunk.push(Op::LoadLocal(val_tmp));
        match own {
            true => self.call_own(function, 2),
            false => _ = self.chunk.push(plain),
        }
        if min {
            let skip_update = self.chunk.push(Op::JumpIfFalse(0));
            self.chunk.push(Op::LoadLocal(val_tmp));
            self.chunk.push(Op::StoreLocal(acc));
            let after = self.chunk.ops.len() as u32;
            self.chunk.patch_jump(skip_update, after);
            let join = self.chunk.push(Op::Jump(0));
            let first_pc = self.chunk.ops.len() as u32;
            self.chunk.patch_jump(is_first, first_pc);
            self.chunk.push(Op::LoadLocal(val_tmp));
            self.chunk.push(Op::StoreLocal(acc));
            let end = self.chunk.ops.len() as u32;
            self.chunk.patch_jump(join, end);
            return;
        }
        let skip_update = self.chunk.push(Op::JumpIfFalse(0));
        self.chunk.push(Op::LoadLocal(val_tmp));
        self.chunk.push(Op::StoreLocal(acc));
        let after = self.chunk.ops.len() as u32;
        self.chunk.patch_jump(skip_update, after);
        let join = self.chunk.push(Op::Jump(0));
        let first_pc = self.chunk.ops.len() as u32;
        self.chunk.patch_jump(is_first, first_pc);
        self.chunk.push(Op::LoadLocal(val_tmp));
        self.chunk.push(Op::StoreLocal(acc));
        let end = self.chunk.ops.len() as u32;
        self.chunk.patch_jump(join, end);
    }

    fn emit_welford_step(&mut self, n_slot: u16, mean_slot: u16, m2_slot: Option<u16>) {
        let x_tmp = self.alloc_anon();
        self.chunk.push(Op::StoreLocal(x_tmp));
        self.emit_incr_local(n_slot);

        self.chunk.push(Op::LoadLocal(x_tmp));
        self.chunk.push(Op::LoadLocal(mean_slot));
        self.chunk.push(Op::Sub);
        let delta_tmp = self.alloc_anon();
        self.chunk.push(Op::StoreLocal(delta_tmp));

        self.chunk.push(Op::LoadLocal(mean_slot));
        self.chunk.push(Op::LoadLocal(delta_tmp));
        self.chunk.push(Op::LoadLocal(n_slot));
        let one_f = self.chunk.add_const(Value::Float(1.0));
        self.chunk.push(Op::LoadConst(one_f));
        self.chunk.push(Op::Mul);
        self.chunk.push(Op::Div);
        self.chunk.push(Op::Add);
        self.chunk.push(Op::StoreLocal(mean_slot));

        if let Some(m2) = m2_slot {
            self.chunk.push(Op::LoadLocal(m2));
            self.chunk.push(Op::LoadLocal(delta_tmp));
            self.chunk.push(Op::LoadLocal(x_tmp));
            self.chunk.push(Op::LoadLocal(mean_slot));
            self.chunk.push(Op::Sub);
            self.chunk.push(Op::Mul);
            self.chunk.push(Op::Add);
            self.chunk.push(Op::StoreLocal(m2));
        }
    }

    fn emit_empty_or_primary(&mut self, n_slot: u16, acc: u16) {
        self.chunk.push(Op::LoadLocal(n_slot));
        let z = self.chunk.add_const(Value::Int(0));
        self.chunk.push(Op::LoadConst(z));
        self.chunk.push(Op::Eq);
        let empty = self.chunk.push(Op::JumpIfTrue(0));
        self.chunk.push(Op::LoadLocal(acc));
        let done = self.chunk.push(Op::Jump(0));
        let zero_pc = self.chunk.ops.len() as u32;
        self.chunk.patch_jump(empty, zero_pc);
        let zero = self.chunk.add_const(Value::Int(0));
        self.chunk.push(Op::LoadConst(zero));
        let end = self.chunk.ops.len() as u32;
        self.chunk.patch_jump(done, end);
    }

    fn emit_empty_or_float(&mut self, n_slot: u16, mean_slot: u16) {
        self.chunk.push(Op::LoadLocal(n_slot));
        let z = self.chunk.add_const(Value::Int(0));
        self.chunk.push(Op::LoadConst(z));
        self.chunk.push(Op::Eq);
        let empty = self.chunk.push(Op::JumpIfTrue(0));
        self.chunk.push(Op::LoadLocal(mean_slot));
        let done = self.chunk.push(Op::Jump(0));
        let zero_pc = self.chunk.ops.len() as u32;
        self.chunk.patch_jump(empty, zero_pc);
        let f0 = self.chunk.add_const(Value::Float(0.0));
        self.chunk.push(Op::LoadConst(f0));
        let end = self.chunk.ops.len() as u32;
        self.chunk.patch_jump(done, end);
    }

    fn emit_variance_result(&mut self, n_slot: u16, m2_slot: u16) {
        self.chunk.push(Op::LoadLocal(n_slot));
        let z = self.chunk.add_const(Value::Int(0));
        self.chunk.push(Op::LoadConst(z));
        self.chunk.push(Op::Eq);
        let empty = self.chunk.push(Op::JumpIfTrue(0));
        self.chunk.push(Op::LoadLocal(m2_slot));
        self.chunk.push(Op::LoadLocal(n_slot));
        let n_f = self.chunk.add_const(Value::Float(1.0));
        self.chunk.push(Op::LoadConst(n_f));
        self.chunk.push(Op::Mul);
        self.chunk.push(Op::Div);
        let done = self.chunk.push(Op::Jump(0));
        let zero_pc = self.chunk.ops.len() as u32;
        self.chunk.patch_jump(empty, zero_pc);
        let f0 = self.chunk.add_const(Value::Float(0.0));
        self.chunk.push(Op::LoadConst(f0));
        let end = self.chunk.ops.len() as u32;
        self.chunk.patch_jump(done, end);
    }

    fn field_byte_offset(&self, base: &Expr, field: SymId) -> Option<u32> {
        let tid = self.type_of_expr(base)?;
        match self.typed.types.get_type(tid) {
            TypeKind::Struct { fields, .. } => {
                fields.iter().find(|f| f.name == field).map(|f| f.offset)
            }
            _ => None,
        }
    }

    fn compile_named_variant(&mut self, sum: SymId, variant: SymId, args: &[Expr]) {
        let (tag, field_names) = self
            .typed
            .sums
            .get(&sum)
            .and_then(|tid| match self.typed.types.get_type(*tid) {
                TypeKind::Sum { variants, .. } => variants
                    .iter()
                    .find(|v| v.name == variant)
                    .map(|v| (v.tag, v.fields.iter().map(|(n, _)| *n).collect::<Vec<_>>())),
                _ => None,
            })
            .unwrap_or((0, Vec::new()));
        let n = field_names.len().min(args.len());
        for i in 0..n {
            let key = self.interner.resolve(field_names[i]).to_owned();
            let c = self.chunk.add_const(Value::Str(key.into()));
            self.chunk.push(Op::LoadConst(c));
            self.compile_expr(&args[i]);
        }
        let pc = self.chunk.push(Op::MakeSum {
            name: sum,
            variant,
            tag,
            n_fields: narrow(n, "fields"),
        });
        self.tag_escape_birth(pc);
    }

    /// The default of a field, which knows nothing of the variables where a struct is made.
    fn compile_default(&mut self, value: &Expr) {
        let hidden: Vec<_> = (self.locals.iter_mut().skip(1))
            .map(std::mem::take)
            .collect();
        self.compile_expr(value);
        for (scope, hidden) in self.locals.iter_mut().skip(1).zip(hidden) {
            *scope = hidden;
        }
    }

    /// Discriminant for a `Sum.Variant` pattern, which stands for every value of that case.
    /// `Sum.Variant(3)` is a value to compare with.
    fn variant_tag_of(&self, expr: &Expr) -> Option<u32> {
        let (sum, variant) = match expr {
            Expr::NamedVariant {
                sum, variant, args, ..
            } if args.is_empty() => (*sum, *variant),
            _ => return None,
        };
        let tid = self.typed.sums.get(&sum)?;
        match self.typed.types.get_type(*tid) {
            TypeKind::Sum { variants, .. } => {
                variants.iter().find(|v| v.name == variant).map(|v| v.tag)
            }
            _ => None,
        }
    }

    /// `Circle => …`: the names of the types that `pattern` means, between bars.
    fn type_pattern(&self, pattern: &Expr) -> Option<String> {
        let key = super_frontend::meta::span_key(pattern.span());
        let types = self.typed.type_patterns.get(&key)?;
        let names = types.iter().map(|name| self.interner.resolve(*name));
        Some(names.fold("|".to_owned(), |all, name| all + name + "|"))
    }

    /// Is the value on top of the stack of one of the `types`?
    fn emit_is_type(&mut self, types: &str) {
        let types = self.chunk.add_const(Value::Str(types.into()));
        self.chunk.push(Op::LoadConst(types));
        let of_type = self.interner.intern("__of_type");
        self.chunk.push(Op::CallHost(of_type, 2));
    }

    /// Subject-form `when` arms that are values (idents / structs) compare with `==`,
    /// while boolean conditions (`it > 10`, `stage == PAID`) stay as predicates.
    fn pattern_is_value_match(&self, expr: &Expr) -> bool {
        match expr {
            Expr::NamedVariant { .. }
            | Expr::Ident(_, _)
            | Expr::StructLit { .. }
            | Expr::Int(_, _)
            | Expr::Float(_, _)
            | Expr::String(_, _)
            | Expr::Text(_, _)
            | Expr::Bool(_, _)
            | Expr::None(_) => true,
            Expr::Binary { op, .. } => !matches!(
                op,
                BinOp::Eq
                    | BinOp::Ne
                    | BinOp::Lt
                    | BinOp::Le
                    | BinOp::Gt
                    | BinOp::Ge
                    | BinOp::And
                    | BinOp::Or
            ),
            // `-1`, `limits.MAX`: anything but a condition is a value to compare with.
            _ => self.type_of_expr(expr).is_some_and(|ty| {
                !matches!(
                    self.typed.types.get_type(ty),
                    TypeKind::Bool | TypeKind::Infer
                )
            }),
        }
    }

    /// The struct that `.{…}` builds, according to the checker.
    fn expected_struct(&self, expr: &Expr) -> Option<SymId> {
        let owner = self.owner_from_type_id(self.type_of_expr(expr)?)?;
        self.typed.structs.contains_key(&owner).then_some(owner)
    }

    fn set_local_type(&mut self, name: SymId, tid: super_core::TypeId) {
        if self.local_types.is_empty() {
            self.local_types.push(HashMap::new());
        }
        self.local_types.last_mut().unwrap().insert(name, tid);
    }

    fn local_type_of(&self, name: SymId) -> Option<super_core::TypeId> {
        for scope in self.local_types.iter().rev() {
            if let Some(tid) = scope.get(&name) {
                return Some(*tid);
            }
        }
        None
    }

    fn owner_from_type_id(&self, tid: super_core::TypeId) -> Option<SymId> {
        match self.typed.types.get_type(tid) {
            TypeKind::Struct { name, .. } | TypeKind::Sum { name, .. } | TypeKind::Named(name) => {
                Some(*name)
            }
            _ => None,
        }
    }

    /// `Type`, `module` or `module.Type`: in `@Type.new()` the `@` belongs to the result.
    fn is_namespace(&self, base: &Expr) -> bool {
        match base {
            Expr::Ident(n, _) => self.is_module_name(*n) || self.names_type(*n),
            Expr::Field { base, field, .. } => {
                matches!(base.as_ref(), Expr::Ident(n, _) if self.is_module_name(*n))
                    && self.is_type_owner(*field)
            }
            _ => false,
        }
    }

    /// Is this word a type here? A variable may have the name of one.
    fn names_type(&self, name: SymId) -> bool {
        self.find_local(name).is_none() && self.is_type_owner(name)
    }

    fn is_type_owner(&self, name: SymId) -> bool {
        self.typed.structs.contains_key(&name) || self.typed.sums.contains_key(&name)
    }

    /// Direct call to a language-trait method. The note survives peephole so a
    /// missing witness shows up in `super disasm` instead of a silent builtin.
    fn emit_trait_call(&mut self, idx: u16, arity: u8, trait_name: &str) {
        let at = self.chunk.ops.len() as u32;
        self.chunk.push(Op::Call(idx, arity));
        self.chunk
            .note(at, crate::bytecode::OptNoteKind::TraitDispatch, trait_name);
    }

    fn trait_method(&mut self, expr: &Expr, trait_name: &str, method: &str) -> Option<u16> {
        let tid = self.type_of_expr(expr)?;
        let owner = match self.typed.types.get_type(tid) {
            TypeKind::Struct { name, .. } | TypeKind::Sum { name, .. } | TypeKind::Named(name) => {
                *name
            }
            _ => return None,
        };
        let declared = self.typed.impls.get(&owner).is_some_and(|names| {
            names
                .iter()
                .any(|name| same_core_trait(self.interner.resolve(*name), trait_name))
        });
        if !declared {
            return None;
        }
        let method_id = self.interner.intern(method);
        self.find_fn_idx(method_id, Some(owner))
            .map(|idx| idx as u16)
    }

    /// `true` when `op` was lowered to the trait method on `left`.
    fn compile_operator_trait(
        &mut self,
        left: &Expr,
        right: &Expr,
        op: &BinOp,
        span: Span,
    ) -> bool {
        let (trait_name, method, finish) = match op {
            BinOp::Add => ("Add", "add", OpFinish::Value),
            BinOp::Sub => ("Sub", "sub", OpFinish::Value),
            BinOp::Mul => ("Mul", "mul", OpFinish::Value),
            BinOp::Div => ("Div", "div", OpFinish::Value),
            BinOp::Rem => ("Rem", "rem", OpFinish::Value),
            BinOp::Eq => ("Eq", "eq", OpFinish::Value),
            BinOp::Ne => ("Eq", "eq", OpFinish::Not),
            BinOp::Lt => ("Ord", "cmp", OpFinish::Cmp(Op::Lt)),
            BinOp::Le => ("Ord", "cmp", OpFinish::Cmp(Op::Le)),
            BinOp::Gt => ("Ord", "cmp", OpFinish::Cmp(Op::Gt)),
            BinOp::Ge => ("Ord", "cmp", OpFinish::Cmp(Op::Ge)),
            _ => return false,
        };
        let Some(idx) = self.trait_method(left, trait_name, method) else {
            return false;
        };
        let chosen = self.chosen_at(span);
        let idx = chosen.map_or(idx, |(idx, _)| idx as u16);
        self.compile_expr(left);
        self.compile_expr(right);
        self.emit_trait_call(idx, 2, trait_name);
        match finish {
            OpFinish::Value => {}
            OpFinish::Not => {
                self.chunk.push(Op::Not);
            }
            OpFinish::Cmp(cmp) => {
                let zero = self.chunk.add_const(Value::Int(0));
                self.chunk.push(Op::LoadConst(zero));
                self.chunk.push(cmp);
            }
        }
        true
    }

    /// Fills [`Self::own`].
    fn collect_own_traits(&mut self) {
        let owner = self.interner.intern("__Own");
        if !self
            .typed
            .functions
            .values()
            .any(|f| f.owner == Some(owner))
        {
            return;
        }
        for (ty, traits) in &self.typed.impls {
            let traits = traits.iter().map(|name| self.interner.resolve(*name));
            for core in traits.filter_map(super_core::traits::core_trait) {
                for method in core.methods {
                    let types = self.own.entry(method.name).or_default();
                    types.push('|');
                    types.push_str(self.interner.resolve(*ty));
                }
            }
        }
        for types in self.own.values_mut() {
            // In a fixed order, so that the same program gives the same code.
            let mut names: Vec<&str> = types[1..].split('|').collect();
            names.sort_unstable();
            *types = format!("|{}|", names.join("|"));
        }
    }

    /// Is there a type whose own `method` stands behind an operator or a text?
    fn own_types(&self, method: &str) -> bool {
        !self.in_own && self.own.contains_key(method)
    }

    /// Is the type of `expr` unknown, or only as good as unknown?
    fn is_open(&self, expr: &Expr) -> bool {
        self.type_of_expr(expr).is_none_or(|ty| {
            matches!(
                self.typed.types.get_type(ty),
                TypeKind::Infer | TypeKind::TraitBound { .. } | TypeKind::Named(_)
            )
        })
    }

    /// Can the value of `expr`, or a part of it, have a type of its own `methods`?
    fn may_hold(&self, expr: &Expr, methods: &[&str]) -> bool {
        if !methods.iter().any(|m| self.own_types(m)) {
            return false;
        }
        let literal = matches!(
            expr,
            Expr::Int(..) | Expr::Float(..) | Expr::Bool(..) | Expr::String(..) | Expr::Text(..)
        );
        !literal
            && self
                .type_of_expr(expr)
                .is_none_or(|ty| self.type_may_hold(ty, methods, &mut HashSet::new()))
    }

    fn type_may_hold(
        &self,
        ty: super_core::TypeId,
        methods: &[&str],
        seen: &mut HashSet<super_core::TypeId>,
    ) -> bool {
        if !seen.insert(ty) {
            return false;
        }
        let mut inside = |ty: &super_core::TypeId| self.type_may_hold(*ty, methods, seen);
        let (name, held) = match self.typed.types.get_type(ty) {
            TypeKind::Infer | TypeKind::TraitBound { .. } | TypeKind::Named(_) => return true,
            TypeKind::Optional(ty)
            | TypeKind::Error(ty)
            | TypeKind::Array(ty)
            | TypeKind::Shared(ty)
            | TypeKind::Map { value: ty, .. } => return inside(ty),
            TypeKind::Struct { name, fields, .. } => {
                (*name, fields.iter().any(|field| inside(&field.ty)))
            }
            TypeKind::Sum { name, variants, .. } => {
                let mut fields = variants.iter().flat_map(|v| &v.fields);
                (*name, fields.any(|(_, ty)| inside(ty)))
            }
            _ => return false,
        };
        let name = self.interner.resolve(name);
        let own = |m: &&str| {
            self.own
                .get(*m)
                .is_some_and(|types| types.split('|').any(|t| t == name))
        };
        held || methods.iter().any(own)
    }

    /// `host.__types_with("eq")`: which types declare `Eq`, as `|A|B|`.
    fn compile_types_with(&mut self, function: &str, args: &[Expr]) -> bool {
        let ("__types_with", [Expr::String(method, _)]) = (function, args) else {
            return false;
        };
        let types = self.own.get(self.interner.resolve(*method));
        let types = types.cloned().unwrap_or_default();
        let types = self.chunk.add_const(Value::Str(types.into()));
        self.chunk.push(Op::LoadConst(types));
        true
    }

    /// Call `__Own.function` with the arguments on the stack.
    fn call_own(&mut self, function: &str, arity: u8) {
        let owner = self.interner.intern("__Own");
        let name = self.interner.intern(function);
        let idx = self.find_fn_idx(name, Some(owner));
        let idx = idx.expect("stdlib/core/own.sr is part of the program");
        self.chunk.push(Op::Call(idx as u16, arity));
    }

    /// `__Own.function(args…)`, or what `plain` emits when no argument is of a named type or can
    /// hold a value of one. Numbers and texts take that way.
    fn compile_own(&mut self, function: &str, args: &[&Expr], plain: impl FnOnce(&mut Self)) {
        let mut slots = Vec::with_capacity(args.len());
        for arg in args {
            self.compile_expr(arg);
            let slot = self.alloc_anon();
            self.chunk.push(Op::StoreLocal(slot));
            slots.push(slot);
        }
        let arity = narrow(slots.len(), ARGS);
        let load = |c: &mut Self| {
            for slot in &slots {
                c.chunk.push(Op::LoadLocal(*slot));
            }
        };
        load(self);
        let is_plain = self.interner.intern("__plain");
        self.chunk.push(Op::CallHost(is_plain, arity));
        let own = self.chunk.push(Op::JumpIfFalse(0));
        load(self);
        plain(self);
        let end = self.chunk.push(Op::Jump(0));
        let here = self.chunk.ops.len() as u32;
        self.chunk.patch_jump(own, here);
        load(self);
        self.call_own(function, arity);
        let here = self.chunk.ops.len() as u32;
        self.chunk.patch_jump(end, here);
    }

    /// `left op right` where a type's own method may be behind the operator, although the static
    /// types do not say so. `false` if that cannot be.
    fn compile_own_operator(&mut self, left: &Expr, right: &Expr, op: BinOp) -> bool {
        if self.own.is_empty() || self.in_own {
            return false;
        }
        let both = [left, right];
        let hold = |c: &Self, methods| both.iter().all(|e| c.may_hold(e, methods));
        let (function, applies, plain) = match op {
            BinOp::Eq => ("same", hold(self, &["eq"]), Op::Eq),
            BinOp::Ne => ("differs", hold(self, &["eq"]), Op::Ne),
            BinOp::Lt => ("less", hold(self, &["cmp"]), Op::Lt),
            BinOp::Le => ("at_most", hold(self, &["cmp"]), Op::Le),
            BinOp::Gt => ("more", hold(self, &["cmp"]), Op::Gt),
            BinOp::Ge => ("at_least", hold(self, &["cmp"]), Op::Ge),
            BinOp::Add => {
                let texts = ["display", "to_str", "debug"];
                let open = both.iter().any(|e| self.is_open(e));
                let shown = open && both.iter().any(|e| self.may_hold(e, &texts));
                let own = self.is_open(left) && self.own_types("add");
                ("add", own || shown, Op::Add)
            }
            BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => {
                let (name, plain) = match op {
                    BinOp::Sub => ("sub", Op::Sub),
                    BinOp::Mul => ("mul", Op::Mul),
                    BinOp::Div => ("div", Op::Div),
                    _ => ("rem", Op::Rem),
                };
                let applies = self.is_open(left) && self.own_types(name);
                (name, applies, plain)
            }
            _ => return false,
        };
        if !applies {
            return false;
        }
        self.compile_own(function, &both, |c| _ = c.chunk.push(plain));
        true
    }

    /// Whether a value that only reads variables compiles to a jump. A list that waits on the
    /// operand stack gets a second holder there, so storing into it would copy all of it: such a
    /// value is worked out before the list is loaded.
    fn forks(&self, value: &Expr) -> bool {
        match value {
            Expr::Ternary { .. } => true,
            Expr::Binary {
                left, op, right, ..
            } => {
                let open = !self.own.is_empty() && (self.is_open(left) || self.is_open(right));
                matches!(op, BinOp::And | BinOp::Or)
                    || open
                    || self.forks(left)
                    || self.forks(right)
            }
            Expr::Unary { expr, .. } => self.forks(expr),
            Expr::Field { base, .. } => self.forks(base),
            Expr::Index { base, index, .. } => self.forks(base) || self.forks(index),
            Expr::Slice {
                base, start, end, ..
            } => self.forks(base) || self.forks(start) || self.forks(end),
            Expr::Array(items, _) => items.iter().any(|item| self.forks(item)),
            _ => false,
        }
    }

    /// `value` of `target += value`. A text takes it the way the value is shown.
    fn compile_combined(&mut self, target: &Expr, value: &Expr) {
        if self.declared_for(target, (0, Part::List), None).is_some() {
            let key = super_frontend::meta::span_key(value.span());
            self.goes_into.insert(key, (target.clone(), 0));
        }
        self.compile_expr(value);
        let is_text = |ty| matches!(self.typed.types.get_type(ty), TypeKind::Str);
        if self.is_open(value) && self.type_of_expr(target).is_some_and(is_text) {
            self.promote_display(value);
        }
    }

    /// `target += value` where the operator is, or may be, one that a type declares: the place
    /// is worked out once, and then this is `place = place + value`. `false` if it is none.
    fn compile_own_assign(
        &mut self,
        assign: &Expr,
        op: &AssignOp,
        target: &Expr,
        value: &Expr,
    ) -> bool {
        let Some(sign) = op.combines() else {
            return false;
        };
        let (of, method) = match sign {
            BinOp::Add => ("Add", "add"),
            BinOp::Sub => ("Sub", "sub"),
            BinOp::Mul => ("Mul", "mul"),
            BinOp::Div => ("Div", "div"),
            BinOp::Rem => ("Rem", "rem"),
            _ => return false,
        };
        let declared = self.trait_method(target, of, method).is_some();
        let texts = ["display", "to_str", "debug"];
        let shown = *op == AssignOp::With(BinOp::Add) && self.may_hold(value, &texts);
        if !declared && !(self.is_open(target) && (self.own_types(method) || shown)) {
            return false;
        }
        let place = self.settle_place(target, true);
        let mut value = value.clone();
        let mut end = None;
        if !declared && only_reads(&value) {
            // Numbers, texts and lists are changed where they are.
            self.compile_expr(&value);
            let slot = self.alloc_anon();
            self.chunk.push(Op::StoreLocal(slot));
            value = self.slot_expr(slot, &value);
            self.compile_expr(&place);
            self.chunk.push(Op::LoadLocal(slot));
            let is_plain = self.interner.intern("__plain");
            self.chunk.push(Op::CallHost(is_plain, 2));
            let own = self.chunk.push(Op::JumpIfFalse(0));
            let outer = std::mem::replace(&mut self.in_own, true);
            self.compile_expr_ops(&Expr::Assign {
                op: *op,
                target: Box::new(place.clone()),
                value: Box::new(value.clone()),
                span: assign.span(),
            });
            self.in_own = outer;
            end = Some(self.chunk.push(Op::Jump(0)));
            let here = self.chunk.ops.len() as u32;
            self.chunk.patch_jump(own, here);
        }
        if !self.compile_operator_trait(&place, &value, &sign, assign.span()) {
            self.compile_own(method, &[&place, &value], |c| {
                _ = c.chunk.push(plain_op(sign));
            });
        }
        self.test_combined(assign);
        let slot = self.alloc_anon();
        self.chunk.push(Op::StoreLocal(slot));
        let combined = self.slot_expr(slot, assign);
        self.compile_expr_ops(&Expr::Assign {
            op: AssignOp::Assign,
            target: Box::new(place),
            value: Box::new(combined),
            span: assign.span(),
        });
        if let Some(end) = end {
            let here = self.chunk.ops.len() as u32;
            self.chunk.patch_jump(end, here);
        }
        true
    }

    /// Compare the two values on the stack, of which `value` is the second.
    fn emit_equal(&mut self, value: &Expr) {
        if self.may_hold(value, &["eq"]) {
            self.call_own("same", 2);
        } else {
            self.chunk.push(Op::Eq);
        }
    }

    /// `x.debug()`, `x.eq(y)` and the other functions behind the language traits, for a value
    /// that may have or hold a type of its own ones. `false` if it is none of that.
    fn compile_own_method(&mut self, name: SymId, args: &[&Expr]) -> bool {
        let (function, needs): (_, &[&str]) = match (self.interner.resolve(name), args.len()) {
            ("display" | "to_str", 1) => ("show", &["display", "to_str", "debug"]),
            ("debug", 1) => ("debug", &["display", "to_str", "debug"]),
            ("hash", 1) => ("hash", &["hash"]),
            ("eq", 2) => ("same", &["eq"]),
            ("cmp", 2) => ("order", &["cmp"]),
            _ => return false,
        };
        if self.in_own || !args.iter().all(|arg| self.may_hold(arg, needs)) {
            return false;
        }
        self.compile_own(function, args, |c| {
            c.chunk.push(Op::CallHost(name, args.len() as u8));
        });
        true
    }

    /// A text shows a value with `display` or `to_str` when its type, or that of a part of it,
    /// declares one. The value is on the stack; other values become text when they are joined.
    fn promote_display(&mut self, expr: &Expr) {
        if let Some(idx) = self
            .trait_method(expr, "Display", "display")
            .or_else(|| self.trait_method(expr, "ToString", "to_str"))
        {
            let name = if self.trait_method(expr, "Display", "display").is_some() {
                "Display"
            } else {
                "ToString"
            };
            self.emit_trait_call(idx, 1, name);
        } else if self.may_hold(expr, &["display", "to_str", "debug"]) {
            self.call_own("show", 1);
        }
    }

    /// Receiver owner for UFCS, including `@w.method` where base is `Ident` / `MutRef(Ident)`.
    fn receiver_owner(&self, base: &Expr) -> Option<SymId> {
        if let Some(o) = self.expr_struct_owner(base) {
            return Some(o);
        }
        let ident = match base {
            Expr::Ident(name, _) => Some(*name),
            Expr::Unary {
                op: UnOp::MutRef,
                expr,
                ..
            } => match expr.as_ref() {
                Expr::Ident(name, _) => Some(*name),
                _ => None,
            },
            _ => None,
        }?;
        self.local_type_of(ident)
            .and_then(|tid| self.owner_from_type_id(tid))
    }
}

/// How the checker names the declaration `f`; see `TypedModule::callees`.
/// Functions and methods that run, in the order of the program.
fn declared_functions(module: &Module) -> impl Iterator<Item = &Function> {
    module.items.iter().flat_map(|item| match item {
        Item::Function(f) if !f.is_verify_only() => std::slice::from_ref(f),
        Item::Struct(s) => &s.methods,
        Item::Sum(s) => &s.methods,
        _ => &[],
    })
}

/// `Type.name(@T, U): R`, which tells two functions apart that cannot stand in for each other.
fn signature(f: &Function, names: &Interner) -> String {
    let mut out = String::new();
    if let Some(owner) = f.owner {
        out.push_str(names.resolve(owner));
        out.push('.');
    }
    out.push_str(names.resolve(f.name));
    out.push('(');
    for p in &f.params {
        out.push_str(if p.mutable { "@" } else { "" });
        out.push_str(&p.ty.text(names));
        out.push_str(", ");
    }
    out.push_str("): ");
    if let Some(ret) = &f.ret {
        out.push_str(&ret.text(names));
    }
    out
}

fn decl_key(f: &Function) -> DeclKey {
    let names = f.params.iter().map(|p| p.name).collect();
    (super_frontend::meta::span_key(f.span), names)
}

/// The operator of `+=` and its kin; `None` for a plain `=`.
fn compound_op(op: &AssignOp) -> Option<Op> {
    op.combines().map(plain_op)
}

/// What an operator does with two values on the stack.
fn plain_op(op: BinOp) -> Op {
    match op {
        BinOp::Add => Op::Add,
        BinOp::Sub => Op::Sub,
        BinOp::Mul => Op::Mul,
        BinOp::Div => Op::Div,
        BinOp::Rem => Op::Rem,
        BinOp::Eq => Op::Eq,
        BinOp::Ne => Op::Ne,
        BinOp::Lt => Op::Lt,
        BinOp::Le => Op::Le,
        BinOp::Gt => Op::Gt,
        BinOp::Ge => Op::Ge,
        BinOp::And | BinOp::Or => unreachable!("handled by compile_logical"),
        BinOp::BitAnd => Op::BitAnd,
        BinOp::BitOr => Op::BitOr,
        BinOp::BitXor => Op::BitXor,
        BinOp::Shl => Op::Shl,
        BinOp::Shr => Op::Shr,
        BinOp::UShr => Op::UShr,
    }
}

/// Whether evaluating `expr` runs no code that could change a variable.
fn only_reads(expr: &Expr) -> bool {
    match expr {
        Expr::Ident(..)
        | Expr::Int(..)
        | Expr::Float(..)
        | Expr::Bool(..)
        | Expr::None(_)
        | Expr::It(_)
        | Expr::IndexIdent(_)
        | Expr::ErrIdent(_) => true,
        Expr::Binary { left, right, .. } => only_reads(left) && only_reads(right),
        Expr::Unary { op, expr, .. } => !matches!(op, UnOp::MutRef) && only_reads(expr),
        Expr::Field { base, .. } => only_reads(base),
        Expr::Index { base, index, .. } => only_reads(base) && only_reads(index),
        Expr::Slice {
            base, start, end, ..
        } => only_reads(base) && only_reads(start) && only_reads(end),
        Expr::Ternary {
            cond,
            then_expr,
            else_expr,
            ..
        } => only_reads(cond) && only_reads(then_expr) && only_reads(else_expr),
        Expr::Array(items, _) => items.iter().all(only_reads),
        _ => false,
    }
}

/// `place` of the argument `@place`.
fn changed_place(arg: &Expr) -> Option<&Expr> {
    match arg {
        Expr::Unary {
            op: UnOp::MutRef,
            expr,
            ..
        } => Some(expr),
        _ => None,
    }
}

/// Looks for code that may change the variable `root` while an expression is worked out. Any call
/// may change a module-level one.
struct Changes {
    root: SymId,
    global: bool,
    found: bool,
}

impl Changes {
    fn may(expr: &Expr, root: SymId, global: bool) -> bool {
        let mut look = Self {
            root,
            global,
            found: false,
        };
        look.expr(&mut expr.clone());
        look.found
    }

    fn starts_at_root(&self, place: &Expr) -> bool {
        match place {
            Expr::Field { base, .. } | Expr::Index { base, .. } => self.starts_at_root(base),
            Expr::Ident(name, _) => *name == self.root,
            // `it` and `index` have no name to compare here.
            _ => true,
        }
    }
}

impl Rewrite for Changes {
    fn expr(&mut self, expr: &mut Expr) {
        match expr {
            Expr::Unary {
                op: UnOp::MutRef,
                expr,
                ..
            } => self.found |= self.starts_at_root(expr),
            Expr::Assign { .. } => self.found = true,
            // Made here, run later.
            Expr::Lambda { .. } => return,
            Expr::Call { .. } | Expr::Pipeline { .. } | Expr::Await(..) => {
                self.found |= self.global;
            }
            _ => {}
        }
        walk_expr(self, expr);
    }

    fn stmt(&mut self, stmt: &mut Stmt) {
        self.found |= !matches!(stmt, Stmt::Expr(_));
        walk_stmt(self, stmt);
    }
}

/// The position of generated code for `expr`. It is empty, so it has no type of its own.
fn generated_at(expr: &Expr) -> super_core::Span {
    let mut at = expr.span();
    at.lo = at.hi;
    at
}

/// Steps that the compiler writes as a loop over the receiver. They change nothing, so an `@`
/// before them only matters for the calls that come first: `@jobs.pop().keep(it > 2)`.
fn is_loop_step(name: &str, args: usize) -> bool {
    match name {
        "keep" | "map" | "group_by" => args == 1,
        "reduce" | "par_reduce" => args == 2,
        "any" | "all" => args <= 1,
        _ => args == 0 && PipelineReduce::named(name).is_some(),
    }
}

/// Built-in operations whose arguments are plain values, so that a type's own method of the
/// same name can be chosen at run time.
fn is_value_stage(name: &str, args: usize) -> bool {
    match name {
        "send" | "try_send" => args == 1,
        "recv" | "try_recv" | "close" | "load" | "sum" | "product" | "min" | "max" | "mean"
        | "variance" | "any" | "all" => args == 0,
        _ => false,
    }
}

#[derive(Clone, Copy)]
enum PipelineReduce {
    Sum,
    Product,
    Min,
    Max,
    Any,
    All,
    Mean,
    Variance,
    Reduce,
}

impl PipelineReduce {
    /// The reduction without arguments, or with a test, that a method name stands for.
    fn named(name: &str) -> Option<Self> {
        Some(match name.strip_prefix("par_").unwrap_or(name) {
            "sum" => Self::Sum,
            "product" => Self::Product,
            "min" => Self::Min,
            "max" => Self::Max,
            "mean" => Self::Mean,
            "variance" => Self::Variance,
            "any" => Self::Any,
            "all" => Self::All,
            _ => return None,
        })
    }
}

/// What an argument has to be for an overload that is selected when the program runs.
#[derive(Clone, PartialEq)]
enum KindTest {
    Kind(&'static str),
    IsA(String),
}

/// One step of `xs.keep(…).map(…)`.
#[derive(Clone, Copy)]
enum Stage<'a> {
    Keep(&'a Expr),
    Map(&'a Expr),
}

/// `source.keep(…).map(…)`, the steps in the order they run.
struct Chain<'a> {
    source: &'a Expr,
    stages: Vec<Stage<'a>>,
}

/// Does `expr` name the variable `root`?
fn names(expr: &Expr, root: SymId) -> bool {
    struct Search(SymId, bool);
    impl super_frontend::walk::Rewrite for Search {
        fn expr(&mut self, expr: &mut Expr) {
            self.1 |= matches!(expr, Expr::Ident(name, _) if *name == self.0);
            super_frontend::walk::walk_expr(self, expr);
        }
    }
    let mut search = Search(root, false);
    super_frontend::walk::Rewrite::expr(&mut search, &mut expr.clone());
    search.1
}

/// Does `expr` reduce a list to a value?
fn reduces(expr: &Expr, interner: &Interner) -> bool {
    struct Search<'a>(&'a Interner, bool);
    impl super_frontend::walk::Rewrite for Search<'_> {
        fn expr(&mut self, expr: &mut Expr) {
            if let Expr::Pipeline { method, .. } = expr {
                let name = self.0.resolve(*method);
                self.1 |= name == "reduce" || PipelineReduce::named(name).is_some();
            }
            super_frontend::walk::walk_expr(self, expr);
        }
    }
    let mut search = Search(interner, false);
    super_frontend::walk::Rewrite::expr(&mut search, &mut expr.clone());
    search.1
}

/// Does `expr` ask for the position of the element?
fn uses_index(expr: &Expr) -> bool {
    struct Search(bool);
    impl super_frontend::walk::Rewrite for Search {
        fn expr(&mut self, expr: &mut Expr) {
            self.0 |= matches!(expr, Expr::IndexIdent(_));
            super_frontend::walk::walk_expr(self, expr);
        }
    }
    let mut search = Search(false);
    super_frontend::walk::Rewrite::expr(&mut search, &mut expr.clone());
    search.0
}

/// Does `cond` ask whether something is `none`? Then what follows may rely on the answer.
fn asks_none(cond: &Expr) -> bool {
    match cond {
        Expr::None(_) => true,
        Expr::Unary { expr, .. } => asks_none(expr),
        Expr::Binary { left, right, .. } => asks_none(left) || asks_none(right),
        _ => false,
    }
}

struct ReduceCombiner<'a> {
    init: &'a Expr,
    combiner: &'a Expr,
}

enum OpFinish {
    Value,
    Not,
    Cmp(Op),
}

fn function_always_inline(f: &Function) -> bool {
    if f.attrs
        .iter()
        .any(|a| matches!(a.kind, MetaAttrKind::Inline))
    {
        return true;
    }
    // Heuristic: expression-bodied leaves that only call host / return a trivial expr.
    match &f.body {
        FnBody::Expr(Expr::Call { callee, .. }) => {
            matches!(callee.as_ref(), Expr::Field { base, .. } if matches!(base.as_ref(), Expr::Ident(_, _)))
                || matches!(callee.as_ref(), Expr::Ident(_, _))
        }
        FnBody::Expr(
            Expr::Ident(_, _)
            | Expr::Int(_, _)
            | Expr::Float(_, _)
            | Expr::Bool(_, _)
            | Expr::String(_, _)
            | Expr::None(_),
        ) => true,
        FnBody::Expr(Expr::Binary { left, right, .. }) => {
            matches!(
                left.as_ref(),
                Expr::Ident(_, _) | Expr::Int(_, _) | Expr::Float(_, _)
            ) && matches!(
                right.as_ref(),
                Expr::Ident(_, _) | Expr::Int(_, _) | Expr::Float(_, _)
            )
        }
        _ => false,
    }
}
