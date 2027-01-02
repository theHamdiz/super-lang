//! Where the values of an Html template stand. The same rules as in `stdlib/html/template.sr`,
//! which applies them again when the template is compiled at run time.

use super::{Node, TemplateDiag, is_space};
use super_core::err;

/// Elements whose content is not markup.
const TEXT_ELEMENTS: &[&str] = &[
    "script", "style", "textarea", "title", "iframe", "noembed", "noframes", "xmp",
];
const URL_ATTRS: &[&str] = &[
    "href",
    "src",
    "action",
    "formaction",
    "poster",
    "cite",
    "data",
    "xlink:href",
];
/// Words after which a `/` starts a regular expression.
const JS_WORDS: &[&str] = &[
    "return",
    "typeof",
    "case",
    "in",
    "of",
    "delete",
    "void",
    "throw",
    "new",
    "else",
    "do",
    "instanceof",
];
/// Stands for a name that depends on a value or a branch.
const UNKNOWN: &str = "?";

/// Schemes that run or show content of their own.
fn url_blocked(url: &str) -> bool {
    let low: String = (url.chars().filter(|c| u32::from(*c) > 32))
        .map(|c| c.to_ascii_lowercase())
        .take(16)
        .collect();
    if low.starts_with("data:image/") {
        return low.starts_with("data:image/svg");
    }
    ["javascript:", "vbscript:", "data:"]
        .iter()
        .any(|scheme| low.starts_with(scheme))
}

/// What a position in a script is inside of.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Inside {
    #[default]
    Code,
    Quote(char),
    LineComment,
    BlockComment,
    Regex,
    RegexClass,
    /// A value in a template literal.
    Hole,
    /// After a slash that is not decided yet.
    Slash,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Script {
    inside: Inside,
    /// Whether a backslash stands before.
    escaped: bool,
    /// The last character of code that is not a space, and the last word.
    last: Option<char>,
    word: String,
    gap: bool,
    /// Open braces of a value in a template literal.
    depth: usize,
}

impl Script {
    fn step(&mut self, c: char) {
        if std::mem::take(&mut self.escaped) {
            return;
        }
        match self.inside {
            Inside::Slash => {
                self.inside = Inside::Code;
                match c {
                    '/' => self.inside = Inside::LineComment,
                    '*' => {
                        self.inside = Inside::BlockComment;
                        self.last = None;
                    }
                    _ if self.starts_regex() => {
                        self.inside = Inside::Regex;
                        self.step(c);
                    }
                    _ => {
                        self.last = Some('/');
                        self.code(c);
                    }
                }
            }
            Inside::Code => self.code(c),
            Inside::LineComment => {
                if matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}') {
                    self.inside = Inside::Code;
                }
            }
            Inside::BlockComment => {
                if c == '/' && self.last == Some('*') {
                    self.inside = Inside::Code;
                    self.last = None;
                } else {
                    self.last = Some(c);
                }
            }
            Inside::Hole => {
                match c {
                    '{' => self.depth += 1,
                    '}' => self.depth -= 1,
                    _ => {}
                }
                if self.depth == 0 {
                    self.inside = Inside::Quote('`');
                    self.last = None;
                }
            }
            Inside::Quote(_) | Inside::Regex | Inside::RegexClass => self.text(c),
        }
    }

    fn text(&mut self, c: char) {
        if c == '\\' {
            self.escaped = true;
            return;
        }
        if self.inside == Inside::Quote('`') && c == '{' && self.last == Some('$') {
            self.inside = Inside::Hole;
            self.depth = 1;
            return;
        }
        self.last = Some(c);
        let ends = match self.inside {
            Inside::Regex if c == '[' => {
                self.inside = Inside::RegexClass;
                return;
            }
            Inside::RegexClass => {
                if c == ']' {
                    self.inside = Inside::Regex;
                }
                return;
            }
            // A line break ends a quoted text that was not closed.
            Inside::Quote(quote) => c == quote || (c == '\n' && quote != '`'),
            _ => c == '/' || c == '\n',
        };
        if ends {
            self.inside = Inside::Code;
            self.word.clear();
            self.last = Some(')');
        }
    }

    fn code(&mut self, c: char) {
        match c {
            '"' | '\'' | '`' => {
                self.inside = Inside::Quote(c);
                self.last = None;
                return;
            }
            '/' => {
                self.inside = Inside::Slash;
                return;
            }
            _ if is_space(c) => {
                self.gap = true;
                return;
            }
            _ => {}
        }
        let letter = c == '_' || c.is_ascii_alphabetic();
        if letter || (!self.word.is_empty() && !self.gap && c.is_ascii_digit()) {
            if self.gap {
                self.word.clear();
            }
            self.word.push(c);
        } else {
            self.word.clear();
        }
        self.gap = false;
        self.last = Some(c);
    }

    fn starts_regex(&self) -> bool {
        JS_WORDS.contains(&self.word.as_str())
            || self.last.is_none_or(|c| "(,=:[!&|?{};+-*%~^<>".contains(c))
    }

    /// A value was written here.
    fn value(&mut self) {
        if self.inside == Inside::Slash {
            self.inside = Inside::Code;
        }
        self.escaped = false;
        if self.inside == Inside::Code {
            self.last = Some(')');
            self.word.clear();
        }
    }

    fn same_place(&self, other: &Script) -> bool {
        self.inside == other.inside && self.escaped == other.escaped && self.depth == other.depth
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Place {
    #[default]
    Text,
    /// After `<`.
    Lt,
    /// Inside the name of an element.
    Element,
    /// Between attributes. The last name still waits for a `=`.
    Tag,
    /// Inside the name of an attribute.
    Name,
    /// After the `=` of an attribute.
    Eq,
    /// Inside the value of an attribute.
    Value,
    /// Inside an element that holds only text up to its closing tag.
    ElementText,
    Comment,
    /// Inside `<!…>` or `<?…>`.
    Declaration,
}

/// How far the scheme of a URL is written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Scheme {
    #[default]
    Start,
    Open,
    Done,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Attr {
    Plain,
    Url,
    Script,
    Style,
    Unknown,
}

fn attr_kind(name: &str) -> Attr {
    match name {
        UNKNOWN => Attr::Unknown,
        "style" => Attr::Style,
        _ if name.starts_with("on") => Attr::Script,
        _ if URL_ATTRS.contains(&name) => Attr::Url,
        _ => Attr::Plain,
    }
}

/// The character of a script behind an entity; those without a meaning there are `.`.
fn entity(s: &str) -> char {
    match s {
        "&quot;" | "&#34;" | "&#x22;" => '"',
        "&apos;" | "&#39;" | "&#x27;" => '\'',
        "&#96;" | "&#x60;" | "&grave;" => '`',
        "&#92;" | "&#x5c;" | "&bsol;" => '\\',
        _ => '.',
    }
}

/// The position inside a document.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct At {
    place: Place,
    /// The element of the tag or content, and the text read of a name or an ending.
    element: String,
    word: String,
    attr: String,
    quote: Option<char>,
    /// For URLs: how far the scheme is written, its start, and whether a value took part in it.
    scheme: Scheme,
    head: String,
    mixed: bool,
    /// Whether only some branches of a block before have begun this value without quotes.
    loose: bool,
    script: Script,
    entity: String,
    /// Why the markup cannot be followed.
    bad: Option<&'static str>,
}

