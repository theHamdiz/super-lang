/* Mathematics for a processor without a C library.
 *
 * Every function calculates with about 106 bits, as the sum of two doubles, and rounds once at the
 * end. So the result is the closest double in all but the rarest cases, and the same on every
 * processor. That takes longer than a table would, and needs no table.
 */
#if defined(SUPER_METAL)

typedef struct { double hi, lo; } SupTwo;

static inline uint64_t sup_bits(double x) { uint64_t u; __builtin_memcpy(&u, &x, 8); return u; }
static inline double sup_of_bits(uint64_t u) { double x; __builtin_memcpy(&x, &u, 8); return x; }
static inline double sup_pow2(int e) { return sup_of_bits((uint64_t)(e + 1023) << 52); }

/* `a + b` exactly, for |a| >= |b|. */
static inline SupTwo sup_two(double a, double b) {
  double s = a + b;
  return (SupTwo){ s, b - (s - a) };
}
static inline SupTwo sup_sum(double a, double b) {
  double s = a + b, t = s - a;
  return (SupTwo){ s, (a - (s - t)) + (b - t) };
}
/* `a * b` exactly. */
static inline SupTwo sup_product(double a, double b) {
  double p = a * b;
  double s = 134217729.0 * a, t = 134217729.0 * b;
  double ah = s - (s - a), bh = t - (t - b), al = a - ah, bl = b - bh;
  return (SupTwo){ p, ((ah * bh - p) + ah * bl + al * bh) + al * bl };
}
static SupTwo sup_add(SupTwo a, SupTwo b) {
  SupTwo s = sup_sum(a.hi, b.hi), t = sup_sum(a.lo, b.lo);
  s = sup_two(s.hi, s.lo + t.hi);
  return sup_two(s.hi, s.lo + t.lo);
}
static inline SupTwo sup_minus(SupTwo a) { return (SupTwo){ -a.hi, -a.lo }; }
static SupTwo sup_times(SupTwo a, SupTwo b) {
  SupTwo p = sup_product(a.hi, b.hi);
  return sup_two(p.hi, p.lo + (a.hi * b.lo + a.lo * b.hi));
}
static SupTwo sup_over(SupTwo a, SupTwo b) {
  double q1 = a.hi / b.hi;
  SupTwo r = sup_add(a, sup_minus(sup_times(b, (SupTwo){ q1, 0 })));
  double q2 = r.hi / b.hi;
  r = sup_add(r, sup_minus(sup_times(b, (SupTwo){ q2, 0 })));
  SupTwo q = sup_two(q1, q2);
  return sup_two(q.hi, q.lo + r.hi / b.hi);
}
static inline SupTwo sup_scale(SupTwo a, double by) { return (SupTwo){ a.hi * by, a.lo * by }; }

static const SupTwo SUP_LN2 = { 0x1.62e42fefa39efp-1, 0x1.abc9e3b39803fp-56 };
static const SupTwo SUP_LN10 = { 0x1.26bb1bbb55516p+1, -0x1.f48ad494ea3e9p-53 };
static const SupTwo SUP_HALF_PI = { 0x1.921fb54442d18p+0, 0x1.1a62633145c07p-54 };

static double sup_fabs(double x) { return sup_of_bits(sup_bits(x) & ~(1ull << 63)); }

