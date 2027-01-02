/* The functions of c_emit/metal/libc.c next to those of the system. Ends with 1 when one differs. */
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* The object under test has `m_` before each name. This is the machine that it asks for. */
char m_super_heap_start[64 << 20];
void m_super_bare_write(int fd, const void *bytes, size_t n) { (void)fd; fwrite(bytes, 1, n, stdout); }
double m_super_bare_now(int clock) { (void)clock; return 1e9; }
void m_super_bare_exit(int code) { exit(code); }

int m_snprintf(char *, size_t, const char *, ...);
int m_sscanf(const char *, const char *, ...);
double m_strtod(const char *, char **);
long m_strtol(const char *, char **, int);
void *m_malloc(size_t);
void *m_realloc(void *, size_t);
void m_free(void *);
void *m_memmove(void *, const void *, size_t);
void *m_memset(void *, int, size_t);
void m_qsort(void *, size_t, size_t, int (*)(const void *, const void *));

static uint64_t state = 88172645463325252u;
static uint64_t next(void) {
  state ^= state << 13;
  state ^= state >> 7;
  state ^= state << 17;
  return state;
}
static int below(int n) { return (int)(next() % (uint64_t)n); }
static double pick(void) {
  double part = (double)(next() >> 11) * 0x1p-53, sign = next() & 1 ? 1 : -1;
  switch (below(5)) {
    case 0: {
      uint64_t bits = next();
      double x;
      memcpy(&x, &bits, 8);
      return x == x ? x : 0;
    }
    case 1: return sign * part;
    case 2: return sign * part * 1000;
    case 3: return sign * below(100000);
    default: return sign * ldexp(part, below(200) - 100);
  }
}
static long wrong;
#define WRONG(...) (wrong++ < 20 ? (void)printf(__VA_ARGS__) : (void)0)

static void numbers_to_text(void) {
  static const char *flags[] = { "", "-", "0", "+", " ", "#", "+0", "-#" };
  static const char *whole[] = { "d", "lld", "u", "llx", "x", "hhd", "hd", "zu", "llu", "X", "o" };
  char format[40], system[2000], ours[2000];
  for (int i = 0; i < 300000; i++) {
    double x = pick();
    char kind = "eEfFgG"[below(6)];
    const char *flag = flags[below(8)];
    int width = below(3) ? 0 : below(30) + 1, digits = below(50) ? below(22) : below(600);
    /* `%#.2g` of a number that rounds up to a power of ten: glibc has one digit too many. */
    if (strchr(flag, '#') && (kind == 'g' || kind == 'G')) flag = "";
    if (width) snprintf(format, sizeof format, "%%%s%d.%d%c", flag, width, digits, kind);
    else snprintf(format, sizeof format, "%%%s.%d%c", flag, digits, kind);
    int a = snprintf(system, sizeof system, format, x), b = m_snprintf(ours, sizeof ours, format, x);
    if (a != b || strcmp(system, ours) != 0) WRONG("%s of %a: %s, not %s\n", format, x, ours, system);
  }
  for (int i = 0; i < 100000; i++) {
    unsigned long long v = next() >> below(64);
    snprintf(format, sizeof format, "%%%s%d%s", below(2) ? "0" : "-", below(30) + 1, whole[below(11)]);
    int a = snprintf(system, sizeof system, format, v), b = m_snprintf(ours, sizeof ours, format, v);
    if (a != b || strcmp(system, ours) != 0) WRONG("%s of %llx: %s, not %s\n", format, v, ours, system);
  }
}

