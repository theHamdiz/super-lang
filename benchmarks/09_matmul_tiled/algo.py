#!/usr/bin/env python3
"""09_matmul_tiled — 256×256 f64 tiled multiply."""

from math import floor, sqrt, sumprod

N = 256
TILE = 32


def main():
    a = [((i * 17) % 100) / 100.0 for i in range(N * N)]
    b = [((i * 31) % 100) / 100.0 for i in range(N * N)]
    c = [0.0] * (N * N)
    for kk in range(0, N, TILE):
        # The rows of `a` and the columns of `b`, as far as they belong to this step.
        rows = [a[i * N + kk : i * N + kk + TILE] for i in range(N)]
        columns = [b[kk * N + j : (kk + TILE) * N : N] for j in range(N)]
        for ii in range(0, N, TILE):
            for jj in range(0, N, TILE):
                tile = columns[jj : jj + TILE]
                for i in range(ii, ii + TILE):
                    row, at = rows[i], i * N + jj
                    part = c[at : at + TILE]
                    c[at : at + TILE] = [x + sumprod(row, column) for x, column in zip(part, tile)]
    print(f"CHECKSUM={floor(sqrt(sum(v * v for v in c)) * 1000.0)}")


main()
