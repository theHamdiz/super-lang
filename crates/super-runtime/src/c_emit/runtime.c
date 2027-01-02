#if defined(__GNUC__) && !defined(__clang__) && __GNUC__ == 15
/* In a function that reads anything `volatile`, GCC 15 deletes what is written into a new block
   although the function returns the block. */
#pragma GCC optimize("no-tree-dse")
#endif
#ifdef SUP_COUNT_HEAP
/* The program asks how much memory it holds. Every block counts with the size that the allocator
   has set aside for it. */
#if defined(_WIN32)
#include <malloc.h>
#define SUP_ROOM(p) _msize(p)
#elif defined(__APPLE__)
#include <malloc/malloc.h>
#define SUP_ROOM(p) malloc_size(p)
#elif defined(__FreeBSD__)
#include <malloc_np.h>
#define SUP_ROOM(p) malloc_usable_size(p)
#elif defined(__linux__) || defined(__wasi__)
#include <malloc.h>
#define SUP_ROOM(p) malloc_usable_size(p)
#elif defined(SUPER_METAL)
#define SUP_ROOM(p) malloc_usable_size(p)
#else
#define SUP_ROOM(p) ((size_t)0)
#endif
static int64_t sup_heap_live, sup_heap_peak;
#ifdef SUPER_METAL
/* One thread, and small processors have no atomic instructions for 64 bits. */
#define SUP_HEAP_ADD(p, n) (*(p) += (n))
#define SUP_HEAP_GET(p) (*(p))
#define SUP_HEAP_SET(p, v) ((void)(*(p) = (v)))
#define SUP_HEAP_SWAP(p, old, v) (*(p) = (v), true)
#else
#define SUP_HEAP_ADD(p, n) __atomic_add_fetch(p, n, __ATOMIC_RELAXED)
#define SUP_HEAP_GET(p) __atomic_load_n(p, __ATOMIC_RELAXED)
#define SUP_HEAP_SET(p, v) __atomic_store_n(p, v, __ATOMIC_RELAXED)
#define SUP_HEAP_SWAP(p, old, v) __atomic_compare_exchange_n(p, old, v, true, __ATOMIC_RELAXED, __ATOMIC_RELAXED)
#endif
static int64_t sup_heap_now(void) { return SUP_HEAP_GET(&sup_heap_live); }
static int64_t sup_heap_most(void) { return SUP_HEAP_GET(&sup_heap_peak); }
/* The peak is at least `most`: what a measurement gives back to the one around it. */
static int64_t sup_heap_raise(int64_t most) {
  int64_t peak = sup_heap_most();
  while (most > peak && !SUP_HEAP_SWAP(&sup_heap_peak, &peak, most)) {}
  return most > peak ? most : peak;
}
static void sup_heap_count(int64_t more) { sup_heap_raise(SUP_HEAP_ADD(&sup_heap_live, more)); }
static int64_t sup_heap_mark(void) {
  int64_t live = sup_heap_now();
  SUP_HEAP_SET(&sup_heap_peak, live);
  return live;
}
/* What was in use at once since `sup_heap_mark` gave `from`, if that is more than `limit`, or 0.
   The peak becomes `most` again if that was higher, for whoever measures around this. */
static int64_t sup_heap_over(int64_t limit, int64_t from, int64_t most) {
  int64_t peak = sup_heap_most();
  sup_heap_raise(most);
  return peak - from > limit ? peak - from : 0;
}
static void *sup_heap_got(void *p) {
  if (p) sup_heap_count((int64_t)SUP_ROOM(p));
  return p;
}
static void *sup_heap_malloc(size_t n) { return sup_heap_got(malloc(n)); }
static void *sup_heap_calloc(size_t n, size_t each) { return sup_heap_got(calloc(n, each)); }
static void *sup_heap_realloc(void *p, size_t n) {
  int64_t before = p ? (int64_t)SUP_ROOM(p) : 0;
  void *q = realloc(p, n);
  if (q) sup_heap_count((int64_t)SUP_ROOM(q) - before);
  return q;
}
static void sup_heap_free(void *p) {
  if (p) sup_heap_count(-(int64_t)SUP_ROOM(p));
  free(p);
}
#define malloc(n) sup_heap_malloc(n)
#define calloc(n, each) sup_heap_calloc(n, each)
#define realloc(p, n) sup_heap_realloc(p, n)
#define free(p) sup_heap_free(p)
#endif
/* Under AddressSanitizer released arena memory is off limits, so a use after release is reported
   like one of freed memory. */
#if defined(__SANITIZE_ADDRESS__)
#include <sanitizer/asan_interface.h>
#define SUP_CLOSE_MEM(p, n) ASAN_POISON_MEMORY_REGION((p), (n))
#define SUP_OPEN_MEM(p, n) ASAN_UNPOISON_MEMORY_REGION((p), (n))
#else
#define SUP_CLOSE_MEM(p, n) ((void)0)
#define SUP_OPEN_MEM(p, n) ((void)0)
#endif
/* Fat string matching Super C-ABI `str` (ptr + len = 16 bytes). */
typedef struct {
  const char *ptr;
  int64_t len;
} SuperStr;

typedef enum {
  SUPER_TAG_NULL = 0,
  SUPER_TAG_BOOL,
  SUPER_TAG_INT,
  SUPER_TAG_FLOAT,
  SUPER_TAG_STR,
  SUPER_TAG_RANGE, /* `a..b` kept as a value; a loop over one never makes it */
  SUPER_TAG_ARR,
  SUPER_TAG_OBJ,   /* struct, map or sum: (key, value) pairs in insertion order */
  SUPER_TAG_ERR,   /* `fail` payload; absent to `or`, distinct from `none` */
  SUPER_TAG_BYTES, /* binary data: a SuperArr of kind 3 */
  SUPER_TAG_FN,    /* function value with its captures */
  SUPER_TAG_DUR,   /* nanoseconds */
  SUPER_TAG_UNHANDLED /* `super_host_net`: not one of its functions; never a program value */
} SuperTag;

/* In front of every text and every element buffer. `rc` counts the holders; a negative count marks
   static data, which is never released. See docs/MEMORY_MODEL.md. */
typedef struct {
  int64_t rc;
  int64_t cap; /* bytes behind the head */
} SupHead;
#define SUP_HEAD(p) ((SupHead *)(void *)((uintptr_t)(p) - sizeof(SupHead)))
/* Program text with its head. */
#define SUP_TEXT(name, ...) \
  static const struct { SupHead head; char text[sizeof(__VA_ARGS__)]; } name##_ = { { -1, 0 }, __VA_ARGS__ }; \
  [[maybe_unused]] static const char *const name = name##_.text
#define SUP_LIT(...) ({ SUP_TEXT(lit, __VA_ARGS__); lit; })

/* Array storage. `soft`: a dense buffer that stands for a plain array and becomes tagged when a
   value of another type is stored; host-made dense arrays convert the value instead. */
typedef struct SuperArr {
  int64_t rc; /* holders; writes need to be the only one */
  struct SuperVal *items; /* kind 0 */
  double *f64s;           /* kind 1 */
  int64_t *i64s;          /* kind 2 */
  uint8_t *u8s;           /* kind 3 */
  size_t len;
  size_t cap;
  int kind;
  uint8_t soft;
} SuperArr;

typedef struct SuperObj SuperObj;
typedef struct SuperFn SuperFn;

typedef struct {
  int64_t rc;
  int64_t start, end;
} SuperRange;

/* Two words, moved one at a time (`super_take`, `super_put`): reading both at once what was just
   written word by word makes the processor wait. */
typedef struct SuperVal {
  SuperTag tag;
  union {
    int64_t i;
    double f;
    int b;
    const char *s; /* UTF-8, NUL-terminated; U+0000 inside is stored as C0 80 */
    const SuperRange *range;
    SuperArr *arr;
    SuperObj *obj;
    const SuperFn *fn;
  } as;
} SuperVal;
static_assert(sizeof(SuperVal) == 16 || sizeof(void *) < 8);

struct SuperFn {
  int64_t rc;
  uint32_t index;
  uint32_t n;
  SuperVal env[];
};

/* Struct / map / sum payload. Its only holder updates it in place.
   `region`: SUP_REG_DURABLE (calloc), SUP_REG_REQ (request bump) or SUP_REG_CONN.
   See docs/MEMORY_MODEL.md. */
enum { SUP_REG_DURABLE = 0, SUP_REG_REQ = 1, SUP_REG_CONN = 2 };
enum { SUPER_IS_STRUCT = 0, SUPER_IS_MAP = 1, SUPER_IS_SUM = 2 };
struct SuperObj {
  int64_t rc;
  uint32_t n;
  uint32_t cap;
  uint32_t is_map; /* SUPER_IS_* */
  uint32_t tag;    /* sum discriminant */
  uint8_t region;
  uint32_t slots;  /* size of `table`, a power of two */
  const char *name;    /* NULL for maps and anonymous records */
  const char *variant; /* sums only */
  const char **keys;   /* owned, like the values */
  SuperVal *vals;      /* behind the object, or a block of their own once it grew */
  uint32_t *table; /* key hash -> position + 1, built once `n` is large */
#ifdef SUP_DROPS
  const struct SupKind *kind; /* NULL unless it has to be dropped, or its fields in order */
  struct SupGuard *guard;     /* only when its type has a `drop` method */
#endif
};
#ifdef SUP_DROPS
/* A type that declares `Drop`, or whose fields may hold such values. */
typedef struct SupKind {
  SuperVal (*drop)(SuperVal *restrict, int); /* NULL: only the fields matter */
  uint32_t n;
  const char *const *fields; /* in the order of their declaration */
} SupKind;
/* Shared by all copies of a value, also by changed ones: `drop` runs once for all of them. */
typedef struct SupGuard {
  int64_t rc;
  bool done;
} SupGuard;
#endif

typedef struct {
  int64_t index; /* next value to yield */
  int64_t end;
  int64_t start;
  SuperArr *arr; /* owned; NULL for ranges */
} SuperIter;

static const SuperVal SUPER_NULL = { .tag = SUPER_TAG_NULL, .as = { .i = 0 } };
static const SuperVal SUPER_UNHANDLED = { .tag = SUPER_TAG_UNHANDLED, .as = { .i = 0 } };
static int super_argc = 0;
static char **super_argv = 0;
/* Name of the running `test` block. */
static const char *super_test = "";
/* Some string holds a U+0000. Until then the two-byte form never needs a search. */
static bool sup_nul_seen = false;
/* What the last string scans found out, so loops over one string do not start over. Strings do
   not change; whatever reuses the memory of one calls `sup_forget_text`. Each thread has notes of
   its own, and another one may release the text. So a thread also forgets a block that it gets
   (`sup_block`), and everything where it may get texts from others: at both ends of its part in a
   shared loop. */
static _Thread_local struct { const char *s; int64_t k; const char *p; } sup_seek;
static _Thread_local struct { const char *s; size_t n; } sup_measured;
/* The last long one, which short ones in between do not push out. A parser takes thousands of
   small slices from one text. */
#define SUP_LONG_TEXT 1024
static _Thread_local struct { const char *s; size_t n; } sup_long;
/* The lengths of long texts that grew in place, so that building one does not measure it again for
   every piece. A text whose old end holds another byte has grown since. */
static _Thread_local struct { const char *s; size_t n; } sup_grown[8];
#define SUP_GROWN(p) (&sup_grown[(uintptr_t)(p) >> 4 & 7])
static inline void sup_forget_text(void) {
  sup_seek.s = nullptr;
  sup_measured.s = nullptr;
  sup_long.s = nullptr;
  for (int i = 0; i < 8; ++i) sup_grown[i].s = nullptr;
}
static inline void sup_forget_one(const void *p) {
  if (sup_seek.s == p) sup_seek.s = nullptr;
  if (sup_measured.s == p) sup_measured.s = nullptr;
  if (sup_long.s == p) sup_long.s = nullptr;
  if (SUP_GROWN(p)->s == p) SUP_GROWN(p)->s = nullptr;
}

/* Stored length of `s`, which is about to grow, and the note of its new one. */
static inline size_t sup_grown_len(const char *s) {
  auto g = SUP_GROWN(s);
  return g->s == s && !s[g->n] ? g->n : strlen(s);
}
static inline void sup_note_grown(const char *s, size_t n) {
  if (n < 256) return;
  auto g = SUP_GROWN(s);
  g->s = s;
  g->n = n;
}

#ifdef SUP_SHARES
#define SUP_NEW_TEXTS sup_forget_text()
/* This thread does rounds of a loop that it shares (1) or helps with (2); see `share.c`. */
static _Thread_local int sup_sharing;
static void sup_leave_loop(void);
static void sup_end_alone(void);
#else
#define sup_leave_loop() ((void)0)
#define sup_end_alone() ((void)0)
#endif
#ifdef SUP_ATTEMPTS
#if defined(__wasm__) || defined(SUPER_METAL)
#error "a failure ends the program on this target, so `sys_attempt` cannot catch it"
#endif
#include <setjmp.h>
/* The innermost `host.sys_attempt` of this thread. A failure in it goes on there. */
static _Thread_local struct SupTry { jmp_buf end; } *sup_try = nullptr;
#define SUP_FAIL_TRY if (sup_try) { sup_leave_loop(); longjmp(sup_try->end, 1); }
static _Atomic int sup_quiet = 0;
#define SUP_QUIET sup_quiet
#else
#define SUP_FAIL_TRY
#define SUP_QUIET 0
#endif
/* What the runtime library does before a failed program exits: a server answers its clients. */
static void (*sup_last_words)(void) = nullptr;
#if defined(SUPER_LINUX)
static bool sup_can_print(void);
#endif
/* Did all output arrive? A program whose text a full disk did not take has failed. One that was
   started without an output has nowhere to write, and goes on. */
static bool sup_all_printed(void) {
  bool lost = ferror(stdout) != 0;
  lost |= fflush(stdout) != 0;
#if defined(SUPER_LINUX)
  lost = lost && sup_can_print();
#elif (defined(__unix__) || defined(__APPLE__)) && !defined(SUPER_METAL)
  lost = lost && fcntl(1, F_GETFD) >= 0;
#endif
  if (lost) fprintf(stderr, "error: cannot print: the output was not taken in full\n");
  return !lost;
}
/* Unrecoverable failure: finish stdout, name the reason, exit with status 1. */
[[noreturn, gnu::cold, gnu::noinline]] static void sup_stop(const char *kind, const char *why) {
  SUP_FAIL_TRY;
  sup_end_alone();
  fflush(stdout);
  fprintf(stderr, "error: %s", kind);
  /* Without the marks of type names; see `sup_buf_name`. */
  if (!why) why = "";
  for (const char *mark; (mark = strstr(why, "\xEE\x80\x80")); ) {
    fwrite(why, 1, (size_t)(mark - why), stderr);
    for (why = mark + 3; *why >= '0' && *why <= '9'; ++why) {}
  }
  fprintf(stderr, "%s\n", why);
  if (super_test[0]) fprintf(stderr, "  in test \"%s\"\n", super_test);
  fflush(stderr);
  if (sup_last_words) sup_last_words();
  exit(1);
}
[[noreturn, gnu::cold, gnu::noinline]] static void sup_panic(const char *why) {
  sup_stop("panic: ", why);
}
[[noreturn, gnu::cold, gnu::noinline, gnu::format(printf, 2, 3)]]
static void sup_panicf(const char *kind, const char *fmt, ...) {
  char why[1024];
  va_list ap;
  va_start(ap, fmt);
  vsnprintf(why, sizeof why, fmt, ap);
  va_end(ap);
  sup_stop(kind, why);
}
[[noreturn, gnu::cold, gnu::noinline, maybe_unused]] static void sup_arguments(int wants, int given) {
  sup_panicf("", "this function takes %d argument%s, not %d", wants, wants == 1 ? "" : "s", given);
}
[[noreturn, gnu::cold, gnu::noinline]] static void sup_oom(void) { sup_panic("out of memory"); }
[[noreturn, gnu::cold, gnu::noinline]] static void sup_oob(int64_t i, int64_t n) {
  sup_panicf("panic: ", "index %lld is out of bounds for length %lld", (long long)i, (long long)n);
}
[[noreturn, gnu::cold, gnu::noinline]] static void sup_div_zero(int64_t a, bool rem) {
  sup_panicf("panic: ", rem ? "remainder by zero (%lld %% 0)" : "division by zero (%lld / 0)", (long long)a);
}
/* Checked index: returns `i` when it addresses one of `n` elements, stops the program otherwise. */
static inline int64_t sup_new_len(int64_t n) {
  if ((uint64_t)n >> 44) sup_panicf("panic: ", "cannot make an array of length %lld", (long long)n);
  return n;
}
static inline int64_t sup_ix(int64_t i, int64_t n) {
  if (__builtin_expect((uint64_t)i >= (uint64_t)n, 0)) sup_oob(i, n);
  return i;
}
static inline SuperVal super_err(const char *s) {
  SuperVal r = { .tag = SUPER_TAG_ERR, .as = { .s = s } };
  return r;
}
static inline SuperVal super_int(int64_t v) [[unsequenced]] {
  SuperVal r = { .tag = SUPER_TAG_INT, .as = { .i = v } };
  return r;
}
static inline SuperVal super_float(double v) [[unsequenced]] {
  SuperVal r = { .tag = SUPER_TAG_FLOAT, .as = { .f = v } };
  return r;
}
static inline SuperVal super_bool(int v) [[unsequenced]] {
  SuperVal r = { .tag = SUPER_TAG_BOOL, .as = { .b = v ? 1 : 0 } };
  return r;
}
static inline SuperVal super_str(const char *v) [[unsequenced]] {
  SuperVal r = { .tag = SUPER_TAG_STR, .as = { .s = v } };
  return r;
}
static inline SuperVal super_duration(int64_t ns) [[unsequenced]] {
  SuperVal r = { .tag = SUPER_TAG_DUR, .as = { .i = ns } };
  return r;
}
/* Request-scoped bump arena for boxed request lifetimes (HTTP App.serve). */
typedef struct {
  uint8_t *base; size_t cur, cap; int64_t depth; bool ready;
  /* Diagnostics for alloc_probe / soak (reset on enter). */
  uint64_t arena_bytes;   /* bytes bumped this request */
  uint64_t promoted_objs; /* objects deep-copied to durable at promote */
  uint64_t stay_objs;     /* SuperObj born in the arena this request */
} SupReqArena;
static _Thread_local SupReqArena sup_req;
/* Connection-scoped bump arena: Conn + peer/buf born at accept live here and are
   bulk-reclaimed at connection close (MADV_DONTNEED). Nested under request arenas
   so keep-alive revive can keep_str into the conn arena instead of durable malloc.
   See docs/MEMORY_MODEL.md "Conn copy-on-write" / connection churn. */
typedef struct {
  uint8_t *base; size_t cur, cap; int64_t depth; bool ready;
  uint64_t arena_bytes;      /* bytes currently bumped */
  uint64_t reclaimed_bytes;  /* bytes rewound on the last leave */
  uint64_t enter_count;
  uint64_t leave_count;
} SupConnArena;
static _Thread_local SupConnArena sup_conn;
/* Set SUPER_PROMOTE_EVERYTHING=1 to force durable alloc even inside a request
   (differential escape-analysis oracle). */
static inline int sup_promote_everything(void) {
  const char *e = getenv("SUPER_PROMOTE_EVERYTHING");
  return e && e[0] == '1';
}
#ifndef MAP_NORESERVE
#define MAP_NORESERVE 0
#endif
static void sup_req_init(void) {
  if (sup_req.ready) return;
  sup_req.ready = true;
#if (defined(__linux__) || defined(__APPLE__) || defined(__FreeBSD__)) && !defined(SUPER_METAL)
  for (size_t cap = (size_t)1 << (sizeof(void *) == 8 ? 34 : 28); cap >= ((size_t)16 << 20); cap >>= 2) {
    void *p = mmap(nullptr, cap, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0);
    if (p == MAP_FAILED) continue;
#if defined(MADV_NOHUGEPAGE)
    (void)madvise(p, (size_t)2 << 20, MADV_NOHUGEPAGE);
#endif
    sup_req.base = (uint8_t *)p; sup_req.cap = cap; return;
  }
#endif
}
static void sup_conn_init(void) {
  if (sup_conn.ready) return;
  sup_conn.ready = true;
#if (defined(__linux__) || defined(__APPLE__) || defined(__FreeBSD__)) && !defined(SUPER_METAL)
  /* 64 MiB is plenty for one Conn + peer strings + keep_str copies. */
  size_t cap = (size_t)64 << 20;
  void *p = mmap(nullptr, cap, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0);
  if (p != MAP_FAILED) {
#if defined(MADV_NOHUGEPAGE)
    (void)madvise(p, (size_t)2 << 20, MADV_NOHUGEPAGE);
#endif
    sup_conn.base = (uint8_t *)p; sup_conn.cap = cap;
  }
#endif
}
#define SUP_CONN_NESTED ((size_t)-1)
/* `SUP_NO_ARENAS`: the program never begins a request or a connection, or its values have to be
   dropped one by one. */
#ifdef SUP_NO_ARENAS
enum { SUP_ARENAS = 0 };
#else
enum { SUP_ARENAS = 1 };
#endif
static inline int sup_conn_active(void) { return SUP_ARENAS && sup_conn.depth > 0 && sup_conn.base != nullptr; }
static inline int sup_conn_contains(const void *p) {
  if (!SUP_ARENAS) return 0;
  uintptr_t b = (uintptr_t)sup_conn.base, q = (uintptr_t)p;
  return b && q >= b && q < b + sup_conn.cap;
}
static inline void *sup_conn_alloc(size_t n, size_t align) {
  if (!sup_conn_active()) return nullptr;
  size_t at = (sup_conn.cur + (align - 1)) & ~(align - 1);
  if (at > sup_conn.cap || n > sup_conn.cap - at) return nullptr;
  void *p = sup_conn.base + at;
  SUP_OPEN_MEM(p, n ? n : 1);
  memset(p, 0, n ? n : 1);
  size_t used = (n ? n : 1);
  sup_conn.cur = at + used;
  sup_conn.arena_bytes += used;
  return p;
}
static inline size_t sup_conn_enter(void) {
  if (!sup_conn.ready) sup_conn_init();
  if (sup_conn.depth > 0) return SUP_CONN_NESTED;
  if (!sup_conn.base) return SUP_CONN_NESTED; /* no mmap: stay on malloc */
  /* One connection at a time on this thread (Server.serve is sync). */
  if (sup_conn.cur != 0) {
    /* Previous connection forgot leave — reclaim before reuse. */
    size_t old = sup_conn.cur;
    SUP_CLOSE_MEM(sup_conn.base, old);
    sup_conn.cur = 0;
    sup_conn.reclaimed_bytes = old;
#if defined(MADV_DONTNEED)
    if (old > 0) {
      (void)madvise(sup_conn.base, old, MADV_DONTNEED);
    }
#endif
  }
  sup_conn.depth = 1;
  sup_conn.arena_bytes = 0;
  sup_conn.enter_count += 1;
  return sup_conn.cur;
}
static inline int64_t sup_conn_leave(size_t mark) {
  if (mark == SUP_CONN_NESTED) return 0;
  if (sup_conn.depth <= 0) return 0;
  size_t old = sup_conn.cur;
  size_t from_mark = mark;
  if (from_mark > old) from_mark = 0;
  size_t reclaimed = old > from_mark ? old - from_mark : 0;
  sup_conn.depth = 0;
  if (reclaimed) SUP_CLOSE_MEM(sup_conn.base + from_mark, reclaimed);
  sup_conn.cur = from_mark;
  sup_forget_text();
  sup_conn.reclaimed_bytes = reclaimed;
  sup_conn.arena_bytes = from_mark;
  sup_conn.leave_count += 1;
#if defined(MADV_DONTNEED)
  if (sup_conn.base && reclaimed > 0) {
    size_t page = (size_t)4096;
    size_t from = (from_mark + page - 1) & ~(page - 1);
    if (from < old) (void)madvise(sup_conn.base + from, old - from, MADV_DONTNEED);
  }
#endif
  {
    const char *tr = getenv("SUPER_CONN_TRACE");
    if (tr && tr[0] == '1') {
      fprintf(stderr,
              "super: conn-arena leave reclaimed_bytes=%zu enter_count=%llu leave_count=%llu\n",
              reclaimed,
              (unsigned long long)sup_conn.enter_count,
              (unsigned long long)sup_conn.leave_count);
    }
  }
  return (int64_t)reclaimed;
}
#define SUP_REQ_NESTED ((size_t)-1)
static inline size_t sup_req_enter(void) {
  if (!sup_req.ready) sup_req_init();
  if (sup_req.depth > 0) return SUP_REQ_NESTED;
  if (!sup_req.base) return SUP_REQ_NESTED; /* no mmap: stay on malloc */
  sup_req.depth = 1;
  /* Nested enter is rejected above; top-level enter clears per-request counters. */
  if (sup_req.cur == 0) {
    /* keep counters across keep-alive only for the current mark window */
  }
  return sup_req.cur;
}
static inline int sup_req_active(void) { return SUP_ARENAS && sup_req.depth > 0 && sup_req.base != nullptr; }
static inline int sup_req_contains(const void *p) {
  if (!SUP_ARENAS) return 0;
  uintptr_t b = (uintptr_t)sup_req.base, q = (uintptr_t)p;
  return b && q >= b && q < b + sup_req.cap;
}
static inline void *sup_req_alloc(size_t n, size_t align) {
  if (sup_req_active()) {
    size_t at = (sup_req.cur + (align - 1)) & ~(align - 1);
    if (at <= sup_req.cap && n <= sup_req.cap - at) {
      void *p = sup_req.base + at;
      SUP_OPEN_MEM(p, n ? n : 1);
      memset(p, 0, n ? n : 1);
      size_t used = (n ? n : 1);
      sup_req.cur = at + used;
      sup_req.arena_bytes += used;
      return p;
    }
  }
  /* Outside a request but inside a connection: birth into the conn arena. */
  if (sup_conn_active()) {
    void *p = sup_conn_alloc(n, align);
    if (p) return p;
  }
  void *p = malloc(n ? n : 1);
  if (!p) sup_oom();
  return p;
}
static inline void *sup_req_calloc(size_t nmemb, size_t sz) {
  size_t n = nmemb * sz;
  if (!n) n = 1;
  if (sup_req_active()) return sup_req_alloc(n, 8);
  if (sup_conn_active()) {
    void *p = sup_conn_alloc(n, 8);
    if (p) return p;
  }
  void *p = calloc(nmemb ? nmemb : 1, sz ? sz : 1);
  if (!p) sup_oom();
  return p;
}
static inline void sup_req_leave(size_t mark) {
  if (mark == SUP_REQ_NESTED) return;
  size_t old = sup_req.cur;
  sup_req.depth = 0;
  sup_forget_text();
  if (old != mark) {
    if (old > mark) SUP_CLOSE_MEM(sup_req.base + mark, old - mark);
    sup_req.cur = mark;
#if defined(MADV_DONTNEED)
    if (sup_req.base && old > mark) {
      size_t page = (size_t)4096;
      size_t from = (mark + page - 1) & ~(page - 1);
      if (from < old) (void)madvise(sup_req.base + from, old - from, MADV_DONTNEED);
    }
#endif
  }
}
/* Zeroed memory that lives as long as the object at `owner`; NULL means the current region. */
static inline void *sup_mem_for(const void *owner, size_t n) {
  if (!owner) return sup_req_calloc(1, n);
  if (sup_req_contains(owner)) return sup_req_calloc(1, n);
  if (sup_conn_contains(owner)) {
    void *p = sup_conn_alloc(n, 8);
    if (p) return p;
  }
  void *p = calloc(1, n ? n : 1);
  if (!p) sup_oom();
  return p;
}
static inline size_t super_arr_width(int kind) {
  return kind == 0 ? sizeof(SuperVal) : kind == 3 ? 1 : 8;
}
static inline void *super_arr_data(const SuperArr *a) {
  return a->kind == 0 ? (void *)a->items : a->kind == 1 ? (void *)a->f64s
       : a->kind == 2 ? (void *)a->i64s : (void *)a->u8s;
}
static inline void super_arr_set_data(SuperArr *a, void *p) {
  a->items = nullptr; a->f64s = nullptr; a->i64s = nullptr; a->u8s = nullptr;
  if (a->kind == 0) a->items = (SuperVal *)p;
  else if (a->kind == 1) a->f64s = (double *)p;
  else if (a->kind == 2) a->i64s = (int64_t *)p;
  else a->u8s = (uint8_t *)p;
}
/* --- ownership ----------------------------------------------------------------------------------
   Every variable, operand, element, field and capture owns one count of the block behind it.
   `clone` adds a holder, `drop` takes one away, and the last one releases the block together with
   everything it holds. A block is only written by its sole holder, so no value can come to
   contain itself and counts always reach zero.

   Functions here borrow their arguments and return an owned value unless their comment says that
   they take an argument over. */
/* Without a system there is one thread, and small processors have no atomic 64-bit numbers. */
#if defined(SUP_PARALLEL) && !defined(SUPER_METAL)
#define SUP_RC_GET(p) __atomic_load_n((p), __ATOMIC_ACQUIRE)
#define SUP_RC_INC(p) ((void)__atomic_add_fetch((p), 1, __ATOMIC_RELAXED))
#define SUP_RC_DEC(p) __atomic_sub_fetch((p), 1, __ATOMIC_ACQ_REL)
#else
#define SUP_RC_GET(p) (*(p))
#define SUP_RC_INC(p) ((void)++*(p))
#define SUP_RC_DEC(p) (--*(p))
#endif
/* Memory whose last holder is gone. An arena takes its memory back as a whole. */
static inline void sup_give_back(void *p, size_t n) {
  (void)n;
  if (__builtin_expect(sup_req_contains(p) || sup_conn_contains(p), 0)) { SUP_CLOSE_MEM(p, n); return; }
  free(p);
}
/* A block of `n` bytes with one holder. */
static inline void *sup_block(SupHead *h, size_t n) {
  h->rc = 1;
  h->cap = (int64_t)n;
#ifdef SUP_PARALLEL
  sup_forget_one(h + 1);
#endif
  return h + 1;
}
static inline void *sup_new(size_t n) {
  return sup_block((SupHead *)sup_req_alloc(sizeof(SupHead) + n, 16), n);
}
static inline void *sup_new_zeroed(size_t n) {
  if (n <= 2048 && !sup_req_active() && !sup_conn_active()) {
    /* The size is often a constant, which makes this cheaper than `calloc`. */
    SupHead *h = (SupHead *)malloc(sizeof(SupHead) + n);
    if (!h) sup_oom();
    return memset(sup_block(h, n), 0, n);
  }
  return sup_block((SupHead *)sup_req_calloc(1, sizeof(SupHead) + n), n);
}
/* A zeroed block that lives as long as the object at `owner`. */
static inline void *sup_new_for(const void *owner, size_t n) {
  return sup_block((SupHead *)sup_mem_for(owner, sizeof(SupHead) + n), n);
}
/* A zeroed block on the heap whose elements start at a cache line, for vector code. `SUP_LINED` in
   its size says so, and the address of the allocation stands in front of the head. */
