//! Bytecode & AST optimization pipeline for Super.
//!
//! Runs between semantic analysis and emission (and again as a peephole pass on
//! the finished [`Chunk`]). Designed for near-zero allocation on the hot path:
//! AST rewrites reuse existing nodes; peephole mutates the op vector in place.
//!
//! Passes:
//! 1. Constant folding & dead-branch pruning
//! 2. Bounds-check elimination hints for `xs[index]` in `for xs`
//! 3. Peephole fusion (AddImm, JumpIf*, Move elision, jump-to-jump)

use crate::bytecode::{Chunk, Op, OptNoteKind};
use crate::escape_region::{
    AllocSiteFacts, EscapeClass, EscapeSummary, SiteClass, classify_module, classify_module_summary,
};
use crate::value::Value;
use std::collections::{HashMap, HashSet};
use super_core::{Interner, Span, SymId};
use super_frontend::ast::*;
use super_frontend::sema::{TypeKind, TypedModule};
use super_frontend::walk::{Rewrite, walk_block, walk_expr, walk_function, walk_item};

/// Optimizer metadata consumed by the compiler and `super disasm`.
#[derive(Clone, Debug, Default)]
pub struct OptMeta {
    /// Spans of `Index` exprs proven safe for unchecked load/store.
    pub unchecked_index: HashSet<u64>,
    /// Request-scoped allocation sites classified for AOT codegen.
    /// Order matches [`collect_request_alloc_sites`] / MakeStruct|MakeMap birth order
    /// inside request-enter functions (see MEMORY_MODEL.md).
    pub escape_classes: Vec<SiteClass>,
    /// Stay / Promote / Conservative counts and Conservative reasons.
    pub escape_summary: EscapeSummary,
    /// Fold / prune counters for metrics.
    pub stats: OptStats,
}

#[derive(Clone, Debug, Default)]
pub struct OptStats {
    pub folds: u32,
    pub dead_branches: u32,
    pub bce_elided: u32,
    pub peephole_fused: u32,
    pub moves_elided: u32,
    pub jump_chains: u32,
    /// Request-region escape sites classified Conservative (see escape_region).
    pub escape_conservative: u32,
    pub escape_sites: u32,
    pub escape_stay: u32,
    pub escape_promote: u32,
}

/// Optimize a typed module in place, returning metadata for lowering / disasm.
///
/// AST passes are intentionally conservative: constant folding of pure literals
/// and dead `if true/false` only, plus the spans of index operations that need no check.
pub fn optimize_module(
    module: &mut Module,
    typed: &TypedModule,
    interner: &mut Interner,
) -> OptMeta {
    for item in &mut module.items {
        walk_item(&mut WithoutClaims, item);
    }
    optimize_laws(module, typed, interner)
}

/// What loops say about their rounds is for `super verify` only.
struct WithoutClaims;

impl Rewrite for WithoutClaims {
    fn block(&mut self, block: &mut Block) {
        block
            .stmts
            .retain(|stmt| !matches!(stmt, Stmt::Claim { .. }));
        walk_block(self, block);
    }
}

/// [`optimize_module`], where `#invariant` and `#decreases` stay in the loops.
pub(crate) fn optimize_laws(
    module: &mut Module,
    typed: &TypedModule,
    interner: &mut Interner,
) -> OptMeta {
    let mut meta = OptMeta::default();
    let globals = Globals {
        names: module
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Binding(b) => Some(b.name),
                Item::State(s) => Some(s.name),
                _ => None,
            })
            .collect(),
        index: interner.intern("index"),
    };
    // Collect BCE hints from `for` loops; fold only `#` comptime bindings.
    for item in &mut module.items {
        match item {
            Item::Test(t) => mark_bce_walk_block(&t.body, &globals, &mut meta),
            Item::Function(f) => match &mut f.body {
                FnBody::Block(b) => {
                    mark_bce_walk_block(b, &globals, &mut meta);
                    fold_block_only(b, &globals, interner, &mut meta);
                }
                FnBody::Expr(e) => {
                    let taken = std::mem::replace(e, Expr::None(Span::default()));
                    *e = fold_expr(taken, interner, &mut meta);
                }
            },
            Item::Struct(s) => {
                for m in &mut s.methods {
                    match &mut m.body {
                        FnBody::Block(b) => {
                            mark_bce_walk_block(b, &globals, &mut meta);
                            fold_block_only(b, &globals, interner, &mut meta);
                        }
                        FnBody::Expr(e) => {
                            let taken = std::mem::replace(e, Expr::None(Span::default()));
                            *e = fold_expr(taken, interner, &mut meta);
                        }
                    }
                }
            }
            Item::Sum(s) => {
                for m in &mut s.methods {
                    match &mut m.body {
                        FnBody::Block(b) => {
                            mark_bce_walk_block(b, &globals, &mut meta);
                            fold_block_only(b, &globals, interner, &mut meta);
                        }
                        FnBody::Expr(e) => {
                            let taken = std::mem::replace(e, Expr::None(Span::default()));
                            *e = fold_expr(taken, interner, &mut meta);
                        }
                    }
                }
            }
            Item::Binding(b) if b.comptime => {
                b.value = fold_expr(b.value.clone(), interner, &mut meta);
            }
            _ => {}
        }
    }
    if !meta.unchecked_index.is_empty() {
        let mut reads = Reads::default();
        for item in &mut module.items {
            reads.item(item);
        }
        meta.unchecked_index
            .retain(|key| reads.0.get(key) == Some(&1));
        meta.stats.bce_elided = meta.unchecked_index.len() as u32;
    }
    // Request-scoped escape analysis (MEMORY_MODEL): dataflow Stay/Promote/
    // Conservative over object/record births inside request-enter functions.
    let verbose = std::env::var_os("SUPER_ESCAPE_VERBOSE").is_some();
    let sites = collect_request_alloc_sites(module, interner);
    let (classes, summary) = classify_module_summary(&sites);
    if verbose || std::env::var_os("SUPER_ESCAPE_SUMMARY").is_some() {
        let _ = classify_module(&sites, true);
    }
    meta.stats.escape_sites = summary.total();
    meta.stats.escape_conservative = summary.conservative;
    meta.stats.escape_stay = summary.stay;
    meta.stats.escape_promote = summary.promote;
    meta.escape_classes = classes;
    meta.escape_summary = summary;
    let _ = typed;
    meta
}

/// Map an escape class to the AOT birth-region tag used by `super_obj_alloc_region`.
///
/// Stay → request arena. Promote and Conservative → durable heap at birth
/// (no conservative arena allocation; boundary promote still deep-copies Stay
/// graphs that later escape via Conn/App revive).
pub fn escape_birth_region(class: EscapeClass) -> u8 {
    match class {
        EscapeClass::Stay => 1,         // SUP_REG_REQ
        EscapeClass::Promote => 2,      // SUP_REG_DURABLE
        EscapeClass::Conservative => 2, // durable — never conservative arena
    }
}

/// HTTP route registration verbs (`App.get` / `#routes` expansion). Handler
/// lambdas run inside `Server.serve`'s `socket_req_enter` / leave bracket.
fn is_route_verb(name: &str) -> bool {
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

/// Collect alloc-site facts for struct/record literals via intraprocedural dataflow.
///
/// Every site gets Stay / Promote / Conservative from stores into durable roots,
/// returns, closures, globals/channels, and COW Conn/App updates — not from a
/// blanket `has_boundary_promote = in_req` heuristic.
///
/// Request scope covers: (1) functions that mention `socket_req_enter` /
/// promote / revive, and (2) route handler lambdas registered via `get`/`post`/…
/// (they execute under `Server.serve`'s enter/leave bracket).
fn module_top_level_functions<'a>(
    module: &'a Module,
    interner: &Interner,
) -> HashMap<String, &'a Function> {
    let mut fns = HashMap::new();
    for item in &module.items {
        if let Item::Function(f) = item {
            fns.insert(interner.resolve(f.name).to_string(), f);
        }
    }
    fns
}

pub(crate) fn request_reachable_fn_names(module: &Module, interner: &Interner) -> HashSet<String> {
    let module_fns = module_top_level_functions(module, interner);
    request_reachable_module_fns(module, interner, &module_fns)
}

fn request_reachable_module_fns(
    module: &Module,
    interner: &Interner,
    module_fns: &HashMap<String, &Function>,
) -> HashSet<String> {
    let mut reachable = HashSet::new();
    let mut queue = Vec::new();
    let mut seed_route_lambdas = |body: &FnBody| {
        let mut lambdas = Vec::new();
        match body {
            FnBody::Block(b) => gather_route_handler_lambdas_block(b, interner, &mut lambdas),
            FnBody::Expr(e) => gather_route_handler_lambdas_expr(e, interner, &mut lambdas),
        }
        for lb in lambdas {
            let block = match lb {
                FnBody::Block(b) => b,
                FnBody::Expr(e) => {
                    let span = e.span();
                    queue.push(Block {
                        stmts: vec![Stmt::Expr(e.clone())],
                        span,
                    });
                    continue;
                }
            };
            queue.push(block.clone());
        }
    };
    for item in &module.items {
        match item {
            Item::Function(f) => seed_route_lambdas(&f.body),
            Item::Struct(s) => {
                for m in &s.methods {
                    seed_route_lambdas(&m.body);
                }
            }
            _ => {}
        }
    }
    while let Some(block) = queue.pop() {
        let mut names = Vec::new();
        collect_module_ident_callees(&block, interner, &mut names);
        for name in names {
            if !reachable.insert(name.clone()) {
                continue;
            }
            if let Some(f) = module_fns.get(&name) {
                queue.push(fn_body_as_block(&f.body));
            }
        }
    }
    reachable
}

fn collect_request_alloc_sites(module: &Module, interner: &Interner) -> Vec<AllocSiteFacts> {
    let module_fns = module_top_level_functions(module, interner);
    let req_reachable = request_reachable_module_fns(module, interner, &module_fns);
    let mut sites = Vec::new();
    let mut next_id = 1u32;
    for item in &module.items {
        match item {
            Item::Function(f) => {
                let name = interner.resolve(f.name);
                let force_req = req_reachable.contains(name);
                if let FnBody::Block(b) = &f.body {
                    analyze_fn_alloc_sites(
                        b,
                        interner,
                        &module_fns,
                        &mut sites,
                        &mut next_id,
                        force_req,
                    );
                } else if let FnBody::Expr(e) = &f.body {
                    // Expression-bodied builders (`+build() => #routes { … }`).
                    analyze_route_handler_lambdas_in_expr(
                        e,
                        interner,
                        &module_fns,
                        &mut sites,
                        &mut next_id,
                    );
                }
            }
            Item::Struct(s) => {
                for m in &s.methods {
                    if let FnBody::Block(b) = &m.body {
                        analyze_fn_alloc_sites(
                            b,
                            interner,
                            &module_fns,
                            &mut sites,
                            &mut next_id,
                            false,
                        );
                    } else if let FnBody::Expr(e) = &m.body {
                        analyze_route_handler_lambdas_in_expr(
                            e,
                            interner,
                            &module_fns,
                            &mut sites,
                            &mut next_id,
                        );
                    }
                }
            }
            Item::Sum(s) => {
                for m in &s.methods {
                    if let FnBody::Block(b) = &m.body {
                        analyze_fn_alloc_sites(
                            b,
                            interner,
                            &module_fns,
                            &mut sites,
                            &mut next_id,
                            false,
                        );
                    }
                }
            }
            _ => {}
        }
    }
    sites
}

/// Durable root identifiers recognized for store-escape edges (App/Conn COW).
fn is_durable_root_name(name: &str) -> bool {
    matches!(
        name,
        "app" | "App" | "conn" | "Conn" | "router" | "Router" | "server" | "Server" | "self"
    )
}

