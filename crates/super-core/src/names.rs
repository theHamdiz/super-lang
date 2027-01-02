//! Names that the compiler tells apart although the source spells them the same.

use std::borrow::Cow;

/// Separates a name from the number of the file it belongs to. The character is in Unicode's
/// private use area, and the module loader rejects source that contains it.
pub const SCOPE_MARK: char = '\u{E000}';

/// The first number that stands for a name which a file cannot use. What is wrong with it is said
/// where the name turns out to mean nothing else.
pub const HIDDEN: u32 = 4_000_000;

/// The number of variables that had to make room for a definition of the same name, which a macro
/// uses next to them.
pub const APART: u32 = 5_000_000;

/// What `xs.reduce(first, step)` calls the result so far: `acc`, unless `step` is a function, whose
/// parameter it is. An `acc` in there is somebody else's.
pub fn result_so_far(function: bool) -> String {
    match function {
        true => format!("acc{SCOPE_MARK}{APART}"),
        false => "acc".to_owned(),
    }
}

/// The name in the source of a variable that has the number [`APART`].
pub fn apart(text: &str) -> Option<&str> {
    let (name, number) = text.rsplit_once(SCOPE_MARK)?;
    (number.parse() == Ok(APART)).then_some(name)
}

/// The definition `text` of some file, without the number of the file.
pub fn of_any_file(text: &str) -> &str {
    match text.rsplit_once(SCOPE_MARK) {
        Some((name, number)) if number.parse().is_ok_and(|file: u32| file < HIDDEN) => name,
        _ => text,
    }
}

/// Added to the number of the file that a word in the template of a macro was written in. No name
/// keeps such a number once names are looked up.
pub const WRITTEN_IN: u32 = 6_000_000;

/// `text` with a mark that says which file it was written in, unless it has one.
pub fn written_in(text: &str, file: u32) -> String {
    match writer(text) {
        Some(_) => text.to_owned(),
        None => format!("{text}{SCOPE_MARK}{}", WRITTEN_IN + file),
    }
}

/// The text before the mark of [`written_in`] at its end, and the file.
pub fn writer(text: &str) -> Option<(&str, u32)> {
    let (text, number) = text.rsplit_once(SCOPE_MARK)?;
    let file = number.parse::<u32>().ok()?.checked_sub(WRITTEN_IN)?;
    Some((text, file))
}

/// `text` without the marks of [`written_in`], if it has any. The path `a.b` may have two.
pub fn unwritten(text: &str) -> Option<String> {
    let mut parts = text.split(SCOPE_MARK);
    let mut out = parts.next()?.to_owned();
    let mut found = false;
    for part in parts {
        let rest = part.trim_start_matches(|c: char| c.is_ascii_digit());
        let number = &part[..part.len() - rest.len()];
        if number.parse::<u32>().is_ok_and(|n| n >= WRITTEN_IN) {
            found = true;
            out.push_str(rest);
        } else {
            out.push(SCOPE_MARK);
            out.push_str(part);
        }
    }
    found.then_some(out)
}

/// `text` with every name as the source spells it.
pub fn plain(text: &str) -> Cow<'_, str> {
    let Some(first) = text.find(SCOPE_MARK) else {
        return Cow::Borrowed(text);
    };
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..first]);
    for part in text[first..].split(SCOPE_MARK).skip(1) {
        out.push_str(part.trim_start_matches(|c: char| c.is_ascii_digit()));
    }
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::{SCOPE_MARK, plain, unwritten, writer, written_in};

    #[test]
    fn words_know_their_file() {
        let word = written_in("total", 7);
        assert_eq!(writer(&word), Some(("total", 7)));
        assert_eq!(written_in(&word, 9), word);
        assert_eq!(writer("total"), None);
        assert_eq!(writer(&format!("total{SCOPE_MARK}12")), None);
        let path = format!("{word}.{}", written_in("Item", 7));
        assert_eq!(unwritten(&path).as_deref(), Some("total.Item"));
        let own = format!("Box{SCOPE_MARK}12.{word}");
        let expected = format!("Box{SCOPE_MARK}12.total");
        assert_eq!(unwritten(&own), Some(expected));
        assert_eq!(unwritten(&format!("Box{SCOPE_MARK}12")), None);
    }

    #[test]
    fn marks_are_not_shown() {
        assert_eq!(plain("helper2"), "helper2");
        let text = format!("`helper{SCOPE_MARK}12` of Box{SCOPE_MARK}3{{x: 1}}");
        assert_eq!(plain(&text), "`helper` of Box{x: 1}");
    }
}
