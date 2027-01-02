# Safety claims (0.1.0)

Independent review: **none**. Use the **Security claim review** GitHub issue template to challenge or extend this list.

## Claimed (with evidence in-tree)

| Claim | Where tested / documented | Not verified |
|---|---|---|
| Values are released when their last holder is done, on the VM and natively; no leak, no use after release in the tested programs | `crates/super-cli/tests/memory_use.rs` (memory limits; AddressSanitizer and LeakSanitizer over `tests/backends`), `docs/MEMORY_MODEL.md` | A proof; programs outside the corpus |
| The place of a `state` (`@total`) cannot be returned or stored (E0401) | `crates/super-frontend` tests | |
| Installer aborts on SHA256 mismatch | `install.sh` / `install.ps1` tests, `install-security` doc | Signing keys beyond GitHub attestations |
| Stage-1 benchmark checksums frozen | `benchmarks/REPRODUCE.md`, `scripts/check_numbers.sr` | Statistical significance across hardware |
| HTTP route arity checked before serve | `examples/00_hello_api`, sema tests | Every host embedding |
| AOT hello-server allocation probe (**0 malloc / 0 free** per GET, 4 per new connection; conn arena, not zero-alloc) | `scripts/alloc_probe.sh`, `crates/super-cli/tests/alloc_probe.rs` (Linux); CI `memory-gates` | Other handlers; the VM, which allocates per request |
| Flat-RSS AOT soak (±1% spread, near-0 slope) | `scripts/soak_http.sh`, `benchmarks-memory/`; CI job `memory-gates` / `http-soak-5m` | Claim “flat RSS” only after that CI job is green on the tip |
| Injected bugs caught by laws: ≥70% in the functions that laws reach | `scripts/mutate.py`, `docs/law-mutation-report.md`, `docs/law-mutants.json` | Functions no law reaches; modules without laws |
| gnu + musl release archives byte-identical across two trees | `scripts/repro_check.sh`, `docs/repro-*.txt`, `docs/REPRODUCE_BUILDS.md` | **macOS / FreeBSD / Windows are not reproducible** |
| **Windows C23 AOT sockets: Winsock2 (WSAPoll) in 0.1.0.** | `crates/super-runtime/src/aot_host/net_host_c.rs` (emitted C), `-lws2_32`/`-lwinpthread`, `examples/aot_tcp_echo/main.sr`, CI `windows-tier1` | Programs without the runtime library beyond the CI echo test |
| HTTPS server and client verify certificates; wrong name, unknown authority and expiry are refused | `crates/super-host/src/host_sys/tls.rs` tests, `stdlib/net/tls.sr` tests, `crates/super-cli/tests/http_server.rs` with `curl` and `openssl` | Native binaries built without the runtime library have no TLS; revocation is not checked |
| Idle, slow and never-reading HTTP clients do not delay others, and have deadlines and memory limits, under `super run` and in native binaries | `crates/super-host/tests/http_kernel.rs`, `crates/super-cli/tests/http_server.rs`, `docs/reports/http-benchmark.md` | Native binaries built without the runtime library take one connection at a time |
| Requests whose length is ambiguous (`Content-Length` with `Transfer-Encoding`, differing lengths, malformed chunks) are refused and the connection closed | `crates/super-host/tests/http_kernel.rs`, `crates/super-cli/tests/http_server.rs`, `stdlib/net/http.sr` tests | Behaviour behind every proxy |
| The JIT changes nothing but speed (output, errors, traces, exit status) | `crates/super-runtime/src/jit/tests.rs` with random programs, `crates/super-cli/tests/jit.rs`, `backends_agree.rs` | A proof |
| Memory for JIT code is never writable and executable at once | `crates/super-runtime/src/jit/exec.rs` | |

## Explicit non-claims

- A native binary built without the runtime library has no TLS; HTTPS calls there fail with an error (`docs/reports/C6-tls-verification.md`).
- Only laws reported as `proved` hold for all inputs. `tested` laws held on samples. A proof still trusts the bytecode compiler, the VM and the prover itself (`SPECIFICATION.md` §7.1), and says nothing about the C compiler.
- Memory axis leadership does **not** imply zero allocation on all server paths.
- The benchmark scores (Super 65.2, Zig 84.3) come from one machine and one day. They are no universal ranking.
- FreeBSD: CI runs the tests of the server kernel, the JIT and the compiler written in Super there, not the whole suite.
- Not everything another systems language offers is here: no user-written lifetimes, no `unsafe`, no inline assembly, no separate compilation of libraries to machine code.

## Known limitations

- All 160 stdlib modules have laws. More than half of the laws are proved, executed or bounded, most others were run on every input of a small range, and fewer than one in twenty is only tested on samples: `docs/LAWS_STATUS.md` counts them.
- macOS / FreeBSD / Windows release archives are **not reproducible** (`docs/REPRODUCE_BUILDS.md`).
- `std.net.quic` encodes and decodes packets; it is not a QUIC client or server.
- Release attestations: `SHA256SUMS` **and** each archive (workflow `release-bundle.yml`).

## Invite

If a public doc overstates safety or platform support, open **Security claim review** or a normal bug report with file paths and expected wording.
