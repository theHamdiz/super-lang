/* 02_mandelbrot — 1024×1024 maxiter 128, threads take every n-th row, 32 points of a row at a time */
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <unistd.h>

#define W 1024
#define H 1024
#define MAXIT 128
#define LANES 8
#define VECTORS 4
#define MAX_THREADS 64

typedef double Reals __attribute__((vector_size(8 * LANES)));
typedef int64_t Ints __attribute__((vector_size(8 * LANES)));

typedef struct {
  int first, step;
  int64_t sum;
} Job;

/* A block of points runs until the last of them has escaped; `inside` is -1 for those still counting. */
static int64_t row(int y) {
  double cy = ((double)y / (double)H) * 2.0 - 1.0;
  Ints count = {0};
  for (int x = 0; x < W; x += VECTORS * LANES) {
    Reals cx[VECTORS], zx[VECTORS] = {0}, zy[VECTORS] = {0};
    Ints inside[VECTORS];
    for (int v = 0; v < VECTORS; v++) {
      for (int i = 0; i < LANES; i++) cx[v][i] = ((double)(x + v * LANES + i) / (double)W) * 3.5 - 2.5;
      inside[v] = ~(Ints){0};
    }
    int64_t left = 1;
    for (int it = 0; it < MAXIT && left; it++) {
      Ints any = {0};
#pragma GCC unroll 4
      for (int v = 0; v < VECTORS; v++) {
        Reals zx2 = zx[v] * zx[v], zy2 = zy[v] * zy[v];
        inside[v] &= zx2 + zy2 <= 4.0;
        count -= inside[v];
        any |= inside[v];
        zy[v] = 2.0 * zx[v] * zy[v] + cy;
        zx[v] = zx2 - zy2 + cx[v];
      }
      left = 0;
      for (int i = 0; i < LANES; i++) left |= any[i];
    }
  }
  int64_t sum = 0;
  for (int i = 0; i < LANES; i++) sum += count[i];
  return sum;
}

static void *work(void *arg) {
  Job *job = arg;
  int64_t sum = 0;
  for (int y = job->first; y < H; y += job->step) sum += row(y);
  job->sum = sum;
  return NULL;
}

int main(void) {
  /* Two hardware threads share the vector units of one core. */
  int n = (int)sysconf(_SC_NPROCESSORS_ONLN) / 2;
  n = n < 1 ? 1 : n > MAX_THREADS ? MAX_THREADS : n;
  pthread_t threads[MAX_THREADS];
  Job jobs[MAX_THREADS];
  for (int t = 0; t < n; t++) {
    jobs[t] = (Job){.first = t, .step = n};
    if (t > 0) pthread_create(&threads[t], NULL, work, &jobs[t]);
  }
  work(&jobs[0]);
  int64_t cs = jobs[0].sum;
  for (int t = 1; t < n; t++) {
    pthread_join(threads[t], NULL);
    cs += jobs[t].sum;
  }
  printf("CHECKSUM=%lld\n", (long long)cs);
  return 0;
}