impl At {
    fn read(&mut self, s: &str) {
        s.chars().for_each(|c| self.step(c));
    }

    fn step(&mut self, c: char) {
        match self.place {
            Place::Text => {
                if c == '<' {
                    self.place = Place::Lt;
                }
            }
            Place::Lt => {
                self.word.clear();
                self.place = match c {
                    '<' => Place::Lt,
                    '!' | '?' => Place::Declaration,
                    _ if c == '/' || c.is_ascii_alphabetic() => {
                        self.word.push(c.to_ascii_lowercase());
                        Place::Element
                    }
                    _ => Place::Text,
                };
            }
            Place::Element => {
                if c == '>' || (c == '/' && self.word != "/") || is_space(c) {
                    self.element = std::mem::take(&mut self.word);
                    self.attr.clear();
                    self.place = Place::Tag;
                    if c == '>' {
                        self.close_tag();
                    }
                } else if self.word != UNKNOWN {
                    self.word.extend(c.to_lowercase());
                }
            }
            Place::Tag | Place::Name => self.step_tag(c),
            Place::Eq => {
                if is_space(c) {
                    return;
                }
                if c == '>' {
                    return self.close_tag();
                }
                self.open_value();
                if c == '"' || c == '\'' {
                    self.quote = Some(c);
                } else {
                    self.step_value(c);
                }
            }
            Place::Value => {
                let ends = match self.quote {
                    None => is_space(c) || c == '>',
                    Some(quote) => c == quote,
                };
                if !ends {
                    return self.step_value(c);
                }
                self.place = Place::Tag;
                self.attr.clear();
                if c == '>' {
                    self.close_tag();
                }
            }
            Place::ElementText => self.step_element_text(c),
            Place::Comment => {
                let ended = self.word.ends_with("--") || matches!(&*self.word, "--!" | "" | "-");
                if c == '>' && ended {
                    self.place = Place::Text;
                    self.word.clear();
                } else if c == '-' {
                    // Only the end of what was read can matter; "." is a start that does not.
                    if self.word != ".--" {
                        self.word.push('-');
                    }
                } else {
                    let closing = c == '!' && self.word.ends_with("--");
                    self.word = if closing { "--!" } else { "." }.into();
                }
            }
            Place::Declaration => {
                self.word.push(c);
                if self.word == "--" {
                    self.place = Place::Comment;
                    self.word.clear();
                } else if c == '>' {
                    self.place = Place::Text;
                }
            }
        }
    }

