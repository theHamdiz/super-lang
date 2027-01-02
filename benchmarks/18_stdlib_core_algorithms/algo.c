/* 18_stdlib_core_algorithms — one checksum from four std-style kernels:
   (A) field extraction with a KMP automaton over 3000 generated log lines,
   (B) strict UTF-8 validation/counting over 60 documents (some corrupted),
   (C) SQL-ish filter / group-by / order-by-limit over 6000 rows x 24 queries,
   (D) HM-style type unification (union-find, iterative) over 8504 type nodes. */
#include <immintrin.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#define MOD 1000000007LL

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
static inline uint32_t next_rand(void) {
  if (drawn == LANES) {
    for (int l = 0; l < LANES; l++) rng[l] = mulmod(rng[l], jump);
    drawn = 0;
  }
  return rng[drawn++];
}
static int64_t cs = 0;
static void fold(int64_t v) { cs = (cs * 131 + v) % MOD; }

/* ---------- (A) log extraction ---------- */
#define NL 3000
static char line[160];
static int pos = 0;

static inline void put_lit(const char *s) {
  size_t n = strlen(s);
  memcpy(line + pos, s, n);
  pos += (int)n;
}
static inline void put2(int at, uint32_t v) {
  line[at] = (char)('0' + v / 10);
  line[at + 1] = (char)('0' + v % 10);
}
static inline void put_uint(uint32_t v) { /* v < 10^8; writes 8 bytes, of which the digits count */
  uint64_t x = v / 10000 | (uint64_t)(v % 10000) << 32; /* two halves, then four pairs, then eight digits */
  uint64_t q = (x * 10486 >> 20) & 0x7f0000007f;
  x = q | (x - q * 100) << 16;
  q = (x * 103 >> 10) & 0x000f000f000f000f;
  x = q | (x - q * 10) << 8;
  int zeros = __builtin_ctzll(x | 1ULL << 56) / 8;
  x = (x | 0x3030303030303030) >> (8 * zeros);
  memcpy(line + pos, &x, 8);
  pos += 8 - zeros;
}

/* KMP automaton of up to 9 states. A state is the place of its 6 bits in a row, and the row of a byte holds
   the next state for every state: row >> state. The last state, reached by the whole needle, is never left. */
static void build_dfa(const char *needle, int len, uint64_t *rows) {
  int next[10][256] = {0}, x = 0;
  next[0][(uint8_t)needle[0]] = 1;
  for (int j = 1; j < len; j++) {
    memcpy(next[j], next[x], sizeof next[x]);
    next[j][(uint8_t)needle[j]] = j + 1;
    x = next[x][(uint8_t)needle[j]];
  }
  for (int c = 0; c < 256; c++) {
    rows[c] = (uint64_t)(6 * len) << (6 * len);
    for (int j = 0; j < len; j++) rows[c] |= (uint64_t)(6 * next[j][c]) << (6 * j);
  }
}

/* first `<needle><digits+>` match in line[0..e) as an integer of up to 8 digits, -1 when absent;
   takes 8 bytes at a time, so 8 zeros follow the line */
static int extract(int e, const uint64_t *rows, int len) {
  uint64_t last = (uint64_t)(6 * len), st = 0;
  for (int i = 0; i < e; i += 8) {
    uint64_t before = st, x;
    for (int k = 0; k < 8; k++) st = rows[(uint8_t)line[i + k]] >> (st & 63);
    if ((st & 63) != last) continue;
    int at = i + 1; /* the needle ends in these 8 bytes; where? */
    for (int k = 0; k < 8; k++) {
      before = rows[(uint8_t)line[i + k]] >> (before & 63);
      at += (before & 63) != last;
    }
    memcpy(&x, line + at, 8);
    x ^= 0x3030303030303030; /* digits become 0..9, so other bytes have a bit left after adding 6 */
    int nd = __builtin_ctzll(((x + 0x0606060606060606) | x) & 0xf0f0f0f0f0f0f0f0) / 8;
    if (nd > 0) {
      x <<= 64 - 8 * nd;
      x = (x * 10 + (x >> 8)) & 0x00ff00ff00ff00ff; /* pairs, then halves, then all of it */
      x = (x * 100 + (x >> 16)) & 0x0000ffff0000ffff;
      return (int)(x * 10000 + (x >> 32));
    }
    st = 0;
    i = at - 8;
  }
  return -1;
}

