#!/usr/bin/env python3
"""04_json_serde — 10k orders written as one JSON text and parsed again."""

import json

N = 10000
WORDS = (
    "plain text", 'say "hi"', "C:\\temp\\", "line\nbreak",
    "tab\there", "caf\u00e9 au lait", "a/b & <c>", "\u0001mark",
)


def random_numbers(rng: int):
    while True:
        rng = (rng * 1103515245 + 12345) & 0x7FFFFFFF
        yield rng


def make_orders():
    rand = random_numbers(4861952)
    # Five numbers in a row belong to one order.
    for _, oid, total, qty, a, b in zip(range(N), rand, rand, rand, rand, rand):
        note = f"{WORDS[a >> 8 & 7]}, {WORDS[b >> 8 & 7]}"
        yield {"id": oid % 1000000, "note": note, "qty": qty % 8 + 1, "total": total % 100000}


def main():
    text = json.dumps({"orders": list(make_orders())}, ensure_ascii=False, separators=(",", ":"))
    cs = len(text.encode())
    for o in json.loads(text)["orders"]:
        note = o["note"].encode()
        cs += 2 * (o["id"] + o["total"] + o["qty"] * 17) + len(note) + note[-1]
    print(f"CHECKSUM={cs}")


main()
