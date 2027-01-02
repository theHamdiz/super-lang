"""15_physics2d_broadphase_solver - 6k circles/boxes: uniform spatial-hash broadphase,
circle/box manifolds, sequential-impulse solver (4 iterations x 10 steps).
Mirrors std.game.physics2d (grid build, candidate order, narrowphase, resolve)."""

from functools import reduce
from math import floor, sqrt
from operator import add

COLS, ROWS = 100, 60
N_DYN = COLS * ROWS
FLOOR_TILES, WALL_TILES = 62, 40
STEPS, ITERS = 10, 4
MOD = 1000000007
E, MU = 0.2, sqrt(0.4 * 0.4)  # the same for every pair of bodies

rng = 150015


def draw(m):
    global rng
    rng = (rng * 1103515245 + 12345) & 0x7FFFFFFF
    return (rng >> 8) % m


def body(x, y, vx, vy, mass, hw, hh, box):
    """For a circle both half sizes are the radius."""
    return (x, y, vx, vy, 0.0 if mass <= 0.0 else 1.0 / mass, hw, hh, box)


def clamp(v, lo, hi):
    return lo if v < lo else hi if v > hi else v


def contact(dx, dy, abox, ahw, ahh, bbox, bhw, bhh):
    """A normal from the first body to the second and a depth, or None."""
    if not abox and not bbox:
        rr = ahw + bhw
        d2 = dx * dx + dy * dy
        if d2 >= rr * rr:
            return None
        d = sqrt(d2)
        return (dx / d, dy / d, rr - d) if d else (1.0, 0.0, rr)
    sx = -1.0 if dx < 0.0 else 1.0
    sy = -1.0 if dy < 0.0 else 1.0
    if abox and bbox:
        ox = ahw + bhw - abs(dx)
        oy = ahh + bhh - abs(dy)
        return (sx, 0.0, ox) if ox < oy else (0.0, sy, oy)
    # How far the middle of the circle is outside of the box.
    if abox:
        r, px, py = bhw, abs(dx) - ahw, abs(dy) - ahh
    else:
        r, px, py = ahw, abs(dx) - bhw, abs(dy) - bhh
    if px <= 0.0 and py <= 0.0:
        return (sx, 0.0, r - px) if px > py else (0.0, sy, r - py)
    fx = px if px > 0.0 else 0.0
    fy = py if py > 0.0 else 0.0
    d2 = fx * fx + fy * fy
    if d2 >= r * r:
        return None
    d = sqrt(d2)
    return sx * fx / d, sy * fy / d, r - d


def solve_body(bodies, i, cands):
    """Bring body i apart from those of the candidates that it touches; returns the number of contacts."""
    ax, ay, avx, avy, ia, ahw, ahh, abox = bodies[i]
    hits = 0
    for j in cands:
        bx, by, bvx, bvy, ib, bhw, bhh, bbox = bodies[j]
        dx = bx - ax
        dy = by - ay
        if abs(dx) >= ahw + bhw or abs(dy) >= ahh + bhh:
            continue
        isum = ia + ib
        if isum == 0.0:
            continue
        c = contact(dx, dy, abox, ahw, ahh, bbox, bhw, bhh)
        if c is None:
            continue
        hits += 1
        nx, ny, depth = c
        rvx = bvx - avx
        rvy = bvy - avy
        vn = rvx * nx + rvy * ny
        if vn < 0.0:
            push = -(1.0 + E) * vn / isum
            tx = rvx - vn * nx
            ty = rvy - vn * ny
            tl = sqrt(tx * tx + ty * ty)
            rub = 0.0
            if tl > 0.000001:
                tx /= tl
                ty /= tl
                rub = clamp(-(rvx * tx + rvy * ty) / isum, -MU * push, MU * push)
            avx = avx - push * ia * nx - rub * ia * tx
            avy = avy - push * ia * ny - rub * ia * ty
            bvx = bvx + push * ib * nx + rub * ib * tx
            bvy = bvy + push * ib * ny + rub * ib * ty
        corr = max(depth - 0.01, 0.0) / isum * 0.8
        ax -= corr * ia * nx
        ay -= corr * ia * ny
        bodies[j] = (bx + corr * ib * nx, by + corr * ib * ny, bvx, bvy, ib, bhw, bhh, bbox)
    if hits:
        bodies[i] = (ax, ay, avx, avy, ia, ahw, ahh, abox)
    return hits


