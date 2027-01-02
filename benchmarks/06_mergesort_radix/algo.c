/* 06_mergesort_radix — sort 50000 u64, verify + checksum */
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

#define N 50000

static uint64_t rng = 395799ULL;
static uint32_t next_u(void) {
  rng = (rng * 1103515245ULL + 12345ULL) % 2147483648ULL;
  return (uint32_t)rng;
}

/* Merges the sorted halves of `a` from both ends at once: `i` counts the values that the front took from
   the left half, `j` those that the back took from the right one. No half can run out before the middle,
   and there is no branch on a value. */
static void merge(const uint64_t *a, uint64_t *out, ptrdiff_t n) {
  ptrdiff_t half = n / 2, i = 0, j = 0;
  const uint64_t *left = a, *right = a + half;
  for (ptrdiff_t k = 0; k < half; k++) {
    uint64_t x = left[i], y = right[k - i];
    out[k] = x <= y ? x : y;
    i += x <= y;
    uint64_t u = left[half - 1 - k + j], v = right[n - half - 1 - j];
    out[n - 1 - k] = u <= v ? v : u;
    j += u <= v;
  }
  if (n % 2) out[half] = i < j ? left[i] : right[half - i];
}

/* Sorts `a` into `out`, which is `a` itself or `other`. The halves are sorted into the opposite one. */
static void mergesort(uint64_t *a, uint64_t *other, uint64_t *out, ptrdiff_t n) {
  if (n <= 3) {
    uint64_t x = a[0], y = a[n / 2], z = a[n - 1];
    uint64_t low = x < y ? x : y, high = x < y ? y : x;
    uint64_t mid = high < z ? high : z, top = high < z ? z : high;
    out[n - 1] = top;
    out[n / 2] = n < 3 ? top : low < mid ? mid : low;
    out[0] = low < mid ? low : mid;
    return;
  }
  ptrdiff_t half = n / 2;
  uint64_t *from = out == a ? other : a;
  mergesort(a, other, from, half);
  mergesort(a + half, other + half, from + half, n - half);
  merge(from, out, n);
}

int main(void) {
  uint64_t *a = malloc(sizeof(uint64_t) * N);
  uint64_t *other = malloc(sizeof(uint64_t) * N);
  if (!a || !other) return 1;
  for (int i = 0; i < N; i++) a[i] = next_u();
  mergesort(a, other, a, N);
  uint64_t cs = 0;
  int ok = 1;
  for (int i = 0; i < N; i++) {
    cs ^= a[i] & 0xffffffffULL;
    cs = cs * 131 + (a[i] >> 32);
    if (i > 0 && a[i] < a[i - 1]) ok = 0;
  }
  printf("CHECKSUM=%lld\n", (long long)(cs ^ (uint64_t)ok));
  free(a);
  free(other);
  return 0;
}
