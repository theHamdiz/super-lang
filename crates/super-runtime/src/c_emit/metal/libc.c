/* The part of a C library that generated programs call, for a processor without a system. */
#if defined(SUPER_METAL)

/* A compiler turns a loop that copies into a call of `memcpy`, which must not happen inside of it. */
#if defined(__clang__)
#define SUP_PLAIN __attribute__((used, no_builtin))
#else
#define SUP_PLAIN __attribute__((used, optimize("no-tree-loop-distribute-patterns")))
#endif

/* --- memory and texts ------------------------------------------------------------------------ */

#if !defined(SUPER_LINUX)
typedef size_t __attribute__((may_alias)) SupWord;
#define SUP_WORDS(a, b) ((((uintptr_t)(a) | (uintptr_t)(b)) & (sizeof(size_t) - 1)) == 0)

SUP_PLAIN void *memcpy(void *restrict to, const void *restrict from, size_t n) {
  uint8_t *t = to;
  const uint8_t *f = from;
  if (SUP_WORDS(t, f)) {
    for (; n >= sizeof(size_t); n -= sizeof(size_t), t += sizeof(size_t), f += sizeof(size_t)) {
      *(SupWord *)t = *(const SupWord *)f;
    }
  }
  while (n--) *t++ = *f++;
  return to;
}
SUP_PLAIN void *memmove(void *to, const void *from, size_t n) {
  uint8_t *t = to;
  const uint8_t *f = from;
  if ((uintptr_t)t - (uintptr_t)f >= n) return memcpy(to, from, n);
  if (SUP_WORDS(t + n, f + n)) {
    for (; n >= sizeof(size_t); n -= sizeof(size_t)) {
      *(SupWord *)(t + n - sizeof(size_t)) = *(const SupWord *)(f + n - sizeof(size_t));
    }
  }
  while (n--) t[n] = f[n];
  return to;
}
SUP_PLAIN void *memset(void *to, int c, size_t n) {
  uint8_t *t = to;
  size_t all = (size_t)-1 / 255 * (uint8_t)c;
  if (SUP_WORDS(t, 0)) {
    for (; n >= sizeof(size_t); n -= sizeof(size_t), t += sizeof(size_t)) *(SupWord *)t = all;
  }
  while (n--) *t++ = (uint8_t)c;
  return to;
}
SUP_PLAIN int memcmp(const void *a, const void *b, size_t n) {
  const uint8_t *x = a, *y = b;
  for (; n; n--, x++, y++) if (*x != *y) return *x < *y ? -1 : 1;
  return 0;
}
#endif
SUP_PLAIN int bcmp(const void *a, const void *b, size_t n) { return memcmp(a, b, n); }
#if !defined(SUPER_LINUX)
SUP_PLAIN void *memchr(const void *p, int c, size_t n) {
  for (const uint8_t *x = p; n; n--, x++) if (*x == (uint8_t)c) return (void *)x;
  return NULL;
}
#endif
SUP_PLAIN size_t strnlen(const char *s, size_t n) {
  size_t i = 0;
  while (i < n && s[i]) i++;
  return i;
}
#if !defined(SUPER_LINUX)
SUP_PLAIN size_t strlen(const char *s) {
  size_t i = 0;
  while (s[i]) i++;
  return i;
}
#endif
SUP_PLAIN int strncmp(const char *a, const char *b, size_t n) {
  for (; n; n--, a++, b++) {
    if (*a != *b) return (uint8_t)*a < (uint8_t)*b ? -1 : 1;
    if (!*a) return 0;
  }
  return 0;
}
SUP_PLAIN int strcmp(const char *a, const char *b) { return strncmp(a, b, (size_t)-1); }
SUP_PLAIN char *stpcpy(char *restrict to, const char *restrict from) {
  while ((*to = *from++)) to++;
  return to;
}
SUP_PLAIN char *strcpy(char *restrict to, const char *restrict from) {
  (void)stpcpy(to, from);
  return to;
}
SUP_PLAIN char *strchr(const char *s, int c) {
  for (;; s++) {
    if (*s == (char)c) return (char *)s;
    if (!*s) return NULL;
  }
}
SUP_PLAIN char *strrchr(const char *s, int c) {
  const char *found = NULL;
  for (;; s++) {
    if (*s == (char)c) found = s;
    if (!*s) return (char *)found;
  }
}
SUP_PLAIN char *strstr(const char *s, const char *part) {
  size_t n = strlen(part);
  for (;; s++) {
    if (strncmp(s, part, n) == 0) return (char *)s;
    if (!*s) return NULL;
  }
}
SUP_PLAIN size_t strspn(const char *s, const char *set) {
  size_t n = 0;
  while (s[n] && strchr(set, s[n])) n++;
  return n;
}
SUP_PLAIN size_t strcspn(const char *s, const char *set) {
  size_t n = 0;
  while (s[n] && !strchr(set, s[n])) n++;
  return n;
}
int errno;
char *strerror(int code) {
  switch (code) {
    case ENOENT: return (char *)"No such file or directory";
    case ENOMEM: return (char *)"Cannot allocate memory";
    case ENOSYS: return (char *)"Function not implemented";
    default: return (char *)"Unknown error";
  }
}

