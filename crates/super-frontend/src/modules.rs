//! Ultra-simple module system.
//!
//! ```super
//! use auth                 // ./auth.sr — all +exports
//! use models.{User, Task}  // selective exports from one module
//! use std.data.{column, frame, plan}  // sibling modules (≡ three `use` lines)
//! use std.gui as App       // local module name
//! use std.gui.{Gui as Desk}
//! use std.net.http         // standard library (embedded `stdlib/`)
//! use std.game.ecs
//! use std.db.postgres
//! ```

use crate::ast::*;
use crate::cfg::{CfgContext, strip_cfg_items};
use crate::lexer::Lexer;
use crate::meta::MetaCache;
use crate::parser::Parser;
use crate::scopes;
use crate::sema::{SemanticAnalyzer, TypedModule};
use crate::token::{Token, TokenKind};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use super_core::names::plain;
use super_core::{Diagnostics, Interner, SourceFile, Span, SymId};

include!(concat!(env!("OUT_DIR"), "/embedded_stdlib.rs"));

/// Map `std.<segs>` → relative path under `stdlib/` (and legacy `std/`).
fn std_alias(segs: &[String]) -> Option<&'static str> {
    if segs.first().map(|s| s.as_str()) != Some("std") {
        return None;
    }
    let rest: Vec<&str> = segs.iter().skip(1).map(|s| s.as_str()).collect();
    let key = rest.join(".");
    Some(match key.as_str() {
        "" | "mod" => "mod.sr",
        // Domain A
        "str" => "core/str.sr",
        "traits" | "core.traits" => "core/traits.sr",
        "bytes" => "core/bytes.sr",
        "collections" => "core/collections.sr",
        "reduce" | "core.reduce" => "core/reduce.sr",
        "regex" => "core/regex.sr",
        "uuid" | "core.uuid" => "core/uuid.sr",
        // Domain B
        "fs" => "sys/fs.sr",
        "path" => "sys/path.sr",
        // Application entry: `std.cli.cmd` commands. Low-level argv stays at `sys.cli`.
        "cli" | "cli.cmd" | "clap" => "cli/cmd.sr",
        "sys.cli" | "cli.args" => "sys/cli.sr",
        "tui" | "tui.ui" => "tui/ui.sr",
        "gui" | "gui.ui" => "gui/ui.sr",
        "gui.widgets" => "gui/widgets.sr",
        "gui.window" | "window" => "gui/window.sr",
        "gui.alias" => "gui/alias.sr",
        "game.fx" | "fx" => "game/fx.sr",
        "env" => "sys/env.sr",
        "proc" => "sys/proc.sr",
        "time" | "sys.time" => "sys/time.sr",
        // Legacy `std.sys.window` → gui.window
        "sys.window" => "gui/window.sr",
        "sync" | "sys.sync" => "sys/sync.sr",
        "epoll" | "sys.epoll" | "io.epoll" => "sys/epoll.sr",
        "io_uring" | "sys.io_uring" | "io.uring" => "sys/io_uring.sr",
        "sys.ffi" | "ffi" => "sys/ffi.sr",
        "sys.mmap" | "mmap" => "sys/mmap.sr",
        "io.poll" | "poll" | "net.poll" => "io/poll.sr",
        "io.buf" => "io/buf.sr",
        "io.fs" => "io/fs.sr",
        "io.stdio" => "io/stdio.sr",
        "io.console" | "console" => "io/console.sr",
        "io.socket" => "io/socket.sr",
        "io.archive" | "archive" => "io/archive.sr",
        // Domain C
        "json" => "fmt/json.sr",
        "bin" => "fmt/bin.sr",
        "toml" => "fmt/toml.sr",
        "csv" => "fmt/csv.sr",
        "compress" | "fmt.compress" => "fmt/compress.sr",
        "mime" | "fmt.mime" => "fmt/mime.sr",
        "yaml" | "fmt.yaml" => "fmt/yaml.sr",
        "msgpack" | "fmt.msgpack" => "fmt/msgpack.sr",
        "xml" | "fmt.xml" => "fmt/xml.sr",
        // Domain D — networking
        "http" | "net.http" => "net/http.sr",
        "ws" | "net.ws" => "net/ws.sr",
        "net.game" | "netcode" | "game.netcode" | "net.udp_netcode" => "game/netcode.sr",
        "url" | "net.url" => "net/url.sr",
        "ip" | "net.ip" => "net/ip.sr",
        "tcp" | "net.tcp" => "net/tcp.sr",
        "udp" | "net.udp" => "net/udp.sr",
        "dns" | "net.dns" => "net/dns.sr",
        "sse" | "net.sse" => "net/sse.sr",
        "retry" | "net.retry" => "net/retry.sr",
        "tls" | "net.tls" => "net/tls.sr",
        "smtp" | "net.smtp" => "net/smtp.sr",
        "grpc" | "net.grpc" => "net/grpc.sr",
        "quic" | "net.quic" => "net/quic.sr",
        "oauth2" | "net.oauth2" => "net/oauth2.sr",
        // Domain E — generic DB wire protocols (vendor BaaS lives in pods/)
        "db" => "db/sql.sr",
        "db.pg" | "db.postgres" | "postgres" => "db/postgres.sr",
        "db.redis" | "redis" => "db/redis.sr",
        "db.sqlite" | "sqlite" => "db/sqlite.sr",
        "db.migrate" | "migrate" => "db/migrate.sr",
        "db.clickhouse" | "clickhouse" => "db/clickhouse.sr",
        "db.mysql" | "mysql" => "db/mysql.sr",
        // Domain F
        "crypto" => "sec/crypto.sr",
        "encoding" => "sec/encoding.sr",
        "jwt" => "sec/jwt.sr",
        "sha2" => "sec/sha2.sr",
        "hash" => "sec/hash.sr",
        "pq" => "sec/pq.sr",
        "vault" | "sec.vault" => "sec/vault.sr",
        "sec.vault_client" => "sec/vault_client.sr",
        "sign" | "sec.sign" => "sec/sign.sr",
        "passkey" | "sec.passkey" => "sec/passkey.sr",
        "x509" | "sec.x509" => "sec/x509.sr",
        "otp" | "sec.otp" => "sec/otp.sr",
        "argon2" | "sec.argon2" => "sec/argon2.sr",
        "signal" | "sys.signal" => "sys/signal.sr",
        // Domain G — mathematics
        "math" | "math.core" => "math/core.sr",
        "linalg" | "simd" | "math.linalg" => "math/linalg.sr",
        "rand" | "math.rand" => "math/rand.sr",
        "noise" | "math.noise" => "math/noise.sr",
        "complex" | "math.complex" => "math/complex.sr",
        "quat" | "math.quat" => "math/quat.sr",
        "stats" | "math.stats" => "math/stats.sr",
        "geom" | "math.geom" => "math/geom.sr",
        "fft" | "math.fft" => "math/fft.sr",
        "ecs" => "game/ecs.sr",
        "physics2d" => "game/physics2d.sr",
        "ai" | "game.ai" => "game/ai.sr",
        "app" | "input" => "game/app.sr",
        "audio" | "game.audio" => "game/audio.sr",
        "assets" | "game.assets" => "game/assets.sr",
        "tilemap" | "game.tilemap" => "game/tilemap.sr",
        // Domain H
        "test" | "diag.test" => "diag/test.sr",
        "log" | "diag.log" => "diag/log.sr",
        "metrics" | "diag.metrics" => "diag/metrics.sr",
        "bench" | "diag.bench" => "diag/bench.sr",
        // Domain I — generative AI (vendor pods: openai/claude/…; std keeps client + tensor)
        "ai.core" | "ai.client" => "ai/client.sr",
        "ai.tensor" | "tensor" => "ai/tensor.sr",
        "ai.embed" | "embed" => "ai/embed.sr",
        "unicode" | "core.unicode" => "core/unicode.sr",
        "decimal" | "core.decimal" => "core/decimal.sr",
        "bitset" | "core.bitset" => "core/bitset.sr",
        "int" | "core.int" => "core/int.sr",
        "wide" | "core.wide" => "core/wide.sr",
        "datetime" | "datetime.core" => "datetime/core.sr",
        "datetime.cron" | "cron" => "datetime/cron.sr",
        "html" | "html.core" => "html/core.sr",
        "html.parse" => "html/parse.sr",
        "html.template" | "template" => "html/template.sr",
        "protobuf" | "fmt.protobuf" => "fmt/protobuf.sr",
        "csprng" | "sec.csprng" => "sec/csprng.sr",
        "secret" | "sec.secret" | "keyring" => "sec/secret.sr",
        "mcp_client" | "ai.mcp_client" | "mcp.client" => "ai/mcp_client.sr",
        "tokenizer" | "ai.tokenizer" => "ai/tokenizer.sr",
        // Fallback: dotted path → nested file under stdlib/
        other => return legacy_rel_path(other),
    })
}

fn legacy_rel_path(dotted: &str) -> Option<&'static str> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<String, &'static str>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = cache.lock().ok()?;
    if let Some(v) = guard.get(dotted) {
        return Some(*v);
    }
    let path = format!("{}.sr", dotted.replace('.', "/"));
    let leaked: &'static str = Box::leak(path.into_boxed_str());
    guard.insert(dotted.to_string(), leaked);
    Some(leaked)
}

/// Resolved target of a top-level `use` in the entry file (for go-to-definition).
#[derive(Clone, Debug)]
pub struct ImportTarget {
    pub span: Span,
    pub path: PathBuf,
}

/// Definition site for a symbol merged from another module (stdlib or sibling).
#[derive(Clone, Debug)]
pub struct SymbolOrigin {
    pub path: PathBuf,
    pub span: Span,
}

/// Result of analyzing an entry file with its `use` graph resolved.
pub struct ProjectAnalyze {
    pub module: Module,
    pub typed: TypedModule,
    pub interner: Interner,
    pub diagnostics: Diagnostics,
    pub tokens: Vec<Token>,
    /// Local names brought in via `use std.net.http` → `"http"`, etc.
    pub std_imports: HashSet<String>,
    pub entry_dir: PathBuf,
    pub meta_cache: MetaCache,
    pub std_root: Option<PathBuf>,
    pub import_targets: Vec<ImportTarget>,
    /// `//!` / `/*!` documentation for each loaded module file.
    pub module_docs: HashMap<PathBuf, SymId>,
    pub symbol_origins: HashMap<SymId, SymbolOrigin>,
    /// Every parsed file by the index its spans carry (`Span::file_index`).
    pub sources: Arc<HashMap<u32, SourceFile>>,
    /// Source path of each module; [`super_core::Span::file_index`] indexes it.
    pub files: Vec<PathBuf>,
    /// For [`analyze_next_version`].
    pub names: scopes::ModuleNames,
}

impl ProjectAnalyze {
    /// The source file `span` points into.
    pub fn source_of(&self, span: super_core::Span) -> SourceFile {
        let path = self
            .files
            .get(span.file_index() as usize)
            .map_or(Path::new(""), PathBuf::as_path);
        let text = module_source_text(path, self.std_root.as_deref()).unwrap_or_default();
        SourceFile::new(path.display().to_string(), text)
    }
}

/// The one name of `path`, so that a file is not loaded twice under two spellings of its path.
/// `path` itself when it does not exist.
pub fn real_path(path: &Path) -> PathBuf {
    path.canonicalize()
        .map_or_else(|_| path.to_path_buf(), without_prefix)
}

/// Windows answers with `\\?\C:\…`, a form that other programs and people do not expect.
#[cfg(windows)]
fn without_prefix(path: PathBuf) -> PathBuf {
    let plain = path.to_str().and_then(|p| p.strip_prefix(r"\\?\"));
    match plain {
        // Longer paths only work with it, and so do names such as `UNC\server`.
        Some(p) if p.len() < 248 && p.as_bytes().get(1) == Some(&b':') => PathBuf::from(p),
        _ => path,
    }
}

#[cfg(not(windows))]
fn without_prefix(path: PathBuf) -> PathBuf {
    path
}

fn is_stdlib_root(p: &Path) -> bool {
    p.join("mod.sr").is_file() || p.join("net/http.sr").is_file() || p.join("http.sr").is_file()
}

/// `SUPER_STDLIB` / `SUPER_STD` from the environment when it points at a valid stdlib tree.
pub fn find_std_root_from_env() -> Option<PathBuf> {
    for key in ["SUPER_STDLIB", "SUPER_STD"] {
        let Ok(p) = std::env::var(key) else { continue };
        let pb = PathBuf::from(p);
        if is_stdlib_root(&pb) {
            return Some(real_path(&pb));
        }
    }
    None
}

/// Walk upward from `start` (file or directory) for a project `stdlib/` root.
pub fn find_std_root_near(start: &Path) -> Option<PathBuf> {
    let mut dir = if start.is_dir() {
        start.to_path_buf()
    } else {
        start.parent()?.to_path_buf()
    };
    for _ in 0..16 {
        let stdlib = dir.join("stdlib");
        if is_stdlib_root(&stdlib) {
            return Some(real_path(&stdlib));
        }
        if !dir.pop() {
            break;
        }
    }
    None
}

/// Locate the standard library of the installed toolchain: in `$SUPER_HOME` when that is set,
/// otherwise beside this compiler. A library that some other installation left in `~/.super` may
/// belong to a different version and is not used; the embedded copy always fits.
fn find_installed_std_root() -> Option<PathBuf> {
    if let Some(home) = std::env::var_os("SUPER_HOME").filter(|home| !home.is_empty()) {
        for rel in ["lib/stdlib", "share/super/stdlib", "stdlib"] {
            let cand = Path::new(&home).join(rel);
            let resolved = real_path(&cand);
            if is_stdlib_root(&resolved) {
                return Some(resolved);
            }
        }
    }
    let exe = std::env::current_exe().ok()?;
    let bin_dir = exe.parent()?;
    for rel in [
        "../lib/stdlib",
        "../stdlib",
        "lib/stdlib",
        "../share/super/stdlib",
        "share/super/stdlib",
        "../lib/super/stdlib",
        "lib/super/stdlib",
    ] {
        let cand = bin_dir.join(rel);
        let resolved = real_path(&cand);
        if is_stdlib_root(&resolved) {
            return Some(resolved);
        }
    }
    None
}

/// Walk upward from the process cwd for a project-local `stdlib/`.
fn find_std_root_from_cwd() -> Option<PathBuf> {
    let mut dir = std::env::current_dir().ok()?;
    for _ in 0..8 {
        let stdlib = dir.join("stdlib");
        if is_stdlib_root(&stdlib) {
            return Some(real_path(&stdlib));
        }
        if !dir.pop() {
            break;
        }
    }
    None
}

/// Locate the Super standard library root.
///
/// Search order (first hit wins) — matches `install.sh` / `scripts/install.sh`:
/// 1. `SUPER_STDLIB` / `SUPER_STD`
/// 2. Project-local `stdlib/` near cwd (so a Super checkout never loses to a stale install)
/// 3. `$SUPER_HOME/lib/stdlib` when `SUPER_HOME` is set, then beside the compiler
/// 4. `None` — callers fall back to the embedded copy via `stdlib://…`
pub fn find_std_root() -> Option<PathBuf> {
    find_std_root_from_env()
        .or_else(find_std_root_from_cwd)
        .or_else(find_installed_std_root)
}

/// Like [`find_std_root`], but prefers a `stdlib/` next to the open file (LSP / `super check path`).
///
/// Order: env → entry-adjacent project → cwd project → installed share → embedded.
/// Walk upward from `start` looking for a directory that contains `Pod.toml`.
fn find_pod_root(start: &Path) -> Option<PathBuf> {
    let mut cur = start.to_path_buf();
    loop {
        if cur.join("Pod.toml").is_file() {
            return Some(cur);
        }
        if !cur.pop() {
            return None;
        }
    }
}

/// Read an LSP/buffer overlay for `path`, trying the raw and canonicalized keys.
fn overlay_text(overlays: &HashMap<PathBuf, String>, path: &Path) -> Option<String> {
    if overlays.is_empty() {
        return None;
    }
    if let Some(t) = overlays.get(path) {
        return Some(t.clone());
    }
    overlays.get(&real_path(path)).cloned()
}

pub fn find_std_root_for_entry(entry: &Path) -> Option<PathBuf> {
    find_std_root_from_env()
        .or_else(|| find_std_root_near(entry))
        .or_else(find_std_root_from_cwd)
        .or_else(find_installed_std_root)
}

/// One row from `stdlib/mod.sr` `+stdlib_table()`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StdlibModuleMeta {
    /// Dotted manifest id, e.g. `core.str` or `net.http`.
    pub manifest_path: String,
    pub layer: String,
    pub summary: String,
    /// Canonical `use` line, e.g. `use std.net.http`.
    pub use_line: String,
    /// Relative path under `stdlib/`, e.g. `net/http.sr`.
    pub source_rel: String,
}

/// Build the canonical `use std.…` import for a manifest path.
///
/// Always uses the fully qualified manifest id (`use std.net.http`, `use std.core.str`).
/// Shorter aliases (`use std.http`, `use std.str`) still resolve via [`std_alias`] for
/// backward compatibility, but tooling and docs treat the manifest path as canonical.
pub fn stdlib_use_line_for_manifest(manifest: &str) -> String {
    format!("use std.{manifest}")
}

fn parse_stdlib_manifest_triples(src: &str) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    let mut in_table = false;
    for line in src.lines() {
        if line.contains("+stdlib_table()") {
            in_table = true;
            continue;
        }
        if !in_table {
            continue;
        }
        if line.trim_start().starts_with(']') {
            break;
        }
        let parts: Vec<&str> = line.split('"').collect();
        if parts.len() < 7 {
            continue;
        }
        let path = parts[1];
        let layer = parts[3];
        let summary = parts[5];
        if !path.contains('.') {
            continue;
        }
        out.push((path.to_string(), layer.to_string(), summary.to_string()));
    }
    out
}

