#!/usr/bin/env python3
"""10_sha256_merkle — 1024 leaves × 64 bytes, SHA-256 Merkle root."""

# What `hashlib` falls back on; it needs no OpenSSL, which takes longer to load than all of the hashing.
from _sha2 import sha256

LEAVES = 1024
LEAF_SZ = 64


def main():
    # b * 17 for each byte; a leaf adds 131 times its number to all of them.
    steps = bytes(b * 17 & 255 for b in range(LEAF_SZ))
    level = [sha256(bytes([i * 131 + b & 255 for b in steps])).digest() for i in range(LEAVES)]
    while len(level) > 1:
        if len(level) % 2:
            level.append(level[-1])
        level = [sha256(a + b).digest() for a, b in zip(level[::2], level[1::2])]

    cs = 0
    for b in level[0]:
        cs = (cs * 131 + b) & 0xFFFFFFFFFFFFFFFF
    print(f"CHECKSUM={cs - (cs >> 63 << 64)}")


main()
