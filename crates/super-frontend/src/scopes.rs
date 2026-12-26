//! Which definition a name means, in a program of several files.
//!
//! The files of a program are merged into one list of items, but each file sees its own names:
//! what it defines itself, then what it imports, then what those imports pass on. This pass runs
//! right after the merge. Where two files define the same name, all but one of the definitions
//! get a name of their own (`helper` + [`SCOPE_MARK`] + a number), and every reference is changed
//! to the definition its file can see. Everything after it can treat names as global.
//!
//! A name that is private to another file is an error here, and so is one that two imports
//! export.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use super_core::names::SCOPE_MARK;
use super_core::{DiagnosticKind, Diagnostics, Interner, Span, SymId, err};

use crate::ast::*;
use crate::token::{Token, TokenKind};

/// One `use` of one module.
#[derive(Clone, Debug)]
pub(crate) struct Import {
    pub path: PathBuf,
    /// The name the module goes by in the importing file.
    pub namespace: Option<SymId>,
    /// `use a.{b, c}`: only these.
    pub selectors: Option<Vec<SymId>>,
    /// `use a.{b as c}`: exported name, then local name.
    pub renames: Vec<(SymId, SymId)>,
    /// `+use a`: the importing file exports it too.
    pub exported: bool,
}

/// The files of a program and what each one imports.
#[derive(Clone, Debug, Default)]
pub(crate) struct Graph {
    /// The module that the file with this index belongs to. A law file belongs to the module
    /// it is about, and a file read twice belongs to one module.
    pub modules: Vec<PathBuf>,
    pub imports: HashMap<PathBuf, Vec<Import>>,
}

/// Names that mean something else in a file than their spelling says:
/// `(file, name)` to the name of the definition.
pub type ScopedNames = HashMap<(u32, SymId), SymId>;

type ModuleId = usize;

/// How the definitions of a program were told apart. The next version of a running program is
/// resolved with it, so that a definition keeps its name when files come and go around it.
#[derive(Clone, Debug, Default)]
pub struct ModuleNames {
    /// The number in the names of each module; the entry file is the empty path.
    numbers: HashMap<PathBuf, usize>,
    /// The module whose definition has the plain name, where several define it.
    plain: HashMap<SymId, PathBuf>,
}

impl ModuleNames {
    fn number(&mut self, path: &Path) -> usize {
        let next = self.numbers.len();
        *self.numbers.entry(path.to_path_buf()).or_insert(next)
    }
}

/// The name of a definition of the entry file that had to give up the plain one.
pub fn entry_name(name: &str) -> String {
    format!("{name}{SCOPE_MARK}0")
}

const MOST_ARGS: usize = 254;
const MOST_FIELDS: usize = u16::MAX as usize;

/// The namespace of the functions that the running program provides.
const HOST: &str = "host";

