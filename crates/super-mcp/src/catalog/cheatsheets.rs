//! Short overviews, from `knowledge/cheatsheets.md`.

use super::entries;
use std::sync::LazyLock;

pub struct Cheatsheet {
    pub id: &'static str,
    pub title: &'static str,
    pub body_md: &'static str,
}

pub static ALL: LazyLock<Vec<Cheatsheet>> = LazyLock::new(|| {
    let all = entries(include_str!(
        "../../../../examples/43_super_in_super/src/knowledge/cheatsheets.md"
    ));
    let sheet = |entry: super::Entry| Cheatsheet {
        id: entry.field("id"),
        title: entry.field("title"),
        body_md: entry.body,
    };
    all.map(sheet).collect()
});

pub fn find(id: &str) -> Option<&'static Cheatsheet> {
    ALL.iter()
        .find(|c| c.id == id || c.title.eq_ignore_ascii_case(id))
}
