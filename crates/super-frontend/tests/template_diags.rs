//! Build-time template diagnostic codes T001–T004 (one test per code).

use super_core::SourceFile;
use super_core::err;
use super_frontend::analyze;

fn analyze_src(src: &str) -> super_frontend::AnalyzeResult {
    let file = SourceFile::new("t.sr", src.to_string());
    analyze(&file)
}

#[test]
fn build_t001_syntax() {
    let r = analyze_src(r#"t = compile_html("{{name")"#);
    assert!(
        r.diagnostics.iter().any(|d| d.code == Some(err::T001)),
        "expected T001, got {:?}",
        r.diagnostics
            .iter()
            .map(|d| (d.code, d.message.clone()))
            .collect::<Vec<_>>()
    );
}

#[test]
fn build_t002_unknown_name() {
    let r = analyze_src(r#"t = compile_text("{{name}}", ["title"])"#);
    assert!(
        r.diagnostics.iter().any(|d| d.code == Some(err::T002)),
        "expected T002, got {:?}",
        r.diagnostics
            .iter()
            .map(|d| (d.code, d.message.clone()))
            .collect::<Vec<_>>()
    );
}

#[test]
fn build_t002_unknown_partial() {
    let r = analyze_src(r#"t = compile_text("{{> card}}", ["x"], ["other"])"#);
    assert!(
        r.diagnostics.iter().any(|d| d.code == Some(err::T002)),
        "expected T002 for unknown partial, got {:?}",
        r.diagnostics
            .iter()
            .map(|d| (d.code, d.message.clone()))
            .collect::<Vec<_>>()
    );
}

#[test]
fn build_t003_not_renderable() {
    let r = analyze_src(r#"t = compile_text("{{blob}}", ["!blob"])"#);
    assert!(
        r.diagnostics.iter().any(|d| d.code == Some(err::T003)),
        "expected T003, got {:?}",
        r.diagnostics
            .iter()
            .map(|d| (d.code, d.message.clone()))
            .collect::<Vec<_>>()
    );
}

#[test]
fn build_t004_unsafe_context() {
    let r = analyze_src(r#"t = compile_html("<script>{{x}}</script>")"#);
    assert!(
        r.diagnostics.iter().any(|d| d.code == Some(err::T004)),
        "expected T004, got {:?}",
        r.diagnostics
            .iter()
            .map(|d| (d.code, d.message.clone()))
            .collect::<Vec<_>>()
    );
}

fn codes(src: &str) -> Vec<&'static str> {
    let found = analyze_src(src);
    let found = found.diagnostics.iter().filter_map(|d| d.code);
    found.filter(|code| code.starts_with('T')).collect()
}

#[test]
fn every_call_is_checked() {
    for around in [
        "f() { t = HERE or err { panic err } }",
        "f() { t = HERE or none }",
        "f() { if true { print(HERE) } }",
        "f() { g(|x| => HERE) }",
        "f() { when 1 { 1 => { return HERE } else => {} } }",
        "A = { t: _ = HERE }",
        "test \"t\" { spawn { HERE } }",
    ] {
        let call = "HtmlTpl.compile(r\"<script>{{x}}</script>\")";
        assert_eq!(
            codes(&around.replace("HERE", call)),
            [err::T004],
            "{around}"
        );
    }
}

#[test]
fn a_function_with_the_name_of_the_library_is_not_checked() {
    let own = "compile_html(s: str) : str => s\nf() { compile_html(\"{{\") }";
    assert!(codes(own).is_empty());
}

#[test]
fn escapes_are_read_before_the_template() {
    let quoted = r##"f() { compile_html("<a title=\"\{\{x}}\" href=\"/s?q=\{\{x}}\">") }"##;
    assert!(codes(quoted).is_empty());
    let bare = r##"f() { compile_html("<a title=\{\{x}}>") }"##;
    assert_eq!(codes(bare), [err::T004]);
}
