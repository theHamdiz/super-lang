#!/usr/bin/env python3
"""Mutation testing of the stdlib laws: do they notice bugs in the code they guard?

Each mutant changes one operator inside a function that the module's laws call.
`super verify` then runs on a copy of the stdlib that contains the mutant:

  killed    a law was falsified or could no longer be established
  survived  every law still held
  invalid   the mutant does not compile, so it says nothing about the laws

The score is killed / (killed + survived). Invalid mutants are listed but never
counted: a compile error is not a law noticing a bug.

Usage:
  scripts/mutate.py [--seed 0xA1C0B26] [--sample N] [--modules core/reduce,core/str]
  scripts/mutate.py --full

Writes docs/law-mutation-report.md and docs/law-mutants.json, unless --modules
restricts the run.
"""
from __future__ import annotations

import argparse
import json
import os
import random
import re
import shutil
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from dataclasses import asdict, dataclass
from pathlib import Path

import lawlib
from lawlib import ROOT, STDLIB

SUPER = Path(os.environ.get("SUPER_BIN", ROOT / "target/release/super")).resolve()
DEFAULT_SEED = os.environ.get("SUPER_LAW_MUTATION_SEED", "0xA1C0B26")
REPORT = ROOT / "docs" / "law-mutation-report.md"
MUTANTS = ROOT / "docs" / "law-mutants.json"
GATE = 70.0
TIMEOUT_S = 120

# Binary operators only: `=>`, `>>`, a sign and `+export` are left alone.
MUTATORS = [
    ("flip_eq", re.compile(r" == "), " != "),
    ("flip_ne", re.compile(r" != "), " == "),
    ("flip_lt", re.compile(r" < "), " >= "),
    ("flip_ge", re.compile(r" >= "), " < "),
    ("flip_gt", re.compile(r" > "), " <= "),
    ("flip_le", re.compile(r" <= "), " > "),
    ("bound_lt", re.compile(r" < "), " <= "),
    ("bound_le", re.compile(r" <= "), " < "),
    ("flip_add", re.compile(r" \+ "), " - "),
    ("flip_sub", re.compile(r" - "), " + "),
    ("flip_and", re.compile(r" && "), " || "),
    ("flip_or", re.compile(r" \|\| "), " && "),
]


@dataclass
class Mutant:
    module: str
    kind: str
    function: str
    line: int
    original: str
    mutated: str
    outcome: str = ""
    detail: str = ""


def collect(impl: Path) -> list[tuple[int, Mutant]]:
    """Every mutant of the functions the laws call, with its offset in the file."""
    law = impl.with_name(impl.stem + lawlib.LAW_SUFFIX)
    targets = lawlib.reached(law.read_text(encoding="utf-8"), lawlib.implemented_names(impl))
    text = impl.read_text(encoding="utf-8")
    # Same offsets as `text`, but without comments and string contents.
    code = lawlib.blank(text)
    out = []
    for d in lawlib.definitions(text):
        if d.name not in targets:
            continue
        start = code.index(d.body, sum(len(l) + 1 for l in code.split("\n")[: d.line - 1]))
        for kind, pattern, replacement in MUTATORS:
            for m in pattern.finditer(code, start, start + len(d.body)):
                line = text.count("\n", 0, m.start()) + 1
                begin = text.rfind("\n", 0, m.start()) + 1
                end = text.find("\n", m.start())
                end = len(text) if end < 0 else end
                out.append(
                    (
                        m.start(),
                        Mutant(
                            module=str(impl.relative_to(ROOT)),
                            kind=kind,
                            function=d.name,
                            line=line,
                            original=text[begin:end],
                            mutated=text[begin : m.start()] + replacement + text[m.end() : end],
                        ),
                    )
                )
    return out


def judge(law: Path, mutant: Mutant) -> Mutant:
    """Verify the law file against a stdlib copy with one mutated line."""
    with tempfile.TemporaryDirectory(prefix="super-mutant-") as tmp:
        std = Path(tmp) / "stdlib"
        shutil.copytree(STDLIB, std)
        target = std / Path(mutant.module).relative_to("stdlib")
        lines = target.read_text(encoding="utf-8").split("\n")
        assert lines[mutant.line - 1] == mutant.original
        lines[mutant.line - 1] = mutant.mutated
        target.write_text("\n".join(lines), encoding="utf-8")
        try:
            run = subprocess.run(
                [str(SUPER), "verify", "--json", str(std / law.relative_to(STDLIB))],
                cwd=tmp,
                env={**os.environ, "SUPER_STD": str(std)},
                capture_output=True,
                text=True,
                timeout=TIMEOUT_S,
            )
        except subprocess.TimeoutExpired:
            mutant.outcome, mutant.detail = "killed", "verification did not finish"
            return mutant
    try:
        laws = json.loads(run.stdout)["laws"]
    except (json.JSONDecodeError, KeyError):
        mutant.outcome = "invalid"
        mutant.detail = next((l for l in run.stderr.splitlines() if "error" in l), "no report")
        return mutant
    failed = [l["name"] for l in laws if not l["passed"]]
    mutant.outcome = "killed" if failed else "survived"
    mutant.detail = ", ".join(failed)
    return mutant


