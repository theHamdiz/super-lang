/* 09_matmul_tiled — 256×256 f64 tiled multiply */
#include <math.h>
#include <stdio.h>
#include <string.h>

#define N 256
#define TILE 32
#define LANES 8
#define ROWS 4
#define COLS (TILE / LANES)

typedef double Reals __attribute__((vector_size(8 * LANES)));

static double A[N * N], B[N * N], C[N * N];

/* Adds the product of ROWS rows of a tile of A and the tile `b` to C; the sums stay in registers. */
static void multiply(const double *a, const Reals b[TILE][COLS], double *c) {
  Reals sum[ROWS][COLS];
  for (int r = 0; r < ROWS; r++) memcpy(sum[r], &c[r * N], sizeof sum[r]);
  for (int k = 0; k < TILE; k++)
#pragma GCC unroll 4
    for (int r = 0; r < ROWS; r++)
#pragma GCC unroll 4
      for (int v = 0; v < COLS; v++) sum[r][v] += a[r * N + k] * b[k][v];
  for (int r = 0; r < ROWS; r++) memcpy(&c[r * N], sum[r], sizeof sum[r]);
}

int main(void) {
  for (int i = 0; i < N * N; i++) {
    A[i] = ((i * 17) % 100) / 100.0;
    B[i] = ((i * 31) % 100) / 100.0;
    C[i] = 0.0;
  }
  for (int jj = 0; jj < N; jj += TILE) {
    for (int kk = 0; kk < N; kk += TILE) {
      /* Rows of B lie 2 KiB apart and would push each other out of the cache, so the tile gets its own place. */
      Reals tile[TILE][COLS];
      for (int k = 0; k < TILE; k++) memcpy(tile[k], &B[(kk + k) * N + jj], sizeof tile[k]);
      for (int i = 0; i < N; i += ROWS) multiply(&A[i * N + kk], tile, &C[i * N + jj]);
    }
  }
  double fro = 0.0;
  for (int i = 0; i < N * N; i++) fro += C[i] * C[i];
  printf("CHECKSUM=%lld\n", (long long)floor(sqrt(fro) * 1000.0));
  return 0;
}
