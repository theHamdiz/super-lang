//! What the type checker says about code that runs while compiling.
//!
//! The checker decides where a whole number becomes a float, where a value is tested, and which of
//! several functions a call means. The compiler does what it says, and so does the interpreter:
//! that is why code gives the same here as in the running program. The checker sees the program
//! before anything of it is replaced, with compile-time code written as ordinary code.

use super::*;
use crate::sema::{SemanticAnalyzer, TypeKind, TypedModule};
use super_core::{Held, Num, Test};

/// What happens to the value of one expression.
#[derive(Clone, Copy, Default)]
pub(super) struct Note {
    /// The test of what a generic function gives.
    pub result: Option<Test>,
    pub held: Option<Test>,
    pub to_float: bool,
}

pub(crate) struct Notes {
    typed: TypedModule,
    /// By [`span_key`].
    notes: HashMap<u64, Note>,
    /// Functions with compile-time code whose types show when that is replaced.
    changing: HashSet<u64>,
    /// The value of a constant or a default of a field has such code.
    all_change: bool,
    /// What the checker said when that was replaced.
    later: Option<Box<Notes>>,
}

impl Notes {
    /// `None` if nothing in `module` runs while it is compiled.
    pub(crate) fn of(
        module: &Module,
        interner: &mut Interner,
        prepare: impl Fn(&mut SemanticAnalyzer),
    ) -> Option<Self> {
        let mut module = module.clone();
        let mut ordinary = Ordinary {
            found: false,
            unknown: interner.intern("_"),
            quoting: HashSet::new(),
            here: false,
            changing: HashSet::new(),
        };
        for item in &module.items {
            if let Item::Function(f) = item
                && makes_code(f)
            {
                ordinary.quoting.insert(f.name);
            }
        }
        let mut all_change = false;
        for item in &mut module.items {
            if let Item::Binding(b) = item {
                ordinary.found |= b.comptime;
            }
            ordinary.here = false;
            crate::walk::walk_item(&mut ordinary, item);
            all_change |= ordinary.here && !matches!(item, Item::Test(_));
        }
        if !ordinary.found {
            return None;
        }
        // The program has these later.
        let mut mirrors = Vec::new();
        for item in &mut module.items {
            match item {
                Item::Function(f) => mirrors.extend(synthesize_symmetric(f).map(Item::Function)),
                Item::Struct(StructDef { methods, .. }) | Item::Sum(SumDef { methods, .. }) => {
                    let mirrors: Vec<_> = methods.iter().filter_map(synthesize_symmetric).collect();
                    methods.extend(mirrors);
                }
                _ => {}
            }
        }
        module.items.extend(mirrors);
        let mut notes = Self::by_checking(&module, interner, prepare);
        (notes.changing, notes.all_change) = (ordinary.changing, all_change);
        Some(notes)
    }

    fn by_checking(
        module: &Module,
        interner: &mut Interner,
        prepare: impl Fn(&mut SemanticAnalyzer),
    ) -> Self {
        // What is wrong in the program is reported when its final form is checked.
        let mut nobody = Diagnostics::new();
        let mut checker = SemanticAnalyzer::new(interner, &mut nobody);
        prepare(&mut checker);
        let typed = checker.analyze(module);
        let mut notes: HashMap<u64, Note> = HashMap::new();
        for key in &typed.to_float {
            notes.entry(*key).or_default().to_float = true;
        }
        for (key, test) in &typed.held {
            notes.entry(*key).or_default().held = *test;
        }
        for (key, test) in &typed.results {
            notes.entry(*key).or_default().result = *test;
        }
        Self {
            typed,
            notes,
            changing: HashSet::new(),
            all_change: false,
            later: None,
        }
    }

    /// Check `module`, which has no compile-time code any more, and go by that from now on.
    pub(super) fn look_again(
        &mut self,
        module: &Module,
        interner: &mut Interner,
        prepare: impl Fn(&mut SemanticAnalyzer),
    ) {
        self.later = Some(Box::new(Self::by_checking(module, interner, prepare)));
    }

    /// May some of the types be others once compile-time code is replaced?
    pub(super) fn may_change(&self) -> bool {
        self.all_change || !self.changing.is_empty()
    }

