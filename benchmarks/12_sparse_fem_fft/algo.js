// 12_sparse_fem_fft - 128x128 reaction-Poisson CSR, Jacobi-PCG x20, 2D FFT low-pass bank
const G = 128;
const N = G * G;
const ITERS = 20;

// Every matrix entry is a multiple of 1/4, so 32 bits hold it exactly; a column number fits 16 bits.
const indptr = new Int32Array(N + 1);
const indices = new Uint16Array(5 * N);
const values = new Float32Array(5 * N);
const diag = new Float32Array(N);

function buildSystem() {
  let nz = 0;
  const entry = (col, v) => {
    indices[nz] = col;
    values[nz++] = v;
  };
  for (let i = 0; i < N; i++) {
    const col = i % G;
    diag[i] = 4.0 + ((i * 37) % 11) * 0.25;
    if (i >= G) entry(i - G, -1.0);
    if (col > 0) entry(i - 1, -1.0);
    entry(i, diag[i]);
    if (col < G - 1) entry(i + 1, -1.0);
    if (i < N - G) entry(i + G, -1.0);
    indptr[i + 1] = nz;
  }
}

function matvec(x, out) {
  let k = 0;
  for (let r = 0; r < N; r++) {
    const end = indptr[r + 1];
    let s = 0.0;
    for (; k < end; k++) s += values[k] * x[indices[k]];
    out[r] = s;
  }
}

// Sums in four parts, so that the additions do not wait for each other.
function dot(a, b) {
  let s0 = 0.0, s1 = 0.0, s2 = 0.0, s3 = 0.0;
  for (let i = 0; i < N; i += 4) {
    s0 += a[i] * b[i];
    s1 += a[i + 1] * b[i + 1];
    s2 += a[i + 2] * b[i + 2];
    s3 += a[i + 3] * b[i + 3];
  }
  return s0 + s1 + (s2 + s3);
}

// A step along `p`: moves the solution and the residual `r`; `ap` becomes the preconditioned residual.
function advance(x, r, p, ap, alpha) {
  for (let i = 0; i < N; i++) {
    x[i] += alpha * p[i];
    const rest = r[i] - alpha * ap[i];
    r[i] = rest;
    ap[i] = rest / diag[i];
  }
}

function turn(p, z, beta) {
  for (let i = 0; i < N; i++) p[i] = z[i] + beta * p[i];
}

// Solves A x = r from x = 0; r becomes the residual. `ap` holds A p, then the preconditioned residual z.
function pcg(x, r, p, ap) {
  for (let i = 0; i < N; i++) p[i] = ap[i] = r[i] / diag[i];
  let rz = dot(r, ap);
  for (let it = 0; it < ITERS; it++) {
    matvec(p, ap);
    advance(x, r, p, ap, rz / dot(p, ap));
    const rzNew = dot(r, ap);
    turn(p, ap, rzNew / rz);
    rz = rzNew;
  }
  return dot(r, r);
}

const BITREV = new Uint8Array(G);
for (let i = 1; i < G; i++) BITREV[i] = (BITREV[i >> 1] >> 1) | (i & 1 ? G / 2 : 0);

// Two levels of the radix-2 FFT at once on four whole lines, `half` numbers apart, the first one at `a`:
// the turn of the first level is (ur, ui), that of the second (wr, wi), and a quarter turn more.
function butterflies(re, im, a, half, ur, ui, wr, wi) {
  for (const end = a + G; a < end; a++) {
    const b = a + half, c = b + half, d = c + half;
    const br = re[b] * ur - im[b] * ui, bi = re[b] * ui + im[b] * ur;
    const dr = re[d] * ur - im[d] * ui, di = re[d] * ui + im[d] * ur;
    const er = re[a] + br, ei = im[a] + bi, fr = re[a] - br, fi = im[a] - bi;
    const gr = re[c] + dr, gi = im[c] + di, hr = re[c] - dr, hi = im[c] - di;
    const tr = gr * wr - gi * wi, ti = gr * wi + gi * wr;
    const sr = hr * wi + hi * wr, si = hi * wi - hr * wr;
    re[a] = er + tr;
    im[a] = ei + ti;
    re[b] = fr + sr;
    im[b] = fi + si;
    re[c] = er - tr;
    im[c] = ei - ti;
    re[d] = fr - sr;
    im[d] = fi - si;
  }
}

// Transforms every line of a square and turns the square over: the lines of the result are the columns.
function fftLines(re, im, outRe, outIm) {
  for (let i = 0; i < N; i += 2 * G) {
    for (let from = BITREV[i / G], to = i; from < N; from += G, to++) {
      const next = from + G / 2;  // the partner of a line on the first level, where nothing is turned
      outRe[to] = re[from] + re[next];
      outIm[to] = im[from] + im[next];
      outRe[to + G] = re[from] - re[next];
      outIm[to + G] = im[from] - im[next];
    }
  }
  for (let half = 2; half < G; half *= 4) {
    for (let k = 0; k < half; k++) {
      const u = (-Math.PI * k) / half, w = u / 2;
      const ur = Math.cos(u), ui = Math.sin(u), wr = Math.cos(w), wi = Math.sin(w);
      for (let a = k; a < G; a += 4 * half) butterflies(outRe, outIm, a * G, half * G, ur, ui, wr, wi);
    }
  }
}

const square = () => new Float64Array(N);
const x = square(), r = square(), p = square(), ap = square();
for (let i = 0; i < N; i++) r[i] = (((i * 7 + (i >> 7) * 13) % 17) - 8) / 8.0;
buildSystem();
const res = Math.sqrt(pcg(x, r, p, ap));
const norm = Math.sqrt(dot(x, x));

// The solver is done: its vectors take the spectrum of x, and the parts of every filtered copy.
r.fill(0.0);
fftLines(x, r, p, ap);
fftLines(p, ap, x, r);
const tre = square(), tim = square();
let energy = 0.0, corner = 0.0;
for (const cut of [64, 256, 1024]) {
  for (let k = 0; k < N; k++) {
    const ky = k >> 7, kx = k % G;
    const fy = Math.min(ky, G - ky), fx = Math.min(kx, G - kx);
    const scale = fx * fx + fy * fy > cut ? 0.0 : 1.0 / N;
    p[k] = x[k] * scale;
    ap[k] = r[k] * scale;
  }
  // With the parts exchanged it is the inverse transform.
  fftLines(ap, p, tim, tre);
  fftLines(tim, tre, ap, p);
  energy += dot(p, p);
  corner += p[0] + p[N / 2 + G / 2] + p[N - 1];
}

const cs = Math.floor(norm * 1000000.0) + Math.floor(energy * 1000.0) +
  Math.floor(corner * 1000000.0) + Math.floor(res * 1000000000.0);
console.log(`CHECKSUM=${cs}`);
