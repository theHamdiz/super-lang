//! Generic types, and the methods that traits supply.
//!
//! `Stack[T] = { … }` is a pattern for types. This pass runs once names are resolved and macros
//! are expanded. It makes an ordinary type of its own for every `Stack[i64]` in the program,
//! under that name, with `T` replaced everywhere in it. Then each type gets the methods with a
//! body that its traits have and it lacks. What comes after this pass knows neither patterns nor
//! supplied methods.

use std::collections::{HashMap, HashSet};

use super_core::names::SCOPE_MARK;
use super_core::traits::same_core_trait;
use super_core::{DiagnosticKind, Diagnostics, Interner, OF_CONTRACT, Span, SymId, err};

use crate::ast::*;
use crate::meta::{Remark, span_key};
use crate::walk::{
    Rewrite, walk_arm, walk_block, walk_expr, walk_function, walk_item, walk_member, walk_pattern,
    walk_stmt, walk_type,
};

/// A type that needs itself in ever larger forms (`Nest[T]` with a `Nest[[T]]` inside) stops here.
const DEEPEST: usize = 48;
/// So many types come out of patterns at most, and so long are their names. A program that wants
/// more has such a pattern too, one that doubles at each step.
const MOST: usize = 20_000;
const LONGEST: usize = 4_000;

/// An argument of a generic type, and a trait that the type wants it to declare.
#[derive(Clone, Debug)]
pub struct Bound {
    pub arg: TypeExpr,
    pub wants: SymId,
    /// `Heap[T: Ord]`, for the message.
    pub by: String,
    /// `[str]` in `T: Into[str]`.
    pub given: Vec<TypeExpr>,
    pub span: Span,
}

/// What the pass knows that is no longer in the items.
#[derive(Clone, Debug, Default)]
pub struct Generics {
    /// The patterns as they were declared.
    pub patterns: Vec<Item>,
    /// `Stack[i64]` to `Stack`.
    pub origin: HashMap<SymId, SymId>,
    pub bounds: Vec<Bound>,
    /// Names that stand for "any type with these traits". Every pattern of the entry file is made
    /// once with them, so that its code is checked against what it declares and not only against
    /// the types that happen to be used.
    pub any: Vec<TypeParam>,
    /// The types and functions made with them, which exist for that check only.
    pub drafts: HashSet<SymId>,
    /// `Stack[i64]` to `[i64]`.
    pub args: HashMap<SymId, Vec<TypeExpr>>,
    /// Calls of functions such as `first[T](of: Stack[T]) : T` that do not say what `T` is, by
    /// their place. The checker finds it from the arguments.
    pub open: HashMap<u64, SymId>,
    /// `Item` of `Stack[i64]` to `i64`.
    pub settled: HashMap<(SymId, SymId), TypeExpr>,
    /// The patterns of functions, by the name that calls use. Every one has a name of its own.
    pub(crate) families: HashMap<SymId, Vec<SymId>>,
}

/// What the checker has found out so far for the calls in [`Generics::open`]. A function that
/// names a generic type is made for each type it is used with, which needs those types before the
/// code is checked: with new ones, the passes from here on start again.
#[derive(Default)]
pub(crate) struct Told {
    types: Finds,
    /// The mark of each copy stays the same in every round, and with it the places in the copy.
    marks: HashMap<(SymId, SymId), u32>,
}

/// What a call of a function means, by the place and the name in the call: the pattern, and the
/// types that its parameters stand for.
pub(crate) type Finds = HashMap<(u64, SymId), (SymId, Vec<TypeExpr>)>;

impl Told {
    /// Was there anything new?
    pub(crate) fn learn(&mut self, found: Finds) -> bool {
        let before = self.types.len();
        for (call, types) in found {
            self.types.entry(call).or_insert(types);
        }
        self.types.len() > before
    }

    fn mark(&mut self, copy: (SymId, SymId)) -> Remark {
        let next = self.marks.len() as u32 + 1;
        Remark(*self.marks.entry(copy).or_insert(next))
    }
}

impl Generics {
    /// Is `own` the trait `wants`, or made of it with the types `given` first?
    pub(crate) fn is_trait(
        &self,
        own: SymId,
        wants: SymId,
        given: &[TypeExpr],
        names: &Interner,
    ) -> bool {
        if own == wants || same_core_trait(names.resolve(own), names.resolve(wants)) {
            return given.is_empty();
        }
        let args = self.args.get(&own).map_or(&[][..], |args| args);
        self.origin.get(&own) == Some(&wants)
            && args.len() >= given.len()
            && (args.iter().zip(given)).all(|(a, b)| a.text(names) == b.text(names))
    }

    pub(crate) fn is_pattern_of_trait(&self, name: SymId) -> bool {
        let mut patterns = self.patterns.iter();
        patterns.any(|item| matches!(item, Item::Trait(t) if t.name == name))
    }

    pub fn is_pattern(&self, name: SymId) -> bool {
        let names = self.patterns.iter().filter_map(header);
        names.into_iter().any(|(pattern, ..)| pattern == name)
    }

    /// The function that is a pattern with this name.
    pub(crate) fn function(&self, name: SymId) -> Option<&Function> {
        self.patterns.iter().find_map(|item| match item {
            Item::Function(f) if f.name == name => Some(f),
            _ => None,
        })
    }

    /// `Heap[T: Ord]`
    pub(crate) fn signature(&self, pattern: usize, names: &Interner) -> String {
        let text = |name| super_core::names::plain(names.resolve(name)).into_owned();
        let (name, params, _) = header(&self.patterns[pattern]).expect("a pattern");
        let params = params.iter().map(|p| {
            let bounds = p.bounds.iter().enumerate().map(|(at, bound)| {
                let Some(args) = p.args.iter().find(|args| args.at == at) else {
                    return text(*bound);
                };
                let args: Vec<_> = args.args.iter().map(|arg| arg.text(names)).collect();
                format!("{}[{}]", text(*bound), args.join(", "))
            });
            let bounds: Vec<_> = bounds.collect();
            match bounds.is_empty() {
                true => text(p.name),
                false => format!("{}: {}", text(p.name), bounds.join(" + ")),
            }
        });
        let params: Vec<_> = params.collect();
        format!("{}[{}]", text(name), params.join(", "))
    }

    /// The message about a use of a pattern that does not say for which types.
    pub(crate) fn bare(&self, name: SymId, names: &Interner) -> (String, String) {
        let is_it = |item: &Item| header(item).is_some_and(|(own, ..)| own == name);
        let pattern = self.patterns.iter().position(is_it).expect("a pattern");
        let label = super_core::names::plain(names.resolve(name)).into_owned();
        let (_, params, _) = header(&self.patterns[pattern]).expect("a pattern");
        let types: Vec<_> = ["i64", "str", "f64"]
            .into_iter()
            .cycle()
            .take(params.len())
            .collect();
        (
            format!("`{label}` is generic, and it is not known for which type"),
            format!(
                "it is declared `{}`; write the types, as in `{label}[{}]`",
                self.signature(pattern, names),
                types.join(", ")
            ),
        )
    }
}

/// Name, parameters and place of a pattern.
fn header(item: &Item) -> Option<(SymId, &[TypeParam], Span)> {
    let found = match item {
        Item::Struct(s) => (s.name, &s.generics[..], s.span),
        Item::Sum(s) => (s.name, &s.generics[..], s.span),
        Item::Trait(t) => (t.name, &t.generics[..], t.span),
        Item::Function(f) => (f.name, &f.generics[..], f.span),
        _ => return None,
    };
    (!found.1.is_empty()).then_some(found)
}

/// The items without patterns, and where those of the entry file start.
pub(crate) fn expand(
    module: &mut Module,
    local_start: usize,
    made_for_types: &HashSet<SymId>,
    told: &mut Told,
    interner: &mut Interner,
    diagnostics: &mut Diagnostics,
) -> usize {
    let plain = plain_functions(&mut module.items, made_for_types, interner);
    let mut pass = Pass {
        interner,
        diagnostics,
        patterns: HashMap::new(),
        made: HashMap::new(),
        queue: Vec::new(),
        known: Generics::default(),
        types: HashMap::new(),
        own: None,
        owner: None,
        members: declared_members(&module.items),
        plain,
        in_plain: false,
        resolving: Vec::new(),
        locals: Vec::new(),
        at_call: Vec::new(),
        settled: HashSet::new(),
        asks: false,
        overflow: false,
        depth: 0,
        told,
        methods: crate::scopes::method_names(&module.items),
        reported: HashSet::new(),
    };
    let mut places: Vec<Vec<Item>> = Vec::with_capacity(module.items.len());
    let mut positions = Vec::new();
    for (at, mut item) in std::mem::take(&mut module.items).into_iter().enumerate() {
        let by_call = matches!(item, Item::Function(_));
        let Some((name, ..)) =
            header(&item).filter(|(name, ..)| !by_call || made_for_types.contains(name))
        else {
            pass.settled.extend(header(&item).map(|(name, ..)| name));
            places.push(vec![item]);
            continue;
        };
        let mut own = name;
        if let Item::Function(f) = &mut item {
            let family = pass.known.families.entry(name).or_default();
            if !family.is_empty() {
                let text = pass.interner.resolve(name);
                // No module has such a number.
                let text = format!("{text}{SCOPE_MARK}{}", 1_000_000 + family.len());
                own = pass.interner.intern(&text);
                f.name = own;
            }
            family.push(own);
        }
        pass.patterns
            .entry(own)
            .or_insert(pass.known.patterns.len());
        pass.known.patterns.push(item);
        positions.push(at);
        places.push(Vec::new());
    }
    for place in &mut places {
        for item in place {
            pass.item(item);
        }
    }
    // The last ones in the queue are made first: what is wrong in a pattern is said about `T`.
    let uses = std::mem::take(&mut pass.known.bounds);
    for (index, position) in positions.iter().enumerate() {
        if *position >= local_start {
            pass.draft(index);
        }
    }
    pass.known.bounds.extend(uses);
    pass.finish_queue(&positions, &mut places);
    pass.make_plain(&positions, &mut places);
    let constants = pass.constants(&mut places);
    pass.order_drafts(&mut places, local_start);
    let start = places[..local_start.min(places.len())]
        .iter()
        .map(Vec::len)
        .sum();
    module.items = places.into_iter().flatten().collect();
    module.generics = std::mem::take(&mut pass.known);
    pass.supply_methods(&mut module.items, &constants);
    start
}