#[derive(Clone, Copy, Debug)]
struct Def {
    module: ModuleId,
    exported: bool,
    state: bool,
    /// A type, trait or function with type parameters.
    generic: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Found {
    /// The definition's name after this pass, and the module it is in.
    Def(SymId, ModuleId),
    /// The same, for a definition that this file reaches through no import.
    Elsewhere(SymId, ModuleId),
    /// Two imports export it.
    Ambiguous(ModuleId, ModuleId),
    /// Only this module defines it, for itself.
    Private(ModuleId),
    /// No file defines it: a builtin, or a mistake that semantic analysis reports.
    Unknown,
}

pub(crate) fn resolve(
    items: &mut [Item],
    graph: &Graph,
    is_builtin: impl Fn(&str) -> bool,
    known: &mut ModuleNames,
    interner: &mut Interner,
    diagnostics: &mut Diagnostics,
) -> Renamed {
    let mut ids: HashMap<&Path, ModuleId> = HashMap::new();
    let mut paths: Vec<&Path> = Vec::new();
    let mut of_file = Vec::with_capacity(graph.modules.len());
    for path in &graph.modules {
        let id = *ids.entry(path).or_insert_with(|| {
            paths.push(path);
            paths.len() - 1
        });
        of_file.push(id);
    }
    let mut defs: HashMap<SymId, Vec<Def>> = HashMap::new();
    for item in items.iter() {
        let Some((name, span)) = defined(item) else {
            continue;
        };
        let module = of_file
            .get(span.file_index() as usize)
            .copied()
            .unwrap_or(0);
        let exported = is_exported(item);
        let state = matches!(item, Item::State(_));
        let generic = match item {
            Item::Struct(s) => !s.generics.is_empty(),
            Item::Sum(s) => !s.generics.is_empty(),
            Item::Trait(t) => !t.generics.is_empty(),
            Item::Function(f) => !f.generics.is_empty(),
            _ => false,
        };
        let known = defs.entry(name).or_default();
        match known.iter_mut().find(|d| d.module == module) {
            Some(def) => {
                def.exported |= exported;
                def.state |= state;
                def.generic |= generic;
            }
            None => known.push(Def {
                module,
                exported,
                state,
                generic,
            }),
        }
    }
    let imports: Vec<Vec<(ModuleId, &Import)>> = paths
        .iter()
        .map(|path| {
            let uses = graph.imports.get(*path).into_iter().flatten();
            uses.filter_map(|u| Some((*ids.get(u.path.as_path())?, u)))
                .collect()
        })
        .collect();

    // The entry file's definition keeps the plain name, or else the only exported one. What the
    // language itself provides keeps its name before either: library code means `host` and `len`,
    // whatever a program calls so. All other names say whose they are, so that one which slips
    // past this pass (in macro input, which is only understood after expansion) is undefined
    // instead of somebody else's.
    // Whoever had the plain name in the version that runs now keeps it.
    let stable = |module: ModuleId| match module {
        0 => Path::new(""),
        other => paths[other],
    };
    let numbers: Vec<usize> = (0..paths.len()).map(|m| known.number(stable(m))).collect();
    let mut names = HashMap::new();
    // In the order of the source, so that the same program is always built the same way.
    let mut in_order: Vec<_> = defs.iter().collect();
    in_order.sort_unstable_by_key(|(name, _)| **name);
    for (name, defs) in in_order {
        let mut exported = defs.iter().filter(|d| d.exported);
        let text = interner.resolve(*name);
        let provided = paths.len() > 1 && is_builtin(text);
        let before = match known.plain.get(name) {
            // The program starts there, whoever else has one.
            Some(_) if text == "main" => None,
            before => before,
        };
        let keeps = match (defs.iter().find(|d| d.module == 0), exported.next()) {
            _ if text == HOST => None,
            _ if provided => None,
            _ if before.is_some() => {
                let mut own = defs.iter().map(|d| d.module);
                own.find(|m| before.is_some_and(|path| path == stable(*m)))
            }
            (Some(entry), _) => Some(entry.module),
            (None, Some(only)) if exported.next().is_none() => Some(only.module),
            _ => None,
        };
        if let Some(module) = keeps {
            known.plain.insert(*name, stable(module).to_path_buf());
        }
        for def in defs {
            if keeps == Some(def.module) {
                continue;
            }
            let text = interner.resolve(*name).to_owned();
            let own = interner.intern(&format!("{text}{SCOPE_MARK}{}", numbers[def.module]));
            names.insert((def.module, *name), own);
        }
    }
    let methods = method_names(items);
    let mut generic = HashSet::new();
    for (name, def) in defs
        .iter()
        .flat_map(|(name, d)| d.iter().map(move |d| (*name, d)))
    {
        if def.generic {
            generic.insert(names.get(&(def.module, name)).copied().unwrap_or(name));
        }
    }
    let mut pass = Pass {
        generic,
        paths,
        of_file,
        exporting: defs
            .values()
            .flatten()
            .filter(|d| d.exported)
            .map(|d| d.module)
            .collect(),
        defs,
        imports,
        names,
        found: HashMap::new(),
        methods,
        is_builtin: &is_builtin,
        interner,
        diagnostics,
        module: 0,
        locals: HashSet::new(),
        type_params: Vec::new(),
        reported: HashSet::new(),
        scoped: HashMap::new(),
    };
    for item in items {
        pass.item(item);
    }
    let Pass { names, scoped, .. } = pass;
    Renamed {
        names: names
            .into_iter()
            .map(|((module, name), own)| ((graph_path(graph, module), name), own))
            .collect(),
        scoped,
    }
}

/// What [`resolve`] changed.
#[derive(Debug, Default)]
pub(crate) struct Renamed {
    /// Definitions that lost their plain name.
    pub names: HashMap<(PathBuf, SymId), SymId>,
    pub scoped: ScopedNames,
}

fn graph_path(graph: &Graph, module: ModuleId) -> PathBuf {
    let mut seen = HashSet::new();
    let mut distinct = graph.modules.iter().filter(|p| seen.insert(p.as_path()));
    distinct.nth(module).cloned().unwrap_or_default()
}

/// Name and place of a definition other files could refer to.
fn defined(item: &Item) -> Option<(SymId, Span)> {
    Some(match item {
        Item::Binding(b) => (b.name, b.span),
        Item::Struct(s) => (s.name, s.span),
        Item::Sum(s) => (s.name, s.span),
        Item::Function(f) => (f.name, f.span),
        Item::Trait(t) => (t.name, t.span),
        Item::State(s) => (s.name, s.span),
        Item::Macro(_) | Item::Use(_) | Item::Test(_) | Item::Extend(_) => return None,
    })
}

fn is_exported(item: &Item) -> bool {
    match item {
        Item::Binding(b) => b.exported,
        Item::Struct(s) => s.exported,
        Item::Sum(s) => s.exported,
        Item::Function(f) => f.exported,
        Item::Trait(t) => t.exported,
        _ => false,
    }
}

/// Every name a value can be asked for with `value.name(…)`.
fn method_names(items: &[Item]) -> HashSet<SymId> {
    let mut out = HashSet::new();
    for item in items {
        match item {
            Item::Struct(s) | Item::Extend(s) => out.extend(s.methods.iter().map(|m| m.name)),
            Item::Sum(s) => out.extend(s.methods.iter().map(|m| m.name)),
            Item::Trait(t) => out.extend(t.methods.iter().map(|m| m.name)),
            _ => {}
        }
    }
    out
}

struct Pass<'a> {
    /// Types and traits with parameters, by the names they have after this pass.
    generic: HashSet<SymId>,
    paths: Vec<&'a Path>,
    of_file: Vec<ModuleId>,
    defs: HashMap<SymId, Vec<Def>>,
    /// The modules that export something of their own.
    exporting: HashSet<ModuleId>,
    imports: Vec<Vec<(ModuleId, &'a Import)>>,
    names: HashMap<(ModuleId, SymId), SymId>,
    found: HashMap<(ModuleId, SymId), Found>,
    methods: HashSet<SymId>,
    is_builtin: &'a dyn Fn(&str) -> bool,
    interner: &'a mut Interner,
    diagnostics: &'a mut Diagnostics,
    /// The module being rewritten.
    module: ModuleId,
    /// Names that hide a definition here.
    locals: HashSet<SymId>,
    /// `T` in the type `Stack[T]` that is being rewritten.
    type_params: Vec<SymId>,
    reported: HashSet<(ModuleId, SymId)>,
    scoped: ScopedNames,
}

impl Pass<'_> {
    fn own_name(&self, module: ModuleId, name: SymId) -> SymId {
        self.names.get(&(module, name)).copied().unwrap_or(name)
    }

    fn exports(&self, module: ModuleId, name: SymId) -> bool {
        let defs = self.defs.get(&name).into_iter().flatten();
        defs.into_iter().any(|d| d.module == module && d.exported)
    }

    /// What `name` means in `module`.
    fn find(&mut self, module: ModuleId, name: SymId) -> Found {
        if let Some(found) = self.found.get(&(module, name)) {
            return *found;
        }
        let found = self.look_up(module, name);
        self.found.insert((module, name), found);
        found
    }

