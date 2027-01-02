#!/usr/bin/env python3
"""11_symbolic_autodiff_ode — 20k random expressions: simplify + forward dual AD,
then dual-RK4 sensitivities of a stiff-ish ODE."""

import math
from operator import add, mul, neg, sub

OP_CONST, OP_VAR, OP_ADD, OP_SUB, OP_MUL, OP_NEG, OP_SIN = range(7)
EXPRS = 20000
POINTS = 7
TRAJ = 1024
STEPS = 1000
LEAF = (0.0, 1.0, 2.0, 0.5, -1.0)

KINDS = (OP_ADD, OP_ADD, OP_ADD, OP_ADD, OP_SUB, OP_MUL, OP_MUL, OP_MUL, OP_NEG, OP_SIN)

rng = 20240611


def pick(n):
    global rng
    rng = (rng * 1103515245 + 12345) & 0x7FFFFFFF
    return (rng >> 8) % n


def push(s, kind, a, b, c):
    """A tree is a list of nodes; children stand before their parent."""
    s.append((kind, a, b, c))
    return len(s) - 1


def gen(t, depth):
    k = pick(10)
    if k < 2 or depth == 0:
        m = pick(8)
        return push(t, OP_VAR, 0, 0, 0.0) if m < 3 else push(t, OP_CONST, 0, 0, LEAF[m - 3])
    a = gen(t, depth - 1)
    b = gen(t, depth - 1) if k < 8 else 0
    return push(t, KINDS[k], a, b, 0.0)


def simp_node(s, node, l, r):
    kind, _, _, _ = node
    if kind <= OP_VAR:
        s.append(node)
        return len(s) - 1
    lop, la, _, lc = s[l]
    if kind >= OP_NEG:
        if kind == OP_SIN:
            if lop == OP_CONST and lc == 0.0:
                return push(s, OP_CONST, 0, 0, 0.0)
            return push(s, OP_SIN, l, 0, 0.0)
        if lop == OP_CONST:
            return push(s, OP_CONST, 0, 0, -lc)
        if lop == OP_NEG:
            return la
        return push(s, OP_NEG, l, 0, 0.0)
    rop, _, _, rc = s[r]
    if kind == OP_ADD:
        if lop == OP_CONST and lc == 0.0:
            return r
        if rop == OP_CONST:
            if rc == 0.0:
                return l
            if lop == OP_CONST:
                return push(s, OP_CONST, 0, 0, lc + rc)
    elif kind == OP_SUB:
        if rop == OP_CONST:
            if rc == 0.0:
                return l
            if lop == OP_CONST:
                return push(s, OP_CONST, 0, 0, lc - rc)
        if l == r:
            return push(s, OP_CONST, 0, 0, 0.0)
    else:
        if lop == OP_CONST and lc == 0.0 or rop == OP_CONST and rc == 0.0:
            return push(s, OP_CONST, 0, 0, 0.0)
        if lop == OP_CONST and lc == 1.0:
            return r
        if rop == OP_CONST:
            if rc == 1.0:
                return l
            if lop == OP_CONST:
                return push(s, OP_CONST, 0, 0, lc * rc)
    return push(s, kind, l, r, 0.0)


def simplify(t):
    s, rep = [], []
    for node in t:
        # The first nodes are leaves, whose children are not looked at.
        l, r = (rep[node[1]], rep[node[2]]) if rep else (0, 0)
        rep.append(simp_node(s, node, l, r))
    return s, rep[-1]


XS = [(p - 3) / 4.0 for p in range(POINTS)]
ZEROS = [0.0] * POINTS
ONES = [1.0] * POINTS


def eval_duals(t):
    """Value and derivative of every node, each a list with all the points."""
    sin, cos = math.sin, math.cos
    values, slopes = [], []
    for kind, a, b, c in t:
        if kind == OP_CONST:
            v, d = [c] * POINTS, ZEROS
        elif kind == OP_VAR:
            v, d = XS, ONES
        elif kind == OP_ADD:
            v, d = list(map(add, values[a], values[b])), list(map(add, slopes[a], slopes[b]))
        elif kind == OP_SUB:
            v, d = list(map(sub, values[a], values[b])), list(map(sub, slopes[a], slopes[b]))
        elif kind == OP_MUL:
            u, w = values[a], values[b]
            v, d = list(map(mul, u, w)), list(map(add, map(mul, u, slopes[b]), map(mul, slopes[a], w)))
        elif kind == OP_NEG:
            v, d = list(map(neg, values[a])), list(map(neg, slopes[a]))
        else:
            v, d = list(map(sin, values[a])), list(map(mul, map(cos, values[a]), slopes[a]))
        values.append(v)
        slopes.append(d)
    return values, slopes


def rk4_final(lam, y0, h, forcing):
    """y' = -lam (y - sin t) + cos(t) / 2, and how y depends on lam."""
    v, d = y0, 0.0
    hh, h6 = 0.5 * h, h / 6.0
    for s1, c1, s2, c2, s4, c4 in forcing:
        # The slopes of d are kept without their minus sign.
        v1 = v - s1
        k1v = c1 - lam * v1
        k1d = lam * d + v1
        v2 = v + k1v * hh - s2
        k2v = c2 - lam * v2
        k2d = lam * (d - k1d * hh) + v2
        v3 = v + k2v * hh - s2
        k3v = c2 - lam * v3
        k3d = lam * (d - k2d * hh) + v3
        v4 = v + k3v * h - s4
        v += (k1v + k2v * 2.0 + k3v * 2.0 + (c4 - lam * v4)) * h6
        d -= (k1d + k2d * 2.0 + k3d * 2.0 + (lam * (d - k3d * h) + v4)) * h6
    return v, d


def main():
    orig_nodes = simp_nodes = mismatch = 0
    acc_v = acc_d = 0.0
    for _ in range(EXPRS):
        t = []
        gen(t, 4)
        s, root = simplify(t)
        orig_nodes += len(t)
        simp_nodes += len(s)
        values, slopes = eval_duals(t)
        svalues, sslopes = eval_duals(s)
        for vo, dro, vs, ds in zip(values[-1], slopes[-1], svalues[root], sslopes[root]):
            if abs(vo - vs) > 0.000000001 * (1.0 + abs(vo)):
                mismatch += 1
            if abs(dro - ds) > 0.000000001 * (1.0 + abs(dro)):
                mismatch += 1
            acc_v += vs
            acc_d += ds

    # All trajectories share the times of the steps, and so the sines and cosines.
    h = 0.002
    forcing = []
    for k in range(STEPS):
        at = (k * h, k * h + 0.5 * h, k * h + h)
        forcing.append(tuple(f for t in at for f in (math.sin(t), 0.5 * math.cos(t))))
    sum_y = sum_dy = 0.0
    for j in range(TRAJ):
        yv, yd = rk4_final(10.0 + j * 0.25, 1.0, h, forcing)
        sum_y += yv
        sum_dy += yd

    q = math.floor(acc_v * 10000.0)
    qd = math.floor(acc_d * 10000.0)
    y1 = math.floor(sum_y * 1000000.0)
    y2 = math.floor(sum_dy * 1000000000.0)
    cs = orig_nodes + simp_nodes * 7 + mismatch * 13 + q * 3 + qd * 5 + y1 * 11 + y2 * 17
    print(f"CHECKSUM={cs}")


main()
