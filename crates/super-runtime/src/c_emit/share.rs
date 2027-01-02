//! Loops whose rounds several threads share.
//!
//! The lowering marks a loop with [`MARK`] once it has proved that its rounds only have sums and
//! different elements in common. Such a loop moves into a function of its own, which every thread
//! runs with variables of its own; `sup_share` in `runtime.c` hands out the rounds.

use super::outline::{FrameField, take_brace_block};
use std::fmt::Write as _;

/// Stands in the line above a loop, followed by the names of the sums.
pub const MARK: &str = "#pragma sup_share";

/// What the loops of a function can refer to.
pub struct Around<'a> {
    pub name: &'a str,
    pub params: &'a str,
    pub decls: &'a str,
    /// Its variables, also the parameters.
    pub fields: &'a [FrameField],
}

/// `body` with every marked loop replaced by a call, and the functions for those loops.
pub fn share_loops(around: &Around, body: &str) -> (String, String) {
    let lines: Vec<&str> = body.lines().collect();
    let (mut out, mut functions) = (String::with_capacity(body.len()), String::new());
    let mut at = 0;
    let mut count = 0;
    while at < lines.len() {
        let head = lines[at].trim().strip_prefix(MARK).and_then(|told| {
            let (count, first, end) = loop_head(lines.get(at + 1)?)?;
            Some((told, count, first, end))
        });
        let Some((told, counter, first, end)) = head else {
            if !lines[at].trim().starts_with(MARK) {
                out.push_str(lines[at]);
                out.push('\n');
            }
            at += 1;
            continue;
        };
        let (text, after) = take_brace_block(&lines, at + 1);
        let inside = text.split_once('\n').map_or("", |(_, inside)| inside);
        let sums: Vec<&str> = told.split_whitespace().collect();
        let named = |name: &str| mentions(inside, name);
        let used: Vec<&FrameField> = around.fields.iter().filter(|f| named(&f.name)).collect();
        count += 1;
        let own = format!("{}_share{count}", around.name);

        let _ = writeln!(functions, "struct {own} {{");
        for field in &used {
            let _ = writeln!(functions, "  {}{};", field.cty, field.name);
        }
        // C has no empty structs.
        let _ = writeln!(functions, "  int64_t _;\n}};");
        let _ = writeln!(
            functions,
            "static void {own}(void *with, SupShare *share) {{"
        );
        let _ = writeln!(functions, "  struct {own} *of = with;");
        for field in &used {
            let from = if sums.contains(&field.name.as_str()) {
                "0".to_owned()
            } else {
                format!("of->{}", field.name)
            };
            // What the parameters promise holds in here, too.
            let alone = format!("restrict {}", field.name);
            let word = if mentions(around.params, &alone) {
                "restrict "
            } else {
                ""
            };
            let _ = writeln!(functions, "  {}{word}{} = {from};", field.cty, field.name);
        }
        // Room for lists of a fixed length belongs to a round.
        for line in around.decls.lines().filter(|line| line.contains('[')) {
            let room = line
                .split('[')
                .next()
                .and_then(|l| l.split_whitespace().last());
            if room.is_some_and(named) {
                let _ = writeln!(functions, "{line}");
            }
        }
        let _ = writeln!(functions, "  int64_t from, to;");
        let _ = writeln!(functions, "  while (sup_rounds(share, &from, &to))");
        let _ = writeln!(
            functions,
            "    for (int64_t {counter} = from; {counter} < to; ++{counter}) {{"
        );
        functions.push_str(inside);
        if !sums.is_empty() {
            functions.push_str("  sup_share_lock();\n");
            for sum in &sums {
                let _ = writeln!(functions, "  of->{sum} += {sum};");
            }
            functions.push_str("  sup_share_unlock();\n");
        }
        functions.push_str("}\n\n");

        let given: Vec<String> = used
            .iter()
            .filter(|f| !sums.contains(&f.name.as_str()))
            .map(|f| format!(".{0} = {0}", f.name))
            .collect();
        let _ = writeln!(out, "    {{ struct {own} of = {{{}}};", given.join(", "));
        let _ = writeln!(out, "    sup_share({own}, &of, {first}, {end});");
        for sum in &sums {
            let _ = writeln!(out, "    {sum} += of.{sum};");
        }
        out.push_str("    }\n");
        at = after;
    }
    (out, functions)
}

/// Counter, first value and end of `for (int64_t i = a; i < b; ++i) {`.
pub fn loop_head(line: &str) -> Option<(&str, &str, &str)> {
    let head = line.trim().strip_prefix("for (int64_t ")?;
    let (count, rest) = head.split_once(" = ")?;
    let (first, rest) = rest.split_once("; ")?;
    let rest = rest.strip_prefix(count)?.strip_prefix(" < ")?;
    let (end, step) = rest.split_once("; ++")?;
    (step == format!("{count}) {{")).then_some((count, first, end))
}

fn mentions(code: &str, name: &str) -> bool {
    let word = |c: Option<char>| c.is_some_and(|c| c == '_' || c.is_ascii_alphanumeric());
    code.match_indices(name).any(|(at, _)| {
        !word(code[..at].chars().next_back()) && !word(code[at + name.len()..].chars().next())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_marked_loop_becomes_a_function() {
        let field = |cty: &str, name: &str| FrameField {
            cty: cty.into(),
            name: name.into(),
        };
        let fields = [
            field("int64_t *", "l0_ai"),
            field("int64_t ", "l1_i"),
            field("int64_t ", "l10_i"),
        ];
        let around = Around {
            name: "f",
            params: "int64_t *restrict l0_ai, int64_t it3_hi",
            decls: "",
            fields: &fields,
        };
        let body = "    l1_i = 0;\n#pragma sup_share l1_i\n    for (int64_t i3 = 0LL; i3 < it3_hi; ++i3) {\n      l1_i = l1_i + l0_ai[i3];\n    }\n    done();\n";
        let (body, functions) = share_loops(&around, body);
        assert_eq!(
            body,
            "    l1_i = 0;\n    { struct f_share1 of = {.l0_ai = l0_ai};\n    sup_share(f_share1, &of, 0LL, it3_hi);\n    l1_i += of.l1_i;\n    }\n    done();\n"
        );
        assert!(functions.contains("  int64_t l1_i = 0;\n"), "{functions}");
        assert!(
            functions.contains("  int64_t *restrict l0_ai = of->l0_ai;\n"),
            "{functions}"
        );
        assert!(functions.contains("  of->l1_i += l1_i;\n"), "{functions}");
        assert!(!functions.contains("l10_i"), "{functions}");
    }

    #[test]
    fn other_loops_stay_as_they_are() {
        let body = "    for (int64_t i3 = 0; i3 < n; ++i3) {\n    }\n";
        let around = Around {
            name: "f",
            params: "",
            decls: "",
            fields: &[],
        };
        assert_eq!(share_loops(&around, body), (body.into(), String::new()));
    }
}
