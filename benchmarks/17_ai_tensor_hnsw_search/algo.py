"""17_ai_tensor_hnsw_search - fixed-point (Q10) transformer blocks (causal attention, softmax,
ReLU FFN, RMS norm) on 12 sequences, then brute-force top-10 cosine search over 4096 unit
vectors of dim 32 using the pooled embeddings as queries. Integer-only => bit-exact everywhere."""

from bisect import insort
from itertools import repeat
from math import isqrt, sumprod
from operator import add

MOD = 1_000_000_007
BIAS = 1 << 40
D, T, FF, LAYERS, SEQS, NV, K = 32, 16, 64, 2, 12, 4096, 10

rng = 17017


def draw(n, half):
    """n numbers from -half to half"""
    global rng
    s = rng
    span = 2 * half + 1
    out = [(s := s * 48271 % 2147483647) % span - half for _ in range(n)]
    rng = s
    return out


def exp_frac(f):
    """exp(-f/1024) in Q10 for f in [0,1024] via 6-term Taylor series"""
    term = total = 1024
    for k in 1, 2, 3, 4, 5, 6:
        term = (term * f >> 10) // k
        total += -term if k & 1 else term
    return max(total, 0)


E1 = exp_frac(1024)


def exp_q(a):
    """exp(-a/1024) in Q10 for a >= 0"""
    n = a >> 10
    if n >= 16:
        return 0
    r = exp_frac(a & 1023)
    for _ in range(n):
        r = r * E1 >> 10
    return r


def weights(din, dout):
    """A matrix by columns, as the products need it."""
    w = draw(din * dout, 128)
    return [w[o::dout] for o in range(dout)]


def matmul(x, columns):
    return [[sumprod(row, column) >> 10 for column in columns] for row in x]


def scale(row, square):
    """The row divided by the root of `square`"""
    inv = (1 << 20) // (isqrt(square) + 1)
    return [v * inv >> 10 for v in row]


def add_norm(h, o):
    rows = [list(map(add, a, b)) for a, b in zip(h, o)]
    return [scale(row, sumprod(row, row) // D) for row in rows]


def attention(q, k, v):
    out = []
    for t, query in enumerate(q, 1):
        scores = [sumprod(query, key) >> 13 for key in k[:t]]
        top = max(scores)
        shares = [exp_q(top - s) for s in scores]
        total = sum(shares)
        shares = [p * 1024 // total for p in shares]
        out.append([sumprod(shares, column) >> 10 for column in zip(*v[:t])])
    return out


def block(layer, h):
    wq, wk, wv, wo, w1, w2 = layer
    h = add_norm(h, matmul(attention(matmul(h, wq), matmul(h, wk), matmul(h, wv)), wo))
    f = [[x if x > 0 else 0 for x in row] for row in matmul(h, w1)]
    return add_norm(h, matmul(f, w2))


def nearest(query, db):
    """The K best rows as pairs (-score, row), the best one first; of equal ones the first"""
    top = [(1 << 62, NV)] * K
    worst = -1 << 62
    for i, score in enumerate(map(sumprod, repeat(query), db)):
        if score > worst:
            insort(top, (-score, i))
            top.pop()
            worst = -top[-1][0]
    return top


def main():
    shapes = (D, D), (D, D), (D, D), (D, D), (D, FF), (FF, D)
    layers = [[weights(*shape) for shape in shapes] for _ in range(LAYERS)]
    db = []
    for _ in range(NV):
        row = draw(D, 1024)
        db.append(scale(row, sumprod(row, row)))
    cs = 0
    for _ in range(SEQS):
        h = [draw(D, 1024) for _ in range(T)]
        for layer in layers:
            h = block(layer, h)
        pooled = [sum(column) >> 4 for column in zip(*h)]
        for v in pooled:
            cs = (cs * 131 + v + BIAS) % MOD
        for score, i in nearest(scale(pooled, sumprod(pooled, pooled)), db):
            cs = ((cs * 131 + i + BIAS) * 131 - score + BIAS) % MOD
    print(f"CHECKSUM={cs}")


main()
