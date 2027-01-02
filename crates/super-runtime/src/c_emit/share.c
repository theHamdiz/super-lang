/* Threads that share the rounds of a loop. One thread begins alone and calls the others when it has
   been at it for a while and enough is left, so that a short loop costs nothing. They stay for the
   next loop. */
#ifndef SUP_LINK
#define SUP_LINK static inline
#endif
/* What a thread has to do before it reads texts that others may have made. */
#ifndef SUP_NEW_TEXTS
#define SUP_NEW_TEXTS ((void)0)
#endif
typedef struct SupShare {
  int64_t next, end;
  /* Rounds that are worth taking at a time. */
  int64_t least;
  /* How many threads there are, 0 as long as the first one is alone. */
  int threads;
  int64_t taken, begun;
  void (*run)(void *with, struct SupShare *share);
  void *with;
  /* Failures of its rounds are caught, and there was one. */
  bool tries, failed;
} SupShare;
typedef void SupRounds(void *with, SupShare *share);
#define SUP_THREADS_MOST 64
/* The first thread calls for others after this time, and for one more for every such time left. */
#define SUP_SHARE_NS 5000

#if defined(SUPER_METAL) || defined(__wasm__) || defined(__wasi__)
SUP_LINK void sup_share_lock(void) {}
SUP_LINK void sup_share_unlock(void) {}
static inline void sup_leave_loop(void) {}
static inline void sup_end_alone(void) {}
SUP_LINK bool sup_rounds(SupShare *s, int64_t *from, int64_t *to) {
  *from = s->next;
  *to = s->next = s->end;
  return *from < *to;
}
SUP_LINK void sup_share(SupRounds *run, void *with, int64_t first, int64_t end) {
  run(with, &(SupShare){.next = first, .end = end, .least = 1});
}
#else
#ifdef _WIN32
typedef SRWLOCK SupLock;
typedef CONDITION_VARIABLE SupBell;
#define SUP_LOCK_INIT SRWLOCK_INIT
#define SUP_BELL_INIT CONDITION_VARIABLE_INIT
#define sup_lock(l) AcquireSRWLockExclusive(l)
#define sup_unlock(l) ReleaseSRWLockExclusive(l)
#define sup_wait(b, l) SleepConditionVariableSRW(b, l, INFINITE, 0)
#define sup_ring(b) WakeConditionVariable(b)
#define sup_rest() Sleep(1000)
#define SUP_THREAD_RESULT DWORD WINAPI
static bool sup_thread(DWORD (WINAPI *run)(void *), void *with) {
  HANDLE thread = CreateThread(nullptr, 8 << 20, run, with, STACK_SIZE_PARAM_IS_A_RESERVATION, nullptr);
  if (thread) CloseHandle(thread);
  return thread != nullptr;
}
static int sup_cores(void) {
  SYSTEM_INFO info;
  GetSystemInfo(&info);
  return (int)info.dwNumberOfProcessors;
}
static int64_t sup_share_clock(void) {
  LARGE_INTEGER at, each;
  QueryPerformanceCounter(&at);
  QueryPerformanceFrequency(&each);
  return (int64_t)((double)at.QuadPart * 1e9 / (double)each.QuadPart);
}
#else
#include <pthread.h>
#ifdef __linux__
#include <sys/syscall.h>
#endif
typedef pthread_mutex_t SupLock;
typedef pthread_cond_t SupBell;
#define SUP_LOCK_INIT PTHREAD_MUTEX_INITIALIZER
#define SUP_BELL_INIT PTHREAD_COND_INITIALIZER
#define sup_lock(l) pthread_mutex_lock(l)
#define sup_unlock(l) pthread_mutex_unlock(l)
#define sup_wait(b, l) pthread_cond_wait(b, l)
#define sup_ring(b) pthread_cond_signal(b)
#define sup_rest() sleep(1)
#define SUP_THREAD_RESULT void *
static bool sup_thread(void *(*run)(void *), void *with) {
  pthread_t thread;
  pthread_attr_t how;
  if (pthread_attr_init(&how)) return false;
  /* Some systems give a thread much less than the first one has. */
  bool made = !pthread_attr_setstacksize(&how, 8 << 20) &&
              !pthread_attr_setdetachstate(&how, PTHREAD_CREATE_DETACHED) &&
              !pthread_create(&thread, &how, run, with);
  pthread_attr_destroy(&how);
  return made;
}
/* Two threads of one core have only one set of vector units, so only one of them takes part. */
static int sup_cores(void) {
  int n = (int)sysconf(_SC_NPROCESSORS_ONLN);
#ifdef __linux__
  uint64_t may[128] = {0};
  long room = syscall(SYS_sched_getaffinity, 0, sizeof may, may);
  int some = 0;
  for (long k = 0; k < room / 8; ++k) some += __builtin_popcountll(may[k]);
  /* Which processors these are is not known. */
  if (some && some < n) return some;
  int smt = open("/sys/devices/system/cpu/smt/active", O_RDONLY | O_CLOEXEC);
  char on = '0';
  if (smt >= 0) {
    if (read(smt, &on, 1) != 1) on = '0';
    close(smt);
  }
  if (on == '1') n = (n + 1) / 2;
#endif
  return n;
}
static int64_t sup_share_clock(void) {
  struct timespec at;
  clock_gettime(CLOCK_MONOTONIC, &at);
  return (int64_t)at.tv_sec * 1000000000 + at.tv_nsec;
}
#endif

