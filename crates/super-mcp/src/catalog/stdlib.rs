//! The standard library: its module table (`stdlib/mod.sr`), exports and sources.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use super_frontend::StdlibModuleMeta;

/// Every module, in the order of `stdlib/mod.sr`.
pub fn modules() -> &'static [StdlibModuleMeta] {
    static MODULES: LazyLock<Vec<StdlibModuleMeta>> =
        LazyLock::new(super_frontend::stdlib_module_catalog);
    &MODULES
}

/// The layers, in the order of `stdlib/mod.sr`.
pub fn layers() -> Vec<&'static str> {
    let mut layers: Vec<&str> = Vec::new();
    for module in modules() {
        if !layers.contains(&module.layer.as_str()) {
            layers.push(&module.layer);
        }
    }
    layers
}

pub fn find(path: &str) -> Option<&'static StdlibModuleMeta> {
    let path = path.trim();
    let path = path.strip_prefix("std.").unwrap_or(path);
    modules().iter().find(|m| m.manifest_path == path)
}

pub fn search(query: &str) -> Vec<&'static StdlibModuleMeta> {
    let matches = |m: &&StdlibModuleMeta| {
        let blob = format!("{} {} {}", m.manifest_path, m.layer, m.summary);
        super::matches_query(&blob, query)
    };
    modules().iter().filter(matches).collect()
}

pub fn by_layer(layer: &str) -> Vec<&'static StdlibModuleMeta> {
    modules().iter().filter(|m| m.layer == layer).collect()
}

pub fn resolve_stdlib_root() -> Option<PathBuf> {
    super_frontend::find_std_root()
}

/// Source of a module: from the library on disk, or the copy inside this program.
pub fn read_module_source(module: &StdlibModuleMeta) -> Option<String> {
    let on_disk = resolve_stdlib_root()
        .and_then(|root| std::fs::read_to_string(root.join(&module.source_rel)).ok());
    on_disk.or_else(|| {
        let path = format!("std.{}", module.manifest_path);
        let segments: Vec<String> = path.split('.').map(str::to_owned).collect();
        super_frontend::std_embedded_source(&segments).map(str::to_owned)
    })
}

pub fn extract_exports(source: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in source.lines() {
        let t = line.trim_start();
        if let Some(rest) = t.strip_prefix('+') {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() && !out.iter().any(|x| x == &name) {
                out.push(name);
            }
        }
    }
    out
}

pub fn module_detail(path: &str, include_source: bool, max_source_chars: usize) -> Option<Value> {
    let m = find(path)?;
    let source = read_module_source(m)?;
    let exports = extract_exports(&source);
    let mut detail = json!({
        "path": format!("std.{}", m.manifest_path),
        "import": m.use_line,
        "layer": m.layer,
        "summary": m.summary,
        "file": m.source_rel,
        "exports": exports,
        "export_count": exports.len(),
    });
    if include_source {
        detail["source"] = json!(super::shorten(
            source,
            max_source_chars,
            "source shortened; open the .sr file for the rest."
        ));
    }
    Some(detail)
}

pub fn coverage_summary() -> Value {
    let layers = layers();
    let by_layer: serde_json::Map<String, Value> = layers
        .iter()
        .map(|layer| {
            let modules = by_layer(layer).into_iter();
            let modules = modules.map(|m| json!({"path": m.manifest_path, "summary": m.summary}));
            ((*layer).to_owned(), modules.collect())
        })
        .collect();
    let root = resolve_stdlib_root();
    json!({
        "version": super::LANGUAGE_VERSION,
        "module_count": modules().len(),
        "layers": layers,
        "by_layer": by_layer,
        "stdlib_root": root.as_deref().map(Path::display).map(|p| p.to_string()),
        "vendor_pods": [
            "pods/claude", "pods/deepseek", "pods/elevenlabs", "pods/gemini",
            "pods/openai", "pods/openrouter", "pods/seedance",
            "pods/supabase", "pods/neon", "pods/cockroachdb", "pods/mariadb", "pods/meilisearch"
        ]
    })
}
