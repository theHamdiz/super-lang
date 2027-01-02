/* A Linux program that only computes and prints needs no C library from the system: this file asks
 * the kernel itself. Such a program starts in half the time, and its pages are its own.
 *
 * `libc.c` has the functions that are the same everywhere. Here are the start, the output, which
 * waits in a buffer, a heap that grows, the functions that read and write many bytes at a time,
 * and the message for a stack that is full.
 */
#if defined(SUPER_LINUX)

/* --- the kernel ------------------------------------------------------------------------------ */

#if defined(__x86_64__)
enum {
  SUP_WRITE = 1, SUP_MMAP = 9, SUP_MUNMAP = 11, SUP_BRK = 12, SUP_SIGACTION = 13, SUP_IOCTL = 16, SUP_MREMAP = 25, SUP_FCNTL = 72,
  SUP_GETPID = 39, SUP_KILL = 62, SUP_ALTSTACK = 131, SUP_CLOCK = 228, SUP_EXIT = 231, SUP_PRLIMIT = 302,
};
static inline long sup_ask(long what, long a, long b, long c, long d, long e, long f) {
  register long r10 __asm__("r10") = d, r8 __asm__("r8") = e, r9 __asm__("r9") = f;
  long r;
  __asm__ volatile("syscall" : "=a"(r) : "0"(what), "D"(a), "S"(b), "d"(c), "r"(r10), "r"(r8), "r"(r9)
                   : "rcx", "r11", "memory");
  return r;
}
__asm__(
  ".pushsection .text, \"ax\", @progbits\n"
  ".globl _start\n .hidden _DYNAMIC\n .type _start, @function\n"
  "_start:\n"
  "  xorl %ebp, %ebp\n  movq %rsp, %rdi\n  leaq _DYNAMIC(%rip), %rsi\n  andq $-16, %rsp\n"
  "  call super_linux_main\n  hlt\n"
  ".type sup_after_signal, @function\n"
  "sup_after_signal:\n  movl $15, %eax\n  syscall\n"
  ".popsection\n");
#elif defined(__aarch64__)
enum {
  SUP_FCNTL = 25, SUP_IOCTL = 29, SUP_WRITE = 64, SUP_EXIT = 94, SUP_CLOCK = 113, SUP_KILL = 129, SUP_ALTSTACK = 132,
  SUP_SIGACTION = 134, SUP_GETPID = 172, SUP_BRK = 214, SUP_MUNMAP = 215, SUP_MREMAP = 216, SUP_MMAP = 222,
  SUP_PRLIMIT = 261,
};
static inline long sup_ask(long what, long a, long b, long c, long d, long e, long f) {
  register long x8 __asm__("x8") = what, x0 __asm__("x0") = a, x1 __asm__("x1") = b, x2 __asm__("x2") = c;
  register long x3 __asm__("x3") = d, x4 __asm__("x4") = e, x5 __asm__("x5") = f;
  __asm__ volatile("svc #0" : "+r"(x0) : "r"(x8), "r"(x1), "r"(x2), "r"(x3), "r"(x4), "r"(x5) : "memory", "cc");
  return x0;
}
__asm__(
  ".pushsection .text, \"ax\", %progbits\n"
  ".globl _start\n .hidden _DYNAMIC\n .type _start, %function\n"
  "_start:\n"
  "  mov x29, xzr\n  mov x30, xzr\n  mov x0, sp\n"
  "  adrp x1, _DYNAMIC\n  add x1, x1, :lo12:_DYNAMIC\n"
  "  and sp, x0, #-16\n  bl super_linux_main\n  brk #1\n"
  ".type sup_after_signal, %function\n"
  "sup_after_signal:\n  mov x8, #139\n  svc #0\n"
  ".popsection\n");
#else
#error "Super does not know how to ask the Linux kernel on this processor"
#endif
/* The kernel answers with a number from -4095 to -1 when it refuses. */
static inline bool sup_refused(long r) { return (unsigned long)r > -4096ul; }

