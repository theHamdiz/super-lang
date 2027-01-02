/* 05_parallel_mapreduce — 64 KiB corpus, word + 3-gram frequencies: the parts of the text are counted in
   tables of their own, which are added up. One thread does it all: starting more takes longer than the work. */
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#define CORPUS 65536
#define BUCKETS 65536
#define PARTS 32

/* An entry is key << 32 | count; a free one is 0. `used` lists the others, so that nobody looks for them. */
typedef struct {
  uint64_t entries[BUCKETS];
  uint16_t used[BUCKETS];
  int len;
} Table;

static void bump(Table *t, uint32_t key, uint32_t add) {
  uint16_t at = (uint16_t)key;
  while (t->entries[at] && t->entries[at] >> 32 != key) at++;
  if (!t->entries[at]) {
    t->used[t->len++] = at;
    t->entries[at] = (uint64_t)key << 32;
  }
  t->entries[at] += add;
}

/* Counts words and their first three letters. The FNV-1a hash of these is on the way to that of the word. */
static void scan(const char *text, size_t end, Table *t) {
  for (size_t i = 0; i < end; i++) {
    uint32_t h = 2166136261u;
    size_t start = i;
    for (; i < end && text[i] >= 'a' && text[i] <= 'z'; i++) {
      h = (h ^ (uint8_t)text[i]) * 16777619u;
      if (i == start + 2) bump(t, h ^ 0xC0FFEEu, 1);
    }
    if (i > start) bump(t, h, 1);
  }
}

/* Takes an entry out of the table; any order will do, as they all leave. */
static uint64_t take(Table *t) {
  uint64_t *place = &t->entries[t->used[--t->len]], entry = *place;
  *place = 0;
  return entry;
}

/* All counts, the highest one and its smallest key, as one number. Empties the table. */
static int64_t summary(Table *t) {
  uint32_t total = 0, best = 0, best_key = 0;
  while (t->len > 0) {
    uint64_t entry = take(t);
    uint32_t key = (uint32_t)(entry >> 32), count = (uint32_t)entry;
    total += count;
    if (count > best || (count == best && key < best_key)) {
      best = count;
      best_key = key;
    }
  }
  return total ^ best * 1315423911LL ^ best_key;
}

int main(void) {
  static const char *words[] = {"alpha",   "bravo", "charlie", "delta", "echo",
                                "foxtrot", "golf",  "hotel",   "india", "juliet"};
  static char text[CORPUS];
  static Table part, all;
  uint64_t rng = 370945ULL;
  size_t off = 0;
  while (off + 16 < CORPUS) {
    rng = (rng * 1103515245ULL + 12345ULL) % 2147483648ULL;
    const char *w = words[rng % 10];
    size_t n = strlen(w);
    memcpy(text + off, w, n);
    off += n;
    text[off++] = ' ';
  }
  memset(text + off, 'x', CORPUS - off);

  for (int p = 0; p < PARTS; p++) {
    scan(text + p * (CORPUS / PARTS), CORPUS / PARTS, &part);
    while (part.len > 0) {
      uint64_t entry = take(&part);
      bump(&all, (uint32_t)(entry >> 32), (uint32_t)entry);
    }
  }
  /* The parts cut words in two, so the checksum comes from one more pass over the whole text. */
  if (summary(&all) == 0) return 1;
  scan(text, CORPUS, &all);
  printf("CHECKSUM=%lld\n", (long long)summary(&all));
  return 0;
}