fn load_stdlib_manifest_text(std_root: Option<&Path>) -> Option<String> {
    if let Some(root) = std_root {
        let manifest = root.join("mod.sr");
        if let Ok(text) = fs::read_to_string(&manifest) {
            return Some(text);
        }
    }
    embedded_stdlib_get("mod.sr").map(str::to_owned)
}

fn catalog_from_manifest(src: &str) -> Vec<StdlibModuleMeta> {
    parse_stdlib_manifest_triples(src)
        .into_iter()
        .map(|(manifest_path, layer, summary)| {
            let use_line = stdlib_use_line_for_manifest(&manifest_path);
            let segs: Vec<String> = use_line
                .strip_prefix("use ")
                .unwrap_or(&use_line)
                .split('.')
                .map(|s| s.to_string())
                .collect();
            let source_rel = std_alias(&segs).unwrap_or("mod.sr").to_string();
            StdlibModuleMeta {
                manifest_path,
                layer,
                summary,
                use_line,
                source_rel: source_rel.to_string(),
            }
        })
        .collect()
}

/// Shipped stdlib modules for editor completion (`stdlib/mod.sr` manifest).
pub fn stdlib_module_catalog() -> Vec<StdlibModuleMeta> {
    stdlib_module_catalog_for(find_std_root().as_deref())
}

/// Like [`stdlib_module_catalog`], but reads `mod.sr` from `std_root` when present.
pub fn stdlib_module_catalog_for(std_root: Option<&Path>) -> Vec<StdlibModuleMeta> {
    load_stdlib_manifest_text(std_root)
        .as_deref()
        .map(catalog_from_manifest)
        .unwrap_or_default()
}

fn matches_import_filter(m: &StdlibModuleMeta, prefix: &str) -> bool {
    let prefix = prefix.trim().trim_end_matches('.');
    if prefix.is_empty() {
        return true;
    }
    let canonical = m.manifest_path.as_str();
    if canonical == prefix || canonical.starts_with(&format!("{prefix}.")) {
        return true;
    }
    let parts: Vec<&str> = prefix.split('.').collect();
    let segs: Vec<&str> = canonical.split('.').collect();
    // `use std.net.h` → `net.http` (exact parents, prefix on the active segment).
    if !parts.is_empty() && parts.len() <= segs.len() {
        let parents_ok = parts[..parts.len() - 1]
            .iter()
            .zip(segs.iter())
            .all(|(want, got)| want == got);
        if parents_ok
            && let Some(got) = segs.get(parts.len() - 1)
            && got.starts_with(parts[parts.len() - 1])
        {
            return true;
        }
    }
    // `use std.h` / `use std.http` — match any path segment.
    if parts.len() == 1 {
        let p = parts[0];
        if segs.iter().any(|seg| *seg == p || seg.starts_with(p)) {
            return true;
        }
    }
    let suffix = m.use_line.strip_prefix("use std.").unwrap_or(&m.use_line);
    suffix == prefix || suffix.starts_with(&format!("{prefix}."))
}

/// Next path segments to offer for `use std.{prefix}` (e.g. `net.` → `http`, `tcp`).
pub fn stdlib_import_next_segments(prefix: &str) -> Vec<String> {
    let prefix = prefix.trim().trim_end_matches('.');
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for m in stdlib_module_catalog() {
        let path = m.manifest_path.as_str();
        let rest = if prefix.is_empty() {
            path
        } else if path == prefix {
            continue;
        } else if let Some(r) = path.strip_prefix(&format!("{prefix}.")) {
            r
        } else {
            continue;
        };
        let seg = rest.split('.').next().unwrap_or(rest);
        if seen.insert(seg.to_string()) {
            out.push(seg.to_string());
        }
    }
    out
}

/// `use std.…` completion rows, optionally filtered by path suffix (`"http"`, `"io.u"`).
pub fn stdlib_use_completions(import_suffix: Option<&str>) -> Vec<StdlibModuleMeta> {
    stdlib_use_completions_for(find_std_root().as_deref(), import_suffix)
}

/// Workspace-aware variant for LSP (respects `SUPER_STD` / entry-adjacent `stdlib/`).
pub fn stdlib_use_completions_for(
    std_root: Option<&Path>,
    import_suffix: Option<&str>,
) -> Vec<StdlibModuleMeta> {
    stdlib_module_catalog_for(std_root)
        .into_iter()
        .filter(|m| import_suffix.is_none_or(|p| matches_import_filter(m, p)))
        .collect()
}

/// Read module source for editor navigation (`stdlib://…` or on-disk `.sr`).
pub fn module_source_text(path: &Path, std_root: Option<&Path>) -> Option<String> {
    if let Some(s) = path.to_str()
        && let Some(rel) = s.strip_prefix("stdlib://")
    {
        if let Some(root) = std_root {
            let on_disk = root.join(rel);
            if let Ok(text) = fs::read_to_string(&on_disk) {
                return Some(text);
            }
        }
        if let Some(embed) = embedded_stdlib_get(rel) {
            return Some(embed.to_owned());
        }
    }
    fs::read_to_string(path).ok()
}

/// The file of a module on the disk; the embedded library has none.
pub fn module_disk_path(path: &Path, std_root: Option<&Path>) -> Option<PathBuf> {
    let on_disk = match (path.to_str(), std_root) {
        (Some(name), Some(root)) if name.starts_with("stdlib://") => {
            root.join(&name["stdlib://".len()..])
        }
        _ => path.to_path_buf(),
    };
    on_disk.is_file().then_some(on_disk)
}

/// Resolve `use std.*` to embedded source text when available.
pub fn std_embedded_source(path_segs: &[String]) -> Option<&'static str> {
    let rel = std_alias(path_segs)?;
    embedded_stdlib_get(rel)
}

fn parse_source(
    source: &SourceFile,
    interner: &mut Interner,
    diagnostics: &mut Diagnostics,
    file: u32,
) -> (Module, Vec<Token>) {
    if let Some(at) = source.text.find(super_core::names::SCOPE_MARK) {
        let span = super_core::Span::from_offsets(at as u32, at as u32 + 3).with_file(file);
        let message = "this private-use character cannot appear in source";
        diagnostics.error(super_core::DiagnosticKind::Syntax, span, message);
    }
    let tokens = Lexer::new(&source.text, interner, diagnostics)
        .with_file(file)
        .tokenize();
    let mut parser = Parser::new(&tokens, &source.text, interner, diagnostics);
    let module = parser.parse_module();
    (module, tokens)
}

pub(crate) fn is_list_method(name: &str) -> bool {
    LIST_METHODS.contains(&name)
}

/// Methods that `stdlib/core/list.sr` declares.
const LIST_METHODS: [&str; 40] = [
    "push",
    "pop",
    "extend",
    "insert",
    "remove",
    "truncate",
    "clear",
    "swap",
    "reverse",
    "sort",
    "sort_by",
    "is_empty",
    "first",
    "last",
    "contains",
    "index_of",
    "find",
    "position",
    "binary_search",
    "min_by",
    "max_by",
    "count",
    "join",
    "take",
    "skip",
    "take_while",
    "skip_while",
    "partition",
    "sorted",
    "sorted_by",
    "reversed",
    "unique",
    "zip",
    "chunks",
    "windows",
    "flat",
    "flat_map",
    "keys",
    "values",
    "has",
];

/// The traits behind operators and texts, by every name that the program has for them.
fn language_traits<'a>(
    imports: impl Iterator<Item = &'a scopes::Import>,
    interner: &Interner,
) -> HashSet<String> {
    const TRAITS: [&str; 13] = [
        "Display", "Debug", "ToString", "Eq", "Ord", "Hash", "Add", "Sub", "Mul", "Div", "Rem",
        "Neg", "Index",
    ];
    let mut names: HashSet<String> = TRAITS.map(str::to_owned).into();
    let renames: Vec<_> = imports.flat_map(|import| &import.renames).collect();
    loop {
        let before = names.len();
        for (exported, local) in &renames {
            if names.contains(&*plain(interner.resolve(*exported))) {
                names.insert(plain(interner.resolve(*local)).into_owned());
            }
        }
        if names.len() == before {
            return names;
        }
    }
}

/// Is `item` a type whose own methods stand behind an operator or a text?
fn declares_language_trait(item: &Item, names: &HashSet<String>, interner: &Interner) -> bool {
    let traits = match item {
        Item::Struct(def) | Item::Extend(def) => &def.traits,
        Item::Sum(def) => &def.traits,
        _ => return false,
    };
    traits
        .iter()
        .any(|name| names.contains(&*plain(interner.resolve(*name))))
}

/// Does `text` call something named like a method of arrays or maps, or begin to?
fn calls_list_method(text: &str) -> bool {
    text.match_indices('.').any(|(at, _)| {
        let rest = &text[at + 1..];
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        let (name, next) = rest.split_at(end);
        if next.starts_with('(') {
            return LIST_METHODS.contains(&name);
        }
        // Half-written, in an editor: `xs.` and `xs.pu` should offer `push`.
        let written = !(name.is_empty() && next.starts_with(['.', '(']));
        written && LIST_METHODS.iter().any(|method| method.starts_with(name))
    })
}