static char **sup_environment;
char *getenv(const char *name) {
  size_t n = strlen(name);
  for (char **e = sup_environment; *e; e++) if (strncmp(*e, name, n) == 0 && (*e)[n] == '=') return *e + n + 1;
  return NULL;
}
double super_bare_now(int32_t clock) {
  int64_t t[2] = { 0 };
  (void)sup_ask(SUP_CLOCK, clock, (long)t, 0, 0, 0, 0);
  return (double)t[0] * 1e9 + (double)t[1];
}

/* --- output ---------------------------------------------------------------------------------- */

/* Output waits here until there is a lot of it, the program ends, or someone at a terminal would
   wait for the line. */
static struct { size_t n; bool failed; int8_t shown; char at[16384]; } sup_waiting;
static bool sup_write_all(int fd, const char *from, size_t n) {
  while (n) {
    long done = sup_ask(SUP_WRITE, fd, (long)from, (long)n, 0, 0, 0);
    if (done == -EINTR) continue;
    if (sup_refused(done)) return false;
    from += done, n -= (size_t)done;
  }
  return true;
}
int fflush(FILE *f) {
  size_t n = sup_waiting.n;
  if (f == stderr || !n) return 0;
  sup_waiting.n = 0;
  if (!sup_write_all(1, sup_waiting.at, n)) sup_waiting.failed = true;
  return sup_waiting.failed ? EOF : 0;
}
int ferror(FILE *f) { return f == stdout && sup_waiting.failed; }
static bool sup_can_print(void) { return sup_ask(SUP_FCNTL, 1, 1, 0, 0, 0, 0) >= 0; }
void super_bare_write(int32_t fd, const void *bytes, size_t len) {
  if (fd != 1) {
    (void)sup_write_all(fd, bytes, len);
    return;
  }
  if (!sup_waiting.shown) {
    char how[64];
    sup_waiting.shown = sup_refused(sup_ask(SUP_IOCTL, 1, 0x5401, (long)how, 0, 0, 0)) ? -1 : 1;
  }
  if (len > sizeof sup_waiting.at - sup_waiting.n) (void)fflush(stdout);
  if (len > sizeof sup_waiting.at) {
    if (!sup_write_all(1, bytes, len)) sup_waiting.failed = true;
    return;
  }
  memcpy(sup_waiting.at + sup_waiting.n, bytes, len);
  sup_waiting.n += len;
  if (sup_waiting.shown > 0 && memchr(bytes, '\n', len)) (void)fflush(stdout);
}
void super_bare_exit(int32_t code) {
  (void)fflush(stdout);
  for (;;) (void)sup_ask(SUP_EXIT, code, 0, 0, 0, 0, 0);
}
void abort(void) {
  enum { ABORTED = 6 };
  (void)sup_ask(SUP_KILL, sup_ask(SUP_GETPID, 0, 0, 0, 0, 0, 0), ABORTED, 0, 0, 0, 0);
  for (;;) (void)sup_ask(SUP_EXIT, 128 + ABORTED, 0, 0, 0, 0, 0);
}

/* --- the stack ------------------------------------------------------------------------------- */