#define SUP_LINED ((int64_t)1 << 62)
enum { SUP_LINE = 64 };
[[gnu::noinline]] static void *sup_new_lined(size_t n) {
  size_t more = sizeof(void *) + sizeof(SupHead) + SUP_LINE;
  void *at = n > (size_t)PTRDIFF_MAX - more ? nullptr : calloc(1, n + more);
  if (!at) sup_oom();
  uintptr_t p = ((uintptr_t)at + more - 1) & ~(uintptr_t)(SUP_LINE - 1);
  SupHead *h = SUP_HEAD(p);
  ((void **)(void *)h)[-1] = at;
  h->rc = 1;
  h->cap = (int64_t)n | SUP_LINED;
  return h + 1;
}
/* Bytes behind the head of `p`. */
static inline int64_t sup_cap(const void *p) { return SUP_HEAD(p)->cap & ~SUP_LINED; }
[[gnu::noinline]] static void sup_free_block(const void *p) {
  SupHead *h = SUP_HEAD(p);
  sup_forget_one(p);
  if (h->cap & SUP_LINED) free(((void **)(void *)h)[-1]);
  else sup_give_back(h, sizeof *h + (size_t)h->cap);
}
/* One more holder of a text or buffer. */
static inline const void *sup_hold(const void *p) {
  if (p && SUP_RC_GET(&SUP_HEAD(p)->rc) > 0) SUP_RC_INC(&SUP_HEAD(p)->rc);
  return p;
}
static inline const char *sup_hold_text(const char *s) { return (const char *)sup_hold(s); }
static inline void sup_drop(const void *p) {
  if (p && SUP_RC_GET(&SUP_HEAD(p)->rc) > 0 && SUP_RC_DEC(&SUP_HEAD(p)->rc) == 0) sup_free_block(p);
}
static inline bool sup_sole(const void *p) { return SUP_RC_GET(&SUP_HEAD(p)->rc) == 1; }
/* Buffers that a computation needs until it ends: it notes `sup_scratch.n` first and gives the later
   ones back with `sup_scratch_to`. */
enum { SUP_SCRATCH = 16 };
static _Thread_local struct { const void *p[SUP_SCRATCH]; unsigned n; } sup_scratch;
static inline void sup_scratch_to(unsigned n) {
  while (sup_scratch.n > n) sup_drop(sup_scratch.p[--sup_scratch.n]);
}
static const void *sup_scratch_add(const void *p) {
  if (sup_scratch.n == SUP_SCRATCH) sup_panic("internal error: too many temporary buffers");
  sup_scratch.p[sup_scratch.n++] = p;
  return p;
}
static inline bool super_counted(SuperVal v) {
  enum {
    OWNING = 1 << SUPER_TAG_STR | 1 << SUPER_TAG_ERR | 1 << SUPER_TAG_ARR | 1 << SUPER_TAG_BYTES
             | 1 << SUPER_TAG_OBJ | 1 << SUPER_TAG_FN | 1 << SUPER_TAG_RANGE
  };
  return (OWNING >> v.tag & 1) && v.as.s;
}
/* The count of a value that has one. */
static inline int64_t *super_rc(SuperVal v) {
  if (v.tag == SUPER_TAG_STR || v.tag == SUPER_TAG_ERR) return &SUP_HEAD(v.as.s)->rc;
  if (v.tag == SUPER_TAG_OBJ) return &v.as.obj->rc;
  if (v.tag == SUPER_TAG_FN) return (int64_t *)&v.as.fn->rc;
  if (v.tag == SUPER_TAG_RANGE) return (int64_t *)&v.as.range->rc;
  return &v.as.arr->rc;
}
static inline SuperVal super_clone(SuperVal v) {
  if (super_counted(v)) {
    int64_t *rc = super_rc(v);
    if (SUP_RC_GET(rc) > 0) SUP_RC_INC(rc);
  }
  return v;
}
static void super_free(SuperVal v);
static inline void super_drop(SuperVal v) {
  if (super_counted(v)) {
    int64_t *rc = super_rc(v);
    if (SUP_RC_GET(rc) > 0 && SUP_RC_DEC(rc) == 0) super_free(v);
  }
}
/* `*at = v`, taking `v` over. */
static inline void super_put(SuperVal *at, SuperVal v) {
  SuperVal old;
  old.tag = at->tag;
  old.as.i = at->as.i;
  at->tag = v.tag;
  at->as.i = v.as.i;
  super_drop(old);
}
/* Move out of `*at`. */
static inline SuperVal super_take(SuperVal *at) {
  SuperVal v;
  v.tag = at->tag;
  v.as.i = at->as.i;
  at->tag = SUPER_TAG_NULL;
  at->as.i = 0;
  return v;
}
static inline void super_drop_all(SuperVal *at, size_t n) {
  for (size_t i = 0; i < n; ++i) super_drop(at[i]);
}
/* `n` zeroed elements of one storage kind, with room for `cap`, as long-lived as `owner`. */
static inline SuperArr *super_arr_alloc_for(const void *owner, int kind, size_t n, size_t cap) {
  SuperArr *a = (SuperArr *)sup_mem_for(owner, sizeof(SuperArr));
  a->rc = 1;
  a->cap = cap < 4 ? 4 : cap;
  if (a->cap > SIZE_MAX / 2 / sizeof(SuperVal)) sup_oom();
  a->kind = kind;
  super_arr_set_data(a, sup_new_for(owner, a->cap * super_arr_width(kind)));
  a->len = n;
  return a;
}
static inline SuperArr *super_arr_alloc_kind(int kind, size_t n, size_t cap) {
  return super_arr_alloc_for(nullptr, kind, n, cap);
}
static inline SuperArr *super_arr_alloc(size_t cap) { return super_arr_alloc_kind(0, 0, cap); }
static inline SuperArr *super_arr_alloc_f64(size_t n) { return super_arr_alloc_kind(1, n, n); }
static inline SuperArr *super_arr_alloc_i64(size_t n) { return super_arr_alloc_kind(2, n, n); }
static inline SuperVal super_arr(SuperArr *a) {
  SuperVal r = { .tag = a && a->kind == 3 ? SUPER_TAG_BYTES : SUPER_TAG_ARR, .as = { .arr = a } };
  return r;
}
/* Binary data copied from `ptr` (NULL leaves it zeroed). */
static inline SuperVal super_bytes(const uint8_t *ptr, int64_t len) {
  size_t n = len > 0 ? (size_t)len : 0;
  SuperArr *a = super_arr_alloc_kind(3, n, n);
  if (ptr && n) memcpy(a->u8s, ptr, n);
  return super_arr(a);
}
/* Storage of a SUPER_TAG_BYTES value; NULL for every other value. */
static inline uint8_t *super_bytes_ptr(SuperVal v) {
  return v.tag == SUPER_TAG_BYTES && v.as.arr ? v.as.arr->u8s : nullptr;
}
static inline int64_t super_bytes_len(SuperVal v) {
  return v.tag == SUPER_TAG_BYTES && v.as.arr ? (int64_t)v.as.arr->len : 0;
}
static inline SuperVal super_to_float(SuperVal v) { return v.tag == SUPER_TAG_INT ? super_float((double)v.as.i) : v; }
static inline SuperVal super_range(int64_t start, int64_t end) {
  SuperRange *n = (SuperRange *)sup_req_calloc(1, sizeof *n);
  *n = (SuperRange){ .rc = 1, .start = start, .end = end };
  return (SuperVal){ .tag = SUPER_TAG_RANGE, .as = { .range = n } };
}
/* Takes the captured values over. Every call starts from copies of them. */
static inline SuperVal super_fn(uint32_t index, uint32_t n, const SuperVal *env) {
  SuperFn *f = (SuperFn *)sup_req_calloc(1, sizeof(SuperFn) + n * sizeof(SuperVal));
  f->rc = 1;
  f->index = index;
  f->n = n;
  for (uint32_t i = 0; i < n; ++i) f->env[i] = env[i];
  SuperVal r = { .tag = SUPER_TAG_FN, .as = { .fn = f } };
  return r;
}
static inline SuperObj *super_obj_alloc_region(uint32_t n, uint32_t is_map, const char *name, uint8_t region) {
  /* Escape analysis (docs/MEMORY_MODEL.md): inside a request, non-escaping objects stay in the
     bump arena. Escaping roots are deep-promoted before `sup_req_leave`.
     SUPER_PROMOTE_EVERYTHING=1 forces durable birth (oracle). SUP_REG_CONN births live until
     `sup_conn_leave` (connection close). */
  if (sup_promote_everything()) region = (uint8_t)SUP_REG_DURABLE;
  if (region == (uint8_t)SUP_REG_REQ && !sup_req_active()) {
    region = sup_conn_active() ? (uint8_t)SUP_REG_CONN : (uint8_t)SUP_REG_DURABLE;
  }
  if (region == (uint8_t)SUP_REG_CONN && !sup_conn_active()) region = (uint8_t)SUP_REG_DURABLE;
  size_t bytes = sizeof(SuperObj) + (size_t)n * (sizeof(const char *) + sizeof(SuperVal));
  SuperObj *o = nullptr;
  if (region == (uint8_t)SUP_REG_REQ) {
    o = (SuperObj *)sup_req_calloc(1, bytes);
    sup_req.stay_objs += 1;
  } else if (region == (uint8_t)SUP_REG_CONN) {
    o = (SuperObj *)sup_conn_alloc(bytes, 8);
    if (!o) region = (uint8_t)SUP_REG_DURABLE; /* connection arena is full */
  }
  if (!o) o = (SuperObj *)calloc(1, bytes);
  if (!o) sup_oom();
  o->rc = 1;
  o->cap = n;
  o->is_map = is_map;
  o->region = region;
  o->name = name;
  o->vals = (SuperVal *)(o + 1);
  o->keys = (const char **)(o->vals + n);
  return o;
}
static inline SuperObj *super_obj_alloc(uint32_t n, uint32_t is_map, const char *name) {
  return super_obj_alloc_region(n, is_map, name, (uint8_t)SUP_REG_REQ);
}
static inline SuperObj *super_obj_alloc_durable(uint32_t n, uint32_t is_map, const char *name) {
  return super_obj_alloc_region(n, is_map, name, (uint8_t)SUP_REG_DURABLE);
}
static inline SuperVal super_obj_val(SuperObj *o) {
  SuperVal r = { .tag = SUPER_TAG_OBJ, .as = { .obj = o } };
  return r;
}
static inline uint64_t sup_key_hash(const char *s) {
  uint64_t h = 1469598103934665603ull;
  for (const unsigned char *p = (const unsigned char *)s; *p; ++p) h = (h ^ *p) * 1099511628211ull;
  return h ^ (h >> 29);
}
enum { SUP_OBJ_LINEAR = 16 };
static void super_obj_index(SuperObj *o) {
  uint32_t slots = 64;
  while (slots < o->n * 4u) slots *= 2;
  if (o->table) sup_give_back(o->table, o->slots * sizeof(uint32_t));
  o->table = (uint32_t *)sup_mem_for(o, slots * sizeof(uint32_t));
  o->slots = slots;
  for (uint32_t i = 0; i < o->n; ++i) {
    size_t at = (size_t)sup_key_hash(o->keys[i]) & (slots - 1);
    while (o->table[at]) at = (at + 1) & (slots - 1);
    o->table[at] = i + 1;
  }
}
static inline int super_obj_find(SuperObj *o, const char *key) {
  if (o->n <= SUP_OBJ_LINEAR) {
    for (uint32_t i = 0; i < o->n; ++i) {
      const char *k = o->keys[i];
      if (k == key || strcmp(k, key) == 0) return (int)i;
    }
    return -1;
  }
  if (!o->table) super_obj_index(o);
  size_t at = (size_t)sup_key_hash(key) & (o->slots - 1);
  for (; o->table[at]; at = (at + 1) & (o->slots - 1)) {
    uint32_t i = o->table[at] - 1;
    if (strcmp(o->keys[i], key) == 0) return (int)i;
  }
  return -1;
}
/* Insert or overwrite in place. Takes the key and the value over. */
static inline void super_obj_put(SuperObj *o, const char *key, SuperVal v) {
  int i = super_obj_find(o, key);
  if (i >= 0) { sup_drop(key); super_put(&o->vals[i], v); return; }
  if (o->n == o->cap) {
    enum { WIDTH = sizeof(SuperVal) + sizeof(const char *) };
    uint32_t cap = o->cap < 4 ? 8 : o->cap * 2;
    SuperVal *vals = (SuperVal *)sup_mem_for(o, (size_t)cap * WIDTH);
    const char **keys = (const char **)(vals + cap);
    for (uint32_t k = 0; k < o->n; ++k) { vals[k] = o->vals[k]; keys[k] = o->keys[k]; }
    if (o->vals != (SuperVal *)(o + 1)) sup_give_back(o->vals, (size_t)o->cap * WIDTH);
    o->vals = vals;
    o->keys = keys;
    o->cap = cap;
  }
  o->keys[o->n] = key;
  o->vals[o->n] = v;
  o->n += 1;
  if (!o->table) return;
  if (o->n * 2u > o->slots) { super_obj_index(o); return; }
  size_t at = (size_t)sup_key_hash(key) & (o->slots - 1);
  while (o->table[at]) at = (at + 1) & (o->slots - 1);
  o->table[at] = o->n;
}
/* Remove entry `i` in place: the last entry takes its position. */
static void super_obj_cut(SuperObj *o, uint32_t i) {
  uint32_t last = o->n - 1;
  if (o->table) {
    size_t mask = o->slots - 1, hole = (size_t)sup_key_hash(o->keys[i]) & mask;
    while (o->table[hole] != i + 1) hole = (hole + 1) & mask;
    size_t moved = (size_t)sup_key_hash(o->keys[last]) & mask;
    while (o->table[moved] != last + 1) moved = (moved + 1) & mask;
    o->table[moved] = i + 1;
    /* Close the gap, so that a search for a later key does not end at it. */
    for (size_t at = (hole + 1) & mask; o->table[at]; at = (at + 1) & mask) {
      size_t home = (size_t)sup_key_hash(o->keys[at == moved ? last : o->table[at] - 1]) & mask;
      if (((at - home) & mask) < ((at - hole) & mask)) continue;
      o->table[hole] = o->table[at];
      if (at == moved) moved = hole;
      hole = at;
    }
    o->table[hole] = 0;
  }
  sup_drop(o->keys[i]);
  super_drop(o->vals[i]);
  o->keys[i] = o->keys[last];
  o->vals[i] = o->vals[last];
  o->n = last;
}
#ifdef SUP_DROPS
/* --- `drop` methods -------------------------------------------------------------------------
   The last holder of a guarded object only queues it. `SUP_DRAIN`, which follows every op that may
   let go of a value, then runs the methods, so they never run in the middle of an op. */
static _Thread_local struct { SuperObj **at; size_t n, cap; } sup_pending, sup_dropping;
/* The program is over: what is still held goes away without `drop`. */
static bool sup_drops_over = false;
#define SUP_DRAIN() do { if (__builtin_expect(sup_pending.n != 0, 0)) super_drain(); } while (0)
static void sup_queue(typeof(sup_pending) *q, SuperObj *o) {
  if (q->n == q->cap) {
    q->cap = q->cap ? q->cap * 2 : 16;
    q->at = (SuperObj **)realloc(q->at, q->cap * sizeof *q->at);
    if (!q->at) sup_oom();
  }
  q->at[q->n++] = o;
}
/* The last holder of `o` is gone. Whether its `drop` has to run before it goes away. */
static bool sup_drop_later(SuperObj *o) {
  SupGuard *g = o->guard;
  if (!g) return false;
  o->guard = nullptr;
  if (SUP_RC_DEC(&g->rc) > 0) return false;
  if (g->done || sup_drops_over) { free(g); return false; }
  g->rc = 1;
  o->guard = g;
  o->rc = 1;
  sup_queue(&sup_pending, o);
  return true;
}
static void super_tie(SuperVal v, const SupKind *kind) {
  v.as.obj->kind = kind;
  if (!kind->drop) return;
  SupGuard *g = (SupGuard *)calloc(1, sizeof *g);
  if (!g) sup_oom();
  g->rc = 1;
  v.as.obj->guard = g;
}
/* `to` is a copy of `from`, and still the same value for `drop`. */
static void super_tie_copy(SuperObj *to, const SuperObj *from) {
  to->kind = from->kind;
  to->guard = from->guard;
  if (to->guard) SUP_RC_INC(&to->guard->rc);
}
/* `drop` starts to run for `v`. False when it did before. */
static bool super_begin_drop(SuperVal v) {
  SupGuard *g = v.tag == SUPER_TAG_OBJ && v.as.obj ? v.as.obj->guard : nullptr;
  if (!g) return true;
  bool first = !g->done;
  g->done = true;
  return first;
}
/* Run the methods in the order in which the values were let go. What a value held goes right after
   it. A method may let go of more: the ops in it drain those themselves. */
[[gnu::noinline]] static void super_drain(void) {
  size_t outer = sup_dropping.n;
  for (;;) {
    while (sup_pending.n) sup_queue(&sup_dropping, sup_pending.at[--sup_pending.n]);
    if (sup_dropping.n == outer) return;
    SuperObj *o = sup_dropping.at[--sup_dropping.n];
    SuperVal self = { .tag = SUPER_TAG_OBJ, .as = { .obj = o } };
    SuperVal result = o->kind->drop(&self, 1);
    super_drop(self);
    super_drop(result);
  }
}
static int sup_name_order(const void *a, const void *b) {
  return strcmp(*(const char *const *)a, *(const char *const *)b);
}
/* Release what `o` holds: fields as they are declared, entries of a map by key. */
static void super_release_fields(SuperObj *o) {
  uint32_t parts = 0;
  for (uint32_t i = 0; i < o->n; ++i) {
    SuperTag tag = o->vals[i].tag;
    parts += tag == SUPER_TAG_OBJ || tag == SUPER_TAG_ARR || tag == SUPER_TAG_FN;
  }
  if (parts < 2) return;
  uint32_t n = o->kind ? o->kind->n : o->n;
  const char **sorted = nullptr;
  const char *const *names = o->kind ? o->kind->fields : nullptr;
  if (!names) {
    sorted = (const char **)malloc(n * sizeof *sorted);
    if (!sorted) sup_oom();
    memcpy(sorted, o->keys, n * sizeof *sorted);
    qsort(sorted, n, sizeof *sorted, sup_name_order);
    names = sorted;
  }
  for (uint32_t k = 0; k < n; ++k) {
    int i = super_obj_find(o, names[k]);
    if (i >= 0) super_drop(super_take(&o->vals[i]));
  }
  free(sorted);
}
#endif
/* The last holder is gone: release the parts, then the block itself. */
/* What lies within a value goes away by calls within calls. A list that links a hundred thousand
   nodes would need more stack than there is, so what lies deeper has to wait. */
enum { SUP_MOST_NESTED = 200 };
static _Thread_local struct { unsigned depth; SuperVal *waiting; size_t n, cap; } sup_nested;
static void super_free_parts(SuperVal v);
[[gnu::noinline]] static void super_free(SuperVal v) {
  if (v.tag == SUPER_TAG_STR || v.tag == SUPER_TAG_ERR) { sup_free_block(v.as.s); return; }
  if (v.tag == SUPER_TAG_RANGE) { sup_give_back((void *)v.as.range, sizeof(SuperRange)); return; }
  if (sup_nested.depth >= SUP_MOST_NESTED) {
    if (sup_nested.n == sup_nested.cap) {
      sup_nested.cap = sup_nested.cap ? sup_nested.cap * 2 : 64;
      sup_nested.waiting = (SuperVal *)realloc(sup_nested.waiting, sup_nested.cap * sizeof(SuperVal));
      if (!sup_nested.waiting) sup_oom();
    }
    sup_nested.waiting[sup_nested.n++] = v;
    return;
  }
  ++sup_nested.depth;
  super_free_parts(v);
  if (sup_nested.depth == 1 && sup_nested.waiting) {
    while (sup_nested.n) super_free_parts(sup_nested.waiting[--sup_nested.n]);
    free(sup_nested.waiting);
    sup_nested.waiting = nullptr;
    sup_nested.cap = 0;
  }
  --sup_nested.depth;
}
static void super_free_parts(SuperVal v) {
  if (v.tag == SUPER_TAG_FN) {
    SuperFn *f = (SuperFn *)v.as.fn;
    super_drop_all(f->env, f->n);
    sup_give_back(f, sizeof *f + f->n * sizeof(SuperVal));
    return;
  }
  if (v.tag == SUPER_TAG_OBJ) {
    SuperObj *o = v.as.obj;
#ifdef SUP_DROPS
    if (sup_drop_later(o)) return;
    super_release_fields(o);
#endif
    for (uint32_t i = 0; i < o->n; ++i) { sup_drop(o->keys[i]); super_drop(o->vals[i]); }
    if (o->table) sup_give_back(o->table, o->slots * sizeof(uint32_t));
    if (o->vals != (SuperVal *)(o + 1)) sup_give_back(o->vals, o->cap * (sizeof(SuperVal) + sizeof(const char *)));
    sup_give_back(o, sizeof *o);
    return;
  }
  SuperArr *a = v.as.arr;
  if (a->kind == 0 && sup_sole(a->items)) super_drop_all(a->items, a->len);
  sup_drop(super_arr_data(a));
  sup_give_back(a, sizeof *a);
}
/* `pairs`: key, value, key, value, … Later pairs win over earlier ones with the same key. Takes
   them over. */
static const char *super_text(SuperVal v);
static inline SuperVal super_keep(SuperVal v, const void *owner);
static inline SuperVal super_obj_lit(SuperObj *o, const SuperVal *pairs, uint32_t n) {
  for (uint32_t i = 0; i < n; ++i) {
    SuperVal k = pairs[2 * i];
    if (k.tag != SUPER_TAG_STR) { k = super_str(super_text(k)); super_drop(pairs[2 * i]); }
    k = super_keep(k, o);
    super_obj_put(o, k.as.s, super_keep(pairs[2 * i + 1], o));
  }
  return super_obj_val(o);
}
static inline SuperVal super_sum_lit(SuperObj *o, uint32_t tag, const char *variant, const SuperVal *pairs, uint32_t n) {
  o->tag = tag;
  o->variant = variant;
  return super_obj_lit(o, pairs, n);
}
/* The value stays part of `base`: clone it to keep it. */
static inline SuperVal super_obj_get(SuperVal base, const char *key) {
  if (base.tag != SUPER_TAG_OBJ || !base.as.obj) return SUPER_NULL;
  int i = super_obj_find(base.as.obj, key);
  return i >= 0 ? base.as.obj->vals[i] : SUPER_NULL;
}

/* --- value semantics: a write by one of several holders goes to a copy --- */
/* The element stays part of the array: clone it to keep it. */
static inline SuperVal super_arr_at(const SuperArr *a, size_t i) {
  if (!a || i >= a->len) return SUPER_NULL;
  if (a->kind == 1) return super_float(a->f64s[i]);
  if (a->kind == 2) return super_int(a->i64s[i]);
  if (a->kind == 3) return super_int(a->u8s[i]);
  return a->items[i];
}
/* Elements `lo..lo + n` in fresh storage of the same kind. */
static SuperArr *super_arr_copy(const SuperArr *a, size_t lo, size_t n, size_t cap) {
  SuperArr *r = super_arr_alloc_for(sup_req_contains(a) ? nullptr : a, a->kind, n, cap < n ? n : cap);
  r->soft = a->soft;
  size_t w = super_arr_width(a->kind);
  if (n) memcpy(super_arr_data(r), (const uint8_t *)super_arr_data(a) + lo * w, n * w);
  if (r->kind == 0) for (size_t i = 0; i < n; ++i) (void)super_clone(r->items[i]);
  return r;
}
[[gnu::noinline]] static SuperArr *super_arr_split(SuperArr *a) {
  SuperArr *r = super_arr_copy(a, 0, a->len, a->len + a->len / 2);
  super_drop(super_arr(a));
  return r;
}
/* Takes `a` over and returns an array with no other holder. */
static inline SuperArr *super_arr_own(SuperArr *a) {
  if (__builtin_expect(SUP_RC_GET(&a->rc) == 1 && sup_sole(super_arr_data(a)), 1)) return a;
  return super_arr_split(a);
}
[[gnu::noinline]] static SuperObj *super_obj_split(SuperObj *src) {
  SuperObj *o = super_obj_alloc_region(src->n + 1, src->is_map, src->name, src->region);
  o->tag = src->tag;
  o->variant = src->variant;
  for (uint32_t i = 0; i < src->n; ++i) {
    o->keys[i] = sup_hold_text(src->keys[i]);
    o->vals[i] = super_clone(src->vals[i]);
  }
  o->n = src->n;
#ifdef SUP_DROPS
  super_tie_copy(o, src);
#endif
  super_drop(super_obj_val(src));
  return o;
}
static inline SuperObj *super_obj_own(SuperObj *o) {
  return __builtin_expect(SUP_RC_GET(&o->rc) == 1, 1) ? o : super_obj_split(o);
}
static const char *super_kind(SuperVal v);
/* `base.key = v`; takes `base` and `v` over and returns the updated object. */
static inline SuperVal super_obj_with(SuperVal base, const char *key, SuperVal v) {
  if (base.tag != SUPER_TAG_OBJ || !base.as.obj) sup_panicf("", "cannot set `%s` of %s", key, super_kind(base));
  SuperObj *o = super_obj_own(base.as.obj);
  int i = super_obj_find(o, key);
  if (i >= 0) { super_put(&o->vals[i], super_keep(v, o)); return super_obj_val(o); }
  SuperVal k = super_keep(super_str(sup_hold_text(key)), o);
  super_obj_put(o, k.as.s, super_keep(v, o));
  return super_obj_val(o);
}
/* Where `*at` keeps the part at `key` or `idx`, to move it out before it is replaced: `*at` becomes
   the sole holder of its container first. A part that cannot be replaced is copied to `sup_no_place`. */