/// The functions that name a type such as `Stack[T]` with their own `T` in it, that ask `T` itself
/// for something, as in `T.zero()`, or that some call tells the types; and those with a `T` that
/// call one of them. Each use is a function of its own then: `wrap[i64](3)`.
pub(crate) fn made_for_types(items: &mut [Item], interner: &Interner) -> HashSet<SymId> {
    let of_kind = |functions: bool, items: &[Item]| -> HashSet<SymId> {
        let named = items.iter().filter_map(|item| {
            let is_function = matches!(item, Item::Function(_));
            header(item).filter(|_| is_function == functions)
        });
        named.map(|(name, ..)| name).collect()
    };
    let mut patterns = of_kind(false, items);
    let functions = of_kind(true, items);
    let mut found = HashSet::new();
    if functions.is_empty() {
        return found;
    }
    let mut called = Called {
        functions: &functions,
        found: &mut found,
        interner,
    };
    for item in items.iter_mut() {
        walk_item(&mut called, item);
    }
    patterns.extend(&found);
    loop {
        let before = found.len();
        for item in items.iter_mut() {
            let Item::Function(f) = item else { continue };
            if f.generics.is_empty() || found.contains(&f.name) {
                continue;
            }
            let params: Vec<SymId> = f.generics.iter().map(|p| p.name).collect();
            let mut search = Search {
                patterns: &patterns,
                functions: &found,
                params: &params,
                methods: &HashSet::new(),
                found: false,
            };
            walk_function(&mut search, f);
            let mut bounds = f.generics.iter().flat_map(|p| &p.bounds);
            if search.found || bounds.any(|bound| patterns.contains(bound)) {
                found.insert(f.name);
            }
        }
        if found.len() == before {
            return found;
        }
        patterns.extend(&found);
    }
}

/// Functions that a call tells the types: `make[User]()`.
struct Called<'a> {
    functions: &'a HashSet<SymId>,
    found: &'a mut HashSet<SymId>,
    interner: &'a Interner,
}

impl Rewrite for Called<'_> {
    fn expr(&mut self, expr: &mut Expr) {
        // A contract cannot tell which functions are told their types.
        if let Expr::Applied {
            expr: inner, span, ..
        } = expr
            && span.expansion_mark() < OF_CONTRACT
            && let Some(name) = head(inner).map(|name| *name)
            && self.functions.contains(&name)
        {
            self.found.insert(name);
        }
        // `apply(wrap[i64], 3)`: a function has no elements.
        if let Expr::Index { base, index, .. } = expr
            && let Expr::Ident(name, _) = **base
            && self.functions.contains(&name)
            && type_named(index).is_some_and(|ty| self.reads_like_a_type(&ty))
        {
            self.found.insert(name);
        }
        walk_expr(self, expr);
    }
}

impl Called<'_> {
    fn reads_like_a_type(&self, ty: &TypeExpr) -> bool {
        match ty {
            TypeExpr::Named(name, _) | TypeExpr::Apply { name, .. } => {
                let text = super_core::names::plain(self.interner.resolve(*name));
                crate::parser::is_builtin_type(&text)
                    || text.starts_with(|c: char| c.is_ascii_uppercase())
            }
            _ => true,
        }
    }
}

struct Search<'a> {
    patterns: &'a HashSet<SymId>,
    /// Those found so far. Their types may follow from the arguments.
    functions: &'a HashSet<SymId>,
    params: &'a [SymId],
    /// Of types, with the same name as a function: `x.name()` may be either.
    methods: &'a HashSet<SymId>,
    found: bool,
}

impl Search<'_> {
    fn look(&mut self, name: Option<SymId>, args: &[TypeExpr]) {
        self.found |= name.is_some_and(|name| self.patterns.contains(&name))
            && args.iter().any(|arg| mentioned(arg, self.params).is_some());
    }
}

impl Rewrite for Search<'_> {
    fn ty(&mut self, ty: &mut TypeExpr) {
        if let TypeExpr::Apply { name, args, .. } = ty {
            self.look(Some(*name), args);
        }
        if let TypeExpr::Path(path, _) = ty {
            self.found |= self.params.contains(&path[0]);
        }
        if let TypeExpr::Member(of, ..) = ty {
            self.found |= mentioned(of, self.params).is_some();
        }
        walk_type(self, ty);
    }

    fn pattern(&mut self, pattern: &mut WhenPattern) {
        // Whatever `Holder[T].Item` is, its arguments are those of a type.
        if let WhenPattern::VariantBind { args, .. } = pattern {
            self.found |= args.iter().any(|arg| mentioned(arg, self.params).is_some());
        }
        walk_pattern(self, pattern);
    }

    fn expr(&mut self, expr: &mut Expr) {
        if let Expr::Applied { args, expr, .. } = expr {
            let name = head(expr).map(|name| *name);
            self.look(name, args);
        }
        if let Expr::Ident(name, _) | Expr::Pipeline { method: name, .. } = expr {
            self.found |= self.functions.contains(name);
        }
        if let Expr::Pipeline { method, .. } = expr {
            self.found |= self.methods.contains(method);
        }
        if let Expr::Ident(name, _) | Expr::NamedVariant { sum: name, .. } = expr {
            self.found |= self.params.contains(name);
        }
        walk_expr(self, expr);
    }
}

/// The first of `params` that `ty` names.
fn mentioned(ty: &TypeExpr, params: &[SymId]) -> Option<SymId> {
    match ty {
        TypeExpr::Named(name, _) => params.contains(name).then_some(*name),
        TypeExpr::Path(path, _) => params.contains(&path[0]).then_some(path[0]),
        TypeExpr::Type(_) => None,
        TypeExpr::Optional(inner, _)
        | TypeExpr::Error(inner, _)
        | TypeExpr::Member(inner, _, _)
        | TypeExpr::Chan(inner, _)
        | TypeExpr::List(inner, _)
        | TypeExpr::Code(inner, _) => mentioned(inner, params),
        TypeExpr::Map(key, value, _) => mentioned(key, params).or_else(|| mentioned(value, params)),
        TypeExpr::Apply { args, .. } => args.iter().find_map(|arg| mentioned(arg, params)),
    }
}

/// An expression that fits every type.
pub(crate) fn nothing(span: Span) -> Expr {
    Expr::Panic {
        message: None,
        span,
    }
}

fn mentions(ty: &TypeExpr, names: &HashSet<SymId>) -> bool {
    match ty {
        TypeExpr::Named(name, _) => names.contains(name),
        TypeExpr::Path(..) | TypeExpr::Type(_) => false,
        TypeExpr::Optional(inner, _)
        | TypeExpr::Error(inner, _)
        | TypeExpr::Member(inner, _, _)
        | TypeExpr::Chan(inner, _)
        | TypeExpr::List(inner, _)
        | TypeExpr::Code(inner, _) => mentions(inner, names),
        TypeExpr::Map(key, value, _) => mentions(key, names) || mentions(value, names),
        TypeExpr::Apply { args, .. } => args.iter().any(|arg| mentions(arg, names)),
    }
}

struct Pass<'a> {
    interner: &'a mut Interner,
    diagnostics: &'a mut Diagnostics,
    /// Name to position in [`Generics::patterns`].
    patterns: HashMap<SymId, usize>,
    /// Types made so far, by name and arguments.
    made: HashMap<(SymId, String), SymId>,
    queue: Vec<Wanted>,
    known: Generics,
    /// What the parameters stand for in the type that is made.
    types: HashMap<SymId, TypeExpr>,
    /// The pattern being filled in, and the name of the result: `Stack` inside `Stack` is the
    /// same type.
    own: Option<(SymId, SymId)>,
    /// The type or trait whose methods are rewritten: whose constant is `self.LIMIT`?
    owner: Option<SymId>,
    /// What types and traits declare besides fields and methods, by the name they are declared
    /// with.
    members: HashMap<SymId, Members>,
    /// The `Stack.Item` that are being looked up.
    resolving: Vec<(SymId, SymId)>,
    /// The variables that the code being rewritten can see. They hide functions.
    locals: Vec<SymId>,
    /// The parameters of the function `first[T](xs: [T])`, which each call settles.
    at_call: Vec<SymId>,
    /// Functions whose types each call settles.
    settled: HashSet<SymId>,
    /// Functions that some call tells the types, and that need not know them.
    plain: HashMap<SymId, Plain>,
    /// In one of these, whose calls go to others of them.
    in_plain: bool,
    /// The code just rewritten asks for something that only a real type has, such as
    /// `#T.fields` or `T.new()`.
    asks: bool,
    /// The types grow without an end. No more are made.
    overflow: bool,
    depth: usize,
    told: &'a mut Told,
    /// The names of the methods that types have.
    methods: HashSet<SymId>,
    reported: HashSet<Span>,
}

/// `wrap` in `xs.map(wrap)`, where another call says `wrap[i64](3)`: one function for all types,
/// beside those that are made for one.
struct Plain {
    name: SymId,
    wanted: bool,
    made: bool,
}

/// The types and constants of a type or trait.
#[derive(Clone, Default)]
struct Members {
    params: Vec<SymId>,
    /// The name, what the code inside of the type calls it, and what it is.
    types: Vec<(SymId, SymId, TypeExpr)>,
    constants: HashSet<SymId>,
    /// Of a sum type.
    cases: HashSet<SymId>,
    is_trait: bool,
}

/// A constant that a trait asks for.
struct Asked {
    name: SymId,
    ty: Option<TypeExpr>,
    value: Option<Expr>,
    docs: SymId,
    span: Span,
}

