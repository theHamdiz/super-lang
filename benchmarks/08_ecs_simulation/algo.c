/* 08_ecs — 2000 entities × 20 ticks, spatial grid neighbor queries */
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#define N 2000
#define TICKS 20
#define CELL 10
#define GRID 64
/* The grid has a border of empty cells, so that every cell has eight neighbors. */
#define W (GRID + 2)
/* Distances are taken for this many entities at a time. */
#define LANES 8
typedef double Reals __attribute__((vector_size(8 * LANES), aligned(8)));
typedef int64_t Ints __attribute__((vector_size(8 * LANES)));
static const Ints LANE = {0, 1, 2, 3, 4, 5, 6, 7};

static uint64_t rng = 15482888ULL;
static uint32_t next_u(void) {
  rng = (rng * 1103515245ULL + 12345ULL) % 2147483648ULL;
  return (uint32_t)rng;
}
static double next_f(void) { return (double)next_u() / 2147483648.0; }

static double px[N], py[N], vx[N], vy[N];
static int hp[N];
/* The entities ordered by cell: those of cell `c` are first[c]..first[c + 1]. */
static double sx[N + LANES], sy[N + LANES];
static int order[N], cells[N], first[W * W + 2];

static int line_of(double p) {
  int c = (int)(p / CELL);
  c = c < 0 ? 0 : c;
  return (c >= GRID ? GRID - 1 : c) + 1;
}

static void move(void) {
  for (int i = 0; i < N; i++) {
    px[i] += vx[i];
    py[i] += vy[i];
    vx[i] = (px[i] < 0) | (px[i] > 600) ? -vx[i] : vx[i];
    vy[i] = (py[i] < 0) | (py[i] > 600) ? -vy[i] : vy[i];
  }
}

/* A counting sort by cell. */
static void build_grid(void) {
  for (int i = 0; i < N; i++) cells[i] = line_of(py[i]) * W + line_of(px[i]);
  memset(first, 0, sizeof first);
  for (int i = 0; i < N; i++) first[cells[i] + 2]++;
  for (int c = 2; c < W * W + 2; c++) first[c] += first[c - 1];
  for (int i = 0; i < N; i++) {
    int at = first[cells[i] + 1]++;
    order[at] = i;
    sx[at] = px[i];
    sy[at] = py[i];
  }
}

/* The entities of three cells in a row stand together. */
static int64_t hits_near(double x, double y, int cell) {
  Ints hits = {0};
  for (int row = cell - W; row <= cell + W; row += W) {
    int at = first[row - 1], end = first[row + 2];
    do {
      Reals dx = x - *(Reals *)&sx[at], dy = y - *(Reals *)&sy[at];
      hits -= (dx * dx + dy * dy < 4.0) & (LANE < end - at);
      at += LANES;
    } while (at < end);
  }
  int64_t sum = 0;
  for (int i = 0; i < LANES; i++) sum += hits[i];
  return sum;
}

int main(void) {
  for (int i = 0; i < N; i++) {
    px[i] = next_f() * 600.0;
    py[i] = next_f() * 600.0;
    vx[i] = (next_f() - 0.5) * 2.0;
    vy[i] = (next_f() - 0.5) * 2.0;
    hp[i] = 10 + (int)(next_u() % 20);
  }
  for (int t = 0; t < TICKS; t++) {
    move();
    build_grid();
    /* One of the hits is the entity itself. */
    for (int k = 0; k < N; k++) hp[order[k]] -= hits_near(sx[k], sy[k], cells[order[k]]) > 4;
  }
  long long cs = 0;
  for (int i = 0; i < N; i++) {
    cs += hp[i];
    cs += (long long)floor(px[i] * 10.0);
    cs += (long long)floor(py[i] * 10.0);
  }
  printf("CHECKSUM=%lld\n", cs);
  return 0;
}