    fn look_up(&self, module: ModuleId, name: SymId) -> Found {
        let defs = self.defs.get(&name).map_or(&[][..], Vec::as_slice);
        if defs.iter().any(|d| d.module == module) {
            return Found::Def(self.own_name(module, name), module);
        }
        // `use shapes.{Circle as Round}`
        for (from, import) in &self.imports[module] {
            if let Some((original, _)) = import.renames.iter().find(|(_, local)| *local == name) {
                return Found::Def(self.own_name(*from, *original), *from);
            }
        }
        // Imports first, then what the imported modules import, level by level.
        let mut seen = HashSet::from([module]);
        let mut level = vec![module];
        while !level.is_empty() {
            let mut here: Vec<ModuleId> = Vec::new();
            // Imported under another name: the plain one works too, unless something else has it.
            let mut renamed: Vec<ModuleId> = Vec::new();
            let mut next = Vec::new();
            for from in level {
                for (target, import) in &self.imports[from] {
                    let picked = import.selectors.as_ref().is_none_or(|s| s.contains(&name));
                    if picked && self.exports(*target, name) {
                        let aside = import.renames.iter().any(|(from, _)| *from == name);
                        let found = if aside { &mut renamed } else { &mut here };
                        if !found.contains(target) {
                            found.push(*target);
                        }
                    }
                    if seen.insert(*target) {
                        next.push(*target);
                    }
                }
            }
            if here.is_empty() {
                here = renamed;
            }
            match here[..] {
                // What the language provides keeps its meaning unless this file itself imports
                // another: `abs` must not change with what a library happens to use.
                [] if (self.is_builtin)(self.interner.resolve(name)) => return Found::Unknown,
                [] => level = next,
                [one] => return Found::Def(self.own_name(one, name), one),
                [one, two, ..] => return Found::Ambiguous(one, two),
            }
        }
        let text = self.interner.resolve(name);
        if text == HOST || (self.is_builtin)(text) && defs.iter().any(|d| d.module == 0) {
            return Found::Unknown;
        }
        // Exported by a file that this one does not import, but another one does.
        let mut exported = defs.iter().filter(|d| d.exported).map(|d| d.module);
        match (exported.next(), exported.next()) {
            (Some(one), None) => Found::Elsewhere(self.own_name(one, name), one),
            (Some(one), Some(two)) => Found::Ambiguous(one, two),
            (None, _) => defs
                .first()
                .map_or(Found::Unknown, |d| Found::Private(d.module)),
        }
    }

    fn module_name(&self, module: ModuleId) -> String {
        let path = self.paths[module];
        let stem = path.file_stem().unwrap_or(path.as_os_str());
        stem.to_string_lossy().into_owned()
    }

    /// What this file calls `module`: `l` after `use left as l`.
    fn called(&self, module: ModuleId) -> String {
        let mut uses = self.imports[self.module].iter();
        let import = uses.find(|(target, _)| *target == module);
        match import.and_then(|(_, import)| import.namespace) {
            Some(name) => self.interner.resolve(name).to_owned(),
            None => self.module_name(module),
        }
    }

    fn report(&mut self, name: SymId, span: Span, found: Found) {
        if !self.reported.insert((self.module, name)) {
            return;
        }
        let text = self.interner.resolve(name).to_owned();
        match found {
            Found::Private(module) => {
                let file = self.module_name(module);
                self.diagnostics.error_code_help(
                    DiagnosticKind::Type,
                    span,
                    err::E0104,
                    format!("`{text}` is private to `{file}`"),
                    format!("export it with `+{text}` there, or define your own"),
                );
            }
            Found::Ambiguous(one, two) => {
                let (one, two) = (self.called(one), self.called(two));
                self.diagnostics.error_code_help(
                    DiagnosticKind::Type,
                    span,
                    err::E0102,
                    format!("`{text}` is exported by both `{one}` and `{two}`"),
                    format!("say which: `{one}.{text}` or `{two}.{text}`"),
                );
            }
            _ => {}
        }
    }

    /// Change a reference to the name of the definition it means.
    fn name(&mut self, name: &mut SymId, span: Span) {
        if self.locals.contains(name) {
            return;
        }
        match self.find(self.module, *name) {
            Found::Def(own, _) | Found::Elsewhere(own, _) => *name = own,
            Found::Unknown if self.interner.resolve(*name) == crate::routes::REGISTER => {
                crate::routes::needs_http(span, self.diagnostics);
            }
            Found::Unknown => {}
            Found::Private(_) if (self.is_builtin)(self.interner.resolve(*name)) => {}
            found => {
                self.report(*name, span, found);
                // Reported once: semantic analysis goes on with one of them.
                if let Found::Ambiguous(module, _) | Found::Private(module) = found {
                    *name = self.own_name(module, *name);
                }
            }
        }
    }

    /// The module that `expr` names, as in `http.ok()`.
    fn namespace(&self, expr: &Expr) -> Option<ModuleId> {
        let Expr::Ident(name, _) = expr else {
            return None;
        };
        if self.locals.contains(name) {
            return None;
        }
        let mut uses = self.imports[self.module].iter();
        uses.find(|(_, import)| import.namespace == Some(*name))
            .map(|(module, _)| *module)
    }

    /// The name of what `module` exports as `name`: a definition of its own, or one that it
    /// passes on with `+use`. A file that exports nothing itself passes all its imports on.
    fn exported_by(&self, module: ModuleId, name: SymId) -> Option<SymId> {
        let mut seen = HashSet::from([module]);
        let mut level = vec![(module, name)];
        while let Some((module, name)) = level.pop() {
            if self.exports(module, name) {
                return Some(self.own_name(module, name));
            }
            let all = !self.exporting.contains(&module);
            for (from, import) in self.imports[module].iter().rev() {
                let renamed = import.renames.iter().find(|(_, local)| *local == name);
                let original = renamed.map_or(name, |(original, _)| *original);
                let picked = import.selectors.as_ref();
                let picked = picked.is_none_or(|names| names.contains(&original));
                if (all || import.exported) && picked && seen.insert(*from) {
                    level.push((*from, original));
                }
            }
        }
        None
    }

    /// [`Self::exported_by`], or an error.
    fn member(&mut self, module: ModuleId, name: SymId, span: Span) -> Option<SymId> {
        let own = self.exported_by(module, name);
        if own.is_none() {
            self.report_not_exported(module, name, span);
        }
        own
    }

    fn report_not_exported(&mut self, module: ModuleId, name: SymId, span: Span) {
        let text = self.interner.resolve(name);
        let file = self.called(module);
        let defs = self.defs.get(&name).map_or(&[][..], Vec::as_slice);
        if defs.iter().any(|d| d.module == module) {
            self.diagnostics.error_code_help(
                DiagnosticKind::Type,
                span,
                err::E0104,
                format!("`{text}` is private to `{file}`"),
                format!("export it with `+{text}` there, or define your own"),
            );
            return;
        }
        let mut others = defs.iter().filter(|d| d.exported);
        let help = match (others.next(), others.next()) {
            (Some(one), None) => format!(
                "`{}` has one: import it with `use`",
                self.called(one.module)
            ),
            _ => "check the spelling".to_owned(),
        };
        self.diagnostics.error_code_help(
            DiagnosticKind::Type,
            span,
            err::E0101,
            format!("module `{file}` has no `{text}`"),
            help,
        );
    }

    /// The definition that `module.name` means here.
    fn qualified(&mut self, module: SymId, name: SymId) -> Option<SymId> {
        let from = self.namespace(&Expr::Ident(module, Span::default()))?;
        let own = self.exported_by(from, name)?;
        (!self.locals.contains(&own)).then_some(own)
    }