static void part_a(void) {
  static const char LEVELS[4][8] = {"INFO", "WARN", "ERROR", "DEBUG"};
  static const uint16_t CODES[9] = {200, 201, 204, 301, 400, 401, 404, 500, 503};
  uint64_t d_status[256], d_took[256], d_user[256];
  build_dfa("status=", 7, d_status);
  build_dfa("took=", 5, d_took);
  build_dfa("user=", 5, d_user);
  int64_t cls[8] = {0}, took_sum = 0, took_max = 0, took_n = 0, user_sum = 0, bad = 0, bytes = 0;
  memcpy(line, "2026-mm-dd hh:mm:ss ", 20);
  for (int i = 0; i < NL; i++) {
    put2(5, 1 + next_rand() % 12);
    put2(8, 1 + next_rand() % 28);
    put2(11, next_rand() % 24);
    put2(14, next_rand() % 60);
    put2(17, next_rand() % 60);
    uint32_t lv = next_rand() % 4, svc = next_rand() % 100, uid = next_rand() % 100000;
    uint32_t sidx = next_rand() % 9, ms = next_rand() % 3000;
    memcpy(line + 20, LEVELS[lv], 8);
    pos = 24 + (LEVELS[lv][4] != 0);
    put_lit(" svc-");
    put2(pos, svc);
    pos += 2;
    put_lit(" user=");
    put_uint(uid);
    put_lit(" status=");
    if (i % 13 == 5) put_lit("abc");
    else put_uint(CODES[sidx]);
    if (i % 17 != 3) {
      put_lit(" took=");
      put_uint(ms);
      put_lit("ms");
    }
    memset(line + pos, 0, 8);
    int st = extract(pos, d_status, 7), tk = extract(pos, d_took, 5), us = extract(pos, d_user, 5);
    if (st < 0) bad++; else cls[st / 100]++;
    if (tk >= 0) { took_sum += tk; took_n++; if (tk > took_max) took_max = tk; }
    user_sum += us;
    bytes += pos + 1;
  }
  for (int c = 0; c < 8; c++) fold(cls[c]);
  fold(took_sum); fold(took_max); fold(took_n); fold(user_sum); fold(bad); fold(bytes);
}

/* ---------- (B) UTF-8 ---------- */
#define NDOC 60
#define PERDOC 200

/* The number of code points in d[0..n), or -1 if it is not strict UTF-8. Every byte is judged by itself and the
   three before it, so many are checked at once; needs 3 zeros before the text and 3 after it. */
static int utf8_count(const uint8_t *d, int n) {
  uint8_t bad = 0;
  int count = 0;
  for (int i = 0; i < n + 3; i++) {
    uint8_t b = d[i], before = d[i - 1];
    uint8_t cont = (b & 0xC0) == 0x80, due = (before >= 0xC0) | (d[i - 2] >= 0xE0) | (d[i - 3] >= 0xF0);
    bad |= (cont != due) | (b == 0xC0) | (b == 0xC1) | (b >= 0xF5);
    bad |= ((before == 0xE0) & (b < 0xA0)) | ((before == 0xED) & (b >= 0xA0)); /* too long; surrogates */
    bad |= ((before == 0xF0) & (b < 0x90)) | ((before == 0xF4) & (b >= 0x90)); /* too long; too large */
    count += !cont;
  }
  return bad ? -1 : count - 3;
}

/* writes 4 bytes, of which as many count as it returns */
static inline int encode(uint32_t cp, uint8_t *o) {
  static const uint32_t bits[4] = {0x7f, 0x1f3f, 0x0f3f3f, 0x073f3f3f}, marks[4] = {0, 0xc080, 0xe08080, 0xf0808080};
  int more = (cp >= 128) + (cp >= 2048) + (cp >= 65536);
  uint32_t v = __builtin_bswap32((_pdep_u32(cp, bits[more]) | marks[more]) << (24 - 8 * more));
  memcpy(o, &v, 4);
  return more + 1;
}

static void part_b(void) {
  static const uint8_t BADB[6] = {0x80, 0xC0, 0xC1, 0xF5, 0xFF, 0xE0};
  uint8_t buf[3 + PERDOC * 4 + 4] = {0}, *doc = buf + 3;
  int64_t valid_docs = 0, total_cp = 0;
  for (int d = 0; d < NDOC; d++) {
    int n = 0;
    for (int k = 0; k < PERDOC; k++) {
      uint32_t cat = next_rand() % 4, r = next_rand();
      uint32_t cps[4] = {r % 128, 128 + r % 1920, 2048 + r % 53248, 65536 + r % 1048576};
      n += encode(cps[cat], doc + n);
    }
    memset(doc + n, 0, 3);
    if (d % 5 == 2) {
      uint32_t p = next_rand() % (uint32_t)n, b = next_rand() % 6;
      doc[p] = BADB[b];
    }
    int cnt = utf8_count(doc, n), ok = cnt >= 0;
    if (!ok) cnt = 0;
    fold(ok); fold(cnt); fold(n);
    valid_docs += ok;
    total_cp += cnt;
  }
  fold(valid_docs); fold(total_cp);
}