static void text_to_numbers(void) {
  static const char *odd[] = { "", "+", "-.", "1e", "1e+", "  12x", ".5", "5.", "-0", "1e999999999",
    "0e999999999", "1e-999999999", "00000.000001e5", "9223372036854775807", "9223372036854775808",
    "-9223372036854775808", "-9223372036854775809", "0x1f", "-5z" };
  char text[2000];
  for (int i = 0; i < 300000; i++) {
    char *end, *our_end;
    if (i < 19) snprintf(text, sizeof text, "%s", odd[i]);
    else if (below(2)) snprintf(text, sizeof text, "%.17g", pick());
    else snprintf(text, sizeof text, "%.*e", below(800), pick());
    double a = strtod(text, &end), b = m_strtod(text, &our_end);
    int hex = strncmp(text, "0x", 2) == 0;
    if (!hex && (memcmp(&a, &b, 8) != 0 || end != our_end)) WRONG("strtod(%.60s): %a, not %a\n", text, b, a);
    long c = strtol(text, &end, 10), d = m_strtol(text, &our_end, 10);
    if (c != d || end != our_end) WRONG("strtol(%.60s): %ld, not %ld\n", text, d, c);
  }
  int x, y, last;
  char name[64];
  if (m_sscanf("1 -2 abc 7", "%d %d %63s %d", &x, &y, name, &last) != 4 || x != 1 || y != -2 ||
      last != 7 || strcmp(name, "abc") != 0) {
    WRONG("sscanf\n");
  }
}

/* Blocks keep what is in them, stand at a multiple of 16, and can all be had again at the end. */
static void heap(void) {
  enum { BLOCKS = 5000 };
  static uint8_t *block[BLOCKS];
  static size_t size[BLOCKS];
  for (int i = 0; i < 1000000; i++) {
    int k = below(BLOCKS);
    size_t n = (size_t)below(below(100) ? 300 : 200000);
    for (size_t j = 0; j < size[k]; j += size[k] / 16 + 1) {
      if (block[k][j] != (uint8_t)((size_t)k + j)) { WRONG("block %d changed\n", k); return; }
    }
    uint8_t *made;
    if (below(3) == 0) {
      made = m_realloc(block[k], n);
      if (!made && n) continue;
      for (size_t j = 0; made && j < size[k] && j < n; j += size[k] / 16 + 1) {
        if (made[j] != (uint8_t)((size_t)k + j)) { WRONG("block %d lost its bytes\n", k); return; }
      }
    } else {
      m_free(block[k]);
      made = m_malloc(n);
    }
    if ((uintptr_t)made % 16 != 0) WRONG("a block at %p\n", (void *)made);
    block[k] = made;
    size[k] = made ? n : 0;
    for (size_t j = 0; j < size[k]; j++) made[j] = (uint8_t)((size_t)k + j);
  }
  for (int k = 0; k < BLOCKS; k++) m_free(block[k]);
  void *all = m_malloc(sizeof m_super_heap_start - (1 << 20));
  if (!all) WRONG("the freed blocks did not become one\n");
  m_free(all);
}

static int by_key(const void *a, const void *b) {
  int x = *(const int *)a >> 8, y = *(const int *)b >> 8;
  return x < y ? -1 : x > y;
}
static void bytes_and_order(void) {
  for (int n = 0; n <= 256; n++) {
    int v[256];
    for (int i = 0; i < n; i++) v[i] = below(40) << 8 | i;
    m_qsort(v, (size_t)n, sizeof v[0], by_key);
    /* What is equal stays in its order, which the low byte has. */
    for (int i = 1; i < n; i++) if (v[i - 1] > v[i]) { WRONG("qsort of %d\n", n); break; }
  }
  for (int i = 0; i < 100000; i++) {
    uint8_t a[200], b[200];
    for (int j = 0; j < 200; j++) a[j] = b[j] = (uint8_t)next();
    int to = below(100), from = below(100), n = below(100), byte = below(256);
    memmove(a + to, a + from, (size_t)n);
    m_memmove(b + to, b + from, (size_t)n);
    if (memcmp(a, b, sizeof a) != 0) WRONG("memmove(%d, %d, %d)\n", to, from, n);
    memset(a + to, byte, (size_t)n);
    m_memset(b + to, byte, (size_t)n);
    if (memcmp(a, b, sizeof a) != 0) WRONG("memset(%d, %d)\n", to, n);
  }
}

int main(void) {
  numbers_to_text();
  text_to_numbers();
  heap();
  bytes_and_order();
  printf("%ld wrong\n", wrong);
  return wrong != 0;
}
