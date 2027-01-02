//! What the server knows. The texts are in `examples/43_super_in_super/src/knowledge/`, because the
//! server that is written in Super answers from the same files.

pub mod algorithms;
pub mod cheatsheets;
pub mod examples;
pub mod features;
pub mod stdlib;

use serde_json::{Value, json};

pub const LANGUAGE_VERSION: &str = "0.1.0";
pub const MCP_PROTOCOL_VERSION: &str = "2024-11-05";
pub const CHARACTER_LIMIT: usize = 25_000;

pub struct Feature {
    pub id: &'static str,
    pub title: &'static str,
    pub category: &'static str,
    pub summary: &'static str,
    pub body_md: &'static str,
    pub tags: Vec<&'static str>,
}

pub struct Algorithm {
    pub id: &'static str,
    pub title: &'static str,
    pub category: &'static str,
    pub summary: &'static str,
    pub code: &'static str,
    pub tags: Vec<&'static str>,
}

pub struct ExampleProject {
    pub id: &'static str,
    pub title: &'static str,
    pub path: &'static str,
    pub kind: &'static str,
    pub summary: &'static str,
    pub highlights: Vec<&'static str>,
    pub source: &'static str,
}

/// A part of one of the files: fields such as `id: …` in a comment, then a text.
pub struct Entry {
    head: &'static str,
    pub body: &'static str,
}

impl Entry {
    /// The field `name`, or an empty text.
    pub fn field(&self, name: &str) -> &'static str {
        let mut lines = self.head.lines();
        let of_line = |line: &'static str| line.strip_prefix(name)?.strip_prefix(": ");
        lines.find_map(of_line).unwrap_or_default()
    }

    pub fn list(&self, name: &str) -> Vec<&'static str> {
        let all = self.field(name).split("; ");
        all.filter(|one| !one.is_empty()).collect()
    }
}

/// The parts of a file, each of which begins with a line `<!--`.
pub fn entries(file: &'static str) -> impl Iterator<Item = Entry> {
    let parts = file.split("<!--\n").skip(1);
    parts.map(|part| {
        let (head, body) = part.split_once("-->\n").unwrap_or((part, ""));
        Entry { head, body }
    })
}

fn source_of(sources: &[(&str, &'static str)], file: &str) -> &'static str {
    let found = sources.iter().find(|(name, _)| *name == file);
    found.map_or("", |(_, text)| text)
}

fn parsed(file: &str) -> Value {
    serde_json::from_str(file).expect("the files of the catalog are JSON")
}

pub fn commands_json() -> Value {
    parsed(include_str!(
        "../../../../examples/43_super_in_super/src/knowledge/commands.json"
    ))
}

pub fn tools_json() -> Value {
    parsed(include_str!(
        "../../../../examples/43_super_in_super/src/knowledge/tools.json"
    ))
}

pub fn prompts_json() -> Value {
    parsed(include_str!(
        "../../../../examples/43_super_in_super/src/knowledge/prompts.json"
    ))
}

pub fn overview_json() -> Value {
    let mut all = parsed(include_str!(
        "../../../../examples/43_super_in_super/src/knowledge/overview.json"
    ));
    all["counts"] = json!({
        "features": features::ALL.len(),
        "algorithms": algorithms::ALL.len(),
        "examples": examples::ALL.len(),
        "stdlib_modules": stdlib::modules().len(),
        "cheatsheets": cheatsheets::ALL.len()
    });
    all["layers"] = json!(stdlib::layers());
    all
}

/// `text` when it has at most `limit` bytes, otherwise its beginning and `note`.
pub fn shorten(mut text: String, limit: usize, note: &str) -> String {
    if text.len() > limit {
        text.truncate(text.floor_char_boundary(limit));
        text = format!("{text}\n\n… {note}");
    }
    text
}

pub fn truncate_text(text: String) -> (String, bool) {
    let long = text.len() > CHARACTER_LIMIT;
    let note = "truncated. Narrow the query or raise offset/limit.";
    (shorten(text, CHARACTER_LIMIT, note), long)
}

pub fn matches_query(hay: &str, query: &str) -> bool {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return true;
    }
    let h = hay.to_ascii_lowercase();
    q.split_whitespace().all(|part| h.contains(part))
}

pub fn paginate<T>(items: &[T], offset: usize, limit: usize) -> (&[T], bool) {
    let start = offset.min(items.len());
    let end = (start + limit).min(items.len());
    (&items[start..end], end < items.len())
}
