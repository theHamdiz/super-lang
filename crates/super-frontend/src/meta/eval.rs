//! Runs Super code while the program is compiled.
//!
//! This is an interpreter over the syntax tree with the meaning that the same code has at run
//! time: functions, methods, loops, patterns and changes to values all work. What only exists
//! at run time (parameters, `state`, tasks, the host) is an error that says so; nothing is
//! ever left out in silence.

use super::map::Entries;
use super::*;
use crate::sema::{LIST_STEPS, TypeKind};
use crate::walk::may_be_function;

/// Why evaluation left the normal order.
pub(super) enum Stop {
    Break,
    Continue,
    Return(CtValue),
    /// `fail "…"`, or `x or return` without a value.
    Fail(String),
    Problem(Span, String),
    /// A problem that has been reported before.
    Known,
}

pub(super) type Eval<T> = Result<T, Stop>;

/// What a file holds is not known yet, so nothing can be computed from it.
fn check_no_file<const N: usize>(values: [&CtValue; N], span: Span) -> Eval<()> {
    match values.iter().any(|value| value.holds_file()) {
        true => problem(
            span,
            "the file of `embed` is read when the program is built, after its constants are computed",
        ),
        false => Ok(()),
    }
}

/// The variables of a function that runs.
#[derive(Clone, Default)]
pub(super) struct Frame {
    vars: HashMap<SymId, CtValue>,
    it: Option<CtValue>,
    index: Option<CtValue>,
    err: Option<CtValue>,
    /// The names that blocks, loops and patterns have declared, each with what it hides.
    declared: Vec<(SymId, Option<CtValue>)>,
}

impl Frame {
    /// `name = value`: a new variable, unless there is one already.
    fn store(&mut self, name: SymId, value: CtValue) {
        if self.vars.insert(name, value).is_none() {
            self.declared.push((name, None));
        }
    }

    /// `name` is another variable from here on, whatever it was.
    fn hide(&mut self, name: SymId, value: CtValue) {
        let outer = self.vars.insert(name, value);
        self.declared.push((name, outer));
    }

    /// What was declared since then ends here.
    fn leave(&mut self, since: usize) {
        while self.declared.len() > since {
            let Some((name, outer)) = self.declared.pop() else {
                return;
            };
            match outer {
                Some(value) => self.vars.insert(name, value),
                None => self.vars.remove(&name),
            };
        }
    }

    pub(super) fn with(vars: HashMap<SymId, CtValue>) -> Self {
        Self {
            vars,
            ..Self::default()
        }
    }

    pub(super) fn get(&self, name: SymId) -> Option<&CtValue> {
        self.vars.get(&name)
    }
}

/// One step from a variable to a part of its value.
#[derive(Clone)]
enum Step {
    Field(SymId),
    At(CtValue),
}

#[derive(Clone, Copy, PartialEq)]
enum Root {
    Var(SymId),
    It,
    Index,
    Err,
}

/// Where a value is stored. Its indices are worked out already, so it can be read and written
/// without running them again.
#[derive(Clone)]
struct Place {
    root: Root,
    steps: Vec<Step>,
    span: Span,
    /// With its `@`, where it is the argument of a call.
    marked: Span,
}

fn is_whole(ty: &str) -> bool {
    matches!(
        ty,
        "i8" | "i16" | "i32" | "i64" | "i128" | "u8" | "u16" | "u32" | "u64" | "u128"
    )
}

/// The parts of `base.method(args)`.
/// The value, the names of the method and of the function to call without one, the arguments.
type MethodCall<'e> = (&'e Expr, (SymId, SymId), &'e [Expr], Span);

fn method_call(expr: &Expr) -> Option<MethodCall<'_>> {
    match expr {
        Expr::Pipeline {
            base,
            method,
            free,
            args,
            span,
        } => Some((base, (*method, free.unwrap_or(*method)), args, *span)),
        Expr::Call {
            callee,
            args,
            punning: false,
            span,
        } => match callee.as_ref() {
            Expr::Field { base, field, .. } => Some((base, (*field, *field), args, *span)),
            _ => None,
        },
        _ => None,
    }
}

/// What a loop goes through.
enum Source {
    Items(std::vec::IntoIter<CtValue>),
    /// A value whose type makes the elements, one by one.
    Next(CtValue),
}

/// The arguments of a call.
#[derive(Default)]
struct Arguments {
    values: Vec<CtValue>,
    /// The places of those that are written with `@`.
    places: Vec<Option<Place>>,
    /// Working one out may have changed the place of another.
    changing: bool,
    /// The values are not in their places any more: the call writes them again.
    moved: bool,
}

/// Can `expr` be worked out without any call or change?
fn is_quiet(expr: &Expr) -> bool {
    match expr {
        Expr::Int(..)
        | Expr::Float(..)
        | Expr::Bool(..)
        | Expr::String(..)
        | Expr::None(_)
        | Expr::Ident(..)
        | Expr::It(_)
        | Expr::IndexIdent(_)
        | Expr::Lambda { .. } => true,
        Expr::Text(parts, _) => parts.iter().all(is_quiet),
        Expr::Unary { expr, .. } | Expr::Field { base: expr, .. } => is_quiet(expr),
        Expr::Index { base, index, .. } => is_quiet(base) && is_quiet(index),
        Expr::Binary { left, right, .. } => is_quiet(left) && is_quiet(right),
        _ => false,
    }
}

/// More steps than any table needs, and little enough to notice a loop that never ends.
pub(super) const MOST_STEPS: u64 = 20_000_000;
const MOST_CALLS: usize = 1000;
/// So much of the stack may be used: code in deep brackets needs more for each call.
const DEEP: usize = STACK / 8 * 7;

pub(super) fn problem<T>(span: Span, message: impl Into<String>) -> Eval<T> {
    Err(Stop::Problem(span, message.into()))
}

/// A function that has the same result whenever and wherever it runs.
fn math(name: &str, args: &[CtValue]) -> Option<CtValue> {
    let arg = |at: usize| args.get(at).and_then(CtValue::number);
    let unary = |f: fn(f64) -> f64| Some(CtValue::Float(f(arg(0)?)));
    let binary = |f: fn(f64, f64) -> f64| Some(CtValue::Float(f(arg(0)?, arg(1)?)));
    match name {
        "sys_sqrt" => unary(f64::sqrt),
        "sys_cbrt" => unary(f64::cbrt),
        "sys_sin" => unary(f64::sin),
        "sys_cos" => unary(f64::cos),
        "sys_tan" => unary(f64::tan),
        "sys_asin" => unary(f64::asin),
        "sys_acos" => unary(f64::acos),
        "sys_atan" => unary(f64::atan),
        "sys_sinh" => unary(f64::sinh),
        "sys_cosh" => unary(f64::cosh),
        "sys_tanh" => unary(f64::tanh),
        "sys_floor" => unary(f64::floor),
        "sys_ceil" => unary(f64::ceil),
        "sys_trunc" => unary(f64::trunc),
        "sys_round" => unary(f64::round),
        "sys_exp" => unary(f64::exp),
        "sys_ln" => unary(f64::ln),
        "sys_log2" => unary(f64::log2),
        "sys_log10" => unary(f64::log10),
        "sys_abs" => unary(f64::abs),
        "sys_atan2" => binary(f64::atan2),
        "sys_pow" => binary(f64::powf),
        "sys_hypot" => binary(f64::hypot),
        "sys_fmod" => binary(f64::rem_euclid),
        "sys_to_float" => unary(|x| x),
        "sys_to_int" => match args.first()? {
            CtValue::Int(n) => Some(CtValue::Int(*n)),
            other => Some(CtValue::Int(other.number()? as i64)),
        },
        _ => None,
    }
}

