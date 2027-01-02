#!/usr/bin/env python3
"""06_mergesort_radix — sort 50000 numbers, verify + checksum."""

from itertools import pairwise

N = 50_000


def random_numbers(rng: int):
    for _ in range(N):
        rng = (rng * 1103515245 + 12345) & 0x7FFFFFFF
        yield rng


def main():
    a = list(random_numbers(395799))
    # The sort of a list is a merge sort.
    a.sort()
    cs = 0
    for v in a:
        cs = ((cs ^ (v & 0xFFFFFFFF)) * 131 + (v >> 32)) & 0xFFFFFFFFFFFFFFFF
    ok = all(x <= y for x, y in pairwise(a))
    cs ^= ok
    print(f"CHECKSUM={cs - (cs >> 63 << 64)}")


main()
