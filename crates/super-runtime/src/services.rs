//! Which services each function of a program uses, itself or through what it calls.
//!
//! A function answers for every function that it names: the ones it calls, and those that it hands
//! on, stores or returns as a value. Whoever calls such a value later answers for nothing, because
//! the one who made it already does. So the services of `main` are those of the whole program.
//! In the same way, whoever makes a value answers for what it does by itself: its `drop`, and the
//! `eq`, `cmp`, `display` and the like that others call without knowing its type.

use std::collections::{HashMap, HashSet, VecDeque};

use super_core::traits::{core_method, same_core_trait};
use super_core::{DiagnosticKind, Diagnostics, Interner, Span, SymId, err};
use super_frontend::ast::Module;
use super_frontend::sema::TypedModule;
use super_frontend::services::Services;

use crate::bytecode::{Chunk, Op};
use crate::compiler::Compiler;
use crate::drops::methods;
use crate::places::Root;
use crate::traits::bare_name;

/// What a dependency may use, by the `uses` of its entry in `Pod.toml`.
pub struct Grant<'a> {
    pub pod: String,
    pub services: Services,
    /// Whether a file of the program, by [`Span::file_index`], belongs to it.
    pub owns: Box<dyn Fn(u32) -> bool + 'a>,
}

/// What a program is held to.
#[derive(Default)]
pub struct Rules<'a> {
    pub grants: Vec<Grant<'a>>,
    /// Whether a file belongs to the standard library. Elsewhere, `host.…` is
    /// [`Services::NATIVE`]: nothing checks what such a call does with its arguments.
    pub library: Option<Box<dyn Fn(u32) -> bool + 'a>>,
}

/// One function, one test, or the code of the module itself.
struct Node {
    name: String,
    span: Span,
    /// Its own uses: the services, what does it, and where.
    own: Vec<(Services, String, usize)>,
    /// What it names, and where.
    names: Vec<(usize, usize)>,
    /// All services, also those of the others.
    all: Services,
}

pub struct Usage {
    nodes: Vec<Node>,
    functions: usize,
}

