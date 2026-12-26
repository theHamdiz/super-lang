//! Where the files of `embed "logo.svg"` are.

use crate::ast::{Expr, Module};
use crate::walk::{Rewrite, walk_expr, walk_item};
use std::path::{Path, PathBuf};
use super_core::Interner;

/// A module that is not the entry file names files beside itself or in its own package. Such a path
/// is written out here; every other one starts at the entry file.
pub(crate) fn settle(module: &mut Module, file: &Path, interner: &mut Interner) {
    struct Paths<'a>(&'a Path, &'a mut Interner);
    impl Rewrite for Paths<'_> {
        fn expr(&mut self, expr: &mut Expr) {
            if let Expr::Embed { path, .. } = expr {
                let found = resolve_embed_path(self.0, self.1.resolve(*path));
                if let Some(found) = found.to_str().filter(|_| found.is_absolute()) {
                    *path = self.1.intern(found);
                }
            }
            walk_expr(self, expr);
        }
    }
    let mut paths = Paths(file.parent().unwrap_or(Path::new("")), interner);
    for item in &mut module.items {
        walk_item(&mut paths, item);
    }
}

/// Walk upward from `start` until a directory contains `Pod.toml`.
fn package_root(start: &Path) -> Option<PathBuf> {
    let mut dir = if start.is_dir() {
        start.to_path_buf()
    } else {
        start.parent()?.to_path_buf()
    };
    loop {
        if dir.join("Pod.toml").is_file() {
            return Some(dir);
        }
        if !dir.pop() {
            return None;
        }
    }
}

/// Resolve an `embed` path.
///
/// Absolute paths stay absolute. Inside a package, `assets/logo.bin` is read
/// from the package root and a bare `logo.bin` is read from `assets/` when
/// that file exists. Otherwise the path is relative to the entry file.
pub fn resolve_embed_path(base_dir: &Path, rel: &str) -> PathBuf {
    let rel_path = Path::new(rel);
    if rel_path.is_absolute() {
        return rel_path.to_path_buf();
    }
    if let Some(root) = package_root(base_dir) {
        let from_root = root.join(rel_path);
        if from_root.is_file() {
            return from_root;
        }
        if !rel_path.starts_with("assets") {
            let from_assets = root.join("assets").join(rel_path);
            if from_assets.is_file() {
                return from_assets;
            }
        }
    }
    let beside = base_dir.join(rel_path);
    if beside.exists() {
        return beside;
    }
    PathBuf::from(rel)
}

#[cfg(test)]
mod embed_tests {
    use super::resolve_embed_path;
    use std::fs;

    #[test]
    fn embed_reads_package_assets() {
        let root = std::env::temp_dir().join(format!("super-embed-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("assets")).unwrap();
        fs::write(
            root.join("Pod.toml"),
            "[pod]\nname = \"t\"\nversion = \"0.0.0\"\n",
        )
        .unwrap();
        fs::write(root.join("assets/fixture.txt"), "ok").unwrap();
        assert_eq!(
            resolve_embed_path(&root.join("src"), "assets/fixture.txt"),
            root.join("assets/fixture.txt")
        );
        assert_eq!(
            resolve_embed_path(&root.join("src"), "fixture.txt"),
            root.join("assets/fixture.txt")
        );
        let _ = fs::remove_dir_all(&root);
    }
}