fn resolve_module_path(
    from_dir: &Path,
    path_segs: &[String],
    std_root: Option<&Path>,
    extra_search_paths: &[(String, PathBuf)],
) -> Option<PathBuf> {
    if path_segs.is_empty() {
        return None;
    }
    if path_segs[0] == "std" {
        // Prefer aliased stdlib layout; fall back to flat legacy paths.
        if let Some(rel) = std_alias(path_segs) {
            if let Some(root) = std_root {
                let p = root.join(rel);
                if p.is_file() {
                    return Some(p);
                }
                // Legacy `std/http.sr` when root is old `std/`.
                if let Some(name) = path_segs.get(1) {
                    let flat = root.join(format!("{name}.sr"));
                    if flat.is_file() {
                        return Some(flat);
                    }
                }
            }
            // Virtual path for embedded modules (loaded via `std_embedded_source`).
            return Some(PathBuf::from(format!("stdlib://{rel}")));
        }
        let root = std_root?;
        if path_segs.len() == 1 {
            let p = root.join("mod.sr");
            return if p.is_file() {
                Some(p)
            } else {
                Some(PathBuf::from("stdlib://mod.sr"))
            };
        }
        let mut p = root.to_path_buf();
        for (i, seg) in path_segs[1..].iter().enumerate() {
            if i + 1 == path_segs[1..].len() {
                p.push(format!("{seg}.sr"));
            } else {
                p.push(seg);
            }
        }
        return if p.is_file() { Some(p) } else { None };
    }
    // A module inside the compiler, next to another one there.
    if let Ok(folder) = from_dir.strip_prefix("stdlib://") {
        let rel = folder.join(path_segs.join("/")).with_extension("sr");
        let rel = rel.to_str()?.to_owned();
        if embedded_stdlib_get(&rel).is_some() {
            return Some(PathBuf::from(format!("stdlib://{rel}")));
        }
    }
    // Relative to importer: auth → ./auth.sr (canonical), ./auth.sup (legacy alias).
    let mut p = from_dir.to_path_buf();
    for (i, seg) in path_segs.iter().enumerate() {
        if i + 1 == path_segs.len() {
            p.push(format!("{seg}.sr"));
        } else {
            p.push(seg);
        }
    }
    if p.is_file() {
        return Some(p);
    }
    // Legacy `.sup` alias when the canonical `.sr` sibling is absent.
    let mut alt = from_dir.to_path_buf();
    for (i, seg) in path_segs.iter().enumerate() {
        if i + 1 == path_segs.len() {
            alt.push(format!("{seg}.sup"));
        } else {
            alt.push(seg);
        }
    }
    if alt.is_file() {
        return Some(alt);
    }
    for (prefix, root) in extra_search_paths {
        if path_segs.first() != Some(prefix) {
            continue;
        }
        let remainder = &path_segs[1..];
        if remainder.is_empty() {
            // Library Pods use `lib.sr`; macro Pods use `macros.sr`.
            for name in ["lib.sr", "macros.sr"] {
                let candidate = root.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        } else {
            let mut candidate = root.clone();
            for (index, segment) in remainder.iter().enumerate() {
                if index + 1 == remainder.len() {
                    candidate.push(format!("{segment}.sr"));
                } else {
                    candidate.push(segment);
                }
            }
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn load_module_text(
    path: &Path,
    path_segs: &[String],
    overlays: &HashMap<PathBuf, String>,
) -> Option<String> {
    if let Some(text) = overlay_text(overlays, path) {
        return Some(text);
    }
    if let Some(s) = path.to_str()
        && let Some(rel) = s.strip_prefix("stdlib://")
        && let Some(src) = embedded_stdlib_get(rel)
    {
        return Some(src.to_owned());
    }
    if let Ok(t) = fs::read_to_string(path) {
        return Some(t);
    }
    // Last resort: embedded alias even if virtual path differed.
    std_embedded_source(path_segs).map(|s| s.to_owned())
}

fn register_item_origins(origins: &mut HashMap<SymId, SymbolOrigin>, path: &Path, items: &[Item]) {
    for item in items {
        let (name, span) = match item {
            Item::Binding(b) if b.exported => (b.name, b.span),
            Item::Struct(s) if s.exported => (s.name, s.span),
            Item::Sum(s) if s.exported => (s.name, s.span),
            Item::Function(f) if f.exported => (f.name, f.span),
            Item::Trait(t) if t.exported => (t.name, t.span),
            _ => continue,
        };
        origins.entry(name).or_insert(SymbolOrigin {
            path: path.to_path_buf(),
            span,
        });
    }
}

fn is_exported_item(item: &Item) -> bool {
    match item {
        Item::Binding(b) => b.exported,
        Item::Struct(s) => s.exported,
        Item::Sum(s) => s.exported,
        Item::Function(f) => f.exported,
        Item::Trait(t) => t.exported,
        Item::Macro(m) => m.exported,
        Item::State(_) | Item::Test(_) | Item::Use(_) | Item::Extend(_) => false,
    }
}

fn item_name(item: &Item, interner: &Interner) -> Option<String> {
    let sym = match item {
        Item::Binding(b) => b.name,
        Item::Struct(s) => s.name,
        Item::Sum(s) => s.name,
        Item::Function(f) => f.name,
        Item::Trait(t) => t.name,
        Item::State(s) => s.name,
        Item::Macro(m) => return Some(format!("#{}", interner.resolve(m.name))),
        _ => return None,
    };
    Some(interner.resolve(sym).to_string())
}

/// Index of the file an item was read from.
fn item_file(item: &Item) -> Option<u32> {
    let span = match item {
        Item::Binding(b) => b.span,
        Item::Struct(s) => s.span,
        Item::Sum(s) => s.span,
        Item::Function(f) => f.span,
        Item::Trait(t) => t.span,
        Item::State(s) => s.span,
        Item::Macro(m) => m.span,
        Item::Extend(s) => s.span,
        Item::Use(_) | Item::Test(_) => return None,
    };
    Some(span.file_index())
}

/// Merge import bindings for one source `use` span (braced multi-module expands
/// to several loads that share the original span).
fn merge_entry_bindings(
    map: &mut HashMap<Span, Vec<(PathBuf, SymId)>>,
    key: Span,
    path: &Path,
    incoming: Vec<SymId>,
) {
    let slot = map.entry(key).or_default();
    for sym in incoming {
        if !slot
            .iter()
            .any(|(from, known)| from == path && *known == sym)
        {
            slot.push((path.to_path_buf(), sym));
        }
    }
}

/// A later `use` of a module that was first imported with a selector still
/// needs the exports that selector left out. Append those, and the private
/// helpers they call, without duplicating names already merged.
/// An entry-file `use`: binding key, resolved module path, and `{selectors}`.
type EntryUsePath = (Span, PathBuf, Option<Vec<SymId>>);

#[allow(clippy::too_many_arguments)]
fn append_missing_exports(
    path: &Path,
    segs: &[String],
    selectors: Option<&[SymId]>,
    merged: &mut Vec<Item>,
    interner: &mut Interner,
    origins: &mut HashMap<SymId, SymbolOrigin>,
    modules: &[PathBuf],
    file: u32,
    overlays: &HashMap<PathBuf, String>,
    cfg: &CfgContext,
) -> Vec<SymId> {
    let Some(text) = load_module_text(path, segs, overlays) else {
        return Vec::new();
    };
    let src = SourceFile::new(path.display().to_string(), text);
    // What is wrong with the module was reported when it was read first.
    let mut silent = Diagnostics::new();
    let (mut dep_mod, _) = parse_source(&src, interner, &mut silent, file);
    strip_cfg_items(&mut dep_mod, interner, &mut silent, cfg);
    crate::embed::settle(&mut dep_mod, path, interner);
    let exports = filter_exports(dep_mod.items, selectors, interner);
    let same_module = |item: &&Item| {
        let from = item_file(item).and_then(|from| modules.get(from as usize));
        from == modules.get(file as usize)
    };
    let have: HashSet<String> = merged
        .iter()
        .filter(same_module)
        .filter_map(|item| item_name(item, interner))
        .collect();
    let mut added = Vec::new();
    let mut fresh = Vec::new();
    for item in exports {
        let Some(name) = item_name(&item, interner) else {
            continue;
        };
        // Several functions may have one name.
        if have.contains(&name) {
            continue;
        }
        if is_exported_item(&item) {
            match &item {
                Item::Binding(binding) => added.push(binding.name),
                Item::Struct(def) => added.push(def.name),
                Item::Sum(def) => added.push(def.name),
                Item::Function(function) => added.push(function.name),
                _ => {}
            }
        }
        fresh.push(item);
    }
    register_item_origins(origins, path, &fresh);
    merged.extend(fresh);
    added
}

/// Put the items of a file behind those of the files that it imports. Constants get their values in
/// this order, and may use those of other files.
fn imported_first(items: &mut [Item], graph: &scopes::Graph, entry: &Path) {
    fn visit<'a>(path: &'a Path, graph: &'a scopes::Graph, rank: &mut HashMap<&'a Path, usize>) {
        if rank.insert(path, usize::MAX).is_some() {
            return;
        }
        for import in graph.imports.get(path).into_iter().flatten() {
            if !rank.contains_key(import.path.as_path()) {
                visit(&import.path, graph, rank);
            }
        }
        // Only a file that is done counts, so files that import each other keep their order.
        let done = rank.values().filter(|rank| **rank != usize::MAX).count();
        rank.insert(path, done);
    }
    let mut rank = HashMap::new();
    visit(entry, graph, &mut rank);
    items.sort_by_cached_key(|item| {
        let from = item_file(item).and_then(|file| graph.modules.get(file as usize));
        from.and_then(|path| rank.get(path.as_path()).copied())
            .unwrap_or(usize::MAX)
    });
}

fn filter_exports(items: Vec<Item>, selectors: Option<&[SymId]>, interner: &Interner) -> Vec<Item> {
    // Keep every item so private helpers / comptime tables stay available for
    // the transitive closure pass; selection happens after closure.
    let all = items;
    let mut keep: HashSet<String> = HashSet::new();
    let chosen: Option<HashSet<&str>> =
        selectors.map(|names| names.iter().map(|name| interner.resolve(*name)).collect());
    for it in &all {
        let Some(name) = item_name(it, interner) else {
            continue;
        };
        // A private one that is asked for stays too, so that the error can say what it is.
        let wanted = match &chosen {
            Some(chosen) => chosen.contains(name.trim_start_matches('#')),
            None => is_exported_item(it),
        };
        if wanted {
            keep.insert(name);
        }
    }
    // Transitive private dependency closure (P0-3): exported `crc32_bytes_lut`
    // needs private `#CRC32_LUT`, private helpers, etc.
    // Several functions may share a name.
    let mut by_name: HashMap<String, Vec<&Item>> = HashMap::new();
    for item in &all {
        if let Some(name) = item_name(item, interner) {
            by_name.entry(name).or_default().push(item);
        }
        // What a file adds to a type is there for whoever uses the file.
        if matches!(item, Item::Extend(_)) || is_declaration(item, interner) {
            let mut refs = HashSet::new();
            collect_item_refs(item, interner, &mut refs);
            keep.extend(refs);
        }
    }
    let mut changed = true;
    while changed {
        changed = false;
        let frontier: Vec<String> = keep.iter().cloned().collect();
        for name in frontier {
            let mut refs = HashSet::new();
            for item in by_name.get(&name).into_iter().flatten() {
                collect_item_refs(item, interner, &mut refs);
            }
            // What the compiler writes for a type that is read from JSON calls these.
            if name == crate::decode::JSON_DECODE {
                refs.extend(crate::decode::PIECES.map(str::to_owned));
            }
            for r in refs {
                if by_name.contains_key(&r) && keep.insert(r) {
                    changed = true;
                }
            }
        }
    }
    all.into_iter()
        .filter(|it| {
            matches!(it, Item::Extend(_))
                || is_declaration(it, interner)
                || item_name(it, interner).is_some_and(|name| keep.contains(&name))
        })
        .collect()
}

/// What takes effect without anybody asking for it by name: the handler of a route, and
/// `#assert_size`.
fn is_declaration(item: &Item, interner: &Interner) -> bool {
    let (attrs, name) = match item {
        Item::Function(f) => (&f.attrs, None),
        Item::Binding(b) => (&b.attrs, Some(interner.resolve(b.name))),
        _ => return false,
    };
    let mut kinds = attrs.iter().map(|attr| &attr.kind);
    match name {
        Some(crate::meta::STATEMENT_ITEM) => true,
        Some(crate::meta::ATTRIBUTE_ITEM) => {
            kinds.any(|kind| matches!(kind, MetaAttrKind::AssertSize { .. }))
        }
        _ => kinds.any(|kind| matches!(kind, MetaAttrKind::Route { .. })),
    }
}

fn collect_item_refs(item: &Item, interner: &Interner, out: &mut HashSet<String>) {
    match item {
        Item::Binding(b) => {
            for attr in &b.attrs {
                if let MetaAttrKind::AssertSize { ty, .. } = attr.kind {
                    out.insert(interner.resolve(ty).to_string());
                }
            }
            collect_expr_refs(&b.value, interner, out);
        }
        Item::Function(f) => collect_fn_refs(f, interner, out),
        Item::State(s) => collect_expr_refs(&s.value, interner, out),
        Item::Struct(s) | Item::Extend(s) => {
            out.insert(interner.resolve(s.name).to_string());
            collect_header_refs(&s.generics, &s.traits, &s.trait_args, interner, out);
            collect_member_refs(&s.members, interner, out);
            if let Some(refinement) = &s.refinement {
                collect_type_refs(&refinement.base, interner, out);
                collect_expr_refs(&refinement.cond, interner, out);
            }
            for m in &s.methods {
                collect_fn_refs(m, interner, out);
            }
            for f in &s.fields {
                collect_type_refs(&f.ty, interner, out);
                if let Some(d) = &f.default {
                    collect_expr_refs(d, interner, out);
                }
            }
        }
        Item::Sum(s) => {
            collect_header_refs(&s.generics, &s.traits, &s.trait_args, interner, out);
            collect_member_refs(&s.members, interner, out);
            for m in &s.methods {
                collect_fn_refs(m, interner, out);
            }
            for v in &s.variants {
                for (_, ty) in &v.fields {
                    collect_type_refs(ty, interner, out);
                }
            }
        }
        Item::Trait(t) => {
            collect_header_refs(&t.generics, &[], &[], interner, out);
            collect_member_refs(&t.members, interner, out);
            for method in &t.methods {
                let types = method.params.iter().map(|p| &p.ty).chain(&method.ret);
                for ty in types {
                    collect_type_refs(ty, interner, out);
                }
                match &method.body {
                    Some(FnBody::Expr(e)) => collect_expr_refs(e, interner, out),
                    Some(FnBody::Block(b)) => {
                        for s in &b.stmts {
                            collect_stmt_refs(s, interner, out);
                        }
                    }
                    None => {}
                }
            }
        }
        Item::Macro(m) => {
            for rule in &m.rules {
                collect_token_refs(&rule.template, interner, out);
            }
        }
        _ => {}
    }
}

/// `[T: Bound]` and `: Trait[Arg]` of a declaration.
fn collect_header_refs(
    generics: &[TypeParam],
    traits: &[SymId],
    trait_args: &[TraitArgs],
    interner: &Interner,
    out: &mut HashSet<String>,
) {
    let bounds = generics.iter().flat_map(|p| &p.bounds);
    out.extend(
        bounds
            .chain(traits)
            .map(|name| interner.resolve(*name).to_string()),
    );
    let args = generics.iter().flat_map(|p| &p.args).chain(trait_args);
    for arg in args.flat_map(|args| &args.args) {
        collect_type_refs(arg, interner, out);
    }
}

fn collect_member_refs(members: &[Member], interner: &Interner, out: &mut HashSet<String>) {
    for member in members {
        match &member.kind {
            MemberKind::Type {
                bounds,
                args,
                value,
            } => {
                collect_header_refs(&[], bounds, args, interner, out);
                if let Some(value) = value {
                    collect_type_refs(value, interner, out);
                }
            }
            MemberKind::Const { ty, value } => {
                if let Some(ty) = ty {
                    collect_type_refs(ty, interner, out);
                }
                if let Some(value) = value {
                    collect_expr_refs(value, interner, out);
                }
            }
        }
    }
}

/// Identifiers and `#name` macro references inside a raw token stream (macro
/// templates and unexpanded call input). Over-approximates, which only keeps
/// extra private helpers alive.
fn collect_token_refs(stream: &TokenStream, interner: &Interner, out: &mut HashSet<String>) {
    let mut after_hash = false;
    for tok in &stream.tokens {
        if let Some(sym) = tok.sym.filter(|_| tok.kind == TokenKind::Ident) {
            let name = interner.resolve(sym);
            if after_hash {
                out.insert(format!("#{name}"));
            }
            out.insert(name.to_string());
        } else if tok.kind == TokenKind::String
            && let Some(sym) = tok.sym
        {
            collect_string_hole_refs(interner.resolve(sym), out);
        }
        after_hash = tok.kind == TokenKind::Hash;
    }
}

/// Body plus signature: a private struct named only in `: T` / `p: T` (and built with
/// `.{…}`) must still travel with the function that uses it.
fn collect_fn_refs(f: &Function, interner: &Interner, out: &mut HashSet<String>) {
    collect_header_refs(&f.generics, &[], &[], interner, out);
    for p in &f.params {
        collect_type_refs(&p.ty, interner, out);
    }
    if let Some(ret) = &f.ret {
        collect_type_refs(ret, interner, out);
    }
    out.extend(mentioned_names(&f.body, interner));
}

/// Every name `body` mentions, including those inside string holes.
pub fn mentioned_names(body: &FnBody, interner: &Interner) -> HashSet<String> {
    let mut out = HashSet::new();
    match body {
        FnBody::Expr(e) => collect_expr_refs(e, interner, &mut out),
        FnBody::Block(b) => {
            for s in &b.stmts {
                collect_stmt_refs(s, interner, &mut out);
            }
        }
    }
    out
}

fn collect_type_refs(ty: &TypeExpr, interner: &Interner, out: &mut HashSet<String>) {
    match ty {
        TypeExpr::Named(name, _) => {
            out.insert(interner.resolve(*name).to_string());
        }
        TypeExpr::Map(key, value, _) => {
            collect_type_refs(key, interner, out);
            collect_type_refs(value, interner, out);
        }
        TypeExpr::Optional(inner, _)
        | TypeExpr::List(inner, _)
        | TypeExpr::Error(inner, _)
        | TypeExpr::Member(inner, _, _)
        | TypeExpr::Chan(inner, _)
        | TypeExpr::Code(inner, _) => collect_type_refs(inner, interner, out),
        TypeExpr::Apply { name, args, .. } => {
            out.insert(interner.resolve(*name).to_string());
            for arg in args {
                collect_type_refs(arg, interner, out);
            }
        }
        // `Stack.Item`
        TypeExpr::Path(path, _) => {
            out.insert(interner.resolve(path[0]).to_string());
        }
        TypeExpr::Type(_) => {}
    }
}

fn collect_stmt_refs(stmt: &Stmt, interner: &Interner, out: &mut HashSet<String>) {
    match stmt {
        Stmt::Binding(b) => collect_expr_refs(&b.value, interner, out),
        Stmt::Destructure { value, .. } => collect_expr_refs(value, interner, out),
        Stmt::Expr(e)
        | Stmt::Return(Some(e), _)
        | Stmt::Fail(e, _)
        | Stmt::Claim { value: e, .. } => collect_expr_refs(e, interner, out),
        Stmt::Panic(Some(e), _) => collect_expr_refs(e, interner, out),
        Stmt::Panic(None, _) => {}
        Stmt::Return(None, _) => {}
        Stmt::Break(_) | Stmt::Continue(_) => {}
        Stmt::Ensure {
            cond, else_block, ..
        } => {
            collect_expr_refs(cond, interner, out);
            for s in &else_block.stmts {
                collect_stmt_refs(s, interner, out);
            }
        }
        Stmt::Each { iter, body, .. } => {
            collect_expr_refs(iter, interner, out);
            for s in &body.stmts {
                collect_stmt_refs(s, interner, out);
            }
        }
        Stmt::While { cond, body, .. } => {
            collect_expr_refs(cond, interner, out);
            for s in &body.stmts {
                collect_stmt_refs(s, interner, out);
            }
        }
        Stmt::Loop { body, .. } => {
            for s in &body.stmts {
                collect_stmt_refs(s, interner, out);
            }
        }
        Stmt::MultiAssign {
            targets, values, ..
        } => {
            for t in targets {
                collect_expr_refs(t, interner, out);
            }
            for v in values {
                collect_expr_refs(v, interner, out);
            }
        }
        Stmt::Guarded { stmt, cond, .. } => {
            collect_expr_refs(cond, interner, out);
            collect_stmt_refs(stmt, interner, out);
        }
        Stmt::When { subjects, arms, .. } => {
            for s in subjects {
                collect_expr_refs(s, interner, out);
            }
            for arm in arms {
                collect_when_pattern_refs(&arm.pattern, interner, out);
                collect_expr_refs(&arm.body, interner, out);
            }
        }
        Stmt::Scope { body, .. } => {
            for s in &body.stmts {
                collect_stmt_refs(s, interner, out);
            }
        }
        Stmt::Comptime(cs) => match cs {
            ComptimeStmt::Block(b, _) => {
                for s in &b.stmts {
                    collect_stmt_refs(s, interner, out);
                }
            }
            ComptimeStmt::If {
                cond,
                then_block,
                else_block,
                ..
            } => {
                collect_expr_refs(cond, interner, out);
                for s in &then_block.stmts {
                    collect_stmt_refs(s, interner, out);
                }
                if let Some(eb) = else_block {
                    for s in &eb.stmts {
                        collect_stmt_refs(s, interner, out);
                    }
                }
            }
            ComptimeStmt::Each { iter, body, .. } => {
                collect_expr_refs(iter, interner, out);
                for s in &body.stmts {
                    collect_stmt_refs(s, interner, out);
                }
            }
        },
    }
}

fn collect_when_pattern_refs(pat: &WhenPattern, interner: &Interner, out: &mut HashSet<String>) {
    match pat {
        WhenPattern::Expr(p) | WhenPattern::After(p) => collect_expr_refs(p, interner, out),
        WhenPattern::Else | WhenPattern::VariantBind { .. } => {}
        WhenPattern::Tuple { elems, .. } => {
            for e in elems {
                collect_when_pattern_refs(e, interner, out);
            }
        }
    }
}

fn collect_expr_refs(expr: &Expr, interner: &Interner, out: &mut HashSet<String>) {
    match expr {
        Expr::Applied { args, expr, .. } => {
            for arg in args {
                collect_type_refs(arg, interner, out);
            }
            collect_expr_refs(expr, interner, out);
        }
        Expr::Ident(name, _) => {
            out.insert(interner.resolve(*name).to_string());
        }
        Expr::It(_) => {
            out.insert("it".to_string());
        }
        Expr::IndexIdent(_) => {
            out.insert("index".to_string());
        }
        Expr::ErrIdent(_) => {
            out.insert("err".to_string());
        }
        Expr::ComptimeRef { name, .. } => {
            let name = interner.resolve(*name);
            out.insert(format!("#{name}"));
            out.insert(name.to_string());
        }
        Expr::Binary { left, right, .. }
        | Expr::Or { left, right, .. }
        | Expr::Assign {
            target: left,
            value: right,
            ..
        } => {
            collect_expr_refs(left, interner, out);
            collect_expr_refs(right, interner, out);
        }
        Expr::Unary { expr: e, .. }
        | Expr::Await(e, _)
        | Expr::Spawn { body: e, .. }
        | Expr::Shared { value: e, .. }
        | Expr::Duration { value: e, .. }
        | Expr::Quote { body: e, .. }
        | Expr::Splice { code: e, .. } => collect_expr_refs(e, interner, out),
        Expr::Call { callee, args, .. } => {
            collect_expr_refs(callee, interner, out);
            for a in args {
                collect_expr_refs(a, interner, out);
            }
        }
        Expr::Pipeline {
            base, method, args, ..
        } => {
            // `xs.stretch(3)` may call the function `stretch` of this file.
            out.insert(interner.resolve(*method).to_string());
            collect_expr_refs(base, interner, out);
            for a in args {
                collect_expr_refs(a, interner, out);
            }
        }
        Expr::Field { base, .. } => collect_expr_refs(base, interner, out),
        Expr::Index { base, index, .. } => {
            collect_expr_refs(base, interner, out);
            collect_expr_refs(index, interner, out);
        }
        Expr::Slice {
            base, start, end, ..
        } => {
            collect_expr_refs(base, interner, out);
            collect_expr_refs(start, interner, out);
            collect_expr_refs(end, interner, out);
        }
        Expr::Array(elems, _) | Expr::Text(elems, _) => {
            for e in elems {
                collect_expr_refs(e, interner, out);
            }
        }
        Expr::ArrayRepeat { value, len, .. } => {
            collect_expr_refs(value, interner, out);
            collect_expr_refs(len, interner, out);
        }
        Expr::Ternary {
            cond,
            then_expr,
            else_expr,
            ..
        } => {
            collect_expr_refs(cond, interner, out);
            collect_expr_refs(then_expr, interner, out);
            collect_expr_refs(else_expr, interner, out);
        }
        Expr::Map(entries, _) => {
            for e in entries {
                if let MapKey::Expr(k) = &e.key {
                    collect_expr_refs(k, interner, out);
                }
                collect_expr_refs(&e.value, interner, out);
            }
        }
        Expr::Record(fields, _)
        | Expr::StructLit { fields, .. }
        | Expr::InferredStruct { fields, .. } => {
            if let Expr::StructLit { name: Some(n), .. } = expr {
                out.insert(interner.resolve(*n).to_string());
            }
            for f in fields {
                collect_expr_refs(&f.value, interner, out);
            }
        }
        Expr::Range { start, end, .. } => {
            collect_expr_refs(start, interner, out);
            collect_expr_refs(end, interner, out);
        }
        Expr::If {
            cond,
            then_block,
            else_block,
            ..
        } => {
            collect_expr_refs(cond, interner, out);
            for s in &then_block.stmts {
                collect_stmt_refs(s, interner, out);
            }
            if let Some(eb) = else_block {
                for s in &eb.stmts {
                    collect_stmt_refs(s, interner, out);
                }
            }
        }
        Expr::Block(b) | Expr::ComptimeBlock { body: b, .. } => {
            for s in &b.stmts {
                collect_stmt_refs(s, interner, out);
            }
        }
        Expr::OrErr { left, body, .. } => {
            collect_expr_refs(left, interner, out);
            for s in &body.stmts {
                collect_stmt_refs(s, interner, out);
            }
        }
        Expr::Chan { capacity, .. } => collect_expr_refs(capacity, interner, out),
        Expr::NamedVariant { sum, args, .. } => {
            out.insert(interner.resolve(*sum).to_string());
            for a in args {
                collect_expr_refs(a, interner, out);
            }
        }
        Expr::ComptimeIf {
            cond,
            then_block,
            else_block,
            ..
        } => {
            collect_expr_refs(cond, interner, out);
            for s in &then_block.stmts {
                collect_stmt_refs(s, interner, out);
            }
            if let Some(eb) = else_block {
                for s in &eb.stmts {
                    collect_stmt_refs(s, interner, out);
                }
            }
        }
        Expr::ComptimeEach { iter, body, .. } => {
            collect_expr_refs(iter, interner, out);
            for s in &body.stmts {
                collect_stmt_refs(s, interner, out);
            }
        }
        Expr::ComptimeField { base, field, .. } => {
            collect_expr_refs(base, interner, out);
            collect_expr_refs(field, interner, out);
        }
        Expr::Lambda { body, .. } => match body.as_ref() {
            FnBody::Expr(e) => collect_expr_refs(e, interner, out),
            FnBody::Block(b) => {
                for s in &b.stmts {
                    collect_stmt_refs(s, interner, out);
                }
            }
        },
        Expr::Panic { message, .. } => {
            if let Some(m) = message {
                collect_expr_refs(m, interner, out);
            }
        }
        Expr::MacroCall(call) => {
            // A macro, or a constant or function of compile time: `#LIMIT`.
            let name = interner.resolve(call.name);
            out.insert(format!("#{name}"));
            out.insert(name.to_string());
            collect_token_refs(&call.input, interner, out);
        }
        Expr::Int(..)
        | Expr::String(..)
        | Expr::Float(..)
        | Expr::Bool(..)
        | Expr::None(_)
        | Expr::Embed { .. }
        | Expr::GoalType(_) => {}
    }
}

/// Names used inside `"...{expr}..."` holes. Interpolation is still a string at
/// this pass, so a private helper called only from a hole (`gui_paint_node(...)`)
/// would otherwise be dropped when the module is imported.
fn collect_string_hole_refs(src: &str, out: &mut HashSet<String>) {
    let b = src.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' {
            i += 1;
            if i < b.len() {
                i += 1;
            }
            continue;
        }
        if b[i] != b'{' {
            i += 1;
            continue;
        }
        if i + 1 < b.len() && b[i + 1] == b'{' {
            i += 2;
            continue;
        }
        let start = i + 1;
        let mut depth = 1i32;
        let mut j = start;
        while j < b.len() && depth > 0 {
            if b[j] == b'{' {
                depth += 1;
            } else if b[j] == b'}' {
                depth -= 1;
            }
            if depth > 0 {
                j += 1;
            }
        }
        if depth != 0 {
            break;
        }
        if let Ok(hole) = std::str::from_utf8(&b[start..j]) {
            collect_hole_idents(hole, out);
        }
        i = j + 1;
    }
}

fn collect_hole_idents(hole: &str, out: &mut HashSet<String>) {
    let b = hole.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_alphabetic() || c == b'_' {
            let s = i;
            i += 1;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            if let Ok(name) = std::str::from_utf8(&b[s..i]) {
                out.insert(name.to_string());
            }
        } else {
            i += 1;
        }
    }
}

