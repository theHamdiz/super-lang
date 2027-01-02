//! Attribute routes: `#post("/orders")` in front of a handler.
//!
//! Every such attribute adds a call that runs when the program starts and puts the handler into
//! the route table of `std.net.http`:
//!
//! ```text
//! __route("POST", "/orders", |req| { handle_orders(req) or err { __route_failed(err) } })
//! ```
//!
//! The call is ordinary Super code, so handlers are checked and compiled like any function value,
//! and mistakes in one are reported at its attribute.

use std::collections::HashSet;

use super_core::{DiagnosticKind, Diagnostics, Interner, Span, SymId, err};

use crate::ast::*;
use crate::lexer::Lexer;
use crate::parser::Parser;

/// Names of the generated `state`s start with this.
const ROUTE: &str = "__route_";

/// Whether this `state` belongs to what the source declares rather than to what the program has
/// done: a new version of the program computes it again.
pub fn is_declaration(state: &str) -> bool {
    let state = super_core::names::plain(state);
    state.starts_with(ROUTE) || matches!(&*state, "http_declared" | "http_declared_names")
}

/// What the generated code calls. `std.net.http` exports both.
pub(crate) const REGISTER: &str = "__route";
const FAILED: &str = "__route_failed";

/// Add a registration to `module` for each route attribute in it. `mark` makes a span unique.
pub(crate) fn add_routes(
    module: &mut Module,
    mut mark: impl FnMut(Span) -> Span,
    interner: &mut Interner,
    diagnostics: &mut Diagnostics,
) {
    // The HTTP module itself, or one of the program's own that may pass it on.
    let imports = module.items.iter().any(|item| match item {
        Item::Use(u) => {
            let path: Vec<&str> = u.path.iter().map(|s| interner.resolve(*s)).collect();
            path.first() != Some(&"std")
                || path.contains(&"http")
                || u.selectors
                    .iter()
                    .flatten()
                    .any(|s| interner.resolve(*s) == "http")
        }
        _ => false,
    });
    let mut seen: HashSet<(SymId, SymId, SymId)> = HashSet::new();
    let mut taken: HashSet<(SymId, SymId)> = HashSet::new();
    let mut added = Vec::new();
    for item in &module.items {
        let Some(handler) = Handler::of(item) else {
            continue;
        };
        for attr in handler.attrs {
            let MetaAttrKind::Route { method, path } = attr.kind else {
                continue;
            };
            // `#route("GET", "/x")` and `#get("/x")` on one function say the same thing.
            if !seen.insert((method, path, handler.name)) {
                continue;
            }
            if !imports {
                needs_http(attr.span, diagnostics);
                return;
            }
            let (verb, at) = (interner.resolve(method), interner.resolve(path));
            if !taken.insert((method, path)) {
                diagnostics.error(
                    DiagnosticKind::Syntax,
                    attr.span,
                    format!("two handlers for `{verb} {at}`"),
                );
                continue;
            }
            let Some(text) = handler.registration(verb, at, interner) else {
                diagnostics.error_code_help(
                    DiagnosticKind::Type,
                    handler.span,
                    err::E0201,
                    format!(
                        "the handler `{}` takes {} parameters",
                        interner.resolve(handler.name),
                        handler.params.unwrap_or_default()
                    ),
                    "a route handler takes the request, or nothing",
                );
                continue;
            };
            let value = parse(&text, attr.span, &mut mark, interner, diagnostics);
            // `state`, because the table it goes into is: every test starts with fresh ones.
            added.push(Item::State(StateDef {
                name: interner.intern(&format!("{ROUTE}{}", added.len())),
                ty: None,
                value,
                span: mark(attr.span),
                docs: interner.intern(""),
            }));
        }
    }
    module.items.append(&mut added);
}

/// Nothing in the program defines [`REGISTER`].
pub(crate) fn needs_http(span: Span, diagnostics: &mut Diagnostics) {
    diagnostics.error_code_help(
        DiagnosticKind::Type,
        span,
        err::E0101,
        "a route needs the HTTP module",
        "add `use std.net.http`",
    );
}

/// A function, or a lambda with a name.
struct Handler<'a> {
    name: SymId,
    attrs: &'a [MetaAttr],
    span: Span,
    /// `None` when the source does not tell.
    params: Option<usize>,
    /// Its declared result is a plain value, not a `T!`.
    never_fails: bool,
}

impl<'a> Handler<'a> {
    fn of(item: &'a Item) -> Option<Self> {
        match item {
            Item::Function(f) => Some(Self {
                name: f.name,
                attrs: &f.attrs,
                span: f.span,
                params: Some(f.params.len()),
                never_fails: matches!(&f.ret, Some(ty) if !matches!(ty, TypeExpr::Error(..))),
            }),
            Item::Binding(b) => Some(Self {
                name: b.name,
                attrs: &b.attrs,
                span: b.span,
                params: match &b.value {
                    Expr::Lambda { params, .. } => Some(params.len()),
                    _ => None,
                },
                never_fails: false,
            }),
            _ => None,
        }
    }

    /// The call that registers it, or `None` when it cannot handle a request.
    fn registration(&self, method: &str, path: &str, interner: &Interner) -> Option<String> {
        let name = interner.resolve(self.name);
        let call = match self.params {
            None | Some(1) => format!("{name}(__req)"),
            Some(0) => format!("{name}()"),
            Some(_) => return None,
        };
        let answer = if self.never_fails {
            call
        } else {
            format!("{call} or err {{ {FAILED}(err) }}")
        };
        Some(format!(
            "{REGISTER}(r\"{method}\", r\"{path}\", |__req| {{ {answer} }})"
        ))
    }
}

/// Parse `text` as one expression whose tokens all sit at `span`.
fn parse(
    text: &str,
    span: Span,
    mark: &mut impl FnMut(Span) -> Span,
    interner: &mut Interner,
    diagnostics: &mut Diagnostics,
) -> Expr {
    let mut stream = TokenStream::default();
    for mut token in Lexer::new(text, interner, diagnostics).tokenize() {
        token.span = mark(span);
        stream.push(token, false);
    }
    let window = ("", span.lo.0, span.file_index());
    Parser::for_expansion(&stream, window, (1, 1), interner, diagnostics).parse_expression()
}
