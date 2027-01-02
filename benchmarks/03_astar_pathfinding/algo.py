#!/usr/bin/env python3
"""03_astar — 64×64 grid, 40 queries, binary min-heap."""

from heapq import heappop, heappush

S = 64
CELLS = S * S
QUERIES = 40
INF = 0x3FFFFFFF


def random_cells(rng: int):
    while True:
        rng = (rng * 1103515245 + 12345) & 0x7FFFFFFF
        yield rng % CELLS


def astar(wall: bytearray, start: int, goal: int) -> int:
    """The number of steps from `start` to `goal`, or -1."""
    goal_y, goal_x = divmod(goal, S)
    cost = [INF] * CELLS
    cost[start] = 0
    # An open cell is its priority times CELLS plus the cell; the start is alone, so its priority does not matter.
    heap = [start]
    while heap:
        cell = heappop(heap) % CELLS
        if cell == goal:
            return cost[cell]
        y, x = divmod(cell, S)
        steps = cost[cell] + 1
        for nx, ny in ((x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)):
            if 0 <= nx < S and 0 <= ny < S:
                near = ny * S + nx
                if steps < cost[near] and not wall[near]:
                    cost[near] = steps
                    heappush(heap, (steps + abs(nx - goal_x) + abs(ny - goal_y)) * CELLS + near)
    return -1


def main():
    cells = random_cells(10846167)
    wall = bytearray(CELLS)
    for _ in range(CELLS // 5):
        cell = next(cells)
        if cell != 0 and cell != CELLS - 1:
            wall[cell] = 1
    cs = 0
    for _ in range(QUERIES):
        a, b = next(cells), next(cells)
        while wall[a]:
            a = next(cells)
        while wall[b]:
            b = next(cells)
        cs += astar(wall, a, b)
    print(f"CHECKSUM={cs}")


main()