/* Toward zero: the bits below one are cleared. */
static double sup_trunc(double x) {
  uint64_t u = sup_bits(x);
  int e = (int)(u >> 52 & 0x7ff) - 1023;
  if (e >= 52) return x;
  if (e < 0) return sup_of_bits(u & (1ull << 63));
  return sup_of_bits(u & ~(0xfffffffffffffull >> e));
}
static double sup_floor(double x) {
  double t = sup_trunc(x);
  return t > x ? t - 1.0 : t;
}
static double sup_ceil(double x) {
  double t = sup_trunc(x);
  if (t < x) t += 1.0;
  return t == 0.0 ? __builtin_copysign(0.0, x) : t;
}
static double sup_round(double x) {
  double t = sup_trunc(x);
  if (sup_fabs(x - t) >= 0.5) t += __builtin_copysign(1.0, x);
  return t;
}
double (rint)(double x) {
  if (!(sup_fabs(x) < 0x1p52)) return x;
  double t = sup_trunc(x), left = sup_fabs(x - t);
  if (left > 0.5 || (left == 0.5 && fmod(t, 2.0) != 0.0)) t += __builtin_copysign(1.0, x);
  return t;
}
double (fabs)(double x) { return sup_fabs(x); }
double (trunc)(double x) { return sup_trunc(x); }
double (floor)(double x) { return sup_floor(x); }
double (ceil)(double x) { return sup_ceil(x); }
double (round)(double x) { return sup_round(x); }
/* Not by the names above: a compiler makes `(float)floor((double)x)` a call of `floorf`. */
float (fabsf)(float x) { return (float)sup_fabs((double)x); }
float (truncf)(float x) { return (float)sup_trunc((double)x); }
float (floorf)(float x) { return (float)sup_floor((double)x); }
float (ceilf)(float x) { return (float)sup_ceil((double)x); }
float (roundf)(float x) { return (float)sup_round((double)x); }

double frexp(double x, int *e) {
  *e = 0;
  if (x == 0.0 || !isfinite(x)) return x;
  uint64_t u = sup_bits(x);
  int have = (int)(u >> 52 & 0x7ff);
  if (have == 0) {
    u = sup_bits(x * 0x1p54);
    have = (int)(u >> 52 & 0x7ff) - 54;
  }
  *e = have - 1022;
  return sup_of_bits((u & ~(0x7ffull << 52)) | 1022ull << 52);
}
double ldexp(double x, int e) {
  if (e > 1023) {
    x *= 0x1p1023, e -= 1023;
    if (e > 1023) { x *= 0x1p1023, e -= 1023; if (e > 1023) e = 1023; }
  } else if (e < -1022) {
    /* Not into the small numbers before the last step, which rounds. */
    x *= 0x1p-1022 * 0x1p53, e += 1022 - 53;
    if (e < -1022) { x *= 0x1p-1022 * 0x1p53, e += 1022 - 53; if (e < -1022) e = -1022; }
  }
  return x * sup_pow2(e);
}
/* `a * 2^e`, rounded once. */
static double sup_to_one(SupTwo a, int e) {
  double x = a.hi + a.lo;
  if (e >= -960 || x == 0.0) return ldexp(x, e);
  /* The result may have fewer bits. Adding a number of the right size cuts them off. */
  int at;
  (void)frexp(x, &at);
  if (at + e > -1022) return ldexp(x, e);
  if (at + e < -1080) return __builtin_copysign(0.0, x);
  double big = __builtin_copysign(ldexp(1.0, -1022 - e), x);
  SupTwo s = sup_sum(big, a.hi);
  double all = s.hi + (s.lo + a.lo);
  return ldexp(all - big, e);
}

