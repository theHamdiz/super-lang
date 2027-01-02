#!/usr/bin/env python3
"""05_parallel_mapreduce — 64 KiB corpus, word + 3-gram frequencies: one table per part, merged."""

CORPUS = 65536
BUCKETS = 65536
PARTS = 32
WORDS = (b"alpha", b"bravo", b"charlie", b"delta", b"echo", b"foxtrot", b"golf", b"hotel", b"india", b"juliet")
LOW = 0xFFFFFFFF
# What is not a letter becomes a space, so that `split` finds the words.
LETTERS = bytes(b if 97 <= b <= 122 else 32 for b in range(256))


def bump(tab: list[int], key: int, add: int) -> None:
    """Add to the count of a key. An entry has the key above its lowest 32 bits, the count in them; 0 is free."""
    at = key % BUCKETS
    while tab[at] and tab[at] >> 32 != key:
        at = (at + 1) % BUCKETS
    tab[at] = (tab[at] or key << 32) + add


def scan(text: bytes) -> list[int]:
    tab = [0] * BUCKETS
    for word in text.translate(LETTERS).split():
        h = start = 2166136261
        for byte in word:
            h = (h ^ byte) * 16777619 & LOW
        bump(tab, h, 1)
        if len(word) >= 3:
            for byte in word[:3]:
                start = (start ^ byte) * 16777619 & LOW
            bump(tab, start ^ 0xC0FFEE, 1)
    return tab


def summarize(tab: list[int]) -> int:
    total = best = best_key = 0
    for entry in filter(None, tab):
        key, count = entry >> 32, entry & LOW
        total += count
        if count > best or (count == best and key < best_key):
            best, best_key = count, key
    return total ^ (best * 1315423911) ^ best_key


def main():
    text = bytearray()
    rng = 370945
    while len(text) + 16 < CORPUS:
        rng = (rng * 1103515245 + 12345) & 0x7FFFFFFF
        text += WORDS[rng % 10] + b" "
    text = bytes(text.ljust(CORPUS, b"x"))

    # Only one thread at a time runs Python code, so the parts are counted one after the other.
    merged = [0] * BUCKETS
    part = CORPUS // PARTS
    for begin in range(0, CORPUS, part):
        for entry in filter(None, scan(text[begin : begin + part])):
            bump(merged, entry >> 32, entry & LOW)
    summarize(merged)

    # The parts may cut words, so the checksum comes from one more pass over the whole text.
    print(f"CHECKSUM={summarize(scan(text))}")


main()
