# Super standard library

The library is written in Super (`stdlib/**/*.sr`). Every module has its `test` blocks in the same
file, and nearly all have laws beside them in `<module>.law.sr`. Clients for hosted services (OpenAI,
Claude, Supabase, Neon, …) are **Pods** under [`../pods/`](../pods/), not part of this tree.

```sh
super test stdlib/                     # the whole library
super test stdlib/game/ecs.sr          # one module
super verify stdlib/data/expr.sr       # the laws of one module
super doc stdlib/core/str.sr           # its documentation
```

There are 160 modules. `stdlib/mod.sr` lists them with one line each, and `scripts/count_stdlib.py`
counts the files.

## Layout (v0.1.0)

| Layer | Modules | Notes |
| --- | --- | --- |
| core | `str`, `traits`, `bytes`, `collections`, `reduce`, `regex`, `uuid`, `unicode`, `decimal`, `bitset`, `int`, `wide`, `macros`, `list`, `own`, `tasks`, `cache`, `trie`, `fuzzy`, `graph`, `sketch` | text, bytes, containers, Unicode, exact decimals, fixed-width and 128-bit integers. `regex` searches in linear time and has named and numbered groups that `captures` and `captures_all` read, replacement by a function (`replace_with`) or a template (`replace_template`). `tasks` runs groups of tasks: all, a race, a time limit, a few at a time, with a `Stop`. `sketch` estimates over streams that are too long to keep. `list` and `own` hold the methods of arrays and maps and the language traits; the compiler adds them, nobody imports them |
| fmt | `json`, `csv`, `toml`, `bin`, `compress`, `mime`, `yaml`, `msgpack`, `xml`, `xlsx`, `protobuf`, `cbor`, `snappy`, `markdown`, `diff`, `semver` | text/binary formats; Markdown to safe HTML; patches and three-way merges; versions and what they must satisfy; `xlsx` reads and writes Excel workbooks (with DEFLATE) |
| sys | `path`, `cli`, `env`, `fs`, `proc`, `time`, `signal`, `epoll`, `io_uring`, `sync`, `ffi`, `mmap`, `platform` | the operating system; **raw** epoll and io_uring live here |
| datetime | `core`, `cron`, `local` | civil dates / IANA TZ / ISO 8601; schedules (distinct from `sys.time`); `local` reads the zone of this system and the zone files |
| io | `poll`, `buf`, `fs`, `stdio`, `console`, `socket`, `archive`, `walk`, `watch` | high-level I/O; `io.poll` is the unified readiness API; `walk` knows path patterns and `.gitignore`, `watch` tells what changed below a directory |
| net | `http`, `ws`, `url`, `ip`, `tcp`, `udp`, `dns`, `sse`, `retry`, `tls`, `smtp`, `grpc`, `quic`, `oauth2`, `radix`, `ratelimit`, `jsonrpc` | servers and clients. TLS comes from the host's library (rustls); `quic` only encodes and decodes packets |
| db | `sql`, `postgres`, `mysql`, `sqlite`, `redis`, `migrate`, `clickhouse` | real clients: SQLite files and pooled servers; `sql` writes SQL text. They work under `super run`, `super test` and in native binaries, which link the runtime library for them |
| sec | `crypto`, `encoding`, `jwt`, `sha2`, `hash`, `pq`, `vault`, `x509`, `otp`, `argon2`, `csprng`, `secret`, `merkle` | crypto + certs + OTP + CSPRNG + secrets (see secret vs vault table); hash trees with proofs |
| math | `core`, `linalg`, `rand`, `noise`, `complex`, `quat`, `stats`, `geom`, `fft`, `algebra`, `special`, `ad`, `optimize`, `integrate`, `interp`, `poly`, `bigint`, `rational`, `color` | whole numbers of any size, exact fractions, colors; numerics: matrices and factorizations, special functions, autodiff, optimizers, quadrature/ODEs, interpolation, polynomials |
| data | `column`, `expr`, `frame`, `plan`, `io` | typed data frames, filter/group_by/join, lazy query plans with an optimizer, CSV and xlsx I/O |
| game | `ecs`, `physics2d`, `ai`, `app`, `assets`, `tilemap`, `fx`, `netcode`, `audio` | building blocks for games; `audio` and `fx` describe sounds and sprites and open no device |
| cli | `cmd` (`std.cli` / `std.clap`) | app-facing CLI parser; argv tokenizer is `std.sys.cli` |
| ai | `client`, `tensor`, `embed`, `mcp_client`, `tokenizer` | generative client + local tensors + MCP + BPE |
| tui | `ui` | terminal UI |
| gui | `ui`, `widgets`, `window`, `alias` | windows and widgets |
| html | `core`, `parse`, `template` | node builders; HTML→text/Markdown; Html/Text string templates (T001–T004) |
| diag | `test`, `log`, `metrics`, `bench`, `sim`, `model`, `trace` | assertions, logs, metrics, micro-benchmarks; disks, clocks and randomness that a test controls; checking every state of a design; distributed traces |

### Which of two modules

- **Polling:** `std.sys.epoll` / `std.sys.io_uring` (legacy aliases `std.io.epoll` / `std.io.uring` still resolve). Apps prefer `std.io.poll`.
- **Filesystem:** `std.sys.fs` = raw descriptors; `std.io.fs` = buffered readers/writers.
- **Other programs:** `proc_run` waits for the end; `ProcCommand.start` gives a `ProcChild` to write to, read from, wait for and stop.
- **CLI:** apps import `std.cli.cmd` only; `std.sys.cli` is the argv tokenizer.
- **Game UDP netcode:** `std.game.netcode`.
- **Windowing:** `std.gui.window`.

### `std.sec.secret` vs `std.sec.vault`

| Module | Role |
| --- | --- |
| `std.sec.secret` | In-memory `Secret` (redacted Display/Debug/log, CT compare, `clear`/`drop` zeroize). Optional local AEAD `FileKeyring`: `open` reads the file or fails, every change replaces it as a whole. |
| `std.sec.vault` | A vault inside of the program: named secrets with versions, tokens, policies, transit. Prefer `put_secret`/`get_secret` so values stay as `Secret`. |
| `std.sec.vault_client` | The same from a HashiCorp Vault or OpenBao server. |

`scripts/assert_secret_vault_names.py` fails CI if both modules export the same public `+Name`.

### First-party vendor Pods (`pods/`)

| Pod | What it is |
| --- | --- |
| `openai`, `claude`, `gemini`, `openrouter`, `deepseek`, `elevenlabs`, `seedance` | clients for the vendor's API |
| `supabase`, `neon`, `cockroachdb`, `mariadb` | what each adds to `std.db.postgres` / `std.db.mysql`, and the vendor's HTTP API |
| `meilisearch` | client for the search server |

Each has `Pod.toml` (`kind = "lib"`), `src/lib.sr`, and inline `test` blocks.

## Conventions

- Prefer a method on the type that owns the operation. A public function whose plain name would
  collide with another module gets the module's name in front (`fs_read_str`, `env_get_or`): programs
  import several modules at once, and a name that two of them export has to be written `module.name`.
- A function that changes its argument takes `@x`; everything else returns a new value.
- What can fail returns `T!`, what can be absent `T?`. Only searches for a position
  return `-1` when there is nothing to find.
- Tests never touch the network and leave no files behind.
- The first comment of a file (`//!`) says what the module is for and shows its use. Every public
  item has a `///` comment.

[`../CONTRIBUTING.md`](../CONTRIBUTING.md) has the rules for names.