enum { SUP_NO_MEMORY_THERE = 11, SUP_NO_FILE_THERE = 7 };
typedef struct { void *handler; unsigned long flags; void *after; uint64_t mask; } SupSignal;
extern char sup_after_signal[] __attribute__((visibility("hidden")));
static uintptr_t sup_stack_top;
static size_t sup_stack_room;
static void sup_on_fault(int signal, const char *info, void *at_that_time) {
  (void)at_that_time;
  uintptr_t at;
  memcpy(&at, info + 16, sizeof at);
  if (at < sup_stack_top && sup_stack_top - at <= sup_stack_room) {
    (void)fflush(stdout);
    static const char why[] = "error: panic: stack overflow\n";
    (void)sup_write_all(2, why, sizeof why - 1);
    super_bare_exit(1);
  }
  /* Any other fault keeps its usual meaning: the instruction runs again, without this function. */
  SupSignal usual = { 0 };
  (void)sup_ask(SUP_SIGACTION, signal, (long)&usual, 0, sizeof usual.mask, 0, 0);
}
/* Give recursion as much room as the VM does, and end a runaway one with a message. */
static void sup_guard_stack(void) {
  static _Alignas(16) char of_its_own[32768];
  enum { STACK = 3 };
  const uint64_t want = (uint64_t)1 << 30, any = ~(uint64_t)0;
  uint64_t limit[2];
  if (sup_refused(sup_ask(SUP_PRLIMIT, 0, STACK, 0, (long)limit, 0, 0))) return;
  if (limit[0] != any && limit[0] < want) {
    uint64_t more[2] = { limit[1] == any || limit[1] > want ? want : limit[1], limit[1] };
    if (!sup_refused(sup_ask(SUP_PRLIMIT, 0, STACK, (long)more, 0, 0, 0))) limit[0] = more[0];
  }
  sup_stack_room = (limit[0] == any ? (size_t)1 << 40 : (size_t)limit[0]) + ((size_t)1 << 20);
  struct { void *at; int flags; size_t size; } other = { of_its_own, 0, sizeof of_its_own };
  if (sup_refused(sup_ask(SUP_ALTSTACK, (long)&other, 0, 0, 0, 0, 0))) return;
  /* With the address, on the other stack, and the way back. */
  SupSignal act = { (void *)sup_on_fault, 4 | 0x08000000 | 0x04000000, sup_after_signal, 0 };
  (void)sup_ask(SUP_SIGACTION, SUP_NO_MEMORY_THERE, (long)&act, 0, sizeof act.mask, 0, 0);
  (void)sup_ask(SUP_SIGACTION, SUP_NO_FILE_THERE, (long)&act, 0, sizeof act.mask, 0, 0);
}

/* --- the start ------------------------------------------------------------------------------- */

int main(int argc, char **argv);
extern const char __ehdr_start[] __attribute__((visibility("hidden")));
/* The program lies at another address in every run, so the addresses in its data are not yet right:
   the linker left a list of them. */
__attribute__((used)) _Noreturn void super_linux_main(uintptr_t *stack, const uintptr_t *dynamic) {
  enum { RELA = 7, RELA_SIZE = 8, RELR_SIZE = 35, RELR = 36, TAGS = 37 };
  uintptr_t base = (uintptr_t)__ehdr_start, of[TAGS];
  for (int i = 0; i < TAGS; i++) {
    of[i] = 0;
    __asm__ volatile("" : : : "memory"); /* `memset` may need what is not there yet */
  }
  for (; dynamic[0]; dynamic += 2) if (dynamic[0] < TAGS) of[dynamic[0]] = dynamic[1];
  const uintptr_t *list = (const uintptr_t *)(base + of[RELA]), *end = list + of[RELA_SIZE] / sizeof *list;
  /* Each has a place, a kind, of which a program without libraries has one, and what belongs there. */
  for (; list < end; list += 3) *(uintptr_t *)(base + list[0]) = base + list[2];
  /* Or the list is packed: an address, then bits for the 63 words after it. */
  uintptr_t *at = NULL;
  list = (const uintptr_t *)(base + of[RELR]), end = list + of[RELR_SIZE] / sizeof *list;
  for (; list < end; list++) {
    uintptr_t bits = *list;
    if (!(bits & 1)) {
      at = (uintptr_t *)(base + bits);
      *at++ += base;
      continue;
    }
    for (int i = 0; bits >>= 1; i++) if (bits & 1) at[i] += base;
    at += 63;
  }
  __asm__ volatile("" : : : "memory");
  sup_stack_top = (uintptr_t)stack;
  char **argv = (char **)(stack + 1);
  sup_environment = argv + stack[0] + 1;
  exit(main((int)stack[0], argv));
}

/* --- many bytes at a time -------------------------------------------------------------------- */

