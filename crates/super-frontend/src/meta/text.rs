//! The functions of the host on text and bytes that code may call while compiling. They only
//! compute, so each gives what the host gives when the program runs.

use super::CtValue;

/// Where character `at` of `s` starts, or `None` past the end.
fn start_of(s: &str, at: usize) -> Option<usize> {
    let ends = std::iter::once(s.len());
    s.char_indices().map(|(byte, _)| byte).chain(ends).nth(at)
}

fn at_least_zero(n: i64) -> usize {
    usize::try_from(n.max(0)).unwrap_or(usize::MAX)
}

/// `s[lo..hi]` in bytes, if the text has all of them.
fn bytes(s: &str, lo: i64, hi: i64) -> Option<&[u8]> {
    s.as_bytes()
        .get(usize::try_from(lo).ok()?..usize::try_from(hi).ok()?)
}

fn find_bytes(s: &str, needle: &str, from: i64, limit: usize) -> i64 {
    let from = at_least_zero(from);
    let limit = limit.min(s.len());
    if needle.is_empty() || from >= limit {
        return -1;
    }
    let mut windows = s.as_bytes()[from..limit].windows(needle.len());
    let found = windows.position(|window| window == needle.as_bytes());
    found.map_or(-1, |at| (at + from) as i64)
}

/// The byte that an element of a list of bytes stands for.
fn byte(value: &CtValue) -> Option<u8> {
    match value {
        CtValue::Int(n) => Some(*n as u8),
        _ => None,
    }
}

pub(super) fn call(name: &str, args: &[CtValue]) -> Option<CtValue> {
    use CtValue::{Array, Bool, Int, Str};
    Some(match (name, args) {
        ("sys_str_len", [Str(s)]) => Int(s.chars().count() as i64),
        ("sys_byte_len", [Str(s)]) => Int(s.len() as i64),
        ("sys_ord", [Str(s)]) => Int(s.chars().next().map_or(-1, |c| i64::from(u32::from(c)))),
        ("sys_chr", [Int(code)]) => {
            let found = u32::try_from(*code).ok().and_then(char::from_u32);
            Str(found.map(String::from).unwrap_or_default())
        }
        ("sys_str_find", [Str(_), Str(needle), Int(start)]) if needle.is_empty() => Int(*start),
        ("sys_str_find", [Str(s), Str(needle), Int(start)]) => {
            let from = at_least_zero(*start);
            let found = start_of(s, from).and_then(|byte| {
                let off = s[byte..].find(needle.as_str())?;
                Some(from + s[byte..byte + off].chars().count())
            });
            Int(found.map_or(-1, |at| at as i64))
        }
        ("sys_str_match_at", [Str(s), Str(needle), Int(at)]) => Bool(
            needle.is_empty()
                || usize::try_from(*at)
                    .ok()
                    .and_then(|at| start_of(s, at))
                    .is_some_and(|byte| s[byte..].starts_with(needle.as_str())),
        ),
        ("sys_str_push_ascii", [Str(s), Int(code)]) => {
            Str(format!("{s}{}", char::from(*code as u8)))
        }
        ("sys_str_push_i64", [Str(s), Int(n)]) => Str(format!("{s}{n}")),
        ("sys_byte_at", [Str(s), Int(at)]) => {
            let found = usize::try_from(*at)
                .ok()
                .and_then(|at| s.as_bytes().get(at));
            Int(found.map_or(-1, |byte| i64::from(*byte)))
        }
        ("sys_byte_slice", [Str(s), Int(lo), Int(hi)]) => {
            let [lo, hi] = [lo, hi].map(|at| at_least_zero(*at).min(s.len()));
            Str(s.get(lo..hi).unwrap_or_default().to_owned())
        }
        ("sys_byte_find", [Str(s), Str(needle), Int(from)]) => {
            Int(find_bytes(s, needle, *from, usize::MAX))
        }
        ("sys_byte_find_limit", [Str(s), Str(needle), Int(from), Int(limit)]) => {
            Int(find_bytes(s, needle, *from, at_least_zero(*limit)))
        }
        ("sys_byte_match_at", [Str(s), Str(needle), Int(at)]) => {
            let end = at.saturating_add(needle.len() as i64);
            Bool(needle.is_empty() || bytes(s, *at, end) == Some(needle.as_bytes()))
        }
        ("sys_byte_eq_range", [Str(s), Int(lo), Int(hi), Str(t)]) => {
            Bool(bytes(s, *lo, *hi) == Some(t.as_bytes()))
        }
        ("sys_byte_eq_ranges", [Str(a), Int(a0), Int(a1), Str(b), Int(b0), Int(b1)]) => {
            let left = bytes(a, *a0, *a1);
            Bool(left.is_some() && left == bytes(b, *b0, *b1))
        }
        ("sys_str_to_bytes", [Str(s)]) => Array(s.bytes().map(|b| Int(i64::from(b))).collect()),
        ("sys_bytes_to_str", [Array(items)]) => {
            let bytes: Option<Vec<u8>> = items.iter().map(byte).collect();
            Str(String::from_utf8_lossy(&bytes?).into_owned())
        }
        ("sys_parse_float", [Str(s)]) => match s.parse::<f64>() {
            // `inf` and `nan` are no numbers in any Super format.
            Ok(x) if s.bytes().any(|b| b.is_ascii_digit()) => CtValue::Float(x),
            _ => CtValue::Null,
        },
        _ => return None,
    })
}