    /// [`Self::may_change`] for the types in `f`.
    pub(super) fn may_be_wrong(&self, f: &Function) -> bool {
        self.all_change || self.changing.contains(&span_key(f.span))
    }

    /// What the calls of generic functions tell them.
    pub(super) fn told(&mut self) -> crate::generics::Finds {
        let mut told = std::mem::take(&mut self.typed.told);
        told.extend(std::mem::take(&mut self.typed.told_late));
        told
    }

    /// What says most about the code at `span`.
    fn about(&self, span: Span) -> &Self {
        match &self.later {
            Some(later) if later.typed.expr_types.contains_key(&span_key(span)) => later,
            _ => self,
        }
    }

    pub(super) fn at(&self, span: Span) -> Option<Note> {
        self.about(span).notes.get(&span_key(span)).copied()
    }

    /// Has the checker seen what stands at `span`?
    pub(super) fn knows(&self, span: Span) -> bool {
        self.about(span)
            .typed
            .expr_types
            .contains_key(&span_key(span))
    }

    /// The type of the expression at `span`, without `?` and `!`.
    pub(super) fn kind(&self, span: Span) -> Option<&TypeKind> {
        let typed = &self.about(span).typed;
        let mut ty = *typed.expr_types.get(&span_key(span))?;
        loop {
            match typed.types.get_type(ty) {
                TypeKind::Optional(inner) | TypeKind::Error(inner) => ty = *inner,
                kind => return Some(kind),
            }
        }
    }

    /// The types that the pattern at `span` names.
    pub(super) fn type_pattern(&self, span: Span) -> Option<&[SymId]> {
        let types = self.about(span).typed.type_patterns.get(&span_key(span))?;
        Some(types)
    }

    /// The test of what a call leaves in the place that it got at `span`.
    pub(super) fn handed_back(&self, span: Span) -> Option<Test> {
        let test = self.about(span).typed.handed_back.get(&span_key(span))?;
        *test
    }

    /// Is `f` the function that the call at `span` means?
    pub(super) fn means(&self, span: Span, f: &Function) -> bool {
        let Some(Some(callee)) = self.about(span).typed.callees.get(&span_key(span)) else {
            return false;
        };
        let (at, names) = &callee.function;
        *at == span_key(f.span) && f.params.iter().map(|p| p.name).eq(names.iter().copied())
    }
}

/// Writes compile-time code as the ordinary code that does the same.
struct Ordinary {
    found: bool,
    unknown: SymId,
    /// Functions that give quoted code.
    quoting: HashSet<SymId>,
    /// There was code whose types show later.
    here: bool,
    changing: HashSet<u64>,
}

impl Rewrite for Ordinary {
    fn function(&mut self, f: &mut Function) {
        let around = std::mem::take(&mut self.here);
        crate::walk::walk_function(self, f);
        if self.here && !makes_code(f) {
            self.changing.insert(span_key(f.span));
        }
        self.here = around;
    }

    fn stmt(&mut self, stmt: &mut Stmt) {
        if let Stmt::Comptime(comptime) = stmt {
            (self.found, self.here) = (true, true);
            *stmt = match comptime.clone() {
                ComptimeStmt::Block(body, _) => Stmt::Expr(Expr::Block(body)),
                ComptimeStmt::If {
                    cond,
                    then_block,
                    else_block,
                    span,
                } => Stmt::Expr(Expr::If {
                    cond: Box::new(cond),
                    then_block,
                    else_block,
                    span,
                }),
                ComptimeStmt::Each {
                    name,
                    iter,
                    body,
                    span,
                } => Stmt::Each {
                    mutable: false,
                    parallel: false,
                    iter,
                    bindings: vec![EachBinding {
                        mutable: false,
                        component: false,
                        name,
                        ty: None,
                    }],
                    body,
                    span,
                    attrs: Vec::new(),
                },
            };
        }
        walk_stmt(self, stmt);
    }