/* --- numbers from texts ---------------------------------------------------------------------- */

/* A whole number of any size that a double can need, in parts of 32 bits, lowest first. */
enum { SUP_BIG = 136 };
typedef struct { int n; uint32_t at[SUP_BIG]; } SupBig;
static void sup_big_step(SupBig *b, uint32_t by, uint32_t more) {
  uint64_t carry = more;
  for (int i = 0; i < b->n; i++) {
    carry += (uint64_t)b->at[i] * by;
    b->at[i] = (uint32_t)carry;
    carry >>= 32;
  }
  if (carry && b->n < SUP_BIG) b->at[b->n++] = (uint32_t)carry;
}
static void sup_big_tens(SupBig *b, int n) {
  for (; n >= 9; n -= 9) sup_big_step(b, 1000000000, 0);
  for (; n > 0; n--) sup_big_step(b, 10, 0);
}
static int sup_big_bits(const SupBig *b) {
  return b->n ? b->n * 32 - __builtin_clz(b->at[b->n - 1]) : 0;
}
static void sup_big_left(SupBig *b, int by) {
  int words = by / 32, bits = by % 32;
  if (!b->n || by <= 0) return;
  int n = b->n + words + 1;
  if (n > SUP_BIG) n = SUP_BIG;
  for (int i = n - 1; i >= 0; i--) {
    int from = i - words;
    uint32_t high = from >= 0 && from < b->n ? b->at[from] : 0;
    uint32_t low = from >= 1 && from - 1 < b->n ? b->at[from - 1] : 0;
    b->at[i] = bits ? high << bits | low >> (32 - bits) : high;
  }
  b->n = n;
  while (b->n && !b->at[b->n - 1]) b->n--;
}
/* `a -= b` when that is not below zero. */
static bool sup_big_less(SupBig *a, const SupBig *b) {
  if (a->n < b->n) return false;
  if (a->n == b->n) {
    int i = a->n - 1;
    while (i >= 0 && a->at[i] == b->at[i]) i--;
    if (i >= 0 && a->at[i] < b->at[i]) return false;
  }
  int64_t carry = 0;
  for (int i = 0; i < a->n; i++) {
    carry += (int64_t)a->at[i] - (i < b->n ? b->at[i] : 0);
    a->at[i] = (uint32_t)carry;
    carry >>= 32;
  }
  while (a->n && !a->at[a->n - 1]) a->n--;
  return true;
}
/* `up / down`, rounded once to the closest double, and to the even one of two. */
static double sup_big_ratio(SupBig *up, SupBig *down) {
  /* Scaled so that the quotient has 64 bits. */
  int e = sup_big_bits(up) - sup_big_bits(down) - 63;
  if (e > 0) sup_big_left(down, e);
  else sup_big_left(up, -e);
  sup_big_left(down, 63);
  uint64_t q = 0;
  for (int i = 0; i < 64; i++) {
    q = q << 1 | sup_big_less(up, down);
    sup_big_left(up, 1);
  }
  if (!q) return 0.0;
  /* The quotient may have 63 bits. */
  if (!(q >> 63)) {
    q = q << 1 | sup_big_less(up, down);
    sup_big_left(up, 1);
    e--;
  }
  int keep = 53, first = e + 63;
  if (first > 1023) return INFINITY;
  if (first < -1022) keep = 53 - (-1022 - first);
  if (keep < 0) return 0.0;
  int cut = 64 - keep;
  uint64_t whole = cut == 64 ? 0 : q >> cut, half = 1ull << (cut - 1), rest = cut == 64 ? q : q & ((half << 1) - 1);
  if (rest > half || (rest == half && (up->n || (whole & 1)))) whole++;
  return ldexp((double)whole, e + cut);
}
double strtod(const char *s, char **end) {
  const char *p = s;
  while (*p == ' ' || (*p >= '\t' && *p <= '\r')) p++;
  bool minus = *p == '-';
  if (*p == '-' || *p == '+') p++;
  if (strncmp(p, "inf", 3) == 0 || strncmp(p, "nan", 3) == 0) {
    if (end) *end = (char *)p + 3;
    double v = *p == 'i' ? INFINITY : NAN;
    return minus ? -v : v;
  }
  /* More digits than these only matter by being there. */
  enum { MOST = 780 };
  static SupBig up, down;
  up.n = down.n = 0;
  int digits = 0, tens = 0;
  uint64_t small = 0;
  bool any = false, point = false, more = false;
  for (;; p++) {
    if (*p == '.' && !point) { point = true; continue; }
    if (*p < '0' || *p > '9') break;
    any = true;
    if (point && tens > -100000) tens--;
    if (digits == 0 && *p == '0') continue;
    if (digits < MOST) {
      if (digits < 19) small = small * 10 + (uint64_t)(*p - '0');
      if (up.n == 0) up.n = 1, up.at[0] = 0;
      sup_big_step(&up, 10, (uint32_t)(*p - '0'));
      digits++;
    } else {
      more |= *p != '0';
      if (tens < 100000) tens++;
    }
  }
  if (!any) {
    if (end) *end = (char *)s;
    return 0.0;
  }
  if (*p == 'e' || *p == 'E') {
    const char *q = p + 1;
    bool below = *q == '-';
    if (*q == '-' || *q == '+') q++;
    if (*q >= '0' && *q <= '9') {
      int n = 0;
      for (; *q >= '0' && *q <= '9'; q++) if (n < 100000) n = n * 10 + (*q - '0');
      tens += below ? -n : n;
      p = q;
    }
  }
  if (end) *end = (char *)p;
  double v;
  if (digits == 0) v = 0.0;
  else if (digits + tens > 310) v = INFINITY;
  else if (digits + tens < -330) v = 0.0;
  else if (digits <= 15 && tens >= -22 && tens <= 22) {
    /* Both numbers are exact, so one operation rounds once. */
    double ten = 1.0;
    for (int i = tens < 0 ? -tens : tens; i; i--) ten *= 10.0;
    v = tens < 0 ? (double)small / ten : (double)small * ten;
  } else {
    if (more) sup_big_step(&up, 10, 1), tens--;
    down.n = 1, down.at[0] = 1;
    sup_big_tens(tens < 0 ? &down : &up, tens < 0 ? -tens : tens);
    v = sup_big_ratio(&up, &down);
  }
  return minus ? -v : v;
}
long strtol(const char *s, char **end, int base) {
  const char *p = s;
  while (*p == ' ' || (*p >= '\t' && *p <= '\r')) p++;
  bool minus = *p == '-', any = false;
  if (*p == '-' || *p == '+') p++;
  if ((base == 0 || base == 16) && p[0] == '0' && (p[1] | 32) == 'x') base = 16, p += 2;
  if (base == 0) base = 10;
  unsigned long v = 0, most = minus ? (unsigned long)LONG_MAX + 1 : LONG_MAX;
  for (;; p++) {
    int d = *p >= '0' && *p <= '9' ? *p - '0' : (*p | 32) >= 'a' && (*p | 32) <= 'z' ? (*p | 32) - 'a' + 10 : 99;
    if (d >= base) break;
    any = true;
    v = v > (most - (unsigned long)d) / (unsigned long)base ? most : v * (unsigned long)base + (unsigned long)d;
  }
  if (end) *end = (char *)(any ? p : s);
  return minus ? (long)(0 - v) : (long)v;
}
int atoi(const char *s) { return (int)strtol(s, NULL, 10); }
/* `%d` and `%s` with a width, and spaces. */
int sscanf(const char *s, const char *how, ...) {
  va_list args;
  va_start(args, how);
  int got = 0;
  for (; *how; how++) {
    if (*how == ' ') { while (*s == ' ') s++; continue; }
    if (*how != '%') { if (*s++ != *how) break; continue; }
    int room = 0;
    for (how++; *how >= '0' && *how <= '9'; how++) room = room * 10 + (*how - '0');
    while (*s == ' ') s++;
    if (!*s) break;
    if (*how == 'd') {
      char *end;
      long v = strtol(s, &end, 10);
      if (end == s) break;
      *va_arg(args, int *) = (int)v;
      s = end;
    } else {
      char *to = va_arg(args, char *);
      for (int n = 0; *s && *s != ' ' && (!room || n < room); n++) *to++ = *s++;
      *to = 0;
    }
    got++;
  }
  va_end(args);
  return got;
}

