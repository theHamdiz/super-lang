//! Calls: which function is meant, whether the arguments fit, and the type of the result.

use super::fit::{Fit, note};
use super::*;

/// A call site, for the checks that are the same for every kind of call.
/// Methods of lists that call a function with each element: `xs.count(it > 3)`.
pub(crate) const LIST_STEPS: &[&str] = &[
    "find",
    "count",
    "position",
    "min_by",
    "max_by",
    "flat_map",
    "take_while",
    "skip_while",
    "partition",
];

#[derive(Clone, Copy)]
pub(super) struct Site<'e> {
    /// The value before the dot, and its type. It is the first argument.
    pub(super) receiver: Option<(&'e Expr, TypeId)>,
    pub(super) args: &'e [Expr],
    /// Whether the function takes the receiver is only known when the program runs.
    pub(super) tested: bool,
    pub(super) span: Span,
}

impl<'e> Site<'e> {
    fn count(&self) -> usize {
        self.args.len() + usize::from(self.receiver.is_some())
    }

    /// The receiver and the arguments, in the order of the parameters.
    fn operands(&self) -> impl Iterator<Item = &'e Expr> {
        let receiver = self.receiver.map(|(e, _)| e);
        receiver.into_iter().chain(self.args)
    }
}

/// Does the expression take its type from the place it is used in?
pub(super) fn needs_context(e: &Expr) -> bool {
    match e {
        Expr::InferredStruct { .. } | Expr::Lambda { .. } | Expr::None(_) => true,
        Expr::Array(items, _) => items.is_empty(),
        _ => false,
    }
}

