/* The functions of c_emit/metal/math.c next to those of libquadmath, which has 113 bits: every
 * result has to be the nearest number. Ends with 1 when one is not. */
#include <math.h>
#include <quadmath.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#define ONE(X) \
  X(fabs) X(sqrt) X(floor) X(ceil) X(trunc) X(round) X(rint) X(exp) X(exp2) X(log) X(log2) \
  X(log10) X(cbrt) X(sin) X(cos) X(tan) X(asin) X(acos) X(atan) X(sinh) X(cosh) X(tanh)
#define TWO(X) X(fmod) X(pow) X(atan2) X(hypot)

/* The object under test has `m_` before each name. This is the machine that it asks for. */
char m_super_heap_start[1];
void m_super_bare_write(int fd, const void *bytes, size_t n) { (void)fd, (void)bytes, (void)n; }
double m_super_bare_now(int clock) { (void)clock; return 0; }
void m_super_bare_exit(int code) { (void)code; }

#define DECLARE(f) double m_##f(double);
ONE(DECLARE)
#undef DECLARE
#define DECLARE(f) double m_##f(double, double);
TWO(DECLARE)

static uint64_t state = 88172645463325252u;
static uint64_t next(void) {
  state ^= state << 13;
  state ^= state >> 7;
  state ^= state << 17;
  return state;
}
static double pick(int how) {
  double part = (double)(next() >> 11) * 0x1p-53, sign = next() & 1 ? 1 : -1;
  switch (how % 5) {
    case 0: {
      uint64_t bits = next();
      double x;
      memcpy(&x, &bits, 8);
      return x;
    }
    case 1: return sign * part;
    case 2: return sign * part * 50;
    case 3: return sign * part * 1000;
    default: return sign * (double)(next() % 2000) / (double)(next() % 16 + 1);
  }
}
static long wrong;
static void check(const char *name, double x, double y, double got, double wanted) {
  if (memcmp(&got, &wanted, 8) == 0 || (got != got && wanted != wanted)) return;
  if (wrong++ < 20) printf("%s(%a, %a) is %a, not %a\n", name, x, y, got, wanted);
}

int main(void) {
  const int tries = 40000;
  static const double special[] = { 0.0, -0.0, 1, -1, 0.5, -0.5, 2, 3, -3, 1e22, INFINITY, -INFINITY,
    NAN, 0x1p-1074, -0x1p-1074, 0x1p-1022, 0x1.fffffffffffffp1023 };
  const int n = sizeof special / sizeof special[0];
#define CHECK(f) \
  for (int i = 0; i < tries + n; i++) { \
    double x = i < n ? special[i] : pick(i); \
    check(#f, x, 0, m_##f(x), (double)f##q(x)); \
  }
  ONE(CHECK)
#undef CHECK
#define CHECK(f) \
  for (int i = 0; i < tries + n * n; i++) { \
    double x = i < n * n ? special[i / n] : pick(i), y = i < n * n ? special[i % n] : pick(i / 5); \
    check(#f, x, y, m_##f(x, y), (double)f##q(x, y)); \
  }
  TWO(CHECK)
  printf("%ld wrong\n", wrong);
  return wrong != 0;
}
