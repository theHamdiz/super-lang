//! Names that the compiler tells apart although the source spells them the same.

use std::borrow::Cow;

/// Separates a name from the number of the file it belongs to. The character is in Unicode's
/// private use area, and the module loader rejects source that contains it.
pub const SCOPE_MARK: char = '\u{E000}';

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
    use super::{SCOPE_MARK, plain};

    #[test]
    fn marks_are_not_shown() {
        assert_eq!(plain("helper2"), "helper2");
        let text = format!("`helper{SCOPE_MARK}12` of Box{SCOPE_MARK}3{{x: 1}}");
        assert_eq!(plain(&text), "`helper` of Box{x: 1}");
    }
}
