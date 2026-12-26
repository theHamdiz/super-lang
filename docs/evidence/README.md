# Differential evidence pack (A11)

One-command reproduce (from repo root):

```bash
super run benchmarks/runner.sr
```

Contents:

| Path | Role |
|------|------|
| `../../benchmarks/` | 20 programs, each in Super and eight other languages, and the harness |
| `../../benchmarks/laws/LAW-BENCH-001.md` | No host FFI in gated Super benches |
| `../results.json` | Raw suite results |
| `../REPORT.md` | Composite report |
| `checksum-equivalence.md` | VM vs JIT vs C23 policy notes |

Machine / compiler details are recorded in the suite report header and `docs/stage1_speed_walls.md`.

README performance claims must link here — not float unbound.
