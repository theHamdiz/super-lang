/* 20_end_to_end_lakehouse_service — in-process pipeline:
   ingest JSONL customers + CSV order batches -> filter/join/group -> fixed-point GD linear fit on the
   per-product aggregates -> serve HTTP-like request bytes (bearer-token check via SHA-256, Merkle root of
   the group table in every response) -> checksum of response bytes. */
#include <immintrin.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#define MOD 1000000007LL
#define NCUST 500
#define NPROD 50
#define NREG 8
#define NTIER 4
#define NGRP (NREG * NTIER)
#define BATCHES 6
#define ROWS_PB 4000
#define NREQ 3000
#define NCLIENT 8
#define ITERS 400

#define P 2147483647u
#define LANES 32 /* random numbers drawn side by side */

/* a * b modulo P = 2^31 - 1: the bits above the 31st count once more from below */
static inline uint32_t mulmod(uint64_t a, uint64_t b) {
  uint64_t x = a * b;
  uint32_t r = (uint32_t)((x & P) + (x >> 31));
  return r < P ? r : r - P;
}
static uint32_t rng[LANES], jump = 1; /* the next LANES numbers, and the factor that leads to those after them */
static int drawn = 0;
static void seed(uint32_t s) {
  for (int l = 0; l < LANES; l++) {
    rng[l] = s = mulmod(s, 48271);
    jump = mulmod(jump, 48271);
  }
}
static inline int64_t draw(uint32_t n) {
  if (drawn == LANES) {
    for (int l = 0; l < LANES; l++) rng[l] = mulmod(rng[l], jump);
    drawn = 0;
  }
  return rng[drawn++] % n;
}

static int64_t cs = 0;
static void fold(int64_t v) { cs = (cs * 131 + v) % MOD; }

/* CRC-32 of n >= 16 bytes: folds 16 bytes at a time by multiplying without carry, then reduces what is left.
   Zeros in front change nothing once the start value stands in the message, so they fill up the first block. */
static uint32_t crc32(const uint8_t *p, size_t n) {
  const __m128i by16 = _mm_set_epi64x(0x0ccaa009e, 0x1751997d0), by8 = _mm_set_epi64x(0, 0x163cd6124);
  const __m128i divisor = _mm_set_epi64x(0x1f7011641, 0x1db710641), low = _mm_set_epi32(0, -1, 0, -1);
  _Alignas(16) uint8_t head[32] = {0};
  size_t part = n % 16;
  memcpy(head + 16 - part, p, 16 + part);
  for (int i = 0; i < 4; i++) head[16 - part + i] ^= 0xff;
  __m128i a = _mm_load_si128((const __m128i *)head), next = _mm_load_si128((const __m128i *)head + 1);
  for (size_t at = 16 + part;; at += 16) {
    a = _mm_xor_si128(_mm_xor_si128(_mm_clmulepi64_si128(a, by16, 0x00), _mm_clmulepi64_si128(a, by16, 0x11)), next);
    if (at == n) break;
    next = _mm_loadu_si128((const __m128i *)(p + at));
  }
  a = _mm_xor_si128(_mm_srli_si128(a, 8), _mm_clmulepi64_si128(a, by16, 0x10));
  a = _mm_xor_si128(_mm_srli_si128(a, 4), _mm_clmulepi64_si128(_mm_and_si128(a, low), by8, 0x00));
  __m128i q = _mm_and_si128(_mm_clmulepi64_si128(_mm_and_si128(a, low), divisor, 0x10), low);
  return ~(uint32_t)_mm_extract_epi32(_mm_xor_si128(a, _mm_clmulepi64_si128(q, divisor, 0x00)), 1);
}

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

