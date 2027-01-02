//! Counting the ones of a number with one instruction.
//!
//! Without an instruction for it, one adds up neighbouring bits, then pairs, then groups of four:
//!
//! ```text
//! x = v - ((v >>> 1) & 0x5555555555555555)
//! x = (x & 0x3333333333333333) + ((x >>> 2) & 0x3333333333333333)
//! x = (x + (x >>> 4)) & 0x0f0f0f0f0f0f0f0f
//! (x * 0x0101010101010101) >>> 56
//! ```
//!
//! C compilers know these steps, but only for a number without a sign. So the last one is said to
//! them in their own words. The others stay in case their values are used.

/// `code` with a call of `__builtin_popcountll` for the last of these steps.
pub fn count_ones(code: &str) -> String {
    let lines: Vec<&str> = code.lines().collect();
    let mut out = String::with_capacity(code.len());
    let mut at = 0;
    while at < lines.len() {
        if let Some(steps) = lines.get(at..at + 4)
            && let Some((bits, count)) = counted(steps)
        {
            let name = format!("ones{at}");
            out.push_str(&format!("    const uint64_t {name} = (uint64_t){bits};\n"));
            for step in &steps[..3] {
                out.push_str(step);
                out.push('\n');
            }
            out.push_str(&format!(
                "    {count} = (int64_t)__builtin_popcountll({name});\n"
            ));
            at += 4;
            continue;
        }
        out.push_str(lines[at]);
        out.push('\n');
        at += 1;
    }
    out
}

/// The variable whose ones the four `steps` count, and the one that gets the number.
fn counted<'a>(steps: &[&'a str]) -> Option<(&'a str, &'a str)> {
    let sides = |at: usize| steps[at].trim().strip_suffix(';')?.split_once(" = ");
    let (x, first) = sides(0)?;
    let bits = first.strip_prefix('(')?.split_once(" - ")?.0;
    let name = |c: char| c == '_' || c.is_ascii_alphanumeric();
    let (count, last) = sides(3)?;
    let expected = [
        format!("({bits} - (sup_ushr({bits}, 1LL) & 6148914691236517205LL))"),
        format!("(({x} & 3689348814741910323LL) + (sup_ushr({x}, 2LL) & 3689348814741910323LL))"),
        format!("(({x} + sup_ushr({x}, 4LL)) & 1085102592571150095LL)"),
        format!("sup_ushr(({x} * 72340172838076673LL), 56LL)"),
    ];
    let same = bits.chars().all(name)
        && first == expected[0]
        && sides(1)? == (x, &expected[1])
        && sides(2)? == (x, &expected[2])
        && last == expected[3];
    same.then_some((bits, count))
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEPS: &str = "\
    l1_i = (l0_i - (sup_ushr(l0_i, 1LL) & 6148914691236517205LL));
    l1_i = ((l1_i & 3689348814741910323LL) + (sup_ushr(l1_i, 2LL) & 3689348814741910323LL));
    l1_i = ((l1_i + sup_ushr(l1_i, 4LL)) & 1085102592571150095LL);
    ret1_i = sup_ushr((l1_i * 72340172838076673LL), 56LL);
";

    #[test]
    fn the_ones_of_a_number_are_counted_at_once() {
        let out = count_ones(STEPS);
        assert!(
            out.starts_with("    const uint64_t ones0 = (uint64_t)l0_i;\n"),
            "{out}"
        );
        assert!(
            out.ends_with("ret1_i = (int64_t)__builtin_popcountll(ones0);\n"),
            "{out}"
        );
    }

    #[test]
    fn other_steps_stay_as_they_are() {
        // Another mask, and another number in the second step.
        for (from, to) in [
            ("6148914691236517205", "5"),
            ("sup_ushr(l1_i, 2LL)", "sup_ushr(l2_i, 2LL)"),
        ] {
            let code = STEPS.replace(from, to);
            assert_eq!(count_ones(&code), code);
        }
    }
}