    fn step_tag(&mut self, c: char) {
        if c == '>' {
            return self.close_tag();
        }
        if c == '/' || is_space(c) {
            self.place = Place::Tag;
            if c == '/' {
                self.attr.clear();
            }
            return;
        }
        if c == '=' && !self.attr.is_empty() {
            self.place = Place::Eq;
            return;
        }
        if self.place == Place::Tag {
            self.attr.clear();
        }
        self.place = Place::Name;
        if self.attr != UNKNOWN {
            self.attr.extend(c.to_lowercase());
        }
    }

    fn close_tag(&mut self) {
        self.place = Place::Text;
        self.word.clear();
        self.attr.clear();
        if TEXT_ELEMENTS.contains(&self.element.as_str()) {
            self.place = Place::ElementText;
            self.script = Script::default();
        }
    }

    fn open_value(&mut self) {
        self.place = Place::Value;
        self.quote = None;
        self.scheme = Scheme::Start;
        self.head.clear();
        self.mixed = false;
        self.loose = false;
        self.script = Script::default();
        self.entity.clear();
    }

    fn step_value(&mut self, c: char) {
        if self.loose {
            self.bad = Some("a value without quotes has to end before the block does");
        }
        match attr_kind(&self.attr) {
            Attr::Script => {
                // The script sees the characters behind `&quot;` and the like.
                if self.entity.is_empty() && c != '&' {
                    return self.script.step(c);
                }
                self.entity.push(c);
                if c == ';' || self.entity.chars().count() > 8 {
                    self.script.step(entity(&self.entity));
                    self.entity.clear();
                }
            }
            Attr::Url => {
                if self.head.chars().count() < 16 {
                    self.head.push(c);
                }
                if self.scheme == Scheme::Done
                    || (self.scheme == Scheme::Start && u32::from(c) <= 32)
                {
                    return;
                }
                self.scheme = Scheme::Open;
                if matches!(c, '/' | '?' | '#' | '\\' | ':') {
                    self.scheme = Scheme::Done;
                }
                if c == ':' && self.mixed {
                    self.bad = Some(
                        "the scheme of a URL has to come from the template or whole from one value",
                    );
                }
            }
            Attr::Plain | Attr::Style | Attr::Unknown => {}
        }
    }

    fn step_element_text(&mut self, c: char) {
        let ending = format!("</{}", self.element);
        if self.word == ending && (c == '>' || c == '/' || is_space(c)) {
            self.element = format!("/{}", self.element);
            self.word.clear();
            self.attr.clear();
            self.place = Place::Tag;
            if c == '>' {
                self.close_tag();
            }
            return;
        }
        self.word.extend(c.to_lowercase());
        if !ending.starts_with(&self.word) {
            self.word = if c == '<' { "<" } else { "" }.into();
        }
        if self.element == "script" {
            self.script.step(c);
        }
    }

    /// Why a value written with `js` or `css`, or neither, cannot stand here.
    fn refuses(&self, js: bool, css: bool) -> Option<&'static str> {
        const SCRIPT: &str = "interpolation in <script> requires js(x) or raw(x)";
        const HANDLER: &str = "interpolation in an event attribute requires js(x) or raw(x)";
        const STYLE: &str = "interpolation in a style requires css(x) or raw(x)";
        const BARE: &str =
            "unquoted attribute interpolation is unsafe; quote the attribute or use raw(x)";
        const NAME: &str = "interpolation inside a tag or in a script URL requires raw(x)";
        match self.place {
            Place::Text | Place::Comment | Place::Declaration => None,
            Place::Eq => Some(BARE),
            Place::ElementText => match self.element.as_str() {
                "script" => (!js).then_some(SCRIPT),
                "style" => (!css).then_some(STYLE),
                _ => None,
            },
            Place::Value if self.quote.is_none() => Some(BARE),
            Place::Value => match attr_kind(&self.attr) {
                Attr::Plain => None,
                Attr::Script => (!js).then_some(HANDLER),
                Attr::Style => (!css).then_some(STYLE),
                Attr::Unknown => Some(NAME),
                Attr::Url => {
                    (self.scheme == Scheme::Done && url_blocked(&self.head)).then_some(NAME)
                }
            },
            Place::Lt | Place::Element | Place::Tag | Place::Name => Some(NAME),
        }
    }

    /// Go on by a value of any text.
    fn value(&mut self) {
        let before = self.place;
        match before {
            Place::Lt | Place::Element => {
                self.place = Place::Element;
                self.word = UNKNOWN.into();
            }
            Place::Tag | Place::Name => {
                self.place = Place::Name;
                self.attr = UNKNOWN.into();
            }
            Place::Eq => self.open_value(),
            Place::Comment => self.word = ".".into(),
            Place::ElementText => {
                self.script.value();
                self.word.clear();
            }
            Place::Value => self.script.value(),
            Place::Text | Place::Declaration => {}
        }
        if before == Place::Value && self.scheme != Scheme::Done {
            self.scheme = Scheme::Open;
            self.mixed = true;
        }
    }

    fn is_bare(&self) -> bool {
        self.place == Place::Value && self.quote.is_none()
    }

    fn in_tag(&self) -> bool {
        self.is_bare() || matches!(self.place, Place::Element | Place::Tag | Place::Name)
    }

    fn tag_element(&self) -> &str {
        match self.place {
            Place::Element => &self.word,
            _ => &self.element,
        }
    }
}