def report(seed: str, by_module: dict[str, list[Mutant]], score: float) -> str:
    every = [m for ms in by_module.values() for m in ms]
    count = {k: sum(m.outcome == k for m in every) for k in ("killed", "survived", "invalid")}
    judged = count["killed"] + count["survived"]
    lines = [
        "# Law mutation report (0.1.0)",
        "",
        "Generated by `scripts/mutate.py`. A mutant is killed when a law fails on it. Mutants",
        "that do not compile are invalid and not counted.",
        "",
        f"Seed: `{seed}` (`SUPER_LAW_MUTATION_SEED`)",
        "",
        "| Outcome | Count |",
        "| --- | ---: |",
        *(f"| {k} | {n} |" for k, n in count.items()),
        "",
        f"**Mutation score: {score:.1f}%** ({count['killed']}/{judged}), "
        + (f"at or above the {GATE:.0f}% gate." if score >= GATE else f"BELOW the {GATE:.0f}% gate."),
        "",
        "## Modules",
        "",
        "| Module | Killed | Survived | Invalid |",
        "| --- | ---: | ---: | ---: |",
    ]
    for module, ms in by_module.items():
        n = [sum(m.outcome == k for m in ms) for k in count]
        lines.append(f"| `{module}` | {n[0]} | {n[1]} | {n[2]} |" + ("" if ms else " no mutation site |"))
    lines += ["", "## Survivors", ""]
    lines += [
        f"- `{m.module}:{m.line}` in `{m.function}`: {m.kind}, `{m.mutated.strip()}`"
        for m in every
        if m.outcome == "survived"
    ] or ["None."]
    return "\n".join(lines) + "\n"


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--seed", default=DEFAULT_SEED)
    ap.add_argument("--sample", type=int, default=2, help="mutants per module")
    ap.add_argument("--full", action="store_true", help="8 mutants per module")
    ap.add_argument("--modules", default="", help="comma paths under stdlib/, e.g. core/reduce")
    ap.add_argument("--jobs", type=int, default=max(1, (os.cpu_count() or 2) // 2))
    args = ap.parse_args()
    if not SUPER.is_file():
        print(f"missing {SUPER}; build super-cli --release first", file=sys.stderr)
        return 2

    wanted = {m for m in args.modules.split(",") if m}
    per_module = 8 if args.full else args.sample
    by_module: dict[str, list[Mutant]] = {}
    work = []
    # Verifying one law file of a module verifies them all.
    laws = {lawlib.implementation(law): law for law in lawlib.law_files()}
    for impl, law in laws.items():
        name = impl.relative_to(STDLIB).with_suffix("").as_posix()
        if wanted and name not in wanted:
            continue
        # Seeded per module, so adding a law file does not reshuffle the others.
        rng = random.Random(f"{int(args.seed, 0)}:{name}")
        found = [m for _, m in sorted(collect(impl), key=lambda x: (x[0], x[1].kind))]
        chosen = rng.sample(found, min(per_module, len(found)))
        by_module[str(impl.relative_to(ROOT))] = chosen
        work += [(law, m) for m in chosen]

    with ThreadPoolExecutor(args.jobs) as pool:
        for m in pool.map(lambda w: judge(*w), work):
            print(f"{m.outcome:<9} {m.module}:{m.line} {m.kind} ({m.function}) {m.detail[:90]}")

    killed = sum(m.outcome == "killed" for _, m in work)
    judged = sum(m.outcome != "invalid" for _, m in work)
    score = 100.0 * killed / judged if judged else 0.0
    print(f"mutation score {score:.1f}% ({killed}/{judged})")
    if not wanted:
        REPORT.write_text(report(args.seed, by_module, score), encoding="utf-8")
        mutants = [asdict(m) for _, m in work]
        MUTANTS.write_text(
            json.dumps({"seed": args.seed, "mutants": mutants}, indent=2) + "\n", encoding="utf-8"
        )
    return 0 if score >= GATE else 1


if __name__ == "__main__":
    raise SystemExit(main())