/// The functions among `made_for_types` that would be plain ones if no call told them the types.
fn plain_functions(
    items: &mut [Item],
    made_for_types: &HashSet<SymId>,
    interner: &mut Interner,
) -> HashMap<SymId, Plain> {
    let mut found: HashMap<SymId, Plain> = HashMap::new();
    if made_for_types.is_empty() {
        return found;
    }
    let types = items.iter().filter_map(|item| match item {
        Item::Function(_) => None,
        item => header(item).map(|(name, ..)| name),
    });
    let patterns: HashSet<_> = types.chain(made_for_types.iter().copied()).collect();
    let methods = items.iter().flat_map(|item| match item {
        Item::Struct(s) | Item::Extend(s) => s.methods.as_slice(),
        Item::Sum(s) => s.methods.as_slice(),
        _ => &[],
    });
    let methods: HashSet<SymId> = methods
        .map(|method| method.name)
        .filter(|name| made_for_types.contains(name))
        .collect();
    // Functions that call each other, or themselves, can all be plain ones together.
    let mut left_out: HashSet<SymId> = HashSet::new();
    loop {
        let before = left_out.len();
        for item in items.iter_mut() {
            let Item::Function(f) = item else { continue };
            if f.generics.is_empty()
                || !made_for_types.contains(&f.name)
                || left_out.contains(&f.name)
            {
                continue;
            }
            let params: Vec<SymId> = f.generics.iter().map(|p| p.name).collect();
            let mut search = Search {
                patterns: &patterns,
                functions: &left_out,
                params: &params,
                methods: &methods,
                found: false,
            };
            walk_function(&mut search, f);
            let mut bounds = f.generics.iter().flat_map(|p| &p.bounds);
            if search.found || bounds.any(|bound| patterns.contains(bound)) {
                left_out.insert(f.name);
            }
        }
        if left_out.len() == before {
            break;
        }
    }
    for item in items {
        let Item::Function(f) = item else { continue };
        if f.generics.is_empty() || !made_for_types.contains(&f.name) || left_out.contains(&f.name)
        {
            continue;
        }
        // No module has such a number.
        let name = format!("{}{SCOPE_MARK}{}", interner.resolve(f.name), 3_000_000);
        let plain = Plain {
            name: interner.intern(&name),
            wanted: false,
            made: false,
        };
        found.insert(f.name, plain);
    }
    found
}

fn declared_members(items: &[Item]) -> HashMap<SymId, Members> {
    let constant = |member: &Member| match member.kind {
        MemberKind::Const { .. } => Some(member.name),
        MemberKind::Type { .. } => None,
    };
    let mut all: HashMap<SymId, Members> = HashMap::new();
    for item in items {
        let Item::Trait(t) = item else { continue };
        let own = Members {
            constants: t.members.iter().filter_map(constant).collect(),
            is_trait: true,
            ..Members::default()
        };
        all.insert(t.name, own);
    }
    for item in items {
        let (name, generics, members, traits, cases) = match item {
            Item::Struct(s) => (s.name, &s.generics, &s.members, &s.traits, &[][..]),
            Item::Sum(s) => (s.name, &s.generics, &s.members, &s.traits, &s.variants[..]),
            _ => continue,
        };
        let mut own = Members {
            params: generics.iter().map(|p| p.name).collect(),
            constants: members.iter().filter_map(constant).collect(),
            cases: cases.iter().map(|case| case.name).collect(),
            ..Members::default()
        };
        for member in members {
            if let MemberKind::Type {
                value: Some(value), ..
            } = &member.kind
            {
                own.types.push((member.name, member.inside, value.clone()));
            }
        }
        for asked in traits.iter().filter_map(|name| all.get(name)) {
            own.constants.extend(&asked.constants);
        }
        all.insert(name, own);
    }
    all
}

struct Wanted {
    pattern: usize,
    name: SymId,
    args: Vec<TypeExpr>,
    depth: usize,
}