static _Thread_local SuperVal sup_no_place;
static inline SuperVal *super_field_place(SuperVal *at, const char *key) {
  if (at->tag == SUPER_TAG_OBJ && at->as.obj && at->as.obj->is_map != SUPER_IS_SUM) {
    at->as.obj = super_obj_own(at->as.obj);
    int i = super_obj_find(at->as.obj, key);
    if (i >= 0) return &at->as.obj->vals[i];
  }
  super_put(&sup_no_place, super_clone(super_obj_get(*at, key)));
  return &sup_no_place;
}
/* --- promotion: deep copies of values that outlive the arena they were built in --- */
typedef struct { const void *from; void *to; } SupPromotePair;
enum { SUP_FEW_PAIRS = 16 };
typedef struct {
  SupPromotePair few[SUP_FEW_PAIRS]; /* the first ones, in order; later ones go to `pairs` */
  SupPromotePair *pairs;             /* open addressing by source address */
  size_t n, slots;
  bool durable; /* leave the connection arena too */
} SupPromoteMemo;
static inline size_t sup_promote_slot(const SupPromoteMemo *m, const void *from) {
  size_t at = (size_t)(((uintptr_t)from >> 3) * 0x9E3779B97F4A7C15ull >> 20) & (m->slots - 1);
  while (m->pairs[at].from && m->pairs[at].from != from) at = (at + 1) & (m->slots - 1);
  return at;
}
static inline void *sup_promote_lookup(SupPromoteMemo *m, const void *from) {
  for (size_t i = 0; i < m->n && i < SUP_FEW_PAIRS; ++i) if (m->few[i].from == from) return m->few[i].to;
  return m->slots ? m->pairs[sup_promote_slot(m, from)].to : nullptr;
}
static inline void sup_promote_remember(SupPromoteMemo *m, const void *from, void *to) {
  if (m->n < SUP_FEW_PAIRS) {
    m->few[m->n++] = (SupPromotePair){ from, to };
    return;
  }
  if (m->n * 2 >= m->slots) {
    SupPromotePair *old = m->pairs;
    size_t n = m->slots;
    m->slots = n ? n * 2 : 64;
    m->pairs = (SupPromotePair *)calloc(m->slots, sizeof *m->pairs);
    if (!m->pairs) sup_oom();
    for (size_t i = 0; i < n; ++i) if (old[i].from) m->pairs[sup_promote_slot(m, old[i].from)] = old[i];
    free(old);
  }
  SupPromotePair *pair = &m->pairs[sup_promote_slot(m, from)];
  pair->from = from;
  pair->to = to;
  m->n += 1;
}
static inline bool sup_promote_needed(const SupPromoteMemo *m, const void *p) {
  return sup_req_contains(p) || (m->durable && sup_conn_contains(p));
}
static inline void *sup_promote_alloc(const SupPromoteMemo *m, size_t n) {
  void *p = !m->durable && sup_conn_active() ? sup_conn_alloc(n, 8) : nullptr;
  if (!p) p = calloc(1, n ? n : 1);
  if (!p) sup_oom();
  return p;
}
static inline const char *sup_promote_str(const SupPromoteMemo *m, const char *s) {
  if (!s || !sup_promote_needed(m, s)) return sup_hold_text(s);
  size_t n = strlen(s) + 1;
  void *o = sup_block((SupHead *)sup_promote_alloc(m, sizeof(SupHead) + n), n);
  return (const char *)memcpy(o, s, n);
}
static SuperVal super_promote_val(SuperVal v, SupPromoteMemo *memo);
static SuperArr *super_promote_arr(SuperArr *a, SupPromoteMemo *memo) {
  size_t w = super_arr_width(a->kind), cap = a->len < 4 ? 4 : a->len;
  SuperArr *n = (SuperArr *)sup_promote_alloc(memo, sizeof(SuperArr));
  *n = *a;
  n->rc = 1;
  n->cap = cap;
  sup_promote_remember(memo, a, n);
  void *data = sup_block((SupHead *)sup_promote_alloc(memo, sizeof(SupHead) + cap * w), cap * w);
  if (a->kind == 0) {
    for (size_t i = 0; i < a->len; ++i) ((SuperVal *)data)[i] = super_promote_val(a->items[i], memo);
  } else if (a->len) {
    memcpy(data, super_arr_data(a), a->len * w);
  }
  super_arr_set_data(n, data);
  return n;
}
static SuperObj *super_promote_obj(const SuperObj *o, SupPromoteMemo *memo) {
  uint8_t region = !memo->durable && sup_conn_active() ? (uint8_t)SUP_REG_CONN : (uint8_t)SUP_REG_DURABLE;
  SuperObj *n = super_obj_alloc_region(o->n ? o->n : 1u, o->is_map, o->name, region);
  n->tag = o->tag;
  n->variant = o->variant;
  sup_promote_remember(memo, o, n);
  for (uint32_t i = 0; i < o->n; ++i) {
    n->keys[i] = sup_promote_str(memo, o->keys[i]);
    n->vals[i] = super_promote_val(o->vals[i], memo);
  }
  n->n = o->n;
#ifdef SUP_DROPS
  super_tie_copy(n, o);
#endif
  if (sup_req_active()) sup_req.promoted_objs += 1;
  return n;
}
/* A value outside the arenas is only held once more. */
static SuperVal super_promote_val(SuperVal v, SupPromoteMemo *memo) {
  if (!super_counted(v)) return v;
  if (v.tag == SUPER_TAG_STR || v.tag == SUPER_TAG_ERR) { v.as.s = sup_promote_str(memo, v.as.s); return v; }
  if (!sup_promote_needed(memo, v.as.s)) return super_clone(v);
  void *seen = sup_promote_lookup(memo, v.as.s);
  if (seen) { v.as.obj = (SuperObj *)seen; return super_clone(v); }
  if (v.tag == SUPER_TAG_RANGE) {
    SuperRange *n = (SuperRange *)sup_promote_alloc(memo, sizeof *n);
    *n = *v.as.range;
    n->rc = 1;
    v.as.range = n;
  } else if (v.tag == SUPER_TAG_OBJ) v.as.obj = super_promote_obj(v.as.obj, memo);
  else if (v.tag == SUPER_TAG_FN) {
    const SuperFn *f = v.as.fn;
    SuperFn *n = (SuperFn *)sup_promote_alloc(memo, sizeof(SuperFn) + f->n * sizeof(SuperVal));
    n->rc = 1;
    n->index = f->index;
    n->n = f->n;
    for (uint32_t i = 0; i < f->n; ++i) n->env[i] = super_promote_val(f->env[i], memo);
    v.as.fn = n;
  } else v.as.arr = super_promote_arr(v.as.arr, memo);
  return v;
}
/* Typed code changes the lists it knows without asking who else holds them. `v` comes from a general
   body and can share storage with one: what lies in it gets storage of its own. */
[[maybe_unused, gnu::noinline]] static SuperVal super_apart(SuperVal v) {
  SupPromoteMemo seen;
  seen.pairs = nullptr;
  seen.n = seen.slots = 0;
  seen.durable = false;
  SuperVal *todo = nullptr, at = v;
  size_t n = 0, cap = 0;
  for (;;) {
    const SuperVal *parts = nullptr;
    size_t count = 0;
    bool holds = super_counted(at) && at.tag != SUPER_TAG_STR && at.tag != SUPER_TAG_ERR && at.tag != SUPER_TAG_RANGE;
    if (holds && !sup_promote_lookup(&seen, at.as.obj)) {
      sup_promote_remember(&seen, at.as.obj, at.as.obj);
      if (at.tag == SUPER_TAG_OBJ) {
        parts = at.as.obj->vals;
        count = at.as.obj->n;
      } else if (at.tag == SUPER_TAG_FN) {
        parts = at.as.fn->env;
        count = at.as.fn->n;
      } else {
        SuperArr *a = at.as.arr;
        const void *shared = super_arr_data(a);
        if (!sup_sole(shared)) {
          SuperArr *own = super_arr_copy(a, 0, a->len, a->len);
          a->cap = own->cap;
          super_arr_set_data(a, super_arr_data(own));
          sup_give_back(own, sizeof *own);
          sup_drop(shared);
        }
        if (a->kind == 0) { parts = a->items; count = a->len; }
      }
    }
    if (n + count > cap) {
      cap = (n + count) * 2 + 16;
      todo = (SuperVal *)realloc(todo, cap * sizeof *todo);
      if (!todo) sup_oom();
    }
    for (size_t i = 0; i < count; ++i) if (super_counted(parts[i])) todo[n++] = parts[i];
    if (n == 0) break;
    at = todo[--n];
  }
  free(todo);
  free(seen.pairs);
  return v;
}
static SuperVal super_promote_to(SuperVal v, bool durable) {
  SupPromoteMemo memo;
  memo.pairs = nullptr;
  memo.n = memo.slots = 0;
  memo.durable = durable;
  v = super_promote_val(v, &memo);
  free(memo.pairs);
  return v;
}
/* Deep-promote a value that must cross the request boundary. What belongs to the connection stays
   in its arena; anything else (the application, say) outlives the connection. */
static inline SuperVal super_req_promote(SuperVal v) {
  if (!sup_req_active() && !sup_conn_active()) return super_clone(v);
  return super_promote_to(v, !(v.tag == SUPER_TAG_OBJ && v.as.obj && v.as.obj->region == (uint8_t)SUP_REG_CONN));
}
/* `v` as a part of the object at `owner` (NULL: a global), taking it over. A holder that outlives
   the current arena gets a copy that does too. */
static inline SuperVal super_keep(SuperVal v, const void *owner) {
  if (__builtin_expect(!sup_req_active() && !sup_conn_active(), 1)) return v;
  if (!super_counted(v)) return v;
  if (owner && sup_req_contains(owner)) return v;
  SuperVal kept = super_promote_to(v, !(owner && sup_conn_contains(owner)));
  super_drop(v);
  return kept;
}
[[noreturn]] static void super_unsupported(const char *op) {
  sup_panicf("panic: ", "bytecode op `%s` is not supported by the native backend", op);
}
/* Room for `bytes` in the block at `p` (NULL starts one), whose first `used` bytes are kept. Takes
   the block over; it must have no other holder. `owner` decides where a new one lives. */
static inline void *sup_resize(const void *owner, void *p, size_t used, size_t bytes) {
  if (p && !(SUP_HEAD(p)->cap & SUP_LINED) && !sup_req_contains(p) && !sup_conn_contains(p)) {
    sup_forget_one(p);
    SupHead *h = (SupHead *)realloc(SUP_HEAD(p), sizeof(SupHead) + bytes);
    if (!h) sup_oom();
    h->cap = (int64_t)bytes;
    sup_forget_one(h + 1);
    return h + 1;
  }
  void *to = owner ? sup_new_for(owner, bytes) : sup_new(bytes);
  if (p) { memcpy(to, p, used); sup_drop(p); }
  return to;
}

/* --- text ---------------------------------------------------------------------------------
   Strings are valid UTF-8 in NUL-terminated storage. U+0000 is stored as the bytes C0 80, which
   valid UTF-8 never contains, and becomes one zero byte again wherever text leaves the program. */
static inline char *super_strdup(const char *s) {
  size_t n = strlen(s ? s : "");
  char *o = (char *)sup_new(n + 1);
  memcpy(o, s ? s : "", n + 1);
  return o;
}
/* A copy of `s` that outlives the request: it lives as long as the connection, if there is one. */
static inline const char *sup_req_keep_str(const char *s) {
  if (!sup_req_contains(s)) return sup_hold_text(s);
  size_t n = strlen(s) + 1;
  SupHead *h = sup_conn_active() ? (SupHead *)sup_conn_alloc(sizeof(SupHead) + n, 8) : nullptr;
  if (!h) h = (SupHead *)malloc(sizeof(SupHead) + n);
  if (!h) sup_oom();
  return (const char *)memcpy(sup_block(h, n), s, n);
}
/* Length of the well-formed character at `p`, or 0 with `*skip` = bytes that one U+FFFD replaces. */
static inline size_t sup_utf8_char(const uint8_t *p, size_t n, size_t *skip) {
  uint8_t a = p[0], lo = 0x80, hi = 0xBF;
  *skip = 1;
  if (a < 0x80) return 1;
  size_t need = a >= 0xC2 && a <= 0xDF ? 2 : (a & 0xF0) == 0xE0 ? 3 : a >= 0xF0 && a <= 0xF4 ? 4 : 0;
  if (!need) return 0;
  if (a == 0xE0) lo = 0xA0;
  else if (a == 0xED) hi = 0x9F;
  else if (a == 0xF0) lo = 0x90;
  else if (a == 0xF4) hi = 0x8F;
  for (size_t k = 1; k < need; ++k) {
    if (k >= n || p[k] < lo || p[k] > hi) { *skip = k; return 0; }
    lo = 0x80;
    hi = 0xBF;
  }
  return need;
}
/* Text of `n` raw bytes; malformed input becomes U+FFFD. */
static const char *sup_text(const void *bytes, size_t n) {
  const uint8_t *p = (const uint8_t *)bytes;
  size_t out = 0, skip = 0;
  bool plain = true;
  for (size_t i = 0; i < n;) {
    size_t k = sup_utf8_char(p + i, n - i, &skip);
    if (k == 0) { out += 3; i += skip; plain = false; }
    else if (p[i] == 0) { out += 2; i += 1; plain = false; sup_nul_seen = true; }
    else { out += k; i += k; }
  }
  char *o = (char *)sup_new(out + 1);
  o[out] = 0;
  if (plain) {
    if (n) memcpy(o, p, n);
    return o;
  }
  size_t at = 0;
  for (size_t i = 0; i < n;) {
    size_t k = sup_utf8_char(p + i, n - i, &skip);
    if (k == 0) { memcpy(o + at, "\xEF\xBF\xBD", 3); at += 3; i += skip; }
    else if (p[i] == 0) { memcpy(o + at, "\xC0\x80", 2); at += 2; i += 1; }
    else { memcpy(o + at, p + i, k); at += k; i += k; }
  }
  return o;
}
/* Bytes that `s` stands for; a copy of them lives in the scratch list. */
static const uint8_t *sup_raw(const char *s, size_t *n) {
  if (!s) s = "";
  *n = strlen(s);
  if (!sup_nul_seen) return (const uint8_t *)s;
  const char *hit = strstr(s, "\xC0\x80");
  if (!hit) return (const uint8_t *)s;
  uint8_t *o = (uint8_t *)sup_new(*n);
  sup_scratch_add(o);
  size_t at = (size_t)(hit - s), len = *n;
  memcpy(o, s, at);
  for (size_t i = at; i < len; ++i) {
    if ((uint8_t)s[i] == 0xC0) { o[at++] = 0; ++i; }
    else o[at++] = (uint8_t)s[i];
  }
  *n = at;
  return o;
}
static inline void sup_put(FILE *f, const char *s) {
  size_t n;
  unsigned mark = sup_scratch.n;
  const uint8_t *p = sup_raw(s, &n);
  if (n) fwrite(p, 1, n, f);
  sup_scratch_to(mark);
}
static inline bool sup_same_text(const char *a, const char *b) {
  return a == b || strcmp(a ? a : "", b ? b : "") == 0;
}
/* Order by code point. */
static inline int sup_text_cmp(const char *a, const char *b) {
  if (!a) a = "";
  if (!b) b = "";
  if (!sup_nul_seen) { int c = strcmp(a, b); return (c > 0) - (c < 0); }
  while (*a && *a == *b) { ++a; ++b; }
  int x = !*a ? -1 : (uint8_t)*a == 0xC0 ? 0 : (uint8_t)*a;
  int y = !*b ? -1 : (uint8_t)*b == 0xC0 ? 0 : (uint8_t)*b;
  return (x > y) - (x < y);
}
/* UTF-8 of one character into `o` (5 bytes); "" when `cp` is not a character. */
static inline void sup_put_char(char *o, int64_t cp) {
  size_t n = 0;
  if (cp == 0) { o[n++] = (char)0xC0; o[n++] = (char)0x80; sup_nul_seen = true; }
  else if (cp < 0 || cp > 0x10FFFF || (cp >= 0xD800 && cp <= 0xDFFF)) n = 0;
  else if (cp < 0x80) o[n++] = (char)cp;
  else if (cp < 0x800) { o[n++] = (char)(0xC0 | cp >> 6); o[n++] = (char)(0x80 | (cp & 63)); }
  else if (cp < 0x10000) {
    o[n++] = (char)(0xE0 | cp >> 12); o[n++] = (char)(0x80 | (cp >> 6 & 63)); o[n++] = (char)(0x80 | (cp & 63));
  } else {
    o[n++] = (char)(0xF0 | cp >> 18); o[n++] = (char)(0x80 | (cp >> 12 & 63));
    o[n++] = (char)(0x80 | (cp >> 6 & 63)); o[n++] = (char)(0x80 | (cp & 63));
  }
  o[n] = 0;
}
static inline int64_t sup_code_point(const char *s) {
  const uint8_t *p = (const uint8_t *)s;
  if (!p || !p[0]) return -1;
  if (p[0] < 0x80) return p[0];
  if (p[0] < 0xE0) return (p[0] & 0x1F) << 6 | (p[1] & 63);
  if (p[0] < 0xF0) return (p[0] & 0x0F) << 12 | (p[1] & 63) << 6 | (p[2] & 63);
  return (p[0] & 0x07) << 18 | (p[1] & 63) << 12 | (p[2] & 63) << 6 | (p[3] & 63);
}

/* --- numbers as text --- */
enum { SUP_F64_TEXT = 352 };
/* The digits of `t` ("d.ddde±x") as a number, plus one in the last place, in the same form. */
static void sup_next_digits(char *t, size_t size, int places) {
  int64_t m = 0;
  const char *q = t;
  for (; *q && *q != 'e'; ++q) if (*q >= '0' && *q <= '9') m = m * 10 + (*q - '0');
  int x = atoi(q + 1);
  snprintf(t, size, "%llde%d", (long long)(m + 1), x - (places - 1));
}
/* Shortest digits that read back as the finite, non-zero `v`; `*exp10` is the exponent of the first.
   `up`: when `v` lies exactly between two candidates take the larger, as `print` does; JSON text
   takes the even one. */
static int sup_f64_digits(double v, char *digits, int *exp10, bool up) {
  char t[48];
  int exact = 0; /* `t` holds an integer of this many digits instead of "d.ddd" */
  v = fabs(v);
  /* 15 digits always survive the round trip, except for subnormal numbers. */
  int p = v < 2.2250738585072014e-308 ? 1 : 15;
  for (; p < 18; ++p) {
    snprintf(t, sizeof t, "%.*e", p - 1, v);
    if (p == 17 || strtod(t, nullptr) == v) break;
    int e;
    if (p == 16 && frexp(v, &e) == 0.5) {
      /* Below a power of two the gap is half as wide: the next 16-digit number may be the one. */
      sup_next_digits(t, sizeof t, 16);
      if (strtod(t, nullptr) == v) { exact = 16; break; }
    }
  }
  if (up && !exact && p >= 16) {
    char longer[80], next[48];
    snprintf(longer, sizeof longer, "%.*e", p + 40, v);
    /* longer: digit, point, then the rest; the first dropped digit sits at p + 1. */
    if (longer[p + 1] == '5' && strspn(longer + p + 2, "0") == 40 && strncmp(longer, t, (size_t)p + 1) == 0) {
      memcpy(next, t, sizeof next);
      sup_next_digits(next, sizeof next, p);
      if (strtod(next, nullptr) == v) { memcpy(t, next, sizeof t); exact = p; }
    }
  }
  int n = 0;
  const char *q = t;
  for (; *q && *q != 'e'; ++q) if (*q >= '0' && *q <= '9') digits[n++] = *q;
  *exp10 = atoi(q + 1) + (exact ? n - 1 : 0);
  while (n > 1 && digits[n - 1] == '0') --n;
  digits[n] = 0;
  return n;
}
static inline size_t sup_put_digits(char *o, const char *digits, int n, int exp10) {
  size_t at = 0;
  if (exp10 < 0) {
    o[at++] = '0';
    o[at++] = '.';
    for (int i = -1; i > exp10; --i) o[at++] = '0';
    for (int i = 0; i < n; ++i) o[at++] = digits[i];
  } else {
    for (int i = 0; i < n || i <= exp10; ++i) {
      if (i == exp10 + 1) o[at++] = '.';
      o[at++] = i < n ? digits[i] : '0';
    }
  }
  o[at] = 0;
  return at;
}
/* Shortest decimal form without an exponent, into SUP_F64_TEXT bytes; returns its length. */
static size_t sup_fmt_f64(char *o, double v) {
  if (v != v) { strcpy(o, "NaN"); return 3; }
  if (isinf(v)) { strcpy(o, v < 0 ? "-inf" : "inf"); return v < 0 ? 4 : 3; }
  if (fabs(v) < 1e15 && v == trunc(v)) return (size_t)sprintf(o, "%s%lld", v == 0 && signbit(v) ? "-" : "", (long long)v);
  char digits[40];
  int e, n = sup_f64_digits(v, digits, &e, true);
  size_t at = 0;
  if (v < 0) o[at++] = '-';
  return at + sup_put_digits(o + at, digits, n, e);
}
/* The same for `print` and interpolation, where a negative zero reads "0". */
static inline size_t sup_show_f64(char *o, double v) { return sup_fmt_f64(o, v == 0 ? 0.0 : v); }
/* JSON numbers always show a fraction or an exponent; JSON has no NaN and no infinity. */
static size_t sup_json_f64(char *o, double v) {
  if (!isfinite(v)) { strcpy(o, "null"); return 4; }
  if (v == 0) return (size_t)sprintf(o, signbit(v) ? "-0.0" : "0.0");
  char digits[40];
  int e, n = sup_f64_digits(v, digits, &e, false);
  size_t at = 0;
  if (v < 0) o[at++] = '-';
  if (e < -5 || e >= 16) {
    o[at++] = digits[0];
    if (n > 1) { o[at++] = '.'; memcpy(o + at, digits + 1, (size_t)n - 1); at += (size_t)n - 1; }
    return at + (size_t)sprintf(o + at, "e%d", e);
  }
  at += sup_put_digits(o + at, digits, n, e);
  if (n <= e + 1) { strcpy(o + at, ".0"); at += 2; }
  return at;
}

/* --- arrays --- */
static inline int super_truthy(SuperVal v) {
  switch (v.tag) {
    case SUPER_TAG_NULL: return 0;
    case SUPER_TAG_BOOL: return v.as.b;
    case SUPER_TAG_INT: return v.as.i != 0;
    default: return 1;
  }
}
static inline int super_is_absent(SuperVal v) { return v.tag == SUPER_TAG_NULL || v.tag == SUPER_TAG_ERR; }
/* Saturating conversion; NaN is 0. */
static inline int64_t super_f_to_i(double x) {
  if (x != x) return 0;
  if (x >= 9223372036854775807.0) return INT64_MAX;
  if (x <= -9223372036854775808.0) return INT64_MIN;
  return (int64_t)x;
}
static inline int64_t super_sum_tag(SuperVal v) {
  if (v.tag == SUPER_TAG_OBJ) return v.as.obj && v.as.obj->is_map == SUPER_IS_SUM ? (int64_t)v.as.obj->tag : 0;
  return v.tag == SUPER_TAG_INT ? v.as.i : 0;
}
static inline int64_t super_as_i(SuperVal v) {
  if (__builtin_expect(v.tag == SUPER_TAG_INT, 1)) return v.as.i;
  if (v.tag == SUPER_TAG_FLOAT) return super_f_to_i(v.as.f);
  if (v.tag == SUPER_TAG_BOOL) return v.as.b;
  return super_sum_tag(v);
}
[[noreturn, gnu::cold, gnu::noinline]] static void sup_bad_index(const char *what, SuperVal v) {
  sup_panicf("", "%s, not %s", what, super_kind(v));
}
/* An index or a bound of a slice: an integer, or a variant that stands for one. */
static inline int64_t super_position(const char *what, SuperVal v) {
  if (__builtin_expect(v.tag == SUPER_TAG_INT, 1)) return v.as.i;
  if (v.tag != SUPER_TAG_OBJ || !v.as.obj || v.as.obj->is_map != SUPER_IS_SUM) sup_bad_index(what, v);
  return super_sum_tag(v);
}
static inline int64_t super_index_i(SuperVal v) { return super_position("an index is an integer", v); }
static inline double super_as_f(SuperVal v) {
  if (v.tag == SUPER_TAG_FLOAT) return v.as.f;
  return v.tag == SUPER_TAG_INT ? (double)v.as.i : v.tag == SUPER_TAG_BOOL ? (double)v.as.b : (double)super_sum_tag(v);
}
static inline int64_t super_arr_i(const SuperArr *a, int64_t i) {
  return a->kind == 2 ? a->i64s[i] : a->kind == 3 ? a->u8s[i] : a->kind == 1 ? super_f_to_i(a->f64s[i])
       : super_as_i(a->items[i]);
}
static inline double super_arr_f(const SuperArr *a, int64_t i) {
  return a->kind == 1 ? a->f64s[i] : a->kind == 0 ? super_as_f(a->items[i]) : (double)super_arr_i(a, i);
}
/* Give a dense array tagged storage. */
static void super_arr_box(SuperArr *a) {
  SuperVal *items = (SuperVal *)sup_new_for(a, a->cap * sizeof(SuperVal));
  for (size_t i = 0; i < a->len; ++i) items[i] = super_arr_at(a, i);
  sup_drop(super_arr_data(a));
  a->kind = 0;
  a->soft = 0;
  super_arr_set_data(a, items);
}
/* Make sure that `a` can hold `v`. A dense number array that gets another kind of value becomes an
   ordinary one; `[0.0; n]` takes integers as floats. */
static inline void super_arr_fit(SuperArr *a, SuperVal v) {
  if ((a->kind == 2 && v.tag != SUPER_TAG_INT)
      || (a->kind == 1 && v.tag != SUPER_TAG_FLOAT && (a->soft || v.tag != SUPER_TAG_INT))) super_arr_box(a);
}
[[noreturn, gnu::cold, gnu::noinline]] static void sup_not_a_byte(SuperVal v);
/* Store `v` at `i`, taking it over. */
static inline void super_arr_put_at(SuperArr *a, size_t i, SuperVal v) {
  super_arr_fit(a, v);
  if (a->kind == 0) super_put(&a->items[i], super_keep(v, a));
  else if (a->kind == 1) a->f64s[i] = super_as_f(v);
  else if (a->kind == 2) a->i64s[i] = super_as_i(v);
  else if (v.tag == SUPER_TAG_INT && v.as.i == (uint8_t)v.as.i) a->u8s[i] = (uint8_t)v.as.i;
  else sup_not_a_byte(v);
}
/* An empty list that gets a number first is dense, until something else comes. */
static inline void super_arr_first(SuperArr *a, SuperVal v) {
  if (a->len || a->kind != 0 || (v.tag != SUPER_TAG_INT && v.tag != SUPER_TAG_FLOAT)) return;
  void *data = super_arr_data(a);
  a->kind = v.tag == SUPER_TAG_INT ? 2 : 1;
  a->soft = 1;
  super_arr_set_data(a, data);
}
/* Append `v`, taking it over. */
static inline void super_arr_push(SuperArr *a, SuperVal v) {
  super_arr_first(a, v);
  super_arr_fit(a, v);
  if (a->len >= a->cap) {
    size_t cap = a->cap ? a->cap * 2 : 8, w = super_arr_width(a->kind);
    super_arr_set_data(a, sup_resize(a, super_arr_data(a), a->len * w, cap * w));
    a->cap = cap;
  }
  size_t i = a->len++;
  if (a->kind == 0) a->items[i] = super_keep(v, a);
  else if (a->kind == 1) a->f64s[i] = super_as_f(v);
  else if (a->kind == 2) a->i64s[i] = super_as_i(v);
  else { a->u8s[i] = (uint8_t)super_as_i(v); super_drop(v); }
}
/* Drop the elements from `n` on. */
static inline void super_arr_cut(SuperArr *a, size_t n) {
  if (n >= a->len) return;
  if (a->kind == 0) super_drop_all(a->items + n, a->len - n);
  a->len = n;
}
/* Takes the items over. A list of nothing but integers or floats is dense. */
static SuperVal super_arr_lit(const SuperVal *items, size_t n) {
  size_t same = 1;
  while (same < n && items[same].tag == items[0].tag) ++same;
  if (n && same == n && (items[0].tag == SUPER_TAG_INT || items[0].tag == SUPER_TAG_FLOAT)) {
    bool ints = items[0].tag == SUPER_TAG_INT;
    SuperArr *d = ints ? super_arr_alloc_i64(n) : super_arr_alloc_f64(n);
    if (ints) for (size_t i = 0; i < n; ++i) d->i64s[i] = items[i].as.i;
    else for (size_t i = 0; i < n; ++i) d->f64s[i] = items[i].as.f;
    d->len = n;
    d->soft = 1;
    return super_arr(d);
  }
  SuperArr *a = super_arr_alloc(n);
  for (size_t i = 0; i < n; ++i) a->items[i] = items[i];
  a->len = n;
  return super_arr(a);
}
static SuperVal super_arr_ints(const int64_t *items, size_t n) {
  SuperArr *a = super_arr_alloc_i64(n);
  if (n) memcpy(a->i64s, items, n * sizeof *items);
  a->soft = 1;
  return super_arr(a);
}
[[noreturn, gnu::cold, gnu::noinline]] static void sup_not_a_list(SuperVal v) {
  sup_panicf("", "cannot store an element in %s", super_kind(v));
}
/* A range is the list of its integers. One that is about to be changed becomes an ordinary list;
   takes `v` over. */
static inline int64_t super_range_len(const SuperRange *r) {
  if (r->end <= r->start) return 0;
  uint64_t n = (uint64_t)r->end - (uint64_t)r->start;
  return n > INT64_MAX ? INT64_MAX : (int64_t)n;
}
static inline bool super_is_list(SuperVal v) { return v.tag == SUPER_TAG_ARR || v.tag == SUPER_TAG_RANGE; }
static inline size_t super_list_len(SuperVal v) {
  return v.tag == SUPER_TAG_RANGE ? (size_t)super_range_len(v.as.range) : v.as.arr->len;
}
static inline SuperVal super_list_at(SuperVal v, size_t i) {
  return v.tag == SUPER_TAG_RANGE ? super_int(v.as.range->start + (int64_t)i) : super_arr_at(v.as.arr, i);
}
static SuperVal super_range_part(SuperVal v, int64_t lo, int64_t hi) {
  int64_t n = super_range_len(v.as.range);
  if (lo > n) lo = n;
  if (hi > n) hi = n;
  n = hi > lo ? hi - lo : 0;
  if ((uint64_t)n > SIZE_MAX / 2 / sizeof(SuperVal)) sup_panicf("panic: ", "cannot make an array of length %lld", (long long)n);
  SuperArr *a = super_arr_alloc_i64((size_t)n);
  for (int64_t i = 0; i < n; ++i) a->i64s[i] = v.as.range->start + lo + i;
  a->soft = true;
  return super_arr(a);
}
[[gnu::noinline]] static SuperVal super_range_list(SuperVal v) {
  SuperVal list = super_range_part(v, 0, INT64_MAX);
  super_drop(v);
  return list;
}
static inline SuperVal super_spelled(SuperVal v) { return v.tag == SUPER_TAG_RANGE ? super_range_list(v) : v; }

/* These take their array and the stored value over and return the updated array. */
static inline SuperVal super_push(SuperVal base, SuperVal v) {
  base = super_spelled(base);
  if (base.tag != SUPER_TAG_ARR) sup_not_a_list(base);
  SuperArr *a = super_arr_own(base.as.arr);
  super_arr_push(a, v);
  return super_arr(a);
}
static inline SuperVal super_arr_put(SuperVal base, SuperVal idx, SuperVal v) {
  base = super_spelled(base);
  if (base.tag != SUPER_TAG_ARR && base.tag != SUPER_TAG_BYTES) sup_not_a_list(base);
  size_t at = (size_t)sup_ix(super_index_i(idx), (int64_t)base.as.arr->len);
  SuperArr *a = super_arr_own(base.as.arr);
  super_arr_put_at(a, at, v);
  return super_arr(a);
}

/* --- display and JSON --- */
/* `data` is a text block of its own, or NULL. */
typedef struct { char *data; size_t n; size_t cap; } SupBuf;
static void sup_buf_init(SupBuf *b) { b->data = NULL; b->n = 0; b->cap = 0; }
static void sup_buf_reserve(SupBuf *b, size_t extra) {
  if (b->n + extra + 1 <= b->cap) return;
  size_t c = b->cap ? b->cap : 64;
  while (c < b->n + extra + 1) c *= 2;
  b->data = (char *)sup_resize(nullptr, b->data, b->n, c);
  b->cap = c;
}
static void sup_buf_add(SupBuf *b, const char *s, size_t m) {
  sup_buf_reserve(b, m);
  if (m) memcpy(b->data + b->n, s, m);
  b->n += m;
  b->data[b->n] = 0;
}
static void sup_buf_push(SupBuf *b, const char *s) { sup_buf_add(b, s ? s : "", strlen(s ? s : "")); }
/* A type name as its source spells it: without the mark (U+E000 and a number) that tells
   apart types of the same name from different files. */
