//! Algorithms in idiomatic Super, from `knowledge/algorithms.md`. Each is a file with its own
//! tests, which `super-cli/tests/cli.rs` runs.

use super::{Algorithm, entries, source_of};
use std::sync::LazyLock;

macro_rules! sources {
    ($($file:literal),* $(,)?) => {
        &[$((
            $file,
            include_str!(concat!("../../../../examples/43_super_in_super/src/knowledge/algorithms/", $file)),
        )),*]
    };
}

const SOURCES: &[(&str, &str)] = sources![
    "binary_search.sr",
    "quicksort.sr",
    "bfs.sr",
    "dijkstra.sr",
    "a_star.sr",
    "union_find.sr",
    "kmp.sr",
    "convolution.sr",
    "lru_cache.sr",
    "spatial_grid.sr",
    "log_pipeline.sr",
    "token_bucket.sr",
];

pub static ALL: LazyLock<Vec<Algorithm>> = LazyLock::new(|| {
    let all = entries(include_str!(
        "../../../../examples/43_super_in_super/src/knowledge/algorithms.md"
    ));
    let algorithm = |entry: super::Entry| Algorithm {
        id: entry.field("id"),
        title: entry.field("title"),
        category: entry.field("category"),
        summary: entry.field("summary"),
        code: source_of(SOURCES, entry.field("file")),
        tags: entry.list("tags"),
    };
    all.map(algorithm).collect()
});

pub fn find(id: &str) -> Option<&'static Algorithm> {
    ALL.iter()
        .find(|a| a.id == id || a.title.eq_ignore_ascii_case(id))
}

pub fn search(query: &str) -> Vec<&'static Algorithm> {
    ALL.iter()
        .filter(|a| {
            let blob = format!(
                "{} {} {} {} {} {}",
                a.id,
                a.title,
                a.category,
                a.summary,
                a.code,
                a.tags.join(" ")
            );
            super::matches_query(&blob, query)
        })
        .collect()
}
