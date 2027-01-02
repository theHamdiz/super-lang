//! Boxed (`SuperVal`) lowering for code without static types.
//!
//! One C function per bytecode function. Operand depths are known statically, so every operand is
//! a fixed `st[k]` and the arrays are exactly as large as the body needs.
//!
//! Every local, operand and global owns what it holds. An operand that was only read from a
//! variable borrows from it: the emitter knows which ones do, and makes them owners when an op
//! takes its operand over, when the variable changes, and where control flow meets. Functions
//! take their arguments over and hand `@` parameters back.
//!
//! Functions that handle values with a `drop` method ([`crate::drops`]) are lowered strictly: no
//! operand borrows, so that the last holder goes away exactly where it does on the VM, and
//! `SUP_DRAIN` runs the `drop` methods right after the op that let go.

use super::flow::{self, Flow};
use super::ownership::{self, Code, Flat, Marks, Summary};
use super::places::{Place, Root, Scan, Step};
use super::{escape_c_string, function_c_name};
use crate::bytecode::{Chunk, Op};
use crate::entries::Entries;
use crate::places;
use crate::value::Value;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::Arc;
use super_core::{Held, Interner, SymId};

/// Frames with more values than this live on the heap.
const MAX_STACK_FRAME: usize = 1024;

/// Whole-program facts shared by both lowerings.
pub(super) struct Analysis {
    pub flows: HashMap<usize, Flow>,
    pub top: Flow,
    pub summary: Summary,
    /// The program with last reads turned into moves, as the VM runs it.
    moved: Chunk,
    /// Flows of `moved`, for the strict functions and strict top-level code.
    strict: HashMap<Option<usize>, Flow>,
    /// Reads of a field, at any depth inside a local, that is replaced before it is read again.
    taken: HashSet<usize>,
    /// By-value parameters that are stored or returned as they are where they are read last.
    kept: HashSet<(usize, u16)>,
    /// Functions during which a request or connection may end.
    leaves: HashSet<usize>,
    /// Bodies whose stack shape is inconsistent, with the reason.
    broken: HashMap<usize, String>,
}

/// See [`Analysis::kept`].
fn kept_params(
    chunk: &Chunk,
    moved: &Chunk,
    flows: &HashMap<usize, Flow>,
) -> HashSet<(usize, u16)> {
    let mut kept = HashSet::new();
    for (fi, flow) in flows {
        let called = &chunk.functions[*fi];
        let by_value = |s: &u16| {
            let changed = called.mut_params.get(*s as usize).copied().unwrap_or(false);
            *s < u16::from(called.arity) && !changed
        };
        for pc in flow.ops.keys() {
            if let Op::TakeLocal(s) = &moved.ops[*pc]
                && by_value(s)
                && matches!(
                    chunk.ops.get(pc + 1),
                    Some(Op::StoreLocal(_) | Op::StoreGlobal(_) | Op::Return)
                )
            {
                kept.insert((*fi, *s));
            }
        }
    }
    kept
}

impl Analysis {
    pub fn new(chunk: &Chunk, interner: &Interner) -> Self {
        let empty = || Flow {
            entry: 0,
            top_level: true,
            ops: Default::default(),
            max_stack: 0,
            max_iters: 0,
        };
        let mut broken = HashMap::new();
        let top = Flow::of_top_level(chunk).unwrap_or_else(|why| {
            broken.insert(usize::MAX, why);
            empty()
        });
        let mut flows = HashMap::new();
        for fi in 0..chunk.functions.len() {
            let flow = Flow::of_function(chunk, fi).unwrap_or_else(|why| {
                broken.insert(fi, why);
                empty()
            });
            flows.insert(fi, flow);
        }
        let code = Code {
            chunk,
            interner,
            flows: &flows,
            top: &top,
            flat: None,
        };
        let (summary, ..) = ownership::solve(&code);
        let mut moved = chunk.clone();
        crate::moves::mark_moves_for_c(&mut moved, interner);
        let mut strict = HashMap::new();
        let dropping = (0..chunk.functions.len()).filter(|fi| chunk.functions[*fi].drops);
        let top_level = chunk.drops.top_level.then_some(None);
        for body in dropping.map(Some).chain(top_level) {
            let flow = body.map_or_else(
                || Flow::of_top_level(&moved),
                |fi| Flow::of_function(&moved, fi),
            );
            // Anything wrong with it was found above.
            strict.extend(flow.ok().map(|flow| (body, flow)));
        }
        Self {
            kept: kept_params(chunk, &moved, &flows),
            moved,
            strict,
            taken: taken_fields(chunk, interner, &summary, flows.values().chain([&top])),
            leaves: summary.reaching(chunk, &flows, |op| ends_arena(op, interner)),
            flows,
            top,
            summary,
            broken,
        }
    }

    /// The `LoadLocal` at `pc` is the last read of its value.
    pub fn takes_local(&self, pc: usize) -> bool {
        matches!(self.moved.ops[pc], Op::TakeLocal(_))
    }

    /// The `GetField` at `pc` reads a field that is replaced before it is read again.
    pub fn takes_field(&self, pc: usize) -> bool {
        self.taken.contains(&pc) || pc > 0 && matches!(self.moved.ops[pc - 1], Op::TakeField(..))
    }

    /// Whether the function changes or keeps its by-value argument.
    pub fn takes(&self, function: usize, param: u16) -> bool {
        self.summary.is_moved(function, param) || self.kept.contains(&(function, param))
    }

    /// Whether every way on from `from` leads to where `place` gets a new value, without looking
    /// at the old one. `depth`: operands on the stack at `from`.
    pub fn is_replaced(
        &self,
        chunk: &Chunk,
        interner: &Interner,
        place: &Place,
        from: usize,
        depth: usize,
    ) -> bool {
        let scan = Scan {
            chunk,
            interner,
            summary: &self.summary,
            targets: &HashSet::new(),
        };
        scan.replaced(place, from, depth)
    }

    /// Whether a request or connection may end while the op runs.
    pub fn may_end_arena(&self, op: &Op, interner: &Interner) -> bool {
        let mut callees = self.summary.callees(op).into_iter();
        ends_arena(op, interner) || callees.any(|f| self.leaves.contains(&f))
    }

    /// The same facts for typed code, which knows more about its values. General code gets
    /// references of its own from it, whatever convention it has.
    pub fn typed(&self, chunk: &Chunk, interner: &Interner, flat: &Flat) -> TypedMarks {
        let code = Code {
            chunk,
            interner,
            flows: &self.flows,
            top: &self.top,
            flat: Some(flat),
        };
        let (summary, marks, top) = ownership::solve(&code);
        TypedMarks {
            marks,
            top,
            summary: Some(summary),
        }
    }
}

impl TypedMarks {
    /// The body changes or keeps this argument, which it got by value.
    pub fn takes(&self, f: usize, param: u16) -> bool {
        (self.summary.as_ref()).is_some_and(|summary| summary.is_moved(f, param))
    }

    /// The same, or the result is the argument or a part of it.
    pub fn keeps(&self, f: usize, param: u16) -> bool {
        let gives_back = |summary: &Summary| summary.gives_back(f, param);
        self.takes(f, param) || self.summary.as_ref().is_some_and(gives_back)
    }
}

/// Marks for typed code.
#[derive(Default)]
pub(super) struct TypedMarks {
    summary: Option<Summary>,
    pub marks: HashMap<usize, Marks>,
    pub top: Marks,
}

/// The last step of every `local.f.g` whose value moves out, because a new one follows.
fn taken_fields<'f>(
    chunk: &Chunk,
    interner: &Interner,
    summary: &Summary,
    flows: impl Iterator<Item = &'f Flow>,
) -> HashSet<usize> {
    let jumps = chunk.ops.iter().filter_map(Op::jump_target);
    let targets: HashSet<usize> = jumps.map(|t| t as usize).collect();
    let scan = Scan {
        chunk,
        interner,
        summary,
        targets: &targets,
    };
    let mut taken = HashSet::new();
    for flow in flows {
        for (&start, shape) in &flow.ops {
            let Op::LoadLocal(slot) = chunk.ops[start] else {
                continue;
            };
            let mut place = Place::of(Root::Slot(slot));
            for (pc, op) in chunk.ops.iter().enumerate().skip(start + 1) {
                let Op::GetField(field) = op else { break };
                if targets.contains(&pc) {
                    break;
                }
                place = place.then(Step::Field(*field));
                if scan.replaced(&place, pc + 1, shape.stack + 1) {
                    taken.insert(pc);
                }
            }
        }
    }
    taken
}

/// Whether the op opens the memory of a request or connection.
pub(super) fn begins_arena(op: &Op, interner: &Interner) -> bool {
    let Op::CallHost(name, _) = op else {
        return false;
    };
    let name = interner.resolve(*name);
    name.ends_with("sys_req_enter") || name.ends_with("sys_conn_enter")
}

/// Whether the op gives the memory of a request or connection back.
fn ends_arena(op: &Op, interner: &Interner) -> bool {
    let Op::CallHost(name, _) = op else {
        return false;
    };
    let name = interner.resolve(*name);
    name.ends_with("sys_req_leave") || name.ends_with("sys_conn_leave")
}

pub(super) fn emit_function(
    out: &mut String,
    chunk: &Chunk,
    interner: &Interner,
    analysis: &Analysis,
    fi: usize,
    start: Option<&String>,
) {
    let f = &chunk.functions[fi];
    let linkage = if f.always_inline {
        "static inline __attribute__((always_inline)) "
    } else {
        "static "
    };
    let name = function_c_name(chunk, interner, fi);
    writeln!(
        out,
        "{linkage}SuperVal {name}(SuperVal *restrict args, int nargs) {{"
    )
    .unwrap();
    out.push_str(start.map_or("", String::as_str));
    let body = Body::new(chunk, interner, analysis, Some(fi));
    body.emit(out, analysis.broken.get(&fi));
    writeln!(out, "}}").unwrap();
}

