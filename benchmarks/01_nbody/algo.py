#!/usr/bin/env python3
"""01_nbody — 64 bodies × 500 steps, soft gravity, SoA."""

from math import floor, sqrt

N = 64
STEPS = 500
DT = 0.001
SOFT = 0.01


def random_floats():
    rng = 12648430
    while True:
        rng = (rng * 1103515245 + 12345) & 0x7FFFFFFF
        yield rng / 2147483648.0


def main():
    x, y, vx, vy, m = [], [], [], [], []
    rand = random_floats()
    for _ in range(N):
        x.append(next(rand) * 2.0 - 1.0)
        y.append(next(rand) * 2.0 - 1.0)
        vx.append((next(rand) - 0.5) * 0.01)
        vy.append((next(rand) - 0.5) * 0.01)
        m.append(0.5 + next(rand))

    root, soft = sqrt, SOFT
    for _ in range(STEPS):
        bodies = list(zip(x, y, m))
        for i in range(N):
            xi, yi = x[i], y[i]
            ax = ay = 0.0
            # The body itself is at distance 0 and adds nothing.
            for xj, yj, mj in bodies:
                dx = xj - xi
                dy = yj - yi
                d2 = dx * dx + dy * dy + soft
                f = mj / (d2 * root(d2))
                ax += dx * f
                ay += dy * f
            vx[i] += ax * DT
            vy[i] += ay * DT
        x = [p + v * DT for p, v in zip(x, vx)]
        y = [p + v * DT for p, v in zip(y, vy)]

    cs = sum(floor(a * 1000.0) + floor(b * 1000.0) + floor(v * 1e6) for a, b, v in zip(x, y, vx))
    print(f"CHECKSUM={cs}")


main()