/* --- texts from numbers ---------------------------------------------------------------------- */

/* Every decimal digit of a finite number above zero, and where the point is: the number is
   0.d1d2d3… * 10^point. */
enum { SUP_DIGITS = 800 };
static int sup_digits(double x, char *out, int *point) {
  int e;
  uint64_t m = (uint64_t)(frexp(x, &e) * 0x1p53);
  e -= 53;
  while (!(m & 1)) m >>= 1, e++;
  /* m * 2^e, or m * 5^-e with the point moved by -e, in parts of nine digits. */
  uint32_t part[96] = { (uint32_t)(m % 1000000000), (uint32_t)(m / 1000000000) };
  int n = part[1] ? 2 : 1;
  uint32_t by = e < 0 ? 1220703125u : 1u << 29, last = 1;
  int step = e < 0 ? 13 : 29, times = e < 0 ? -e : e;
  for (int i = times % step; i; i--) last *= e < 0 ? 5 : 2;
  for (int i = times / step; i >= 0; i--) {
    uint32_t f = i ? by : last;
    uint64_t carry = 0;
    for (int k = 0; k < n; k++) {
      carry += (uint64_t)part[k] * f;
      part[k] = (uint32_t)(carry % 1000000000);
      carry /= 1000000000;
    }
    for (; carry; carry /= 1000000000) part[n++] = (uint32_t)(carry % 1000000000);
  }
  int len = 0;
  for (int k = n - 1; k >= 0; k--) {
    char nine[9];
    uint32_t v = part[k];
    for (int i = 8; i >= 0; i--) nine[i] = (char)('0' + v % 10), v /= 10;
    for (int i = 0; i < 9; i++) if (len || nine[i] != '0') out[len++] = nine[i];
  }
  *point = len - (e < 0 ? -e : 0);
  while (len > 1 && out[len - 1] == '0') len--;
  return len;
}
/* Only the first `keep` digits, rounded to the closest, and to the even one of two. */
static int sup_cut(char *d, int len, int keep, int *point) {
  if (keep >= len) return len;
  if (keep < 0) return 0;
  bool up = d[keep] > '5' || (d[keep] == '5' && (keep + 1 < len || (keep > 0 && (d[keep - 1] & 1))));
  len = keep;
  if (!up) return len;
  while (len > 0 && d[len - 1] == '9') len--;
  if (len == 0) {
    d[0] = '1', *point += 1;
    return 1;
  }
  d[len - 1]++;
  return len;
}

