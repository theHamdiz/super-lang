//! Which definition a name means, in a program of several files.
//!
//! The files of a program are merged into one list of items, but each file sees its own names:
//! what it defines itself, then what it imports, then what those imports pass on. This pass runs
//! after the merge and the expansion of macros. A word that a macro wrote carries the number of
//! the macro's file, and is looked up there. Where two files define the same name, all but one of the definitions
//! get a name of their own (`helper` + [`SCOPE_MARK`] + a number), and every reference is changed
//! to the definition its file can see. Everything after it can treat names as global.
//!
//! A name that the file cannot use gets a stand-in with the reason ([`HiddenNames`]). It is said
//! where the name turns out to mean nothing else: code that `#if` drops only has to parse.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use super_core::names::{APART, HIDDEN, SCOPE_MARK, plain, unwritten, writer, written_in};
use super_core::{DiagnosticKind, Diagnostics, Interner, Span, SymId, err};

use crate::ast::*;
use crate::macros::PRELUDE_FILE;
use crate::meta::{ATTRIBUTE_ITEM, STATEMENT_ITEM};
use crate::walk::{Rewrite, names_result, step_function, walk_item};

/// One `use` of one module.
#[derive(Clone, Debug)]
pub(crate) struct Import {
    pub path: PathBuf,
    /// The name the module goes by in the importing file.
    pub namespace: Option<SymId>,
    /// `use a.{b, c}`: only these.
    pub selectors: Option<Vec<SymId>>,
    /// Those of them that were written `#name`.
    pub macros: Vec<SymId>,
    pub span: Span,
    /// `use a.{b as c}`: exported name, then local name.
    pub renames: Vec<(SymId, SymId)>,
    /// `+use a`: the importing file exports it too.
    pub exported: bool,
    /// The law file that has this `use`. The file that its laws are about does not see it.
    pub only_for: Option<u32>,
}

impl Import {
    /// Whether the braces name `name` without a `#`, or there are none.
    fn lists(&self, name: SymId) -> bool {
        let times = |names: &[SymId]| names.iter().filter(|n| **n == name).count();
        let all = self.selectors.as_deref();
        all.is_none_or(|all| times(all) > times(&self.macros))
    }

    /// Whether it brings `name` under this name: `{b as c}` brings a `c` and no `b`.
    fn brings(&self, name: SymId) -> bool {
        let times = |names: &[SymId]| names.iter().filter(|n| **n == name).count();
        let aliases = self
            .renames
            .iter()
            .filter(|(from, _)| *from == name)
            .count();
        let all = self.selectors.as_deref();
        all.is_none_or(|all| times(all) > times(&self.macros) + aliases)
    }

    /// Whether the braces name the macro `#name`, or there are none.
    fn lists_macro(&self, name: SymId) -> bool {
        self.selectors.is_none() || self.macros.contains(&name)
    }
}

/// The files of a program and what each one imports.
#[derive(Clone, Debug, Default)]
pub(crate) struct Graph {
    /// The module that the file with this index belongs to. A law file belongs to the module
    /// it is about, and a file read twice belongs to one module.
    pub modules: Vec<PathBuf>,
    pub imports: HashMap<PathBuf, Vec<Import>>,
    /// The modules that export something of their own, also if nobody asked for it.
    pub exporting: HashSet<PathBuf>,
    /// The modules that every file sees without a `use`.
    pub provided: HashSet<PathBuf>,
    /// What each module exports that no `use` of the program asks for, macros as `#name`.
    pub left_out: HashMap<PathBuf, HashSet<String>>,
    /// Other folders that modules are found in, by the first word of their path.
    pub roots: Vec<(String, PathBuf)>,
}

/// What `#name` means in a file that does not define it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MacroRef {
    /// The macro that this file defines.
    In(u32),
    /// Two imports export one.
    Ambiguous(ModuleId, ModuleId),
    /// Only this module exports one, and the file does not import it.
    Hidden(ModuleId),
    /// Only this module defines one, for itself.
    Private(ModuleId),
}

/// What is wrong with a name that a file cannot use.
#[derive(Clone, Debug)]
pub struct Hidden {
    pub code: &'static str,
    pub message: String,
    pub help: String,
    /// Not even a constant can be meant.
    pub(crate) is_final: bool,
}

/// What a call `#name` is about.
pub(crate) enum Called {
    /// The macro in this file.
    In(u32),
    /// Two imports export one.
    Ambiguous(Hidden),
    /// The file does not import it. The prelude may have one of the name, or `name` may be a
    /// constant.
    Hidden(Hidden),
    /// No other file has a macro of this name, or this file means something else by it.
    Other,
}

/// The names that files cannot use, by what stands for each of them in the program.
pub type HiddenNames = HashMap<SymId, Hidden>;

pub(crate) type ModuleId = usize;

/// How the definitions of a program were told apart. The next version of a running program is
/// resolved with it, so that a definition keeps its name when files come and go around it.
#[derive(Clone, Debug, Default)]
pub struct ModuleNames {
    /// The number in the names of each module; the entry file is the empty path.
    numbers: HashMap<PathBuf, usize>,
    /// The module whose definition has the plain name, where several define it.
    plain: HashMap<SymId, PathBuf>,
    /// Definitions that a variable took the plain name from.
    given_up: HashSet<(PathBuf, SymId)>,
    /// These are the names of a version that may be running. Its values and functions are known by
    /// them, so what an edit puts next to a definition has to make room itself.
    settled: bool,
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

/// What numbers, channels and shared values can be asked for. Functions of these names in files
/// that are not imported have nothing to do with it.
const VALUE_METHODS: &[&str] = &[
    "to_int", "to_float", "round", "send", "try_send", "recv", "try_recv", "close", "load",
];

/// The namespace of the functions that the running program provides.
const HOST: &str = "host";

#[derive(Clone, Copy, Debug)]
struct Def {
    module: ModuleId,
    exported: bool,
    state: bool,
    /// A type, trait or function with type parameters.
    generic: bool,
    /// `#LIMIT = 5`
    constant: bool,
    /// A type or trait.
    is_type: bool,
    is_trait: bool,
}

#[derive(Clone, Copy, Debug)]
struct Macro {
    module: ModuleId,
    file: u32,
    exported: bool,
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
    /// Only this module exports it, and nothing in the program asked for it.
    LeftOut(ModuleId),
    /// No file defines it: a builtin, or a mistake that semantic analysis reports.
    Unknown,
    /// It is this module, which another file imports and this one does not.
    Module(ModuleId),
}

/// Who sees what in a program.
pub(crate) struct Scopes<'a> {
    /// Types and traits with parameters, by the names they have after this pass.
    generic: HashSet<SymId>,
    /// The parameters of the functions of each module with this name.
    functions: HashMap<(ModuleId, SymId), Vec<Vec<SymId>>>,
    paths: Vec<&'a Path>,
    /// Who looks at names in each file: its module, or a number of its own for a law file, which
    /// has imports that its module does not see.
    of_file: Vec<ModuleId>,
    /// The module of everyone who looks at names.
    home: Vec<ModuleId>,
    /// Who looks at the names in the macros of the prelude.
    prelude: ModuleId,
    left_out: HashMap<SymId, Vec<ModuleId>>,
    left_out_macros: HashMap<SymId, Vec<ModuleId>>,
    roots: &'a [(String, PathBuf)],
    defs: HashMap<SymId, Vec<Def>>,
    /// The modules that export something of their own.
    exporting: HashSet<ModuleId>,
    /// The modules that every file sees.
    provided: HashSet<ModuleId>,
    macros: HashMap<SymId, Vec<Macro>>,
    /// The types that each trait asks for, by the name it has after this pass.
    asked: HashMap<SymId, HashSet<SymId>>,
    imports: Vec<Vec<(ModuleId, &'a Import)>>,
    names: HashMap<(ModuleId, SymId), SymId>,
    found: HashMap<(ModuleId, SymId), Found>,
    methods: HashSet<SymId>,
    is_builtin: fn(&str) -> bool,
}

impl<'a> Scopes<'a> {
    /// `items`: those of all files, before macros are expanded.
    pub(crate) fn new(
        items: &[Item],
        graph: &'a Graph,
        is_builtin: fn(&str) -> bool,
        known: &mut ModuleNames,
        interner: &mut Interner,
    ) -> Self {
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
            // Nobody asks for `#assert_size` and the like by name.
            if matches!(interner.resolve(name), ATTRIBUTE_ITEM | STATEMENT_ITEM) {
                continue;
            }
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
            let constant = matches!(item, Item::Binding(b) if b.comptime);
            let is_trait = matches!(item, Item::Trait(_));
            let is_type = is_trait || matches!(item, Item::Struct(_) | Item::Sum(_));
            let known = defs.entry(name).or_default();
            match known.iter_mut().find(|d| d.module == module) {
                Some(def) => {
                    def.exported |= exported;
                    def.state |= state;
                    def.generic |= generic;
                    def.constant |= constant;
                    def.is_type |= is_type;
                    def.is_trait |= is_trait;
                }
                None => known.push(Def {
                    module,
                    exported,
                    state,
                    generic,
                    constant,
                    is_type,
                    is_trait,
                }),
            }
        }
        let imports_of = |module: ModuleId, law: Option<u32>| -> Vec<(ModuleId, &Import)> {
            let uses = graph.imports.get(paths[module]).into_iter().flatten();
            uses.filter(|u| u.only_for == law)
                .filter_map(|u| Some((*ids.get(u.path.as_path())?, u)))
                .collect()
        };
        let mut imports: Vec<_> = (0..paths.len()).map(|m| imports_of(m, None)).collect();
        // A law file sees what the file it is about sees, and what it imports itself.
        let mut home: Vec<ModuleId> = (0..paths.len()).collect();
        let mut view_of_file = of_file.clone();
        let uses = graph.imports.values().flatten();
        let laws: std::collections::BTreeSet<u32> = uses.filter_map(|u| u.only_for).collect();
        for law in laws {
            let Some(view) = view_of_file.get_mut(law as usize) else {
                continue;
            };
            let module = *view;
            *view = home.len();
            home.push(module);
            imports.push(imports_of(module, Some(law)));
        }
        // The macros that every file sees are in none of them.
        let prelude = home.len();
        home.push(prelude);
        imports.push(Vec::new());

