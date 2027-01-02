//! Values as JSON text: `sys_json_*` on the VM. Native programs have the same in
//! `c_emit/runtime.c`.

use std::io::Write;
use super_runtime::Value;

/// Encode any Super [`Value`] as RFC JSON text.
#[must_use]
pub fn encode_json_value(v: &Value) -> String {
    let mut out = Vec::with_capacity(64);
    write_value(&mut out, v);
    String::from_utf8(out).expect("JSON is written as UTF-8")
}

/// Dual-mode HTTP body: raw `str` passthrough, otherwise JSON-encode.
#[must_use]
pub fn encode_json_body(v: &Value) -> String {
    match v {
        Value::Str(s) => s.to_string(),
        other => encode_json_value(other),
    }
}

fn write_value(out: &mut Vec<u8>, v: &Value) {
    match v {
        Value::Null => out.extend_from_slice(b"null"),
        Value::Bool(b) => {
            if *b {
                out.extend_from_slice(b"true");
            } else {
                out.extend_from_slice(b"false");
            }
        }
        Value::Int(n) => push_i64(out, *n),
        // JSON has no NaN and no infinity.
        Value::Float(f) if !f.is_finite() => out.extend_from_slice(b"null"),
        Value::Float(f) => {
            let mut scratch = ryu::Buffer::new();
            out.extend_from_slice(scratch.format(*f).as_bytes());
        }
        Value::Str(s) => write_quoted_str(out, s),
        Value::Error(s) => write_quoted_str(out, s),
        Value::Bytes(b) => write_quoted_str(out, &String::from_utf8_lossy(b)),
        Value::Array(items) => {
            out.push(b'[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                write_value(out, item);
            }
            out.push(b']');
        }
        Value::ArrayF64(items) => {
            out.push(b'[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                write_value(out, &Value::Float(*item));
            }
            out.push(b']');
        }
        Value::ArrayI64(items) => {
            out.push(b'[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                write_value(out, &Value::Int(*item));
            }
            out.push(b']');
        }
        Value::Map(m) | Value::Struct { fields: m, .. } => write_object_fields(out, m),
        // `"Pending"`, or `{"Paid":{"amount":2.5}}` when the variant carries fields.
        Value::Sum { case, fields, .. } => {
            let variant = case.variant();
            if fields.is_empty() {
                write_quoted_str(out, variant);
            } else {
                out.push(b'{');
                write_quoted_str(out, variant);
                out.push(b':');
                write_object_fields(out, fields);
                out.push(b'}');
            }
        }
        Value::Optional(opt) => match opt {
            Some(inner) => write_value(out, inner),
            None => out.extend_from_slice(b"null"),
        },
        Value::Duration(ns) => push_i64(out, *ns),
        // Opaque host values — JSON null in wire encoding.
        Value::Range { start, end } => {
            out.push(b'[');
            push_i64(out, *start);
            out.push(b',');
            push_i64(out, *end);
            out.push(b']');
        }
        Value::Chan(_)
        | Value::Task(_)
        | Value::SharedInt(_)
        | Value::Shared(_)
        | Value::ExtRef { .. }
        | Value::ExtSlice { .. }
        | Value::Func(_)
        | Value::Closure { .. } => out.extend_from_slice(b"null"),
    }
}

fn write_object_fields(out: &mut Vec<u8>, fields: &super_runtime::Entries) {
    out.push(b'{');
    let mut entries: Vec<(&str, &Value)> = fields.iter().collect();
    entries.sort_unstable_by_key(|entry| entry.0);
    for (i, (name, value)) in entries.into_iter().enumerate() {
        if i > 0 {
            out.push(b',');
        }
        write_quoted_str(out, name);
        out.push(b':');
        write_value(out, value);
    }
    out.push(b'}');
}

fn write_quoted_str(out: &mut Vec<u8>, s: &str) {
    out.push(b'"');
    for ch in s.chars() {
        match ch {
            '"' => out.extend_from_slice(br#"\""#),
            '\\' => out.extend_from_slice(br#"\\"#),
            '\n' => out.extend_from_slice(br#"\n"#),
            '\r' => out.extend_from_slice(br#"\r"#),
            '\t' => out.extend_from_slice(br#"\t"#),
            // Only these have to be escaped (RFC 8259, section 7).
            c if c < ' ' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => {
                let mut enc = [0u8; 4];
                let slice = c.encode_utf8(&mut enc);
                out.extend_from_slice(slice.as_bytes());
            }
        }
    }
    out.push(b'"');
}

fn push_i64(out: &mut Vec<u8>, n: i64) {
    let mut scratch = itoa::Buffer::new();
    out.extend_from_slice(scratch.format(n).as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn encodes_scalars() {
        for (value, json) in [
            (Value::Null, "null"),
            (Value::Int(42), "42"),
            (Value::Bool(true), "true"),
            (Value::Float(1.0), "1.0"),
            (Value::Float(f64::NAN), "null"),
            (Value::Float(f64::NEG_INFINITY), "null"),
            (Value::Str("a\"b\u{1}".into()), r#""a\"b\u0001""#),
            (Value::Str("\u{7f}\u{85}".into()), "\"\u{7f}\u{85}\""),
        ] {
            assert_eq!(encode_json_value(&value), json);
        }
    }

    #[test]
    fn a_body_that_is_text_stays_as_it_is() {
        assert_eq!(encode_json_body(&Value::Str("raw".into())), "raw");
        assert_eq!(encode_json_value(&Value::Str("raw".into())), r#""raw""#);
        let fields = HashMap::from([("error", Value::Str("empty body".into()))]);
        assert_eq!(
            encode_json_body(&Value::Map(fields.into())),
            r#"{"error":"empty body"}"#
        );
    }

    fn random_value(rng: &mut u64, depth: u32) -> Value {
        fn next(rng: &mut u64) -> u64 {
            *rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
            *rng >> 8
        }
        let kinds = if depth > 4 { 5 } else { 8 };
        match next(rng) % kinds {
            0 => Value::Null,
            1 => Value::Bool(next(rng).is_multiple_of(2)),
            2 => Value::Int(next(rng) as i64 - (1 << 55)),
            3 => Value::Float(f64::from_bits(next(rng) << 8)),
            4 => {
                let chars = (0..next(rng) % 32).map(|_| char::from_u32(next(rng) as u32 % 0x3000));
                Value::Str(chars.map(Option::unwrap_or_default).collect())
            }
            5 => {
                let items = (0..next(rng) % 6).map(|_| random_value(rng, depth + 1));
                Value::Array(items.collect())
            }
            6 => {
                let fields =
                    (0..next(rng) % 5).map(|j| (format!("k{j}"), random_value(rng, depth + 1)));
                Value::Map(fields.collect::<HashMap<_, _>>().into())
            }
            _ => Value::Optional(Some(Box::new(random_value(rng, depth + 1)))),
        }
    }

    /// Every value gives JSON that another reader accepts. `SUPER_JSON_FUZZ_SECS` sets how long.
    #[test]
    fn random_values_give_valid_json() {
        use std::time::{Duration, Instant};
        let secs = std::env::var("SUPER_JSON_FUZZ_SECS").ok();
        let secs = secs.and_then(|s| s.parse().ok()).unwrap_or(1);
        let deadline = Instant::now() + Duration::from_secs(secs);
        let mut rng = 0xFEED_CAFE_u64;
        while Instant::now() < deadline {
            let value = random_value(&mut rng, 0);
            let json = encode_json_value(&value);
            if let Err(e) = serde_json::from_str::<serde_json::Value>(&json) {
                panic!("{e}: {json} from {value:?}");
            }
        }
    }
}