typedef struct { char *to; size_t room, n; FILE *file; } SupOut;
static void sup_out(SupOut *o, const char *s, size_t n) {
  if (o->file) super_bare_write(o->file->fd, s, n);
  else if (o->n < o->room) memcpy(o->to + o->n, s, n < o->room - o->n ? n : o->room - o->n);
  o->n += n;
}
static void sup_fill(SupOut *o, char c, int n) {
  char some[16];
  if (n <= 0) return;
  memset(some, c, sizeof some);
  for (; n > 0; n -= 16) sup_out(o, some, n < 16 ? (size_t)n : 16);
}
typedef struct { bool left, zero, plus, space, sharp; int width, exact; } SupHow;
/* A number between its sign and the spaces or zeros around it. */
static void sup_padded(SupOut *o, const SupHow *h, const char *sign, int body) {
  int spare = h->width - body - (int)strlen(sign);
  if (!h->left && !h->zero) sup_fill(o, ' ', spare);
  sup_out(o, sign, strlen(sign));
  if (!h->left && h->zero) sup_fill(o, '0', spare);
}
static void sup_whole(SupOut *o, SupHow *h, uint64_t v, const char *sign, int base, bool big) {
  char s[24];
  int n = 0, zeros;
  for (; v; v /= (unsigned)base) s[23 - n++] = (big ? "0123456789ABCDEF" : "0123456789abcdef")[v % (unsigned)base];
  if (h->exact >= 0) h->zero = false;
  zeros = (h->exact < 0 ? 1 : h->exact) - n;
  if (zeros < 0) zeros = 0;
  sup_padded(o, h, sign, n + zeros);
  sup_fill(o, '0', zeros);
  sup_out(o, s + 24 - n, (size_t)n);
  if (h->left) sup_fill(o, ' ', h->width - n - zeros - (int)strlen(sign));
}
static void sup_float(SupOut *o, SupHow *h, double x, char kind) {
  bool big = kind >= 'A' && kind <= 'Z';
  const char *sign = signbit(x) ? "-" : h->plus ? "+" : h->space ? " " : "";
  if (big) kind = (char)(kind + 32);
  if (!isfinite(x)) {
    const char *name = isnan(x) ? (big ? "NAN" : "nan") : big ? "INF" : "inf";
    h->zero = false;
    sup_padded(o, h, sign, 3);
    sup_out(o, name, 3);
    if (h->left) sup_fill(o, ' ', h->width - 3 - (int)strlen(sign));
    return;
  }
  char d[SUP_DIGITS] = "0";
  int point = 1, exact = h->exact < 0 ? 6 : h->exact;
  int len = x == 0.0 ? 1 : sup_digits(fabs(x), d, &point);
  bool power = kind == 'e';
  if (kind == 'g') {
    if (exact == 0) exact = 1;
    len = sup_cut(d, len, exact, &point);
    power = point - 1 < -4 || point - 1 >= exact;
    /* Zeros at the end are left out, unless they are asked for. */
    if (!h->sharp) {
      while (len > 1 && d[len - 1] == '0') len--;
      exact = power ? len : len > point ? len : point;
      if (!power && point <= 0) exact = len;
    }
    exact = power ? exact - 1 : exact - point;
  } else {
    len = sup_cut(d, len, power ? exact + 1 : point + exact, &point);
    if (len == 0) d[0] = '0', len = 1;
    if (d[0] == '0') point = 1;
  }
  char e[8];
  int en = 0;
  if (power) {
    int v = point - 1, a = v < 0 ? -v : v;
    e[en++] = big ? 'E' : 'e';
    e[en++] = v < 0 ? '-' : '+';
    if (a >= 100) e[en++] = (char)('0' + a / 100);
    e[en++] = (char)('0' + a / 10 % 10);
    e[en++] = (char)('0' + a % 10);
  }
  int before = power ? 1 : point > 0 ? point : 1;
  int body = before + (exact > 0 || h->sharp ? 1 : 0) + exact + en;
  sup_padded(o, h, sign, body);
  int at = 0;
  if (!power && point <= 0) sup_out(o, "0", 1);
  else {
    at = before < len ? before : len;
    sup_out(o, d, (size_t)at);
    sup_fill(o, '0', before - at);
  }
  if (exact > 0 || h->sharp) sup_out(o, ".", 1);
  int zeros = !power && point < 0 ? -point : 0;
  if (zeros > exact) zeros = exact;
  sup_fill(o, '0', zeros);
  int rest = len - at < exact - zeros ? len - at : exact - zeros;
  if (rest > 0) sup_out(o, d + at, (size_t)rest);
  sup_fill(o, '0', exact - zeros - (rest > 0 ? rest : 0));
  sup_out(o, e, (size_t)en);
  if (h->left) sup_fill(o, ' ', h->width - body - (int)strlen(sign));
}
static int sup_print(SupOut *o, const char *how, va_list args) {
  for (; *how; how++) {
    if (*how != '%') {
      size_t n = 0;
      while (how[n] && how[n] != '%') n++;
      sup_out(o, how, n);
      how += n - 1;
      continue;
    }
    SupHow h = { .exact = -1 };
    for (how++;; how++) {
      if (*how == '-') h.left = true;
      else if (*how == '0') h.zero = true;
      else if (*how == '+') h.plus = true;
      else if (*how == ' ') h.space = true;
      else if (*how == '#') h.sharp = true;
      else break;
    }
    if (*how == '*') {
      h.width = va_arg(args, int), how++;
      if (h.width < 0) h.left = true, h.width = -h.width;
    } else for (; *how >= '0' && *how <= '9'; how++) h.width = h.width * 10 + (*how - '0');
    if (*how == '.') {
      how++, h.exact = 0;
      if (*how == '*') h.exact = va_arg(args, int), how++;
      else for (; *how >= '0' && *how <= '9'; how++) h.exact = h.exact * 10 + (*how - '0');
    }
    /* How many bytes the number has. */
    size_t size = sizeof(int);
    for (;; how++) {
      if (*how == 'l') size = size == sizeof(long) && how[-1] == 'l' ? sizeof(long long) : sizeof(long);
      else if (*how == 'z' || *how == 't') size = sizeof(size_t);
      else if (*how == 'j') size = sizeof(intmax_t);
      else if (*how == 'h') size = size == 2 ? 1 : 2;
      else break;
    }
    switch (*how) {
      case 'd': case 'i': {
        int64_t v = size == 8 ? va_arg(args, int64_t) : va_arg(args, int);
        if (size == 2) v = (int16_t)v;
        else if (size == 1) v = (int8_t)v;
        uint64_t u = v < 0 ? 0 - (uint64_t)v : (uint64_t)v;
        sup_whole(o, &h, u, v < 0 ? "-" : h.plus ? "+" : h.space ? " " : "", 10, false);
        break;
      }
      case 'u': case 'o': case 'x': case 'X': {
        uint64_t v = size == 8 ? va_arg(args, uint64_t) : va_arg(args, unsigned);
        if (size == 2) v = (uint16_t)v;
        else if (size == 1) v = (uint8_t)v;
        const char *sign = h.sharp && v && *how == 'x' ? "0x" : h.sharp && v && *how == 'X' ? "0X" : "";
        sup_whole(o, &h, v, sign, *how == 'u' ? 10 : *how == 'o' ? 8 : 16, *how == 'X');
        break;
      }
      case 'p': sup_whole(o, &h, (uintptr_t)va_arg(args, void *), "0x", 16, false); break;
      case 'c': case 's': {
        char one = 0;
        const char *s = &one;
        size_t n = 1;
        if (*how == 'c') one = (char)va_arg(args, int);
        else {
          s = va_arg(args, const char *);
          if (!s) s = "(null)";
          n = h.exact < 0 ? strlen(s) : strnlen(s, (size_t)h.exact);
        }
        h.zero = false;
        if (!h.left) sup_fill(o, ' ', h.width - (int)n);
        sup_out(o, s, n);
        if (h.left) sup_fill(o, ' ', h.width - (int)n);
        break;
      }
      case 'e': case 'E': case 'f': case 'F': case 'g': case 'G': sup_float(o, &h, va_arg(args, double), *how); break;
      case '%': sup_out(o, "%", 1); break;
      default: return (int)o->n;
    }
  }
  return (int)o->n;
}
int vsnprintf(char *to, size_t room, const char *how, va_list args) {
  SupOut o = { .to = to, .room = room };
  int n = sup_print(&o, how, args);
  if (room) to[(size_t)n < room ? (size_t)n : room - 1] = 0;
  return n;
}
#define SUP_ARGS(last, call) \
  va_list args; \
  va_start(args, last); \
  int n = call; \
  va_end(args); \
  return n
