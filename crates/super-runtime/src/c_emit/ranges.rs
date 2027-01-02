//! Range checks in front of a loop instead of in it.
//!
//! The indexes in an inner loop are mostly its counter with something added that stays the same. Then
//! the first and the last one tell whether all of them are in range. If they are, a copy of the loop
//! runs that does not check them, which the C compiler can turn into vector code. Otherwise the
//! loop runs as it was written and stops the program where it should.
//!
//! A few bytes read or written one after the other are mostly the parts of one number. The C
//! compiler sees that in statements which follow each other, but not in a loop. So the copy of such
//! a loop has every round written out.

use super::outline::take_brace_block;
use super::share::loop_head;
use std::collections::HashMap;

/// Shorter loops of a known length are unrolled, checks included.
const FEWEST_ROUNDS: i64 = 8;
/// More tests than this in front of a loop are not worth it.
const MOST_TESTS: usize = 16;
/// The rounds that are written out: the bytes of the largest number.
const MOST_WRITTEN: i64 = 8;

/// `code` with a copy without checks for each inner loop that allows it.
pub fn check_before_loops(code: &str) -> String {
    let lines: Vec<&str> = code.lines().collect();
    let mut out = String::with_capacity(code.len());
    let mut at = 0;
    while at < lines.len() {
        if let Some((counter, first, end)) = loop_head(lines[at]) {
            let (whole, after) = take_brace_block(&lines, at);
            let body = &lines[at + 1..after - 1];
            let inner = !body.iter().any(|line| starts_loop(line));
            // The ends are mostly set right in front of the loop.
            let value = |end: &str| {
                let set = lines[at.saturating_sub(2)..at].iter().rev();
                let mut set = set.filter_map(|line| plain_assignment(line.trim()));
                number(end).or_else(|| set.find(|(name, _)| *name == end).and_then(|s| number(s.1)))
            };
            let ends = value(first).zip(value(end));
            let range = Range {
                counter,
                first,
                end,
                ends,
            };
            if inner && let Some(both) = range.with_copy(&whole, body) {
                out.push_str(&both);
                at = after;
                continue;
            }
        }
        out.push_str(lines[at]);
        out.push('\n');
        at += 1;
    }
    out
}

fn starts_loop(line: &str) -> bool {
    let line = line.trim_start();
    line.starts_with("for (") || line.starts_with("while (") || line.starts_with("do ")
}

struct Range<'a> {
    counter: &'a str,
    first: &'a str,
    end: &'a str,
    /// Both of them, if they are known.
    ends: Option<(i64, i64)>,
}

/// `counter * times + plus`, where `plus` is C code that has one value during the whole loop.
#[derive(Clone, Debug, PartialEq)]
struct Linear {
    times: i64,
    plus: String,
}

