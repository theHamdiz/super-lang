/* 16_crypto_pq_argon2_suite — Argon2id-like KDF (m=8KiB t=2 p=1) x32, SHA-256 Merkle of tags,
   toy lattice negacyclic NTT poly-mul (q=12289, n=256). */
#include <immintrin.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#define MOD 1000000007
#define NH 32
#define BW 64     /* words per block (256 B) */
#define NB 32     /* blocks: 32 * 256 B = 8 KiB */
#define PASSES 2
#define Q 12289
#define N 256
#define PAIRS 6

static uint64_t rng = 16001;
static uint32_t next_rand(void) { return (uint32_t)(rng = rng * 48271 % 2147483647); }

static const _Alignas(16) uint32_t K[64] = {
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2};

/* SHA-256 with the instructions of the processor, which keep the state as two vectors. */
typedef struct { __m128i abef, cdgh; } State;

static void compress(State *s, const uint8_t block[64]) {
  const __m128i swap = _mm_set_epi64x(0x0c0d0e0f08090a0b, 0x0405060700010203);
  __m128i w[4], abef = s->abef, cdgh = s->cdgh;
  for (int i = 0; i < 4; i++) w[i] = _mm_shuffle_epi8(_mm_loadu_si128((const __m128i *)block + i), swap);
  for (int i = 0; i < 16; i++) {
    __m128i now = w[i & 3], last = w[(i + 3) & 3], wk = _mm_add_epi32(now, _mm_load_si128((const __m128i *)K + i));
    cdgh = _mm_sha256rnds2_epu32(cdgh, abef, wk);
    abef = _mm_sha256rnds2_epu32(abef, cdgh, _mm_shuffle_epi32(wk, 0x0e));
    __m128i sum = _mm_add_epi32(_mm_sha256msg1_epu32(now, w[(i + 1) & 3]), _mm_alignr_epi8(last, w[(i + 2) & 3], 4));
    w[i & 3] = _mm_sha256msg2_epu32(sum, last);
  }
  s->abef = _mm_add_epi32(s->abef, abef);
  s->cdgh = _mm_add_epi32(s->cdgh, cdgh);
}

/* The digest is written last, so it may overwrite the message. */
static void sha256(const uint8_t *msg, size_t len, uint8_t out[32]) {
  State s = {_mm_set_epi32(0x6a09e667, (int)0xbb67ae85, 0x510e527f, (int)0x9b05688c),
             _mm_set_epi32(0x3c6ef372, (int)0xa54ff53a, 0x1f83d9ab, 0x5be0cd19)};
  uint64_t bits = __builtin_bswap64(len * 8);
  for (; len >= 64; msg += 64, len -= 64) compress(&s, msg);
  uint8_t tail[64] = {0}; /* no message here leaves more than 55 bytes over */
  memcpy(tail, msg, len);
  tail[len] = 0x80;
  memcpy(tail + 56, &bits, 8);
  compress(&s, tail);
  const __m128i swap = _mm_set_epi64x(0x08090a0b0c0d0e0f, 0x0001020304050607);
  _mm_storeu_si128((__m128i *)out, _mm_shuffle_epi8(_mm_unpackhi_epi64(s.abef, s.cdgh), swap));
  _mm_storeu_si128((__m128i *)(out + 16), _mm_shuffle_epi8(_mm_unpacklo_epi64(s.abef, s.cdgh), swap));
}

/* ---- Argon2id-like block function (BlaMka G over 32-bit words) ---- */
typedef uint32_t Row __attribute__((vector_size(32))); /* the 8 words of a row, or one word of 8 columns */
typedef union { Row row[8]; uint32_t w[BW]; } Block;

static inline Row rot(Row x, int r) { return x >> r | x << (32 - r); }
static inline Row blamka(Row x, Row y) { return x + y + 2 * (x & 0xFFFF) * (y & 0xFFFF); }