fn is_global_or_state_name(name: &str) -> bool {
    matches!(name, "state" | "global" | "STATIC" | "G") || name.starts_with("g_")
}

/// Callees proven not to store the argument into durable state.
fn is_known_safe_callee(name: &str) -> bool {
    matches!(
        name,
        "ok" | "created"
            | "bad_request"
            | "not_found"
            | "print"
            | "assert_eq"
            | "assert"
            | "len"
            | "socket_req_enter"
            | "socket_req_leave"
            | "socket_req_promote"
            | "socket_req_keep_str"
            | "socket_conn_enter"
            | "socket_conn_leave"
            | "socket_conn_stats"
            | "conn_req_revive"
            | "ensure"
            | "fail"
            | "panic"
            | "str"
            | "int"
            | "float"
            | "bool"
    )
}

fn analyze_fn_alloc_sites(
    block: &Block,
    interner: &Interner,
    module_fns: &HashMap<String, &Function>,
    sites: &mut Vec<AllocSiteFacts>,
    next_id: &mut u32,
    force_in_req: bool,
) {
    let in_req = force_in_req || block_mentions_req_enter(block, interner);
    if in_req {
        let has_boundary = block_mentions_boundary_promote(block, interner);
        // site_id → index in `sites` (this function's slice starts at `base`).
        let base = sites.len();
        let mut local_to_site: HashMap<SymId, u32> = HashMap::new();

        // Body births first (compiler emits the function body before flushing
        // pending lambdas). Skip route-handler lambdas — analyzed next.
        collect_births(
            block,
            true,
            interner,
            sites,
            next_id,
            &mut local_to_site,
            true,
        );
        propagate_escapes(
            block,
            interner,
            has_boundary,
            &local_to_site,
            &mut sites[base..],
            module_fns,
        );
    }

    // Route-handler lambdas always run under Server.serve's enter/leave, even
    // when the builder that registers them does not mention req_enter.
    // Reverse source order matches LIFO emission (`pending_lambdas.pop()`).
    analyze_route_handler_lambdas(block, interner, module_fns, sites, next_id);
}

/// Analyze `|req| { … }` bodies passed to `App.get` / `post` / … as request-scoped.
fn analyze_route_handler_lambdas(
    block: &Block,
    interner: &Interner,
    module_fns: &HashMap<String, &Function>,
    sites: &mut Vec<AllocSiteFacts>,
    next_id: &mut u32,
) {
    let mut lambdas: Vec<&FnBody> = Vec::new();
    gather_route_handler_lambdas_block(block, interner, &mut lambdas);
    for body in lambdas.into_iter().rev() {
        match body {
            FnBody::Block(b) => {
                analyze_fn_alloc_sites_body_only(b, interner, module_fns, sites, next_id, true);
            }
            FnBody::Expr(e) => {
                let span = e.span();
                let b = Block {
                    stmts: vec![Stmt::Expr((*e).clone())],
                    span,
                };
                analyze_fn_alloc_sites_body_only(&b, interner, module_fns, sites, next_id, true);
            }
        }
    }
}

fn analyze_route_handler_lambdas_in_expr(
    e: &Expr,
    interner: &Interner,
    module_fns: &HashMap<String, &Function>,
    sites: &mut Vec<AllocSiteFacts>,
    next_id: &mut u32,
) {
    let mut lambdas: Vec<&FnBody> = Vec::new();
    gather_route_handler_lambdas_expr(e, interner, &mut lambdas);
    for body in lambdas.into_iter().rev() {
        match body {
            FnBody::Block(b) => {
                analyze_fn_alloc_sites_body_only(b, interner, module_fns, sites, next_id, true);
            }
            FnBody::Expr(e) => {
                let span = e.span();
                let b = Block {
                    stmts: vec![Stmt::Expr((*e).clone())],
                    span,
                };
                analyze_fn_alloc_sites_body_only(&b, interner, module_fns, sites, next_id, true);
            }
        }
    }
}

/// Like [`analyze_fn_alloc_sites`] but does not re-scan nested route lambdas
/// (avoids double-counting when a handler itself registers routes).
fn analyze_fn_alloc_sites_body_only(
    block: &Block,
    interner: &Interner,
    module_fns: &HashMap<String, &Function>,
    sites: &mut Vec<AllocSiteFacts>,
    next_id: &mut u32,
    force_in_req: bool,
) {
    let in_req = force_in_req || block_mentions_req_enter(block, interner);
    if !in_req {
        return;
    }
    let has_boundary = block_mentions_boundary_promote(block, interner);
    let base = sites.len();
    let mut local_to_site: HashMap<SymId, u32> = HashMap::new();
    collect_births(
        block,
        true,
        interner,
        sites,
        next_id,
        &mut local_to_site,
        false,
    );
    propagate_escapes(
        block,
        interner,
        has_boundary,
        &local_to_site,
        &mut sites[base..],
        module_fns,
    );
}

fn fn_body_as_block(body: &FnBody) -> Block {
    match body {
        FnBody::Block(b) => b.clone(),
        FnBody::Expr(e) => Block {
            stmts: vec![Stmt::Return(Some(e.clone()), e.span())],
            span: e.span(),
        },
    }
}

fn collect_module_ident_callees(block: &Block, interner: &Interner, out: &mut Vec<String>) {
    fn walk_expr(e: &Expr, interner: &Interner, out: &mut Vec<String>) {
        match e {
            Expr::Call { callee, args, .. } => {
                if let Expr::Ident(n, _) = callee.as_ref() {
                    out.push(interner.resolve(*n).to_string());
                }
                for a in args {
                    walk_expr(a, interner, out);
                }
                walk_expr(callee, interner, out);
            }
            Expr::Pipeline { base, args, .. } => {
                walk_expr(base, interner, out);
                for a in args {
                    walk_expr(a, interner, out);
                }
            }
            Expr::Assign { target, value, .. } => {
                walk_expr(target, interner, out);
                walk_expr(value, interner, out);
            }
            Expr::Block(b) => collect_module_ident_callees(b, interner, out),
            Expr::If {
                cond,
                then_block,
                else_block,
                ..
            } => {
                walk_expr(cond, interner, out);
                collect_module_ident_callees(then_block, interner, out);
                if let Some(b) = else_block {
                    collect_module_ident_callees(b, interner, out);
                }
            }
            Expr::Binary { left, right, .. } | Expr::Or { left, right, .. } => {
                walk_expr(left, interner, out);
                walk_expr(right, interner, out);
            }
            Expr::Field { base, .. } | Expr::Unary { expr: base, .. } => {
                walk_expr(base, interner, out)
            }
            Expr::Array(xs, _) | Expr::Text(xs, _) => {
                for x in xs {
                    walk_expr(x, interner, out);
                }
            }
            Expr::Lambda { body, .. } => match body.as_ref() {
                FnBody::Block(b) => collect_module_ident_callees(b, interner, out),
                FnBody::Expr(e) => walk_expr(e, interner, out),
            },
            _ => {}
        }
    }
    for stmt in &block.stmts {
        match stmt {
            Stmt::Expr(e) | Stmt::Return(Some(e), _) => walk_expr(e, interner, out),
            Stmt::Binding(b) => walk_expr(&b.value, interner, out),
            Stmt::While { cond, body, .. } => {
                walk_expr(cond, interner, out);
                collect_module_ident_callees(body, interner, out);
            }
            Stmt::Loop { body, .. } | Stmt::Each { body, .. } => {
                collect_module_ident_callees(body, interner, out);
            }
            _ => {}
        }
    }
}

fn gather_route_handler_lambdas_block<'a>(
    block: &'a Block,
    interner: &Interner,
    out: &mut Vec<&'a FnBody>,
) {
    for stmt in &block.stmts {
        match stmt {
            Stmt::Expr(e) | Stmt::Return(Some(e), _) | Stmt::Binding(Binding { value: e, .. }) => {
                gather_route_handler_lambdas_expr(e, interner, out);
            }
            Stmt::While { cond, body, .. } => {
                gather_route_handler_lambdas_expr(cond, interner, out);
                gather_route_handler_lambdas_block(body, interner, out);
            }
            Stmt::Loop { body, .. } | Stmt::Each { body, .. } => {
                gather_route_handler_lambdas_block(body, interner, out);
            }
            _ => {}
        }
    }
}

fn gather_route_handler_lambdas_expr<'a>(
    e: &'a Expr,
    interner: &Interner,
    out: &mut Vec<&'a FnBody>,
) {
    match e {
        Expr::Pipeline { method, args, .. } if is_route_verb(interner.resolve(*method)) => {
            for a in args {
                if let Expr::Lambda { body, .. } = a {
                    out.push(body.as_ref());
                } else {
                    gather_route_handler_lambdas_expr(a, interner, out);
                }
            }
        }
        Expr::Call { callee, args, .. } => {
            let verb = match callee.as_ref() {
                Expr::Ident(n, _) => Some(interner.resolve(*n)),
                Expr::Field { field, .. } => Some(interner.resolve(*field)),
                _ => None,
            };
            if verb.is_some_and(is_route_verb) {
                for a in args {
                    if let Expr::Lambda { body, .. } = a {
                        out.push(body.as_ref());
                    } else {
                        gather_route_handler_lambdas_expr(a, interner, out);
                    }
                }
            } else {
                gather_route_handler_lambdas_expr(callee, interner, out);
                for a in args {
                    gather_route_handler_lambdas_expr(a, interner, out);
                }
            }
        }
        Expr::Unary { expr, .. } | Expr::Field { base: expr, .. } => {
            gather_route_handler_lambdas_expr(expr, interner, out);
        }
        Expr::Binary { left, right, .. }
        | Expr::Assign {
            target: left,
            value: right,
            ..
        } => {
            gather_route_handler_lambdas_expr(left, interner, out);
            gather_route_handler_lambdas_expr(right, interner, out);
        }
        Expr::Pipeline { base, args, .. } => {
            gather_route_handler_lambdas_expr(base, interner, out);
            for a in args {
                gather_route_handler_lambdas_expr(a, interner, out);
            }
        }
        Expr::Block(b) => gather_route_handler_lambdas_block(b, interner, out),
        Expr::If {
            cond,
            then_block,
            else_block,
            ..
        } => {
            gather_route_handler_lambdas_expr(cond, interner, out);
            gather_route_handler_lambdas_block(then_block, interner, out);
            if let Some(b) = else_block {
                gather_route_handler_lambdas_block(b, interner, out);
            }
        }
        Expr::Or { left, right, .. } => {
            gather_route_handler_lambdas_expr(left, interner, out);
            gather_route_handler_lambdas_expr(right, interner, out);
        }
        Expr::OrErr { left, body, .. } => {
            gather_route_handler_lambdas_expr(left, interner, out);
            gather_route_handler_lambdas_block(body, interner, out);
        }
        Expr::Array(xs, _) | Expr::Text(xs, _) => {
            for x in xs {
                gather_route_handler_lambdas_expr(x, interner, out);
            }
        }
        Expr::Lambda { body, .. } => match body.as_ref() {
            FnBody::Block(b) => gather_route_handler_lambdas_block(b, interner, out),
            FnBody::Expr(e) => gather_route_handler_lambdas_expr(e, interner, out),
        },
        _ => {}
    }
}