    fn expr(&mut self, expr: &mut Expr) {
        self.here |= match expr {
            Expr::Call { callee, .. } => {
                matches!(callee.as_ref(), Expr::ComptimeRef { name, .. } if self.quoting.contains(name))
            }
            Expr::ComptimeField { .. }
            | Expr::ComptimeBlock { .. }
            | Expr::ComptimeIf { .. }
            | Expr::ComptimeEach { .. }
            | Expr::GoalType(_)
            | Expr::Splice { .. } => true,
            _ => false,
        };
        let ordinary = match expr {
            Expr::ComptimeRef { name, span } => Some(Expr::Ident(*name, *span)),
            Expr::ComptimeBlock { body, .. } => Some(Expr::Block(body.clone())),
            Expr::ComptimeIf {
                cond,
                then_block,
                else_block,
                span,
            } => Some(Expr::If {
                cond: cond.clone(),
                then_block: then_block.clone(),
                else_block: else_block.clone(),
                span: *span,
            }),
            Expr::Splice { code, .. } => Some((**code).clone()),
            // Nothing is known about code that is not there yet.
            Expr::Quote { span, .. } => Some(Expr::Ident(self.unknown, *span)),
            _ => None,
        };
        if let Some(ordinary) = ordinary {
            self.found = true;
            *expr = ordinary;
        }
        walk_expr(self, expr);
    }
}

/// Why a value does not fit where it goes: what was found, and whether that is the value itself.
type Misfit = (String, bool);