impl Range<'_> {
    fn with_copy(&self, whole: &str, body: &[&str]) -> Option<String> {
        let known = Known::of(self.counter, body);
        if known.changes(self.first) || known.changes(self.end) {
            return None;
        }
        if let Some((test, rounds)) = self.written_out(&known, body) {
            return Some(format!(
                "    if ({test}) {{\n{rounds}    }} else {{\n{whole}    }}\n"
            ));
        }
        if let (Some(first), Some(end)) = (number(self.first), number(self.end))
            && end - first < FEWEST_ROUNDS
        {
            return None;
        }
        let mut tests: Vec<String> = Vec::new();
        let mut copy = whole.lines().next()?.to_owned() + "\n";
        for (at, line) in body.iter().enumerate() {
            let mut rest = *line;
            while let Some((before, check, after)) = next_check(rest) {
                copy.push_str(before);
                let free = !known.changes(check.count);
                let index = known.linear(check.index, at).filter(|_| free);
                match index {
                    Some(index) => {
                        let test = self.test(&index, check.count);
                        if !tests.contains(&test) {
                            tests.push(test);
                        }
                        copy.push_str(&format!("({})", check.index));
                        rest = after;
                    }
                    None => {
                        // Its arguments may have checks of their own.
                        copy.push_str(CHECK);
                        copy.push('(');
                        rest = &rest[before.len() + CHECK.len() + 1..];
                    }
                }
            }
            copy.push_str(rest);
            copy.push('\n');
        }
        if tests.is_empty() || tests.len() > MOST_TESTS {
            return None;
        }
        copy.push_str(whole.lines().last()?);
        Some(format!(
            "    if ({}) {{\n{copy}\n    }} else {{\n{}    }}\n",
            tests.join(" && "),
            rename_labels(whole)
        ))
    }

    /// The rounds of a short loop over bytes one after the other, and the test for all of them.
    /// Each list gets a pointer to where the loop begins in it.
    fn written_out(&self, known: &Known<'_>, body: &[&str]) -> Option<(String, String)> {
        let (first, end) = self.ends?;
        let jumps = |line: &&str| {
            let line = line.trim();
            line.ends_with(":;") || words(line).any(|(_, w)| LEAVES.contains(&w))
        };
        if !(2..=MOST_WRITTEN).contains(&(end - first)) || body.iter().any(jumps) {
            return None;
        }
        let (mut tests, mut starts, mut round) = (Vec::new(), String::new(), String::new());
        for (at, line) in body.iter().enumerate() {
            let mut rest = *line;
            while let Some((before, check, after)) = next_check(rest) {
                let index = known.linear(check.index, at)?;
                let (start, list) =
                    before
                        .strip_suffix('[')?
                        .char_indices()
                        .rev()
                        .find_map(|(at, c)| {
                            (c != '_' && !c.is_ascii_alphanumeric())
                                .then(|| before[..before.len() - 1].split_at(at + c.len_utf8()))
                        })?;
                if !list.ends_with("_au8")
                    || start.ends_with(['.', '>'])
                    || index.times != 1
                    || known.changes(check.count)
                    || known.changes(list)
                {
                    return None;
                }
                let test = self.test(&index, check.count);
                let which = tests.iter().position(|t| *t == test).unwrap_or_else(|| {
                    let name = format!("{}_{}", self.counter, tests.len());
                    starts.push_str(&format!(
                        "    uint8_t *const {name} = {list} + ({});\n",
                        index.plus
                    ));
                    tests.push(test);
                    tests.len() - 1
                });
                round.push_str(&format!("{start}{0}_{which}[{0}]", self.counter));
                rest = after.strip_prefix(']')?;
            }
            round.push_str(rest);
            round.push('\n');
        }
        if tests.is_empty() {
            return None;
        }
        let mut out = starts;
        for at in first..end {
            let counter = self.counter;
            out.push_str(&format!(
                "    {{ const int64_t {counter} = {at}LL;\n{round}    }}\n"
            ));
        }
        Some((tests.join(" && "), out))
    }

    fn test(&self, index: &Linear, count: &str) -> String {
        let Linear { times, plus } = index;
        if *times == 0 {
            return format!("(uint64_t)({plus}) < (uint64_t)({count})");
        }
        let at = |counter: String| match times {
            1 => format!("{counter} + ({plus})"),
            _ => format!("({counter}) * {times}LL + ({plus})"),
        };
        let (low, high) = (at(self.first.to_owned()), at(format!("{} - 1", self.end)));
        let (low, high) = if *times < 0 { (high, low) } else { (low, high) };
        let all = format!("sup_span({low}, {high}, {count})");
        match times {
            1 | -1 => all,
            // The products do not overflow then.
            _ => format!(
                "(uint64_t)({} - {}) < 1ull << 40 && {all}",
                self.end, self.first
            ),
        }
    }
}

/// The variables that the body of a loop changes.
struct Known<'a> {
    counter: &'a str,
    /// Set by one statement that runs in every round: its line and the value.
    once: HashMap<&'a str, (usize, &'a str)>,
    changed: Vec<&'a str>,
}

