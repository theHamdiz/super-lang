#!/usr/bin/env python3
"""Report stdlib law/proof coverage; enforce modules_with_laws floor."""
from __future__ import annotations

import json
import sys
from datetime import UTC, datetime
from pathlib import Path

import lawlib
from lawlib import ROOT, STDLIB

OUT_JSON = ROOT / "docs" / "law_coverage.json"
FLOOR_JSON = ROOT / "docs" / "law_coverage_floor.json"


def module_id(path: Path) -> str:
    rel = path.relative_to(STDLIB)
    return str(rel.with_suffix("")).replace("\\", "/")


def proof_status(laws: list[str], targets: set[str]) -> str:
    """How many laws have a `#proof`. A proof is optional; it adds lemmas."""
    if not targets:
        return "none"
    if targets - set(laws):
        return "orphan_proof"
    if targets == set(laws):
        return "complete"
    return f"partial ({len(targets)}/{len(laws)})"


def analyze(impl: Path) -> dict:
    law_files = [p for p in lawlib.law_files() if lawlib.implementation(p) == impl]
    proof_p = impl.with_name(impl.stem + lawlib.PROOF_SUFFIX)
    defs = [
        d
        for p in (*law_files, proof_p)
        if p.is_file()
        for d in lawlib.definitions(p.read_text(encoding="utf-8"))
    ]
    laws = [d.name for d in defs if d.kind == "law"]
    return {
        "module": module_id(impl),
        "path": str(impl.relative_to(ROOT)),
        "has_law": bool(law_files),
        "has_proof": proof_p.is_file(),
        "law_count": len(laws),
        "proof_status": proof_status(laws, {d.target for d in defs if d.kind == "proof"}),
    }


def load_floor() -> int:
    if not FLOOR_JSON.is_file():
        return 0
    data = json.loads(FLOOR_JSON.read_text(encoding="utf-8"))
    return int(data.get("modules_with_laws", 0))


def write_floor(n: int) -> None:
    FLOOR_JSON.parent.mkdir(parents=True, exist_ok=True)
    FLOOR_JSON.write_text(
        json.dumps({"modules_with_laws": n}, indent=2) + "\n",
        encoding="utf-8",
    )


def markdown_table(rows: list[dict], summary: dict) -> str:
    lines = [
        f"# Stdlib law coverage ({summary['generated_at']})",
        "",
        f"Implementation modules: **{summary['stdlib_modules']}** · "
        f"with laws: **{summary['modules_with_laws']}** · "
        f"with proofs: **{summary['modules_with_proofs']}** · "
        f"total `#law`: **{summary['laws_total']}**",
        "",
        "| module | law | proof | laws | proof status |",
        "| --- | :---: | :---: | ---: | --- |",
    ]
    for r in sorted(rows, key=lambda x: x["module"]):
        lines.append(
            f"| `{r['module']}` | {'yes' if r['has_law'] else 'no'} | "
            f"{'yes' if r['has_proof'] else 'no'} | {r['law_count']} | {r['proof_status']} |"
        )
    return "\n".join(lines) + "\n"


def main() -> int:
    impls = lawlib.impl_modules()
    rows = [analyze(p) for p in impls]
    modules_with_laws = sum(1 for r in rows if r["has_law"])
    modules_with_proofs = sum(1 for r in rows if r["has_proof"])
    laws_total = sum(r["law_count"] for r in rows)

    summary = {
        "version": "0.1.0",
        "generated_at": datetime.now(UTC).replace(microsecond=0).isoformat(),
        "stdlib_sr_files": len(list(STDLIB.rglob("*.sr"))),
        "stdlib_modules": len(impls),
        "modules_with_laws": modules_with_laws,
        "modules_with_proofs": modules_with_proofs,
        "laws_total": laws_total,
        "modules": rows,
    }

    OUT_JSON.parent.mkdir(parents=True, exist_ok=True)
    OUT_JSON.write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")

    floor = load_floor()
    ok = True
    if modules_with_laws < floor:
        print(
            f"FAIL: modules_with_laws {modules_with_laws} < floor {floor} "
            f"({FLOOR_JSON.relative_to(ROOT)})",
            file=sys.stderr,
        )
        ok = False
    elif modules_with_laws > floor or not FLOOR_JSON.is_file():
        write_floor(modules_with_laws)
        print(f"OK: law floor set to {modules_with_laws}")

    print(markdown_table(rows, summary), end="")

    if ok:
        print(f"Wrote {OUT_JSON.relative_to(ROOT)}", file=sys.stderr)
        return 0
    return 1


if __name__ == "__main__":
    sys.exit(main())