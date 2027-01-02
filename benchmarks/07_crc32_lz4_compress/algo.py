#!/usr/bin/env python3
"""07_crc32 — IEEE CRC32 on expanded LCG-scrambled block."""

from binascii import crc32

block = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ.." * 64
payload = block * 9
rng = 8137778
acc = sum(block)
for _ in range(4096):
    rng = (rng * 1103515245 + 12345) & 0x7FFFFFFF
    acc += rng % 255
print(f"CHECKSUM={crc32(payload) + crc32(block) + acc % 1000}")