#if defined(__x86_64__) && !defined(SUPER_SOFT_SQRT)
static double sup_sqrt(double x) { __asm__("sqrtsd %1, %0" : "=x"(x) : "x"(x)); return x; }
#elif defined(__aarch64__)
static double sup_sqrt(double x) { __asm__("fsqrt %d0, %d1" : "=w"(x) : "w"(x)); return x; }
#elif defined(__riscv_flen) && __riscv_flen >= 64
static double sup_sqrt(double x) { __asm__("fsqrt.d %0, %1" : "=f"(x) : "f"(x)); return x; }
#else
static double sup_sqrt(double x) {
  if (x == 0.0 || !(x > 0.0) || isinf(x)) return x == 0.0 || x > 0.0 ? x : NAN;
  /* x = m * 2^e with an even e, and the root of m * 2^56 has 55 bits: two more than the result, and
     what is left over tells how to round. */
  int e;
  uint64_t m = (sup_bits(frexp(x, &e)) & 0xfffffffffffffull) | 1ull << 52, root = 0, rest = 0;
  e -= 53;
  if (e & 1) m <<= 1, e -= 1;
  for (int from = 52; from >= -56; from -= 2) {
    rest = rest << 2 | (from >= 0 ? m >> from & 3 : 0);
    uint64_t try = root << 2 | 1;
    root <<= 1;
    if (rest >= try) rest -= try, root |= 1;
  }
  uint64_t cut = root & 3;
  root >>= 2;
  if (cut > 2 || (cut == 2 && (rest || (root & 1)))) root++;
  return ldexp((double)root, e / 2 - 26);
}
#endif
double (sqrt)(double x) { return sup_sqrt(x); }
float (sqrtf)(float x) { return (float)sup_sqrt((double)x); }
static SupTwo sup_root(SupTwo a) {
  if (a.hi <= 0.0) return (SupTwo){ 0, 0 };
  double r = sqrt(a.hi);
  SupTwo left = sup_add(a, sup_minus(sup_product(r, r)));
  return sup_two(r, left.hi / (2.0 * r));
}

double fmod(double x, double y) {
  if (y == 0.0 || !isfinite(x) || isnan(y)) return NAN;
  if (isinf(y) || fabs(x) < fabs(y)) return x;
  int ex, ey;
  uint64_t a = (uint64_t)(fabs(frexp(x, &ex)) * 0x1p53), b = (uint64_t)(fabs(frexp(y, &ey)) * 0x1p53);
  for (int i = ex - ey; ; i--) {
    if (a >= b) a -= b;
    if (i <= 0 || a == 0) break;
    a <<= 1;
  }
  return __builtin_copysign(ldexp((double)a, ey - 53), x);
}

/* e^x = (1 + the result) * 2^k */
static SupTwo sup_exp(SupTwo x, int *k) {
  double n = rint(x.hi * 0x1.71547652b82fep+0);
  *k = (int)n;
  /* `n * ln 2` with the first 40 bits of ln 2 apart: that part is exact. */
  SupTwo r = sup_sum(x.hi, -n * 0x1.62e42fefa2000p-1);
  r = sup_add(r, (SupTwo){ x.lo, 0 });
  r = sup_add(r, sup_minus(sup_product(n, 0x1.9ef35793c7673p-41)));
  r = sup_add(r, (SupTwo){ -n * 0x1.f97b57a079a19p-103, 0 });
  r = sup_scale(r, 0x1p-6);
  SupTwo term = r, sum = r;
  for (int i = 2; i < 14; i++) {
    term = sup_over(sup_times(term, r), (SupTwo){ i, 0 });
    sum = sup_add(sum, term);
  }
  /* (1 + s)^2 = 1 + (2s + s^2) */
  for (int i = 0; i < 6; i++) sum = sup_add(sup_scale(sum, 2.0), sup_times(sum, sum));
  return sum;
}
static inline SupTwo sup_one_more(SupTwo a) { return sup_add((SupTwo){ 1, 0 }, a); }
static double sup_exp_of(SupTwo x) {
  if (isnan(x.hi)) return x.hi;
  if (x.hi > 710.0) return INFINITY;
  if (x.hi < -746.0) return 0.0;
  int k;
  SupTwo s = sup_exp(x, &k);
  return sup_to_one(sup_one_more(s), k);
}
double exp(double x) { return sup_exp_of((SupTwo){ x, 0 }); }
double exp2(double x) {
  if (x == rint(x) && fabs(x) < 2000.0) return ldexp(1.0, (int)x);
  if (!(fabs(x) < 2000.0)) return exp(x);
  return sup_exp_of(sup_times(SUP_LN2, (SupTwo){ x, 0 }));
}