    fn enter(&mut self, span: Span) {
        self.module = self
            .of_file
            .get(span.file_index() as usize)
            .copied()
            .unwrap_or(0);
        self.locals.clear();
        self.type_params.clear();
    }

    fn definition(&mut self, name: &mut SymId, span: Span) {
        self.enter(span);
        *name = self.own_name(self.module, *name);
    }

    fn item(&mut self, item: &mut Item) {
        let extends = matches!(item, Item::Extend(_));
        match item {
            Item::Use(_) => {}
            Item::Binding(b) => {
                self.definition(&mut b.name, b.span);
                if let Some(ty) = &mut b.ty {
                    self.ty(ty);
                }
                self.attrs(&mut b.attrs);
                self.expr(&mut b.value);
            }
            Item::State(s) => {
                self.definition(&mut s.name, s.span);
                if let Some(ty) = &mut s.ty {
                    self.ty(ty);
                }
                self.expr(&mut s.value);
            }
            Item::Struct(StructDef { span, name, .. })
            | Item::Extend(StructDef { span, name, .. }) => {
                let span = *span;
                match extends {
                    true => {
                        self.enter(span);
                        self.name(name, span);
                    }
                    false => self.definition(name, span),
                }
                let (Item::Struct(s) | Item::Extend(s)) = item else {
                    return;
                };
                self.type_params(&mut s.generics);
                self.attrs(&mut s.attrs);
                for name in &mut s.traits {
                    self.name(name, s.span);
                }
                self.trait_args(&mut s.trait_args);
                self.members(&mut s.members);
                if let Some(refinement) = &mut s.refinement {
                    self.locals.clear();
                    self.ty(&mut refinement.base);
                    self.expr(&mut refinement.cond);
                }
                for field in &mut s.fields {
                    self.ty(&mut field.ty);
                    if let Some(value) = &mut field.default {
                        self.expr(value);
                    }
                }
                for method in &mut s.methods {
                    self.function(method);
                }
            }
            Item::Sum(s) => {
                self.definition(&mut s.name, s.span);
                self.type_params(&mut s.generics);
                for name in &mut s.traits {
                    self.name(name, s.span);
                }
                self.trait_args(&mut s.trait_args);
                self.members(&mut s.members);
                for (_, ty) in s.variants.iter_mut().flat_map(|v| &mut v.fields) {
                    self.ty(ty);
                }
                for method in &mut s.methods {
                    self.function(method);
                }
            }
            Item::Trait(t) => {
                self.definition(&mut t.name, t.span);
                self.type_params(&mut t.generics);
                self.members(&mut t.members);
                for method in &mut t.methods {
                    self.locals.clear();
                    self.locals.extend(self.type_params.iter());
                    self.attrs(&mut method.attrs);
                    self.params(&mut method.params);
                    if let Some(ret) = &mut method.ret {
                        self.ty(ret);
                    }
                    if let Some(body) = &mut method.body {
                        self.body(body);
                    }
                }
            }
            Item::Function(f) => {
                self.definition(&mut f.name, f.span);
                self.function(f);
            }
            Item::Test(t) => {
                self.enter(t.span);
                self.block(&mut t.body);
            }
            Item::Macro(m) => {
                self.enter(m.span);
                for rule in &mut m.rules {
                    self.locals.clear();
                    self.tokens(&mut rule.template);
                }
            }
        }
    }

    fn type_params(&mut self, params: &mut [TypeParam]) {
        for param in params {
            for bound in &mut param.bounds {
                self.name(bound, param.span);
            }
            self.type_params.push(param.name);
            self.trait_args(&mut param.args);
        }
        self.locals.extend(self.type_params.iter());
    }

    /// Types and constants of a type or trait. The names of the types are local to it.
    fn members(&mut self, members: &mut [Member]) {
        for member in members.iter_mut() {
            if let MemberKind::Type {
                bounds,
                args,
                value,
            } = &mut member.kind
            {
                for bound in bounds {
                    self.name(bound, member.span);
                }
                self.trait_args(args);
                if let Some(value) = value {
                    self.ty(value);
                }
            }
        }
        for member in members.iter() {
            if matches!(member.kind, MemberKind::Type { .. }) {
                self.type_params.push(member.name);
                self.locals.insert(member.name);
            }
        }
        for member in members {
            if let MemberKind::Const { ty, value } = &mut member.kind {
                if let Some(ty) = ty {
                    self.ty(ty);
                }
                if let Some(value) = value {
                    self.expr(value);
                }
            }
        }
    }

    fn trait_args(&mut self, applied: &mut [TraitArgs]) {
        for arg in applied.iter_mut().flat_map(|a| &mut a.args) {
            self.ty(arg);
        }
    }

    /// Make `boxes.Box` at the start of `boxes.Box[i64].of(4)` a plain name.
    fn unqualify(&mut self, expr: &mut Expr) -> Option<SymId> {
        let own = match expr {
            Expr::Field { base, field, span } if matches!(**base, Expr::Ident(..)) => {
                let module = self.namespace(base)?;
                let own = self.member(module, *field, *span)?;
                *expr = Expr::Ident(own, *span);
                return Some(own);
            }
            Expr::Field { base, .. }
            | Expr::Pipeline { base, .. }
            | Expr::Call { callee: base, .. } => self.unqualify(base)?,
            _ => return None,
        };
        // `boxes.Tree[i64].Leaf(1)` is a case of the type.
        let upper = |names: &Interner, name: SymId| {
            names
                .resolve(name)
                .starts_with(|c: char| c.is_ascii_uppercase())
        };
        let case = match expr {
            Expr::Field { base, field, span } if matches!(**base, Expr::Ident(..)) => {
                Some((*field, Vec::new(), *span))
            }
            Expr::Pipeline {
                base,
                method,
                args,
                span,
            } if matches!(**base, Expr::Ident(..)) => Some((*method, args.clone(), *span)),
            Expr::Call {
                callee, args, span, ..
            } => match &**callee {
                Expr::NamedVariant { variant, .. } => Some((*variant, args.clone(), *span)),
                _ => None,
            },
            _ => None,
        };
        if let Some((variant, args, span)) = case
            && upper(self.interner, variant)
        {
            *expr = Expr::NamedVariant {
                sum: own,
                variant,
                args,
                span,
            };
        }
        Some(own)
    }

    /// Does the name mean a type or trait with parameters here?
    fn is_generic(&mut self, name: SymId) -> bool {
        if self.locals.contains(&name) {
            return false;
        }
        match self.find(self.module, name) {
            Found::Def(own, _) | Found::Elsewhere(own, _) => self.generic.contains(&own),
            _ => false,
        }
    }