        // The entry file's definition keeps the plain name, or else the only exported one. What the
        // language itself provides keeps its name before either: library code means `host` and `len`,
        // whatever a program calls so. All other names say whose they are, so that one which slips
        // past this pass is undefined instead of somebody else's.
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
            let text = interner.resolve(*name);
            let of_language = paths.len() > 1 && super_core::traits::core_trait(text).is_some();
            // A file that writes down a trait of the language does so for itself: the plain name is
            // the trait that everybody means.
            let open = || defs.iter().filter(|d| !(of_language && d.is_trait));
            let mut exported = open().filter(|d| d.exported);
            let provided = paths.len() > 1 && is_builtin(text);
            let before = match known.plain.get(name) {
                // The program starts there, whoever else has one.
                Some(_) if text == "main" => None,
                before => before,
            };
            let keeps = match (open().find(|d| d.module == 0), exported.next()) {
                _ if text == HOST => None,
                _ if provided => None,
                _ if before.is_some() => {
                    let mut own = open().map(|d| d.module);
                    own.find(|m| before.is_some_and(|path| path == stable(*m)))
                }
                (Some(entry), _) => Some(entry.module),
                (None, Some(only)) if exported.next().is_none() => Some(only.module),
                _ => None,
            };
            let given_up = |m: &ModuleId| {
                !known.given_up.is_empty()
                    && (known.given_up).contains(&(stable(*m).to_path_buf(), *name))
            };
            let keeps = keeps.filter(|m| !given_up(m));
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
        let mut macros: HashMap<SymId, Vec<Macro>> = HashMap::new();
        for item in items.iter() {
            let Item::Macro(def) = item else { continue };
            let file = def.span.file_index();
            let module = of_file.get(file as usize).copied().unwrap_or(0);
            macros.entry(def.name).or_default().push(Macro {
                module,
                file,
                exported: def.exported,
            });
        }
        let mut asked: HashMap<SymId, HashSet<SymId>> = HashMap::new();
        for item in items.iter() {
            if let Item::Trait(t) = item {
                let module = of_file.get(t.span.file_index() as usize).copied();
                let own = names.get(&(module.unwrap_or(0), t.name));
                let types = t.members.iter();
                let types = types.filter(|m| matches!(m.kind, MemberKind::Type { .. }));
                let asked = asked.entry(own.copied().unwrap_or(t.name)).or_default();
                asked.extend(types.map(|m| m.name));
            }
        }
        let mut left_out: HashMap<SymId, Vec<ModuleId>> = HashMap::new();
        let mut left_out_macros = left_out.clone();
        for (path, names) in &graph.left_out {
            let Some(module) = ids.get(path.as_path()) else {
                continue;
            };
            for name in names {
                let (all, name) = match name.strip_prefix('#') {
                    Some(name) => (&mut left_out_macros, name),
                    None => (&mut left_out, name.as_str()),
                };
                all.entry(interner.intern(name)).or_default().push(*module);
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
        let mut functions: HashMap<_, Vec<_>> = HashMap::new();
        for item in items.iter() {
            let Item::Function(f) = item else { continue };
            let module = of_file.get(f.span.file_index() as usize).copied();
            let params = f.params.iter().map(|p| {
                let text = plain(interner.resolve(p.name)).into_owned();
                interner.intern(&text)
            });
            let params: Vec<SymId> = params.collect();
            let of = (module.unwrap_or(0), f.name);
            functions.entry(of).or_default().push(params);
        }
        Self {
            generic,
            functions,
            paths,
            of_file: view_of_file,
            home,
            prelude,
            left_out,
            left_out_macros,
            roots: &graph.roots,
            exporting: (graph.exporting.iter())
                .filter_map(|path| ids.get(path.as_path()).copied())
                .collect(),
            provided: (graph.provided.iter())
                .filter_map(|path| ids.get(path.as_path()).copied())
                .collect(),
            macros,
            asked,
            defs,
            imports,
            names,
            found: HashMap::new(),
            methods,
            is_builtin,
        }
    }

    /// Call the definitions that have these plain names something else.
    fn give_up_plain(
        &mut self,
        plain: &HashSet<SymId>,
        known: &mut ModuleNames,
        interner: &mut Interner,
    ) {
        for name in plain {
            let mut defs = self.defs.get(name).into_iter().flatten();
            let def = defs.find(|def| self.own_name(def.module, *name) == *name);
            let Some(def) = def.filter(|_| interner.resolve(*name) != "main") else {
                continue;
            };
            let path = match def.module {
                0 => PathBuf::new(),
                other => self.paths[other].to_path_buf(),
            };
            let number = known.number(&path);
            known.plain.remove(name);
            known.given_up.insert((path, *name));
            let own = format!("{}{SCOPE_MARK}{number}", interner.resolve(*name));
            let own = interner.intern(&own);
            self.names.insert((def.module, *name), own);
            if self.generic.remove(name) {
                self.generic.insert(own);
            }
            if let Some(asked) = self.asked.remove(name) {
                self.asked.insert(own, asked);
            }
        }
        self.found.clear();
    }

    /// What the program's own file calls each definition.
    fn visible(&mut self, interner: &Interner) -> HashMap<SymId, Vec<SymId>> {
        let own = self.defs.iter().flat_map(|(name, defs)| {
            let own = defs.iter().map(|def| self.own_name(def.module, *name));
            own.map(|own| (own, Vec::new()))
        });
        let mut visible: HashMap<SymId, Vec<SymId>> = own.collect();
        let imports = self.imports.first().into_iter().flatten();
        let renamed = imports.flat_map(|(_, import)| import.renames.iter().map(|(_, to)| *to));
        let mut names: Vec<SymId> = renamed.chain(self.defs.keys().copied()).collect();
        names.sort_unstable_by_key(|name| name.index());
        names.dedup();
        for name in names {
            if let Found::Def(own, _) = self.find(0, name, interner) {
                visible.entry(own).or_default().push(name);
            }
        }
        visible
    }

    /// Who looks at names in `file`.
    fn view_of(&self, file: u32) -> ModuleId {
        match file {
            PRELUDE_FILE => self.prelude,
            file => self.of_file.get(file as usize).copied().unwrap_or(0),
        }
    }

    /// Whether the file belongs to the program's own module, as its laws do.
    pub(crate) fn is_entry(&self, file: u32) -> bool {
        self.home[self.view_of(file)] == 0
    }

    /// Whether the language itself gives `text` a meaning, as a function or a trait.
    fn is_provided(&self, text: &str) -> bool {
        (self.is_builtin)(text) || super_core::traits::core_trait(text).is_some()
    }

    /// What `#name` calls when it is written in `file`.
    pub(crate) fn macro_called(&mut self, name: SymId, file: u32, interner: &Interner) -> Called {
        let view = self.view_of(file);
        match self.look_up_macro(view, name, interner) {
            Some(MacroRef::In(file)) => Called::In(file),
            Some(MacroRef::Ambiguous(one, two)) => {
                let text = interner.resolve(name);
                let [one, two] = self.told_apart(view, one, two, interner);
                Called::Ambiguous(Hidden {
                    code: err::E0102,
                    message: format!("macro `#{text}` is exported by both `{one}` and `{two}`"),
                    help: "list the names to import from one of them in braces, without this macro"
                        .to_owned(),
                    is_final: true,
                })
            }
            _ => match self.hidden_macro(view, name, interner) {
                Some(problem) => Called::Hidden(problem),
                None => Called::Other,
            },
        }
    }

    /// Why the file cannot use the macro `#name` of another one, if there is one.
    fn hidden_macro(&mut self, view: ModuleId, name: SymId, interner: &Interner) -> Option<Hidden> {
        let text = interner.resolve(name);
        let module = match self.look_up_macro(view, name, interner) {
            Some(MacroRef::Hidden(module)) => module,
            Some(MacroRef::Private(module)) => {
                let file = self.module_name(module);
                return Some(Hidden {
                    code: err::E0104,
                    message: format!("`#{text}` is private to `{file}`"),
                    help: format!("export it with `+#{text}` there, or define your own"),
                    is_final: false,
                });
            }
            Some(_) => return None,
            None => {
                let left_out = self.left_out_macros.get(&name).map(Vec::as_slice);
                let Some(&[module]) = left_out else {
                    return None;
                };
                if self.find(view, name, interner) != Found::Unknown {
                    return None;
                }
                module
            }
        };
        Some(Hidden {
            code: err::E0102,
            message: format!("macro `#{text}` is not imported"),
            help: self.how_to_import(view, &format!("#{text}"), module),
            is_final: false,
        })
    }

    fn own_name(&self, module: ModuleId, name: SymId) -> SymId {
        self.names.get(&(module, name)).copied().unwrap_or(name)
    }

    fn is_constant(&self, module: ModuleId, name: SymId) -> bool {
        let mut defs = self.defs.get(&name).into_iter().flatten();
        defs.any(|d| d.module == module && d.constant)
    }

    fn is_private_macro(&self, module: ModuleId, name: SymId) -> bool {
        let mut all = self.macros.get(&name).into_iter().flatten();
        all.any(|m| m.module == module && !m.exported)
    }

    /// The file with the exported macro that `module` defines or passes on.
    fn macro_of(&self, module: ModuleId, name: SymId) -> Option<Macro> {
        let known = self.macros.get(&name)?;
        let mut seen = HashSet::from([module]);
        let mut open = vec![module];
        while let Some(module) = open.pop() {
            if let Some(found) = known.iter().find(|m| m.module == module && m.exported) {
                return Some(*found);
            }
            let all = !self.exporting.contains(&module);
            for (from, import) in &self.imports[module] {
                if (all || import.exported) && import.lists_macro(name) && seen.insert(*from) {
                    open.push(*from);
                }
            }
        }
        None
    }

    /// The imports that are seen here: of a law file its own first, then those of its module.
    fn uses(&self, view: ModuleId) -> impl Iterator<Item = &(ModuleId, &Import)> {
        let home = self.home[view];
        let more = (home != view).then(|| &self.imports[home]);
        self.imports[view].iter().chain(more.into_iter().flatten())
    }

    /// Where names are looked for one after the other: what a law file imports, what its module
    /// imports, and then what those import, level by level.
    fn first_levels(&self, view: ModuleId) -> VecDeque<Vec<ModuleId>> {
        let home = self.home[view];
        let mut levels = VecDeque::from([vec![view]]);
        if home != view {
            levels.push_back(vec![home]);
        }
        levels
    }

    /// What `#name` means here: looked for as in [`Self::look_up`].
    fn look_up_macro(
        &mut self,
        view: ModuleId,
        name: SymId,
        interner: &Interner,
    ) -> Option<MacroRef> {
        let home = self.home[view];
        let known = self.macros.get(&name)?;
        // A law file sees what the file it is about keeps private.
        if let Some(own) = known.iter().find(|m| m.module == home) {
            return Some(MacroRef::In(own.file));
        }
        let defs = self.defs.get(&name).map_or(&[][..], Vec::as_slice);
        if defs.iter().any(|d| d.module == home) {
            return None;
        }
        let mut seen = HashSet::from([view, home]);
        let mut levels = self.first_levels(view);
        let mut next = Vec::new();
        while let Some(level) = levels.pop_front() {
            let direct = level.iter().any(|from| [view, home].contains(from));
            let mut here: Vec<Macro> = Vec::new();
            for from in level {
                for (target, import) in &self.imports[from] {
                    if import.lists_macro(name)
                        && let Some(found) = self.macro_of(*target, name)
                        && here.iter().all(|m| m.module != found.module)
                    {
                        here.push(found);
                    }
                    if import.selectors.is_none() && seen.insert(*target) {
                        next.push(*target);
                    }
                }
            }
            match here[..] {
                [] if levels.is_empty() && !next.is_empty() => {
                    levels.push_back(std::mem::take(&mut next));
                }
                [] => {}
                [one] => {
                    // `use a.{#LIMIT}` and `use b.{#LIMIT}`, where one is a constant.
                    let listed = self.uses(view).filter(|(_, i)| i.macros.contains(&name));
                    let mut listed = listed.filter_map(|(from, _)| {
                        let none = self.macro_of(*from, name).is_none();
                        self.exporter_of(*from, name).filter(|_| none)
                    });
                    return Some(match listed.next() {
                        Some((other, _)) if direct => MacroRef::Ambiguous(one.module, other),
                        _ => MacroRef::In(one.file),
                    });
                }
                [one, two, ..] => return Some(MacroRef::Ambiguous(one.module, two.module)),
            }
        }
        // `#name` may also be a constant or a function here.
        if let Found::Def(_, module) = self.find(view, name, interner) {
            let (of, plain) = self.exporter_of(module, name).unwrap_or((module, name));
            // Whoever writes `#name` does not mean the function if its file has the macro too.
            let both = !self.is_constant(of, plain) && self.macro_of(module, name).is_some();
            return both.then_some(MacroRef::Hidden(module));
        }
        let known = &self.macros[&name];
        let hidden = known.iter().find(|m| m.exported);
        Some(match hidden {
            Some(hidden) => MacroRef::Hidden(hidden.module),
            None => MacroRef::Private(known[0].module),
        })
    }

    /// Whether an import of `target` brings the value `name`. `#LIMIT` in the braces is a constant
    /// if there is no such macro.
    fn picks(&self, target: ModuleId, import: &Import, name: SymId) -> bool {
        import.brings(name)
            || import.macros.contains(&name) && self.macro_of(target, name).is_none()
    }

    fn exports(&self, module: ModuleId, name: SymId) -> bool {
        let defs = self.defs.get(&name).into_iter().flatten();
        defs.into_iter().any(|d| d.module == module && d.exported)
    }

    /// What `name` means to `view`.
    fn find(&mut self, view: ModuleId, name: SymId, interner: &Interner) -> Found {
        if let Some(found) = self.found.get(&(view, name)) {
            return *found;
        }
        let found = self.look_up(view, name, interner);
        self.found.insert((view, name), found);
        found
    }

    fn look_up(&self, view: ModuleId, name: SymId, interner: &Interner) -> Found {
        let home = self.home[view];
        let text = interner.resolve(name);
        let defs = self.defs.get(&name).map_or(&[][..], Vec::as_slice);
        if defs.iter().any(|d| d.module == home) {
            return Found::Def(self.own_name(home, name), home);
        }
        // `use shapes.{Circle as Round}`
        let renamed = |(from, import): &(ModuleId, &Import)| {
            let (original, _) = import.renames.iter().find(|(_, local)| *local == name)?;
            Some(
                self.exporter_of(*from, *original)
                    .unwrap_or((*from, *original)),
            )
        };
        for from in self.first_levels(view).into_iter().flatten() {
            let mut all = self.imports[from].iter().filter_map(renamed);
            if let Some((one, original)) = all.next() {
                return match all.find(|other| *other != (one, original)) {
                    Some((two, _)) => Found::Ambiguous(one, two),
                    None => Found::Def(self.own_name(one, original), one),
                };
            }
        }
        // Imports first, then what the imported modules import, level by level. What is listed in
        // braces is all that such an import brings.
        let mut seen = HashSet::from([view, home]);
        let mut levels = self.first_levels(view);
        let mut next = Vec::new();
        while let Some(level) = levels.pop_front() {
            let mut here: Vec<(ModuleId, SymId)> = Vec::new();
            for from in level {
                let direct = from == view || from == home;
                let all = !self.exporting.contains(&from);
                for use_ in &self.imports[from] {
                    let (target, import) = use_;
                    let found = match &import.selectors {
                        // `+use shapes.{Circle as Round}` in an imported module.
                        Some(_)
                            if !direct && (all || import.exported) && renamed(use_).is_some() =>
                        {
                            renamed(use_)
                        }
                        None => self.exports(*target, name).then_some((*target, name)),
                        Some(_) if self.picks(*target, import, name) => {
                            self.exporter_of(*target, name)
                        }
                        Some(_) => None,
                    };
                    if let Some(target) = found
                        && !here.contains(&target)
                    {
                        here.push(target);
                    }
                    if import.selectors.is_none() && seen.insert(*target) {
                        next.push(*target);
                    }
                }
            }
            match here[..] {
                [] if !levels.is_empty() => {}
                // What the language provides keeps its meaning unless this file itself imports
                // another: `abs` must not change with what a library happens to use.
                [] if self.is_provided(text) => return Found::Unknown,
                [] if next.is_empty() => {}
                [] => levels.push_back(std::mem::take(&mut next)),
                [(one, name)] => return Found::Def(self.own_name(one, name), one),
                [(one, _), (two, _), ..] => return Found::Ambiguous(one, two),
            }
        }
        if let Some(def) = defs
            .iter()
            .find(|d| d.exported && self.provided.contains(&d.module))
        {
            return Found::Def(self.own_name(def.module, name), def.module);
        }
        if text == HOST || (self.is_builtin)(text) && defs.iter().any(|d| d.module == 0) {
            return Found::Unknown;
        }
        // Exported by a file that this one does not import, but another one does.
        let mut exported = defs.iter().filter(|d| d.exported).map(|d| d.module);
        match (exported.next(), exported.next()) {
            (Some(one), None) => Found::Elsewhere(self.own_name(one, name), one),
            (Some(one), Some(two)) => Found::Ambiguous(one, two),
            (None, _) => match self.left_out.get(&name).map(Vec::as_slice) {
                Some([module]) if !crate::parser::is_builtin_type(text) => Found::LeftOut(*module),
                _ => match defs.first() {
                    Some(def) => Found::Private(def.module),
                    None => self.module_elsewhere(view, name),
                },
            },
        }
    }

    fn module_elsewhere(&self, view: ModuleId, name: SymId) -> Found {
        let is_it = |(_, import): &&(ModuleId, &Import)| import.namespace == Some(name);
        match self.imports.iter().flatten().find(is_it) {
            Some((module, _)) if self.uses(view).find(is_it).is_none() => Found::Module(*module),
            _ => Found::Unknown,
        }
    }

    fn module_name(&self, module: ModuleId) -> String {
        let path = self.paths[module];
        let stem = path.file_stem().unwrap_or(path.as_os_str());
        stem.to_string_lossy().into_owned()
    }

    /// What to write to get `name` from `module` in this file, or why there is nothing to write.
    fn how_to_import(&self, view: ModuleId, name: &str, module: ModuleId) -> String {
        match self.path_name(view, module) {
            Some(path) => format!("write `use {path}.{{{name}}}`"),
            None => format!(
                "`{}` is outside of this file's folder: a file can import what is next to it, or \
                 in a folder there",
                self.module_name(module)
            ),
        }
    }

    /// What to write after `use` in this file: `std.math.core`, or `lib.shapes`.
    fn path_name(&self, view: ModuleId, module: ModuleId) -> Option<String> {
        let path = self.paths[module].with_extension("");
        let dotted = |path: &Path| {
            let parts: Vec<_> = path.iter().map(|part| part.to_string_lossy()).collect();
            parts.join(".")
        };
        let parts: Vec<_> = path.iter().map(|part| part.to_string_lossy()).collect();
        let std = |part: &std::borrow::Cow<str>| part.trim_end_matches(':') == "stdlib";
        if let Some(at) = parts
            .iter()
            .rposition(std)
            .filter(|at| at + 1 < parts.len())
        {
            return Some(format!("std.{}", parts[at + 1..].join(".")));
        }
        let here = self
            .paths
            .get(self.home[view])
            .and_then(|path| path.parent());
        if let Some(rest) = here.and_then(|here| path.strip_prefix(here).ok()) {
            return Some(dotted(rest));
        }
        for (name, root) in self.roots {
            if let Ok(rest) = path.strip_prefix(root) {
                return Some(match rest.to_str() {
                    Some("lib" | "macros") => name.clone(),
                    _ => format!("{name}.{}", dotted(rest)),
                });
            }
        }
        None
    }

    /// What this file calls `module`: `l` after `use left as l`.
    fn called(&self, view: ModuleId, module: ModuleId, interner: &Interner) -> String {
        let mut uses = self.uses(view);
        let import = uses.find(|(target, _)| *target == module);
        match import.and_then(|(_, import)| import.namespace) {
            Some(name) => interner.resolve(name).to_owned(),
            None => self.module_name(module),
        }
    }

    /// Names for two modules. If the file calls both the same, their paths.
    fn told_apart(
        &self,
        view: ModuleId,
        one: ModuleId,
        two: ModuleId,
        interner: &Interner,
    ) -> [String; 2] {
        let [a, b] = [one, two].map(|module| self.called(view, module, interner));
        if a != b {
            return [a, b];
        }
        [one, two].map(|module| self.path_name(view, module).unwrap_or_else(|| a.clone()))
    }

    /// What to say about a name that this file cannot use.
    fn explain(
        &self,
        view: ModuleId,
        name: SymId,
        found: Found,
        interner: &Interner,
    ) -> Option<Hidden> {
        let text = interner.resolve(name);
        let (code, message, help) = match found {
            Found::Private(module) => (
                err::E0104,
                format!("`{text}` is private to `{}`", self.module_name(module)),
                format!("export it with `+{text}` there, or define your own"),
            ),
            Found::Ambiguous(one, two) => {
                let same = self.called(view, one, interner) == self.called(view, two, interner);
                let [one, two] = self.told_apart(view, one, two, interner);
                let help = match same {
                    true => format!("import one of them under another name: `use {two} as …`"),
                    false => format!("say which: `{one}.{text}` or `{two}.{text}`"),
                };
                (
                    err::E0102,
                    format!("`{text}` is exported by both `{one}` and `{two}`"),
                    help,
                )
            }
            Found::Elsewhere(_, module) | Found::LeftOut(module) => (
                err::E0102,
                format!("`{text}` is not imported"),
                self.how_to_import(view, text, module),
            ),
            Found::Module(module) => (
                err::E0102,
                format!("`{text}` is not imported"),
                match self.path_name(view, module) {
                    Some(path) => format!("write `use {path}` at the top of this file"),
                    None => "import its file with `use`".to_owned(),
                },
            ),
            Found::Def(..) | Found::Unknown => return None,
        };
        Some(Hidden {
            code,
            message,
            help,
            is_final: false,
        })
    }

    /// The name of what `module` exports as `name`: a definition of its own, or one that it
    /// passes on with `+use`. A file that exports nothing itself passes all its imports on.
    fn exported_by(&self, module: ModuleId, name: SymId) -> Option<SymId> {
        let (module, name) = self.exporter_of(module, name)?;
        Some(self.own_name(module, name))
    }

    /// The module that defines what `module` exports as `name`, and its name there.
    fn exporter_of(&self, module: ModuleId, name: SymId) -> Option<(ModuleId, SymId)> {
        let mut seen = HashSet::from([module]);
        let mut level = vec![(module, name)];
        while let Some((module, name)) = level.pop() {
            if self.exports(module, name) {
                return Some((module, name));
            }
            let all = !self.exporting.contains(&module);
            for (from, import) in self.imports[module].iter().rev() {
                let renamed = import.renames.iter().find(|(_, local)| *local == name);
                let original = renamed.map_or(name, |(original, _)| *original);
                if (all || import.exported)
                    && (renamed.is_some() || self.picks(*from, import, original))
                    && seen.insert(*from)
                {
                    level.push((*from, original));
                }
            }
        }
        None
    }
}

/// Change every name in `items` to that of the definition it means. `touched`: the positions of
/// the items that called macros.
pub(crate) fn resolve(
    items: &mut [Item],
    touched: &HashSet<usize>,
    mut scopes: Scopes,
    known: &mut ModuleNames,
    interner: &mut Interner,
    diagnostics: &mut Diagnostics,
) -> Renamed {
    let before = items.to_vec();
    let reported = diagnostics.len();
    let mut clashes = Clashes::default();
    let mut variables_make_room = known.settled;
    let mut rounds = 0;
    let round = loop {
        rounds += 1;
        let mut round = Round::default();
        let found = round.run(
            items,
            touched,
            &mut scopes,
            &mut clashes,
            interner,
            diagnostics,
        );
        // Nothing makes room for `main`.
        if !found || rounds == MOST_ROUNDS {
            break round;
        }
        if variables_make_room {
            for (at, names) in clashes.definitions.drain() {
                clashes.apart.entry(at).or_default().extend(names);
            }
            // The types that a type or trait declares in itself cannot: other items name them.
            variables_make_room = false;
        } else {
            let definitions = clashes.definitions.drain().flat_map(|(_, names)| names);
            scopes.give_up_plain(&definitions.collect(), known, interner);
        }
        items.clone_from_slice(&before);
        diagnostics.truncate(reported);
    };
    known.settled = true;
    let visible = scopes.visible(interner);
    Renamed {
        names: (scopes.names.iter())
            .map(|((module, name), own)| ((scopes.paths[*module].to_path_buf(), *name), *own))
            .collect(),
        hidden: round.hidden,
        used: round.used,
        stores: round.stores,
        visible,
    }
}

/// Where a variable has the name of something else that is meant next to it: by a macro, by
/// `module.name`, or under another name.
#[derive(Default)]
struct Clashes {
    /// Definitions that have to be called something else, by the item with the variable.
    definitions: HashMap<usize, HashSet<SymId>>,
    /// What the language provides keeps its name, and so does what a running program has. Here the
    /// variables of an item get another one.
    apart: HashMap<usize, HashSet<SymId>>,
}

/// Names are looked up, variables make room, definitions do, and names are looked up again.
const MOST_ROUNDS: usize = 4;

/// What [`resolve`] finds out on the way.
#[derive(Default)]
struct Round {
    hidden: HiddenNames,
    used: HashSet<SymId>,
    stores: HashMap<usize, HashSet<SymId>>,
}

impl Round {
    /// Look up every name. Says whether `clashes` has new ones.
    fn run(
        &mut self,
        items: &mut [Item],
        touched: &HashSet<usize>,
        scopes: &mut Scopes,
        clashes: &mut Clashes,
        interner: &mut Interner,
        diagnostics: &mut Diagnostics,
    ) -> bool {
        let mut found = false;
        let mut pass = Pass {
            scopes,
            hidden: HashMap::new(),
            hidden_as: HashMap::new(),
            given: HashSet::new(),
            interner,
            diagnostics,
            module: 0,
            in_code: false,
            locals: HashMap::new(),
            bound: HashSet::new(),
            meant: HashSet::new(),
            provided: HashSet::new(),
            apart: HashSet::new(),
            used: HashSet::new(),
            stores: HashSet::new(),
            type_params: Vec::new(),
            reported: HashSet::new(),
        };
        pass.check_selectors();
        for (at, item) in items.iter_mut().enumerate() {
            pass.bound.clear();
            pass.meant.clear();
            pass.provided.clear();
            pass.apart = clashes.apart.get(&at).cloned().unwrap_or_default();
            pass.item(item);
            let is_trait = |name: &SymId| {
                super_core::traits::core_trait(pass.interner.resolve(*name)).is_some()
            };
            let (mut provided, others): (HashSet<SymId>, HashSet<SymId>) =
                (pass.meant.intersection(&pass.bound).copied()).partition(is_trait);
            if !others.is_empty() {
                clashes.definitions.insert(at, others);
                found = true;
            }
            provided.extend(pass.provided.intersection(&pass.bound).copied());
            if !provided.is_empty() {
                let apart = clashes.apart.entry(at).or_default();
                let before = apart.len();
                apart.extend(provided);
                found |= apart.len() > before;
            }
            if touched.contains(&at) {
                // Fields, cases and keys are the same in every file.
                walk_item(&mut Unwritten(pass.interner), item);
            }
            if !pass.stores.is_empty() {
                self.stores.insert(at, std::mem::take(&mut pass.stores));
            }
        }
        (self.hidden, self.used) = (pass.hidden, pass.used);
        found
    }
}

/// Takes the file out of the words that a macro wrote.
struct Unwritten<'a>(&'a mut Interner);

impl Rewrite for Unwritten<'_> {
    fn word(&mut self, name: &mut SymId) {
        if let Some(plain) = unwritten(self.0.resolve(*name)) {
            *name = self.0.intern(&plain);
        }
    }

