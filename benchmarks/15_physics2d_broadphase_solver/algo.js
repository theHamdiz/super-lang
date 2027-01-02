/* 15_physics2d_broadphase_solver - 6k circles/boxes: uniform spatial-hash broadphase,
   circle/box manifolds, sequential-impulse solver (4 iterations x 10 steps).
   Mirrors std.game.physics2d (grid build, candidate order, narrowphase, resolve). */
const COLS = 100, ROWS = 60, N_DYN = COLS * ROWS;
const FLOOR_TILES = 62, WALL_TILES = 40;
const N = FLOOR_TILES + 2 * WALL_TILES + N_DYN;
const STEPS = 10, ITERS = 4;
const MOD = 1000000007;
const E = 0.2, MU = Math.sqrt(0.4 * 0.4); // the same for every pair of bodies

let rng = 150015;
function draw(m) {
  rng = (Math.imul(rng, 1103515245) + 12345) & 0x7fffffff;
  return (rng >> 8) % m;
}

// Eight numbers a body, side by side: x, y, vx, vy, inverse mass, half width, half height, 1 for a box.
// For a circle both half sizes are the radius.
const FIELDS = 8;
const bodies = new Float64Array(N * FIELDS);
let n = 0;

function add(x, y, vx, vy, mass, hw, hh, box) {
  bodies.set([x, y, vx, vy, mass <= 0.0 ? 0.0 : 1.0 / mass, hw, hh, box], n * FIELDS);
  n++;
}

const sign = (v) => (v < 0.0 ? -1.0 : 1.0);
const clamp = (v, lo, hi) => (v < lo ? lo : v > hi ? hi : v);

/** Brings the bodies at `a` and `b` apart if they touch; returns the number of contacts. */
function solvePair(a, b) {
  const ax = bodies[a], ay = bodies[a + 1], bx = bodies[b], by = bodies[b + 1];
  const ahw = bodies[a + 5], ahh = bodies[a + 6], bhw = bodies[b + 5], bhh = bodies[b + 6];
  const dx = bx - ax, dy = by - ay, ox = ahw + bhw - Math.abs(dx), oy = ahh + bhh - Math.abs(dy);
  if (ox <= 0.0 || oy <= 0.0) return 0;
  const ia = bodies[a + 4], ib = bodies[b + 4], isum = ia + ib;
  if (isum === 0.0) return 0;

  // The contact: a normal from a to b and a depth.
  let nx = 0.0, ny = 0.0, depth = 0.0;
  const abox = bodies[a + 7], bbox = bodies[b + 7];
  if (abox + bbox === 0.0) {
    const rr = ahw + bhw, d2 = dx * dx + dy * dy;
    if (d2 >= rr * rr) return 0;
    const d = Math.sqrt(d2);
    nx = d === 0.0 ? 1.0 : dx / d;
    ny = d === 0.0 ? 0.0 : dy / d;
    depth = rr - d;
  } else if (abox + bbox === 2.0) {
    if (ox < oy) nx = sign(dx);
    else ny = sign(dy);
    depth = Math.min(ox, oy);
  } else {
    // How far the middle of the circle is outside of the box.
    const px = Math.abs(dx) - (abox === 0.0 ? bhw : ahw), py = Math.abs(dy) - (abox === 0.0 ? bhh : ahh);
    const fx = Math.max(px, 0.0), fy = Math.max(py, 0.0);
    const r = abox === 0.0 ? ahw : bhw, d2 = fx * fx + fy * fy;
    if (d2 > 0.0) {
      if (d2 >= r * r) return 0;
      const d = Math.sqrt(d2);
      nx = sign(dx) * fx / d;
      ny = sign(dy) * fy / d;
      depth = r - d;
    } else {
      if (px > py) nx = sign(dx);
      else ny = sign(dy);
      depth = r - Math.max(px, py);
    }
  }

  const avx = bodies[a + 2], avy = bodies[a + 3], bvx = bodies[b + 2], bvy = bodies[b + 3];
  const rvx = bvx - avx, rvy = bvy - avy, vn = rvx * nx + rvy * ny;
  if (vn < 0.0) {
    const j = -(1.0 + E) * vn / isum;
    let tx = rvx - vn * nx, ty = rvy - vn * ny, jt = 0.0;
    const tl = Math.sqrt(tx * tx + ty * ty);
    if (tl > 0.000001) {
      tx /= tl;
      ty /= tl;
      jt = clamp(-(rvx * tx + rvy * ty) / isum, -MU * j, MU * j);
    }
    bodies[a + 2] = avx - j * ia * nx - jt * ia * tx;
    bodies[a + 3] = avy - j * ia * ny - jt * ia * ty;
    bodies[b + 2] = bvx + j * ib * nx + jt * ib * tx;
    bodies[b + 3] = bvy + j * ib * ny + jt * ib * ty;
  }
  const corr = Math.max(depth - 0.01, 0.0) / isum * 0.8;
  bodies[a] = ax - corr * ia * nx;
  bodies[a + 1] = ay - corr * ia * ny;
  bodies[b] = bx + corr * ib * nx;
  bodies[b + 1] = by + corr * ib * ny;
  return 1;
}

let size = 16;
while (size < N * 2) size *= 2;
const heads = new Int32Array(size); // the newest entry of every bucket
let entries = new Int32Array(1 << 17); // four numbers an entry: the next one of its bucket, cell, body, nothing
const mark = new Int32Array(N);
const cands = new Int32Array(N);