/* ---- tiny text helpers; numbers go 8 digits at a time, so a buffer needs 8 bytes to spare ---- */
static inline int put_str(uint8_t *b, int pos, const char *s) {
  size_t n = strlen(s);
  memcpy(b + pos, s, n);
  return pos + (int)n;
}
static inline int put_int(uint8_t *b, int pos, int64_t v) { /* v >= 0 */
  uint64_t end = 1ULL << 56; /* where the count of leading zeros, which are left out, stops at the latest */
  if (v >= 100000000) {
    pos = put_int(b, pos, v / 100000000);
    v %= 100000000;
    end = 1;
  }
  uint32_t r = (uint32_t)v;
  uint64_t x = r / 10000 | (uint64_t)(r % 10000) << 32; /* two halves, then four pairs, then eight digits */
  uint64_t q = (x * 10486 >> 20) & 0x7f0000007f;
  x = q | (x - q * 100) << 16;
  q = (x * 103 >> 10) & 0x000f000f000f000f;
  x = q | (x - q * 10) << 8;
  int zeros = __builtin_ctzll(x | end) / 8;
  x = (x | 0x3030303030303030) >> (8 * zeros);
  memcpy(b + pos, &x, 8);
  return pos + 8 - zeros;
}
static int put_hex(uint8_t *b, int pos, const uint8_t *d, int n) {
  for (int i = 0; i < n; i++) {
    b[pos++] = (uint8_t)"0123456789abcdef"[d[i] >> 4];
    b[pos++] = (uint8_t)"0123456789abcdef"[d[i] & 15];
  }
  return pos;
}
/* the number whose digits are b[from..to), at most 8 of them, with 8 bytes or more before `to`; -1 if there are none */
static inline int64_t digits(const uint8_t *b, int from, int to) {
  if (from == to) return -1;
  uint64_t x;
  memcpy(&x, b + to - 8, 8);
  int above = 64 - 8 * (to - from);
  x = (x ^ 0x3030303030303030) >> above << above; /* zeros for what stands before the number */
  x = (x * 10 + (x >> 8)) & 0x00ff00ff00ff00ff; /* pairs, then halves, then all of it */
  x = (x * 100 + (x >> 16)) & 0x0000ffff0000ffff;
  return (int64_t)((x * 10000 + (x >> 32)) & 0xffffffff);
}
/* parse a decimal run starting at p (stops at first non-digit); returns -1 if no digits */
static int64_t parse_int(const uint8_t *b, int *p) {
  int from = *p;
  int64_t v = 0;
  for (; b[*p] >= '0' && b[*p] <= '9'; (*p)++) v = v * 10 + (b[*p] - '0');
  return *p > from ? v : -1;
}
/* index of first occurrence of pat in b[from..len), or -1 */
static inline int find(const uint8_t *b, int len, const char *pat, int from) {
  int m = (int)strlen(pat);
  const __m512i first = _mm512_set1_epi8(pat[0]), last = _mm512_set1_epi8(pat[m - 1]);
  for (int i = from; i + m <= len; i += 64) { /* 64 places at a time: those with the right first and last byte */
    uint64_t hits = _mm512_cmpeq_epi8_mask(first, _mm512_loadu_si512(b + i)) &
                    _mm512_cmpeq_epi8_mask(last, _mm512_loadu_si512(b + i + m - 1));
    for (; hits; hits &= hits - 1) {
      int at = i + __builtin_ctzll(hits);
      if (at + m <= len && memcmp(b + at, pat, (size_t)m) == 0) return at;
    }
  }
  return -1;
}

static int64_t region_of[NCUST], tier_of[NCUST];
static int64_t grp_cnt[NGRP], grp_qty[NGRP], grp_rev[NGRP];
static int64_t prod_cnt[NPROD], prod_rev[NPROD], prod_price[NPROD];
static int64_t reg_prod_rev[NREG * NPROD];
static uint8_t cbuf[NCUST * 48], obuf[ROWS_PB * 40 + 128];
static uint8_t tokens[NCLIENT][16];
static uint8_t root_hex[64];
static int64_t pred_cents[NPROD];

