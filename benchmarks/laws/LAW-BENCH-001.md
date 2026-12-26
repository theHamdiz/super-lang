# LAW-BENCH-001 — Benchmark purity (structural)

**Id:** `LAW-BENCH-001`  
**Verify name:** `law_bench_001_no_host`  
**Code on cheat:** `E0504`  
**Tier:** `structural`, reported as `checked` (verify engine, not a Super `#assert` body)

## Why this is not a `#law { #assert(true) }` file

Real Super laws constrain *programs*. Examples:

```super
Account = { balance: i64 }

transfer(@src: Account, @dst: Account, amount: i64) : bool {
    ensure amount >= 0 && src.balance >= amount else { return false }
    src.balance -= amount
    dst.balance += amount
    true
}

#law("transfer preserves total balance across all valid amounts")
transfer_conserves_total(src: Account, dst: Account, amount: i64) {
    ensure amount >= 0 && src.balance >= amount else { return }
    s = src
    d = dst
    ok = transfer(@s, @d, amount)
    #assert(ok && (s.balance + d.balance == src.balance + dst.balance))
}
```

```super
/// How many of `rows` rows a limit of `most` lets through.
limited(rows: i64, most: i64) : i64 => rows < most ? rows : most

#law("adjacent limits fuse into the smaller limit")
limit_fusion(n: i64, a: i64, b: i64) {
    ensure n >= 0 && a >= 0 && b >= 0 else { return }
    smaller = a
    if b < a { smaller = b }
    #assert(limited(limited(n, a), b) == limited(n, smaller))
}
```

`super verify` decides those by executing them. They **cannot** scan `benchmarks/**/*.sr`. A `#assert(true)` stub would be theater.

## Invariant

Every gated Super source under `benchmarks/` (all `*.sr` except
`benchmarks/tests/**` fixtures) must not:

- `use host` / braced `use { … host … }`
- call `host.` / host FFI

Benchmarks express algorithms in Super stdlib only. Stdlib may still use hosts
internally.

## Proof object (`prove_law_bench_001`)

Implemented in `crates/super-frontend/src/bench_purity.rs`, invoked from
`verify_module` whenever `VerifyOptions.bench_root` is set (`super verify`
auto-discovers `benchmarks/`):

1. **Source scan** — walk gated `.sr` files; first host import/call → **E0504**
   with counterexample bindings `{path, line, col, violation}`.
2. **Gate B evidence** — in `benchmarks/runner.sr` and `benchmarks/harness/*.sr`,
   comments left out: `check_algo_bans_host` exists and reports `LAW_BENCH_001`;
   `verify_super` calls it before its first `run_command` and can return on the
   result; `run_suite` calls `verify_super`, and `measure_suite` calls
   `run_suite`. Without these calls the proof fails even when sources are
   currently clean. The harness is Super code below `benchmarks/`, so the source
   scan covers it too.

## Complementary gates (not substitutes)

| Gate | Where | Role |
|---|---|---|
| E0504 per-file | `super check` / `super verify` on a path under `benchmarks/` | Fail fast on the edited file |
| Gate B | `verify_super` in `harness/measure.sr` | Reject host *before* AOT build / timing |
| Structural proof | `prove_law_bench_001` | Suite-wide law + harness-evidence check |

## Tests

- Rust: `law_bench_001_passes_clean_tree`, `law_bench_001_fails_on_injected_host_algo`,
  `law_bench_001_fails_when_runner_gate_missing`, `law_bench_001_passes_on_repo_benchmarks_if_present`,
  `gates_need_calls_and_not_names`, `the_harness_itself_keeps_the_law`
- Super: the `test` blocks of `harness/laws.sr` (the checks, and all programs of the suite) and
  `harness/measure.sr` (the gate)
