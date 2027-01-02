//! What the language has, from `knowledge/features.md`.

use super::{Feature, entries};
use std::sync::LazyLock;

pub static ALL: LazyLock<Vec<Feature>> = LazyLock::new(|| {
    let all = entries(include_str!(
        "../../../../examples/43_super_in_super/src/knowledge/features.md"
    ));
    let feature = |entry: super::Entry| Feature {
        id: entry.field("id"),
        title: entry.field("title"),
        category: entry.field("category"),
        summary: entry.field("summary"),
        body_md: entry.body,
        tags: entry.list("tags"),
    };
    all.map(feature).collect()
});

pub fn find(id: &str) -> Option<&'static Feature> {
    ALL.iter()
        .find(|f| f.id == id || f.title.eq_ignore_ascii_case(id))
}

pub fn search(query: &str) -> Vec<&'static Feature> {
    ALL.iter()
        .filter(|f| {
            let blob = format!(
                "{} {} {} {} {} {}",
                f.id,
                f.title,
                f.category,
                f.summary,
                f.body_md,
                f.tags.join(" ")
            );
            super::matches_query(&blob, query)
        })
        .collect()
}