#if defined(__AVX__)
enum { SUP_WIDE = 32 };
#else
enum { SUP_WIDE = 16 };
#endif
typedef uint8_t __attribute__((vector_size(SUP_WIDE), aligned(1), may_alias)) SupWide;
typedef uint8_t __attribute__((vector_size(16), aligned(1), may_alias)) Sup16;
typedef uint64_t __attribute__((aligned(1), may_alias)) Sup8;
typedef uint32_t __attribute__((aligned(1), may_alias)) Sup4;
typedef uint16_t __attribute__((aligned(1), may_alias)) Sup2;
#define SUP_ENDS(Part) do { \
    Part a = *(const Part *)f, b = *(const Part *)(f + n - sizeof(Part)); \
    *(Part *)t = a, *(Part *)(t + n - sizeof(Part)) = b; \
    return to; \
  } while (0)
/* The two below have this in them: a compiler makes a call of one from a call of the other. */
static inline __attribute__((always_inline)) void *sup_move(void *to, const void *from, size_t n) {
  enum { W = SUP_WIDE };
  uint8_t *t = to;
  const uint8_t *f = from;
  if (n < 16) {
    if (n >= 8) SUP_ENDS(Sup8);
    if (n >= 4) SUP_ENDS(Sup4);
    if (n >= 2) SUP_ENDS(Sup2);
    if (n) *t = *f;
    return to;
  }
  if (n <= 32) SUP_ENDS(Sup16);
  if (n <= 2 * W) SUP_ENDS(SupWide);
#define SUP_LOAD(name, at) SupWide name = *(const SupWide *)(at)
#define SUP_STORE(at, name) *(SupWide *)(at) = name
  SUP_LOAD(a, f); SUP_LOAD(b, f + W); SUP_LOAD(y, f + n - 2 * W); SUP_LOAD(z, f + n - W);
  if (n > 4 * W) {
    /* The ends are read before and written after the middle, so that the two may overlap. */
    SUP_LOAD(c, f + 2 * W); SUP_LOAD(d, f + 3 * W); SUP_LOAD(w, f + n - 4 * W); SUP_LOAD(x, f + n - 3 * W);
    if ((uintptr_t)t - (uintptr_t)f >= n) {
      size_t i = 4 * W - ((uintptr_t)t & (W - 1));
      for (; i + 4 * W < n; i += 4 * W) {
        SUP_LOAD(p, f + i); SUP_LOAD(q, f + i + W); SUP_LOAD(r, f + i + 2 * W); SUP_LOAD(s, f + i + 3 * W);
        SUP_STORE(t + i, p); SUP_STORE(t + i + W, q); SUP_STORE(t + i + 2 * W, r); SUP_STORE(t + i + 3 * W, s);
      }
    } else {
      size_t i = n - ((uintptr_t)(t + n) & (W - 1));
      for (; i > 4 * W; i -= 4 * W) {
        SUP_LOAD(p, f + i - W); SUP_LOAD(q, f + i - 2 * W); SUP_LOAD(r, f + i - 3 * W); SUP_LOAD(s, f + i - 4 * W);
        SUP_STORE(t + i - W, p); SUP_STORE(t + i - 2 * W, q); SUP_STORE(t + i - 3 * W, r); SUP_STORE(t + i - 4 * W, s);
      }
    }
    SUP_STORE(t + 2 * W, c); SUP_STORE(t + 3 * W, d); SUP_STORE(t + n - 4 * W, w); SUP_STORE(t + n - 3 * W, x);
  }
  SUP_STORE(t, a); SUP_STORE(t + W, b); SUP_STORE(t + n - 2 * W, y); SUP_STORE(t + n - W, z);
  return to;
}
SUP_PLAIN void *memmove(void *to, const void *from, size_t n) { return sup_move(to, from, n); }
SUP_PLAIN void *memcpy(void *restrict to, const void *restrict from, size_t n) { return sup_move(to, from, n); }
SUP_PLAIN void *memset(void *to, int c, size_t n) {
  enum { W = SUP_WIDE };
  uint8_t *t = to;
  uint64_t v = 0x0101010101010101u * (uint8_t)c;
  if (n < 16) {
    if (n >= 8) *(Sup8 *)t = v, *(Sup8 *)(t + n - 8) = v;
    else if (n >= 4) *(Sup4 *)t = (uint32_t)v, *(Sup4 *)(t + n - 4) = (uint32_t)v;
    else for (size_t i = 0; i < n; i++) t[i] = (uint8_t)c;
    return to;
  }
  SupWide all = (uint8_t)c - (SupWide){ 0 };
  if (n < W) {
    Sup16 half = (uint8_t)c - (Sup16){ 0 };
    *(Sup16 *)t = half, *(Sup16 *)(t + n - 16) = half;
    return to;
  }
  SUP_STORE(t, all); SUP_STORE(t + n - W, all);
  for (size_t i = W - ((uintptr_t)t & (W - 1)); i + W < n; i += W) SUP_STORE(t + i, all);
  return to;
}

