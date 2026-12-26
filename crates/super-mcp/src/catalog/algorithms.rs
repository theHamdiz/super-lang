//! Algorithms in idiomatic Super. Each is a file with its own tests, which
//! `super-cli/tests/cli.rs` runs.

use super::Algorithm;

pub const ALL: &[Algorithm] = &[
    Algorithm {
        id: "binary-search",
        title: "Binary search",
        category: "search",
        summary: "Position of a value in a sorted array, or none.",
        code: include_str!("algorithms/binary_search.sr"),
        tags: &["search", "array", "log-n"],
    },
    Algorithm {
        id: "quicksort",
        title: "In-place quicksort",
        category: "sort",
        summary: "Sorts an array in place through an `@` parameter.",
        code: include_str!("algorithms/quicksort.sr"),
        tags: &["sort", "quicksort", "mutation"],
    },
    Algorithm {
        id: "bfs",
        title: "Breadth-first search",
        category: "graph",
        summary: "Number of steps from a node to every other, on an adjacency list.",
        code: include_str!("algorithms/bfs.sr"),
        tags: &["graph", "bfs", "queue"],
    },
    Algorithm {
        id: "dijkstra",
        title: "Dijkstra shortest paths",
        category: "graph",
        summary: "Cheapest cost from a node to every other, O(n²) for dense graphs.",
        code: include_str!("algorithms/dijkstra.sr"),
        tags: &["graph", "shortest-path", "dijkstra"],
    },
    Algorithm {
        id: "astar",
        title: "A* pathfinding",
        category: "game",
        summary: "Path around walls on a grid with `std.game.ai`.",
        code: include_str!("algorithms/a_star.sr"),
        tags: &["astar", "pathfinding", "game", "ai"],
    },
    Algorithm {
        id: "union-find",
        title: "Disjoint-set union-find",
        category: "structure",
        summary: "Union by size with path halving, for connectivity.",
        code: include_str!("algorithms/union_find.sr"),
        tags: &["dsu", "union-find", "graph"],
    },
    Algorithm {
        id: "kmp",
        title: "KMP string search",
        category: "string",
        summary: "First position of a word, in linear time (Knuth, Morris and Pratt).",
        code: include_str!("algorithms/kmp.sr"),
        tags: &["string", "kmp", "search"],
    },
    Algorithm {
        id: "fft-convolve",
        title: "Polynomial product by FFT",
        category: "math",
        summary: "Multiplies two polynomials with `std.math.fft`.",
        code: include_str!("algorithms/convolution.sr"),
        tags: &["fft", "math", "signal", "convolution"],
    },
    Algorithm {
        id: "lru-cache",
        title: "LRU cache",
        category: "structure",
        summary: "Keeps the entries that were used last, up to a fixed number.",
        code: include_str!("algorithms/lru_cache.sr"),
        tags: &["cache", "lru", "map"],
    },
    Algorithm {
        id: "spatial-hash",
        title: "Spatial hash collision grid",
        category: "game",
        summary: "Finds touching circles by comparing neighbouring cells only.",
        code: include_str!("algorithms/spatial_grid.sr"),
        tags: &["collision", "spatial", "game", "physics"],
    },
    Algorithm {
        id: "json-pipeline",
        title: "Log report from JSON lines",
        category: "data",
        summary: "Decodes one record per line and works out counts and percentiles.",
        code: include_str!("algorithms/log_pipeline.sr"),
        tags: &["pipeline", "logs", "json", "analytics"],
    },
    Algorithm {
        id: "token-bucket",
        title: "Token-bucket rate limiter",
        category: "net",
        summary: "Allows a steady rate of requests and short bursts.",
        code: include_str!("algorithms/token_bucket.sr"),
        tags: &["rate-limit", "http", "net"],
    },
];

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