impl<'a> Known<'a> {
    fn of(counter: &'a str, body: &[&'a str]) -> Self {
        let mut once: HashMap<&str, (usize, &str)> = HashMap::new();
        let mut changed: Vec<&str> = Vec::new();
        let mut depth = 0;
        // Labels that a jump further up goes to.
        let mut awaited: Vec<&str> = Vec::new();
        for (at, line) in body.iter().enumerate() {
            let text = line.trim();
            if let Some(label) = text.strip_suffix(":;") {
                awaited.retain(|to| *to != label);
            }
            let set = plain_assignment(text).filter(|_| depth == 0 && awaited.is_empty());
            for name in assigned(text) {
                match set {
                    Some((to, value)) if to == name && !changed.contains(&name) => {
                        once.insert(name, (at, value));
                    }
                    _ => _ = once.remove(name),
                }
                changed.push(name);
            }
            if let Some(jump) = text.split("goto ").nth(1) {
                awaited.push(jump.split(';').next().unwrap_or(jump));
            }
            depth += text.matches('{').count() as i64 - text.matches('}').count() as i64;
        }
        Self {
            counter,
            once,
            changed,
        }
    }

    /// Can `code` have another value in another round?
    fn changes(&self, code: &str) -> bool {
        // A call or an element may.
        code.contains(['(', '[', '*'])
            || words(code).any(|(_, word)| word == self.counter || self.changed.contains(&word))
    }

    /// The value of `code` in line `at`.
    fn linear(&self, code: &str, at: usize) -> Option<Linear> {
        let mut parser = Parser {
            known: self,
            at,
            rest: code,
        };
        let value = parser.sum()?;
        parser.rest.trim().is_empty().then_some(value)
    }
}

/// Reads sums and products of integers.
struct Parser<'a, 'b> {
    known: &'a Known<'b>,
    at: usize,
    rest: &'a str,
}

impl Parser<'_, '_> {
    fn eat(&mut self, sign: &str) -> bool {
        let rest = self.rest.trim_start();
        let found = rest.strip_prefix(sign);
        self.rest = found.unwrap_or(rest);
        found.is_some()
    }

    fn sum(&mut self) -> Option<Linear> {
        let mut left = self.product()?;
        loop {
            let sign = if self.eat("+") {
                1
            } else if self.eat("-") {
                -1
            } else {
                return Some(left);
            };
            let right = self.product()?;
            left = Linear {
                times: left.times.checked_add(right.times * sign)?,
                plus: match (sign, left.plus.as_str(), right.plus.as_str()) {
                    (_, _, "0LL") => left.plus,
                    (1, "0LL", _) => right.plus,
                    (1, a, b) => format!("({a} + {b})"),
                    (_, a, b) => format!("({a} - {b})"),
                },
            };
        }
    }

    fn product(&mut self) -> Option<Linear> {
        let mut left = self.value()?;
        while self.eat("*") {
            let right = self.value()?;
            let (some, times) = if left.times == 0 {
                (right, left)
            } else {
                (left, right)
            };
            if times.times != 0 {
                return None;
            }
            left = Linear {
                times: match some.times {
                    0 => 0,
                    n => n.checked_mul(number(&times.plus)?)?,
                },
                plus: match some.plus.as_str() {
                    "0LL" => some.plus,
                    plus => format!("({plus} * {})", times.plus),
                },
            };
            if left.times.abs() > 1 << 16 {
                return None;
            }
        }
        Some(left)
    }

    fn value(&mut self) -> Option<Linear> {
        if self.eat("(") {
            let inside = self.sum()?;
            return self.eat(")").then_some(inside);
        }
        let rest = self.rest.trim_start();
        let size = rest
            .find(|c: char| c != '_' && !c.is_ascii_alphanumeric())
            .unwrap_or(rest.len());
        let (word, rest) = rest.split_at(size);
        self.rest = rest;
        let fixed = |code: &str| {
            Some(Linear {
                times: 0,
                plus: code.to_owned(),
            })
        };
        if word == self.known.counter {
            return Some(Linear {
                times: 1,
                plus: "0LL".into(),
            });
        }
        if number(word).is_some() {
            return fixed(word);
        }
        // A call, an element or a field.
        if word.is_empty() || !word.ends_with("_i") || rest.starts_with(['(', '[', '.', '-']) {
            return None;
        }
        match self.known.once.get(word) {
            Some(&(line, value)) if line < self.at => self.known.linear(value, line),
            _ if self.known.changed.contains(&word) => None,
            _ => fixed(word),
        }
    }
}

fn number(code: &str) -> Option<i64> {
    code.strip_suffix("LL").unwrap_or(code).parse().ok()
}

/// The variable and the value of `name = value;`.
fn plain_assignment(line: &str) -> Option<(&str, &str)> {
    let (name, value) = line.strip_suffix(';')?.split_once(" = ")?;
    let word = |c: char| c == '_' || c.is_ascii_alphanumeric();
    (name.chars().all(word) && !value.contains(';')).then_some((name, value))
}