/// Bindings a module passes on, transitively: what its `+use` items bring in, or all its `use`
/// items when it exports nothing itself.
fn collect_reexported(
    path: &Path,
    reexports: &HashMap<PathBuf, Vec<PathBuf>>,
    loaded: &HashMap<PathBuf, Vec<SymId>>,
    out: &mut Vec<(PathBuf, SymId)>,
    seen: &mut HashSet<PathBuf>,
) {
    if !seen.insert(path.to_path_buf()) {
        return;
    }
    for child in reexports.get(path).into_iter().flatten() {
        if let Some(bindings) = loaded.get(child) {
            out.extend(bindings.iter().map(|name| (child.clone(), *name)));
        }
        collect_reexported(child, reexports, loaded, out, seen);
    }
}

/// Analyze `entry` resolving `use` graph. Std modules require `use std.*`.
pub fn analyze_project(entry: &Path) -> ProjectAnalyze {
    analyze_project_with_paths(entry, &[])
}

/// Analyze `entry` with named package roots used after sibling-module lookup.
///
/// A search path `("router", "/cache/router/src")` resolves `use router` to
/// `src/lib.sr` and `use router.http` to `src/http.sr`.
pub fn analyze_project_with_paths(
    entry: &Path,
    extra_search_paths: &[(String, PathBuf)],
) -> ProjectAnalyze {
    analyze_project_with_paths_and_cfg(entry, extra_search_paths, &CfgContext::host())
}

/// Analyze a project with an explicit target and feature configuration.
pub fn analyze_project_with_paths_and_cfg(
    entry: &Path,
    extra_search_paths: &[(String, PathBuf)],
    cfg: &CfgContext,
) -> ProjectAnalyze {
    let first = (Interner::with_capacity(512), Default::default());
    analyze_next_version(entry, extra_search_paths, cfg, first)
}

/// Analyze a program again that may have changed. With the symbols and names of the analysis
/// before it, everything that is still there keeps its id and its name.
pub fn analyze_next_version(
    entry: &Path,
    extra_search_paths: &[(String, PathBuf)],
    cfg: &CfgContext,
    before: (Interner, scopes::ModuleNames),
) -> ProjectAnalyze {
    let entry = real_path(entry);
    match fs::read_to_string(&entry) {
        Ok(text) => analyze_project_text_with_overlays(
            &entry,
            text,
            extra_search_paths,
            HashMap::new(),
            cfg,
            before,
            None,
        ),
        Err(e) => {
            let (mut interner, names) = before;
            let mut diagnostics = Diagnostics::new();
            diagnostics.error(
                super_core::DiagnosticKind::Syntax,
                super_core::Span::default(),
                format!("cannot read {}: {e}", entry.display()),
            );
            let entry_dir = entry
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .to_path_buf();
            let empty_docs = interner.intern("");
            let sema = SemanticAnalyzer::new(&mut interner, &mut diagnostics);
            let typed = sema.analyze(&Module {
                items: vec![],
                span: super_core::Span::default(),
                docs: empty_docs,
                macros: Vec::new(),
                macro_files: Vec::new(),
                hidden: Default::default(),
                visible: Default::default(),
                used: Default::default(),
                generics: Default::default(),
                constants: Default::default(),
                computed: Default::default(),
            });
            ProjectAnalyze {
                module: Module {
                    items: vec![],
                    span: super_core::Span::default(),
                    docs: empty_docs,
                    macros: Vec::new(),
                    macro_files: Vec::new(),
                    hidden: Default::default(),
                    visible: Default::default(),
                    used: Default::default(),
                    generics: Default::default(),
                    constants: Default::default(),
                    computed: Default::default(),
                },
                typed,
                interner,
                diagnostics,
                tokens: vec![],
                std_imports: HashSet::new(),
                entry_dir,
                meta_cache: MetaCache::default(),
                std_root: find_std_root_for_entry(&entry),
                import_targets: Vec::new(),
                module_docs: HashMap::new(),
                symbol_origins: HashMap::new(),
                sources: Arc::default(),
                files: vec![entry],
                names,
            }
        }
    }
}

/// Like [`analyze_project`], but uses `text` for the entry file (LSP buffer overlay).
pub fn analyze_project_text(entry: &Path, text: impl Into<String>) -> ProjectAnalyze {
    analyze_project_text_with_paths(entry, text, &[])
}

/// [`analyze_project_text`] where some imported files have another text than on the disk. Their
/// paths are canonical.
pub fn analyze_project_buffers(
    entry: &Path,
    text: impl Into<String>,
    buffers: HashMap<PathBuf, String>,
) -> ProjectAnalyze {
    let before = (Interner::with_capacity(512), Default::default());
    analyze_project_text_with_overlays(entry, text, &[], buffers, &CfgContext::host(), before, None)
}

/// Buffer-overlay variant of [`analyze_project_with_paths`].
pub fn analyze_project_text_with_paths(
    entry: &Path,
    text: impl Into<String>,
    extra_search_paths: &[(String, PathBuf)],
) -> ProjectAnalyze {
    analyze_project_text_with_paths_and_cfg(entry, text, extra_search_paths, &CfgContext::host())
}

pub fn analyze_project_text_with_paths_and_cfg(
    entry: &Path,
    text: impl Into<String>,
    extra_search_paths: &[(String, PathBuf)],
    cfg: &CfgContext,
) -> ProjectAnalyze {
    analyze_project_text_with_overlays(
        entry,
        text,
        extra_search_paths,
        HashMap::new(),
        cfg,
        (Interner::with_capacity(512), Default::default()),
        None,
    )
}

