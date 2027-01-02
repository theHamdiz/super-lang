/* 15_physics2d_broadphase_solver - 6k circles/boxes: uniform spatial-hash broadphase,
   circle/box manifolds, sequential-impulse solver (4 iterations x 10 steps).
   Mirrors std.game.physics2d (grid build, candidate order, narrowphase, resolve). */
#include <immintrin.h>
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define COLS 100
#define ROWS 60
#define N_DYN (COLS * ROWS)
#define FLOOR_TILES 62
#define WALL_TILES 40
#define N_STATIC (FLOOR_TILES + 2 * WALL_TILES)
#define N_BODIES (N_STATIC + N_DYN)
#define STEPS 10
#define ITERS 4
#define MOD 1000000007LL

typedef struct { double e, mu; } Material;
static const Material MATERIALS[1] = {{0.2, 0.4}};

enum { CIRCLE, BOX };
typedef struct {
  _Alignas(64) double x, y; /* a body fills exactly one cache line */
  double vx, vy, inv_mass, hw, hh; /* for a circle both half sizes are the radius */
  uint8_t shape, material;
} Body;

typedef struct {
  int hit;
  double nx, ny, depth;
} Contact;

static Body bodies[N_BODIES];
static int nb = 0;

static int64_t rng = 150015;
static int64_t draw(int64_t m) {
  rng = (rng * 1103515245 + 12345) % 2147483648;
  return rng / 256 % m;
}

static double p2_min(double a, double b) { return a < b ? a : b; }
static double p2_max(double a, double b) { return a > b ? a : b; }
static double p2_clamp(double v, double lo, double hi) { return v < lo ? lo : v > hi ? hi : v; }
static double p2_sign(double v) { return v < 0.0 ? 0.0 - 1.0 : 1.0; }
static double p2_inv(double m) { return m <= 0.0 ? 0.0 : 1.0 / m; }

static void add_circle(double x, double y, double r, double mass, double vx, double vy) {
  bodies[nb++] = (Body){x, y, vx, vy, p2_inv(mass), r, r, CIRCLE, 0};
}
static void add_box(double x, double y, double hw, double hh, double mass, double vx, double vy) {
  bodies[nb++] = (Body){x, y, vx, vy, p2_inv(mass), hw, hh, BOX, 0};
}

/* ---- narrowphase ---- */
static Contact no_contact(void) { Contact c = {0, 0.0, 0.0, 0.0}; return c; }

static Contact circle_circle(const Body *a, const Body *b) {
  double dx = b->x - a->x, dy = b->y - a->y;
  double rr = a->hw + b->hw;
  double d2 = dx * dx + dy * dy;
  if (d2 >= rr * rr) return no_contact();
  if (d2 == 0.0) { Contact c = {1, 1.0, 0.0, rr}; return c; }
  double d = sqrt(d2);
  Contact c = {1, dx / d, dy / d, rr - d};
  return c;
}

static Contact box_box(const Body *a, const Body *b) {
  double dx = b->x - a->x, dy = b->y - a->y;
  double ox = a->hw + b->hw - fabs(dx);
  double oy = a->hh + b->hh - fabs(dy);
  if (ox <= 0.0) return no_contact();
  if (oy <= 0.0) return no_contact();
  if (ox < oy) { Contact c = {1, p2_sign(dx), 0.0, ox}; return c; }
  Contact c = {1, 0.0, p2_sign(dy), oy};
  return c;
}