impl Usage {
    pub fn of(chunk: &Chunk, typed: &TypedModule, interner: &Interner, rules: &Rules) -> Self {
        let called = |name: SymId, owner: Option<SymId>| {
            let name = super_core::names::plain(interner.resolve(name)).into_owned();
            match owner {
                Some(owner) => format!(
                    "{}.{name}",
                    super_core::names::plain(interner.resolve(owner))
                ),
                None => name,
            }
        };
        let functions = chunk.functions.len();
        let mut begins = Vec::with_capacity(functions + chunk.tests.len() + 1);
        let mut names = Vec::with_capacity(functions + chunk.tests.len() + 1);
        for function in &chunk.functions {
            begins.push((function.entry as usize, names.len()));
            names.push(called(function.name, function.owner));
        }
        for test in &chunk.tests {
            begins.push((test.entry as usize, names.len()));
            names.push(format!("test \"{}\"", interner.resolve(test.name)));
        }
        let module = names.len();
        names.push("the module".to_owned());
        // The first op leads to the code of the module itself.
        if let Some(Op::Jump(start)) = chunk.ops.first() {
            begins.push((*start as usize, module));
        }
        begins.sort_unstable();
        let owner_at = |pc: usize| {
            let begun = begins.partition_point(|(entry, _)| *entry <= pc);
            begun.checked_sub(1).map_or(module, |i| begins[i].1)
        };
        let mut nodes: Vec<Node> = (names.into_iter())
            .map(|name| Node {
                name,
                span: Span::default(),
                own: Vec::new(),
                names: Vec::new(),
                all: Services::NONE,
            })
            .collect();

        // Calls that a file outside of the library writes with `host.`, as opposed to `print`.
        let raw: HashSet<Span> = match &rules.library {
            Some(library) => (chunk.host_calls.iter())
                .filter(|(_, _, written)| *written)
                .map(|(_, span, _)| *span)
                .filter(|span| !library(span.file_index()))
                .collect(),
            None => HashSet::new(),
        };
        let reports: HashSet<usize> = chunk.reports.iter().map(|pc| *pc as usize).collect();
        // What the values of a type do by themselves. `chunk.drops` is empty before the optimizer
        // has run, so this looks for the methods.
        let mut by_itself: HashMap<SymId, Vec<usize>> = HashMap::new();
        for (name, drop) in methods(chunk, interner, typed) {
            by_itself.entry(name).or_default().push(usize::from(drop));
        }
        // `__Own` calls the methods of values whose type is not known; see `core/own.sr`.
        let is_own = |name: SymId| interner.resolve(name) == "__Own";
        let through_own = |at: usize, f: usize| {
            let from = chunk.functions.get(at).and_then(|f| f.owner);
            let to = chunk.functions[f].owner;
            from.is_some_and(is_own) && !to.is_some_and(is_own)
        };
        let declares = |owner: SymId, method: SymId| {
            let asks = core_method(interner.resolve(method)).map(|(asks, _)| asks.name);
            let declared = typed.impls.get(&owner).into_iter().flatten();
            let mut declared = declared.map(|name| interner.resolve(*name));
            asks.is_some_and(|asks| declared.any(|name| same_core_trait(name, asks)))
        };
        for (pc, op) in chunk.ops.iter().enumerate() {
            if let Op::Call(f, _) | Op::CallMut(f, _, _) = op
                && let f = usize::from(*f)
                && through_own(owner_at(pc), f)
                && let Some(owner) = chunk.functions[f].owner
                && declares(owner, chunk.functions[f].name)
            {
                let own = by_itself.entry(owner).or_default();
                if !own.contains(&f) {
                    own.push(f);
                }
            }
        }
        // The functions that the first value of a module-level name brings with it.
        let mut held: HashMap<SymId, Vec<usize>> = HashMap::new();
        let mut made = Vec::new();
        let mut reads = Vec::new();
        for (pc, op) in chunk.ops.iter().enumerate() {
            let at = owner_at(pc);
            let span = chunk.span_at(pc);
            if nodes[at].span == Span::default()
                && let Some(span) = span
            {
                nodes[at].span = span;
            }
            match op {
                Op::Call(f, _) | Op::CallMut(f, _, _) if through_own(at, usize::from(*f)) => {}
                Op::Call(f, _) | Op::CallMut(f, _, _) | Op::Spawn(f) => {
                    nodes[at].names.push((usize::from(*f), pc));
                }
                Op::MakeFn(f) | Op::MakeClosure(f, _) => {
                    nodes[at].names.push((usize::from(*f), pc));
                    if at == module {
                        made.push(usize::from(*f));
                    }
                }
                Op::StoreGlobal(name) if at == module => {
                    held.entry(*name).or_default().append(&mut made);
                }
                Op::LoadGlobal(name) | Op::TakeGlobal(name) | Op::TakeGlobalField(name, ..) => {
                    reads.push((at, *name, pc));
                }
                Op::PlaceTake(place) => {
                    if let Root::Global(name) = chunk.places[*place as usize].root {
                        reads.push((at, name, pc));
                    }
                }
                Op::MakeStruct(Some(name), _) | Op::MakeSum { name, .. } => {
                    let own = by_itself.get(name).into_iter().flatten();
                    nodes[at].names.extend(own.map(|f| (*f, pc)));
                }
                Op::Print if reports.contains(&pc) => {}
                Op::Print => nodes[at]
                    .own
                    .push((Services::CONSOLE, "print".to_owned(), pc)),
                Op::CallHost(name, _) => {
                    let name = interner.resolve(*name);
                    let mut services = Services::of_host(bare_name(name));
                    if span.is_some_and(|span| raw.contains(&span)) {
                        services = services.and(Services::NATIVE);
                    }
                    if !services.is_empty() {
                        nodes[at].own.push((services, name.to_owned(), pc));
                    }
                }
                _ => {}
            }
        }
        for (at, name, pc) in reads {
            for f in held.get(&name).into_iter().flatten() {
                nodes[at].names.push((*f, pc));
            }
        }
        // Everything flows from the named to those that name it.
        let mut named_by = vec![Vec::new(); nodes.len()];
        for (at, node) in nodes.iter().enumerate() {
            for (f, _) in &node.names {
                named_by[*f].push(at);
            }
        }
        for node in &mut nodes {
            node.all = (node.own.iter()).fold(Services::NONE, |all, (own, _, _)| all.and(*own));
        }
        let mut todo: Vec<usize> = (0..nodes.len()).collect();
        while let Some(f) = todo.pop() {
            for &at in &named_by[f] {
                let all = nodes[at].all.and(nodes[f].all);
                if all != nodes[at].all {
                    nodes[at].all = all;
                    todo.push(at);
                }
            }
        }
        Self { nodes, functions }
    }

    /// The services of the function with this index in the chunk.
    pub fn of_function(&self, function: usize) -> Services {
        self.nodes[function].all
    }

    /// The services of the test with this index in the chunk.
    pub fn of_test(&self, test: usize) -> Services {
        self.nodes[self.functions + test].all
    }

    /// The services of everything that runs before `main` and the tests.
    pub fn of_module(&self) -> Services {
        self.nodes.last().map_or(Services::NONE, |node| node.all)
    }

