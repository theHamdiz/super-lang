// 11_symbolic_autodiff_ode — 20k random expressions: simplify + forward dual AD,
// then dual-RK4 sensitivities of a stiff-ish ODE
const OP_CONST = 0, OP_VAR = 1, OP_ADD = 2, OP_SUB = 3, OP_MUL = 4, OP_NEG = 5, OP_SIN = 6;
const EXPRS = 20000, POINTS = 7, TRAJ = 1024, STEPS = 1000, MAXN = 64;
const LEAF = [0.0, 1.0, 2.0, 0.5, -1.0];

let rng = 20240611;
// Low 31 bits of rng * 1103515245 + 12345 (wraps like the 64-bit LCG mod 2^31).
function lcg() {
  rng = (Math.imul(rng, 1103515245) + 12345) & 0x7fffffff;
  return rng;
}

class Tree {
  constructor() {
    this.op = new Uint8Array(MAXN);
    this.a = new Uint8Array(MAXN);
    this.b = new Uint8Array(MAXN);
    this.cv = new Float64Array(MAXN);
    this.cnt = 0;
  }
}

const KINDS = [OP_ADD, OP_ADD, OP_ADD, OP_ADD, OP_SUB, OP_MUL, OP_MUL, OP_MUL, OP_NEG, OP_SIN];

function gen(t, depth) {
  const k = (lcg() >> 8) % 10;
  if (k < 2 || depth === 0) {
    const m = (lcg() >> 8) % 8;
    return m < 3 ? push(t, OP_VAR, 0, 0, 0.0) : push(t, OP_CONST, 0, 0, LEAF[m - 3]);
  }
  const a = gen(t, depth - 1);
  const b = k < 8 ? gen(t, depth - 1) : 0;
  return push(t, KINDS[k], a, b, 0.0);
}

const isConst = (s, i, c) => s.op[i] === OP_CONST && s.cv[i] === c;

function push(s, kind, a, b, c) {
  const n = s.cnt++;
  s.op[n] = kind;
  s.a[n] = a;
  s.b[n] = b;
  s.cv[n] = c;
  return n;
}

function simpNode(s, kind, cv, l, r) {
  switch (kind) {
    case OP_CONST: return push(s, OP_CONST, 0, 0, cv);
    case OP_VAR: return push(s, OP_VAR, 0, 0, 0.0);
    case OP_ADD:
      if (isConst(s, l, 0.0)) return r;
      if (isConst(s, r, 0.0)) return l;
      if (s.op[l] === OP_CONST && s.op[r] === OP_CONST) return push(s, OP_CONST, 0, 0, s.cv[l] + s.cv[r]);
      return push(s, OP_ADD, l, r, 0.0);
    case OP_SUB:
      if (isConst(s, r, 0.0)) return l;
      if (s.op[l] === OP_CONST && s.op[r] === OP_CONST) return push(s, OP_CONST, 0, 0, s.cv[l] - s.cv[r]);
      if (l === r) return push(s, OP_CONST, 0, 0, 0.0);
      return push(s, OP_SUB, l, r, 0.0);
    case OP_MUL:
      if (isConst(s, l, 0.0) || isConst(s, r, 0.0)) return push(s, OP_CONST, 0, 0, 0.0);
      if (isConst(s, l, 1.0)) return r;
      if (isConst(s, r, 1.0)) return l;
      if (s.op[l] === OP_CONST && s.op[r] === OP_CONST) return push(s, OP_CONST, 0, 0, s.cv[l] * s.cv[r]);
      return push(s, OP_MUL, l, r, 0.0);
    case OP_NEG:
      if (s.op[l] === OP_CONST) return push(s, OP_CONST, 0, 0, -s.cv[l]);
      if (s.op[l] === OP_NEG) return s.a[l];
      return push(s, OP_NEG, l, 0, 0.0);
    default:
      if (isConst(s, l, 0.0)) return push(s, OP_CONST, 0, 0, 0.0);
      return push(s, OP_SIN, l, 0, 0.0);
  }
}

function simplify(t, s, rep) {
  s.cnt = 0;
  for (let i = 0; i < t.cnt; i++) rep[i] = simpNode(s, t.op[i], t.cv[i], rep[t.a[i]], rep[t.b[i]]);
}

