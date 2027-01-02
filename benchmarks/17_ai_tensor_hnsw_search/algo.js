/* 17_ai_tensor_hnsw_search - fixed-point (Q10) transformer blocks (causal attention, softmax,
   ReLU FFN, RMS norm) on 12 sequences, then brute-force top-10 cosine search over 4096 unit
   vectors of dim 32 using the pooled embeddings as queries. Integer-only => bit-exact everywhere. */
const MOD = 1000000007;
const BIAS = 2 ** 40;
const P = 2 ** 31 - 1;
const D = 32, T = 16, FF = 64, LAYERS = 2, SEQS = 12, NV = 4096, K = 10;
const { floor, imul, sqrt } = Math;

let rng = 17017;

// Fills `out` with numbers from -half to half.
// The product modulo P: the bits above the 31st count once more from below.
function draw(out, half) {
  const span = 2 * half + 1;
  let s = rng;
  for (let i = 0; i < out.length; i++) {
    const high = ((s * 48271) / 2 ** 31) | 0;
    s = (imul(s, 48271) & P) - P + high;
    if (s < 0) s += P;
    out[i] = (s % span) - half;
  }
  rng = s;
  return out;
}

// exact, as a double holds every n here
const isqrt = (n) => floor(sqrt(n));
const idiv = (a, b) => (a / b) | 0;

// exp(-f/1024) in Q10 for f in [0,1024] via 6-term Taylor series
function expFrac(f) {
  let term = 1024, sum = 1024;
  for (let k = 1; k <= 6; k++) {
    term = idiv((term * f) >> 10, k);
    sum += k & 1 ? -term : term;
  }
  return sum < 0 ? 0 : sum;
}

const E1 = expFrac(1024);

// exp(-a/1024) in Q10 for a >= 0
function expQ(a) {
  const n = a >> 10;
  if (n >= 16) return 0;
  let r = expFrac(a & 1023);
  for (let i = 0; i < n; i++) r = (r * E1) >> 10;
  return r;
}

// y = x * w >> 10, four columns of the result at a time
function matmul(x, w, y, din, dout) {
  for (let t = 0; t < T; t++) {
    for (let o = 0; o < dout; o += 4) {
      let s0 = 0, s1 = 0, s2 = 0, s3 = 0;
      for (let i = t * din, j = o; j < din * dout; i++, j += dout) {
        const v = x[i];
        s0 = (s0 + imul(v, w[j])) | 0;
        s1 = (s1 + imul(v, w[j + 1])) | 0;
        s2 = (s2 + imul(v, w[j + 2])) | 0;
        s3 = (s3 + imul(v, w[j + 3])) | 0;
      }
      const to = t * dout + o;
      y[to] = s0 >> 10;
      y[to + 1] = s1 >> 10;
      y[to + 2] = s2 >> 10;
      y[to + 3] = s3 >> 10;
    }
  }
  return y;
}

// The product of the vectors of length D at `i` in a and at `j` in b.
function dot(a, i, b, j) {
  let s0 = 0, s1 = 0, s2 = 0, s3 = 0;
  for (const end = i + D; i < end; i += 4, j += 4) {
    s0 = (s0 + imul(a[i], b[j])) | 0;
    s1 = (s1 + imul(a[i + 1], b[j + 1])) | 0;
    s2 = (s2 + imul(a[i + 2], b[j + 2])) | 0;
    s3 = (s3 + imul(a[i + 3], b[j + 3])) | 0;
  }
  return (s0 + s1 + s2 + s3) | 0;
}

function addNorm(h, o) {
  for (let i = 0; i < T * D; i++) h[i] += o[i];
  for (let t = 0; t < T * D; t += D) {
    let ss = 0;  // may need more than 32 bits
    for (let d = t; d < t + D; d++) ss += h[d] * h[d];
    const inv = idiv(1 << 20, isqrt(floor(ss / D)) + 1);
    for (let d = t; d < t + D; d++) h[d] = floor((h[d] * inv) / 1024);
  }
}

const square = () => new Int32Array(T * D);
const q = square(), k = square(), v = square(), at = square(), o = square();
const f = new Int32Array(T * FF);
const sc = new Int32Array(T);

function attention() {
  for (let t = 0; t < T; t++) {
    let top = -(2 ** 31), sum = 0;
    for (let j = 0; j <= t; j++) {
      const s = dot(q, t * D, k, j * D) >> 13;
      sc[j] = s;
      if (s > top) top = s;
    }
    for (let j = 0; j <= t; j++) {
      sc[j] = expQ(top - sc[j]);
      sum += sc[j];
    }
    for (let j = 0; j <= t; j++) sc[j] = idiv(sc[j] * 1024, sum);
    for (let d = 0; d < D; d++) {
      let s = 0;
      for (let j = 0; j <= t; j++) s = (s + imul(sc[j], v[j * D + d])) | 0;
      at[t * D + d] = s >> 10;
    }
  }
}

function block([wq, wk, wv, wo, w1, w2], h) {
  matmul(h, wq, q, D, D);
  matmul(h, wk, k, D, D);
  matmul(h, wv, v, D, D);
  attention();
  addNorm(h, matmul(at, wo, o, D, D));
  matmul(h, w1, f, D, FF);
  for (let i = 0; i < T * FF; i++) if (f[i] < 0) f[i] = 0;
  addNorm(h, matmul(f, w2, o, FF, D));
}

// Divides the vector of length D at `i` by its length.
function normalize(a, i) {
  const inv = idiv(1 << 20, isqrt(dot(a, i, a, i)) + 1);
  for (const end = i + D; i < end; i++) a[i] = (a[i] * inv) >> 10;
}

let cs = 0;
const fold = (x) => {
  cs = (cs * 131 + x + BIAS) % MOD;
};

const topS = new Int32Array(K), topI = new Int32Array(K);
function search(query, db) {
  topS.fill(-(2 ** 31));
  for (let i = 0; i < NV; i++) {
    const score = dot(query, 0, db, i * D);
    if (score <= topS[K - 1]) continue;
    let p = K - 1;
    for (; p > 0 && topS[p - 1] < score; p--) {
      topS[p] = topS[p - 1];
      topI[p] = topI[p - 1];
    }
    topS[p] = score;
    topI[p] = i;
  }
}

const weights = (n) => draw(new Int32Array(n), 128);
const layers = Array.from({ length: LAYERS }, () => [D * D, D * D, D * D, D * D, D * FF, FF * D].map(weights));
const db = draw(new Int32Array(NV * D), 1024);
for (let i = 0; i < NV; i++) normalize(db, i * D);
const h = square(), query = new Int32Array(D);
for (let s = 0; s < SEQS; s++) {
  draw(h, 1024);
  for (const layer of layers) block(layer, h);
  for (let d = 0; d < D; d++) {
    let sum = 0;
    for (let t = 0; t < T; t++) sum += h[t * D + d];
    query[d] = sum >> 4;
    fold(query[d]);
  }
  normalize(query, 0);
  search(query, db);
  for (let j = 0; j < K; j++) {
    fold(topI[j]);
    fold(topS[j]);
  }
}
console.log(`CHECKSUM=${cs}`);
