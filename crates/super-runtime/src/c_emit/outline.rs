//! Automatic outlining of oversized C function bodies.
//!
//! Aggressive comptime unrolling and monomorphization can produce single C functions
//! large enough that GCC/Clang refuse to inline callees, spill locals, or degrade
//! register allocation. When a lowered body exceeds
//! [`super::DEFAULT_OUTLINE_STMT_THRESHOLD`], cohesive regions (outer `for` loops first,
//! then contiguous statement packs) are extracted into helper `static` functions that
//! take an explicit frame pointer (`T *restrict fr`).

use super::share::MARK;
use std::collections::HashMap;
use std::fmt::Write as _;

/// Default maximum emitted C statements before a function body is outlined.
pub const DEFAULT_OUTLINE_STMT_THRESHOLD: usize = 1500;

/// One local / parameter field that lives in an outlining frame.
#[derive(Clone, Debug)]
pub struct FrameField {
    pub cty: String,
    pub name: String,
}

/// Result of outlining one oversized function definition.
#[derive(Clone, Debug)]
pub struct OutlineResult {
    /// `typedef struct { … } <frame_ty>;` plus helper `static` definitions.
    pub helpers: String,
    /// Replacement function body (decls + calls into helpers + epilogue).
    pub body: String,
    /// Number of helper functions emitted.
    #[allow(dead_code)] // inspected by unit tests and diagnostics
    pub helper_count: usize,
}

/// Count approximate C statements in `src` (semicolons + control-flow openers).
pub fn count_stmts(src: &str) -> usize {
    let mut n = 0usize;
    for line in src.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with("/*") || t.starts_with("//") || t.starts_with("*") {
            continue;
        }
        n += t.matches(';').count();
        if t.starts_with("for ")
            || t.starts_with("for(")
            || t.starts_with("while ")
            || t.starts_with("while(")
            || t.starts_with("if ")
            || t.starts_with("if(")
            || t.starts_with("switch ")
            || t.starts_with("switch(")
        {
            n += 1;
        }
    }
    n
}

/// Parse declaration lines like `    int64_t l0_i = 0;` into frame fields.
pub fn parse_decl_fields(decls: &str) -> Vec<FrameField> {
    let mut fields = Vec::new();
    for line in decls.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with("/*") {
            continue;
        }
        // Skip stack arrays: `alignas(64) double a0_buf[32];`
        if t.contains('[') {
            continue;
        }
        if let Some(field) = parse_scalar_decl(t) {
            fields.push(field);
        }
    }
    fields
}

fn parse_scalar_decl(t: &str) -> Option<FrameField> {
    let t = t.trim_end_matches(';').trim();
    // Strip initializer.
    let lhs = t.split('=').next()?.trim();
    // Normalize `T *name` / `T* name` / `T * name` into separate tokens.
    let normalized = lhs.replace('*', " * ");
    let mut parts: Vec<&str> = normalized
        .split_whitespace()
        .filter(|p| !matches!(*p, "static" | "volatile" | "register" | "alignas(64)"))
        .collect();
    if parts.len() < 2 {
        return None;
    }
    let name = parts.pop()?.to_string();
    if !is_ident(&name) {
        return None;
    }
    // Join type tokens: `int64_t` + `*` → `int64_t *`
    let mut cty = String::new();
    for p in parts {
        if p == "*" {
            if !cty.is_empty() && !cty.ends_with(' ') {
                cty.push(' ');
            }
            cty.push('*');
        } else {
            if !cty.is_empty() {
                cty.push(' ');
            }
            cty.push_str(p);
        }
    }
    if !cty.ends_with(' ') {
        cty.push(' ');
    }
    Some(FrameField { cty, name })
}

fn is_ident(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c == '_' || c.is_ascii_alphabetic() => {}
        _ => return false,
    }
    chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
}