impl Pass<'_> {
    fn pattern_at(&self, index: usize) -> (SymId, Vec<TypeParam>, Span) {
        let (name, params, span) = header(&self.known.patterns[index]).expect("a pattern");
        (name, params.to_vec(), span)
    }

    fn report(&mut self, span: Span, message: String, help: impl Into<String>) {
        if self.reported.insert(span) {
            self.diagnostics
                .error_code_help(DiagnosticKind::Type, span, err::E0203, message, help);
        }
    }

    fn text(&self, name: SymId) -> String {
        super_core::names::plain(self.interner.resolve(name)).into_owned()
    }

    fn signature(&self, pattern: usize) -> String {
        self.known.signature(pattern, self.interner)
    }

    /// The type `name[args]`, which is made if there is none yet.
    fn instance(&mut self, name: SymId, args: Vec<TypeExpr>, span: Span) -> Option<SymId> {
        let pattern = *self.patterns.get(&name)?;
        let (_, params, declared) = self.pattern_at(pattern);
        if params.len() != args.len() {
            let signature = self.signature(pattern);
            let (n, s) = (params.len(), if params.len() == 1 { "" } else { "s" });
            self.report(
                span,
                format!("`{signature}` takes {n} type{s}, not {}", args.len()),
                "give one type for each parameter",
            );
            return None;
        }
        let texts: Vec<String> = args.iter().map(|a| a.text(self.interner)).collect();
        let key = (name, texts.join(", "));
        if let Some(made) = self.made.get(&key) {
            return Some(*made);
        }
        if self.overflow {
            return None;
        }
        if self.depth >= DEEPEST || key.1.len() > LONGEST || self.made.len() >= MOST {
            self.overflow = true;
            self.queue.clear();
            let signature = self.signature(pattern);
            self.report(
                declared,
                format!("`{signature}` needs itself with ever larger types"),
                "a generic type may hold itself with the same arguments, as in `next: Node[T]?`",
            );
            return None;
        }
        let own = format!("{}[{}]", self.interner.resolve(name), key.1);
        let own = self.interner.intern(&own);
        for (param, arg) in params.iter().zip(&args) {
            for (at, wants) in param.bounds.iter().enumerate() {
                let types = params.iter().map(|p| p.name).zip(args.iter().cloned());
                let given = self.given(param, at, types.collect());
                let by = self.signature(pattern);
                self.known.bounds.push(Bound {
                    arg: arg.clone(),
                    wants: *wants,
                    by,
                    given,
                    span,
                });
            }
        }
        self.made.insert(key, own);
        self.known.origin.insert(own, name);
        self.known.args.insert(own, args.clone());
        if (args.iter()).any(|arg| mentions(arg, &self.known.drafts)) {
            self.known.drafts.insert(own);
        }
        self.queue.push(Wanted {
            pattern,
            name: own,
            args,
            depth: self.depth + 1,
        });
        Some(own)
    }

    /// The types behind the bound `at` of `param`, where its neighbours stand for `types`.
    fn given(
        &mut self,
        param: &TypeParam,
        at: usize,
        types: HashMap<SymId, TypeExpr>,
    ) -> Vec<TypeExpr> {
        let Some(args) = param.args.iter().find(|args| args.at == at) else {
            return Vec::new();
        };
        let mut given = args.args.clone();
        self.elsewhere(types, |pass| given.iter_mut().for_each(|arg| pass.ty(arg)));
        given
    }

    /// Run `inner` outside of the type or function that is being rewritten.
    fn elsewhere<R>(
        &mut self,
        types: HashMap<SymId, TypeExpr>,
        inner: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let types = std::mem::replace(&mut self.types, types);
        let (own, owner) = (self.own.take(), self.owner.take());
        let at_call = std::mem::take(&mut self.at_call);
        let asks = self.asks;
        let out = inner(self);
        (self.types, self.own, self.owner) = (types, own, owner);
        (self.at_call, self.asks) = (at_call, asks);
        out
    }

    /// A name that stands for "any type". Its bounds are for the caller to find.
    fn stand_in(&mut self, name: &str, span: Span) -> usize {
        // No file has such a number, and no copy of quoted code.
        let number = (1u64 << 40) + self.known.any.len() as u64;
        let name = self.interner.intern(&format!("{name}{SCOPE_MARK}{number}"));
        self.known.drafts.insert(name);
        self.known.any.push(TypeParam {
            name,
            bounds: Vec::new(),
            args: Vec::new(),
            span,
        });
        self.known.any.len() - 1
    }

    /// Make the pattern once for a `T` of which only the bounds are known.
    fn draft(&mut self, index: usize) {
        let (name, params, span) = self.pattern_at(index);
        let made: Vec<usize> = params
            .iter()
            .map(|param| self.stand_in(&self.text(param.name), param.span))
            .collect();
        let args = made.iter().map(|at| {
            let any = &self.known.any[*at];
            TypeExpr::Named(any.name, any.span)
        });
        let args: Vec<TypeExpr> = args.collect();
        let types: HashMap<_, _> = params
            .iter()
            .map(|p| p.name)
            .zip(args.iter().cloned())
            .collect();
        for (param, at) in params.iter().zip(made) {
            self.promise(at, param, &types, 0);
        }
        self.instance(name, args, span);
    }

    /// The stand-in at `any` has the bounds of `param`. What such a trait leaves to the type, as
    /// in `Item: type`, is not known either: it gets a stand-in of its own.
    fn promise(
        &mut self,
        any: usize,
        param: &TypeParam,
        types: &HashMap<SymId, TypeExpr>,
        depth: usize,
    ) {
        /// `Item: type + Container` has no end.
        const DEEP: usize = 3;
        let of = self.known.any[any].name;
        for (at, bound) in param.bounds.iter().enumerate() {
            let mut args = self.given(param, at, types.clone());
            let Some(&pattern) = self.patterns.get(bound) else {
                if !args.is_empty() {
                    let label = self.text(*bound);
                    self.report(
                        param.span,
                        format!("trait `{label}` takes no types"),
                        format!("write `{label}`"),
                    );
                }
                self.known.any[any].bounds.push(*bound);
                continue;
            };
            let Item::Trait(t) = &self.known.patterns[pattern] else {
                self.known.any[any].bounds.push(*bound);
                continue;
            };
            let (asked, open) = (t.generics.clone(), t.settled);
            // `C: Container` leaves open what `C.Item` is, `C: Container[str]` tells it too.
            if args.len() + open != asked.len() && args.len() != asked.len() {
                let (label, count) = (self.text(*bound), asked.len() - open);
                self.report(
                    param.span,
                    format!("`{label}` takes {count} types here, not {}", args.len()),
                    "give one type for each parameter of the trait, as in `T: Into[str]`",
                );
                continue;
            }
            let mut inside: HashMap<_, _> = asked
                .iter()
                .map(|p| p.name)
                .zip(args.iter().cloned())
                .collect();
            for (asked, arg) in asked.iter().zip(&args).skip(asked.len() - open) {
                self.known.settled.insert((of, asked.name), arg.clone());
            }
            for asked in &asked[args.len()..] {
                let key = (of, asked.name);
                let ty = match self.known.settled.get(&key) {
                    Some(ty) => ty.clone(),
                    None if depth == DEEP => TypeExpr::Named(self.interner.intern("_"), param.span),
                    None => {
                        let label = format!("{}.{}", self.text(of), self.text(asked.name));
                        let made = self.stand_in(&label, param.span);
                        let ty = TypeExpr::Named(self.known.any[made].name, param.span);
                        self.known.settled.insert(key, ty.clone());
                        inside.insert(asked.name, ty.clone());
                        self.promise(made, asked, &inside, depth + 1);
                        ty
                    }
                };
                inside.insert(asked.name, ty.clone());
                args.push(ty);
            }
            if let Some(own) = self.instance(*bound, args, param.span) {
                self.known.any[any].bounds.push(own);
            }
        }
    }

    /// What `Item` is in the type `owner`, whose name is final.
    fn member_type(&mut self, owner: SymId, name: SymId, span: Span) -> Option<TypeExpr> {
        let key = (owner, name);
        if let Some(known) = self.known.settled.get(&key) {
            return Some(known.clone());
        }
        let declared = self.known.origin.get(&owner).unwrap_or(&owner);
        let members = self.members.get(declared)?;
        let (.., ty) = members.types.iter().find(|(own, ..)| *own == name)?;
        let mut ty = ty.clone();
        let args = self.known.args.get(&owner).cloned().unwrap_or_default();
        let mut types: HashMap<_, _> = members.params.iter().copied().zip(args).collect();
        // `Many: type = [Item]`
        let mut named = crate::members::Named::default();
        named.ty(&mut ty);
        let others = members.types.iter().filter(|(own, ..)| *own != name);
        let others = others.filter(|(_, inside, _)| named.0.contains(inside));
        let others: Vec<_> = others.map(|(own, inside, _)| (*own, *inside)).collect();
        if self.resolving.contains(&key) {
            let (label, name) = (self.text(owner), self.text(name));
            self.report(
                span,
                format!("`{label}.{name}` stands for itself"),
                "write the type that it is",
            );
            return Some(TypeExpr::Named(self.interner.intern("_"), span));
        }
        self.resolving.push(key);
        for (other, inside) in others {
            if let Some(ty) = self.member_type(owner, other, span) {
                types.insert(inside, ty);
            }
        }
        self.elsewhere(types, |pass| pass.ty(&mut ty));
        self.resolving.pop();
        self.known.settled.insert(key, ty.clone());
        Some(ty)
    }

    /// `C.Item`, `Stack.Item` and `C.Item.Key`. `None` if the first name is no type.
    fn type_of_type(&mut self, path: &[SymId], span: Span) -> Option<TypeExpr> {
        let unknown = TypeExpr::Named(self.interner.intern("_"), span);
        let first = path[0];
        if self.at_call.contains(&first) {
            self.report_at_call(first, span);
            return Some(unknown);
        }
        let known = self.types.contains_key(&first) || self.members.contains_key(&first);
        if !known {
            return None;
        }
        if self.members.get(&first).is_some_and(|m| m.is_trait) {
            self.report_of_trait(first, path[1], span);
            return Some(unknown);
        }
        let mut ty = TypeExpr::Named(first, span);
        self.ty(&mut ty);
        for name in &path[1..] {
            ty = self.type_inside(ty, *name, span);
        }
        Some(ty)
    }

    /// The type that `C.Item`, `Stack[i64].Item` or `C.Keys.Item` is.
    fn type_of_path(&mut self, path: &Expr) -> Option<SymId> {
        let (of, name, span) = match path {
            Expr::NamedVariant {
                sum,
                variant,
                args,
                span,
            } if args.is_empty() && !self.is_local(*sum) => (*sum, *variant, *span),
            Expr::Field { base, field, span } => (self.type_of_path(base)?, *field, *span),
            Expr::Applied {
                args,
                expr: inner,
                span,
            } => {
                let Expr::NamedVariant {
                    sum,
                    variant,
                    args: none,
                    span: at,
                } = &**inner
                else {
                    return None;
                };
                if !none.is_empty()
                    || self.is_local(*sum)
                    || !self.patterns.contains_key(sum)
                    || !self.has_type(*sum, *variant)
                {
                    return None;
                }
                let mut args = args.clone();
                for arg in &mut args {
                    self.ty(arg);
                }
                (self.instance(*sum, args, *span)?, *variant, *at)
            }
            _ => return None,
        };
        self.type_in_type(of, name, span)
    }

    /// Does the declaration of `of` have a type of this name, or a trait that gives it one?
    fn has_type(&self, of: SymId, name: SymId) -> bool {
        (self.members.get(&of)).is_some_and(|m| m.types.iter().any(|(own, ..)| *own == name))
    }

    /// `ty.Item`, where `ty` is final.
    fn type_inside(&mut self, ty: TypeExpr, name: SymId, span: Span) -> TypeExpr {
        let found = match &ty {
            TypeExpr::Named(owner, _) if self.interner.resolve(*owner) == "_" => return ty,
            TypeExpr::Named(owner, _) => self.member_type(*owner, name, span),
            _ => None,
        };
        found.unwrap_or_else(|| {
            let (label, name) = (ty.text(self.interner), self.text(name));
            let label = super_core::names::plain(&label).into_owned();
            self.report(
                span,
                format!("`{label}` has no type `{name}`"),
                format!("a type or trait declares one with `{name}: type`"),
            );
            TypeExpr::Named(self.interner.intern("_"), span)
        })
    }

    /// The declared or made type that `of` means here, or what stands for any type.
    fn owner_named(&self, of: SymId) -> Option<SymId> {
        match self.types.get(&of) {
            Some(TypeExpr::Named(to, _)) => Some(*to),
            Some(_) => None,
            None => Some(match self.own {
                Some((pattern, own)) if pattern == of => own,
                _ => of,
            }),
        }
    }

    /// `C.Item` in an expression: the name of the type that it is.
    fn type_in_type(&mut self, of: SymId, name: SymId, span: Span) -> Option<SymId> {
        let owner = self.owner_named(of)?;
        match self.member_type(owner, name, span)? {
            TypeExpr::Named(own, _) => {
                self.asks |= self.known.any.iter().any(|any| any.name == own);
                Some(own)
            }
            ty => {
                let (ty, of, name) = (ty.text(self.interner), self.text(of), self.text(name));
                self.report(
                    span,
                    format!("`{of}.{name}` is `{ty}` here, which has no name to use as a value"),
                    "only the name of a struct or sum type can stand in an expression",
                );
                None
            }
        }
    }

    /// The name of the type that `Stack.Item.Key`, written as one name, is.
    fn type_at_path(&mut self, path: SymId, span: Span) -> Option<SymId> {
        let path = self.interner.resolve(path).to_owned();
        let path: Vec<_> = path.split('.').map(|n| self.interner.intern(n)).collect();
        match self.type_of_type(&path, span)? {
            TypeExpr::Named(own, _) => {
                self.asks |= self.known.any.iter().any(|any| any.name == own);
                Some(own)
            }
            _ => None,
        }
    }

    /// `C.Item` as an argument, as in `json_decode(C.Item, text)`.
    fn type_as_value(&mut self, of: SymId, name: SymId, span: Span) -> Option<Expr> {
        let owner = self.owner_named(of)?;
        let ty = self.member_type(owner, name, span)?;
        self.asks |= mentions(&ty, &self.known.drafts);
        if let TypeExpr::Named(name, _) = ty {
            return Some(Expr::Ident(name, span));
        }
        let ty = ty.text(self.interner);
        let ty = super_core::names::plain(&ty).into_owned();
        let (of, name) = (self.text(of), self.text(name));
        self.report(
            span,
            format!("`{of}.{name}` is `{ty}` here, which has no name to use as a value"),
            "only the name of a struct or sum type can stand in an expression",
        );
        Some(nothing(span))
    }

    fn is_local(&self, name: SymId) -> bool {
        self.locals.contains(&name)
    }

    fn report_at_call(&mut self, param: SymId, span: Span) {
        let param = self.text(param);
        self.report(
            span,
            format!("`{param}` is only known where the method is called"),
            format!(
                "a function outside of the type can ask `{param}` for something: `f[{param}](…)`"
            ),
        );
    }

    fn report_of_trait(&mut self, of: SymId, name: SymId, span: Span) {
        let (of, name) = (self.text(of), self.text(name));
        self.report(
            span,
            format!("each type that declares `{of}` has a `{name}` of its own"),
            format!("write `T.{name}` where `T: {of}`, or the name of a type before the dot"),
        );
    }

    fn constant_name(&mut self, owner: SymId, name: SymId) -> SymId {
        let text = format!(
            "{}.{}",
            self.interner.resolve(owner),
            self.interner.resolve(name)
        );
        self.interner.intern(&text)
    }

    /// `Stack.LIMIT`, `C.LIMIT` and `self.LIMIT`: the value that the name stands for.
    /// With `no_case`, `name` may be something else, such as a field.
    fn constant(&mut self, of: SymId, name: SymId, span: Span, no_case: bool) -> Option<Expr> {
        if self.interner.resolve(of) == "self" {
            let owner = self.owner?;
            let declared = self.known.origin.get(&owner).unwrap_or(&owner);
            if !self.members.get(declared)?.constants.contains(&name) {
                return None;
            }
            return Some(Expr::Ident(self.constant_name(owner, name), span));
        }
        if self.is_local(of) {
            return None;
        }
        let owner = self.owner_named(of)?;
        if let Some(any) = self.known.any.iter().find(|any| any.name == owner) {
            let promised = any.bounds.iter().any(|bound| {
                let bound = self.known.origin.get(bound).unwrap_or(bound);
                let members = self.members.get(bound);
                members.is_some_and(|m| m.constants.contains(&name))
            });
            self.asks |= promised;
            if !promised && !no_case {
                let (of, name) = (self.text(owner), self.text(name));
                self.report(
                    span,
                    format!("`{of}` does not promise `{name}`"),
                    format!("write `{of}: Name`, where `Name` is a trait with `{name}: i64` or another type"),
                );
                return Some(nothing(span));
            }
            return promised.then(|| nothing(span));
        }
        let declared = *self.known.origin.get(&owner).unwrap_or(&owner);
        let members = self.members.get(&declared)?;
        if !members.constants.contains(&name) {
            if !no_case && !members.is_trait && !members.cases.contains(&name) {
                let (of, name) = (self.text(owner), self.text(name));
                let (what, help) = match members.cases.is_empty() {
                    true => (
                        "constant",
                        format!("the type declares one with a line `{name} = …`"),
                    ),
                    false => ("case or constant", "check the spelling".to_string()),
                };
                self.report(span, format!("`{of}` has no {what} `{name}`"), help);
                return Some(nothing(span));
            }
            return None;
        }
        if members.is_trait {
            self.report_of_trait(declared, name, span);
            return Some(nothing(span));
        }
        if self.patterns.contains_key(&owner) {
            self.report_bare(owner, span);
            return Some(nothing(span));
        }
        Some(Expr::Ident(self.constant_name(owner, name), span))
    }

    /// Make a value of its own of each constant of each type, and find those of the traits.
    fn constants(&mut self, places: &mut [Vec<Item>]) -> HashMap<SymId, Vec<Asked>> {
        let mut asked: HashMap<SymId, Vec<Asked>> = HashMap::new();
        for item in places.iter().flatten() {
            let Item::Trait(t) = item else { continue };
            let constants = t.members.iter().filter_map(|member| {
                let MemberKind::Const { ty, value } = member.kind.clone() else {
                    return None;
                };
                Some(Asked {
                    name: member.name,
                    ty,
                    value,
                    docs: member.docs,
                    span: member.span,
                })
            });
            let constants: Vec<_> = constants.collect();
            if !constants.is_empty() {
                asked.insert(t.name, constants);
            }
        }
        for place in places.iter_mut() {
            let mut made = Vec::new();
            for item in place.iter() {
                let (owner, traits, members, span) = match item {
                    Item::Struct(s) => (s.name, &s.traits[..], &s.members, s.span),
                    Item::Sum(s) => (s.name, &s.traits[..], &s.members, s.span),
                    // For the check of its own methods.
                    Item::Trait(t) => (t.name, std::slice::from_ref(&t.name), &t.members, t.span),
                    _ => continue,
                };
                let is_trait = matches!(item, Item::Trait(_));
                let draft = is_trait || self.known.drafts.contains(&owner);
                let mut have = HashSet::new();
                for (of, wants) in traits
                    .iter()
                    .flat_map(|t| asked.get(t).into_iter().flatten().map(move |w| (*t, w)))
                {
                    if !have.insert(wants.name) {
                        continue;
                    }
                    let own = members.iter().find(|m| m.name == wants.name);
                    let own = own.and_then(|m| match &m.kind {
                        MemberKind::Const {
                            value: Some(value), ..
                        } => Some((value.clone(), m)),
                        _ => None,
                    });
                    let (value, docs, at) = match own {
                        _ if is_trait => (nothing(wants.span), wants.docs, wants.span),
                        Some((value, member)) => (value, member.docs, member.span),
                        None => {
                            let Some(mut value) = wants.value.clone() else {
                                let (label, name) = (self.text(owner), self.text(wants.name));
                                let of = self.text(of);
                                let ty = wants.ty.as_ref().map(|ty| ty.text(self.interner));
                                let ty = ty.unwrap_or_default();
                                self.report(
                                    span,
                                    format!("`{label}` does not satisfy `{of}`: missing the constant `{name}`"),
                                    format!("add a line `{name} = …` with a value of type `{ty}`"),
                                );
                                continue;
                            };
                            let mut names = self.names_of_type(of, owner, &asked);
                            names.expr(&mut value);
                            let mut mark = self.told.mark((owner, wants.name));
                            mark.expr(&mut value);
                            let mut at = wants.span;
                            mark.span(&mut at);
                            (value, wants.docs, at)
                        }
                    };
                    let name = self.constant_name(owner, wants.name);
                    made.push(constant(name, wants.ty.clone(), value, at, docs, !draft));
                }
                for member in members.iter().filter(|m| !have.contains(&m.name)) {
                    if let MemberKind::Const {
                        ty,
                        value: Some(value),
                    } = &member.kind
                    {
                        let name = self.constant_name(owner, member.name);
                        let (ty, value) = (ty.clone(), value.clone());
                        made.push(constant(name, ty, value, member.span, member.docs, !draft));
                    }
                }
                if draft {
                    let names = made.iter().filter(|b| !b.comptime).map(|b| b.name);
                    self.known.drafts.extend(names);
                }
            }
            place.splice(0..0, made.into_iter().map(Item::Binding));
        }
        asked
    }

    /// The compiler works out the constants of real types, in any order. Those of a draft are
    /// only checked, one after the other: put the ones that others need before them.
    fn order_drafts(&self, places: &mut [Vec<Item>], local_start: usize) {
        struct Needs<'a>(&'a HashMap<SymId, usize>, Vec<usize>);
        impl Rewrite for Needs<'_> {
            fn expr(&mut self, expr: &mut Expr) {
                if let Expr::Ident(name, _) = expr {
                    self.1.extend(self.0.get(name));
                }
                walk_expr(self, expr);
            }
        }
        let is_draft = |item: &Item| match item {
            Item::Binding(b) => !b.comptime && self.known.drafts.contains(&b.name),
            _ => false,
        };
        let mut drafts = Vec::new();
        let mut imported = 0;
        for (at, place) in places.iter_mut().enumerate() {
            let (moved, kept): (Vec<_>, Vec<_>) =
                std::mem::take(place).into_iter().partition(is_draft);
            *place = kept;
            drafts.extend(moved);
            if at < local_start {
                imported = drafts.len();
            }
        }
        let name = |item: &Item| match item {
            Item::Binding(b) => b.name,
            _ => unreachable!("only constants are drafts here"),
        };
        let at: HashMap<_, _> = drafts.iter().map(name).zip(0..).collect();
        let needs = drafts.iter_mut().map(|item| {
            let mut needs = Needs(&at, Vec::new());
            walk_item(&mut needs, item);
            needs.1
        });
        let needs: Vec<_> = needs.collect();
        let mut drafts: Vec<_> = drafts.into_iter().map(Some).collect();
        for (part, place) in [
            (0..imported, local_start),
            (imported..drafts.len(), places.len()),
        ] {
            let mut ordered = Vec::new();
            for index in part {
                // With `true`, all that the constant needs is in place.
                let mut open = vec![(index, false)];
                let mut seen = HashSet::new();
                while let Some((index, ready)) = open.pop() {
                    if ready {
                        ordered.extend(drafts[index].take());
                    } else if drafts[index].is_some() && seen.insert(index) {
                        open.push((index, true));
                        open.extend(needs[index].iter().map(|need| (*need, false)));
                    }
                }
            }
            // They may need the constants of any real type, and only functions need them.
            if let Some(last) = place.checked_sub(1).and_then(|at| places.get_mut(at)) {
                last.append(&mut ordered);
            }
        }
    }

    /// What the trait `of` calls `self.LIMIT` is that of the type `owner` there.
    fn names_of_type(
        &mut self,
        of: SymId,
        owner: SymId,
        asked: &HashMap<SymId, Vec<Asked>>,
    ) -> Renamed {
        let names = asked.get(&of).into_iter().flatten();
        let names: Vec<_> = names.map(|asked| asked.name).collect();
        let pair = |name| {
            let (from, to) = (
                self.constant_name(of, name),
                self.constant_name(owner, name),
            );
            (from, to)
        };
        Renamed(names.into_iter().map(pair).collect())
    }

    fn finish_queue(&mut self, positions: &[usize], places: &mut [Vec<Item>]) {
        while let Some(wanted) = self.queue.pop() {
            let mut item = self.known.patterns[wanted.pattern].clone();
            let (name, params, _) = self.pattern_at(wanted.pattern);
            let params = params.iter().map(|p| p.name);
            self.types = params.zip(wanted.args).collect();
            self.own = Some((name, wanted.name));
            self.depth = wanted.depth;
            match &mut item {
                Item::Struct(s) => (s.name, s.generics) = (wanted.name, Vec::new()),
                Item::Sum(s) => (s.name, s.generics) = (wanted.name, Vec::new()),
                Item::Trait(t) => (t.name, t.generics) = (wanted.name, Vec::new()),
                Item::Function(f) => (f.name, f.generics) = (wanted.name, Vec::new()),
                _ => {}
            }
            remark_item(&mut self.told.mark((wanted.name, wanted.name)), &mut item);
            self.item(&mut item);
            self.types.clear();
            self.own = None;
            self.depth = 0;
            places[positions[wanted.pattern]].push(item);
        }
    }

    /// In a function for all types: the one that is called has to be for all types too.
    fn call_plain(&mut self, call: &mut Expr) {
        let name = match call {
            Expr::Call { callee, .. } => match &mut **callee {
                Expr::Ident(name, _) | Expr::ComptimeRef { name, .. } => name,
                _ => return,
            },
            Expr::Pipeline { method, .. } => method,
            _ => return,
        };
        if !self.is_local(*name)
            && let Some(plain) = self.plain.get_mut(name)
        {
            plain.wanted = true;
            *name = plain.name;
        }
    }

    fn make_plain(&mut self, positions: &[usize], places: &mut [Vec<Item>]) {
        let open = |plain: &Plain| plain.wanted && !plain.made;
        while let Some(of) = (self.plain.iter()).find_map(|(of, plain)| open(plain).then_some(*of))
        {
            let plain = self.plain.get_mut(&of).expect("just found");
            plain.made = true;
            let name = plain.name;
            self.settled.insert(name);
            // Functions of the same name for certain types are still closer than this one.
            let mut copies = Vec::new();
            for (at, place) in places.iter().enumerate() {
                let same = place.iter().filter(
                    |item| matches!(item, Item::Function(f) if f.name == of && f.owner.is_none()),
                );
                copies.extend(same.map(|item| (at, item.clone(), false)));
            }
            for own in self.known.families.get(&of).into_iter().flatten() {
                let index = self.patterns[own];
                copies.push((positions[index], self.known.patterns[index].clone(), true));
            }
            for (at, mut item, open) in copies {
                if let Item::Function(f) = &mut item {
                    f.name = name;
                }
                remark_item(&mut self.told.mark((name, name)), &mut item);
                if open {
                    self.in_plain = true;
                    self.item(&mut item);
                    self.in_plain = false;
                }
                places[at].push(item);
            }
            self.finish_queue(positions, places);
        }
    }

    fn item(&mut self, item: &mut Item) {
        let (name, members) = match item {
            Item::Struct(s) => (s.name, &mut s.members),
            Item::Sum(s) => (s.name, &mut s.members),
            Item::Trait(t) => (t.name, &mut t.members),
            item => return self.item_parts(item),
        };
        self.owner = Some(name);
        // Inside, `Item` is what the type says it is.
        let types = members
            .iter()
            .filter(|m| matches!(m.kind, MemberKind::Type { .. }));
        let types: Vec<_> = types.map(|m| (m.name, m.inside, m.span)).collect();
        let outer = (!types.is_empty()).then(|| self.types.clone());
        for (member, inside, span) in types {
            if let Some(ty) = self.member_type(name, member, span) {
                self.types.insert(inside, ty);
            }
        }
        for member in members {
            if let MemberKind::Const { ty, value } = &mut member.kind {
                if let Some(ty) = ty {
                    self.ty(ty);
                }
                if let Some(value) = value {
                    self.asks = false;
                    self.expr(value);
                    if self.asks {
                        *value = nothing(value.span());
                    }
                }
            }
        }
        self.item_parts(item);
        if let Some(outer) = outer {
            self.types = outer;
        }
        self.owner = None;
    }

    fn item_parts(&mut self, item: &mut Item) {
        match item {
            Item::Struct(s) => {
                self.traits(&mut s.traits, &mut s.trait_args, s.span);
                if let Some(refinement) = &mut s.refinement {
                    self.ty(&mut refinement.base);
                    self.expr(&mut refinement.cond);
                }
                for field in &mut s.fields {
                    self.ty(&mut field.ty);
                    if let Some(default) = &mut field.default {
                        self.asks = false;
                        self.expr(default);
                        if self.asks {
                            *default = nothing(default.span());
                        }
                    }
                }
                for method in &mut s.methods {
                    self.function(method);
                }
            }
            Item::Sum(s) => {
                self.traits(&mut s.traits, &mut s.trait_args, s.span);
                for (_, ty) in s.variants.iter_mut().flat_map(|v| &mut v.fields) {
                    self.ty(ty);
                }
                for method in &mut s.methods {
                    self.function(method);
                }
            }
            Item::Trait(t) => {
                for method in &mut t.methods {
                    for param in &mut method.params {
                        self.ty(&mut param.ty);
                    }
                    if let Some(ret) = &mut method.ret {
                        self.ty(ret);
                    }
                    if let Some(body) = &mut method.body {
                        crate::walk::walk_body(self, body);
                    }
                }
            }
            Item::Function(f) => self.function(f),
            Item::Binding(b) => {
                if let Some(ty) = &mut b.ty {
                    self.ty(ty);
                }
                self.expr(&mut b.value);
            }
            Item::State(s) => {
                if let Some(ty) = &mut s.ty {
                    self.ty(ty);
                }
                self.expr(&mut s.value);
            }
            Item::Test(t) => self.block(&mut t.body),
            Item::Use(_) | Item::Macro(_) | Item::Extend(_) => {}
        }
    }

    fn function(&mut self, f: &mut Function) {
        self.at_call = f.generics.iter().map(|p| p.name).collect();
        for param in &f.generics {
            for (at, bound) in param.bounds.iter().enumerate() {
                let told = param.args.iter().any(|args| args.at == at);
                if told || self.patterns.contains_key(bound) {
                    let (label, bound) = (self.text(param.name), self.text(*bound));
                    self.report(
                        param.span,
                        format!("a method cannot ask its own `{label}` for `{bound}`, which has types of its own"),
                        "write a function outside of the type, which takes the value first",
                    );
                }
            }
        }
        // The `T` of `convert[T]` is not the one of the type around it.
        let hidden: Vec<_> = self
            .at_call
            .iter()
            .filter_map(|name| self.types.remove_entry(name))
            .collect();
        let outer = self.locals.len();
        self.function_parts(f);
        self.locals.truncate(outer);
        self.types.extend(hidden);
        self.at_call.clear();
    }

    fn function_parts(&mut self, f: &mut Function) {
        if let Some(owner) = &mut f.owner {
            self.name(owner);
        }
        for attr in &mut f.attrs {
            if let MetaAttrKind::Requires(e) | MetaAttrKind::Ensures(e) | MetaAttrKind::Memory(e) =
                &mut attr.kind
            {
                self.expr(e);
            }
        }
        // The law that states a contract is a function of its own: `self.LIMIT` in it is what the
        // type of its `self` says.
        let outer = self.owner;
        if outer.is_none()
            && let Some(receiver) = (f.params.iter())
                .find(|p| matches!(self.interner.resolve(p.name), "self" | "old_self"))
                .map(|p| p.ty.clone())
        {
            let mut receiver = receiver;
            self.ty(&mut receiver);
            if let TypeExpr::Named(owner, _) = receiver {
                self.owner = Some(owner);
            }
        }
        self.asks = false;
        walk_function(self, f);
        self.owner = outer;
        if self.asks {
            // There is no real type to check this with: each use of the pattern does it.
            f.body = FnBody::Expr(nothing(f.span));
            f.attrs.clear();
            for param in &mut f.params {
                param.name = self.interner.intern("_");
            }
        }
    }

    fn traits(&mut self, traits: &mut [SymId], args: &mut Vec<TraitArgs>, span: Span) {
        for mut applied in std::mem::take(args) {
            for arg in &mut applied.args {
                self.ty(arg);
            }
            let name = traits[applied.at];
            if !self.patterns.contains_key(&name) {
                let label = self.text(name);
                self.report(
                    applied.span,
                    format!("trait `{label}` takes no types"),
                    format!("write `{label}`"),
                );
            } else if let Some(own) = self.instance(name, applied.args, applied.span) {
                traits[applied.at] = own;
            }
        }
        for name in traits {
            if self.patterns.contains_key(name) {
                self.report_bare(*name, span);
            }
        }
    }

    /// The name of a type in an expression, a pattern or the header of a method.
    fn name(&mut self, name: &mut SymId) {
        if let Some((pattern, own)) = self.own
            && pattern == *name
        {
            *name = own;
        } else if let Some(TypeExpr::Named(to, _)) = self.types.get(name) {
            *name = *to;
            self.asks |= self.known.any.iter().any(|param| param.name == *to);
        }
    }

    /// A name in an expression that has to stand for one type.
    fn report_if_bare(&mut self, name: SymId, span: Span) {
        if let Some(&pattern) = self.patterns.get(&name) {
            // A variable may have the name of a function, which only the checker can tell.
            if !matches!(self.known.patterns[pattern], Item::Function(_)) {
                self.report_bare(name, span);
            }
        } else if self.at_call.contains(&name) {
            self.report_at_call(name, span);
        } else if let Some(stands_for) = self.types.get(&name) {
            let stands_for = stands_for.text(self.interner);
            let label = self.text(name);
            self.report(
                span,
                format!("`{label}` is `{stands_for}` here, which has no name to use as a value"),
                "only the name of a struct or sum type can stand in an expression",
            );
        }
    }

    fn report_bare(&mut self, name: SymId, span: Span) {
        let (message, help) = self.known.bare(name, self.interner);
        self.report(span, message, help);
    }

    /// `first(stack)` says with its arguments what `T` is, if the checker has found it out.
    /// Otherwise the call stays as it is, for the checker.
    fn settle_call(&mut self, expr: &mut Expr) {
        let (name, span) = match expr {
            Expr::Call { callee, span, .. } => match callee.as_ref() {
                Expr::Ident(name, _) | Expr::ComptimeRef { name, .. } if !self.is_local(*name) => {
                    (*name, *span)
                }
                _ => return,
            },
            Expr::Pipeline {
                method, free, span, ..
            } => (free.unwrap_or(*method), *span),
            _ => return,
        };
        if !self.known.families.contains_key(&name) {
            return;
        }
        if self.own.is_some_and(|(pattern, _)| pattern == name)
            && self.known.families[&name].len() == 1
            && matches!(expr, Expr::Call { .. })
        {
            return;
        }
        let key = span_key(span);
        let found = self.told.types.get(&(key, name)).cloned();
        let Some(own) = found.and_then(|(of, args)| self.instance(of, args, span)) else {
            self.known.open.insert(key, name);
            return;
        };
        match expr {
            Expr::Pipeline { method, free, .. } => {
                // The type of the value may have a method of that name, which comes first.
                match free.is_some() || self.methods.contains(method) {
                    true => *free = Some(own),
                    false => *method = own,
                }
            }
            Expr::Call { callee, .. } => {
                if let Expr::Ident(name, _) | Expr::ComptimeRef { name, .. } = callee.as_mut() {
                    *name = own;
                }
            }
            _ => {}
        }
    }

    /// Give every type the methods with a body that its traits have and it lacks.
    fn supply_methods(&mut self, items: &mut [Item], asked: &HashMap<SymId, Vec<Asked>>) {
        let mut supplied: HashMap<SymId, Vec<TraitMethod>> = HashMap::new();
        for item in items.iter() {
            if let Item::Trait(t) = item
                && t.methods.iter().any(|m| m.body.is_some())
            {
                let with_body = t.methods.iter().filter(|m| m.body.is_some());
                supplied.insert(t.name, with_body.cloned().collect());
            }
        }
        if supplied.is_empty() {
            return;
        }
        for item in items {
            let (name, exported, traits, methods) = match item {
                Item::Struct(s) => (s.name, s.exported, &s.traits, &mut s.methods),
                Item::Sum(s) => (s.name, s.exported, &s.traits, &mut s.methods),
                _ => continue,
            };
            let given = traits
                .iter()
                .filter_map(|t| Some((*t, supplied.get(t)?)))
                .flat_map(|(t, methods)| methods.iter().map(move |m| (t, m)));
            for (of, method) in given {
                if methods.iter().any(|m| m.name == method.name) {
                    continue;
                }
                let mut f = Function {
                    exported,
                    private: method.private,
                    name: method.name,
                    owner: Some(name),
                    generics: Vec::new(),
                    params: method.params.clone(),
                    ret: method.ret.clone(),
                    body: method.body.clone().expect("only methods with a body"),
                    span: method.span,
                    attrs: method.attrs.clone(),
                    docs: method.docs,
                };
                let receiver = f.params.first_mut();
                if let Some(receiver) = receiver.filter(|p| self.interner.resolve(p.name) == "self")
                {
                    receiver.ty = TypeExpr::Named(name, receiver.span);
                }
                if asked.contains_key(&of) {
                    walk_function(&mut self.names_of_type(of, name, asked), &mut f);
                }
                walk_function(&mut self.told.mark((name, method.name)), &mut f);
                methods.push(f);
            }
        }
    }
}