/* ln x = the result + e * ln 2, for a finite x above zero. */
static SupTwo sup_log_part(double x, int *e) {
  double m = frexp(x, e);
  if (m < 0x1.6a09e667f3bcdp-1) m *= 2.0, *e -= 1;
  SupTwo s = sup_over((SupTwo){ m - 1.0, 0 }, sup_sum(m, 1.0)), s2 = sup_times(s, s);
  SupTwo sum = { 0, 0 };
  for (int i = 43; i > 1; i -= 2) {
    sum = sup_times(sup_add(sum, sup_over((SupTwo){ 1, 0 }, (SupTwo){ i, 0 })), s2);
  }
  return sup_scale(sup_add(s, sup_times(sum, s)), 2.0);
}
static SupTwo sup_log(double x) {
  int e;
  SupTwo part = sup_log_part(x, &e);
  return e ? sup_add(sup_times(SUP_LN2, (SupTwo){ e, 0 }), part) : part;
}
/* What a logarithm of `x` is when no calculation can tell, or 0 when one can. */
static double sup_log_edge(double x) {
  if (x == 0.0) return -INFINITY;
  if (x < 0.0) return NAN;
  return isfinite(x) ? 0.0 : x;
}
double log(double x) {
  double edge = sup_log_edge(x);
  return edge != 0.0 ? edge : sup_log(x).hi;
}
double log2(double x) {
  double edge = sup_log_edge(x);
  if (edge != 0.0) return edge;
  int e;
  SupTwo part = sup_over(sup_log_part(x, &e), SUP_LN2);
  return sup_add((SupTwo){ e, 0 }, part).hi;
}
double log10(double x) {
  double edge = sup_log_edge(x);
  return edge != 0.0 ? edge : sup_over(sup_log(x), SUP_LN10).hi;
}

double pow(double x, double y) {
  if (y == 0.0 || x == 1.0) return 1.0;
  if (isnan(x) || isnan(y)) return NAN;
  bool whole = y == rint(y), odd = whole && fabs(y) < 0x1p53 && fmod(y, 2.0) != 0.0;
  double size = fabs(x), sign = x < 0.0 || (x == 0.0 && signbit(x)) ? (odd ? -1.0 : 1.0) : 1.0;
  if (isinf(y)) return size == 1.0 ? 1.0 : (size > 1.0) == (y > 0.0) ? INFINITY : 0.0;
  if (size == 0.0 || isinf(size)) return sign * ((size == 0.0) == (y < 0.0) ? INFINITY : 0.0);
  if (x < 0.0 && !whole) return NAN;
  if (size == 1.0) return sign;
  if (whole && fabs(y) <= 64.0) {
    /* By multiplication, which is exact as long as the result has 106 bits. */
    int e, n = (int)fabs(y);
    SupTwo base = { frexp(size, &e), 0 }, out = { 1, 0 };
    int64_t all = (int64_t)e * n;
    for (; n; n >>= 1) {
      if (n & 1) out = sup_times(out, base);
      base = sup_times(base, base);
    }
    if (y < 0.0) out = sup_over((SupTwo){ 1, 0 }, out), all = -all;
    if (all > 2000) return sign * INFINITY;
    if (all < -2000) return sign * 0.0;
    return sign * sup_to_one(out, (int)all);
  }
  SupTwo l = sup_log(size);
  double about = l.hi * y;
  if (about > 710.0) return sign * INFINITY;
  if (about < -746.0) return sign * 0.0;
  return sign * sup_exp_of(sup_times(l, (SupTwo){ y, 0 }));
}
double cbrt(double x) {
  if (x == 0.0 || !isfinite(x)) return x;
  int e;
  double m = frexp(fabs(x), &e);
  while (e % 3) m *= 2.0, e--;
  double y = 0.5 + m * 0.25;
  for (int i = 0; i < 8; i++) y -= (y * y * y - m) / (3.0 * y * y);
  SupTwo left = sup_add(sup_times(sup_product(y, y), (SupTwo){ y, 0 }), (SupTwo){ -m, 0 });
  y = sup_two(y, -left.hi / (3.0 * y * y)).hi;
  return __builtin_copysign(ldexp(y, e / 3), x);
}
double hypot(double x, double y) {
  if (isinf(x) || isinf(y)) return INFINITY;
  if (isnan(x) || isnan(y)) return NAN;
  x = fabs(x), y = fabs(y);
  if (x < y) { double t = x; x = y; y = t; }
  if (y == 0.0) return x;
  int e;
  x = frexp(x, &e), y = ldexp(y, -e);
  return sup_to_one(sup_root(sup_add(sup_product(x, x), sup_product(y, y))), e);
}

