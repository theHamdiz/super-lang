//! Text values of the VM.

use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::{Deref, DerefMut, Range};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, LazyLock};

/// Text. Clones share their storage until one of them is changed, as arrays and maps do, so
/// handing a large text around costs nothing.
///
/// It is used like the `String` inside; borrowing that mutably makes this holder the only one.
#[derive(
    Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(from = "String", into = "String")]
pub struct Text(Arc<Body>);

#[derive(Default)]
struct Body {
    text: String,
    /// Where a character was found last: its number in the upper half, its byte in the lower
    /// one. A loop over the characters by number goes on from there instead of starting over.
    seek: AtomicU64,
}

impl Clone for Body {
    fn clone(&self) -> Self {
        Self::from(self.text.clone())
    }
}

impl From<String> for Body {
    fn from(text: String) -> Self {
        let seek = AtomicU64::new(0);
        Self { text, seek }
    }
}

impl PartialEq for Body {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text
    }
}

impl Eq for Body {}

impl PartialOrd for Body {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Body {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.text.cmp(&other.text)
    }
}

impl Hash for Body {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.text.hash(state);
    }
}

/// The byte `count` characters after the byte `from`, or `None` when the text ends before.
fn skip(text: &str, from: usize, count: usize) -> Option<usize> {
    let rest = &text.as_bytes()[from..];
    if rest.get(..count)?.is_ascii() {
        return Some(from + count);
    }
    let mut starts = text[from..].char_indices().map(|(at, _)| at);
    match starts.nth(count) {
        Some(at) => Some(from + at),
        None => (text[from..].chars().count() == count).then_some(text.len()),
    }
}

impl Text {
    /// The byte where character `n` starts, or `None` when there are fewer than `n` characters.
    fn seek(&self, n: usize) -> Option<usize> {
        let found = self.0.seek.load(Relaxed);
        let (at, byte) = ((found >> 32) as usize, (found & 0xffff_ffff) as usize);
        let to = if at <= n {
            skip(self, byte, n - at)?
        } else if at - n < n {
            // Nearer from the end of what is known.
            let mut before = self[..byte].char_indices().rev().map(|(at, _)| at);
            before.nth(at - n - 1)?
        } else {
            skip(self, 0, n)?
        };
        if let (Ok(n), Ok(to)) = (u32::try_from(n), u32::try_from(to)) {
            self.0
                .seek
                .store(u64::from(n) << 32 | u64::from(to), Relaxed);
        }
        Some(to)
    }

    /// Character `n`, if there is one.
    pub fn char_at(&self, n: usize) -> Option<char> {
        // No text has more characters than bytes.
        if n >= self.len() {
            return None;
        }
        self[self.seek(n)?..].chars().next()
    }

    /// The characters in `range`, as far as there are any.
    pub fn part(&self, range: Range<usize>) -> &str {
        if range.start >= range.end || range.start >= self.len() {
            return "";
        }
        let Some(from) = self.seek(range.start) else {
            return "";
        };
        // A text of one-byte characters has as many as bytes; the end is often far behind it.
        let end = range.end.min(self.len());
        let to = self.seek(end).unwrap_or(self.len());
        &self[from..to]
    }

    /// Add `more` at the end. What is known about the characters stays true.
    pub fn push_str(&mut self, more: &str) {
        Arc::make_mut(&mut self.0).text.push_str(more);
    }

    /// The text of one character. The common ones exist once.
    pub fn of_char(c: char) -> Self {
        static ASCII: LazyLock<[Text; 128]> =
            LazyLock::new(|| std::array::from_fn(|at| char::from(at as u8).to_string().into()));
        match ASCII.get(c as usize) {
            Some(text) => text.clone(),
            None => c.to_string().into(),
        }
    }

    /// The text itself, copied only when someone else still holds it.
    pub fn into_string(self) -> String {
        Arc::unwrap_or_clone(self.0).text
    }
}

impl Deref for Text {
    type Target = String;

    fn deref(&self) -> &String {
        &self.0.text
    }
}

impl DerefMut for Text {
    fn deref_mut(&mut self) -> &mut String {
        let body = Arc::make_mut(&mut self.0);
        *body.seek.get_mut() = 0;
        &mut body.text
    }
}

impl<T: ?Sized> AsRef<T> for Text
where
    String: AsRef<T>,
{
    fn as_ref(&self) -> &T {
        self.0.text.as_ref()
    }
}

impl From<String> for Text {
    fn from(text: String) -> Self {
        Self(Arc::new(text.into()))
    }
}

impl From<&str> for Text {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

impl FromIterator<char> for Text {
    fn from_iter<I: IntoIterator<Item = char>>(chars: I) -> Self {
        String::from_iter(chars).into()
    }
}

impl From<Text> for String {
    fn from(text: Text) -> Self {
        text.into_string()
    }
}

impl PartialEq<str> for Text {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for Text {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for Text {
    fn eq(&self, other: &String) -> bool {
        self.0.text == *other
    }
}

impl PartialEq<Text> for String {
    fn eq(&self, other: &Text) -> bool {
        *self == other.0.text
    }
}

impl fmt::Debug for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl fmt::Display for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn characters_are_found_from_everywhere() {
        for source in ["", "a", "hello", "aé日😀z", "ééééééé", "abc日def日ghi日"] {
            let text = Text::from(source);
            let chars: Vec<char> = source.chars().collect();
            let n = chars.len() + 2;
            // Every step from one position to another, forwards and backwards.
            for (a, b) in (0..n).flat_map(|a| (0..n).map(move |b| (a, b))) {
                assert_eq!(text.char_at(a), chars.get(a).copied(), "{source} {a}");
                assert_eq!(text.char_at(b), chars.get(b).copied(), "{source} {a} {b}");
                let part: String = chars.iter().skip(a).take(b.saturating_sub(a)).collect();
                assert_eq!(text.part(a..b), part, "{source} {a}..{b}");
            }
        }
    }

    #[test]
    fn a_changed_text_forgets_where_its_characters_were() {
        let mut text = Text::from("éa");
        assert_eq!(text.char_at(1), Some('a'));
        text.push_str("ü");
        assert_eq!(text.char_at(2), Some('ü'));
        text.insert(0, 'x');
        assert_eq!(text.char_at(1), Some('é'));
        let other = text.clone();
        text.clear();
        assert_eq!((text.char_at(0), other.char_at(3)), (None, Some('ü')));
    }
}