/// Split a function body into top-level regions: each outer `for`/`while` is one region,
/// and runs of other statements are packed until they approach `pack_limit`.
///
/// The mark of a shared loop immediately above it is glued to that loop region so outlining
/// never inserts statements between the two.
pub fn split_regions(body: &str, pack_limit: usize) -> Vec<String> {
    let lines: Vec<&str> = body.lines().collect();
    let mut regions = Vec::new();
    let mut i = 0usize;
    let mut pack = String::new();
    let mut pack_stmts = 0usize;
    let arrays = local_arrays(&lines);
    // Lines below this one belong to the pack at hand.
    let mut open = 0usize;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim_start();
        let is_loop = (trimmed.starts_with("for ")
            || trimmed.starts_with("for(")
            || trimmed.starts_with("while ")
            || trimmed.starts_with("while("))
            && trimmed.contains('{');

        if is_loop {
            // Peel trailing mark / par-note lines out of the current pack and attach them
            // to the loop region (must sit directly above the `for`).
            let mut glued = String::new();
            if !pack.is_empty() {
                let mut pack_lines: Vec<&str> = pack.lines().collect();
                let mut peel: Vec<String> = Vec::new();
                while let Some(last) = pack_lines.last() {
                    let t = last.trim();
                    if t.is_empty()
                        || t.starts_with(MARK)
                        || t.starts_with("/* par:")
                        || t.starts_with("/*@MARK")
                    {
                        peel.push(pack_lines.pop().unwrap().to_string());
                        continue;
                    }
                    break;
                }
                pack = pack_lines.iter().map(|l| format!("{l}\n")).collect();
                pack_stmts = count_stmts(&pack);
                for line in peel.into_iter().rev() {
                    glued.push_str(&line);
                    glued.push('\n');
                }
                if !pack.is_empty() {
                    regions.push(std::mem::take(&mut pack));
                    pack_stmts = 0;
                }
            }
            let (block, next) = take_brace_block(&lines, i);
            glued.push_str(&block);
            regions.push(glued);
            i = next;
            continue;
        }

        pack.push_str(line);
        pack.push('\n');
        pack_stmts += count_stmts(line);
        for id in line.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
            open = open.max(arrays.get(id).map_or(0, |last| last + 1));
        }
        i += 1;
        if pack_stmts >= pack_limit && i >= open {
            regions.push(std::mem::take(&mut pack));
            pack_stmts = 0;
        }
    }
    if !pack.is_empty() {
        regions.push(pack);
    }
    // Merge tiny adjacent regions so we do not emit a helper per semicolon.
    merge_small_regions(regions, pack_limit)
}

/// Text that only works inside the function it was written for: jumps, returns, labels, buffers in
/// its frame, and the pointers of `@` parameters.
fn must_stay(region: &str) -> bool {
    let numbered = |id: &str, prefix: &str| {
        let rest = id.strip_prefix(prefix).unwrap_or("");
        !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())
    };
    region
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|id| {
            matches!(id, "goto" | "return" | "ret_len")
                || id.ends_with("_buf")
                || numbered(id, "L_")
                || numbered(id, "m")
        })
}

/// The last line that uses each array that the body declares, as for the arguments of a call. Such
/// an array is declared where it is filled, so its lines belong together.
fn local_arrays<'a>(lines: &[&'a str]) -> HashMap<&'a str, usize> {
    let declared = lines.iter().filter_map(|line| declared_array(line));
    let mut last: HashMap<&str, usize> = declared.map(|name| (name, 0)).collect();
    for (i, line) in lines.iter().enumerate() {
        for id in line.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
            if let Some(at) = last.get_mut(id) {
                *at = i;
            }
        }
    }
    last
}

/// The name in a line such as `SuperVal parts5[80];`.
fn declared_array(line: &str) -> Option<&str> {
    let (head, _) = line.trim_start().split_once('[')?;
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | ' ' | '*');
    let (_, name) = head
        .rsplit_once([' ', '*'])
        .filter(|_| head.chars().all(plain))?;
    is_ident(name).then_some(name)
}

