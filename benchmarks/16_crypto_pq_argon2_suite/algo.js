/* 16_crypto_pq_argon2_suite — Argon2id-like KDF (m=8KiB t=2 p=1) x32, SHA-256 Merkle of tags,
   toy lattice negacyclic NTT poly-mul (q=12289, n=256) */
const MOD = 1000000007;
const NH = 32, BW = 64, NB = 32, PASSES = 2;
const Q = 12289, N = 256, PAIRS = 6;

let rng = 16001;
const nextRand = () => (rng = (rng * 48271) % 2147483647);

const sha256 = Bun.SHA256.hash;
const rot32 = (x, r) => (x >>> r) | (x << (32 - r));
const blamka = (x, y) => (x + y + 2 * Math.imul(x & 0xffff, y & 0xffff)) | 0;

// The memory of the KDF: NB blocks of BW words, one after the other.
const memory = new Int32Array(NB * BW);
const mixed = new Int32Array(BW);

function gMix(z, ia, ib, ic, id) {
  let a = z[ia], b = z[ib], c = z[ic], d = z[id];
  a = blamka(a, b);
  d = rot32(d ^ a, 16);
  c = blamka(c, d);
  b = rot32(b ^ c, 12);
  a = blamka(a, b);
  d = rot32(d ^ a, 8);
  c = blamka(c, d);
  b = rot32(b ^ c, 7);
  z[ia] = a;
  z[ib] = b;
  z[ic] = c;
  z[id] = d;
}

function pRound(z, base, s) {
  gMix(z, base, base + 2 * s, base + 4 * s, base + 6 * s);
  gMix(z, base + s, base + 3 * s, base + 5 * s, base + 7 * s);
  gMix(z, base, base + 3 * s, base + 4 * s, base + 7 * s);
  gMix(z, base + s, base + 2 * s, base + 5 * s, base + 6 * s);
}

/** Mix the blocks at `x` and `y` and add the result to the one at `out`. */
function compress(m, x, y, out) {
  for (let i = 0; i < BW; i++) mixed[i] = m[x + i] ^ m[y + i];
  for (let i = 0; i < BW; i++) m[out + i] ^= mixed[i];
  for (let row = 0; row < BW; row += 8) pRound(mixed, row, 1);
  for (let col = 0; col < 8; col++) pRound(mixed, col, 8);
  for (let i = 0; i < BW; i++) m[out + i] ^= mixed[i];
}

/** Block j is a hash that a lagged generator stretches. */
function initBlock(h0, j) {
  h0[32] = j;
  const d = new DataView(sha256(h0).buffer), w = memory.subarray(j * BW, (j + 1) * BW);
  for (let k = 0; k < 8; k++) w[k] = d.getInt32(4 * k);
  for (let k = 8; k < BW; k++) w[k] = w[k - 8] + (w[k - 3] & 0xffff) * 40503 + (w[k - 1] >>> 16) * 69069;
}

/** The number of the block that `idx` is mixed with. */
function reference(pass, idx, prev) {
  const early = pass === 0 && idx < NB / 2;
  const r = early ? (((pass * 131 + idx) * 40503 + 12345) * 69069) % 4294967296 : memory[prev];
  const x = (r >>> 16) ** 2 / 65536;
  const area = pass === 0 ? idx - 1 : NB - 2;
  const back = area - 1 - Math.floor((area * Math.floor(x)) / 65536);
  return pass === 0 ? back : (idx + 1 + back) % NB;
}

function argon2Like(idxPw, tag) {
  const msg = new Uint8Array(36);
  msg.set([idxPw, (NB * 256) / 1024, PASSES, 1]);
  for (let i = 4; i < 36; i++) msg[i] = nextRand();
  const h0 = new Uint8Array(33);
  sha256(msg, h0.subarray(0, 32));
  memory.fill(0);
  initBlock(h0, 0);
  initBlock(h0, 1);
  for (let pass = 0; pass < PASSES; pass++) {
    for (let idx = pass === 0 ? 2 : 0; idx < NB; idx++) {
      const prev = ((idx + NB - 1) % NB) * BW;
      compress(memory, prev, reference(pass, idx, prev) * BW, idx * BW);
    }
  }
  sha256(Buffer.from(memory.buffer.slice(-4 * BW)).swap32(), tag);
}