int snprintf(char *to, size_t room, const char *how, ...) { SUP_ARGS(how, vsnprintf(to, room, how, args)); }
int sprintf(char *to, const char *how, ...) { SUP_ARGS(how, vsnprintf(to, INT_MAX, how, args)); }
int fprintf(FILE *f, const char *how, ...) { SUP_ARGS(how, sup_print(&(SupOut){ .file = f }, how, args)); }
int printf(const char *how, ...) { SUP_ARGS(how, sup_print(&(SupOut){ .file = stdout }, how, args)); }

/* --- output ---------------------------------------------------------------------------------- */

FILE super_file[3] = { { 0 }, { 1 }, { 2 } };
size_t fwrite(const void *from, size_t size, size_t n, FILE *f) {
  size_t all = size * n;
  if (all > 0) super_bare_write(f->fd, from, all);
  return n;
}
int fputs(const char *s, FILE *f) {
  (void)fwrite(s, 1, strlen(s), f);
  return 0;
}
int fputc(int c, FILE *f) {
  char one = (char)c;
  (void)fwrite(&one, 1, 1, f);
  return (uint8_t)c;
}
int putc(int c, FILE *f) { return fputc(c, f); }
int putchar(int c) { return fputc(c, stdout); }
int puts(const char *s) {
  (void)fputs(s, stdout);
  return fputc('\n', stdout);
}
#if !defined(SUPER_LINUX)
/* Nothing is kept back. */
int fflush(FILE *f) { (void)f; return 0; }
int ferror(FILE *f) { (void)f; return 0; }
#endif
FILE *fopen(const char *path, const char *mode) {
  (void)path, (void)mode;
  errno = ENOSYS;
  return NULL;
}
int fclose(FILE *f) { (void)f; return 0; }