impl MetaEngine<'_> {
    /// Evaluate `expr`, which stands outside any function that runs. A problem is reported and
    /// gives `none`.
    pub(super) fn run(&mut self, expr: &Expr) -> CtValue {
        self.run_with(expr.span(), |this| this.eval(expr))
    }

    pub(super) fn run_with(
        &mut self,
        span: Span,
        code: impl FnOnce(&mut Self) -> Eval<CtValue>,
    ) -> CtValue {
        self.frames.push(Frame::default());
        (self.steps, self.calls) = (0, 0);
        let result = code(self);
        self.frames.pop();
        let (span, message) = match result {
            Ok(value) | Err(Stop::Return(value)) => return value,
            Err(Stop::Fail(message)) => (span, format!("this failed: {message}")),
            Err(Stop::Break | Stop::Continue) => (span, "there is no loop around this".into()),
            Err(Stop::Problem(at, message)) => (at, message),
            Err(Stop::Known) => return CtValue::Null,
        };
        self.report(span, message);
        CtValue::Null
    }

    pub(super) fn report(&mut self, span: Span, message: impl Into<String>) {
        // `#LIMIT` without an import has no value either, and that is said already.
        if self
            .diagnostics
            .iter()
            .any(|d| d.span == span && d.code == Some(super_core::err::E0102))
        {
            return;
        }
        self.diagnostics.error_code(
            DiagnosticKind::Type,
            span,
            super_core::err::E0501,
            message.into(),
        );
    }

    pub(super) fn step(&mut self, span: Span) -> Eval<()> {
        self.steps += 1;
        if self.steps > MOST_STEPS {
            return problem(span, "this takes too long to work out while compiling");
        }
        Ok(())
    }

    /// A copy takes the longer the more there is in it.
    fn copied(&mut self, value: CtValue, span: Span) -> Eval<CtValue> {
        self.steps += value.weight() / 8;
        self.step(span)?;
        Ok(value)
    }

    fn frame(&mut self) -> &mut Frame {
        self.frames.last_mut().expect("code runs in a frame")
    }

    pub(super) fn plain(&self, name: SymId) -> String {
        super_core::names::plain(self.interner.resolve(name)).into_owned()
    }

    // ---------------------------------------------------------------- names

    pub(super) fn name(&mut self, name: SymId, span: Span) -> Eval<CtValue> {
        if self.broken.contains(&name) {
            return Err(Stop::Known);
        }
        let local = self.frames.last().and_then(|f| f.vars.get(&name));
        if let Some(value) = local.or_else(|| self.known(name)) {
            let value = value.clone();
            return self.copied(value, span);
        }
        if self.types.contains_key(&name) {
            return Ok(CtValue::TypeRef(name));
        }
        if self.functions.contains_key(&name) {
            return Ok(CtValue::Function(Box::new(Closure::Named(name))));
        }
        if let Some(problem) = self.unseen.get(&name) {
            let (message, help) = (problem.message.clone(), problem.help.clone());
            let kind = DiagnosticKind::Type;
            (self.diagnostics).error_code_help(kind, span, problem.code, message, help);
            return Err(Stop::Known);
        }
        let shown = self.plain(name);
        let Some(&at) = self.constants.get(&name) else {
            return problem(
                span,
                format!("the value of `{shown}` is only known when the program runs"),
            );
        };
        if self.pending.contains(&name) {
            return problem(span, format!("the value of `{shown}` depends on itself"));
        }
        let Item::Binding(binding) = &self.items[at] else {
            return problem(span, format!("`{shown}` has no value while compiling"));
        };
        let binding = binding.clone();
        self.pending.push(name);
        self.frames.push(Frame::default());
        let checked = std::mem::replace(&mut self.checked, false);
        let value = self.eval(&binding.value);
        self.checked = checked;
        self.frames.pop();
        self.pending.pop();
        let value = value.and_then(|value| self.fit(value, binding.ty.as_ref()));
        let value = match value {
            Ok(value) => value,
            Err(stop) => {
                self.broken.insert(name);
                return Err(stop);
            }
        };
        self.values.insert(name, value.clone());
        Ok(value)
    }

    /// Whole numbers turn into floats where a float is declared, and `.{…}` into a struct where
    /// one is.
    fn fit(&mut self, value: CtValue, ty: Option<&TypeExpr>) -> Eval<CtValue> {
        let mut ty = ty;
        while let Some(TypeExpr::Optional(inner, _) | TypeExpr::Error(inner, _)) = ty {
            ty = Some(inner);
        }
        if let Some(TypeExpr::Named(name, span)) = ty
            && let Some(of) = self.refinement(*name).cloned()
            && !matches!(value, CtValue::Null | CtValue::Failed(_) | CtValue::Code(_))
        {
            let value = self.fit(value, Some(&of.base))?;
            let mut frame = Frame::with(HashMap::new());
            frame.it = Some(value.clone());
            self.frames.push(frame);
            let holds = self.eval(&of.cond);
            self.frames.pop();
            if matches!(holds?, CtValue::Bool(false)) {
                let shown = self.show(&value, *span)?;
                let name = self.plain(*name);
                let condition = self.interner.resolve(of.written);
                let message = format!("{shown} is not a {name}: `{condition}` is false");
                return problem(*span, message);
            }
            return Ok(value);
        }
        Ok(match (value, ty) {
            (CtValue::Map(entries), Some(TypeExpr::Named(name, _))) => {
                let of = self.types.get(name).map(|&at| &self.items[at]);
                let Some(Item::Struct(def)) = of else {
                    return Ok(CtValue::Map(entries));
                };
                let declared = def.fields.iter().map(|f| f.name);
                let named = |key: &str| {
                    let mut declared = declared.clone();
                    declared.find(|f| self.interner.resolve(*f) == key)
                };
                let given: Option<Vec<SymId>> = entries.iter().map(|(key, _)| named(key)).collect();
                let Some(given) = given else {
                    return Ok(CtValue::Map(entries));
                };
                let values = entries.into_iter().map(|(_, value)| value);
                self.complete(*name, given.into_iter().zip(values).collect())?
            }
            (CtValue::Array(items), Some(TypeExpr::List(inner, _))) => {
                let items = items.into_iter();
                let items: Eval<_> = items.map(|item| self.fit(item, Some(inner))).collect();
                CtValue::Array(items?)
            }
            (CtValue::Int(n), Some(TypeExpr::Named(name, _)))
                if matches!(self.interner.resolve(*name), "f64" | "f32") =>
            {
                CtValue::Float(n as f64)
            }
            // A case without fields where a whole number is expected is its place in the type.
            (value @ CtValue::Variant { .. }, Some(TypeExpr::Named(name, _)))
                if is_whole(self.interner.resolve(*name)) =>
            {
                self.counted(&value)
            }
            (value, _) => value,
        })
    }

    // ---------------------------------------------------------------- places

    /// The place that `expr` names, if it names one.
    fn locate(&mut self, expr: &Expr) -> Eval<Option<Place>> {
        let span = expr.span();
        let found = self.steps_to(expr)?;
        Ok(found.map(|(root, steps)| Place {
            root,
            steps,
            span,
            marked: span,
        }))
    }

    /// The variable `name`. In a loop `it` is about its element and `index` about its position, and
    /// `err` after `or` is the failure.
    fn root(&mut self, name: SymId) -> Root {
        let frame = self.frames.last().expect("code runs in a frame");
        match self.interner.resolve(name) {
            "it" if frame.it.is_some() => Root::It,
            "index" if frame.index.is_some() => Root::Index,
            "err" if frame.err.is_some() => Root::Err,
            _ => Root::Var(name),
        }
    }

    fn steps_to(&mut self, place: &Expr) -> Eval<Option<(Root, Vec<Step>)>> {
        Ok(match place {
            Expr::Ident(name, _) => Some((self.root(*name), Vec::new())),
            Expr::It(_) | Expr::IndexIdent(_) | Expr::ErrIdent(_) => {
                let name = self.interner.intern(match place {
                    Expr::It(_) => "it",
                    Expr::IndexIdent(_) => "index",
                    _ => "err",
                });
                Some((self.root(name), Vec::new()))
            }
            Expr::Unary {
                op: UnOp::MutRef,
                expr,
                ..
            } => self.steps_to(expr)?,
            Expr::Field { base, field, .. } => {
                let mut found = self.steps_to(base)?;
                if let Some((_, steps)) = &mut found {
                    steps.push(Step::Field(*field));
                }
                found
            }
            Expr::ComptimeField { base, field, .. } => {
                let mut found = self.steps_to(base)?;
                let field = self.field_name(field)?;
                if let Some((_, steps)) = &mut found {
                    steps.push(Step::Field(field));
                }
                found
            }
            Expr::Index { base, index, .. } => {
                let mut found = self.steps_to(base)?;
                let index = self.eval(index)?;
                if let Some((_, steps)) = &mut found {
                    steps.push(Step::At(index));
                }
                found
            }
            _ => None,
        })
    }

    /// What `expr` stands for, without a copy of all that it is a part of. `None` if it is not
    /// simply a part of a variable; then it has to be worked out the general way.
    fn glimpse<R>(&mut self, expr: &Expr, look: impl FnOnce(&CtValue) -> R) -> Eval<Option<R>> {
        let parts = matches!(expr, Expr::Field { .. } | Expr::Index { .. });
        if !is_quiet(expr) || !(parts || matches!(expr, Expr::Ident(..) | Expr::It(_))) {
            return Ok(None);
        }
        let Some(place) = self.locate(expr)? else {
            return Ok(None);
        };
        let Some(frame) = self.frames.last() else {
            return Ok(None);
        };
        let found = match &place.root {
            Root::Var(name) => frame.vars.get(name).or_else(|| self.known(*name)),
            Root::It => frame.it.as_ref(),
            Root::Index => frame.index.as_ref(),
            Root::Err => frame.err.as_ref(),
        };
        let Some(mut at) = found else {
            return Ok(None);
        };
        for step in &place.steps {
            let next = match (step, at) {
                (Step::Field(field), CtValue::Struct { name, fields }) => {
                    self.check_visible(*name, *field, place.span)?;
                    fields.iter().find(|(has, _)| has == field)
                }
                (Step::At(CtValue::Int(index)), CtValue::Array(items)) => {
                    let found = usize::try_from(*index).ok().and_then(|at| items.get(at));
                    let Some(found) = found else { return Ok(None) };
                    at = found;
                    continue;
                }
                _ => None,
            };
            let Some((_, next)) = next else {
                return Ok(None);
            };
            at = next;
        }
        Ok(Some(look(at)))
    }

    /// The value at `place`, to be changed.
    fn at(&mut self, place: &Place) -> Eval<&mut CtValue> {
        let Place {
            root, steps, span, ..
        } = place;
        let span = *span;
        let fields: Vec<Option<String>> = steps
            .iter()
            .map(|step| match step {
                Step::Field(name) => Some(self.interner.resolve(*name).to_owned()),
                Step::At(_) => None,
            })
            .collect();
        let shown = match root {
            Root::Var(name) => self.plain(*name),
            Root::It => "it".into(),
            Root::Index => "index".into(),
            Root::Err => "err".into(),
        };
        let frame = self.frames.last_mut().expect("code runs in a frame");
        let found = match root {
            Root::Var(name) => frame.vars.get_mut(name),
            Root::It => frame.it.as_mut(),
            Root::Index => frame.index.as_mut(),
            Root::Err => frame.err.as_mut(),
        };
        let Some(mut at) = found else {
            return problem(span, format!("`{shown}` cannot be changed while compiling"));
        };
        for (step, field) in steps.iter().zip(fields) {
            let kind = at.kind();
            if let (CtValue::Map(_), Step::At(key)) = (&*at, step)
                && !matches!(key, CtValue::Str(_))
            {
                let key = key.run_time_kind();
                return problem(span, format!("the keys of a map are text, not {key}"));
            }
            let next = match step {
                Step::Field(name) => at.field_mut(*name, field.as_deref().unwrap_or_default()),
                Step::At(index) => at.at_mut(index),
            };
            at = match next {
                Some(next) => next,
                None => return problem(span, format!("this part of {kind} does not exist")),
            };
        }
        Ok(at)
    }

    /// A copy of what is at `place`.
    fn read(&mut self, place: &Place) -> Eval<CtValue> {
        let value = self.at(place)?.clone();
        self.copied(value, place.span)
    }

    /// Store `value`, which comes from the code at `from`.
    fn store(&mut self, place: &Place, value: CtValue, from: Span) -> Eval<()> {
        let value = match self.knows(from) {
            true => value,
            false => self.for_place(place, value)?,
        };
        if let (Root::Var(name), []) = (&place.root, place.steps.as_slice()) {
            self.frame().store(*name, value);
        } else {
            *self.at(place)? = value;
        }
        Ok(())
    }

    /// `value` as the type of `place` has it: `x = 1` stores `1.0` where `x` is an `f64`.
    fn for_place(&mut self, place: &Place, value: CtValue) -> Eval<CtValue> {
        if !matches!(value, CtValue::Int(_) | CtValue::Map(_) | CtValue::Array(_)) {
            return Ok(value);
        }
        if let [outer @ .., Step::Field(field)] = place.steps.as_slice() {
            let mut at = self.at(&Place {
                root: place.root,
                steps: outer.to_vec(),
                span: place.span,
                marked: place.span,
            })?;
            if let CtValue::Struct { name, .. } = &mut at
                && let owner = *name
                && let Some(Item::Struct(def)) = self.types.get(&owner).map(|at| &self.items[*at])
            {
                let ty = def.fields.iter().find(|f| f.name == *field);
                let ty = ty.map(|f| f.ty.clone());
                return self.fit(value, ty.as_ref());
            }
            return Ok(value);
        }
        let known = match &place.root {
            Root::Var(name) if place.steps.is_empty() => self.frame().vars.contains_key(name),
            _ => true,
        };
        if !known {
            return Ok(value);
        }
        let old = match self.at(place)? {
            CtValue::Float(_) => return Ok(value.number().map_or(value, CtValue::Float)),
            CtValue::Struct { name, .. } => *name,
            _ => return Ok(value),
        };
        self.fit(value, Some(&TypeExpr::Named(old, place.span)))
    }

    /// Has the checker seen the code at `span`? Then what it says is done to each value there.
    fn knows(&self, span: Span) -> bool {
        self.notes.as_ref().is_some_and(|notes| notes.knows(span))
    }

    /// The struct that `.{…}` at `span` makes.
    fn struct_at(&self, span: Span) -> Option<SymId> {
        match self.notes.as_ref()?.kind(span)? {
            TypeKind::Struct { name, .. } => self.types.contains_key(name).then_some(*name),
            _ => None,
        }
    }

    fn assign(&mut self, target: &Expr, value: CtValue, from: Span) -> Eval<()> {
        match self.locate(target)? {
            Some(place) => self.store(&place, value, from),
            None => problem(target.span(), "this cannot be assigned to while compiling"),
        }
    }

    /// `target = value` and `target += value`. The place is worked out first, then what it holds
    /// is read, then `value`. Gives what the place is a part of, or the value of a variable.
    fn assignment(
        &mut self,
        op: AssignOp,
        [target, value]: [&Expr; 2],
        span: Span,
        wanted: bool,
    ) -> Eval<CtValue> {
        let Some(mut place) = self.locate(target)? else {
            return problem(target.span(), "this cannot be assigned to while compiling");
        };
        let op = op.combines();
        let mut done = false;
        let new = match op {
            None => self.eval(value)?,
            // Text grows where it is: a copy each time would take too long.
            Some(BinOp::Add) if is_quiet(value) => {
                let more = self.eval(value)?;
                check_no_file([&more], span)?;
                match (self.at(&place)?, more) {
                    (CtValue::Str(text), CtValue::Str(more)) => {
                        text.push_str(&more);
                        self.steps += more.len() as u64 / 64;
                        done = true;
                        CtValue::Null
                    }
                    (_, more) => {
                        let old = self.read(&place)?;
                        self.compute(BinOp::Add, old, more, span)?
                    }
                }
            }
            Some(op) => {
                let old = self.read(&place)?;
                let value = self.eval(value)?;
                self.compute(op, old, value, span)?
            }
        };
        if !done {
            let new = match op {
                None => new,
                Some(_) => self.settled_sum(new, span)?,
            };
            self.store(&place, new, value.span())?;
        }
        if !wanted {
            return Ok(CtValue::Null);
        }
        place.steps.pop();
        self.read(&place)
    }

    // ---------------------------------------------------------------- statements

    pub(super) fn eval_block(&mut self, block: &Block) -> Eval<CtValue> {
        let since = self.frame().declared.len();
        let value = self.eval_open(block);
        self.frame().leave(since);
        value
    }

    /// Run a block whose value nobody asks for.
    fn run_block(&mut self, block: &Block) -> Eval<()> {
        let since = self.frame().declared.len();
        let result = block.stmts.iter().try_for_each(|stmt| self.effect(stmt));
        self.frame().leave(since);
        result
    }

    /// Run a statement for what it does. What an assignment gives would be a copy.
    fn effect(&mut self, stmt: &Stmt) -> Eval<()> {
        match stmt {
            Stmt::Expr(Expr::Assign {
                op,
                target,
                value,
                span,
            }) => {
                self.step(*span)?;
                self.assignment(*op, [target, value], *span, false)?;
            }
            Stmt::Expr(Expr::If {
                cond,
                then_block,
                else_block,
                ..
            }) => {
                if self.condition(cond)? {
                    self.run_block(then_block)?;
                } else if let Some(block) = else_block {
                    self.run_block(block)?;
                }
            }
            _ => _ = self.exec(stmt)?,
        }
        Ok(())
    }

    /// The statements of `#if` and `#{ … }` stand where they are written: what they declare stays.
    pub(super) fn eval_open(&mut self, block: &Block) -> Eval<CtValue> {
        let Some((last, before)) = block.stmts.split_last() else {
            return Ok(CtValue::Null);
        };
        for stmt in before {
            self.effect(stmt)?;
        }
        self.exec(last)
    }

    /// Run a loop body once. `false` means the loop is over.
    fn pass(&mut self, body: &Block) -> Eval<bool> {
        self.step(body.span)?;
        match self.run_block(body) {
            Ok(()) | Err(Stop::Continue) => Ok(true),
            Err(Stop::Break) => Ok(false),
            Err(stop) => Err(stop),
        }
    }

    fn exec(&mut self, stmt: &Stmt) -> Eval<CtValue> {
        match stmt {
            Stmt::Expr(e) => return self.eval(e),
            Stmt::Binding(b) => {
                let value = self.eval_as(&b.value, b.ty.as_ref())?;
                let value = self.fit(value, b.ty.as_ref())?;
                let place = Place {
                    root: self.root(b.name),
                    steps: Vec::new(),
                    span: b.span,
                    marked: b.span,
                };
                match (&place.root, &b.ty) {
                    (Root::Var(name), Some(_)) => self.frame().store(*name, value),
                    _ => self.store(&place, value, b.value.span())?,
                }
            }
            Stmt::Destructure {
                fields,
                value,
                span,
            } => {
                let value = self.eval(value)?;
                for (field, local) in fields {
                    let part = self.field(&value, *field, *span)?;
                    self.frame().store(*local, part);
                }
            }
            Stmt::MultiAssign {
                targets, values, ..
            } => {
                let found = self.eval_all(values)?;
                for ((target, value), from) in targets.iter().zip(found).zip(values) {
                    self.assign(target, value, from.span())?;
                }
            }
            Stmt::Return(value, _) => {
                let value = match value {
                    Some(e) => self.eval(e)?,
                    None => CtValue::Null,
                };
                return Err(Stop::Return(value));
            }
            Stmt::Fail(message, span) => {
                let message = self.eval(message)?;
                return Err(Stop::Fail(self.message(&message, *span)?));
            }
            Stmt::Panic(message, span) => return self.panic(message.as_ref(), *span),
            Stmt::Claim { .. } => {}
            Stmt::Break(_) => return Err(Stop::Break),
            Stmt::Continue(_) => return Err(Stop::Continue),
            Stmt::Ensure {
                cond, else_block, ..
            } => {
                if !self.condition(cond)? {
                    self.eval_block(else_block)?;
                }
            }
            Stmt::Guarded { stmt, cond, .. } => {
                if self.condition(cond)? {
                    self.exec(stmt)?;
                }
            }
            Stmt::While { cond, body, .. } => while self.condition(cond)? && self.pass(body)? {},
            Stmt::Loop { body, .. } => while self.pass(body)? {},
            Stmt::Each {
                mutable,
                iter,
                bindings,
                body,
                span,
                ..
            } => self.each(*mutable, iter, bindings, body, *span)?,
            Stmt::When {
                subjects,
                arms,
                span,
            } => return self.when(subjects, arms, *span),
            Stmt::Scope { span, .. } => {
                return problem(*span, "tasks only run when the program does");
            }
            Stmt::Comptime(comptime) => match comptime {
                ComptimeStmt::Block(body, _) => {
                    self.eval_open(body)?;
                }
                ComptimeStmt::If {
                    cond,
                    then_block,
                    else_block,
                    ..
                } => {
                    if self.condition(cond)? {
                        return self.eval_open(then_block);
                    } else if let Some(block) = else_block {
                        return self.eval_open(block);
                    }
                }
                ComptimeStmt::Each {
                    name, iter, body, ..
                } => {
                    for item in self.elements(iter)? {
                        let since = self.frame().declared.len();
                        self.frame().hide(*name, item);
                        let next = self.pass(body);
                        self.frame().leave(since);
                        if !next? {
                            break;
                        }
                    }
                }
            },
        }
        Ok(CtValue::Null)
    }

    fn panic<T>(&mut self, message: Option<&Expr>, span: Span) -> Eval<T> {
        let message = match message {
            Some(message) => {
                let message = self.eval(message)?;
                self.message(&message, span)?
            }
            None => "panic".into(),
        };
        problem(span, message)
    }

    fn condition(&mut self, cond: &Expr) -> Eval<bool> {
        match self.eval(cond)? {
            CtValue::Bool(b) => Ok(b),
            other => problem(
                cond.span(),
                format!("a condition is `true` or `false`, not {}", other.kind()),
            ),
        }
    }

    pub(super) fn elements(&mut self, iter: &Expr) -> Eval<Vec<CtValue>> {
        let value = self.eval(iter)?;
        self.elements_of(value, iter.span())
    }

    /// `value` with its elements written out, if it is a range.
    pub(super) fn listed(&mut self, value: &CtValue, span: Span) -> Eval<CtValue> {
        let CtValue::Range(start, end) = *value else {
            return Ok(value.clone());
        };
        match value::range(start, end) {
            Some(items) => self.copied(CtValue::Array(items), span),
            None => problem(span, "this range is too long to go through while compiling"),
        }
    }

    fn elements_of(&mut self, value: CtValue, span: Span) -> Eval<Vec<CtValue>> {
        Ok(match self.listed(&value, span)? {
            CtValue::Array(items) => items,
            CtValue::Str(text) => text.chars().map(|c| CtValue::Str(c.into())).collect(),
            CtValue::Map(entries) => {
                let mut keys: Vec<String> = entries.into_iter().map(|(k, _)| k).collect();
                keys.sort();
                keys.into_iter().map(CtValue::Str).collect()
            }
            other => match self.own_elements(&other, span)? {
                Some(items) => items,
                None => return problem(span, format!("cannot loop over {}", other.kind())),
            },
        })
    }

    fn int(&mut self, expr: &Expr) -> Eval<i64> {
        match self.eval(expr)? {
            CtValue::Int(n) => Ok(n),
            other => problem(
                expr.span(),
                format!("expected a whole number, found {}", other.kind()),
            ),
        }
    }

    fn each(
        &mut self,
        mutable: bool,
        iter: &Expr,
        bindings: &[EachBinding],
        body: &Block,
        span: Span,
    ) -> Eval<()> {
        let (changes, source) = match iter {
            Expr::Unary {
                op: UnOp::MutRef,
                expr,
                ..
            } => (true, expr.as_ref()),
            other => (mutable, other),
        };
        if bindings.len() > 1 || bindings.iter().any(|b| b.component) {
            return problem(span, "entities only exist when the program runs");
        }
        let named = bindings.first().map(|b| b.name);
        let place = match changes {
            true => self.locate(source)?,
            false => None,
        };
        let value = match &place {
            Some(place) => self.read(place)?,
            None => self.eval(source)?,
        };
        let mut from = match self.makes_elements(&value) {
            true => Source::Next(value),
            false => {
                if place.is_some() && !matches!(value, CtValue::Array(_) | CtValue::Range(..)) {
                    let message =
                        format!("the parts of {} cannot be changed in place", value.kind());
                    return problem(source.span(), message);
                }
                Source::Items(self.elements_of(value, source.span())?.into_iter())
            }
        };
        let mut held = {
            let frame = self.frame();
            (frame.it.take(), frame.index.take())
        };
        let mut result = Ok(());
        for at in 0.. {
            let item = match &mut from {
                Source::Items(items) => Ok(items.next()),
                Source::Next(source) => self.next_element(source, span),
            };
            // A name of its own is there beside `it`.
            let item = item.and_then(|item| match (item, named) {
                (Some(item), Some(_)) => {
                    let it = item.clone();
                    Ok(Some((self.copied(item, span)?, Some(it))))
                }
                (item, _) => Ok(item.map(|item| (item, None))),
            });
            let (item, it) = match item {
                Ok(Some(item)) => item,
                Ok(None) => break,
                Err(stop) => {
                    result = Err(stop);
                    break;
                }
            };
            let frame = self.frame();
            let since = frame.declared.len();
            frame.index = Some(CtValue::Int(at));
            match named {
                Some(name) => {
                    frame.hide(name, item);
                    frame.it = it;
                }
                None => frame.it = Some(item),
            }
            let next = self.pass(body);
            let frame = self.frame();
            let now = match named {
                Some(name) if place.is_some() => frame.vars.get(&name).cloned(),
                None => frame.it.take(),
                _ => None,
            };
            frame.leave(since);
            if let (Some(place), Some(now)) = (&place, now) {
                // The place may be a part of the `it` around this loop.
                let frame = self.frame();
                let own = std::mem::replace(&mut frame.it, held.0.take());
                let list = self.at(place)?;
                if let Some(element) = list.at_mut(&CtValue::Int(at)) {
                    *element = now;
                }
                let frame = self.frame();
                held.0 = std::mem::replace(&mut frame.it, own);
            }
            match next {
                Ok(true) => {}
                Ok(false) => break,
                Err(stop) => {
                    result = Err(stop);
                    break;
                }
            }
        }
        let frame = self.frame();
        (frame.it, frame.index) = held;
        result
    }

    fn when(&mut self, subjects: &[Expr], arms: &[WhenArm], span: Span) -> Eval<CtValue> {
        if subjects.is_empty() {
            return problem(span, "channels only exist when the program runs");
        }
        let subjects = self.eval_all(subjects)?;
        // Of several values none is `it`.
        let held = match subjects.as_slice() {
            [subject] => Some(self.frame().it.replace(subject.clone())),
            _ => None,
        };
        let mut result = Ok(CtValue::Null);
        for arm in arms {
            // The names of an arm hold in it only.
            let since = self.frame().declared.len();
            let fits = match (&arm.pattern, subjects.as_slice()) {
                (WhenPattern::Tuple { elems, .. }, subjects) if subjects.len() > 1 => {
                    let mut all = true;
                    for (elem, subject) in elems.iter().zip(subjects) {
                        all = all && self.matches(elem, subject)?;
                    }
                    all
                }
                (pattern, [subject, ..]) => self.matches(pattern, subject)?,
                _ => false,
            };
            if fits {
                result = self.eval(&arm.body);
            }
            self.frame().leave(since);
            if fits {
                break;
            }
        }
        if let Some(held) = held {
            self.frame().it = held;
        }
        result
    }

    /// Is the pattern `expr` a value to compare with, and not a condition?
    fn is_value(&self, expr: &Expr) -> bool {
        match expr {
            Expr::NamedVariant { .. }
            | Expr::Ident(..)
            | Expr::ComptimeRef { .. }
            | Expr::StructLit { .. }
            | Expr::Int(..)
            | Expr::Float(..)
            | Expr::String(..)
            | Expr::Text(..)
            | Expr::Bool(..)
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
            _ => {
                let kind = self
                    .notes
                    .as_ref()
                    .and_then(|notes| notes.kind(expr.span()));
                kind.is_some_and(|kind| !matches!(kind, TypeKind::Bool | TypeKind::Infer))
            }
        }
    }

    fn matches(&mut self, pattern: &WhenPattern, subject: &CtValue) -> Eval<bool> {
        Ok(match pattern {
            WhenPattern::Else => true,
            WhenPattern::Expr(Expr::Ident(name, _)) if self.interner.resolve(*name) == "_" => true,
            // The variant alone, whatever it holds.
            WhenPattern::Expr(Expr::NamedVariant { variant, args, .. })
                if args.is_empty() && matches!(subject, CtValue::Variant { .. }) =>
            {
                matches!(subject, CtValue::Variant { variant: has, .. } if has == variant)
            }
            WhenPattern::Expr(e)
                if let Some(types) =
                    (self.notes.as_ref()).and_then(|n| n.type_pattern(e.span())) =>
            {
                subject
                    .type_name()
                    .is_some_and(|name| types.contains(&name))
            }
            WhenPattern::Expr(e) => match self.eval(e)? {
                CtValue::Bool(holds) if !self.is_value(e) => holds,
                value => self.equal(subject, &value, false, e.span())?,
            },
            WhenPattern::VariantBind {
                variant, fields, ..
            } => {
                let CtValue::Variant {
                    variant: has,
                    fields: values,
                    ..
                } = subject
                else {
                    return Ok(false);
                };
                if has != variant {
                    return Ok(false);
                }
                for (field, local) in fields {
                    let value = values.iter().find(|(name, _)| name == field);
                    let value = value.map_or(CtValue::Null, |(_, value)| value.clone());
                    self.frame().hide(*local, value);
                }
                true
            }
            WhenPattern::Tuple { span, .. } | WhenPattern::After(Expr::It(span)) => {
                return problem(*span, "this pattern needs several values");
            }
            WhenPattern::After(e) => {
                return problem(e.span(), "time only passes when the program runs");
            }
        })
    }

    // ---------------------------------------------------------------- expressions

    /// Where a function of one value is wanted, an expression with `it` is one: `run(it > 3)`.
    fn eval_as(&mut self, expr: &Expr, ty: Option<&TypeExpr>) -> Eval<CtValue> {
        let goal = std::mem::replace(&mut self.goal, ty.cloned());
        let value = self.eval_wanted(expr, ty);
        self.goal = goal;
        value
    }

    fn eval_wanted(&mut self, expr: &Expr, ty: Option<&TypeExpr>) -> Eval<CtValue> {
        let wanted = match ty {
            Some(TypeExpr::Apply { name, args, .. }) => {
                args.len() == 2 && self.interner.resolve(*name) == "Fn"
            }
            _ => false,
        };
        // `run(it.handler)` in a loop passes a function that the element holds.
        let holds_function = matches!(
            expr,
            Expr::It(_)
                | Expr::Field { .. }
                | Expr::Index { .. }
                | Expr::Call { .. }
                | Expr::Pipeline { .. }
        );
        if wanted && !(holds_function && self.frame().it.is_some()) {
            return self.eval_step(expr);
        }
        self.eval(expr)
    }

    /// `it > 3` as the function `|it| => it > 3`, and other functions as they are.
    fn eval_step(&mut self, expr: &Expr) -> Eval<CtValue> {
        let binds = |_: &Expr, method| {
            let name = self.interner.resolve(method);
            crate::sema::is_pipeline_builtin(name) || LIST_STEPS.contains(&name)
        };
        if matches!(expr, Expr::Lambda { .. }) || !crate::walk::names_element(expr, &binds) {
            return self.eval(expr);
        }
        let [it, any] = ["it", "_"].map(|name| self.interner.intern(name));
        self.eval(&crate::walk::step_function(expr.clone(), it, any))
    }

    /// The variables here that the function `lambda` uses.
    fn captured(&mut self, lambda: &Expr) -> HashMap<SymId, CtValue> {
        struct Used {
            names: HashSet<SymId>,
            /// `it`, `index` and `err`.
            special: [SymId; 3],
        }
        impl Rewrite for Used {
            fn expr(&mut self, expr: &mut Expr) {
                self.names.extend(match expr {
                    Expr::Ident(name, _) | Expr::ComptimeRef { name, .. } => Some(*name),
                    Expr::It(_) => Some(self.special[0]),
                    Expr::IndexIdent(_) => Some(self.special[1]),
                    Expr::ErrIdent(_) => Some(self.special[2]),
                    // `f(x)` and `x.f()` may mean a variable `f`.
                    Expr::Pipeline { method, .. } => Some(*method),
                    _ => None,
                });
                walk_expr(self, expr);
            }
        }
        let special = ["it", "index", "err"].map(|name| self.interner.intern(name));
        let mut used = Used {
            names: HashSet::new(),
            special,
        };
        used.expr(&mut lambda.clone());
        let frame = self.frame();
        let own = [&frame.it, &frame.index, &frame.err];
        let own = special.into_iter().zip(own);
        let own = own.filter_map(|(name, value)| Some((name, value.clone()?)));
        let names = used.names.iter();
        let mut vars: HashMap<SymId, CtValue> = names
            .filter_map(|name| Some((*name, frame.vars.get(name)?.clone())))
            .collect();
        vars.extend(own.filter(|(name, _)| used.names.contains(name)));
        vars
    }

    /// The arguments of a call of one of `functions`, after `given` others.
    fn arguments(
        &mut self,
        functions: &[(Option<SymId>, SymId)],
        given: usize,
        args: &[Expr],
        receiver: Option<&Place>,
    ) -> Eval<Arguments> {
        let mut out = Arguments::default();
        let quiet = args.iter().all(is_quiet);
        let marks = |arg: &&Expr| {
            matches!(
                arg,
                Expr::Unary {
                    op: UnOp::MutRef,
                    ..
                }
            )
        };
        // Two arguments in the same variable are copies: moving one would take from the other.
        let moves = quiet && receiver.is_none() && args.iter().filter(marks).count() == 1;
        for (at, arg) in args.iter().enumerate() {
            let mut wanted = None;
            for (owner, name) in functions {
                let found = match owner {
                    None => self.functions.get(name),
                    Some(owner) => self.methods.get(&(*owner, *name)),
                };
                let found = found
                    .into_iter()
                    .flatten()
                    .filter_map(|at| at.of(&self.items));
                wanted = wanted.or_else(|| {
                    let mut found = found.filter(|f| f.params.len() == given + args.len());
                    found.next().map(|f| f.params[given + at].ty.clone())
                });
            }
            // `f(@x)`: which `x` that is gets worked out once.
            let mut place = match arg {
                Expr::Unary {
                    op: UnOp::MutRef,
                    expr,
                    ..
                } => self.locate(expr)?,
                _ => None,
            };
            if let Some(place) = &mut place {
                place.marked = arg.span();
            }
            out.values.push(match &place {
                Some(_) if moves => CtValue::Null,
                Some(place) => {
                    let value = self.read(place)?;
                    self.settled(value, arg)?
                }
                None => self.eval_as(arg, wanted.as_ref())?,
            });
            out.places.push(place);
        }
        out.changing = !quiet;
        if moves {
            for ((place, value), arg) in out.places.iter().zip(&mut out.values).zip(args) {
                if let Some(place) = place {
                    let moved = std::mem::replace(self.at(place)?, CtValue::Null);
                    *value = self.settled(moved, arg)?;
                    out.moved = true;
                }
            }
        }
        Ok(out)
    }

    /// `index` where there is no loop, and `err` where nothing failed, are names like any other.
    fn other_name(&mut self, name: &str, span: Span) -> Eval<CtValue> {
        let id = self.interner.intern(name);
        if self.frame().vars.contains_key(&id) {
            return self.name(id, span);
        }
        problem(
            span,
            format!("`{name}` is only known when the program runs"),
        )
    }

    pub(super) fn eval_all(&mut self, exprs: &[Expr]) -> Eval<Vec<CtValue>> {
        exprs.iter().map(|e| self.eval(e)).collect()
    }

    pub(super) fn eval(&mut self, expr: &Expr) -> Eval<CtValue> {
        self.step(expr.span())?;
        if self.stack.saturating_sub(stack_at()) > DEEP {
            return problem(expr.span(), "this goes too deep to run while compiling");
        }
        let value = self.eval_plain(expr)?;
        self.settled(value, expr)
    }

    /// The value of `expr` itself, whatever the place that it goes to makes of it.
    fn eval_plain(&mut self, expr: &Expr) -> Eval<CtValue> {
        Ok(match expr {
            Expr::Int(n, _) => CtValue::Int(*n),
            Expr::Float(f, _) => CtValue::Float(*f),
            Expr::Bool(b, _) => CtValue::Bool(*b),
            Expr::String(s, _) => CtValue::Str(crate::text::value(*s, self.interner)),
            Expr::None(_) => CtValue::Null,
            Expr::Text(parts, _) => {
                let mut out = String::new();
                for part in parts {
                    let value = self.eval(part)?;
                    check_no_file([&value], part.span())?;
                    out.push_str(&self.show(&value, part.span())?);
                }
                self.copied(CtValue::Str(out), expr.span())?
            }
            Expr::Ident(name, span) => self.name(*name, *span)?,
            Expr::ComptimeRef { name, span } => self.name(*name, *span)?,
            Expr::It(span) => {
                // Also a parameter, in the functions of a type with a condition.
                let name = self.interner.intern("it");
                let frame = self.frame();
                match frame.it.as_ref().or_else(|| frame.vars.get(&name)) {
                    Some(it) => {
                        let it = it.clone();
                        self.copied(it, *span)?
                    }
                    None => return problem(*span, "`it` is only known when the program runs"),
                }
            }
            Expr::IndexIdent(span) => match self.frame().index.clone() {
                Some(index) => index,
                None => self.other_name("index", *span)?,
            },
            Expr::ErrIdent(span) => match self.frame().err.clone() {
                Some(err) => err,
                None => self.other_name("err", *span)?,
            },
            Expr::Quote { body, span } => {
                // Its variables get names of their own, before code from elsewhere comes into it:
                // neither can meet those of the other.
                self.copies = self.copies.wrapping_add(1);
                let mut code = (**body).clone();
                Freshen {
                    interner: self.interner,
                    copy: self.copies,
                    names: HashMap::new(),
                }
                .expr(&mut code);
                let mut code = self.quote(code)?;
                let size = Size::of(&mut code);
                self.steps = self.steps.saturating_add(size * 16);
                self.step(*span)?;
                CtValue::Code(Box::new(Quoted { code, size }))
            }
            Expr::Splice { code, span } => {
                let code = self.eval(code)?;
                self.put(code, *span)?
            }
            // The file is read when the program is built.
            Expr::Embed { .. } => CtValue::Code(Box::new(Quoted {
                code: expr.clone(),
                size: 1,
            })),
            Expr::Duration { value, unit, span } => match self.eval(value)?.number() {
                Some(n) => CtValue::Duration(unit.nanoseconds(n)),
                None => return problem(*span, "a duration is a number with a unit"),
            },
            Expr::GoalType(span) => match self.goal.clone() {
                Some(ty) => CtValue::Str(self.type_text(&ty)),
                None => return problem(*span, "nothing here says which type is expected"),
            },
            Expr::Array(items, _) => {
                let mut items = self.eval_all(items)?;
                // `[1, 2.5]` is a list of floats.
                if items.iter().any(|item| matches!(item, CtValue::Float(_)))
                    && items.iter().all(|item| item.number().is_some())
                {
                    for item in &mut items {
                        *item = CtValue::Float(item.number().unwrap_or(0.0));
                    }
                }
                CtValue::Array(items)
            }
            Expr::ArrayRepeat { value, len, span } => {
                let value = self.eval(value)?;
                let len = self.int(len)?;
                if !(0..=MOST_STEPS as i64).contains(&len) {
                    return problem(*span, format!("an array cannot have {len} elements here"));
                }
                self.steps = (self.steps).saturating_add(value.weight() / 4 * len as u64);
                self.step(*span)?;
                CtValue::Array(vec![value; len as usize])
            }
            Expr::Range { start, end, .. } => CtValue::Range(self.int(start)?, self.int(end)?),
            Expr::Map(entries, _) => {
                let mut out = Entries::default();
                for entry in entries {
                    let key = match &entry.key {
                        MapKey::Ident(name) | MapKey::String(name) => {
                            self.interner.resolve(*name).to_owned()
                        }
                        MapKey::Expr(e) => {
                            let key = self.eval(e)?;
                            self.show(&key, e.span())?
                        }
                    };
                    let value = self.eval(&entry.value)?;
                    out.insert(&key, value);
                }
                CtValue::Map(out)
            }
            Expr::InferredStruct { fields, span } if let Some(name) = self.struct_at(*span) => {
                self.build(name, fields)?
            }
            Expr::Record(fields, _) | Expr::InferredStruct { fields, .. } => {
                let fields = self.fields(fields, None)?;
                CtValue::Map(
                    fields
                        .into_iter()
                        .map(|(name, value)| (self.interner.resolve(name).to_owned(), value))
                        .collect(),
                )
            }
            Expr::StructLit {
                name: Some(name),
                fields,
                ..
            } => self.build(*name, fields)?,
            Expr::StructLit {
                name: None, span, ..
            } => {
                return problem(*span, "this struct has no name");
            }
            Expr::NamedVariant {
                sum,
                variant,
                args,
                span,
            } => {
                let args = self.eval_all(args)?;
                self.variant(*sum, *variant, args, *span)?
            }
            Expr::Binary {
                op, left, right, ..
            } => self.binary(*op, left, right, expr.span())?,
            // `@xs.push(1)`: the mark is about the value that the method belongs to.
            Expr::Unary {
                op: UnOp::MutRef,
                expr,
                ..
            } if let Some((base, method, args, span)) = method_call(expr) => {
                self.step(span)?;
                self.method(base, method, args, true, span)?
            }
            Expr::Unary { op, expr, span } => {
                let value = self.eval(expr)?;
                match (op, value) {
                    (UnOp::MutRef | UnOp::Look, value) => value,
                    (UnOp::Neg, CtValue::Int(n)) => CtValue::Int(n.wrapping_neg()),
                    (UnOp::Neg, CtValue::Float(f)) => CtValue::Float(-f),
                    (UnOp::Neg, CtValue::Duration(ns)) => CtValue::Duration(ns.wrapping_neg()),
                    (UnOp::Not, CtValue::Bool(b)) => CtValue::Bool(!b),
                    (UnOp::BitNot, CtValue::Int(n)) => CtValue::Int(!n),
                    (op, other) => {
                        let own = match op {
                            UnOp::Neg => self.negate(&other, *span)?,
                            UnOp::Not => self.invert(&other, *span)?,
                            _ => None,
                        };
                        if let Some(value) = own {
                            return Ok(value);
                        }
                        return problem(
                            *span,
                            format!("this needs a number, not {}", other.kind()),
                        );
                    }
                }
            }
            Expr::Assign {
                op, target, value, ..
            } => self.assignment(*op, [target, value], expr.span(), true)?,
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
                if self.condition(cond)? {
                    self.eval_block(then_block)?
                } else if let Some(block) = else_block {
                    self.eval_block(block)?
                } else {
                    CtValue::Null
                }
            }
            Expr::Ternary {
                cond,
                then_expr,
                else_expr,
                ..
            } => {
                if self.condition(cond)? {
                    self.eval(then_expr)?
                } else {
                    self.eval(else_expr)?
                }
            }
            Expr::Block(body) | Expr::ComptimeBlock { body, .. } => self.eval_block(body)?,
            Expr::ComptimeEach {
                name, iter, body, ..
            } => {
                let mut out = Vec::new();
                for item in self.elements(iter)? {
                    self.step(body.span)?;
                    let since = self.frame().declared.len();
                    self.frame().hide(*name, item);
                    let value = self.eval_block(body);
                    self.frame().leave(since);
                    match value {
                        Ok(value) => out.push(value),
                        Err(Stop::Continue) => {}
                        Err(Stop::Break) => break,
                        Err(stop) => return Err(stop),
                    }
                }
                CtValue::Array(out)
            }
            Expr::Or { left, right, .. } => match self.eval(left)? {
                CtValue::Null | CtValue::Failed(_) => self.eval(right)?,
                value => value,
            },
            Expr::OrErr { left, body, .. } => match self.eval(left)? {
                value @ (CtValue::Null | CtValue::Failed(_)) => {
                    let message = match value {
                        CtValue::Failed(message) => message,
                        _ => String::new(),
                    };
                    let held = self.frame().err.replace(CtValue::Str(message));
                    let value = self.eval_block(body);
                    self.frame().err = held;
                    value?
                }
                value => value,
            },
            Expr::Field { .. } | Expr::Index { .. }
                if let Some(value) = self.glimpse(expr, CtValue::clone)? =>
            {
                self.copied(value, expr.span())?
            }
            Expr::Field { base, field, span } if self.is_module(base) => {
                self.name(*field, *span)?
            }
            Expr::Field { base, field, span } => {
                let base = self.eval(base)?;
                if let CtValue::Struct { name, .. } = &base {
                    self.check_visible(*name, *field, *span)?;
                }
                self.field(&base, *field, *span)?
            }
            Expr::ComptimeField { base, field, span } => {
                let base = self.eval(base)?;
                let field = self.field_name(field)?;
                self.field(&base, field, *span)?
            }
            Expr::Index { base, index, span } => {
                let base = self.eval(base)?;
                let index = self.eval(index)?;
                self.index(base, index, *span)?
            }
            Expr::Slice {
                base,
                start,
                end,
                span,
            } => {
                let base = self.eval(base)?;
                let base = self.listed(&base, *span)?;
                let (start, end) = (self.int(start)?, self.int(end)?);
                let cut = |len: usize| {
                    let end = end.clamp(0, len as i64) as usize;
                    (start.clamp(0, end as i64) as usize, end)
                };
                match base {
                    CtValue::Array(items) => {
                        let (start, end) = cut(items.len());
                        CtValue::Array(items[start..end].to_vec())
                    }
                    CtValue::Str(text) => {
                        let (start, end) = cut(text.chars().count());
                        CtValue::Str(text.chars().skip(start).take(end - start).collect())
                    }
                    other => {
                        return problem(*span, format!("{} has no parts to take", other.kind()));
                    }
                }
            }
            Expr::Lambda { params, body, .. } => {
                let function = CtValue::Function(Box::new(Closure::Lambda {
                    params: params.clone(),
                    body: (**body).clone(),
                    vars: self.captured(expr),
                    code: Box::new(expr.clone()),
                }));
                self.copied(function, expr.span())?
            }
            Expr::Call {
                callee, args, span, ..
            } => self.call(callee, args, false, *span)?,
            Expr::Pipeline {
                base,
                method,
                free,
                args,
                span,
            } => {
                let names = (*method, free.unwrap_or(*method));
                self.method(base, names, args, false, *span)?
            }
            Expr::Panic { message, span } => return self.panic(message.as_deref(), *span),
            Expr::Await(_, span)
            | Expr::Spawn { span, .. }
            | Expr::Chan { span, .. }
            | Expr::Shared { span, .. } => {
                return problem(*span, "tasks and channels only exist when the program runs");
            }
            Expr::Applied { span, .. } => {
                return problem(*span, "this names a type, not a value");
            }
            Expr::MacroCall(call) => {
                let name = self.plain(call.name);
                return problem(call.span, format!("`#{name}` cannot be used here"));
            }
        })
    }

    /// The name that `(expr)` in `value.(expr)` gives.
    pub(super) fn field_name(&mut self, field: &Expr) -> Eval<SymId> {
        match self.eval(field)? {
            CtValue::Str(name) => Ok(self.interner.intern(&name)),
            other => problem(
                field.span(),
                format!("a field is named by text, not by {}", other.kind()),
            ),
        }
    }

    /// The values of `fields`, which are those of the type `of` if there is one.
    fn fields(&mut self, fields: &[RecordField], of: Option<SymId>) -> Eval<Vec<(SymId, CtValue)>> {
        let mut out = Vec::with_capacity(fields.len());
        for field in fields {
            let name = match (&field.name, &field.value) {
                (Some(name), _) | (None, Expr::Ident(name, _)) => *name,
                _ => return problem(field.span, "this field has no name"),
            };
            let declared = of
                .and_then(|of| self.types.get(&of))
                .map(|&at| &self.items[at]);
            let ty = match declared {
                Some(Item::Struct(def)) => def.fields.iter().find(|f| f.name == name),
                _ => None,
            };
            let ty = ty.map(|field| field.ty.clone());
            out.push((name, self.eval_as(&field.value, ty.as_ref())?));
        }
        Ok(out)
    }

    /// Is what is private in `file` out of reach at `at`? The checker asks this too, but not
    /// about code that is gone once it has run.
    fn is_hidden(&self, file: u32, at: Span) -> bool {
        let here = at.file_index();
        !self.checked && !self.in_test && here != file && here != Span::GENERATED_FILE
    }

    /// Whether code at `at` may call some method `name` of the type.
    fn is_reachable(&self, of: SymId, name: SymId, at: Span) -> bool {
        let here = at.file_index();
        let all = self.methods.get(&(of, name)).into_iter().flatten();
        all.filter_map(|at| at.of(&self.items)).any(|f| {
            let known = here == f.span.file_index() || here == Span::GENERATED_FILE;
            !f.private || self.in_test || known
        })
    }

    fn check_reachable(&self, method: &Function, of: SymId, at: Span) -> Eval<()> {
        if method.private && self.is_hidden(method.span.file_index(), at) {
            let (label, of) = (self.interner.resolve(method.name), self.plain(of));
            return problem(
                at,
                format!("method '{label}' on '{of}' is file-private (marked with '-')"),
            );
        }
        Ok(())
    }

    fn check_visible(&self, of: SymId, field: SymId, at: Span) -> Eval<()> {
        let declared = self.types.get(&of).map(|at| &self.items[*at]);
        if let Some(Item::Struct(s)) = declared
            && s.fields.iter().any(|f| f.name == field && f.private)
            && self.is_hidden(s.span.file_index(), at)
        {
            let (label, of) = (self.interner.resolve(field), self.plain(of));
            return problem(
                at,
                format!("field '{label}' on '{of}' is file-private (marked with '-')"),
            );
        }
        Ok(())
    }

    fn build(&mut self, name: SymId, given: &[RecordField]) -> Eval<CtValue> {
        for field in given {
            if let Some(field_name) = field.name {
                self.check_visible(name, field_name, field.span)?;
            }
        }
        let given = self.fields(given, Some(name))?;
        self.complete(name, given)
    }

    /// The struct `name` with these fields, and with its defaults for the others.
    fn complete(&mut self, name: SymId, mut given: Vec<(SymId, CtValue)>) -> Eval<CtValue> {
        let Some(&at) = self.types.get(&name) else {
            return Ok(CtValue::Struct {
                name,
                fields: given,
            });
        };
        let Item::Struct(def) = &self.items[at] else {
            return Ok(CtValue::Struct {
                name,
                fields: given,
            });
        };
        let (declared, def_span) = (def.fields.clone(), def.span);
        let mut fields = Vec::with_capacity(declared.len());
        for field in declared {
            let value = match given.iter().position(|(name, _)| *name == field.name) {
                Some(at) => given.swap_remove(at).1,
                None => match &field.default {
                    // It knows nothing of the variables here.
                    Some(default) => {
                        self.frames.push(Frame::default());
                        let value = self.eval(default);
                        self.frames.pop();
                        value?
                    }
                    None => CtValue::Null,
                },
            };
            fields.push((field.name, self.fit(value, Some(&field.ty))?));
        }
        self.dropped(CtValue::Struct { name, fields }, def_span)
    }

    /// The end of a value of a type with a `drop` of its own does something, and only the running
    /// program knows when that is.
    fn dropped(&self, value: CtValue, span: Span) -> Eval<CtValue> {
        match self.calls > 0 && self.owner_of(&value, "drop").is_some() {
            true => {
                let name = value.type_name().map(|name| self.plain(name));
                let name = name.unwrap_or_default();
                let message = format!("a `{name}` has a `drop`, which only runs in the program");
                problem(span, message)
            }
            false => Ok(value),
        }
    }

    fn variant(
        &mut self,
        sum: SymId,
        variant: SymId,
        args: Vec<CtValue>,
        span: Span,
    ) -> Eval<CtValue> {
        let def = self.types.get(&sum).map(|&at| &self.items[at]);
        if let Some(Item::Sum(def)) = def {
            let Some(case) = def.variants.iter().find(|v| v.name == variant) else {
                if self.methods.contains_key(&(sum, variant)) {
                    return self.associated(sum, variant, args, span);
                }
                let shown = self.plain(variant);
                return problem(span, format!("there is no variant `{shown}`"));
            };
            let types = case.fields.clone();
            let mut fields = Vec::with_capacity(types.len());
            for ((name, ty), value) in types.iter().zip(args) {
                fields.push((*name, self.fit(value, Some(ty))?));
            }
            let value = CtValue::Variant {
                sum,
                variant,
                fields,
            };
            return self.dropped(value, span);
        }
        // `User.fields`, `User.new()`: the parser cannot tell these apart.
        if args.is_empty()
            && let Some(value) = self.reflect(sum, variant)
        {
            return Ok(value);
        }
        self.associated(sum, variant, args, span)
    }

    /// `Type.function(args)`.
    fn associated(
        &mut self,
        owner: SymId,
        name: SymId,
        args: Vec<CtValue>,
        span: Span,
    ) -> Eval<CtValue> {
        if let Some(function) = self.pick(Some(owner), name, &args, span)? {
            self.check_reachable(&function, owner, span)?;
            return Ok(self.invoke(&function, args, span)?.0);
        }
        if self.interner.resolve(owner) == "host" {
            return self.host(name, &args, span);
        }
        let shown = format!("{}.{}", self.plain(owner), self.plain(name));
        problem(
            span,
            format!("`{shown}` is only known when the program runs"),
        )
    }

    fn host(&mut self, id: SymId, args: &[CtValue], span: Span) -> Eval<CtValue> {
        let name = self.interner.resolve(id).to_owned();
        if args.iter().any(|arg| matches!(arg, CtValue::Range(..))) {
            let listed: Eval<Vec<CtValue>> =
                args.iter().map(|arg| self.listed(arg, span)).collect();
            return self.host(id, &listed?, span);
        }
        if let Some(value) = math(&name, args).or_else(|| text::call(&name, args)) {
            return self.copied(value, span);
        }
        Ok(match (name.as_str(), args) {
            ("sys_arr_push", [CtValue::Array(items), value]) => {
                let mut items = items.clone();
                items.push(value.clone().like(items.last()));
                CtValue::Array(items)
            }
            ("sys_arr_new", [CtValue::Int(len), value])
                if (0..=MOST_STEPS as i64).contains(len) =>
            {
                let weight = (value.weight() / 4).saturating_mul(*len as u64);
                self.steps = self.steps.saturating_add(weight);
                self.step(span)?;
                CtValue::Array(vec![value.clone(); *len as usize])
            }
            ("sys_arr_set", [CtValue::Array(items), CtValue::Int(at), value]) => {
                let mut items = items.clone();
                let len = items.len();
                match usize::try_from(*at).ok().and_then(|at| items.get_mut(at)) {
                    Some(place) => *place = value.clone(),
                    None => {
                        let message = format!("index {at} is out of bounds for length {len}");
                        return problem(span, message);
                    }
                }
                CtValue::Array(items)
            }
            ("sys_arr_pop", [CtValue::Array(items)]) => {
                CtValue::Array(items[..items.len().saturating_sub(1)].to_vec())
            }
            ("sys_arr_truncate", [CtValue::Array(items), CtValue::Int(n)]) => {
                CtValue::Array(items[..(*n).clamp(0, items.len() as i64) as usize].to_vec())
            }
            ("sys_map_has", [value, CtValue::Str(key)]) => CtValue::Bool(match value {
                CtValue::Map(fields) => fields.get(key).is_some(),
                CtValue::Struct { fields, .. } => fields
                    .iter()
                    .any(|(name, _)| self.interner.resolve(*name) == key),
                _ => false,
            }),
            ("sys_map_remove", [CtValue::Map(fields), CtValue::Str(key)]) => {
                let mut fields = fields.clone();
                fields.remove(key);
                CtValue::Map(fields)
            }
            ("sys_arr_len", [value]) => CtValue::Int(match value {
                CtValue::Array(items) => items.len() as i64,
                CtValue::Map(fields) => fields.len() as i64,
                CtValue::Struct { fields, .. } => fields.len() as i64,
                _ => 0,
            }),
            ("sys_str_find", [text, needle]) => {
                let args = [text.clone(), needle.clone(), CtValue::Int(0)];
                return self.host(id, &args, span);
            }
            ("__is_err", [value]) => CtValue::Bool(matches!(value, CtValue::Failed(_))),
            ("__err_text", [value]) => CtValue::Str(match value {
                CtValue::Failed(text) | CtValue::Str(text) => text.clone(),
                _ => String::new(),
            }),
            ("__kind", [value]) => CtValue::Str(value.run_time_kind().into()),
            _ => {
                return problem(
                    span,
                    format!("`host.{name}` works on the running machine, not while compiling"),
                );
            }
        })
    }

    /// What `Type.size` and its like stand for.
    pub(super) fn reflect(&mut self, ty: SymId, what: SymId) -> Option<CtValue> {
        let what = self.interner.resolve(what).to_owned();
        let item = &self.items[*self.types.get(&ty)?];
        let text = |name: SymId| {
            CtValue::Str(super_core::names::plain(self.interner.resolve(name)).into_owned())
        };
        Some(match (what.as_str(), item) {
            ("fields", Item::Struct(s)) => {
                CtValue::Array(s.fields.iter().map(|f| text(f.name)).collect())
            }
            ("field_types", Item::Struct(s)) => {
                let types: Vec<TypeExpr> = s.fields.iter().map(|f| f.ty.clone()).collect();
                let types = types.iter().map(|ty| CtValue::Str(self.type_text(ty)));
                CtValue::Array(types.collect())
            }
            ("variants", Item::Sum(s)) => {
                CtValue::Array(s.variants.iter().map(|v| text(v.name)).collect())
            }
            ("name", _) => text(ty),
            ("size", _) => {
                let layout = self.layouts.of_name(ty, self.interner)?;
                CtValue::Int(i64::from(layout.size))
            }
            ("align", _) => {
                let layout = self.layouts.of_name(ty, self.interner)?;
                CtValue::Int(i64::from(layout.align))
            }
            _ => return None,
        })
    }

    fn field(&mut self, base: &CtValue, field: SymId, span: Span) -> Eval<CtValue> {
        let name = self.interner.resolve(field).to_owned();
        let found = match base {
            CtValue::TypeRef(ty) => match self.reflect(*ty, field) {
                Some(value) => Some(value),
                None => return self.variant(*ty, field, Vec::new(), span),
            },
            CtValue::Struct { fields, .. } | CtValue::Variant { fields, .. } => fields
                .iter()
                .find(|(has, _)| *has == field)
                .map(|(_, value)| value.clone()),
            CtValue::Map(entries) => entries.get(&name).cloned(),
            _ => None,
        };
        match (found, base) {
            (Some(value), _) => Ok(value),
            (None, CtValue::Array(items)) if name == "len" => Ok(CtValue::Int(items.len() as i64)),
            (None, CtValue::Range(start, end)) if name == "len" => {
                Ok(CtValue::Int(end.saturating_sub(*start).max(0)))
            }
            (None, CtValue::Str(text)) if name == "len" => Ok(CtValue::Int(text.len() as i64)),
            (None, CtValue::Map(entries)) if name == "len" => {
                Ok(CtValue::Int(entries.len() as i64))
            }
            (None, CtValue::Map(_)) => Ok(CtValue::Null),
            _ => problem(span, format!("{} has no field `{name}`", base.kind())),
        }
    }

    fn index(&mut self, base: CtValue, index: CtValue, span: Span) -> Eval<CtValue> {
        if let Some(value) = self.own_index(&base, &index, span)? {
            return Ok(value);
        }
        let index = match index {
            CtValue::Variant { .. } if !matches!(base, CtValue::Map(_)) => self.counted(&index),
            index => index,
        };
        match (base, index) {
            (CtValue::Array(mut items), CtValue::Int(at)) => {
                let len = items.len();
                match usize::try_from(at).ok().filter(|at| *at < len) {
                    Some(at) => Ok(items.swap_remove(at)),
                    None => problem(
                        span,
                        format!("index {at} is out of bounds for length {len}"),
                    ),
                }
            }
            (CtValue::Range(start, end), CtValue::Int(at)) => {
                let len = end.saturating_sub(start).max(0);
                match (0..len).contains(&at) {
                    true => Ok(CtValue::Int(start + at)),
                    false => problem(
                        span,
                        format!("index {at} is out of bounds for length {len}"),
                    ),
                }
            }
            (CtValue::Str(text), CtValue::Int(at)) => {
                let found = usize::try_from(at).ok().and_then(|at| text.chars().nth(at));
                Ok(CtValue::Str(found.map_or(String::new(), String::from)))
            }
            (CtValue::Struct { fields, .. }, CtValue::Str(key)) => {
                let named = |(name, _): &(SymId, CtValue)| self.interner.resolve(*name) == key;
                let found = fields.into_iter().find(named);
                Ok(found.map_or(CtValue::Null, |(_, value)| value))
            }
            (CtValue::Map(entries), CtValue::Str(key)) => {
                Ok(entries.get(&key).cloned().unwrap_or(CtValue::Null))
            }
            (CtValue::Map(_), _) => Ok(CtValue::Null),
            (base, index) => problem(
                span,
                format!("{} cannot be indexed with {}", base.kind(), index.kind()),
            ),
        }
    }

    // ---------------------------------------------------------------- operators

    fn binary(&mut self, op: BinOp, left: &Expr, right: &Expr, span: Span) -> Eval<CtValue> {
        if matches!(op, BinOp::And | BinOp::Or) {
            let left = self.condition(left)?;
            return Ok(CtValue::Bool(if left == (op == BinOp::Or) {
                left
            } else {
                self.condition(right)?
            }));
        }
        let left = self.eval(left)?;
        let right = self.eval(right)?;
        self.compute(op, left, right, span)
    }

    /// A `bool`, or a variant without fields, as the number that it is in an order and in sums.
    pub(super) fn counted(&self, value: &CtValue) -> CtValue {
        match value {
            CtValue::Bool(b) => CtValue::Int(i64::from(*b)),
            other => self.tagged(other, &CtValue::Int(0)),
        }
    }

    /// `value` as it compares with `other`: next to a whole number, a variant without fields is
    /// its place in the declaration.
    pub(super) fn tagged(&self, value: &CtValue, other: &CtValue) -> CtValue {
        if let (
            CtValue::Variant {
                sum,
                variant,
                fields,
            },
            CtValue::Int(_),
        ) = (value, other)
            && fields.is_empty()
            && let Some(Item::Sum(s)) = self.types.get(sum).map(|&at| &self.items[at])
            && let Some(at) = s.variants.iter().position(|v| v.name == *variant)
        {
            return CtValue::Int(at as i64);
        }
        value.clone()
    }

    fn compute(&mut self, op: BinOp, left: CtValue, right: CtValue, span: Span) -> Eval<CtValue> {
        use CtValue::{Array, Bool, Duration, Float, Int, Str};
        check_no_file([&left, &right], span)?;
        if let Some(value) = self.operate(op, &left, &right, span)? {
            return Ok(value);
        }
        let is_range = |value: &CtValue| matches!(value, CtValue::Range(..));
        let is_text = |value: &CtValue| matches!(value, Str(_));
        if op == BinOp::Add
            && (is_range(&left) || is_range(&right))
            && !is_text(&left)
            && !is_text(&right)
        {
            let (left, right) = (self.listed(&left, span)?, self.listed(&right, span)?);
            return self.compute(op, left, right, span);
        }
        let value = match (op, &left, &right) {
            (BinOp::Eq | BinOp::Ne, a, b) => {
                let same = self.equal(a, b, false, span)?;
                Some(Bool(same == (op == BinOp::Eq)))
            }
            (BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge, a, b) => {
                self.compare(a, b, span)?.map(|order| {
                    Bool(order.is_some_and(|order| match op {
                        BinOp::Lt => order < 0,
                        BinOp::Le => order <= 0,
                        BinOp::Gt => order > 0,
                        _ => order >= 0,
                    }))
                })
            }
            (BinOp::Add, Str(a), Str(b)) => Some(Str(format!("{a}{b}"))),
            // A text takes any value.
            (BinOp::Add, Str(a), b) => Some(Str(format!("{a}{}", self.show(b, span)?))),
            (BinOp::Add, a, Str(b)) => Some(Str(format!("{}{b}", self.show(a, span)?))),
            (BinOp::Add, Array(a), Array(b)) => {
                let float = a.iter().chain(b).find(|x| matches!(x, Float(_)));
                let numbers = a.iter().chain(b).all(|x| x.number().is_some());
                let like = float.filter(|_| numbers);
                let all = a.iter().chain(b).map(|x| x.clone().like(like));
                Some(Array(all.collect()))
            }
            (BinOp::Add, Duration(a), Duration(b)) => Some(Duration(a.wrapping_add(*b))),
            (BinOp::Sub, Duration(a), Duration(b)) => Some(Duration(a.wrapping_sub(*b))),
            (BinOp::Mul, Duration(a), Int(b)) | (BinOp::Mul, Int(a), Duration(b)) => {
                Some(Duration(a.wrapping_mul(*b)))
            }
            (BinOp::Div, Duration(a), Int(b)) if *b != 0 => Some(Duration(a.wrapping_div(*b))),
            (BinOp::Div, Duration(a), Duration(b)) if *b != 0 => Some(Int(a.wrapping_div(*b))),
            (BinOp::Rem, Duration(a), Duration(b)) if *b != 0 => Some(Duration(a.wrapping_rem(*b))),
            (BinOp::Div | BinOp::Rem, Int(a) | Duration(a), Int(0) | Duration(0)) => {
                let what = if op == BinOp::Div {
                    "division"
                } else {
                    "remainder"
                };
                return problem(span, format!("{what} of {a} by zero"));
            }
            (_, Int(a), Int(b)) => Some(Int(match op {
                BinOp::Add => a.wrapping_add(*b),
                BinOp::Sub => a.wrapping_sub(*b),
                BinOp::Mul => a.wrapping_mul(*b),
                BinOp::Div => a.wrapping_div(*b),
                BinOp::Rem => a.wrapping_rem(*b),
                BinOp::BitAnd => a & b,
                BinOp::BitOr => a | b,
                BinOp::BitXor => a ^ b,
                BinOp::Shl => a.wrapping_shl(*b as u32 & 63),
                BinOp::Shr => a.wrapping_shr(*b as u32 & 63),
                _ => ((*a as u64).wrapping_shr(*b as u32 & 63)) as i64,
            })),
            (BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem, a, b) => {
                match (a.number(), b.number()) {
                    (Some(a), Some(b)) => Some(Float(match op {
                        BinOp::Add => a + b,
                        BinOp::Sub => a - b,
                        BinOp::Mul => a * b,
                        BinOp::Div => a / b,
                        _ => a % b,
                    })),
                    _ => {
                        let numbers = (self.counted(a), self.counted(b));
                        if numbers.0.number().is_some() && numbers.1.number().is_some() {
                            return self.compute(op, numbers.0, numbers.1, span);
                        }
                        None
                    }
                }
            }
            _ => None,
        };
        match value {
            Some(value) => self.copied(value, span),
            None => problem(
                span,
                format!(
                    "cannot compute this with {} and {}",
                    left.kind(),
                    right.kind()
                ),
            ),
        }
    }

    // ---------------------------------------------------------------- calls

    /// The function `name` (of type `owner`) that takes `args`.
    pub(super) fn pick(
        &mut self,
        owner: Option<SymId>,
        name: SymId,
        args: &[CtValue],
        span: Span,
    ) -> Eval<Option<Function>> {
        match self.choose(owner, name, args, span) {
            Some(None) => {
                let shown = self.plain(name);
                problem(span, format!("no `{shown}` takes these arguments"))
            }
            found => Ok(found.flatten()),
        }
    }

    /// `None` if there is no function of that name, `Some(None)` if none of them takes `args`.
    fn choose(
        &mut self,
        owner: Option<SymId>,
        name: SymId,
        args: &[CtValue],
        span: Span,
    ) -> Option<Option<Function>> {
        let found: Vec<&Function> = match owner {
            None => self.functions.get(&name).map_or(&[][..], Vec::as_slice),
            Some(owner) => self
                .methods
                .get(&(owner, name))
                .map_or(&[][..], Vec::as_slice),
        }
        .iter()
        .filter_map(|at| at.of(&self.items))
        .collect();
        if found.is_empty() {
            return None;
        }
        // The checker goes by the types that are written, which say more than the values.
        if let Some(notes) = &self.notes
            && let Some(meant) = found.iter().find(|f| notes.means(span, f))
            && meant.params.len() == args.len()
        {
            return Some(Some((*meant).clone()));
        }
        let swapped = |f: &&Function| {
            let [a, b] = f.params.as_slice() else {
                return false;
            };
            let [x, y] = args else { return false };
            f.is_symmetric() && self.accepts(&b.ty, x) && self.accepts(&a.ty, y)
        };
        let mirrored = found.iter().copied().find(swapped).cloned();
        let takes = |f: &&Function| {
            f.params.len() == args.len()
                && f.params.iter().zip(args).all(|(param, arg)| {
                    // What `T` stands for shows when the program is checked.
                    let of_own =
                        |g: &TypeParam| matches!(&param.ty, TypeExpr::Named(n, _) if *n == g.name);
                    f.generics.iter().any(of_own) || self.accepts(&param.ty, arg)
                })
        };
        let fitting: Vec<&Function> = found.into_iter().filter(takes).collect();
        match fitting.as_slice() {
            [one] => Some(Some((*one).clone())),
            [] => Some(mirrored.and_then(|f| synthesize_symmetric(&f))),
            [first, rest @ ..] => {
                let mut best = (self.closeness(first, args), *first);
                for f in rest {
                    let close = self.closeness(f, args);
                    if close > best.0 {
                        best = (close, *f);
                    }
                }
                Some(Some(best.1.clone()))
            }
        }
    }

    /// How well `f` fits `args`: a parameter that names the type of its argument counts more than
    /// one that converts it or names a trait, and that more than one that takes anything.
    fn closeness(&self, f: &Function, args: &[CtValue]) -> usize {
        let of = |(param, arg): (&Param, &CtValue)| match (&param.ty, arg) {
            (TypeExpr::Named(ty, _), arg) if arg.type_name() == Some(*ty) => 2,
            (TypeExpr::Named(ty, _), arg) => match (self.interner.resolve(*ty), arg) {
                ("_", _) => 0,
                (ty, CtValue::Int(_)) if is_whole(ty) => 2,
                ("f64" | "f32", CtValue::Float(_))
                | ("str", CtValue::Str(_))
                | ("bool", CtValue::Bool(_))
                | ("duration", CtValue::Duration(_)) => 2,
                _ => 1,
            },
            _ => 1,
        };
        f.params.iter().zip(args).map(of).sum()
    }

    /// The condition of the type `name`, if it has one.
    fn refinement(&self, name: SymId) -> Option<&Refinement> {
        match self.types.get(&name).map(|&at| &self.items[at])? {
            Item::Struct(s) => s.refinement.as_deref(),
            _ => None,
        }
    }

    fn accepts(&self, ty: &TypeExpr, value: &CtValue) -> bool {
        match ty {
            TypeExpr::Optional(inner, _) | TypeExpr::Error(inner, _) => {
                matches!(value, CtValue::Null | CtValue::Failed(_)) || self.accepts(inner, value)
            }
            TypeExpr::Named(name, _) if self.refinement(*name).is_some() => self
                .refinement(*name)
                .is_some_and(|of| self.accepts(&of.base, value)),
            TypeExpr::Named(name, _) => match (self.interner.resolve(*name), value) {
                ("_", _) => true,
                (name, value) if is_whole(name) => match value {
                    CtValue::Variant { fields, .. } => fields.is_empty(),
                    value => matches!(value, CtValue::Int(_) | CtValue::Code(_)),
                },
                ("f32" | "f64", value) => value.number().is_some(),
                ("bool", value) => matches!(value, CtValue::Bool(_)),
                ("duration", value) => matches!(value, CtValue::Duration(_)),
                ("str", value) => matches!(value, CtValue::Str(_)),
                (_, CtValue::Struct { name: has, .. } | CtValue::Variant { sum: has, .. }) => {
                    // A trait is no type: whether the type has it shows when the program is checked.
                    has == name || !self.types.contains_key(name)
                }
                (_, CtValue::Map(_) | CtValue::Code(_)) => true,
                _ => !self.types.contains_key(name),
            },
            _ => true,
        }
    }

    /// Run `f`; also gives what its parameters hold afterwards.
    pub(super) fn invoke(
        &mut self,
        f: &Function,
        args: Vec<CtValue>,
        span: Span,
    ) -> Eval<(CtValue, Vec<CtValue>)> {
        if self.items_out.contains(&f.span) {
            // Its body is being expanded, so it is not here to run.
            let shown = self.plain(f.name);
            return problem(
                span,
                format!("`{shown}` cannot run while it is being compiled"),
            );
        }
        if self.unsure.is_none() && !makes_code(f) {
            let notes = self.notes.as_ref();
            self.unsure = notes.filter(|n| n.may_be_wrong(f)).map(|_| f.span);
        }
        let ready = match self.ready.is_empty() {
            true => None,
            false => self.ready.get(&rounds::ready_key(f)).cloned(),
        };
        let f = ready.as_deref().unwrap_or(f);
        let goal = std::mem::replace(&mut self.goal, f.ret.clone());
        let checked = std::mem::replace(&mut self.checked, !makes_code(f));
        let result = self.run_body(&f.params, &f.body, args, HashMap::new(), span);
        (self.goal, self.checked) = (goal, checked);
        let (value, after) = result?;
        Ok((self.fit(value, f.ret.as_ref())?, after))
    }

    fn run_body(
        &mut self,
        params: &[Param],
        body: &FnBody,
        args: Vec<CtValue>,
        mut vars: HashMap<SymId, CtValue>,
        span: Span,
    ) -> Eval<(CtValue, Vec<CtValue>)> {
        if self.calls > MOST_CALLS {
            return problem(span, "these calls go too deep to run while compiling");
        }
        for (param, arg) in params.iter().zip(args) {
            vars.insert(param.name, self.fit(arg, Some(&param.ty))?);
        }
        self.frames.push(Frame {
            vars,
            ..Frame::default()
        });
        self.calls += 1;
        let result = match body {
            FnBody::Expr(e) => self.eval(e),
            FnBody::Block(b) => self.eval_block(b),
        };
        self.calls -= 1;
        let mut frame = self.frames.pop().expect("the frame of this call");
        let value = match result {
            Ok(value) | Err(Stop::Return(value)) => value,
            Err(Stop::Fail(message)) => CtValue::Failed(message),
            Err(stop) => return Err(stop),
        };
        let after = params
            .iter()
            .map(|p| frame.vars.remove(&p.name).unwrap_or(CtValue::Null))
            .collect();
        Ok((value, after))
    }

    /// Give back what was moved out of the places of `args`, where the call does not write it.
    fn restore(&mut self, args: &Arguments, unwritten: impl Fn(usize) -> bool) -> Eval<()> {
        if args.moved {
            for (at, (place, value)) in args.places.iter().zip(&args.values).enumerate() {
                if let Some(place) = place
                    && unwritten(at)
                {
                    *self.at(place)? = value.clone();
                }
            }
        }
        Ok(())
    }

    /// Run `f`, and store what its `@` parameters hold afterwards in the places given for them.
    fn run_at(&mut self, f: &Function, mut args: Arguments, span: Span) -> Eval<CtValue> {
        let marked = |at: usize| f.params.get(at).is_some_and(|param| param.mutable);
        if args.changing {
            // The function gets the place, so it sees what the other arguments did to it.
            for (at, place) in args.places.iter().enumerate() {
                if let Some(place) = place
                    && marked(at)
                {
                    args.values[at] = self.read(place)?;
                }
            }
        }
        self.restore(&args, |at| !marked(at))?;
        let (value, after) = self.invoke(f, args.values, span)?;
        // Whole variables are written first, then the parts of others.
        let after: Vec<_> = args.places.iter().zip(after).enumerate().collect();
        let (whole, parts): (Vec<_>, Vec<_>) = after
            .into_iter()
            .filter_map(|(at, (place, now))| Some((place.as_ref().filter(|_| marked(at))?, now)))
            .partition(|(place, _)| place.steps.is_empty());
        for (place, now) in whole.into_iter().chain(parts) {
            let test = self.notes.as_ref();
            let test = test.and_then(|notes| notes.handed_back(place.marked));
            let now = match test {
                Some(test) => self.tested(now, test, place.span)?,
                None => now,
            };
            match (&now, place.steps.is_empty()) {
                (CtValue::Array(_), false) => *self.at(place)? = now,
                _ => self.store(place, now, place.span)?,
            }
        }
        Ok(value)
    }

    /// Code that a function gave is run where it is put, as it will be in the program. A function
    /// that makes code itself only passes it on.
    fn put(&mut self, value: CtValue, span: Span) -> Eval<CtValue> {
        if !self.checked || !matches!(value, CtValue::Code(_)) || value.holds_file() {
            return Ok(value);
        }
        let code = self.literal(value, span)?;
        self.eval(&code)
    }

    /// `callee(args)`. Behind the name of a module, as in `str.trim(text)`, only functions count.
    fn call(&mut self, callee: &Expr, args: &[Expr], of_module: bool, span: Span) -> Eval<CtValue> {
        if let Expr::Field { base, field, .. } = callee {
            return self.method(base, (*field, *field), args, false, span);
        }
        let (Expr::Ident(name, _) | Expr::ComptimeRef { name, .. }) = callee else {
            let function = self.eval(callee)?;
            let args = self.eval_all(args)?;
            return self.apply(function, args, span);
        };
        let local = self.frame().vars.get(name).filter(|_| !of_module).cloned();
        if let Some(function) = local {
            let function = self.copied(function, span)?;
            let args = self.eval_all(args)?;
            return self.apply(function, args, span);
        }
        if let [value] = args
            && self.interner.resolve(*name) == "len"
            && !self.functions.contains_key(name)
            && let Some(Some(len)) = self.glimpse(value, CtValue::len)?
        {
            return Ok(CtValue::Int(len));
        }
        let given = self.arguments(&[(None, *name)], 0, args, None)?;
        let value = match self.pick(None, *name, &given.values, span)? {
            Some(function) => self.run_at(&function, given, span)?,
            None => {
                self.restore(&given, |_| true)?;
                self.call_named(*name, given.values, span)?
            }
        };
        match callee {
            Expr::ComptimeRef { .. } => self.put(value, span),
            _ => Ok(value),
        }
    }

    pub(super) fn call_named(
        &mut self,
        name: SymId,
        values: Vec<CtValue>,
        span: Span,
    ) -> Eval<CtValue> {
        if let Some(function) = self.pick(None, name, &values, span)? {
            return Ok(self.invoke(&function, values, span)?.0);
        }
        if let Some(value) = self.builtin(name, &values, span)? {
            return Ok(value);
        }
        let function = self.name(name, span)?;
        self.apply(function, values, span)
    }

    fn apply(&mut self, function: CtValue, args: Vec<CtValue>, span: Span) -> Eval<CtValue> {
        let CtValue::Function(function) = function else {
            return problem(span, format!("{} cannot be called", function.kind()));
        };
        match *function {
            Closure::Named(name) => match self.pick(None, name, &args, span)? {
                Some(function) => Ok(self.invoke(&function, args, span)?.0),
                None => problem(span, "this function is only known when the program runs"),
            },
            Closure::Lambda {
                params, body, vars, ..
            } => {
                if params.len() != args.len() {
                    return problem(
                        span,
                        format!("this takes {} arguments, not {}", params.len(), args.len()),
                    );
                }
                Ok(self.run_body(&params, &body, args, vars, span)?.0)
            }
        }
    }

    /// Functions of the language itself.
    fn builtin(&mut self, name: SymId, args: &[CtValue], span: Span) -> Eval<Option<CtValue>> {
        let name = self.interner.resolve(name).to_owned();
        Ok(Some(match (name.as_str(), args) {
            // `#assert` prints what is wrong before it stops.
            ("print", [CtValue::Str(text)]) if text.starts_with("assertion failed") => {
                return problem(span, text.clone());
            }
            ("print" | "println", _) => {
                return problem(
                    span,
                    "nothing can be printed while compiling; `panic` stops with a message",
                );
            }
            ("assert_eq", [a, b]) => {
                let same = self.equal(a, b, true, span)?;
                if !same {
                    let (a, b) = (self.debug(a, span)?, self.debug(b, span)?);
                    return problem(span, format!("assert_eq failed: {a} != {b}"));
                }
                CtValue::Null
            }
            ("len", [value]) => {
                let len = self.interner.intern("len");
                if let Some(owner) = value.type_name()
                    && let Some(function) = self.pick(Some(owner), len, args, span)?
                {
                    return Ok(Some(self.invoke(&function, args.to_vec(), span)?.0));
                }
                if let CtValue::Map(entries) = value {
                    return Ok(Some(CtValue::Int(entries.len() as i64)));
                }
                self.field(value, len, span)?
            }
            ("__kind", [value]) => CtValue::Str(value.run_time_kind().into()),
            ("abs", [CtValue::Int(n)]) => CtValue::Int(n.wrapping_abs()),
            ("abs", [CtValue::Float(f)]) => CtValue::Float(f.abs()),
            ("abs", [CtValue::Duration(ns)]) => CtValue::Duration(ns.wrapping_abs()),
            ("round", [value, places @ ..]) if value.number().is_some() => {
                let places = places.first().and_then(CtValue::number).unwrap_or(0.0);
                let factor = 10f64.powi(places as i32);
                CtValue::Float((value.number().unwrap_or(0.0) * factor).round() / factor)
            }
            ("to_str" | "display", [value]) => CtValue::Str(self.show(value, span)?),
            ("debug", [value]) => CtValue::Str(self.debug(value, span)?),
            ("hash", [value]) => CtValue::Int(self.hash(value, span)?),
            ("clone", [value]) => value.clone(),
            ("eq", [a, b]) => CtValue::Bool(self.equal(a, b, false, span)?),
            ("cmp", [a, b]) => match self.compare(a, b, span)? {
                Some(order) => CtValue::Int(order.unwrap_or(0)),
                None => return problem(span, "these have no order"),
            },
            ("to_int", [value]) if value.number().is_some() => {
                math("sys_to_int", args).unwrap_or(CtValue::Null)
            }
            ("to_float", [value]) if value.number().is_some() => {
                math("sys_to_float", args).unwrap_or(CtValue::Null)
            }
            _ => return Ok(None),
        }))
    }

    /// Is `expr` the name of a module, as in `str.trim(text)`?
    fn is_module(&mut self, expr: &Expr) -> bool {
        let Expr::Ident(name, span) = expr else {
            return false;
        };
        self.modules.contains(&(span.file_index(), *name)) && !self.frame().vars.contains_key(name)
    }

    /// `base.name(args)`, or `@base.name(args)` if it is `marked`.
    fn method(
        &mut self,
        base: &Expr,
        (name, free): (SymId, SymId),
        args: &[Expr],
        marked: bool,
        span: Span,
    ) -> Eval<CtValue> {
        if let Expr::Ident(owner, _) = base
            && !self.frame().vars.contains_key(owner)
            && (self.types.contains_key(owner) || self.interner.resolve(*owner) == "host")
        {
            return self.of_type(*owner, name, args, span);
        }
        if self.is_module(base) {
            return self.call(&Expr::Ident(name, span), args, true, span);
        }
        let label = self.interner.resolve(name).to_owned();
        let place = match marked {
            true => self.locate(base)?,
            false => None,
        };
        // `push` in place: the general way copies the array each time.
        if label == "push"
            && let ([value], Some(place)) = (args, &place)
            && !self.functions.contains_key(&free)
            && self.at(place)?.list_mut().is_some()
        {
            let known = self.knows(value.span());
            let value = self.eval(value)?;
            if let Some(items) = self.at(place)?.list_mut() {
                let value = match known {
                    true => value,
                    false => value.like(items.last()),
                };
                items.push(value);
            }
            return Ok(CtValue::Null);
        }
        if label == "len"
            && args.is_empty()
            && let Some(Some(len)) = self.glimpse(base, CtValue::len)?
        {
            return Ok(CtValue::Int(len));
        }
        // What is written again after the call can be moved to the function and back. The arguments
        // do not change it, and those that read it are worked out before.
        let moved = match &place {
            Some(place) if args.iter().all(is_quiet) => Some(place.clone()),
            _ => None,
        };
        let moved = moved.filter(|_| !crate::sema::is_pipeline_builtin(&label));
        let mut receiver = match (&moved, &place) {
            (Some(_), _) => CtValue::Null,
            (None, Some(place)) => self.read(place)?,
            (None, None) => self.eval(base)?,
        };
        let looked = match &moved {
            Some(place) => &*self.at(place)?,
            None => &receiver,
        };
        if let CtValue::TypeRef(owner) = *looked {
            return self.of_type(owner, name, args, span);
        }
        let own = looked.type_name();
        let is_list = matches!(looked, CtValue::Array(_) | CtValue::Range(..));
        let collection = match looked {
            _ if is_list => Some("__Array"),
            CtValue::Map(_) => Some("__Map"),
            _ => None,
        };
        let listed = own.is_none() || !self.methods.contains_key(&(own.unwrap_or(name), name));
        if moved.is_none()
            && listed
            && let Some(value) = self.per_element(&receiver, &label, args, span)?
        {
            return Ok(value);
        }
        let collection = collection.map(|name| self.interner.intern(name));
        // A private one of another file is not called where a function can be.
        let own = own.filter(|own| {
            // In code that is not checked, the call is an error.
            !self.checked
                || !self.functions.contains_key(&free)
                || self.is_reachable(*own, name, span)
        });
        let mut known = vec![(None, free)];
        known.extend(own.map(|own| (Some(own), name)));
        let mut all = match args {
            [step] if is_list && LIST_STEPS.contains(&&*label) => Arguments {
                values: vec![self.eval_step(step)?],
                places: vec![None],
                changing: !is_quiet(step),
                moved: false,
            },
            _ => self.arguments(&known, 1, args, place.as_ref())?,
        };
        if let Some(place) = &moved {
            receiver = std::mem::replace(self.at(place)?, CtValue::Null);
            all.moved = true;
        }
        all.values.insert(0, receiver);
        all.places.insert(0, place);
        let (mut found, mut any) = (None, false);
        for (owner, name) in [(own, name), (None, free), (collection, name)] {
            if (owner.is_some() || name == free) && found.is_none() {
                let choice = self.choose(owner, name, &all.values, span);
                any |= choice.is_some();
                found = choice.flatten();
            }
        }
        if let Some(function) = found {
            self.check_reachable(&function, own.unwrap_or(name), span)?;
            return self.run_at(&function, all, span);
        }
        self.restore(&all, |_| true)?;
        if let Some(value) = self.builtin(name, &all.values, span)? {
            return Ok(value);
        }
        // A field that holds a function.
        let held = match &all.values[0] {
            CtValue::Struct { fields, .. } => fields.iter().find(|(has, _)| *has == name),
            _ => None,
        };
        let held = held.map(|(_, function)| function);
        let entry = match &all.values[0] {
            CtValue::Map(entries) => entries.get(&label),
            _ => None,
        };
        if let Some(function) = held.or(entry) {
            let function = function.clone();
            return self.apply(function, all.values.split_off(1), span);
        }
        let kind = all.values[0].kind();
        let message = match any {
            true => format!("no `{label}` takes these arguments"),
            false => format!("no method `{label}` on {kind} while compiling"),
        };
        problem(span, message)
    }

    /// `Type.name(args)`: a case of a sum, or a function of the type.
    fn of_type(&mut self, owner: SymId, name: SymId, args: &[Expr], span: Span) -> Eval<CtValue> {
        let args = self.arguments(&[(Some(owner), name)], 0, args, None)?;
        if args.places.iter().any(Option::is_some)
            && let Some(function) = self.pick(Some(owner), name, &args.values, span)?
        {
            self.check_reachable(&function, owner, span)?;
            return self.run_at(&function, args, span);
        }
        self.restore(&args, |_| true)?;
        self.variant(owner, name, args.values, span)
    }

    /// `xs.reduce(start, acc + it)`, or with a function of `acc` and `it`.
    fn reduce(
        &mut self,
        items: &[CtValue],
        start: &Expr,
        step: &Expr,
        span: Span,
    ) -> Eval<CtValue> {
        let mut total = self.eval(start)?;
        let result = super_core::names::result_so_far(matches!(step, Expr::Lambda { .. }));
        let acc = self.interner.intern(&result);
        let frame = self.frame();
        let outer = (frame.vars.remove(&acc), frame.it.take(), frame.index.take());
        let mut result = Ok(());
        for (at, item) in items.iter().enumerate() {
            let frame = self.frame();
            frame.vars.insert(acc, total.clone());
            (frame.it, frame.index) = (Some(item.clone()), Some(CtValue::Int(at as i64)));
            let next = match self.eval(step) {
                Ok(function @ CtValue::Function(_)) if may_be_function(step) => {
                    self.apply(function, vec![total.clone(), item.clone()], span)
                }
                other => other,
            };
            match next {
                Ok(next) => total = next,
                Err(why) => {
                    result = Err(why);
                    break;
                }
            }
        }
        let frame = self.frame();
        frame.vars.remove(&acc);
        if let Some(value) = outer.0 {
            frame.vars.insert(acc, value);
        }
        (frame.it, frame.index) = (outer.1, outer.2);
        result.map(|()| total)
    }

    /// `xs.map(it * 2)` and the other operations whose argument is worked out per element.
    fn per_element(
        &mut self,
        receiver: &CtValue,
        name: &str,
        args: &[Expr],
        span: Span,
    ) -> Eval<Option<CtValue>> {
        let name = name.strip_prefix("par_").unwrap_or(name);
        let known = crate::sema::is_pipeline_builtin(name);
        let own;
        let items = match receiver {
            CtValue::Array(items) => items,
            CtValue::Range(..) => {
                own = self.elements_of(receiver.clone(), span)?;
                &own
            }
            other if known => match self.own_elements(other, span)? {
                Some(items) => {
                    own = items;
                    &own
                }
                None => return Ok(None),
            },
            _ => return Ok(None),
        };
        if let ("reduce", [start, step]) = (name, args) {
            return self.reduce(items, start, step, span).map(Some);
        }
        let known = matches!(
            name,
            "map"
                | "keep"
                | "group_by"
                | "sum"
                | "product"
                | "min"
                | "max"
                | "any"
                | "all"
                | "mean"
                | "variance"
        );
        if !known || args.len() > 1 {
            return Ok(None);
        }
        let folds = matches!(
            name,
            "sum" | "product" | "min" | "max" | "mean" | "variance"
        );
        if folds && !args.is_empty() {
            return problem(span, format!("`{name}` takes 0 arguments, found 1"));
        }
        let held = {
            let frame = self.frame();
            (frame.it.take(), frame.index.take())
        };
        let mut out = Vec::with_capacity(items.len());
        let mut stop = None;
        for (at, item) in items.iter().enumerate() {
            self.steps += item.weight() / 8;
            let value = match args {
                [arg] => {
                    let frame = self.frame();
                    (frame.it, frame.index) = (Some(item.clone()), Some(CtValue::Int(at as i64)));
                    match self.eval(arg) {
                        Ok(CtValue::Function(f)) if may_be_function(arg) => {
                            self.apply(CtValue::Function(f), vec![item.clone()], span)
                        }
                        other => other,
                    }
                }
                _ => Ok(item.clone()),
            };
            match value {
                Ok(value) => {
                    let stops = matches!(
                        (name, &value),
                        ("any", CtValue::Bool(true)) | ("all", CtValue::Bool(false))
                    );
                    out.push(value);
                    if stops {
                        break;
                    }
                }
                Err(why) => {
                    stop = Some(why);
                    break;
                }
            }
        }
        let frame = self.frame();
        (frame.it, frame.index) = held;
        if let Some(stop) = stop {
            return Err(stop);
        }
        let holds = |value: &CtValue| matches!(value, CtValue::Bool(true));
        Ok(Some(match name {
            "map" => CtValue::Array(out),
            "keep" => CtValue::Array(
                items
                    .iter()
                    .zip(&out)
                    .filter(|(_, keep)| holds(keep))
                    .map(|(item, _)| item.clone())
                    .collect(),
            ),
            "group_by" => {
                let mut groups = Entries::default();
                for (item, key) in items.iter().zip(&out) {
                    let key = self.show(key, span)?;
                    match groups.entry(&key) {
                        CtValue::Array(group) => group.push(item.clone()),
                        new => *new = CtValue::Array(vec![item.clone()]),
                    }
                }
                CtValue::Map(groups)
            }
            "any" => CtValue::Bool(out.iter().any(holds)),
            "all" => CtValue::Bool(out.iter().all(holds)),
            "sum" | "product" if out.iter().any(|value| matches!(value, CtValue::Str(_))) => {
                return problem(span, format!("`{name}` has no meaning for text"));
            }
            "sum" => {
                let mut out = out.into_iter();
                let kind = self.notes.as_ref().and_then(|notes| notes.kind(span));
                let none = match kind {
                    Some(TypeKind::Duration) => CtValue::Duration(0),
                    _ => CtValue::Int(0),
                };
                let first = out.next();
                if matches!(first, Some(CtValue::Duration(_)))
                    && !matches!(kind, Some(TypeKind::Duration))
                {
                    // The running program does not know what to begin with either.
                    return problem(span, "cannot compute duration + i64");
                }
                let mut total = first.unwrap_or(none);
                for value in out {
                    total = self.compute(BinOp::Add, total, value, span)?;
                }
                total
            }
            // In the steps of the running program, which decide how it is rounded.
            "mean" | "variance" => {
                let (mut mean, mut squares) = (0.0, 0.0);
                for (at, value) in out.iter().enumerate() {
                    let Some(x) = value.number() else {
                        return problem(span, format!("no mean of {}", value.kind()));
                    };
                    let off = x - mean;
                    mean += off / (at + 1) as f64;
                    squares += off * (x - mean);
                }
                CtValue::Float(match name {
                    "mean" => mean,
                    _ if out.is_empty() => 0.0,
                    _ => squares / out.len() as f64,
                })
            }
            "product" => {
                let mut total = CtValue::Int(1);
                for value in out {
                    total = self.compute(BinOp::Mul, total, value, span)?;
                }
                total
            }
            _ => {
                let better = if name == "min" { BinOp::Lt } else { BinOp::Gt };
                let mut out = out.into_iter();
                let Some(mut best) = out.next() else {
                    return Ok(Some(CtValue::Int(0)));
                };
                for value in out {
                    if let CtValue::Bool(true) =
                        self.compute(better, value.clone(), best.clone(), span)?
                    {
                        best = value;
                    }
                }
                best
            }
        }))
    }

    // ---------------------------------------------------------------- text and code

    /// Does `name` in quoted code mean something outside of it? In the function that is expanded
    /// it may also be a variable of that function.
    fn reaches(&self, name: SymId) -> bool {
        self.frames.len() < 2
            || self.declared.contains(&name)
            || self.known(name).is_some()
            // `acc` is there in a `reduce`.
            || matches!(self.interner.resolve(name), "host" | "acc")
            || self.modules.iter().any(|(_, module)| *module == name)
            || crate::sema::is_builtin_name(self.interner.resolve(name))
    }

    /// The code in `'{ … }`, with what is known now filled in.
    pub(super) fn quote(&mut self, mut code: Expr) -> Eval<Expr> {
        let mut filler = Filler {
            engine: self,
            bound: Vec::new(),
            stop: None,
        };
        filler.expr(&mut code);
        match filler.stop {
            Some(stop) => Err(stop),
            None => Ok(code),
        }
    }
}

