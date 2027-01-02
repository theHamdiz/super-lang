/* 17_ai_tensor_hnsw_search — fixed-point (Q10) transformer blocks (causal attention, softmax,
   ReLU FFN, RMS norm) on 12 sequences, then brute-force top-10 cosine search over 4096 unit
   vectors of dim 32 using the pooled embeddings as queries. Integer-only => bit-exact everywhere. */
#include <math.h>
#include <stdint.h>
#include <stdio.h>

#define MOD 1000000007LL
#define BIAS (1LL << 40)
#define D 32
#define T 16
#define FF 64
#define LAYERS 2
#define SEQS 12
#define NV 4096
#define K 10
#define P 2147483647u
#define LANES 32 /* random numbers drawn side by side */

/* a * b modulo P = 2^31 - 1: the bits above the 31st count once more from below */
static inline uint32_t mulmod(uint64_t a, uint64_t b) {
  uint64_t x = a * b;
  uint32_t r = (uint32_t)((x & P) + (x >> 31));
  return r < P ? r : r - P;
}

static uint32_t rng[LANES], jump = 1; /* the next LANES numbers, and the factor that leads to those after them */
static void seed(uint32_t s) {
  for (int l = 0; l < LANES; l++) {
    rng[l] = s = mulmod(s, 48271);
    jump = mulmod(jump, 48271);
  }
}

/* n numbers from -half to half */
static inline void draw(int16_t *out, int n, int half) {
  for (int i = 0; i < n; i += LANES)
    for (int l = 0; l < LANES; l++) {
      out[i + l] = (int16_t)((int)(rng[l] % (uint32_t)(2 * half + 1)) - half);
      rng[l] = mulmod(rng[l], jump);
    }
}

/* exact, as a double holds every n here */
static int32_t isqrt(int64_t n) { return (int32_t)sqrt((double)n); }

/* exp(-f/1024) in Q10 for f in [0,1024] via 6-term Taylor series */
static inline int32_t exp_frac(int32_t f) {
  int32_t term = 1024, sum = 1024;
  for (int k = 1; k <= 6; k++) {
    term = ((term * f) >> 10) / k;
    sum += k & 1 ? -term : term;
  }
  return sum < 0 ? 0 : sum;
}

/* exp(x/1024) in Q10 for x <= 0, without a branch, so that a row of them is worked out side by side */
static inline int32_t exp_q(int32_t x, int32_t e1) {
  int32_t n = -x >> 10, r = exp_frac(-x & 1023);
  for (int i = 0; i < 15; i++) r = i < n ? (r * e1) >> 10 : r;
  return n >= 16 ? 0 : r;
}

/* y = x * w >> 10 */
static inline void matmul(int din, int dout, int32_t x[T][din], const int16_t w[din][dout], int32_t y[T][dout]) {
  for (int t = 0; t < T; t++) {
    int32_t s[FF] = {0};
    for (int i = 0; i < din; i++)
      for (int o = 0; o < dout; o++) s[o] += x[t][i] * w[i][o];
    for (int o = 0; o < dout; o++) y[t][o] = s[o] >> 10;
  }
}

static void add_norm(int32_t h[T][D], int32_t o[T][D]) {
  for (int t = 0; t < T; t++) {
    int64_t ss = 0;
    for (int d = 0; d < D; d++) {
      h[t][d] += o[t][d];
      ss += (int64_t)h[t][d] * h[t][d];
    }
    int64_t inv = (1 << 20) / (isqrt(ss / D) + 1);
    for (int d = 0; d < D; d++) h[t][d] = (int32_t)((h[t][d] * inv) >> 10);
  }
}

typedef struct { int16_t wq[D][D], wk[D][D], wv[D][D], wo[D][D], w1[D][FF], w2[FF][D]; } Layer;

static void block(const Layer *ly, int32_t h[T][D], int32_t e1) {
  int32_t q[T][D], k[T][D], v[T][D], at[T][D], o[T][D], f[T][FF];
  matmul(D, D, h, ly->wq, q);
  matmul(D, D, h, ly->wk, k);
  matmul(D, D, h, ly->wv, v);
  for (int t = 0; t < T; t++) {
    int32_t sc[T], pr[T], mix[D] = {0}, mx = INT32_MIN, sum = 0;
    for (int j = 0; j < T; j++) {
      int32_t s = 0;
      for (int d = 0; d < D; d++) s += q[t][d] * k[j][d];
      sc[j] = j <= t ? s >> 13 : -(1 << 30); /* what comes later gets no weight */
      mx = sc[j] > mx ? sc[j] : mx;
    }
    for (int j = 0; j < T; j++) sum += pr[j] = exp_q(sc[j] - mx, e1);
    for (int j = 0; j <= t; j++) {
      int32_t p = pr[j] * 1024 / sum;
      for (int d = 0; d < D; d++) mix[d] += p * v[j][d];
    }
    for (int d = 0; d < D; d++) at[t][d] = mix[d] >> 10;
  }
  matmul(D, D, at, ly->wo, o);
  add_norm(h, o);
  matmul(D, FF, h, ly->w1, f);
  for (int t = 0; t < T; t++)
    for (int i = 0; i < FF; i++) f[t][i] = f[t][i] > 0 ? f[t][i] : 0;
  matmul(FF, D, f, ly->w2, o);
  add_norm(h, o);
}

static void normalize(int16_t v[D]) {
  int32_t ss = 0;
  for (int d = 0; d < D; d++) ss += v[d] * v[d];
  int32_t inv = (1 << 20) / (isqrt(ss) + 1);
  for (int d = 0; d < D; d++) v[d] = (int16_t)((v[d] * inv) >> 10);
}

static int64_t cs = 0;
static void fold(int64_t v) { cs = (cs * 131 + (v + BIAS)) % MOD; }

int main(void) {
  static Layer layers[LAYERS];
  static int16_t db[NV][D];
  int32_t e1 = exp_frac(1024);
  seed(17017);
  draw((int16_t *)layers, sizeof layers / 2, 128); /* the six matrices of every layer, one after the other */
  for (int i = 0; i < NV; i++) {
    draw(db[i], D, 1024);
    normalize(db[i]);
  }
  for (int s = 0; s < SEQS; s++) {
    int16_t start[T * D], query[D];
    int32_t h[T][D];
    draw(start, T * D, 1024);
    for (int i = 0; i < T * D; i++) h[i / D][i % D] = start[i];
    for (int l = 0; l < LAYERS; l++) block(&layers[l], h, e1);
    for (int d = 0; d < D; d++) {
      int32_t sum = 0;
      for (int t = 0; t < T; t++) sum += h[t][d];
      query[d] = (int16_t)(sum >> 4);
      fold(query[d]);
    }
    normalize(query);
    int32_t top_s[K], top_i[K];
    for (int j = 0; j < K; j++) top_s[j] = INT32_MIN;
    for (int i = 0; i < NV; i++) {
      int32_t sc = 0;
      for (int d = 0; d < D; d++) sc += query[d] * db[i][d];
      if (sc <= top_s[K - 1]) continue;
      int p = K - 1;
      for (; p > 0 && top_s[p - 1] < sc; p--) {
        top_s[p] = top_s[p - 1];
        top_i[p] = top_i[p - 1];
      }
      top_s[p] = sc;
      top_i[p] = i;
    }
    for (int j = 0; j < K; j++) { fold(top_i[j]); fold(top_s[j]); }
  }
  printf("CHECKSUM=%lld\n", (long long)cs);
  return 0;
}