    fn function(&mut self, f: &mut Function) {
        self.locals.clear();
        self.locals.extend(self.type_params.iter());
        if let Some(owner) = &mut f.owner {
            self.name(owner, f.span);
        }
        for param in &mut f.generics {
            for bound in &mut param.bounds {
                self.name(bound, param.span);
            }
            self.locals.insert(param.name);
            self.trait_args(&mut param.args);
        }
        self.attrs(&mut f.attrs);
        self.params(&mut f.params);
        if let Some(ret) = &mut f.ret {
            self.ty(ret);
        }
        self.body(&mut f.body);
    }

    /// The bytecode counts arguments in a byte; a method's receiver is one of them.
    fn limit(&mut self, n: usize, most: usize, what: &str, span: Span) {
        if n > most {
            let help = match most {
                MOST_FIELDS => "write the names in quotation marks, which makes it a map",
                _ => "pass a list or a struct instead",
            };
            self.diagnostics.error_code_help(
                DiagnosticKind::Type,
                span,
                err::E0201,
                format!("{n} {what}; at most {most} are supported"),
                help,
            );
        }
    }

    fn params(&mut self, params: &mut [Param]) {
        if let Some(first) = params.first() {
            let span = first.span;
            self.limit(params.len(), MOST_ARGS, "parameters", span);
        }
        // `t: type` parameters are types in the rest of the signature.
        self.locals.extend(params.iter().map(|p| p.name));
        for param in params {
            self.ty(&mut param.ty);
        }
    }

    fn attrs(&mut self, attrs: &mut [MetaAttr]) {
        for attr in attrs {
            match &mut attr.kind {
                MetaAttrKind::AssertSize { ty: name, .. } | MetaAttrKind::Proof { law: name } => {
                    self.name(name, attr.span);
                }
                _ => {}
            }
        }
    }

    fn body(&mut self, body: &mut FnBody) {
        match body {
            FnBody::Expr(e) => self.expr(e),
            FnBody::Block(b) => self.block(b),
        }
    }

    fn ty(&mut self, ty: &mut TypeExpr) {
        match ty {
            TypeExpr::Named(name, span) => self.name(name, *span),
            TypeExpr::Map(key, value, _) => {
                self.ty(key);
                self.ty(value);
            }
            TypeExpr::Optional(inner, _)
            | TypeExpr::List(inner, _)
            | TypeExpr::Error(inner, _)
            | TypeExpr::Member(inner, _, _)
            | TypeExpr::Chan(inner, _)
            | TypeExpr::Code(inner, _) => self.ty(inner),
            TypeExpr::Apply {
                module,
                name,
                args,
                span,
            } => {
                let from = module
                    .take()
                    .and_then(|module| self.namespace(&Expr::Ident(module, *span)));
                match from.and_then(|from| self.member(from, *name, *span)) {
                    Some(own) => *name = own,
                    None => self.name(name, *span),
                }
                for arg in args {
                    self.ty(arg);
                }
            }
            TypeExpr::Path(path, span) => {
                match self.namespace(&Expr::Ident(path[0], *span)) {
                    Some(module) => {
                        if let Some(own) = self.member(module, path[1], *span) {
                            path.remove(0);
                            path[0] = own;
                        }
                    }
                    // `Stack.Item`
                    None => self.name(&mut path[0], *span),
                }
                if let [name] = path[..] {
                    *ty = TypeExpr::Named(name, *span);
                }
            }
            TypeExpr::Type(_) => {}
        }
    }

    /// `models.Stack` and `Stack.Item`, which stand before `.Name{…}`, with the name that the
    /// first type has in the program.
    fn path_of_type(&mut self, path: SymId, span: Span) -> SymId {
        let text = self.interner.resolve(path).to_owned();
        let Some((first, rest)) = text.split_once('.') else {
            return path;
        };
        let mut first = self.interner.intern(first);
        let (next, last) = match rest.split_once('.') {
            Some((next, last)) => (next, Some(last)),
            None => (rest, None),
        };
        let next = self.interner.intern(next);
        let from = self.namespace(&Expr::Ident(first, span));
        let text = match from.map(|from| self.member(from, next, span)) {
            Some(own) => {
                let own = self.interner.resolve(own.unwrap_or(next));
                last.map_or(own.to_owned(), |last| format!("{own}.{last}"))
            }
            None => {
                self.name(&mut first, span);
                format!("{}.{rest}", self.interner.resolve(first))
            }
        };
        self.interner.intern(&text)
    }

    /// Run `inner` with `names` hiding definitions of the same name.
    fn hiding(&mut self, names: impl IntoIterator<Item = SymId>, inner: impl FnOnce(&mut Self)) {
        let outer = self.locals.clone();
        self.locals.extend(names);
        inner(self);
        self.locals = outer;
    }

    fn is_own_state(&self, name: SymId) -> bool {
        let defs = self.defs.get(&name).into_iter().flatten();
        !self.locals.contains(&name) && defs.into_iter().any(|d| d.module == self.module && d.state)
    }

    /// `name = …` in a function: a store into the file's state, or a new local.
    fn bind(&mut self, name: &mut SymId, typed: bool, span: Span) {
        if !typed && self.is_own_state(*name) {
            self.name(name, span);
        } else {
            self.locals.insert(*name);
        }
    }

    /// What a block declares ends with it.
    fn block(&mut self, block: &mut Block) {
        let outer = self.locals.clone();
        self.open_block(block);
        self.locals = outer;
    }

    /// The statements of `#if` and `#{ … }` stand where they are written: what they declare stays.
    fn open_block(&mut self, block: &mut Block) {
        for stmt in &mut block.stmts {
            self.stmt(stmt);
        }
    }