/// Boxed `super_module_main` for modules whose top-level code has no static types.
pub(super) fn emit_module_main(
    out: &mut String,
    chunk: &Chunk,
    interner: &Interner,
    analysis: &Analysis,
) {
    let mut body = Body::new(chunk, interner, analysis, None);
    body.tests = chunk
        .tests
        .iter()
        .map(|t| (t.entry as usize, interner.resolve(t.name).to_owned()))
        .collect();
    body.emit_main(out, analysis.broken.get(&usize::MAX));
}

/// Program text, as a value that nobody has to release.
pub(super) fn literal(text: &str) -> String {
    literal_of(&escape_c_string(text))
}

fn literal_of(escaped: &str) -> String {
    format!("SUP_LIT(\"{escaped}\")")
}

/// C expression that builds constant `i` as a fresh value.
fn const_expr(value: &Value, index: Option<usize>) -> String {
    match (value, index) {
        (Value::Int(_), Some(i)) => format!("super_int(SUPER_I64_{i})"),
        (Value::Float(_), Some(i)) => format!("super_float(SUPER_F64_{i})"),
        (Value::Bool(_), Some(i)) => format!("super_bool(SUPER_BOOL_{i})"),
        (Value::Str(_), Some(i)) => format!("super_str(SUPER_STR_{i})"),
        (Value::Int(n), None) => format!("super_int({})", int_literal(*n)),
        (Value::Float(f), None) => format!("super_float({})", float_literal(*f)),
        (Value::Bool(b), None) => format!("super_bool({})", i32::from(*b)),
        (Value::Str(s), None) => format!("super_str({})", literal(s)),
        (Value::Bytes(b), Some(i)) => format!("super_bytes(SUPER_BYTES_{i}, {})", b.len()),
        (Value::Bytes(b), None) => format!(
            "super_bytes((const uint8_t *)\"{}\", {})",
            b.iter().fold(String::new(), |mut out, x| {
                let _ = write!(out, "\\{x:03o}");
                out
            }),
            b.len()
        ),
        (Value::Array(a), Some(i)) if is_int_table(value) => {
            format!("super_arr_ints(SUPER_LUT_{i}, {})", a.len())
        }
        (Value::Array(a), _) => list_expr("super_arr_lit", a.iter().cloned()),
        (Value::ArrayI64(a), _) => list_expr("super_arr_lit", a.iter().map(|x| Value::Int(*x))),
        (Value::ArrayF64(a), _) => list_expr("super_arr_lit", a.iter().map(|x| Value::Float(*x))),
        (Value::Range { start, end }, _) => format!(
            "super_range({}, {})",
            int_literal(*start),
            int_literal(*end)
        ),
        (Value::Duration(n), _) => format!("super_duration({})", int_literal(*n)),
        (Value::Error(e), _) => format!("super_err({})", literal(e)),
        (Value::Optional(Some(v)), _) => const_expr(v, None),
        (Value::Map(m), _) => fields_expr(m, 1, None),
        (Value::Struct { label, fields, .. }, _) => fields_expr(fields, 0, label.as_deref()),
        _ => "SUPER_NULL".into(),
    }
}

fn list_expr(make: &str, items: impl Iterator<Item = Value>) -> String {
    let items: Vec<String> = items.map(|v| const_expr(&v, None)).collect();
    if items.is_empty() {
        return format!("{make}(NULL, 0)");
    }
    let n = items.len();
    format!("{make}((SuperVal[]){{ {} }}, {n})", items.join(", "))
}

fn fields_expr(fields: &Entries, is_map: u8, label: Option<&str>) -> String {
    let mut keys: Vec<&str> = fields.keys().collect();
    keys.sort();
    let pairs: Vec<String> = keys
        .iter()
        .flat_map(|k| {
            let key = format!("super_str({})", literal(k));
            [key, const_expr(&fields[k], None)]
        })
        .collect();
    let label = label.map_or("NULL".into(), |l| format!("\"{}\"", escape_c_string(l)));
    let n = keys.len();
    let pairs = if n == 0 {
        "NULL".to_owned()
    } else {
        format!("(SuperVal[]){{ {} }}", pairs.join(", "))
    };
    format!("super_obj_lit(super_obj_alloc({n}, {is_map}, {label}), {pairs}, {n})")
}

/// Constant arrays that become a static C table.
pub(super) fn is_int_table(value: &Value) -> bool {
    matches!(value, Value::Array(a) if !a.is_empty() && a.iter().all(|v| matches!(v, Value::Int(_))))
}

pub(super) fn int_literal(n: i64) -> String {
    if n == i64::MIN {
        "INT64_MIN".into()
    } else {
        format!("{n}LL")
    }
}

pub(super) fn float_literal(f: f64) -> String {
    if f.is_nan() {
        "((double)NAN)".into()
    } else if f.is_infinite() {
        let sign = if f < 0.0 { "-" } else { "" };
        format!("({sign}(double)INFINITY)")
    } else {
        format!("{f:?}")
    }
}

/// Static data behind the constant pool.
pub(super) fn emit_const_pool(out: &mut String, chunk: &Chunk) {
    writeln!(out, "/* --- constant pool --- */").unwrap();
    for (i, c) in chunk.consts.iter().enumerate() {
        match c {
            Value::Str(s) => {
                let text = escape_c_string(s);
                writeln!(out, "SUP_TEXT(SUPER_STR_{i}, \"{text}\");").unwrap();
            }
            Value::Int(n) => {
                let n = int_literal(*n);
                writeln!(out, "static const int64_t SUPER_I64_{i} = {n};").unwrap();
            }
            Value::Float(f) => {
                let f = float_literal(*f);
                writeln!(out, "static const double SUPER_F64_{i} = {f};").unwrap();
            }
            Value::Bool(b) => {
                writeln!(out, "static const bool SUPER_BOOL_{i} = {b};").unwrap();
            }
            Value::Array(elems) if is_int_table(c) => {
                let vals: Vec<String> = elems.iter().map(|v| int_literal(v.as_int())).collect();
                writeln!(
                    out,
                    "static constexpr int64_t SUPER_LUT_{i}[] = {{ {} }};",
                    vals.join(", ")
                )
                .unwrap();
                let n = elems.len();
                writeln!(out, "static constexpr size_t SUPER_LUT_{i}_LEN = {n};").unwrap();
            }
            Value::Bytes(b) => {
                let hex: Vec<String> = b.iter().map(|x| format!("0x{x:02x}")).collect();
                let body = if hex.is_empty() {
                    "0".to_owned()
                } else {
                    hex.join(", ")
                };
                writeln!(
                    out,
                    "static constexpr uint8_t SUPER_BYTES_{i}[] = {{ {body} }};"
                )
                .unwrap();
            }
            _ => {}
        }
    }
    writeln!(out).unwrap();
}

/// Some constant holds U+0000, so the string helpers must expect its two-byte form.
pub(super) fn has_nul_text(chunk: &Chunk) -> bool {
    fn has(v: &Value) -> bool {
        match v {
            Value::Str(s) => s.contains('\0'),
            Value::Array(a) => a.iter().any(has),
            Value::Map(m) | Value::Struct { fields: m, .. } => {
                m.iter().any(|(k, v)| k.contains('\0') || has(v))
            }
            _ => false,
        }
    }
    chunk.consts.iter().any(has)
}

/// Who releases a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Hold {
    /// Nobody: a number, a bool, `none`.
    Num,
    /// Nobody: program text.
    Text,
    /// Its variable or place, which outlives this use.
    Borrowed,
    /// The operand or local itself.
    Own,
}

#[derive(Clone, Debug)]
struct Operand {
    hold: Hold,
    /// Where the value was read from, while that still holds it.
    place: Option<Place>,
    /// The operand as an index: a constant, or a local that has not changed since.
    step: Option<Step>,
}

impl Operand {
    fn new(hold: Hold) -> Self {
        Self {
            hold,
            place: None,
            step: None,
        }
    }
}

struct Body<'a> {
    chunk: &'a Chunk,
    /// The ops, with last reads as moves.
    ops: &'a [Op],
    interner: &'a Interner,
    flow: &'a Flow,
    func: Option<usize>,
    /// Values with a `drop` method are handled here.
    strict: bool,
    summary: &'a Summary,
    leaves: &'a HashSet<usize>,
    /// Ops that need a label.
    targets: HashSet<usize>,
    /// Test names by entry.
    tests: HashMap<usize, String>,
    /// What each local ever holds.
    slots: Vec<Hold>,
    /// Locals read later, for each op during which an arena may end.
    live_after: HashMap<usize, HashSet<u16>>,
    st: Vec<Operand>,
    code: String,
}

const DROP_LOCALS: &str = "/*@DROP@*/";
/// Stands before each test in the top-level code: `/*@TEST 120@*/`.
const TEST: &str = "/*@TEST ";
/// Runs the `drop` methods of the values that just went away.
const DRAIN: &str = " SUP_DRAIN();";

impl<'a> Body<'a> {
    fn new(
        chunk: &'a Chunk,
        interner: &'a Interner,
        analysis: &'a Analysis,
        func: Option<usize>,
    ) -> Self {
        let strict = analysis.strict.get(&func);
        Self {
            chunk: strict.map_or(chunk, |_| &analysis.moved),
            ops: &analysis.moved.ops,
            interner,
            flow: strict.unwrap_or_else(|| func.map_or(&analysis.top, |fi| &analysis.flows[&fi])),
            func,
            strict: strict.is_some(),
            summary: &analysis.summary,
            leaves: &analysis.leaves,
            targets: HashSet::new(),
            tests: HashMap::new(),
            slots: Vec::new(),
            live_after: HashMap::new(),
            st: Vec::new(),
            code: String::new(),
        }
    }

    fn emit(self, out: &mut String, broken: Option<&String>) {
        let (frame, code, _) = self.render(broken);
        out.push_str(&frame);
        out.push_str(&code);
        if !code.contains("return ") {
            out.push_str(super::NEVER_RETURNS);
        }
    }