/* The loop that is shared at the moment. `inside` threads other than the first one are in it. */
static struct { SupLock lock; SupBell empty; int inside; SupShare *share; }
    sup_shared = {.lock = SUP_LOCK_INIT, .empty = SUP_BELL_INIT};
/* Some thread has the helpers. */
static bool sup_helpers_taken;
static struct SupHelper { SupLock lock; SupBell bell; bool called, there; } sup_helpers[SUP_THREADS_MOST] =
    {[0 ... SUP_THREADS_MOST - 1] = {.lock = SUP_LOCK_INIT, .bell = SUP_BELL_INIT}};
static SupLock sup_sums = SUP_LOCK_INIT;
SUP_LINK void sup_share_lock(void) { sup_lock(&sup_sums); }
SUP_LINK void sup_share_unlock(void) { sup_unlock(&sup_sums); }

static SUP_THREAD_RESULT sup_help(void *at);
static void sup_call(int k) {
  struct SupHelper *h = &sup_helpers[k];
  sup_lock(&h->lock);
  h->called = true;
  if (h->there) sup_ring(&h->bell);
  else h->there = sup_thread(sup_help, h);
  sup_unlock(&h->lock);
}
static SUP_THREAD_RESULT sup_help(void *at) {
  struct SupHelper *h = at;
  int k = (int)(h - sup_helpers);
  sup_sharing = 2;
  for (;;) {
    sup_lock(&h->lock);
    while (!h->called) sup_wait(&h->bell, &h->lock);
    h->called = false;
    sup_unlock(&h->lock);
    sup_lock(&sup_shared.lock);
    SupShare *share = sup_shared.share;
    sup_shared.inside += share != nullptr;
    sup_unlock(&sup_shared.lock);
    if (!share) continue;
    SUP_NEW_TEXTS;
    /* Every helper calls two more, which is faster than one thread calling all of them. */
    for (int next = 2 * k + 1; next <= 2 * k + 2; ++next)
      if (next < share->threads - 1) sup_call(next);
#ifdef SUP_ATTEMPTS
    struct SupTry here;
    sup_try = share->tries ? &here : nullptr;
    if (!setjmp(here.end)) share->run(share->with, share);
    else {
      __atomic_store_n(&share->failed, true, __ATOMIC_RELAXED);
      __atomic_store_n(&share->next, share->end, __ATOMIC_RELAXED);
    }
#else
    share->run(share->with, share);
#endif
    sup_lock(&sup_shared.lock);
    if (!--sup_shared.inside) sup_ring(&sup_shared.empty);
    sup_unlock(&sup_shared.lock);
  }
  return 0;
}
/* Gives the calling thread its next rounds. */
SUP_LINK bool sup_rounds(SupShare *s, int64_t *from, int64_t *to) {
  if (!s->threads) {
    int64_t left = s->end - s->next, now = sup_share_clock();
    if (left <= 0) return false;
    if (!s->taken) s->begun = now;
    int64_t spent = now - s->begun;
    if (spent >= SUP_SHARE_NS && left > s->least) {
      static int cores;
      if (!cores) cores = sup_cores();
      double each = (double)spent / (double)s->taken, more = each * (double)left / SUP_SHARE_NS;
      int64_t most = left / s->least;
      if (most > SUP_THREADS_MOST) most = SUP_THREADS_MOST;
      if (most > cores) most = cores;
      if (more + 1 < (double)most) most = (int64_t)(more + 1);
      if (most > 1) {
        /* A thread takes rounds for 2 microseconds at least. */
        if (each * (double)s->least < 2000) s->least = (int64_t)(2000 / each) + 1;
        s->threads = (int)most;
        sup_lock(&sup_shared.lock);
        sup_shared.share = s;
        sup_unlock(&sup_shared.lock);
        sup_call(0);
      }
    }
    if (!s->threads) {
      int64_t take = s->taken ? s->taken : s->least;
      if (take > left) take = left;
      s->taken += take;
      *from = s->next;
      *to = s->next += take;
      return true;
    }
  }
  int64_t at = __atomic_load_n(&s->next, __ATOMIC_RELAXED), take;
  do {
    int64_t left = s->end - at;
    if (left <= 0) return false;
    take = left / (2 * s->threads);
    if (take < s->least) take = s->least;
    if (take > left) take = left;
  } while (!__atomic_compare_exchange_n(&s->next, &at, at + take, true, __ATOMIC_RELAXED, __ATOMIC_RELAXED));
  *from = at;
  *to = at + take;
  return true;
}
/* No thread is in the shared loop any more, and none comes. */
static void sup_wait_for_helpers(void) {
  sup_lock(&sup_shared.lock);
  sup_shared.share = nullptr;
  while (sup_shared.inside) sup_wait(&sup_shared.empty, &sup_shared.lock);
  sup_unlock(&sup_shared.lock);
  SUP_NEW_TEXTS;
}
static void sup_give_helpers_back(void) {
  sup_sharing = 0;
  __atomic_store_n(&sup_helpers_taken, false, __ATOMIC_RELEASE);
}
/* A failure that is caught further out leaves the loop of this thread. */
static void sup_leave_loop(void) {
  /* A helper goes on in `sup_help`. */
  if (sup_sharing != 1) return;
  if (sup_shared.share) {
    __atomic_store_n(&sup_shared.share->next, sup_shared.share->end, __ATOMIC_RELAXED);
    sup_wait_for_helpers();
  }
  sup_give_helpers_back();
}
/* Of several threads that fail, one ends the program. */
static void sup_end_alone(void) {
  static bool ends;
  if (sup_sharing && __atomic_exchange_n(&ends, true, __ATOMIC_RELAXED))
    for (;;) sup_rest();
}
/* Does the rounds `first..end` of a loop. */
SUP_LINK void sup_share(SupRounds *run, void *with, int64_t first, int64_t end) {
  SupShare share = {.next = first, .end = end, .least = 1, .run = run, .with = with};
  /* A loop inside of a shared one stays with the thread of its round. */
  if (sup_sharing || __atomic_exchange_n(&sup_helpers_taken, true, __ATOMIC_ACQUIRE)) {
    share.threads = 1;
    share.least = INT64_MAX;
    run(with, &share);
    return;
  }
  sup_sharing = 1;
#ifdef SUP_ATTEMPTS
  share.tries = sup_try;
#endif
  run(with, &share);
  if (share.threads) sup_wait_for_helpers();
  sup_give_helpers_back();
  if (share.failed) sup_stop("", "");
}
#endif