impl Rewrite for Pass<'_> {
    fn ty(&mut self, ty: &mut TypeExpr) {
        match ty {
            TypeExpr::Named(name, span) => {
                if let Some(to) = self.types.get(name) {
                    *ty = to.clone();
                } else if let Some((pattern, own)) = self.own
                    && pattern == *name
                {
                    *name = own;
                } else if self.patterns.contains_key(name) {
                    let (bare, at) = (*name, *span);
                    self.report_bare(bare, at);
                    *name = self.interner.intern("_");
                }
            }
            TypeExpr::Apply {
                name, args, span, ..
            } if self.patterns.contains_key(name) => {
                for arg in args.iter_mut() {
                    self.ty(arg);
                }
                let (name, args, span) = (*name, std::mem::take(args), *span);
                if let Some(param) = args.iter().find_map(|arg| mentioned(arg, &self.at_call)) {
                    let (param, label) = (self.text(param), self.text(name));
                    self.report(
                        span,
                        format!("`{param}` is only known where the function is called, so there is no `{label}[{param}]` to declare here"),
                        format!("a function outside of the type can do that: `f[{param}](…) : {label}[{param}]`, called as `f[i64](…)`"),
                    );
                    *ty = TypeExpr::Named(self.interner.intern("_"), span);
                    return;
                }
                let own = self.instance(name, args, span);
                let own = own.unwrap_or_else(|| self.interner.intern("_"));
                *ty = TypeExpr::Named(own, span);
            }
            TypeExpr::Path(path, span) => {
                let (path, span) = (std::mem::take(path), *span);
                *ty = match self.type_of_type(&path, span) {
                    Some(found) => found,
                    None => TypeExpr::Path(path, span),
                };
            }
            TypeExpr::Member(of, name, span) => {
                self.ty(of);
                let of = std::mem::replace(&mut **of, TypeExpr::Type(*span));
                *ty = self.type_inside(of, *name, *span);
            }
            _ => walk_type(self, ty),
        }
    }

    fn binder(&mut self, name: &mut SymId) {
        self.locals.push(*name);
    }

    fn block(&mut self, block: &mut Block) {
        let outer = self.locals.len();
        walk_block(self, block);
        self.locals.truncate(outer);
    }

    fn stmt(&mut self, stmt: &mut Stmt) {
        let outer = self.locals.len();
        walk_stmt(self, stmt);
        if !stmt.declares() {
            self.locals.truncate(outer);
        }
    }

    fn arm(&mut self, arm: &mut WhenArm) {
        let outer = self.locals.len();
        walk_arm(self, arm);
        self.locals.truncate(outer);
    }

    fn pattern(&mut self, pattern: &mut WhenPattern) {
        if let WhenPattern::VariantBind {
            sum, args, span, ..
        } = pattern
        {
            // `Holder.Item.Case { … }`, `Holder[i64].Item.Case { … }`
            let path = self.interner.resolve(*sum).to_owned();
            let mut path: Vec<_> = path.split('.').map(|n| self.interner.intern(n)).collect();
            if path.len() > 1 && args.is_empty() {
                if let Some(own) = self.type_at_path(*sum, *span) {
                    *sum = own;
                }
            } else {
                *sum = path.remove(0);
            }
            if args.is_empty() {
                self.name(sum);
            } else {
                for arg in args.iter_mut() {
                    self.ty(arg);
                }
                let args = std::mem::take(args);
                if !self.patterns.contains_key(sum) {
                    self.report_takes_none(*sum, *span);
                } else if let Some(own) = self.instance(*sum, args, *span) {
                    let mut ty = TypeExpr::Named(own, *span);
                    for name in path {
                        ty = self.type_inside(ty, name, *span);
                    }
                    if let TypeExpr::Named(own, _) = ty {
                        *sum = own;
                    }
                }
            }
        }
        walk_pattern(self, pattern);
    }

    fn expr(&mut self, expr: &mut Expr) {
        let outer = self.locals.len();
        self.rewrite(expr);
        self.locals.truncate(outer);
    }
}