/// Like [`analyze_project_text_with_paths`], with optional path→buffer overlays
/// (used when a `*.law.sr` / `*.proof.sr` sidecar is open in the LSP). `sidecar`: the file
/// that was asked for, if it holds the laws of `entry`.
fn analyze_project_text_with_overlays(
    entry: &Path,
    text: impl Into<String>,
    extra_search_paths: &[(String, PathBuf)],
    mut overlays: HashMap<PathBuf, String>,
    cfg: &CfgContext,
    before: (Interner, scopes::ModuleNames),
    sidecar: Option<&Path>,
) -> ProjectAnalyze {
    let text = text.into();
    let entry = real_path(entry);

    // Opening a verify sidecar alone must analyze the primary module so `#law`
    // bodies see `Account` / `transfer` / etc. Overlay the sidecar buffer.
    if crate::verify::is_verify_sidecar(&entry)
        && let Some(primary) = crate::verify::resolve_sidecar_primary(&entry)
    {
        let primary = real_path(&primary);
        if primary != entry && sidecar.is_none() {
            overlays.insert(entry.clone(), text);
            let primary_text = overlays
                .get(&primary)
                .cloned()
                .or_else(|| fs::read_to_string(&primary).ok())
                .unwrap_or_default();
            return analyze_project_text_with_overlays(
                &primary,
                primary_text,
                extra_search_paths,
                overlays,
                cfg,
                before,
                Some(&entry),
            );
        }
    }

    let (mut interner, mut names) = before;
    let mut diagnostics = Diagnostics::new();
    let std_root = find_std_root_for_entry(&entry);
    let entry_dir = entry
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();

    let source = SourceFile::new(entry.display().to_string(), text);
    // Number 0 is the file that was asked for, also if it holds the laws of another one.
    let mut files: Vec<PathBuf> = sidecar.map(Path::to_path_buf).into_iter().collect();
    let first = files.len() as u32;
    files.push(entry.clone());
    let (mut module, mut tokens) = parse_source(&source, &mut interner, &mut diagnostics, first);
    let mut sources = HashMap::from([(first, source)]);
    strip_cfg_items(&mut module, &interner, &mut diagnostics, cfg);

    let mut std_imports = HashSet::new();
    let mut loaded: HashSet<PathBuf> = HashSet::new();
    let mut loaded_bindings: HashMap<PathBuf, Vec<SymId>> = HashMap::new();
    loaded.insert(entry.clone());
    let mut merged_items: Vec<Item> = Vec::new();
    // Folder and module of the file with the `use`, the item, and whether that file is the entry.
    let mut pending_uses: Vec<(PathBuf, PathBuf, UseItem, bool)> = Vec::new();
    // The files with laws and proofs: what they import is for them only.
    let mut law_files: HashSet<u32> = HashSet::new();
    let mut exported_names: HashMap<PathBuf, HashSet<String>> = HashMap::new();
    let mut graph = scopes::Graph {
        modules: vec![entry.clone(); files.len()],
        imports: HashMap::new(),
        exporting: HashSet::new(),
        provided: HashSet::new(),
        left_out: HashMap::new(),
        roots: extra_search_paths.to_vec(),
    };
    let mut resolved_entry_bindings: HashMap<Span, Vec<(PathBuf, SymId)>> = HashMap::new();
    // Pure `use`-only modules (deprecated shims such as `std.sys.epoll`) re-export what
    // they import: shim path -> the module paths it pulls in.
    let mut reexports: HashMap<PathBuf, Vec<PathBuf>> = HashMap::new();
    let mut entry_use_paths: Vec<EntryUsePath> = Vec::new();
    let mut import_targets: Vec<ImportTarget> = Vec::new();
    let mut module_docs: HashMap<PathBuf, SymId> = HashMap::new();
    let mut symbol_origins: HashMap<SymId, SymbolOrigin> = HashMap::new();
    if !interner.resolve(module.docs).is_empty() {
        module_docs.insert(entry.clone(), module.docs);
    }

    // Bend-style companions: `*.law.sr` / `*.proof.sr` beside the entry (and under
    // `laws/` / `src/` when a Pod root is discoverable).
    let pod_root = find_pod_root(&entry_dir);
    let companions = crate::verify::discover_law_proof_files(&entry, pod_root.as_deref());
    for companion in (companions.into_iter()).chain(sidecar.map(Path::to_path_buf)) {
        let companion = real_path(&companion);
        if !loaded.insert(companion.clone()) {
            continue;
        }
        let Some(comp_text) = overlay_text(&overlays, &companion)
            .or_else(|| std::fs::read_to_string(&companion).ok())
        else {
            continue;
        };
        let asked = sidecar == Some(companion.as_path());
        let file = if asked { 0 } else { files.len() as u32 };
        if !asked {
            files.push(companion.clone());
            graph.modules.push(entry.clone());
        }
        let comp_src = SourceFile::new(companion.display().to_string(), comp_text);
        let (mut comp_mod, comp_tokens) =
            parse_source(&comp_src, &mut interner, &mut diagnostics, file);
        if asked {
            tokens = comp_tokens;
        }
        sources.insert(file, comp_src);
        law_files.insert(file);
        strip_cfg_items(&mut comp_mod, &interner, &mut diagnostics, cfg);
        if !interner.resolve(comp_mod.docs).is_empty() {
            module_docs.insert(companion.clone(), comp_mod.docs);
        }
        let comp_dir = companion
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        for item in &comp_mod.items {
            if let Item::Use(u) = item {
                pending_uses.push((comp_dir.clone(), entry.clone(), u.clone(), false));
            }
        }
        module.items.extend(comp_mod.items);
    }

    if module.items.iter().any(is_exported_item) {
        graph.exporting.insert(entry.clone());
    }
    // Collect uses from entry first
    for item in &module.items {
        if let Item::Use(u) = item {
            pending_uses.push((entry_dir.clone(), entry.clone(), u.clone(), true));
        }
    }

    while let Some((from_dir, importer, use_item, is_entry_use)) = pending_uses.pop() {
        let segs: Vec<String> = use_item
            .path
            .iter()
            .map(|s| interner.resolve(*s).to_string())
            .collect();
        // `use std.data.{column, frame, plan}` → sibling modules when selectors are
        // *loadable* modules under the path prefix. Otherwise keep export-selector
        // semantics (`use models.{User}` / `use std.poll.{POLL_READ}`).
        // Note: `resolve_module_path` may return a virtual `stdlib://…` for any dotted
        // std path via `legacy_rel_path` — require `load_module_text` success.
        // If *any* selector is a loadable sibling module, treat the brace as a
        // multi-module import (error on the rest) instead of falling through to
        // export-select on the parent path.
        if let Some(sels) = &use_item.selectors
            && !sels.is_empty()
            && use_item.alias.is_none()
        {
            let mut child_uses = Vec::with_capacity(sels.len());
            let mut missing: Vec<String> = Vec::new();
            // `#name` is never a module.
            let hashed = &use_item.macros;
            let mut plain = sels.clone();
            for sel in hashed {
                if let Some(at) = plain.iter().position(|name| name == sel) {
                    plain.remove(at);
                }
            }
            for sel in &plain {
                let name = interner.resolve(*sel).to_string();
                let mut child_segs = segs.clone();
                child_segs.push(name.clone());
                let loadable = resolve_module_path(
                    &from_dir,
                    &child_segs,
                    std_root.as_deref(),
                    extra_search_paths,
                )
                .and_then(|p| load_module_text(&p, &child_segs, &overlays))
                .is_some();
                if loadable {
                    let mut path = use_item.path.clone();
                    path.push(*sel);
                    child_uses.push(UseItem {
                        exported: use_item.exported,
                        path,
                        alias: None,
                        selectors: None,
                        macros: Vec::new(),
                        files: Vec::new(),
                        renames: Vec::new(),
                        bindings: Vec::new(),
                        span: use_item.span,
                        docs: use_item.docs,
                    });
                } else {
                    missing.push(name);
                }
            }
            if !child_uses.is_empty() {
                for name in &missing {
                    let full = format!("{}.{}", segs.join("."), name);
                    diagnostics.error(
                        super_core::DiagnosticKind::Syntax,
                        use_item.span,
                        format!("cannot resolve module `{full}` in braced multi-import"),
                    );
                }
                let is_module = || {
                    let std_root = std_root.as_deref();
                    let path = resolve_module_path(&from_dir, &segs, std_root, extra_search_paths)?;
                    load_module_text(&path, &segs, &overlays)
                };
                if !hashed.is_empty() && is_module().is_none() {
                    let of = segs.join(".");
                    let name = interner.resolve(hashed[0]);
                    let child = interner.resolve(plain[0]);
                    diagnostics.error_help(
                        super_core::DiagnosticKind::Syntax,
                        use_item.span,
                        format!("`{of}` is a folder of modules and has no macro `#{name}`"),
                        format!("name the module: `use {of}.{child}.{{#{name}}}`"),
                    );
                } else if !hashed.is_empty() {
                    let mut rest = use_item.clone();
                    rest.selectors = Some(hashed.clone());
                    pending_uses.push((from_dir.clone(), importer.clone(), rest, is_entry_use));
                }
                // Enqueue loadable children (same entry/dep flag).
                for child in child_uses.into_iter().rev() {
                    pending_uses.push((from_dir.clone(), importer.clone(), child, is_entry_use));
                }
                continue;
            }
        }
        if is_entry_use && let Some(called) = use_item.alias.or(use_item.path.last().copied()) {
            std_imports.insert(interner.resolve(called).to_string());
        }
        if use_item.alias.is_none() && segs.first().map(|s| s.as_str()) == Some("std") {
            match segs.len() {
                1 => {
                    std_imports.insert("*".into());
                }
                2 => {
                    std_imports.insert(segs[1].clone());
                }
                _ => {
                    if let Some(last) = segs.last() {
                        std_imports.insert(last.clone());
                    }
                }
            }
        }
        let Some(path) =
            resolve_module_path(&from_dir, &segs, std_root.as_deref(), extra_search_paths)
        else {
            diagnostics.error(
                super_core::DiagnosticKind::Syntax,
                use_item.span,
                format!(
                    "cannot resolve module `{}` (use std.* from the Super stdlib, or a sibling .sr file)",
                    segs.join(".")
                ),
            );
            continue;
        };
        let uses = graph.imports.entry(importer).or_default();
        uses.push(scopes::Import {
            path: path.clone(),
            namespace: use_item.alias.or(use_item.path.last().copied()),
            selectors: use_item.selectors.clone(),
            macros: use_item.macros.clone(),
            span: use_item.span,
            renames: use_item.renames.clone(),
            exported: use_item.exported,
            only_for: Some(use_item.span.file_index()).filter(|file| law_files.contains(file)),
        });
        if is_entry_use {
            import_targets.push(ImportTarget {
                span: use_item.span,
                path: path.clone(),
            });
            entry_use_paths.push((use_item.span, path.clone(), use_item.selectors.clone()));
        }
        // The entry's items are in the program anyway.
        if path == entry {
            continue;
        }
        if !loaded.insert(path.clone()) {
            // It keeps its number, by which its private names are told from those of others.
            let file = files.iter().position(|file| *file == path).unwrap_or(0) as u32;
            let added = append_missing_exports(
                &path,
                &segs,
                use_item.selectors.as_deref(),
                &mut merged_items,
                &mut interner,
                &mut symbol_origins,
                &graph.modules,
                file,
                &overlays,
                cfg,
            );
            if let Some(bindings) = loaded_bindings.get_mut(&path) {
                for sym in added {
                    if !bindings.contains(&sym) {
                        bindings.push(sym);
                    }
                }
            }
            if is_entry_use && let Some(bindings) = loaded_bindings.get(&path) {
                let bindings = if let Some(selectors) = &use_item.selectors {
                    bindings
                        .iter()
                        .copied()
                        .filter(|binding| selectors.contains(binding))
                        .collect()
                } else {
                    bindings.clone()
                };
                merge_entry_bindings(&mut resolved_entry_bindings, use_item.span, &path, bindings);
            }
            continue;
        }
        let Some(dep_text) = load_module_text(&path, &segs, &overlays) else {
            diagnostics.error(
                super_core::DiagnosticKind::Syntax,
                use_item.span,
                format!("cannot read {}", path.display()),
            );
            continue;
        };
        let dep_src = SourceFile::new(path.display().to_string(), dep_text);
        let file = files.len() as u32;
        files.push(path.clone());
        graph.modules.push(path.clone());
        let (mut dep_mod, _) = parse_source(&dep_src, &mut interner, &mut diagnostics, file);
        sources.insert(file, dep_src);
        strip_cfg_items(&mut dep_mod, &interner, &mut diagnostics, cfg);
        crate::embed::settle(&mut dep_mod, &path, &mut interner);
        if !interner.resolve(dep_mod.docs).is_empty() {
            module_docs.insert(path.clone(), dep_mod.docs);
        }
        // Merge `*.law.sr` / `*.proof.sr` companions beside each dependency module.
        for companion in crate::verify::discover_law_proof_files(&path, None) {
            let companion = real_path(&companion);
            if !loaded.insert(companion.clone()) {
                continue;
            }
            let Some(comp_text) = overlay_text(&overlays, &companion)
                .or_else(|| std::fs::read_to_string(&companion).ok())
            else {
                continue;
            };
            let cfile = files.len() as u32;
            files.push(companion.clone());
            graph.modules.push(path.clone());
            let comp_src = SourceFile::new(companion.display().to_string(), comp_text);
            let (mut comp_mod, _) = parse_source(&comp_src, &mut interner, &mut diagnostics, cfile);
            sources.insert(cfile, comp_src);
            law_files.insert(cfile);
            strip_cfg_items(&mut comp_mod, &interner, &mut diagnostics, cfg);
            dep_mod.items.extend(comp_mod.items);
        }
        let dep_dir = path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        for item in &dep_mod.items {
            if let Item::Use(u) = item {
                pending_uses.push((dep_dir.clone(), path.clone(), u.clone(), false));
            }
        }
        let passes_all_on = !dep_mod.items.iter().any(is_exported_item);
        if !passes_all_on {
            graph.exporting.insert(path.clone());
        }
        if dep_mod
            .items
            .iter()
            .any(|item| matches!(item, Item::Use(_)))
        {
            for item in &dep_mod.items {
                let Item::Use(u) = item else { continue };
                if !(passes_all_on || u.exported) {
                    continue;
                }
                let child_segs: Vec<String> = u
                    .path
                    .iter()
                    .map(|s| interner.resolve(*s).to_string())
                    .collect();
                if let Some(child) = resolve_module_path(
                    &dep_dir,
                    &child_segs,
                    std_root.as_deref(),
                    extra_search_paths,
                ) {
                    reexports.entry(path.clone()).or_default().push(child);
                }
            }
        }
        let named = dep_mod.items.iter().filter(|item| is_exported_item(item));
        let named = named.filter_map(|item| item_name(item, &interner));
        exported_names.insert(path.clone(), named.collect());
        let exports = filter_exports(dep_mod.items, use_item.selectors.as_deref(), &interner);
        let exported_bindings: Vec<SymId> = exports
            .iter()
            .filter(|item| is_exported_item(item))
            .filter_map(|item| match item {
                Item::Binding(binding) => Some(binding.name),
                Item::Struct(def) => Some(def.name),
                Item::Sum(def) => Some(def.name),
                Item::Function(function) => Some(function.name),
                Item::Trait(def) => Some(def.name),
                _ => None,
            })
            .collect();
        loaded_bindings.insert(path.clone(), exported_bindings.clone());
        if is_entry_use {
            merge_entry_bindings(
                &mut resolved_entry_bindings,
                use_item.span,
                &path,
                exported_bindings,
            );
        }
        register_item_origins(&mut symbol_origins, &path, &exports);
        merged_items.extend(exports);
    }

    let mut files_of: HashMap<Span, Vec<u32>> = HashMap::new();
    for (key, path, selectors) in entry_use_paths {
        let from = files_of.entry(key).or_default();
        let mut open = vec![&path];
        while let Some(path) = open.pop() {
            let file = files.iter().position(|file| file == path);
            if let Some(file) = file.and_then(|file| u32::try_from(file).ok())
                && !from.contains(&file)
            {
                from.push(file);
                open.extend(reexports.get(path).into_iter().flatten());
            }
        }
        let mut inherited = Vec::new();
        collect_reexported(
            &path,
            &reexports,
            &loaded_bindings,
            &mut inherited,
            &mut HashSet::new(),
        );
        if inherited.is_empty() {
            continue;
        }
        let slot = resolved_entry_bindings.entry(key).or_default();
        for binding in inherited {
            let wanted = selectors
                .as_ref()
                .is_none_or(|sel| sel.contains(&binding.1));
            if wanted && !slot.contains(&binding) {
                slot.push(binding);
            }
        }
    }

    // The methods of arrays and maps belong to every program that may call one, and `own.sr` to
    // every program with a type that says what an operator or a text does with it.
    let calls_lists = sources.values().any(|s| calls_list_method(&s.text));
    let traits = language_traits(graph.imports.values().flatten(), &interner);
    let mut items = merged_items.iter().chain(&module.items);
    let own_traits = items.any(|item| declares_language_trait(item, &traits, &interner));
    // A test with parameters gets their values from there.
    let mut items = module.items.iter();
    let has_cases = items.any(|item| matches!(item, Item::Test(test) if test.cases > 0));
    for (folder, name, wanted) in [
        ("core", "list", calls_lists || has_cases),
        ("core", "own", own_traits),
        ("diag", "cases", has_cases),
    ] {
        let segs = ["std", folder, name].map(str::to_owned);
        if !wanted {
            continue;
        }
        let Some(path) =
            resolve_module_path(&entry_dir, &segs, std_root.as_deref(), extra_search_paths)
        else {
            continue;
        };
        if path == entry {
            continue;
        }
        if loaded.contains(&path) {
            // Perhaps only what the braces of a `use` name.
            let file = files.iter().position(|file| *file == path).unwrap_or(0) as u32;
            append_missing_exports(
                &path,
                &segs,
                None,
                &mut merged_items,
                &mut interner,
                &mut symbol_origins,
                &graph.modules,
                file,
                &overlays,
                cfg,
            );
        } else if let Some(text) = load_module_text(&path, &segs, &overlays) {
            let file = files.len() as u32;
            files.push(path.clone());
            graph.modules.push(path.clone());
            graph.provided.insert(path.clone());
            let source = SourceFile::new(path.display().to_string(), text);
            let (mut library, _) = parse_source(&source, &mut interner, &mut diagnostics, file);
            sources.insert(file, source);
            library.items.retain(|item| !matches!(item, Item::Test(_)));
            register_item_origins(&mut symbol_origins, &path, &library.items);
            merged_items.extend(library.items);
        }
    }

    imported_first(&mut merged_items, &graph, &entry);

    // Entry items last. Keep Use items so semantic analysis
    // can report unused imports after module resolution.
    let local_item_start = merged_items.len();
    merged_items.append(&mut module.items);
    for item in &merged_items {
        let of = item_file(item).and_then(|file| graph.modules.get(file as usize));
        if let Some(names) = of.and_then(|path| exported_names.get_mut(path))
            && let Some(name) = item_name(item, &interner)
        {
            names.remove(&name);
        }
    }
    graph.left_out = exported_names;
    module.items = merged_items;
    // Macros first: what a name in them means is only clear in the code that they make.
    let builtin = crate::sema::is_builtin_name;
    let mut scopes = scopes::Scopes::new(&module.items, &graph, builtin, &mut names, &mut interner);
    let (macros, sink) = (&mut scopes, &mut diagnostics);
    let touched = crate::macros::expand_program(&mut module, macros, &mut interner, sink);
    let renamed = scopes::resolve(
        &mut module.items,
        &touched,
        scopes,
        &mut names,
        &mut interner,
        &mut diagnostics,
    );
    for item in &mut module.items[local_item_start..] {
        let Item::Use(import) = item else { continue };
        import.files = files_of.remove(&import.span).unwrap_or_default();
        let Some(bindings) = resolved_entry_bindings.remove(&import.span) else {
            continue;
        };
        for (original, _) in &mut import.renames {
            let mut from = bindings.iter().filter(|(_, name)| name == original);
            if let Some(own) = from.find_map(|binding| renamed.names.get(binding)) {
                *original = *own;
            }
        }
        import.bindings = bindings
            .into_iter()
            .map(|binding| renamed.names.get(&binding).copied().unwrap_or(binding.1))
            .collect();
    }
    for ((path, name), own) in &renamed.names {
        if symbol_origins.get(name).is_some_and(|o| o.path == *path)
            && let Some(origin) = symbol_origins.remove(name)
        {
            symbol_origins.insert(*own, origin);
        }
    }
    module.hidden = renamed.hidden;
    module.used = renamed.used;
    module.visible = renamed.visible;
    crate::macros::finish(
        &mut module,
        &renamed.stores,
        &mut interner,
        &mut diagnostics,
    );
    let before = module.items.len();
    crate::replace::apply(&mut module, cfg.test, &mut interner, &mut diagnostics);
    // It puts its items first.
    let local_item_start = local_item_start + module.items.len() - before;
    let (typed, meta_cache) = crate::check_module(
        &mut module,
        local_item_start,
        &mut interner,
        &mut diagnostics,
        |sema, local_item_start| {
            sema.set_std_imports(std_imports.clone());
            sema.set_local_item_start(local_item_start);
            sema.set_embed_from(entry.parent().unwrap_or(Path::new("")).to_path_buf());
            // A7: a release build promotes E0303 and E0304 to errors, `SUPER_DENY_UNUSED=1`
            // E0305 too.
            if let Some(what) = std::env::var_os("SUPER_DENY_UNUSED") {
                sema.set_unused_as_error(true);
                sema.set_imports_as_error(what != "release");
            }
        },
    );

    ProjectAnalyze {
        module,
        typed,
        interner,
        diagnostics,
        tokens,
        std_imports,
        entry_dir,
        meta_cache,
        std_root,
        import_targets,
        module_docs,
        symbol_origins,
        sources: Arc::new(sources),
        files,
        names,
    }
}