/* The first 1408 bits of 2/pi. */
static const uint32_t SUP_TWO_OVER_PI[] = {
  0xa2f9836e, 0x4e441529, 0xfc2757d1, 0xf534ddc0, 0xdb629599, 0x3c439041, 0xfe5163ab, 0xdebbc561,
  0xb7246e3a, 0x424dd2e0, 0x06492eea, 0x09d1921c, 0xfe1deb1c, 0xb129a73e, 0xe88235f5, 0x2ebb4484,
  0xe99c7026, 0xb45f7e41, 0x3991d639, 0x835339f4, 0x9c845f8b, 0xbdf9283b, 0x1ff897ff, 0xde05980f,
  0xef2f118b, 0x5a0a6d1f, 0x6d367ecf, 0x27cb09b7, 0x4f463f66, 0x9e5fea2d, 0x7527bac7, 0xebe5f17b,
  0x3d0739f7, 0x8a5292ea, 0x6bfb5fb1, 0x1f8d5d08, 0x56033046, 0xfc7b6bab, 0xf0cfbc20, 0x9af4361d,
  0xa9e39161, 0x5ee61b08, 0x6599855f, 0x14a06840,
};
/* `x` less the closest multiple of a right angle, and which multiple that is, modulo 4. */
static SupTwo sup_angle(double x, int *quarter) {
  *quarter = 0;
  if (fabs(x) <= 0x1.921fb54442d18p-1) return (SupTwo){ x, 0 };
  uint64_t m = (sup_bits(x) & 0xfffffffffffffull) | 1ull << 52;
  int e = (int)(sup_bits(x) >> 52 & 0x7ff) - 1075;
  /* |x| * 2/pi = m * 2^e * the table. Words that only give multiples of 4 are left out, and the
     eight after them have more bits than the result needs. */
  int from = e > 2 ? (e - 2) / 32 : 0, places = 32 * (from + 8) - e;
  uint32_t all[10] = { 0 };
  for (int part = 0; part < 2; part++) {
    uint32_t by = (uint32_t)(m >> (32 * part));
    uint64_t carry = 0;
    for (int i = 0; i < 8; i++) {
      carry += (uint64_t)by * SUP_TWO_OVER_PI[from + 7 - i] + all[i + part];
      all[i + part] = (uint32_t)carry;
      carry >>= 32;
    }
    all[8 + part] = (uint32_t)carry;
  }
  int word = places / 32, bit = places % 32;
  uint64_t top = (uint64_t)all[word] | (word < 9 ? (uint64_t)all[word + 1] << 32 : 0);
  int q = (int)(top >> bit & 3);
  all[word] &= bit ? (1u << bit) - 1 : 0;
  int half = places - 1;
  bool over = all[half / 32] >> (half % 32) & 1;
  if (over) {
    /* Nearer to the next one: what is missing to it, below zero. */
    uint64_t carry = 1;
    for (int i = 0; i <= word; i++) {
      carry += (uint32_t)~all[i];
      all[i] = (uint32_t)carry;
      carry >>= 32;
    }
    all[word] &= bit ? (1u << bit) - 1 : 0;
    q++;
  }
  SupTwo part = { 0, 0 };
  for (int i = word; i >= 0; i--) {
    if (all[i]) part = sup_add(part, (SupTwo){ (double)all[i] * sup_pow2(32 * i - places), 0 });
  }
  part = sup_times(part, SUP_HALF_PI);
  if (over) part = sup_minus(part);
  if (x < 0.0) part = sup_minus(part), q = -q;
  *quarter = q & 3;
  return part;
}
/* Sine (`first` is 1) or cosine (0) of an angle of at most half a right angle. */
static SupTwo sup_wave(SupTwo r, int first) {
  SupTwo term = first ? r : (SupTwo){ 1, 0 }, sum = term, r2 = sup_minus(sup_times(r, r));
  for (int i = first + 1; i < 28; i += 2) {
    term = sup_over(sup_times(term, r2), (SupTwo){ i * (i + 1), 0 });
    if (term.hi == 0.0) break;
    sum = sup_add(sum, term);
  }
  return sum;
}
static double sup_turned(double x, int by) {
  if (!isfinite(x)) return NAN;
  if (x == 0.0) return by ? 1.0 : x;
  int q;
  SupTwo r = sup_angle(x, &q);
  q += by;
  double v = sup_wave(r, !(q & 1)).hi;
  return q & 2 ? -v : v;
}
double sin(double x) { return fabs(x) < 0x1p-27 ? x : sup_turned(x, 0); }
double cos(double x) { return sup_turned(x, 1); }
double tan(double x) {
  if (!isfinite(x)) return NAN;
  if (fabs(x) < 0x1p-27) return x;
  int q;
  SupTwo r = sup_angle(x, &q), s = sup_wave(r, 1), c = sup_wave(r, 0);
  return q & 1 ? sup_over(sup_minus(c), s).hi : sup_over(s, c).hi;
}

