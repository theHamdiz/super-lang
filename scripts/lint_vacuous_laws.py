#!/usr/bin/env python3
"""Reject laws that cannot fail for the right reason, and proofs of nothing.

Errors:
  * a law whose calls never reach a function of the module it guards. It states
    something about itself, not about the implementation;
  * an assertion that is true by its form (`x == x`, `a || !a`, `1 == 1`);
  * a proof whose law does not exist;
  * a law file without a module next to it, or without laws.

A law file that says agents must not edit it belongs to the owner: what is found there is
printed as a note and does not fail the check.

`super verify` decides whether a law holds. This decides whether it says anything
about the code it is filed under.
"""
from __future__ import annotations

import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import lawlib  # noqa: E402

_ASSERT = re.compile(r"#assert\s*\(|\bassert_eq\s*\(")
LOCKED = "AI agents must not edit this file"
_ATOM = re.compile(r"[\w.\[\]]+")


def _squash(s: str) -> str:
    return re.sub(r"\s+", "", s)


def _split(expr: str, sep: str) -> list[str]:
    """Split on `sep` outside brackets."""
    parts, depth, last, i = [], 0, 0, 0
    while i < len(expr):
        c = expr[i]
        if c in "([{":
            depth += 1
        elif c in ")]}":
            depth -= 1
        elif depth == 0 and expr.startswith(sep, i):
            if sep not in ("<", ">") or expr[i : i + 2] not in ("<=", ">=", "<<", ">>"):
                parts.append(expr[last:i])
                i += len(sep)
                last = i
                continue
        i += 1
    parts.append(expr[last:])
    return parts


_OPPOSITE = {"==": "!=", "!=": "==", "<": ">=", ">=": "<", ">": "<=", "<=": ">"}


def _comparison(expr: str) -> tuple[str, str, str] | None:
    for op in ("==", "!=", ">=", "<=", "<", ">"):
        parts = _split(expr, op)
        if len(parts) == 2:
            return _squash(parts[0]), op, _squash(parts[1])
    return None


def tautology(cond: str) -> bool:
    """True for conditions that hold whatever the names in them mean."""
    text = cond.strip()
    if _squash(text) in ("true", "!false"):
        return True
    alternatives = _split(text, "||")
    if len(alternatives) > 1:
        seen = set()
        for alt in alternatives:
            plain = _squash(alt)
            while plain.startswith("(") and plain.endswith(")"):
                plain = plain[1:-1]
            negated = plain[1:] if plain.startswith("!") else "!" + plain
            if negated in seen or tautology(plain):
                return True
            seen.add(plain)
            if c := _comparison(plain):
                if "".join((c[0], _OPPOSITE[c[1]], c[2])) in seen:
                    return True
        return False
    c = _comparison(text)
    if c is None:
        return False
    left, op, right = c
    if left == right and op in ("==", ">=", "<="):
        # Comparing a call with itself can state determinism; a bare name cannot.
        return bool(_ATOM.fullmatch(left))
    if left.isdigit() and right.isdigit():
        a, b = int(left), int(right)
        return {"==": a == b, "!=": a != b, "<": a < b, "<=": a <= b, ">": a > b, ">=": a >= b}[op]
    return False


def assertions(text: str, code: str) -> list[tuple[int, str]]:
    """Line and condition of every assertion, from the original text."""
    out = []
    for m in _ASSERT.finditer(code):
        end = lawlib._closing(code, m.end(), "()")
        inner = text[m.end() : end - 1]
        if m.group().startswith("assert_eq"):
            args = _split(inner, ",")
            inner = " == ".join(args[:2])
        out.append((code.count("\n", 0, m.start()) + 1, inner))
    return out


def scan(law: Path) -> list[str]:
    rel = law.relative_to(lawlib.ROOT)
    impl = lawlib.implementation(law)
    if not impl.is_file():
        return [f"{rel}: no module {impl.name} next to it"]
    text = law.read_text(encoding="utf-8")
    names = lawlib.implemented_names(impl)
    defs = lawlib.definitions(text)
    helpers = {d.name: d for d in defs if d.kind == "fn"}
    laws = [d for d in defs if d.kind == "law"]
    hits = [] if laws else [f"{rel}: contains no laws"]
    for d in laws:
        if lawlib.witness(d, helpers, names) is None:
            hits.append(
                f"{rel}:{d.line}: law `{d.name}` never calls a function of {impl.name}; "
                f"it reaches only: {', '.join(sorted(d.calls)) or 'nothing'}"
            )
    for line, cond in assertions(text, lawlib.blank(text)):
        if tautology(cond):
            hits.append(f"{rel}:{line}: assertion is true by its form: {cond.strip()}")
    proof = law.with_name(law.name[: -len(lawlib.LAW_SUFFIX)] + lawlib.PROOF_SUFFIX)
    if proof.is_file():
        for other in lawlib.law_files():
            if other != law and lawlib.implementation(other) == impl:
                laws += lawlib.definitions(other.read_text(encoding="utf-8"))
        ptext = proof.read_text(encoding="utf-8")
        prel = proof.relative_to(lawlib.ROOT)
        known = {d.name for d in laws}
        for d in lawlib.definitions(ptext):
            if d.kind == "proof" and d.target not in known:
                hits.append(f"{prel}:{d.line}: proof of unknown law `{d.target}`")
        for line, cond in assertions(ptext, lawlib.blank(ptext)):
            if tautology(cond):
                hits.append(f"{prel}:{line}: lemma is true by its form: {cond.strip()}")
    return hits


def main() -> int:
    files = [Path(a).resolve() for a in sys.argv[1:]] or lawlib.law_files()
    hits = []
    for f in files:
        found = scan(f)
        if LOCKED in f.read_text(encoding="utf-8"):
            for h in found:
                print(f"note: {h}")
        else:
            hits += found
    if hits:
        print("FAIL: laws that say nothing about their module:", file=sys.stderr)
        for h in hits:
            print(f"  {h}", file=sys.stderr)
        return 1
    print(f"OK: {len(files)} law files checked")
    return 0


if __name__ == "__main__":
    sys.exit(main())