/// The names in `code` with their places. What follows a `.` is a field.
fn words(code: &str) -> impl Iterator<Item = (usize, &str)> {
    let word = |c: char| c == '_' || c.is_ascii_alphanumeric();
    let mut at = 0;
    std::iter::from_fn(move || {
        at += code[at..].find(word)?;
        let from = at;
        at += code[at..].find(|c| !word(c)).unwrap_or(code.len() - at);
        Some((from, &code[from..at]))
    })
    .filter(|(at, _)| !code[..*at].ends_with('.') && !code[..*at].ends_with("->"))
}

/// Variables that `line` may change: what stands in front of an assignment, or gives away its address.
fn assigned(line: &str) -> Vec<&str> {
    let mut found = Vec::new();
    for (at, word) in words(line) {
        if word.starts_with(|c: char| c.is_ascii_digit()) {
            continue;
        }
        let before = line[..at].trim_end();
        // The rest of a place: `.x`, `->x`.
        let mut after = &line[at + word.len()..];
        while let Some(field) = after.strip_prefix('.').or(after.strip_prefix("->")) {
            let end = field.find(|c: char| c != '_' && !c.is_ascii_alphanumeric());
            after = &field[end.unwrap_or(field.len())..];
        }
        let after = after.trim_start();
        let sets = after.starts_with('=') && !after.starts_with("==")
            || after.starts_with("++")
            || after.starts_with("--")
            || ["+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "<<=", ">>="]
                .iter()
                .any(|sign| after.starts_with(sign));
        let given = before.ends_with('&') && !before.ends_with("&&")
            || before.ends_with("++")
            || before.ends_with("--");
        if sets || given {
            found.push(word);
        }
    }
    found
}

const CHECK: &str = "sup_ix";

/// Words that go somewhere else than to the next statement.
const LEAVES: [&str; 4] = ["goto", "break", "continue", "return"];

/// A checked index in C code: `sup_ix(index, count)`.
struct Check<'a> {
    count: &'a str,
    index: &'a str,
}

/// The first check in `code`, and what stands before and after it.
fn next_check(code: &str) -> Option<(&str, Check<'_>, &str)> {
    let (at, _) = words(code).find(|(_, word)| *word == CHECK)?;
    let inside = code[at + CHECK.len()..].strip_prefix('(')?;
    let mut depth = 0;
    let mut parts = Vec::new();
    let mut from = 0;
    let mut end = None;
    for (at, c) in inside.char_indices() {
        match c {
            // A text could have any sign in it.
            '"' | '\'' => return None,
            '(' | '[' | '{' => depth += 1,
            ')' if depth == 0 => {
                end = Some(at);
                break;
            }
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(inside[from..at].trim());
                from = at + 1;
            }
            _ => {}
        }
    }
    let end = end?;
    parts.push(inside[from..end].trim());
    let [index, count] = parts[..] else {
        return None;
    };
    let check = Check { count, index };
    Some((&code[..at], check, &inside[end + 1..]))
}