    /// The top-level code. Each test becomes a C function: compilers need far too long for one
    /// that holds them all.
    fn emit_main(self, out: &mut String, broken: Option<&String>) {
        let end = if self.strict { DRAIN } else { "" };
        let (frame, code, drops) = self.render(broken);
        let mut parts = code.split(TEST);
        let main = parts.next().unwrap_or_default();
        let mut calls = String::new();
        let mut entries = Vec::new();
        let mut tests = Vec::new();
        for part in parts {
            let (entry, code) = part.split_once("@*/").unwrap_or_default();
            entries.push(format!("goto L_{entry};"));
            tests.push((entry, code));
            writeln!(calls, "    (void)super_test_{entry}();").unwrap();
        }
        // Whatever leads on to another test ends this one.
        let leave = |code: &str, by: &str| {
            entries
                .iter()
                .fold(code.to_owned(), |code, jump| code.replace(jump, by))
        };
        for (entry, code) in &tests {
            let label = format!("  L_{entry}:;\n");
            let code = leave(&code.replacen(&label, "", 1), "goto L_end;");
            let label = if code.contains("goto L_end;") {
                "  L_end:;\n"
            } else {
                ""
            };
            writeln!(
                out,
                "[[gnu::noinline]] static SuperVal super_test_{entry}(void) {{\n{frame}{code}{label}    \
                 {drops}{end}\n    return SUPER_NULL;\n}}",
            )
            .unwrap();
        }
        let main = leave(main, "goto L_tests;");
        let label = if main.contains("goto L_tests;") {
            "  L_tests:;\n"
        } else {
            ""
        };
        writeln!(
            out,
            "static SuperVal super_module_main(void) {{\n{frame}{main}{label}{calls}    return SUPER_NULL;\n}}"
        )
        .unwrap();
    }

    /// The declarations at the start of the C function, its code, and what releases its locals.
    fn render(mut self, broken: Option<&String>) -> (String, String, String) {
        let mut frame = String::new();
        let out = &mut frame;
        if self.func.is_some() {
            writeln!(out, "  (void)args; (void)nargs;").unwrap();
        }
        if let Some(why) = broken {
            let why = escape_c_string(why);
            writeln!(out, "  sup_panic(\"internal error: {why}\");").unwrap();
            return (frame, String::new(), String::new());
        }
        let arity = self
            .func
            .map_or(0, |fi| self.chunk.functions[fi].arity as usize);
        let locals = self.locals().max(arity).max(1);
        let stack = self.flow.max_stack.max(1);
        if locals + stack > MAX_STACK_FRAME {
            writeln!(
                out,
                "  __attribute__((cleanup(sup_frame_free))) SuperVal *lo = sup_frame_new({});\n  \
                 SuperVal *st = lo + {locals};",
                locals + stack
            )
            .unwrap();
        } else {
            writeln!(out, "  SuperVal lo[{locals}] = {{0}};").unwrap();
            writeln!(out, "  SuperVal st[{stack}];").unwrap();
        }
        if self.flow.max_iters > 0 {
            writeln!(out, "  SuperIter it[{}];", self.flow.max_iters).unwrap();
        }
        writeln!(out, "  (void)lo; (void)st;").unwrap();
        if arity > 0 {
            writeln!(
                out,
                "  for (int i = 0; i < nargs && i < {arity}; ++i) lo[i] = args[i];"
            )
            .unwrap();
        }
        let order = self.order();
        self.find_targets(&order);
        self.find_live(&order);
        self.slots = vec![Hold::Num; locals];
        self.slots[..arity].fill(Hold::Own);
        // What a local holds depends on what others hold.
        loop {
            let before = self.slots.clone();
            self.code.clear();
            self.body(&order);
            if self.slots == before {
                break;
            }
        }
        let owning: Vec<usize> = (0..locals)
            .filter(|s| self.slots[*s] == Hold::Own)
            .collect();
        let drops = if owning.len() > 8 {
            format!("super_drop_all(lo, {locals}); ")
        } else {
            let drops = owning.iter().map(|s| format!("super_drop(lo[{s}]); "));
            drops.collect()
        };
        (frame, self.code.replace(DROP_LOCALS, &drops), drops)
    }

    fn body(&mut self, order: &[usize]) {
        let notes: HashMap<u32, Vec<String>> =
            self.chunk
                .opt_notes
                .iter()
                .fold(HashMap::new(), |mut map, note| {
                    let text = format!("{:?} : {}", note.kind, note.detail);
                    map.entry(note.at).or_insert_with(Vec::new).push(text);
                    map
                });
        let mut falls_in = false;
        for (i, pc) in order.iter().enumerate() {
            let depth = self.flow.ops[pc].stack;
            if self.tests.contains_key(pc) {
                write!(self.code, "{TEST}{pc}@*/").unwrap();
            }
            if self.targets.contains(pc) {
                writeln!(self.code, "  L_{pc}:;").unwrap();
            }
            if self.targets.contains(pc) || !falls_in {
                self.st = vec![Operand::new(Hold::Own); depth];
            }
            debug_assert_eq!(self.st.len(), depth, "op {pc}");
            if let Some(name) = self.tests.get(pc) {
                let name = escape_c_string(name);
                writeln!(self.code, "    super_test = \"{name}\";").unwrap();
            }
            for note in notes.get(&(*pc as u32)).into_iter().flatten() {
                writeln!(self.code, "    /* opt {} */", note.replace("*/", "* /")).unwrap();
            }
            self.op(*pc);
            let next = pc + 1;
            let falls = self.flow.successors(self.chunk, *pc).contains(&next)
                && !matches!(self.ops[*pc], Op::Return | Op::Jump(_));
            falls_in = falls && order.get(i + 1) == Some(&next);
            if falls && (!falls_in || self.targets.contains(&next)) {
                self.settle_for(&[next], self.st.len());
            }
            if falls && !falls_in {
                match self.flow.ops.contains_key(&next) {
                    true => self.line(&format!("goto L_{next};")),
                    false => self.leave(self.flow.ops[pc].iters),
                }
            }
        }
        if order.is_empty() {
            self.line("return SUPER_NULL;");
        }
    }

    fn line(&mut self, text: &str) {
        self.code.push_str("    ");
        self.code.push_str(text);
        self.code.push('\n');
    }

    fn locals(&self) -> usize {
        let mut n = self
            .func
            .map_or(0, |fi| self.chunk.functions[fi].local_count as usize);
        for pc in self.flow.ops.keys() {
            let slot = match &self.chunk.ops[*pc] {
                Op::LoadLocal(s)
                | Op::TakeLocal(s)
                | Op::TakeField(s, _)
                | Op::StoreLocal(s)
                | Op::Release(s) => *s,
                Op::PlaceTake(at) | Op::PlaceSet(at, _) | Op::PlaceSetIt(at) => {
                    let slots = self.chunk.places[*at as usize].slots();
                    slots.max().unwrap_or(0)
                }
                Op::Move(a, b) => *a.max(b),
                Op::LoopStep { counter, limit, .. } => *counter.max(limit),
                Op::CallMut(_, _, wb) => self
                    .writebacks(*wb)
                    .iter()
                    .map(|(slot, _)| *slot)
                    .max()
                    .unwrap_or(0),
                _ => continue,
            };
            n = n.max(slot as usize + 1);
        }
        n
    }

