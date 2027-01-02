"""12_sparse_fem_fft - 128x128 reaction-Poisson CSR, Jacobi-PCG x20, 2D FFT low-pass bank"""

from cmath import exp
from itertools import repeat
from math import floor, fma, pi, sqrt, sumprod
from operator import add, itemgetter, sub, truediv

G = 128
N = G * G
ITERS = 20


def build_system():
    """The matrix by rows: a getter for the entries of a vector at the columns of all rows, the place of every
    row among them, and the values of every row; and the diagonal."""
    columns = list(range(N))  # one object for every number of a column
    indices, places, values, diag = [], [], [], []
    for i in range(N):
        row, col = divmod(i, G)
        d = 4.0 + (i * 37 % 11) * 0.25
        diag.append(d)
        start = len(indices)
        entries = []
        if row > 0:
            indices.append(columns[i - G])
            entries.append(-1.0)
        if col > 0:
            indices.append(columns[i - 1])
            entries.append(-1.0)
        indices.append(columns[i])
        entries.append(d)
        if col < G - 1:
            indices.append(columns[i + 1])
            entries.append(-1.0)
        if row < G - 1:
            indices.append(columns[i + G])
            entries.append(-1.0)
        places.append(slice(start, len(indices)))
        values.append(entries)
    return itemgetter(*indices), places, values, diag


def pcg(b):
    gather, places, values, diag = build_system()
    x = [0.0] * N
    r = b
    p = z = list(map(truediv, r, diag))
    rz = sumprod(r, z)
    for _ in range(ITERS):
        ap = list(map(sumprod, values, map(gather(p).__getitem__, places)))
        alpha = rz / sumprod(p, ap)
        x = list(map(fma, repeat(alpha), p, x))
        r = list(map(fma, repeat(-alpha), ap, r))
        z = list(map(truediv, r, diag))
        rz_new = sumprod(r, z)
        beta = rz_new / rz
        p = list(map(fma, repeat(beta), p, z))
        rz = rz_new
    return x, sumprod(r, r)


BITREV = [int(f"{i:07b}"[::-1], 2) for i in range(G)]
TWIDDLES = [[exp(-2j * pi * k / span) for k in range(span // 2)] for span in (2, 4, 8, 16, 32, 64, 128)]


def fft(lines):
    """Radix-2 FFT across the lines: every step takes two whole lines of complex numbers."""
    lines = [lines[i] for i in BITREV]
    for twiddles in TWIDDLES:
        half = len(twiddles)
        for k, w in enumerate(twiddles):
            for a in range(k, G, 2 * half):
                upper = lines[a]
                lower = [w * v for v in lines[a + half]]
                lines[a] = list(map(add, upper, lower))
                lines[a + half] = list(map(sub, upper, lower))
    return lines


def fft2(lines):
    """The transform over both axes; the result is turned over: its lines are the columns."""
    return fft(list(zip(*fft(lines))))


def main():
    b = [((i * 7 + i // G * 13) % 17 - 8) / 8.0 for i in range(N)]
    x, rr = pcg(b)
    spectrum = fft2([x[i:i + G] for i in range(0, N, G)])

    squares = [min(i, G - i) ** 2 for i in range(G)]
    energy = corner = 0.0
    for cut in (64, 256, 1024):
        # The conjugate of the input and of the output makes it the inverse transform; only real parts are used.
        kept = [[v.conjugate() / N if fx + fy <= cut else 0j for v, fx in zip(line, squares)]
                for line, fy in zip(spectrum, squares)]
        image = [v.real for line in fft2(kept) for v in line]
        energy += sumprod(image, image)
        corner += image[0] + image[N // 2 + G // 2] + image[-1]

    print(f"CHECKSUM={floor(sqrt(sumprod(x, x)) * 1e6) + floor(energy * 1e3) + floor(corner * 1e6)
                      + floor(sqrt(rr) * 1e9)}")


main()