/* --- the heap -------------------------------------------------------------------------------- */

/* The linker script says where it is. Every block begins with its own size and, when the block
 * before it is free, the size of that one, so that two free blocks side by side always become one.
 * Free blocks of similar sizes are in one list, and `sup_heap.some` tells which lists are not empty. */
extern char super_heap_start[], super_heap_end[];
typedef struct SupBlock {
  size_t before;               /* the size of the block before, if that one is free */
  size_t size;                 /* with SUP_USED, SUP_BEFORE_USED and more in the lowest bits */
  struct SupBlock *next, *last; /* only in a free block; a used one begins its contents here */
} SupBlock;
enum { SUP_USED = 1, SUP_BEFORE_USED = 2, SUP_HEAD = 2 * sizeof(size_t), SUP_LISTS = 64 };
static struct { SupBlock *list[SUP_LISTS]; uint64_t some; bool ready; } sup_heap;
static inline size_t sup_size(const SupBlock *b) { return b->size & ~(size_t)7; }
static inline SupBlock *sup_after(SupBlock *b, size_t n) { return (SupBlock *)((char *)b + n); }
/* Four lists for every power of two. */
static int sup_list(size_t n) {
  int top = 63 - __builtin_clzll((uint64_t)n), i = (top - 4) * 4 + (int)(n >> (top - 2) & 3);
  return i < SUP_LISTS ? i : SUP_LISTS - 1;
}
static void sup_give(SupBlock *b, size_t n) {
  int i = sup_list(n);
  b->size = n | SUP_BEFORE_USED;
  sup_after(b, n)->before = n;
  sup_after(b, n)->size &= ~(size_t)SUP_BEFORE_USED;
  b->last = NULL, b->next = sup_heap.list[i];
  if (b->next) b->next->last = b;
  sup_heap.list[i] = b;
  sup_heap.some |= 1ull << i;
}
static void sup_take_out(SupBlock *b) {
  int i = sup_list(sup_size(b));
  if (b->next) b->next->last = b->last;
  if (b->last) b->last->next = b->next;
  else if (!(sup_heap.list[i] = b->next)) sup_heap.some &= ~(1ull << i);
}
#if !defined(SUPER_LINUX)
static void sup_heap_begin(void) {
  uintptr_t from = ((uintptr_t)super_heap_start + SUP_HEAD - 1) & ~(uintptr_t)(SUP_HEAD - 1);
  uintptr_t to = (uintptr_t)super_heap_end & ~(uintptr_t)(SUP_HEAD - 1);
  sup_heap.ready = true;
  if (to < from + 4 * SUP_HEAD) return;
  size_t n = to - from - SUP_HEAD;
  /* A used block without contents ends the heap. */
  sup_after((SupBlock *)from, n)->size = SUP_USED;
  sup_give((SupBlock *)from, n);
}
#endif
/* The size of a block for `n` bytes, or 0 when there cannot be one. */
static size_t sup_need(size_t n) {
  if (n > PTRDIFF_MAX - 4 * SUP_HEAD) return 0;
  n = (n + sizeof(size_t) + SUP_HEAD - 1) & ~(size_t)(SUP_HEAD - 1);
  return n < 2 * SUP_HEAD ? 2 * SUP_HEAD : n;
}
/* Use `need` bytes of `b`, which has `have`, and give back the rest. */
static void *sup_use(SupBlock *b, size_t have, size_t need) {
  size_t flags = SUP_USED | (b->size & SUP_BEFORE_USED);
  if (have - need >= 2 * SUP_HEAD) {
    b->size = need | flags;
    sup_give(sup_after(b, need), have - need);
  } else {
    b->size = have | flags;
    sup_after(b, have)->size |= SUP_BEFORE_USED;
  }
  return (char *)b + SUP_HEAD;
}
/* The program can count its blocks through macros of these names. */
#undef malloc
#undef calloc
#undef realloc
#undef free
#if !defined(SUPER_LINUX)
size_t malloc_usable_size(void *p) {
  return p ? sup_size((SupBlock *)((char *)p - SUP_HEAD)) - sizeof(size_t) : 0;
}
SUP_PLAIN void *malloc(size_t n) {
  if (!sup_heap.ready) sup_heap_begin();
  size_t need = sup_need(n);
  if (need) {
    /* A few of its own list, then any of a later one, which is large enough, then the rest. */
    int i = sup_list(need), tries = 16;
    uint64_t more = i == 63 ? 0 : sup_heap.some >> (i + 1) << (i + 1);
    SupBlock *b = sup_heap.list[i];
    while (b && sup_size(b) < need) b = more && --tries == 0 ? NULL : b->next;
    if (!b && more) b = sup_heap.list[__builtin_ctzll(more)];
    if (b) {
      sup_take_out(b);
      return sup_use(b, sup_size(b), need);
    }
  }
  errno = ENOMEM;
  return NULL;
}
SUP_PLAIN void free(void *p) {
  if (!p) return;
  SupBlock *b = (SupBlock *)((char *)p - SUP_HEAD), *next = sup_after(b, sup_size(b));
  size_t n = sup_size(b);
  if (!(next->size & SUP_USED)) sup_take_out(next), n += sup_size(next);
  if (!(b->size & SUP_BEFORE_USED)) {
    n += b->before;
    b = (SupBlock *)((char *)b - b->before);
    sup_take_out(b);
  }
  sup_give(b, n);
}
SUP_PLAIN void *calloc(size_t n, size_t size) {
  size_t all;
  if (__builtin_mul_overflow(n, size, &all)) return NULL;
  void *p = malloc(all);
  /* Or a compiler makes the two calls one of `calloc`, which is this function. */
  __asm__ volatile("" : "+r"(p));
  return p ? memset(p, 0, all) : NULL;
}
SUP_PLAIN void *realloc(void *p, size_t n) {
  if (!p) return malloc(n);
  SupBlock *b = (SupBlock *)((char *)p - SUP_HEAD), *next = sup_after(b, sup_size(b));
  size_t need = sup_need(n), have = sup_size(b);
  if (!need) return NULL;
  if (have < need && !(next->size & SUP_USED) && have + sup_size(next) >= need) {
    sup_take_out(next), have += sup_size(next);
  }
  if (have >= need) {
    if (have != sup_size(b) || have - need >= 2 * SUP_HEAD) {
      /* What is given back may have a free block after it. */
      SupBlock *end = sup_after(b, have);
      if (have - need >= 2 * SUP_HEAD && !(end->size & SUP_USED)) sup_take_out(end), have += sup_size(end);
      return sup_use(b, have, need);
    }
    return p;
  }
  void *q = malloc(n);
  if (!q) return NULL;
  memcpy(q, p, have - sizeof(size_t));
  free(p);
  return q;
}
#endif