/* ---------- (C) SQL-ish ---------- */
#define NR 6000
#define NQ 24
static void part_c(void) {
  static struct { uint8_t dept, age, act; int sal; } row[NR];
  for (int i = 0; i < NR; i++) {
    row[i].dept = (uint8_t)(next_rand() % 16);
    row[i].age = (uint8_t)(18 + next_rand() % 50);
    row[i].sal = (int)(30000 + next_rand() % 90000);
    row[i].act = next_rand() % 10 != 0;
  }
  int age_lo[NQ], sal_max[NQ], need[NQ];
  for (int q = 0; q < NQ; q++) {
    age_lo[q] = (int)(18 + next_rand() % 30);
    sal_max[q] = (int)(40000 + next_rand() % 80000);
    need[q] = (int)(next_rand() % 2);
  }
  /* one pass over the rows answers all queries side by side */
  int cnt[16][NQ] = {0}, sum[16][NQ] = {0}, mx[16][NQ] = {0};
  for (int i = 0; i < NR; i++) {
    int g = row[i].dept, age = row[i].age, sal = row[i].sal, act = row[i].act;
    for (int q = 0; q < NQ; q++) {
      int hit = -((age >= age_lo[q]) & (sal < sal_max[q]) & (act >= need[q]));
      cnt[g][q] -= hit;
      sum[g][q] += sal & hit;
      mx[g][q] = mx[g][q] > (age & hit) ? mx[g][q] : age & hit;
    }
  }
  for (int q = 0; q < NQ; q++) {
    int taken[16] = {0};
    for (int pick = 0; pick < 3; pick++) {
      int best = -1;
      for (int g = 0; g < 16; g++)
        if (cnt[g][q] >= 5 && !taken[g] && (best < 0 || sum[g][q] > sum[best][q])) best = g;
      if (best >= 0) {
        taken[best] = 1;
        fold(best); fold(cnt[best][q]); fold(sum[best][q]); fold(mx[best][q]);
        fold(sum[best][q] / ((best + 1) * 1000));
      } else fold(999);
    }
  }
}

/* ---------- (D) HM unification ---------- */
#define NVARS 2500
#define NCOMP 6000
#define NTOT (NVARS + 4 + NCOMP)
#define NCON 5000
typedef struct { uint16_t a, b; } pair;
static uint8_t kind[NTOT]; /* 0 variable, 1 base, 2 compound */
static pair args[NTOT];
static uint16_t parent[NTOT];
static pair stack[NTOT + 2]; /* every pair that is pushed belongs to a union of two compounds */
static int64_t unions = 0;

/* goes two steps at a time, which most often is all it takes, and shortens the path */
static inline uint16_t find(uint16_t x) {
  do x = parent[x] = parent[parent[x]]; while (parent[x] != x);
  return x;
}

static int unify(uint16_t x, uint16_t y) {
  stack[0] = (pair){x, y};
  for (int sp = 1; sp > 0;) {
    pair top = stack[--sp];
    uint16_t rx = find(top.a), ry = find(top.b);
    if (rx == ry) continue;
    int kx = kind[rx], ky = kind[ry];
    if (kx && ky && (kx != ky || (kx == 1 && args[rx].a != args[ry].a))) return 0;
    parent[kx ? ry : rx] = kx ? rx : ry; /* a variable goes below the other one */
    unions++;
    stack[sp] = (pair){args[rx].a, args[ry].a}; /* stays only if they were two compounds */
    stack[sp + 1] = (pair){args[rx].b, args[ry].b};
    sp += kx & ky & 2;
  }
  return 1;
}

static void part_d(void) {
  for (int i = 0; i < NTOT; i++) parent[i] = (uint16_t)i;
  for (int c = 0; c < 4; c++) { kind[NVARS + c] = 1; args[NVARS + c].a = (uint16_t)c; }
  for (int i = NVARS + 4; i < NTOT; i++) {
    kind[i] = 2;
    args[i].a = (uint16_t)(next_rand() % (uint32_t)i);
    args[i].b = (uint16_t)(next_rand() % (uint32_t)i);
  }
  int64_t fails = 0;
  for (int c = 0; c < NCON; c++) {
    uint32_t t = next_rand() % 2;
    uint32_t r = next_rand(), x = t == 0 ? r % NVARS : r % NTOT;
    uint32_t y = next_rand() % NTOT;
    if (!unify((uint16_t)x, (uint16_t)y)) fails++;
  }
  int64_t classes = 0;
  fold(fails); fold(unions);
  for (int i = 0; i < NTOT; i++) {
    int r = find((uint16_t)i);
    if (r == i) classes++;
    fold((int64_t)r * 3 + kind[r]);
  }
  fold(classes);
}

int main(void) {
  seed(18018);
  part_a();
  part_b();
  part_c();
  part_d();
  printf("CHECKSUM=%lld\n", (long long)cs);
  return 0;
}