static inline void g_mix(Row *z, int ia, int ib, int ic, int id) {
  Row a = z[ia], b = z[ib], c = z[ic], d = z[id];
  a = blamka(a, b); d = rot(d ^ a, 16);
  c = blamka(c, d); b = rot(b ^ c, 12);
  a = blamka(a, b); d = rot(d ^ a, 8);
  c = blamka(c, d); b = rot(b ^ c, 7);
  z[ia] = a; z[ib] = b; z[ic] = c; z[id] = d;
}

/* Mixes the 8 columns side by side. */
static inline void mix_columns(Row *z) {
  g_mix(z, 0, 2, 4, 6);
  g_mix(z, 1, 3, 5, 7);
  g_mix(z, 0, 3, 4, 7);
  g_mix(z, 1, 2, 5, 6);
}

/* Turns the block over its diagonal: three rounds that interleave the halves of rows i and i + 4. */
static inline void transpose(Row *z) {
  const Row low = {0, 8, 1, 9, 2, 10, 3, 11}, high = {4, 12, 5, 13, 6, 14, 7, 15};
  for (int round = 0; round < 3; round++) {
    Row t[8];
    for (int i = 0; i < 4; i++) {
      t[2 * i] = __builtin_shuffle(z[i], z[i + 4], low);
      t[2 * i + 1] = __builtin_shuffle(z[i], z[i + 4], high);
    }
    memcpy(z, t, sizeof t);
  }
}

/* The rows are mixed as the columns of the turned block. */
static void fill(const Block *x, const Block *y, Block *out, int first) {
  Row r[8], z[8];
  for (int i = 0; i < 8; i++) z[i] = r[i] = x->row[i] ^ y->row[i];
  transpose(z);
  mix_columns(z);
  transpose(z);
  mix_columns(z);
  for (int i = 0; i < 8; i++) out->row[i] = (first ? z[i] : out->row[i] ^ z[i]) ^ r[i];
}

static void init_block(const uint8_t h0[32], int j, uint32_t *w) {
  uint8_t msg[33];
  memcpy(msg, h0, 32);
  msg[32] = (uint8_t)j;
  sha256(msg, 33, (uint8_t *)w);
  for (int k = 0; k < 8; k++) w[k] = __builtin_bswap32(w[k]);
  for (int k = 8; k < BW; k++) w[k] = w[k - 8] + (w[k - 3] & 0xFFFF) * 40503 + (w[k - 1] >> 16) * 69069;
}

static void argon2_like(int idx_pw, uint8_t tag[32]) {
  uint8_t msg[36] = {(uint8_t)idx_pw, NB * 256 / 1024, PASSES, 1}, h0[32];
  for (int i = 4; i < 36; i++) msg[i] = (uint8_t)next_rand();
  sha256(msg, 36, h0);
  static Block b[NB];
  init_block(h0, 0, b[0].w);
  init_block(h0, 1, b[1].w);
  for (int pass = 0; pass < PASSES; pass++) {
    for (int idx = pass == 0 ? 2 : 0; idx < NB; idx++) {
      const Block *prev = &b[(idx + NB - 1) % NB];
      uint32_t r = prev->w[0];
      if (pass == 0 && idx < NB / 2) r = ((uint32_t)(pass * 131 + idx) * 40503 + 12345) * 69069;
      uint32_t r16 = r >> 16, x = (r16 * r16) >> 16;
      uint32_t area = pass == 0 ? (uint32_t)idx - 1 : NB - 2;
      uint32_t ref = area - 1 - ((area * x) >> 16);
      if (pass > 0) ref = ((uint32_t)idx + 1 + ref) % NB;
      fill(prev, &b[ref], &b[idx], pass == 0);
    }
  }
  Block *last = &b[NB - 1];
  for (int i = 0; i < BW; i++) last->w[i] = __builtin_bswap32(last->w[i]);
  sha256((const uint8_t *)last, sizeof *last, tag);
}

/* ---- toy lattice: negacyclic NTT over Z_12289[x]/(x^256+1); a product of two residues fits 32 bits ---- */
static uint32_t pw_mod(uint32_t b, uint32_t e) {
  uint32_t r = 1;
  for (; e; e >>= 1) {
    if (e & 1) r = r * b % Q;
    b = b * b % Q;
  }
  return r;
}