/// A label may stand only once in a function.
fn rename_labels(code: &str) -> String {
    let labels: Vec<&str> = code
        .lines()
        .filter_map(|line| line.trim().strip_suffix(":;"))
        .collect();
    let mut out = String::with_capacity(code.len());
    for line in code.lines() {
        let text = line.trim();
        let mut line = line.to_owned();
        for label in &labels {
            if text.strip_suffix(":;") == Some(label) {
                line = format!("  {label}_checked:;");
            }
            line = line.replace(&format!("goto {label};"), &format!("goto {label}_checked;"));
        }
        out.push_str(&line);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loop_of(lines: &[&str]) -> String {
        let body: String = lines.iter().map(|l| format!("      {l}\n")).collect();
        format!("    for (int64_t i7 = it7_lo; i7 < it7_hi; ++i7) {{\n{body}    }}\n")
    }

    /// The test in front of the copy, or nothing if there is none.
    fn test_of(lines: &[&str]) -> Option<String> {
        let out = check_before_loops(&loop_of(lines));
        let test = out.lines().next()?.trim().strip_prefix("if (")?;
        Some(test.strip_suffix(") {")?.to_owned())
    }

    #[test]
    fn indexes_that_follow_the_counter_are_tested_first() {
        let out = check_before_loops(&loop_of(&[
            "l3_i = i7;",
            "t1_f = l0_af[sup_ix((l3_i + l9_i), l0_af_n)];",
        ]));
        assert!(
            out.starts_with("    if (sup_span(it7_lo + (l9_i), it7_hi - 1 + (l9_i), l0_af_n)) {\n"),
            "{out}"
        );
        assert!(out.contains("t1_f = l0_af[((l3_i + l9_i))];"), "{out}");
        assert!(out.contains("sup_ix((l3_i + l9_i), l0_af_n)"), "{out}");
    }

    #[test]
    fn multiples_and_bytes() {
        let test = test_of(&[
            "l4_i = (i7 * 8LL);",
            "t2_i = (int64_t)l1_au8[sup_ix((l4_i + 3LL), l1_au8_n)];",
        ]);
        let test = test.unwrap();
        assert!(test.contains("(it7_lo) * 8LL + (3LL)"), "{test}");
        assert!(test.contains("(it7_hi - 1) * 8LL + (3LL)"), "{test}");
    }

    #[test]
    fn a_falling_index_has_its_ends_swapped() {
        let test = test_of(&["t1_i = l0_ai[sup_ix((l5_i - i7), l0_ai_n)];"]).unwrap();
        assert!(test.starts_with("sup_span((it7_hi - 1) * -1LL"), "{test}");
    }

    #[test]
    fn what_changes_in_the_loop_is_checked_in_it() {
        // An index that the loop computes, and one that depends on the round before.
        assert_eq!(
            test_of(&["l2_i = l0_ai[l1_i];", "t = l0_ai[sup_ix(l2_i, l0_ai_n)];"]),
            None
        );
        assert_eq!(
            test_of(&["t = l0_ai[sup_ix(l2_i, l0_ai_n)];", "l2_i = i7;"]),
            None
        );
        assert_eq!(
            test_of(&["l2_i += 1;", "t = l0_ai[sup_ix(l2_i, l0_ai_n)];"]),
            None
        );
        // The list may grow.
        assert_eq!(
            test_of(&[
                "l0_ai = sup_grow(l0_ai, &l0_ai_n);",
                "t = l0_ai[sup_ix(i7, l0_ai_n)];"
            ]),
            None
        );
        // A jump can go around the assignment.
        assert_eq!(
            test_of(&[
                "if (!(l5_i)) goto L_3;",
                "l2_i = i7;",
                "L_3:;",
                "t = l0_ai[sup_ix(l2_i, l0_ai_n)];",
            ]),
            None
        );
    }

    #[test]
    fn a_few_bytes_are_written_out() {
        let code = "    it7_lo = 0LL;\n    it7_hi = 4LL;\n".to_owned()
            + &loop_of(&[
                "l3_i = i7;",
                "t1_i = (int64_t)l0_au8[sup_ix((l3_i + l9_i), l0_au8_n)];",
                "l2_i = (l2_i | sup_shl(t1_i, (8LL * l3_i)));",
            ]);
        let out = check_before_loops(&code);
        assert!(
            out.contains("if (sup_span(it7_lo + (l9_i), it7_hi - 1 + (l9_i), l0_au8_n)) {"),
            "{out}"
        );
        assert!(
            out.contains("uint8_t *const i7_0 = l0_au8 + (l9_i);"),
            "{out}"
        );
        assert_eq!(out.matches("t1_i = (int64_t)i7_0[i7];").count(), 4, "{out}");
        assert_eq!(out.matches("for (").count(), 1, "{out}");
        // Not if a round may end early, nor for a long loop.
        let early = code.replace("l3_i = i7;", "if (l3_i) break;");
        assert!(!check_before_loops(&early).contains("i7_0"));
        let long = code.replace("4LL", "9LL");
        assert!(!check_before_loops(&long).contains("i7_0"));
    }

    #[test]
    fn labels_stay_unique() {
        let out = check_before_loops(&loop_of(&[
            "if (!(l5_i)) goto L_3;",
            "l0_ai[sup_ix(i7, l0_ai_n)] = 1LL;",
            "L_3:;",
        ]));
        assert_eq!(out.matches("L_3:;").count(), 1, "{out}");
        assert_eq!(out.matches("L_3_checked:;").count(), 1, "{out}");
        assert_eq!(out.matches("goto L_3_checked;").count(), 1, "{out}");
    }
}