class Grid(dict):
    """The bodies of every cell; the lists of cells that a rectangle covers are kept, as they come again."""

    def __init__(self):
        self.cells = {}

    def __missing__(self, rect):
        cx0, cx1, cy0, cy1 = rect
        corners = [(cx, cy) for cy in range(cy0, cy1 + 1) for cx in range(cx0, cx1 + 1)]
        self[rect] = cover = [self.cells.setdefault(c, []) for c in corners]
        return cover


def solve_grid(bodies, grid):
    # cell edge: twice the mean half-extent, at least 1/8 of the largest body
    extents = [max(b[5], b[6]) for b in bodies]
    cell = max(2.0 * reduce(add, extents, 0.0) / len(bodies), max(extents) / 8.0)
    if cell < 0.000001:
        cell = 1.0
    inv = 1.0 / cell
    pad = cell * 0.1
    covers = []
    # From the last body to the first, so that the lowest one stands at the end of every cell.
    for i in range(len(bodies) - 1, -1, -1):
        x, y, _, _, _, hw, hh, _ = bodies[i]
        cover = grid[
            floor((x - hw - pad) * inv), floor((x + hw + pad) * inv),
            floor((y - hh - pad) * inv), floor((y + hh + pad) * inv),
        ]
        covers.append(cover)
        for owners in cover:
            owners.append(i)
    pad = 0.1 / inv
    last = 0
    for i, (x, y, _, _, _, hw, hh, _) in enumerate(bodies):
        # Taken out of its cells, a body leaves only those after it; at the end all cells are empty again.
        for owners in covers.pop():
            owners.pop()
        cover = grid[
            floor((x - hw - pad) * inv), floor((x + hw + pad) * inv),
            floor((y - hh - pad) * inv), floor((y + hh + pad) * inv),
        ]
        cands = set().union(*cover)
        if cands:
            last += solve_body(bodies, i, sorted(cands))
    return last


def main():
    bodies = [body(1.0 + 2.0 * k, -1.0, 0.0, 0.0, 0.0, 1.0, 1.0, True) for k in range(FLOOR_TILES)]
    bodies += [body(-1.0, 1.0 + 2.0 * k, 0.0, 0.0, 0.0, 1.0, 1.0, True) for k in range(WALL_TILES)]
    bodies += [body(122.0, 1.0 + 2.0 * k, 0.0, 0.0, 0.0, 1.0, 1.0, True) for k in range(WALL_TILES)]
    for i in range(N_DYN):
        row, col = divmod(i, COLS)
        kind = draw(3)
        sw = 0.35 + draw(400001) * 0.000001
        sh = 0.35 + draw(400001) * 0.000001
        mass = 1.0 + draw(4)
        jx = (draw(600001) - 300000) * 0.000001
        jy = (draw(600001) - 300000) * 0.000001
        vx = (draw(8000001) - 4000000) * 0.000001
        vy = (draw(8000001) - 4000000) * 0.000001
        x = 0.75 + col * 1.2 + jx
        y = 1.75 + row * 1.2 + jy
        bodies.append(body(x, y, vx, vy, mass, sw, sw if kind else sh, kind == 0))
    grid = Grid()
    cs = 0
    dt = 1.0 / 60.0
    for s in range(STEPS):
        for i, (x, y, vx, vy, im, hw, hh, box) in enumerate(bodies):
            if im > 0.0:
                vy += -9.81 * dt
                bodies[i] = (x + vx * dt, y + vy * dt, vx, vy, im, hw, hh, box)
        for _ in range(ITERS):
            last = solve_grid(bodies, grid)
        cs += last * (s + 1)
    h = 0
    ke = 0.0
    for x, y, vx, vy, im, _, _, _ in bodies:
        for v in (x, y, vx, vy):
            h = (h * 131 + floor(v * 1000.0) % MOD) % MOD
        if im > 0.0:
            ke += 0.5 * (vx * vx + vy * vy) / im
    print(f"CHECKSUM={cs + h + floor(ke * 10.0)}")


main()