/* The angle of the point (x, y), both above zero and of a usual size. */
static SupTwo sup_atan(SupTwo y, SupTwo x) {
  bool steep = y.hi > x.hi;
  if (steep) { SupTwo t = x; x = y; y = t; }
  double t = y.hi / x.hi;
  double u = t / (1.0 + sqrt(1.0 + t * t));
  u = u / (1.0 + sqrt(1.0 + u * u));
  double u2 = u * u, about = 0.0;
  for (int i = 23; i > 0; i -= 2) about = (i % 4 == 1 ? 1.0 : -1.0) / i + about * u2;
  about *= u * 4.0;
  /* The first try is good to about 50 bits. Turning the point back by it leaves a tiny angle,
     which is its own tangent. */
  SupTwo s = sup_wave((SupTwo){ about, 0 }, 1), c = sup_wave((SupTwo){ about, 0 }, 0);
  SupTwo up = sup_add(sup_times(y, c), sup_minus(sup_times(x, s)));
  SupTwo out = sup_add((SupTwo){ about, 0 }, sup_over(up, sup_add(sup_times(x, c), sup_times(y, s))));
  return steep ? sup_add(SUP_HALF_PI, sup_minus(out)) : out;
}
double atan2(double y, double x) {
  if (isnan(x) || isnan(y)) return NAN;
  bool left = signbit(x);
  SupTwo pi = sup_scale(SUP_HALF_PI, 2.0), out;
  double ax = fabs(x), ay = fabs(y);
  if (ay == 0.0) out = (SupTwo){ 0, 0 };
  else if (ax == 0.0) out = SUP_HALF_PI, left = false;
  else if (isinf(ax) || isinf(ay)) {
    if (!isinf(ax)) out = SUP_HALF_PI, left = false;
    else out = isinf(ay) ? sup_scale(SUP_HALF_PI, 0.5) : (SupTwo){ 0, 0 };
  } else {
    int ex, ey;
    double mx = frexp(ax, &ex), my = frexp(ay, &ey);
    int apart = ey - ex;
    if (apart > 110) out = SUP_HALF_PI, left = false;
    else if (apart < -110) {
      if (!left) return __builtin_copysign(sup_to_one(sup_over((SupTwo){ my, 0 }, (SupTwo){ mx, 0 }), apart), y);
      out = (SupTwo){ 0, 0 };
    } else out = sup_atan((SupTwo){ ldexp(my, apart), 0 }, (SupTwo){ mx, 0 });
  }
  if (left) out = sup_add(pi, sup_minus(out));
  return __builtin_copysign(out.hi, y);
}
double atan(double x) { return fabs(x) < 0x1p-27 ? x : atan2(x, 1.0); }
/* The side of a right triangle beside `x`, whose longest side is 1. */
static SupTwo sup_side(double x) { return sup_root(sup_times(sup_sum(1.0, -x), sup_sum(1.0, x))); }
double asin(double x) {
  double a = fabs(x);
  if (!(a <= 1.0)) return NAN;
  if (a < 0x1p-27) return x;
  return __builtin_copysign(a == 1.0 ? SUP_HALF_PI.hi : sup_atan((SupTwo){ a, 0 }, sup_side(a)).hi, x);
}
double acos(double x) {
  double a = fabs(x);
  if (!(a <= 1.0)) return NAN;
  if (a == 1.0) return x > 0.0 ? 0.0 : 2.0 * SUP_HALF_PI.hi;
  if (a == 0.0) return SUP_HALF_PI.hi;
  SupTwo v = sup_atan(sup_side(a), (SupTwo){ a, 0 });
  return x > 0.0 ? v.hi : sup_add(sup_scale(SUP_HALF_PI, 2.0), sup_minus(v)).hi;
}