static Contact circle_box(const Body *a, const Body *b) {
  double lx = a->x - b->x, ly = a->y - b->y;
  double cx = p2_clamp(lx, 0.0 - b->hw, b->hw);
  double cy = p2_clamp(ly, 0.0 - b->hh, b->hh);
  double fx = lx - cx, fy = ly - cy;
  double d2 = fx * fx + fy * fy;
  if (d2 > 0.0) {
    if (d2 >= a->hw * a->hw) return no_contact();
    double d = sqrt(d2);
    Contact c = {1, (0.0 - fx) / d, (0.0 - fy) / d, a->hw - d};
    return c;
  }
  double px = b->hw - fabs(lx), py = b->hh - fabs(ly);
  if (px < py) { Contact c = {1, 0.0 - p2_sign(lx), 0.0, px + a->hw}; return c; }
  Contact c = {1, 0.0, 0.0 - p2_sign(ly), py + a->hw};
  return c;
}

static Contact collide(const Body *a, const Body *b) {
  if (a->shape == 0 && b->shape == 0) return circle_circle(a, b);
  if (a->shape == 1 && b->shape == 1) return box_box(a, b);
  if (a->shape == 0 && b->shape == 1) return circle_box(a, b);
  Contact c = circle_box(b, a);
  c.nx = 0.0 - c.nx;
  c.ny = 0.0 - c.ny;
  return c;
}

static void resolve(Body *a, Body *b, Contact c) {
  double ia = a->inv_mass, ib = b->inv_mass, isum = ia + ib;
  if (!c.hit) return;
  if (isum == 0.0) return;
  double rvx = b->vx - a->vx, rvy = b->vy - a->vy;
  double vn = rvx * c.nx + rvy * c.ny;
  if (vn < 0.0) {
    const Material *ma = &MATERIALS[a->material], *mb = &MATERIALS[b->material];
    double e = p2_min(ma->e, mb->e);
    double j = (0.0 - (1.0 + e)) * vn / isum;
    a->vx = a->vx - j * ia * c.nx;
    a->vy = a->vy - j * ia * c.ny;
    b->vx = b->vx + j * ib * c.nx;
    b->vy = b->vy + j * ib * c.ny;
    double tx = rvx - vn * c.nx, ty = rvy - vn * c.ny;
    double tl = sqrt(tx * tx + ty * ty);
    if (tl > 0.000001) {
      tx = tx / tl;
      ty = ty / tl;
      double jt = (0.0 - (rvx * tx + rvy * ty)) / isum;
      double mu = sqrt(ma->mu * mb->mu);
      double lim = mu * j;
      jt = p2_clamp(jt, 0.0 - lim, lim);
      a->vx = a->vx - jt * ia * tx;
      a->vy = a->vy - jt * ia * ty;
      b->vx = b->vx + jt * ib * tx;
      b->vy = b->vy + jt * ib * ty;
    }
  }
  double corr = p2_max(c.depth - 0.01, 0.0) / isum * 0.8;
  a->x = a->x - corr * ia * c.nx;
  a->y = a->y - corr * ia * c.ny;
  b->x = b->x + corr * ib * c.nx;
  b->y = b->y + corr * ib * c.ny;
}

static int bounds_overlap(const Body *a, const Body *b) {
  return (fabs(b->x - a->x) < a->hw + b->hw) & (fabs(b->y - a->y) < a->hh + b->hh);
}

/* ---- broadphase: uniform spatial hash ---- */
typedef struct {
  double inv;
  int32_t mask, cap;
  int32_t *start;  /* where the entries of every bucket begin; one more for the end of the last */
  uint32_t *cells; /* the cell and the body of every entry */
  uint16_t *owners;
} Grid;

typedef struct { int16_t x0, x1, y0, y1; } Cells;

static int16_t cell_of(double v, double inv) { return (int16_t)floor(v * inv); }
static Cells cells_of(const Body *b, double pad, double inv) {
  return (Cells){cell_of(b->x - b->hw - pad, inv), cell_of(b->x + b->hw + pad, inv),
                 cell_of(b->y - b->hh - pad, inv), cell_of(b->y + b->hh + pad, inv)};
}
static int32_t bucket(int64_t cx, int64_t cy, int32_t mask) {
  return (int32_t)((cx * 73856093) ^ (cy * 19349663)) & mask;
}