function powMod(b, e) {
  let r = 1;
  for (; e > 0; e >>= 1) {
    if (e & 1) r = (r * b) % Q;
    b = (b * b) % Q;
  }
  return r;
}

function ntt(a, w) {
  for (let i = 1, j = 0; i < N; i++) {
    let bit = N >> 1;
    for (; j & bit; bit >>= 1) j ^= bit;
    j ^= bit;
    if (i < j) [a[i], a[j]] = [a[j], a[i]];
  }
  for (let len = 2; len <= N; len <<= 1) {
    const wl = powMod(w, N / len), half = len >> 1;
    // All butterflies with the same factor, so that each factor is worked out once.
    let wn = 1;
    for (let j = 0; j < half; j++) {
      for (let i = j; i < N; i += len) {
        const u = a[i], v = (a[i + half] * wn) % Q;
        a[i] = u + v >= Q ? u + v - Q : u + v;
        a[i + half] = u >= v ? u - v : u - v + Q;
      }
      wn = (wn * wl) % Q;
    }
  }
}

function polymul(a0, b0, psi) {
  const psiInv = powMod(psi, Q - 2), omega = (psi * psi) % Q;
  const a = new Int32Array(N), b = new Int32Array(N);
  let p = 1;
  for (let i = 0; i < N; i++) {
    a[i] = (a0[i] * p) % Q;
    b[i] = (b0[i] * p) % Q;
    p = (p * psi) % Q;
  }
  ntt(a, omega);
  ntt(b, omega);
  for (let i = 0; i < N; i++) a[i] = (a[i] * b[i]) % Q;
  ntt(a, powMod(omega, Q - 2));
  p = powMod(N, Q - 2);
  for (let i = 0; i < N; i++) {
    a[i] = (a[i] * p) % Q;
    p = (p * psiInv) % Q;
  }
  return a;
}

/** x^N is -1, so what goes beyond x^(N-1) is taken off again; the sums stay far below 2^53. */
function schoolbook(a, b) {
  const c = new Float64Array(N);
  for (let i = 0; i < N; i++) {
    for (let j = 0; j < N - i; j++) c[i + j] += a[i] * b[j];
    for (let j = N - i; j < N; j++) c[i + j - N] -= a[i] * b[j];
  }
  return c.map((v) => ((v % Q) + Q) % Q);
}

// The tags stand one after the other, and each level of the tree is written over the one below.
const tags = new Uint8Array(32 * NH);
for (let i = 0; i < NH; i++) argon2Like(i, tags.subarray(32 * i, 32 * i + 32));
for (let n = NH / 2; n >= 1; n /= 2) {
  for (let i = 0; i < n; i++) sha256(tags.subarray(64 * i, 64 * i + 64), tags.subarray(32 * i, 32 * i + 32));
}
let cs = 0;
for (let i = 0; i < 32; i++) cs = (cs * 131 + tags[i]) % MOD;

const psi = powMod(11, (Q - 1) / (2 * N));
let ok = powMod(psi, N) === Q - 1 ? 1 : 0;
for (let pair = 0; pair < PAIRS; pair++) {
  const a = new Int32Array(N), b = new Int32Array(N);
  for (let i = 0; i < N; i++) a[i] = nextRand() % Q;
  for (let i = 0; i < N; i++) b[i] = nextRand() % Q;
  const c = polymul(a, b, psi);
  if (pair < 2 && schoolbook(a, b).some((v, i) => v !== c[i])) ok = 0;
  for (const v of c) cs = (cs * 131 + v) % MOD;
}
console.log(`CHECKSUM=${(cs * 131 + ok) % MOD}`);