    fn binder(&mut self, name: &mut SymId) {
        self.word(name);
    }
}

/// What [`resolve`] changed.
#[derive(Debug, Default)]
pub(crate) struct Renamed {
    /// Definitions that lost their plain name.
    pub names: HashMap<(PathBuf, SymId), SymId>,
    pub hidden: HiddenNames,
    /// The definitions of other files that the program's own file uses, as they are called now.
    pub used: HashSet<SymId>,
    /// The states of other files that macros store to, by the position of the item.
    pub stores: HashMap<usize, HashSet<SymId>>,
    /// See [`crate::ast::Module::visible`].
    pub visible: HashMap<SymId, Vec<SymId>>,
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
/// What the types and traits of a program call their methods.
pub(crate) fn method_names(items: &[Item]) -> HashSet<SymId> {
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

struct Pass<'a, 's> {
    scopes: &'a mut Scopes<'s>,
    hidden: HiddenNames,
    /// What stands for a name, or for a macro, that a file cannot use.
    hidden_as: HashMap<(ModuleId, SymId, bool), SymId>,
    /// The types that the traits of the type ask for that is being rewritten. It may leave out
    /// what has a default, and has the name all the same.
    given: HashSet<SymId>,
    interner: &'a mut Interner,
    diagnostics: &'a mut Diagnostics,
    /// Who looks at the names being rewritten.
    module: ModuleId,
    /// Inside of a body, where semantic analysis says what is wrong with a name.
    in_code: bool,
    /// Names that hide a definition here, and what the variable is called from now on. One that a
    /// macro made is here twice, as the macro writes it and as the caller does.
    locals: HashMap<SymId, SymId>,
    /// The variables and type parameters of this item.
    bound: HashSet<SymId>,
    /// The definitions that are meant in it, whatever variable has their name there.
    meant: HashSet<SymId>,
    /// The same for functions of the language itself.
    provided: HashSet<SymId>,
    /// Variables that have to make room for those.
    apart: HashSet<SymId>,
    /// See [`Renamed`].
    used: HashSet<SymId>,
    stores: HashSet<SymId>,
    /// `T` in the type `Stack[T]` that is being rewritten, and what it is called from now on.
    type_params: Vec<(SymId, SymId)>,
    reported: HashSet<(ModuleId, SymId)>,
}

/// A name, and what is known about it by the word that is written there.
#[derive(Clone, Copy)]
struct Word {
    /// As the source spells it.
    name: SymId,
    /// Who looks at it.
    view: ModuleId,
    /// Whether a macro wrote it.
    of_macro: bool,
}

impl Pass<'_, '_> {
    /// `sym` may carry the file that it was written in.
    fn word(&mut self, sym: SymId) -> Word {
        match writer(self.interner.resolve(sym)) {
            None => Word {
                name: sym,
                view: self.module,
                of_macro: false,
            },
            Some((text, file)) => {
                let text = text.to_owned();
                Word {
                    name: self.interner.intern(&text),
                    view: self.scopes.view_of(file),
                    of_macro: true,
                }
            }
        }
    }

    /// Run `inner` with the name as it is spelled, looked at from the file it was written in.
    fn at_word<T>(&mut self, sym: SymId, inner: impl FnOnce(&mut Self, SymId) -> T) -> T {
        let word = self.word(sym);
        let outer = std::mem::replace(&mut self.module, word.view);
        let out = inner(self, word.name);
        self.module = outer;
        out
    }

    fn find(&mut self, name: SymId) -> Found {
        self.scopes.find(self.module, name, self.interner)
    }

    fn own_name(&self, module: ModuleId, name: SymId) -> SymId {
        self.scopes.own_name(module, name)
    }

    /// The variable that `sym` means, if it is one. What a macro writes is a variable that it made
    /// itself, then something that its file knows, and only then a variable of the caller. What the
    /// language provides is `called`: `len(x)`.
    fn variable(&mut self, sym: SymId, called: bool) -> Option<SymId> {
        if let Some(own) = self.locals.get(&sym) {
            return Some(*own);
        }
        let word = self.word(sym);
        if !word.of_macro {
            return None;
        }
        let own = *self.locals.get(&word.name)?;
        let text = self.interner.resolve(word.name);
        let provided = text == HOST || called && (self.scopes.is_builtin)(text);
        let known = provided
            || self.at_word(sym, |this, name| matches!(this.find(name), Found::Def(..)))
            || self.is_namespace(sym);
        (!known).then_some(own)
    }

    fn is_namespace(&mut self, sym: SymId) -> bool {
        let word = self.word(sym);
        let mut uses = self.scopes.uses(word.view);
        uses.any(|(_, import)| import.namespace == Some(word.name))
    }

    /// What a variable or type parameter of this item is called from now on.
    fn called_apart(&mut self, name: SymId) -> SymId {
        if !self.apart.contains(&name) {
            return name;
        }
        let text = format!("{}{SCOPE_MARK}{APART}", self.interner.resolve(name));
        self.interner.intern(&text)
    }

    /// Introduce a variable.
    fn declare(&mut self, name: &mut SymId) {
        let word = self.word(*name);
        let own = self.called_apart(word.name);
        self.locals.insert(*name, own);
        self.locals.insert(word.name, own);
        self.bound.insert(own);
        // The variable of a macro is not the `state` of the file that calls it.
        if word.of_macro && self.is_state(self.scopes.home[self.module], word.name) {
            self.meant
                .insert(self.own_name(self.scopes.home[self.module], word.name));
        }
        *name = own;
    }

    fn is_state(&self, module: ModuleId, name: SymId) -> bool {
        let mut defs = self.scopes.defs.get(&name).into_iter().flatten();
        defs.any(|def| def.module == module && def.state)
    }

    /// `use a.{b, #c}`: `a` has to export a `b` and a macro `#c`.
    fn check_selectors(&mut self) {
        for module in 0..self.scopes.imports.len() {
            self.module = module;
            for (from, import) in self.scopes.imports[module].clone() {
                let names: HashSet<SymId> = import.selectors.iter().flatten().copied().collect();
                let mut names: Vec<SymId> = names.into_iter().collect();
                names.sort_unstable();
                for name in names {
                    let value = self.scopes.exporter_of(from, name);
                    let is_macro = self.scopes.macro_of(from, name).is_some();
                    if import.lists(name) && value.is_none() {
                        if is_macro {
                            let text = self.interner.resolve(name);
                            self.diagnostics.error_code_help(
                                DiagnosticKind::Type,
                                import.span,
                                err::E0101,
                                format!("`{text}` is a macro"),
                                format!("write `#{text}` in the list"),
                            );
                        } else {
                            self.report_not_exported(from, name, import.span);
                        }
                    }
                    if !import.macros.contains(&name) || is_macro {
                        continue;
                    }
                    let (file, text) = (self.called(from), self.interner.resolve(name));
                    if self.scopes.is_private_macro(from, name) {
                        self.diagnostics.error_code_help(
                            DiagnosticKind::Type,
                            import.span,
                            err::E0104,
                            format!("`#{text}` is private to `{file}`"),
                            format!("export it with `+#{text}` there, or define your own"),
                        );
                    } else if let Some((module, own)) = value {
                        if !self.scopes.is_constant(module, own) {
                            self.diagnostics.error_code_help(
                                DiagnosticKind::Type,
                                import.span,
                                err::E0101,
                                format!("module `{file}` has no macro `#{text}`"),
                                format!("write `{text}` in the list for what has this name there"),
                            );
                        }
                    } else {
                        self.report_not_exported(from, name, import.span);
                    }
                }
            }
        }
    }

    /// What this file calls `module`: `l` after `use left as l`.
    fn called(&self, module: ModuleId) -> String {
        self.scopes.called(self.module, module, self.interner)
    }

    /// The name that stands for one which this file cannot use. Macros may still make a variable
    /// or a field of it; whoever finds that it means nothing says what is wrong.
    fn hidden_name(&mut self, name: SymId, is_macro: bool, problem: Hidden) -> SymId {
        let key = (self.module, name, is_macro);
        if let Some(known) = self.hidden_as.get(&key) {
            return *known;
        }
        let number = HIDDEN + u32::try_from(self.hidden.len()).unwrap_or(0);
        let text = format!("{}{SCOPE_MARK}{number}", self.interner.resolve(name));
        let sym = self.interner.intern(&text);
        self.hidden.insert(sym, problem);
        self.hidden_as.insert(key, sym);
        sym
    }

    fn hide(&mut self, name: SymId, found: Found) -> SymId {
        self.uses_both(name, found);
        match self.scopes.explain(self.module, name, found, self.interner) {
            Some(problem) => self.hidden_name(name, false, problem),
            None => name,
        }
    }

    fn report(&mut self, name: SymId, span: Span, found: Found) {
        self.uses_both(name, found);
        if !self.reported.insert((self.module, name)) {
            return;
        }
        if let Some(problem) = self.scopes.explain(self.module, name, found, self.interner) {
            self.diagnostics.error_code_help(
                DiagnosticKind::Type,
                span,
                problem.code,
                problem.message,
                problem.help,
            );
        }
    }

    /// The imports of a name that two of them export are not idle.
    fn uses_both(&mut self, name: SymId, found: Found) {
        if let Found::Ambiguous(one, two) = found
            && self.scopes.home[self.module] == 0
        {
            let of_them =
                (self.scopes.uses(self.module)).filter(|(from, _)| [one, two].contains(from));
            let own = of_them.map(|(from, import)| {
                let renamed = import.renames.iter().find(|(_, to)| *to == name);
                self.own_name(*from, renamed.map_or(name, |(original, _)| *original))
            });
            let own: Vec<SymId> = own.collect();
            self.used.extend(own);
        }
    }

    /// The definition that a name turned out to mean.
    fn uses(&mut self, own: SymId, from: ModuleId, word: Word) {
        if from != 0 && self.scopes.home[word.view] == 0 {
            self.used.insert(own);
        }
        // A plain name here is what the variables around it leave of the file's names.
        if word.of_macro || own != word.name {
            self.meant.insert(own);
        }
    }

    /// Change a reference to the name of the definition it means.
    fn name(&mut self, name: &mut SymId, span: Span) {
        self.name_of(name, false, span);
    }

    fn name_of(&mut self, name: &mut SymId, called: bool, span: Span) {
        if let Some(own) = self.variable(*name, called) {
            *name = own;
            return;
        }
        let word = self.word(*name);
        *name = word.name;
        if self.given.contains(name) {
            return;
        }
        self.meaning(name, word, called, span);
    }

    fn meaning(&mut self, name: &mut SymId, word: Word, called: bool, span: Span) {
        let outer = std::mem::replace(&mut self.module, word.view);
        match self.find(*name) {
            Found::Def(own, from) => {
                self.uses(own, from, word);
                *name = own;
            }
            Found::Unknown if self.interner.resolve(*name) == crate::routes::REGISTER => {
                crate::routes::needs_http(span, self.diagnostics);
            }
            Found::Unknown => {
                if word.of_macro && called {
                    self.provided.insert(*name);
                }
            }
            Found::Private(_) if (self.scopes.is_builtin)(self.interner.resolve(*name)) => {}
            // Semantic analysis says it, if the code stays.
            found if self.in_code || matches!(found, Found::LeftOut(_)) => {
                *name = self.hide(*name, found);
            }
            found => {
                self.report(*name, span, found);
                // Reported once: semantic analysis goes on with one of them.
                if let Found::Ambiguous(module, _) | Found::Private(module) = found {
                    *name = self.own_name(module, *name);
                } else if let Found::Elsewhere(own, _) = found {
                    *name = own;
                }
            }
        }
        self.module = outer;
    }

    /// `#name`, which is no macro: a constant, or a function that runs while compiling.
    fn comptime_name(&mut self, name: &mut SymId, span: Span) {
        if let Some(own) = self.variable(*name, false) {
            *name = own;
            return;
        }
        let word = self.word(*name);
        *name = word.name;
        match (self.scopes).hidden_macro(word.view, word.name, self.interner) {
            Some(problem) => {
                let outer = std::mem::replace(&mut self.module, word.view);
                *name = self.hidden_name(word.name, true, problem);
                self.module = outer;
            }
            None => self.meaning(name, word, false, span),
        }
    }

    /// The module that `expr` names, as in `http.ok()`.
    fn namespace(&mut self, expr: &Expr) -> Option<ModuleId> {
        let Expr::Ident(name, _) = expr else {
            return None;
        };
        if self.variable(*name, false).is_some() {
            return None;
        }
        let word = self.word(*name);
        let mut uses = self.scopes.uses(word.view);
        uses.find(|(_, import)| import.namespace == Some(word.name))
            .map(|(module, _)| *module)
    }

    /// The name of what `module` exports as `name`, or an error.
    fn member(&mut self, module: ModuleId, name: SymId, span: Span) -> Option<SymId> {
        let word = self.word(name);
        let own = self.scopes.exported_by(module, word.name);
        match own {
            Some(own) => {
                self.uses(own, module, word);
                self.meant.insert(own);
            }
            None => self.report_not_exported(module, word.name, span),
        }
        own
    }

    fn report_not_exported(&mut self, module: ModuleId, name: SymId, span: Span) {
        let text = self.interner.resolve(name);
        let file = self.called(module);
        let defs = self.scopes.defs.get(&name).map_or(&[][..], Vec::as_slice);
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
        let left_out = self.scopes.uses(self.module).any(|(from, import)| {
            *from == module && (import.selectors.iter()).any(|names| !names.contains(&name))
        });
        let help = match (others.next(), others.next()) {
            _ if left_out => {
                format!("only the names in the braces are imported; add `{text}` if it is there")
            }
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

    fn enter(&mut self, span: Span) {
        self.module = self.scopes.view_of(span.file_index());
        self.locals.clear();
        self.in_code = false;
        self.type_params.clear();
    }

    fn definition(&mut self, name: &mut SymId, span: Span) {
        self.enter(span);
        *name = self.own_name(self.scopes.home[self.module], *name);
    }

    fn item(&mut self, item: &mut Item) {
        let extends = matches!(item, Item::Extend(_));
        self.given.clear();
        if let Item::Struct(StructDef { traits, span, .. })
        | Item::Extend(StructDef { traits, span, .. })
        | Item::Sum(SumDef { traits, span, .. }) = &*item
        {
            self.enter(*span);
            for name in traits.clone() {
                let own = match self.find(name) {
                    Found::Def(own, _) | Found::Elsewhere(own, _) => own,
                    _ => name,
                };
                self.given
                    .extend(self.scopes.asked.get(&own).into_iter().flatten());
            }
        }
        match item {
            Item::Use(_) => {}
            Item::Binding(b) => {
                self.definition(&mut b.name, b.span);
                if let Some(ty) = &mut b.ty {
                    self.ty(ty);
                }
                self.attrs(&mut b.attrs);
                self.code(&mut b.value);
            }
            Item::State(s) => {
                self.definition(&mut s.name, s.span);
                if let Some(ty) = &mut s.ty {
                    self.ty(ty);
                }
                self.code(&mut s.value);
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
                        self.code(value);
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
                    self.in_code = false;
                    self.type_names();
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
                self.in_code = true;
                self.block(&mut t.body);
            }
            // Its words are looked up where it is used.
            Item::Macro(_) => {}
        }
    }

    /// A value outside of any function.
    fn code(&mut self, value: &mut Expr) {
        self.in_code = true;
        self.expr(value);
        self.in_code = false;
    }

    fn type_params(&mut self, params: &mut [TypeParam]) {
        for param in &mut *params {
            let own = self.called_apart(param.name);
            self.type_params.push((param.name, own));
            param.name = own;
        }
        self.type_names();
        self.bounds(params);
    }

    /// The parameters of a type are names in all of it.
    fn type_names(&mut self) {
        self.locals.extend(self.type_params.iter().copied());
        self.bound
            .extend(self.type_params.iter().map(|(_, own)| *own));
    }

    /// `[T: Turn[U], U]`: a bound may mention every parameter.
    fn bounds(&mut self, params: &mut [TypeParam]) {
        for param in params {
            for bound in &mut param.bounds {
                self.name(bound, param.span);
            }
            self.trait_args(&mut param.args);
        }
    }

    /// Types and constants of a type or trait. The names of the types are local to it.
    fn members(&mut self, members: &mut [Member]) {
        let types = members
            .iter()
            .filter(|m| matches!(m.kind, MemberKind::Type { .. }));
        let types = types.map(|member| (member.name, member.name));
        self.type_params.extend(types);
        self.type_names();
        for member in members.iter_mut() {
            if let MemberKind::Type {
                bounds,
                args,
                value,
            } = &mut member.kind
            {
                // In `Item: type = Item` the second one is not the first.
                let own = self.locals.remove(&member.name);
                for bound in bounds {
                    self.name(bound, member.span);
                }
                self.trait_args(args);
                if let Some(value) = value {
                    self.ty(value);
                }
                self.locals.extend(own.map(|own| (member.name, own)));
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
                ..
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
        if self.variable(name, false).is_some() {
            return false;
        }
        match self.at_word(name, |this, name| this.find(name)) {
            Found::Def(own, _) | Found::Elsewhere(own, _) => self.scopes.generic.contains(&own),
            _ => false,
        }
    }

    fn function(&mut self, f: &mut Function) {
        self.locals.clear();
        self.in_code = false;
        self.type_names();
        if let Some(owner) = &mut f.owner {
            self.name(owner, f.span);
        }
        for param in &mut f.generics {
            let own = self.called_apart(param.name);
            self.locals.insert(param.name, own);
            self.bound.insert(own);
            param.name = own;
        }
        self.bounds(&mut f.generics);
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
        // `t: type` parameters are types in the rest of the signature. The others are values: in
        // `(User: User)` the second one is the type.
        let is_type = |param: &Param| matches!(param.ty, TypeExpr::Type(_));
        for param in params.iter_mut().filter(|p| is_type(p)) {
            self.declare(&mut param.name);
        }
        for param in &mut *params {
            self.ty(&mut param.ty);
        }
        for param in params.iter_mut().filter(|p| !is_type(p)) {
            self.declare(&mut param.name);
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
        self.in_code = true;
        match body {
            FnBody::Expr(e) => self.expr(e),
            FnBody::Block(b) => self.block(b),
        }
    }

    fn ty(&mut self, ty: &mut TypeExpr) {
        match ty {
            TypeExpr::Named(name, span) => {
                // A function called `bool` changes nothing about the type.
                let word = self.word(*name).name;
                let text = self.interner.resolve(word);
                let builtin = crate::parser::is_builtin_type(text)
                    || matches!(text, "duration" | "int" | "i128");
                if !builtin || self.at_word(*name, Self::is_type_here) {
                    let is_param = self.variable(*name, false).is_some();
                    self.name(name, *span);
                    // `(port: port)`: what tests the parameter means the type.
                    if !is_param {
                        self.meant.insert(*name);
                    }
                }
            }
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

    fn is_type_here(&mut self, name: SymId) -> bool {
        let Found::Def(_, module) = self.find(name) else {
            return false;
        };
        let mut defs = self.scopes.defs.get(&name).into_iter().flatten();
        defs.any(|d| d.module == module && d.is_type)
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

    /// Run `inner`; the variables that it declares end with it.
    fn scoped(&mut self, inner: impl FnOnce(&mut Self)) {
        let outer = self.locals.clone();
        inner(self);
        self.locals = outer;
    }

    /// `name = …` in a function: a store into the file's state, a change of a variable, or a new
    /// one.
    fn bind(&mut self, name: &mut SymId, typed: bool, span: Span) {
        if typed {
            return self.declare(name);
        }
        if let Some(own) = self.variable(*name, false) {
            *name = own;
            return;
        }
        let word = self.word(*name);
        if !self.is_state(self.scopes.home[word.view], word.name) {
            return self.declare(name);
        }
        self.name(name, span);
        if word.of_macro {
            self.stores.insert(*name);
        }
    }

    /// What a block declares ends with it.
    fn block(&mut self, block: &mut Block) {
        self.scoped(|this| this.open_block(block));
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
            Stmt::Expr(e) | Stmt::Fail(e, _) | Stmt::Claim { value: e, .. } => self.expr(e),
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
                self.scoped(|this| {
                    for binding in bindings {
                        this.declare(&mut binding.name);
                    }
                    this.block(body);
                });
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
                    self.pattern(&mut arm.pattern);
                    self.scoped(|this| {
                        this.pattern_names(&mut arm.pattern);
                        this.expr(&mut arm.body);
                    });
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
                    self.scoped(|this| {
                        this.declare(name);
                        this.block(body);
                    });
                }
            },
        }
    }

    /// The variables of an arm: `x` in `x = ch.recv() => …`, `amount` in `Status.Paid { amount }`.
    fn pattern_names(&mut self, pattern: &mut WhenPattern) {
        match pattern {
            WhenPattern::Expr(Expr::Assign { target, .. }) => {
                if let Expr::Ident(name, _) = target.as_mut() {
                    self.declare(name);
                }
            }
            WhenPattern::VariantBind { fields, .. } => {
                for (_, local) in fields {
                    self.declare(local);
                }
            }
            WhenPattern::Tuple { elems, .. } => {
                for elem in elems {
                    self.pattern_names(elem);
                }
            }
            WhenPattern::Expr(_) | WhenPattern::After(_) | WhenPattern::Else => {}
        }
    }

    fn pattern(&mut self, pattern: &mut WhenPattern) {
        match pattern {
            WhenPattern::Expr(Expr::Assign { value, .. }) => self.expr(value),
            WhenPattern::Expr(e) | WhenPattern::After(e) => self.expr(e),
            WhenPattern::VariantBind {
                sum, args, span, ..
            } => {
                match self.interner.resolve(*sum).contains('.') {
                    true => *sum = self.path_of_type(*sum, *span),
                    false => self.name(sum, *span),
                }
                for arg in args {
                    self.ty(arg);
                }
            }
            WhenPattern::Tuple { elems, .. } => {
                for elem in elems {
                    self.pattern(elem);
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
                field.name = Some(self.word(*name).name);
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
    /// Whether some value has a method called `name`.
    fn is_of_values(&self, name: SymId) -> bool {
        let text = self.interner.resolve(name);
        (self.scopes.is_builtin)(text)
            || VALUE_METHODS.contains(&text)
            || crate::modules::is_list_method(text)
            || self.scopes.methods.contains(&name)
    }

    fn method(&mut self, method: &mut SymId, free: &mut Option<SymId>) {
        let word = self.word(*method);
        *method = word.name;
        let text = self.interner.resolve(word.name);
        let builtin = (self.scopes.is_builtin)(text) || VALUE_METHODS.contains(&text);
        let of_values = self.is_of_values(word.name);
        match self.scopes.find(word.view, word.name, self.interner) {
            Found::Def(own, from) => {
                self.uses(own, from, word);
                // Whether the value has such a method is known later.
                if own != word.name && (of_values || self.is_of_values(own)) {
                    *free = Some(own);
                } else {
                    *method = own;
                }
            }
            // The file does not see the function. What is wrong is said if there is no method.
            found if !builtin => {
                let outer = std::mem::replace(&mut self.module, word.view);
                *free = Some(self.hide(word.name, found)).filter(|own| *own != word.name);
                self.module = outer;
            }
            // Only the methods of types are meant.
            _ if self.scopes.defs.contains_key(&word.name) => {
                let text = self.interner.resolve(word.name);
                let none = format!("{text}{SCOPE_MARK}");
                *free = Some(self.interner.intern(&none));
            }
            _ => {}
        }
    }

    /// `f(a, .)`: write out the arguments that the point stands for, the variables with the names
    /// of the other parameters.
    fn pun(&mut self, callee: &Expr, args: &mut Vec<Expr>, span: Span) {
        let Expr::Ident(name, _) = callee else {
            return;
        };
        if self.variable(*name, true).is_some() {
            return;
        }
        let word = self.word(*name);
        let Found::Def(own, module) = self.scopes.find(word.view, word.name, self.interner) else {
            return;
        };
        let text = plain(self.interner.resolve(own)).into_owned();
        let key = (module, self.interner.intern(&text));
        let fitting = |params: &&Vec<SymId>| params.len() >= args.len();
        let functions = self.scopes.functions.get(&key).into_iter().flatten();
        let functions: Vec<_> = functions.filter(fitting).cloned().collect();
        let file = writer(self.interner.resolve(*name)).map(|(_, file)| file);
        let rest = |params: &[SymId]| params[args.len()..].to_vec();
        let rest = match &functions[..] {
            [] => return,
            [params] => rest(params),
            [first, others @ ..] if others.iter().all(|other| rest(other) == rest(first)) => {
                rest(first)
            }
            _ => {
                self.diagnostics.error_code_help(
                    DiagnosticKind::Type,
                    span,
                    err::E0201,
                    format!("`(.)` can stand for the arguments of several functions `{text}`"),
                    "write the arguments in the call",
                );
                return;
            }
        };
        for param in rest {
            let mut name = param;
            if let Some(file) = file {
                let text = written_in(self.interner.resolve(param), file);
                name = self.interner.intern(&text);
            }
            if self.variable(name, false).is_none()
                && !matches!(self.at_word(name, Self::find), Found::Def(..))
            {
                let text = self.interner.resolve(param);
                self.diagnostics.error_code_help(
                    DiagnosticKind::Type,
                    span,
                    err::E0101,
                    format!("`(.)` passes the variable `{text}`, and there is none here"),
                    "make a variable of this name, or write the value in the call",
                );
                args.push(Expr::None(span));
                continue;
            }
            args.push(Expr::Ident(name, span));
        }
    }

    fn expr(&mut self, expr: &mut Expr) {
        match expr {
            Expr::Ident(name, span) => self.name(name, *span),
            Expr::ComptimeRef { name, span } => self.comptime_name(name, *span),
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
                    || own.is_some_and(|own| self.scopes.generic.contains(&own))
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
                free,
                args,
                span,
            } => {
                self.limit(args.len(), MOST_ARGS, "arguments in one call", *span);
                self.scoped(|this| {
                    // `xs.reduce(0, acc + it)`: `acc` is the result so far.
                    let text = this.interner.resolve(*method);
                    let (text, file) = writer(text).map_or((text, None), |(t, f)| (t, Some(f)));
                    let function = matches!(args.last(), Some(Expr::Lambda { .. }));
                    if matches!(text, "reduce" | "par_reduce") && !function {
                        let acc = this.interner.intern("acc");
                        let written = file.map(|file| written_in("acc", file));
                        let written = written.map(|text| this.interner.intern(&text));
                        if this.apart.contains(&acc)
                            && let Some(step) = args.last_mut()
                            && names_result(step, &[acc, written.unwrap_or(acc)])
                        {
                            // Written out, it can have another name.
                            let names = ["it", "_"].map(|name| this.interner.intern(name));
                            let body = std::mem::replace(step, Expr::None(step.span()));
                            *step = step_function(body, names[0], names[1]);
                            if let Expr::Lambda { params, .. } = step {
                                let mut result = params[0].clone();
                                result.name = written.unwrap_or(acc);
                                params.insert(0, result);
                            }
                        } else {
                            this.locals.insert(acc, acc);
                            this.bound.insert(acc);
                            this.locals.extend(written.map(|written| (written, acc)));
                        }
                    }
                    this.exprs(args);
                });
                if let Some(module) = self.namespace(base) {
                    let own = self.member(module, *method, *span);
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
                self.method(method, free);
            }
            Expr::Field { base, field, span } => {
                if let Some(module) = self.namespace(base) {
                    let own = self.member(module, *field, *span);
                    *expr = Expr::Ident(own.unwrap_or(*field), *span);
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
                callee,
                args,
                punning,
                span,
            } => {
                self.limit(args.len(), MOST_ARGS, "arguments in one call", *span);
                if std::mem::take(punning) {
                    self.pun(callee, args, *span);
                }
                match &mut **callee {
                    Expr::Ident(name, span) => self.name_of(name, true, *span),
                    callee => self.expr(callee),
                }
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
                let own = own.filter(|own| !self.locals.values().any(|local| local == own));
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
                self.scoped(|this| {
                    this.declare(name);
                    this.block(body);
                });
            }
            Expr::Lambda {
                params, ret, body, ..
            } => {
                self.scoped(|this| {
                    this.params(params);
                    if let Some(ret) = ret {
                        this.ty(ret);
                    }
                    this.body(body);
                });
            }
            Expr::Panic { message, .. } => {
                if let Some(e) = message {
                    self.expr(e);
                }
            }
            // Macros are expanded already.
            Expr::MacroCall(_)
            | Expr::Int(..)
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
}