/// Convenience: analyze a single in-memory buffer (tests) without file graph.
pub fn analyze_source(source: &SourceFile) -> crate::AnalyzeResult {
    crate::analyze(source)
}

#[cfg(test)]
mod reexport_tests {
    use super::*;

    fn errors_for(text: &str) -> Vec<String> {
        let dir = std::env::temp_dir();
        let analyzed = analyze_project_text(&dir.join("reexport_probe.sr"), text);
        analyzed
            .diagnostics
            .iter()
            .map(|d| d.message.clone())
            .collect()
    }

    #[test]
    fn the_loader_knows_every_method_of_lists_and_maps() {
        let text = embedded_stdlib_get("core/list.sr").expect("the library has the file");
        let mut declared: Vec<&str> = text
            .lines()
            .filter_map(|line| line.strip_prefix("    ")?.split_once('('))
            .filter(|(name, rest)| {
                name.chars().all(|c| c.is_ascii_lowercase() || c == '_')
                    && rest.trim_start_matches('@').starts_with("self")
            })
            .map(|(name, _)| name)
            .collect();
        let mut known = LIST_METHODS.to_vec();
        declared.sort_unstable();
        declared.dedup();
        known.sort_unstable();
        assert_eq!(declared, known);
    }

    #[test]
    fn private_types_travel_with_exported_users() {
        let text = "Span = {\n    lo: i64 = -1\n}\nRet = {\n    v: i64 = 0\n}\nArg = {\n    w: i64 = 0\n}\nBox2 = {\n    inner: Ret\n}\nLonely = {\n    z: i64 = 0\n}\nhelper() => 1\n+mk() => Span.{}\n+ret() : Ret => .{v: 1}\n+arg(a: Arg) : i64 => a.w\n+boxed(b: Box2) : i64 => 0\n";
        let src = SourceFile::new("dep.sr", text.to_string());
        let mut interner = Interner::new();
        let mut diags = Diagnostics::new();
        let (dep, _) = parse_source(&src, &mut interner, &mut diags, 0);
        assert!(!diags.has_errors(), "{diags:?}");
        let kept: HashSet<String> = filter_exports(dep.items, None, &interner)
            .iter()
            .filter_map(|it| item_name(it, &interner))
            .collect();
        for name in ["Span", "Ret", "Arg", "Box2", "mk", "ret", "arg", "boxed"] {
            assert!(kept.contains(name), "{name} dropped: {kept:?}");
        }
        assert!(
            !kept.contains("Lonely") && !kept.contains("helper"),
            "{kept:?}"
        );
    }