static double cell_size(int n) {
  double sum = 0.0, big = 0.0;
  for (int i = 0; i < n; i++) {
    double e = p2_max(bodies[i].hw, bodies[i].hh);
    sum += e;
    if (e > big) big = e;
  }
  double cell = p2_max(2.0 * sum / (double)n, big / 8.0);
  if (cell < 0.000001) return 1.0;
  return cell;
}

static uint32_t cell_key(int cx, int cy) { return (uint32_t)cx << 16 | (uint16_t)cy; }

static void grid_build(Grid *g, int n) {
  static Cells cells[N_BODIES];
  double cell = cell_size(n), pad = cell * 0.1;
  g->inv = 1.0 / cell;
  int32_t size = 16;
  while (size < n * 2) size *= 2;
  if (!g->start) g->start = malloc(((size_t)size + 2) * sizeof(int32_t));
  g->mask = size - 1;
  int32_t *next = g->start + 1;
  memset(g->start, 0, ((size_t)size + 2) * sizeof(int32_t));
  for (int i = 0; i < n; i++) {
    Cells c = cells[i] = cells_of(&bodies[i], pad, g->inv);
    for (int cy = c.y0; cy <= c.y1; cy++)
      for (int cx = c.x0; cx <= c.x1; cx++) next[bucket(cx, cy, g->mask) + 1]++;
  }
  for (int32_t k = 0; k < size; k++) next[k + 1] += next[k];
  if (next[size] > g->cap) {
    g->cap = next[size] * 5 / 4;
    g->cells = realloc(g->cells, (size_t)(g->cap + 16) * sizeof *g->cells);
    g->owners = realloc(g->owners, (size_t)(g->cap + 16) * sizeof *g->owners);
  }
  for (int i = 0; i < n; i++) {
    Cells c = cells[i];
    for (int cy = c.y0; cy <= c.y1; cy++)
      for (int cx = c.x0; cx <= c.x1; cx++) {
        int32_t e = next[bucket(cx, cy, g->mask)]++;
        g->cells[e] = cell_key(cx, cy);
        g->owners[e] = (uint16_t)i;
      }
  }
}

/* Marks the bodies j > i whose registered cells overlap body i's padded AABB; returns the last word with a mark. */
static int grid_candidates(const Grid *g, int i, uint64_t *found) {
  static uint16_t list[N_BODIES + 16];
  Cells c = cells_of(&bodies[i], 0.1 / g->inv, g->inv);
  int n = 0, last = 0;
  for (int cy = c.y0; cy <= c.y1; cy++)
    for (int cx = c.x0; cx <= c.x1; cx++) {
      const int32_t *start = &g->start[bucket(cx, cy, g->mask)];
      const __m512i key = _mm512_set1_epi32((int)cell_key(cx, cy));
      for (int32_t e = start[0]; e < start[1]; e += 16) { /* 16 entries at a time, without a branch on what they hold */
        __m256i owners = _mm256_loadu_si256((const __m256i *)&g->owners[e]);
        uint32_t same = _mm512_cmpeq_epi32_mask(key, _mm512_loadu_si512(&g->cells[e]));
        uint32_t higher = _mm256_cmpgt_epu16_mask(owners, _mm256_set1_epi16((int16_t)i));
        uint32_t hits = same & higher & _bzhi_u32(0xffff, (uint32_t)(start[1] - e));
        _mm256_storeu_si256((__m256i *)&list[n], _mm256_maskz_compress_epi16((__mmask16)hits, owners));
        n += _mm_popcnt_u32(hits);
      }
    }
  for (int k = 0; k < n; k++) {
    int word = list[k] / 64;
    found[word] |= 1ULL << (list[k] % 64);
    last = word > last ? word : last;
  }
  return last;
}

static int solve_pair(int i, int j) {
  Body *a = &bodies[i], *b = &bodies[j];
  if ((a->inv_mass + b->inv_mass > 0.0) & bounds_overlap(a, b)) {
    Contact c = collide(a, b);
    if (c.hit) {
      resolve(a, b, c);
      return 1;
    }
  }
  return 0;
}

