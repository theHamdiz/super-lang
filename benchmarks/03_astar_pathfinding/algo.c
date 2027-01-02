/* 03_astar — 64×64 grid, 40 queries, binary min-heap */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define S 64
#define CELLS (S * S)
#define QUERIES 40
/* The grid has a border of walls, so that a step never leaves it. */
#define W (S + 2)
#define AREA (W * W)

static uint64_t rng = 10846167ULL;
static uint32_t next_cell(void) {
  rng = (rng * 1103515245ULL + 12345ULL) % 2147483648ULL;
  return (uint32_t)(rng % CELLS);
}

static uint32_t place(uint32_t cell) { return (cell / S + 1) * W + cell % S + 1; }

/* The cost of a wall is 0 from the start: no path is shorter. An entry of the heap is priority * AREA + place. */
static uint16_t fresh[AREA], cost[AREA];
static uint32_t heap[CELLS];
static uint32_t len;

static void push(uint32_t entry) {
  uint32_t i = len++;
  while (i > 0 && heap[(i - 1) / 2] > entry) {
    heap[i] = heap[(i - 1) / 2];
    i = (i - 1) / 2;
  }
  heap[i] = entry;
}

static uint32_t pop(void) {
  uint32_t top = heap[0], last = heap[--len], i = 0, child = 1;
  while (child < len) {
    child += heap[child + 1] < heap[child]; /* for the last child the other one is `last` itself */
    if (heap[child] >= last) break;
    heap[i] = heap[child];
    i = child;
    child = 2 * child + 1;
  }
  heap[i] = last;
  return top;
}

static uint32_t distance(uint32_t a, uint32_t b) {
  return (uint32_t)(abs((int)(a % W) - (int)(b % W)) + abs((int)(a / W) - (int)(b / W)));
}

static int astar(uint32_t start, uint32_t goal) {
  static const int STEPS[4] = {1, -1, W, -W};
  memcpy(cost, fresh, sizeof cost);
  len = 0;
  cost[start] = 0;
  push(distance(start, goal) * AREA + start);
  while (len > 0) {
    uint32_t cur = pop() % AREA;
    if (cur == goal) return cost[cur];
    uint32_t steps = cost[cur] + 1u;
    for (int d = 0; d < 4; d++) {
      uint32_t next = cur + (uint32_t)STEPS[d];
      if (steps >= cost[next]) continue;
      cost[next] = (uint16_t)steps;
      push((steps + distance(next, goal)) * AREA + next);
    }
  }
  return -1;
}

int main(void) {
  for (uint32_t i = 0; i < CELLS; i++) fresh[place(i)] = UINT16_MAX;
  for (int i = 0; i < CELLS / 5; i++) {
    uint32_t cell = next_cell();
    if (cell != 0 && cell != CELLS - 1) fresh[place(cell)] = 0;
  }
  long long cs = 0;
  for (int q = 0; q < QUERIES; q++) {
    uint32_t a = next_cell();
    uint32_t b = next_cell();
    while (!fresh[place(a)]) a = next_cell();
    while (!fresh[place(b)]) b = next_cell();
    cs += astar(place(a), place(b));
  }
  printf("CHECKSUM=%lld\n", cs);
  return 0;
}
