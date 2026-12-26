//! What a type's own `eq`, `cmp`, `display`, `add` and so on mean for code that runs while
//! compiling. These are the rules of `stdlib/core/own.sr`: such a method also counts where the
//! value is part of another one.

use super::*;
use std::cmp::Ordering;
use super_core::traits::core_trait;

impl MetaEngine<'_> {
    /// The type of `value`, if it declares the language trait that has `method`.
    pub(super) fn owner_of(&self, value: &CtValue, method: &str) -> Option<SymId> {
        let (CtValue::Struct { name, .. } | CtValue::Variant { sum: name, .. }) = value else {
            return None;
        };
        let traits = match &self.items[*self.types.get(name)?] {
            Item::Struct(def) => &def.traits,
            Item::Sum(def) => &def.traits,
            _ => return None,
        };
        let has = |name: &SymId| {
            core_trait(self.interner.resolve(*name))
                .is_some_and(|of| of.methods.iter().any(|m| m.name == method))
        };
        traits.iter().any(has).then_some(*name)
    }

    /// The result of `value.method(args…)` and the value afterwards, if the type of `value` has
    /// such a method behind an operator.
    fn call_own(
        &mut self,
        value: &CtValue,
        method: &str,
        args: &[&CtValue],
        span: Span,
    ) -> Eval<Option<(CtValue, CtValue)>> {
        let Some(owner) = self.owner_of(value, method) else {
            return Ok(None);
        };
        let method = self.interner.intern(method);
        let values = std::iter::once(value).chain(args.iter().copied());
        let values: Vec<CtValue> = values.cloned().collect();
        self.steps += values.iter().map(CtValue::weight).sum::<u64>() / 8;
        let Some(function) = self.pick(Some(owner), method, &values, span)? else {
            return Ok(None);
        };
        let (result, mut after) = self.invoke(&function, values, span)?;
        Ok(Some((result, after.swap_remove(0))))
    }

    /// `a + b` and the other operators that compute, where the type of `a` declares them.
    pub(super) fn operate(
        &mut self,
        op: BinOp,
        a: &CtValue,
        b: &CtValue,
        span: Span,
    ) -> Eval<Option<CtValue>> {
        let method = match op {
            BinOp::Add => "add",
            BinOp::Sub => "sub",
            BinOp::Mul => "mul",
            BinOp::Div => "div",
            BinOp::Rem => "rem",
            _ => return Ok(None),
        };
        Ok(self
            .call_own(a, method, &[b], span)?
            .map(|(value, _)| value))
    }

    pub(super) fn negate(&mut self, value: &CtValue, span: Span) -> Eval<Option<CtValue>> {
        Ok(self
            .call_own(value, "neg", &[], span)?
            .map(|(value, _)| value))
    }

    pub(super) fn invert(&mut self, value: &CtValue, span: Span) -> Eval<Option<CtValue>> {
        Ok(self
            .call_own(value, "not", &[], span)?
            .map(|(value, _)| value))
    }

    /// `value[key]`.
    pub(super) fn own_index(
        &mut self,
        value: &CtValue,
        key: &CtValue,
        span: Span,
    ) -> Eval<Option<CtValue>> {
        let found = self.call_own(value, "index", &[key], span)?;
        Ok(found.map(|(value, _)| value))
    }

    /// Does `for x in value` ask the type of `value` for each element?
    pub(super) fn makes_elements(&self, value: &CtValue) -> bool {
        self.owner_of(value, "next").is_some()
    }

    /// The next element that `source` makes, if it has another one.
    pub(super) fn next_element(
        &mut self,
        source: &mut CtValue,
        span: Span,
    ) -> Eval<Option<CtValue>> {
        self.step(span)?;
        let next = self.interner.intern("next");
        let owner = self.owner_of(source, "next");
        let Some(function) = self.pick(owner, next, std::slice::from_ref(source), span)? else {
            return Ok(None);
        };
        let rest = std::mem::replace(source, CtValue::Null);
        let (element, mut after) = self.invoke(&function, vec![rest], span)?;
        *source = after.swap_remove(0);
        Ok((!matches!(element, CtValue::Null)).then_some(element))
    }

    /// What `for x in value` goes through, if the type of `value` declares `Iter`.
    pub(super) fn own_elements(
        &mut self,
        value: &CtValue,
        span: Span,
    ) -> Eval<Option<Vec<CtValue>>> {
        if !self.makes_elements(value) {
            return Ok(None);
        }
        let mut rest = value.clone();
        let mut out = Vec::new();
        while let Some(element) = self.next_element(&mut rest, span)? {
            out.push(element);
        }
        Ok(Some(out))
    }

    /// The text of `fail value` and `panic value`.
    pub(super) fn message(&mut self, value: &CtValue, span: Span) -> Eval<String> {
        match self.call_own(value, "message", &[], span)? {
            Some((text, _)) => self.show(&text, span),
            None => self.show(value, span),
        }
    }

    /// `a == b`. With `close`, floats may differ by a rounding error.
    pub(super) fn equal(
        &mut self,
        a: &CtValue,
        b: &CtValue,
        close: bool,
        span: Span,
    ) -> Eval<bool> {
        if a.type_name() != b.type_name() {
            // Next to a whole number, a case without fields is its place in the type.
            return Ok(self.tagged(a, b).same(&self.tagged(b, a)));
        }
        if let Some((same, _)) = self.call_own(a, "eq", &[b], span)? {
            return Ok(matches!(same, CtValue::Bool(true)));
        }
        if matches!(a, CtValue::Range(..)) || matches!(b, CtValue::Range(..)) {
            let (a, b) = (self.listed(a, span)?, self.listed(b, span)?);
            return self.equal(&a, &b, close, span);
        }
        if let (CtValue::Function(a), CtValue::Function(b)) = (a, b) {
            return match (&**a, &**b) {
                (Closure::Named(a), Closure::Named(b)) => Ok(a == b),
                _ => problem(span, "functions cannot be compared while compiling"),
            };
        }
        if let (Some(x), Some(y)) = (a.number(), b.number()) {
            return Ok(x == y && a.same(b) || close && (x - y).abs() < 1e-9);
        }
        let (Some(x), Some(y)) = (a.parts(self.interner), b.parts(self.interner)) else {
            return Ok(a.same(b));
        };
        if !a.is_like(b) || x.len() != y.len() {
            return Ok(false);
        }
        for ((name, x), (other, y)) in x.into_iter().zip(y) {
            if name != other || !self.equal(x, y, close, span)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Below zero if `a` comes before `b`, above zero if it comes after. `None` when there is no
    /// order between the two; `Some(None)` for NaN.
    pub(super) fn compare(
        &mut self,
        a: &CtValue,
        b: &CtValue,
        span: Span,
    ) -> Eval<Option<Option<i64>>> {
        if a.type_name() == b.type_name()
            && let Some((order, _)) = self.call_own(a, "cmp", &[b], span)?
        {
            return match order {
                CtValue::Int(order) => Ok(Some(Some(order))),
                _ => problem(span, "`cmp` gives a whole number"),
            };
        }
        if matches!(a, CtValue::Range(..)) || matches!(b, CtValue::Range(..)) {
            let (a, b) = (self.listed(a, span)?, self.listed(b, span)?);
            return self.compare(&a, &b, span);
        }
        if let (CtValue::Array(a), CtValue::Array(b)) = (a, b) {
            for (a, b) in a.iter().zip(b) {
                match self.compare(a, b, span)? {
                    Some(Some(0)) => {}
                    decided => return Ok(decided),
                }
            }
            return Ok(Some(Some(a.len().cmp(&b.len()) as i64)));
        }
        let (a, b) = (self.counted(a), self.counted(b));
        Ok(a.order(&b)
            .map(|order| order.map(|order: Ordering| order as i64)))
    }

    /// `value` as `"{value}"` shows it.
    pub(super) fn show(&mut self, value: &CtValue, span: Span) -> Eval<String> {
        for method in ["display", "to_str"] {
            if let Some((text, _)) = self.call_own(value, method, &[], span)? {
                return Ok(text.text(self.interner, false));
            }
        }
        match self.shows_own(value) {
            true => self.written(value, span, 0),
            false => {
                self.check_shown(value, span)?;
                Ok(value.text(self.interner, false))
            }
        }
    }

    /// The text of a function is not the same in every build.
    fn check_shown(&self, value: &CtValue, span: Span) -> Eval<()> {
        match value.holds_function() {
            true => problem(span, "a function has no text while compiling"),
            false => Ok(()),
        }
    }

    /// `value.debug()`.
    pub(super) fn debug(&mut self, value: &CtValue, span: Span) -> Eval<String> {
        if let Some((text, _)) = self.call_own(value, "debug", &[], span)? {
            return Ok(text.text(self.interner, false));
        }
        self.check_shown(value, span)?;
        self.written(value, span, 0)
    }

    /// Is there a value in `value` whose type says how it is shown?
    fn shows_own(&self, value: &CtValue) -> bool {
        ["display", "to_str", "debug"]
            .iter()
            .any(|method| self.owner_of(value, method).is_some())
            || value
                .parts(self.interner)
                .is_some_and(|parts| parts.into_iter().any(|(_, part)| self.shows_own(part)))
    }

    /// `value` with its parts, each as its type shows it.
    fn written(&mut self, value: &CtValue, span: Span, depth: usize) -> Eval<String> {
        let parts = value.parts(self.interner).unwrap_or_default();
        if parts.is_empty() || depth > value::DEEPEST {
            return Ok(value.text_in(self.interner, true, depth));
        }
        let mut shown = Vec::with_capacity(parts.len());
        for (name, part) in parts {
            let mut text = None;
            for method in ["debug", "display", "to_str"] {
                if let Some((own, _)) = self.call_own(part, method, &[], span)? {
                    text = Some(own.text(self.interner, false));
                    break;
                }
            }
            let text = match text {
                Some(text) => text,
                None => self.written(part, span, depth + 1)?,
            };
            shown.push(match name {
                Some(name) => format!("{name}: {text}"),
                None => text,
            });
        }
        let (open, close) = value.brackets(self.interner);
        Ok(format!("{open}{}{close}", shown.join(", ")))
    }

    /// `value.hash()`. Values that are the same have the same hash.
    pub(super) fn hash(&mut self, value: &CtValue, span: Span) -> Eval<i64> {
        if let Some((hash, _)) = self.call_own(value, "hash", &[], span)? {
            return match hash {
                CtValue::Int(hash) => Ok(hash),
                _ => problem(span, "`hash` gives a whole number"),
            };
        }
        if !self.hashes_own(value) {
            let text = self.show(value, span)?;
            return Ok(super_core::show::fnv(text.as_bytes()) as i64);
        }
        let mut all = vec![CtValue::Str(value.brackets(self.interner).0)];
        for (_, part) in value.parts(self.interner).unwrap_or_default() {
            all.push(CtValue::Int(self.hash(part, span)?));
        }
        self.hash(&CtValue::Array(all), span)
    }

    fn hashes_own(&self, value: &CtValue) -> bool {
        self.owner_of(value, "hash").is_some()
            || value
                .parts(self.interner)
                .is_some_and(|parts| parts.into_iter().any(|(_, part)| self.hashes_own(part)))
    }
}