#if defined(__x86_64__)
/* A bit for each byte of `a` that is the one of `b`. */
static inline uint32_t sup_same(SupWide a, SupWide b) {
#if defined(__AVX2__)
  typedef char __attribute__((vector_size(32))) Chars;
  return (uint32_t)__builtin_ia32_pmovmskb256((Chars)(a == b));
#elif defined(__AVX__)
  typedef char __attribute__((vector_size(16))) Chars;
  typedef union { SupWide all; Chars half[2]; } Halves;
  Halves h = { a }, k = { b };
  return (uint32_t)__builtin_ia32_pmovmskb128(h.half[0] == k.half[0])
    | (uint32_t)__builtin_ia32_pmovmskb128(h.half[1] == k.half[1]) << 16;
#else
  typedef char __attribute__((vector_size(16))) Chars;
  return (uint32_t)__builtin_ia32_pmovmskb128((Chars)(a == b));
#endif
}
#define SUP_ALL_SAME (SUP_WIDE == 32 ? 0xffffffffu : 0xffffu)
#endif
SUP_PLAIN int memcmp(const void *a, const void *b, size_t n) {
  const uint8_t *x = a, *y = b;
#if defined(__x86_64__)
  for (; n >= SUP_WIDE; n -= SUP_WIDE, x += SUP_WIDE, y += SUP_WIDE) {
    uint32_t other = sup_same(*(const SupWide *)x, *(const SupWide *)y) ^ SUP_ALL_SAME;
    if (other) {
      int i = __builtin_ctz(other);
      return x[i] < y[i] ? -1 : 1;
    }
  }
#endif
  for (; n >= 8; n -= 8, x += 8, y += 8) {
    uint64_t u = *(const Sup8 *)x, v = *(const Sup8 *)y;
    if (u != v) return __builtin_bswap64(u) < __builtin_bswap64(v) ? -1 : 1;
  }
  for (; n; n--, x++, y++) if (*x != *y) return *x < *y ? -1 : 1;
  return 0;
}
/* The first byte `c` in `n` bytes, or NULL. Whole steps from an address that is a multiple of their
   size never reach a page that the text is not on. */
SUP_PLAIN void *memchr(const void *p, int c, size_t n) {
  const uint8_t *s = p, *end = n > UINTPTR_MAX - (uintptr_t)s ? (const uint8_t *)UINTPTR_MAX : s + n;
#if defined(__x86_64__)
  if (!n) return NULL;
  const SupWide want = (uint8_t)c - (SupWide){ 0 };
  const uint8_t *at = (const uint8_t *)((uintptr_t)s & ~(uintptr_t)(SUP_WIDE - 1));
  uint32_t found = sup_same(*(const SupWide *)at, want) >> (s - at) << (s - at);
  while (!found) {
    at += SUP_WIDE;
    if (at >= end) return NULL;
    found = sup_same(*(const SupWide *)at, want);
  }
  at += __builtin_ctz(found);
  return at < end ? (void *)at : NULL;
#else
  for (; s < end; s++) if (*s == (uint8_t)c) return (void *)s;
  return NULL;
#endif
}
SUP_PLAIN size_t strlen(const char *s) {
#if defined(__x86_64__)
  const uint8_t *at = (const uint8_t *)((uintptr_t)s & ~(uintptr_t)(SUP_WIDE - 1));
  uint32_t found = sup_same(*(const SupWide *)at, (SupWide){ 0 }) >> ((const uint8_t *)s - at);
  if (found) return (size_t)__builtin_ctz(found);
  do at += SUP_WIDE; while (!(found = sup_same(*(const SupWide *)at, (SupWide){ 0 })));
  return (size_t)(at + __builtin_ctz(found) - (const uint8_t *)s);
#else
  const char *p = s;
  for (; (uintptr_t)p & 7; p++) if (!*p) return (size_t)(p - s);
  for (;; p += 8) {
    uint64_t v = *(const Sup8 *)p, none = (v - 0x0101010101010101u) & ~v & 0x8080808080808080u;
    if (none) return (size_t)(p - s) + (size_t)(__builtin_ctzll(none) >> 3);
  }
#endif
}