/* --- the rest -------------------------------------------------------------------------------- */

/* Equal elements stay in their order. */
void qsort(void *base, size_t n, size_t size, int (*order)(const void *, const void *)) {
  char *a = base, *b = n > 1 ? malloc(n * size) : NULL, *room = b;
  if (n > 1 && !b) abort();
  for (size_t run = 1; run < n; run *= 2) {
    char *to = b;
    for (size_t at = 0; at < n; at += 2 * run) {
      size_t mid = at + run < n ? at + run : n, end = mid + run < n ? mid + run : n;
      for (size_t i = at, j = mid; i < mid || j < end; to += size) {
        bool first = j >= end || (i < mid && order(a + i * size, a + j * size) <= 0);
        memcpy(to, a + (first ? i++ : j++) * size, size);
      }
    }
    char *t = a;
    a = b, b = t;
  }
  if (a != (char *)base) memcpy(base, a, n * size);
  free(room);
}
static void (*sup_at_exit[8])(void);
static int sup_at_exits;
int atexit(void (*f)(void)) {
  if (sup_at_exits == 8) return -1;
  sup_at_exit[sup_at_exits++] = f;
  return 0;
}
void exit(int code) {
  while (sup_at_exits) sup_at_exit[--sup_at_exits]();
  super_bare_exit(code);
  for (;;) {}
}
#if !defined(SUPER_LINUX)
void abort(void) {
  super_bare_exit(134);
  for (;;) {}
}
char *getenv(const char *name) { (void)name; return NULL; }
#endif
int setenv(const char *name, const char *value, int replace) {
  (void)name, (void)value, (void)replace;
  errno = ENOSYS;
  return -1;
}
int clock_gettime(int clock, struct timespec *out) {
  double t = super_bare_now(clock);
  uint64_t ns = t > 0.0 ? (uint64_t)t : 0;
  out->tv_sec = (time_t)(ns / 1000000000);
  out->tv_nsec = (long)(ns % 1000000000);
  return 0;
}
int nanosleep(const struct timespec *wait, struct timespec *left) {
  double end = super_bare_now(CLOCK_MONOTONIC) + (double)wait->tv_sec * 1e9 + (double)wait->tv_nsec;
  while (super_bare_now(CLOCK_MONOTONIC) < end) {}
  if (left) *left = (struct timespec){ 0 };
  return 0;
}
#endif