const bucket = (cx, cy) => (Math.imul(cx, 73856093) ^ Math.imul(cy, 19349663)) & (size - 1);

function solveGrid() {
  let sum = 0.0, big = 0.0;
  for (let b = 0; b < N * FIELDS; b += FIELDS) {
    const e = Math.max(bodies[b + 5], bodies[b + 6]);
    sum += e;
    big = Math.max(big, e);
  }
  let cell = Math.max(2.0 * sum / N, big / 8.0);
  if (cell < 0.000001) cell = 1.0;
  const inv = 1.0 / cell, pad = cell * 0.1;
  heads.fill(-1);
  let end = 0;
  for (let i = 0; i < N; i++) {
    const b = i * FIELDS, x = bodies[b], y = bodies[b + 1], hw = bodies[b + 5], hh = bodies[b + 6];
    const cx0 = Math.floor((x - hw - pad) * inv), cx1 = Math.floor((x + hw + pad) * inv);
    const cy0 = Math.floor((y - hh - pad) * inv), cy1 = Math.floor((y + hh + pad) * inv);
    for (let cy = cy0; cy <= cy1; cy++) {
      for (let cx = cx0; cx <= cx1; cx++) {
        if (end === entries.length) {
          const old = entries;
          entries = new Int32Array(2 * end);
          entries.set(old);
        }
        const slot = bucket(cx, cy);
        entries[end] = heads[slot];
        entries[end + 1] = cx << 16 | cy & 0xffff;
        entries[end + 2] = i;
        heads[slot] = end;
        end += 4;
      }
    }
  }

  mark.fill(0);
  const qpad = 0.1 / inv;
  let last = 0;
  for (let i = 0; i < N; i++) {
    const b = i * FIELDS, x = bodies[b], y = bodies[b + 1], hw = bodies[b + 5], hh = bodies[b + 6];
    const cx0 = Math.floor((x - hw - qpad) * inv), cx1 = Math.floor((x + hw + qpad) * inv);
    const cy0 = Math.floor((y - hh - qpad) * inv), cy1 = Math.floor((y + hh + qpad) * inv);
    let count = 0;
    for (let cy = cy0; cy <= cy1; cy++) {
      for (let cx = cx0; cx <= cx1; cx++) {
        const key = cx << 16 | cy & 0xffff;
        // The bodies of a bucket come from the last to the first: those after i stand in front.
        for (let e = heads[bucket(cx, cy)]; e >= 0; e = entries[e]) {
          const j = entries[e + 2];
          if (j <= i) break;
          if (entries[e + 1] === key && mark[j] !== i + 1) {
            mark[j] = i + 1;
            // Put in order at once: the lists are short.
            let at = count++;
            for (; at > 0 && cands[at - 1] > j; at--) cands[at] = cands[at - 1];
            cands[at] = j;
          }
        }
      }
    }
    for (let k = 0; k < count; k++) last += solvePair(b, cands[k] * FIELDS);
  }
  return last;
}

for (let k = 0; k < FLOOR_TILES; k++) add(1.0 + 2.0 * k, -1.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1);
for (let k = 0; k < WALL_TILES; k++) add(-1.0, 1.0 + 2.0 * k, 0.0, 0.0, 0.0, 1.0, 1.0, 1);
for (let k = 0; k < WALL_TILES; k++) add(122.0, 1.0 + 2.0 * k, 0.0, 0.0, 0.0, 1.0, 1.0, 1);
for (let i = 0; i < N_DYN; i++) {
  const col = i % COLS, row = Math.floor(i / COLS);
  const kind = draw(3);
  const sw = 0.35 + draw(400001) * 0.000001;
  const sh = 0.35 + draw(400001) * 0.000001;
  const mass = 1.0 + draw(4);
  const jx = (draw(600001) - 300000) * 0.000001;
  const jy = (draw(600001) - 300000) * 0.000001;
  const vx = (draw(8000001) - 4000000) * 0.000001;
  const vy = (draw(8000001) - 4000000) * 0.000001;
  const x = 0.75 + col * 1.2 + jx;
  const y = 1.75 + row * 1.2 + jy;
  if (kind === 0) add(x, y, vx, vy, mass, sw, sh, 1);
  else add(x, y, vx, vy, mass, sw, sw, 0);
}

let cs = 0;
const DT = 1.0 / 60.0;
for (let s = 0; s < STEPS; s++) {
  for (let b = 0; b < N * FIELDS; b += FIELDS) {
    if (bodies[b + 4] > 0.0) {
      bodies[b + 3] += -9.81 * DT;
      bodies[b] += bodies[b + 2] * DT;
      bodies[b + 1] += bodies[b + 3] * DT;
    }
  }
  let last = 0;
  for (let it = 0; it < ITERS; it++) last = solveGrid();
  cs += last * (s + 1);
}

let h = 0, ke = 0.0;
for (let b = 0; b < N * FIELDS; b += FIELDS) {
  for (let f = b; f < b + 4; f++) h = (h * 131 + (Math.floor(bodies[f] * 1000.0) % MOD + MOD) % MOD) % MOD;
  const vx = bodies[b + 2], vy = bodies[b + 3], im = bodies[b + 4];
  if (im > 0.0) ke += 0.5 * (vx * vx + vy * vy) / im;
}
cs += h + Math.floor(ke * 10.0);
console.log(`CHECKSUM=${cs}`);
