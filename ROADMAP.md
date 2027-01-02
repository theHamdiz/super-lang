# Super roadmap

No release dates — only priority lanes. Owners marked **open** until a maintainer is named.

## NOW (0.1.x maintenance)

| Gap | Status | Owner |
|---|---|---|
| HTTP server memory over long runs | Values of a request are released during the request or at its end, in the VM and in native binaries; 30-minute runs stay flat locally; CI runs five minutes | **open** |
| Event-driven HTTP server, HTTPS and workers in native binaries for other systems | Building for another system needs `libsuper_rt.a` built for it; each release bundle brings the one of its own system | **open** |
| The whole test suite on FreeBSD | CI runs the server kernel, the JIT and a native program there | **open** |
| Law/proof checker completeness | Integers, booleans, structs, sums, fixed-length arrays and texts, and longer ones up to a length are proved, floats bit by bit; results of host calls, and lists and texts beyond the bound, are only tested | **open** |
| Community benchmark submissions | Harness documented; `results/community/` intake via issue template | **open** |

## NEXT (needs design + CI before claims)

| Gap | Status | Owner |
|---|---|---|
| Proved laws of the standard library | All 160 modules have laws, and all call the real code. 810 of the 1,470 hold for all inputs or up to a length, and 594 more were run on every input of a small range. 66 are only tested on samples, because they are about long texts, large loops or host calls | **open** |
| Native speed | In the benchmark, C needs 80 % of the time of Super on average, Zig 75 %. Behind most are parsing HTTP requests (14), the physics engine (15), SHA-256 of many texts at once (10) and derivatives (11): range checks that stay in loops, and loops that the C compiler does not turn into vector instructions | **open** |
| Fields of values without a known type | Reading a field that such a value does not have gives `none` in the VM and in native programs, as a missing entry of a map does; a misspelled name goes unnoticed there. Where the type is known it is E0103. The compiler written in Super stops with an error, which all three should do | **open** |
| Super written in Super | `examples/43_super_in_super` takes the whole language, checks it and compiles itself. Most of its programs run about as fast as those of the Rust compiler, but values of sum types and structs with texts or lists still carry tags, which costs up to a third more time. It runs on Linux, macOS, Windows and FreeBSD, with all host functions; `io_uring` is only on Linux. It has `check`, `build`, `run`, `test`, `fmt`, `lint`, `doc`, `uses`, `bindgen`, `install`, `mcp`, the language server `lsp` and the commands for Pods, their archives and their dependencies. Tasks take turns on one thread. The prover, `watch`, the VM and the JIT are still Rust, and the runtime of its programs is C | **open** |
| Release artifact attestations (Sigstore) | `SHA256SUMS` attested on tag publish; per-archive attestations **PARTIAL** | **open** |
| Law mutation gate in required CI | Sampled in the supply-chain workflow; full run is local (`docs/law-mutation-report.md`) | **open** |
| Second maintainer / bus factor | Single primary maintainer today | **open** |

## LATER (explicit non-goals for 0.1.0)

| Topic | Notes |
|---|---|
| JIT for text, structs and maps | It covers numbers, `bool` and dense arrays (SPECIFICATION §6.3) |
| Independent security audit | No third-party review completed |
| Production deployments at scale | Nothing proven in production |
| Byte-reproducible macOS / Windows / FreeBSD archives | Explicitly not claimed (`docs/REPRODUCE_BUILDS.md`) |

## How to pick work

See [CONTRIBUTING.md](CONTRIBUTING.md) (Good first issues) and [docs/SAFETY_CLAIMS.md](docs/SAFETY_CLAIMS.md) before claiming safety or platform support.