/* (e^x - e^-x) / 2 for a small x above zero, by its own series, as the difference would lose bits. */
static SupTwo sup_small_sinh(double x) {
  SupTwo term = { x, 0 }, sum = term, x2 = sup_product(x, x);
  for (int i = 2; i < 24; i += 2) {
    term = sup_over(sup_times(term, x2), (SupTwo){ i * (i + 1), 0 });
    sum = sup_add(sum, term);
  }
  return sum;
}
/* e^x and e^-x, for 0 <= x <= 40. */
static void sup_both(double x, SupTwo *up, SupTwo *down) {
  int k;
  SupTwo s = sup_one_more(sup_exp((SupTwo){ x, 0 }, &k));
  *up = sup_scale(s, sup_pow2(k));
  *down = sup_over((SupTwo){ 1, 0 }, *up);
}
double sinh(double x) {
  double a = fabs(x);
  if (a < 0x1p-27 || !isfinite(x)) return x;
  SupTwo up, down;
  double v;
  if (a < 0.5) v = sup_small_sinh(a).hi;
  else if (a > 40.0) v = sup_exp_of(sup_add((SupTwo){ a, 0 }, sup_minus(SUP_LN2)));
  else sup_both(a, &up, &down), v = sup_scale(sup_add(up, sup_minus(down)), 0.5).hi;
  return __builtin_copysign(v, x);
}
double cosh(double x) {
  double a = fabs(x);
  if (!isfinite(x)) return a;
  if (a > 40.0) return sup_exp_of(sup_add((SupTwo){ a, 0 }, sup_minus(SUP_LN2)));
  SupTwo up, down;
  sup_both(a, &up, &down);
  return sup_scale(sup_add(up, down), 0.5).hi;
}
double tanh(double x) {
  double a = fabs(x);
  if (a < 0x1p-27 || isnan(x)) return x;
  if (a > 22.0) return __builtin_copysign(1.0, x);
  SupTwo up, down;
  sup_both(a, &up, &down);
  SupTwo s = a < 0.5 ? sup_scale(sup_small_sinh(a), 2.0) : sup_add(up, sup_minus(down));
  return __builtin_copysign(sup_over(s, sup_add(up, down)).hi, x);
}
#endif
