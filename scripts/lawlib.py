"""Shared reading of `.sr` sources for the law scripts: definitions and call graphs.

The rule every script builds on: a law guards the module next to it, so the
calls it makes, followed through helpers in the law file itself, must reach a
function that module defines.
"""
from __future__ import annotations

import re
from collections import deque
from dataclasses import dataclass, field
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
STDLIB = ROOT / "stdlib"

LAW_SUFFIX = ".law.sr"
PROOF_SUFFIX = ".proof.sr"

# `name(params) : Type {` / `+name[T](params) => expr`, at any indentation. The
# parameter list may span lines.
_DEF = re.compile(
    r"^(?P<indent>[ \t]*)[+-]?(?P<name>[A-Za-z_][A-Za-z0-9_]*)(?:\[[^\]\n]*\])?\((?P<params>[^()]*)\)"
    r"[ \t]*(?::[ \t]*[^\n{=]+?)?[ \t]*(?P<body>\{|=>)",
    re.M,
)
_ATTR = re.compile(r"^[ \t]*#(law|proof)\(", re.M)
_CALL = re.compile(r"(?<![A-Za-z0-9_])(?P<dot>\.[ ]?)?(?P<name>[A-Za-z_][A-Za-z0-9_]*)\(")
_HOST = re.compile(r"\bhost\.[A-Za-z_][A-Za-z0-9_]*")
_KEYWORDS = {"if", "for", "while", "when", "ensure", "return", "else", "in", "or", "and", "not"}
_STATEMENTS = {"assert_eq", "assert", "assert_err", "print", "println", "fail", "panic", "test"}


@dataclass
class Definition:
    name: str
    line: int
    body: str
    calls: set[str] = field(default_factory=set)
    kind: str = "fn"  # fn | law | proof
    target: str = ""  # law a proof is about


def _string_end(text: str, start: int, interpolated: bool, lines: bool = False) -> int | None:
    """Offset of the quote that closes a string, on its own line unless `lines`, or None."""
    depth = 0
    i = start
    while i < len(text) and (lines or text[i] != "\n"):
        if text[i] == "\\":
            i += 2
            continue
        if text[i] == '"' and depth <= 0:
            return i
        if interpolated:
            depth += {"{": 1, "}": -1}.get(text[i], 0)
        i += 1
    return None


def blank(text: str) -> str:
    """Replace comments and string contents by spaces, keeping every offset.

    Interpolated `{...}` inside a string is code and is kept.
    """
    out = list(text)
    i, n = 0, len(text)

    def wipe(a: int, b: int) -> None:
        for k in range(a, b):
            if out[k] != "\n":
                out[k] = " "

    while i < n:
        if text.startswith("//", i):
            end = text.find("\n", i)
            end = n if end < 0 else end
            wipe(i, end)
            i = end
        elif text.startswith("/*", i):
            end = text.find("*/", i)
            end = n if end < 0 else end + 2
            wipe(i, end)
            i = end
        elif m := re.compile(r'(?<![A-Za-z0-9_])r(#*)"').match(text, i):
            close = '"' + m.group(1)
            end = text.find(close, m.end())
            end = n if end < 0 else end + len(close)
            wipe(i, end)
            i = end
        elif text[i] == '"':
            end = _string_end(text, i + 1, True)
            code = end is not None  # otherwise a `{` in it is just a brace
            if not code:
                end = _string_end(text, i + 1, False) or _string_end(text, i + 1, True, True) or n
            j, depth = i + 1, 0
            while j < end:
                if text[j] == "\\":
                    wipe(j, min(j + 2, end))
                    j += 2
                    continue
                if code and text[j] in "{}":
                    depth += 1 if text[j] == "{" else -1
                    out[j] = " "
                elif depth <= 0:
                    wipe(j, j + 1)
                j += 1
            i = end + 1
        else:
            i += 1
    return "".join(out)


def _closing(text: str, start: int, pair: str = "{}") -> int:
    """Offset just past the bracket that closes the one before `start`."""
    depth = 1
    i = start
    while i < len(text) and depth:
        if text[i] == pair[0]:
            depth += 1
        elif text[i] == pair[1]:
            depth -= 1
        i += 1
    return i


def _expression_end(text: str, start: int) -> int:
    """End of a `=> expr` body: the first line break outside brackets that does
    not continue the expression."""
    depth = 0
    i = start
    while i < len(text):
        c = text[i]
        if c in "([{":
            depth += 1
        elif c in ")]}":
            if depth == 0:
                return i
            depth -= 1
        elif c == "\n" and depth == 0 and text[start:i].strip():
            rest = text[i:].lstrip()
            if not re.match(r"(\.|\+ |- |\* |/ |&&|\|\||==|or\b)", rest):
                return i
        i += 1
    return i


