//! The programs in `examples/`, from `knowledge/examples.md`.

use super::{ExampleProject, entries, source_of};
use std::sync::LazyLock;

macro_rules! sources {
    ($($file:literal),* $(,)?) => {
        &[$((
            $file,
            include_str!(concat!("../../../../examples/", $file)),
        )),*]
    };
}

const SOURCES: &[(&str, &str)] = sources![
    "00_hello_api/src/main.sr",
    "01_space_shooter/src/main.sr",
    "02_task_api/src/main.sr",
    "03_log_analyzer/src/main.sr",
    "04_law_verify/src/main.sr",
    "04_roguelike_dungeon/src/main.sr",
    "05_tower_defense/src/main.sr",
    "06_physics_sandbox/src/main.sr",
    "07_realtime_chat_broker/src/main.sr",
    "08_kv_cache_engine/src/main.sr",
    "09_http_load_tester/src/main.sr",
    "10_mapreduce_kv/src/main.sr",
    "11_voxel_raycast/src/main.sr",
    "12_boids_flocking/src/main.sr",
    "13_multiplayer_tick/src/main.sr",
    "14_tcp_message_broker/src/main.sr",
    "15_http_radix_framework/src/main.sr",
    "16_resp_lru_cache/src/main.sr",
    "17_log_ingest_pipeline/src/main.sr",
    "18_rigidbody_sandbox/src/main.sr",
    "19_ws_multiroom_chat/src/main.sr",
    "20_game_server_ws_sync/src/main.sr",
    "21_cli_ledger/src/main.sr",
    "22_cli_ship/src/main.sr",
    "23_tui_ops/src/main.sr",
    "24_tui_inbox/src/main.sr",
    "25_gui_studio/src/main.sr",
    "26_gui_atlas/src/main.sr",
    "27_gui_todo/src/main.sr",
    "28_gui_breakout/src/main.sr",
    "29_gui_invaders/src/main.sr",
    "30_gui_snake/src/main.sr",
    "32_notes_api/src/main.sr",
    "43_super_in_super/src/parser.sr",
    "44_bare_metal/src/main.sr",
    "agent/src/main.sr",
    "algorithms/src/main.sr",
    "interop_c/src/physics.sr",
    "interop_cpp/src/combat.sr",
    "interop_rust/src/ai.sr",
    "doc_generics/main.sr",
];

pub static ALL: LazyLock<Vec<ExampleProject>> = LazyLock::new(|| {
    let all = entries(include_str!(
        "../../../../examples/43_super_in_super/src/knowledge/examples.md"
    ));
    let example = |entry: super::Entry| ExampleProject {
        id: entry.field("id"),
        title: entry.field("title"),
        path: entry.field("path"),
        kind: entry.field("kind"),
        summary: entry.field("summary"),
        highlights: entry.list("highlights"),
        source: source_of(SOURCES, entry.field("file")),
    };
    all.map(example).collect()
});

pub fn find(id: &str) -> Option<&'static ExampleProject> {
    let in_path = |path: &str| path == id || path.strip_prefix("examples/") == Some(id);
    ALL.iter()
        .find(|e| e.id == id || e.title.eq_ignore_ascii_case(id) || in_path(e.path))
}

pub fn search(query: &str) -> Vec<&'static ExampleProject> {
    ALL.iter()
        .filter(|e| {
            let blob = format!(
                "{} {} {} {} {} {} {}",
                e.id,
                e.title,
                e.path,
                e.kind,
                e.summary,
                e.highlights.join(" "),
                e.source
            );
            super::matches_query(&blob, query)
        })
        .collect()
}
