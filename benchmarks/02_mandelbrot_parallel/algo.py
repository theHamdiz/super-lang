#!/usr/bin/env python3
"""02_mandelbrot — 1024×1024 maxiter 128, parallel by row."""

import os

W = 1024
H = 1024
MAXIT = 128


def mandelbrot_row(y: int) -> int:
    total = 0
    cy = (y / H) * 2.0 - 1.0
    blocks = range(0, MAXIT, 8)
    for x in range(W):
        c = complex((x / W) * 3.5 - 2.5, cy)
        z = 0j
        # A point that has left the circle never comes back, so it is enough to look after eight steps.
        for it in blocks:
            start = z
            z = z * z + c
            z = z * z + c
            z = z * z + c
            z = z * z + c
            z = z * z + c
            z = z * z + c
            z = z * z + c
            z = z * z + c
            if abs(z) > 2.0:
                while abs(start) <= 2.0:
                    start = start * start + c
                    it += 1
                total += it
                break
        else:
            total += MAXIT
    return total


def main():
    # Processes that are forked start at once and share what is loaded; each sends the sum of its rows.
    workers = os.cpu_count() or 1
    reader, writer = os.pipe()
    for w in range(workers):
        if os.fork() == 0:
            os.write(writer, b"%d\n" % sum(map(mandelbrot_row, range(w, H, workers))))
            os._exit(0)
    os.close(writer)
    with open(reader) as sums:
        print(f"CHECKSUM={sum(map(int, sums))}")


main()
