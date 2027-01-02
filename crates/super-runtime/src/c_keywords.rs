//! C23 keywords that cannot be emitted as identifiers.
//!
//! [`C_KEYWORDS`] is the keyword set of ISO C23 §6.4.1: the primary spellings,
//! the obsolescent underscore spellings that are still keywords, and the
//! interchange-float keywords `cc -std=c23` reserves. A Super name that
//! sanitizes to one of these is emitted with a trailing `_` (`short` becomes
//! `short_`). String keys stay untouched, so field lookup still uses the
//! source name.

/// Every keyword reserved by ISO C23 §6.4.1, sorted for binary search.
pub const C_KEYWORDS: &[&str] = &[
    "_Alignas",
    "_Alignof",
    "_Atomic",
    "_BitInt",
    "_Bool",
    "_Complex",
    "_Decimal128",
    "_Decimal32",
    "_Decimal64",
    "_Float128",
    "_Float128x",
    "_Float16",
    "_Float32",
    "_Float32x",
    "_Float64",
    "_Float64x",
    "_Generic",
    "_Imaginary",
    "_Noreturn",
    "_Static_assert",
    "_Thread_local",
    "alignas",
    "alignof",
    "auto",
    "bool",
    "break",
    "case",
    "char",
    "const",
    "constexpr",
    "continue",
    "default",
    "do",
    "double",
    "else",
    "enum",
    "extern",
    "false",
    "float",
    "for",
    "goto",
    "if",
    "inline",
    "int",
    "long",
    "nullptr",
    "register",
    "restrict",
    "return",
    "short",
    "signed",
    "sizeof",
    "static",
    "static_assert",
    "struct",
    "switch",
    "thread_local",
    "true",
    "typedef",
    "typeof",
    "typeof_unqual",
    "union",
    "unsigned",
    "void",
    "volatile",
    "while",
];

/// Lower-case names that the C headers of some system define as macros for something other than
/// a name, sorted for binary search. A field `stdout` would become a call on Windows.
const C_MACROS: &[&str] = &[
    "abnormal_termination",
    "cdecl",
    "environ",
    "errno",
    "exception_code",
    "far",
    "h_addr",
    "h_errno",
    "math_errhandling",
    "near",
    "pascal",
    "s6_addr",
    "s6_addr16",
    "s6_addr32",
    "s6_bytes",
    "s6_words",
    "s_addr",
    "s_host",
    "s_imp",
    "s_impno",
    "s_lh",
    "s_net",
    "sa_handler",
    "sa_sigaction",
    "si_addr",
    "si_addr_lsb",
    "si_arch",
    "si_band",
    "si_call_addr",
    "si_fd",
    "si_int",
    "si_lower",
    "si_overrun",
    "si_pid",
    "si_pkey",
    "si_ptr",
    "si_status",
    "si_stime",
    "si_syscall",
    "si_timerid",
    "si_uid",
    "si_upper",
    "si_utime",
    "si_value",
    "sigev_notify_attributes",
    "sigev_notify_function",
    "st_atime",
    "st_ctime",
    "st_mtime",
    "stderr",
    "stdin",
    "stdout",
    "sys_errlist",
    "sys_nerr",
];

/// Whether C code cannot use `name` for a thing of its own.
fn is_taken(name: &str) -> bool {
    is_c_keyword(name) || C_MACROS.binary_search(&name).is_ok() || is_macro_name(name)
}

/// `NULL`, `SIGINT`, `PRId64`: the headers of each system have thousands of macros like these.
fn is_macro_name(name: &str) -> bool {
    let formats = ["PRI", "SCN"].iter().any(|p| name.starts_with(p));
    let upper = |b: u8| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_';
    name.contains(|c: char| c.is_ascii_uppercase()) && (formats || name.bytes().all(upper))
}

pub fn is_c_keyword(name: &str) -> bool {
    C_KEYWORDS.binary_search(&name).is_ok()
}

/// Would the `__` at character `at` of `source` read as the start of an escaped character?
pub(crate) fn reads_as_escape(source: &str, at: usize) -> bool {
    let mut rest = source.chars().skip(at);
    let mut next = || rest.next().unwrap_or(' ');
    let hex = |c: char| matches!(c, '0'..='9' | 'a'..='f');
    next() == '_' && next() == '_' && hex(next()) && hex(next())
}

/// Turn a Super name into a C identifier.
///
/// Non-identifier characters become `_`. A leading digit is prefixed with `_`.
/// A result that is a [`C_KEYWORDS`] entry or a macro of the C headers gains a trailing `_`, and
/// so does one that looks like such a result: `int` and `int_` stay two names.
pub fn c_ident(source: &str) -> String {
    let mut out = c_spelling(source);
    if is_taken(out.trim_end_matches('_')) || is_taken(&out) {
        out.push('_');
    }
    out
}

/// `source` in the letters that C allows, for a name with something of ours in front:
/// `SuperURL` is no keyword or macro, whatever `URL` is.
pub(crate) fn c_spelling(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    for (i, ch) in source.chars().enumerate() {
        if ch == '_' && reads_as_escape(source, i) {
            out.push_str("__5f");
        } else if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else if ch == super_core::names::SCOPE_MARK {
            out.push_str("__m");
        } else {
            // `Box[i64]` and `Box_i64_` are two types.
            out.push_str(&format!("__{:x}", ch as u32));
        }
        if i == 0 && out.as_bytes().first().is_some_and(u8::is_ascii_digit) {
            out.insert(0, '_');
        }
    }
    if out.is_empty() {
        return "_anon".to_string();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keyword_list_is_sorted_and_unique() {
        assert!(C_KEYWORDS.is_sorted());
        let mut unique = C_KEYWORDS.to_vec();
        unique.dedup();
        assert_eq!(unique.len(), C_KEYWORDS.len());
        assert_eq!(C_KEYWORDS.len(), 66);
    }

    #[test]
    fn macros_of_the_c_headers_are_renamed() {
        assert!(C_MACROS.is_sorted());
        assert_eq!(c_ident("stdout"), "stdout_");
        assert_eq!(c_ident("near"), "near_");
        assert_eq!(c_ident("std_out"), "std_out");
        for name in ["NULL", "NAN", "SIGINT", "INT64_MAX", "I", "PRId64"] {
            assert_eq!(c_ident(name), format!("{name}_"));
        }
        assert_eq!(c_ident("Null"), "Null");
        assert_eq!(c_ident("_1"), "_1");
    }

    #[test]
    fn every_c_keyword_is_renamed_and_ordinary_names_are_not() {
        for word in C_KEYWORDS {
            let escaped = c_ident(word);
            assert_eq!(escaped, format!("{word}_"), "{word}");
            assert!(!is_c_keyword(&escaped), "{escaped} is still a keyword");
        }
        assert_eq!(c_ident("balance"), "balance");
        assert_eq!(c_ident("short_"), "short__");
        assert_eq!(c_ident("content-type"), "content__2dtype");
        assert_eq!(c_ident("Short"), "Short");
        assert_eq!(c_ident(""), "_anon");
        assert_eq!(c_ident("1int"), "_1int");
    }
}