static void sup_buf_name(SupBuf *b, const char *name) {
  for (const char *mark; (mark = strstr(name, "\xEE\x80\x80")); ) {
    sup_buf_add(b, name, (size_t)(mark - name));
    for (name = mark + 3; *name >= '0' && *name <= '9'; ++name) {}
  }
  sup_buf_add(b, name, strlen(name));
}
static void sup_buf_char(SupBuf *b, char c) { sup_buf_add(b, &c, 1); }
/* Decimal `v` into `t` (24 bytes suffice); returns the length. Same text as `%lld`. */
static inline size_t sup_fmt_i64(char *t, int64_t v) {
  uint64_t u = v < 0 ? 0 - (uint64_t)v : (uint64_t)v;
  size_t n = 1;
  if (v < 0) *t++ = '-';
  for (uint64_t ten = 10; u >= ten; ten *= 10)
    if (++n == 20) break; /* the next power of ten does not fit */
  t[n] = 0;
  for (size_t i = n; i-- > 0; u /= 10) t[i] = (char)('0' + u % 10);
  return n + (v < 0);
}
static void sup_buf_int(SupBuf *b, int64_t v) {
  sup_buf_reserve(b, 24);
  b->n += sup_fmt_i64(b->data + b->n, v);
}
static void sup_buf_float(SupBuf *b, double v) {
  char tmp[SUP_F64_TEXT];
  sup_buf_add(b, tmp, sup_show_f64(tmp, v));
}
static void sup_buf_quote(SupBuf *b, const char *s) {
  sup_buf_char(b, '"');
  for (const char *p = s ? s : ""; *p; ++p) {
    if (*p == '\\' || *p == '"') { sup_buf_char(b, '\\'); sup_buf_char(b, *p); }
    else if (*p == '\n') sup_buf_push(b, "\\n");
    else if (*p == '\r') sup_buf_push(b, "\\r");
    else if (*p == '\t') sup_buf_push(b, "\\t");
    else sup_buf_char(b, *p);
  }
  sup_buf_char(b, '"');
}
typedef struct { const char *key; uint32_t at; } SupField;
static int sup_field_order(const void *a, const void *b) {
  return sup_text_cmp(((const SupField *)a)->key, ((const SupField *)b)->key);
}
/* Fields in the order of their names. The caller frees the result. */
enum { SUP_FEW_FIELDS = 16 };
/* Uses `few` when the fields fit; anything else is released with `super_obj_order_done`. */
static SupField *super_obj_order(const SuperObj *o, SupField few[SUP_FEW_FIELDS]) {
  SupField *order = o->n <= SUP_FEW_FIELDS ? few : (SupField *)malloc(o->n * sizeof *order);
  if (!order) sup_oom();
  for (uint32_t i = 0; i < o->n; ++i) order[i] = (SupField){ o->keys[i], i };
  if (o->n > 1) qsort(order, o->n, sizeof *order, sup_field_order);
  return order;
}
static inline void super_obj_order_done(SupField *order, const SupField *few) {
  if (order != few) free(order);
}
static void super_show_into(SupBuf *b, SuperVal v, int quote, int depth) {
  if (depth > 32) { sup_buf_push(b, "..."); return; }
  char tmp[64];
  switch (v.tag) {
    case SUPER_TAG_NULL: sup_buf_push(b, "none"); break;
    case SUPER_TAG_BOOL: sup_buf_push(b, v.as.b ? "true" : "false"); break;
    case SUPER_TAG_INT: sup_buf_int(b, v.as.i); break;
    case SUPER_TAG_FLOAT: sup_buf_float(b, v.as.f); break;
    case SUPER_TAG_STR:
      if (quote) sup_buf_quote(b, v.as.s);
      else sup_buf_push(b, v.as.s);
      break;
    case SUPER_TAG_RANGE:
      snprintf(tmp, sizeof tmp, "%lld..%lld", (long long)v.as.range->start, (long long)v.as.range->end);
      sup_buf_push(b, tmp);
      break;
    case SUPER_TAG_DUR: sup_buf_int(b, v.as.i); sup_buf_push(b, "ns"); break;
    case SUPER_TAG_FN:
      snprintf(tmp, sizeof tmp, v.as.fn->n ? "closure#%u[%u]" : "fn#%u", (unsigned)v.as.fn->index, (unsigned)v.as.fn->n);
      sup_buf_push(b, tmp);
      break;
    case SUPER_TAG_BYTES:
      snprintf(tmp, sizeof tmp, "bytes[%lld]", (long long)super_bytes_len(v));
      sup_buf_push(b, tmp);
      break;
    case SUPER_TAG_ARR: {
      const SuperArr *a = v.as.arr;
      sup_buf_char(b, '[');
      for (size_t i = 0; a && i < a->len; ++i) {
        if (i) sup_buf_push(b, ", ");
        super_show_into(b, super_arr_at(a, i), 1, depth + 1);
      }
      sup_buf_char(b, ']');
      break;
    }
    case SUPER_TAG_OBJ: {
      const SuperObj *o = v.as.obj;
      if (o->is_map != SUPER_IS_MAP && o->name) sup_buf_name(b, o->name);
      if (o->is_map == SUPER_IS_SUM) {
        sup_buf_char(b, '.');
        sup_buf_push(b, o->variant);
        if (!o->n) break;
      }
      SupField few[SUP_FEW_FIELDS], *order = super_obj_order(o, few);
      sup_buf_char(b, '{');
      for (uint32_t i = 0; i < o->n; ++i) {
        if (i) sup_buf_push(b, ", ");
        sup_buf_push(b, order[i].key);
        sup_buf_push(b, ": ");
        super_show_into(b, o->vals[order[i].at], 1, depth + 1);
      }
      sup_buf_char(b, '}');
      super_obj_order_done(order, few);
      break;
    }
    case SUPER_TAG_ERR:
      sup_buf_push(b, "error(");
      sup_buf_quote(b, v.as.s);
      sup_buf_push(b, ")");
      break;
    case SUPER_TAG_UNHANDLED: break;
  }
}
static char *super_show_alloc(SuperVal v, int quote) {
  SupBuf b;
  sup_buf_init(&b);
  sup_buf_reserve(&b, 0);
  b.data[0] = 0;
  super_show_into(&b, v, quote, 0);
  return b.data;
}
/* Text of a value where a string is expected: absent values are empty. */
static const char *super_text(SuperVal v) {
  switch (v.tag) {
    case SUPER_TAG_STR:
    case SUPER_TAG_ERR: return sup_hold_text(v.as.s);
    case SUPER_TAG_NULL:
    case SUPER_TAG_FN: return SUP_LIT("");
    case SUPER_TAG_BYTES: return sup_text(super_bytes_ptr(v), (size_t)super_bytes_len(v));
    case SUPER_TAG_FLOAT: {
      char tmp[SUP_F64_TEXT];
      sup_fmt_f64(tmp, v.as.f);
      return super_strdup(tmp);
    }
    default: return super_show_alloc(v, 0);
  }
}
/* The same without a holder; text that had to be made lives in the scratch list. */
static inline const char *super_peek(SuperVal v) {
  if (v.tag == SUPER_TAG_STR || v.tag == SUPER_TAG_ERR) return v.as.s;
  return (const char *)sup_scratch_add(super_text(v));
}
static void super_json_quote(SupBuf *b, const char *s) {
  static const char hex[] = "0123456789abcdef";
  const unsigned char *from = (const unsigned char *)(s ? s : ""), *p = from;
  sup_buf_char(b, '"');
  for (;; ++p) {
    unsigned char c = *p;
    if (c >= 0x20 && c != '"' && c != '\\' && c != 0xC0) continue;
    sup_buf_add(b, (const char *)from, (size_t)(p - from));
    if (!c) break;
    if (c == 0xC0) { sup_buf_push(b, "\\u0000"); ++p; }
    else if (c == '"' || c == '\\') { sup_buf_char(b, '\\'); sup_buf_char(b, (char)c); }
    else if (c == '\n') sup_buf_push(b, "\\n");
    else if (c == '\r') sup_buf_push(b, "\\r");
    else if (c == '\t') sup_buf_push(b, "\\t");
    else {
      const char out[6] = { '\\', 'u', '0', '0', hex[c >> 4], hex[c & 15] };
      sup_buf_add(b, out, 6);
    }
    from = p + 1;
  }
  sup_buf_char(b, '"');
}
static void sup_json_float(SupBuf *b, double v) {
  sup_buf_reserve(b, SUP_F64_TEXT);
  b->n += sup_json_f64(b->data + b->n, v);
  b->data[b->n] = 0;
}
static void sup_json_bool(SupBuf *b, bool v) { sup_buf_push(b, v ? "true" : "false"); }
static void super_json_into(SupBuf *b, SuperVal v, int depth) {
  if (depth > 256) { sup_buf_push(b, "null"); return; }
  switch (v.tag) {
    case SUPER_TAG_NULL:
    case SUPER_TAG_FN:
    case SUPER_TAG_UNHANDLED: sup_buf_push(b, "null"); break;
    case SUPER_TAG_BOOL: sup_buf_push(b, v.as.b ? "true" : "false"); break;
    case SUPER_TAG_INT:
    case SUPER_TAG_DUR: sup_buf_int(b, v.as.i); break;
    case SUPER_TAG_FLOAT: sup_json_float(b, v.as.f); break;
    case SUPER_TAG_STR:
    case SUPER_TAG_ERR: super_json_quote(b, v.as.s); break;
    case SUPER_TAG_BYTES: {
      const char *text = super_text(v);
      super_json_quote(b, text);
      sup_drop(text);
      break;
    }
    case SUPER_TAG_RANGE:
      sup_buf_char(b, '[');
      sup_buf_int(b, v.as.range->start);
      sup_buf_char(b, ',');
      sup_buf_int(b, v.as.range->end);
      sup_buf_char(b, ']');
      break;
    case SUPER_TAG_ARR: {
      const SuperArr *a = v.as.arr;
      sup_buf_char(b, '[');
      for (size_t i = 0; a && i < a->len; ++i) {
        if (i) sup_buf_char(b, ',');
        super_json_into(b, super_arr_at(a, i), depth + 1);
      }
      sup_buf_char(b, ']');
      break;
    }
    case SUPER_TAG_OBJ: {
      const SuperObj *o = v.as.obj;
      bool sum = o->is_map == SUPER_IS_SUM;
      if (sum && !o->n) { super_json_quote(b, o->variant); break; }
      if (sum) { sup_buf_char(b, '{'); super_json_quote(b, o->variant); sup_buf_char(b, ':'); }
      SupField few[SUP_FEW_FIELDS], *order = super_obj_order(o, few);
      sup_buf_char(b, '{');
      for (uint32_t i = 0; i < o->n; ++i) {
        if (i) sup_buf_char(b, ',');
        super_json_quote(b, order[i].key);
        sup_buf_char(b, ':');
        super_json_into(b, o->vals[order[i].at], depth + 1);
      }
      sup_buf_char(b, '}');
      super_obj_order_done(order, few);
      if (sum) sup_buf_char(b, '}');
      break;
    }
  }
}
#define SUP_JSON_LIST(NAME, ITEM, WRITE) \
  static inline void NAME(SupBuf *b, ITEM *p, int64_t n) { \
    sup_buf_char(b, '['); \
    for (int64_t i = 0; i < n; ++i) { \
      if (i) sup_buf_char(b, ','); \
      WRITE(b, p[i]); \
    } \
    sup_buf_char(b, ']'); \
  }
SUP_JSON_LIST(sup_json_ai, const int64_t, sup_buf_int)
SUP_JSON_LIST(sup_json_af, const double, sup_json_float)
SUP_JSON_LIST(sup_json_ab, const bool, sup_json_bool)
SUP_JSON_LIST(sup_json_ai8, const int8_t, sup_buf_int)
SUP_JSON_LIST(sup_json_ai16, const int16_t, sup_buf_int)
SUP_JSON_LIST(sup_json_ai32, const int32_t, sup_buf_int)
SUP_JSON_LIST(sup_json_au8, const uint8_t, sup_buf_int)
SUP_JSON_LIST(sup_json_au16, const uint16_t, sup_buf_int)
SUP_JSON_LIST(sup_json_au32, const uint32_t, sup_buf_int)
SUP_JSON_LIST(sup_json_af32, const float, sup_json_float)
SUP_JSON_LIST(sup_json_astr, const char *const, super_json_quote)
/* The text in `b`, in no more memory than it needs. */
static char *sup_buf_text(SupBuf *b) {
  return b->cap - b->n > 64 ? (char *)sup_resize(nullptr, b->data, b->n + 1, b->n + 1) : b->data;
}
static char *super_json_encode_alloc(SuperVal v) {
  SupBuf b;
  sup_buf_init(&b);
  super_json_into(&b, v, 0);
  return sup_buf_text(&b);
}
static int64_t super_hash_text(const char *s) {
  uint64_t h = 0xcbf29ce484222325ULL;
  size_t n;
  unsigned mark = sup_scratch.n;
  const uint8_t *p = sup_raw(s, &n);
  for (size_t i = 0; i < n; ++i) h = (h ^ p[i]) * 0x100000001b3ULL;
  sup_scratch_to(mark);
  return (int64_t)h;
}

/* --- equality and order --- */
/* Values can be nested deeper than calls can, so what is still to be compared is kept in a list. */
typedef struct { SuperVal a, b; size_t at; } SupPair;
typedef struct { SupPair *at; size_t n, cap; SupPair few[8]; } SupPairs;
static void sup_pairs_add(SupPairs *to, SuperVal a, SuperVal b) {
  if (to->n == to->cap) {
    size_t cap = to->cap ? to->cap * 2 : sizeof to->few / sizeof to->few[0];
    if (!to->at) to->at = to->few;
    else {
      SupPair *grown = (SupPair *)malloc(cap * sizeof(SupPair));
      if (!grown) sup_oom();
      memcpy(grown, to->at, to->n * sizeof(SupPair));
      if (to->at != to->few) free(to->at);
      to->at = grown;
    }
    to->cap = cap;
  }
  to->at[to->n++] = (SupPair){ .a = a, .b = b, .at = 0 };
}
static inline void sup_pairs_end(SupPairs *p) {
  if (p->at != p->few) free(p->at);
}
static inline bool sup_same_f64(double a, double b, bool close) {
  return a == b || (close && fabs(a - b) < 1e-9);
}
/* Whether a value has parts that are compared on their own. */
static inline bool super_has_parts(SuperVal v) {
  return v.tag == SUPER_TAG_OBJ || v.tag == SUPER_TAG_FN || (v.tag == SUPER_TAG_ARR && v.as.arr->kind == 0);
}
static bool super_same_here(SuperVal a, SuperVal b, bool close, SupPairs *todo);
static inline bool super_same_part(SuperVal a, SuperVal b, bool close, SupPairs *todo) {
  if (!super_has_parts(a) || !super_has_parts(b)) return super_same_here(a, b, close, todo);
  sup_pairs_add(todo, a, b);
  return true;
}
static bool super_obj_eq(const SuperObj *a, const SuperObj *b, bool close, SupPairs *todo) {
  /* `{a: 1}` makes a record without a name, `{"a b": 1}` a map: both are maps to the program. */
  if ((a->is_map == SUPER_IS_SUM) != (b->is_map == SUPER_IS_SUM)) return false;
  if (a->is_map == SUPER_IS_SUM) {
    if (a->tag != b->tag || !sup_same_text(a->name, b->name)) return false;
    if (!a->n || !b->n) return true;
  /* `{a: 1}` and `{"a": 1}` are both maps: only a type's name tells objects apart. */
  } else if ((a->name == NULL) != (b->name == NULL) || !sup_same_text(a->name, b->name)) return false;
  if (a->n != b->n) return false;
  for (uint32_t i = 0; i < a->n; ++i) {
    int j = super_obj_find((SuperObj *)b, a->keys[i]);
    if (j < 0 || !super_same_part(a->vals[i], b->vals[j], close, todo)) return false;
  }
  return true;
}
/* Whether both agree as far as this shows without their parts, which go to `todo`.
   `close`: floats within 1e-9 of each other pass (`assert_eq`). */
static bool super_same_here(SuperVal a, SuperVal b, bool close, SupPairs *todo) {
  if (super_is_list(a) && super_is_list(b)) {
    if (a.tag == SUPER_TAG_ARR && a.as.arr == b.as.arr && a.as.arr->kind >= 2) return true;
    size_t n = super_list_len(a);
    if (n != super_list_len(b)) return false;
    for (size_t i = 0; i < n; ++i)
      if (!super_same_part(super_list_at(a, i), super_list_at(b, i), close, todo)) return false;
    return true;
  }
  if (a.tag != b.tag) {
    if (a.tag == SUPER_TAG_INT && b.tag == SUPER_TAG_FLOAT) return sup_same_f64((double)a.as.i, b.as.f, close);
    if (a.tag == SUPER_TAG_FLOAT && b.tag == SUPER_TAG_INT) return sup_same_f64(a.as.f, (double)b.as.i, close);
    /* An enum value compares with its number. */
    if (a.tag == SUPER_TAG_INT && b.tag == SUPER_TAG_OBJ)
      return b.as.obj->is_map == SUPER_IS_SUM && a.as.i == (int64_t)b.as.obj->tag;
    if (a.tag == SUPER_TAG_OBJ && b.tag == SUPER_TAG_INT)
      return a.as.obj->is_map == SUPER_IS_SUM && b.as.i == (int64_t)a.as.obj->tag;
    return false;
  }
  switch (a.tag) {
    case SUPER_TAG_NULL: return true;
    case SUPER_TAG_INT:
    case SUPER_TAG_DUR: return a.as.i == b.as.i;
    case SUPER_TAG_FLOAT: return sup_same_f64(a.as.f, b.as.f, close);
    case SUPER_TAG_BOOL: return a.as.b == b.as.b;
    case SUPER_TAG_STR:
    case SUPER_TAG_ERR: return sup_same_text(a.as.s, b.as.s);
    case SUPER_TAG_BYTES: {
      const SuperArr *x = a.as.arr, *y = b.as.arr;
      return x->len == y->len && (!x->len || memcmp(x->u8s, y->u8s, x->len) == 0);
    }
    case SUPER_TAG_OBJ: return super_obj_eq(a.as.obj, b.as.obj, close, todo);
    /* The same function with the same captured values. */
    case SUPER_TAG_FN: {
      const SuperFn *f = a.as.fn, *g = b.as.fn;
      if (f->index != g->index || f->n != g->n) return false;
      for (uint32_t i = 0; i < f->n; ++i)
        if (!super_same_part(f->env[i], g->env[i], close, todo)) return false;
      return true;
    }
    case SUPER_TAG_ARR:
    case SUPER_TAG_RANGE:
    case SUPER_TAG_UNHANDLED: return false;
  }
  return false;
}
static bool super_same_values(SuperVal a, SuperVal b, bool close) {
  if (!super_has_parts(a) || !super_has_parts(b)) return super_same_here(a, b, close, nullptr);
  SupPairs todo;
  todo.at = nullptr;
  todo.n = todo.cap = 0;
  bool same = super_same_here(a, b, close, &todo);
  while (same && todo.n) {
    SupPair next = todo.at[--todo.n];
    same = super_same_here(next.a, next.b, close, &todo);
  }
  if (todo.at) sup_pairs_end(&todo);
  return same;
}
static inline bool super_same(SuperVal a, SuperVal b) {
  if (a.tag == SUPER_TAG_INT && b.tag == SUPER_TAG_INT) return a.as.i == b.as.i;
  return super_same_values(a, b, false);
}
/* What a comparison of two values finds, beside -1, 0 and 1. */
enum { SUP_NAN = 2, SUP_NO_ORDER = 3 };
/* A number, or an enum case without values, which counts as its position. */
static inline bool super_has_value(SuperVal v) {
  return v.tag == SUPER_TAG_INT || v.tag == SUPER_TAG_FLOAT || v.tag == SUPER_TAG_BOOL
         || (v.tag == SUPER_TAG_OBJ && v.as.obj && v.as.obj->is_map == SUPER_IS_SUM && !v.as.obj->n);
}
/* The order of two values that are not both lists. */
static int super_order_flat(SuperVal a, SuperVal b) {
  if (super_has_value(a) && super_has_value(b)) {
    if (a.tag == SUPER_TAG_FLOAT || b.tag == SUPER_TAG_FLOAT) {
      double x = super_as_f(a), y = super_as_f(b);
      return x < y ? -1 : x > y ? 1 : x == y ? 0 : SUP_NAN;
    }
    int64_t x = super_as_i(a), y = super_as_i(b);
    return (x > y) - (x < y);
  }
  if (a.tag != b.tag) return SUP_NO_ORDER;
  switch (a.tag) {
    case SUPER_TAG_DUR: return (a.as.i > b.as.i) - (a.as.i < b.as.i);
    case SUPER_TAG_STR: return sup_text_cmp(a.as.s, b.as.s);
    case SUPER_TAG_BYTES: {
      size_t n = a.as.arr->len, m = b.as.arr->len, both = n < m ? n : m;
      int c = both ? memcmp(a.as.arr->u8s, b.as.arr->u8s, both) : 0;
      return c ? (c > 0) - (c < 0) : (n > m) - (n < m);
    }
    default: return SUP_NO_ORDER;
  }
}
/* The first difference decides. `open` holds the lists around the values at hand. */
static int super_order(SuperVal a, SuperVal b) {
  if (!super_is_list(a) || !super_is_list(b)) return super_order_flat(a, b);
  SupPairs open;
  open.at = nullptr;
  open.n = open.cap = 0;
  sup_pairs_add(&open, a, b);
  int c = 0;
  while (!c && open.n) {
    SupPair *in = &open.at[open.n - 1];
    size_t n = super_list_len(in->a), m = super_list_len(in->b);
    if (in->at >= n || in->at >= m) { c = (n > m) - (n < m); --open.n; continue; }
    SuperVal x = super_list_at(in->a, in->at), y = super_list_at(in->b, in->at);
    ++in->at;
    if (super_is_list(x) && super_is_list(y)) sup_pairs_add(&open, x, y);
    else c = super_order_flat(x, y);
  }
  sup_pairs_end(&open);
  return c;
}