impl Pass<'_> {
    fn rewrite(&mut self, expr: &mut Expr) {
        // `s.EOF`: a field in upper case, not a case of a sum type.
        if let Expr::NamedVariant {
            sum,
            variant,
            args,
            span,
        } = expr
            && self.is_local(*sum)
        {
            let (base, span) = (Box::new(Expr::Ident(*sum, *span)), *span);
            *expr = match args.is_empty() {
                true => Expr::Field {
                    base,
                    field: *variant,
                    span,
                },
                false => Expr::Pipeline {
                    base,
                    method: *variant,
                    free: None,
                    args: std::mem::take(args),
                    span,
                },
            };
        }
        // `C.Item`, `Stack[i64].Item`, `C.Keys.Item` in front of `.zero()`, `.LIMIT` and `{ … }`.
        if let Expr::Field { base, .. } | Expr::Pipeline { base, .. } = expr
            && let Some(own) = self.type_of_path(base)
        {
            **base = Expr::Ident(own, base.span());
            // `Holder.Item.Case(1)`: a word like this after a type is a case.
            let (case, args, span) = match expr {
                Expr::Field { field, span, .. } => (*field, None, *span),
                Expr::Pipeline {
                    method, args, span, ..
                } => (*method, Some(args), *span),
                _ => unreachable!("one of the two above"),
            };
            let text = self.interner.resolve(case);
            if text.starts_with(|c: char| c.is_ascii_uppercase()) {
                *expr = Expr::NamedVariant {
                    sum: own,
                    variant: case,
                    args: args.map(std::mem::take).unwrap_or_default(),
                    span,
                };
            }
        }
        if let Expr::StructLit {
            module,
            name: Some(name),
            span,
            ..
        } = expr
            && let Some(of) = module.take()
        {
            if let Some(own) = self.type_in_type(of, *name, *span) {
                *name = own;
            } else {
                // `Stack.Item.Key{…}`
                let path = self.constant_name(of, *name);
                if let Some(own) = self.type_at_path(path, *span) {
                    *name = own;
                }
            }
        }
        if let Expr::NamedVariant {
            sum,
            variant,
            args,
            span,
        } = expr
            && args.is_empty()
            && let Some(value) = self.type_as_value(*sum, *variant, *span)
        {
            *expr = value;
            return;
        }
        let member = match expr {
            Expr::Field { base, field, span } => match **base {
                Expr::Ident(of, _) => Some((of, *field, *span, true)),
                _ => None,
            },
            Expr::NamedVariant {
                sum,
                variant,
                args,
                span,
            } if args.is_empty() => Some((*sum, *variant, *span, false)),
            _ => None,
        };
        if let Some((of, name, span, no_case)) = member
            && let Some(value) = self.constant(of, name, span, no_case)
        {
            *expr = value;
            return;
        }
        // `Limits.check(3)`: a constant that is a function.
        let called = match expr {
            Expr::NamedVariant {
                sum,
                variant,
                args,
                span,
            } => Some((*sum, *variant, args, *span)),
            Expr::Pipeline {
                base,
                method,
                args,
                span,
                ..
            } => match **base {
                Expr::Ident(of, _) => Some((of, *method, args, *span)),
                _ => None,
            },
            _ => None,
        };
        if let Some((of, name, args, span)) = called
            && let Some(function) = self.constant(of, name, span, true)
        {
            let mut args = std::mem::take(args);
            for arg in &mut args {
                self.expr(arg);
            }
            *expr = Expr::Call {
                callee: Box::new(function),
                args,
                punning: false,
                span,
            };
            return;
        }
        match expr {
            Expr::Applied {
                args,
                expr: inner,
                span,
            } => {
                let span = *span;
                let mut args = std::mem::take(args);
                let mut inner = std::mem::replace(&mut **inner, Expr::None(span));
                let mut name = head(&mut inner).map(|name| *name);
                let is_local = name.is_some_and(|name| self.is_local(name));
                // Of several functions, one that takes so many types.
                if !is_local
                    && let Some(family) = name.and_then(|name| self.known.families.get(&name))
                {
                    let takes = |own: &&SymId| {
                        let pattern = header(&self.known.patterns[self.patterns[*own]]);
                        pattern.is_some_and(|(_, params, _)| params.len() == args.len())
                    };
                    name = family.iter().find(takes).copied().or(name);
                }
                match name.filter(|_| !is_local) {
                    Some(name) if self.patterns.contains_key(&name) => {
                        for arg in &mut args {
                            self.ty(arg);
                        }
                        if let (Some(own), Some(at)) =
                            (self.instance(name, args, span), head(&mut inner))
                        {
                            *at = own;
                        }
                        *expr = inner;
                    }
                    // A contract cannot tell which functions are told their types.
                    Some(name)
                        if self.settled.contains(&name) && span.expansion_mark() >= OF_CONTRACT =>
                    {
                        *expr = inner;
                    }
                    Some(name) if self.settled.contains(&name) => {
                        let label = self.text(name);
                        self.report(
                            span,
                            format!("`{label}` finds its types from the arguments"),
                            format!("write `{label}(…)`"),
                        );
                        *expr = inner;
                    }
                    _ => match element_of(args, inner) {
                        Ok(element) => *expr = element,
                        Err(inner) => {
                            if let Some(name) = name {
                                self.report_takes_none(name, span);
                            }
                            *expr = inner;
                        }
                    },
                }
                return self.expr(expr);
            }
            // `decode(Tree[i64], text)`
            Expr::Index { base, index, span } if matches!(**base, Expr::Ident(name, _) if !self.is_local(name) && self.patterns.contains_key(&name)) => {
                if let Some(arg) = type_named(index) {
                    *expr = Expr::Applied {
                        args: vec![arg],
                        expr: base.clone(),
                        span: *span,
                    };
                    return self.expr(expr);
                }
            }
            // The checker finds the arguments of `Tree.Leaf(1)` where a `Tree[i64]` is expected.
            Expr::NamedVariant { sum, .. } => self.name(sum),
            Expr::Call { .. } | Expr::Pipeline { .. } => {
                if self.in_plain {
                    self.call_plain(expr);
                }
                self.settle_call(expr);
                // The name of a function whose types are open is no mistake here.
                if let Expr::Call { args, span, .. } = expr
                    && self.known.open.contains_key(&span_key(*span))
                {
                    for arg in args {
                        self.expr(arg);
                    }
                    return;
                }
            }
            Expr::Ident(name, _) if self.is_local(*name) => {}
            Expr::Ident(name, span) => {
                if let Some(plain) = self.plain.get_mut(name) {
                    plain.wanted = true;
                    *name = plain.name;
                    return;
                }
                self.name(name);
                self.report_if_bare(*name, *span);
            }
            Expr::StructLit {
                name: Some(name),
                span,
                ..
            } => {
                self.name(name);
                self.report_if_bare(*name, *span);
            }
            _ => {}
        }
        walk_expr(self, expr);
    }
}