/// Fills `${…}`, `#name` and variables of the function that quotes into quoted code.
struct Filler<'e, 'a> {
    engine: &'e mut MetaEngine<'a>,
    /// Names that the quoted code introduces itself.
    bound: Vec<SymId>,
    stop: Option<Stop>,
}

impl Rewrite for Filler<'_, '_> {
    fn binder(&mut self, name: &mut SymId) {
        self.bound.push(*name);
    }

    fn expr(&mut self, expr: &mut Expr) {
        if self.stop.is_some() {
            return;
        }
        let span = expr.span();
        let value = match expr {
            // `#twice(${x})` runs where the code goes, once what it gets is filled in.
            Expr::Call { callee, args, .. }
                if matches!(callee.as_ref(), Expr::ComptimeRef { name, .. }
                    if self.engine.functions.contains_key(name)) =>
            {
                for arg in args {
                    self.expr(arg);
                }
                return;
            }
            Expr::Splice { code, .. } => self.engine.eval(code),
            Expr::ComptimeRef { name, .. } => self.engine.name(*name, span),
            Expr::Ident(name, _) if !self.bound.contains(name) => {
                let local = self.engine.frames.last().and_then(|f| f.vars.get(name));
                match local {
                    Some(value) => Ok(value.clone()),
                    None if self.engine.reaches(*name) => return,
                    None => {
                        let shown = self.engine.plain(*name);
                        problem(
                            span,
                            format!("there is no `{shown}` where this code is quoted"),
                        )
                    }
                }
            }
            _ => return walk_expr(self, expr),
        };
        match value.and_then(|value| self.engine.literal(value, span)) {
            Ok(code) => *expr = code,
            Err(stop) => self.stop = Some(stop),
        }
    }
}