/* --- operators --- */
static const char *super_kind(SuperVal v) {
  switch (v.tag) {
    case SUPER_TAG_NULL: return SUP_LIT("none");
    case SUPER_TAG_BOOL: return SUP_LIT("bool");
    case SUPER_TAG_INT: return SUP_LIT("i64");
    case SUPER_TAG_FLOAT: return SUP_LIT("f64");
    case SUPER_TAG_STR: return SUP_LIT("str");
    case SUPER_TAG_BYTES: return SUP_LIT("bytes");
    case SUPER_TAG_ARR: return SUP_LIT("array");
    case SUPER_TAG_OBJ:
      if (!v.as.obj) return SUP_LIT("none");
      if (v.as.obj->is_map == SUPER_IS_SUM) return SUP_LIT("enum");
      return v.as.obj->name ? SUP_LIT("struct") : SUP_LIT("map");
    case SUPER_TAG_RANGE: return SUP_LIT("range");
    case SUPER_TAG_DUR: return SUP_LIT("duration");
    case SUPER_TAG_FN: return SUP_LIT("function");
    case SUPER_TAG_ERR: return SUP_LIT("error");
    case SUPER_TAG_UNHANDLED: break;
  }
  return SUP_LIT("none");
}
static inline bool super_is_num(SuperVal v) {
  return v.tag == SUPER_TAG_INT || v.tag == SUPER_TAG_FLOAT || v.tag == SUPER_TAG_BOOL
         || (v.tag == SUPER_TAG_OBJ && v.as.obj && v.as.obj->is_map == SUPER_IS_SUM);
}
[[noreturn, gnu::cold, gnu::noinline]] static void sup_bad_operands(const char *op, SuperVal a, SuperVal b) {
  sup_panicf("", "cannot compute %s %s %s", super_kind(a), op, super_kind(b));
}
/* Arithmetic takes numbers, bools and enum values. */
static inline void super_check_nums(const char *op, SuperVal a, SuperVal b) {
  if (!super_is_num(a) || !super_is_num(b)) sup_bad_operands(op, a, b);
}
static SuperVal super_add_slow(SuperVal a, SuperVal b) {
  if (a.tag == SUPER_TAG_STR || b.tag == SUPER_TAG_STR || a.tag == SUPER_TAG_BYTES || b.tag == SUPER_TAG_BYTES) {
    char *x_owned = NULL, *y_owned = NULL;
    const char *x = a.tag == SUPER_TAG_STR ? a.as.s : (x_owned = super_show_alloc(a, 0));
    const char *y = b.tag == SUPER_TAG_STR ? b.as.s : (y_owned = super_show_alloc(b, 0));
    size_t na = strlen(x), nb = strlen(y);
    char *o = (char *)sup_new(na + nb + 1);
    memcpy(o, x, na);
    memcpy(o + na, y, nb + 1);
    sup_drop(x_owned);
    sup_drop(y_owned);
    return super_str(o);
  }
  if (a.tag == SUPER_TAG_ARR && b.tag == SUPER_TAG_ARR) {
    const SuperArr *x = a.as.arr, *y = b.as.arr;
    if (x->kind == y->kind) {
      SuperArr *r = super_arr_copy(x, 0, x->len, x->len + y->len);
      size_t w = super_arr_width(x->kind);
      if (y->len) memcpy((uint8_t *)super_arr_data(r) + x->len * w, super_arr_data(y), y->len * w);
      r->len = x->len + y->len;
      r->soft = r->kind != 0;
      if (r->kind == 0) for (size_t i = x->len; i < r->len; ++i) (void)super_clone(r->items[i]);
      return super_arr(r);
    }
    SuperArr *r = super_arr_alloc(x->len + y->len);
    for (size_t i = 0; i < x->len; ++i) r->items[r->len++] = super_clone(super_arr_at(x, i));
    for (size_t i = 0; i < y->len; ++i) r->items[r->len++] = super_clone(super_arr_at(y, i));
    return super_arr(r);
  }
  if (super_is_list(a) && super_is_list(b)) {
    SuperVal x = super_spelled(super_clone(a)), y = super_spelled(super_clone(b));
    SuperVal both = super_add_slow(x, y);
    super_drop(x);
    super_drop(y);
    return both;
  }
  if (a.tag == SUPER_TAG_DUR && b.tag == SUPER_TAG_DUR) return super_duration((int64_t)((uint64_t)a.as.i + (uint64_t)b.as.i));
  super_check_nums("+", a, b);
  if (a.tag == SUPER_TAG_FLOAT || b.tag == SUPER_TAG_FLOAT) return super_float(super_as_f(a) + super_as_f(b));
  return super_int((int64_t)((uint64_t)super_as_i(a) + (uint64_t)super_as_i(b)));
}
static inline SuperVal super_add(SuperVal a, SuperVal b) {
  if (a.tag == SUPER_TAG_FLOAT && b.tag == SUPER_TAG_FLOAT) return super_float(a.as.f + b.as.f);
  if (a.tag == SUPER_TAG_INT && b.tag == SUPER_TAG_INT) return super_int((int64_t)((uint64_t)a.as.i + (uint64_t)b.as.i));
  return super_add_slow(a, b);
}
/* `a + b`, taking both over: a text or array that nobody else holds grows in place. */
[[gnu::noinline]] static SuperVal super_append_slow(SuperVal a, SuperVal b) {
  if (a.tag == SUPER_TAG_STR) {
    /* `"{text}…"` begins like this: the text itself can grow. */
    if (b.tag == SUPER_TAG_STR && !a.as.s[0]) { super_drop(a); return b; }
    if (b.tag != SUPER_TAG_STR && sup_sole(a.as.s)) {
      SuperVal text = super_str(super_show_alloc(b, 0));
      super_drop(b);
      b = text;
    }
  }
  if (a.tag == SUPER_TAG_STR && b.tag == SUPER_TAG_STR && sup_sole(a.as.s) && a.as.s != b.as.s) {
    size_t n = sup_grown_len(a.as.s), more = strlen(b.as.s);
    char *to = (char *)a.as.s;
    if (n + more + 1 > (size_t)sup_cap(to)) to = (char *)sup_resize(nullptr, to, n, (n + more + 1) * 2);
    memcpy(to + n, b.as.s, more + 1);
    super_drop(b);
    sup_note_grown(to, n + more);
    return super_str(to);
  }
  if (a.tag == SUPER_TAG_ARR && b.tag == SUPER_TAG_ARR && a.as.arr != b.as.arr && a.as.arr->kind == b.as.arr->kind
      && a.as.arr->rc == 1 && sup_sole(super_arr_data(a.as.arr))) {
    SuperArr *x = a.as.arr;
    const SuperArr *y = b.as.arr;
    size_t w = super_arr_width(x->kind), n = x->len + y->len;
    if (n > x->cap) {
      super_arr_set_data(x, sup_resize(x, super_arr_data(x), x->len * w, n * 2 * w));
      x->cap = n * 2;
    }
    if (x->kind == 0) for (size_t i = 0; i < y->len; ++i) x->items[x->len + i] = super_keep(super_clone(y->items[i]), x);
    else if (y->len) memcpy((uint8_t *)super_arr_data(x) + x->len * w, super_arr_data(y), y->len * w);
    x->len = n;
    x->soft = x->kind != 0;
    super_drop(b);
    return a;
  }
  SuperVal r = super_add_slow(a, b);
  super_drop(a);
  super_drop(b);
  return r;
}
static inline SuperVal super_append(SuperVal a, SuperVal b) {
  if (a.tag == SUPER_TAG_FLOAT && b.tag == SUPER_TAG_FLOAT) return super_float(a.as.f + b.as.f);
  if (a.tag == SUPER_TAG_INT && b.tag == SUPER_TAG_INT) return super_int((int64_t)((uint64_t)a.as.i + (uint64_t)b.as.i));
  return super_append_slow(a, b);
}
#define SUP_ARITH(name, op) \
  static inline SuperVal name(SuperVal a, SuperVal b) { \
    if (a.tag == SUPER_TAG_INT && b.tag == SUPER_TAG_INT) return super_int((int64_t)((uint64_t)a.as.i op (uint64_t)b.as.i)); \
    super_check_nums(#op, a, b); \
    if (a.tag == SUPER_TAG_FLOAT || b.tag == SUPER_TAG_FLOAT) return super_float(super_as_f(a) op super_as_f(b)); \
    return super_int((int64_t)((uint64_t)super_as_i(a) op (uint64_t)super_as_i(b))); \
  }
SUP_ARITH(super_less, -)
static inline SuperVal super_sub(SuperVal a, SuperVal b) {
  if (a.tag == SUPER_TAG_DUR && b.tag == SUPER_TAG_DUR) return super_duration((int64_t)((uint64_t)a.as.i - (uint64_t)b.as.i));
  return super_less(a, b);
}
SUP_ARITH(super_times, *)
/* A duration times a whole number is a duration. */
static inline SuperVal super_mul(SuperVal a, SuperVal b) {
  if ((a.tag == SUPER_TAG_DUR && b.tag == SUPER_TAG_INT) || (a.tag == SUPER_TAG_INT && b.tag == SUPER_TAG_DUR))
    return super_duration((int64_t)((uint64_t)a.as.i * (uint64_t)b.as.i));
  return super_times(a, b);
}
#undef SUP_ARITH
static inline SuperVal super_add_imm(SuperVal a, int64_t n) {
  if (a.tag == SUPER_TAG_INT) return super_int((int64_t)((uint64_t)a.as.i + (uint64_t)n));
  return super_add(a, super_int(n));
}
static inline int64_t sup_whole_div(int64_t x, int64_t y) {
  if (y == 0) sup_div_zero(x, false);
  return y == -1 ? (int64_t)(0 - (uint64_t)x) : x / y;
}
static inline int64_t sup_whole_rem(int64_t x, int64_t y) {
  if (y == 0) sup_div_zero(x, true);
  return y == -1 ? 0 : x % y;
}
static inline SuperVal super_div(SuperVal a, SuperVal b) {
  if (a.tag == SUPER_TAG_DUR && b.tag == SUPER_TAG_INT) return super_duration(sup_whole_div(a.as.i, b.as.i));
  if (a.tag == SUPER_TAG_DUR && b.tag == SUPER_TAG_DUR) return super_int(sup_whole_div(a.as.i, b.as.i));
  super_check_nums("/", a, b);
  if (a.tag == SUPER_TAG_FLOAT || b.tag == SUPER_TAG_FLOAT) return super_float(super_as_f(a) / super_as_f(b));
  return super_int(sup_whole_div(super_as_i(a), super_as_i(b)));
}
static inline SuperVal super_rem(SuperVal a, SuperVal b) {
  if (a.tag == SUPER_TAG_DUR && b.tag == SUPER_TAG_DUR) return super_duration(sup_whole_rem(a.as.i, b.as.i));
  super_check_nums("%", a, b);
  if (a.tag == SUPER_TAG_FLOAT || b.tag == SUPER_TAG_FLOAT) return super_float(fmod(super_as_f(a), super_as_f(b)));
  return super_int(sup_whole_rem(super_as_i(a), super_as_i(b)));
}
static inline SuperVal super_neg(SuperVal a) {
  if (a.tag == SUPER_TAG_FLOAT) return super_float(-a.as.f);
  if (a.tag == SUPER_TAG_INT) return super_int((int64_t)(0 - (uint64_t)a.as.i));
  if (a.tag == SUPER_TAG_DUR) return super_duration((int64_t)(0 - (uint64_t)a.as.i));
  super_check_nums("-", super_int(0), a);
  return super_int((int64_t)(0 - (uint64_t)super_as_i(a)));
}
static inline SuperVal super_eq(SuperVal a, SuperVal b) { return super_bool(super_same(a, b)); }
static inline SuperVal super_ne(SuperVal a, SuperVal b) { return super_bool(!super_same(a, b)); }
[[noreturn, gnu::cold, gnu::noinline]] static void sup_no_order(SuperVal a, const char *op, SuperVal b) {
  sup_panicf("", "cannot compare %s %s %s", super_kind(a), op, super_kind(b));
}
/* Comparisons with NaN are false; values without an order stop the program. */
#define SUP_COMPARE(name, op) \
  [[gnu::noinline]] static bool name##_any(SuperVal a, SuperVal b) { \
    int c = super_order(a, b); \
    if (c == SUP_NO_ORDER) sup_no_order(a, #op, b); \
    return c != SUP_NAN && c op 0; \
  } \
  static inline bool name##_is(SuperVal a, SuperVal b) { \
    if (a.tag == SUPER_TAG_INT && b.tag == SUPER_TAG_INT) return a.as.i op b.as.i; \
    if (a.tag == SUPER_TAG_FLOAT && b.tag == SUPER_TAG_FLOAT) return a.as.f op b.as.f; \
    return name##_any(a, b); \
  } \
  static inline SuperVal name(SuperVal a, SuperVal b) { return super_bool(name##_is(a, b)); }
SUP_COMPARE(super_lt, <)
SUP_COMPARE(super_le, <=)
SUP_COMPARE(super_gt, >)
SUP_COMPARE(super_ge, >=)
#undef SUP_COMPARE
/* The character that starts at `p`, as a string. */
static const struct { SupHead head; char text[8]; } sup_ascii[128] = {
#define A1(n) { { -1, 0 }, { (char)(n) } }
#define A4(n) A1(n), A1(n + 1), A1(n + 2), A1(n + 3)
#define A16(n) A4(n), A4(n + 4), A4(n + 8), A4(n + 12)
#define A64(n) A16(n), A16(n + 16), A16(n + 32), A16(n + 48)
  A64(0), A64(64)
#undef A64
#undef A16
#undef A4
#undef A1
};
static const char *super_char_text(const unsigned char *p) {
  if (*p < 0x80) return sup_ascii[*p].text;
  size_t n = 1;
  while ((p[n] & 0xC0) == 0x80) ++n;
  char *o = (char *)sup_new(n + 1);
  memcpy(o, p, n);
  o[n] = 0;
  return o;
}
/* Pointer `k` Unicode scalars into `s`, or nullptr when `s` ends first. */
static inline const char *sup_utf8_skip(const char *s, int64_t k) {
  const unsigned char *q = (const unsigned char *)s;
  for (; k > 0; --k) {
    if (!*q) return nullptr;
    ++q;
    while ((*q & 0xC0) == 0x80) ++q;
  }
  return (const char *)q;
}
static inline const char *sup_utf8_seek(const char *s, int64_t k) {
  const char *from = s;
  int64_t at = 0;
  if (sup_seek.s == s && sup_seek.k / 2 < k) { from = sup_seek.p; at = sup_seek.k; }
  for (; at > k; --at) do --from; while ((*from & 0xC0) == 0x80);
  const char *p = sup_utf8_skip(from, k - at);
  if (p) { sup_seek.s = s; sup_seek.k = k; sup_seek.p = p; }
  return p;
}
/* `s[i]` is the i-th character, "" when out of range. */
static inline const char *sup_str_at(const char *s, int64_t i) {
  if (!s || i < 0) return SUP_LIT("");
  const unsigned char *p = (const unsigned char *)sup_utf8_seek(s, i);
  return p && *p ? super_char_text(p) : SUP_LIT("");
}
/* `s[start..end]` by character; bounds clamp to the string. */
static inline const char *sup_str_slice(const char *s, int64_t start, int64_t end) {
  if (start < 0) start = 0;
  if (!s || end <= start) return SUP_LIT("");
  const char *a = sup_utf8_seek(s, start);
  if (!a || !*a) return SUP_LIT("");
  const char *b = sup_utf8_skip(a, end - start);
  if (b) { sup_seek.k = end; sup_seek.p = b; }
  else b = a + strlen(a);
  size_t n = (size_t)(b - a);
  char *o = (char *)sup_new(n + 1);
  memcpy(o, a, n);
  o[n] = 0;
  return o;
}
static inline SuperVal super_index_get(SuperVal base, SuperVal idx) {
  if (__builtin_expect(base.tag == SUPER_TAG_ARR || base.tag == SUPER_TAG_BYTES, 1)) {
    const SuperArr *a = base.as.arr;
    return super_clone(super_arr_at(a, (size_t)sup_ix(super_index_i(idx), (int64_t)a->len)));
  }
  if (base.tag == SUPER_TAG_OBJ && idx.tag == SUPER_TAG_STR) return super_clone(super_obj_get(base, idx.as.s));
  if (base.tag == SUPER_TAG_STR) return super_str(sup_str_at(base.as.s, super_index_i(idx)));
  if (base.tag == SUPER_TAG_RANGE)
    return super_int(base.as.range->start + sup_ix(super_index_i(idx), super_range_len(base.as.range)));
  return SUPER_NULL;
}
/* `base[idx] = v`; takes `base` and `v` over and returns the updated base. */
static inline SuperVal super_index_set(SuperVal base, SuperVal idx, SuperVal v) {
  base = super_spelled(base);
  if (__builtin_expect(base.tag == SUPER_TAG_ARR || base.tag == SUPER_TAG_BYTES, 1)) {
    size_t at = (size_t)sup_ix(super_index_i(idx), (int64_t)base.as.arr->len);
    SuperArr *a = super_arr_own(base.as.arr);
    super_arr_put_at(a, at, v);
    return super_arr(a);
  }
  bool named = base.tag == SUPER_TAG_OBJ && base.as.obj && base.as.obj->is_map != SUPER_IS_SUM;
  if (!named) sup_panicf("", "cannot set an element of %s", super_kind(base));
  if (idx.tag != SUPER_TAG_STR) sup_panicf("", "the keys of a map are text, not %s: `m[\"{key}\"]`", super_kind(idx));
  if (base.as.obj->name)
    sup_panicf("", "a field of a `%s` is set by its name, as in `value.field = 1`", base.as.obj->name);
  return super_obj_with(base, idx.as.s, v);
}
static inline SuperVal *super_index_place(SuperVal *at, SuperVal idx) {
  if (at->tag == SUPER_TAG_RANGE) *at = super_range_list(*at);
  if (at->tag == SUPER_TAG_ARR && at->as.arr->kind == 0) {
    size_t i = (size_t)sup_ix(super_index_i(idx), (int64_t)at->as.arr->len);
    at->as.arr = super_arr_own(at->as.arr);
    return &at->as.arr->items[i];
  }
  if (at->tag == SUPER_TAG_OBJ && idx.tag == SUPER_TAG_STR) return super_field_place(at, idx.as.s);
  super_put(&sup_no_place, super_index_get(*at, idx));
  return &sup_no_place;
}
static inline bool super_is_variant(SuperVal v, int64_t tag) {
  if (v.tag == SUPER_TAG_OBJ && v.as.obj->is_map != SUPER_IS_SUM) return false;
  return (v.tag == SUPER_TAG_OBJ || v.tag == SUPER_TAG_INT) && super_sum_tag(v) == tag;
}
static inline int64_t sup_str_len(const char *s);
/* The bytes of `s`, one per 64-bit element of `to`. */
[[maybe_unused]] static void sup_str_lanes(int64_t *restrict to, const char *s) {
  size_t n;
  unsigned mark = sup_scratch.n;
  const uint8_t *p = sup_raw(s, &n);
  for (size_t i = 0; i < n; ++i) to[i] = p[i];
  sup_scratch_to(mark);
}
static inline int64_t sup_byte_len(const char *s);
/* `len`: elements, entries of a map, or bytes of a string. */
static inline int64_t super_len(SuperVal v) {
  if (v.tag == SUPER_TAG_ARR || v.tag == SUPER_TAG_BYTES) return (int64_t)v.as.arr->len;
  if (v.tag == SUPER_TAG_STR) return sup_byte_len(v.as.s);
  if (v.tag == SUPER_TAG_OBJ && v.as.obj->is_map != SUPER_IS_SUM && !v.as.obj->name) return v.as.obj->n;
  if (v.tag == SUPER_TAG_RANGE) return super_range_len(v.as.range);
  sup_panicf("", "no method `len` on %s", super_kind(v));
}
static inline int64_t super_str_len(SuperVal v) {
  if (v.tag == SUPER_TAG_BYTES) return (int64_t)v.as.arr->len;
  if (v.tag == SUPER_TAG_STR) return sup_str_len(v.as.s);
  const char *text = super_text(v);
  int64_t n = sup_str_len(text);
  sup_drop(text);
  return n;
}
#ifdef SUP_ATTEMPTS
/* `host.sys_attempt(work)`: how a call of `work` ends. Nothing that it prints is shown, and what a
   failed one had in its hands stays in memory. */
static SuperVal super_call_value(SuperVal f, SuperVal *args, int nargs);
static SuperVal super_attempt(SuperVal work) {
  if (work.tag != SUPER_TAG_FN) return super_str(sup_text("!", 1));
  struct SupTry here, *volatile outer = sup_try;
  const unsigned depth = sup_nested.depth;
  ++sup_quiet;
  const char *volatile ended = "!";
  sup_try = &here;
  if (!setjmp(here.end)) {
    SuperVal result = super_call_value(work, nullptr, 0);
    ended = super_truthy(result) ? "" : "-";
    super_drop(result);
  } else {
    sup_nested.depth = depth;
  }
  sup_try = outer;
  --sup_quiet;
  return super_str(sup_text(ended, strlen(ended)));
}
#endif
static inline void super_print(SuperVal v) {
  if (SUP_QUIET) return;
  if (v.tag == SUPER_TAG_STR) sup_put(stdout, v.as.s);
  else {
    char *s = super_show_alloc(v, 0);
    sup_put(stdout, s);
    sup_drop(s);
  }
  putchar('\n');
#ifdef SUPER_RT
  /* The library turns SIGPIPE off, so a closed pipe has to end the program here. */
  if (ferror(stdout)) _exit(141);
#endif
}

/* --- `for` --- */
/* Strings yield their characters, maps their keys in order. */
[[gnu::noinline]] static SuperArr *sup_iter_items(SuperVal v) {
  if (v.tag == SUPER_TAG_STR) {
    const char *s = v.as.s ? v.as.s : "";
    SuperArr *a = super_arr_alloc((size_t)super_len(v));
    for (; *s; ++s)
      if (((unsigned char)*s & 0xC0) != 0x80) a->items[a->len++] = super_str(super_char_text((const unsigned char *)s));
    return a;
  }
  if (strcmp(super_kind(v), "map") != 0) sup_panicf("", "cannot loop over %s", super_kind(v));
  const SuperObj *o = v.as.obj;
  SupField few[SUP_FEW_FIELDS], *order = super_obj_order(o, few);
  SuperArr *a = super_arr_alloc(o->n);
  for (uint32_t i = 0; i < o->n; ++i) a->items[a->len++] = super_str(sup_hold_text(order[i].key));
  super_obj_order_done(order, few);
  return a;
}
/* Takes the collection over. */
static inline void sup_iter_range(SuperIter *it, int64_t start, int64_t end) {
  *it = (SuperIter){ .index = start, .start = start, .end = end };
}
static inline void sup_iter_begin(SuperIter *it, SuperVal v) {
  if (v.tag == SUPER_TAG_RANGE) {
    sup_iter_range(it, v.as.range->start, v.as.range->end);
    super_drop(v);
    return;
  }
  SuperArr *a = v.as.arr;
  if (v.tag != SUPER_TAG_ARR && v.tag != SUPER_TAG_BYTES) { a = sup_iter_items(v); super_drop(v); }
  *it = (SuperIter){ .arr = a, .end = (int64_t)a->len };
}
static inline void sup_iter_end(SuperIter *it) {
  if (it->arr) super_drop(super_arr(it->arr));
}
static inline SuperVal sup_iter_item(SuperIter *it) {
  int64_t i = it->index++;
  return it->arr ? super_clone(super_arr_at(it->arr, (size_t)i)) : super_int(i);
}
static inline int64_t sup_iter_index(const SuperIter *it) {
  int64_t i = it->index - it->start - 1;
  return i < 0 ? 0 : i;
}
/* Write the current element back, taking it over; returns the updated collection. */
static SuperVal sup_iter_set(SuperIter *it, SuperVal v) {
  int64_t at = it->index - 1;
  if (!it->arr) {
    /* The rest of the loop goes over the list that the range becomes. */
    it->arr = super_range_list(super_range(it->start, it->end)).as.arr;
    *it = (SuperIter){ .arr = it->arr, .index = it->index - it->start, .end = (int64_t)it->arr->len };
    at = it->index - 1;
  }
  if (at < 0 || at >= (int64_t)it->arr->len) { super_drop(v); return super_clone(super_arr(it->arr)); }
  it->arr = super_arr_own(it->arr);
  if (it->arr->kind != 0 && !it->arr->soft) super_arr_box(it->arr);
  super_arr_put_at(it->arr, (size_t)at, v);
  return super_clone(super_arr(it->arr));
}

/* --- frames --- */
static SuperVal *sup_frame_new(size_t n) {
  SuperVal *p = (SuperVal *)calloc(n, sizeof *p);
  if (!p) sup_oom();
  return p;
}
static inline void sup_frame_free(SuperVal **p) { free(*p); }
/* Takes the arguments over, like every compiled function. */
static SuperVal super_call_value(SuperVal f, SuperVal *args, int nargs);
#ifdef SUP_DROPS
/* The same, taking the function value over. */
static SuperVal super_call_taken(SuperVal f, SuperVal *args, int nargs);
#endif
/* Defined in aot_host::NET_HOST_C (appended after this prelude). */
static SuperVal super_host_net(int id, SuperVal *args, int nargs);
/* What the operating system says about error `e`, in the VM's words. */
static const char *super_os_error(int e) {
  char text[256];
  snprintf(text, sizeof text, "%s (os error %d)", strerror(e), e);
  return super_strdup(text);
}
/* Desktop GUI. Widget documents (`gui\t1`) become native controls. Any other
   script is a canvas in the same window. Linux uses GTK 4 and tries Wayland
   before X11. Windows uses Win32. macOS uses Cocoa. `SUPER_GUI=gtk|wayland|x11|
   win32|cocoa` picks a provider. `SUPER_GUI=0|headless|quiet|ppm` stays
   off-screen. `SUPER_GUI=dump` prints the script. `SUPER_GUI=ppm` writes a pixmap. */
static int g_gui_w = 0, g_gui_h = 0;
static char *g_gui_script = 0;
static char *g_gui_shown = 0;
static uint32_t *g_gui_px = 0;
static int g_gui_quit = 0;
static int64_t g_gui_mx = 0, g_gui_my = 0, g_gui_down = 0;
/* The keys that nobody has read yet: from `kr` up to `kn`. */
static char **g_gui_keys = 0;
static size_t g_gui_kn = 0, g_gui_kr = 0, g_gui_kcap = 0;
static int g_gui_live = 0, g_gui_told = 0;

/* A plain C string, released with `free`. */
static char *sup_c_copy(const char *s) {
  size_t n = strlen(s) + 1;
  char *o = (char *)malloc(n);
  if (!o) sup_oom();
  return (char *)memcpy(o, s, n);
}
static int super_gui_mode(void) {
  const char *m = getenv("SUPER_GUI");
  if (!m || !m[0]) return 0;
  if (strcmp(m, "1") == 0 || strcmp(m, "native") == 0 || strcmp(m, "window") == 0 ||
      strcmp(m, "gtk") == 0 || strcmp(m, "wayland") == 0 || strcmp(m, "x11") == 0 ||
      strcmp(m, "win32") == 0 || strcmp(m, "cocoa") == 0 || strcmp(m, "macos") == 0)
    return 1;
  if (strcmp(m, "dump") == 0) return 2;
  return 3;
}
static int super_gui_wants_window(void) {
  int mode = super_gui_mode();
  if (mode == 1) return 1;
  if (mode != 0) return 0;
#if defined(_WIN32) || defined(__APPLE__)
  return 1;
#else
  const char *d = getenv("DISPLAY");
  if (d && d[0]) return 1;
  d = getenv("WAYLAND_DISPLAY");
  return d && d[0];
#endif
}
static void super_gui_miss(const char *why) {
  if (g_gui_told || super_gui_mode() == 3) return;
  fprintf(stderr, "gui: %s\n", why);
  g_gui_told = 1;
}

static void super_gui_add_key(const char *key) {
  if (g_gui_kn == g_gui_kcap && g_gui_kr > 0) {
    memmove(g_gui_keys, g_gui_keys + g_gui_kr, (g_gui_kn - g_gui_kr) * sizeof *g_gui_keys);
    g_gui_kn -= g_gui_kr;
    g_gui_kr = 0;
  }
  if (g_gui_kn == g_gui_kcap) {
    size_t cap = g_gui_kcap ? g_gui_kcap * 2 : 16;
    char **keys = (char **)realloc(g_gui_keys, cap * sizeof *keys);
    if (!keys) sup_oom();
    g_gui_keys = keys;
    g_gui_kcap = cap;
  }
  g_gui_keys[g_gui_kn++] = sup_c_copy(key);
}
static void super_gui_drop_keys(void) {
  while (g_gui_kr < g_gui_kn) free(g_gui_keys[g_gui_kr++]);
  free(g_gui_keys);
  g_gui_keys = 0;
  g_gui_kn = g_gui_kr = g_gui_kcap = 0;
}
static int64_t super_gui_within(int64_t v, int64_t least, int64_t most) { return v < least ? least : v > most ? most : v; }
/* What a side of a window can be. */
static int super_gui_edge(int64_t v) { return (int)super_gui_within(v, 1, 4096); }
static uint32_t super_gui_pack(int64_t r, int64_t g, int64_t b) {
  return (uint32_t)(super_gui_within(r, 0, 255) << 16 | super_gui_within(g, 0, 255) << 8 | super_gui_within(b, 0, 255));
}
static void super_gui_resize(int w, int h) {
  if (w == g_gui_w && h == g_gui_h && g_gui_px) return;
  size_t n = (size_t)w * (size_t)h;
  uint32_t *px = (uint32_t *)malloc(n * sizeof(uint32_t));
  if (!px) return;
  uint32_t bg = super_gui_pack(18, 18, 24);
  for (size_t i = 0; i < n; i++) px[i] = bg;
  free(g_gui_px);
  g_gui_px = px;
  g_gui_w = w;
  g_gui_h = h;
}
/* The part of a rectangle that lies in the window. */
static void super_gui_fill(int64_t x, int64_t y, int64_t w, int64_t h, uint32_t c) {
  int64_t right = super_gui_within(x + w, 0, g_gui_w), bottom = super_gui_within(y + h, 0, g_gui_h);
  for (int64_t yy = y > 0 ? y : 0; yy < bottom; yy++)
    for (int64_t xx = x > 0 ? x : 0; xx < right; xx++) g_gui_px[yy * g_gui_w + xx] = c;
}
static void super_gui_stroke(int64_t x, int64_t y, int64_t w, int64_t h, uint32_t c) {
  if (w <= 0 || h <= 0) return;
  super_gui_fill(x, y, w, 1, c);
  super_gui_fill(x, y + h - 1, w, 1, c);
  super_gui_fill(x, y, 1, h, c);
  super_gui_fill(x + w - 1, y, 1, h, c);
}
static void super_gui_text(int64_t x, int64_t y, uint32_t color, const char *text, const char *end, int scale) {
  for (; text < end; text++) {
    unsigned char ch = (unsigned char)*text;
    if ((ch & 0xc0) == 0x80) continue;
    for (int bit = 0; ch < 128 && bit < 64; bit++)
      if (SUPER_FONT8[ch][bit / 8] >> bit % 8 & 1)
        super_gui_fill(x + bit % 8 * scale, y + bit / 8 * scale, scale, scale, color);
    x += 8 * scale;
  }
}
static bool super_gui_blank(char c) { return c == ' ' || (c >= '\t' && c <= '\r'); }
/* Are the next `n` words numbers? */
static bool super_gui_ints(const char **at, const char *end, int64_t *out, int n) {
  for (int i = 0; i < n; i++) {
    while (*at < end && super_gui_blank(**at)) ++*at;
    const char *word = *at;
    while (*at < end && !super_gui_blank(**at)) ++*at;
    bool below = word < *at && *word == '-';
    if (word < *at && (*word == '-' || *word == '+')) word++;
    if (word == *at) return false;
    int64_t v = 0;
    for (; word < *at; word++) {
      if (*word < '0' || *word > '9' || __builtin_mul_overflow(v, 10, &v)) return false;
      if (__builtin_add_overflow(v, below ? '0' - *word : *word - '0', &v)) return false;
    }
    out[i] = v;
  }
  return true;
}
static bool super_gui_word(const char **at, const char *end, const char *word) {
  size_t n = strlen(word);
  if ((size_t)(end - *at) < n || memcmp(*at, word, n) != 0) return false;
  *at += n;
  return true;
}
static void super_gui_line(const char *at, const char *end) {
  int64_t n[7];
  if (super_gui_word(&at, end, "fill ")) {
    if (super_gui_ints(&at, end, n, 7))
      super_gui_fill((int32_t)n[0], (int32_t)n[1], (int32_t)n[2], (int32_t)n[3], super_gui_pack(n[4], n[5], n[6]));
  } else if (super_gui_word(&at, end, "rect ")) {
    if (super_gui_ints(&at, end, n, 7))
      super_gui_stroke((int32_t)n[0], (int32_t)n[1], (int32_t)n[2], (int32_t)n[3], super_gui_pack(n[4], n[5], n[6]));
  } else if (super_gui_word(&at, end, "sprite ")) {
    if (!super_gui_ints(&at, end, n, 4)) return;
    while (at < end && super_gui_blank(*at)) at++;
    const char *name = at;
    while (at < end && !super_gui_blank(*at)) at++;
    int tint = 80 + (name < at ? (unsigned char)*name * 3 % 160 : 0);
    super_gui_fill((int32_t)n[0], (int32_t)n[1], (int32_t)n[2], (int32_t)n[3], super_gui_pack(tint, 120, 160));
    super_gui_text((int32_t)n[0], (int32_t)n[1], 0xffffff, name, at, 1);
  } else if (super_gui_word(&at, end, "text ")) {
    const char *bar = (const char *)memchr(at, '|', (size_t)(end - at));
    if (bar && super_gui_ints(&at, bar, n, 5))
      super_gui_text((int32_t)n[0], (int32_t)n[1], super_gui_pack(n[2], n[3], n[4]), bar + 1, end, 2);
  }
}
static void super_gui_raster(const char *script) {
  if (!g_gui_px) return;
  super_gui_fill(0, 0, g_gui_w, g_gui_h, super_gui_pack(18, 18, 24));
  while (*script) {
    const char *line = script, *end = strchr(script, '\n');
    if (!end) end = script + strlen(script);
    script = *end ? end + 1 : end;
    while (line < end && super_gui_blank(*line)) line++;
    while (line < end && super_gui_blank(end[-1])) end--;
    super_gui_line(line, end);
  }
}
static void super_gui_show(const char *script) {
  if (super_gui_mode() != 2) return;
  if (!script) script = "";
  if (g_gui_shown && strcmp(g_gui_shown, script) == 0) return;
  fputs(script, stdout);
  size_t n = strlen(script);
  if (n == 0 || script[n - 1] != '\n') fputc('\n', stdout);
  fflush(stdout);
  free(g_gui_shown);
  g_gui_shown = sup_c_copy(script);
}

typedef unsigned long SuperXID;
struct SuperXApi {
  void *(*OpenDisplay)(const char *);
  int (*CloseDisplay)(void *);
  int (*DefaultScreen)(void *);
  SuperXID (*DefaultRootWindow)(void *);
  SuperXID (*BlackPixel)(void *, int);
  void *(*DefaultVisual)(void *, int);
  int (*DefaultDepth)(void *, int);
  SuperXID (*CreateSimpleWindow)(void *, SuperXID, int, int, unsigned, unsigned, unsigned, SuperXID, SuperXID);
  int (*StoreName)(void *, SuperXID, const char *);
  int (*SelectInput)(void *, SuperXID, long);
  int (*MapWindow)(void *, SuperXID);
  int (*DestroyWindow)(void *, SuperXID);
  SuperXID (*InternAtom)(void *, const char *, int);
  int (*SetWMProtocols)(void *, SuperXID, SuperXID *, int);
  SuperXID (*CreateGC)(void *, SuperXID, unsigned long, void *);
  int (*FreeGC)(void *, SuperXID);
  void *(*CreateImage)(void *, void *, unsigned, int, int, char *, unsigned, unsigned, int, int);
  int (*PutImage)(void *, SuperXID, SuperXID, void *, int, int, int, int, unsigned, unsigned);
  int (*PutPixel)(void *, int, int, unsigned long);
  int (*DestroyImage)(void *);
  int (*Flush)(void *);
  int (*Pending)(void *);
  int (*NextEvent)(void *, void *);
  int (*LookupString)(void *, char *, int, unsigned long *, void *);
};
static void *g_xlib = 0;
static struct SuperXApi g_x;
static void *g_xdpy = 0;
static void *g_xvisual = 0;
static SuperXID g_xwin = 0, g_xgc = 0, g_xdel = 0, g_xproto = 0;
static int g_xdepth = 24, g_xrs = 16, g_xgs = 8, g_xbs = 0;

static int super_x_shift(unsigned long mask) {
  int s = 0;
  if (!mask) return 0;
  while ((mask & 1ul) == 0ul) { mask >>= 1; s++; }
  return s;
}
static int super_x_load(void) {
  if (g_xlib && g_x.OpenDisplay) return 1;
  if (!g_xlib) g_xlib = dlopen("libX11.so.6", RTLD_LAZY | RTLD_LOCAL);
  if (!g_xlib) g_xlib = dlopen("libX11.so", RTLD_LAZY | RTLD_LOCAL);
  if (!g_xlib) return 0;
  int missing = 0;
#define SUPER_XSYM(field, name) do { \
    void *sym = dlsym(g_xlib, name); \
    if (!sym) missing = 1; \
    memcpy(&g_x.field, &sym, sizeof g_x.field); \
  } while (0)
  SUPER_XSYM(OpenDisplay, "XOpenDisplay");
  SUPER_XSYM(CloseDisplay, "XCloseDisplay");
  SUPER_XSYM(DefaultScreen, "XDefaultScreen");
  SUPER_XSYM(DefaultRootWindow, "XDefaultRootWindow");
  SUPER_XSYM(BlackPixel, "XBlackPixel");
  SUPER_XSYM(DefaultVisual, "XDefaultVisual");
  SUPER_XSYM(DefaultDepth, "XDefaultDepth");
  SUPER_XSYM(CreateSimpleWindow, "XCreateSimpleWindow");
  SUPER_XSYM(StoreName, "XStoreName");
  SUPER_XSYM(SelectInput, "XSelectInput");
  SUPER_XSYM(MapWindow, "XMapWindow");
  SUPER_XSYM(DestroyWindow, "XDestroyWindow");
  SUPER_XSYM(InternAtom, "XInternAtom");
  SUPER_XSYM(SetWMProtocols, "XSetWMProtocols");
  SUPER_XSYM(CreateGC, "XCreateGC");
  SUPER_XSYM(FreeGC, "XFreeGC");
  SUPER_XSYM(CreateImage, "XCreateImage");
  SUPER_XSYM(PutImage, "XPutImage");
  SUPER_XSYM(PutPixel, "XPutPixel");
  SUPER_XSYM(DestroyImage, "XDestroyImage");
  SUPER_XSYM(Flush, "XFlush");
  SUPER_XSYM(Pending, "XPending");
  SUPER_XSYM(NextEvent, "XNextEvent");
  SUPER_XSYM(LookupString, "XLookupString");
#undef SUPER_XSYM
  return missing ? 0 : 1;
}
static void super_gui_push_key(const char *k) {
  if (k) super_gui_add_key(k);
}
static void super_x_pump(void) {
  if (!g_gui_live || !g_xdpy || !g_x.Pending) return;
  while (g_x.Pending(g_xdpy) > 0) {
    _Alignas(8) unsigned char ev[256];
    memset(ev, 0, sizeof ev);
    g_x.NextEvent(g_xdpy, ev);
    int typ = 0;
    memcpy(&typ, ev, sizeof typ);
    if (typ == 2) {
      char buf[32];
      unsigned long sym = 0;
      char compose[32];
      memset(buf, 0, sizeof buf);
      memset(compose, 0, sizeof compose);
      int n = g_x.LookupString(ev, buf, (int)sizeof buf - 1, &sym, compose);
      if (n < 0) n = 0;
      buf[n] = 0;
      if (sym == 0xff1b) super_gui_push_key("esc");
      else if (sym == 0xff0d || sym == 0xff8d) super_gui_push_key("enter");
      else if (sym == 0xff08) super_gui_push_key("backspace");
      else if (sym == 0xff09) super_gui_push_key("tab");
      else if (sym == 0xff51) super_gui_push_key("left");
      else if (sym == 0xff52) super_gui_push_key("up");
      else if (sym == 0xff53) super_gui_push_key("right");
      else if (sym == 0xff54) super_gui_push_key("down");
      else if (n == 1 && (unsigned char)buf[0] >= 32) {
        char one[2] = { buf[0], 0 };
        super_gui_push_key(one);
      }
    } else if (typ == 4 || typ == 5 || typ == 6) {
      int x = 0, y = 0;
      memcpy(&x, ev + 64, sizeof x);
      memcpy(&y, ev + 68, sizeof y);
      g_gui_mx = x;
      g_gui_my = y;
      if (typ == 4 || typ == 5) {
        unsigned int button = 0;
        memcpy(&button, ev + 84, sizeof button);
        if (button == 1 || typ == 5) g_gui_down = typ == 4 ? 1 : 0;
      }
    } else if (typ == 17) {
      g_gui_quit = 1;
    } else if (typ == 33) {
      unsigned long mtype = 0;
      long first = 0;
      memcpy(&mtype, ev + 40, sizeof mtype);
      memcpy(&first, ev + 56, sizeof first);
      if (mtype == g_xproto && first == (long)g_xdel) g_gui_quit = 1;
    }
  }
}
static void super_x_close(void) {
  if (!g_xdpy) {
    g_gui_live = 0;
    return;
  }
  if (g_xgc && g_x.FreeGC) g_x.FreeGC(g_xdpy, g_xgc);
  if (g_xwin && g_x.DestroyWindow) g_x.DestroyWindow(g_xdpy, g_xwin);
  if (g_x.CloseDisplay) g_x.CloseDisplay(g_xdpy);
  g_xdpy = 0;
  g_xvisual = 0;
  g_xwin = 0;
  g_xgc = 0;
  g_xdel = 0;
  g_xproto = 0;
  g_gui_live = 0;
}
static void super_x_blit(void) {
  if (!g_gui_live || !g_xdpy || !g_gui_px || !g_x.CreateImage) return;
  void *img = g_x.CreateImage(g_xdpy, g_xvisual, (unsigned)g_xdepth, 2, 0, 0,
                              (unsigned)g_gui_w, (unsigned)g_gui_h, 32, 0);
  if (!img) return;
  int bpl = *(int *)((char *)img + 44);
  if (bpl < g_gui_w * 4) bpl = g_gui_w * 4;
  char *data = (char *)calloc((size_t)bpl, (size_t)g_gui_h);
  if (!data) {
    g_x.DestroyImage(img);
    return;
  }
  *(char **)((char *)img + 16)  = data;
  for (int y = 0; y < g_gui_h; y++) {
    for (int x = 0; x < g_gui_w; x++) {
      uint32_t c = g_gui_px[(size_t)y * (size_t)g_gui_w + (size_t)x];
      unsigned long p = ((unsigned long)((c >> 16) & 255u) << g_xrs)
                      | ((unsigned long)((c >> 8) & 255u) << g_xgs)
                      | ((unsigned long)(c & 255u) << g_xbs);
      g_x.PutPixel(img, x, y, p);
    }
  }
  g_x.PutImage(g_xdpy, g_xwin, g_xgc, img, 0, 0, 0, 0, (unsigned)g_gui_w, (unsigned)g_gui_h);
  g_x.DestroyImage(img);
  g_x.Flush(g_xdpy);
  super_x_pump();
}
static int super_x_open(int w, int h, const char *title) {
  if (w < 1) w = 1;
  if (h < 1) h = 1;
  super_gui_resize(w, h);
  if (!title || !title[0]) title = "Super";
  if (g_gui_live && g_xdpy && g_xwin) {
    if (g_x.StoreName) g_x.StoreName(g_xdpy, g_xwin, title);
    return 1;
  }
  if (!super_gui_wants_window()) {
    if (super_gui_mode() == 0) super_gui_miss("no display, window not opened");
    return 0;
  }
  if (!super_x_load()) {
    super_gui_miss("libX11 is not available, window not opened");
    return 0;
  }
  g_xdpy = g_x.OpenDisplay(0);
  if (!g_xdpy) {
    super_gui_miss("could not open the display");
    return 0;
  }
  int screen = g_x.DefaultScreen(g_xdpy);
  g_xvisual = g_x.DefaultVisual(g_xdpy, screen);
  g_xdepth = g_x.DefaultDepth(g_xdpy, screen);
  if (g_xvisual) {
    unsigned long rm = *(unsigned long *)((char *)g_xvisual + 24);
    unsigned long gm = *(unsigned long *)((char *)g_xvisual + 32);
    unsigned long bm = *(unsigned long *)((char *)g_xvisual + 40);
    g_xrs = super_x_shift(rm);
    g_xgs = super_x_shift(gm);
    g_xbs = super_x_shift(bm);
  }
  SuperXID root = g_x.DefaultRootWindow(g_xdpy);
  SuperXID black = g_x.BlackPixel(g_xdpy, screen);
  g_xwin = g_x.CreateSimpleWindow(g_xdpy, root, 80, 80, (unsigned)w, (unsigned)h, 0, black, black);
  if (!g_xwin) {
    super_x_close();
    super_gui_miss("could not create a window");
    return 0;
  }
  g_x.StoreName(g_xdpy, g_xwin, title);
  /* KeyPress, ButtonPress/Release, PointerMotion, Exposure, StructureNotify. */
  g_x.SelectInput(g_xdpy, g_xwin, 1L | 4L | 8L | 64L | 32768L | 131072L);
  g_xproto = g_x.InternAtom(g_xdpy, "WM_PROTOCOLS", 0);
  g_xdel = g_x.InternAtom(g_xdpy, "WM_DELETE_WINDOW", 0);
  g_x.SetWMProtocols(g_xdpy, g_xwin, &g_xdel, 1);
  g_xgc = g_x.CreateGC(g_xdpy, g_xwin, 0, 0);
  g_x.MapWindow(g_xdpy, g_xwin);
  g_x.Flush(g_xdpy);
  g_gui_live = 1;
  g_gui_quit = 0;
  return 1;
}
static void super_gui_pull(void);
static void super_gui_present(int w, int h, const char *script) {
  if (!script) script = "";
  super_gui_resize(w, h);
  free(g_gui_script);
  g_gui_script = sup_c_copy(script);
  super_gui_raster(g_gui_script ? g_gui_script : "");
  super_gui_show(g_gui_script ? g_gui_script : "");
  if (g_gui_live) {
    super_provider_present(g_gui_w, g_gui_h, g_gui_script ? g_gui_script : "", g_gui_px, g_gui_w, g_gui_h);
    super_gui_pull();
  }
  const char *mode = getenv("SUPER_GUI");
  if (mode && strcmp(mode, "ppm") == 0 && g_gui_px) {
    const char *path = getenv("SUPER_GUI_OUT");
    if (!path || !path[0]) path = "super-gui.ppm";
    FILE *fp = fopen(path, "wb");
    if (fp) {
      fprintf(fp, "P6\n%d %d\n255\n", g_gui_w, g_gui_h);
      size_t n = (size_t)g_gui_w * (size_t)g_gui_h;
      for (size_t i = 0; i < n; i++) {
        uint32_t c = g_gui_px[i];
        unsigned char rgb[3] = { (unsigned char)(c >> 16), (unsigned char)(c >> 8), (unsigned char)c };
        fwrite(rgb, 1, 3, fp);
      }
      fclose(fp);
    }
  }
}
static void super_gui_pull(void) {
  char buf[64];
  int x = 0, y = 0, down = 0;
  if (!super_provider_live()) return;
  if (super_provider_pump()) g_gui_quit = 1;
  super_provider_mouse(&x, &y, &down);
  g_gui_mx = x;
  g_gui_my = y;
  g_gui_down = down;
  while (super_provider_take_key(buf, (int)sizeof buf) > 0) super_gui_add_key(buf);
}
static int super_gui_open_provider(int w, int h, const char *title) {
  g_gui_quit = 0;
  super_gui_resize(w, h);
  if (!title || !title[0]) title = "Super";
  if (super_provider_live()) {
    g_gui_live = 1;
    return super_provider_open(w, h, title);
  }
  if (!super_gui_wants_window()) {
    if (super_gui_mode() == 0) super_gui_miss("no display, window not opened");
    return 0;
  }
  g_gui_live = super_provider_open(w, h, title);
  if (!g_gui_live) super_gui_miss("the system opened no window");
  return g_gui_live;
}
static SuperVal super_gui_window(int w, int h, const char *title) {
  int live = super_gui_open_provider(w, h, title);
  SuperObj *o = super_obj_alloc(4, 0, NULL);
  super_obj_put(o, SUP_LIT("width"), super_int(w));
  super_obj_put(o, SUP_LIT("height"), super_int(h));
  super_obj_put(o, SUP_LIT("title"), super_str(super_strdup(title)));
  super_obj_put(o, SUP_LIT("headless"), super_bool(live ? 0 : 1));
  return super_obj_val(o);
}
static SuperVal super_gui_poll(void) {
  super_gui_pull();
  SuperObj *o = super_obj_alloc(4, 0, NULL);
  super_obj_put(o, SUP_LIT("quit"), super_bool(g_gui_quit));
  SuperArr *keys = super_arr_alloc(0);
  super_obj_put(o, SUP_LIT("keys"), super_arr(keys));
  super_obj_put(o, SUP_LIT("mouse_x"), super_float((double)g_gui_mx));
  super_obj_put(o, SUP_LIT("mouse_y"), super_float((double)g_gui_my));
  return super_obj_val(o);
}

#if defined(_WIN32) || defined(__wasm__) || defined(__wasi__) || defined(SUPER_METAL)
static int g_term_raw = 0;
static char g_term_feed[4096];
static int g_term_fn = 0, g_term_fr = 0;
static char *g_term_written = 0;
static size_t g_term_wn = 0, g_term_wc = 0;
/* Input was fed by a test: output is captured instead of shown. */
static bool g_term_fed = false;
static int super_term_raw(int on) { (void)on; g_term_raw = 0; return 0; }
static void super_term_capture(const char *s, size_t n) {
  if (g_term_wn + n + 1 > g_term_wc) {
    size_t nc = g_term_wc ? g_term_wc * 2 : 256;
    while (nc < g_term_wn + n + 1) nc *= 2;
    char *p = (char *)realloc(g_term_written, nc);
    if (!p) return;
    g_term_written = p;
    g_term_wc = nc;
  }
  if (n) memcpy(g_term_written + g_term_wn, s, n);
  g_term_wn += n;
  g_term_written[g_term_wn] = 0;
}
static void super_term_reset(void) {
  g_term_wn = 0;
  if (g_term_written) g_term_written[0] = 0;
}
static SuperVal super_term_read(int64_t max) {
  (void)max;
  return super_str(SUP_LIT(""));
}
#else
static struct termios g_term_saved;
static int g_term_raw = 0, g_term_hook = 0;
static char g_term_feed[4096];
static int g_term_fn = 0, g_term_fr = 0;
static char *g_term_written = 0;
static size_t g_term_wn = 0, g_term_wc = 0;
/* Input was fed by a test: output is captured instead of shown. */
static bool g_term_fed = false;
static void super_term_restore(void) {
  if (g_term_raw) tcsetattr(STDIN_FILENO, TCSANOW, &g_term_saved);
  g_term_raw = 0;
}
static void super_term_on_signal(int sig) {
  super_term_restore();
  signal(sig, SIG_DFL);
  raise(sig);
}
static int super_term_raw(int on) {
  if (!isatty(STDIN_FILENO)) return 0;
  if (!g_term_hook) {
    atexit(super_term_restore);
    signal(SIGINT, super_term_on_signal);
    signal(SIGTERM, super_term_on_signal);
    g_term_hook = 1;
  }
  if (on) {
    if (g_term_raw) return 1;
    if (tcgetattr(STDIN_FILENO, &g_term_saved) != 0) return 0;
    struct termios t = g_term_saved;
    t.c_lflag &= ~(tcflag_t)(ICANON | ECHO | ISIG);
    t.c_cc[VMIN] = 0;
    t.c_cc[VTIME] = 0;
    if (tcsetattr(STDIN_FILENO, TCSANOW, &t) != 0) return 0;
    g_term_raw = 1;
    return 1;
  }
  super_term_restore();
  return 1;
}
static void super_term_capture(const char *s, size_t n) {
  if (g_term_wn + n + 1 > g_term_wc) {
    size_t nc = g_term_wc ? g_term_wc * 2 : 256;
    while (nc < g_term_wn + n + 1) nc *= 2;
    char *p = (char *)realloc(g_term_written, nc);
    if (!p) return;
    g_term_written = p;
    g_term_wc = nc;
  }
  if (n) memcpy(g_term_written + g_term_wn, s, n);
  g_term_wn += n;
  g_term_written[g_term_wn] = 0;
}
static void super_term_reset(void) {
  super_term_restore();
  g_term_fn = 0;
  g_term_fr = 0;
  g_term_wn = 0;
  if (g_term_written) g_term_written[0] = 0;
}
static SuperVal super_term_read(int64_t max) {
  if (max < 1) max = 1;
  if (max > 4096) max = 4096;
  char *out = (char *)malloc((size_t)max + 1);
  if (!out) return super_str(SUP_LIT(""));
  int got = 0;
  while (got < max && g_term_fr < g_term_fn) out[got++] = g_term_feed[g_term_fr++];
  if (g_term_fr >= g_term_fn) g_term_fr = g_term_fn = 0;
  if (got < max && g_term_raw) {
    struct pollfd pfd;
    pfd.fd = STDIN_FILENO;
    pfd.events = POLLIN;
    pfd.revents = 0;
    if (poll(&pfd, 1, 0) > 0) {
      char buf[256];
      ssize_t n = read(STDIN_FILENO, buf, sizeof buf);
      if (n > 0) {
        int i = 0;
        while (got < max && i < n) out[got++] = buf[i++];
        while (i < n && g_term_fn < (int)sizeof g_term_feed) g_term_feed[g_term_fn++] = buf[i++];
      }
    }
  }
  SuperVal v = super_str(sup_text(out, (size_t)got));
  free(out);
  return v;
}
#endif
/* String search helpers live in the unboxed prelude. */
static inline int64_t sup_str_find(const char *s, const char *nd, int64_t start);
static inline bool sup_str_match_at(const char *s, const char *nd, int64_t pos);
static inline int64_t sup_str_len(const char *s);
static inline int64_t sup_byte_len(const char *s);
static inline const char *sup_push_ascii(const char *s, int64_t code);
static inline const char *sup_push_i64(const char *s, int64_t v);
static inline int64_t sup_sb_new(int64_t cap0);
static inline int64_t sup_sb_stack(int64_t cap0);
static inline void sup_sb_litn(int64_t h, const char *s, size_t pn);
static inline void sup_sb_clear(int64_t h);
static inline void sup_sb_free(int64_t h);
static inline void sup_sb_cat(int64_t dst, int64_t src);
static inline const char *sup_sb_cstr(int64_t h);
static inline void sup_sb_lit(int64_t h, const char *s);
static inline void sup_sb_ascii(int64_t h, int64_t code);
static inline void sup_sb_i64(int64_t h, int64_t v);
static inline int64_t sup_sb_len(int64_t h);
static inline const char *sup_sb_finish(int64_t h);
static inline int64_t sup_byte_at(const char *s, int64_t i);
static inline const char *sup_byte_slice(const char *s, int64_t lo, int64_t hi);
static inline int64_t sup_byte_find(const char *s, const char *nd, int64_t from);
static inline int64_t sup_byte_find_limit(const char *s, const char *nd, int64_t from, int64_t limit);
static inline bool sup_byte_match_at(const char *s, const char *nd, int64_t pos);
static inline bool sup_byte_eq_range(const char *s, int64_t lo, int64_t hi, const char *t);
static inline bool sup_byte_eq_ranges(const char *a, int64_t alo, int64_t ahi,
                                      const char *b, int64_t blo, int64_t bhi);
/* SHA-256 / HMAC helpers live in the unboxed prelude. */
static inline const char *sup_sha256_hex(const char *s);
static void sup_sha256_part(const uint8_t *data, int64_t n, int64_t lo, int64_t hi, uint8_t out[32]);
static inline const char *sup_sha2_hex_of(const uint8_t *bytes, int64_t n);
static void sup_hmac_sha256(const uint8_t *key, size_t klen, const uint8_t *msg, size_t mlen, uint8_t mac[32]);
static bool sup_hex_is(const uint8_t *code, int64_t size, int64_t count, const char *text, int64_t at);
static bool sup_hmac_sha256_is(const uint8_t *key, int64_t kn, const char *msg, int64_t lo, int64_t hi,
                               int64_t count, const char *text, int64_t at);
static inline int64_t sup_crc32_sb(int64_t h);
/* `xs.group_by(key)`: elements per key text, keys in order of first appearance. */
static SuperVal super_group(SuperVal keys, SuperVal items) {
  SuperObj *o = super_obj_alloc(8, SUPER_IS_MAP, NULL);
  if (keys.tag != SUPER_TAG_ARR || items.tag != SUPER_TAG_ARR) return super_obj_val(o);
  const SuperArr *ks = keys.as.arr, *xs = items.as.arr;
  for (size_t i = 0; i < ks->len && i < xs->len; ++i) {
    SuperVal k = super_arr_at(ks, i), v = super_arr_at(xs, i);
    const char *text = k.tag == SUPER_TAG_STR ? sup_hold_text(k.as.s) : super_show_alloc(k, 0);
    int at = super_obj_find(o, text);
    if (at < 0) {
      super_obj_put(o, text, super_arr(super_arr_alloc(4)));
      at = (int)o->n - 1;
    } else sup_drop(text);
    super_arr_push(o->vals[at].as.arr, super_clone(v));
  }
  return super_obj_val(o);
}
static int64_t super_asserts_passed = 0, super_asserts_failed = 0;
static void super_assert_failed(const char *left, const char *right) {
  SUP_FAIL_TRY;
  fflush(stdout);
  fprintf(stderr, "error: assertion failed\n   left: %s\n  right: %s\n", left, right);
  if (super_test[0]) fprintf(stderr, "  in test \"%s\"\n", super_test);
  if (!getenv("SUPER_TEST_KEEP_GOING")) exit(1);
  ++super_asserts_failed;
}
[[maybe_unused]] static void super_assert_eq(SuperVal a, SuperVal b) {
  if (super_same_values(a, b, true)) { ++super_asserts_passed; return; }
  char *l = super_show_alloc(a, 1), *r = super_show_alloc(b, 1);
  super_assert_failed(l, r);
  sup_drop(l);
  sup_drop(r);
}
[[maybe_unused]] static int super_test_report(void) {
  printf("%lld assertion(s) passed", (long long)super_asserts_passed);
  if (super_asserts_failed) printf(", %lld failed", (long long)super_asserts_failed);
  printf("\n");
  return super_asserts_failed ? 1 : 0;
}

/* The bytes of a list of numbers, of binary data or of a text. A copy lives in the scratch list. */
static const uint8_t *super_payload(SuperVal v, size_t *n) {
  if (v.tag == SUPER_TAG_BYTES) { *n = v.as.arr->len; return v.as.arr->u8s; }
  const bool range = v.tag == SUPER_TAG_RANGE;
  if (v.tag != SUPER_TAG_ARR && !range) return sup_raw(super_peek(v), n);
  *n = range ? (size_t)super_range_len(v.as.range) : v.as.arr->len;
  uint8_t *o = (uint8_t *)sup_new(*n + 1);
  sup_scratch_add(o);
  for (size_t i = 0; i < *n; ++i)
    o[i] = (uint8_t)(range ? v.as.range->start + (int64_t)i : super_arr_i(v.as.arr, (int64_t)i));
  return o;
}
/* The same bytes as a list of numbers. */
static SuperVal super_byte_list(const uint8_t *bytes, size_t n) {
  SuperArr *out = super_arr_alloc_i64(n);
  for (size_t i = 0; i < n; ++i) out->i64s[i] = bytes[i];
  return super_arr(out);
}
/* CRC-32 of `n` more bytes; `crc` is what the bytes before them have left, 0xFFFFFFFF at first. */
#if defined(__PCLMUL__) && defined(__SSE4_1__)
#include <immintrin.h>
/* Folds 64 bytes at a time by multiplying without carry (Gopal and others, "Fast CRC Computation for
   Generic Polynomials Using PCLMULQDQ Instruction", 2009). `n` is a multiple of 16, at least 64. */
static uint32_t sup_crc32_folded(uint32_t crc, const uint8_t *p, size_t n) {
#define SUP_LOAD(at) _mm_loadu_si128((const __m128i *)(p + (at)))
#define SUP_FOLD(x, k, next) \
  _mm_xor_si128(_mm_xor_si128(_mm_clmulepi64_si128(x, k, 0x00), _mm_clmulepi64_si128(x, k, 0x11)), next)
  const __m128i by64 = _mm_set_epi64x(0x01c6e41596, 0x0154442bd4);
  const __m128i by16 = _mm_set_epi64x(0x00ccaa009e, 0x01751997d0);
  const __m128i low = _mm_setr_epi32(-1, 0, -1, 0);
  __m128i a = _mm_xor_si128(SUP_LOAD(0), _mm_cvtsi32_si128((int)crc));
  __m128i b = SUP_LOAD(16), c = SUP_LOAD(32), d = SUP_LOAD(48);
  for (p += 64, n -= 64; n >= 64; p += 64, n -= 64) {
    a = SUP_FOLD(a, by64, SUP_LOAD(0));
    b = SUP_FOLD(b, by64, SUP_LOAD(16));
    c = SUP_FOLD(c, by64, SUP_LOAD(32));
    d = SUP_FOLD(d, by64, SUP_LOAD(48));
  }
  a = SUP_FOLD(a, by16, b);
  a = SUP_FOLD(a, by16, c);
  a = SUP_FOLD(a, by16, d);
  for (; n >= 16; p += 16, n -= 16) a = SUP_FOLD(a, by16, SUP_LOAD(0));
#undef SUP_FOLD
#undef SUP_LOAD
  a = _mm_xor_si128(_mm_srli_si128(a, 8), _mm_clmulepi64_si128(a, by16, 0x10));
  a = _mm_xor_si128(_mm_srli_si128(a, 4),
                    _mm_clmulepi64_si128(_mm_and_si128(a, low), _mm_set_epi64x(0, 0x0163cd6124), 0x00));
  const __m128i divisor = _mm_set_epi64x(0x01f7011641, 0x01db710641);
  b = _mm_and_si128(_mm_clmulepi64_si128(_mm_and_si128(a, low), divisor, 0x10), low);
  a = _mm_xor_si128(a, _mm_clmulepi64_si128(b, divisor, 0x00));
  return (uint32_t)_mm_extract_epi32(a, 1);
}
#endif
static uint32_t sup_crc32_more(uint32_t crc, const uint8_t *p, size_t n) {
#if defined(__PCLMUL__) && defined(__SSE4_1__)
  if (n >= 64) {
    size_t most = n & ~(size_t)15;
    crc = sup_crc32_folded(crc, p, most);
    p += most;
    n -= most;
  }
#endif
  /* table[k][b] is the remainder of the byte b with k zero bytes after it. */
  static uint32_t table[8][256];
  static bool ready;
  if (!__atomic_load_n(&ready, __ATOMIC_ACQUIRE)) {
    for (uint32_t i = 0; i < 256; i++) {
      uint32_t c = i;
      for (int k = 0; k < 8; k++) c = c & 1 ? 0xEDB88320u ^ (c >> 1) : c >> 1;
      table[0][i] = c;
    }
    for (int k = 1; k < 8; k++)
      for (int i = 0; i < 256; i++) table[k][i] = (table[k - 1][i] >> 8) ^ table[0][table[k - 1][i] & 255];
    __atomic_store_n(&ready, true, __ATOMIC_RELEASE);
  }
  for (; n >= 8; p += 8, n -= 8) {
    crc ^= (uint32_t)p[0] | (uint32_t)p[1] << 8 | (uint32_t)p[2] << 16 | (uint32_t)p[3] << 24;
    crc = table[7][crc & 255] ^ table[6][(crc >> 8) & 255] ^ table[5][(crc >> 16) & 255] ^ table[4][crc >> 24] ^
          table[3][p[4]] ^ table[2][p[5]] ^ table[1][p[6]] ^ table[0][p[7]];
  }
  for (; n > 0; p++, n--) crc = (crc >> 8) ^ table[0][(crc ^ *p) & 255];
  return crc;
}
static int64_t sup_crc32_raw(const uint8_t *p, size_t n) {
  return (int64_t)~sup_crc32_more(~0u, p, n);
}
static double sup_powi(double x, int64_t n) {
  bool inverse = n < 0;
  double r = 1.0;
  for (;;) {
    if (n & 1) r *= x;
    n /= 2;
    if (n == 0) break;
    x *= x;
  }
  return inverse ? 1.0 / r : r;
}
static double super_round(double v, int64_t places) {
  double f = sup_powi(10.0, (int32_t)places);
  return round(v * f) / f;
}
static SuperVal super_slice(SuperVal v, int64_t lo, int64_t hi) {
  if (lo < 0) lo = 0;
  if (hi < 0) hi = 0;
  if (v.tag == SUPER_TAG_ARR || v.tag == SUPER_TAG_BYTES) {
    int64_t n = (int64_t)v.as.arr->len;
    if (lo > n) lo = n;
    if (hi > n) hi = n;
    return super_arr(super_arr_copy(v.as.arr, (size_t)lo, hi > lo ? (size_t)(hi - lo) : 0, 0));
  }
  if (v.tag == SUPER_TAG_RANGE) return super_range_part(v, lo, hi);
  if (v.tag != SUPER_TAG_STR) sup_panicf("", "cannot take a part of %s", super_kind(v));
  return super_str(sup_str_slice(v.as.s, lo, hi));
}
static SuperVal super_pack(int n, SuperArr **parts) {
  SuperArr *p = super_arr_alloc((size_t)n);
  for (int i = 0; i < n; ++i) super_arr_push(p, super_arr(parts[i]));
  return super_arr(p);
}
/* The array argument `v` for a change, taken over; NULL when it is not an array. */
static inline SuperArr *super_arr_change(SuperVal v) {
  return (v.tag == SUPER_TAG_ARR || v.tag == SUPER_TAG_BYTES) && v.as.arr ? super_arr_own(v.as.arr) : nullptr;
}
static inline SuperArr *super_arr_arg(SuperVal v) {
  return v.tag == SUPER_TAG_ARR || v.tag == SUPER_TAG_BYTES ? v.as.arr : nullptr;
}
static int64_t *super_scratch(int64_t n) {
  int64_t *p = (int64_t *)calloc(n > 0 ? (size_t)n : 1, sizeof(int64_t));
  if (!p) sup_oom();
  return p;
}

#ifdef SUPER_RT
static bool sup_rt_owns(const char *name);
static SuperVal super_rt_host(const char *name, SuperVal *args, int nargs);
#endif
/* `v` reaches a place declared as `tag`; for a struct, `name` is its type. Mirrors `Op::Hold`.
   The value stays with the caller; only a number can come back as another value. */
[[noreturn, gnu::cold, gnu::noinline]] static void sup_not_held(SuperVal v, const char *want) {
  bool named = v.tag == SUPER_TAG_OBJ && v.as.obj && v.as.obj->name;
  sup_panicf("", "expected `%s`, found `%s`", want, named ? v.as.obj->name : super_kind(v));
}
static inline SuperVal super_hold(SuperVal v, SuperTag tag, const char *name, const char *want, bool absent) {
  bool obj = v.tag == SUPER_TAG_OBJ && v.as.obj;
  if (v.tag == tag && !name) return v;
  if (v.tag == SUPER_TAG_INT && tag == SUPER_TAG_FLOAT) return super_float((double)v.as.i);
  if (name && obj && v.as.obj->name && strcmp(v.as.obj->name, name) == 0) return v;
  /* A case without payload stands for its position. */
  if (tag == SUPER_TAG_INT && obj && v.as.obj->is_map == SUPER_IS_SUM && v.as.obj->n == 0)
    return super_int(v.as.obj->tag);
  if (absent && super_is_absent(v)) return v;
  sup_not_held(v, want);
}

/* Numbers of fewer bits, by their sign in a shape; see `Num`. */
#define SUP_NUMS(X) X('c', "i8", int8_t, INT8_MIN, INT8_MAX) X('h', "i16", int16_t, INT16_MIN, INT16_MAX) \
  X('w', "i32", int32_t, INT32_MIN, INT32_MAX) X('C', "u8", uint8_t, 0, UINT8_MAX)                       \
  X('H', "u16", uint16_t, 0, UINT16_MAX) X('W', "u32", uint32_t, 0, UINT32_MAX)
static inline bool sup_num_has(char sign, int64_t n) {
#define SUP_HAS(sign, name, type, low, high) case sign: return n >= (int64_t)(low) && n <= (int64_t)(high);
  switch (sign) {
    SUP_NUMS(SUP_HAS)
    default: return true;
  }
#undef SUP_HAS
}
static inline const char *sup_num_name(char sign) {
#define SUP_NAME(sign, name, type, low, high) case sign: return name;
  switch (sign) {
    SUP_NUMS(SUP_NAME)
    default: return "f32";
  }
#undef SUP_NAME
}
static inline bool sup_is_num(char sign) { return sign && strchr("chwCHWg", sign); }
[[noreturn, gnu::cold, gnu::noinline]] static void sup_too_large(char sign, int64_t n) {
  sup_panicf("", "expected `%s`, found `%lld`", sup_num_name(sign), (long long)n);
}
[[noreturn, gnu::cold, gnu::noinline]] static void sup_misfit(char sign, int64_t v) { sup_too_large(sign, v); }
[[noreturn, gnu::cold, gnu::noinline]] static void sup_misfit_in(const char *list, int64_t v) {
  sup_panicf("", "expected `%s`, but it holds `%lld`", list, (long long)v);
}
static void sup_not_a_byte(SuperVal v) {
  if (v.tag == SUPER_TAG_INT) sup_too_large('C', v.as.i);
  sup_not_held(v, "u8");
}
/* `Op::Hold` for a number of fewer bits. */
static inline SuperVal super_hold_num(SuperVal v, char sign, bool absent) {
  if (v.tag == SUPER_TAG_OBJ && v.as.obj && v.as.obj->is_map == SUPER_IS_SUM && v.as.obj->n == 0)
    v = super_int(v.as.obj->tag);
  if (sign == 'g' && v.tag == SUPER_TAG_INT) return super_float((double)(float)v.as.i);
  if (sign == 'g' && v.tag == SUPER_TAG_FLOAT) return super_float((double)(float)v.as.f);
  if (sign != 'g' && v.tag == SUPER_TAG_INT) {
    if (sup_num_has(sign, v.as.i)) return v;
    sup_too_large(sign, v.as.i);
  }
  if (absent && super_is_absent(v)) return v;
  sup_not_held(v, sup_num_name(sign));
}

/* Is `v` a value of the struct or enum called `owner`? */
static inline SuperVal super_is_a(SuperVal v, SuperVal owner) {
  /* `stdlib/core/list.sr` */
  if (owner.tag == SUPER_TAG_STR && strcmp(owner.as.s, "__Array") == 0) return super_bool(super_is_list(v));
  if (owner.tag == SUPER_TAG_STR && strcmp(owner.as.s, "__Map") == 0)
    return super_bool(v.tag == SUPER_TAG_OBJ && v.as.obj && !v.as.obj->name);
  return super_bool(v.tag == SUPER_TAG_OBJ && owner.tag == SUPER_TAG_STR && v.as.obj->name
                    && strcmp(v.as.obj->name, owner.as.s) == 0);
}

/* --- lists and maps with elements of a declared type; see `shapes.rs` --- */
static char super_shape_leaf(const char *shape) {
  while (*shape == '?') ++shape;
  return *shape ? *shape : '*';
}
/* Is the type of `o` the one that ends `shape`? */
static bool super_shape_names(const SuperObj *o, const char *name) {
  const size_t n = o->name ? strlen(o->name) : 0;
  return n && strncmp(o->name, name, n) == 0 && (!name[n] || name[n] == '\t');
}
/* 0: `v` does not fit, because of `*bad`. 1: it fits. 2: it fits once numbers are converted. */
static int super_shape_test(SuperVal v, const char *shape, SuperVal *bad) {
  *bad = v;
  const bool obj = v.tag == SUPER_TAG_OBJ && v.as.obj;
  if (sup_is_num(*shape)) {
    if (obj && v.as.obj->is_map == SUPER_IS_SUM && !v.as.obj->n) return 2;
    if (*shape == 'g') return v.tag == SUPER_TAG_FLOAT || v.tag == SUPER_TAG_INT ? 2 : 0;
    return v.tag == SUPER_TAG_INT && sup_num_has(*shape, v.as.i);
  }
  switch (*shape) {
    case '?': return super_is_absent(v) ? 1 : super_shape_test(v, shape + 1, bad);
    case 'i': return v.tag == SUPER_TAG_INT ? 1 : obj && v.as.obj->is_map == SUPER_IS_SUM && !v.as.obj->n ? 2 : 0;
    case 'f': return v.tag == SUPER_TAG_FLOAT ? 1 : v.tag == SUPER_TAG_INT ? 2 : 0;
    case 'b': return v.tag == SUPER_TAG_BOOL;
    case 's': return v.tag == SUPER_TAG_STR;
    case 'n': return obj && super_shape_names(v.as.obj, shape + 1);
    case '[':
    case '{': break;
    default: return 1;
  }
  const char *inner = shape + 1;
  const char leaf = super_shape_leaf(inner);
  size_t n;
  const SuperVal *parts;
  if (*shape == '{') {
    if (!obj || v.as.obj->name) return 0;
    n = v.as.obj->n;
    parts = v.as.obj->vals;
  } else {
    if (v.tag == SUPER_TAG_BYTES && *inner != '*') {
      /* Binary data becomes a list, which numbers of any size fit in. */
      if (leaf != 'i' && leaf != 'f' && !sup_is_num(leaf)) return 0;
      for (size_t i = 0; leaf == 'c' && i < v.as.arr->len; ++i) {
        *bad = super_int(v.as.arr->u8s[i]);
        if (bad->as.i > INT8_MAX) return 0;
      }
      return 2;
    }
    if (v.tag == SUPER_TAG_BYTES) return 1;
    if (!super_is_list(v)) return 0;
    if (!super_list_len(v)) return 1;
    if (v.tag == SUPER_TAG_RANGE || v.as.arr->kind > 1) {
      if (leaf == 'f' || leaf == 'g') return 2;
      if (!sup_is_num(leaf)) return leaf == 'i' || leaf == '*';
      n = super_list_len(v);
      for (size_t i = 0; i < n; ++i) {
        *bad = super_list_at(v, i);
        if (!sup_num_has(leaf, bad->as.i)) return 0;
      }
      return 1;
    }
    if (v.as.arr->kind == 1) return leaf == 'g' ? 2 : leaf == 'f' || leaf == '*';
    n = v.as.arr->len;
    parts = v.as.arr->items;
  }
  int all = 1;
  if (*inner == '*') return all;
  for (size_t i = 0; i < n; ++i) {
    int one = super_shape_test(parts[i], inner, bad);
    if (!one) return 0;
    if (one > all) all = one;
  }
  return all;
}
/* `v`, which passed the test, with every number as the shape says. Takes `v` over. */
static SuperVal super_shape_make(SuperVal v, const char *shape) {
  const char *inner = shape + 1;
  if (*shape == '?') return super_is_absent(v) ? v : super_shape_make(v, inner);
  if ((*shape == 'i' || sup_is_num(*shape)) && v.tag == SUPER_TAG_OBJ) {
    int64_t tag = v.as.obj->tag;
    super_drop(v);
    return super_int(tag);
  }
  if (*shape == 'f' && v.tag == SUPER_TAG_INT) return super_float((double)v.as.i);
  if (*shape == 'g') return super_hold_num(v, 'g', false);
  if (*shape == '[' && (super_is_list(v) || v.tag == SUPER_TAG_BYTES)) {
    size_t n = super_list_len(v);
    const bool floats = *inner == 'f' || *inner == 'g';
    SuperArr *out = floats ? super_arr_alloc_f64(n) : super_arr_alloc(n);
    out->soft = floats;
    if (!floats) out->len = 0;
    for (size_t i = 0; i < n; ++i) {
      SuperVal part = super_shape_make(super_clone(super_list_at(v, i)), inner);
      if (floats) out->f64s[i] = part.as.f;
      else super_arr_push(out, part);
    }
    super_drop(v);
    return super_arr(out);
  }
  if (*shape == '{' && v.tag == SUPER_TAG_OBJ) {
    SuperObj *o = super_obj_own(v.as.obj);
    for (uint32_t i = 0; i < o->n; ++i) o->vals[i] = super_shape_make(o->vals[i], inner);
    return super_obj_val(o);
  }
  return v;
}
/* The shape and `want` end like a line of [`super_held_in`], or where the text does. Takes `v`
   over. */
static SuperVal super_fits(SuperVal v, const char *shape, const char *want) {
  SuperVal bad;
  const int fits = super_shape_test(v, shape, &bad);
  if (fits == 2) return super_shape_make(v, shape);
  if (fits) return v;
  const bool named = bad.tag == SUPER_TAG_OBJ && bad.as.obj && bad.as.obj->name;
  const bool whole = !strchr("[{", shape[strspn(shape, "?")]) || (bad.tag == v.tag && bad.as.obj == v.as.obj);
  const int n = (int)strcspn(want, "\n");
  if (bad.tag == SUPER_TAG_INT && sup_is_num(shape[strspn(shape, "?[{")]))
    sup_panicf("", "expected `%.*s`, %s `%lld`", n, want, whole ? "found" : "but it holds", (long long)bad.as.i);
  sup_panicf("", "expected `%.*s`, %s `%s`", n, want, whole ? "found" : "but it holds",
             named ? bad.as.obj->name : super_kind(bad));
}

/* What fits in a field of `holder`. `all` has a line for each type that declares the field: its name,
   or `Type.Case`, the shape and what to call it. If it starts with `.field`, a type that is not among
   them has no such field. Takes `v` over. */
static SuperVal super_held_in(SuperVal v, SuperVal holder, const char *all) {
  if (holder.tag != SUPER_TAG_OBJ || !holder.as.obj || !holder.as.obj->name) return v;
  const SuperObj *o = holder.as.obj;
  const size_t n = strlen(o->name);
  for (const char *line = *all == '.' ? strchr(all, '\n') + 1 : all; *line; line = strchr(line, '\n') + 1) {
    const char *shape = strchr(line, '\t') + 1;
    if (strncmp(line, o->name, n) != 0) continue;
    if (line[n] == '.') {
      const size_t more = (size_t)(shape - line) - n - 2;
      if (o->is_map != SUPER_IS_SUM || strlen(o->variant) != more || strncmp(line + n + 1, o->variant, more)) continue;
    } else if (line[n] != '\t') {
      continue;
    }
    return *shape == '*' ? v : super_fits(v, shape, strchr(shape, '\t') + 1);
  }
  if (*all == '.') sup_panicf("", "a `%s` has no field `%.*s`", o->name, (int)strcspn(all + 1, "\n"), all + 1);
  return v;
}

/* --- what `stdlib/core/own.sr` asks about values; see `own.rs` --- */
static const char *super_type_name(SuperVal v) {
  return v.tag == SUPER_TAG_OBJ && v.as.obj ? v.as.obj->name : NULL;
}
/* 2 if the type of `v` is one of `types` (`|A|B|`), 1 if a part of it has such a type. */
static bool super_type_among(SuperVal v, const char *types) {
  const char *name = super_type_name(v);
  size_t n = name ? strlen(name) : 0;
  for (const char *at = types; n && (at = strstr(at, name)); at += n)
    if (at > types && at[-1] == '|' && at[n] == '|') return true;
  return false;
}
static int super_holds(SuperVal v, const char *types) {
  if (!*types) return 0;
  if (super_type_among(v, types)) return 2;
  SupPairs todo;
  todo.at = nullptr;
  todo.n = todo.cap = 0;
  sup_pairs_add(&todo, v, v);
  int found = 0;
  while (!found && todo.n) {
    v = todo.at[--todo.n].a;
    found = super_type_among(v, types);
    size_t n = v.tag == SUPER_TAG_OBJ && v.as.obj ? v.as.obj->n
             : v.tag == SUPER_TAG_ARR && v.as.arr->kind == 0 ? v.as.arr->len : 0;
    for (size_t i = 0; i < n; ++i) {
      SuperVal part = v.tag == SUPER_TAG_OBJ ? v.as.obj->vals[i] : v.as.arr->items[i];
      if (part.tag == SUPER_TAG_OBJ || part.tag == SUPER_TAG_ARR) sup_pairs_add(&todo, part, part);
    }
  }
  sup_pairs_end(&todo);
  return found;
}
/* The parts of `v`, or their names; fields in the order of their names. */
static SuperVal super_parts(SuperVal v, bool names) {
  SuperArr *out = super_arr_alloc(0);
  if (super_is_list(v) && !names)
    for (size_t i = 0; i < super_list_len(v); ++i) super_arr_push(out, super_clone(super_list_at(v, i)));
  if (v.tag == SUPER_TAG_OBJ && v.as.obj) {
    const SuperObj *o = v.as.obj;
    SupField few[SUP_FEW_FIELDS], *order = super_obj_order(o, few);
    for (uint32_t i = 0; i < o->n; ++i)
      super_arr_push(out, names ? super_str(sup_hold_text(order[i].key)) : super_clone(o->vals[order[i].at]));
    super_obj_order_done(order, few);
  }
  return super_arr(out);
}
/* What stands around the parts in the text of `v`. */
static SuperVal super_brackets(SuperVal v) {
  SupBuf b;
  sup_buf_init(&b);
  sup_buf_reserve(&b, 0);
  b.data[0] = 0;
  const char *close = SUP_LIT("");
  if (super_is_list(v)) {
    sup_buf_char(&b, '[');
    close = SUP_LIT("]");
  } else if (v.tag == SUPER_TAG_OBJ && v.as.obj) {
    const SuperObj *o = v.as.obj;
    if (o->is_map != SUPER_IS_MAP && o->name) sup_buf_name(&b, o->name);
    if (o->is_map == SUPER_IS_SUM) {
      sup_buf_char(&b, '.');
      sup_buf_push(&b, o->variant);
    }
    sup_buf_char(&b, '{');
    close = SUP_LIT("}");
  }
  SuperVal both[2] = {super_str(b.data), super_str(close)};
  return super_arr_lit(both, 2);
}
/* Do both have the same type, and parts of the same number and names? */
static bool super_alike(SuperVal a, SuperVal b) {
  if (super_is_list(a) && super_is_list(b)) return super_list_len(a) == super_list_len(b);
  if (a.tag != b.tag) return false;
  if (a.tag != SUPER_TAG_OBJ || !a.as.obj || !b.as.obj) return false;
  const SuperObj *x = a.as.obj, *y = b.as.obj;
  if (x->n != y->n || (x->is_map == SUPER_IS_SUM) != (y->is_map == SUPER_IS_SUM)) return false;
  if (x->is_map == SUPER_IS_SUM && x->tag != y->tag) return false;
  if (!x->name != !y->name || (x->name && strcmp(x->name, y->name) != 0)) return false;
  for (uint32_t i = 0; i < x->n; ++i)
    if (super_obj_find((SuperObj *)y, x->keys[i]) < 0) return false;
  return true;
}
static bool super_all_plain(const SuperVal *args, int nargs) {
  for (int i = 0; i < nargs; ++i)
    if (args[i].tag == SUPER_TAG_ARR || args[i].tag == SUPER_TAG_OBJ) return false;
  return true;
}

/* Borrows the arguments. A function that changes or returns one takes it out of `args`. */
/* --- memory at an address ---
   std.sys.mem describes it; crates/super-host/src/host_sys/mem.rs does the same for the VM. */
#if UINTPTR_MAX > UINT32_MAX
#define SUPER_MEM_LONGEST (INT64_C(1) << 32)
#else
#define SUPER_MEM_LONGEST INT64_C(0x7fffffdf)
#endif
/* Zeros at a multiple of 16, or null. Where addresses have 32 bits, `calloc` only gives multiples of
   8, and the block that it gave is noted in front. */
static void *super_mem_block(size_t size) {
#if UINTPTR_MAX > UINT32_MAX
  return calloc(size / 16 + 1, 16);
#else
  char *block = calloc(size / 16 + 2, 16);
  if (!block) return nullptr;
  void **at = (void **)(((uintptr_t)block + 16) & ~(uintptr_t)15);
  at[-1] = block;
  return at;
#endif
}
static void super_mem_release(void *at) {
#if UINTPTR_MAX > UINT32_MAX
  free(at);
#else
  if (at) free(((void **)at)[-1]);
#endif
}
/* Without an operating system the first page is like any other. */
#if defined(SUPER_NO_OS)
#define SUPER_MEM_FIRST 0
#else
#define SUPER_MEM_FIRST 4096
#endif
[[gnu::format(printf, 1, 2)]] static SuperVal super_mem_error(const char *fmt, ...) {
  char why[96];
  va_list ap;
  va_start(ap, fmt);
  int n = vsnprintf(why, sizeof why, fmt, ap);
  va_end(ap);
  return super_err(sup_text(why, n < 0 ? 0 : (size_t)n < sizeof why ? (size_t)n : sizeof why - 1));
}
static SuperVal super_mem_no_length(int64_t n) { return super_mem_error("mem: %lld is no length", (long long)n); }
/* Null, or why `n` bytes from `at` cannot be memory. */
static SuperVal super_mem_range(int64_t at, int64_t n) {
  if (n < 0 || n > SUPER_MEM_LONGEST) return super_mem_no_length(n);
  if ((at >= 0 && at < SUPER_MEM_FIRST) || (uint64_t)at > UINTPTR_MAX) {
    return super_mem_error("mem: 0x%llx is no address", (unsigned long long)at);
  }
  if ((uint64_t)n > UINTPTR_MAX - (uint64_t)at) {
    return super_mem_error("mem: %lld bytes at 0x%llx pass the end of the memory", (long long)n, (unsigned long long)at);
  }
  return SUPER_NULL;
}
/* `i8` to `f64` as its size, with 16 for a sign and 32 for a floating point number; 0 for others. */
static unsigned super_mem_kind(const char *kind) {
  static const struct { char name[4]; uint8_t is; } kinds[] = {
    { "i8", 1 | 16 }, { "u8", 1 }, { "i16", 2 | 16 }, { "u16", 2 }, { "i32", 4 | 16 }, { "u32", 4 },
    { "i64", 8 | 16 }, { "u64", 8 | 16 }, { "f32", 4 | 32 }, { "f64", 8 | 32 },
  };
  for (size_t i = 0; i < sizeof kinds / sizeof *kinds; ++i) if (strcmp(kinds[i].name, kind) == 0) return kinds[i].is;
  return 0;
}
static SuperVal super_mem_place(int64_t at, const char *kind, unsigned *is) {
  *is = super_mem_kind(kind);
  if (!*is) return super_mem_error("mem: `%s` is no kind of number", kind);
  SuperVal bad = super_mem_range(at, *is & 15);
  if (bad.tag == SUPER_TAG_ERR) return bad;
  if (at % (*is & 15) != 0) return super_mem_error("mem: 0x%llx is not a multiple of %u", (unsigned long long)at, *is & 15);
  return SUPER_NULL;
}
static SuperVal super_mem_load(int64_t at, const char *kind) {
  unsigned is;
  SuperVal bad = super_mem_place(at, kind, &is);
  if (bad.tag == SUPER_TAG_ERR) return bad;
  uintptr_t p = (uintptr_t)at;
  switch (is) {
    case 1: return super_int(*(volatile const uint8_t *)p);
    case 1 | 16: return super_int(*(volatile const int8_t *)p);
    case 2: return super_int(*(volatile const uint16_t *)p);
    case 2 | 16: return super_int(*(volatile const int16_t *)p);
    case 4: return super_int(*(volatile const uint32_t *)p);
    case 4 | 16: return super_int(*(volatile const int32_t *)p);
    case 4 | 32: return super_float(*(volatile const float *)p);
    case 8 | 32: return super_float(*(volatile const double *)p);
    default: return super_int(*(volatile const int64_t *)p);
  }
}
static SuperVal super_mem_store(int64_t at, const char *kind, SuperVal v) {
  unsigned is;
  SuperVal bad = super_mem_place(at, kind, &is);
  if (bad.tag == SUPER_TAG_ERR) return bad;
  uintptr_t p = (uintptr_t)at;
  switch (is) {
    case 1: case 1 | 16: *(volatile uint8_t *)p = (uint8_t)super_as_i(v); break;
    case 2: case 2 | 16: *(volatile uint16_t *)p = (uint16_t)super_as_i(v); break;
    case 4: case 4 | 16: *(volatile uint32_t *)p = (uint32_t)super_as_i(v); break;
    case 4 | 32: *(volatile float *)p = (float)super_as_f(v); break;
    case 8 | 32: *(volatile double *)p = super_as_f(v); break;
    default: *(volatile int64_t *)p = super_as_i(v);
  }
  return super_bool(1);
}
/* The emitter writes a number for each `IS("name")`, and at every call: see `HOST_NUMBERS`.
   `SUP_HOST_7` says whether the program calls number 7: see `used_hosts`. */
#define IS(n) (SUP_HOST_##n && id == (n))
static SuperVal super_host_call(int id, const char *restrict name, SuperVal *restrict args, int nargs) {
#define ARG(i) (nargs > (i) ? args[i] : SUPER_NULL)
#define I(i) super_as_i(ARG(i))
#define F(i) super_as_f(ARG(i))
#define S(i) super_peek(ARG(i))
#define TAKE(i) (nargs > (i) ? super_take(&args[i]) : SUPER_NULL)
#define A(i) super_arr_arg(ARG(i))
#ifdef SUPER_RT
  if (sup_rt_owns(name)) return super_rt_host(name, args, nargs);
#endif
  if (IS("__is_err")) return super_bool(ARG(0).tag == SUPER_TAG_ERR);
  if (IS("__err_text")) return super_str(ARG(0).tag == SUPER_TAG_ERR || ARG(0).tag == SUPER_TAG_STR ? sup_hold_text(args[0].as.s) : SUP_LIT(""));
  if (IS("display") || IS("to_str")) return super_str(super_show_alloc(ARG(0), 0));
  if (IS("debug")) return super_str(super_show_alloc(ARG(0), 1));
  if (IS("hash")) {
    char *s = super_show_alloc(ARG(0), 0);
    int64_t h = super_hash_text(s);
    sup_drop(s);
    return super_int(h);
  }
  if (IS("clone")) return super_clone(ARG(0));
  if (IS("eq")) return super_eq(ARG(0), ARG(1));
  if (IS("cmp")) {
    int c = super_order(ARG(0), ARG(1));
    if (c == SUP_NO_ORDER) sup_no_order(ARG(0), "with", ARG(1));
    return super_int(c == SUP_NAN ? 0 : c);
  }
  if (IS("round")) return super_float(super_round(F(0), I(1)));
  if (IS("__group")) return super_group(ARG(0), ARG(1));
  if (IS("__slice")) {
    const char *bounds = "the bounds of a slice are integers";
    int64_t lo = super_position(bounds, ARG(1));
    return super_slice(ARG(0), lo, super_position(bounds, ARG(2)));
  }
  if (IS("__kind")) return super_str(super_kind(ARG(0)));
  if (IS("__is_a")) return super_is_a(ARG(0), ARG(1));
  if (IS("__fits")) return super_fits(TAKE(0), S(1), S(2));
  if (IS("__held_in")) return super_held_in(TAKE(0), ARG(1), S(2));
  if (IS("__plain")) return super_bool(super_all_plain(args, nargs));
  if (IS("__bare")) return super_bool(!super_type_name(ARG(0)));
  if (IS("__of_type")) return super_bool(super_type_among(ARG(0), S(1)));
  if (IS("__holds")) return super_int(super_holds(ARG(0), S(1)));
  if (IS("__type")) {
    const char *of = super_type_name(ARG(0));
    return super_str(of ? sup_text(of, strlen(of)) : SUP_LIT(""));
  }
  if (IS("__alike")) return super_bool(super_alike(ARG(0), ARG(1)));
  if (IS("__parts") || IS("__names")) return super_parts(ARG(0), IS("__names"));
  if (IS("__brackets")) return super_brackets(ARG(0));
  if (IS("__written")) return super_str(super_show_alloc(ARG(0), 1));
  if (IS("__equal")) return super_bool(super_same_values(ARG(0), ARG(1), ARG(2).as.b));
  if (IS("__order")) {
    int c = super_order(ARG(0), ARG(1));
    if (c == SUP_NO_ORDER) sup_no_order(ARG(0), "with", ARG(1));
    return super_int(c == SUP_NAN ? 0 : c);
  }
  if (IS("__uncaught")) sup_stop("", S(0));
  if (IS("__differ")) { super_assert_failed(S(0), S(1)); return SUPER_NULL; }
  if (IS("__len") || IS("len") || IS("sys_arr_len")) return super_int(super_len(ARG(0)));
  if (IS("__field_len")) {
    int own = ARG(0).tag == SUPER_TAG_OBJ && ARG(0).as.obj ? super_obj_find(ARG(0).as.obj, "len") : -1;
    if (own >= 0) return super_clone(ARG(0).as.obj->vals[own]);
    return super_int(super_len(ARG(0)));
  }
  if (IS("__to_int") || IS("__to_float")) {
    SuperVal n = ARG(0);
    if (n.tag != SUPER_TAG_INT && n.tag != SUPER_TAG_FLOAT && n.tag != SUPER_TAG_BOOL)
      sup_panicf("", "no method `%s` on %s", name + 2, super_kind(n));
    if (IS("__to_float")) return super_float(super_as_f(n));
    return super_int(n.tag == SUPER_TAG_INT ? n.as.i : super_f_to_i(super_as_f(n)));
  }
  if (IS("__abs") || IS("abs")) {
    if (ARG(0).tag == SUPER_TAG_FLOAT) return super_float(fabs(args[0].as.f));
    if (ARG(0).tag == SUPER_TAG_DUR) {
      int64_t ns = args[0].as.i;
      return super_duration(ns < 0 ? (int64_t)(0 - (uint64_t)ns) : ns);
    }
    int64_t v = I(0);
    return super_int(v < 0 ? (int64_t)(0 - (uint64_t)v) : v);
  }

  /* --- process --- */
  if (IS("sys_args")) {
    SuperArr *a = super_arr_alloc((size_t)super_argc);
    for (int i = 0; i < super_argc; i++) super_arr_push(a, super_str(sup_text(super_argv[i], strlen(super_argv[i]))));
    return super_arr(a);
  }
  if (IS("sys_env_get")) {
    const char *v = getenv(S(0));
    return v ? super_str(sup_text(v, strlen(v))) : SUPER_NULL;
  }
  if (IS("sys_env_set")) {
    const char *k = S(0), *v = S(1);
    // `setenv` refuses an empty name and one with `=`, but would cut the text at a NUL.
    int whole = strlen(k) == (size_t)sup_byte_len(k) && strlen(v) == (size_t)sup_byte_len(v);
    return super_bool(whole && setenv(k, v, 1) == 0);
  }

  /* --- arrays and bytes --- */
  if (IS("sys_arr_new")) {
    int64_t n = sup_new_len(I(0));
    SuperVal fill = nargs > 1 ? args[1] : super_int(0);
    if (fill.tag == SUPER_TAG_FLOAT) {
      SuperArr *a = super_arr_alloc_f64((size_t)n);
      if (fill.as.f != 0.0 || signbit(fill.as.f)) for (size_t i = 0; i < a->len; i++) a->f64s[i] = fill.as.f;
      return super_arr(a);
    }
    if (fill.tag == SUPER_TAG_INT) {
      SuperArr *a = super_arr_alloc_i64((size_t)n);
      if (fill.as.i != 0) for (size_t i = 0; i < a->len; i++) a->i64s[i] = fill.as.i;
      return super_arr(a);
    }
    SuperArr *a = super_arr_alloc((size_t)n);
    for (int64_t i = 0; i < n; i++) a->items[i] = super_clone(fill);
    a->len = (size_t)n;
    return super_arr(a);
  }
  if (IS("sys_bytes_new")) {
    int64_t n = I(0);
    return super_bytes(nullptr, n > (1 << 28) ? (1 << 28) : n);
  }
  if (IS("sys_arr_push")) return super_push(TAKE(0), TAKE(1));
  if (IS("sys_arr_set")) return super_arr_put(TAKE(0), ARG(1), TAKE(2));
  if (IS("sys_arr_pop")) {
    args[0] = super_spelled(args[0]);
    if (ARG(0).tag != SUPER_TAG_ARR) sup_panicf("", "cannot take elements from %s", super_kind(ARG(0)));
    SuperArr *a = args[0].as.arr;
    if (a->len == 0) return TAKE(0);
    a = super_arr_change(TAKE(0));
    super_arr_cut(a, a->len - 1);
    return super_arr(a);
  }
  if (IS("sys_arr_truncate")) {
    args[0] = super_spelled(args[0]);
    int64_t n = I(1) < 0 ? 0 : I(1);
    if (!A(0)) sup_panicf("", "cannot take elements from %s", super_kind(ARG(0)));
    if ((uint64_t)n >= A(0)->len) return TAKE(0);
    SuperArr *a = super_arr_change(TAKE(0));
    super_arr_cut(a, (size_t)n);
    return super_arr(a);
  }
  if (IS("sys_map_has")) {
    bool named = ARG(0).tag == SUPER_TAG_OBJ && ARG(1).tag == SUPER_TAG_STR;
    return super_bool(named && super_obj_find(args[0].as.obj, args[1].as.s) >= 0);
  }
  if (IS("sys_map_remove")) {
    bool named = ARG(0).tag == SUPER_TAG_OBJ && ARG(0).as.obj->is_map != SUPER_IS_SUM;
    if (!named || ARG(1).tag != SUPER_TAG_STR) sup_panicf("", "cannot remove a key from %s", super_kind(ARG(0)));
    int i = super_obj_find(args[0].as.obj, args[1].as.s);
    if (i < 0) return TAKE(0);
    SuperObj *o = super_obj_own(TAKE(0).as.obj);
    super_obj_cut(o, (uint32_t)i);
    return super_obj_val(o);
  }
  if (IS("sys_be32_put")) {
    int64_t at = I(1);
    if (!A(0) || at < 0 || (int64_t)A(0)->len < 4 || at > (int64_t)A(0)->len - 4) return TAKE(0);
    SuperArr *b = super_arr_change(TAKE(0));
    for (int k = 0; k < 4; ++k) super_arr_put_at(b, (size_t)(at + k), super_int(((uint64_t)I(2) >> (24 - 8 * k)) & 255));
    return super_arr(b);
  }
  if (IS("sys_be32_get")) {
    int64_t at = I(1), out = 0;
    if (ARG(0).tag == SUPER_TAG_RANGE) {
      const SuperRange *r = ARG(0).as.range;
      const int64_t n = super_range_len(r);
      if (at < 0 || n < 4 || at > n - 4) return super_int(0);
      for (int k = 0; k < 4; ++k) out = (out << 8) | ((r->start + at + k) & 255);
      return super_int(out);
    }
    if (!A(0) || at < 0 || (int64_t)A(0)->len < 4 || at > (int64_t)A(0)->len - 4) return super_int(0);
    for (int k = 0; k < 4; ++k) out = (out << 8) | (super_arr_i(A(0), at + k) & 255);
    return super_int(out);
  }
  if (IS("sys_i64_merge")) {
    /* a, tmp, lo, mid, hi: merge the sorted runs a[lo..mid) and a[mid..hi); `tmp` only bounds the size. */
    int64_t lo = I(2) < 0 ? 0 : I(2), mid = I(3) < 0 ? 0 : I(3), hi = I(4) < 0 ? 0 : I(4);
    if (!A(0) || !A(1) || lo > mid || mid > hi || hi > (int64_t)A(0)->len || hi > (int64_t)A(1)->len) return TAKE(0);
    SuperArr *a = super_arr_change(TAKE(0));
    int64_t *run = super_scratch(hi - lo), i = lo, j = mid, k = 0;
    while (i < mid && j < hi) {
      int64_t x = super_arr_i(a, i), y = super_arr_i(a, j);
      if (x <= y) { run[k++] = x; ++i; } else { run[k++] = y; ++j; }
    }
    while (i < mid) run[k++] = super_arr_i(a, i++);
    while (j < hi) run[k++] = super_arr_i(a, j++);
    for (int64_t t = 0; t < k; ++t) super_arr_put_at(a, (size_t)(lo + t), super_int(run[t]));
    free(run);
    return super_arr(a);
  }
  if (IS("sys_i64_gather") || IS("sys_i64_gather_dense") || IS("sys_f64_gather") || IS("sys_f64_gather_dense")) {
    /* dst, src, idx: dst[i] = src[idx[i]], 0 where the index is out of range */
    if (!A(0)) return TAKE(0);
    bool real = name[4] == 'f';
    SuperArr *dst = super_arr_change(TAKE(0));
    const SuperArr *src = A(1), *ix = A(2);
    int64_t n = (int64_t)dst->len, sn = src ? (int64_t)src->len : 0;
    if (!ix) n = 0;
    else if ((int64_t)ix->len < n) n = (int64_t)ix->len;
    for (int64_t i = 0; i < n; ++i) {
      int64_t j = super_arr_i(ix, i);
      bool in = j >= 0 && j < sn;
      super_arr_put_at(dst, (size_t)i, real ? super_float(in ? super_arr_f(src, j) : 0.0)
                                            : super_int(in ? super_arr_i(src, j) : 0));
    }
    return super_arr(dst);
  }

  /* --- text --- */
  if (IS("sys_json_encode")) return super_str(super_json_encode_alloc(ARG(0)));
  if (IS("sys_json_body")) return ARG(0).tag == SUPER_TAG_STR ? TAKE(0) : super_str(super_json_encode_alloc(ARG(0)));
  if (IS("sys_bytes_to_str")) {
    size_t n;
    const uint8_t *p = super_payload(ARG(0), &n);
    return super_str(sup_text(p, n));
  }
  if (IS("sys_str_to_bytes")) {
    size_t n;
    const uint8_t *p = super_payload(ARG(0), &n);
    return super_byte_list(p, n);
  }
  if (IS("sys_bytes_concat")) {
    size_t na, nb;
    const uint8_t *a = super_payload(ARG(0), &na), *b = super_payload(ARG(1), &nb);
    SuperVal out = super_bytes(nullptr, (int64_t)(na + nb));
    if (na) memcpy(out.as.arr->u8s, a, na);
    if (nb) memcpy(out.as.arr->u8s + na, b, nb);
    return out;
  }
  if (IS("sys_bytes_slice")) {
    size_t n;
    const uint8_t *p = super_payload(ARG(0), &n);
    int64_t lo = I(1) < 0 ? 0 : I(1), hi = I(2) < 0 ? 0 : I(2);
    if (hi > (int64_t)n) hi = (int64_t)n;
    if (lo > hi) lo = hi;
    return super_bytes(p + lo, hi - lo);
  }
  if (IS("sys_bytes_find")) {
    size_t n, m;
    const uint8_t *hay = super_payload(ARG(0), &n), *needle = super_payload(ARG(1), &m);
    size_t from = I(2) < 0 ? 0 : (size_t)I(2);
    if (m == 0) return super_int(-1);
    for (size_t i = from; i < n && m <= n - i; ++i) {
      const uint8_t *hit = (const uint8_t *)memchr(hay + i, needle[0], n - m - i + 1);
      if (!hit) break;
      i = (size_t)(hit - hay);
      if (memcmp(hit, needle, m) == 0) return super_int((int64_t)i);
    }
    return super_int(-1);
  }
  if (IS("sys_str_len")) return super_int(super_str_len(ARG(0)));
  if (IS("sys_str_find")) return super_int(sup_str_find(S(0), S(1), I(2)));
  if (IS("sys_str_match_at")) return super_bool(sup_str_match_at(S(0), S(1), I(2)));
  if (IS("sys_str_push_ascii")) return super_str(sup_push_ascii(S(0), I(1)));
  if (IS("sys_str_push_i64")) return super_str(sup_push_i64(S(0), I(1)));
  if (IS("sys_ord")) return super_int(sup_code_point(S(0)));
  if (IS("sys_chr")) {
    char *o = (char *)sup_new(8);
    sup_put_char(o, I(0));
    return super_str(o);
  }
  if (IS("sys_byte_at")) return super_int(sup_byte_at(S(0), I(1)));
  if (IS("sys_byte_len")) return super_int(sup_byte_len(S(0)));
  if (IS("sys_byte_slice")) return super_str(sup_byte_slice(S(0), I(1), I(2)));
  if (IS("sys_byte_find")) return super_int(sup_byte_find(S(0), S(1), I(2)));
  if (IS("sys_byte_find_limit")) return super_int(sup_byte_find_limit(S(0), S(1), I(2), I(3)));
  if (IS("sys_byte_match_at")) return super_bool(sup_byte_match_at(S(0), S(1), I(2)));
  if (IS("sys_byte_eq_range")) return super_bool(sup_byte_eq_range(S(0), I(1), I(2), S(3)));
  if (IS("sys_byte_eq_ranges")) return super_bool(sup_byte_eq_ranges(S(0), I(1), I(2), S(3), I(4), I(5)));
  if (IS("sys_sb_new")) return super_int(sup_sb_new(I(0)));
  if (IS("sys_sb_stack")) return super_int(sup_sb_stack(I(0)));
  if (IS("sys_sb_lit")) { sup_sb_lit(I(0), S(1)); return SUPER_NULL; }
  if (IS("sys_sb_litn")) {
    const char *s = S(1);
    size_t n = strlen(s);
    if (nargs > 2 && I(2) >= 0 && (uint64_t)I(2) < n) n = (size_t)I(2);
    sup_sb_litn(I(0), s, n);
    return SUPER_NULL;
  }
  if (IS("sys_sb_ascii")) { sup_sb_ascii(I(0), I(1)); return SUPER_NULL; }
  if (IS("sys_sb_i64")) { sup_sb_i64(I(0), I(1)); return SUPER_NULL; }
  if (IS("sys_sb_len")) return super_int(sup_sb_len(I(0)));
  if (IS("sys_sb_clear")) { sup_sb_clear(I(0)); return SUPER_NULL; }
  if (IS("sys_sb_free")) { sup_sb_free(I(0)); return SUPER_NULL; }
  if (IS("sys_sb_cat")) { sup_sb_cat(I(0), I(1)); return SUPER_NULL; }
  if (IS("sys_sb_cstr")) return super_str(sup_sb_cstr(I(0)));
  if (IS("sys_sb_finish")) return super_str(sup_sb_finish(I(0)));

  /* --- numbers --- */
  if (IS("sys_to_int") || IS("to_int"))
    return super_int(ARG(0).tag == SUPER_TAG_INT ? args[0].as.i : super_f_to_i(F(0)));
  if (IS("sys_parse_float")) {
    /* Digits, sign, dot and exponent only: strtod also reads hex, inf and spaces. */
    const char *s = S(0);
    size_t n = strspn(s, "0123456789+-.eE");
    char *end = nullptr;
    double x = strtod(s, &end);
    if (!n || s[n] || end != s + n) return SUPER_NULL;
    return super_float(x);
  }
  if (IS("sys_to_float") || IS("to_float")) return super_float(F(0));
  if (IS("sys_floor")) return super_float(floor(F(0)));
  if (IS("sys_ceil")) return super_float(ceil(F(0)));
  if (IS("sys_round")) return super_float(round(F(0)));
  if (IS("sys_sqrt")) return super_float(sqrt(F(0)));
  if (IS("sys_abs")) return super_float(fabs(F(0)));
  if (IS("sys_sin")) return super_float(sin(F(0)));
  if (IS("sys_cos")) return super_float(cos(F(0)));
  if (IS("sys_tan")) return super_float(tan(F(0)));
  if (IS("sys_asin")) return super_float(asin(F(0)));
  if (IS("sys_acos")) return super_float(acos(F(0)));
  if (IS("sys_atan")) return super_float(atan(F(0)));
  if (IS("sys_atan2")) return super_float(atan2(F(0), F(1)));
  if (IS("sys_exp")) return super_float(exp(F(0)));
  if (IS("sys_ln")) return super_float(log(F(0)));
  if (IS("sys_log2")) return super_float(log2(F(0)));
  if (IS("sys_log10")) return super_float(log10(F(0)));
  if (IS("sys_pow")) return super_float(pow(F(0), F(1)));
  if (IS("sys_fmod")) {
    double r = fmod(F(0), F(1));
    return super_float(r < 0.0 ? r + fabs(F(1)) : r);
  }
  if (IS("sys_hypot")) return super_float(hypot(F(0), F(1)));
  if (IS("sys_cbrt")) return super_float(cbrt(F(0)));
  if (IS("sys_sinh")) return super_float(sinh(F(0)));
  if (IS("sys_cosh")) return super_float(cosh(F(0)));
#ifdef SUP_COUNT_HEAP
  if (IS("sys_heap_live")) return super_int(sup_heap_now());
  if (IS("sys_heap_peak")) return super_int(sup_heap_most());
  if (IS("sys_heap_mark") || IS("sys_limit_from")) return super_int(sup_heap_mark());
  if (IS("sys_heap_raise")) return super_int(sup_heap_raise(I(0)));
  if (IS("sys_limit_most")) return super_int(sup_heap_most());
  if (IS("sys_limit_over")) return super_int(sup_heap_over(I(0), I(1), I(2)));
#endif
  if (IS("sys_mono_ns") || IS("sys_unix_ns")) {
#if defined(CLOCK_MONOTONIC) && defined(CLOCK_REALTIME)
    struct timespec ts;
    clock_gettime(IS("sys_mono_ns") ? CLOCK_MONOTONIC : CLOCK_REALTIME, &ts);
    return super_int((int64_t)ts.tv_sec * 1000000000LL + (int64_t)ts.tv_nsec);
#else
    return super_int((int64_t)time(NULL) * 1000000000LL);
#endif
  }

  /* --- raw memory --- */
  if (IS("sys_mem_load")) return super_mem_load(I(0), S(1));
  if (IS("sys_mem_store")) return super_mem_store(I(0), S(1), ARG(2));
  if (IS("sys_mem_read")) {
    int64_t size = I(1);
    SuperVal bad = super_mem_range(I(0), size);
    if (bad.tag == SUPER_TAG_ERR) return bad;
    return super_bytes((const uint8_t *)(uintptr_t)I(0), size);
  }
  if (IS("sys_mem_write")) {
    size_t size;
    const uint8_t *bytes = super_payload(ARG(1), &size);
    SuperVal bad = super_mem_range(I(0), (int64_t)size);
    if (bad.tag == SUPER_TAG_ERR) return bad;
    if (size) memcpy((void *)(uintptr_t)I(0), bytes, size);
    return super_bool(1);
  }
  if (IS("sys_mem_text")) {
    SuperVal bad = super_mem_range(I(0), 1);
    if (bad.tag == SUPER_TAG_ERR) return bad;
    const char *text = (const char *)(uintptr_t)I(0);
    return super_str(sup_text(text, strlen(text)));
  }
  if (IS("sys_mem_new")) {
    int64_t size = I(0);
    if (size < 0 || size > SUPER_MEM_LONGEST) return super_mem_no_length(size);
    void *block = super_mem_block((size_t)size);
    if (!block) sup_oom();
    return super_int((int64_t)(uintptr_t)block);
  }
  if (IS("sys_mem_free")) {
    super_mem_release((void *)(uintptr_t)I(0));
    return super_bool(1);
  }

  /* --- digests --- */
  if (IS("sys_crc32")) {
    size_t n;
    const uint8_t *p = super_payload(ARG(0), &n);
    return super_int(sup_crc32_raw(p, n));
  }
  if (IS("sys_crc32_bytes_range")) {
    if (nargs == 0) return SUPER_NULL;
    size_t n;
    const uint8_t *p = super_payload(args[0], &n);
    int64_t lo = I(1) < 0 ? 0 : I(1), hi = I(2) < 0 ? 0 : I(2);
    if (hi > (int64_t)n) hi = (int64_t)n;
    if (lo > hi) lo = hi;
    return super_int(sup_crc32_raw(p + lo, (size_t)(hi - lo)));
  }
  if (IS("sys_crc32_sb")) return super_int(sup_crc32_sb(I(0)));
  if (IS("sys_sha256") || IS("sys_sha256_bytes")) {
    size_t n;
    const uint8_t *msg = super_payload(ARG(0), &n);
    uint8_t digest[32];
    sup_sha256_part(msg, (int64_t)n, 0, (int64_t)n, digest);
    return IS("sys_sha256") ? super_str(sup_sha2_hex_of(digest, 32)) : super_byte_list(digest, 32);
  }
  if (IS("sys_sha256_range")) {
    size_t n;
    const uint8_t *p = super_payload(ARG(0), &n);
    uint8_t digest[32];
    sup_sha256_part(p, (int64_t)n, I(1), I(2), digest);
    return super_bytes(digest, 32);
  }
  if (IS("sys_sha2_hex_of")) {
    size_t n;
    const uint8_t *p = super_payload(ARG(0), &n);
    return super_str(sup_sha2_hex_of(p, (int64_t)n));
  }
  if (IS("sys_hmac_sha256") || IS("sys_hmac_sha256_bytes") || IS("sys_hmac_sha256_bytes_range")) {
    size_t kn, mn;
    const uint8_t *key = super_payload(ARG(0), &kn), *msg = super_payload(ARG(1), &mn);
    if (IS("sys_hmac_sha256_bytes_range")) {
      size_t lo = I(2) < 0 ? 0 : (size_t)I(2), hi = I(3) < 0 ? 0 : (size_t)I(3);
      if (hi > mn) hi = mn;
      if (lo > hi) lo = hi;
      msg += lo;
      mn = hi - lo;
    }
    uint8_t digest[32];
    sup_hmac_sha256(key, kn, msg, mn, digest);
    return IS("sys_hmac_sha256") ? super_str(sup_sha2_hex_of(digest, 32)) : super_byte_list(digest, 32);
  }
  if (IS("sys_sha2_hex_prefix_eq")) {
    if (ARG(0).tag != SUPER_TAG_ARR && ARG(0).tag != SUPER_TAG_BYTES) return super_bool(false);
    size_t n;
    const uint8_t *mac = super_payload(args[0], &n);
    return super_bool(sup_hex_is(mac, (int64_t)n, I(1), S(2), I(3)));
  }
  if (IS("sys_hmac_sha256_hex_prefix_eq_range")) {
    size_t kn;
    const uint8_t *key = super_payload(ARG(0), &kn);
    return super_bool(sup_hmac_sha256_is(key, (int64_t)kn, S(1), I(2), I(3), I(4), S(5), I(6)));
  }

  /* TCP, signals, stdio color, epoll: aot_host::NET_HOST_C. */
  {
    SuperVal net = super_host_net(id, args, nargs);
    if (net.tag != SUPER_TAG_UNHANDLED) return net;
  }

  /* --- terminal --- */
  if (IS("sys_term_cols") || IS("sys_term_rows")) {
#if !(defined(_WIN32) || defined(__wasm__) || defined(__wasi__) || defined(SUPER_METAL))
    struct winsize ws = { 0 };
    if (ioctl(STDIN_FILENO, TIOCGWINSZ, &ws) == 0) {
      int n = IS("sys_term_cols") ? (int)ws.ws_col : (int)ws.ws_row;
      if (n > 0) return super_int(n);
    }
#endif
    return super_int(IS("sys_term_cols") ? 80 : 24);
  }
#if defined(_WIN32) || defined(__wasm__) || defined(__wasi__) || defined(SUPER_METAL)
  if (IS("sys_term_isatty")) return super_bool(0);
#else
  if (IS("sys_term_isatty")) return super_bool(isatty(STDIN_FILENO));
#endif
  if (IS("sys_term_raw")) return super_bool(super_term_raw(I(0) != 0));
  if (IS("sys_term_read")) return super_term_read(I(0));
  if (IS("sys_term_written")) {
    SuperVal v = super_str(sup_text(g_term_written ? g_term_written : "", g_term_wn));
    super_term_reset();
    return v;
  }
  if (IS("sys_term_write")) {
    size_t n;
    const uint8_t *p = sup_raw(S(0), &n);
    if (g_term_fed) super_term_capture((const char *)p, n);
    else { fwrite(p, 1, n, stdout); fflush(stdout); }
    return super_int((int64_t)n);
  }
  if (IS("sys_term_feed")) {
    size_t n;
    const uint8_t *p = sup_raw(S(0), &n);
    g_term_fed = true;
    for (size_t i = 0; i < n && g_term_fn < (int)sizeof g_term_feed; ++i) g_term_feed[g_term_fn++] = (char)p[i];
    return super_bool(1);
  }
  if (IS("sys_term_reset")) {
    super_term_raw(0);
    super_term_reset();
    g_term_fn = g_term_fr = 0;
    g_term_fed = false;
    return super_bool(1);
  }
  if (IS("sys_tui_plain")) {
    int64_t w = I(0) < 0 ? 0 : I(0), h = I(1) < 0 ? 0 : I(1);
    const SuperArr *cells = A(2);
    SupBuf b;
    sup_buf_init(&b);
    sup_buf_add(&b, "", 0);
    for (int64_t y = 0; w > 0 && y < h; y++) {
      if (y) sup_buf_char(&b, '\n');
      for (int64_t x = 0; x < w; x++) {
        int64_t i = y * w + x, c = cells && i < (int64_t)cells->len ? super_arr_i(cells, i) : 32;
        char one[5];
        sup_put_char(one, c > 0 ? c : 32);
        sup_buf_push(&b, one[0] ? one : " ");
      }
    }
    return super_str(b.data);
  }
  if (IS("sys_stdout_write") || IS("sys_stderr_write")) {
    size_t n;
    const uint8_t *p = super_payload(ARG(0), &n);
    FILE *fp = IS("sys_stderr_write") ? stderr : stdout;
    if (n) fwrite(p, 1, n, fp);
    fflush(fp);
    return super_int((int64_t)n);
  }
  if (IS("sys_stdio_flush")) { fflush(stdout); fflush(stderr); return super_bool(1); }
  if (IS("sys_write_str")) {
    size_t n;
    const uint8_t *p = sup_raw(S(1), &n);
    FILE *fp = fopen(S(0), "wb");
    if (!fp) return super_err(super_os_error(errno));
    bool ok = fwrite(p, 1, n, fp) == n;
    if (fclose(fp) != 0 || !ok) return super_err(super_os_error(errno));
    return super_bool(1);
  }
  if (IS("sys_sleep_ms") || IS("sys_sleep_ns")) {
    int64_t n = I(0) < 0 ? 0 : I(0), unit = IS("sys_sleep_ms") ? 1000 : 1000000000;
    struct timespec ts = { .tv_sec = (time_t)(n / unit), .tv_nsec = (long)(n % unit * (1000000000 / unit)) };
    fflush(stdout);
    nanosleep(&ts, NULL);
    return super_bool(1);
  }

  /* --- desktop window --- */
  if (IS("sys_window_open")) return super_gui_window(super_gui_edge(I(0)), super_gui_edge(I(1)), S(2));
  if (IS("sys_window_poll")) return super_gui_poll();
  if (IS("sys_gui_open")) return super_bool(super_gui_open_provider(super_gui_edge(I(0)), super_gui_edge(I(1)), S(2)));
  if (IS("sys_gui_reset")) {
    super_provider_close();
    super_x_close();
    free(g_gui_script); g_gui_script = 0;
    free(g_gui_shown); g_gui_shown = 0;
    free(g_gui_px); g_gui_px = 0;
    g_gui_w = g_gui_h = g_gui_quit = 0;
    g_gui_mx = g_gui_my = g_gui_down = 0;
    super_gui_drop_keys();
    return super_bool(1);
  }
  if (IS("sys_gui_present")) {
    super_gui_present(super_gui_edge(I(0)), super_gui_edge(I(1)), S(2));
    return super_bool(1);
  }
  if (IS("sys_gui_pixel")) {
    int64_t x = I(0), y = I(1);
    if (!g_gui_px || x < 0 || y < 0 || x >= g_gui_w || y >= g_gui_h) return super_int(0);
    return super_int((int64_t)g_gui_px[(size_t)y * (size_t)g_gui_w + (size_t)x]);
  }
  if (IS("sys_gui_last")) return super_str(super_strdup(g_gui_script ? g_gui_script : ""));
  if (IS("sys_gui_quit")) { super_gui_pull(); return super_bool(g_gui_quit); }
  if (IS("sys_gui_mouse_x")) { super_gui_pull(); return super_int(g_gui_mx); }
  if (IS("sys_gui_mouse_y")) { super_gui_pull(); return super_int(g_gui_my); }
  if (IS("sys_gui_mouse_down")) { super_gui_pull(); return super_int(g_gui_down); }
  if (IS("sys_gui_click") || IS("sys_gui_value")) {
    char buf[1024] = { 0 };
    if (IS("sys_gui_click")) super_provider_take_click(buf, (int)sizeof buf);
    else super_provider_value(S(0), buf, (int)sizeof buf);
    return super_str(sup_text(buf, strlen(buf)));
  }
  if (IS("sys_gui_backend")) {
    const char *backend = super_provider_backend();
    return super_str(super_strdup(backend ? backend : "headless"));
  }
  if (IS("sys_gui_key")) {
    super_gui_pull();
    if (g_gui_kr >= g_gui_kn) return super_str(SUP_LIT(""));
    char *key = g_gui_keys[g_gui_kr++];
    SuperVal read = super_str(super_strdup(key));
    free(key);
    return read;
  }
  if (IS("sys_gui_feed_key")) {
    super_gui_add_key(S(0));
    return super_bool(1);
  }
  if (IS("sys_gui_feed_mouse")) {
    g_gui_mx = I(0);
    g_gui_my = I(1);
    g_gui_down = I(2);
    return super_bool(1);
  }
  if (IS("sys_gui_feed_quit")) { g_gui_quit = I(0) != 0; return super_bool(1); }
#ifdef SUP_ATTEMPTS
  if (IS("sys_attempt")) return super_attempt(ARG(0));
#endif
  if (IS("__no_method")) sup_panicf("", "no method `%s` on %s", super_text(args[nargs - 1]), super_kind(args[0]));
  if (strncmp(name, "sys_", 4) != 0) sup_panicf("", "no function or method named `%s`", name);
#ifdef SUPER_RT
  return super_rt_host(name, args, nargs);
#else
  sup_panicf("", "`%s` needs the Super runtime library, which this program was built without", name);
#endif
#undef ARG
#undef I
#undef F
#undef S
#undef A
#undef TAKE
}
static SuperVal super_host(int id, const char *restrict name, SuperVal *restrict args, int nargs) {
  unsigned mark = sup_scratch.n;
  SuperVal r = super_host_call(id, name, args, nargs);
  sup_scratch_to(mark);
  return r;
}
/* --- program start --- */
enum { SUPER_RUN_TESTS = 1, SUPER_RUN_STATUS = 2, SUPER_RUN_NUL_TEXT = 4 };
#if defined(SUPER_LINUX)
/* See `metal/linux.c`. */
static void sup_guard_stack(void);
#elif !(defined(_WIN32) || defined(__wasm__) || defined(__wasi__) || defined(SUPER_METAL))
static uintptr_t sup_stack_top = 0;
static size_t sup_stack_room = 0;
static void sup_on_fault(int sig, siginfo_t *info, void *ctx) {
  (void)ctx;
  uintptr_t at = (uintptr_t)info->si_addr;
  if (at < sup_stack_top && sup_stack_top - at <= sup_stack_room) {
    fflush(stdout);
    static const char why[] = "error: panic: stack overflow\n";
    ssize_t wrote = write(STDERR_FILENO, why, sizeof why - 1);
    (void)wrote;
    if (sup_last_words) {
      /* Other threads still run and can answer. Should this one hold a lock they need, the alarm
         ends the process. */
      signal(SIGALRM, SIG_DFL);
      alarm(3);
      sup_last_words();
    }
    _exit(1);
  }
  /* Any other fault keeps its usual meaning. */
  signal(sig, SIG_DFL);
  raise(sig);
}
/* Give recursion as much room as the VM does, and end a runaway one with a message. */
static void sup_guard_stack(void) {
  static _Alignas(16) uint8_t handler_stack[256 * 1024];
  struct rlimit lim;
  const rlim_t want = (rlim_t)1 << 30;
  if (getrlimit(RLIMIT_STACK, &lim) != 0) return;
  if (lim.rlim_cur != RLIM_INFINITY && lim.rlim_cur < want) {
    lim.rlim_cur = lim.rlim_max == RLIM_INFINITY || lim.rlim_max > want ? want : lim.rlim_max;
    (void)setrlimit(RLIMIT_STACK, &lim);
    (void)getrlimit(RLIMIT_STACK, &lim);
  }
  sup_stack_top = (uintptr_t)&lim + 4096;
  sup_stack_room = (lim.rlim_cur == RLIM_INFINITY ? (size_t)1 << 40 : (size_t)lim.rlim_cur) + ((size_t)1 << 20);
  stack_t alt = { .ss_sp = handler_stack, .ss_size = sizeof handler_stack };
  if (sigaltstack(&alt, NULL) != 0) return;
  struct sigaction act = { 0 };
  act.sa_sigaction = sup_on_fault;
  act.sa_flags = SA_SIGINFO | SA_ONSTACK;
  sigemptyset(&act.sa_mask);
  sigaction(SIGSEGV, &act, NULL);
  sigaction(SIGBUS, &act, NULL);
}
#elif defined(_WIN32)
static DWORD WINAPI sup_end_soon(void *unused) {
  (void)unused;
  Sleep(3000);
  TerminateProcess(GetCurrentProcess(), 1);
  return 0;
}
static LONG WINAPI sup_on_fault(EXCEPTION_POINTERS *what) {
  /* Any other fault keeps its usual meaning. */
  if (what->ExceptionRecord->ExceptionCode != EXCEPTION_STACK_OVERFLOW) return EXCEPTION_CONTINUE_SEARCH;
  /* Should this thread hold a lock that the rest needs, the other one ends the process. */
  HANDLE watch = CreateThread(NULL, 65536, sup_end_soon, NULL, STACK_SIZE_PARAM_IS_A_RESERVATION, NULL);
  (void)watch;
  fflush(stdout);
  static const char why[] = "error: panic: stack overflow\n";
  DWORD wrote;
  WriteFile(GetStdHandle(STD_ERROR_HANDLE), why, sizeof why - 1, &wrote, NULL);
  if (sup_last_words) sup_last_words();
  TerminateProcess(GetCurrentProcess(), 1);
  return EXCEPTION_CONTINUE_SEARCH;
}
/* The linker gives the first thread as much room as the VM has. This much of it is left to say
   that it is used up. */
static void sup_guard_stack(void) {
  ULONG left = 128 * 1024;
  SetThreadStackGuarantee(&left);
  AddVectoredExceptionHandler(1, sup_on_fault);
}
#else
static void sup_guard_stack(void) {}
#endif
/* Run the module and return the process status. */
[[maybe_unused]] static int super_run(int argc, char **argv, SuperVal (*body)(void), int mode) {
  super_argc = argc;
  super_argv = argv;
  if (mode & SUPER_RUN_NUL_TEXT) sup_nul_seen = true;
#ifdef _WIN32
  /* Text and bytes go out as they are, without a `\r` before each `\n`. */
  _setmode(_fileno(stdin), _O_BINARY);
  _setmode(_fileno(stdout), _O_BINARY);
  _setmode(_fileno(stderr), _O_BINARY);
#endif
  sup_guard_stack();
  SuperVal r = body();
  int status = mode & SUPER_RUN_TESTS ? super_test_report() : mode & SUPER_RUN_STATUS ? (int)(super_as_i(r) & 255) : 0;
  super_drop(r);
#ifdef SUP_DROPS
  SUP_DRAIN();
#endif
  return sup_all_printed() ? status : 1;
}
