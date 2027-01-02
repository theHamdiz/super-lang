#!/usr/bin/env python3
"""08_ecs — 2000 entities × 20 ticks, spatial grid neighbor queries."""

from math import floor

N = 2000
TICKS = 20
CELL = 10
GRID = 64
# The grid has a border of empty cells, so that every cell has eight neighbours.
WIDE = GRID + 2


def random_numbers(rng: int):
    while True:
        rng = (rng * 1103515245 + 12345) & 0x7FFFFFFF
        yield rng


def cell_of(p: float) -> int:
    return min(max(int(p / CELL), 0), GRID - 1) + 1


def main():
    px, py, vx, vy, hp = [], [], [], [], []
    rand = random_numbers(15482888)
    for _ in range(N):
        px.append(next(rand) / 2147483648.0 * 600.0)
        py.append(next(rand) / 2147483648.0 * 600.0)
        vx.append((next(rand) / 2147483648.0 - 0.5) * 2.0)
        vy.append((next(rand) / 2147483648.0 - 0.5) * 2.0)
        hp.append(10 + next(rand) % 20)

    for _ in range(TICKS):
        px = [p + v for p, v in zip(px, vx)]
        py = [p + v for p, v in zip(py, vy)]
        vx = [v if 0 <= p <= 600 else -v for p, v in zip(px, vx)]
        vy = [v if 0 <= p <= 600 else -v for p, v in zip(py, vy)]

        # Each cell has the places of its entities.
        grid = [()] * (WIDE * WIDE)
        cells = [cell_of(y) * WIDE + cell_of(x) for x, y in zip(px, py)]
        for cell, place in zip(cells, zip(px, py)):
            grid[cell] += (place,)

        for i, cell in enumerate(cells):
            x, y = px[i], py[i]
            # An entity finds itself too.
            hits = -1
            for row in (cell - WIDE, cell, cell + WIDE):
                for qx, qy in grid[row - 1] + grid[row] + grid[row + 1]:
                    dx = x - qx
                    dy = y - qy
                    if dx * dx + dy * dy < 4.0:
                        hits += 1
            if hits > 3:
                hp[i] -= 1

    cs = sum(h + floor(x * 10.0) + floor(y * 10.0) for h, x, y in zip(hp, px, py))
    print(f"CHECKSUM={cs}")


main()