/// The position after a block that ended in `a` or in `b`.
fn join(a: At, b: At) -> At {
    if a.bad.is_some() {
        return a;
    }
    if b.bad.is_some() {
        return b;
    }
    let both_bare = a.is_bare() && b.is_bare() && a.attr == b.attr;
    if a.in_tag() && b.in_tag() && !both_bare {
        let (ea, eb) = (a.tag_element(), b.tag_element());
        let matters = |e: &str| e == UNKNOWN || TEXT_ELEMENTS.contains(&e);
        if ea != eb && (matters(ea) || matters(eb)) {
            let bad = Some("the branches of a block name different elements");
            return At { bad, ..a };
        }
        if a.place == b.place && a.word == b.word && a.attr == b.attr {
            return a;
        }
        if a.is_bare() || b.is_bare() {
            // Only the end of the value can follow.
            let bare = if a.is_bare() { a } else { b };
            return At {
                attr: UNKNOWN.into(),
                loose: true,
                ..bare
            };
        }
        // Whatever name goes on from here cannot be told.
        return At {
            place: Place::Name,
            element: ea.to_owned(),
            word: String::new(),
            attr: UNKNOWN.into(),
            ..a
        };
    }
    let mut out = a.clone();
    let mut same = a.place == b.place;
    match a.place {
        Place::Value | Place::Eq => {
            same = same
                && a.quote == b.quote
                && a.script.same_place(&b.script)
                && a.entity == b.entity;
            out.loose = a.loose || b.loose;
            if a.attr != b.attr {
                out.attr = UNKNOWN.into();
            }
            if a.scheme != b.scheme || a.head != b.head {
                let done = a.scheme == Scheme::Done && b.scheme == Scheme::Done;
                out.scheme = if done { Scheme::Done } else { Scheme::Open };
                // The less harmless start counts.
                if url_blocked(&b.head) {
                    out.head.clone_from(&b.head);
                }
            }
            out.mixed = a.mixed || b.mixed || (out.scheme == Scheme::Open && a.head != b.head);
        }
        Place::ElementText => {
            same = same && a.element == b.element && a.script.same_place(&b.script);
            if a.word != b.word {
                out.word.clear();
            }
        }
        Place::Comment if a.word != b.word => out.word = ".".into(),
        _ => {}
    }
    if !same {
        out.bad = Some("the branches of a block end in different kinds of places");
    }
    out
}

/// Follow the markup through `nodes`, starting at `at`. Stops at the first mistake.
pub(super) fn follow(nodes: &[Node], mut at: At) -> Result<At, TemplateDiag> {
    let unsafe_at = |why: &str, byte_offset| TemplateDiag {
        code: err::T004,
        message: format!("T004: {why}"),
        byte_offset,
    };
    let mut last = 0;
    for node in nodes {
        match node {
            Node::Lit(text) => at.read(text),
            Node::Interp {
                raw,
                js,
                css,
                offset,
                ..
            } => {
                last = *offset;
                if !raw && let Some(why) = at.refuses(*js, *css) {
                    return Err(unsafe_at(why, *offset));
                }
                at.value();
            }
            Node::Partial { offset, .. } => {
                last = *offset;
                at.value();
            }
            Node::If {
                then_body,
                else_body,
                ..
            } => at = join(follow(then_body, at.clone())?, follow(else_body, at)?),
            Node::For { body, .. } => {
                let once = follow(body, at.clone())?;
                let mut before = join(at.clone(), once);
                // A later round may start in another place than the first.
                if before != at && before.bad.is_none() {
                    let again = follow(body, before.clone())?;
                    before = join(before, again);
                }
                at = before;
            }
        }
        if let Some(why) = at.bad {
            return Err(unsafe_at(why, last));
        }
    }
    Ok(at)
}