int main(void) {
  seed(20020);
  /* ---- ingest customers (JSONL) ---- */
  int clen = 0;
  for (int i = 0; i < NCUST; i++) {
    int64_t id = (int64_t)i * 7919 % NCUST, r = draw(NREG), t = draw(NTIER);
    clen = put_str(cbuf, clen, "{\"id\":");
    clen = put_int(cbuf, clen, id);
    clen = put_str(cbuf, clen, ",\"region\":");
    clen = put_int(cbuf, clen, r);
    clen = put_str(cbuf, clen, ",\"tier\":");
    clen = put_int(cbuf, clen, t);
    clen = put_str(cbuf, clen, "}\n");
  }
  cbuf[clen] = 0;
  for (int64_t i = 0; i < NCUST; i++) region_of[i] = tier_of[i] = -1;
  int ncust = 0;
  for (int p = 0; p < clen;) {
    while (p < clen && !(cbuf[p] >= '0' && cbuf[p] <= '9')) p++;
    int64_t id = parse_int(cbuf, &p);
    while (cbuf[p] < '0' || cbuf[p] > '9') p++;
    int64_t r = parse_int(cbuf, &p);
    while (cbuf[p] < '0' || cbuf[p] > '9') p++;
    int64_t t = parse_int(cbuf, &p);
    region_of[id] = r; tier_of[id] = t; ncust++;
    while (p < clen && cbuf[p] != '\n') p++;
    p++;
  }
  /* ---- ingest + filter/join/group order batches (CSV) ---- */
  int64_t oid = 0, rows = 0, null_cust = 0, bad_qty = 0, valid = 0;
  for (int b = 0; b < BATCHES; b++) {
    int olen = put_str(obuf, 0, "order_id,cust_id,product,qty,price_cents\n");
    for (int i = 0; i < ROWS_PB; i++) {
      int64_t nf = draw(100), c = draw(NCUST), p = draw(NPROD), q = draw(9),
              pr = 100 + p * 37 + draw(200);
      olen = put_int(obuf, olen, oid++);
      obuf[olen++] = ',';
      if (nf != 0) olen = put_int(obuf, olen, c);
      obuf[olen++] = ',';
      olen = put_int(obuf, olen, p);
      obuf[olen++] = ',';
      olen = put_int(obuf, olen, q);
      obuf[olen++] = ',';
      olen = put_int(obuf, olen, pr);
      obuf[olen++] = '\n';
    }
    int pos = 0;
    while (obuf[pos] != '\n') pos++;
    int at = ++pos;
    uint64_t ends = 0; /* one bit for every ',' and '\n' in the 64 bytes before `at` */
    while (pos < olen) {
      int64_t f[5];
      for (int k = 0; k < 5; k++) {
        for (; !ends; at += 64) ends = _mm512_cmplt_epu8_mask(_mm512_loadu_si512(obuf + at), _mm512_set1_epi8('0'));
        int end = at - 64 + __builtin_ctzll(ends);
        ends &= ends - 1;
        f[k] = digits(obuf, pos, end);
        pos = end + 1;
      }
      rows++;
      if (f[1] < 0) { null_cust++; continue; }
      if (f[3] <= 0) { bad_qty++; continue; }
      valid++;
      int64_t rev = f[3] * f[4], g = region_of[f[1]] * NTIER + tier_of[f[1]];
      grp_cnt[g]++; grp_qty[g] += f[3]; grp_rev[g] += rev;
      prod_cnt[f[2]]++; prod_rev[f[2]] += rev; prod_price[f[2]] += f[4];
      reg_prod_rev[region_of[f[1]] * NPROD + f[2]] += rev;
    }
  }
  /* ---- fit y = w*x + b (w in Q16) by gradient descent on per-product aggregates ---- */
  int64_t xs[NPROD], ys[NPROD];
  int n = 0;
  for (int p = 0; p < NPROD; p++)
    if (prod_cnt[p] > 0) { xs[n] = prod_price[p] / prod_cnt[p] / 16; ys[n] = prod_rev[p] / prod_cnt[p] / 16; n++; }
  int64_t w = 0, bias = 0;
  for (int it = 0; it < ITERS; it++) {
    int64_t gw = 0, gb = 0;
    for (int i = 0; i < n; i++) {
      int64_t err = w * xs[i] / 65536 + bias - ys[i];
      gw += err * xs[i];
      gb += err;
    }
    w -= gw * 65536 / (n * 8000);
    bias -= gb / (n * 4);
  }
  int64_t loss = 0;
  for (int i = 0; i < n; i++) {
    int64_t err = w * xs[i] / 65536 + bias - ys[i];
    loss += err * err;
  }
  for (int p = 0; p < NPROD; p++) {
    int64_t x = prod_cnt[p] > 0 ? prod_price[p] / prod_cnt[p] / 16 : 0;
    int64_t y = w * x / 65536 + bias;
    pred_cents[p] = (y > 0 ? y : 0) * 16;
  }
  /* ---- merkle root over the region x tier group table ---- */
  uint8_t level[NGRP][32];
  for (int g = 0; g < NGRP; g++) {
    int64_t leaf[4] = {g, grp_cnt[g], grp_qty[g], grp_rev[g]};
    for (int k = 0; k < 4; k++) leaf[k] = __builtin_bswap64(leaf[k]);
    sha256((const uint8_t *)leaf, 32, level[g]);
  }
  for (int m = NGRP; m > 1; m /= 2)
    for (int i = 0; i < m / 2; i++) sha256(level[2 * i], 64, level[i]);
  put_hex(root_hex, 0, level[0], 32);
  /* ---- client tokens ---- */
  for (int k = 0; k < NCLIENT; k++) {
    uint8_t m[5] = {'k', 'e', 'y', '-', (uint8_t)('0' + k)}, d[32];
    sha256(m, 5, d);
    put_hex(tokens[k], 0, d, 8);
  }
  /* ---- serve ---- */
  int64_t ok200 = 0, un401 = 0, nf404 = 0, total_bytes = 0, resp_cs = 0;
  uint8_t req[512], body[512], resp[1024];
  for (int i = 0; i < NREQ; i++) {
    int64_t k = draw(NCLIENT), p = draw(60), rg = draw(NREG), bad = draw(100),
            at = draw(16);
    int rl = put_str(req, 0, "GET /v1/product/");
    rl = put_int(req, rl, p);
    rl = put_str(req, rl, "?region=");
    rl = put_int(req, rl, rg);
    rl = put_str(req, rl, " HTTP/1.1\r\nHost: lake\r\nX-Client: ");
    rl = put_int(req, rl, k);
    rl = put_str(req, rl, "\r\nAuthorization: Bearer ");
    int tpos = rl;
    memcpy(req + rl, tokens[k], 16);
    rl += 16;
    if (bad < 8) req[tpos + at] = 'z';
    rl = put_str(req, rl, "\r\n\r\n");
    /* server side: parse request bytes */
    int status = 400;
    int bl = 0;
    int64_t pp = -1, rr = -1, kk = -1;
    if (rl > 16 && memcmp(req, "GET /v1/product/", 16) == 0) {
      int q = 16;
      pp = parse_int(req, &q);
      q += 8; /* "?region=" */
      rr = parse_int(req, &q);
      int xc = find(req, rl, "X-Client: ", q);
      int bt = find(req, rl, "Bearer ", q);
      if (xc >= 0 && bt >= 0) {
        int a = xc + 10;
        kk = parse_int(req, &a);
        if (kk >= 0 && kk < NCLIENT && bt + 7 + 16 <= rl && memcmp(req + bt + 7, tokens[kk], 16) == 0) {
          if (pp >= 0 && pp < NPROD && rr >= 0 && rr < NREG && prod_cnt[pp] > 0) status = 200;
          else status = 404;
        } else status = 401;
      }
    }
    if (status == 200) {
      bl = put_str(body, 0, "{\"product\":");
      bl = put_int(body, bl, pp);
      bl = put_str(body, bl, ",\"region\":");
      bl = put_int(body, bl, rr);
      bl = put_str(body, bl, ",\"orders\":");
      bl = put_int(body, bl, prod_cnt[pp]);
      bl = put_str(body, bl, ",\"revenue\":");
      bl = put_int(body, bl, prod_rev[pp]);
      bl = put_str(body, bl, ",\"region_revenue\":");
      bl = put_int(body, bl, reg_prod_rev[rr * NPROD + pp]);
      bl = put_str(body, bl, ",\"forecast\":");
      bl = put_int(body, bl, pred_cents[pp]);
      bl = put_str(body, bl, ",\"root\":\"");
      memcpy(body + bl, root_hex, 64);
      bl += 64;
      bl = put_str(body, bl, "\"}");
      ok200++;
    } else if (status == 404) {
      bl = put_str(body, 0, "{\"error\":\"not found\"}");
      nf404++;
    } else {
      bl = put_str(body, 0, status == 401 ? "{\"error\":\"unauthorized\"}" : "{\"error\":\"bad request\"}");
      if (status == 401) un401++;
    }
    int ol = put_str(resp, 0, status == 200 ? "HTTP/1.1 200 OK\r\nContent-Length: "
                              : status == 404 ? "HTTP/1.1 404 Not Found\r\nContent-Length: "
                              : status == 401 ? "HTTP/1.1 401 Unauthorized\r\nContent-Length: "
                                              : "HTTP/1.1 400 Bad Request\r\nContent-Length: ");
    ol = put_int(resp, ol, bl);
    ol = put_str(resp, ol, "\r\n\r\n");
    memcpy(resp + ol, body, (size_t)bl);
    ol += bl;
    total_bytes += ol;
    resp_cs = (resp_cs * 131 + crc32(resp, (size_t)ol)) % MOD;
  }
  /* ---- checksum ---- */
  fold(ncust); fold(rows); fold(null_cust); fold(bad_qty); fold(valid);
  for (int g = 0; g < NGRP; g++) { fold(grp_cnt[g]); fold(grp_qty[g]); fold(grp_rev[g]); }
  for (int p = 0; p < NPROD; p++) { fold(prod_cnt[p]); fold(prod_rev[p]); }
  fold(w); fold(bias); fold(loss);
  for (int i = 0; i < 32; i++) fold(level[0][i]);
  fold(ok200); fold(un401); fold(nf404); fold(total_bytes); fold(resp_cs);
  printf("CHECKSUM=%lld\n", (long long)cs);
  return 0;
}