impl SemanticAnalyzer<'_> {
    pub(super) fn check_args(&mut self, args: &[Expr]) {
        for arg in args {
            let _ = self.check_expr(arg, None);
        }
    }

    /// `callee(args…)`, where the callee is a name or any other expression.
    pub(super) fn check_plain_call(&mut self, callee: &Expr, args: &[Expr], span: Span) -> TypeId {
        let site = Site {
            receiver: None,
            args,
            tested: false,
            span,
        };
        if let Expr::Ident(name, _) = callee
            && self.find_local(*name).is_none()
        {
            if let Some(family) = self.typed.families.get(name).cloned() {
                let _ = self.check_expr(callee, None);
                return self.check_family(*name, &family, site);
            }
            if self.find_binding(*name).is_none() && is_builtin_name(self.interner.resolve(*name)) {
                self.check_args(args);
                let called = self.interner.resolve(*name).to_string();
                self.check_sent(&called, args);
                return self.builtin_call(*name, args, span);
            }
        }
        let ty = self.check_expr(callee, None);
        match self.kind(ty).clone() {
            TypeKind::Func { params, ret } => {
                self.check_handler_call(&params, site);
                ret
            }
            // `t(value, path)`: decode as the type the caller passed.
            TypeKind::TypeMeta => {
                self.check_args(args);
                let any = self.builtin("_");
                self.typed.types.alloc_type(TypeKind::Error(any))
            }
            kind => {
                self.check_args(args);
                let callable = !self.is_stand_in(ty)
                    && matches!(
                        kind,
                        TypeKind::Infer
                            | TypeKind::Never
                            | TypeKind::Module { .. }
                            | TypeKind::Code(_)
                    );
                if !callable {
                    let message = format!("expected a function, found `{}`", self.type_name(ty));
                    let help = "only functions can be called with `(…)`";
                    self.report_type(callee.span(), err::E0201, message, help);
                }
                self.builtin("_")
            }
        }
    }

    /// Call of a value of type `Fn[…]`.
    fn check_handler_call(&mut self, params: &[TypeId], site: Site) {
        if params.len() != site.args.len() {
            self.check_args(site.args);
            self.report_count("this function", &[params.len()], site.args.len(), site.span);
            return;
        }
        for (arg, ty) in site.args.iter().zip(params) {
            let _ = self.check_expr(arg, Some(*ty));
        }
    }

    fn report_count(&mut self, name: &str, takes: &[usize], found: usize, span: Span) {
        let mut takes = takes.to_vec();
        takes.sort_unstable();
        takes.dedup();
        let one = takes == [1];
        let takes: Vec<_> = takes.iter().map(usize::to_string).collect();
        self.report_type(
            span,
            err::E0201,
            format!(
                "{name} takes {} argument{}, found {found}",
                takes.join(" or "),
                if one { "" } else { "s" }
            ),
            "pass one argument for each parameter; hover the name to see them",
        );
    }

    /// Check the arguments against the overloads of `name`; returns the result type.
    pub(super) fn check_family(
        &mut self,
        name: SymId,
        family: &[FunctionInfo],
        site: Site,
    ) -> TypeId {
        let count = site.count();
        let mut fitting: Vec<&FunctionInfo> =
            family.iter().filter(|f| f.params.len() == count).collect();
        let skip = usize::from(site.receiver.is_some());
        let several = fitting.len() > 1;
        let picked = match fitting.as_slice() {
            [] => {
                self.check_args(site.args);
                let label = format!("`{}`", self.interner.resolve(name));
                let takes: Vec<_> = family
                    .iter()
                    .map(|f| f.params.len().saturating_sub(skip))
                    .collect();
                self.report_count(&label, &takes, site.args.len(), site.span);
                let ret = self.result_of(&family[0]);
                return if family.len() == 1 && family[0].type_params.is_empty() {
                    ret
                } else {
                    self.builtin("_")
                };
            }
            [one] => (*one).clone(),
            _ => {
                let types: Vec<Option<TypeId>> = site
                    .args
                    .iter()
                    .enumerate()
                    .map(|(at, arg)| {
                        let mut wants = fitting.iter().filter_map(|f| f.params.get(at + skip));
                        let takes_one = wants.any(|(_, want, _)| {
                            matches!(self.kind(*want), TypeKind::Func { params, .. } if params.len() == 1)
                        });
                        let later = needs_context(arg) || takes_one && self.is_step(arg);
                        (!later).then(|| self.check_expr(arg, None))
                    })
                    .collect();
                let mut all: Vec<_> = site.receiver.iter().map(|(_, ty)| Some(*ty)).collect();
                all.extend(types);
                self.keep_best(&mut fitting, &all);
                match fitting.as_slice() {
                    [one] => (*one).clone(),
                    [] => {
                        self.report_no_overload(name, family, &all, site.span);
                        return self.builtin("_");
                    }
                    several => {
                        self.report_ambiguous(name, several, &all, site.span);
                        return self.builtin("_");
                    }
                }
            }
        };
        if several {
            self.record_callee(&picked, &site);
        }
        self.check_method_is_visible(name, &picked, site.span);
        if picked.generics.is_empty() {
            self.check_against(&picked, site, fitting.len() == 1 && family.len() > 1);
            return self
                .call_result(&picked, site.args, skip)
                .unwrap_or_else(|| self.builtin("_"));
        }
        self.check_generic(name, &picked, site, several)
    }

    pub(super) fn record_callee(&mut self, picked: &FunctionInfo, site: &Site) {
        let names = picked.params.iter().map(|(name, ..)| *name).collect();
        let callee = Some(Callee {
            function: (span_key(picked.span), names),
            method: site.receiver.is_some(),
        });
        self.typed
            .callees
            .entry(span_key(site.span))
            .and_modify(|known| {
                if *known != callee {
                    *known = None;
                }
            })
            .or_insert(callee);
    }

    pub(super) fn result_of(&self, info: &FunctionInfo) -> TypeId {
        match *self.kind(info.ty) {
            TypeKind::Func { ret, .. } => ret,
            _ => self.builtin("_"),
        }
    }

    /// A call of `largest[T: Ord](xs: [T]) : T?`: the arguments say what `T` is.
    pub(super) fn check_generic(
        &mut self,
        name: SymId,
        info: &FunctionInfo,
        site: Site,
        checked: bool,
    ) -> TypeId {
        let mut found: HashMap<TypeId, TypeId> = HashMap::new();
        let skip = usize::from(site.receiver.is_some());
        let wants: Vec<TypeId> = info.params.iter().map(|(_, ty, _)| *ty).collect();
        if let Some((_, ty)) = site.receiver {
            self.unify(wants[0], ty, info, &mut found);
        }
        // `|x| x + 1`, `it + 1` and `.{…}` need a type from the parameter, so they come later.
        let later: Vec<bool> = site
            .args
            .iter()
            .zip(&wants[skip..])
            .map(|(arg, want)| {
                let takes_one =
                    matches!(self.kind(*want), TypeKind::Func { params, .. } if params.len() == 1);
                needs_context(arg) || takes_one && self.is_step(arg)
            })
            .collect();
        for ((arg, want), later) in site.args.iter().zip(&wants[skip..]).zip(&later) {
            if *later {
                continue;
            }
            let known = self.typed.expr_types.get(&span_key(arg.span())).copied();
            let ty = match known.filter(|_| checked) {
                Some(ty) => ty,
                None => self.check_expr(arg, None),
            };
            self.unify(*want, ty, info, &mut found);
        }
        let mut settled = info.clone();
        self.fill_in(&mut settled, &found);
        self.check_against(&settled, site, true);
        for ((arg, want), later) in site.args.iter().zip(&wants[skip..]).zip(&later) {
            // A step is a function whose place is the end of the step.
            let mut at = arg.span();
            if !needs_context(arg) {
                at.lo = at.hi;
            }
            let ty = self.typed.expr_types.get(&span_key(at)).copied();
            if let Some(ty) = ty.filter(|_| *later) {
                self.unify(*want, ty, info, &mut found);
            }
        }
        let by = self.interner.resolve(name).to_owned();
        for (stand_in, bounds) in &info.generics {
            for bound in bounds {
                if let Some(ty) = found.get(stand_in) {
                    self.check_bound(*ty, *bound, &[], &by, site.span);
                }
            }
        }
        let mut settled = info.clone();
        self.fill_in(&mut settled, &found);
        let result = self
            .call_result(&settled, site.args, skip)
            .unwrap_or_else(|| self.builtin("_"));
        self.note_generic_call(info, &site, &found, result);
        result
    }

    /// What to test after the call if the function turns out to trust a value of unknown type.
    fn note_generic_call(
        &mut self,
        info: &FunctionInfo,
        site: &Site,
        found: &HashMap<TypeId, TypeId>,
        result: TypeId,
    ) {
        let unknown = self.builtin("_");
        let anything: HashMap<_, _> = info.generics.iter().map(|(t, _)| (*t, unknown)).collect();
        let mut loose = info.clone();
        self.fill_in(&mut loose, &anything);
        let declared = self.result_of(&loose);
        let test = self.test_of(declared, result);
        let mut handed_back = Vec::new();
        let mut functions = self.has_untested_function(declared, result);
        for (arg, (_, param, changes)) in site.operands().zip(&loose.params) {
            if *changes && let Some(place) = self.place_type(arg) {
                functions |= self.has_untested_function(*param, place);
            }
            if *changes
                && let Some(place) = self.place_type(arg)
                && let Some(test) = self.test_of(*param, place)
            {
                handed_back.push((span_key(arg.span()), test));
            }
        }
        let own = found.values().any(|ty| self.mentions_stand_in(*ty));
        self.generic_calls.push(GenericCall {
            function: info.span,
            caller: own.then_some(self.body_of),
            result: test.map(|test| (span_key(site.span), test)),
            handed_back,
            untested: functions.then_some(site.span),
        });
    }

    /// Adds the tests after calls of generic functions, once all bodies have been checked.
    pub(super) fn test_generic_calls(&mut self) {
        let calls = std::mem::take(&mut self.generic_calls);
        loop {
            let before = self.trusting.len();
            for call in &calls {
                if self.trusting.contains(&call.function) {
                    self.trusting.extend(call.caller);
                }
            }
            if self.trusting.len() == before {
                break;
            }
        }
        for call in calls {
            if self.trusting.contains(&call.function) {
                if let Some(span) = call.untested {
                    self.report_type(
                        span,
                        err::E0201,
                        "this gives a value with parts that are not known to have the type it says",
                        "the generic function called here takes a value of unknown type for its type parameter: declare the type of that value there",
                    );
                }
                if let Some((key, test)) = call.result {
                    note(&mut self.typed.results, key, test);
                }
                for (key, test) in call.handed_back {
                    note(&mut self.typed.handed_back, key, test);
                }
            }
        }
    }

    fn fill_in(&mut self, info: &mut FunctionInfo, found: &HashMap<TypeId, TypeId>) {
        let unknown = self.builtin("_");
        for (stand_in, _) in std::mem::take(&mut info.generics) {
            // `first([])` does not say what `T` is.
            let ty = found.get(&stand_in).copied().unwrap_or(unknown);
            for (_, param, _) in &mut info.params {
                *param = self.replace_type(*param, stand_in, ty);
            }
            info.ty = self.replace_type(info.ty, stand_in, ty);
        }
    }

    /// What the stand-ins in `want` have to be for a `got` to fit.
    fn unify(
        &mut self,
        want: TypeId,
        got: TypeId,
        info: &FunctionInfo,
        found: &mut HashMap<TypeId, TypeId>,
    ) {
        use TypeKind::*;
        if info.generics.iter().any(|(stand_in, _)| *stand_in == want) {
            let known = self.is_known(got) || self.is_stand_in(got);
            if !known || self.is_void(got) || self.is_never(got) {
                return;
            }
            let ty = match found.get(&want) {
                Some(before) => self.join(*before, got).unwrap_or(*before),
                None => got,
            };
            found.insert(want, ty);
            return;
        }
        match (self.kind(want).clone(), self.kind(got).clone()) {
            (Optional(a) | Error(a), Optional(b) | Error(b))
            | (Array(a), Array(b))
            | (Chan(a), Chan(b))
            | (Shared(a), Shared(b))
            | (Task(a), Task(b))
            | (Map { value: a, .. }, Map { value: b, .. }) => self.unify(a, b, info, found),
            (Optional(a) | Error(a), _) => self.unify(a, got, info, found),
            (Map { value, .. }, Struct { name, fields, .. }) if self.is_anonymous(name) => {
                for field in fields {
                    self.unify(value, field.ty, info, found);
                }
            }
            (
                Func { params, ret },
                Func {
                    params: has,
                    ret: gives,
                },
            ) => {
                for (a, b) in params.into_iter().zip(has) {
                    self.unify(a, b, info, found);
                }
                // `rows.map(it.level)` makes a list of `i64` also where `level` is a `u8`.
                let gives = self.wide(gives);
                self.unify(ret, gives, info, found);
            }
            _ => {}
        }
    }

    /// The place that `arg` lends, as in `f(@x)` and for the receiver in `@x.f()`.
    fn lent_place<'e>(&self, arg: &'e Expr, site: &Site) -> Option<&'e Expr> {
        match arg {
            Expr::Unary {
                op: UnOp::MutRef,
                expr,
                ..
            } => Some(expr),
            _ => {
                let receives = site.receiver.is_some_and(|(e, _)| std::ptr::eq(e, arg));
                (receives && self.marked_calls.contains(&site.span)).then_some(arg)
            }
        }
    }

    /// Check receiver and arguments against the parameters of the function that is called.
    /// `checked`: the arguments already have a type, unless they need one from the parameter.
    fn check_against(&mut self, info: &FunctionInfo, site: Site, checked: bool) {
        let mut params = info.params.iter();
        // Lists and maps keep what they get as it is.
        let collection = info
            .owner
            .is_some_and(|o| self.interner.resolve(o).starts_with("__"));
        if let Some((value, ty)) = site.receiver
            && let Some((_, want, _)) = params.next()
            && !site.tested
        {
            self.settle_argument(ty, *want, value);
        }
        for arg in site.args {
            let Some((_, want, _)) = params.next() else {
                break;
            };
            let known = self.typed.expr_types.get(&span_key(arg.span())).copied();
            if site.tested && !needs_context(arg) {
                // A method may be meant, which takes something else.
                if known.is_none() {
                    let _ = self.check_expr(arg, None);
                }
                continue;
            }
            match known.filter(|_| checked && !needs_context(arg)) {
                Some(ty) if collection => _ = self.settle(ty, *want, arg),
                Some(ty) => self.settle_argument(ty, *want, arg),
                None if collection => _ = self.check_expr(arg, Some(*want)),
                None => {
                    self.decide_condition(*want, arg);
                    let want = self.plain(*want);
                    let _ = self.check_expr(arg, Some(want));
                }
            }
        }
        self.check_inout_call(info, site.receiver.map(|(e, _)| e), site.args, site.span);
        // A function that takes `@x` as a value that may be absent can leave it absent.
        for (arg, (_, want, _)) in site.operands().zip(&info.params) {
            if let Some(place) = self.lent_place(arg, &site)
                && (!self.is_known(*want) || matches!(self.kind(*want), TypeKind::Optional(_)))
            {
                match place {
                    Expr::Ident(name, _) => self.forget_present(*name),
                    Expr::It(_) => self.forget_it(),
                    _ => {}
                }
            }
        }
        // Methods of lists and maps are checked by what they store.
        if info
            .owner
            .is_some_and(|o| self.interner.resolve(o).starts_with("__"))
        {
            return;
        }
        for (arg, (param, want, changes)) in site.operands().zip(&info.params) {
            if let Some(expr) = self.lent_place(arg, &site).filter(|_| *changes) {
                let local = match expr {
                    Expr::Ident(name, _) => self.find_binding(*name),
                    _ => None,
                };
                let place = match &local {
                    Some(local) => Some(local.ty),
                    None => self.place_type(expr),
                };
                let Some(place) = place else { continue };
                let local = local.map(|local| local.span);
                if let (Expr::Ident(name, _), Some(span)) = (expr, local)
                    && self.int_values.contains_key(&span)
                    && self.is_float(*want)
                {
                    // `t = 0`, and what comes back is a float: `t` holds floats, as after
                    // `t = t + 0.5`.
                    let float = self.builtin("f64");
                    self.store_computed(*name, arg.span(), float);
                    continue;
                }
                let narrower = self.says_width(place)
                    && self.says_width(*want)
                    && self.stored_as(place) != self.stored_as(*want);
                if self.fit(place, *want) == Fit::Yes
                    && (narrower || self.fit(*want, place) != Fit::Yes)
                {
                    self.report_not_lent(place, *want, arg.span());
                } else {
                    if !self.is_known(*want) && self.stored_as(place).is_some() {
                        self.warn_converted(*param, place, arg.span());
                    }
                    self.note_handed_back(arg, place, *want, local);
                }
            }
        }
    }

    /// Of the overloads with the right number of parameters, keep those that accept the
    /// arguments, then the ones that need no conversion, then the most specific.
    pub(super) fn keep_best(&mut self, fitting: &mut Vec<&FunctionInfo>, args: &[Option<TypeId>]) {
        // The `T` of a generic function takes anything here; its traits are checked later.
        let mut found = Vec::new();
        for f in fitting.drain(..) {
            let params = f.params.iter();
            let params = params.map(|(_, ty, _)| self.opened(*ty, &f.generics));
            let takes: Vec<_> = params.collect();
            let mut stands_for = HashMap::new();
            for ((_, want, _), arg) in f.params.iter().zip(args) {
                if let Some(arg) = arg {
                    self.unify(*want, *arg, f, &mut stands_for);
                }
            }
            // `f[T: Shape](x: T)` does not take a number.
            let may = f.generics.iter().all(|(stand_in, bounds)| {
                let ty = stands_for.get(stand_in);
                ty.is_none_or(|ty| bounds.iter().all(|bound| self.conforms(*ty, *bound)))
            });
            if may {
                found.push((f, takes));
            }
        }
        let this = &*self;
        found.retain(|(_, takes)| {
            args.iter()
                .zip(takes)
                .all(|(arg, want)| arg.is_none_or(|arg| this.fit(arg, *want) == Fit::Yes))
        });
        // `[1, "a"]` goes to the one that takes any list, not to the one for `[i64]`.
        let known = |takes: &[TypeId]| {
            args.iter()
                .zip(takes)
                .all(|(arg, want)| arg.is_none_or(|arg| this.shape_known(arg, *want)))
        };
        if found.iter().any(|(_, takes)| known(takes)) {
            found.retain(|(_, takes)| known(takes));
        }
        let exact = |takes: &[TypeId]| {
            args.iter().zip(takes).all(|(arg, want)| {
                arg.is_none_or(|arg| {
                    !this.is_known(arg) || !this.is_known(*want) || this.fit(*want, arg) == Fit::Yes
                })
            })
        };
        if found.iter().any(|(_, takes)| exact(takes)) {
            found.retain(|(_, takes)| exact(takes));
        }
        let same = |takes: &[TypeId]| {
            args.iter().zip(takes).all(|(arg, want)| {
                arg.is_none_or(|arg| this.type_name(arg) == this.type_name(*want))
            })
        };
        if found.len() > 1 && found.iter().any(|(_, takes)| same(takes)) {
            found.retain(|(_, takes)| same(takes));
        }
        let all: Vec<_> = found.into_iter().map(|(f, _)| f).collect();
        let best = |f: &&FunctionInfo| !all.iter().any(|other| Self::dominates(other, f));
        fitting.extend(all.iter().copied().filter(best));
    }

    fn argument_list(&self, args: &[Option<TypeId>]) -> String {
        let names: Vec<_> = args
            .iter()
            .map(|ty| ty.map_or("…".to_string(), |ty| self.type_name(ty)))
            .collect();
        names.join(", ")
    }

    fn signatures(&self, name: &str, family: &[&FunctionInfo]) -> String {
        let all: Vec<_> = family
            .iter()
            .map(|f| format!("`{name}{}`", self.format_fn_sig(f)))
            .collect();
        all.join(", ")
    }

    pub(super) fn report_no_overload(
        &mut self,
        name: SymId,
        family: &[FunctionInfo],
        args: &[Option<TypeId>],
        span: Span,
    ) {
        let name = self.interner.resolve(name).to_string();
        let given = self.argument_list(args);
        let family: Vec<_> = family.iter().collect();
        let help = format!("there are {}", self.signatures(&name, &family));
        let message = format!("no `{name}` accepts ({given})");
        self.report_type(span, err::E0201, message, help);
    }

    pub(super) fn report_ambiguous(
        &mut self,
        name: SymId,
        family: &[&FunctionInfo],
        args: &[Option<TypeId>],
        span: Span,
    ) {
        let name = self.interner.resolve(name).to_string();
        let candidates = self.signatures(&name, family);
        let untyped = args.iter().any(|ty| ty.is_none_or(|ty| !self.is_known(ty)));
        let help = if untyped {
            format!("the type of an argument is not known: declare it. Candidates: {candidates}")
        } else {
            format!("add an overload for exactly these types. Candidates: {candidates}")
        };
        let message = format!("ambiguous call to `{name}`");
        self.report_type(span, err::E0205, message, help);
    }

    /// The struct or sum that `base` names, as in `User.new(…)` and `models.User.new(…)`.
    fn named_owner(&mut self, base: &Expr) -> Option<SymId> {
        let name = match base {
            Expr::Ident(name, _) if self.find_binding(*name).is_none() => *name,
            Expr::Field { base, field, .. } => match base.as_ref() {
                Expr::Ident(module, _) if self.is_module_binding(*module) => {
                    self.mark_used(*module);
                    *field
                }
                _ => return None,
            },
            _ => return None,
        };
        let is_type = self.typed.structs.contains_key(&name) || self.typed.sums.contains_key(&name);
        if is_type {
            self.mark_used(name);
        }
        is_type.then_some(name)
    }

    pub(super) fn method_family(&self, owner: SymId, method: SymId) -> Option<Vec<FunctionInfo>> {
        let key = format!(
            "{}.{}",
            self.interner.resolve(owner),
            self.interner.resolve(method)
        );
        let key = self.interner.lookup(&key)?;
        self.typed.families.get(&key).cloned()
    }

    /// `base.method(args…)`: a method, a function of a module, a stage of a pipeline, or a free
    /// function whose first argument is `base`. `free` is what such a function is called.
    pub(super) fn check_member_call(
        &mut self,
        base: &Expr,
        (method, free): (SymId, SymId),
        args: &[Expr],
        span: Span,
    ) -> TypeId {
        let name = self.interner.resolve(method).to_string();
        let mut site = Site {
            receiver: None,
            args,
            tested: false,
            span,
        };
        if let Some(owner) = self.named_owner(base) {
            // `User.new(…)`; the receiver of a method can be passed as an argument.
            if let Some(family) = self.method_family(owner, method) {
                return self.check_family(method, &family, site);
            }
        }
        let ty = self.check_expr(base, None);
        if matches!(self.kind(ty), TypeKind::Module { .. }) {
            return self.check_module_call(method, &name, site);
        }
        site.receiver = Some((base, ty));
        self.check_routes(&name, args);
        let owner = self.owner_of(ty);
        if let Some(family) = owner.and_then(|owner| self.method_family(owner, method)) {
            let ty = self.check_family(method, &family, site);
            self.check_sent(&name, args);
            return ty;
        }
        if let Some(promised) = self.promised_method(ty, method) {
            return self.check_family(method, &[promised], site);
        }
        self.note_stranger(base, ty, method);
        if name == "len" && args.is_empty() {
            return self.check_len(base, ty);
        }
        if is_pipeline_builtin(&name) {
            // `3.max(4)` is the function `max`, if the file has one.
            let family = self.typed.families.get(&free).cloned();
            let family = family.filter(|family| {
                let mut takes = family.iter().map(|f| f.params.len());
                takes.any(|count| count == site.count())
            });
            return match family {
                Some(family) if self.has_no_elements(ty) => {
                    self.mark_used(free);
                    self.check_family(method, &family, site)
                }
                _ => self.check_stage(&name, base, ty, args, span),
            };
        }
        let family = self.typed.families.get(&free).cloned();
        if family.is_some() {
            // `x.sqrt()` uses the import of `sqrt`.
            self.mark_used(free);
        }
        // A function that does not take this many arguments is another one's namesake.
        let count = site.count();
        let collection = self
            .collection_owner(ty, method)
            .and_then(|(owner, inner)| Some((inner, self.method_family(owner, method)?)));
        if let Some(family) = &family
            && family.iter().any(|f| {
                f.params.len() == count
                    && (collection.is_none() || self.fit(ty, f.params[0].1) == Fit::Yes)
            })
        {
            // A receiver of unknown type may be an array when it is not what the function takes.
            let one_kind = |f: &FunctionInfo| {
                let ty = f.params[0].1;
                self.is_numeric(ty) || matches!(self.kind(ty), TypeKind::Str | TypeKind::Bool)
            };
            if !self.is_known(ty)
                && family.iter().all(one_kind)
                && self.is_collection_method(method, count)
            {
                self.check_open_args(&name, args);
                return self.builtin("_");
            }
            let others = self.methods_of_open(ty, method, count, site.span);
            site.tested = !others.is_empty();
            let result = self.check_family(method, family, site);
            self.note_open_call(args, &others);
            let same = others.iter().all(|other| self.result_of(other) == result);
            return if same { result } else { self.builtin("_") };
        }
        if let Some((inner, family)) = collection {
            self.reject_absent(base, ty);
            site.receiver = Some((base, inner));
            return self.check_collection_method(&name, inner, method, &family[0], site);
        }
        // It takes such a value, but not this many arguments.
        if self.is_known(ty)
            && let Some(family) = family.filter(|family| {
                let mut firsts = family.iter().filter_map(|f| f.params.first());
                firsts
                    .any(|(_, first, _)| self.is_known(*first) && self.fit(ty, *first) == Fit::Yes)
            })
        {
            return self.check_family(method, &family, site);
        }
        self.check_open_args(&name, args);
        let others = self.methods_of_open(ty, method, count, span);
        self.note_open_call(args, &others);
        if self.owner_inside(ty, method) {
            self.reject_absent(base, ty);
            return self.builtin("_");
        }
        let lacks = self.lacks_method(ty, method);
        let nobody_has = self.is_known(ty) && !self.methods.contains(&method);
        if (lacks || nobody_has) && self.report_hidden(free, span) {
            return self.builtin("_");
        }
        if lacks {
            self.report_no_method(ty, method, span);
            return self.builtin("_");
        }
        if matches!(name.as_str(), "to_int" | "to_float") && args.is_empty() {
            return self.check_conversion(&name, ty, span);
        }
        self.builtin_method(&name, base, ty, args.len(), span)
    }

    /// The methods that `x.method(…)` may call, if nothing is known about `x`. A method of its own
    /// comes before a function of that name.
    fn methods_of_open(
        &self,
        ty: TypeId,
        method: SymId,
        count: usize,
        at: Span,
    ) -> Vec<FunctionInfo> {
        if self.is_known(ty) || !self.methods.contains(&method) {
            return Vec::new();
        }
        let name = format!(".{}", self.interner.resolve(method));
        let of_types = self.typed.families.iter().filter(|(key, _)| {
            let owner = self.interner.resolve(**key).strip_suffix(&name);
            owner.is_some_and(|owner| !owner.starts_with("__"))
        });
        let methods = of_types.flat_map(|(_, family)| family);
        // A private one of another file is not called.
        let reachable =
            |f: &FunctionInfo| !f.private || self.in_test || Self::is_in(f.span.file_index(), at);
        let methods = methods.filter(|f| f.params.len() == count && reachable(f));
        methods.cloned().collect()
    }

    /// One of `methods` may get the arguments, and leave something else in an `@` place than what
    /// is declared there.
    fn note_open_call(&mut self, args: &[Expr], methods: &[FunctionInfo]) {
        for (at, arg) in args.iter().enumerate() {
            let Expr::Unary {
                op: UnOp::MutRef,
                expr,
                ..
            } = arg
            else {
                continue;
            };
            let local = match expr.as_ref() {
                Expr::Ident(name, _) => self.find_binding(*name),
                _ => None,
            };
            let place = match &local {
                Some(local) => Some(local.ty),
                None => self.place_type(expr),
            };
            let Some(place) = place else { continue };
            let mut params = methods.iter().filter_map(|f| f.params.get(at + 1));
            let keeps =
                |param| self.fit(param, place) == Fit::Yes && self.shape_known(param, place);
            if params.any(|(_, param, changes)| *changes && !keeps(*param)) {
                let any = self.builtin("_");
                self.note_handed_back(arg, place, any, local.map(|local| local.span));
            }
        }
    }

    /// `x.to_int()` and `x.to_float()` convert numbers.
    fn check_conversion(&mut self, name: &str, ty: TypeId, span: Span) -> TypeId {
        let result = self.builtin(if name == "to_int" { "i64" } else { "f64" });
        let number = self.is_numeric(ty) || matches!(self.kind(ty), TypeKind::Bool);
        if self.is_known(ty) && !number {
            let (on, help) = match self.kind(ty) {
                TypeKind::Str => (
                    "a text".to_string(),
                    match name {
                        "to_int" => "read the number with `parse_int(text)` from `std.core.str`",
                        _ => "read the number with `to_f64(text)` from `std.core.str`",
                    },
                ),
                _ => (
                    format!("`{}`", self.type_name(ty)),
                    "only numbers are converted to numbers",
                ),
            };
            let message = format!("no method `{name}` on {on}");
            self.report_type(span, err::E0101, message, help);
        }
        result
    }

    /// The arguments of a method whose receiver may be a list.
    fn check_open_args(&mut self, name: &str, args: &[Expr]) {
        if let [step] = args
            && LIST_STEPS.contains(&name)
            && self.is_step(step)
        {
            let any = self.builtin("_");
            let function = TypeKind::Func {
                params: vec![any],
                ret: any,
            };
            let function = self.typed.types.alloc_type(function);
            let _ = self.check_expr(step, Some(function));
            return;
        }
        self.check_args(args);
    }

    fn is_collection_method(&mut self, method: SymId, count: usize) -> bool {
        ["__Array", "__Map"].into_iter().any(|owner| {
            let owner = self.interner.intern(owner);
            self.method_family(owner, method)
                .is_some_and(|family| family[0].params.len() == count)
        })
    }

    /// The type in `stdlib/core/list.sr` that has the methods of an array or a map, and `ty`
    /// without `?` or `!`. A record's own field comes first.
    fn collection_owner(&mut self, ty: TypeId, method: SymId) -> Option<(SymId, TypeId)> {
        let owner = match self.kind(ty) {
            TypeKind::Array(_) => "__Array",
            TypeKind::Map { .. } => "__Map",
            TypeKind::Struct { name, fields, .. }
                if self.is_anonymous(*name) && !fields.iter().any(|f| f.name == method) =>
            {
                "__Map"
            }
            TypeKind::Optional(inner) | TypeKind::Error(inner) => {
                return self.collection_owner(*inner, method);
            }
            _ => return None,
        };
        Some((self.interner.intern(owner), ty))
    }

    /// `xs.push(v)`: the declaration in `list.sr` takes anything, the array only its elements.
    fn check_collection_method(
        &mut self,
        name: &str,
        ty: TypeId,
        method: SymId,
        declared: &FunctionInfo,
        site: Site,
    ) -> TypeId {
        let mut info = declared.clone();
        let elem = match *self.kind(ty) {
            TypeKind::Array(elem) => elem,
            TypeKind::Map { value, .. } => value,
            _ => self.builtin("_"),
        };
        let is_map = !matches!(self.kind(ty), TypeKind::Array(_));
        let function = |checker: &mut Self, count: usize, ret: &str| {
            let ret = checker.builtin(ret);
            let params = vec![elem; count];
            checker
                .typed
                .types
                .alloc_type(TypeKind::Func { params, ret })
        };
        if LIST_STEPS.contains(&name)
            && let [step] = site.args
            && self.is_step(step)
        {
            self.typed.steps.insert(span_key(step.span()));
        }
        if matches!(name, "sort" | "sorted" | "binary_search") {
            self.need(elem, "Ord", site.span);
        }
        match name {
            "push" => info.params[1].1 = elem,
            "contains" | "index_of" | "binary_search" => info.params[1].1 = self.plain(elem),
            "insert" => info.params[2].1 = elem,
            "extend" => info.params[1].1 = ty,
            "min_by" | "max_by" | "flat_map" => info.params[1].1 = function(self, 1, "_"),
            name if LIST_STEPS.contains(&name) => info.params[1].1 = function(self, 1, "bool"),
            "sort_by" | "sorted_by" => info.params[1].1 = function(self, 2, "bool"),
            _ => {}
        }
        self.record_callee(&info, &site);
        let result = self.check_family(method, &[info], site);
        match name {
            "pop" | "first" | "last" | "find" | "min_by" | "max_by" if self.is_known(elem) => {
                match self.kind(elem) {
                    TypeKind::Optional(_) => elem,
                    _ => self.typed.types.alloc_type(TypeKind::Optional(elem)),
                }
            }
            "remove" if is_map && self.is_known(elem) => {
                self.typed.types.alloc_type(TypeKind::Optional(elem))
            }
            "remove" => elem,
            "keys" if is_map => {
                let key = self.builtin("str");
                self.typed.types.alloc_type(TypeKind::Array(key))
            }
            "values" if is_map => self.typed.types.alloc_type(TypeKind::Array(elem)),
            "take" | "skip" | "take_while" | "skip_while" | "sorted" | "sorted_by" | "reversed"
            | "unique" => ty,
            "chunks" | "windows" => self.typed.types.alloc_type(TypeKind::Array(ty)),
            "flat" => elem,
            "keys" | "values" | "zip" | "flat_map" => {
                let any = self.builtin("_");
                self.typed.types.alloc_type(TypeKind::Array(any))
            }
            _ => result,
        }
    }

    /// The method as the traits describe it that a value of type `ty` is known to have.
    /// Nothing says here which type `value` has, and some type has a private `method` in another
    /// file: that one is not meant.
    fn note_stranger(&mut self, value: &Expr, ty: TypeId, method: SymId) {
        if !self.in_test
            && matches!(self.kind(ty), TypeKind::Infer | TypeKind::Named(_))
            && let Some(files) = self.private_methods.get(&method)
            && files.iter().any(|file| !Self::is_in(*file, value.span()))
        {
            self.typed.strangers.insert(span_key(value.span()));
        }
    }

    pub(super) fn promised_method(&self, ty: TypeId, method: SymId) -> Option<FunctionInfo> {
        let bounds = match self.kind(ty) {
            TypeKind::TraitBound { name } => std::slice::from_ref(name),
            _ => self.bounds.get(&ty)?,
        };
        let mut found = bounds.iter().map(|bound| (*bound, method));
        let mut found = found.find_map(|m| self.trait_methods.get(&m).cloned())?;
        // What changes in the value stays a value of its own type.
        if let Some((_, receiver, _)) = found.params.first_mut() {
            *receiver = ty;
        }
        Some(found)
    }

    /// Is `name` a method of other types only? The caller has looked for it on `ty` itself.
    fn lacks_method(&self, ty: TypeId, name: SymId) -> bool {
        let holds_function = matches!(self.kind(ty), TypeKind::Struct { fields, .. }
            if fields.iter().any(|f| f.name == name));
        if self.is_stand_in(ty) {
            let label = self.interner.resolve(name);
            let declared = super_core::traits::CORE_TRAITS
                .iter()
                .any(|t| t.methods.iter().any(|m| m.name == label) && self.may(ty, t.name));
            return !declared && !is_builtin_name(label);
        }
        let promises = matches!(self.kind(ty), TypeKind::TraitBound { .. });
        self.is_known(ty)
            && !holds_function
            && !is_builtin_name(self.interner.resolve(name))
            && (promises || self.methods.contains(&name))
    }

    fn report_no_method(&mut self, ty: TypeId, method: SymId, span: Span) {
        let method = self.interner.resolve(method).to_string();
        let on = match self.kind(ty) {
            TypeKind::Array(_) => "an array".to_string(),
            TypeKind::Map { .. } => "a map".to_string(),
            TypeKind::TraitBound { .. } | TypeKind::Infer => {
                return self.report_not_promised(ty, &method, span);
            }
            _ => format!("`{}`", self.type_name(ty)),
        };
        self.report_type(
            span,
            err::E0101,
            format!("no method `{method}` on {on}"),
            format!("other types declare `{method}`; check the receiver, or import a function `{method}` that takes it"),
        );
    }

    /// `x.what` where `x: Trait`: only the methods of the trait are known to be there.
    pub(super) fn report_not_promised(&mut self, ty: TypeId, what: &str, span: Span) {
        let bound = self.type_name(ty);
        self.report_type(
            span,
            err::E0101,
            format!("`{bound}` does not promise `{what}`"),
            match self.is_stand_in(ty) {
                true => match bound.rsplit_once('.') {
                    // `C.Item`, which a trait declares.
                    Some((_, item)) => format!("write `{item}: type + Name` in the trait, where `Name` is a trait with `{what}`"),
                    None => format!("write `{bound}: Name`, where `Name` is a trait with `{what}`"),
                },
                false => {
                    format!("add `{what}` to the trait as a method, or take the type that has it")
                }
            },
        );
    }

    /// Is `ty` an optional or fallible value whose type has the method?
    fn owner_inside(&mut self, ty: TypeId, method: SymId) -> bool {
        match *self.kind(ty) {
            TypeKind::Optional(inner) | TypeKind::Error(inner) => {
                self.receiver_defines_method(inner, method) || self.owner_inside(inner, method)
            }
            _ => false,
        }
    }

    /// `x.f` and `x[i]` need `x` itself, not `x` or `none`.
    /// The name of a struct or sum type.
    pub(super) fn owner_of(&self, ty: TypeId) -> Option<SymId> {
        match *self.kind(ty) {
            TypeKind::Struct { name, .. } | TypeKind::Sum { name, .. } => Some(name),
            _ => None,
        }
    }

    /// The length of a list, a text, a map or a record.
    fn check_len(&mut self, value: &Expr, ty: TypeId) -> TypeId {
        self.reject_absent(value, ty);
        let none = match self.kind(ty) {
            TypeKind::Struct { name, .. } => !self.is_anonymous(*name),
            TypeKind::Sum { .. } | TypeKind::Bool | TypeKind::Duration => true,
            _ if self.is_stand_in(ty) => {
                let len = self.interner.intern("len");
                let bounds = self.bounds.get(&ty).into_iter().flatten();
                let mut promised = bounds.map(|bound| (*bound, len));
                !promised.any(|m| self.trait_methods.contains_key(&m))
            }
            _ => self.is_numeric(ty),
        };
        if none {
            let shown = self.type_name(ty);
            self.report_type(
                value.span(),
                err::E0103,
                format!("`{shown}` has no `len`"),
                "lists, texts, maps and records have a length; a type gets one with `len(self) : i64`",
            );
        }
        self.builtin("i64")
    }

    pub(super) fn reject_absent(&mut self, base: &Expr, ty: TypeId) {
        if let TypeKind::Optional(inner) | TypeKind::Error(inner) = *self.kind(ty) {
            self.expect(ty, inner, base.span());
        }
    }

    fn check_module_call(&mut self, method: SymId, name: &str, site: Site) -> TypeId {
        if let Some(family) = self.typed.families.get(&method).cloned() {
            let free: Vec<_> = family.into_iter().filter(|f| f.owner.is_none()).collect();
            if !free.is_empty() {
                return self.check_family(method, &free, site);
            }
        }
        self.check_args(site.args);
        self.check_sent(name, site.args);
        match name {
            "sys_arr_len" => self.builtin("i64"),
            _ => self.builtin("_"),
        }
    }

    /// A value sent over a channel leaves the scope that owns it.
    fn check_sent(&mut self, name: &str, args: &[Expr]) {
        if matches!(name, "send" | "try_send") {
            for arg in args {
                self.check_root_escape(arg, arg.span());
            }
        }
    }

    /// What runs for each element: an expression, or a function that gets `takes`.
    fn check_step(&mut self, step: &Expr, takes: &[TypeId], want: Option<TypeId>) -> TypeId {
        if !crate::walk::may_be_function(step) {
            return self.check_expr(step, want);
        }
        self.check_named_element(step);
        let unknown = self.builtin("_");
        let hint = TypeKind::Func {
            params: takes.to_vec(),
            ret: unknown,
        };
        let hint = matches!(step, Expr::Lambda { .. }).then(|| self.typed.types.alloc_type(hint));
        let ty = self.check_expr(step, hint);
        let at = step.span();
        let ty = match self.kind(ty).clone() {
            TypeKind::Func { params, ret } => {
                if params.len() == takes.len() {
                    let mut tests = Vec::with_capacity(params.len());
                    for (got, want) in takes.iter().zip(params) {
                        self.expect(*got, want, at);
                        tests.push(self.test_of(*got, want));
                    }
                    super::merge_tests(&mut self.typed.taken_by_step, span_key(at), tests);
                } else {
                    self.report_count("this function", &[takes.len()], params.len(), at);
                }
                ret
            }
            _ => ty,
        };
        match want {
            Some(want) => self.expect(ty, want, at),
            None => ty,
        }
    }

    /// `words.any(|w| => it.starts_with(w))`: inside the step `it` is the element, and that is
    /// `w` already. Whoever writes this means an `it` from outside.
    fn check_named_element(&mut self, step: &Expr) {
        let Expr::Lambda { params, body, .. } = step else {
            return;
        };
        let it = self.interner.intern("it");
        let Some(named) = params.iter().map(|p| p.name).find(|name| *name != it) else {
            return;
        };
        let body = match body.as_ref() {
            FnBody::Expr(value) => value.clone(),
            FnBody::Block(block) => Expr::Block(block.clone()),
        };
        if params.iter().any(|p| p.name == it) || !self.names_element(&body) {
            return;
        }
        let named = super_core::names::plain(self.interner.resolve(named)).into_owned();
        self.report_type(
            step.span(),
            err::E0201,
            format!("`it` is the element here, which this function calls `{named}`"),
            "write the element by its name, and give an `it` from outside a name first: `outer = it`",
        );
    }

    /// `xs.reduce(start, acc + it)`: the result is `acc` for the next element.
    fn check_reduce(&mut self, elem: TypeId, args: &[Expr], span: Span) -> TypeId {
        let unknown = self.builtin("_");
        let [start, step] = args else {
            self.report_count("`reduce`", &[2], args.len(), span);
            return unknown;
        };
        let first = self.check_expr(start, None);
        // `acc` may start as `0` and go on as a float.
        let acc_ty = if first == elem { first } else { unknown };
        self.push_scope();
        let int = self.builtin("i64");
        let result = super_core::names::result_so_far(matches!(step, Expr::Lambda { .. }));
        for (name, ty) in [(&*result, acc_ty), ("it", elem), ("index", int)] {
            let name = self.interner.intern(name);
            self.bind(name, ty, false, span);
        }
        let ty = self.check_step(step, &[acc_ty, elem], None);
        self.pop_scope();
        if self.is_known(acc_ty) {
            self.expect(ty, acc_ty, step.span());
        }
        acc_ty
    }

    /// `xs.keep(it > 0)`: the argument runs once per element, with `it` and `index`.
    fn check_stage(
        &mut self,
        name: &str,
        base: &Expr,
        ty: TypeId,
        args: &[Expr],
        span: Span,
    ) -> TypeId {
        self.reject_absent(base, ty);
        let unknown = self.builtin("_");
        let int = self.builtin("i64");
        let elem = match *self.kind(ty) {
            TypeKind::Array(elem) => elem,
            TypeKind::Str => ty,
            // Maps and records are looped over by key.
            TypeKind::Map { .. } => self.builtin("str"),
            TypeKind::Struct { name, .. } if self.is_anonymous(name) => self.builtin("str"),
            _ => self.made_by_next(ty).unwrap_or(unknown),
        };
        if matches!(
            name,
            "send" | "try_send" | "recv" | "try_recv" | "close" | "load"
        ) {
            let item = match *self.kind(ty) {
                TypeKind::Chan(item) | TypeKind::Shared(item) => item,
                _ => unknown,
            };
            for arg in args {
                let want = matches!(name, "send" | "try_send").then_some(item);
                let _ = self.check_expr(arg, want);
            }
            self.check_sent(name, args);
            return match name {
                // Whether there was room.
                "try_send" => self.builtin("bool"),
                // A closed channel gives `none`, and `try_recv` an empty one too.
                "recv" | "try_recv" if self.is_known(item) => {
                    let message = self.typed.types.alloc_type(TypeKind::Optional(item));
                    // Code that knows nothing about the channel may have sent something else.
                    if let Some(test) = self.test_of(unknown, message) {
                        note(&mut self.typed.results, span_key(span), test);
                    }
                    message
                }
                "recv" | "try_recv" | "load" => item,
                _ => unknown,
            };
        }
        if matches!(name, "reduce" | "par_reduce") {
            return self.check_reduce(elem, args, span);
        }
        let nothing_there = self.has_no_elements(ty);
        if nothing_there {
            self.report_not_iterable(ty, base.span());
        }
        let takes: &[usize] = match name {
            "map" | "keep" | "group_by" => &[1],
            "any" | "all" => &[0, 1],
            _ => &[0],
        };
        if self.is_known(ty) && !nothing_there && !takes.contains(&args.len()) {
            self.report_count(&format!("`{name}`"), takes, args.len(), span);
        }
        self.push_scope();
        let it = self.interner.intern("it");
        let index = self.interner.intern("index");
        self.bind(it, elem, false, span);
        self.bind(index, int, false, span);
        let condition = matches!(name, "keep" | "any" | "all");
        let bool_t = self.builtin("bool");
        let mut arg_ty = None;
        for arg in args {
            let want = condition.then_some(bool_t);
            arg_ty = Some(self.check_step(arg, &[elem], want));
        }
        // `users.keep(it != none)` holds only what is there.
        let kept = match (name, args) {
            ("keep", [test]) => {
                self.assume(test, true);
                self.find_local(it).map(|local| local.ty)
            }
            _ => None,
        };
        self.pop_scope();
        match name {
            "keep" if matches!(self.kind(ty), TypeKind::Array(_)) => match kept {
                Some(kept) if kept != elem => self.typed.types.alloc_type(TypeKind::Array(kept)),
                _ => ty,
            },
            "map" => match arg_ty {
                Some(item) => self.typed.types.alloc_type(TypeKind::Array(item)),
                None => unknown,
            },
            "any" | "all" => bool_t,
            "sum" | "product" | "min" | "max" | "par_sum" | "par_product" | "par_min"
            | "par_max" => {
                let item = arg_ty.unwrap_or(elem);
                match name.trim_start_matches("par_") {
                    "sum" => self.need(item, "Add", span),
                    "product" => self.need(item, "Mul", span),
                    _ => self.need(item, "Ord", span),
                }
                let adds = matches!(name.trim_start_matches("par_"), "sum" | "product");
                if adds && !self.check_adds(name, item, span) {
                    return unknown;
                }
                match self.kind(item) {
                    // The sum of months is no month.
                    _ if self.is_numeric(item) || matches!(self.kind(item), TypeKind::Duration) => {
                        match adds {
                            true => self.plain(item),
                            false => item,
                        }
                    }
                    // A type that adds in its own way has no value for the sum of nothing.
                    TypeKind::Struct { .. } | TypeKind::Sum { .. } if adds => {
                        self.typed.types.alloc_type(TypeKind::Optional(item))
                    }
                    _ => unknown,
                }
            }
            "mean" | "variance" | "par_mean" | "par_variance" => self.builtin("f64"),
            _ => unknown,
        }
    }

    /// `xs.sum()` and `xs.product()` are for numbers, and for types that say how. Durations add up.
    fn check_adds(&mut self, name: &str, item: TypeId, span: Span) -> bool {
        let sum = name.ends_with("sum");
        let (method, core) = if sum { ("add", "Add") } else { ("mul", "Mul") };
        let (fine, help) = match *self.kind(item) {
            _ if !self.is_known(item) || self.is_numeric(item) => (true, String::new()),
            TypeKind::Struct { name, .. } | TypeKind::Sum { name, .. } => (
                self.method_result(name, method).is_some(),
                format!("give the type a `{method}` method (trait `{core}`)"),
            ),
            TypeKind::Duration => (name == "sum", "add durations with `sum`".into()),
            TypeKind::Bool => (false, "count them with `xs.keep(it).len()`".into()),
            TypeKind::Str => (false, "put texts together with `xs.join(\"\")`".into()),
            _ => (false, "only numbers add up".into()),
        };
        if !fine {
            let on = self.type_name(item);
            let message = format!("`{name}` has no meaning for values of type `{on}`");
            self.report_type(span, err::E0201, message, help);
        }
        fine
    }

    /// Functions that need no import: `print(x)`, `round(x, 2)`, `clone(x)`.
    fn builtin_call(&mut self, name: SymId, args: &[Expr], span: Span) -> TypeId {
        let name = self.interner.resolve(name).to_string();
        let first = args
            .first()
            .and_then(|a| self.typed.expr_types.get(&span_key(a.span())).copied());
        let takes: &[usize] = match name.as_str() {
            "print" | "println" => &[0, 1],
            "assert_eq" => &[2],
            _ => &[args.len()],
        };
        if takes == [0, 1] && args.len() > 1 {
            self.report_type(
                span,
                err::E0201,
                format!("`{name}` takes one value, found {}", args.len()),
                "put the values in one text, as in `\"{a} {b}\"`",
            );
        } else if !takes.contains(&args.len()) {
            self.report_count(&format!("`{name}`"), takes, args.len(), span);
        }
        if let ("len", [value], Some(ty)) = (name.as_str(), args, first) {
            // A type's own `len` answers for it.
            let method = self.interner.intern("len");
            let owner = self.owner_of(ty);
            if let Some(family) = owner.and_then(|owner| self.method_family(owner, method)) {
                let site = Site {
                    receiver: Some((value, ty)),
                    args: &[],
                    tested: false,
                    span,
                };
                return self.check_family(method, &family, site);
            }
            self.note_stranger(value, ty, method);
            return self.check_len(value, ty);
        }
        match name.as_str() {
            "print" | "println" | "assert_eq" => self.void(),
            "len" => self.builtin("i64"),
            _ => match (args, first) {
                ([value, rest @ ..], Some(ty)) => {
                    self.builtin_method(&name, value, ty, rest.len(), span)
                }
                _ => self.builtin("_"),
            },
        }
    }

    /// A value of which it is clear that no pipeline can go through it.
    fn has_no_elements(&mut self, ty: TypeId) -> bool {
        match *self.kind(ty) {
            TypeKind::Bool | TypeKind::Void | TypeKind::Func { .. } | TypeKind::Duration => true,
            TypeKind::Struct { name, .. } if self.is_anonymous(name) => false,
            TypeKind::Struct { .. } | TypeKind::Sum { .. } => self.made_by_next(ty).is_none(),
            _ => self.is_numeric(ty),
        }
    }

    /// Methods that every value has, and those of numbers. `found` arguments follow the receiver.
    fn builtin_method(
        &mut self,
        name: &str,
        value: &Expr,
        receiver: TypeId,
        found: usize,
        span: Span,
    ) -> TypeId {
        let takes: &[usize] = match name {
            "display" | "to_str" | "debug" | "hash" | "clone" | "abs" => &[0],
            "eq" | "cmp" => &[1],
            "round" => &[0, 1],
            _ => return self.builtin("_"),
        };
        if !takes.contains(&found) {
            self.report_count(&format!("`{name}`"), takes, found, span);
        }
        if matches!(name, "round" | "abs") {
            self.reject_absent(value, receiver);
            let spans_time = name == "abs" && matches!(self.kind(receiver), TypeKind::Duration);
            let open = !self.is_known(receiver)
                || self.is_stand_in(receiver)
                || matches!(
                    self.kind(receiver),
                    TypeKind::Optional(_) | TypeKind::Error(_) | TypeKind::Shared(_)
                );
            if !open && !spans_time && !self.is_numeric(receiver) {
                let shown = self.type_name(receiver);
                self.report_type(
                    value.span(),
                    err::E0103,
                    format!("`{shown}` has no `{name}`"),
                    format!("`{name}` is for numbers; read one out of a text with `to_int` or `to_float`"),
                );
                return self.builtin("_");
            }
        }
        match name {
            "display" | "to_str" | "debug" => self.builtin("str"),
            "hash" | "cmp" => self.builtin("i64"),
            "eq" => self.builtin("bool"),
            "clone" => receiver,
            "round" | "abs" if self.is_numeric(receiver) => receiver,
            "abs" if matches!(self.kind(receiver), TypeKind::Duration) => receiver,
            _ => self.builtin("_"),
        }
    }
}