    fn writebacks(&self, wb: u16) -> &'a [(u16, u16)] {
        let list = self.chunk.mut_writebacks.get(wb as usize);
        list.map_or(&[], Vec::as_slice)
    }

    /// Reachable ops, entry first.
    fn order(&self) -> Vec<usize> {
        let pcs = self.flow.ops.keys().copied();
        let (before, after): (Vec<_>, Vec<_>) = pcs.partition(|pc| *pc < self.flow.entry);
        after.into_iter().chain(before).collect()
    }

    /// Straight-line ops get no label: compilers warn about unused ones.
    fn find_targets(&mut self, order: &[usize]) {
        let mut targets = BTreeSet::new();
        for (i, pc) in order.iter().enumerate() {
            for next in self.flow.successors(self.chunk, *pc) {
                let jumps = match &self.chunk.ops[*pc] {
                    Op::Jump(_) | Op::Return => true,
                    _ => next != pc + 1 || order.get(i + 1) != Some(&next),
                };
                // A conditional jump to the next op still names its label.
                let target = self.chunk.ops[*pc].jump_target();
                let named = next == pc + 1 && target == Some(next as u32);
                if jumps || named {
                    targets.insert(next);
                }
            }
        }
        targets.retain(|t| self.flow.ops.contains_key(t));
        self.targets = targets.into_iter().collect();
    }

    /// Whether a request or connection may end while the op runs.
    fn may_end_arena(&self, op: &Op) -> bool {
        ends_arena(op, self.interner)
            || self
                .summary
                .callees(op)
                .iter()
                .any(|f| self.leaves.contains(f))
    }

    fn find_live(&mut self, order: &[usize]) {
        // Programs with `drop` methods have no arenas.
        if self.strict {
            return;
        }
        let ending = |pc: &&usize| self.may_end_arena(&self.chunk.ops[**pc]);
        let ending: Vec<usize> = order.iter().filter(ending).copied().collect();
        if ending.is_empty() {
            return;
        }
        let returned: HashSet<u16> = self.func.map_or_else(HashSet::new, |fi| {
            let params = 0..self.chunk.functions[fi].arity as u16;
            params.filter(|p| self.summary.is_owned(fi, *p)).collect()
        });
        let mut before: HashMap<usize, HashSet<u16>> = HashMap::new();
        let after = |pc: usize, before: &HashMap<usize, HashSet<u16>>| -> HashSet<u16> {
            if matches!(self.chunk.ops[pc], Op::Return | Op::Halt) {
                return returned.clone();
            }
            let next = self.flow.successors(self.chunk, pc);
            let live = next.iter().filter_map(|n| before.get(n));
            live.flatten().copied().collect()
        };
        loop {
            let mut changed = false;
            for pc in order.iter().rev() {
                let mut live = after(*pc, &before);
                match &self.chunk.ops[*pc] {
                    Op::StoreLocal(s) => {
                        live.remove(s);
                    }
                    Op::LoadLocal(s) => {
                        live.insert(*s);
                    }
                    Op::Move(to, from) => {
                        live.remove(to);
                        live.insert(*from);
                    }
                    Op::LoopStep { counter, limit, .. } => {
                        live.extend([*counter, *limit]);
                    }
                    Op::CallMut(_, _, wb) => {
                        for (slot, _) in self.writebacks(*wb) {
                            live.remove(slot);
                        }
                    }
                    _ => {}
                }
                if before.get(pc) != Some(&live) {
                    before.insert(*pc, live);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        let live = ending.into_iter().map(|pc| (pc, after(pc, &before)));
        self.live_after = live.collect();
    }

    /// Release what nothing reads any more, before the arena that it may live in goes away.
    fn drop_dead(&mut self, pc: usize) {
        let Some(live) = self.live_after.get(&pc) else {
            return;
        };
        let dead: Vec<usize> = (0..self.slots.len())
            .filter(|s| self.slots[*s] == Hold::Own && !live.contains(&(*s as u16)))
            .collect();
        for slot in dead {
            self.settle_root(Root::Slot(slot as u16));
            self.line(&format!("super_put(&lo[{slot}], SUPER_NULL);"));
        }
    }

    // --- operands -------------------------------------------------------------------------------

    fn push(&mut self, hold: Hold) {
        self.st.push(Operand::new(hold));
    }

    /// C code that releases operand `k`, if it has to be.
    fn dropped(&self, k: usize) -> String {
        match self.st[k].hold {
            Hold::Own => format!(" super_drop(st[{k}]);"),
            _ => String::new(),
        }
    }

    /// Make operand `k` an owner. When its place gets a new value anyway, the old one moves out.
    fn own(&mut self, k: usize, pc: usize) {
        let Operand { hold, place, .. } = self.st[k].clone();
        if matches!(hold, Hold::Num | Hold::Text) {
            return;
        }
        if let Some(place) = place.filter(|place| !place.steps.is_empty()) {
            let op = &self.chunk.ops[pc];
            let (pops, pushes) = op.stack_effect();
            let depth = self.flow.ops[&pc].stack.saturating_sub(pops) + pushes;
            let scan = self.scan();
            let untouched = match place.root {
                Root::Global(g) => !self.summary.call_touches(op, g),
                Root::Slot(_) => true,
            };
            // The op may itself be the one that stores into the place.
            let from = pc + 1;
            if untouched && !self.writes_back(op, &place) && scan.replaced(&place, from, depth) {
                return self.move_out(k, &place);
            }
        }
        if hold == Hold::Borrowed {
            self.line(&format!("(void)super_clone(st[{k}]);"));
        }
        self.st[k] = Operand::new(Hold::Own);
    }

    fn scan(&self) -> Scan<'_> {
        Scan {
            chunk: self.chunk,
            interner: self.interner,
            summary: self.summary,
            targets: &self.targets,
        }
    }

    /// Operand `k` takes what is at `place`, which gets a new value later.
    fn move_out(&mut self, k: usize, place: &Place) {
        self.st[k].place = None;
        self.settle_root(place.root);
        let at = self.address(place);
        let release = self.dropped(k);
        self.line(&format!(
            "if (super_counted(st[{k}])) {{{release} st[{k}] = super_take({at}); }}"
        ));
        self.st[k] = Operand::new(Hold::Own);
    }

    fn writes_back(&self, op: &Op, place: &Place) -> bool {
        let Op::CallMut(_, _, wb) = op else {
            return false;
        };
        let mut slots = self.writebacks(*wb).iter().map(|(slot, _)| *slot);
        slots.any(|slot| place.root == Root::Slot(slot) || place.uses(slot))
    }

    /// C expression for the address of a place. Every container on the way there gets a single
    /// holder first.
    fn address(&self, place: &Place) -> String {
        let mut at = match place.root {
            Root::Slot(s) => format!("&lo[{s}]"),
            Root::Global(g) => format!("&super_globals[{}]", g.index()),
        };
        for step in &place.steps {
            at = match step {
                Step::Field(f) => {
                    let key = escape_c_string(self.interner.resolve(*f));
                    format!("super_field_place({at}, \"{key}\")")
                }
                Step::Const(c) => {
                    let index = self.constant(*c);
                    format!("super_index_place({at}, {index})")
                }
                Step::Slot(s) => format!("super_index_place({at}, lo[{s}])"),
            };
        }
        at
    }

    fn constant(&self, c: u32) -> String {
        let c = c as usize;
        let value = self.chunk.consts.get(c);
        value.map_or("SUPER_NULL".into(), |v| const_expr(v, Some(c)))
    }

    /// The variable is about to change: operands that borrow from it become owners.
    fn settle_root(&mut self, root: Root) {
        for k in 0..self.st.len() {
            if self.st[k].place.as_ref().is_some_and(|p| p.root == root) {
                self.settle_one(k);
            }
            if let Root::Slot(slot) = root {
                if self.st[k].place.as_ref().is_some_and(|p| p.uses(slot)) {
                    self.settle_one(k);
                }
                if self.st[k].step == Some(Step::Slot(slot)) {
                    self.st[k].step = None;
                }
            }
        }
    }

    fn settle_one(&mut self, k: usize) {
        if self.st[k].hold == Hold::Borrowed {
            self.line(&format!("(void)super_clone(st[{k}]);"));
            self.st[k].hold = Hold::Own;
        }
        self.st[k].place = None;
    }

    /// Control flow meets: every operand owns what it holds.
    fn settle(&mut self) {
        for k in 0..self.st.len() {
            self.settle_one(k);
        }
    }

    /// Control goes on at one of `ways`, where the first `depth` operands are owners. In
    /// `xs[i] = c ? a : b`, a second holder of `xs` would make the store copy all of it.
    fn settle_for(&mut self, ways: &[usize], depth: usize) {
        for k in 0..depth {
            let Operand { hold, place, .. } = self.st[k].clone();
            let place = place.filter(|p| hold == Hold::Borrowed && !p.steps.is_empty());
            let scan = self.scan();
            match place.filter(|p| ways.iter().all(|at| scan.replaced(p, *at, depth))) {
                Some(place) => self.move_out(k, &place),
                None => self.settle_one(k),
            }
        }
    }

    /// Globals that the op may change have no borrowers while it runs.
    fn settle_globals(&mut self, op: &Op) {
        if self.summary.callees(op).is_empty() {
            return;
        }
        for k in 0..self.st.len() {
            if let Some(Place {
                root: Root::Global(_),
                ..
            }) = self.st[k].place
            {
                self.settle_one(k);
            }
        }
    }

    /// `lo[slot] = <value>`, where the value's holder is `hold`.
    fn store(&mut self, slot: u16, value: &str, hold: Hold) {
        let at = slot as usize;
        self.slots[at] = self.slots[at].max(hold);
        if self.slots[at] == Hold::Own {
            self.line(&format!("super_put(&lo[{slot}], {value});"));
        } else {
            self.line(&format!("lo[{slot}] = {value};"));
        }
    }

    // --- control flow ---------------------------------------------------------------------------

    /// `goto` the op at `t`, or leave when it lies past the end of the code.
    fn go(&mut self, t: u32, iters: usize) {
        if self.flow.ops.contains_key(&(t as usize)) {
            self.line(&format!("goto L_{t};"));
        } else {
            self.leave(iters);
        }
    }

    /// Jump to `t` when `cond` holds, which reads the top `n` operands.
    fn branch(&mut self, pc: usize, cond: &str, t: u32, n: usize, iters: usize) {
        let b = self.st.len() - n;
        self.settle_for(&[t as usize, pc + 1], b);
        let drops: String = (b..self.st.len()).map(|k| self.dropped(k)).collect();
        self.st.truncate(b);
        let known = self.flow.ops.contains_key(&(t as usize));
        if drops.is_empty() && known {
            self.line(&format!("if ({cond}) goto L_{t};"));
            return;
        }
        let drain = if self.strict { DRAIN } else { "" };
        self.line(&format!("{{ bool c = {cond};{drops}{drain} if (c) {{"));
        let st = self.st.clone();
        self.go(t, iters);
        self.st = st;
        self.line("} }");
    }

    /// Return the value on top of the operand stack, handing `@` parameters back and releasing
    /// everything else. `iters`: open `for` loops.
    fn leave(&mut self, iters: usize) {
        let mut out = String::from("{ ");
        let mut result = "SUPER_NULL".to_owned();
        if let Some(top) = self.st.len().checked_sub(1) {
            if self.st[top].hold == Hold::Borrowed {
                out.push_str(&format!("(void)super_clone(st[{top}]); "));
            }
            result = format!("st[{top}]");
            for k in 0..top {
                out.push_str(self.dropped(k).trim_start());
                out.push(' ');
            }
        }
        if let Some(fi) = self.func {
            for p in 0..self.chunk.functions[fi].arity as u16 {
                if self.summary.is_owned(fi, p) {
                    let _ = write!(out, "if (nargs > {p}) args[{p}] = super_take(&lo[{p}]); ");
                }
            }
        }
        if self.strict {
            // In the VM's order.
            for k in 0..iters {
                let _ = write!(out, "sup_iter_end(&it[{k}]); ");
            }
            // What top-level code still holds at its end stays, like the globals.
            let last = self.func.map_or("sup_drops_over = true; ", |_| "");
            let _ = write!(
                out,
                "{last}{DROP_LOCALS}{} return {result}; }}",
                DRAIN.trim_start()
            );
            return self.line(&out);
        }
        for k in (0..iters).rev() {
            let _ = write!(out, "sup_iter_end(&it[{k}]); ");
        }
        let _ = write!(out, "{DROP_LOCALS}return {result}; }}");
        self.line(&out);
    }

    // --- ops ------------------------------------------------------------------------------------

    /// Replace the top `n` operands, which were only read, by `expr`.
    fn result(&mut self, n: usize, expr: &str, hold: Hold) {
        let b = self.st.len() - n;
        let drops: String = (b..self.st.len()).map(|k| self.dropped(k)).collect();
        if drops.is_empty() {
            self.line(&format!("st[{b}] = {expr};"));
        } else {
            self.line(&format!("{{ SuperVal r = {expr};{drops} st[{b}] = r; }}"));
        }
        self.st.truncate(b);
        self.push(hold);
    }

    /// Whether the `IterBegin` at `at` goes over a range made just before it, which then never
    /// becomes a value.
    fn loops_over_range(&self, at: usize) -> bool {
        matches!(self.ops.get(at), Some(Op::IterBegin))
            && matches!(self.ops[at - 1], Op::MakeRange)
            && !self.targets.contains(&at)
    }

    /// Replace the top `n` operands, which `expr` takes over, by its value.
    fn taken(&mut self, pc: usize, n: usize, expr: &str) {
        let b = self.st.len() - n;
        self.own_from(b, pc);
        self.line(&format!("st[{b}] = {expr};"));
        self.st.truncate(b);
        self.push(Hold::Own);
    }

    fn own_from(&mut self, b: usize, pc: usize) {
        for k in b..self.st.len() {
            self.own(k, pc);
        }
    }

    /// Whether the operand on top is only thrown away later, so that its copy may take its place.
    fn is_discarded(&self, pc: usize) -> bool {
        let depth = self.flow.ops[&pc].stack;
        for at in pc + 1..pc + 24 {
            let Some(shape) = self.flow.ops.get(&at) else {
                return false;
            };
            if self.targets.contains(&at) || self.ops[at].jump_target().is_some() {
                return false;
            }
            let op = &self.ops[at];
            let (pops, _) = op.stack_effect();
            if shape.stack - pops < depth {
                return matches!(op, Op::Pop);
            }
            let ends = matches!(op, Op::Return | Op::Halt | Op::Panic);
            if ends || (shape.stack == depth && matches!(op, Op::Dup | Op::IsAbsent | Op::IsFn)) {
                return false;
            }
        }
        false
    }

    fn op(&mut self, pc: usize) {
        self.lower(pc);
        let quiet = matches!(
            self.ops[pc],
            Op::LoadConst(_)
                | Op::LoadLocal(_)
                | Op::TakeLocal(_)
                | Op::LoadGlobal(_)
                | Op::Dup
                | Op::Nop
                | Op::AddImm(_)
                | Op::SubImm(_)
                | Op::MakeFn(_)
                | Op::PushIt
                | Op::PushIndex
                | Op::IsAbsent
                | Op::IsFn
                | Op::BeginDrop
                | Op::Jump(_)
                | Op::JumpIfFalse(_)
                | Op::JumpIfTrue(_)
                | Op::JumpIfLt(_)
                | Op::JumpIfGe(_)
                | Op::JumpIfEq(_)
                | Op::JumpIfNe(_)
                | Op::LoopStep { .. }
                | Op::IterNext(_)
                | Op::Return
                | Op::Halt
                | Op::Panic
        );
        if self.strict && !quiet {
            self.line(DRAIN.trim_start());
        }
    }

    fn lower(&mut self, pc: usize) {
        let chunk = self.chunk;
        let op = &self.ops[pc];
        let shape = self.flow.ops[&pc];
        let iters = shape.iters;
        let (pops, _) = op.stack_effect();
        // First operand; the result lands in the same place.
        let b = shape.stack.saturating_sub(pops);
        // `for` state of the innermost loop.
        let it = iters.checked_sub(1);
        let (x, y) = (format!("st[{b}]"), format!("st[{}]", b + 1));
        let ints = |sign: &str, expr: &str| {
            format!(
                "({{ super_check_nums(\"{sign}\", {x}, {y}); \
                 int64_t x = super_as_i({x}), y = super_as_i({y}); super_int({expr}); }})"
            )
        };
        let args = |n: usize| {
            if n == 0 {
                "NULL".to_owned()
            } else {
                format!("&st[{b}]")
            }
        };
        match op {
            Op::LoadConst(c) => {
                let hold = match chunk.consts.get(*c as usize) {
                    Some(
                        Value::Int(_)
                        | Value::Float(_)
                        | Value::Bool(_)
                        | Value::Null
                        | Value::Duration(_),
                    )
                    | None => Hold::Num,
                    Some(Value::Str(_)) => Hold::Text,
                    _ => Hold::Own,
                };
                let value = self.constant(*c);
                self.line(&format!("{x} = {value};"));
                self.push(hold);
                self.st[b].step = Some(Step::Const(*c));
            }
            Op::LoadLocal(r) if self.strict && self.slots[*r as usize] == Hold::Own => {
                self.line(&format!("{x} = super_clone(lo[{r}]);"));
                self.push(Hold::Own);
            }
            Op::LoadGlobal(g) if self.strict => {
                self.line(&format!("{x} = super_clone(super_globals[{}]);", g.index()));
                self.push(Hold::Own);
            }
            Op::Release(r) => {
                if self.slots[*r as usize] == Hold::Own {
                    self.line(&format!("super_put(&lo[{r}], SUPER_NULL);"));
                }
            }
            Op::BeginDrop => {
                self.line(&format!("{x} = super_bool(super_begin_drop(lo[0]));"));
                self.push(Hold::Num);
            }
            Op::PlaceTake(at) => {
                let place = &chunk.places[*at as usize];
                let at = self.at_place(place, place.steps.len(), b);
                self.line(&format!("{x} = super_take({at});"));
                self.push(Hold::Own);
            }
            Op::PlaceSet(at, _) => {
                let place = &chunk.places[*at as usize];
                let top = self.st.len() - 1;
                self.own(top, pc);
                let release: String = (b..top).map(|k| self.dropped(k)).collect();
                self.put_in_place(place, b, &format!("st[{top}]"));
                if !release.is_empty() {
                    self.line(release.trim_start());
                }
                self.st.truncate(b);
            }
            Op::PlaceSetIt(at) => {
                let place = &chunk.places[*at as usize];
                self.own(b, pc);
                let old = self.at_place(place, place.steps.len(), b);
                self.line(&format!("super_put({old}, SUPER_NULL);"));
                let list = it.map_or_else(
                    || "SUPER_NULL".to_owned(),
                    |k| format!("sup_iter_set(&it[{k}], {x})"),
                );
                self.line(&format!("{x} = {list};"));
                self.put_in_place(place, b, &x);
                self.st.truncate(b);
            }
            Op::LoadLocal(r) => {
                self.line(&format!("{x} = lo[{r}];"));
                let hold = self.slots[*r as usize];
                self.push(hold.min(Hold::Borrowed));
                self.st[b].step = Some(Step::Slot(*r));
                if hold == Hold::Own {
                    self.st[b].hold = Hold::Borrowed;
                    self.st[b].place = Some(Place::of(Root::Slot(*r)));
                }
            }
            Op::TakeLocal(r) => {
                let hold = self.slots[*r as usize];
                self.settle_root(Root::Slot(*r));
                if hold == Hold::Own {
                    self.line(&format!("{x} = super_take(&lo[{r}]);"));
                } else {
                    self.line(&format!("{x} = lo[{r}];"));
                }
                self.push(hold);
            }
            // The place that this reads is known to be replaced; see `own`.
            Op::TakeField(r, f) => {
                self.settle_root(Root::Slot(*r));
                let at = self.address(&Place::of(Root::Slot(*r)).then(Step::Field(*f)));
                self.line(&format!("{x} = super_take({at});"));
                self.push(Hold::Own);
            }
            Op::TakeGlobal(g) => {
                self.settle_root(Root::Global(*g));
                let at = self.address(&Place::of(Root::Global(*g)));
                self.line(&format!("{x} = super_take({at});"));
                self.push(Hold::Own);
            }
            Op::TakeGlobalField(g, f) => {
                self.settle_root(Root::Global(*g));
                let at = self.address(&Place::of(Root::Global(*g)).then(Step::Field(*f)));
                self.line(&format!("{x} = super_take({at});"));
                self.push(Hold::Own);
            }
            Op::StoreLocal(r) => {
                let own_value = self.st[b].place == Some(Place::of(Root::Slot(*r)));
                if own_value {
                    // `x = x`
                    self.st.truncate(b);
                    return;
                }
                self.own(b, pc);
                let hold = self.st[b].hold;
                self.st.truncate(b);
                self.settle_root(Root::Slot(*r));
                self.store(*r, &x, hold);
            }
            Op::Move(dst, src) => {
                self.settle_root(Root::Slot(*dst));
                let hold = self.slots[*src as usize];
                let value = match hold {
                    Hold::Own => format!("super_clone(lo[{src}])"),
                    _ => format!("lo[{src}]"),
                };
                self.store(*dst, &value, hold);
            }
            Op::LoadGlobal(g) => {
                self.line(&format!("{x} = super_globals[{}];", g.index()));
                self.push(Hold::Borrowed);
                self.st[b].place = Some(Place::of(Root::Global(*g)));
            }
            Op::StoreGlobal(g) => {
                self.own(b, pc);
                self.st.truncate(b);
                self.settle_root(Root::Global(*g));
                self.line(&format!(
                    "super_put(&super_globals[{}], super_keep({x}, NULL));",
                    g.index()
                ));
            }
            Op::Add => {
                let hold = self.st[b].hold.max(self.st[b + 1].hold);
                if hold == Hold::Num {
                    self.result(2, &format!("super_add({x}, {y})"), Hold::Num);
                } else if self.st[b].hold == Hold::Text && self.st[b + 1].hold != Hold::Own {
                    self.result(2, &format!("super_add({x}, {y})"), Hold::Own);
                } else {
                    // Text and arrays grow in place. The right side is read first.
                    self.own(b + 1, pc);
                    self.own(b, pc);
                    self.taken(pc, 2, &format!("super_append({x}, {y})"));
                }
            }
            Op::Sub => self.result(2, &format!("super_sub({x}, {y})"), Hold::Num),
            Op::Mul => self.result(2, &format!("super_mul({x}, {y})"), Hold::Num),
            Op::Div => self.result(2, &format!("super_div({x}, {y})"), Hold::Num),
            Op::Rem => self.result(2, &format!("super_rem({x}, {y})"), Hold::Num),
            Op::Eq => self.result(2, &format!("super_eq({x}, {y})"), Hold::Num),
            Op::Ne => self.result(2, &format!("super_ne({x}, {y})"), Hold::Num),
            Op::Lt => self.result(2, &format!("super_lt({x}, {y})"), Hold::Num),
            Op::Le => self.result(2, &format!("super_le({x}, {y})"), Hold::Num),
            Op::Gt => self.result(2, &format!("super_gt({x}, {y})"), Hold::Num),
            Op::Ge => self.result(2, &format!("super_ge({x}, {y})"), Hold::Num),
            // Tested in place; only a number can come out as another value.
            Op::Hold(held, absent) => {
                let number = matches!(held, Held::Int | Held::Float | Held::Num(_) | Held::Bool);
                if number && (*absent || self.st[b].hold == Hold::Own) {
                    self.own(b, pc);
                }
                let call = hold_call(&x, *held, *absent, self.interner);
                if !number {
                    self.line(&format!("{x} = {call};"));
                } else if self.st[b].hold == Hold::Own {
                    self.line(&format!(
                        "{{ SuperVal r = {call}; if (r.tag != {x}.tag) super_drop({x}); {x} = r; }}"
                    ));
                    if !absent {
                        self.st[b].hold = Hold::Num;
                    }
                } else {
                    self.result(1, &call, Hold::Num);
                }
            }
            Op::ToFloat => self.line(&format!("{x} = super_to_float({x});")),
            Op::Neg => self.result(1, &format!("super_neg({x})"), Hold::Num),
            Op::Not => self.result(1, &format!("super_bool(!super_truthy({x}))"), Hold::Num),
            Op::AddImm(n) => {
                let hold = match self.st[b].hold {
                    Hold::Num => Hold::Num,
                    _ => Hold::Own,
                };
                let sum = format!("super_add_imm({x}, {})", int_literal(*n));
                self.result(1, &sum, hold);
            }
            Op::SubImm(n) => {
                let n = int_literal(*n);
                self.result(1, &format!("super_sub({x}, super_int({n}))"), Hold::Num);
            }
            Op::MulImm(n) => {
                let n = int_literal(*n);
                self.result(1, &format!("super_mul({x}, super_int({n}))"), Hold::Num);
            }
            Op::And | Op::OrLog => {
                let sign = if matches!(op, Op::And) { "&&" } else { "||" };
                let both = format!("super_bool(super_truthy({x}) {sign} super_truthy({y}))");
                self.result(2, &both, Hold::Num);
            }
            Op::BitAnd => self.result(2, &ints("&", "x & y"), Hold::Num),
            Op::BitOr => self.result(2, &ints("|", "x | y"), Hold::Num),
            Op::BitXor => self.result(2, &ints("^", "x ^ y"), Hold::Num),
            Op::BitNot => {
                self.line(&format!("super_check_nums(\"~\", super_int(0), {x});"));
                self.result(1, &format!("super_int(~super_as_i({x}))"), Hold::Num);
            }
            Op::Shl => {
                let shifted = ints("<<", "(int64_t)((uint64_t)x << (y & 63))");
                self.result(2, &shifted, Hold::Num);
            }
            Op::Shr => self.result(2, &ints(">>", "x >> (y & 63)"), Hold::Num),
            Op::UShr => {
                let shifted = ints(">>>", "(int64_t)((uint64_t)x >> (y & 63))");
                self.result(2, &shifted, Hold::Num);
            }
            Op::Jump(t) => {
                self.settle_for(&[*t as usize], self.st.len());
                self.go(*t, iters);
            }
            Op::JumpIfFalse(t) => self.branch(pc, &format!("!super_truthy({x})"), *t, 1, iters),
            Op::JumpIfTrue(t) => self.branch(pc, &format!("super_truthy({x})"), *t, 1, iters),
            Op::JumpIfLt(t) => self.branch(pc, &format!("super_lt_is({x}, {y})"), *t, 2, iters),
            Op::JumpIfGe(t) => self.branch(pc, &format!("super_ge_is({x}, {y})"), *t, 2, iters),
            Op::JumpIfEq(t) => self.branch(pc, &format!("super_same({x}, {y})"), *t, 2, iters),
            Op::JumpIfNe(t) => self.branch(pc, &format!("!super_same({x}, {y})"), *t, 2, iters),
            Op::LoopStep {
                counter,
                limit,
                body,
            } => {
                self.settle_root(Root::Slot(*counter));
                let next = format!("super_int((int64_t)((uint64_t)super_as_i(lo[{counter}]) + 1))");
                self.store(*counter, &next, Hold::Num);
                let more = format!("lo[{counter}].as.i < super_as_i(lo[{limit}])");
                self.branch(pc, &more, *body, 0, iters);
            }
            Op::MakeRange if self.loops_over_range(pc + 1) => {
                self.line(&format!(
                    "sup_iter_range(&it[{iters}], super_as_i({x}), super_as_i({y}));"
                ));
                self.result(2, "SUPER_NULL", Hold::Num);
            }
            Op::MakeRange => {
                let range = format!("super_range(super_as_i({x}), super_as_i({y}))");
                self.result(2, &range, Hold::Own);
            }
            // `MakeRange` has set the loop up.
            Op::IterBegin if self.loops_over_range(pc) => self.st.truncate(b),
            Op::IterBegin => {
                self.own(b, pc);
                self.line(&format!("sup_iter_begin(&it[{iters}], {x});"));
                self.st.truncate(b);
            }
            Op::IterPop => {
                if let Some(k) = it {
                    self.line(&format!("sup_iter_end(&it[{k}]);"));
                }
            }
            Op::IterNext(done) => {
                self.settle();
                let Some(k) = it else {
                    return self.go(*done, iters);
                };
                self.line(&format!("if (it[{k}].index >= it[{k}].end) {{"));
                // The loop is over on that path only.
                let ends = *done as usize != pc + 1;
                if ends {
                    let drain = if self.strict { DRAIN } else { "" };
                    self.line(&format!("sup_iter_end(&it[{k}]);{drain}"));
                }
                self.go(*done, if ends { k } else { iters });
                self.line("}");
            }
            Op::PushIt => match it {
                Some(k) => {
                    self.line(&format!("{x} = sup_iter_item(&it[{k}]);"));
                    self.push(Hold::Own);
                }
                None => {
                    self.line(&format!("{x} = SUPER_NULL;"));
                    self.push(Hold::Num);
                }
            },
            Op::PushIndex => {
                let index = it.map_or("0".into(), |k| format!("sup_iter_index(&it[{k}])"));
                self.line(&format!("{x} = super_int({index});"));
                self.push(Hold::Num);
            }
            Op::IterSetIt => {
                let Some(k) = it else {
                    return self.result(1, "SUPER_NULL", Hold::Num);
                };
                self.own(b, pc);
                // The variable that gets the updated array lets go of the old one first.
                let places = if self.strict {
                    Vec::new()
                } else {
                    self.stored_next(pc)
                };
                for place in places {
                    self.settle_root(place.root);
                    let at = self.address(&place);
                    self.line(&format!("super_put({at}, SUPER_NULL);"));
                }
                self.taken(pc, 1, &format!("sup_iter_set(&it[{k}], {x})"));
            }
            Op::Call(f, n) | Op::CallMut(f, n, _) => {
                if let Some((host, n)) = self.summary.host_op(op) {
                    return self.host_call(pc, self.interner.resolve(host), n as usize);
                }
                let (f, n) = (*f as usize, *n as usize);
                self.own_from(b, pc);
                self.settle_globals(op);
                self.drop_dead(pc);
                let name = function_c_name(chunk, self.interner, f);
                let call = format!("{name}({}, {n})", args(n));
                let back = match op {
                    Op::CallMut(_, _, wb) => self.writebacks(*wb),
                    _ => &[],
                };
                for (slot, _) in back {
                    self.settle_root(Root::Slot(*slot));
                }
                let mut after = Vec::new();
                let mut kept = HashSet::new();
                for (slot, param) in back {
                    let at = b + *param as usize;
                    let value = if kept.insert(*param) {
                        format!("st[{at}]")
                    } else {
                        format!("super_clone(st[{at}])")
                    };
                    self.slots[*slot as usize] = Hold::Own;
                    after.push(format!("super_put(&lo[{slot}], {value});"));
                }
                let arity = chunk.functions[f].arity as usize;
                for p in 0..n {
                    let returned = p < arity && self.summary.is_owned(f, p as u16);
                    if (returned || p >= arity) && !kept.contains(&(p as u16)) {
                        after.push(format!("super_drop(st[{}]);", b + p));
                    }
                }
                if after.is_empty() {
                    self.line(&format!("{x} = {call};"));
                } else {
                    let after = after.join(" ");
                    self.line(&format!("{{ SuperVal r = {call}; {after} {x} = r; }}"));
                }
                self.st.truncate(b);
                self.push(Hold::Own);
            }
            Op::MakeFn(f) => {
                self.line(&format!("{x} = super_fn({f}, 0, NULL);"));
                self.push(Hold::Own);
            }
            Op::MakeClosure(f, n) => {
                let n = *n as usize;
                self.taken(pc, n, &format!("super_fn({f}, {n}, {})", args(n)));
            }
            // The function value goes away before the call, as on the VM.
            Op::CallValue(n) if self.strict => {
                self.own_from(b, pc);
                self.line(&format!("{x} = super_call_taken({x}, &{x} + 1, {n});"));
                self.st.truncate(b);
                self.push(Hold::Own);
            }
            Op::CallValue(n) => {
                self.own_from(b + 1, pc);
                self.settle_globals(op);
                self.drop_dead(pc);
                let release = self.dropped(b);
                self.line(&format!(
                    "{{ SuperVal r = super_call_value({x}, &{x} + 1, {n});{release} {x} = r; }}"
                ));
                self.st.truncate(b);
                self.push(Hold::Own);
            }
            Op::Return => match (self.func, flow::next_test(chunk, pc)) {
                (None, Some(next)) => {
                    let mut drops: String = (0..self.st.len()).map(|k| self.dropped(k)).collect();
                    for k in (0..iters).rev() {
                        let _ = write!(drops, " sup_iter_end(&it[{k}]);");
                    }
                    if self.strict {
                        drops.push_str(DRAIN);
                    }
                    if !drops.is_empty() {
                        self.line(drops.trim_start());
                    }
                    self.st.clear();
                    self.go(next as u32, 0);
                }
                _ => self.leave(iters),
            },
            Op::Halt => self.leave(iters),
            Op::Pop => {
                let drop = self.dropped(b);
                if !drop.is_empty() {
                    self.line(drop.trim_start());
                }
                self.st.truncate(b);
            }
            Op::Nop | Op::ParEachBegin(_) | Op::ScopeEnter | Op::ScopeExit | Op::Await => {}
            Op::Dup => {
                let top = shape.stack - 1;
                self.line(&format!("st[{}] = st[{top}];", top + 1));
                let mut copy = self.st[top].clone();
                if copy.hold == Hold::Own {
                    if !self.strict && self.is_discarded(pc) {
                        self.st[top] = Operand::new(Hold::Num);
                    } else {
                        self.line(&format!("(void)super_clone(st[{top}]);"));
                        copy.place = None;
                    }
                }
                self.st.push(copy);
            }
            Op::Print => {
                self.line(&format!("super_print({x});"));
                self.result(1, "SUPER_NULL", Hold::Num);
            }
            Op::IsAbsent => {
                let top = shape.stack - 1;
                self.line(&format!(
                    "st[{}] = super_bool(super_is_absent(st[{top}]));",
                    top + 1
                ));
                self.push(Hold::Num);
            }
            Op::IsFn => {
                let top = shape.stack - 1;
                self.line(&format!(
                    "st[{}] = super_bool(st[{top}].tag == SUPER_TAG_FN);",
                    top + 1
                ));
                self.push(Hold::Num);
            }
            Op::OrElse => {
                let release = self.dropped(b);
                self.line(&format!(
                    "if (super_is_absent({x})) {{{release} {x} = SUPER_NULL; }}"
                ));
            }
            Op::AssertEq => {
                self.line(&format!("super_assert_eq({x}, {y});"));
                self.result(2, "super_bool(1)", Hold::Num);
            }
            Op::CallHost(sym, n) => self.host_call(pc, self.interner.resolve(*sym), *n as usize),
            Op::MakeArray(n) => {
                let n = *n as usize;
                self.taken(pc, n, &format!("super_arr_lit({}, {n})", args(n)));
            }
            Op::IndexGet | Op::LoadSliceUnchecked => {
                let place = self.st[b].place.clone().zip(self.st[b + 1].step);
                self.result(2, &format!("super_index_get({x}, {y})"), Hold::Own);
                self.st[b].place = place.map(|(base, step)| base.then(step));
            }
            Op::IndexSet | Op::StoreSliceUnchecked => {
                self.own(b + 2, pc);
                self.own(b, pc);
                let value = format!("super_index_set({x}, {y}, st[{}])", b + 2);
                let release = self.dropped(b + 1);
                self.st.truncate(b);
                match release.is_empty() {
                    true => self.line(&format!("{x} = {value};")),
                    false => self.line(&format!("{{ SuperVal r = {value};{release} {x} = r; }}")),
                }
                self.push(Hold::Own);
            }
            Op::MakeMap(n) => {
                let obj = self.birth(pc, *n, 1, "NULL");
                self.make(pc, "super_obj_lit", &obj, *n as usize);
            }
            Op::MakeStruct(name, n) => {
                let label = name.map_or("NULL".into(), |name| {
                    format!("\"{}\"", escape_c_string(self.interner.resolve(name)))
                });
                let obj = self.birth(pc, *n, 0, &label);
                self.make(pc, "super_obj_lit", &obj, *n as usize);
                self.tie(*name, None, &x);
            }
            Op::MakeSum {
                name,
                variant,
                tag,
                n_fields: n,
            } => {
                let label = format!("\"{}\"", escape_c_string(self.interner.resolve(*name)));
                let variant = escape_c_string(self.interner.resolve(*variant));
                if *n == 0 && self.kind_of(*name, Some(*tag)).is_none() {
                    // They are all the same, and a write goes to a copy: one that is never
                    // released does for all.
                    return self.taken(pc, 0, &empty_case(*tag, &label, &variant));
                }
                let obj = self.birth(pc, *n, 2, &label);
                let head = format!("{obj}, {tag}, \"{variant}\"");
                self.make(pc, "super_sum_lit", &head, *n as usize);
                self.tie(Some(*name), Some(*tag), &x);
            }
            Op::IsVariant(tag) => {
                let is = format!("super_bool(super_is_variant({x}, {tag}))");
                self.result(1, &is, Hold::Num);
            }
            Op::SumTag => self.result(1, &format!("super_int(super_sum_tag({x}))"), Hold::Num),
            Op::GetField(f) => {
                let key = escape_c_string(self.interner.resolve(*f));
                let get = format!("super_obj_get({x}, \"{key}\")");
                let part = self.st[b].place.as_ref().map(|p| p.then(Step::Field(*f)));
                let hold = self.st[b].hold;
                match hold {
                    Hold::Own => self.result(1, &format!("super_clone({get})"), Hold::Own),
                    _ => self.line(&format!("{x} = {get};")),
                }
                self.st[b] = Operand {
                    place: part,
                    ..Operand::new(hold)
                };
            }
            Op::SetField(f) => {
                let key = literal(self.interner.resolve(*f));
                self.own(b + 1, pc);
                self.taken(pc, 2, &format!("super_obj_with({x}, {key}, {y})"));
            }
            Op::Fail => self.result(1, &format!("super_err(super_text({x}))"), Hold::Own),
            Op::Panic => self.line(&format!("sup_panic(super_text({x}));")),
            // Tasks without effects run where they are spawned.
            Op::Spawn(f) => {
                let name = function_c_name(chunk, self.interner, *f as usize);
                self.settle_globals(op);
                self.line(&format!("{x} = {name}(NULL, 0);"));
                self.push(Hold::Own);
            }
            Op::MakeDuration(unit) => {
                let made = duration(*unit, &format!("super_as_f({x})"));
                self.result(1, &made, Hold::Num);
            }
            other => {
                let name = format!("{other:?}");
                let name = name.split(['(', ' ', '{']).next().unwrap_or("?");
                self.line(&format!("super_unsupported(\"{name}\");"));
                let after = shape.stack.saturating_sub(pops) + other.stack_effect().1;
                self.st = vec![Operand::new(Hold::Num); after];
            }
        }
    }

    /// Variables and places that get the array that `for` just updated, and are not read before.
    fn stored_next(&self, pc: usize) -> Vec<Place> {
        let scan = Scan {
            chunk: self.chunk,
            interner: self.interner,
            summary: self.summary,
            targets: &self.targets,
        };
        let depth = self.flow.ops[&pc].stack;
        let (roots, place) = scan.stores(pc + 1, depth);
        let place = place.filter(|place| scan.replaced(place, pc + 1, depth));
        let owns = |root: &Root| match root {
            Root::Slot(s) => self.slots[*s as usize] == Hold::Own,
            Root::Global(_) => true,
        };
        let roots = roots.into_iter().filter(owns).map(Place::of);
        roots.chain(place).collect()
    }

    /// An object from `n` keys and values.
    fn make(&mut self, pc: usize, how: &str, head: &str, n: usize) {
        let b = self.st.len() - 2 * n;
        let pairs = match n {
            0 => "NULL".to_owned(),
            _ => format!("&st[{b}]"),
        };
        self.taken(pc, 2 * n, &format!("{how}({head}, {pairs}, {n})"));
    }

    /// The new object at `at` has to be dropped, or holds what has to be.
    fn tie(&mut self, name: Option<SymId>, tag: Option<u32>, at: &str) {
        if let Some(kind) = name.and_then(|name| self.kind_of(name, tag)) {
            self.line(&format!("super_tie({at}, &sup_kinds[{kind}]);"));
        }
    }

    /// The place in `sup_kinds` of a type whose values have to be dropped.
    fn kind_of(&self, name: SymId, tag: Option<u32>) -> Option<usize> {
        let kind = self.chunk.drops.kind(name, tag)?;
        let mut kinds = self.chunk.drops.kinds.iter();
        kinds.position(|k| Arc::ptr_eq(k, kind))
    }

    /// C expression for the address of the value that the first `n` steps of `place` lead to.
    /// Indexes from the operand stack start at `st[b]`. Containers on the way get a single holder.
    fn at_place(&self, place: &places::Place, n: usize, b: usize) -> String {
        let mut at = match place.root {
            places::Root::Local(slot) => format!("&lo[{slot}]"),
            places::Root::Global(g) => format!("&super_globals[{}]", g.index()),
        };
        for i in 0..n {
            at = match self.key(place, i, b) {
                Ok(name) => format!("super_field_place({at}, \"{name}\")"),
                Err(index) => format!("super_index_place({at}, {index})"),
            };
        }
        at
    }

    /// The name of the field that step `i` leads to, or else the value to index with.
    fn key(&self, place: &places::Place, i: usize, b: usize) -> Result<String, String> {
        let on_stack = |step: &&places::Step| matches!(step, places::Step::Stack);
        match &place.steps[i] {
            places::Step::Field(f) => Ok(escape_c_string(self.interner.resolve(*f))),
            places::Step::Local(slot) => Err(format!("lo[{slot}]")),
            places::Step::Const(c) => Err(self.constant(*c)),
            places::Step::Stack => {
                let before = place.steps[..i].iter().filter(on_stack).count();
                Err(format!("st[{}]", b + before))
            }
        }
    }

    /// Store `value`, taking it over.
    fn put_in_place(&mut self, place: &places::Place, b: usize, value: &str) {
        let Some(last) = place.steps.len().checked_sub(1) else {
            let at = self.at_place(place, 0, b);
            return self.line(&format!("super_put({at}, {value});"));
        };
        let at = self.at_place(place, last, b);
        let set = match self.key(place, last, b) {
            Ok(name) => format!(
                "super_obj_with(super_take(at), {}, {value})",
                literal_of(&name)
            ),
            Err(index) => format!("super_index_set(super_take(at), {index}, {value})"),
        };
        self.line(&format!("{{ SuperVal *at = {at}; *at = {set}; }}"));
    }

    /// Allocation in the region that escape analysis chose.
    fn birth(&self, pc: usize, n: impl Into<u32>, kind: u8, label: &str) -> String {
        birth(self.chunk, pc, n.into(), kind, label)
    }

    fn host_call(&mut self, pc: usize, raw: &str, n: usize) {
        let b = self.st.len() - n;
        let (x, y) = (format!("st[{b}]"), format!("st[{}]", b + 1));
        let bare = crate::traits::bare_name(raw);
        let math = match (bare, n) {
            ("sys_sqrt", 1) => "sqrt",
            ("sys_floor", 1) => "floor",
            ("sys_ceil", 1) => "ceil",
            ("sys_abs", 1) => "fabs",
            ("sys_sin", 1) => "sin",
            ("sys_cos", 1) => "cos",
            ("sys_tan", 1) => "tan",
            ("sys_exp", 1) => "exp",
            ("sys_ln", 1) => "log",
            _ => "",
        };
        if !math.is_empty() {
            let value = format!("super_float({math}(super_as_f({x})))");
            return self.result(1, &value, Hold::Num);
        }
        // Frequent calls skip the dispatch by name.
        match (bare, n) {
            ("sys_to_int", 1) => {
                let value = format!("super_int(super_as_i({x}))");
                self.result(1, &value, Hold::Num);
            }
            ("sys_to_float", 1) => {
                self.result(1, &format!("super_float(super_as_f({x}))"), Hold::Num);
            }
            ("sys_arr_len" | "__len" | "len", 1) => {
                self.result(1, &format!("super_int(super_len({x}))"), Hold::Num);
            }
            ("sys_str_len", 1) => {
                self.result(1, &format!("super_int(super_str_len({x}))"), Hold::Num);
            }
            ("sys_arr_push", 2) => {
                self.own(b + 1, pc);
                self.taken(pc, 2, &format!("super_push({x}, {y})"));
            }
            ("sys_arr_set", 3) => {
                self.own(b + 2, pc);
                self.own(b, pc);
                let value = format!("super_arr_put({x}, {y}, st[{}])", b + 2);
                let release = self.dropped(b + 1);
                self.line(&format!("{{ SuperVal r = {value};{release} {x} = r; }}"));
                self.st.truncate(b);
                self.push(Hold::Own);
            }
            ("__is_a", 2) => self.result(2, &format!("super_is_a({x}, {y})"), Hold::Num),
            ("__is_err", 1) => {
                let is = format!("super_bool({x}.tag == SUPER_TAG_ERR)");
                self.result(1, &is, Hold::Num);
            }
            _ => {
                // The call may move values out of `st`, so everything there is owned.
                for k in (b..b + n).rev() {
                    self.own(k, pc);
                }
                self.drop_dead(pc);
                let args = match n {
                    0 => "NULL".to_owned(),
                    _ => format!("&st[{b}]"),
                };
                let value = super::host_call(raw, &args, n);
                self.result(n, &value, Hold::Own);
            }
        }
    }
}

/// The object for what the op at `pc` makes, in the region that escape analysis chose.
/// `n` of a unit of time.
pub(super) fn duration(unit: u8, n: &str) -> String {
    let scale = ["1000000.0", "1000.0", "1000000000.0"]
        .get(usize::from(unit))
        .unwrap_or(&"1.0");
    format!("super_duration(super_f_to_i({n} * {scale}))")
}

pub(super) fn birth(chunk: &Chunk, pc: usize, n: u32, kind: u8, label: &str) -> String {
    let births = &chunk.escape_birth;
    match births.iter().find(|(at, _)| *at as usize == pc) {
        Some((_, 1)) => {
            format!("super_obj_alloc_region({n}, {kind}, {label}, (uint8_t)SUP_REG_REQ)")
        }
        Some((_, 2)) => format!("super_obj_alloc_durable({n}, {kind}, {label})"),
        _ => format!("super_obj_alloc({n}, {kind}, {label})"),
    }
}

/// A case without fields.
pub(super) fn empty_case(tag: u32, label: &str, variant: &str) -> String {
    let of =
        format!(".is_map = SUPER_IS_SUM, .tag = {tag}, .name = {label}, .variant = \"{variant}\"");
    format!("({{ static SuperObj one = {{ {of} }}; super_obj_val(&one); }})")
}

/// `super_call_value`: the one place that maps a function value to its C function. `bodies` are the
/// functions that have general code.
pub(super) fn emit_call_value(
    out: &mut String,
    chunk: &Chunk,
    interner: &Interner,
    analysis: &Analysis,
    bodies: &[usize],
) {
    let targets: BTreeSet<usize> = chunk
        .ops
        .iter()
        .filter_map(|op| match op {
            Op::MakeFn(f) | Op::MakeClosure(f, _) => Some(*f as usize),
            _ => None,
        })
        .filter(|f| bodies.contains(f))
        .collect();
    let drops = !chunk.drops.kinds.is_empty();
    let name = if drops {
        "super_call_taken"
    } else {
        "super_call_value"
    };
    let _ = write!(
        out,
        "static SuperVal {name}(SuperVal f, SuperVal *args, int nargs) {{",
    );
    out.push_str(
        "
  SuperVal all[256 + 256], r;
  if (f.tag != SUPER_TAG_FN) sup_panicf(\"\", \"CallValue on non-callable: %s\", super_show_alloc(f, 1));
  const SuperFn *fn = f.as.fn;
  int n = (int)fn->n + nargs;
  if (fn->n > 0) {
    for (uint32_t i = 0; i < fn->n; ++i) all[i] = super_clone(fn->env[i]);
    for (int i = 0; i < nargs; ++i) all[fn->n + (uint32_t)i] = args[i];
    args = all;
  }
  (void)all;
",
    );
    let index = if drops {
        out.push_str("  uint32_t index = fn->index;\n  super_drop(f);\n");
        "index"
    } else {
        "fn->index"
    };
    out.push_str(
        "  /* Extra arguments, and `@` parameters that nobody asked to have back. */
#define LEFT(i) if ((i) < n) super_drop(args[i])
",
    );
    let _ = writeln!(out, "  switch ({index}) {{");
    for f in targets {
        let name = function_c_name(chunk, interner, f);
        let arity = chunk.functions[f].arity;
        let owned = (0..arity as u16).filter(|p| analysis.summary.is_owned(f, *p));
        let left: String = owned.map(|p| format!(" LEFT({p});")).collect();
        writeln!(
            out,
            "    case {f}: if (n != {arity}) sup_arguments({arity} - (n - nargs), nargs); r = {name}(args, n);{left} n -= {arity}; args += {arity}; break;"
        )
        .unwrap();
    }
    out.push_str(
        "    default: sup_panic(\"bad function value\");
  }
#undef LEFT
  for (int i = 0; i < n; ++i) super_drop(args[i]);
  return r;
}
",
    );
    if drops {
        out.push_str(
            "static SuperVal super_call_value(SuperVal f, SuperVal *args, int nargs) {
  return super_call_taken(super_clone(f), args, nargs);
}
",
        );
    }
}