impl MetaEngine<'_> {
    /// The value of `expr` as the place that it goes to has it.
    pub(super) fn settled(&mut self, value: CtValue, expr: &Expr) -> Eval<CtValue> {
        let span = expr.span();
        let Some(note) = self.notes.as_ref().and_then(|notes| notes.at(span)) else {
            return Ok(value);
        };
        let value = match note.result {
            Some(test) => self.tested(value, test, span)?,
            None => value,
        };
        // An assignment is tested before anything is stored.
        if matches!(expr, Expr::Assign { .. }) {
            return Ok(value);
        }
        match (note.held, value) {
            (Some(test), value) => self.tested(value, test, span),
            (None, CtValue::Int(n)) if note.to_float => Ok(CtValue::Float(n as f64)),
            (None, value) => Ok(value),
        }
    }

    /// What `place += value` stores, if the checker has it tested.
    pub(super) fn settled_sum(&mut self, value: CtValue, assignment: Span) -> Eval<CtValue> {
        let note = self.notes.as_ref().and_then(|notes| notes.at(assignment));
        match note.and_then(|note| note.held) {
            Some(test) => self.tested(value, test, assignment),
            None => Ok(value),
        }
    }

    /// `value`, if it passes `test`.
    pub(super) fn tested(&mut self, value: CtValue, test: Test, span: Span) -> Eval<CtValue> {
        // Code has no value yet, and a type never has one.
        if value.is_for_compiler() || value.holds_file() {
            return Ok(value);
        }
        match test {
            Test::Held(held, absent) => {
                if absent && matches!(value, CtValue::Null | CtValue::Failed(_)) {
                    return Ok(value);
                }
                let wanted = match held {
                    Held::Int => "i64".to_owned(),
                    Held::Float => "f64".to_owned(),
                    Held::Num(num) => num.name().to_owned(),
                    Held::Bool => "bool".to_owned(),
                    Held::Str => "str".to_owned(),
                    Held::Named(name) => self.plain(name),
                };
                match self.as_held(value, held) {
                    Ok(value) => Ok(value),
                    Err((found, _)) => {
                        problem(span, format!("expected `{wanted}`, found `{found}`"))
                    }
                }
            }
            Test::Shape { shape, name } => {
                self.steps += value.weight() / 32;
                let shape = self.interner.resolve(shape).to_owned();
                match self.as_shape(value, &shape) {
                    Ok(value) => Ok(value),
                    Err((found, whole)) => {
                        let but = if whole { "found" } else { "but it holds" };
                        let name = self.plain(name);
                        problem(span, format!("expected `{name}`, {but} `{found}`"))
                    }
                }
            }
            Test::Refined {
                name,
                known,
                absent,
            } => {
                if absent && matches!(value, CtValue::Null | CtValue::Failed(_)) {
                    return Ok(value);
                }
                use crate::refine::{MUST, OPEN};
                let check = self.interner.intern(if known { MUST } else { OPEN });
                let values = vec![value];
                let Some(check) = self.pick(Some(name), check, &values, span)? else {
                    return problem(span, "internal error: a condition without its check");
                };
                match self.invoke(&check, values, span) {
                    Ok((value, _)) => Ok(value),
                    Err(Stop::Problem(_, message)) => problem(span, message),
                    Err(stop) => Err(stop),
                }
            }
        }
    }

    /// The kind of `value` as a failed test names it.
    fn misfit(&self, value: &CtValue) -> Misfit {
        let kind = match value.type_name() {
            Some(name) => self.plain(name),
            None => value.run_time_kind().into(),
        };
        (kind, true)
    }

    fn as_held(&self, value: CtValue, held: Held) -> Result<CtValue, Misfit> {
        let value = match (value, held) {
            (CtValue::Int(n), Held::Float) => CtValue::Float(n as f64),
            (CtValue::Int(n), Held::Num(Num::F32)) => CtValue::Float(f64::from(n as f32)),
            (CtValue::Float(x), Held::Num(Num::F32)) => CtValue::Float(f64::from(x as f32)),
            // A case without fields is its place in the type.
            (value @ CtValue::Variant { .. }, Held::Int | Held::Num(_)) => self.counted(&value),
            (value, _) => value,
        };
        let fits = match (&value, held) {
            (CtValue::Int(_), Held::Int)
            | (CtValue::Float(_), Held::Float)
            | (CtValue::Bool(_), Held::Bool)
            | (CtValue::Str(_), Held::Str) => true,
            (value, Held::Named(name)) => value.type_name() == Some(name),
            (CtValue::Float(_), Held::Num(num)) => num == Num::F32,
            (CtValue::Int(n), Held::Num(num)) if num.has(*n) => true,
            (CtValue::Int(n), Held::Num(_)) => return Err((n.to_string(), true)),
            _ => false,
        };
        match fits {
            true => Ok(value),
            false => Err(self.misfit(&value)),
        }
    }

    /// `value` as a list or map of the `shape` that `super_runtime::shapes` describes.
    fn as_shape(&self, value: CtValue, shape: &str) -> Result<CtValue, Misfit> {
        let inner = shape.get(1..).unwrap_or_default();
        let part = |value| {
            let part = self.as_shape(value, inner);
            part.map_err(|(found, _)| (found, false))
        };
        match (shape.as_bytes().first(), value) {
            (Some(b'*') | None, value) => Ok(value),
            (Some(b'?'), value @ (CtValue::Null | CtValue::Failed(_))) => Ok(value),
            (Some(b'?'), value) => self.as_shape(value, inner),
            (Some(b'i'), value) => self.as_held(value, Held::Int),
            (Some(b'f'), value) => self.as_held(value, Held::Float),
            (Some(b'b'), value) => self.as_held(value, Held::Bool),
            (Some(b's'), value) => self.as_held(value, Held::Str),
            (Some(b'='), value) => Ok(value),
            (Some(sign), value) if let Some(num) = Num::of_sign(char::from(*sign)) => {
                self.as_held(value, Held::Num(num))
            }
            (Some(b'n'), value) => match value.type_name() {
                Some(name) if self.interner.resolve(name) == inner => Ok(value),
                _ => Err(self.misfit(&value)),
            },
            (Some(b'['), value @ (CtValue::Array(_) | CtValue::Range(..)))
                if inner.starts_with('*') =>
            {
                Ok(value)
            }
            (Some(b'['), CtValue::Array(items)) => {
                let items = items.into_iter().map(part);
                Ok(CtValue::Array(items.collect::<Result<_, Misfit>>()?))
            }
            (Some(b'['), CtValue::Range(start, end)) => {
                match inner.trim_start_matches('?').chars().next() {
                    Some('i') => Ok(CtValue::Range(start, end)),
                    Some('f') => value::range(start, end)
                        .ok_or_else(|| ("range".to_owned(), true))
                        .and_then(|items| self.as_shape(CtValue::Array(items), shape)),
                    _ => Err(("range".into(), true)),
                }
            }
            (Some(b'{'), CtValue::Map(entries)) => {
                let entries = entries.into_iter();
                let entries = entries.map(|(name, value)| Ok((name, part(value)?)));
                Ok(CtValue::Map(entries.collect::<Result<_, Misfit>>()?))
            }
            (_, value) => Err(self.misfit(&value)),
        }
    }
}
