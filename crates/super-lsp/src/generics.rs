//! Generic declarations. The compiler makes a type of its own for every `Stack[i64]`, while the
//! source has one `Stack[T]`: editors are shown the latter.

use crate::names::{Seen, names_in, parse};
use crate::server::{AnalyzeDoc, card_with_doc, name_span_within};
use super_core::{BytePos, Interner, Span, names::plain};
use super_frontend::ast::{Function, Item, Member, MemberKind, Param, TypeExpr, TypeParam};

/// `Stack` for `Stack[i64]`.
pub(crate) fn base(name: &str) -> &str {
    name.split('[').next().unwrap_or(name)
}

/// The items of the file as they are written, in their order.
pub(crate) fn written_items(doc: &AnalyzeDoc) -> Vec<&Item> {
    let generics = &doc.module.generics;
    let made = |item: &&Item| item_sym(item).is_some_and(|n| generics.origin.contains_key(&n));
    let mut items: Vec<&Item> = (doc.module.items.iter())
        .filter(|item| !made(item))
        .chain(&generics.patterns)
        .filter(|item| item.span().file_index() == 0)
        .collect();
    items.sort_by_key(|item| item.span().lo);
    items
}

/// The generic declaration called `name`.
pub(crate) fn pattern<'a>(doc: &'a AnalyzeDoc, name: &str) -> Option<&'a Item> {
    (doc.module.generics.patterns.iter())
        .find(|item| item_sym(item).is_some_and(|n| plain(doc.interner.resolve(n)) == name))
}

fn item_sym(item: &Item) -> Option<super_core::SymId> {
    match item {
        Item::Struct(s) => Some(s.name),
        Item::Sum(s) => Some(s.name),
        Item::Trait(t) => Some(t.name),
        Item::Function(f) => Some(f.name),
        _ => None,
    }
}

/// `[T: Ord, U]` of a declaration, or nothing.
pub(crate) fn params_of<'a>(item: &'a Item, names: &'a Interner) -> String {
    params_text(
        match item {
            Item::Struct(s) => &s.generics,
            Item::Sum(s) => &s.generics,
            Item::Trait(t) => &t.generics,
            Item::Function(f) => &f.generics,
            _ => &[],
        },
        names,
    )
}

fn params_text(params: &[TypeParam], names: &Interner) -> String {
    if params.is_empty() {
        return String::new();
    }
    let params = params.iter().map(|param| {
        let name = plain(names.resolve(param.name)).into_owned();
        param_text(&name, param, names)
    });
    format!("[{}]", params.collect::<Vec<_>>().join(", "))
}

/// `T: Ord + Into[str]`
fn param_text(name: &str, param: &TypeParam, names: &Interner) -> String {
    let bounds = param.bounds.iter().enumerate().map(|(at, bound)| {
        let bound = names.resolve(*bound);
        match param.args.iter().find(|args| args.at == at) {
            Some(args) => {
                let args: Vec<_> = args.args.iter().map(|arg| arg.text(names)).collect();
                format!("{bound}[{}]", args.join(", "))
            }
            None => bound.to_owned(),
        }
    });
    let bounds: Vec<_> = bounds.collect();
    with_bounds(name, bounds.iter().map(String::as_str))
}

/// The lines of `Item: type` and `LIMIT = 10` in a declaration.
fn member_lines<'a>(
    members: &'a [Member],
    names: &'a Interner,
) -> impl Iterator<Item = String> + 'a {
    let text = |name| plain(names.resolve(name)).into_owned();
    members.iter().map(move |member| {
        let name = text(member.name);
        match &member.kind {
            MemberKind::Type { value, .. } => {
                let value = value.as_ref().map(|ty| format!(" = {}", ty.text(names)));
                format!("  {name}: type{}", value.unwrap_or_default())
            }
            MemberKind::Const { ty: Some(ty), .. } => format!("  {name}: {}", ty.text(names)),
            MemberKind::Const { .. } => format!("  {name} = …"),
        }
    })
}

/// `T: Ord + Hash`
pub(crate) fn with_bounds<'a>(name: &str, bounds: impl Iterator<Item = &'a str>) -> String {
    let bounds: Vec<_> = bounds.map(plain).collect();
    match bounds.is_empty() {
        true => name.to_owned(),
        false => format!("{name}: {}", bounds.join(" + ")),
    }
}

/// A type parameter, and where its name means it.
pub(crate) struct Scope {
    /// `T: Ord`
    pub text: String,
    pub name: String,
    pub declared: Span,
    pub within: Span,
    /// The declaration it belongs to.
    pub of: String,
}

/// The type parameters of `text`, those of methods after those of their types.
pub(crate) fn scopes(text: &str) -> Vec<Scope> {
    let (module, names) = parse(text);
    let mut out = Vec::new();
    let mut add = |params: &[TypeParam], within: Span, of: String| {
        for param in params {
            let name = names.resolve(param.name);
            let Some(declared) = name_span_within(text, param.span, name) else {
                continue;
            };
            out.push(Scope {
                text: param_text(name, param, &names),
                name: name.to_owned(),
                declared,
                within,
                of: of.clone(),
            });
        }
    };
    for item in &module.items {
        let name = item_sym(item).map_or("", |name| names.resolve(name));
        let (params, members, methods): (_, &[Member], &[Function]) = match item {
            Item::Struct(s) | Item::Extend(s) => (&s.generics, &s.members, &s.methods),
            Item::Sum(s) => (&s.generics, &s.members, &s.methods),
            Item::Trait(t) => (&t.generics, &t.members, &[]),
            Item::Function(f) => (&f.generics, &[], &[]),
            _ => continue,
        };
        add(params, item.span(), name.to_owned());
        // `Item: type` is a name for a type in the whole declaration too.
        let types = members.iter().filter_map(|member| match &member.kind {
            MemberKind::Type { bounds, args, .. } => Some(TypeParam {
                name: member.name,
                bounds: bounds.clone(),
                args: args.clone(),
                span: member.span,
            }),
            MemberKind::Const { .. } => None,
        });
        let types: Vec<_> = types.collect();
        add(&types, item.span(), name.to_owned());
        for method in methods {
            let of = format!("{name}.{}", names.resolve(method.name));
            add(&method.generics, method.span, of);
        }
    }
    out
}

