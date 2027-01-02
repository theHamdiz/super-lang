/* 12_sparse_fem_fft — 128x128 reaction-Poisson CSR, Jacobi-PCG x20, 2D FFT low-pass bank */
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#define G 128
#define N 16384
#define ITERS 20
#define PI 3.141592653589793
#define LANES 8
typedef double Lanes __attribute__((vector_size(8 * LANES), aligned(8)));

/* Every matrix entry is a multiple of 1/4, so a float holds it exactly; a column number fits 16 bits. */
static uint32_t indptr[N + 1];
static uint16_t indices[5 * N];
static float values[5 * N], diag[N];

static void build_system(void) {
  uint32_t nz = 0;
  for (int i = 0; i < N; i++) {
    int row = i / G, col = i % G;
    diag[i] = 4.0f + (float)(i * 37 % 11) * 0.25f;
    if (row > 0) { indices[nz] = (uint16_t)(i - G); values[nz++] = -1.0f; }
    if (col > 0) { indices[nz] = (uint16_t)(i - 1); values[nz++] = -1.0f; }
    indices[nz] = (uint16_t)i; values[nz++] = diag[i];
    if (col < G - 1) { indices[nz] = (uint16_t)(i + 1); values[nz++] = -1.0f; }
    if (row < G - 1) { indices[nz] = (uint16_t)(i + G); values[nz++] = -1.0f; }
    indptr[i + 1] = nz;
  }
}

static void matvec(const double *restrict x, double *restrict out) {
  for (int r = 0; r < N; r++) {
    double s = 0.0;
#pragma GCC novector
    for (uint32_t k = indptr[r]; k < indptr[r + 1]; k++) s += (double)values[k] * x[indices[k]];
    out[r] = s;
  }
}

/* Sums in 32 lanes, so that the additions do not wait for each other. */
static double dot(const double *a, const double *b) {
  Lanes sum[4] = {0};
  for (int i = 0; i < N; i += 4 * LANES)
    for (int k = 0; k < 4; k++) sum[k] += *(Lanes *)&a[i + k * LANES] * *(Lanes *)&b[i + k * LANES];
  Lanes all = (sum[0] + sum[1]) + (sum[2] + sum[3]);
  double s = 0.0;
  for (int l = 0; l < LANES; l++) s += all[l];
  return s;
}

/* Solves A x = r from x = 0; r becomes the residual. `ap` holds A p, then the preconditioned residual z. */
static double pcg(double *restrict x, double *restrict r, double *restrict p, double *restrict ap) {
  for (int i = 0; i < N; i++) p[i] = ap[i] = r[i] / (double)diag[i];
  double rz = dot(r, ap);
  for (int it = 0; it < ITERS; it++) {
    matvec(p, ap);
    double alpha = rz / dot(p, ap);
    for (int i = 0; i < N; i++) {
      x[i] += alpha * p[i];
      r[i] -= alpha * ap[i];
      ap[i] = r[i] / (double)diag[i];
    }
    double rz_new = dot(r, ap), beta = rz_new / rz;
    for (int i = 0; i < N; i++) p[i] = ap[i] + beta * p[i];
    rz = rz_new;
  }
  return dot(r, r);
}

/* Bit-reversed positions, and the twiddle factors of every level: level l has 2^l of them. */
#define LEVELS 7
static uint8_t bitrev[G];
static double twr[LEVELS][G / 2], twi[LEVELS][G / 2];

static void init_fft(void) {
  for (int i = 0; i < G; i++) {
    int r = 0, v = i;
    for (int b = 0; b < LEVELS; b++) { r = (r << 1) | (v & 1); v >>= 1; }
    bitrev[i] = (uint8_t)r;
  }
  for (int lvl = 0, span = 2; span <= G; span *= 2, lvl++) {
    double ang = 0.0 - 2.0 * PI / (double)span;
    for (int k = 0; k < span / 2; k++) {
      twr[lvl][k] = cos(ang * (double)k);
      twi[lvl][k] = sin(ang * (double)k);
    }
  }
}

/* Radix-2 FFT along one axis, eight lines side by side: elements of a line are `step` apart, lines `next`. */
static void fft_axis(double *re, double *im, int step, int next) {
  Lanes tr[G], ti[G];
  for (int line = 0; line < G; line += LANES) {
    double *lre = re + line * next, *lim = im + line * next;
    for (int i = 0; i < G; i++)
      for (int l = 0; l < LANES; l++) {
        tr[i][l] = lre[bitrev[i] * step + l * next];
        ti[i][l] = lim[bitrev[i] * step + l * next];
      }
    for (int lvl = 0, half = 1; half < G; half *= 2, lvl++)
      for (int start = 0; start < G; start += 2 * half)
        for (int k = 0; k < half; k++) {
          double wr = twr[lvl][k], wi = twi[lvl][k];
          int a = start + k, b = a + half;
          Lanes r = tr[b] * wr - ti[b] * wi, i = tr[b] * wi + ti[b] * wr;
          tr[b] = tr[a] - r; ti[b] = ti[a] - i;
          tr[a] += r; ti[a] += i;
        }
    for (int i = 0; i < G; i++)
      for (int l = 0; l < LANES; l++) {
        lre[i * step + l * next] = tr[i][l];
        lim[i * step + l * next] = ti[i][l];
      }
  }
}

static void fft2(double *re, double *im) {
  fft_axis(re, im, 1, G);
  fft_axis(re, im, G, 1);
}

int main(void) {
  static double x[N], r[N], p[N], ap[N];
  for (int i = 0; i < N; i++) r[i] = ((i * 7 + (i / G) * 13) % 17 - 8) / 8.0;
  build_system();
  double res = sqrt(pcg(x, r, p, ap)), xs = dot(x, x);

  /* The solver is done: its vectors now hold the spectrum of x and its filtered copy. */
  double *sre = x, *sim = r, *fre = p, *fim = ap;
  init_fft();
  memset(sim, 0, sizeof(r));
  fft2(sre, sim);

  const int cuts[3] = {64, 256, 1024};
  double energy = 0.0, corner = 0.0;
  for (int q = 0; q < 3; q++) {
    for (int k = 0; k < N; k++) {
      int ky = k / G, kx = k % G;
      int fy = ky <= G / 2 ? ky : G - ky;
      int fx = kx <= G / 2 ? kx : G - kx;
      int kept = fx * fx + fy * fy <= cuts[q];
      fre[k] = kept ? sre[k] / N : 0.0;
      fim[k] = kept ? sim[k] / N : 0.0;
    }
    fft2(fim, fre); /* with the parts exchanged it is the inverse transform */
    energy += dot(fre, fre);
    corner += fre[0] + fre[N / 2 + G / 2] + fre[N - 1];
  }

  long long cs = (long long)floor(sqrt(xs) * 1000000.0) + (long long)floor(energy * 1000.0) +
                 (long long)floor(corner * 1000000.0) + (long long)floor(res * 1000000000.0);
  printf("CHECKSUM=%lld\n", cs);
  return 0;
}
