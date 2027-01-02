# Stage-1 absolute times (Protocol 2.1.0)

Median wall times in milliseconds, measured on 2026-12-31 on one machine with 32 hardware threads and other jobs on it. The start of the process is part of each time.

| Program | Fastest | Super (native) | C | Rust | Zig | Nim |
|---|---:|---:|---:|---:|---:|---:|
| 01_nbody | Zig 2.09 | 2.78 | 2.24 | 2.12 | 2.09 | 2.20 |
| 02_mandelbrot_parallel | Zig 4.77 | 6.34 | 4.93 | 6.44 | 4.77 | 5.36 |
| 03_astar_pathfinding | Zig 1.64 | 1.86 | 1.66 | 1.99 | 1.64 | 2.18 |
| 04_json_serde | C 3.62 | 4.83 | 3.62 | 3.91 | 4.26 | 5.10 |
| 05_parallel_mapreduce | Zig 1.66 | 2.18 | 2.49 | 2.34 | 1.66 | 2.31 |
| 06_mergesort_radix | Nim 2.80 | 3.32 | 2.87 | 3.22 | 2.98 | 2.80 |
| 07_crc32_lz4_compress | Zig 1.26 | 1.41 | 1.52 | 1.32 | 1.26 | 1.80 |
| 08_ecs_simulation | Rust 1.78 | 2.44 | 2.04 | 1.78 | 1.79 | 2.34 |
| 09_matmul_tiled | Zig 2.52 | 3.06 | 3.01 | 2.67 | 2.52 | 2.97 |
| 10_sha256_merkle_tree | Zig 1.28 | 2.31 | 1.44 | 1.42 | 1.28 | 1.76 |
| 11_symbolic_autodiff_ode | Zig 9.96 | 13.47 | 10.23 | 10.67 | 9.96 | 10.84 |
| 12_sparse_fem_fft | Nim 3.55 | 4.43 | 3.94 | 3.63 | 3.72 | 3.55 |
| 13_polars_data_pipeline | Zig 1.99 | 2.35 | 2.41 | 2.57 | 1.99 | 2.64 |
| 14_http_router_throughput | Rust 10.61 | 21.85 | 10.98 | 10.61 | 11.01 | 12.31 |
| 15_physics2d_broadphase_solver | C 36.66 | 65.91 | 36.66 | 40.89 | 39.19 | 36.72 |
| 16_crypto_pq_argon2_suite | Zig 1.45 | 2.51 | 1.96 | 1.89 | 1.45 | 1.70 |
| 17_ai_tensor_hnsw_search | C 1.70 | 2.29 | 1.70 | 2.30 | 1.73 | 1.97 |
| 18_stdlib_core_algorithms | Nim 2.14 | 3.31 | 2.63 | 2.50 | 2.39 | 2.14 |
| 19_distributed_raft_wal_kv | Rust 1.80 | 2.28 | 2.35 | 1.80 | 2.64 | 2.11 |
| 20_end_to_end_lakehouse_service | C 2.72 | 4.60 | 2.72 | 3.01 | 2.86 | 2.87 |

Native Super is the fastest in none of the 20 programs, and within noise of Zig, which wins the speed score, in 13; Super's median is the higher one in 19. The largest gaps are in 14 (parsing HTTP requests, 2.1 times the time of the fastest), 10 (SHA-256, 1.8 times the time of the fastest) and 15 (a physics engine, 1.8 times the time of the fastest).

`super run --jit`, the row `super_jit` in [`REPORT.md`](REPORT.md), runs the same C23 build from a cache. It says nothing about the JIT inside the VM (SPECIFICATION §6.3).

The scores, the memory and the lines of code of all eleven languages are in [`REPORT.md`](REPORT.md).
