#!/usr/bin/env python3
"""16_crypto_pq_argon2_suite — Argon2id-like KDF (m=8KiB t=2 p=1) x32, SHA-256 Merkle of tags,
toy lattice negacyclic NTT poly-mul (q=12289, n=256)."""

# What `hashlib` falls back on; it needs no OpenSSL, which takes long to load.
from _sha2 import sha256
from math import sumprod
from operator import xor
from struct import pack, unpack

MOD = 1_000_000_007
NH, BW, NB, PASSES = 32, 64, 32, 2
Q, N, PAIRS = 12289, 256, 6
M32 = 0xFFFFFFFF

rng = 16001


def next_rand() -> int:
    global rng
    rng = rng * 48271 % 2147483647
    return rng


def g_mix(a: int, b: int, c: int, d: int) -> tuple[int, int, int, int]:
    """The BlaMka quarter-round. A word that is doubled (x * 0x100000001) is rotated by one shift."""
    a = (a + b + 2 * (a & 0xFFFF) * (b & 0xFFFF)) & M32
    d = ((d ^ a) * 0x100000001 >> 16) & M32
    c = (c + d + 2 * (c & 0xFFFF) * (d & 0xFFFF)) & M32
    b = ((b ^ c) * 0x100000001 >> 12) & M32
    a = (a + b + 2 * (a & 0xFFFF) * (b & 0xFFFF)) & M32
    d = ((d ^ a) * 0x100000001 >> 8) & M32
    c = (c + d + 2 * (c & 0xFFFF) * (d & 0xFFFF)) & M32
    return a, ((b ^ c) * 0x100000001 >> 7) & M32, c, d


def p_round(z: list[int]) -> tuple[int, ...]:
    a, b, c, d, e, f, g, h = z
    a, c, e, g = g_mix(a, c, e, g)
    b, d, f, h = g_mix(b, d, f, h)
    a, d, e, h = g_mix(a, d, e, h)
    b, c, f, g = g_mix(b, c, f, g)
    return a, b, c, d, e, f, g, h


def compress(x: list[int], y: list[int]) -> list[int]:
    r = list(map(xor, x, y))
    rows = [p_round(r[row : row + 8]) for row in range(0, BW, 8)]
    columns = map(p_round, zip(*rows))
    return [a ^ b for row, at in zip(zip(*columns), range(0, BW, 8)) for a, b in zip(row, r[at : at + 8])]


def init_block(h0: bytes, j: int) -> list[int]:
    w = list(unpack(">8I", sha256(h0 + bytes([j])).digest()))
    for k in range(8, BW):
        w.append((w[k - 8] + (w[k - 3] & 0xFFFF) * 40503 + (w[k - 1] >> 16) * 69069) & M32)
    return w


def argon2_like(idx_pw: int) -> bytes:
    h0 = sha256(bytes([idx_pw, NB * 256 // 1024, PASSES, 1] + [next_rand() & 255 for _ in range(32)])).digest()
    blocks = [init_block(h0, 0), init_block(h0, 1)]
    for idx in range(2, NB):
        r = (idx * 40503 + 12345) * 69069 & M32 if idx < NB // 2 else blocks[-1][0]
        area = idx - 1
        blocks.append(compress(blocks[-1], blocks[area - 1 - (area * ((r >> 16) ** 2 >> 16) >> 16)]))
    for _ in range(1, PASSES):
        for idx in range(NB):
            prev, area = blocks[idx - 1], NB - 2
            back = area - 1 - (area * ((prev[0] >> 16) ** 2 >> 16) >> 16)
            blocks[idx] = list(map(xor, blocks[idx], compress(prev, blocks[(idx + 1 + back) % NB])))
    return sha256(pack(">64I", *blocks[-1])).digest()


def ntt(a: list[int], w: int) -> None:
    j = 0
    for i in range(1, N):
        bit = N >> 1
        while j & bit:
            j ^= bit
            bit >>= 1
        j ^= bit
        if i < j:
            a[i], a[j] = a[j], a[i]
    half = 1
    while half < N:
        wl, wn = pow(w, N // (2 * half), Q), 1
        # All butterflies with the same factor at once, so that each factor is worked out once.
        for j in range(half):
            upper = a[j :: 2 * half]
            lower = [v * wn % Q for v in a[j + half :: 2 * half]]
            a[j :: 2 * half] = [(u + v) % Q for u, v in zip(upper, lower)]
            a[j + half :: 2 * half] = [(u - v) % Q for u, v in zip(upper, lower)]
            wn = wn * wl % Q
        half *= 2


def powers(p: int, base: int):
    while True:
        yield p
        p = p * base % Q


def polymul(a0: list[int], b0: list[int], psi: int) -> list[int]:
    omega = psi * psi % Q
    a = [v * p % Q for v, p in zip(a0, powers(1, psi))]
    b = [v * p % Q for v, p in zip(b0, powers(1, psi))]
    ntt(a, omega)
    ntt(b, omega)
    c = [x * y % Q for x, y in zip(a, b)]
    ntt(c, pow(omega, -1, Q))
    return [v * p % Q for v, p in zip(c, powers(pow(N, -1, Q), pow(psi, -1, Q)))]


def schoolbook(a: list[int], b: list[int]) -> list[int]:
    """x^N is -1, so what goes beyond x^(N-1) is taken off again."""
    turned = b[::-1] + [-v for v in b[::-1]]
    return [sumprod(a, turned[N - 1 - k : 2 * N - 1 - k]) % Q for k in range(N)]


def main() -> None:
    level = [argon2_like(i) for i in range(NH)]
    while len(level) > 1:
        if len(level) % 2:
            level.append(level[-1])
        level = [sha256(a + b).digest() for a, b in zip(level[::2], level[1::2])]
    cs = 0
    for byte in level[0]:
        cs = (cs * 131 + byte) % MOD
    psi = pow(11, (Q - 1) // (2 * N), Q)
    ok = pow(psi, N, Q) == Q - 1
    for pair in range(PAIRS):
        a = [next_rand() % Q for _ in range(N)]
        b = [next_rand() % Q for _ in range(N)]
        c = polymul(a, b, psi)
        if pair < 2 and schoolbook(a, b) != c:
            ok = False
        for v in c:
            cs = (cs * 131 + v) % MOD
    print(f"CHECKSUM={(cs * 131 + ok) % MOD}")


main()
