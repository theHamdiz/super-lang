/* 01_nbody — 64 bodies × 500 steps, soft gravity, SoA */
const N = 64;
const STEPS = 500;
const DT = 0.001;
const SOFT = 0.01;

let rng = 12648430;
function nextF() {
  rng = (Math.imul(rng, 1103515245) + 12345) & 0x7fffffff;
  return rng / 2147483648.0;
}

const x = new Float64Array(N);
const y = new Float64Array(N);
const vx = new Float64Array(N);
const vy = new Float64Array(N);
const m = new Float64Array(N);

function step() {
  for (let i = 0; i < N; i++) {
    const xi = x[i];
    const yi = y[i];
    let ax = 0.0;
    let ay = 0.0;
    // For j = i both differences are 0 and nothing is added.
    for (let j = 0; j < N; j++) {
      const dx = x[j] - xi;
      const dy = y[j] - yi;
      const d2 = dx * dx + dy * dy + SOFT;
      const f = m[j] / (d2 * Math.sqrt(d2));
      ax += dx * f;
      ay += dy * f;
    }
    vx[i] += ax * DT;
    vy[i] += ay * DT;
  }
  for (let i = 0; i < N; i++) {
    x[i] += vx[i] * DT;
    y[i] += vy[i] * DT;
  }
}

for (let i = 0; i < N; i++) {
  x[i] = nextF() * 2.0 - 1.0;
  y[i] = nextF() * 2.0 - 1.0;
  vx[i] = (nextF() - 0.5) * 0.01;
  vy[i] = (nextF() - 0.5) * 0.01;
  m[i] = 0.5 + nextF();
}
for (let s = 0; s < STEPS; s++) step();

let cs = 0;
for (let i = 0; i < N; i++) {
  cs += Math.floor(x[i] * 1000.0) + Math.floor(y[i] * 1000.0) + Math.floor(vx[i] * 1e6);
}
console.log(`CHECKSUM=${cs}`);