    fn stmt(&mut self, stmt: &mut Stmt) {
        match stmt {
            Stmt::Binding(b) => {
                self.expr(&mut b.value);
                if let Some(ty) = &mut b.ty {
                    self.ty(ty);
                }
                let typed = b.ty.is_some() || b.comptime;
                self.bind(&mut b.name, typed, b.span);
            }
            Stmt::Destructure {
                fields,
                value,
                span,
            } => {
                self.expr(value);
                for (_, local) in fields {
                    self.bind(local, false, *span);
                }
            }
            Stmt::Expr(e) | Stmt::Fail(e, _) => self.expr(e),
            Stmt::Return(e, _) | Stmt::Panic(e, _) => {
                if let Some(e) = e {
                    self.expr(e);
                }
            }
            Stmt::Ensure {
                cond, else_block, ..
            } => {
                self.expr(cond);
                self.block(else_block);
            }
            Stmt::Each {
                iter,
                bindings,
                body,
                span,
                ..
            } => {
                self.expr(iter);
                for ty in bindings.iter_mut().filter_map(|b| b.ty.as_mut()) {
                    self.name(ty, *span);
                }
                let names: Vec<_> = bindings.iter().map(|b| b.name).collect();
                self.hiding(names, |this| this.block(body));
            }
            Stmt::While { cond, body, .. } => {
                self.expr(cond);
                self.block(body);
            }
            Stmt::Loop { body, .. } | Stmt::Scope { body, .. } => self.block(body),
            Stmt::Break(_) | Stmt::Continue(_) => {}
            Stmt::MultiAssign {
                targets, values, ..
            } => {
                self.exprs(values);
                for target in targets {
                    if let Expr::Ident(name, span) = target {
                        self.bind(name, false, *span);
                    } else {
                        self.expr(target);
                    }
                }
            }
            Stmt::Guarded { stmt, cond, .. } => {
                self.expr(cond);
                self.stmt(stmt);
            }
            Stmt::When { subjects, arms, .. } => {
                self.exprs(subjects);
                for arm in arms {
                    let mut names = Vec::new();
                    self.pattern(&mut arm.pattern, &mut names);
                    self.hiding(names, |this| this.expr(&mut arm.body));
                }
            }
            Stmt::Comptime(c) => match c {
                ComptimeStmt::Block(b, _) => self.open_block(b),
                ComptimeStmt::If {
                    cond,
                    then_block,
                    else_block,
                    ..
                } => {
                    self.expr(cond);
                    self.open_block(then_block);
                    if let Some(b) = else_block {
                        self.open_block(b);
                    }
                }
                ComptimeStmt::Each {
                    name, iter, body, ..
                } => {
                    self.expr(iter);
                    self.hiding([*name], |this| this.block(body));
                }
            },
        }
    }

    fn pattern(&mut self, pattern: &mut WhenPattern, names: &mut Vec<SymId>) {
        match pattern {
            // `x = ch.recv() => …` binds `x` for the arm.
            WhenPattern::Expr(Expr::Assign { target, value, .. }) => {
                self.expr(value);
                if let Expr::Ident(name, _) = target.as_ref() {
                    names.push(*name);
                }
            }
            WhenPattern::Expr(e) | WhenPattern::After(e) => self.expr(e),
            WhenPattern::VariantBind {
                sum,
                args,
                fields,
                span,
                ..
            } => {
                match self.interner.resolve(*sum).contains('.') {
                    true => *sum = self.path_of_type(*sum, *span),
                    false => self.name(sum, *span),
                }
                for arg in args {
                    self.ty(arg);
                }
                names.extend(fields.iter().map(|(_, local)| *local));
            }
            WhenPattern::Tuple { elems, .. } => {
                for elem in elems {
                    self.pattern(elem, names);
                }
            }
            WhenPattern::Else => {}
        }
    }

    fn exprs(&mut self, exprs: &mut [Expr]) {
        for e in exprs {
            self.expr(e);
        }
    }

    fn fields(&mut self, fields: &mut [RecordField]) {
        for field in fields {
            // `{limit}` is a field `limit`, whatever the value is called by now.
            if let (None, Expr::Ident(name, _)) = (field.name, &field.value) {
                field.name = Some(*name);
                self.expr(&mut field.value);
                if matches!(&field.value, Expr::Ident(now, _) if Some(*now) == field.name) {
                    field.name = None;
                }
            } else {
                self.expr(&mut field.value);
            }
        }
    }

    /// `value.method(…)` where a function of that name exists as well: it may be called this way
    /// too, so later passes need to know which function this file means.
    fn method(&mut self, method: &mut SymId, span: Span) {
        if self.locals.contains(method) {
            return;
        }
        let builtin = (self.is_builtin)(self.interner.resolve(*method));
        let own = match self.find(self.module, *method) {
            Found::Def(own, _) => own,
            Found::Elsewhere(own, _) if !self.methods.contains(method) && !builtin => own,
            found => {
                if !self.methods.contains(method) && !builtin {
                    self.report(*method, span, found);
                } else if self.defs.contains_key(method) {
                    // Only the methods of types are meant: this file does not see the function.
                    let name = self.interner.resolve(*method);
                    let none = self.interner.intern(&format!("{name}{SCOPE_MARK}"));
                    self.scoped.insert((span.file_index(), *method), none);
                }
                return;
            }
        };
        if own == *method {
            return;
        }
        if self.methods.contains(method) || builtin {
            self.scoped.insert((span.file_index(), *method), own);
        } else {
            *method = own;
        }
    }

