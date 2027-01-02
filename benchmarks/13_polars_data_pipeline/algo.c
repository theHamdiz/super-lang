/* 13_polars_data_pipeline — 64k orders: filter -> inner join -> group_by aggregates -> rolling-mean window */
#include <math.h>
#include <stdint.h>
#include <stdio.h>

#define ROWS 64000
#define CUSTOMERS 2000
#define KNOWN 1800
#define REGIONS 16
#define WINDOW 8
#define LANES 16 /* rows generated side by side */

typedef struct {
  int64_t tot, mx;
  uint64_t n;
  double sum_amt;
  double ring[WINDOW];
} Group;

/* The columns, each as narrow as its values allow; a float holds every multiple of 1/4 here exactly. */
static uint16_t cust[ROWS], amtq[ROWS];
static uint8_t qty[ROWS];
static float amt[ROWS];

/* One step of the generator, modulo 2^31; the random bits are above the lowest eight. */
static uint32_t lcg(uint32_t s) { return (s * 1103515245u + 12345u) & 0x7fffffffu; }

/* Fills the rows and returns the state after them. Every lane jumps LANES rows, of three numbers each, at once. */
static uint32_t generate(uint32_t rng) {
  uint32_t state[LANES], mul = 1, add = 0;
  for (int l = 0; l < LANES; l++) {
    state[l] = rng;
    for (int k = 0; k < 3; k++) { rng = lcg(rng); add = add * 1103515245u + 12345u; mul *= 1103515245u; }
  }
  for (int i = 0; i < ROWS; i += LANES)
    for (int l = 0; l < LANES; l++) {
      uint32_t c = lcg(state[l]), q = lcg(c), p = lcg(q);
      q = 1 + (q >> 8) % 9;
      p = q * ((p >> 8) % 400);
      cust[i + l] = (uint16_t)((c >> 8) % CUSTOMERS);
      qty[i + l] = (uint8_t)q;
      amtq[i + l] = (uint16_t)p;
      amt[i + l] = (float)p * 0.25f;
      state[l] = (state[l] * mul + add) & 0x7fffffffu;
    }
  return state[0];
}

int main(void) {
  uint32_t rng = generate(130013);
  /* dimension table: direct-address hash on customer id, -1 for an unknown customer */
  int8_t region_of[CUSTOMERS];
  for (int c = 0; c < CUSTOMERS; c++) {
    rng = lcg(rng);
    region_of[c] = c < KNOWN ? (int8_t)((rng >> 8) % REGIONS) : -1;
  }

  int64_t big = 0, joined = 0, roll_sum = 0, roll_cnt = 0;
  Group groups[REGIONS] = {0};
  for (int i = 0; i < ROWS; i++) {
    if (!(amt[i] >= 20.0f && qty[i] > 1)) continue;
    big++;
    int r = region_of[cust[i]];
    if (r < 0) continue;
    joined++;
    Group *g = &groups[r];
    g->tot += amtq[i];
    g->sum_amt += amt[i];
    g->mx = amtq[i] > g->mx ? amtq[i] : g->mx;
    g->ring[g->n % WINDOW] = amt[i];
    g->n++;
    if (g->n >= WINDOW) {
      double s = 0.0;
      for (int w = 0; w < WINDOW; w++) s += g->ring[(g->n + w) % WINDOW];
      roll_sum += (int64_t)floor(s / WINDOW * 1024.0);
      roll_cnt++;
    }
  }

  int64_t cs = big + joined * 3;
  for (int r = 0; r < REGIONS; r++) {
    const Group *g = &groups[r];
    if (g->n == 0) continue;
    double avg = g->sum_amt / (double)g->n;
    cs += (r + 1) * (g->tot + 7 * (int64_t)g->n + (int64_t)floor(avg * 1024.0) + 13 * g->mx);
  }
  cs += roll_sum + 5 * roll_cnt;
  printf("CHECKSUM=%lld\n", (long long)cs);
  return 0;
}
