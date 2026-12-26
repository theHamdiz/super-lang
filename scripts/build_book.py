#!/usr/bin/env python3
"""Build BOOK.md from book/parts, then BOOK.mdx and the Typst body from BOOK.md.

Edit the parts, never BOOK.md. A line of its own

    <!-- source: examples/01_space_shooter/src/main.sr -->

becomes a listing with the present content of that file, so the book shows the programs that the
test suites run. `--check` changes nothing and fails when BOOK.md is not what the parts say.
"""

from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PARTS = ROOT / "book" / "parts"
SOURCE = re.compile(r"^<!-- source: (\S+) -->$", re.MULTILINE)
HERE = re.compile(r"^<!-- part: (\S+) -->$", re.MULTILINE)


def listing(match: re.Match[str]) -> str:
    text = (ROOT / match[1]).read_text(encoding="utf-8").strip("\n")
    return f"```super\n{text}\n```"


def part(name: str) -> str:
    text = (PARTS / name).read_text(encoding="utf-8").strip("\n")
    text = HERE.sub(lambda m: part(m[1]), text)
    return SOURCE.sub(listing, text).replace("](../../", "](")


def main() -> int:
    names = ["part1_2.md", "part3.md", "part4.md", "part5_6.md"]
    text = "\n\n".join(map(part, names)) + "\n"
    book = ROOT / "BOOK.md"
    if "--check" in sys.argv[1:]:
        if book.read_text(encoding="utf-8") != text:
            print("BOOK.md differs from book/parts: run scripts/build_book.py", file=sys.stderr)
            return 1
        return 0
    book.write_text(text, encoding="utf-8")
    print(f"wrote {book} ({len(text)} characters)")
    for script in ("md_to_mdx.py", "md_to_book_typst.py"):
        subprocess.run([sys.executable, ROOT / "scripts" / script], check=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