    fn expr(&mut self, expr: &mut Expr) {
        match expr {
            Expr::Ident(name, span) | Expr::ComptimeRef { name, span } => self.name(name, *span),
            Expr::Applied {
                args, expr: inner, ..
            } => {
                let own = self.unqualify(inner);
                let of_module = matches!(
                    **inner,
                    Expr::StructLit {
                        module: Some(_),
                        ..
                    }
                );
                let name = crate::generics::head(inner).map(|name| *name);
                if of_module
                    || own.is_some_and(|own| self.generic.contains(&own))
                    || name.is_some_and(|name| self.is_generic(name))
                {
                    for arg in args {
                        self.ty(arg);
                    }
                    self.expr(inner);
                    return;
                }
                // `Rates[i].low`, an element of a list.
                let (args, inner) = (args.clone(), (**inner).clone());
                match crate::generics::element_of(args, inner) {
                    Ok(element) => {
                        *expr = element;
                        self.expr(expr);
                    }
                    // The pass for generic types says what is wrong.
                    Err(_) => {
                        if let Expr::Applied { expr: inner, .. } = expr {
                            self.expr(inner);
                        }
                    }
                }
            }
            Expr::Pipeline {
                base,
                method,
                args,
                span,
            } => {
                self.limit(args.len(), MOST_ARGS, "arguments in one call", *span);
                self.exprs(args);
                if let Some(module) = self.namespace(base) {
                    let own = self.member(module, *method, *span);
                    if own != Some(*method) || self.module != 0 {
                        // Without one, the place of the reported error.
                        let callee = match own {
                            Some(own) => Expr::Ident(own, base.span()),
                            None => Expr::Ident(*method, *span),
                        };
                        *expr = Expr::Call {
                            callee: Box::new(callee),
                            args: std::mem::take(args),
                            punning: false,
                            span: *span,
                        };
                    }
                    return;
                }
                let qualified = matches!(**base, Expr::NamedVariant { .. });
                self.expr(base);
                if let Some(sum) = self.qualified_sum(base, qualified, *method) {
                    *expr = Expr::NamedVariant {
                        sum,
                        variant: *method,
                        args: std::mem::take(args),
                        span: *span,
                    };
                    return;
                }
                self.method(method, *span);
            }
            Expr::Field { base, field, span } => {
                if let Some(module) = self.namespace(base) {
                    let own = self.member(module, *field, *span);
                    if own != Some(*field) || self.module != 0 {
                        *expr = Expr::Ident(own.unwrap_or(*field), *span);
                    }
                    return;
                }
                let qualified = matches!(**base, Expr::NamedVariant { .. });
                self.expr(base);
                if let Some(sum) = self.qualified_sum(base, qualified, *field) {
                    *expr = Expr::NamedVariant {
                        sum,
                        variant: *field,
                        args: Vec::new(),
                        span: *span,
                    };
                }
            }
            Expr::Binary { left, right, .. }
            | Expr::Or { left, right, .. }
            | Expr::Range {
                start: left,
                end: right,
                ..
            }
            | Expr::Index {
                base: left,
                index: right,
                ..
            }
            | Expr::ArrayRepeat {
                value: left,
                len: right,
                ..
            }
            | Expr::ComptimeField {
                base: left,
                field: right,
                ..
            } => {
                self.expr(left);
                self.expr(right);
            }
            Expr::Assign { target, value, .. } => {
                self.expr(value);
                self.expr(target);
            }
            Expr::Slice {
                base, start, end, ..
            } => {
                self.expr(base);
                self.expr(start);
                self.expr(end);
            }
            Expr::Ternary {
                cond,
                then_expr,
                else_expr,
                ..
            } => {
                self.expr(cond);
                self.expr(then_expr);
                self.expr(else_expr);
            }
            Expr::Unary { expr: e, .. }
            | Expr::Await(e, _)
            | Expr::Spawn { body: e, .. }
            | Expr::Shared { value: e, .. }
            | Expr::Duration { value: e, .. }
            | Expr::Quote { body: e, .. }
            | Expr::Splice { code: e, .. } => self.expr(e),
            Expr::Chan {
                elem_ty, capacity, ..
            } => {
                self.ty(elem_ty);
                self.expr(capacity);
            }
            Expr::Call {
                callee, args, span, ..
            } => {
                self.limit(args.len(), MOST_ARGS, "arguments in one call", *span);
                self.expr(callee);
                self.exprs(args);
            }
            Expr::Array(items, _) | Expr::Text(items, _) => self.exprs(items),
            // `Status.Paid`, or an item of a module: `config.LIMIT`, `shapes.Circle`.
            Expr::NamedVariant {
                sum,
                variant,
                args,
                span,
            } => {
                self.exprs(args);
                let Some(module) = self.namespace(&Expr::Ident(*sum, *span)) else {
                    self.name(sum, *span);
                    return;
                };
                let own = self.member(module, *variant, *span);
                let own = own.filter(|own| !self.locals.contains(own));
                let Some(own) = own else { return };
                let item = Expr::Ident(own, *span);
                *expr = if args.is_empty() {
                    item
                } else {
                    Expr::Call {
                        callee: Box::new(item),
                        args: std::mem::take(args),
                        punning: false,
                        span: *span,
                    }
                };
            }
            Expr::Map(entries, _) => {
                for entry in entries {
                    if let MapKey::Expr(key) = &mut entry.key {
                        self.expr(key);
                    }
                    self.expr(&mut entry.value);
                }
            }
            Expr::StructLit {
                module,
                name,
                fields,
                span,
            } => {
                let of = module.take().map(|of| self.path_of_type(of, *span));
                let from = of.and_then(|of| self.namespace(&Expr::Ident(of, *span)));
                match (name, of, from) {
                    (Some(name), _, Some(from)) => {
                        *name = self.member(from, *name, *span).unwrap_or(*name);
                    }
                    // `Stack.Item{…}`
                    (Some(_), Some(mut of), None) => {
                        self.name(&mut of, *span);
                        *module = Some(of);
                    }
                    (Some(name), None, None) => self.name(name, *span),
                    (None, ..) => {}
                }
                self.fields(fields);
            }
            Expr::Record(fields, span) => {
                self.limit(fields.len(), MOST_FIELDS, "names in one record", *span);
                self.fields(fields);
            }
            Expr::InferredStruct { fields, .. } => self.fields(fields),
            Expr::If {
                cond,
                then_block,
                else_block,
                ..
            }
            | Expr::ComptimeIf {
                cond,
                then_block,
                else_block,
                ..
            } => {
                self.expr(cond);
                self.block(then_block);
                if let Some(b) = else_block {
                    self.block(b);
                }
            }
            Expr::Block(b) | Expr::ComptimeBlock { body: b, .. } => self.block(b),
            Expr::OrErr { left, body, .. } => {
                self.expr(left);
                self.block(body);
            }
            Expr::ComptimeEach {
                name, iter, body, ..
            } => {
                self.expr(iter);
                self.hiding([*name], |this| this.block(body));
            }
            Expr::Lambda {
                params, ret, body, ..
            } => {
                let outer = self.locals.clone();
                self.params(params);
                if let Some(ret) = ret {
                    self.ty(ret);
                }
                self.body(body);
                self.locals = outer;
            }
            Expr::Panic { message, .. } => {
                if let Some(e) = message {
                    self.expr(e);
                }
            }
            Expr::MacroCall(call) => {
                // `#LIMIT` may be a constant of compile time. A macro is found by its plain name.
                if let Some(own) = self.other_name(call.name) {
                    call.name = own;
                } else if !self.locals.contains(&call.name)
                    && matches!(self.find(self.module, call.name), Found::Ambiguous(..))
                {
                    self.name(&mut call.name, call.span);
                }
                self.tokens(&mut call.input);
            }
            Expr::Int(..)
            | Expr::Float(..)
            | Expr::Bool(..)
            | Expr::String(..)
            | Expr::None(_)
            | Expr::Embed { .. }
            | Expr::It(_)
            | Expr::IndexIdent(_)
            | Expr::ErrIdent(_)
            | Expr::GoalType(_) => {}
        }
    }

    /// The enum in `module.Status.Paid`, once `module.Status` is resolved.
    fn qualified_sum(&self, base: &Expr, qualified: bool, variant: SymId) -> Option<SymId> {
        let variant = self.interner.resolve(variant);
        match base {
            Expr::Ident(sum, _) if qualified && variant.starts_with(char::is_uppercase) => {
                Some(*sum)
            }
            _ => None,
        }
    }