pub fn take_brace_block(lines: &[&str], start: usize) -> (String, usize) {
    let mut out = String::new();
    let mut depth = 0i32;
    let mut i = start;
    while i < lines.len() {
        let line = lines[i];
        out.push_str(line);
        out.push('\n');
        for ch in line.chars() {
            match ch {
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => {}
            }
        }
        i += 1;
        if depth <= 0 && i > start {
            break;
        }
    }
    (out, i)
}

fn merge_small_regions(regions: Vec<String>, pack_limit: usize) -> Vec<String> {
    if regions.is_empty() {
        return regions;
    }
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut cur_n = 0usize;
    for r in regions {
        let n = count_stmts(&r);
        if cur.is_empty() {
            cur = r;
            cur_n = n;
            continue;
        }
        if cur_n + n <= pack_limit {
            cur.push_str(&r);
            cur_n += n;
        } else {
            out.push(std::mem::take(&mut cur));
            cur = r;
            cur_n = n;
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Outline `body` when it exceeds `threshold` statements.
///
/// `fn_stem` is the C function name without signature (e.g. `super_u_hot_3`).
/// `fields` are locals/params that must round-trip through the frame.
/// `param_names` are by-value parameters already in scope in the outer function — they are
/// copied into the frame before the first helper call.
pub fn outline_if_needed(
    fn_stem: &str,
    decls: &str,
    body: &str,
    fields: &[FrameField],
    threshold: usize,
) -> Option<OutlineResult> {
    if threshold == 0 {
        return None;
    }
    let total = count_stmts(body);
    if total <= threshold {
        return None;
    }
    // Target ~half the threshold per helper so GCC/Clang stay well under inlining cliffs.
    let pack_limit = (threshold / 2).max(64);
    let regions = split_regions(body, pack_limit);
    if regions.len() <= 1
        && count_stmts(regions.first().map(|s| s.as_str()).unwrap_or("")) <= threshold
    {
        // Single region still oversized (one giant loop) — outline its interior.
        return outline_giant_loop(fn_stem, decls, body, fields, threshold);
    }
    if regions.len() <= 1 {
        return outline_giant_loop(fn_stem, decls, body, fields, threshold);
    }

    let frame_ty = format!("{fn_stem}_fr");
    let mut helpers = String::new();
    let _ = writeln!(
        helpers,
        "/* outlined: {total} stmts > threshold {threshold} */"
    );
    let _ = writeln!(helpers, "typedef struct {frame_ty} {{");
    for f in fields {
        emit_frame_field(&mut helpers, f);
    }
    // Always keep a scratch int for loop indices when fields are empty.
    if fields.is_empty() {
        let _ = writeln!(helpers, "  int64_t _outline_pad;");
    }
    let _ = writeln!(helpers, "}} {frame_ty};");

    let _ = decls; // Locals stay declared in the outer function; helpers get them via `fr`.
    let mut new_body = String::new();
    let _ = writeln!(new_body, "  {frame_ty} fr;");
    for f in fields {
        let _ = writeln!(new_body, "  fr.{} = {};", f.name, f.name);
    }

    let mut helper_count = 0usize;
    for (hi, region) in regions.iter().enumerate() {
        let n = count_stmts(region);
        // A shared loop gets a function of its own.
        if region.contains(MARK) || must_stay(region) {
            for f in fields {
                let _ = writeln!(new_body, "  {} = fr.{};", f.name, f.name);
            }
            new_body.push_str(region);
            for f in fields {
                let _ = writeln!(new_body, "  fr.{} = {};", f.name, f.name);
            }
            continue;
        }
        // Keep tiny prologue/epilogue packs inline in the outer function.
        if n < 8 && (hi == 0 || hi + 1 == regions.len()) {
            // Sync from frame → locals for packs that still run in the outer fn.
            for f in fields {
                let _ = writeln!(new_body, "  {} = fr.{};", f.name, f.name);
            }
            new_body.push_str(region);
            for f in fields {
                let _ = writeln!(new_body, "  fr.{} = {};", f.name, f.name);
            }
            continue;
        }
        let hname = format!("{fn_stem}_ol{hi}");
        let _ = writeln!(helpers, "static void {hname}({frame_ty} *restrict fr) {{");
        for f in fields {
            let _ = writeln!(helpers, "  {}{} = fr->{};", f.cty, f.name, f.name);
        }
        helpers.push_str(&indent_block(region, "  "));
        for f in fields {
            let _ = writeln!(helpers, "  fr->{} = {};", f.name, f.name);
        }
        let _ = writeln!(helpers, "}}");
        let _ = writeln!(new_body, "  {hname}(&fr);");
        helper_count += 1;
    }

    for f in fields {
        let _ = writeln!(new_body, "  {} = fr.{};", f.name, f.name);
    }

    if helper_count == 0 {
        return None;
    }
    Some(OutlineResult {
        helpers,
        body: new_body,
        helper_count,
    })
}

fn indent_block(block: &str, prefix: &str) -> String {
    let mut out = String::new();
    for line in block.lines() {
        if line.trim().is_empty() {
            out.push('\n');
            continue;
        }
        // Body lines already carry their own indent; keep relative shape under `prefix`.
        let stripped = line.strip_prefix("    ").unwrap_or(line);
        out.push_str(prefix);
        out.push_str(stripped);
        out.push('\n');
    }
    out
}

fn emit_frame_field(out: &mut String, f: &FrameField) {
    // `cty` already carries a trailing space (`int64_t ` / `int64_t * `).
    let _ = writeln!(out, "  {}{};", f.cty, f.name);
}

/// Outline the interior of a single giant `for`/`while` when the whole body is one region.
fn outline_giant_loop(
    fn_stem: &str,
    decls: &str,
    body: &str,
    fields: &[FrameField],
    threshold: usize,
) -> Option<OutlineResult> {
    let lines: Vec<&str> = body.lines().collect();
    let mut loop_start = None;
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim_start();
        if (t.starts_with("for ")
            || t.starts_with("for(")
            || t.starts_with("while ")
            || t.starts_with("while("))
            && t.contains('{')
        {
            loop_start = Some(i);
            break;
        }
    }
    let start = loop_start?;
    // The mark of a loop goes with it.
    let mut pragma_lo = start;
    while pragma_lo > 0 {
        let prev = lines[pragma_lo - 1].trim();
        if prev.is_empty()
            || prev.starts_with(MARK)
            || prev.starts_with("/* par:")
            || prev.starts_with("/*@MARK")
        {
            pragma_lo -= 1;
            continue;
        }
        break;
    }
    let (loop_block, after) = take_brace_block(&lines, start);
    let loop_stmts = count_stmts(&loop_block);
    if loop_stmts <= threshold {
        return None;
    }

    // Peel header `for (...) {` and trailing `}`.
    let mut loop_lines: Vec<&str> = loop_block.lines().collect();
    if loop_lines.len() < 3 {
        return None;
    }
    let header = loop_lines.remove(0).to_string();
    let induct = for_induction_var(&header);
    // Drop closing brace line.
    while loop_lines
        .last()
        .is_some_and(|l| l.trim() == "}" || l.trim().is_empty())
    {
        let last = loop_lines.last().map(|s| s.trim().to_string());
        loop_lines.pop();
        if last.as_deref() == Some("}") {
            break;
        }
    }
    let interior: String = loop_lines.iter().map(|l| format!("{l}\n")).collect();
    let threads = |l: &&str| l.contains(MARK);
    if count_stmts(&interior) < 8
        || must_stay(&interior)
        || lines[pragma_lo..start].iter().any(threads)
    {
        return None;
    }

    let frame_ty = format!("{fn_stem}_fr");
    let hname = format!("{fn_stem}_ol_loop");
    let mut helpers = String::new();
    let _ = writeln!(
        helpers,
        "/* outlined giant loop: {loop_stmts} stmts > threshold {threshold} */"
    );
    let _ = writeln!(helpers, "typedef struct {frame_ty} {{");
    for f in fields {
        emit_frame_field(&mut helpers, f);
    }
    if fields.is_empty() {
        let _ = writeln!(helpers, "  int64_t _outline_pad;");
    }
    let _ = writeln!(helpers, "}} {frame_ty};");
    let induct_param = induct
        .as_ref()
        .map(|v| format!(", int64_t {v}"))
        .unwrap_or_default();
    let _ = writeln!(
        helpers,
        "static void {hname}({frame_ty} *restrict fr{induct_param}) {{"
    );
    for f in fields {
        let _ = writeln!(helpers, "  {}{} = fr->{};", f.cty, f.name, f.name);
    }
    helpers.push_str(&indent_block(&interior, "  "));
    for f in fields {
        let _ = writeln!(helpers, "  fr->{} = {};", f.name, f.name);
    }
    let _ = writeln!(helpers, "}}");

    let _ = decls;
    let mut new_body = String::new();
    // Preamble before any pragma attached to the loop.
    for line in &lines[..pragma_lo] {
        new_body.push_str(line);
        new_body.push('\n');
    }
    let _ = writeln!(new_body, "  {frame_ty} fr;");
    for f in fields {
        let _ = writeln!(new_body, "  fr.{} = {};", f.name, f.name);
    }
    // Re-emit pragma lines so they sit directly above the `for`.
    for line in &lines[pragma_lo..start] {
        new_body.push_str(line);
        new_body.push('\n');
    }
    // Rewrite loop to call helper each iteration.
    new_body.push_str(&header);
    new_body.push('\n');
    let induct_arg = induct
        .as_ref()
        .map(|v| format!(", {v}"))
        .unwrap_or_default();
    let _ = writeln!(new_body, "    {hname}(&fr{induct_arg});");
    let _ = writeln!(new_body, "  }}");
    for f in fields {
        let _ = writeln!(new_body, "  {} = fr.{};", f.name, f.name);
    }
    for line in &lines[after..] {
        new_body.push_str(line);
        new_body.push('\n');
    }

    Some(OutlineResult {
        helpers,
        body: new_body,
        helper_count: 1,
    })
}

/// Extract `i` from `for (int64_t i = …;` / `for (i = …;`.
fn for_induction_var(header: &str) -> Option<String> {
    let after_for = header.split_once("for")?.1;
    let inside = after_for.split_once('(')?.1.split_once(';')?.0;
    let lhs = inside.split('=').next()?.trim();
    let name = lhs.split_whitespace().last()?.to_string();
    if is_ident(&name) { Some(name) } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cut_does_not_part_an_array_from_its_declaration() {
        let mut body = String::from("    SuperVal parts5[200];\n");
        for i in 0..200 {
            body.push_str(&format!("    parts5[{i}] = super_int({i});\n"));
        }
        body.push_str("    t1_d = super_list(parts5, 200);\n");
        for i in 0..200 {
            body.push_str(&format!("    l0_i = {i};\n"));
        }
        let regions = split_regions(&body, 64);
        assert!(regions.len() > 1);
        let with = regions.iter().filter(|r| r.contains("parts5")).count();
        assert_eq!(with, 1);
        assert_eq!(
            declared_array("  const char *names3[2] = {a, b};"),
            Some("names3")
        );
        assert_eq!(declared_array("  xs[3] = 4;"), None);
        assert_eq!(declared_array("  f(xs[3]);"), None);
    }

    #[test]
    fn count_stmts_ignores_comments_and_blank_lines() {
        let src =
            "\n  // hi\n  x = 1;\n  y = 2;\n  for (int i = 0; i < 3; ++i) {\n    z = i;\n  }\n";
        assert!(count_stmts(src) >= 4);
    }

    #[test]
    fn parse_decl_fields_extracts_scalars() {
        let decls =
            "    int64_t l0_i = 0;\n    double l1_f = 0.0;\n    int64_t *l2_ai = nullptr;\n";
        let f = parse_decl_fields(decls);
        assert_eq!(f.len(), 3);
        assert_eq!(f[0].name, "l0_i");
        assert!(f[0].cty.contains("int64_t"));
        assert_eq!(f[2].name, "l2_ai");
    }

    #[test]
    fn outline_splits_oversized_body_into_helpers() {
        let mut body = String::new();
        for i in 0..200 {
            body.push_str(&format!("    x = x + {i};\n"));
        }
        body.push_str("    for (int64_t it = 0; it < 10; ++it) {\n");
        for i in 0..200 {
            body.push_str(&format!("      x = x + {i};\n"));
        }
        body.push_str("    }\n");
        for i in 0..200 {
            body.push_str(&format!("    x = x + {i};\n"));
        }
        let fields = vec![FrameField {
            cty: "int64_t ".into(),
            name: "x".into(),
        }];
        let r = outline_if_needed(
            "super_u_stress_1",
            "    int64_t x = 0;\n",
            &body,
            &fields,
            150,
        )
        .expect("should outline");
        assert!(r.helper_count >= 1, "helpers={}", r.helper_count);
        assert!(r.helpers.contains("typedef struct super_u_stress_1_fr"));
        assert!(r.helpers.contains("*restrict fr"));
        assert!(r.body.contains("_ol"));
        // Outer function keeps typed locals; helpers promote via frame → C locals.
        assert!(r.helpers.contains("int64_t x = fr->x;"));
    }

    #[test]
    fn jumps_and_returns_stay_in_their_function() {
        let mut body = String::new();
        for i in 0..100 {
            body.push_str(&format!("    x = x + {i};\n"));
        }
        body.push_str("    if (x > 9) goto L_7;\n");
        for i in 0..100 {
            body.push_str(&format!("    x = x - {i};\n"));
        }
        body.push_str("  L_7:;\n    return x;\n");
        let fields = vec![FrameField {
            cty: "int64_t ".into(),
            name: "x".into(),
        }];
        let r = outline_if_needed("f", "    int64_t x = 0;\n", &body, &fields, 128)
            .expect("the plain part is outlined");
        assert!(!must_stay(&r.helpers), "{}", r.helpers);
        assert!(r.body.contains("goto L_7;") && r.body.contains("return x;"));
    }

    #[test]
    fn an_argument_array_stays_in_one_piece() {
        let mut body = String::new();
        for i in 0..90 {
            body.push_str(&format!(
                "    SuperVal bargs{i}[1];\n    bargs{i}[0] = super_int(x);\n    x = x + 1;\n    super_drop(bargs{i}[0]);\n"
            ));
        }
        for region in split_regions(&body, 70) {
            for i in 0..90 {
                let uses = region.matches(&format!("bargs{i}[")).count();
                assert!(uses == 0 || uses == 3, "bargs{i} is split");
            }
        }
    }

    #[test]
    fn frame_fields_keep_const() {
        let fields = parse_decl_fields("    const char **l1_as = nullptr;\n");
        assert_eq!(fields[0].cty.replace(' ', ""), "constchar**");
        assert!(fields[0].cty.starts_with("const char"));
    }

    #[test]
    fn below_threshold_is_untouched() {
        let body = "    x = 1;\n    return x;\n";
        let fields = vec![FrameField {
            cty: "int64_t ".into(),
            name: "x".into(),
        }];
        assert!(outline_if_needed("f", "    int64_t x = 0;\n", body, &fields, 1500).is_none());
    }
}