static uint64_t found[N_BODIES / 64 + 1]; /* a bit for every body: ascending and unique without sorting */

static int solve_grid(Grid *g) {
  grid_build(g, nb);
  int last = 0;
  for (int i = 0; i < nb; i++) {
    int end = grid_candidates(g, i, found);
    for (int word = i / 64; word <= end; word++) {
      for (uint64_t bits = found[word]; bits; bits &= bits - 1)
        last += solve_pair(i, word * 64 + __builtin_ctzll(bits));
      found[word] = 0;
    }
  }
  return last;
}

static void integrate(double dt, double gx, double gy) {
  double damp = 1.0 / (1.0 + dt * 0.0);
  for (int i = 0; i < nb; i++) {
    Body *b = &bodies[i];
    if (b->inv_mass > 0.0) {
      b->vx = (b->vx + gx * dt) * damp;
      b->vy = (b->vy + gy * dt) * damp;
      b->x = b->x + b->vx * dt;
      b->y = b->y + b->vy * dt;
    }
  }
}

static int64_t fl(double v) { return (int64_t)floor(v); }
static int64_t posmod(int64_t v) { return ((v % MOD) + MOD) % MOD; }

int main(void) {
  for (int k = 0; k < FLOOR_TILES; k++) add_box(1.0 + 2.0 * k, -1.0, 1.0, 1.0, 0.0, 0.0, 0.0);
  for (int k = 0; k < WALL_TILES; k++) add_box(-1.0, 1.0 + 2.0 * k, 1.0, 1.0, 0.0, 0.0, 0.0);
  for (int k = 0; k < WALL_TILES; k++) add_box(122.0, 1.0 + 2.0 * k, 1.0, 1.0, 0.0, 0.0, 0.0);
  for (int i = 0; i < N_DYN; i++) {
    int64_t col = i % COLS, row = i / COLS;
    int64_t kind = draw(3);
    double sw = 0.35 + (double)draw(400001) * 0.000001;
    double sh = 0.35 + (double)draw(400001) * 0.000001;
    double mass = 1.0 + (double)draw(4);
    double jx = (double)(draw(600001) - 300000) * 0.000001, jy = (double)(draw(600001) - 300000) * 0.000001;
    double vx = (double)(draw(8000001) - 4000000) * 0.000001, vy = (double)(draw(8000001) - 4000000) * 0.000001;
    double x = 0.75 + (double)col * 1.2 + jx, y = 1.75 + (double)row * 1.2 + jy;
    if (kind == 0) add_box(x, y, sw, sh, mass, vx, vy);
    else add_circle(x, y, sw, mass, vx, vy);
  }

  Grid g = {0};
  int64_t cs = 0;
  double dt = 1.0 / 60.0;
  for (int s = 0; s < STEPS; s++) {
    integrate(dt, 0.0, -9.81);
    int last = 0;
    for (int it = 0; it < ITERS; it++) last = solve_grid(&g);
    cs += (int64_t)last * (s + 1);
  }
  double ke = 0.0;
  int64_t h = 0;
  for (int i = 0; i < nb; i++) {
    const Body *b = &bodies[i];
    h = (h * 131 + posmod(fl(b->x * 1000.0))) % MOD;
    h = (h * 131 + posmod(fl(b->y * 1000.0))) % MOD;
    h = (h * 131 + posmod(fl(b->vx * 1000.0))) % MOD;
    h = (h * 131 + posmod(fl(b->vy * 1000.0))) % MOD;
    if (b->inv_mass > 0.0) ke += 0.5 * (b->vx * b->vx + b->vy * b->vy) / b->inv_mass;
  }
  cs += h + fl(ke * 10.0);
  printf("CHECKSUM=%lld\n", (long long)cs);
  return 0;
}