    /// Whether `name` stands for another definition here, and which.
    fn other_name(&mut self, name: SymId) -> Option<SymId> {
        if self.locals.contains(&name) {
            return None;
        }
        match self.find(self.module, name) {
            Found::Def(own, _) | Found::Elsewhere(own, _) if own != name => Some(own),
            _ => None,
        }
    }

    /// Macro input and templates are still tokens.
    fn tokens(&mut self, stream: &mut TokenStream) {
        let kind = |tokens: &[Token], at: usize| tokens.get(at).map(|t| t.kind);
        // `module.` in front of a name that says enough by itself.
        let mut spare = HashSet::new();
        for at in 0..stream.tokens.len() {
            let before = at.checked_sub(1).and_then(|i| kind(&stream.tokens, i));
            let after = kind(&stream.tokens, at + 1);
            if before != Some(TokenKind::Dot)
                && after == Some(TokenKind::Dot)
                && stream.tokens[at].kind == TokenKind::Ident
                && let Some(module) = stream.tokens[at].sym
                && let Some(member) = stream.tokens.get(at + 2).and_then(|t| t.sym)
                && let Some(own) = self.qualified(module, member)
            {
                stream.tokens[at + 2].sym = Some(own);
                stream.line_starts[at + 2] = stream.line_starts[at];
                spare.extend([at, at + 1]);
                continue;
            }
            let token = &mut stream.tokens[at];
            let Some(sym) = &mut token.sym else { continue };
            match token.kind {
                TokenKind::String => self.text(sym),
                // `x = …` in a macro body makes a local, and `x: …` names a field.
                TokenKind::Ident if after == Some(TokenKind::Eq) => {
                    self.locals.insert(*sym);
                }
                TokenKind::Ident
                    if before != Some(TokenKind::Dot) && after != Some(TokenKind::Colon) =>
                {
                    if let Some(own) = self.other_name(*sym) {
                        *sym = own;
                    }
                }
                _ => {}
            }
        }
        if !spare.is_empty() {
            let mut at = 0..;
            stream
                .tokens
                .retain(|_| !at.next().is_some_and(|i| spare.contains(&i)));
            let mut at = 0..;
            stream
                .line_starts
                .retain(|_| !at.next().is_some_and(|i| spare.contains(&i)));
        }
    }

    /// Names in the `{…}` holes of a string in macro input, which is parsed after expansion.
    fn text(&mut self, text: &mut SymId) {
        let source = self.interner.resolve(*text);
        if !source.contains('{') {
            return;
        }
        let source = source.to_owned();
        let mut out = String::with_capacity(source.len());
        let mut kept = 0;
        for name in hole_names(&source) {
            let sym = self.interner.intern(&source[name.clone()]);
            let member = member_after(&source[name.end..]).map(str::to_owned);
            let item = member.and_then(|member| {
                let own = self.interner.intern(&member);
                Some((self.qualified(sym, own)?, name.end + 1 + member.len()))
            });
            let other = item.or_else(|| Some((self.other_name(sym)?, name.end)));
            if let Some((own, end)) = other {
                out.push_str(&source[kept..name.start]);
                out.push_str(self.interner.resolve(own));
                kept = end;
            }
        }
        if kept > 0 {
            out.push_str(&source[kept..]);
            *text = self.interner.intern(&out);
        }
    }
}

/// `LIMIT` in `.LIMIT + 1`.
fn member_after(rest: &str) -> Option<&str> {
    let rest = rest.strip_prefix('.')?;
    let end = rest
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .unwrap_or(rest.len());
    (end > 0).then(|| &rest[..end])
}

/// Where the holes of `text` mention a name that is not a field, a key or part of a string.
fn hole_names(text: &str) -> VecDeque<std::ops::Range<usize>> {
    let bytes = text.as_bytes();
    let mut out = VecDeque::new();
    let mut depth = 0usize;
    let mut quoted = false;
    let mut at = 0;
    // Parameters of a lambda in the hole.
    let mut params: Vec<&str> = Vec::new();
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => {
                quoted ^= depth > 0 && bytes.get(at + 1) == Some(&b'"');
                at += 1;
            }
            b'{' if depth == 0 && bytes.get(at + 1) == Some(&b'{') => at += 1,
            b'{' if !quoted => depth += 1,
            b'}' if !quoted => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    params.clear();
                }
            }
            b'|' if depth > 0 && !quoted => {
                let before = text[..at].trim_end().bytes().next_back();
                let operator = before.is_some_and(|c| {
                    c.is_ascii_alphanumeric()
                        || matches!(c, b'_' | b')' | b']' | b'}' | b'"' | b'|')
                });
                if !operator && let Some(len) = text[at + 1..].find('|') {
                    let list = &text[at + 1..at + 1 + len];
                    let names = list.split(',').filter_map(|p| p.split(':').next());
                    params.extend(names.map(|name| name.trim_matches([' ', '@'])));
                    at += len + 1;
                }
            }
            b'"' if depth > 0 => quoted = !quoted,
            c if depth > 0 && !quoted && (c.is_ascii_alphabetic() || c == b'_') => {
                let start = at;
                while at < bytes.len() && (bytes[at].is_ascii_alphanumeric() || bytes[at] == b'_') {
                    at += 1;
                }
                let before = text[..start].trim_end().bytes().next_back();
                let key = depth > 1
                    && matches!(before, Some(b'{' | b','))
                    && text[at..].trim_start().starts_with(':');
                let number = start > 0 && bytes[start - 1].is_ascii_digit();
                let bound = params.contains(&&text[start..at]);
                if before != Some(b'.') && !key && !number && !bound {
                    out.push_back(start..at);
                }
                continue;
            }
            _ => {}
        }
        at += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::hole_names;

    #[test]
    fn names_in_holes() {
        let names = |text: &str| -> Vec<String> {
            hole_names(text)
                .into_iter()
                .map(|r| text[r].to_owned())
                .collect()
        };
        assert_eq!(names("no {{hole}} here"), Vec::<String>::new());
        assert_eq!(names("{a} b {c.d} {e(f, \"g\")}"), ["a", "c", "e", "f"]);
        assert_eq!(names(r#"{f(\"no\")}"#), ["f"]);
        assert_eq!(
            names("{a.map(|x, @y| x + y + z)} {x | w}"),
            ["a", "z", "x", "w"]
        );
        assert_eq!(names("{x:.2} {put({key: v})} {1e5}"), ["x", "put", "v"]);
    }
}