/// The type parameter that `word` means at `pos`.
pub(crate) fn scope_at<'a>(scopes: &'a [Scope], word: &str, pos: BytePos) -> Option<&'a Scope> {
    (scopes.iter().rev())
        .find(|scope| scope.name == word && scope.within.lo <= pos && pos <= scope.within.hi)
}

/// The places of every type parameter called `word`, with where it is declared.
pub(crate) fn places(text: &str, word: &str) -> Vec<(Span, Span)> {
    let scopes = scopes(text);
    if !scopes.iter().any(|scope| scope.name == word) {
        return Vec::new();
    }
    let means = |seen: &Seen| {
        let scope = scope_at(&scopes, word, seen.span.lo)?;
        let declares = (seen.span.lo, seen.span.hi) == (scope.declared.lo, scope.declared.hi);
        (declares || !seen.member && !seen.label).then_some((seen.span, scope.declared))
    };
    (names_in(text).iter())
        .filter(|seen| seen.text == word)
        .filter_map(means)
        .collect()
}

/// `largest[T: Ord](a: T, b: T) : T`
fn signature(
    name: &str,
    generics: &[TypeParam],
    params: &[Param],
    ret: Option<&TypeExpr>,
    names: &Interner,
) -> String {
    let params = params.iter().map(|param| {
        let at = if param.mutable { "@" } else { "" };
        let name = names.resolve(param.name);
        match (name, param.ty.text(names).as_str()) {
            ("self", _) | (_, "_") => format!("{at}{name}"),
            (_, ty) => format!("{at}{name}: {ty}"),
        }
    });
    let params = params.collect::<Vec<_>>().join(", ");
    let ret = ret.map_or(String::new(), |ret| format!(" : {}", ret.text(names)));
    format!("{name}{}({params}){ret}", params_text(generics, names))
}

/// What an editor shows for a generic declaration.
pub(crate) fn card(doc: &AnalyzeDoc, item: &Item) -> String {
    let names = &doc.interner;
    let own = |name| plain(names.resolve(name)).into_owned();
    let method = |f: &Function| {
        let line = signature(&own(f.name), &f.generics, &f.params, f.ret.as_ref(), names);
        format!("  {line}")
    };
    let (body, docs) = match item {
        Item::Function(f) => {
            let line = signature(&own(f.name), &f.generics, &f.params, f.ret.as_ref(), names);
            (line, f.docs)
        }
        Item::Struct(s) => {
            let fields =
                (s.fields.iter()).map(|f| format!("  {}: {}", own(f.name), f.ty.text(names)));
            let members = member_lines(&s.members, names);
            let lines = members.chain(fields).chain(s.methods.iter().map(method));
            let lines: Vec<_> = lines.collect();
            (lines.join("\n"), s.docs)
        }
        Item::Sum(s) => {
            let variants = s.variants.iter().map(|v| {
                let fields = v.fields.iter();
                let fields = fields.map(|(n, ty)| format!("{}: {}", own(*n), ty.text(names)));
                match fields.collect::<Vec<_>>().join(", ") {
                    none if none.is_empty() => format!("  {}", own(v.name)),
                    fields => format!("  {}({fields})", own(v.name)),
                }
            });
            let members = member_lines(&s.members, names);
            let lines = members.chain(variants).chain(s.methods.iter().map(method));
            let lines: Vec<_> = lines.collect();
            (lines.join("\n"), s.docs)
        }
        Item::Trait(t) => {
            let settled = &t.generics[t.generics.len() - t.settled..];
            let types = settled.iter().map(|param| {
                let text = param_text(&own(param.name), param, names);
                match text.split_once(": ") {
                    Some((name, bounds)) => format!("  {name}: type + {bounds}"),
                    None => format!("  {text}: type"),
                }
            });
            let types = types.chain(member_lines(&t.members, names));
            let lines = t.methods.iter().map(|m| {
                let line = signature(&own(m.name), &[], &m.params, m.ret.as_ref(), names);
                format!("  {line}")
            });
            (types.chain(lines).collect::<Vec<_>>().join("\n"), t.docs)
        }
        _ => return String::new(),
    };
    let sym = item_sym(item);
    let name = sym.map(own).unwrap_or_default();
    let body = match item {
        Item::Function(_) => body,
        Item::Trait(t) => {
            let written = &t.generics[..t.generics.len() - t.settled];
            let params = params_text(written, names);
            format!("{name}{params} = trait {{\n{body}\n}}")
        }
        _ => format!("{name}{} = {{\n{body}\n}}", params_of(item, names)),
    };
    let origin = doc.module.generics.origin.iter();
    let drafts = &doc.module.generics.drafts;
    let mut made: Vec<_> = origin
        .filter(|(made, pattern)| Some(**pattern) == sym && !drafts.contains(made))
        .map(|(made, _)| own(*made))
        .map(|made| format!("`{made}`"))
        .collect();
    made.sort();
    made.truncate(6);
    let note = match made.is_empty() {
        true => "generic".to_owned(),
        false => format!("generic · here as {}", made.join(", ")),
    };
    card_with_doc(&body, &note, names.resolve(docs))
}