/* --- the heap -------------------------------------------------------------------------------- */

/* The heap of `libc.c`, with three things more. It grows at its end. Small blocks that are given
   back wait in a list for their size and are taken again as they are. And a large block is a
   mapping of its own, which goes back to the system, until the program gives one back: from then on
   blocks of this size come from the heap, as new pages take time. */
enum { SUP_QUICK_MOST = 1040, SUP_QUICK_FEW = 16, SUP_ALWAYS_QUICK = 128, SUP_MAPPED = 4, SUP_PAGE = 4096 };
static struct { SupBlock *first; uint32_t n; } sup_quick[SUP_QUICK_MOST / 16 + 1];
static size_t sup_quick_bytes;
static size_t sup_map_from = (size_t)128 << 10;
/* The end of the heap, and the first address in it that was never in use, where there are zeros. */
static char *sup_heap_first, *sup_heap_end, *sup_untouched;
/* The heap is not where the kernel lets a program grow: other things were in the way. */
static bool sup_heap_elsewhere;
static inline void sup_touch(void *end) { if ((char *)end > sup_untouched) sup_untouched = end; }

static void *sup_pages(size_t n) {
  enum { READ_WRITE = 3, OWN_AND_EMPTY = 0x22 };
  long p = sup_ask(SUP_MMAP, 0, (long)n, READ_WRITE, OWN_AND_EMPTY, -1, 0);
  return sup_refused(p) ? NULL : (void *)p;
}
/* Make room for a block of `need` bytes at the end of the heap. */
static bool sup_heap_more(size_t need) {
  size_t have = sup_heap_end ? (size_t)(sup_heap_end - sup_heap_first) : 0;
  size_t step = have / 4 < ((size_t)128 << 10) ? (size_t)128 << 10 : have / 4 > ((size_t)16 << 20) ? (size_t)16 << 20 : have / 4;
  if (!sup_heap_end) {
    uintptr_t at = (uintptr_t)sup_ask(SUP_BRK, 0, 0, 0, 0, 0, 0);
    sup_heap_first = sup_heap_end = (char *)((at + 15) & ~(uintptr_t)15);
  }
  size_t more = (need + step + 2 * SUP_HEAD + SUP_PAGE - 1) & ~(size_t)(SUP_PAGE - 1);
  char *to = (char *)(((uintptr_t)sup_heap_end + more) & ~(uintptr_t)15);
  if (sup_heap_elsewhere || to < sup_heap_end || sup_ask(SUP_BRK, (long)to, 0, 0, 0, 0, 0) != (long)to) {
    /* Something else lies there. The heap goes on in a mapping, and the block that ends the old
       part, which is in use for ever, stays. */
    to = sup_pages(more);
    if (!to) return false;
    sup_heap_first = to, sup_heap_end = to + more, sup_untouched = to, sup_heap_elsewhere = true;
    SupBlock *b = (SupBlock *)to;
    sup_after(b, more - SUP_HEAD)->size = SUP_USED;
    sup_give(b, more - SUP_HEAD);
    sup_touch(b + 1);
    return true;
  }
  SupBlock *b;
  size_t n = (size_t)(to - sup_heap_end);
  if (sup_heap_end == sup_heap_first) {
    b = (SupBlock *)sup_heap_end, n -= SUP_HEAD;
  } else {
    /* The end of the heap was a used block without contents. It begins the new part, or belongs to
       the free block before it. */
    b = (SupBlock *)(sup_heap_end - SUP_HEAD);
    if (!(b->size & SUP_BEFORE_USED)) {
      SupBlock *end = b;
      n += b->before;
      b = (SupBlock *)((char *)b - b->before);
      sup_take_out(b);
      end->before = end->size = 0;
    }
  }
  sup_heap_end = to;
  sup_after(b, n)->size = SUP_USED;
  sup_give(b, n);
  sup_touch(b + 1);
  return true;
}
static void *sup_from_heap(size_t need) {
  int i = sup_list(need), tries = 16;
  uint64_t more = i == 63 ? 0 : sup_heap.some >> (i + 1) << (i + 1);
  SupBlock *b = sup_heap.list[i];
  while (b && sup_size(b) < need) b = more && --tries == 0 ? NULL : b->next;
  if (!b && more) b = sup_heap.list[__builtin_ctzll(more)];
  if (!b) return NULL;
  sup_take_out(b);
  size_t have = sup_size(b);
  void *p = sup_use(b, have, need);
  /* The block after this one begins with three numbers. */
  sup_touch((char *)b + (have - need >= 2 * SUP_HEAD ? need + sizeof(SupBlock) : have));
  return p;
}
static void sup_to_heap(SupBlock *b) {
  SupBlock *next = sup_after(b, sup_size(b));
  size_t n = sup_size(b);
  if (!(next->size & SUP_USED)) sup_take_out(next), n += sup_size(next);
  if (!(b->size & SUP_BEFORE_USED)) {
    n += b->before;
    b = (SupBlock *)((char *)b - b->before);
    sup_take_out(b);
  }
  sup_give(b, n);
  /* Give the end of the heap back when it is much more than the next block can need. */
  char *end = (char *)b + n + SUP_HEAD;
  if (end == sup_heap_end && !sup_heap_elsewhere && n > 2 * sup_map_from + ((size_t)1 << 20)) {
    size_t keep = ((uintptr_t)b + 2 * SUP_PAGE) / SUP_PAGE * SUP_PAGE - (uintptr_t)b;
    char *to = (char *)b + keep;
    if (sup_ask(SUP_BRK, (long)to, 0, 0, 0, 0, 0) != (long)to) return;
    sup_take_out(b);
    sup_heap_end = to;
    sup_after(b, keep - SUP_HEAD)->size = SUP_USED;
    sup_give(b, keep - SUP_HEAD);
    sup_untouched = to;
  }
}
/* All small blocks that wait become ordinary free ones again. */
static void sup_quick_back(void) {
  for (size_t i = 0; i < sizeof sup_quick / sizeof sup_quick[0]; i++) {
    for (SupBlock *b = sup_quick[i].first, *next; b; b = next) next = b->next, sup_to_heap(b);
    sup_quick[i].first = NULL, sup_quick[i].n = 0;
  }
  sup_quick_bytes = 0;
}
[[gnu::noinline]] static void *sup_slow_malloc(size_t n, size_t need) {
  if (!need) {
    errno = ENOMEM;
    return NULL;
  }
  if (need >= sup_map_from) {
    size_t all = (n + SUP_HEAD + SUP_PAGE - 1) & ~(size_t)(SUP_PAGE - 1);
    SupBlock *b = sup_pages(all);
    if (b) {
      b->size = all | SUP_USED | SUP_MAPPED;
      return (char *)b + SUP_HEAD;
    }
  }
  void *p = sup_from_heap(need);
  if (!p && sup_quick_bytes) sup_quick_back(), p = sup_from_heap(need);
  if (!p && sup_heap_more(need)) p = sup_from_heap(need);
  if (!p) errno = ENOMEM;
  return p;
}
size_t malloc_usable_size(void *p) {
  if (!p) return 0;
  SupBlock *b = (SupBlock *)((char *)p - SUP_HEAD);
  return sup_size(b) - (b->size & SUP_MAPPED ? SUP_HEAD : sizeof(size_t));
}
SUP_PLAIN void *malloc(size_t n) {
  size_t need = sup_need(n);
  if (need - 1 < SUP_QUICK_MOST) {
    SupBlock *b = sup_quick[need / 16].first;
    if (b) {
      sup_quick[need / 16].first = b->next, sup_quick[need / 16].n--;
      sup_quick_bytes -= need;
      return (char *)b + SUP_HEAD;
    }
  }
  return sup_slow_malloc(n, need);
}
SUP_PLAIN void free(void *p) {
  if (!p) return;
  SupBlock *b = (SupBlock *)((char *)p - SUP_HEAD);
  size_t n = sup_size(b);
  if (n <= SUP_QUICK_MOST && (n <= SUP_ALWAYS_QUICK || sup_quick[n / 16].n < SUP_QUICK_FEW)) {
    b->next = sup_quick[n / 16].first;
    sup_quick[n / 16].first = b, sup_quick[n / 16].n++;
    sup_quick_bytes += n;
    return;
  }
  if (!(b->size & SUP_MAPPED)) {
    sup_to_heap(b);
    return;
  }
  if (n >= sup_map_from && n <= (size_t)32 << 20) sup_map_from = n + 1;
  (void)sup_ask(SUP_MUNMAP, (long)b, (long)n, 0, 0, 0, 0);
}
SUP_PLAIN void *calloc(size_t n, size_t size) {
  size_t all;
  if (__builtin_mul_overflow(n, size, &all)) return NULL;
  char *until = sup_untouched, *first = sup_heap_first;
  void *p = malloc(all);
  /* Or a compiler makes the two calls one of `calloc`, which is this function. */
  __asm__ volatile("" : "+r"(p));
  if (!p || ((SupBlock *)((char *)p - SUP_HEAD))->size & SUP_MAPPED) return p;
  /* Zeros are there already where nothing ever was, except for what a free block begins with. */
  if (first == sup_heap_first && (char *)p >= first && (char *)p + all > until && (char *)p < sup_heap_end) {
    size_t used = (char *)p < until ? (size_t)(until - (char *)p) : 0;
    all = all < SUP_HEAD ? all : used < SUP_HEAD ? SUP_HEAD : used;
  }
  return memset(p, 0, all);
}
SUP_PLAIN void *realloc(void *p, size_t n) {
  if (!p) return malloc(n);
  SupBlock *b = (SupBlock *)((char *)p - SUP_HEAD);
  size_t need = sup_need(n), have = sup_size(b);
  if (!need) return NULL;
  if (b->size & SUP_MAPPED) {
    size_t all = (n + SUP_HEAD + SUP_PAGE - 1) & ~(size_t)(SUP_PAGE - 1);
    if (all == have) return p;
    enum { MAY_MOVE = 1 };
    long to = sup_ask(SUP_MREMAP, (long)b, (long)have, (long)all, MAY_MOVE, 0, 0);
    if (sup_refused(to)) return NULL;
    b = (SupBlock *)to;
    b->size = all | SUP_USED | SUP_MAPPED;
    return (char *)b + SUP_HEAD;
  }
  if (have >= need && (have <= SUP_QUICK_MOST || have - need < have / 4)) return p;
  SupBlock *next = sup_after(b, have);
  if (have > SUP_QUICK_MOST || need > SUP_QUICK_MOST) {
    if (have < need && !(next->size & SUP_USED) && have + sup_size(next) >= need) {
      sup_take_out(next), have += sup_size(next);
    }
    if (have >= need) {
      /* What is given back may have a free block after it. */
      SupBlock *end = sup_after(b, have);
      if (have - need >= 2 * SUP_HEAD && !(end->size & SUP_USED)) sup_take_out(end), have += sup_size(end);
      sup_touch((char *)b + (have - need >= 2 * SUP_HEAD ? need + sizeof(SupBlock) : have));
      return sup_use(b, have, need);
    }
  }
  void *q = malloc(n);
  if (!q) return NULL;
  size_t old = malloc_usable_size(p);
  memcpy(q, p, old < n ? old : n);
  free(p);
  return q;
}
#endif