// Value and derivative of every node at all the points; those of one node stand side by side.
function evalDuals(t, ev, ed) {
  for (let i = 0; i < t.cnt; i++) {
    const at = i * POINTS, end = at + POINTS, a = t.a[i] * POINTS - at, b = t.b[i] * POINTS - at;
    switch (t.op[i]) {
      case OP_CONST:
        ev.fill(t.cv[i], at, end);
        ed.fill(0.0, at, end);
        break;
      case OP_VAR:
        for (let j = at; j < end; j++) {
          ev[j] = (j - at - 3) / 4.0;
          ed[j] = 1.0;
        }
        break;
      case OP_ADD:
        for (let j = at; j < end; j++) {
          ev[j] = ev[j + a] + ev[j + b];
          ed[j] = ed[j + a] + ed[j + b];
        }
        break;
      case OP_SUB:
        for (let j = at; j < end; j++) {
          ev[j] = ev[j + a] - ev[j + b];
          ed[j] = ed[j + a] - ed[j + b];
        }
        break;
      case OP_MUL:
        for (let j = at; j < end; j++) {
          const u = ev[j + a], v = ev[j + b];
          ev[j] = u * v;
          ed[j] = u * ed[j + b] + ed[j + a] * v;
        }
        break;
      case OP_NEG:
        for (let j = at; j < end; j++) {
          ev[j] = -ev[j + a];
          ed[j] = -ed[j + a];
        }
        break;
      default:
        for (let j = at; j < end; j++) {
          const u = ev[j + a];
          ev[j] = Math.sin(u);
          ed[j] = Math.cos(u) * ed[j + a];
        }
    }
  }
}

// One step of all trajectories of y' = -lam (y - sin t) + cos(t) / 2: they share the time, and so the forcing.
function rk4Step(t, h, yv, yd) {
  const hh = 0.5 * h, h6 = h / 6.0;
  const s1 = Math.sin(t), s2 = Math.sin(t + hh), s4 = Math.sin(t + h);
  const c1 = 0.5 * Math.cos(t), c2 = 0.5 * Math.cos(t + hh), c4 = 0.5 * Math.cos(t + h);
  for (let j = 0; j < TRAJ; j++) {
    const lam = 10.0 + j * 0.25, v = yv[j], d = yd[j];
    const v1 = v - s1;
    const k1v = c1 - lam * v1, k1d = -(lam * d + v1);
    const v2 = v + k1v * hh - s2;
    const k2v = c2 - lam * v2, k2d = -(lam * (d + k1d * hh) + v2);
    const v3 = v + k2v * hh - s2;
    const k3v = c2 - lam * v3, k3d = -(lam * (d + k2d * hh) + v3);
    const v4 = v + k3v * h - s4;
    const k4v = c4 - lam * v4, k4d = -(lam * (d + k3d * h) + v4);
    yv[j] = v + (k1v + k2v * 2.0 + k3v * 2.0 + k4v) * h6;
    yd[j] = d + (k1d + k2d * 2.0 + k3d * 2.0 + k4d) * h6;
  }
}

const differs = (a, b) => Math.abs(a - b) > 0.000000001 * (1.0 + Math.abs(a));

const t = new Tree(), s = new Tree();
const rep = new Uint8Array(MAXN);
const ev = new Float64Array(MAXN * POINTS), ed = new Float64Array(MAXN * POINTS);
const sev = new Float64Array(MAXN * POINTS), sed = new Float64Array(MAXN * POINTS);
let origNodes = 0, simpNodes = 0, mismatch = 0, accV = 0.0, accD = 0.0;
for (let e = 0; e < EXPRS; e++) {
  t.cnt = 0;
  gen(t, 4);
  simplify(t, s, rep);
  origNodes += t.cnt;
  simpNodes += s.cnt;
  evalDuals(t, ev, ed);
  evalDuals(s, sev, sed);
  const root = (t.cnt - 1) * POINTS, simple = rep[t.cnt - 1] * POINTS;
  for (let p = 0; p < POINTS; p++) {
    if (differs(ev[root + p], sev[simple + p])) mismatch++;
    if (differs(ed[root + p], sed[simple + p])) mismatch++;
    accV += sev[simple + p];
    accD += sed[simple + p];
  }
}

const yv = new Float64Array(TRAJ).fill(1.0), yd = new Float64Array(TRAJ);
for (let k = 0; k < STEPS; k++) rk4Step(k * 0.002, 0.002, yv, yd);
let sumY = 0.0, sumDy = 0.0;
for (let j = 0; j < TRAJ; j++) {
  sumY += yv[j];
  sumDy += yd[j];
}

const q = Math.floor(accV * 10000.0);
const qd = Math.floor(accD * 10000.0);
const y1 = Math.floor(sumY * 1000000.0);
const y2 = Math.floor(sumDy * 1000000000.0);
const cs = origNodes + simpNodes * 7 + mismatch * 13 + q * 3 + qd * 5 + y1 * 11 + y2 * 17;
console.log(`CHECKSUM=${cs}`);