/* v[i] = first * w^i */
static void powers(uint32_t *v, int n, uint32_t first, uint32_t w) {
  for (int i = 0; i < n; i++) { v[i] = first; first = first * w % Q; }
}

/* The powers of w that the stage with butterflies of width `half` needs stand from roots[half] on. */
static void set_roots(uint32_t roots[N], uint32_t w) {
  for (int half = N / 2; half; half /= 2, w = w * w % Q) powers(roots + half, half, 1, w);
}

static void ntt(uint32_t *a, const uint32_t *roots) {
  for (int i = 1, j = 0; i < N; i++) {
    int bit = N >> 1;
    for (; j & bit; bit >>= 1) j ^= bit;
    j ^= bit;
    if (i < j) { uint32_t t = a[i]; a[i] = a[j]; a[j] = t; }
  }
  for (int half = 1; half < N; half *= 2)
    for (int i = 0; i < N; i += 2 * half)
      for (int j = i; j < i + half; j++) {
        uint32_t u = a[j], v = a[j + half] * roots[half + j - i] % Q;
        uint32_t sum = u + v, diff = u + Q - v;
        a[j] = sum < Q ? sum : sum - Q;
        a[j + half] = diff < Q ? diff : diff - Q;
      }
}

static uint32_t twist[N], untwist[N], roots[N], inv_roots[N]; /* psi^i, psi^-i / N, and those of the NTTs */

static void polymul(const uint32_t *a0, const uint32_t *b0, uint32_t *c) {
  uint32_t a[N], b[N];
  for (int i = 0; i < N; i++) { a[i] = a0[i] * twist[i] % Q; b[i] = b0[i] * twist[i] % Q; }
  ntt(a, roots);
  ntt(b, roots);
  for (int i = 0; i < N; i++) c[i] = a[i] * b[i] % Q;
  ntt(c, inv_roots);
  for (int i = 0; i < N; i++) c[i] = c[i] * untwist[i] % Q;
}

/* x^N = -1, so the upper half of the plain product is taken off the lower one. All sums fit into 37 bits. */
static void schoolbook(const uint32_t *a, const uint32_t *b, uint32_t *c) {
  int64_t full[2 * N] = {0};
  for (int i = 0; i < N; i++)
    for (int j = 0; j < N; j++) full[i + j] += (int64_t)((uint64_t)a[i] * b[j]);
  for (int i = 0; i < N; i++) c[i] = (uint32_t)(((full[i] - full[i + N]) % Q + Q) % Q);
}

int main(void) {
  uint64_t cs = 0;
  uint8_t level[NH * 32]; /* the hashes of a level, one after the other */
  for (int i = 0; i < NH; i++) argon2_like(i, level + 32 * i);
  for (int n = NH / 2; n; n /= 2)
    for (int i = 0; i < n; i++) sha256(level + 64 * i, 64, level + 32 * i);
  for (int i = 0; i < 32; i++) cs = (cs * 131 + level[i]) % MOD;

  uint32_t psi = pw_mod(11, (Q - 1) / (2 * N)), psi_inv = pw_mod(psi, Q - 2);
  powers(twist, N, 1, psi);
  powers(untwist, N, pw_mod(N, Q - 2), psi_inv);
  set_roots(roots, psi * psi % Q);
  set_roots(inv_roots, psi_inv * psi_inv % Q);
  int ok = pw_mod(psi, N) == Q - 1;
  uint32_t a[N], b[N], c[N], ref[N];
  for (int pr = 0; pr < PAIRS; pr++) {
    for (int i = 0; i < N; i++) a[i] = next_rand() % Q;
    for (int i = 0; i < N; i++) b[i] = next_rand() % Q;
    polymul(a, b, c);
    if (pr < 2) {
      schoolbook(a, b, ref);
      ok &= memcmp(ref, c, sizeof c) == 0;
    }
    for (int i = 0; i < N; i++) cs = (cs * 131 + c[i]) % MOD;
  }
  printf("CHECKSUM=%llu\n", (unsigned long long)((cs * 131 + (uint64_t)ok) % MOD));
  return 0;
}