/// `sup_kinds`: what happens when a value of each such type goes away.
pub(super) fn emit_kinds(out: &mut String, chunk: &Chunk, interner: &Interner) {
    let kinds = &chunk.drops.kinds;
    if kinds.is_empty() {
        return;
    }
    let _ = writeln!(out, "static const SupKind sup_kinds[{}] = {{", kinds.len());
    for kind in kinds {
        let method = kind.function.map_or("nullptr".to_owned(), |f| {
            function_c_name(chunk, interner, usize::from(f))
        });
        let n = kind.fields.len();
        let fields: String = (kind.fields.iter())
            .map(|name| format!("\"{}\", ", escape_c_string(name)))
            .collect();
        let fields = match n {
            0 => "nullptr".to_owned(),
            _ => format!("(const char *const[]){{ {fields}}}"),
        };
        let _ = writeln!(out, "  {{ {method}, {n}, {fields} }},");
    }
    out.push_str("};\n");
}

/// C call for `Op::Hold` on the value `v`.
pub(super) fn hold_call(v: &str, held: Held, absent: bool, interner: &Interner) -> String {
    if let Held::Num(num) = held {
        return format!("super_hold_num({v}, '{}', {absent})", num.sign());
    }
    let tag = match held {
        Held::Int => "INT",
        Held::Float => "FLOAT",
        Held::Bool => "BOOL",
        Held::Str => "STR",
        Held::Num(_) => unreachable!("handled above"),
        Held::Named(_) => "OBJ",
    };
    let name = match held {
        Held::Named(name) => format!("\"{}\"", escape_c_string(interner.resolve(name))),
        _ => "nullptr".into(),
    };
    let want = escape_c_string(&crate::vm::held_name(held, interner));
    format!("super_hold({v}, SUPER_TAG_{tag}, {name}, \"{want}\", {absent})")
}
