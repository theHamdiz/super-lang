# Super benchmarks

Twenty algorithms in eleven languages, with the same work in each (**protocol 2.1.0**, LAW-BENCH-001). The results are in [`../docs/REPORT.md`](../docs/REPORT.md); [`REPRODUCE.md`](REPRODUCE.md) has the rules and the build settings.

| Artifact | Path |
|---|---|
| Harness and 220 programs | `01_nbody` … `20_end_to_end_lakehouse_service` |
| Runner / scoring | `runner.sr` with `harness/`, `report_page.sr` with `report/` |
| Published raw numbers | `data/results.json` (+ `data/SHA256SUMS`) |
| Rules, settings, how to measure | [`REPRODUCE.md`](REPRODUCE.md) |
| Public site | [`../docs/`](../docs/) |

The harness is a Super program. From the root of the repository:

```bash
super run benchmarks/runner.sr -- --only 01_nbody   # measure one algorithm
super run benchmarks/runner.sr -- --rescore         # new scores from results.json
super test benchmarks/harness                       # its tests
```

Regenerate **HTML only** (no re-measure):

```bash
./scripts/publish_site.sh
```