def calls_in(code: str) -> set[str]:
    names = set()
    code = _HOST.sub(" ", code)
    for m in _CALL.finditer(code):
        name = m.group("name")
        if name in _KEYWORDS or name in _STATEMENTS:
            continue
        # `Type.{…}` and `#macro(` are not calls; `Type.of(` is, by its method.
        if m.start() > 0 and code[m.start() - 1] == "#":
            continue
        names.add(name)
        # The type counts too: it may be all that a module gives (`use … as Desk`).
        if owner := re.search(r"\b([A-Z]\w*)\.$", code[: m.start("name")][-80:]):
            names.add(owner.group(1))
    return names


def definitions(text: str) -> list[Definition]:
    """Functions and methods defined in a file. `test` bodies are not included."""
    code = blank(text)
    out: list[Definition] = []
    tests = []
    for m in re.finditer(r"^test\b[^\n{]*\{", code, re.M):
        tests.append((m.start(), _closing(code, m.end())))
    at = 0
    while m := _DEF.search(code, at):
        at = m.end()
        if m.group("name") in _KEYWORDS | _STATEMENTS:
            continue
        if any(a <= m.start() < b for a, b in tests):
            continue
        end = (
            _closing(code, m.end())
            if m.group("body") == "{"
            else _expression_end(code, m.end())
        )
        body = code[m.end() : end]
        d = Definition(
            name=m.group("name"),
            line=code.count("\n", 0, m.start("name")) + 1,
            body=body,
            calls=calls_in(body),
        )
        # The attribute, if any, is on the lines right above.
        above = text[: m.start()].rstrip("\n").splitlines()
        while above and above[-1].lstrip().startswith(("#", "///")):
            head = above.pop().strip()
            if head.startswith("#law"):
                d.kind = "law"
            elif p := re.match(r"#proof\s*\(\s*([A-Za-z_][A-Za-z0-9_]*)", head):
                d.kind, d.target = "proof", p.group(1)
        out.append(d)
        # Bodies do not contain definitions, but a struct body does.
        at = max(at, end)
    return out


def implementation(law: Path) -> Path:
    """`x.law.sr` and `x.topic.law.sr` both guard `x.sr`."""
    stem = law.name[: -len(LAW_SUFFIX)]
    path = law.with_name(stem + ".sr")
    return path if path.is_file() else law.with_name(stem.split(".")[0] + ".sr")


def law_files() -> list[Path]:
    return sorted(STDLIB.rglob("*" + LAW_SUFFIX))


def impl_modules() -> list[Path]:
    return [
        p
        for p in sorted(STDLIB.rglob("*.sr"))
        if not p.name.endswith((LAW_SUFFIX, PROOF_SUFFIX)) and p.name != "mod.sr"
    ]


def implemented_names(impl: Path) -> set[str]:
    """Functions and methods the module really defines (not ones it calls).

    A module that defines nothing exists for the names that it gives to others: those count then.
    """
    if not impl.is_file():
        return set()
    text = impl.read_text(encoding="utf-8")
    names = {d.name for d in definitions(text)}
    return names or set(re.findall(r"\bas\s+(\w+)", blank(text)))


def witness(law: Definition, helpers: dict[str, Definition], impl: set[str]) -> list[str] | None:
    """Shortest call path from a law to a function of the module it guards."""
    queue = deque([[c] for c in sorted(law.calls)])
    seen: set[str] = set()
    while queue:
        path = queue.popleft()
        name = path[-1]
        if name in seen:
            continue
        seen.add(name)
        # A helper in the law file hides a module function of the same name.
        if name in helpers:
            queue.extend(path + [c] for c in sorted(helpers[name].calls))
        elif name in impl:
            return path
    return None


def reached(law_text: str, impl: set[str]) -> set[str]:
    """Every module function some law in the file calls, directly or through helpers."""
    defs = definitions(law_text)
    helpers = {d.name: d for d in defs if d.kind == "fn"}
    out: set[str] = set()
    stack = [c for d in defs if d.kind == "law" for c in d.calls]
    seen: set[str] = set()
    while stack:
        name = stack.pop()
        if name in seen:
            continue
        seen.add(name)
        if name in helpers:
            stack.extend(helpers[name].calls)
        elif name in impl:
            out.add(name)
    return out
