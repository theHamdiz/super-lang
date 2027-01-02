# Super Multi-Language Benchmark Report

Generated: 2026-12-31T13:42:36+0200
Host: hq · 32 CPUs
Julia: julia version 1.13.4

## Timing protocol `2.1.0`

- Warm-ups: **2** (timed but excluded from aggregation)
- Timed runs: **30** interleaved round-robin across languages
- Estimator: **median** (primary wall); mean retained in `stats.*`
- Spread: stdev, min/max, and 1.96σ CI on the mean
- Overlapping CIs ⇒ ranking **within noise** (no hard order)

## Method

**What is new in protocol 2.1.0?** Nim takes part, and all 220 programs were written again. Each does the same work as the others of its algorithm, and each is as fast as we could make it in its language: with its own compiler options, vector instructions, instructions for hashes, and data laid out for the cache. Before, only the programs in Super had been worked on like that. 04 writes and parses real JSON, with a new checksum. Kernels that only a benchmark needs were moved from Super's standard library into the programs, where their lines count. Each program is timed 30 times instead of 10, because many end after a few milliseconds. Times and scores of 2.0.0 cannot be compared with these.

**Was the machine idle?** Not for the published run: other jobs kept many of its 32 threads busy. The suite had priority over them, and the languages take turns run by run, so the load hits all of them alike. Only 02 uses more than one thread and suffers more. The spread of each time is in results.json.

**May a program use its standard library?** Yes. This matters most for SHA-256, CRC-32 and JSON. Super, Python and Julia hash with their library or one that comes with them. C, Rust, Zig, Nim, JavaScript, Kotlin and Lua have a hand-written SHA-256 where that is faster, in C, Rust and Nim with the instructions of the processor or eight and more messages side by side. In 15 the physics engine is a module of Super's standard library, so its lines do not count for Super; the other languages carry their own.

**Which programs use threads?** Only 02, in every language; Lua and Python start processes instead. In 05 the parts of the text are counted one after the other everywhere, because starting threads takes longer than the work.

**Do the names say what the programs do?** Not all of them. 06 has no radix sort, and 07 is CRC-32 without LZ4. 13 does not use Polars. 14 parses requests in memory, without sockets. 16 is a small function in the manner of Argon2 and a toy lattice multiplication, neither fit for security. 17 compares with every vector and has no HNSW index. 19 and 20 run in one process, without a network or a storage format for lakehouses.

## Composite Language Score (0–100)

Weights: Speed 40% · Memory 25% · Reliability 15% · Cycle 10% · LoC 10%.

| Language | Score | Speed | Memory | Reliability | Cycle | LoC | Geo wall | Geo RSS | Geo cycle | Pass | Code LoC |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `zig` | **84.34** | 100.0 | 100.0 | 100.0 | 0.16 | 43.19 | 0.0030s | 602 | 5.1071s | 100% | 3598 |
| `c` | **72.45** | 93.44 | 58.43 | 100.0 | 2.28 | 52.29 | 0.0032s | 1030 | 0.3577s | 100% | 2972 |
| `nim` | **67.97** | 88.94 | 49.38 | 100.0 | 0.55 | 49.76 | 0.0034s | 1219 | 1.4737s | 100% | 3123 |
| `rust` | **67.44** | 92.2 | 45.85 | 100.0 | 0.24 | 40.84 | 0.0033s | 1313 | 3.4607s | 100% | 3805 |
| `super_aot` | **65.23** | 75.04 | 56.78 | 100.0 | 0.24 | 59.93 | 0.0040s | 1060 | 3.3902s | 100% | 2593 |
| `super_jit` | **48.23** | 37.76 | 8.57 | 100.0 | 100.0 | 59.93 | 0.0080s | 7029 | 0.0082s | 100% | 2593 |
| `lua` | **40.69** | 24.44 | 14.49 | 100.0 | 61.94 | 61.01 | 0.0123s | 4154 | 0.0132s | 100% | 2547 |
| `bun` | **30.45** | 12.56 | 2.24 | 100.0 | 30.13 | 68.55 | 0.0239s | 26909 | 0.0271s | 100% | 2267 |
| `python` | **28.03** | 2.69 | 5.11 | 100.0 | 6.67 | 100.0 | 0.1116s | 11789 | 0.1223s | 100% | 1554 |
| `julia` | **23.74** | 9.12 | 0.24 | 100.0 | 1.2 | 49.13 | 0.0329s | 253753 | 0.6784s | 100% | 3163 |
| `kotlin` | **21.95** | 4.36 | 1.7 | 100.0 | 0.12 | 47.77 | 0.0688s | 35377 | 6.6316s | 100% | 3253 |

**Overall winner: `zig`** (84.34)

### Category winners
- **speed**: `zig`
- **memory**: `zig`
- **reliability**: `all`
- **cycle**: `super_jit`
- **loc**: `python`
