/* Tries what `metal/linux.c` has against the plainest version of each function. */
static uint64_t seed = 88172645463325252u;
static uint64_t roll(void) {
  seed ^= seed << 13, seed ^= seed >> 7, seed ^= seed << 17;
  return seed;
}
static void fail(const char *what, long a, long b) {
  printf("%s is wrong: %ld %ld\n", what, a, b);
  exit(1);
}
#define CHECK(ok, a, b) do { if (!(ok)) fail(#ok, (long)(a), (long)(b)); } while (0)

enum { ROOM = 1200 };
static uint8_t one[ROOM], two[ROOM], want[ROOM];
static void moves(void) {
  for (int round = 0; round < 15000; round++) {
    size_t n = roll() % (round % 3 ? 80 : 700), a = roll() % 300, b = roll() % 300;
    for (int i = 0; i < ROOM; i++) one[i] = want[i] = (uint8_t)roll();
    /* Within one array, where the two places may overlap. */
    for (size_t i = 0; i < n; i++) want[b + i] = one[a + i];
    void *volatile to = one + b;
    CHECK(memmove(to, one + a, n) == to, a, n);
    for (int i = 0; i < ROOM; i++) CHECK(one[i] == want[i], i, n);
    for (int i = 0; i < ROOM; i++) two[i] = want[i] = 7;
    for (size_t i = 0; i < n; i++) want[b + i] = one[a + i];
    memcpy(two + b, one + a, n);
    for (int i = 0; i < ROOM; i++) CHECK(two[i] == want[i], i, n);
    int c = (int)(roll() & 255);
    for (size_t i = 0; i < n; i++) want[a + i] = (uint8_t)c;
    memset(two + a, c - 256, n);
    for (int i = 0; i < ROOM; i++) CHECK(two[i] == want[i], i, n);
  }
}
static void looks(void) {
  /* At the end of memory: what comes after must not be read. */
  enum { PAGE = 4096 };
  uint8_t *page = sup_pages(2 * PAGE), *end = page + PAGE;
  CHECK(page && !sup_refused(sup_ask(SUP_MUNMAP, (long)end, PAGE, 0, 0, 0, 0)), page, 0);
  for (int round = 0; round < 15000; round++) {
    size_t n = roll() % 200, space = roll() % 3 ? 0 : roll() % 40;
    uint8_t *text = end - 1 - n - space;
    for (size_t i = 0; i < n; i++) text[i] = (uint8_t)(1 + roll() % 5);
    text[n] = 0;
    for (size_t i = 0; i < space; i++) text[n + 1 + i] = (uint8_t)roll();
    CHECK(strlen((char *)text) == n, n, space);
    CHECK(strnlen((char *)text, n / 2) == n / 2, n, space);
    int c = (int)(roll() % 7);
    size_t at = 0, m = roll() % (n + 1);
    while (at < m && text[at] != c) at++;
    CHECK(memchr(text, c, m) == (at < m ? text + at : NULL), m, c);
    memcpy(one, text, n);
    if (n) {
      size_t i = roll() % n;
      one[i] = (uint8_t)(1 + roll() % 5);
      int order = one[i] == text[i] ? 0 : one[i] < text[i] ? -1 : 1;
      CHECK(memcmp(one, text, n) == order, n, i);
      CHECK(memcmp(one, text, i) == 0, n, i);
    }
  }
  memset(one, 1, 9);
  CHECK(memchr(one + 3, 1, SIZE_MAX) == one + 3, 0, 0);
}

enum { MANY = 3000 };
static struct { uint8_t *at; size_t n; uint8_t with; } held[MANY];
static size_t some_size(void) {
  switch (roll() % 12) {
    case 0: return roll() % 60000;
    case 1: return roll() % 3000;
    case 2: return roll() % 60 == 0 ? roll() % 3000000 : roll() % 200000;
    default: return roll() % 200;
  }
}
static void holds(int i) {
  for (size_t k = 0; k < held[i].n; k += held[i].n < 5000 ? 1 : 97) CHECK(held[i].at[k] == held[i].with, i, k);
}
static void fill(int i) {
  CHECK(held[i].at && ((uintptr_t)held[i].at & 15) == 0, i, held[i].n);
  CHECK(malloc_usable_size(held[i].at) >= held[i].n, i, held[i].n);
  memset(held[i].at, held[i].with = (uint8_t)roll(), held[i].n);
}
static void blocks(int rounds) {
  for (int round = 0; round < rounds; round++) {
    int i = (int)(roll() % MANY);
    if (held[i].at) holds(i);
    switch (roll() % 5) {
      case 0: case 1:
        free(held[i].at);
        held[i].at = malloc(held[i].n = some_size());
        break;
      case 2:
        free(held[i].at);
        held[i].at = calloc(1, held[i].n = some_size());
        for (size_t k = 0; k < held[i].n; k++) CHECK(held[i].at[k] == 0, held[i].n, k);
        break;
      case 3: {
        size_t n = some_size(), same = held[i].at ? (n < held[i].n ? n : held[i].n) : 0;
        held[i].at = realloc(held[i].at, n);
        held[i].n = same;
        holds(i);
        held[i].n = n;
        break;
      }
      default:
        free(held[i].at);
        held[i].at = NULL, held[i].n = 0;
        continue;
    }
    fill(i);
    if (round % 50000 == 49999) {
      for (int k = 0; k < MANY; k++) if (held[k].at) holds(k), free(held[k].at), held[k].at = NULL, held[k].n = 0;
    }
  }
}
static char *const named[] = { "addresses", "that", "the", "start", "has to put right" };
int main(int argc, char **argv) {
  CHECK(argc == 2 && strcmp(argv[1], "an argument") == 0, argc, 0);
  CHECK(strcmp(getenv("SUPER_TEST_WORD"), "a word") == 0 && !getenv("SUPER_TEST_WOR"), 0, 0);
  CHECK(strlen(named[argc + 2]) == 16, 0, 0);
  moves();
  looks();
  blocks(120000);
  void *volatile none = malloc(PTRDIFF_MAX);
  CHECK(none == NULL && errno == ENOMEM, errno, 0);
  none = calloc((size_t)1 << 40, (size_t)1 << 40);
  CHECK(none == NULL, 0, 0);
  /* The place after the heap is taken, so the rest of it has to lie elsewhere. */
  long end = sup_ask(SUP_BRK, 0, 0, 0, 0, 0, 0);
  enum { FIXED = 0x32 };
  (void)sup_ask(SUP_MMAP, (end + 4095) & ~4095l, 4096, 0, FIXED, -1, 0);
  blocks(120000);
  CHECK(sup_heap_elsewhere, 0, 0);
  for (int i = 0; i < 3000; i++) printf("%d\n", i);
  (void)fflush(stdout);
  return 0;
}