impl Pass<'_> {
    fn report_takes_none(&mut self, name: SymId, span: Span) {
        let label = self.text(name);
        self.report(
            span,
            format!("`{label}` takes no types"),
            format!("write `{label}`, or declare it as `{label}[T] = {{ … }}`"),
        );
    }
}

/// The type that `expr` names, where only a type makes sense.
fn type_named(expr: &Expr) -> Option<TypeExpr> {
    Some(match expr {
        Expr::Ident(name, span) => TypeExpr::Named(*name, *span),
        Expr::Array(items, span) if items.len() == 1 => {
            TypeExpr::List(Box::new(type_named(&items[0])?), *span)
        }
        Expr::Index { base, index, span } => match **base {
            Expr::Ident(name, _) => TypeExpr::Apply {
                module: None,
                name,
                args: vec![type_named(index)?],
                span: *span,
            },
            _ => return None,
        },
        _ => return None,
    })
}

/// The name that a [`Expr::Applied`] gives arguments to.
pub(crate) fn head(expr: &mut Expr) -> Option<&mut SymId> {
    match expr {
        Expr::Ident(name, _) => Some(name),
        // `Stack[i64].Item{…}`
        Expr::StructLit { module, name, .. } => module.as_mut().or(name.as_mut()),
        Expr::NamedVariant { sum, .. } => Some(sum),
        Expr::Pipeline { base, .. }
        | Expr::Field { base, .. }
        | Expr::Call { callee: base, .. } => head(base),
        _ => None,
    }
}

