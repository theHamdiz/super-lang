//! Types of operators, conditions and indexing.

use super::calls::Site;
use super::fit::{Fit, written_number};
use super::*;

impl SemanticAnalyzer<'_> {
    /// `if`, `while`, `ensure`, a guard, or an operand of `&&`, `||` and `!`.
    pub(super) fn check_condition(&mut self, cond: &Expr) {
        let bool_t = self.builtin("bool");
        let _ = self.check_expr(cond, Some(bool_t));
    }

    pub(super) fn check_binary(
        &mut self,
        op: BinOp,
        left: &Expr,
        right: &Expr,
        span: Span,
    ) -> TypeId {
        if matches!(op, BinOp::And | BinOp::Or) {
            self.check_condition(left);
            self.assuming(left, op == BinOp::And, |s| s.check_condition(right));
            return self.builtin("bool");
        }
        if self.is_bare_case(left) && !self.is_bare_case(right) {
            let rt = self.check_expr(right, None);
            let lt = self.check_expr(left, Some(rt));
            return self.binary_type(op, (left, lt), (right, rt), span);
        }
        let lt = self.check_expr(left, None);
        // `v + .{x: 1.0}`, `tree == Tree.Empty`: the literal takes its type from the other side.
        let literal = matches!(right, Expr::InferredStruct { .. }) || self.is_bare_case(right);
        let hint = literal.then_some(lt);
        let rt = self.check_expr(right, hint);
        self.binary_type(op, (left, lt), (right, rt), span)
    }

    /// Is `e` a case such as `Tree.Empty`, where `Tree` is generic and nothing says for which
    /// type?
    pub(super) fn is_bare_case(&self, e: &Expr) -> bool {
        matches!(e, Expr::NamedVariant { sum, .. } if self.generics.is_pattern(*sum))
    }

    fn binary_type(
        &mut self,
        op: BinOp,
        (left, lt): (&Expr, TypeId),
        (right, rt): (&Expr, TypeId),
        span: Span,
    ) -> TypeId {
        match op {
            BinOp::Eq | BinOp::Ne => {
                let absent = [(left, lt), (right, rt)];
                let absent = absent.map(|(e, ty)| (matches!(e, Expr::None(_)), e, ty));
                if let [(true, ..), (_, e, ty)] | [(_, e, ty), (true, ..)] = absent {
                    self.check_may_be_absent(e, ty);
                } else if self.fit(lt, rt) == Fit::No && self.fit(rt, lt) == Fit::No {
                    self.report_mismatch(rt, lt, right.span());
                }
                self.builtin("bool")
            }
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                if self.operands(left, lt, right, rt).is_some() {
                    self.check_ordered(left, lt);
                }
                self.builtin("bool")
            }
            _ => {
                let ty = self.arithmetic(op, (left, lt), (right, rt), span);
                if !self.is_known(ty) && (self.is_fraction(left, lt) || self.is_fraction(right, rt))
                {
                    self.fractions.insert(span_key(span));
                }
                ty
            }
        }
    }

    /// `e` is compared with `none`: can it ever be that?
    fn check_may_be_absent(&mut self, e: &Expr, ty: TypeId) {
        let present = match self.kind(ty) {
            TypeKind::Optional(_) | TypeKind::Error(_) => false,
            _ => self.is_known(ty) && !matches!(e, Expr::None(_)),
        };
        if present {
            let name = self.type_name(ty);
            self.report_type(
                e.span(),
                err::E0201,
                format!("a value of type `{name}` is never `none`"),
                "only a `T?` can be absent: compare with a value of the type instead",
            );
        }
    }

    /// Is `e` a float, or arithmetic of a float with an unknown value? The latter may still be a
    /// struct with its own operators, but never an integer.
    fn is_fraction(&self, e: &Expr, ty: TypeId) -> bool {
        matches!(self.kind(ty), TypeKind::F32 | TypeKind::F64)
            || self.fractions.contains(&span_key(e.span()))
    }

    /// `<` and its kin on structs need the `cmp` of `Ord`; maps, functions and handles have no
    /// order at all.
    fn check_ordered(&mut self, left: &Expr, ty: TypeId) {
        let ordered = match *self.kind(ty) {
            TypeKind::Struct { name, .. } => self.method_result(name, "cmp").is_some(),
            TypeKind::Sum { name, .. } => {
                self.has_tag_value(ty) || self.method_result(name, "cmp").is_some()
            }
            TypeKind::Map { .. }
            | TypeKind::Func { .. }
            | TypeKind::Chan(_)
            | TypeKind::Task(_)
            | TypeKind::Shared(_) => false,
            TypeKind::Infer => self.may(ty, "Ord"),
            _ => true,
        };
        if !ordered {
            let name = self.type_name(ty);
            self.report_type(
                left.span(),
                err::E0201,
                format!("values of type `{name}` have no order"),
                match self.is_stand_in(ty) {
                    true => "declare that it has one, as in `T: Ord`",
                    false => {
                        "compare a field instead, or give a struct a `cmp` method (trait `Ord`)"
                    }
                },
            );
        }
    }

    /// Does the parameter `T` of a generic function declare the trait? Other types may.
    pub(super) fn may(&self, ty: TypeId, core: &str) -> bool {
        self.bounds.get(&ty).is_none_or(|bounds| {
            let label =
                |name: &SymId| super_core::names::plain(self.interner.resolve(*name)) == core;
            bounds.iter().any(label)
        })
    }

    fn help_to_bound(&self, name: &str, wants: &str) -> String {
        match name.rsplit_once('.') {
            // `C.Item`, which a trait declares.
            Some((_, item)) => format!("ask for it in the trait: `{item}: type + {wants}`"),
            None => format!("declare that they do, as in `{name}: {wants}`"),
        }
    }

    /// The type parameter `ty` has to declare the trait for what is done with its values.
    pub(super) fn need(&mut self, ty: TypeId, core: &str, span: Span) {
        if !self.may(ty, core) {
            let name = self.type_name(ty);
            let message = match core {
                "Ord" => format!("values of type `{name}` have no order"),
                "Add" => format!("values of type `{name}` have no `+`"),
                "Neg" => format!("values of type `{name}` have no `-` in front"),
                "Iter" => format!("values of type `{name}` cannot be looped over"),
                "Index" => format!("values of type `{name}` have no elements"),
                _ => format!("values of type `{name}` have no `*`"),
            };
            let help = self.help_to_bound(&name, core);
            self.report_type(span, err::E0201, message, help);
        }
    }

    /// Both sides are present and of one kind. `None` once an error is reported.
    fn operands(&mut self, left: &Expr, lt: TypeId, right: &Expr, rt: TypeId) -> Option<()> {
        for (ty, operand) in [(lt, left), (rt, right)] {
            if let TypeKind::Optional(inner) | TypeKind::Error(inner) = *self.kind(ty) {
                self.expect(ty, inner, operand.span());
                return None;
            }
        }
        if self.fit(rt, lt) == Fit::Yes || self.fit(lt, rt) == Fit::Yes {
            return Some(());
        }
        self.report_mismatch(rt, lt, right.span());
        None
    }

    pub(super) fn arithmetic(
        &mut self,
        op: BinOp,
        (left, lt): (&Expr, TypeId),
        (right, rt): (&Expr, TypeId),
        span: Span,
    ) -> TypeId {
        let unknown = self.builtin("_");
        for (ty, operand) in [(lt, left), (rt, right)] {
            self.reject_function_operand(ty, operand);
        }
        if self.is_stand_in(lt) {
            let (sign, Some(needs)) = operator(op) else {
                // Only integers have them, and `T` may be anything.
                let int = self.builtin("i64");
                self.report_mismatch(lt, int, left.span());
                return unknown;
            };
            if !self.may(lt, needs) {
                let name = self.type_name(lt);
                self.report_type(
                    left.span(),
                    err::E0201,
                    format!("values of type `{name}` have no `{sign}`"),
                    self.help_to_bound(&name, needs),
                );
                return unknown;
            }
            // A struct says itself what its operators take and give; numbers give numbers.
            return if rt == lt { lt } else { unknown };
        }
        if let TypeKind::Struct { name, .. } | TypeKind::Sum { name, .. } = *self.kind(lt) {
            if let Some(ty) = self.operator_method(op, name, (left, lt), (right, rt), span) {
                return ty;
            }
            if matches!(self.kind(lt), TypeKind::Struct { .. }) {
                let (sign, of) = operator(op);
                let name = self.type_name(lt);
                self.report_type(
                    left.span(),
                    err::E0201,
                    format!("values of type `{name}` have no `{sign}`"),
                    match of {
                        Some(of) => {
                            format!("compute with a field, or give the type the trait `{of}`")
                        }
                        None => "compute with a field".to_owned(),
                    },
                );
                return unknown;
            }
        }
        let has_operators = |ty| {
            matches!(
                self.kind(ty),
                TypeKind::Struct { .. } | TypeKind::Sum { .. }
            )
        };
        if !self.is_known(lt) && operator(op).1.is_some() && has_operators(rt) {
            // The value on the left may have an operator that takes the one on the right.
            return unknown;
        }
        if let Some(ty) = self.with_duration(op, lt, rt) {
            return ty;
        }
        if self.operands(left, lt, right, rt).is_none() {
            return unknown;
        }
        if op == BinOp::Add
            && let (TypeKind::Array(_), TypeKind::Array(_)) = (self.kind(lt), self.kind(rt))
        {
            return self.joined_lists(left, lt, right, rt);
        }
        let ty = self.arithmetic_type(op, lt, rt);
        let whole = matches!(
            op,
            BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr | BinOp::UShr
        );
        let int = self.builtin("i64");
        for (side, operand) in [(lt, left), (rt, right)] {
            let joins =
                op == BinOp::Add && matches!(self.kind(side), TypeKind::Str | TypeKind::Array(_));
            let counts = self.is_int(side) || self.has_tag_value(side);
            let fits = joins || counts || (!whole && self.is_numeric(side));
            if self.is_known(side) && !fits {
                self.report_mismatch(side, int, operand.span());
                return unknown;
            }
        }
        if whole { int } else { self.wide(ty) }
    }

    /// What an operator gives for a duration and another one, or for one and a whole number:
    /// `limit * 2` is a duration, and `limit / 1.ms` says how many milliseconds it has.
    fn with_duration(&self, op: BinOp, left: TypeId, right: TypeId) -> Option<TypeId> {
        let is_duration = |ty| matches!(self.kind(ty), TypeKind::Duration);
        match (is_duration(left), is_duration(right)) {
            (true, true) => match op {
                BinOp::Add | BinOp::Sub | BinOp::Rem => Some(left),
                BinOp::Div => Some(self.builtin("i64")),
                _ => None,
            },
            (true, false) if matches!(op, BinOp::Mul | BinOp::Div) && self.is_int(right) => {
                Some(left)
            }
            (false, true) if op == BinOp::Mul && self.is_int(left) => Some(right),
            // The program finds out what the other one is.
            (true, false) if !self.is_known(right) => Some(right),
            (false, true) if !self.is_known(left) => Some(left),
            _ => None,
        }
    }

    /// `left + right` for two lists. Integers that come to floats become floats, and the numbers
    /// of the result are as wide as those of both lists need.
    fn joined_lists(&mut self, left: &Expr, lt: TypeId, right: &Expr, rt: TypeId) -> TypeId {
        for (from, to) in [(rt, lt), (lt, rt)] {
            if self.fit(from, to) == Fit::Yes && self.shape_known(from, to) {
                return to;
            }
        }
        if let Some(to) = self.wide_enough(lt, left, rt, right) {
            for (from, operand) in [(lt, left), (rt, right)] {
                self.note_held(span_key(operand.span()), from, to);
            }
            return to;
        }
        for (from, to, operand) in [(rt, lt, right), (lt, rt, left)] {
            if !self.has_unknown(from) && !self.has_unknown(to) && self.fit(from, to) == Fit::Yes {
                self.note_held(span_key(operand.span()), from, to);
                return to;
            }
        }
        let any = self.builtin("_");
        self.typed.types.alloc_type(TypeKind::Array(any))
    }

    /// The type of a list for the numbers of two others. `None` if they hold something else.
    fn wide_enough(&mut self, lt: TypeId, left: &Expr, rt: TypeId, right: &Expr) -> Option<TypeId> {
        let (TypeKind::Array(a), TypeKind::Array(b)) = (self.kind(lt), self.kind(rt)) else {
            return None;
        };
        let (a, b) = (*a, *b);
        if !self.is_numeric(a) || !self.is_numeric(b) {
            let inner = self.wide_enough(a, left, b, right)?;
            return Some(self.typed.types.alloc_type(TypeKind::Array(inner)));
        }
        for (from, to, list, of) in [(b, a, lt, right), (a, b, rt, left)] {
            let written = self.narrow(to).is_some_and(|num| all_fit(num, of));
            if self.fit(from, to) == Fit::Yes && (self.covers(from, to) || written) {
                return Some(list);
            }
        }
        let wide = match self.is_int(a) && self.is_int(b) {
            true => "i64",
            false => "f64",
        };
        let wide = self.builtin(wide);
        Some(self.typed.types.alloc_type(TypeKind::Array(wide)))
    }

    /// Is `ty` a list of floats, or of lists of them?
    pub(super) fn holds_floats(&self, ty: TypeId) -> bool {
        match *self.kind(ty) {
            TypeKind::Array(item) => self.is_float(item) || self.holds_floats(item),
            _ => false,
        }
    }

    /// Result of `left op right` for a type that declares the operator's trait.
    fn operator_method(
        &mut self,
        op: BinOp,
        owner: SymId,
        left: (&Expr, TypeId),
        (right, rt): (&Expr, TypeId),
        span: Span,
    ) -> Option<TypeId> {
        let method = match op {
            BinOp::Add => "add",
            BinOp::Sub => "sub",
            BinOp::Mul => "mul",
            BinOp::Div => "div",
            BinOp::Rem => "rem",
            _ => return None,
        };
        let name = self.interner.intern(method);
        let family = self.method_family(owner, name)?;
        let site = Site {
            receiver: Some(left),
            args: std::slice::from_ref(right),
            tested: false,
            span,
        };
        // Like `left.add(right)`, whose argument is already checked.
        let args = [Some(left.1), Some(rt)];
        let mut fitting: Vec<_> = family.iter().filter(|f| f.params.len() == 2).collect();
        let several = fitting.len() > 1;
        if several {
            self.keep_best(&mut fitting, &args);
        }
        let picked = match fitting[..] {
            [one] => one.clone(),
            [] if several => {
                self.report_no_overload(name, &family, &args, span);
                return Some(self.builtin("_"));
            }
            [] => return self.method_result(owner, method),
            _ => {
                self.report_ambiguous(name, &fitting, &args, span);
                return Some(self.builtin("_"));
            }
        };
        if several {
            self.record_callee(&picked, &site);
        }
        if !picked.generics.is_empty() {
            return Some(self.check_generic(name, &picked, site, true));
        }
        if let Some((_, want, _)) = picked.params.last() {
            self.settle(rt, *want, right);
        }
        Some(self.result_of(&picked))
    }

    pub(super) fn method_result(&mut self, owner: SymId, method: &str) -> Option<TypeId> {
        let method = self.interner.intern(method);
        let family = self.method_family(owner, method)?;
        family.first().map(|info| self.result_of(info))
    }

    /// What `method` gives for a value of type `ty`, if that type declares the trait.
    pub(super) fn trait_result(&mut self, ty: TypeId, of: &str, method: &str) -> Option<TypeId> {
        let (TypeKind::Struct { name, .. } | TypeKind::Sum { name, .. }) = *self.kind(ty) else {
            return None;
        };
        let mut declared = self.typed.impls.get(&name)?.iter();
        if !declared.any(|own| super_core::traits::same_core_trait(self.interner.resolve(*own), of))
        {
            return None;
        }
        self.method_result(name, method)
    }

    /// `base[index]`. Reading a map gives `_`: the key may be absent.
    pub(super) fn check_index(&mut self, base: &Expr, index: &Expr) -> TypeId {
        let bt = self.check_expr(base, None);
        let unknown = self.builtin("_");
        let item = match *self.kind(bt) {
            TypeKind::Array(item) => item,
            TypeKind::Str => bt,
            TypeKind::Map { value, .. } if self.is_known(value) => {
                let _ = self.check_expr(index, None);
                return match self.kind(value) {
                    TypeKind::Optional(_) => value,
                    _ => self.typed.types.alloc_type(TypeKind::Optional(value)),
                };
            }
            TypeKind::Optional(inner) | TypeKind::Error(inner) => {
                self.expect(bt, inner, base.span());
                unknown
            }
            _ => {
                self.need(bt, "Index", base.span());
                let _ = self.check_expr(index, None);
                return self.trait_result(bt, "Index", "index").unwrap_or(unknown);
            }
        };
        let it = self.check_expr(index, None);
        let int = self.builtin("i64");
        self.expect(it, int, index.span());
        item
    }
}

/// How an arithmetic operator is written, and the trait that gives it to a type.
pub(super) fn operator(op: BinOp) -> (&'static str, Option<&'static str>) {
    match op {
        BinOp::Add => ("+", Some("Add")),
        BinOp::Sub => ("-", Some("Sub")),
        BinOp::Mul => ("*", Some("Mul")),
        BinOp::Div => ("/", Some("Div")),
        BinOp::Rem => ("%", Some("Rem")),
        BinOp::BitAnd => ("&", None),
        BinOp::BitOr => ("|", None),
        BinOp::BitXor => ("^", None),
        BinOp::Shl => ("<<", None),
        BinOp::Shr => (">>", None),
        BinOp::UShr => (">>>", None),
        _ => ("comparison", None),
    }
}

/// Is `list` written down, with whole numbers that are all values of `num`?
fn all_fit(num: Num, list: &Expr) -> bool {
    match list {
        Expr::Array(items, _) => items
            .iter()
            .all(|e| written_number(e).is_some_and(|n| num.has(n))),
        _ => false,
    }
}