    #[test]
    fn private_struct_defaults_survive_import() {
        let dir = std::env::temp_dir().join(format!("super_priv_defaults_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("dep.sr"),
            "Span = {\n    lo: i64 = -1\n}\n+first_lo() : i64 {\n    s = Span.{}\n    s.lo\n}\n",
        )
        .unwrap();
        let main = dir.join("main.sr");
        let text = "use dep\n\ntest \"t\" {\n    assert_eq(first_lo(), -1)\n}\n";
        let analyzed = analyze_project_text(&main, text);
        let _ = std::fs::remove_dir_all(&dir);
        let errs: Vec<String> = analyzed
            .diagnostics
            .iter()
            .map(|d| d.message.clone())
            .collect();
        assert_eq!(errs, Vec::<String>::new());
        let has_span = analyzed
            .module
            .items
            .iter()
            .filter_map(|it| item_name(it, &analyzed.interner))
            .any(|name| plain(&name) == "Span");
        assert!(
            has_span,
            "private struct `Span` was not merged with its user"
        );
    }

    #[test]
    fn constants_of_an_imported_file_come_first() {
        let dir = std::env::temp_dir().join(format!("super_const_order_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
        file("low.sr", "+LIMIT = 42\n");
        file(
            "mid.sr",
            "use low\n+NEXT = LIMIT + 1\n+Box = {\n    n: i64 = LIMIT\n}\n",
        );
        file(
            "high.sr",
            "use mid\n+LAST = NEXT + 1\n+one() : Box => Box{}\n",
        );
        for uses in [
            "use high",
            "use high\nuse low",
            "use low\nuse high\nuse mid",
        ] {
            let text = format!("{uses}\nmain() {{ print(\"{{LAST}} {{one()}}\") }}\n");
            let analyzed = analyze_project_text(&dir.join("main.sr"), &text);
            let errors: Vec<_> = (analyzed.diagnostics.iter())
                .filter(|d| d.code != Some("E0305"))
                .map(|d| d.message.clone())
                .collect();
            assert_eq!(errors, Vec::<String>::new(), "{uses}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn names_belong_to_their_file() {
        let dir = std::env::temp_dir().join(format!("super_scopes_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
        file(
            "one.sr",
            "LIMIT = 1\n+shown() : i64 => LIMIT\n+only() => 1\n",
        );
        file("two.sr", "LIMIT = 2\n+shown() : i64 => LIMIT\n");
        let errors = |text: &str| -> Vec<(Option<&'static str>, String)> {
            let analyzed = analyze_project_text(&dir.join("main.sr"), text);
            let all = analyzed
                .diagnostics
                .iter()
                .filter(|d| d.code != Some("E0305"));
            all.map(|d| (d.code, d.message.clone())).collect()
        };
        let uses = "use one\nuse two\n";
        let private = errors(&format!("{uses}main() {{ print(LIMIT + only()) }}\n"));
        assert_eq!(private.len(), 1, "{private:?}");
        assert_eq!(private[0].0, Some("E0104"));
        assert!(private[0].1.starts_with("`LIMIT` is private to `"));
        let both = errors(&format!("{uses}main() {{ print(shown()) }}\n"));
        assert_eq!(both.len(), 1, "{both:?}");
        assert_eq!(both[0].0, Some("E0102"));
        assert!(both[0].1.starts_with("`shown` is exported by both `"));
        let clear = errors(&format!(
            "{uses}main() {{ print(\"{{one.shown()}} {{two.shown()}}\") }}\n"
        ));
        assert_eq!(clear, []);
        // `one.` finds what `one` exports, and what it passes on.
        file("front.sr", "+use one\nuse two\n+front() => 0\n");
        let passed = "use front\nmain() { print(front.only() + front.shown()) }\n";
        assert_eq!(errors(passed), []);
        file("three.sr", "+third() => 3\n");
        file("back.sr", "use three\n+back() => third()\n");
        for (call, code, message) in [
            ("one.LIMIT", "E0104", "`LIMIT` is private to `one`"),
            ("one.third()", "E0101", "module `one` has no `third`"),
            ("back.third()", "E0101", "module `back` has no `third`"),
        ] {
            let found = errors(&format!("use one\nuse back\nmain() {{ print({call}) }}\n"));
            assert_eq!(found, [(Some(code), message.to_owned())], "{call}");
        }
        // What `back` imports is not there for others.
        let found = errors("use back\nmain() { print(back.back() + three.third()) }\n");
        assert_eq!(
            found,
            [(Some("E0102"), "`three` is not imported".to_owned())]
        );
        let marked = errors("main() { print(a\u{E000}1) }\n");
        assert!(marked[0].1.contains("private-use character"), "{marked:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn declared_traits_are_checked_where_they_are_used() {
        let source = |body: &str| {
            format!(
                "Shape = trait {{ area(self) : f64 }}\n\
                 Dot: Shape = {{\n    x: i64\n    area(self) : f64 => 0.0\n}}\n\
                 Bare = {{ x: i64 }}\n\
                 Steps: Iter = {{\n    n: i64\n    next(@self) : i64? => none\n}}\n\
                 size(s: Shape) : f64 => s.area()\n{body}\n"
            )
        };
        assert_eq!(
            errors_for(&source("main() { print(size(Dot{x: 1})) }")),
            Vec::<String>::new()
        );
        for (body, message) in [
            (
                "main() { print(size(Bare{x: 1})) }",
                "expected `trait Shape`, found `Bare`",
            ),
            (
                "bad(s: Shape) => s.edges()\nmain() { print(bad(Dot{x: 1})) }",
                "`trait Shape` does not promise `edges`",
            ),
            (
                "main() { for Bare{x: 1} { print(it) } }",
                "cannot loop over `Bare`",
            ),
            (
                "main() {\n    s = Steps{n: 1}\n    for @s { it = 2 }\n}",
                "elements that `next` makes cannot be changed in place",
            ),
            (
                "main() { print(!Bare{x: 1}) }",
                "expected `bool`, found `Bare`",
            ),
        ] {
            let found = errors_for(&source(body));
            assert!(found.iter().any(|m| m == message), "{body}: {found:?}");
        }
    }

    #[test]
    fn conditions_hold_in_code_that_runs_while_compiling() {
        let month = "Month = i64 where it >= 1 && it <= 12\n#X = f()\nmain() { print(#X) }\n";
        for body in [
            "m: Month = 5\n    m += 10\n    m",
            "ms: [Month] = [5]\n    ms[0] = 20\n    ms[0]",
            "ms: [Month] = [5]\n    @ms.push(40)\n    ms[0]",
        ] {
            let found = errors_for(&format!("{month}f() : _ {{\n    {body}\n}}\n"));
            let told = |m: &String| m.contains("is not a Month: `it >= 1 && it <= 12` is false");
            assert!(
                found.len() == 1 && found.iter().all(told),
                "{body}: {found:?}"
            );
        }
    }

    #[test]
    fn a_bool_in_an_arm_is_a_value() {
        let with = |ty: &str| {
            errors_for(&format!(
                "g(a: {ty}, ok: bool) : i64 {{\n    when a {{\n        ok => 1\n        else => 2\n    }}\n}}\n\
                 main() {{}}\n"
            ))
        };
        assert_eq!(with("i64"), ["expected `i64`, found `bool`"]);
        assert!(with("bool").is_empty() && with("_").is_empty());
    }

    #[test]
    fn several_sums_need_every_combination() {
        let when = |arms: &str| {
            errors_for(&format!(
                "Sh = {{\n    Sq(a: i64)\n    No\n}}\nmain() {{\n    s, t = Sh.Sq(1), Sh.No\n    \
                 when (s, t) {{\n{arms}    }}\n}}\n"
            ))
        };
        let same = "(Sh.Sq, Sh.Sq) => print(1)\n";
        let none = "(Sh.No, _) => print(2)\n";
        assert_eq!(
            when(&format!("{same}{none}")),
            ["non-exhaustive `when`; missing `(Sq, No)`"]
        );
        assert!(when(&format!("{same}{none}(Sh.Sq, Sh.No) => print(3)\n")).is_empty());
        assert!(when(&format!("{same}else => print(3)\n")).is_empty());
    }

    #[test]
    fn code_that_grows_without_end_is_stopped() {
        for (source, wanted) in [
            (
                "rep(x: _, n: i64) {\n    if n == 0 { return '{ ${x} } }\n    r = rep(x, n - 1)\n    \
                 '{ ${r} + ${r} }\n}\nmain() { print(#rep('{ 1 }, 40)) }\n",
                "this takes too long to work out while compiling",
            ),
            (
                "w(b: _) { '{ #w(${b}) + #w(${b}) } }\nmain() { print(#w('{ 1 })) }\n",
                "this code quotes itself without end",
            ),
            (
                "main() {\n    n = 0\n    #for i in 0..3000000 { n += #i }\n    print(n)\n}\n",
                "this makes too much code",
            ),
        ] {
            let found = errors_for(source);
            assert!(found.iter().any(|m| m == wanted), "{wanted}: {found:?}");
        }
        let names: Vec<String> = (0..65536).map(|n| format!("k{n}: 0")).collect();
        assert_eq!(
            errors_for(&format!("main() {{ print({{{}}}) }}\n", names.join(", "))),
            ["65536 names in one record; at most 65535 are supported"]
        );
    }

    #[test]
    fn for_at_changes_the_elements_of_lists() {
        for (value, ty) in [("\"abc\"", "str"), ("{a: 1}", "{…}")] {
            let source = format!(
                "Point = {{ x: i64 }}\nmain() {{\n    s = {value}\n    for @s {{ it = 1 }}\n}}\n"
            );
            let found = errors_for(&source);
            let wanted = format!("the parts of a `{ty}` cannot be changed in place");
            assert!(found.contains(&wanted), "{found:?}");
        }
        assert_eq!(
            errors_for("main() {\n    s = [1]\n    for @s { it = 2 }\n    print(s)\n}\n"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn deprecated_io_shims_re_export_new_modules() {
        for (path, usage) in [
            ("std.epoll", "epoll_readable(EPOLL_IN)"),
            ("std.sys.epoll", "epoll_readable(EPOLL_IN)"),
            ("std.io_uring", "IORING_POLL_IN"),
            ("std.sys.io_uring", "IORING_POLL_IN"),
            ("std.poll", "poll_can_read(POLL_READ)"),
            ("std.net.poll", "poll_can_read(POLL_READ)"),
            ("std.poll.{POLL_READ}", "POLL_READ"),
        ] {
            let src = format!("use {path}\n\ntest \"t\" {{\n    assert_eq({usage}, {usage})\n}}\n");
            assert_eq!(errors_for(&src), Vec::<String>::new(), "legacy path {path}");
        }
    }

    #[test]
    fn manifest_catalog_maps_use_lines() {
        let catalog = stdlib_module_catalog();
        assert!(
            catalog.len() >= 60,
            "expected full manifest, got {}",
            catalog.len()
        );
        assert!(catalog.iter().any(|m| m.use_line == "use std.net.http"));
        assert!(catalog.iter().any(|m| m.use_line == "use std.sys.io_uring"));
        assert!(catalog.iter().any(|m| m.use_line == "use std.io.poll"));
        assert_eq!(stdlib_use_line_for_manifest("net.http"), "use std.net.http");
        assert_eq!(stdlib_use_line_for_manifest("game.ecs"), "use std.game.ecs");
        let filtered = stdlib_use_completions(Some("io."));
        assert!(filtered.iter().any(|m| m.use_line == "use std.io.poll"));
        assert!(!filtered.iter().any(|m| m.use_line == "use std.net.http"));
        let httpish = stdlib_use_completions(Some("http"));
        assert!(httpish.iter().any(|m| m.manifest_path == "net.http"));
        let short = stdlib_use_completions(Some("h"));
        assert!(short.iter().any(|m| m.manifest_path == "net.http"));
        let net_segs = stdlib_import_next_segments("net");
        assert!(net_segs.iter().any(|s| s == "http"), "{net_segs:?}");
        assert!(!net_segs.iter().any(|s| s == "App"), "{net_segs:?}");
    }

    #[test]
    fn find_std_root_near_repo_entry() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let repo = manifest_dir.join("../..");
        let example = repo.join("examples/02_task_api/src/main.sr");
        if example.is_file() {
            let root = find_std_root_for_entry(&example);
            let expect = repo.join("stdlib");
            assert_eq!(
                root.as_deref().and_then(|p| p.canonicalize().ok()),
                expect.canonicalize().ok(),
                "stdlib should resolve from open file path"
            );
        }
    }

    #[test]
    fn super_home_lib_stdlib_is_discovered() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let repo_stdlib = manifest_dir.join("../../stdlib");
        if !repo_stdlib.join("mod.sr").is_file() {
            return;
        }
        let tmp = std::env::temp_dir().join(format!("super-home-test-{}", std::process::id()));
        let lib_std = tmp.join("lib/stdlib");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&lib_std).expect("mkdir SUPER_HOME/lib/stdlib");
        // Minimal marker tree so is_stdlib_root accepts it.
        std::fs::write(lib_std.join("mod.sr"), "// test\n").unwrap();
        let prev_home = std::env::var_os("SUPER_HOME");
        let prev_std = std::env::var_os("SUPER_STD");
        let prev_stdlib = std::env::var_os("SUPER_STDLIB");
        unsafe {
            std::env::set_var("SUPER_HOME", &tmp);
            std::env::remove_var("SUPER_STD");
            std::env::remove_var("SUPER_STDLIB");
        }
        // Bypass project-local cwd discovery by checking the installed helper directly.
        let found = find_installed_std_root();
        assert_eq!(
            found.as_deref().and_then(|p| p.canonicalize().ok()),
            lib_std.canonicalize().ok(),
            "SUPER_HOME/lib/stdlib must win for installed discovery"
        );
        match prev_home {
            Some(v) => unsafe { std::env::set_var("SUPER_HOME", v) },
            None => unsafe { std::env::remove_var("SUPER_HOME") },
        }
        match prev_std {
            Some(v) => unsafe { std::env::set_var("SUPER_STD", v) },
            None => unsafe { std::env::remove_var("SUPER_STD") },
        }
        match prev_stdlib {
            Some(v) => unsafe { std::env::set_var("SUPER_STDLIB", v) },
            None => unsafe { std::env::remove_var("SUPER_STDLIB") },
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn io_socket_imports_bind_symbols() {
        let src = "use std.io.socket\n\ntest \"t\" { assert_eq(socket_text_len(\"abc\"), 3) }\n";
        assert_eq!(
            errors_for(src),
            Vec::<String>::new(),
            "io.socket imports must expose socket helpers"
        );
    }

    /// What is wrong with `src`, apart from imports that it does not use.
    fn unresolved(src: &str) -> Vec<String> {
        let mut errors = errors_for(src);
        errors.retain(|error| !error.starts_with("unused import"));
        errors
    }

    #[test]
    fn braced_sibling_modules_expand_like_separate_uses() {
        // `use std.data.{column, frame, plan}` ≡ three module imports.
        let braced = "use std.data.{column, frame, plan}\n\ntest \"t\" {\n    f = Frame.new()\n    assert_eq(f.height(), 0)\n    print(\"{dt_repeat(1, 2)} {pl_no_ex()}\")\n}\n";
        let separate = "use std.data.column\nuse std.data.frame\nuse std.data.plan\n\ntest \"t\" {\n    f = Frame.new()\n    assert_eq(f.height(), 0)\n    print(\"{dt_repeat(1, 2)} {pl_no_ex()}\")\n}\n";
        assert_eq!(
            errors_for(braced),
            Vec::<String>::new(),
            "braced sibling modules must resolve"
        );
        assert_eq!(
            unresolved(separate),
            Vec::<String>::new(),
            "separate uses (control)"
        );
        let a = analyze_project_text(&std::env::temp_dir().join("brace_mods.sr"), braced);
        let use_item = a
            .module
            .items
            .iter()
            .find_map(|it| match it {
                Item::Use(u) => Some(u),
                _ => None,
            })
            .expect("use item");
        assert!(
            use_item.selectors.as_ref().is_some_and(|s| s.len() == 3),
            "AST keeps braced selectors"
        );
        assert!(
            !use_item.bindings.is_empty(),
            "bindings merged from sibling modules"
        );
    }

    #[test]
    fn braced_export_selectors_still_work() {
        // Export select (not sibling modules): `std.poll.{POLL_READ}` names an export.
        let src =
            "use std.poll.{POLL_READ}\n\ntest \"t\" {\n    assert_eq(POLL_READ, POLL_READ)\n}\n";
        assert_eq!(errors_for(src), Vec::<String>::new());
    }

    #[test]
    fn braced_sibling_rejects_unknown_module_name() {
        let src = "use std.data.{column, no_such_mod, frame}\n\ntest \"t\" { assert_eq(1, 1) }\n";
        let errs = errors_for(src);
        assert!(
            errs.iter()
                .any(|m| { m.contains("no_such_mod") && m.contains("braced multi-import") }),
            "expected braced multi-import resolve error, got {errs:?}"
        );
    }

    #[test]
    fn braces_may_name_macros() {
        let app = |names: &str| {
            errors_for(&format!(
                "use std.net.http.{{{names}}}\n\nmain() {{\n    app = App.new()\n    print(len(app.routes))\n}}\n\n\
                 build() : App {{\n    #routes {{\n        get \"/a\" {{ ok(\"a\") }}\n    }}\n}}\n"
            ))
        };
        let quiet = |found: Vec<String>| found.into_iter().find(|m| !m.contains("routes`"));
        assert_eq!(quiet(app("App, ok, #routes")), None);
        assert!(app("App, ok, routes").contains(&"`routes` is a macro".to_owned()));
        assert!(app("App, ok").contains(&"macro `#routes` is not imported".to_owned()));
    }

    #[test]
    fn braces_name_only_what_is_exported() {
        for (name, wanted) in [
            ("no_such", "module `http` has no `no_such`"),
            ("#no_such", "module `http` has no `no_such`"),
        ] {
            let text =
                format!("use std.net.http.{{ok, {name}}}\nmain() {{ print(ok(1).status) }}\n");
            assert_eq!(errors_for(&text), [wanted]);
        }
    }

    /// What is wrong with `main.sr` next to the other files.
    fn errors_among(name: &str, files: &[(&str, &str)]) -> Vec<String> {
        let dir = std::env::temp_dir().join(format!("super_{name}_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory for the test");
        for (file, text) in files {
            std::fs::write(dir.join(file), text).expect("a file for the test");
        }
        let project = analyze_project(&dir.join("main.sr"));
        std::fs::remove_dir_all(&dir).expect("the test's own directory");
        let found = project.diagnostics.iter();
        found.map(|d| d.message.clone()).collect()
    }

    const NONE: &[&str] = &[];

    #[test]
    fn a_file_sees_only_the_names_it_imports() {
        let m = ("m.sr", "+inner() => 1\n+outer() => inner()\n");
        let k = ("k.sr", "+inner() => 1\n");
        let on = ("m.sr", "use k\n+outer() => inner()\n");
        let main = |head: &str| format!("{head}\nmain() {{ print(outer() + inner()) }}\n");
        let missing: &[&str] = &["`inner` is not imported"];
        for (files, head, wanted) in [
            (&[m][..], "use m.{outer}", missing),
            (&[m][..], "use m.{outer, inner}", NONE),
            (&[m][..], "use m", NONE),
            // What an imported module imports is seen too, but not past the braces.
            (&[k, on][..], "use m", NONE),
            (&[k, on][..], "use m.{outer}", missing),
        ] {
            let text = main(head);
            let mut all = files.to_vec();
            all.push(("main.sr", &text));
            assert_eq!(errors_among("sees", &all), wanted, "{head}");
        }
        // `m` exports something, so it does not pass `k` on.
        let text = "use m.{inner}\nmain() { print(1) }\n";
        let found = errors_among("passes", &[k, on, ("main.sr", text)]);
        assert!(
            found.contains(&"module `m` has no `inner`".to_owned()),
            "{found:?}"
        );
    }

    #[test]
    fn numbers_and_channels_need_no_import_for_their_methods() {
        let m = (
            "m.sr",
            "+to_int(x: i64) => 0\n+close(x: i64) => 0\n+two() => to_int(1) + close(1)\n",
        );
        let main = "use m.{two}\nmain() {\n    ch = chan[i64](1)\n    ch.close()\n    print((2.5).to_int() + two())\n}\n";
        assert_eq!(errors_among("methods", &[m, ("main.sr", main)]), NONE);
    }

    #[test]
    fn a_file_sees_only_the_macros_it_imports() {
        let m = (
            "m.sr",
            "+#inner { () => { 1 } }\n+#outer { () => { #inner } }\n#own { () => { 1 } }\n+f() => 1\n+#LIMIT = 4\n",
        );
        for (names, body, wanted) in [
            ("#outer, #inner", "#outer + #inner", NONE),
            (
                "#outer",
                "#outer + #inner",
                &["macro `#inner` is not imported"],
            ),
            ("#LIMIT", "LIMIT", NONE),
            (
                "#own",
                "1",
                &["`#own` is private to `m`", "unused import 'm'"],
            ),
            ("#f", "f()", &["module `m` has no macro `#f`"]),
        ] {
            let text = format!("use m.{{{names}}}\nmain() {{ print({body}) }}\n");
            assert_eq!(
                errors_among("macros", &[m, ("main.sr", &text)]),
                wanted,
                "{names}"
            );
        }
    }

    #[test]
    fn a_macro_and_a_function_of_one_name_are_two_things() {
        let a = ("a.sr", "+x() => 1\n+#x { () => { 10 } }\n");
        let b = ("b.sr", "+x() => 2\n+#x { () => { 20 } }\n");
        let text = "use a.{#x}\nuse b.{x}\nmain() { print(#x + x()) }\n";
        assert_eq!(errors_among("apart", &[a, b, ("main.sr", text)]), NONE);
        let text = "use a\nuse b.{#x}\nmain() { print(#x) }\n";
        let found = errors_among("both", &[a, b, ("main.sr", text)]);
        assert!(
            found.contains(&"macro `#x` is exported by both `b` and `a`".to_owned()),
            "{found:?}"
        );
    }

    #[test]
    fn a_macro_in_braces_is_no_submodule() {
        let dir = std::env::temp_dir().join(format!("super_submodule_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("m")).expect("a directory for the test");
        std::fs::write(dir.join("m/x.sr"), "+y() => 1\n").expect("the submodule");
        std::fs::write(dir.join("m.sr"), "+#x { () => { 5 } }\n").expect("the module");
        let main = "use m.{#x, x}\nmain() { print(#x + y()) }\n";
        let project = analyze_project_text(&dir.join("main.sr"), main);
        std::fs::remove_dir_all(&dir).expect("the test's own directory");
        let found: Vec<_> = project.diagnostics.iter().map(|d| &d.message).collect();
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn a_law_file_uses_what_it_imports() {
        let m = ("m.sr", "+#one { () => { 1 } }\n");
        let laws = "use m.{#one}\ntest \"t\" { assert_eq(#one + #two, 3) }\n";
        let main = "#two { () => { 2 } }\nmain() { print(#two) }\n";
        let files = [m, ("main.law.sr", laws), ("main.sr", main)];
        assert_eq!(errors_among("laws", &files), NONE);
    }

    /// Every file sees what it asks for, and nothing changes what another one means.
    #[test]
    fn imports_are_for_the_file_that_has_them() {
        let f = |file, text| (file, text);
        let a = f("a.sr", "+f() => 1\n+g() => 2\n");
        let b = f("b.sr", "+f() => 3\n");
        let k = f("k.sr", "+#x { () => { 1 } }\n+two() => 2\n");
        let trait_ = f(
            "t.sr",
            "+Container = trait {\n    Item: type = i64\n    LIMIT: i64 = 100\n    first(self) : Item\n}\n",
        );
        let other = f(
            "o.sr",
            "+Item = { z: i64 = 1 }\n+LIMIT = 3\n+oo() => LIMIT + Item{}.z\n",
        );
        type Case<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a [&'a str]);
        let cases: &[Case] = &[
            // Functions named as something that the standard library asks values for.
            (
                "index",
                &[
                    f("m.sr", "+index(x: i64) => x + 1\n"),
                    f(
                        "main.sr",
                        "use m\nP: Eq = {\n    x: i64 = 1\n    eq(self, other: P) : bool => self.x == other.x\n}\nmain() { print(index(1) + (P{} == P{} ? 1 : 0)) }\n",
                    ),
                ],
                NONE,
            ),
            (
                "bool",
                &[f(
                    "main.sr",
                    "+bool(text: _) => text == \"true\"\nmain() {\n    xs = [3, 1]\n    print(bool(\"x\") or xs.contains(3))\n}\n",
                )],
                NONE,
            ),
            // `Item` is what the trait says, whoever else has one.
            (
                "trait",
                &[
                    trait_,
                    other,
                    f(
                        "main.sr",
                        "use t.{Container as C}\nuse o.{oo}\nNames: C = {\n    v: i64 = 4\n    first(self) : Item => self.v\n}\nmain() { print(oo() + Names{}.first()) }\n",
                    ),
                ],
                NONE,
            ),
            (
                "constant",
                &[
                    trait_,
                    other,
                    f(
                        "main.sr",
                        "use t.{Container}\nuse o.{oo}\nNames: Container = {\n    v: i64 = 4\n    first(self) : Item => LIMIT\n}\nmain() { print(oo() + Names{}.first()) }\n",
                    ),
                ],
                &["`LIMIT` is not imported"],
            ),
            // A macro does not become the function of its name.
            (
                "count",
                &[
                    f(
                        "c.sr",
                        "+count(n: i64) => n\n+#count { ($e:expr) => { 99 } }\n",
                    ),
                    f(
                        "main.sr",
                        "use c.{count}\nmain() { print(count(1) + #count(3)) }\n",
                    ),
                ],
                &["macro `#count` is not imported"],
            ),
            // What a macro is given, and what it writes, follows the same rules.
            (
                "input",
                &[
                    a,
                    f("main.sr", "use a.{f}\nmain() { print(#dbg(f() + g())) }\n"),
                ],
                &["`g` is not imported"],
            ),
            (
                "template",
                &[
                    k,
                    f("m.sr", "+#two { () => { two() } }\n"),
                    f(
                        "main.sr",
                        "use k.{#x}\nuse m.{#two}\nmain() { print(#x + #two) }\n",
                    ),
                ],
                &["`two` is not imported"],
            ),
            (
                "pun",
                &[
                    a,
                    b,
                    f("m.sr", "use a.{f as v}\n+#rec { () => { {v} } }\n"),
                    f(
                        "main.sr",
                        "use m.{#rec}\nuse b.{f}\nmain() {\n    r = #rec\n    print((r.v)() + f())\n}\n",
                    ),
                ],
                NONE,
            ),
            // The variable that a macro makes may be called as something elsewhere.
            (
                "variable",
                &[
                    a,
                    f(
                        "main.sr",
                        "use a.{f}\n#let { ($n:ident, $e:expr) => { $n = $e } }\nmain() {\n    #let(g, 5)\n    print(f() + g)\n}\n",
                    ),
                ],
                NONE,
            ),
            // What a law file imports is for the law file.
            (
                "law",
                &[
                    a,
                    b,
                    f("main.law.sr", "use b\ntest \"t\" { assert_eq(f(), 3) }\n"),
                    f("main.sr", "use a\nmain() { print(f()) }\n"),
                ],
                NONE,
            ),
            (
                "law_only",
                &[
                    k,
                    f(
                        "main.law.sr",
                        "use k.{two}\ntest \"t\" { assert_eq(two(), 2) }\n",
                    ),
                    f("main.sr", "main() { print(two()) }\n"),
                ],
                &["`two` is not imported"],
            ),
            // Other names for things.
            (
                "swap",
                &[
                    a,
                    f(
                        "main.sr",
                        "use a.{f as g, g as f}\nmain() { print(f() + g()) }\n",
                    ),
                ],
                NONE,
            ),
            (
                "same",
                &[
                    a,
                    b,
                    f(
                        "main.sr",
                        "use a.{f as h}\nuse b.{f as h}\nmain() { print(h()) }\n",
                    ),
                ],
                &["`h` is exported by both `b` and `a`"],
            ),
            (
                "theirs",
                &[
                    a,
                    f("m.sr", "+mm() => zed()\n"),
                    f(
                        "main.sr",
                        "use a.{f as zed}\nuse m\nmain() { print(zed() + mm()) }\n",
                    ),
                ],
                &["undefined name `zed`"],
            ),
            (
                "passed",
                &[
                    a,
                    f("hub.sr", "+use a.{f as h}\n+own() => h()\n"),
                    f(
                        "main.sr",
                        "use hub\nmain() { print(h() + hub.h() + own()) }\n",
                    ),
                ],
                NONE,
            ),
            // Lists have such a method, texts need the function.
            (
                "method",
                &[
                    f(
                        "s.sr",
                        "+contains(s: str, part: str) : bool => s == part\n+two() => 2\n",
                    ),
                    f(
                        "main.sr",
                        "use s.{two}\nmain() {\n    print([two()].contains(2))\n    #assert(\"a\".contains(\"b\"))\n}\n",
                    ),
                ],
                &["`contains` is not imported"],
            ),
            // Nothing else asked for `g`, so it was not even loaded.
            (
                "left_out",
                &[a, f("main.sr", "use a.{f}\nmain() { print(f() + g()) }\n")],
                &["`g` is not imported"],
            ),
            // `{f as h}` brings `h` and no `f`.
            (
                "renamed",
                &[
                    a,
                    f("main.sr", "use a.{f as h}\nmain() { print(h() + f()) }\n"),
                ],
                &["`f` is not imported"],
            ),
            // An import is of use in a pattern and while compiling too.
            (
                "used",
                &[
                    f("k.sr", "+Kind = {\n    On\n    Off\n}\n"),
                    f("n.sr", "+MOST = 3\n"),
                    f(
                        "main.sr",
                        "use k.{Kind}\nuse n.{MOST}\n#LIMIT = MOST\nsay(k: _) => when k {\n    \
                         Kind.On => 1\n    else => #LIMIT\n}\nmain() { print(say(2)) }\n",
                    ),
                ],
                NONE,
            ),
            // Code that is not compiled only has to parse.
            (
                "dropped",
                &[
                    a,
                    f("m.sr", "use a.{f}\n+go() => f()\n"),
                    f(
                        "main.sr",
                        "use m.{go}\n#FAST = false\nX = #if #FAST { f() } else { 1 }\n\
                         main() {\n    #if #FAST { print(f()) }\n    print(go() + X)\n}\n",
                    ),
                ],
                NONE,
            ),
        ];
        for (name, files, wanted) in cases {
            assert_eq!(errors_among(name, files), *wanted, "{name}");
        }
    }

    /// No `use` line works for a file in a folder above, and two files may have one name.
    #[test]
    fn a_message_never_gives_a_line_that_does_not_work() {
        let dir = std::env::temp_dir().join(format!("super_no_use_line_{}", std::process::id()));
        for folder in ["lib", "one", "two"] {
            std::fs::create_dir_all(dir.join(folder)).expect("a directory for the test");
        }
        for (file, text) in [
            ("help.sr", "+h() => other()\n+other() => 4\n"),
            ("lib/app.sr", "+go() => other()\n"),
            ("one/util.sr", "+same() => 1\n"),
            ("two/util.sr", "+same() => 2\n"),
        ] {
            std::fs::write(dir.join(file), text).expect("a file for the test");
        }
        let help = |text: &str| -> Vec<String> {
            let project = analyze_project_text(&dir.join("main.sr"), text);
            let all = project.diagnostics.iter();
            all.filter_map(|d| d.help.clone()).collect()
        };
        let above = help("use lib.app.{go}\nuse help.{h}\nmain() { print(go() + h()) }\n");
        let twice = help("use one.util\nuse two.util\nmain() { print(same()) }\n");
        std::fs::remove_dir_all(&dir).expect("the test's own directory");
        assert_eq!(above.len(), 1, "{above:?}");
        assert!(
            above[0].contains("outside of this file's folder"),
            "{above:?}"
        );
        assert_eq!(
            twice,
            ["import one of them under another name: `use one.util as …`"]
        );
    }

    #[test]
    fn a_macro_calls_what_its_own_file_imports() {
        let files = [
            ("j.sr", "+#x { () => { \"j\" } }\n"),
            ("k.sr", "+#x { () => { \"k\" } }\n"),
            (
                "m.sr",
                "use k.{#x}\n+#show { () => { #x } }\n+#text { () => { \"{#x}\" } }\n#own { () => { 1 } }\n+#arg { ($e:expr) => { $e + #own } }\n",
            ),
            (
                "main.sr",
                "use j.{#x}\nuse m.{#show, #text, #arg}\n#A = #show\n#B = #x\n#own { () => { 20 } }\n#C = #arg(#own)\nmain() { print(#A + #B + #text + \"{#C}\") }\n",
            ),
        ];
        let dir = std::env::temp_dir().join(format!("super_own_macros_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory for the test");
        for (file, text) in files {
            std::fs::write(dir.join(file), text).expect("a file for the test");
        }
        let project = analyze_project(&dir.join("main.sr"));
        std::fs::remove_dir_all(&dir).expect("the test's own directory");
        assert!(
            !project.diagnostics.has_errors(),
            "{:?}",
            project.diagnostics
        );
        let value = |name: &str| {
            let mut items = project.module.items.iter();
            items.find_map(|item| match item {
                Item::Binding(b) if project.interner.resolve(b.name) == name => {
                    Some(match &b.value {
                        Expr::String(text, _) => project.interner.resolve(*text).to_owned(),
                        Expr::Int(n, _) => n.to_string(),
                        other => format!("{other:?}"),
                    })
                }
                _ => None,
            })
        };
        assert_eq!(value("A").as_deref(), Some("k"));
        assert_eq!(value("B").as_deref(), Some("j"));
        assert_eq!(value("C").as_deref(), Some("21"));
    }

    #[test]
    fn the_message_has_the_line_that_works() {
        let dir = std::env::temp_dir().join(format!("super_use_line_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("lib/deep")).expect("a directory for the test");
        let m = "+inner() => 1\n+outer() => 2\n+#mac { () => { 3 } }\n";
        std::fs::write(dir.join("lib/deep/m.sr"), m).expect("the module");
        let help = |text: &str| -> Vec<String> {
            let project = analyze_project_text(&dir.join("main.sr"), text);
            let all = project.diagnostics.iter();
            all.filter_map(|d| d.help.clone()).collect()
        };
        let main = "use lib.deep.m.{outer}\nmain() { print(outer() + inner() + #mac) }\n";
        assert_eq!(
            help(main),
            [
                "write `use lib.deep.m.{inner}`",
                "write `use lib.deep.m.{#mac}`"
            ]
        );
        let main =
            "use lib.deep.m.{outer, inner, #mac}\nmain() { print(outer() + inner() + #mac) }\n";
        assert_eq!(help(main), NONE);
        std::fs::remove_dir_all(&dir).expect("the directory goes away");
    }

    #[test]
    fn an_import_for_its_macros_is_used() {
        let dir = std::env::temp_dir().join(format!("super_macro_import_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory for the test");
        let lib = "+one() => 1\nthree() => 3\n+#dbl { ($x:expr) => { $x * 2 } }\n";
        std::fs::write(dir.join("lib.sr"), lib).expect("the module");
        let messages = |text: &str| -> Vec<String> {
            let analyzed = analyze_project_text(&dir.join("main.sr"), text);
            let all = analyzed.diagnostics.iter();
            all.map(|d| d.message.clone()).collect()
        };
        for import in ["use lib.{#dbl}", "use lib"] {
            assert_eq!(
                messages(&format!("{import}\nmain() {{ print(#dbl(3)) }}\n")),
                Vec::<String>::new()
            );
        }
        assert_eq!(
            messages("use lib\nmain() { print(3) }\n"),
            ["unused import 'lib'"]
        );
        assert_eq!(
            messages("use lib.{one, three}\nmain() { print(one()) }\n"),
            ["`three` is private to `lib`"]
        );
        std::fs::remove_dir_all(&dir).expect("the directory goes away");
    }

    #[test]
    fn braced_math_siblings_bind_exports() {
        let src =
            "use std.math.{core, linalg}\n\ntest \"t\" {\n    assert_eq(m_abs(-1.0), 1.0)\n}\n";
        assert_eq!(errors_for(src), Vec::<String>::new());
    }

    #[test]
    fn braced_core_siblings_bind_str_helpers() {
        let src = concat!(
            "use std.core.{str, collections}\n\n",
            "test \"t\" {\n",
            "    assert_eq(byte_len(\"ab\"), 2)\n",
            "}\n",
        );
        assert_eq!(errors_for(src), Vec::<String>::new());
    }

    #[test]
    fn braced_single_module_selector_expands() {
        // One loadable selector still takes the multi-module path.
        let src = "use std.data.{frame}\n\ntest \"t\" {\n    f = Frame.new()\n    assert_eq(f.height(), 0)\n    print(\"{dt_repeat(1, 2)}\")\n}\n";
        assert_eq!(errors_for(src), Vec::<String>::new());
    }

    #[test]
    fn braced_alias_skips_sibling_module_expand() {
        // `as` on a braced use disables sibling-module expansion (export-select / alias path).
        let src =
            "use std.poll.{POLL_READ} as PR\n\ntest \"t\" {\n    assert_eq(PR, POLL_READ)\n}\n";
        // Accept either alias-bound PR or an intentional parse/sema error — never a
        // "cannot read stdlib://poll/POLL_READ.sr" sibling-module miss.
        let errs = errors_for(src);
        assert!(
            errs.iter().all(|m| !m.contains("stdlib://poll/POLL_READ")),
            "alias+brace must not treat export as sibling module file: {errs:?}"
        );
    }

    #[test]
    fn new_io_paths_resolve() {
        for (path, usage) in [
            ("std.sys.io_uring", "IORING_POLL_IN"),
            ("std.io.uring", "IORING_POLL_IN"),
            ("std.sys.epoll", "epoll_readable(EPOLL_IN)"),
            ("std.io.epoll", "epoll_readable(EPOLL_IN)"),
            ("std.io.poll", "poll_can_read(POLL_READ)"),
            ("std.io.buf", "BUF_WAIT_ROUNDS"),
            ("std.io.fs", "IO_CHUNK"),
            ("std.io.socket", "socket_text_len(\"a\")"),
            ("std.net.quic", "QUIC_V1"),
            ("std.sec.x509", "DER_SEQUENCE"),
            ("std.game.netcode", "NET_ACK_WINDOW"),
        ] {
            let src = format!("use {path}\n\ntest \"t\" {{\n    assert_eq({usage}, {usage})\n}}\n");
            assert_eq!(errors_for(&src), Vec::<String>::new(), "new path {path}");
        }
    }
}