/// `Rates[i].low` looks like a type with an argument until names are resolved. This is what it
/// means where `Rates` is a value. Gives `expr` back if it can only be a type.
pub(crate) fn element_of(args: Vec<TypeExpr>, mut expr: Expr) -> Result<Expr, Expr> {
    fn value(ty: &TypeExpr) -> Option<Expr> {
        Some(match ty {
            TypeExpr::Named(name, span) => Expr::Ident(*name, *span),
            TypeExpr::Path(path, span) => {
                let first = Expr::Ident(path[0], *span);
                path[1..].iter().fold(first, |base, field| Expr::Field {
                    base: Box::new(base),
                    field: *field,
                    span: *span,
                })
            }
            TypeExpr::Apply {
                name, args, span, ..
            } if args.len() == 1 => Expr::Index {
                base: Box::new(Expr::Ident(*name, *span)),
                index: Box::new(value(&args[0])?),
                span: *span,
            },
            _ => return None,
        })
    }
    fn place(expr: &mut Expr, index: Expr) -> bool {
        match expr {
            Expr::Ident(name, span) => {
                *expr = Expr::Index {
                    base: Box::new(Expr::Ident(*name, *span)),
                    span: span.merge(index.span()),
                    index: Box::new(index),
                };
                true
            }
            Expr::Pipeline { base, .. }
            | Expr::Field { base, .. }
            | Expr::Call { callee: base, .. } => place(base, index),
            _ => false,
        }
    }
    let [arg] = &args[..] else { return Err(expr) };
    let Some(index) = value(arg) else {
        return Err(expr);
    };
    if let Expr::NamedVariant {
        sum,
        variant,
        args,
        span,
    } = &mut expr
    {
        let base = Box::new(Expr::Ident(*sum, *span));
        expr = match args.is_empty() {
            true => Expr::Field {
                base,
                field: *variant,
                span: *span,
            },
            false => Expr::Pipeline {
                base,
                method: *variant,
                free: None,
                args: std::mem::take(args),
                span: *span,
            },
        };
    }
    match place(&mut expr, index) {
        true => Ok(expr),
        false => Err(expr),
    }
}

fn constant(
    name: SymId,
    ty: Option<TypeExpr>,
    value: Expr,
    span: Span,
    docs: SymId,
    comptime: bool,
) -> Binding {
    Binding {
        // It is there for whoever sees the type, so nobody has to use it.
        exported: true,
        mutable: false,
        comptime,
        name,
        ty,
        value,
        span,
        attrs: Vec::new(),
        docs,
    }
}

struct Renamed(HashMap<SymId, SymId>);

impl Rewrite for Renamed {
    fn expr(&mut self, expr: &mut Expr) {
        if let Expr::Ident(name, _) = expr
            && let Some(to) = self.0.get(name)
        {
            *name = *to;
        }
        walk_expr(self, expr);
    }
}

/// Positions of their own for everything in a copy: types are kept by position.
pub(crate) fn remark_item(mark: &mut Remark, item: &mut Item) {
    match item {
        Item::Struct(s) => {
            mark.span(&mut s.span);
            for member in &mut s.members {
                walk_member(mark, member);
            }
            for field in &mut s.fields {
                mark.ty(&mut field.ty);
                mark.span(&mut field.span);
                if let Some(default) = &mut field.default {
                    mark.expr(default);
                }
            }
            for method in &mut s.methods {
                walk_function(mark, method);
            }
        }
        Item::Sum(s) => {
            mark.span(&mut s.span);
            for member in &mut s.members {
                walk_member(mark, member);
            }
            for variant in &mut s.variants {
                mark.span(&mut variant.span);
                for (_, ty) in &mut variant.fields {
                    mark.ty(ty);
                }
            }
            for method in &mut s.methods {
                walk_function(mark, method);
            }
        }
        Item::Function(f) => walk_function(mark, f),
        Item::Trait(t) => {
            mark.span(&mut t.span);
            for member in &mut t.members {
                walk_member(mark, member);
            }
            for method in &mut t.methods {
                mark.span(&mut method.span);
                for param in &mut method.params {
                    crate::walk::walk_param(mark, param);
                }
                if let Some(ret) = &mut method.ret {
                    mark.ty(ret);
                }
                if let Some(body) = &mut method.body {
                    crate::walk::walk_body(mark, body);
                }
            }
        }
        _ => {}
    }
}

/// Put the types that the checker found behind bare names, as in `Tree.Leaf { value } => …`,
/// into the code.
pub(crate) fn settle(module: &mut Module, found: &HashMap<u64, SymId>) {
    let drafts = &module.generics.drafts;
    let is_draft = |item: &Item| match item {
        Item::Struct(s) => drafts.contains(&s.name),
        Item::Sum(s) => drafts.contains(&s.name),
        Item::Trait(t) => drafts.contains(&t.name),
        Item::Function(f) => drafts.contains(&f.name),
        Item::Binding(b) => drafts.contains(&b.name),
        _ => false,
    };
    module.items.retain(|item| !is_draft(item));
    if found.is_empty() {
        return;
    }
    let mut names = Names(found);
    for item in &mut module.items {
        match item {
            Item::Struct(s) => {
                for default in s.fields.iter_mut().filter_map(|f| f.default.as_mut()) {
                    names.expr(default);
                }
                for method in &mut s.methods {
                    walk_function(&mut names, method);
                }
            }
            Item::Sum(s) => {
                for method in &mut s.methods {
                    walk_function(&mut names, method);
                }
            }
            Item::Function(f) => walk_function(&mut names, f),
            Item::Binding(b) => names.expr(&mut b.value),
            Item::State(s) => names.expr(&mut s.value),
            Item::Test(t) => names.block(&mut t.body),
            Item::Trait(_) | Item::Use(_) | Item::Macro(_) | Item::Extend(_) => {}
        }
    }
}

struct Names<'a>(&'a HashMap<u64, SymId>);

impl Rewrite for Names<'_> {
    fn expr(&mut self, expr: &mut Expr) {
        if let Expr::NamedVariant { sum, span, .. } = expr
            && let Some(found) = self.0.get(&span_key(*span))
        {
            *sum = *found;
        }
        walk_expr(self, expr);
    }

    fn pattern(&mut self, pattern: &mut WhenPattern) {
        if let WhenPattern::VariantBind { sum, span, .. } = pattern
            && let Some(found) = self.0.get(&span_key(*span))
        {
            *sum = *found;
        }
        walk_pattern(self, pattern);
    }
}