fn block_mentions_boundary_promote(block: &Block, interner: &Interner) -> bool {
    fn walk(e: &Expr, interner: &Interner) -> bool {
        match e {
            Expr::Call { callee, args, .. } => {
                if let Expr::Ident(n, _) = callee.as_ref() {
                    let name = interner.resolve(*n);
                    if name == "socket_req_promote" || name == "conn_req_revive" {
                        return true;
                    }
                }
                walk(callee, interner) || args.iter().any(|a| walk(a, interner))
            }
            Expr::Pipeline { base, args, .. } => {
                walk(base, interner) || args.iter().any(|a| walk(a, interner))
            }
            Expr::Block(b) => block_mentions_boundary_promote(b, interner),
            Expr::If {
                cond,
                then_block,
                else_block,
                ..
            } => {
                walk(cond, interner)
                    || block_mentions_boundary_promote(then_block, interner)
                    || else_block
                        .as_ref()
                        .is_some_and(|b| block_mentions_boundary_promote(b, interner))
            }
            Expr::Binary { left, right, .. }
            | Expr::Assign {
                target: left,
                value: right,
                ..
            } => walk(left, interner) || walk(right, interner),
            Expr::Field { base, .. } | Expr::Unary { expr: base, .. } => walk(base, interner),
            Expr::Lambda { body, .. } => match body.as_ref() {
                FnBody::Block(b) => block_mentions_boundary_promote(b, interner),
                FnBody::Expr(e) => walk(e, interner),
            },
            _ => false,
        }
    }
    for stmt in &block.stmts {
        match stmt {
            Stmt::Expr(e) | Stmt::Return(Some(e), _) => {
                if walk(e, interner) {
                    return true;
                }
            }
            Stmt::Binding(b) => {
                if walk(&b.value, interner) {
                    return true;
                }
            }
            Stmt::While { cond, body, .. } => {
                if walk(cond, interner) || block_mentions_boundary_promote(body, interner) {
                    return true;
                }
            }
            Stmt::Loop { body, .. } | Stmt::Each { body, .. }
                if block_mentions_boundary_promote(body, interner) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

fn collect_births(
    block: &Block,
    in_req: bool,
    interner: &Interner,
    sites: &mut Vec<AllocSiteFacts>,
    next_id: &mut u32,
    local_to_site: &mut HashMap<SymId, u32>,
    skip_route_lambdas: bool,
) {
    let in_req = in_req || block_mentions_req_enter(block, interner);
    fn birth_expr(
        e: &Expr,
        in_req: bool,
        interner: &Interner,
        sites: &mut Vec<AllocSiteFacts>,
        next_id: &mut u32,
        local_to_site: &mut HashMap<SymId, u32>,
        skip_route_lambdas: bool,
    ) -> Option<u32> {
        match e {
            Expr::StructLit { fields, .. }
            | Expr::InferredStruct { fields, .. }
            | Expr::Record(fields, _) => {
                for f in fields {
                    birth_expr(
                        &f.value,
                        in_req,
                        interner,
                        sites,
                        next_id,
                        local_to_site,
                        skip_route_lambdas,
                    );
                }
                if !in_req {
                    return None;
                }
                let id = *next_id;
                *next_id += 1;
                let mut facts = AllocSiteFacts::local_temp(id);
                facts.in_request_scope = true;
                sites.push(facts);
                Some(id)
            }
            Expr::Map(entries, _) => {
                for ent in entries {
                    birth_expr(
                        &ent.value,
                        in_req,
                        interner,
                        sites,
                        next_id,
                        local_to_site,
                        skip_route_lambdas,
                    );
                }
                None
            }
            Expr::Array(xs, _) | Expr::Text(xs, _) => {
                for x in xs {
                    birth_expr(
                        x,
                        in_req,
                        interner,
                        sites,
                        next_id,
                        local_to_site,
                        skip_route_lambdas,
                    );
                }
                None
            }
            Expr::Call { callee, args, .. } => {
                let verb = match callee.as_ref() {
                    Expr::Ident(n, _) => Some(interner.resolve(*n)),
                    Expr::Field { field, .. } => Some(interner.resolve(*field)),
                    _ => None,
                };
                let route = verb.is_some_and(is_route_verb);
                birth_expr(
                    callee,
                    in_req,
                    interner,
                    sites,
                    next_id,
                    local_to_site,
                    skip_route_lambdas,
                );
                for a in args {
                    if skip_route_lambdas && route && matches!(a, Expr::Lambda { .. }) {
                        continue;
                    }
                    birth_expr(
                        a,
                        in_req,
                        interner,
                        sites,
                        next_id,
                        local_to_site,
                        skip_route_lambdas,
                    );
                }
                None
            }
            Expr::Pipeline {
                method, base, args, ..
            } => {
                let route = is_route_verb(interner.resolve(*method));
                birth_expr(
                    base,
                    in_req,
                    interner,
                    sites,
                    next_id,
                    local_to_site,
                    skip_route_lambdas,
                );
                for a in args {
                    if skip_route_lambdas && route && matches!(a, Expr::Lambda { .. }) {
                        continue;
                    }
                    birth_expr(
                        a,
                        in_req,
                        interner,
                        sites,
                        next_id,
                        local_to_site,
                        skip_route_lambdas,
                    );
                }
                None
            }
            Expr::Block(b) => {
                collect_births(
                    b,
                    in_req,
                    interner,
                    sites,
                    next_id,
                    local_to_site,
                    skip_route_lambdas,
                );
                None
            }
            Expr::If {
                cond,
                then_block,
                else_block,
                ..
            } => {
                birth_expr(
                    cond,
                    in_req,
                    interner,
                    sites,
                    next_id,
                    local_to_site,
                    skip_route_lambdas,
                );
                collect_births(
                    then_block,
                    in_req,
                    interner,
                    sites,
                    next_id,
                    local_to_site,
                    skip_route_lambdas,
                );
                if let Some(b) = else_block {
                    collect_births(
                        b,
                        in_req,
                        interner,
                        sites,
                        next_id,
                        local_to_site,
                        skip_route_lambdas,
                    );
                }
                None
            }
            Expr::Binary { left, right, .. }
            | Expr::Assign {
                target: left,
                value: right,
                ..
            } => {
                birth_expr(
                    left,
                    in_req,
                    interner,
                    sites,
                    next_id,
                    local_to_site,
                    skip_route_lambdas,
                );
                birth_expr(
                    right,
                    in_req,
                    interner,
                    sites,
                    next_id,
                    local_to_site,
                    skip_route_lambdas,
                )
            }
            Expr::Field { base, .. } | Expr::Unary { expr: base, .. } => birth_expr(
                base,
                in_req,
                interner,
                sites,
                next_id,
                local_to_site,
                skip_route_lambdas,
            ),
            Expr::Lambda { body, .. } => {
                match body.as_ref() {
                    FnBody::Block(b) => collect_births(
                        b,
                        in_req,
                        interner,
                        sites,
                        next_id,
                        local_to_site,
                        skip_route_lambdas,
                    ),
                    FnBody::Expr(e) => {
                        birth_expr(
                            e,
                            in_req,
                            interner,
                            sites,
                            next_id,
                            local_to_site,
                            skip_route_lambdas,
                        );
                    }
                }
                None
            }
            Expr::Or { left, right, .. } => {
                birth_expr(
                    left,
                    in_req,
                    interner,
                    sites,
                    next_id,
                    local_to_site,
                    skip_route_lambdas,
                );
                birth_expr(
                    right,
                    in_req,
                    interner,
                    sites,
                    next_id,
                    local_to_site,
                    skip_route_lambdas,
                )
            }
            Expr::OrErr { left, body, .. } => {
                birth_expr(
                    left,
                    in_req,
                    interner,
                    sites,
                    next_id,
                    local_to_site,
                    skip_route_lambdas,
                );
                collect_births(
                    body,
                    in_req,
                    interner,
                    sites,
                    next_id,
                    local_to_site,
                    skip_route_lambdas,
                );
                None
            }
            Expr::Ident(n, _) => local_to_site.get(n).copied(),
            _ => None,
        }
    }
    for stmt in &block.stmts {
        match stmt {
            Stmt::Binding(b) => {
                if let Some(id) = birth_expr(
                    &b.value,
                    in_req,
                    interner,
                    sites,
                    next_id,
                    local_to_site,
                    skip_route_lambdas,
                ) {
                    local_to_site.insert(b.name, id);
                }
            }
            Stmt::Expr(e) | Stmt::Return(Some(e), _) => {
                birth_expr(
                    e,
                    in_req,
                    interner,
                    sites,
                    next_id,
                    local_to_site,
                    skip_route_lambdas,
                );
            }
            Stmt::While { cond, body, .. } => {
                birth_expr(
                    cond,
                    in_req,
                    interner,
                    sites,
                    next_id,
                    local_to_site,
                    skip_route_lambdas,
                );
                collect_births(
                    body,
                    in_req,
                    interner,
                    sites,
                    next_id,
                    local_to_site,
                    skip_route_lambdas,
                );
            }
            Stmt::Loop { body, .. } | Stmt::Each { body, .. } => {
                collect_births(
                    body,
                    in_req,
                    interner,
                    sites,
                    next_id,
                    local_to_site,
                    skip_route_lambdas,
                );
            }
            _ => {}
        }
    }
}

fn site_mut_by_id(sites: &mut [AllocSiteFacts], id: u32) -> Option<&mut AllocSiteFacts> {
    sites.iter_mut().find(|s| s.id == id)
}

fn propagate_escapes(
    block: &Block,
    interner: &Interner,
    has_boundary: bool,
    local_to_site: &HashMap<SymId, u32>,
    sites: &mut [AllocSiteFacts],
    module_fns: &HashMap<String, &Function>,
) {
    fn expr_site_ids(e: &Expr, local_to_site: &HashMap<SymId, u32>, out: &mut Vec<u32>) {
        match e {
            Expr::Ident(n, _) => {
                if let Some(id) = local_to_site.get(n) {
                    out.push(*id);
                }
            }
            Expr::StructLit { .. } | Expr::InferredStruct { .. } | Expr::Record(_, _) => {
                // Nested births handled separately; aliases come from bindings.
            }
            Expr::Call { callee, args, .. } => {
                expr_site_ids(callee, local_to_site, out);
                for a in args {
                    expr_site_ids(a, local_to_site, out);
                }
            }
            Expr::Pipeline { base, args, .. } => {
                expr_site_ids(base, local_to_site, out);
                for a in args {
                    expr_site_ids(a, local_to_site, out);
                }
            }
            Expr::Binary { left, right, .. }
            | Expr::Assign {
                target: left,
                value: right,
                ..
            } => {
                expr_site_ids(left, local_to_site, out);
                expr_site_ids(right, local_to_site, out);
            }
            Expr::Field { base, .. } | Expr::Unary { expr: base, .. } => {
                expr_site_ids(base, local_to_site, out)
            }
            Expr::Array(xs, _) | Expr::Text(xs, _) => {
                for x in xs {
                    expr_site_ids(x, local_to_site, out);
                }
            }
            Expr::Or { left, right, .. } => {
                expr_site_ids(left, local_to_site, out);
                expr_site_ids(right, local_to_site, out);
            }
            Expr::Block(b) => {
                for stmt in &b.stmts {
                    match stmt {
                        Stmt::Expr(e)
                        | Stmt::Return(Some(e), _)
                        | Stmt::Binding(Binding { value: e, .. }) => {
                            expr_site_ids(e, local_to_site, out);
                        }
                        _ => {}
                    }
                }
            }
            Expr::Lambda { body, .. } => match body.as_ref() {
                FnBody::Expr(e) => expr_site_ids(e, local_to_site, out),
                FnBody::Block(b) => {
                    for stmt in &b.stmts {
                        if let Stmt::Expr(e) | Stmt::Return(Some(e), _) = stmt {
                            expr_site_ids(e, local_to_site, out);
                        }
                    }
                }
            },
            _ => {}
        }
    }

    fn mark_sites(sites: &mut [AllocSiteFacts], ids: &[u32], f: impl Fn(&mut AllocSiteFacts)) {
        for id in ids {
            if let Some(s) = site_mut_by_id(sites, *id) {
                f(s);
            }
        }
    }

    fn walk_expr(
        e: &Expr,
        interner: &Interner,
        has_boundary: bool,
        local_to_site: &HashMap<SymId, u32>,
        sites: &mut [AllocSiteFacts],
        in_escaping_lambda: bool,
        module_fns: &HashMap<String, &Function>,
    ) {
        match e {
            Expr::Assign { target, value, .. } => {
                let mut ids = Vec::new();
                expr_site_ids(value, local_to_site, &mut ids);
                match target.as_ref() {
                    Expr::Ident(n, _) => {
                        let name = interner.resolve(*n);
                        if is_global_or_state_name(name) {
                            mark_sites(sites, &ids, |s| s.stored_into_global = true);
                        } else if is_durable_root_name(name) {
                            mark_sites(sites, &ids, |s| {
                                s.stored_into_durable = true;
                                if has_boundary {
                                    s.has_boundary_promote = true;
                                }
                            });
                        }
                    }
                    Expr::Field { base, .. } => {
                        if let Expr::Ident(n, _) = base.as_ref() {
                            let name = interner.resolve(*n);
                            if is_global_or_state_name(name) {
                                mark_sites(sites, &ids, |s| s.stored_into_global = true);
                            } else if is_durable_root_name(name) {
                                mark_sites(sites, &ids, |s| {
                                    s.stored_into_durable = true;
                                    if has_boundary {
                                        s.has_boundary_promote = true;
                                    }
                                });
                            } else {
                                // Store into unknown object field — Conservative.
                                mark_sites(sites, &ids, |s| {
                                    s.mark_incomplete("store_into_unknown_field")
                                });
                            }
                        } else {
                            mark_sites(sites, &ids, |s| {
                                s.mark_incomplete("store_into_complex_lvalue")
                            });
                        }
                    }
                    Expr::Index { base, .. } => {
                        if let Expr::Ident(n, _) = base.as_ref() {
                            let name = interner.resolve(*n);
                            if is_durable_root_name(name) || is_global_or_state_name(name) {
                                mark_sites(sites, &ids, |s| s.put_in_durable_collection = true);
                            }
                        } else {
                            mark_sites(sites, &ids, |s| {
                                s.mark_incomplete("index_store_unknown_base")
                            });
                        }
                    }
                    _ => {
                        mark_sites(sites, &ids, |s| s.mark_incomplete("assign_complex_target"));
                    }
                }
                walk_expr(
                    value,
                    interner,
                    has_boundary,
                    local_to_site,
                    sites,
                    in_escaping_lambda,
                    module_fns,
                );
                walk_expr(
                    target,
                    interner,
                    has_boundary,
                    local_to_site,
                    sites,
                    in_escaping_lambda,
                    module_fns,
                );
            }
            Expr::Call { callee, args, .. } => {
                let cname = match callee.as_ref() {
                    Expr::Ident(n, _) => Some(interner.resolve(*n)),
                    Expr::Field { field, .. } => Some(interner.resolve(*field)),
                    _ => None,
                };
                let mut ids = Vec::new();
                for a in args {
                    expr_site_ids(a, local_to_site, &mut ids);
                }
                if let Some(name) = cname {
                    if name == "spawn"
                        || name == "send"
                        || name == "try_send"
                        || name == "chan_send"
                    {
                        mark_sites(sites, &ids, |s| s.sent_cross_task = true);
                    } else if name == "socket_req_promote" || name == "conn_req_revive" {
                        // Boundary promote of roots — values flowing in are Stay+boundary.
                        mark_sites(sites, &ids, |s| s.has_boundary_promote = true);
                    } else if module_fns.contains_key(name) {
                        // In-module callee: births expanded in `expand_in_module_request_callees`.
                    } else if !is_known_safe_callee(name) {
                        mark_sites(sites, &ids, |s| {
                            s.mark_incomplete(&format!("unknown_call:{name}"))
                        });
                    }
                } else if !ids.is_empty() {
                    mark_sites(sites, &ids, |s| s.mark_incomplete("unknown_callee_expr"));
                }
                walk_expr(
                    callee,
                    interner,
                    has_boundary,
                    local_to_site,
                    sites,
                    in_escaping_lambda,
                    module_fns,
                );
                for a in args {
                    walk_expr(
                        a,
                        interner,
                        has_boundary,
                        local_to_site,
                        sites,
                        in_escaping_lambda,
                        module_fns,
                    );
                }
            }
            Expr::Lambda { body, captures, .. } => {
                let mut ids = Vec::new();
                for cap in captures {
                    if let Some(id) = local_to_site.get(&cap.name) {
                        ids.push(*id);
                    }
                }
                // Also scan body for free idents that alias sites.
                match body.as_ref() {
                    FnBody::Expr(e) => expr_site_ids(e, local_to_site, &mut ids),
                    FnBody::Block(b) => {
                        for stmt in &b.stmts {
                            if let Stmt::Expr(e) | Stmt::Return(Some(e), _) = stmt {
                                expr_site_ids(e, local_to_site, &mut ids);
                            }
                        }
                    }
                }
                if in_escaping_lambda || !ids.is_empty() {
                    mark_sites(sites, &ids, |s| s.captured_by_escaping_closure = true);
                }
                match body.as_ref() {
                    FnBody::Expr(e) => walk_expr(
                        e,
                        interner,
                        has_boundary,
                        local_to_site,
                        sites,
                        true,
                        module_fns,
                    ),
                    FnBody::Block(b) => walk_block(
                        b,
                        interner,
                        has_boundary,
                        local_to_site,
                        sites,
                        true,
                        module_fns,
                    ),
                }
            }
            Expr::Pipeline { base, args, .. } => {
                walk_expr(
                    base,
                    interner,
                    has_boundary,
                    local_to_site,
                    sites,
                    in_escaping_lambda,
                    module_fns,
                );
                for a in args {
                    walk_expr(
                        a,
                        interner,
                        has_boundary,
                        local_to_site,
                        sites,
                        in_escaping_lambda,
                        module_fns,
                    );
                }
            }
            Expr::Block(b) => walk_block(
                b,
                interner,
                has_boundary,
                local_to_site,
                sites,
                in_escaping_lambda,
                module_fns,
            ),
            Expr::If {
                cond,
                then_block,
                else_block,
                ..
            } => {
                walk_expr(
                    cond,
                    interner,
                    has_boundary,
                    local_to_site,
                    sites,
                    in_escaping_lambda,
                    module_fns,
                );
                walk_block(
                    then_block,
                    interner,
                    has_boundary,
                    local_to_site,
                    sites,
                    in_escaping_lambda,
                    module_fns,
                );
                if let Some(b) = else_block {
                    walk_block(
                        b,
                        interner,
                        has_boundary,
                        local_to_site,
                        sites,
                        in_escaping_lambda,
                        module_fns,
                    );
                }
            }
            Expr::Binary { left, right, .. } | Expr::Or { left, right, .. } => {
                walk_expr(
                    left,
                    interner,
                    has_boundary,
                    local_to_site,
                    sites,
                    in_escaping_lambda,
                    module_fns,
                );
                walk_expr(
                    right,
                    interner,
                    has_boundary,
                    local_to_site,
                    sites,
                    in_escaping_lambda,
                    module_fns,
                );
            }
            Expr::Field { base, .. } | Expr::Unary { expr: base, .. } => walk_expr(
                base,
                interner,
                has_boundary,
                local_to_site,
                sites,
                in_escaping_lambda,
                module_fns,
            ),
            Expr::Array(xs, _) | Expr::Text(xs, _) => {
                for x in xs {
                    walk_expr(
                        x,
                        interner,
                        has_boundary,
                        local_to_site,
                        sites,
                        in_escaping_lambda,
                        module_fns,
                    );
                }
            }
            Expr::OrErr { left, body, .. } => {
                walk_expr(
                    left,
                    interner,
                    has_boundary,
                    local_to_site,
                    sites,
                    in_escaping_lambda,
                    module_fns,
                );
                walk_block(
                    body,
                    interner,
                    has_boundary,
                    local_to_site,
                    sites,
                    in_escaping_lambda,
                    module_fns,
                );
            }
            Expr::Chan { capacity, .. } => walk_expr(
                capacity,
                interner,
                has_boundary,
                local_to_site,
                sites,
                in_escaping_lambda,
                module_fns,
            ),
            Expr::Spawn { body, .. } => {
                let mut ids = Vec::new();
                expr_site_ids(body, local_to_site, &mut ids);
                mark_sites(sites, &ids, |s| s.sent_cross_task = true);
                walk_expr(
                    body,
                    interner,
                    has_boundary,
                    local_to_site,
                    sites,
                    true,
                    module_fns,
                );
            }
            _ => {}
        }
    }

    fn walk_block(
        block: &Block,
        interner: &Interner,
        has_boundary: bool,
        local_to_site: &HashMap<SymId, u32>,
        sites: &mut [AllocSiteFacts],
        in_escaping_lambda: bool,
        module_fns: &HashMap<String, &Function>,
    ) {
        for stmt in &block.stmts {
            match stmt {
                Stmt::Return(Some(e), _) => {
                    let mut ids = Vec::new();
                    expr_site_ids(e, local_to_site, &mut ids);
                    mark_sites(sites, &ids, |s| {
                        if has_boundary {
                            // Returning after a promote/revive path: treat as
                            // durable return unless still a pure local Stay.
                            s.returned_as_durable = true;
                        } else {
                            s.returned_as_durable = true;
                        }
                    });
                    walk_expr(
                        e,
                        interner,
                        has_boundary,
                        local_to_site,
                        sites,
                        in_escaping_lambda,
                        module_fns,
                    );
                }
                Stmt::Expr(e) => walk_expr(
                    e,
                    interner,
                    has_boundary,
                    local_to_site,
                    sites,
                    in_escaping_lambda,
                    module_fns,
                ),
                Stmt::Binding(b) => {
                    // Rebind durable roots: `app = @app.get(...)` etc.
                    let name = interner.resolve(b.name);
                    let mut ids = Vec::new();
                    expr_site_ids(&b.value, local_to_site, &mut ids);
                    if is_durable_root_name(name) {
                        mark_sites(sites, &ids, |s| {
                            s.stored_into_durable = true;
                            if has_boundary {
                                s.has_boundary_promote = true;
                            }
                        });
                        if let Some(id) = local_to_site.get(&b.name) {
                            mark_sites(sites, &[*id], |s| {
                                s.stored_into_durable = true;
                                if has_boundary {
                                    s.has_boundary_promote = true;
                                }
                            });
                        }
                    } else if is_global_or_state_name(name) {
                        mark_sites(sites, &ids, |s| s.stored_into_global = true);
                    }
                    walk_expr(
                        &b.value,
                        interner,
                        has_boundary,
                        local_to_site,
                        sites,
                        in_escaping_lambda,
                        module_fns,
                    );
                }
                Stmt::While { cond, body, .. } => {
                    walk_expr(
                        cond,
                        interner,
                        has_boundary,
                        local_to_site,
                        sites,
                        in_escaping_lambda,
                        module_fns,
                    );
                    walk_block(
                        body,
                        interner,
                        has_boundary,
                        local_to_site,
                        sites,
                        in_escaping_lambda,
                        module_fns,
                    );
                }
                Stmt::Loop { body, .. } | Stmt::Each { body, .. } => walk_block(
                    body,
                    interner,
                    has_boundary,
                    local_to_site,
                    sites,
                    in_escaping_lambda,
                    module_fns,
                ),
                _ => {}
            }
        }
    }

    walk_block(
        block,
        interner,
        has_boundary,
        local_to_site,
        sites,
        false,
        module_fns,
    );
}

pub(crate) fn block_mentions_req_enter(block: &Block, interner: &Interner) -> bool {
    fn walk_expr(e: &Expr, interner: &Interner) -> bool {
        match e {
            Expr::Call { callee, args, .. } => {
                if let Expr::Ident(n, _) = callee.as_ref() {
                    let name = interner.resolve(*n);
                    if name == "socket_req_enter"
                        || name == "socket_req_promote"
                        || name == "conn_req_revive"
                    {
                        return true;
                    }
                }
                args.iter().any(|a| walk_expr(a, interner)) || walk_expr(callee, interner)
            }
            Expr::Pipeline { base, args, .. } => {
                walk_expr(base, interner) || args.iter().any(|a| walk_expr(a, interner))
            }
            Expr::Block(b) => block_mentions_req_enter(b, interner),
            Expr::If {
                cond,
                then_block,
                else_block,
                ..
            } => {
                walk_expr(cond, interner)
                    || block_mentions_req_enter(then_block, interner)
                    || else_block
                        .as_ref()
                        .is_some_and(|b| block_mentions_req_enter(b, interner))
            }
            Expr::Binary { left, right, .. } => {
                walk_expr(left, interner) || walk_expr(right, interner)
            }
            Expr::Field { base, .. } => walk_expr(base, interner),
            Expr::Assign { target, value, .. } => {
                walk_expr(target, interner) || walk_expr(value, interner)
            }
            _ => false,
        }
    }
    for stmt in &block.stmts {
        match stmt {
            Stmt::Expr(e) | Stmt::Return(Some(e), _) => {
                if walk_expr(e, interner) {
                    return true;
                }
            }
            Stmt::Binding(b) => {
                if walk_expr(&b.value, interner) {
                    return true;
                }
            }
            Stmt::While { cond, body, .. } => {
                if walk_expr(cond, interner) || block_mentions_req_enter(body, interner) {
                    return true;
                }
            }
            Stmt::Loop { body, .. } | Stmt::Each { body, .. }
                if block_mentions_req_enter(body, interner) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

fn fold_block_only(
    block: &mut Block,
    globals: &Globals,
    interner: &mut Interner,
    meta: &mut OptMeta,
) {
    for stmt in &mut block.stmts {
        optimize_stmt_shallow(stmt, interner, meta);
        if let Stmt::Each { iter, body, .. } = stmt {
            mark_bce_in_block(body, iter, globals, meta);
            fold_block_only(body, globals, interner, meta);
        }
    }
}

fn mark_bce_walk_block(block: &Block, globals: &Globals, meta: &mut OptMeta) {
    for stmt in &block.stmts {
        if let Stmt::Each { iter, body, .. } = stmt {
            mark_bce_in_block(body, iter, globals, meta);
            mark_bce_walk_block(body, globals, meta);
        }
    }
}

// ─── Constant folding & dead branches ───────────────────────────────────────

fn fold_expr(expr: Expr, interner: &mut Interner, meta: &mut OptMeta) -> Expr {
    match expr {
        Expr::Binary {
            op,
            left,
            right,
            span,
        } => {
            let left = fold_expr(*left, interner, meta);
            let right = fold_expr(*right, interner, meta);
            if let Some(folded) = try_fold_binary(op, &left, &right, span, interner, meta) {
                meta.stats.folds += 1;
                return folded;
            }
            Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
                span,
            }
        }
        Expr::Unary { op, expr, span } => {
            let inner = fold_expr(*expr, interner, meta);
            match (&op, &inner) {
                (UnOp::Neg, Expr::Int(n, _)) => {
                    meta.stats.folds += 1;
                    Expr::Int(n.wrapping_neg(), span)
                }
                (UnOp::Neg, Expr::Float(f, _)) => {
                    meta.stats.folds += 1;
                    Expr::Float(-f, span)
                }
                (UnOp::Not, Expr::Bool(b, _)) => {
                    meta.stats.folds += 1;
                    Expr::Bool(!b, span)
                }
                _ => Expr::Unary {
                    op,
                    expr: Box::new(inner),
                    span,
                },
            }
        }
        Expr::If {
            cond,
            then_block,
            else_block,
            span,
        } => {
            let cond = fold_expr(*cond, interner, meta);
            match cond {
                Expr::Bool(true, _) => {
                    meta.stats.dead_branches += 1;
                    // Replace with then-block as expression block.
                    let mut tb = then_block;
                    for s in &mut tb.stmts {
                        if let Stmt::Expr(e) = s {
                            *e = fold_expr(e.clone(), interner, meta);
                        }
                    }
                    Expr::Block(tb)
                }
                Expr::Bool(false, _) => {
                    meta.stats.dead_branches += 1;
                    if let Some(mut eb) = else_block {
                        for s in &mut eb.stmts {
                            if let Stmt::Expr(e) = s {
                                *e = fold_expr(e.clone(), interner, meta);
                            }
                        }
                        Expr::Block(eb)
                    } else {
                        Expr::None(span)
                    }
                }
                other => {
                    let mut tb = then_block;
                    for s in &mut tb.stmts {
                        optimize_stmt_shallow(s, interner, meta);
                    }
                    let eb = else_block.map(|mut b| {
                        for s in &mut b.stmts {
                            optimize_stmt_shallow(s, interner, meta);
                        }
                        b
                    });
                    Expr::If {
                        cond: Box::new(other),
                        then_block: tb,
                        else_block: eb,
                        span,
                    }
                }
            }
        }
        Expr::Call {
            callee,
            args,
            punning,
            span,
        } => Expr::Call {
            callee: Box::new(fold_expr(*callee, interner, meta)),
            args: args
                .into_iter()
                .map(|a| fold_expr(a, interner, meta))
                .collect(),
            punning,
            span,
        },
        Expr::Field { base, field, span } => Expr::Field {
            base: Box::new(fold_expr(*base, interner, meta)),
            field,
            span,
        },
        Expr::Index { base, index, span } => Expr::Index {
            base: Box::new(fold_expr(*base, interner, meta)),
            index: Box::new(fold_expr(*index, interner, meta)),
            span,
        },
        Expr::Assign {
            op,
            target,
            value,
            span,
        } => Expr::Assign {
            op,
            target: Box::new(fold_expr(*target, interner, meta)),
            value: Box::new(fold_expr(*value, interner, meta)),
            span,
        },
        Expr::Array(elems, span) => Expr::Array(
            elems
                .into_iter()
                .map(|e| fold_expr(e, interner, meta))
                .collect(),
            span,
        ),
        Expr::Text(parts, span) => Expr::Text(
            parts
                .into_iter()
                .map(|e| fold_expr(e, interner, meta))
                .collect(),
            span,
        ),
        Expr::Pipeline {
            base,
            method,
            free,
            args,
            span,
        } => Expr::Pipeline {
            base: Box::new(fold_expr(*base, interner, meta)),
            method,
            free,
            args: args
                .into_iter()
                .map(|a| fold_expr(a, interner, meta))
                .collect(),
            span,
        },
        Expr::Or { left, right, span } => Expr::Or {
            left: Box::new(fold_expr(*left, interner, meta)),
            right: Box::new(fold_expr(*right, interner, meta)),
            span,
        },
        Expr::OrErr { left, body, span } => {
            let left = fold_expr(*left, interner, meta);
            let mut body = body;
            for s in &mut body.stmts {
                optimize_stmt_shallow(s, interner, meta);
            }
            Expr::OrErr {
                left: Box::new(left),
                body,
                span,
            }
        }
        Expr::Block(mut b) => {
            for s in &mut b.stmts {
                optimize_stmt_shallow(s, interner, meta);
            }
            Expr::Block(b)
        }
        other => other,
    }
}

fn optimize_stmt_shallow(stmt: &mut Stmt, interner: &mut Interner, meta: &mut OptMeta) {
    match stmt {
        Stmt::Binding(b) => b.value = fold_expr(b.value.clone(), interner, meta),
        Stmt::Expr(e) | Stmt::Fail(e, _) => *e = fold_expr(e.clone(), interner, meta),
        Stmt::Return(Some(e), _) => *e = fold_expr(e.clone(), interner, meta),
        Stmt::Ensure {
            cond, else_block, ..
        } => {
            *cond = fold_expr(cond.clone(), interner, meta);
            for s in &mut else_block.stmts {
                optimize_stmt_shallow(s, interner, meta);
            }
        }
        Stmt::Each { iter, body, .. } => {
            *iter = fold_expr(iter.clone(), interner, meta);
            for s in &mut body.stmts {
                optimize_stmt_shallow(s, interner, meta);
            }
        }
        _ => {}
    }
}

fn try_fold_binary(
    op: BinOp,
    left: &Expr,
    right: &Expr,
    span: Span,
    interner: &mut Interner,
    meta: &mut OptMeta,
) -> Option<Expr> {
    match (left, right) {
        (Expr::Int(a, _), Expr::Int(b, _)) => {
            let v = match op {
                BinOp::Add => a.wrapping_add(*b),
                BinOp::Sub => a.wrapping_sub(*b),
                BinOp::Mul => a.wrapping_mul(*b),
                BinOp::Div if *b != 0 => a.wrapping_div(*b),
                BinOp::Rem if *b != 0 => a.wrapping_rem(*b),
                BinOp::Eq => return Some(Expr::Bool(a == b, span)),
                BinOp::Ne => return Some(Expr::Bool(a != b, span)),
                BinOp::Lt => return Some(Expr::Bool(a < b, span)),
                BinOp::Le => return Some(Expr::Bool(a <= b, span)),
                BinOp::Gt => return Some(Expr::Bool(a > b, span)),
                BinOp::Ge => return Some(Expr::Bool(a >= b, span)),
                _ => return None,
            };
            Some(Expr::Int(v, span))
        }
        (Expr::Float(a, _), Expr::Float(b, _)) => {
            let v = match op {
                BinOp::Add => a + b,
                BinOp::Sub => a - b,
                BinOp::Mul => a * b,
                BinOp::Div => a / b,
                BinOp::Rem => a % b,
                BinOp::Eq => return Some(Expr::Bool(a == b, span)),
                BinOp::Ne => return Some(Expr::Bool(a != b, span)),
                BinOp::Lt => return Some(Expr::Bool(a < b, span)),
                BinOp::Le => return Some(Expr::Bool(a <= b, span)),
                BinOp::Gt => return Some(Expr::Bool(a > b, span)),
                BinOp::Ge => return Some(Expr::Bool(a >= b, span)),
                _ => return None,
            };
            Some(Expr::Float(v, span))
        }
        (Expr::Float(a, _), Expr::Int(b, _)) | (Expr::Int(b, _), Expr::Float(a, _))
            if matches!(
                op,
                BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem
            ) =>
        {
            // Normalize to float fold when mixed — only when left was float pattern above.
            let (fa, fb) = match (left, right) {
                (Expr::Float(a, _), Expr::Int(b, _)) => (*a, *b as f64),
                (Expr::Int(a, _), Expr::Float(b, _)) => (*a as f64, *b),
                _ => return None,
            };
            let v = match op {
                BinOp::Add => fa + fb,
                BinOp::Sub => fa - fb,
                BinOp::Mul => fa * fb,
                BinOp::Div => fa / fb,
                BinOp::Rem => fa % fb,
                _ => return None,
            };
            Some(Expr::Float(v, span))
        }
        (Expr::Bool(a, _), Expr::Bool(b, _)) => match op {
            BinOp::And => Some(Expr::Bool(*a && *b, span)),
            BinOp::Or => Some(Expr::Bool(*a || *b, span)),
            BinOp::Eq => Some(Expr::Bool(a == b, span)),
            BinOp::Ne => Some(Expr::Bool(a != b, span)),
            _ => None,
        },
        (Expr::String(a, _), Expr::String(b, _)) if matches!(op, BinOp::Add) => {
            let sa = interner.resolve(*a).to_owned();
            let sb = interner.resolve(*b).to_owned();
            let fused = interner.intern(&(sa + &sb));
            meta.stats.folds += 1;
            Some(Expr::String(fused, span))
        }
        _ => None,
    }
}

// ─── Bounds-check elimination ───────────────────────────────────────────────

struct Globals {
    names: HashSet<SymId>,
    /// `index`
    index: SymId,
}

/// How many indexing expressions each source range stands for: the body of a macro is there once
/// per use, and only some of them may be in a loop over the list.
#[derive(Default)]
struct Reads(HashMap<u64, u32>);

impl Rewrite for Reads {
    fn expr(&mut self, expr: &mut Expr) {
        if let Expr::Index { span, .. } = expr {
            *self
                .0
                .entry(super_frontend::meta::span_key(*span))
                .or_default() += 1;
        }
        walk_expr(self, expr);
    }
}

impl Reads {
    fn item(&mut self, item: &mut Item) {
        match item {
            Item::Function(f) => walk_function(self, f),
            Item::Struct(s) => s.methods.iter_mut().for_each(|m| walk_function(self, m)),
            Item::Sum(s) => s.methods.iter_mut().for_each(|m| walk_function(self, m)),
            Item::Test(t) => walk_block(self, &mut t.body),
            Item::Binding(b) => self.expr(&mut b.value),
            Item::State(s) => self.expr(&mut s.value),
            _ => {}
        }
    }
}

/// Inside `for xs { … }`, `xs[index]` is in range as long as nothing in the body can change `xs`
/// or rebind `index`. Anything this walk does not recognise keeps its check.
fn mark_bce_in_block(body: &Block, iter: &Expr, globals: &Globals, meta: &mut OptMeta) {
    let iter = match iter {
        Expr::Unary {
            op: UnOp::MutRef,
            expr,
            ..
        } => expr.as_ref(),
        e => e,
    };
    // An operator may be a method, which can change a list that belongs to the module.
    if let Expr::Ident(xs, _) = iter
        && !globals.names.contains(xs)
    {
        let mut spans = Vec::new();
        if bce_block(body, *xs, globals.index, &mut spans) {
            for span in spans {
                if meta
                    .unchecked_index
                    .insert(super_frontend::meta::span_key(span))
                {
                    meta.stats.bce_elided += 1;
                }
            }
        }
    }
}

fn bce_block(block: &Block, xs: SymId, at: SymId, spans: &mut Vec<super_core::Span>) -> bool {
    block.stmts.iter().all(|s| match s {
        Stmt::Expr(e) => bce_expr(e, xs, at, spans),
        Stmt::Binding(b) => b.name != xs && b.name != at && bce_expr(&b.value, xs, at, spans),
        _ => false,
    })
}

fn bce_expr(expr: &Expr, xs: SymId, at: SymId, spans: &mut Vec<super_core::Span>) -> bool {
    match expr {
        Expr::Int(..)
        | Expr::Float(..)
        | Expr::Bool(..)
        | Expr::Ident(..)
        | Expr::It(_)
        | Expr::IndexIdent(_) => true,
        Expr::Index { base, index, span } => {
            if matches!(base.as_ref(), Expr::Ident(n, _) if *n == xs)
                && matches!(index.as_ref(), Expr::IndexIdent(_))
            {
                spans.push(*span);
            }
            bce_expr(base, xs, at, spans) && bce_expr(index, xs, at, spans)
        }
        Expr::Binary { left, right, .. } => {
            bce_expr(left, xs, at, spans) && bce_expr(right, xs, at, spans)
        }
        Expr::Unary { op, expr, .. } => {
            !(*op == UnOp::MutRef && matches!(expr.as_ref(), Expr::Ident(n, _) if *n == xs))
                && bce_expr(expr, xs, at, spans)
        }
        Expr::Field { base, .. } => bce_expr(base, xs, at, spans),
        Expr::Assign { target, value, .. } => {
            !matches!(target.as_ref(), Expr::Ident(n, _) if *n == xs || *n == at)
                && !matches!(target.as_ref(), Expr::IndexIdent(_))
                && bce_expr(target, xs, at, spans)
                && bce_expr(value, xs, at, spans)
        }
        _ => false,
    }
}

// ─── Peephole, jump-relocation compaction ───────────────────────────────────

/// Optimization pipeline on a finished chunk:
/// 1. Fuse immediates / identity moves (leave `Nop` placeholders)
/// 2. Strip every `Nop` via an `old_ip → new_ip` relocation table that patches
///    jumps, `LoopStep`, function/test entries, and opt-note sites
pub fn peephole(chunk: &mut Chunk) -> OptStats {
    let mut stats = OptStats::default();
    if chunk.ops.is_empty() {
        compute_live_intervals(chunk);
        return stats;
    }

    forget_unread_copies(chunk);
    fuse_in_place(chunk, &mut stats);

    let stripped = strip_nops_with_relocation(chunk);
    stats.jump_chains = stripped.jump_chains;
    stats.moves_elided += stripped.moves_elided;

    debug_assert!(
        !chunk.ops.iter().any(|o| matches!(o, Op::Nop)),
        "Nop must not survive strip_nops_with_relocation"
    );

    compute_live_intervals(chunk);
    stats
}

/// For every op, whether some jump lands on it.
fn jump_targets(chunk: &Chunk) -> Vec<bool> {
    let mut landed = vec![false; chunk.ops.len() + 1];
    for target in chunk.ops.iter().filter_map(Op::jump_target) {
        if let Some(at) = landed.get_mut(target as usize) {
            *at = true;
        }
    }
    landed
}

/// An assignment is an expression, so it leaves a copy of what it stored: `Dup; StoreLocal`. As a
/// statement (`out += line`, also at the end of an `if`) nobody reads that copy, and it is
/// expensive: with two holders, the next `out += line` has to copy the whole text.
///
/// Where control goes from the store to the `Pop` of the copy over nothing but jumps, neither
/// happens: the path jumps behind the `Pop`, which other paths may still need.
fn forget_unread_copies(chunk: &mut Chunk) {
    let landed = jump_targets(chunk);
    for at in 0..chunk.ops.len().saturating_sub(2) {
        let store = &chunk.ops[at + 1];
        if !matches!(chunk.ops[at], Op::Dup)
            || !matches!(store, Op::StoreLocal(_) | Op::StoreGlobal(_))
            || landed[at + 1]
        {
            continue;
        }
        let mut end = at + 2;
        // Every jump leads forward here; the bound only stops a chunk that is not well formed.
        for _ in 0..64 {
            match chunk.ops.get(end) {
                Some(Op::Jump(to)) => end = *to as usize,
                _ => break,
            }
        }
        if !matches!(chunk.ops.get(end), Some(Op::Pop)) {
            continue;
        }
        let behind = Op::Jump(end as u32 + 1);
        if end != at + 2 {
            chunk.ops[at] = Op::Nop;
            if landed[at + 2] {
                chunk.ops.swap(at, at + 1);
                chunk.ops[at + 1] = behind;
            } else {
                chunk.ops[at + 2] = behind;
            }
        } else if landed[end] {
            chunk.ops.swap(at, at + 1);
            chunk.ops[at + 1] = behind;
        } else {
            chunk.ops[at] = Op::Nop;
            chunk.ops[end] = Op::Nop;
        }
    }
}

fn fuse_in_place(chunk: &mut Chunk, stats: &mut OptStats) {
    let n = chunk.ops.len();
    // Fusing removes jumps and never adds a target.
    let landed = jump_targets(chunk);
    for i in 0..n.saturating_sub(1) {
        if let Op::Move(a, b) = chunk.ops[i]
            && a == b
        {
            chunk.ops[i] = Op::Nop;
            stats.moves_elided += 1;
            continue;
        }
        // Elide `LoadLocal(r); StoreLocal(r)` only when neither op is a jump
        // target — otherwise we delete the store that ternary/if merge jumps to
        // (`x = cond ? a : x` leaves `LoadLocal(x); StoreLocal(x)` on the else edge).
        if let (Op::LoadLocal(a), Op::StoreLocal(b)) = (&chunk.ops[i], &chunk.ops[i + 1])
            && *a == *b
            && !landed[i]
            && !landed[i + 1]
        {
            chunk.ops[i] = Op::Nop;
            chunk.ops[i + 1] = Op::Nop;
            stats.moves_elided += 1;
            continue;
        }
        // Fusing into op i+1 is unsound when i+1 is a merge point: the other edge
        // (`a + (if c { 1 } else { 0 })`) arrives there without op i's push.
        let next_is_target = landed[i + 1];
        if let Op::LoadConst(ci) = chunk.ops[i]
            && !next_is_target
            && let Some(Value::Int(imm)) = chunk.consts.get(ci as usize).cloned()
        {
            let left_hides_display = i > 0
                && match &chunk.ops[i - 1] {
                    // A string or a trait method is on the left. Folding the
                    // right-hand constant into AddImm would skip Display.
                    Op::LoadConst(left) => matches!(
                        chunk.consts.get(*left as usize),
                        Some(
                            Value::Str(_) | Value::Array(_) | Value::Map(_) | Value::Struct { .. }
                        )
                    ),
                    Op::Call(_, _)
                    | Op::CallMut(_, _, _)
                    | Op::CallHost(_, _)
                    | Op::CallValue(_) => true,
                    _ => false,
                };
            let fused = match chunk.ops[i + 1] {
                Op::Add if !left_hides_display && (0..=64).contains(&imm) => Some(Op::AddImm(imm)),
                Op::Sub if !left_hides_display && (0..=64).contains(&imm) => Some(Op::SubImm(imm)),
                // Not a shift: the left operand may be a float.
                Op::Mul if !left_hides_display && (0..=64).contains(&imm) => Some(Op::MulImm(imm)),
                _ => None,
            };
            if let Some(op) = fused {
                let detail = format!("{op:?}");
                chunk.ops[i] = Op::Nop;
                chunk.ops[i + 1] = op;
                chunk.note(i as u32 + 1, OptNoteKind::Fused, detail);
                stats.peephole_fused += 1;
            }
        }
        // Safe compare+branch: only `cmp; JumpIfTrue` (no Ensure skip-Jump).
        let fused_j = match (&chunk.ops[i], &chunk.ops[i + 1]) {
            (Op::Lt, Op::JumpIfTrue(t)) => Some(Op::JumpIfLt(*t)),
            (Op::Ge, Op::JumpIfTrue(t)) => Some(Op::JumpIfGe(*t)),
            (Op::Eq, Op::JumpIfTrue(t)) => Some(Op::JumpIfEq(*t)),
            (Op::Ne, Op::JumpIfTrue(t)) => Some(Op::JumpIfNe(*t)),
            _ => None,
        };
        if let Some(op) = fused_j
            && !next_is_target
        {
            chunk.ops[i] = Op::Nop;
            chunk.ops[i + 1] = op;
            chunk.note(i as u32 + 1, OptNoteKind::Fused, "compare+branch");
            stats.peephole_fused += 1;
        }
    }
}

/// Build `old_ip → new_ip`, patch every absolute target in the chunk, drop Nops.
fn strip_nops_with_relocation(chunk: &mut Chunk) -> OptStats {
    let stats = OptStats::default();
    let n = chunk.ops.len();
    if n == 0 {
        return stats;
    }

    let mut keep = vec![true; n];
    for (i, op) in chunk.ops.iter().enumerate() {
        if matches!(op, Op::Nop) {
            keep[i] = false;
        }
    }
    if keep.iter().all(|&k| k) {
        return stats;
    }

    // First pass: new index of each kept instruction.
    let mut new_index = vec![0u32; n];
    let mut out: Vec<Op> = Vec::with_capacity(keep.iter().filter(|k| **k).count());
    for (old, &k) in keep.iter().enumerate() {
        new_index[old] = out.len() as u32;
        if k {
            out.push(chunk.ops[old].clone());
        }
    }
    let end = out.len() as u32;
    // Deleted sites relocate to the next live instruction (or end).
    for old in 0..n {
        if !keep[old] {
            let mut j = old + 1;
            while j < n && !keep[j] {
                j += 1;
            }
            new_index[old] = if j < n { new_index[j] } else { end };
        }
    }

    for op in &mut out {
        remap_op_jumps(op, &new_index, end);
    }

    // Function / test entry points and opt-note sites.
    for f in &mut chunk.functions {
        f.entry = map_ip(f.entry, &new_index, end);
        for (lo, hi) in &mut f.live_intervals {
            *lo = map_ip(*lo, &new_index, end);
            *hi = map_ip(*hi, &new_index, end);
        }
    }
    for t in &mut chunk.tests {
        t.entry = map_ip(t.entry, &new_index, end);
    }
    for note in &mut chunk.opt_notes {
        note.at = map_ip(note.at, &new_index, end);
    }
    for (pc, _) in &mut chunk.spans {
        *pc = map_ip(*pc, &new_index, end);
    }
    chunk
        .reports
        .retain(|pc| keep.get(*pc as usize) == Some(&true));
    for pc in &mut chunk.reports {
        *pc = map_ip(*pc, &new_index, end);
    }
    for pc in &mut chunk.open_stores {
        *pc = map_ip(*pc, &new_index, end);
    }
    // Escape-analysis birth tags must track Make* ops across Nop compaction.
    for (pc, _) in &mut chunk.escape_birth {
        *pc = map_ip(*pc, &new_index, end);
    }

    chunk.ops = out;
    stats
}

#[inline]
fn map_ip(ip: u32, new_index: &[u32], end: u32) -> u32 {
    let i = ip as usize;
    if i < new_index.len() {
        new_index[i]
    } else {
        end
    }
}

fn remap_op_jumps(op: &mut Op, new_index: &[u32], end: u32) {
    if let Some(target) = op.jump_target_mut() {
        *target = map_ip(*target, new_index, end);
    }
}

fn compute_live_intervals(chunk: &mut Chunk) {
    let n = chunk.ops.len() as u32;
    for fi in 0..chunk.functions.len() {
        let entry = chunk.functions[fi].entry;
        let end = chunk.functions.get(fi + 1).map(|f| f.entry).unwrap_or(n);
        let local_count = chunk.functions[fi].local_count as usize;
        let mut intervals = vec![(entry, entry); local_count];
        for (pc, op) in chunk.ops.iter().enumerate() {
            let pc = pc as u32;
            if pc < entry || pc >= end {
                continue;
            }
            let touch = |intervals: &mut [(u32, u32)], slot: u16| {
                let s = slot as usize;
                if s < intervals.len() {
                    if intervals[s].0 == intervals[s].1 && intervals[s].0 == entry {
                        intervals[s] = (pc, pc + 1);
                    } else {
                        intervals[s].1 = pc + 1;
                    }
                }
            };
            match op {
                Op::LoadLocal(s) | Op::StoreLocal(s) | Op::Release(s) => touch(&mut intervals, *s),
                Op::Move(a, b) => {
                    touch(&mut intervals, *a);
                    touch(&mut intervals, *b);
                }
                Op::LoopStep { counter, limit, .. } => {
                    touch(&mut intervals, *counter);
                    touch(&mut intervals, *limit);
                }
                Op::CallMut(_, _, wb_id) => {
                    if let Some(wbs) = chunk.mut_writebacks.get(*wb_id as usize) {
                        for (slot, _) in wbs {
                            touch(&mut intervals, *slot);
                        }
                    }
                }
                _ => {}
            }
        }
        chunk.functions[fi].live_intervals = intervals;
    }
}

// ─── Disassembly ────────────────────────────────────────────────────────────

/// Format a chunk as annotated bytecode for `super disasm`.
pub fn disassemble(chunk: &Chunk, interner: &Interner, typed: Option<&TypedModule>) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "; Super bytecode — {} ops, {} consts, {} functions\n",
        chunk.ops.len(),
        chunk.consts.len(),
        chunk.functions.len()
    ));
    if !chunk.opt_notes.is_empty() {
        out.push_str(&format!("; optimizer notes: {}\n", chunk.opt_notes.len()));
    }
    for (fi, f) in chunk.functions.iter().enumerate() {
        let name = interner.resolve(f.name);
        let owner = f
            .owner
            .map(|o| interner.resolve(o).to_owned())
            .unwrap_or_default();
        let q = if owner.is_empty() {
            name.to_owned()
        } else {
            format!("{owner}.{name}")
        };
        out.push_str(&format!(
            "\nfn[{fi}] {q} arity={} locals={} entry=@{}\n",
            f.arity, f.local_count, f.entry
        ));
        for (slot, (lo, hi)) in f.live_intervals.iter().enumerate() {
            if lo != hi {
                out.push_str(&format!("  ; r{slot} live [{lo}, {hi})\n"));
            }
        }
        if let Some(t) = typed
            && let Some(owner) = f.owner
            && let Some(tid) = t.structs.get(&owner)
            && let TypeKind::Struct { fields, size, .. } = t.types.get_type(*tid)
        {
            out.push_str(&format!("  ; C-ABI sizeof={} bytes\n", size));
            for fl in fields {
                out.push_str(&format!(
                    "  ;   .{} @+{}\n",
                    interner.resolve(fl.name),
                    fl.offset
                ));
            }
        }
    }
    out.push('\n');
    for (pc, op) in chunk.ops.iter().enumerate() {
        for n in chunk.opt_notes.iter().filter(|n| n.at as usize == pc) {
            out.push_str(&format!("  ; {:?}: {}\n", n.kind, n.detail));
        }
        out.push_str(&format!("{pc:04}  {}\n", format_op(op, chunk, interner)));
    }
    // A text among the constants may be the name of a type.
    let out = out.replace("\\u{e000}", "\u{E000}");
    super_core::names::plain(&out).into_owned()
}

fn format_op(op: &Op, chunk: &Chunk, interner: &Interner) -> String {
    match op {
        Op::LoadConst(i) => format!(
            "LoadConst[{i}] ; {:?}",
            chunk.consts.get(*i as usize).unwrap_or(&Value::Null)
        ),
        Op::LoadLocal(s) => format!("LoadLocal r{s}"),
        Op::TakeLocal(s) => format!("TakeLocal r{s}"),
        Op::TakeField(s, f) => format!("TakeField r{s}.{}", interner.resolve(*f)),
        Op::PlaceTake(at) => format!("PlaceTake #{at}"),
        Op::PlaceSet(at, popped) => format!("PlaceSet #{at} operands={popped}"),
        Op::PlaceSetIt(at) => format!("PlaceSetIt #{at}"),
        Op::TakeGlobal(g) => format!("TakeGlobal {}", interner.resolve(*g)),
        Op::TakeGlobalField(g, f) => {
            format!(
                "TakeGlobalField {}.{}",
                interner.resolve(*g),
                interner.resolve(*f)
            )
        }
        Op::StoreLocal(s) => format!("StoreLocal r{s}"),
        Op::Release(s) => format!("Release r{s}"),
        Op::Move(d, s) => format!("Move r{d}, r{s}"),
        Op::LoadGlobal(s) => format!("LoadGlobal {}", interner.resolve(*s)),
        Op::StoreGlobal(s) => format!("StoreGlobal {}", interner.resolve(*s)),
        Op::Add => "Add".into(),
        Op::Sub => "Sub".into(),
        Op::Mul => "Mul".into(),
        Op::Div => "Div".into(),
        Op::Rem => "Rem".into(),
        Op::AddImm(v) => format!("AddImm {v}"),
        Op::SubImm(v) => format!("SubImm {v}"),
        Op::MulImm(v) => format!("MulImm {v}"),
        Op::Neg => "Neg".into(),
        Op::ToFloat => "ToFloat".into(),
        Op::Hold(held, absent) => format!("Hold {held:?} {absent}"),
        Op::Not => "Not".into(),
        Op::Eq => "Eq".into(),
        Op::Ne => "Ne".into(),
        Op::Lt => "Lt".into(),
        Op::Le => "Le".into(),
        Op::Gt => "Gt".into(),
        Op::Ge => "Ge".into(),
        Op::And => "And".into(),
        Op::OrLog => "OrLog".into(),
        Op::BitAnd => "BitAnd".into(),
        Op::BitOr => "BitOr".into(),
        Op::BitXor => "BitXor".into(),
        Op::Shl => "Shl".into(),
        Op::Shr => "Shr".into(),
        Op::UShr => "UShr".into(),
        Op::BitNot => "BitNot".into(),
        Op::Jump(t) => format!("Jump @{t}"),
        Op::JumpIfFalse(t) => format!("JumpIfFalse @{t}"),
        Op::JumpIfTrue(t) => format!("JumpIfTrue @{t}"),
        Op::JumpIfLt(t) => format!("JumpIfLt @{t}"),
        Op::JumpIfGe(t) => format!("JumpIfGe @{t}"),
        Op::JumpIfEq(t) => format!("JumpIfEq @{t}"),
        Op::JumpIfNe(t) => format!("JumpIfNe @{t}"),
        Op::Call(i, a) => format!("Call fn[{i}] arity={a}"),
        Op::CallMut(i, a, wb) => format!("CallMut fn[{i}] arity={a} wb_id={wb}"),
        Op::CallHost(s, a) => format!("CallHost {} arity={a}", interner.resolve(*s)),
        Op::BeginDrop => "BeginDrop".into(),
        Op::Return => "Return".into(),
        Op::Pop => "Pop".into(),
        Op::Dup => "Dup".into(),
        Op::GetField(f) => format!("GetField .{}", interner.resolve(*f)),
        Op::SetField(f) => format!("SetField .{}", interner.resolve(*f)),
        Op::IndexGet => "IndexGet".into(),
        Op::IndexSet => "IndexSet".into(),
        Op::LoadSliceUnchecked => "LoadSliceUnchecked".into(),
        Op::StoreSliceUnchecked => "StoreSliceUnchecked".into(),
        Op::LoopStep {
            counter,
            limit,
            body,
        } => format!("LoopStep r{counter} < r{limit} -> @{body}"),
        Op::IterBegin => "IterBegin".into(),
        Op::IterPop => "IterPop".into(),
        Op::IterNext(t) => format!("IterNext done=@{t}"),
        Op::MakeArray(n) => format!("MakeArray {n}"),
        Op::MakeMap(n) => format!("MakeMap {n}"),
        Op::MakeStruct(name, n) => format!(
            "MakeStruct {} fields={n}",
            name.map(|s| interner.resolve(s).to_owned())
                .unwrap_or_else(|| "_".into())
        ),
        Op::MakeSum {
            name,
            variant,
            tag,
            n_fields,
        } => format!(
            "MakeSum {}.{} tag={tag} fields={n_fields}",
            interner.resolve(*name),
            interner.resolve(*variant)
        ),
        Op::IsVariant(tag) => format!("IsVariant tag={tag}"),
        Op::SumTag => "SumTag".into(),
        Op::MakeRange => "MakeRange".into(),
        Op::PushIt => "PushIt".into(),
        Op::PushIndex => "PushIndex".into(),
        Op::IterSetIt => "IterSetIt".into(),
        Op::OrElse => "OrElse".into(),
        Op::IsAbsent => "IsAbsent".into(),
        Op::IsFn => "IsFn".into(),
        Op::Fail => "Fail".into(),
        Op::Panic => "Panic".into(),
        Op::AssertEq => "AssertEq".into(),
        Op::ClaimBegin => "ClaimBegin".into(),
        Op::LookBegin => "LookBegin".into(),
        Op::LookEnd => "LookEnd".into(),
        Op::Invariant(c) => format!("Invariant #{c}"),
        Op::Decreases => "Decreases".into(),
        Op::ClaimEnd(t) => format!("ClaimEnd → {t}"),
        Op::Print => "Print".into(),
        Op::Nop => "Nop".into(),
        Op::Halt => "Halt".into(),
        Op::ScopeEnter => "ScopeEnter".into(),
        Op::ScopeExit => "ScopeExit".into(),
        Op::Spawn(i) => format!("Spawn fn[{i}]"),
        Op::Await => "Await".into(),
        Op::ChanNew => "ChanNew".into(),
        Op::ChanSend => "ChanSend".into(),
        Op::ChanTrySend => "ChanTrySend".into(),
        Op::ChanRecv => "ChanRecv".into(),
        Op::ChanClose => "ChanClose".into(),
        Op::ChanTryRecv => "ChanTryRecv".into(),
        Op::SharedNew => "SharedNew".into(),
        Op::SharedLoad => "SharedLoad".into(),
        Op::SharedAdd => "SharedAdd".into(),
        Op::MakeDuration(u) => format!("MakeDuration unit={u}"),
        Op::ParEachBegin(t) => format!("ParEachBegin @{t}"),
        Op::SelectWhen(n) => format!("SelectWhen arms={n}"),
        Op::MakeFn(i) => format!("MakeFn {i}"),
        Op::MakeClosure(i, n) => format!("MakeClosure {i} caps={n}"),
        Op::CallValue(a) => format!("CallValue arity={a}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super_core::{Diagnostics, SourceFile};
    use super_frontend::{Lexer, Parser, SemanticAnalyzer};

    fn parse_opt(src: &str) -> (Module, OptMeta) {
        let source = SourceFile::new("t.sr", src);
        let mut interner = Interner::new();
        let mut diags = Diagnostics::new();
        let tokens = Lexer::new(&source.text, &mut interner, &mut diags).tokenize();
        let mut module =
            Parser::new(&tokens, &source.text, &mut interner, &mut diags).parse_module();
        let typed = SemanticAnalyzer::new(&mut interner, &mut diags).analyze(&module);
        let meta = optimize_module(&mut module, &typed, &mut interner);
        (module, meta)
    }

    #[test]
    fn folds_arithmetic_and_dead_branch() {
        let mut interner = Interner::new();
        let mut meta = OptMeta::default();
        let span = Span::default();
        let e = Expr::Binary {
            op: BinOp::Add,
            left: Box::new(Expr::Int(1, span)),
            right: Box::new(Expr::Binary {
                op: BinOp::Mul,
                left: Box::new(Expr::Int(2, span)),
                right: Box::new(Expr::Int(3, span)),
                span,
            }),
            span,
        };
        let folded = fold_expr(e, &mut interner, &mut meta);
        assert!(matches!(folded, Expr::Int(7, _)));
        assert!(meta.stats.folds >= 1);

        let dead = fold_expr(
            Expr::If {
                cond: Box::new(Expr::Bool(false, span)),
                then_block: Block {
                    stmts: vec![],
                    span,
                },
                else_block: Some(Block {
                    stmts: vec![Stmt::Expr(Expr::Int(1, span))],
                    span,
                }),
                span,
            },
            &mut interner,
            &mut meta,
        );
        assert!(meta.stats.dead_branches >= 1);
        let _ = dead;

        let (module, _) = parse_opt("main() { x = 1 }\n");
        let _ = module;
    }

    #[test]
    fn peephole_fuses_add_imm() {
        let mut chunk = Chunk::default();
        let c = chunk.add_const(Value::Int(5));
        chunk.push(Op::LoadLocal(0));
        chunk.push(Op::LoadConst(c));
        chunk.push(Op::Add);
        chunk.push(Op::Halt);
        let stats = peephole(&mut chunk);
        assert!(stats.peephole_fused >= 1);
        assert!(chunk.ops.iter().any(|o| matches!(o, Op::AddImm(5))));
        assert!(
            !chunk.ops.iter().any(|o| matches!(o, Op::Nop)),
            "compaction must strip all Nops"
        );
    }

    #[test]
    fn peephole_never_fuses_into_a_merge_point() {
        // 10 + (if c { 1 } else { 0 }): the then-edge jumps straight to `Add`.
        let mut chunk = Chunk::default();
        let ten = chunk.add_const(Value::Int(10));
        let one = chunk.add_const(Value::Int(1));
        let zero = chunk.add_const(Value::Int(0));
        chunk.push(Op::LoadConst(ten)); // 0
        chunk.push(Op::LoadLocal(0)); // 1
        chunk.push(Op::JumpIfFalse(5)); // 2
        chunk.push(Op::LoadConst(one)); // 3
        chunk.push(Op::Jump(6)); // 4
        chunk.push(Op::LoadConst(zero)); // 5
        chunk.push(Op::Add); // 6 ← merge
        chunk.push(Op::Halt);
        peephole(&mut chunk);
        assert!(
            !chunk.ops.iter().any(|o| matches!(o, Op::AddImm(_))),
            "{:?}",
            chunk.ops
        );
        assert!(chunk.ops.iter().any(|o| matches!(o, Op::Add)));
    }

    #[test]
    fn peephole_never_fuses_compare_into_a_merge_point() {
        let mut chunk = Chunk::default();
        chunk.push(Op::LoadLocal(0)); // 0
        chunk.push(Op::JumpIfFalse(4)); // 1
        chunk.push(Op::LoadLocal(1)); // 2
        chunk.push(Op::LoadLocal(2)); // 3
        chunk.push(Op::Lt); // 4
        chunk.push(Op::JumpIfTrue(7)); // 5 ← merge
        chunk.push(Op::Jump(1)); // 6 (unused shape filler)
        chunk.push(Op::Halt); // 7
        chunk.ops[1] = Op::JumpIfFalse(5);
        peephole(&mut chunk);
        assert!(
            !chunk.ops.iter().any(|o| matches!(o, Op::JumpIfLt(_))),
            "{:?}",
            chunk.ops
        );
    }

    #[test]
    fn peephole_fuses_a_multiply_by_a_constant() {
        let mut chunk = Chunk::default();
        let c = chunk.add_const(Value::Int(8));
        chunk.push(Op::LoadLocal(0));
        chunk.push(Op::LoadConst(c));
        chunk.push(Op::Mul);
        chunk.push(Op::Halt);
        let stats = peephole(&mut chunk);
        assert!(stats.peephole_fused >= 1);
        assert!(chunk.ops.iter().any(|o| matches!(o, Op::MulImm(8))));
        assert!(!chunk.ops.iter().any(|o| matches!(o, Op::Nop)));
    }

    #[test]
    fn jump_if_lt_opcode_roundtrips() {
        let mut chunk = Chunk::default();
        chunk.push(Op::LoadLocal(0));
        chunk.push(Op::LoadLocal(1));
        chunk.push(Op::JumpIfLt(4));
        chunk.push(Op::Halt);
        let _ = peephole(&mut chunk);
        assert!(chunk.ops.iter().any(|o| matches!(o, Op::JumpIfLt(4))));
        assert!(!chunk.ops.iter().any(|o| matches!(o, Op::Nop)));
    }

    #[test]
    fn strip_nops_relocates_jump_targets() {
        let mut chunk = Chunk::default();
        // 0: Nop, 1: Jump(3), 2: Nop, 3: Halt  → after strip: Jump(1), Halt
        chunk.push(Op::Nop);
        chunk.push(Op::Jump(3));
        chunk.push(Op::Nop);
        chunk.push(Op::Halt);
        let mut interner = Interner::default();
        let name = interner.intern("entry");
        chunk.functions.push(crate::bytecode::FunctionChunk {
            name,
            owner: None,
            arity: 0,
            local_count: 0,
            entry: 3,
            param_names: vec![],
            mut_params: vec![],
            always_inline: false,
            live_intervals: vec![],
            param_tags: vec![],
            row_params: vec![],
            local_tags: vec![],
            ret_tag: crate::bytecode::CTag::Dyn,
            drops: false,
            captures: None,
        });
        let _ = peephole(&mut chunk);
        assert_eq!(chunk.ops.len(), 2);
        assert!(matches!(chunk.ops[0], Op::Jump(1)));
        assert!(matches!(chunk.ops[1], Op::Halt));
        assert_eq!(chunk.functions[0].entry, 1);
    }

    #[test]
    fn ternary_self_assign_keeps_store() {
        // Else edge is `LoadLocal(x); StoreLocal(x)` and StoreLocal is a jump target —
        // peep must NOT delete it or the then-value is dropped.
        let mut chunk = Chunk::default();
        // 0: LoadConst true
        // 1: JumpIfFalse 4
        // 2: LoadLocal 1
        // 3: Jump 5
        // 4: LoadLocal 0
        // 5: StoreLocal 0
        // 6: Halt
        let c = chunk.add_const(Value::Bool(true));
        chunk.push(Op::LoadConst(c));
        chunk.push(Op::JumpIfFalse(4));
        chunk.push(Op::LoadLocal(1));
        chunk.push(Op::Jump(5));
        chunk.push(Op::LoadLocal(0));
        chunk.push(Op::StoreLocal(0));
        chunk.push(Op::Halt);
        let _ = peephole(&mut chunk);
        assert!(
            chunk.ops.iter().any(|o| matches!(o, Op::StoreLocal(0))),
            "StoreLocal(0) must survive peep: {:?}",
            chunk.ops
        );
        assert!(
            chunk.ops.iter().any(|o| matches!(o, Op::LoadLocal(1))),
            "then-branch LoadLocal(1) must survive: {:?}",
            chunk.ops
        );
    }

    #[test]
    fn loop_indices_keep_their_bounds_check() {
        // `for 0..limit { xs[it] = xs[it] }`: nothing relates `limit` to the length of `xs`.
        let mut chunk = Chunk::default();
        for op in [
            Op::LoadLocal(0),
            Op::LoadLocal(1),
            Op::LoadLocal(0),
            Op::LoadLocal(1),
            Op::IndexGet,
            Op::IndexSet,
            Op::StoreLocal(0),
            Op::LoopStep {
                counter: 1,
                limit: 2,
                body: 0,
            },
            Op::Halt,
        ] {
            chunk.push(op);
        }
        peephole(&mut chunk);
        let has = |want: fn(&Op) -> bool| chunk.ops.iter().any(want);
        assert!(has(|o| matches!(o, Op::IndexGet)) && has(|o| matches!(o, Op::IndexSet)));
        assert!(!has(|o| matches!(
            o,
            Op::LoadSliceUnchecked | Op::StoreSliceUnchecked
        )));
    }
}

#[cfg(test)]
mod escape_route_tests {
    use super::*;
    use super_core::{Diagnostics, SourceFile};
    use super_frontend::{Lexer, Parser, SemanticAnalyzer};

    #[test]
    fn route_handler_lambda_records_are_sites() {
        let src = r#"
+g_escape = 0
App = {
    get(@self, path: str, h) : App { self }
}
main() {
    app = App{}
    app = @app.get("/h", |_req| {
        a = {ok: true, service: "x"}
        a
    })
    app = @app.post("/a", |req| {
        items = [{id: 1}, {id: 2}]
        payload = {ok: true, items}
        escaped = {note: "e"}
        g_escape = 1
        payload
    })
}
"#;
        // Minimal parse without full http — use get/post Pipeline shape only.
        let source = SourceFile::new("t.sr", src);
        let mut interner = Interner::new();
        let mut diags = Diagnostics::new();
        let tokens = Lexer::new(&source.text, &mut interner, &mut diags).tokenize();
        let mut module =
            Parser::new(&tokens, &source.text, &mut interner, &mut diags).parse_module();
        assert!(!diags.has_errors(), "{:?}", diags);
        let typed = SemanticAnalyzer::new(&mut interner, &mut diags).analyze(&module);
        let meta = optimize_module(&mut module, &typed, &mut interner);
        assert!(
            meta.escape_summary.total() >= 3,
            "expected route sites, got {:?}",
            meta.escape_summary
        );
        assert!(meta.stats.escape_stay >= 1, "{:?}", meta.stats);
    }
}