    /// Where `from` begins to use `service`, and the names on the way to what does it.
    fn way(&self, from: usize, service: Services) -> Option<(usize, Vec<&str>)> {
        // The node, and where the way to it left `from`.
        let mut seen = HashSet::from([from]);
        let mut todo = VecDeque::from([(from, None, Vec::new())]);
        while let Some((at, left, way)) = todo.pop_front() {
            let node = &self.nodes[at];
            let own = |(own, _, _): &&(Services, String, usize)| service.beyond(*own).is_empty();
            if let Some((_, what, pc)) = node.own.iter().find(own) {
                let mut way = way;
                way.push(what.as_str());
                return Some((left.unwrap_or(*pc), way));
            }
            for (f, pc) in &node.names {
                let next = &self.nodes[*f];
                if service.beyond(next.all).is_empty() && seen.insert(*f) {
                    let mut way = way.clone();
                    // A closure has no name of its own.
                    if next.name.starts_with(|c: char| c.is_alphabetic()) {
                        way.push(next.name.as_str());
                    }
                    todo.push_back((*f, left.or(Some(*pc)), way));
                }
            }
        }
        None
    }
}

/// What each function of `module` uses: its name, its file by [`Span::file_index`], and its
/// services. Without tests and closures, in the order of the source.
pub fn of_module(
    module: &Module,
    typed: &TypedModule,
    interner: &mut Interner,
    rules: &Rules,
) -> Vec<(String, u32, Services)> {
    let chunk = Compiler::new(interner, typed, true).with_tests(module);
    let mut nodes = Usage::of(&chunk, typed, interner, rules).nodes;
    nodes.truncate(chunk.functions.len());
    nodes.retain(|node| {
        node.span != Span::default() && node.name.starts_with(|c: char| c.is_alphabetic())
    });
    nodes.sort_by_key(|node| (node.span.file_index(), node.span.lo));
    let nodes = nodes.into_iter();
    nodes
        .map(|node| (node.name, node.span.file_index(), node.all))
        .collect()
}

/// `a → b → c`, without the middle of a long one.
fn shown(way: &[&str]) -> String {
    let quoted = |names: &[&str]| {
        let names: Vec<_> = names.iter().map(|name| format!("`{name}`")).collect();
        names.join(" → ")
    };
    match way {
        [first @ .., a, b] if first.len() > 4 => {
            format!("{} → … → {}", quoted(&first[..3]), quoted(&[a, b]))
        }
        _ => quoted(way),
    }
}

/// Report every function that uses more than its `#uses(…)` names, and every dependency that uses
/// more than `Pod.toml` grants.
pub(crate) fn check(
    chunk: &Chunk,
    typed: &TypedModule,
    interner: &Interner,
    rules: &Rules,
    diagnostics: &mut Diagnostics,
) {
    if chunk.uses.is_empty() && rules.grants.is_empty() {
        return;
    }
    let usage = Usage::of(chunk, typed, interner, rules);
    for (function, allowed) in &chunk.uses {
        let node = &usage.nodes[usize::from(*function)];
        for service in node.all.beyond(*allowed).each() {
            let Some((pc, way)) = usage.way(usize::from(*function), service) else {
                continue;
            };
            let name = service.list();
            diagnostics.error_code_help(
                DiagnosticKind::Type,
                chunk.span_at(pc).unwrap_or(node.span),
                err::E0601,
                format!(
                    "`{}` uses `{name}`, but declares `#uses({})`",
                    node.name,
                    allowed.list()
                ),
                format!(
                    "{}; add `{name}` to `#uses`, or take what it gives as an argument",
                    shown(&way)
                ),
            );
        }
    }
    for grant in &rules.grants {
        let own =
            |node: &&Node| node.span != Span::default() && (grant.owns)(node.span.file_index());
        let nodes: Vec<usize> = (0..usage.functions)
            .filter(|at| own(&&usage.nodes[*at]))
            .collect();
        let all = (nodes.iter()).fold(Services::NONE, |all, at| all.and(usage.nodes[*at].all));
        for service in all.beyond(grant.services).each() {
            let ways = nodes.iter().filter(|at| {
                let all = usage.nodes[**at].all;
                service.beyond(all).is_empty()
            });
            let ways = ways.filter_map(|at| Some((*at, usage.way(*at, service)?)));
            let Some((at, (pc, way))) = ways.min_by_key(|(_, (_, way))| way.len()) else {
                continue;
            };
            let granted = grant.services.and(all);
            let granted: Vec<_> = granted.names().map(|name| format!("\"{name}\"")).collect();
            diagnostics.error_code_help(
                DiagnosticKind::Type,
                chunk.span_at(pc).unwrap_or(usage.nodes[at].span),
                err::E0601,
                format!(
                    "the pod `{}` uses `{}`, which `Pod.toml` does not grant it",
                    grant.pod,
                    service.list()
                ),
                format!(
                    "`{}` → {}; if you want that, write `uses = [{}]` at `{}` in `[dependencies]`",
                    usage.nodes[at].name,
                    shown(&way),
                    granted.join(", "),
                    grant.pod
                ),
            );
        }
    }
}
