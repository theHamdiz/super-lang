// What every program that this compiler writes needs, behind `runtime.h`. A value is a tag with a number or with a
// block; blocks are counted, and copied when they are changed while somebody else holds them.

#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <math.h>
#include <pthread.h>
#include <sched.h>
#include <setjmp.h>
#include <signal.h>
#include <stdarg.h>
#include <stdckdint.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>
#include <unwind.h>
#ifndef _WIN32
#include <ftw.h>
#include <poll.h>
#include <sys/mman.h>
#include <sys/wait.h>
#endif
// The functions of the system that switch between stacks ask it about signals each time, musl has none, and those of
// macOS do not work on all of its machines.
#if (defined __x86_64__ || defined __aarch64__) && !defined _WIN32
#define OWN_SWITCH
#endif
#if !defined OWN_SWITCH && !defined _WIN32
#include <ucontext.h>
#endif

#ifndef _WIN32
extern char **environ;
#endif

// --- what macOS lacks ---

#ifdef __APPLE__

#include <libproc.h>
#include <mach-o/dyld.h>
#include <mach/mach_time.h>
#include <sys/event.h>
#include <sys/random.h>
#include <sys/socket.h>

#ifndef MSG_NOSIGNAL
#define MSG_NOSIGNAL 0
#endif
#ifndef SOCK_CLOEXEC
enum { SOCK_CLOEXEC = 0x10000000, SOCK_NONBLOCK = 0x20000000 };
#endif

static void set_flags(int file, bool ends_with_program, bool never_waits) {
    if (ends_with_program) fcntl(file, F_SETFD, FD_CLOEXEC);
    fcntl(file, F_SETFL, never_waits ? O_NONBLOCK : 0);
}

static int new_pipe(int ends[2], int flags) {
    if (pipe(ends)) return -1;
    for (int i = 0; i < 2; i++) set_flags(ends[i], flags & O_CLOEXEC, flags & O_NONBLOCK);
    return 0;
}

// `MSG_DONTWAIT` is not for sending there, so no socket ever waits in the system.
enum { USUAL_FLAGS = O_NONBLOCK };

static int new_socket(int family, int type, int protocol) {
    int file = socket(family, type & ~(SOCK_CLOEXEC | SOCK_NONBLOCK), protocol);
    if (file >= 0) set_flags(file, type & SOCK_CLOEXEC, true);
    return file;
}

static int next_client(int listener, struct sockaddr *peer, socklen_t *len, int type) {
    int file = accept(listener, peer, len);
    if (file >= 0) set_flags(file, type & SOCK_CLOEXEC, true);
    return file;
}

static void *last_byte(const void *bytes, int byte, size_t len) {
    const unsigned char *at = bytes;
    while (len > 0) if (at[--len] == (unsigned char)byte) return (void *)(at + len);
    return nullptr;
}

static void forget_bytes(void *bytes, size_t len) {
    memset(bytes, 0, len);
    __asm__ volatile("" : : "r"(bytes) : "memory");
}

static int no_variables(void) {
    static char *none[1];
    environ = none;
    return 0;
}

#define pipe2 new_pipe
#define accept4 next_client
#define memrchr last_byte
#define explicit_bzero forget_bytes
#define clearenv no_variables

#elif !defined _WIN32

#define new_socket socket
enum { USUAL_FLAGS = 0 };

#endif

#ifndef _WIN32
static bool is_same_file(int, const struct stat *one, const char *, const struct stat *other) { return one->st_dev == other->st_dev && one->st_ino == other->st_ino; }
static void identify(const char *, const struct stat *info, char *to, size_t room) { snprintf(to, room, "%llu:%llu", (unsigned long long)info->st_dev, (unsigned long long)info->st_ino); }

// How a worker of a server gets a socket of its supervisor: by its number.
static long long number_to_share(int file) { return file; }
static int shared_file(long long number) { return (int)number; }
#endif

#ifdef __FreeBSD__
#include <sys/event.h>
#include <sys/random.h>
#include <sys/sysctl.h>
#define MAP_NORESERVE 0
#define ETIME ETIMEDOUT
#endif

// Where the system has queues of events instead of `epoll`.
#if defined __APPLE__ || defined __FreeBSD__
#define HAS_KQUEUE 1
#endif

// The name of a signal without `SIG`. Not every C library knows them.
static const char *signal_name(int number) {
    static const struct { int number; const char *name; } all[] = {
#ifdef _WIN32
        {SIGHUP, "HUP"}, {SIGINT, "INT"}, {SIGILL, "ILL"}, {SIGABRT, "ABRT"}, {SIGFPE, "FPE"}, {SIGKILL, "KILL"},
        {SIGSEGV, "SEGV"}, {SIGPIPE, "PIPE"}, {SIGTERM, "TERM"},
#else
        {SIGHUP, "HUP"}, {SIGINT, "INT"}, {SIGQUIT, "QUIT"}, {SIGILL, "ILL"}, {SIGTRAP, "TRAP"}, {SIGABRT, "ABRT"},
        {SIGBUS, "BUS"}, {SIGFPE, "FPE"}, {SIGKILL, "KILL"}, {SIGUSR1, "USR1"}, {SIGSEGV, "SEGV"}, {SIGUSR2, "USR2"},
        {SIGPIPE, "PIPE"}, {SIGALRM, "ALRM"}, {SIGTERM, "TERM"}, {SIGCHLD, "CHLD"}, {SIGCONT, "CONT"}, {SIGSTOP, "STOP"},
        {SIGTSTP, "TSTP"}, {SIGTTIN, "TTIN"}, {SIGTTOU, "TTOU"}, {SIGURG, "URG"}, {SIGXCPU, "XCPU"}, {SIGXFSZ, "XFSZ"},
        {SIGVTALRM, "VTALRM"}, {SIGPROF, "PROF"}, {SIGWINCH, "WINCH"}, {SIGIO, "IO"}, {SIGSYS, "SYS"},
#endif
#ifdef SIGPWR
        {SIGPWR, "PWR"},
#endif
#ifdef SIGSTKFLT
        {SIGSTKFLT, "STKFLT"},
#endif
#ifdef SIGEMT
        {SIGEMT, "EMT"},
#endif
#ifdef SIGINFO
        {SIGINFO, "INFO"},
#endif
    };
    for (size_t i = 0; i < sizeof all / sizeof *all; i++) if (all[i].number == number) return all[i].name;
    return nullptr;
}

#ifndef _WIN32
// Where this program is, so that it can start itself again.
static const char *own_path(void) {
#ifdef __APPLE__
    static char path[4096];
    uint32_t room = sizeof path;
    return _NSGetExecutablePath(path, &room) == 0 ? path : "";
#elif defined __FreeBSD__
    static char path[4096];
    size_t room = sizeof path;
    int what[] = {CTL_KERN, KERN_PROC, KERN_PROC_PATHNAME, -1};
    return sysctl(what, 4, path, &room, nullptr, 0) == 0 ? path : "";
#else
    return "/proc/self/exe";
#endif
}
#endif

#ifdef OWN_SWITCH
// The top of a stack that was left; what a call must keep is on it.
typedef void *Place;
#elif defined _WIN32
// A fiber: the system keeps an account of each stack.
typedef void *Place;
#else
typedef ucontext_t Place;
#endif

struct Task {
    Block head;
    int64_t id;
    // The function that it runs, and what that gives.
    V work, result;
    // What went wrong, if something did.
    char *failure;
    bool is_over, is_ready, is_awaited, is_failing, has_begun;
    // Does nobody see what it prints?
    bool is_quiet;
    // The task that goes on with what this one leaves in the module, if it is an attempt.
    Task *tries_for;
    Wait awaiting;
    Scope *scope;
    // The next one of those that can go on, or of those that go on at a time.
    Task *next, *next_sleeper;
    int64_t wakes_at;
    // The files that it waits for, and the next one that waits for some.
    struct pollfd *files;
    int file_count;
    Task *next_watcher;
    // Numbers of files and sockets that are closed when it ends, and what the host has to remember for it.
    V closes, note;
    // Its own copy of what the module holds, and what the runtime was doing, while another one runs.
    V *copies;
    Block *released;
    bool was_loose;
    void *stack;
    const char *bottom;
    Place place;
    jmp_buf end;
    struct _Unwind_Exception unwinding;
};

typedef struct { Block head; V value; } Cell;
// `items` is a ring of `size` places, of which `len` from `first` on are in use.
typedef struct { Block head; int64_t room, size, len, first; bool is_closed; Wait receivers, senders; V *items; } Channel;

// --- mistakes ---

static V message_of(V v);
static V text_of(const char *bytes, int64_t len);
[[noreturn]] static void failed(const char *kind, const char *text, int64_t len);

static bool write_all(int file, const char *bytes, int64_t len) {
    while (len > 0) {
        ssize_t done = write(file, bytes, (size_t)len);
        if (done < 0 && errno == EINTR) continue;
        if (done < 0) return false;
        bytes += done;
        len -= done;
    }
    return true;
}

// What the program has printed and the system does not have yet.
static char printed[1 << 16];
static int64_t printed_len;
static bool is_terminal;

static bool is_lost; // whether some of the output was not taken

static bool send_printed(void) {
    int64_t len = printed_len;
    printed_len = 0;
    if (!write_all(1, printed, len)) is_lost = true;
    return !is_lost;
}

static void print_bytes(const char *bytes, int64_t len) {
    if (len > (int64_t)sizeof printed - printed_len) send_printed();
    if (len > (int64_t)sizeof printed) {
        if (!write_all(1, bytes, len)) is_lost = true;
        return;
    }
    memcpy(printed + printed_len, bytes, (size_t)len);
    printed_len += len;
}

[[noreturn, gnu::cold]] LOCAL void stop(const char *format, ...) {
    char *bytes;
    va_list args;
    va_start(args, format);
    int len = vasprintf(&bytes, format, args);
    va_end(args);
    if (len < 0) failed("panic: ", "out of memory", 13);
    HELD V text = text_of(bytes, len);
    free(bytes);
    failed("", AS(Text, text)->bytes, len);
}

LOCAL const char *kind_name(V v) {
    static const char *const names[] = {"none", "bool", "i64", "f64", "case", "duration", "str", "array", "map", "struct", "sum", "error", "range", "function", "channel", "task", "shared cell", "bytes"};
    return v.tag == T_STRUCT || v.tag == T_SUM || v.tag == T_CASE ? types[v.type].shape.name : names[v.tag];
}

[[noreturn, gnu::cold]] LOCAL void panic(V message) {
    HELD V text = message_of(hold(message));
    assign(&text, display(text));
    failed("panic: ", AS(Text, text)->bytes, AS(Text, text)->len);
}

[[noreturn, gnu::cold]] LOCAL void no_method(V v, const char *name) { stop("no method `%s` on %s", name, kind_name(v)); }

LOCAL void expect_arguments(int count, int wanted) {
    if (count != wanted) stop("this function takes %d arguments, not %d", wanted, count);
}

// --- how much memory the program holds ---

#if defined _WIN32
#define SET_ASIDE(p) _msize(p)
#elif defined __APPLE__
#include <malloc/malloc.h>
#define SET_ASIDE(p) malloc_size(p)
#elif defined __FreeBSD__
#include <malloc_np.h>
#define SET_ASIDE(p) malloc_usable_size(p)
#else
#include <malloc.h>
#define SET_ASIDE(p) malloc_usable_size(p)
#endif
static int64_t heap_live, heap_peak;

[[gnu::noinline]] static void count_heap(int64_t more) {
    int64_t live = __atomic_add_fetch(&heap_live, more, __ATOMIC_RELAXED), peak = __atomic_load_n(&heap_peak, __ATOMIC_RELAXED);
    while (live > peak && !__atomic_compare_exchange_n(&heap_peak, &peak, live, true, __ATOMIC_RELAXED, __ATOMIC_RELAXED)) {}
}

static void *counted_calloc(size_t count, size_t size) {
    void *block = calloc(count, size);
    if (counts_heap && block) count_heap((int64_t)SET_ASIDE(block));
    return block;
}

static void counted_free(void *block) {
    if (counts_heap && block) count_heap(-(int64_t)SET_ASIDE(block));
    free(block);
}

static void *room_for(void *old, size_t size) {
    int64_t before = counts_heap && old ? (int64_t)SET_ASIDE(old) : 0;
    void *block = realloc(old, size);
    if (!block) stop("panic: out of memory");
    if (counts_heap) count_heap((int64_t)SET_ASIDE(block) - before);
    return block;
}

#define calloc(count, size) counted_calloc(count, size)
#define free(block) counted_free(block)

LOCAL V host_sys_heap_live(void) { return INT(__atomic_load_n(&heap_live, __ATOMIC_RELAXED)); }
LOCAL V host_sys_heap_peak(void) { return INT(__atomic_load_n(&heap_peak, __ATOMIC_RELAXED)); }
LOCAL V host_sys_heap_mark(void) {
    int64_t live = __atomic_load_n(&heap_live, __ATOMIC_RELAXED);
    __atomic_store_n(&heap_peak, live, __ATOMIC_RELAXED);
    return INT(live);
}

// The peak is at least `most`: what a measurement gives back to the one around it.
LOCAL V host_sys_heap_raise(V most) {
    int64_t peak = __atomic_load_n(&heap_peak, __ATOMIC_RELAXED), before = most.i;
    while (before > peak && !__atomic_compare_exchange_n(&heap_peak, &peak, before, true, __ATOMIC_RELAXED, __ATOMIC_RELAXED)) {}
    return host_sys_heap_peak();
}

// What `#memory(limit)` puts around a call.
LOCAL V host_sys_limit_most(void) { return host_sys_heap_peak(); }
LOCAL V host_sys_limit_from(void) { return host_sys_heap_mark(); }

// What was in use at once since `from`, if that is more than `limit`, or 0. The peak becomes `most` again if that was
// higher, for whoever measures around this.
LOCAL V host_sys_limit_over(V limit, V from, V most) {
    int64_t used = __atomic_load_n(&heap_peak, __ATOMIC_RELAXED) - from.i;
    host_sys_heap_raise(most);
    return INT(used > limit.i ? used : 0);
}

// --- small pieces of memory ---

// Pieces of up to `MOST_CELLS` cells that were given back wait in a list for each size. New ones are cut from a big one.
#ifdef __SANITIZE_ADDRESS__
enum { CELL = 16, MOST_CELLS = 0 };
#else
enum { CELL = 16, MOST_CELLS = 64 };
#endif
typedef struct Piece { struct Piece *next; } Piece;
static _Thread_local Piece *spare[MOST_CELLS + 1];
static _Thread_local char *uncut, *uncut_end;

static inline size_t cells_for(size_t size) { return (size + CELL - 1) / CELL; }

[[gnu::noinline]] static void *cut(size_t cells) {
    size_t size = cells * CELL;
    if ((size_t)(uncut_end - uncut) < size) {
        // What is left of the last one is too small for this piece, but not for others.
        size_t left = (size_t)(uncut_end - uncut) / CELL;
        if (left) {
            Piece *rest = (Piece *)uncut;
            rest->next = spare[left];
            spare[left] = rest;
        }
        // The pieces count, not the big one that they are cut from.
        uncut = realloc(nullptr, 1 << 16);
        if (!uncut) stop("panic: out of memory");
        uncut_end = uncut + (1 << 16);
    }
    char *piece = uncut;
    uncut += size;
    return piece;
}

static inline void *piece_for(size_t size) {
    size_t cells = cells_for(size);
    if (cells > MOST_CELLS) return room_for(nullptr, size);
    if (counts_heap) count_heap((int64_t)cells * CELL);
    Piece *piece = spare[cells];
    if (!piece) return cut(cells);
    spare[cells] = piece->next;
    return piece;
}

static inline void give_back(void *piece, size_t size) {
    size_t cells = cells_for(size);
    if (cells > MOST_CELLS) return free(piece);
    if (!piece) return;
    if (counts_heap) count_heap(-(int64_t)cells * CELL);
    ((Piece *)piece)->next = spare[cells];
    spare[cells] = piece;
}

static void *other_piece(void *piece, size_t before, size_t size) {
    if (cells_for(before) > MOST_CELLS) return room_for(piece, size);
    if (cells_for(before) == cells_for(size) && piece) return piece;
    void *more = piece_for(size);
    if (before) memcpy(more, piece, before < size ? before : size);
    give_back(piece, before);
    return more;
}

static inline void *block_for(size_t size) {
    Block *block = piece_for(size);
    size_t cells = cells_for(size);
    block->cells = cells > MOST_CELLS ? 0 : (int32_t)cells;
    return block;
}

static void *larger_block(void *block, size_t size) {
    size_t before = (size_t)((Block *)block)->cells * CELL;
    if (!before) return room_for(block, size);
    Block *more = other_piece(block, before, size);
    size_t cells = cells_for(size);
    more->cells = cells > MOST_CELLS ? 0 : (int32_t)cells;
    return more;
}

// --- holding and releasing ---

static Map *in_order(V v);

static Block *waiting = nullptr;

// Puts what `v` held into the queue, so that long chains need no deep stack.
static inline void let_go(V v) {
    if (v.tag < T_TEXT || v.b->count < 0 || --v.b->count > 0) return;
    v.b->next = waiting;
    waiting = v.b;
}

static void begin_life(V v) {
    const Own *own = types[v.type].own;
    if (!own || !own->drop) return;
    Life *life = room_for(nullptr, sizeof(Life));
    *life = (Life){.holders = 1};
    AS(Slots, v)->life = life;
}

// Runs `drop` for a value that nobody holds. True if somebody does afterwards.
static bool lives_on(Slots *s) {
    Life *life = s->life;
    if (--life->holders > 0) return false;
    if (life->is_over) {
        free(life);
        return false;
    }
    *life = (Life){.holders = 1, .is_over = true};
    s->head.count = 1;
    V self = {.tag = s->head.tag, .type = s->head.type, .b = &s->head};
    drop(types[self.type].own->drop(&self));
    drop(self);
    return true;
}

// `@x.drop()`: runs now, and not again.
LOCAL V drop_now(V *self, V (*code)(V *)) {
    Life *life = self->tag == T_STRUCT || self->tag == T_SUM ? AS(Slots, *self)->life : nullptr;
    if (life && life->is_over) return NONE;
    if (life) life->is_over = true;
    return code(self);
}

// What is let go last is released first, so that parts go in their order.
[[gnu::noinline]] LOCAL void release(Block *block) {
    Block *outer = waiting;
    block->next = nullptr;
    waiting = block;
    while (waiting) {
        block = waiting;
        waiting = block->next;
        switch (block->tag) {
        case T_ARRAY: {
            Array *a = (Array *)block;
            for (int64_t i = block->type == ANY_ITEMS ? a->len : 0; i-- > 0;) let_go(a->items[i]);
            break;
        }
        case T_MAP: {
            Map *m = (Map *)block;
            if (has_drop) in_order((V){.tag = T_MAP, .b = block});
            for (int64_t i = m->len; i-- > 0;) let_go(m->entries[i].key), let_go(m->entries[i].value);
            give_back(m->entries, (size_t)m->room * sizeof(Entry));
            give_back(m->index, (size_t)m->slots * sizeof(int32_t));
            break;
        }
        case T_STRUCT: case T_SUM: {
            Slots *s = (Slots *)block;
            if (s->life && lives_on(s)) continue;
            for (int64_t i = s->len; i-- > 0;) let_go(s->slots[i]);
            break;
        }
        case T_ERROR: let_go(((Error *)block)->message); break;
        case T_FN: {
            Function *f = (Function *)block;
            for (int64_t i = f->len; i-- > 0;) let_go(f->held[i]);
            break;
        }
        case T_CHAN: {
            Channel *c = (Channel *)block;
            for (int64_t i = c->len; i-- > 0;) let_go(c->items[(c->first + i) % c->size]);
            free(c->items);
            break;
        }
        case T_TASK: {
            Task *task = (Task *)block;
            if (task->failure && !task->is_awaited) fprintf(stderr, "error: a task that nothing waits for failed: %s\n", task->failure);
            free(task->failure);
            let_go(task->result);
            break;
        }
        case T_SHARED: let_go(((Cell *)block)->value); break;
        }
        if (block->cells) give_back(block, (size_t)block->cells * CELL);
        else free(block);
    }
    waiting = outer;
}

static inline V made(void *block, int tag, int type) {
    Block *head = block;
    head->count = 1;
    head->tag = tag;
    head->type = type;
    return (V){.tag = tag, .type = type, .b = head};
}

// --- text ---

static V text_with_room(int64_t len, int64_t room) {
    Text *t = block_for(sizeof(Text) + (size_t)room + 1);
    t->len = len;
    t->room = room;
    t->chars = -1;
    t->mark = t->mark_at = 0;
    t->bytes[len] = 0;
    return made(t, T_TEXT, 0);
}

static V text_of(const char *bytes, int64_t len) {
    V v = text_with_room(len, len);
    memcpy(AS(Text, v)->bytes, bytes, (size_t)len);
    return v;
}

static V text_from(const char *bytes) { return text_of(bytes, (int64_t)strlen(bytes)); }

static Text *as_text(V v) {
    if (v.tag != T_TEXT) stop("expected str, found %s", kind_name(v));
    return AS(Text, v);
}

// Adds bytes to a text that belongs to `place`, in its own block if nobody else holds it.
static void add_bytes(V *place, const char *bytes, int64_t len) {
    Text *t = AS(Text, *place);
    int64_t whole = t->len + len;
    if (t->head.count != 1) {
        V copy = text_with_room(whole, whole + whole / 2);
        memcpy(AS(Text, copy)->bytes, t->bytes, (size_t)t->len);
        memcpy(AS(Text, copy)->bytes + t->len, bytes, (size_t)len);
        assign(place, copy);
        return;
    }
    if (whole > t->room) {
        // `bytes` may lie in the block that moves.
        bool inside = bytes >= t->bytes && bytes <= t->bytes + t->len;
        int64_t offset = inside ? bytes - t->bytes : 0;
        t->room = whole + whole / 2 + 16;
        t = larger_block(t, sizeof(Text) + (size_t)t->room + 1);
        place->b = &t->head;
        if (inside) bytes = t->bytes + offset;
    }
    memmove(t->bytes + t->len, bytes, (size_t)len);
    t->len = whole;
    t->chars = -1;
    t->bytes[whole] = 0;
}

// Writes the digits of `n`, at most 20 bytes without an end, and gives their number.
// The numbers from 00 to 99.
static const char PAIRS[] =
    "00010203040506070809101112131415161718192021222324"
    "25262728293031323334353637383940414243444546474849"
    "50515253545556575859606162636465666768697071727374"
    "75767778798081828384858687888990919293949596979899";

static int number_as_text(char *to, int64_t n) {
    uint64_t left = n < 0 ? 0 - (uint64_t)n : (uint64_t)n;
    int len = (n < 0) + 1;
    for (uint64_t rest = left; rest > 9; rest /= 10) len++;
    if (n < 0) to[0] = '-';
    int at = len;
    for (; left > 9; left /= 100) memcpy(to + (at -= 2), PAIRS + left % 100 * 2, 2);
    if (at > (n < 0)) to[at - 1] = (char)('0' + left);
    return len;
}

static void add_c(V *place, const char *text) { add_bytes(place, text, (int64_t)strlen(text)); }

static bool starts_character(char byte) { return ((unsigned char)byte & 0xC0) != 0x80; }

static int64_t characters(Text *t) {
    if (t->chars < 0) {
        int64_t n = 0;
        for (int64_t i = 0; i < t->len; i++) n += starts_character(t->bytes[i]);
        t->chars = n;
    }
    return t->chars;
}

// The byte where character `n` begins, or the end.
static int64_t offset_of(Text *t, int64_t n) {
    if (characters(t) == t->len) return n < t->len ? n : t->len;
    if (n >= t->chars) return t->len;
    bool from_front = n < t->mark / 2;
    int64_t at = from_front ? 0 : t->mark_at, i = from_front ? 0 : t->mark;
    while (i < n) if (starts_character(t->bytes[++at])) i++;
    while (i > n) if (starts_character(t->bytes[--at])) i--;
    t->mark = n;
    t->mark_at = at;
    return at;
}

#ifdef SEVERAL_FILES
Letter letter_texts[LETTERS];
#endif

static void make_letters(void) {
    for (int i = 0; i < LETTERS; i++) {
        Text *t = &letter_texts[i].text;
        t->head = (Block){.count = -1, .tag = T_TEXT};
        t->len = t->room = t->chars = 1;
        letter_texts[i].room[offsetof(Text, bytes)] = (char)i;
    }
}

static V part_of(Text *t, int64_t from, int64_t to) {
    int64_t end = characters(t), first = from < 0 ? 0 : from > end ? end : from, last = to > end ? end : to;
    if (last <= first) return text_of("", 0);
    int64_t lo = offset_of(t, first), hi = offset_of(t, last);
    unsigned char letter = (unsigned char)t->bytes[lo];
    if (hi - lo == 1 && letter < LETTERS) return LETTER(letter);
    return text_of(t->bytes + lo, hi - lo);
}

static uint64_t hash_of(const char *bytes, int64_t len) {
    uint64_t hash = 14695981039346656037u;
    for (int64_t i = 0; i < len; i++) hash = (hash ^ (unsigned char)bytes[i]) * 1099511628211u;
    return hash ^ hash >> 32;
}

static int compare_text(Text *a, Text *b) {
    int64_t shorter = a->len < b->len ? a->len : b->len;
    int order = memcmp(a->bytes, b->bytes, (size_t)shorter);
    return order ? order : (a->len > b->len) - (a->len < b->len);
}

static bool same_text(Text *a, Text *b) { return a->len == b->len && memcmp(a->bytes, b->bytes, (size_t)a->len) == 0; }

// --- what types declare ---

static V own_unary(Code *code, V v) {
    V args[] = {hold(v)};
    return code(nullptr, args, 1);
}

LOCAL V own_binary(Code *code, V a, V b) {
    V args[] = {hold(a), hold(b)};
    return code(nullptr, args, 2);
}

// --- numbers ---

[[noreturn, gnu::cold]] LOCAL void not_a_number(V v) { stop("expected a number, found %s", kind_name(v)); }

[[noreturn, gnu::cold]] LOCAL void not_as_known(V v, const char *kind) { stop("expected `%s`, found `%s`", kind, kind_name(v)); }

[[noreturn, gnu::cold]] LOCAL void by_zero(int64_t a, char op) {
    stop("panic: %s by zero (%lld %c 0)", op == '%' ? "remainder" : "division", (long long)a, op);
}

static inline void need_number(V v) {
    if (!is_number(v)) not_a_number(v);
}

static inline V as_float(V v) { return v.tag == T_INT ? FLOAT((double)v.i) : v; }

[[noreturn, gnu::cold]] static void not_computed(V a, char op, V b) { stop("cannot compute %s %c %s", kind_name(a), op, kind_name(b)); }

// `a op b` where one of them is a duration.
LOCAL V timed(V a, char op, V b) {
    bool both = a.tag == b.tag, by_number = a.tag == T_INT || b.tag == T_INT;
    if (op == '+' && both) return DURATION((int64_t)((uint64_t)a.i + (uint64_t)b.i));
    if (op == '-' && both) return DURATION((int64_t)((uint64_t)a.i - (uint64_t)b.i));
    if (op == '*' && by_number) return DURATION((int64_t)((uint64_t)a.i * (uint64_t)b.i));
    if (op != '/' && op != '%' || !both && (op == '%' || b.tag != T_INT)) not_computed(a, op, b);
    if (b.i == 0) by_zero(a.i, op);
    if (op == '%') return DURATION(b.i == -1 ? 0 : a.i % b.i);
    int64_t times = b.i == -1 ? (int64_t)(0 - (uint64_t)a.i) : a.i / b.i;
    return both ? INT(times) : DURATION(times);
}

LOCAL V divided(V a, V b) {
    if (own_of(a)->div) return own_binary(own_of(a)->div, a, b);
    if (is_timed(a, b)) return timed(a, '/', b);
    if (is_number(a) && is_number(b) && (a.tag == T_FLOAT || b.tag == T_FLOAT)) return FLOAT(number(a) / number(b));
    int64_t x = integer(a), y = integer(b);
    if (y == 0) by_zero(x, '/');
    return y == -1 ? INT((int64_t)(0 - (uint64_t)x)) : INT(x / y);
}

LOCAL V remainder_of(V a, V b) {
    if (own_of(a)->rem) return own_binary(own_of(a)->rem, a, b);
    if (is_timed(a, b)) return timed(a, '%', b);
    if (is_number(a) && is_number(b) && (a.tag == T_FLOAT || b.tag == T_FLOAT)) return FLOAT(fmod(number(a), number(b)));
    int64_t x = integer(a), y = integer(b);
    if (y == 0) by_zero(x, '%');
    return y == -1 ? INT(0) : INT(x % y);
}

LOCAL V negated(V v) {
    // `0 - x` would lose the sign of a zero.
    if (v.tag == T_FLOAT) return FLOAT(-v.f);
    return own_of(v)->neg ? own_unary(own_of(v)->neg, v) : minus(v.tag == T_DURATION ? DURATION(0) : INT(0), v);
}
LOCAL V bits_and(V a, V b) { return INT(integer(a) & integer(b)); }
LOCAL V bits_or(V a, V b) { return INT(integer(a) | integer(b)); }
LOCAL V bits_xor(V a, V b) { return INT(integer(a) ^ integer(b)); }
LOCAL V bits_not(V a) { return INT(~integer(a)); }
LOCAL V shifted_left(V a, V b) { return INT((int64_t)((uint64_t)integer(a) << (integer(b) & 63))); }
LOCAL V shifted_right(V a, V b) { return INT(integer(a) >> (integer(b) & 63)); }
LOCAL V shifted_down(V a, V b) { return INT((int64_t)((uint64_t)integer(a) >> (integer(b) & 63))); }

// --- arrays ---

static const Flat *flat_of(int layout) { return types[layout - FLAT_ITEMS].flat; }

static size_t item_size(int layout) {
    static const unsigned char sizes[FLAT_ITEMS] = {
        [ANY_ITEMS] = sizeof(V), [INT_ITEMS] = 8, [FLOAT_ITEMS] = 8, [BOOL_ITEMS] = sizeof(bool), [I8_ITEMS] = 1, [I16_ITEMS] = 2,
        [I32_ITEMS] = 4, [U8_ITEMS] = 1, [U16_ITEMS] = 2, [U32_ITEMS] = 4, [F32_ITEMS] = 4,
    };
    return layout < FLAT_ITEMS ? sizes[layout] : flat_of(layout)->size;
}

static inline bool are_whole(int layout) { return layout == INT_ITEMS || layout >= I8_ITEMS && layout <= U32_ITEMS; }

static inline bool are_floats(int layout) { return layout == FLOAT_ITEMS || layout == F32_ITEMS; }

// Can an array that is laid out like this take `v` as it is?
static bool takes(int layout, V v) {
    if (v.tag == T_FLOAT) return layout == FLOAT_ITEMS || layout == F32_ITEMS && ((double)(float)v.f == v.f || v.f != v.f);
    if (v.tag == T_INT) switch (layout) {
    case INT_ITEMS: return true;
    case I8_ITEMS: return v.i == (int8_t)v.i;
    case I16_ITEMS: return v.i == (int16_t)v.i;
    case I32_ITEMS: return v.i == (int32_t)v.i;
    case U8_ITEMS: return v.i == (uint8_t)v.i;
    case U16_ITEMS: return v.i == (uint16_t)v.i;
    case U32_ITEMS: return v.i == (uint32_t)v.i;
    default: return false;
    }
    return v.tag == T_BOOL ? layout == BOOL_ITEMS : v.tag == T_STRUCT && layout == FLAT_ITEMS + v.type;
}

// The layout for items like `v`.
static inline int layout_for(V v) {
    if (v.tag == T_STRUCT && types[v.type].flat) return FLAT_ITEMS + v.type;
    return v.tag == T_INT ? INT_ITEMS : v.tag == T_FLOAT ? FLOAT_ITEMS : v.tag == T_BOOL ? BOOL_ITEMS : ANY_ITEMS;
}

LOCAL V array_laid_out(int layout, int64_t len, int64_t room) {
    Array *a = block_for(sizeof(Array) + (size_t)room * item_size(layout));
    a->len = len;
    a->room = room;
    return made(a, T_ARRAY, layout);
}

static V array_with_room(int64_t len, int64_t room) { return array_laid_out(ANY_ITEMS, len, room); }

// An item for the caller, who has to let go of it.
static inline V item_of(const Array *a, int64_t at) {
    switch (a->head.type) {
    case INT_ITEMS: return INT(ITEMS(int64_t, a)[at]);
    case FLOAT_ITEMS: return FLOAT(ITEMS(double, a)[at]);
    case BOOL_ITEMS: return BOOL(ITEMS(bool, a)[at]);
    case I8_ITEMS: return INT(ITEMS(int8_t, a)[at]);
    case I16_ITEMS: return INT(ITEMS(int16_t, a)[at]);
    case I32_ITEMS: return INT(ITEMS(int32_t, a)[at]);
    case U8_ITEMS: return INT(ITEMS(uint8_t, a)[at]);
    case U16_ITEMS: return INT(ITEMS(uint16_t, a)[at]);
    case U32_ITEMS: return INT(ITEMS(uint32_t, a)[at]);
    case F32_ITEMS: return FLOAT(ITEMS(float, a)[at]);
    case ANY_ITEMS: return hold(a->items[at]);
    default: return flat_of(a->head.type)->box((const char *)a->items + (size_t)at * flat_of(a->head.type)->size);
    }
}

// Writes an item that fits the layout and belongs to the array from here on, where there was none before.
static inline void put_item(Array *a, int64_t at, V v) {
    switch (a->head.type) {
    case INT_ITEMS: ITEMS(int64_t, a)[at] = v.i; break;
    case FLOAT_ITEMS: ITEMS(double, a)[at] = v.f; break;
    case BOOL_ITEMS: ITEMS(bool, a)[at] = v.i; break;
    case I8_ITEMS: case U8_ITEMS: ITEMS(uint8_t, a)[at] = (uint8_t)v.i; break;
    case I16_ITEMS: case U16_ITEMS: ITEMS(uint16_t, a)[at] = (uint16_t)v.i; break;
    case I32_ITEMS: case U32_ITEMS: ITEMS(uint32_t, a)[at] = (uint32_t)v.i; break;
    case F32_ITEMS: ITEMS(float, a)[at] = (float)v.f; break;
    case ANY_ITEMS: a->items[at] = v; break;
    default:
        flat_of(a->head.type)->bare((char *)a->items + (size_t)at * flat_of(a->head.type)->size, v);
        drop(v);
    }
}

// The values belong to the array from here on, as in all functions that make something of values.
LOCAL V array(int64_t len, const V *items) {
    int layout = len ? layout_for(items[0]) : ANY_ITEMS;
    for (int64_t i = 1; i < len && layout != ANY_ITEMS; i++) if (layout_for(items[i]) != layout) layout = ANY_ITEMS;
    V v = array_laid_out(layout, len, len);
    if (layout != ANY_ITEMS) for (int64_t i = 0; i < len; i++) put_item(AS(Array, v), i, items[i]);
    else if (len) memcpy(AS(Array, v)->items, items, (size_t)len * sizeof(V));
    return v;
}

LOCAL V bare_list(int layout, int64_t len, const void *items) {
    V v = array_laid_out(layout, len, len);
    memcpy(AS(Array, v)->items, items, (size_t)len * item_size(layout));
    return v;
}

LOCAL V int_list(int64_t len, const int64_t *items) { return bare_list(INT_ITEMS, len, items); }
LOCAL V float_list(int64_t len, const double *items) { return bare_list(FLOAT_ITEMS, len, items); }
LOCAL V bool_list(int64_t len, const bool *items) { return bare_list(BOOL_ITEMS, len, items); }

static V bytes_with_room(int64_t len, int64_t room) {
    Bytes *b = block_for(sizeof(Bytes) + (size_t)room);
    b->len = len;
    b->room = room;
    return made(b, T_BYTES, 0);
}

static V bytes_of(const void *items, int64_t len) {
    V v = bytes_with_room(len, len);
    if (len) memcpy(AS(Bytes, v)->items, items, (size_t)len);
    return v;
}

// The bytes at `place` for themselves alone, with room for `more` of them.
static Bytes *own_bytes(V *place, int64_t more) {
    Bytes *b = AS(Bytes, *place);
    int64_t whole = b->len + more;
    if (b->head.count != 1) {
        V copy = bytes_with_room(b->len, more ? whole + whole / 2 : whole);
        memcpy(AS(Bytes, copy)->items, b->items, (size_t)b->len);
        assign(place, copy);
        return AS(Bytes, copy);
    }
    if (whole > b->room) {
        b->room = whole + whole / 2 + 16;
        b = larger_block(b, sizeof(Bytes) + (size_t)b->room);
        place->b = &b->head;
    }
    return b;
}

LOCAL V repeated(V value, V count) {
    int64_t len = integer(count);
    if (len < 0) len = 0;
    V v = array_laid_out(layout_for(value), len, len);
    Array *a = AS(Array, v);
    size_t size = item_size(a->head.type);
    switch (a->head.type) {
    case INT_ITEMS: for (int64_t i = 0; i < len; i++) ITEMS(int64_t, a)[i] = value.i; break;
    case FLOAT_ITEMS: for (int64_t i = 0; i < len; i++) ITEMS(double, a)[i] = value.f; break;
    case BOOL_ITEMS: if (len) memset(ITEMS(bool, a), value.i != 0, (size_t)len); break;
    case ANY_ITEMS: for (int64_t i = 0; i < len; i++) a->items[i] = hold(value); break;
    default:
        if (len) put_item(a, 0, hold(value));
        for (int64_t i = 1; i < len; i++) memcpy((char *)a->items + (size_t)i * size, a->items, size);
    }
    return v;
}

// The array at `place` for itself alone, with room for `more` elements.
static Array *own_array(V *place, int64_t more) {
    Array *a = AS(Array, *place);
    int64_t whole = a->len + more;
    size_t size = item_size(a->head.type);
    if (a->head.count != 1) {
        V copy = array_laid_out(a->head.type, a->len, more ? whole + whole / 2 + 2 : whole);
        memcpy(AS(Array, copy)->items, a->items, (size_t)a->len * size);
        for (int64_t i = 0; a->head.type == ANY_ITEMS && i < a->len; i++) hold(a->items[i]);
        assign(place, copy);
        return AS(Array, copy);
    }
    if (whole > a->room) {
        a->room = whole + whole / 2 + 2;
        a = larger_block(a, sizeof(Array) + (size_t)a->room * size);
        place->b = &a->head;
    }
    return a;
}

LOCAL void own_list(V *place) {
    if (place->tag == T_ARRAY) own_array(place, 0);
}

// The same with another layout, which all of its items fit.
static Array *relaid(V *place, int layout, int64_t more) {
    Array *a = AS(Array, *place);
    int64_t whole = a->len + more;
    V copy = array_laid_out(layout, a->len, more ? whole + whole / 2 + 2 : whole);
    for (int64_t i = 0; i < a->len; i++) put_item(AS(Array, copy), i, item_of(a, i));
    assign(place, copy);
    return AS(Array, copy);
}

static bool takes_all(int layout, const Array *more) {
    if (!are_whole(layout) || !are_whole(more->head.type)) return false;
    for (int64_t i = 0; i < more->len; i++) if (!takes(layout, item_of(more, i))) return false;
    return true;
}

// A layout for the items of an array with this one and of an array with the other one.
static int layout_of_both(int one, int other) {
    if (one == other) return one;
    return are_whole(one) && are_whole(other) ? INT_ITEMS : are_floats(one) && are_floats(other) ? FLOAT_ITEMS : ANY_ITEMS;
}

// The array at `place` for itself alone, with a layout for values like `v` too, and room for `more` elements.
static Array *array_for(V *place, V v, int64_t more) {
    Array *a = AS(Array, *place);
    int layout = layout_for(v);
    if (a->head.type == layout || a->head.type == ANY_ITEMS && a->len || takes(a->head.type, v)) return own_array(place, more);
    return relaid(place, a->len ? layout_of_both(a->head.type, layout) : layout, more);
}

LOCAL void push_small(V *place, int layout, V x) {
    if (place->tag == T_ARRAY && !AS(Array, *place)->len && place->b->type != layout && takes(layout, x)) relaid(place, layout, 1);
    push(place, x);
}

// Takes the last element out of an array that has one.
static V popped(V *place) {
    Array *a = own_array(place, 0);
    V last = item_of(a, a->len - 1);
    if (a->head.type == ANY_ITEMS) drop(last);
    a->len--;
    return last;
}

static int64_t range_length(V v) {
    Range *range = AS(Range, v);
    return range->to > range->from ? range->to - range->from : 0;
}

// `2..5` becomes a list where it is changed.
static void list_out(V *place) {
    if (place->tag != T_RANGE) return;
    int64_t len = range_length(*place), from = AS(Range, *place)->from;
    V listed = array_laid_out(INT_ITEMS, len, len);
    for (int64_t i = 0; i < len; i++) ITEMS(int64_t, AS(Array, listed))[i] = from + i;
    assign(place, listed);
}

LOCAL void push(V *place, V value) {
    list_out(place);
    if (place->tag != T_ARRAY) stop("expected an array, found %s", kind_name(*place));
    Array *a = array_for(place, value, 1);
    put_item(a, a->len++, value);
}

// --- maps ---

// The text that stands for a key, or nothing if `v` cannot be one.
static bool key_text(V v, V *key) {
    if (v.tag == T_TEXT) {
        *key = hold(v);
        return true;
    }
    *key = NONE;
    if (v.tag != T_CASE) return false;
    *key = display(v);
    return true;
}

static V map_with_room(int64_t room) {
    Map *m = block_for(sizeof(Map));
    *m = (Map){.head.cells = m->head.cells, .room = room, .sorted = true, .entries = room ? piece_for((size_t)room * sizeof(Entry)) : nullptr};
    return made(m, T_MAP, 0);
}

static void place_in_index(Map *m, int64_t entry) {
    uint64_t mask = (uint64_t)m->slots - 1, at = m->entries[entry].hash & mask;
    while (m->index[at] > 0) at = (at + 1) & mask;
    m->index[at] = (int32_t)(entry + 1);
    m->used++;
}

static void index_again(Map *m) {
    if (m->len <= 8) {
        give_back(m->index, (size_t)m->slots * sizeof(int32_t));
        m->index = nullptr;
        m->slots = m->used = 0;
        return;
    }
    int64_t slots = 32;
    while (slots < m->len * 2) slots *= 2;
    m->index = other_piece(m->index, (size_t)m->slots * sizeof(int32_t), (size_t)slots * sizeof(int32_t));
    memset(m->index, 0, (size_t)slots * sizeof(int32_t));
    m->slots = slots;
    m->used = 0;
    for (int64_t i = 0; i < m->len; i++) place_in_index(m, i);
}

static int64_t entry_of(Map *m, const char *key, int64_t len, uint64_t hash) {
    if (!m->index) {
        for (int64_t i = 0; i < m->len; i++) {
            Text *t = AS(Text, m->entries[i].key);
            if (m->entries[i].hash == hash && t->len == len && memcmp(t->bytes, key, (size_t)len) == 0) return i;
        }
        return -1;
    }
    uint64_t mask = (uint64_t)m->slots - 1;
    for (uint64_t at = hash & mask; m->index[at] != 0; at = (at + 1) & mask) {
        if (m->index[at] < 0) continue;
        Entry *e = &m->entries[m->index[at] - 1];
        Text *t = AS(Text, e->key);
        if (e->hash == hash && t->len == len && memcmp(t->bytes, key, (size_t)len) == 0) return m->index[at] - 1;
    }
    return -1;
}

static int64_t entry_for(V map, V key) {
    Text *t = AS(Text, key);
    return entry_of(AS(Map, map), t->bytes, t->len, hash_of(t->bytes, t->len));
}

static Map *own_map(V *place) {
    Map *m = AS(Map, *place);
    if (m->head.count == 1) return m;
    V copy = map_with_room(m->len);
    Map *n = AS(Map, copy);
    for (int64_t i = 0; i < m->len; i++) n->entries[i] = (Entry){hold(m->entries[i].key), hold(m->entries[i].value), m->entries[i].hash};
    n->len = m->len;
    n->sorted = m->sorted;
    index_again(n);
    assign(place, copy);
    return n;
}

static void put_entry(V *place, V key, V value) {
    Map *m = own_map(place);
    Text *t = AS(Text, key);
    uint64_t hash = hash_of(t->bytes, t->len);
    int64_t at = entry_of(m, t->bytes, t->len, hash);
    if (at >= 0) {
        drop(key);
        assign(&m->entries[at].value, value);
        return;
    }
    if (m->len == m->room) {
        int64_t room = m->room * 2 + 4;
        m->entries = other_piece(m->entries, (size_t)m->room * sizeof(Entry), (size_t)room * sizeof(Entry));
        m->room = room;
    }
    if (m->len && m->sorted) m->sorted = compare_text(AS(Text, m->entries[m->len - 1].key), t) < 0;
    m->entries[m->len++] = (Entry){key, value, hash};
    if (m->len > 8 && (m->used + 1) * 4 > m->slots * 3) index_again(m);
    else if (m->index) place_in_index(m, m->len - 1);
}

LOCAL V map(int64_t len, const V *parts) {
    V v = map_with_room(len);
    for (int64_t i = 0; i < len; i++) {
        V key = parts[2 * i], text = key.tag == T_TEXT ? key : display(key);
        if (key.tag != T_TEXT) drop(key);
        put_entry(&v, text, parts[2 * i + 1]);
    }
    return v;
}

static int by_key(const void *a, const void *b) { return compare_text(AS(Text, ((const Entry *)a)->key), AS(Text, ((const Entry *)b)->key)); }

// Entries are visited in the order of their keys. Holders of the same map see no difference.
static Map *in_order(V v) {
    Map *m = AS(Map, v);
    if (!m->sorted) {
        qsort(m->entries, (size_t)m->len, sizeof(Entry), by_key);
        m->sorted = true;
        index_again(m);
    }
    return m;
}

// --- structs, sums, functions, ranges and errors ---

static V slots_of(int tag, int type, int64_t at, int64_t len, const V *values) {
    Slots *s = block_for(sizeof(Slots) + (size_t)len * sizeof(V));
    s->len = len;
    s->at = at;
    s->life = nullptr;
    if (len) memcpy(s->slots, values, (size_t)len * sizeof(V));
    return made(s, tag, type);
}

LOCAL V structure(int type, int64_t len, const V *values) {
    V v = slots_of(T_STRUCT, type, 0, len, values);
    begin_life(v);
    return v;
}

LOCAL V choice(int type, int at, int64_t len, const V *values) {
    V v = slots_of(T_SUM, type, at, len, values);
    begin_life(v);
    return v;
}

LOCAL Slots *own_slots(V *place) {
    Slots *s = AS(Slots, *place);
    if (s->head.count == 1) return s;
    V copy = slots_of(place->tag, place->type, s->at, s->len, s->slots);
    for (int64_t i = 0; i < s->len; i++) hold(s->slots[i]);
    AS(Slots, copy)->life = s->life;
    if (s->life) s->life->holders++;
    assign(place, copy);
    return AS(Slots, copy);
}

static const Shape *shape_of(V v) {
    const TypeInfo *type = &types[v.type];
    return v.tag == T_STRUCT ? &type->shape : &type->cases[v.tag == T_CASE ? v.i : AS(Slots, v)->at];
}

LOCAL V closure(Code *code, int64_t len, const V *held) {
    Function *f = block_for(sizeof(Function) + (size_t)len * sizeof(V));
    f->code = code;
    f->len = len;
    if (len) memcpy(f->held, held, (size_t)len * sizeof(V));
    return made(f, T_FN, 0);
}

LOCAL V called(V function, int count, V *args) {
    if (function.tag != T_FN) stop("a value of type %s is not a function", kind_name(function));
    return AS(Function, function)->code(AS(Function, function)->held, args, count);
}

// What a pipeline step without `it` gives: a function is called with the element.
LOCAL V step(V function, V element) {
    if (function.tag != T_FN) return hold(function);
    V args[] = {hold(element)};
    return called(function, 1, args);
}

LOCAL V range(V from, V to) {
    Range *r = block_for(sizeof(Range));
    r->from = integer(from);
    r->to = integer(to);
    return made(r, T_RANGE, 0);
}

// What `fail x` and `panic x` say.
static V message_of(V v) {
    if (!own_of(v)->message) return v;
    V message = own_unary(own_of(v)->message, v);
    drop(v);
    return message;
}

LOCAL V failure(V message) {
    message = message_of(message);
    Error *e = block_for(sizeof(Error));
    e->message = display(message);
    drop(message);
    return made(e, T_ERROR, 0);
}

static V problem(const char *about, const char *what) {
    V message = text_from(about);
    if (*about) add_c(&message, ": ");
    add_c(&message, what);
    return failure(message);
}

// What the system says about its error `code`.
static V fault(const char *about, int code) {
#ifdef _WIN32
    if (code == EAGAIN) return problem(about, "operation would block");
    static const char *const no_zeros = "strings passed to WinAPI cannot contain NULs";
    int shown = system_code(code) ? system_code(code) : code;
#else
    static const char *const no_zeros = "file name contained an unexpected NUL byte";
    int shown = code;
#endif
    char number[32];
    V message = text_from(about);
    if (*about) add_c(&message, ": ");
    snprintf(number, sizeof number, " (os error %d)", shown);
    // No place of this runtime gives the system a bad address but `file_name`.
    add_c(&message, code == EFAULT ? no_zeros : strerror(code));
    if (code != EFAULT) add_c(&message, number);
    return failure(message);
}

// --- values that reach a place with a type ---

static int fit_all(const V *first, int64_t len, size_t step, const char *shape, V *wrong);

// The shape without the condition that stands before it.
static const char *behind_condition(const char *shape) {
    while (*shape == 'c') shape = strchr(shape, ';') + 1;
    return shape;
}

// The numbers of fewer than 64 bits that this letter stands for.
static bool is_within(int64_t n, char letter) {
    switch (letter) {
    case 'x': return n == (int8_t)n;
    case 'h': return n == (int16_t)n;
    case 'w': return n == (int32_t)n;
    case 'X': return n == (uint8_t)n;
    case 'H': return n == (uint16_t)n;
    case 'W': return n == (uint32_t)n;
    }
    return true;
}

// What stands behind `?` and conditions, if that is a letter for such numbers.
static char size_of_whole(const char *shape) {
    shape = behind_condition(shape);
    while (*shape == '?') shape = behind_condition(shape + 1);
    return *shape && strchr("xhwXHW", *shape) ? *shape : 0;
}

// How an array lies whose items have the shape, or `ANY_ITEMS` if they may be of several kinds.
static int layout_in(const char *shape) {
    shape = behind_condition(shape);
    while (*shape == '?') shape = behind_condition(shape + 1);
    switch (*shape) {
    case 'i': return INT_ITEMS;
    case 'f': return FLOAT_ITEMS;
    case 'x': return I8_ITEMS;
    case 'h': return I16_ITEMS;
    case 'w': return I32_ITEMS;
    case 'X': return U8_ITEMS;
    case 'H': return U16_ITEMS;
    case 'W': return U32_ITEMS;
    case 'g': return F32_ITEMS;
    default: return ANY_ITEMS;
    }
}

// Is it an array of numbers that lies in another way than one with items of this shape does?
static bool lies_wide(V v, const char *shape) {
    if (v.tag != T_ARRAY || !AS(Array, v)->len || !are_whole(v.b->type) && !are_floats(v.b->type)) return false;
    int layout = layout_in(shape);
    return layout != ANY_ITEMS && layout != v.b->type;
}

static int fit_numbers(const Array *a, const char *shape, V *wrong) {
    char letter = size_of_whole(shape);
    for (int64_t i = 0; i < a->len; i++) {
        int64_t n = item_of(a, i).i;
        if (is_within(n, letter)) continue;
        *wrong = INT(n);
        return OUTSIDE;
    }
    return FITS;
}

static int fit_of_range(const Range *range, const char *shape, V *wrong) {
    if (range->to <= range->from) return fit_of(INT(0), shape, wrong);
    int found = fit_of(INT(range->from), shape, wrong);
    return found >= MISFITS ? found : fit_of(INT(range->to - 1), shape, wrong);
}

// Whether `v` has the shape, whatever the conditions say: what the compiler says about shapes stands in `types.sr`. `wrong` becomes the part
// that does not fit.
LOCAL int fit_of(V v, const char *shape, V *wrong) {
    bool fits = false;
    shape = behind_condition(shape);
    switch (*shape) {
    case '*': return FITS;
    case '?': return is_absent(v) ? FITS : fit_of(v, shape + 1, wrong);
    case 'i':
        if (v.tag == T_CASE) return CONVERTS;
        fits = v.tag == T_INT;
        break;
    case 'f':
        if (v.tag == T_INT) return CONVERTS;
        fits = v.tag == T_FLOAT;
        break;
    case 'g':
        if (v.tag == T_INT || v.tag == T_FLOAT) return CONVERTS;
        break;
    case 'x': case 'h': case 'w': case 'X': case 'H': case 'W':
        if (v.tag != T_INT && v.tag != T_CASE) break;
        if (is_within(v.i, *shape)) return v.tag == T_INT ? FITS : CONVERTS;
        *wrong = INT(v.i);
        return OUTSIDE;
    case 'b': fits = v.tag == T_BOOL; break;
    case 's': fits = v.tag == T_TEXT; break;
    case 'd': fits = v.tag == T_DURATION; break;
    case 'n': fits = (v.tag == T_CASE || v.tag == T_STRUCT || v.tag == T_SUM) && v.type == atoi(shape + 1); break;
    case '[':
        if (v.tag == T_BYTES) {
            // Data from outside becomes a list where numbers are asked for.
            if (shape[1] == '*') return FITS;
            for (int64_t i = 0; i < AS(Bytes, v)->len; i++) {
                int found = fit_of(INT(AS(Bytes, v)->items[i]), shape + 1, wrong);
                if (found >= MISFITS) return found;
            }
            return CONVERTS;
        }
        if (v.tag == T_RANGE) return fit_of_range(AS(Range, v), shape + 1, wrong);
        if (v.tag == T_ARRAY && v.b->type != ANY_ITEMS) {
            if (!AS(Array, v)->len) return FITS;
            int found = FITS;
            if (are_whole(v.b->type) && size_of_whole(shape + 1)) {
                if (v.b->type != layout_in(shape + 1)) found = fit_numbers(AS(Array, v), shape + 1, wrong);
            } else {
                V first = item_of(AS(Array, v), 0);
                found = fit_of(first, shape + 1, wrong);
                drop(first);
                // All of them are rounded.
                if (found == CONVERTS && v.b->type == F32_ITEMS && layout_in(shape + 1) == F32_ITEMS) found = FITS;
            }
            return found == FITS && lies_wide(v, shape + 1) ? LIES_WIDE : found;
        }
        if (v.tag == T_ARRAY) return shape[1] == '*' ? FITS : fit_all(AS(Array, v)->items, AS(Array, v)->len, sizeof(V), shape + 1, wrong);
        break;
    case '{':
        if (v.tag == T_MAP) return shape[1] == '*' ? FITS : fit_all(&AS(Map, v)->entries->value, AS(Map, v)->len, sizeof(Entry), shape + 1, wrong);
        break;
    }
    if (fits) return FITS;
    *wrong = v;
    return MISFITS;
}

// Does `v` fit, without a conversion if `exactly`?
LOCAL bool suits(V v, const char *shape, bool exactly) {
    V wrong;
    int found = fit_of(v, shape, &wrong);
    return found <= LIES_WIDE || !exactly && found == CONVERTS;
}

// `step` is the number of bytes from one value to the next.
static int fit_all(const V *first, int64_t len, size_t step, const char *shape, V *wrong) {
    int found = FITS;
    for (int64_t i = 0; i < len; i++) {
        int one = fit_of(*(const V *)((const char *)first + (size_t)i * step), shape, wrong);
        if (one > found) found = one;
        if (one >= MISFITS) break;
    }
    return found;
}

// The numbers of an array with another layout, which they fit but for the digits that a smaller float leaves out.
static V numbers_as(V v, int layout) {
    const Array *a = AS(Array, v);
    V copy = array_laid_out(layout, a->len, a->len);
    for (int64_t i = 0; i < a->len; i++) {
        V item = item_of(a, i);
        put_item(AS(Array, copy), i, are_floats(layout) ? FLOAT(number(item)) : item);
    }
    drop(v);
    return copy;
}

// `v`, which passed the test, with its numbers as the shape says.
static V converted(V v, const char *shape) {
    shape = behind_condition(shape);
    if (*shape == '?') return is_absent(v) ? v : converted(v, shape + 1);
    if (*shape == 'i' || strchr("xhwXHW", *shape)) return v.tag == T_CASE ? INT(v.i) : v;
    if (*shape == 'f') return as_float(v);
    if (*shape == 'g') return FLOAT((double)(float)number(v));
    if (*shape == '[' && v.tag == T_RANGE) {
        char item = behind_condition(shape + 1)[0];
        if (item != 'f' && item != 'g') return v;
        Range *range = AS(Range, v);
        int64_t len = range_length(v);
        V list = array_laid_out(item == 'f' ? FLOAT_ITEMS : F32_ITEMS, len, len);
        for (int64_t i = 0; i < len; i++) put_item(AS(Array, list), i, FLOAT((double)(range->from + i)));
        drop(v);
        return list;
    }
    if (*shape == '[' && v.tag == T_BYTES) {
        const Bytes *bytes = AS(Bytes, v);
        V list = bare_list(U8_ITEMS, bytes->len, bytes->items);
        drop(v);
        return converted(list, shape);
    }
    if (*shape == '[' && v.b->type != ANY_ITEMS) {
        return lies_wide(v, shape + 1) ? numbers_as(v, layout_in(shape + 1)) : v;
    }
    if (*shape == '[') {
        Array *list = own_array(&v, 0);
        for (int64_t i = 0; i < list->len; i++) list->items[i] = converted(list->items[i], shape + 1);
        // The numbers in it may all be of one kind now.
        int layout = list->len ? layout_for(list->items[0]) : ANY_ITEMS;
        for (int64_t i = 0; i < list->len; i++) if (layout_for(list->items[i]) != layout) layout = ANY_ITEMS;
        if (layout == INT_ITEMS || layout == FLOAT_ITEMS) layout = layout_in(shape + 1);
        if (layout != ANY_ITEMS) relaid(&v, layout, 0);
    }
    if (*shape == '{') {
        Map *map = own_map(&v);
        for (int64_t i = 0; i < map->len; i++) map->entries[i].value = converted(map->entries[i].value, shape + 1);
    }
    return v;
}

[[noreturn, gnu::cold]] LOCAL void not_within(int64_t n, const char *name) { stop("expected `%s`, found `%lld`", name, (long long)n); }

[[noreturn, gnu::cold]] LOCAL void misfit(int found, V wrong, V v, const char *name) {
    if (found == OUTSIDE && (v.tag == T_INT || v.tag == T_CASE)) not_within(wrong.i, name);
    if (found == OUTSIDE) stop("expected `%s`, but it holds `%lld`", name, (long long)wrong.i);
    bool is_part = wrong.tag != v.tag || (v.tag >= T_TEXT && wrong.b != v.b);
    stop(is_part ? "expected `%s`, but it holds `%s`" : "expected `%s`, found `%s`", name, kind_name(wrong));
}

// Uses up `v`. `name` is the type that the place has.
LOCAL V fitted(V v, const char *shape, const char *name) {
    V wrong = NONE;
    int found = fit_of(v, shape, &wrong);
    if (found == FITS) return v;
    if (found >= MISFITS) misfit(found, wrong, v, name);
    return converted(v, shape);
}

// The type that has this shape, as it is written.
static const char *write_type(V *out, const char *shape) {
    static const char letters[] = "ifbsdxhwXHWg*";
    static const char *const names[] = {"i64", "f64", "bool", "str", "duration", "i8", "i16", "i32", "u8", "u16", "u32", "f32", "_"};
    const char *after = shape + 1;
    switch (*shape) {
    case '[':
        add_c(out, "[");
        after = write_type(out, after);
        add_c(out, "]");
        return after;
    case '{':
        add_c(out, "{str: ");
        after = write_type(out, after);
        add_c(out, "}");
        return after;
    case '?':
        after = write_type(out, after);
        add_c(out, "?");
        return after;
    case 'n':
        add_c(out, types[atoi(after)].shape.name);
        return strchr(after, ';') + 1;
    case 'c': {
        add_c(out, conditions[atoi(after)].name);
        V plain = text_from("");
        after = write_type(&plain, behind_condition(shape));
        drop(plain);
        return after;
    }
    }
    add_c(out, names[strchr(letters, *shape) - letters]);
    return after;
}

// Uses up `v`, which goes to the field `symbol` of `holder`, or to a place in it that is `depth` lists or maps deeper.
LOCAL V fitted_in(V v, V holder, int symbol, int depth) {
    if (holder.tag != T_STRUCT && holder.tag != T_SUM && holder.tag != T_CASE) return v;
    const Shape *of = shape_of(holder);
    int at = 0;
    while (at < of->len && of->fields[at] != symbol) at++;
    if (at == of->len) stop("a `%s` has no field `%s`", kind_name(holder), symbols[symbol]);
    const char *shape = of->holds[at];
    for (; depth > 0; depth--, shape++) {
        while (*shape == '?' || *shape == 'c') shape = *shape == '?' ? shape + 1 : behind_condition(shape);
        if (*shape != '[' && *shape != '{') return v;
    }
    V wrong = NONE;
    int found = fit_of(v, shape, &wrong);
    if (found != FITS) {
        V name = text_from("");
        write_type(&name, shape);
        if (found >= MISFITS) misfit(found, wrong, v, AS(Text, name)->bytes);
        drop(name);
        v = converted(v, shape);
    }
    return strchr(shape, 'c') ? meeting(v, shape) : v;
}

// What `err` is after `or err`; the place is empty then.
LOCAL V problem_of(V *place) {
    V message = place->tag == T_ERROR ? hold(AS(Error, *place)->message) : NONE;
    clear(place);
    return message;
}

// --- comparing ---

static inline bool is_list(V v) { return v.tag == T_ARRAY || v.tag == T_RANGE; }

static inline int64_t list_length(V v) { return v.tag == T_RANGE ? range_length(v) : AS(Array, v)->len; }

// An element of a list, for the caller.
static inline V in_list(V v, int64_t at) { return v.tag == T_RANGE ? INT(AS(Range, v)->from + at) : item_of(AS(Array, v), at); }

// --- types with a condition ---

LOCAL bool holds(V v, int id) { return truth(conditions[id].holds(v)); }

static V unmet(V v, int id) {
    V text = display(v);
    add_c(&text, " is not a "), add_c(&text, conditions[id].name);
    add_c(&text, ": `"), add_c(&text, conditions[id].written), add_c(&text, "` is false");
    return text;
}

// Stops the program if a value in `v`, which has this shape, does not meet a condition in it.
static void check_conditions(V v, const char *shape) {
    switch (*shape) {
    case '?':
        if (!is_absent(v)) check_conditions(v, shape + 1);
        break;
    case 'c':
        check_conditions(v, strchr(shape, ';') + 1);
        if (!holds(hold(v), atoi(shape + 1))) panic(unmet(v, atoi(shape + 1)));
        break;
    case '[':
        for (int64_t i = 0, len = list_length(v); i < len; i++) {
            V one = in_list(v, i);
            check_conditions(one, shape + 1);
            drop(one);
        }
        break;
    case '{':
        for (int64_t i = 0; i < AS(Map, v)->len; i++) check_conditions(AS(Map, v)->entries[i].value, shape + 1);
        break;
    }
}

LOCAL V meeting(V v, const char *shape) {
    check_conditions(v, shape);
    return v;
}

// `Month.of(v)`
LOCAL V tried(V v, int id) {
    if (holds(hold(v), id)) return v;
    V message = unmet(v, id);
    drop(v);
    return failure(message);
}

// `assert_eq` overlooks what a float loses by rounding.
static bool is_loose;

static bool same_lists(V a, V b) {
    int64_t len = list_length(a);
    if (len != list_length(b)) return false;
    bool are_same = true;
    for (int64_t i = 0; i < len && are_same; i++) {
        V x = in_list(a, i), y = in_list(b, i);
        are_same = same(x, y);
        drop(x), drop(y);
    }
    return are_same;
}

// A case without values stands for the same case with values.
static int64_t shorter(Slots *a, Slots *b) { return a->len < b->len ? a->len : b->len; }

static bool same_all(const V *a, const V *b, int64_t len) {
    for (int64_t i = 0; i < len; i++) if (!same(a[i], b[i])) return false;
    return true;
}

LOCAL bool same(V a, V b) {
    if (a.tag == T_FLOAT || b.tag == T_FLOAT) {
        bool numbers = (a.tag == T_FLOAT || a.tag == T_INT) && (b.tag == T_FLOAT || b.tag == T_INT);
        return numbers && (number(a) == number(b) || is_loose && fabs(number(a) - number(b)) < 1e-9);
    }
    if (own_of(a)->eq && type_number(a) == type_number(b)) {
        V found = own_binary(own_of(a)->eq, a, b);
        bool is_same = truth(found);
        drop(found);
        return is_same;
    }
    // A case without values counts as its position, and stands for the same case with values.
    if (a.tag == T_INT && b.tag == T_CASE || a.tag == T_CASE && b.tag == T_INT) return a.i == b.i;
    if (a.tag == T_CASE && b.tag == T_SUM) return is_case(b, a.type, (int)a.i);
    if (a.tag == T_SUM && b.tag == T_CASE) return is_case(a, b.type, (int)b.i);
    if (a.tag == T_SUM && b.tag == T_INT) return AS(Slots, a)->at == b.i;
    if (a.tag == T_INT && b.tag == T_SUM) return same(b, a);
    if (is_list(a) && is_list(b)) return same_lists(a, b);
    if (a.tag != b.tag || a.type != b.type) return false;
    if (a.tag < T_TEXT) return a.i == b.i;
    if (a.b == b.b) return true;
    switch (a.tag) {
    case T_TEXT: return same_text(AS(Text, a), AS(Text, b));
    case T_BYTES: return AS(Bytes, a)->len == AS(Bytes, b)->len && memcmp(AS(Bytes, a)->items, AS(Bytes, b)->items, (size_t)AS(Bytes, a)->len) == 0;
    case T_STRUCT: case T_SUM: return AS(Slots, a)->at == AS(Slots, b)->at && same_all(AS(Slots, a)->slots, AS(Slots, b)->slots, shorter(AS(Slots, a), AS(Slots, b)));
    case T_MAP: {
        Map *x = AS(Map, a), *y = AS(Map, b);
        if (x->len != y->len) return false;
        for (int64_t i = 0; i < x->len; i++) {
            Text *key = AS(Text, x->entries[i].key);
            int64_t at = entry_of(y, key->bytes, key->len, x->entries[i].hash);
            if (at < 0 || !same(x->entries[i].value, y->entries[at].value)) return false;
        }
        return true;
    }
    case T_ERROR: return same(AS(Error, a)->message, AS(Error, b)->message);
    case T_SHARED: return same(AS(Cell, a)->value, AS(Cell, b)->value);
    case T_FN: return AS(Function, a)->code == AS(Function, b)->code && !AS(Function, a)->len && !AS(Function, b)->len;
    default: return false;
    }
}

// -1, 0 or 1, and 2 when a number is not one.
LOCAL int order(V a, V b) {
    if (own_of(a)->cmp && type_number(a) == type_number(b)) {
        V found = own_binary(own_of(a)->cmp, a, b);
        return (integer(found) > 0) - (integer(found) < 0);
    }
    if (is_number(a) && is_number(b)) {
        if (a.tag == T_FLOAT || b.tag == T_FLOAT) {
            double x = number(a), y = number(b);
            return x < y ? -1 : x > y ? 1 : x == y ? 0 : 2;
        }
        return (a.i > b.i) - (a.i < b.i);
    }
    if (a.tag == T_TEXT && b.tag == T_TEXT) {
        int found = compare_text(AS(Text, a), AS(Text, b));
        return (found > 0) - (found < 0);
    }
    if (a.tag == T_BYTES && b.tag == T_BYTES) {
        int64_t x = AS(Bytes, a)->len, y = AS(Bytes, b)->len;
        int found = memcmp(AS(Bytes, a)->items, AS(Bytes, b)->items, (size_t)(x < y ? x : y));
        return found ? (found > 0) - (found < 0) : (x > y) - (x < y);
    }
    if (is_list(a) && is_list(b)) {
        int64_t x = list_length(a), y = list_length(b);
        for (int64_t i = 0; i < x && i < y; i++) {
            V one = in_list(a, i), other = in_list(b, i);
            int found = order(one, other);
            drop(one), drop(other);
            if (found) return found;
        }
        return (x > y) - (x < y);
    }
    if (a.tag == T_DURATION && b.tag == T_DURATION) return (a.i > b.i) - (a.i < b.i);
    stop("cannot compare %s with %s", kind_name(a), kind_name(b));
}

// Is an arm taken whose pattern is a condition, or a value to compare with?
LOCAL bool matches(V subject, V pattern) { return pattern.tag == T_BOOL ? pattern.i : same(subject, pattern); }

// --- showing ---

// Parts of parts are shown down to this depth.
enum { DEPTH_LIMIT = 32 };

static void show(V *out, V v, bool quote, int depth);

static void show_text(V *out, Text *t) {
    add_c(out, "\"");
    int64_t from = 0;
    for (int64_t i = 0; i < t->len; i++) {
        const char *escape;
        switch (t->bytes[i]) {
        case '\\': escape = "\\\\"; break;
        case '"': escape = "\\\""; break;
        case '\n': escape = "\\n"; break;
        case '\r': escape = "\\r"; break;
        case '\t': escape = "\\t"; break;
        default: continue;
        }
        add_bytes(out, t->bytes + from, i - from);
        add_c(out, escape);
        from = i + 1;
    }
    add_bytes(out, t->bytes + from, t->len - from);
    add_c(out, "\"");
}

// The digits of `text`, as in "1.25e+03", plus one in the last of its `count` places.
static void next_digits(char text[48], int count) {
    int64_t whole = 0;
    char *c = text;
    for (; *c != 'e'; c++) if (*c >= '0' && *c <= '9') whole = whole * 10 + (*c - '0');
    int exponent = atoi(c + 1);
    char digits[24];
    int n = snprintf(digits, sizeof digits, "%lld", (long long)whole + 1);
    snprintf(text, 48, "%c.%se%d", digits[0], digits + 1, exponent + n - count);
}

// The shortest digits that give `x` again, which is finite and not 0, and the exponent of the first one.
// Of two that are as near to it, `up` takes the larger one, as `print` does, and JSON the even one.
static int shortest(double x, char plain[24], int *exponent, bool up) {
    char text[48], longer[80], next[48];
    x = fabs(x);
    // All numbers of 15 digits are different, except for the smallest ones.
    int count = x < 0x1p-1022 ? 1 : 15, half;
    for (; count < 17; count++) {
        snprintf(text, sizeof text, "%.*e", count - 1, x);
        if (strtod(text, nullptr) == x) break;
        // The numbers below a power of two are closer to it, so the next one may be right.
        if (count == 16 && frexp(x, &half) == 0.5) {
            next_digits(text, count);
            if (strtod(text, nullptr) == x) { up = false; break; }
        }
    }
    if (count == 17) snprintf(text, sizeof text, "%.16e", x);
    if (up && count >= 16) {
        snprintf(longer, sizeof longer, "%.*e", count + 40, x);
        if (longer[count + 1] == '5' && strspn(longer + count + 2, "0") == 40 && !strncmp(longer, text, (size_t)count + 1)) {
            memcpy(next, text, sizeof next);
            next_digits(next, count);
            if (strtod(next, nullptr) == x) memcpy(text, next, sizeof text);
        }
    }
    int n = 0;
    char *c = text;
    for (; *c != 'e'; c++) if (*c >= '0' && *c <= '9') plain[n++] = *c;
    *exponent = atoi(c + 1);
    while (n > 1 && plain[n - 1] == '0') n--;
    return n;
}

// The `n` digits of a number whose first one has this exponent.
static void add_plain(V *out, const char *plain, int n, int exponent) {
    char text[400], *to = text;
    if (exponent < 0) {
        *to++ = '0';
        *to++ = '.';
        for (int i = -1; i > exponent; i--) *to++ = '0';
    }
    for (int i = 0; i < n || i <= exponent; i++) {
        *to++ = i < n ? plain[i] : '0';
        if (i == exponent && i + 1 < n) *to++ = '.';
    }
    *to = 0;
    add_c(out, text);
}

// `x` as `print` shows it, never with an exponent.
static void show_float(V *out, double x) {
    char text[400], plain[24];
    if (isnan(x)) { add_c(out, "NaN"); return; }
    if (isinf(x)) { add_c(out, x < 0 ? "-inf" : "inf"); return; }
    if (x == trunc(x) && fabs(x) < 1e15) {
        snprintf(text, sizeof text, "%lld", (long long)x);
        add_c(out, text);
        return;
    }
    int exponent, n = shortest(x, plain, &exponent, true);
    add_c(out, x < 0 ? "-" : "");
    add_plain(out, plain, n, exponent);
}

static void show_slots(V *out, V v, int depth) {
    const Shape *shape = shape_of(v);
    add_c(out, "{");
    for (int i = 0; i < shape->len; i++) {
        int at = shape->order[i];
        if (i) add_c(out, ", ");
        add_c(out, symbols[shape->fields[at]]);
        add_c(out, ": ");
        show(out, AS(Slots, v)->slots[at], true, depth + 1);
    }
    add_c(out, "}");
}

// Adds what the type itself says about `v`, if it does.
static bool show_own(V *out, V v, bool inside) {
    const Own *own = own_of(v);
    Code *code = inside && own->debug ? own->debug : own->display ? own->display : own->to_str;
    if (!code) return false;
    V text = own_unary(code, v);
    add_bytes(out, as_text(text)->bytes, as_text(text)->len);
    drop(text);
    return true;
}

// The name of the type of `v` in its text.
static const char *shown_name(V v) { return types[v.type].shape.name; }

static int number_of(const Function *function) {
    const Numbered *found = numbered;
    while (found->code && found->code != function->code) found++;
    return found->number;
}

static void show_parts(V *out, V v, bool quote, int depth);

// `quote`: it is a part of another value.
static void show(V *out, V v, bool quote, int depth) {
    if (depth > DEPTH_LIMIT) add_c(out, "...");
    else if (!show_own(out, v, quote)) show_parts(out, v, quote, depth);
}

static void show_parts(V *out, V v, bool quote, int depth) {
    char digits[32];
    switch (v.tag) {
    case T_NONE: add_c(out, "none"); break;
    case T_BOOL: add_c(out, v.i ? "true" : "false"); break;
    case T_INT:
        add_bytes(out, digits, number_as_text(digits, v.i));
        break;
    case T_FLOAT: show_float(out, v.f); break;
    case T_DURATION:
        add_bytes(out, digits, snprintf(digits, sizeof digits, "%lldns", (long long)v.i));
        break;
    case T_TEXT:
        if (quote) show_text(out, AS(Text, v));
        else add_bytes(out, AS(Text, v)->bytes, AS(Text, v)->len);
        break;
    case T_ARRAY:
        add_c(out, "[");
        for (int64_t i = 0; i < AS(Array, v)->len; i++) {
            if (i) add_c(out, ", ");
            V one = item_of(AS(Array, v), i);
            show(out, one, true, depth + 1);
            drop(one);
        }
        add_c(out, "]");
        break;
    case T_MAP: {
        Map *m = in_order(v);
        add_c(out, "{");
        for (int64_t i = 0; i < m->len; i++) {
            if (i) add_c(out, ", ");
            show(out, m->entries[i].key, false, depth);
            add_c(out, ": ");
            show(out, m->entries[i].value, true, depth + 1);
        }
        add_c(out, "}");
        break;
    }
    case T_STRUCT:
        add_c(out, shown_name(v));
        show_slots(out, v, depth);
        break;
    case T_CASE: case T_SUM:
        add_c(out, shown_name(v));
        add_c(out, ".");
        add_c(out, shape_of(v)->name);
        if (v.tag == T_SUM && AS(Slots, v)->len) show_slots(out, v, depth);
        break;
    case T_ERROR:
        add_c(out, "error(");
        show_text(out, AS(Text, AS(Error, v)->message));
        add_c(out, ")");
        break;
    case T_RANGE:
        show(out, INT(AS(Range, v)->from), false, depth);
        add_c(out, "..");
        show(out, INT(AS(Range, v)->to), false, depth);
        break;
    case T_FN: {
        const Function *f = AS(Function, v);
        int size = f->len ? snprintf(digits, sizeof digits, "closure#%d[%lld]", number_of(f), (long long)f->len)
            : snprintf(digits, sizeof digits, "fn#%d", number_of(f));
        add_bytes(out, digits, size);
        break;
    }
    case T_BYTES: add_bytes(out, digits, snprintf(digits, sizeof digits, "bytes[%lld]", (long long)AS(Bytes, v)->len)); break;
    case T_CHAN: add_bytes(out, digits, snprintf(digits, sizeof digits, "chan(len=%lld)", (long long)AS(Channel, v)->len)); break;
    case T_TASK: add_bytes(out, digits, snprintf(digits, sizeof digits, "task(%lld)", (long long)AS(Task, v)->id)); break;
    case T_SHARED:
        add_c(out, "shared(");
        show(out, AS(Cell, v)->value, true, depth + 1);
        add_c(out, ")");
        break;
    }
}

LOCAL V display(V v) {
    if (v.tag == T_TEXT) return hold(v);
    V out = text_with_room(0, 24);
    show(&out, v, false, 0);
    return out;
}

// `x.debug()`
static V debugged(V v) {
    if (own_of(v)->debug) return own_unary(own_of(v)->debug, v);
    V out = text_with_room(0, 24);
    show_parts(&out, v, true, 0);
    return out;
}

static int64_t hash_of_text(V text) {
    uint64_t hash = 14695981039346656037u;
    for (int64_t i = 0; i < AS(Text, text)->len; i++) hash = (hash ^ (unsigned char)AS(Text, text)->bytes[i]) * 1099511628211u;
    drop(text);
    return (int64_t)hash;
}

static bool holds_hash(V v) {
    if (own_of(v)->hash) return true;
    if (v.tag == T_ARRAY && v.b->type != ANY_ITEMS) {
        if (v.b->type < FLAT_ITEMS || !AS(Array, v)->len) return false;
        V first = item_of(AS(Array, v), 0);
        bool found = holds_hash(first);
        drop(first);
        return found;
    }
    const V *parts = v.tag == T_ARRAY ? AS(Array, v)->items : v.tag == T_STRUCT || v.tag == T_SUM ? AS(Slots, v)->slots : nullptr;
    int64_t len = v.tag == T_ARRAY ? AS(Array, v)->len : parts ? AS(Slots, v)->len : 0;
    for (int64_t i = 0; i < len; i++) if (holds_hash(parts[i])) return true;
    for (int64_t i = 0; v.tag == T_MAP && i < AS(Map, v)->len; i++) if (holds_hash(AS(Map, v)->entries[i].value)) return true;
    return false;
}

// Of the text of a value; where a type inside has its own hash, of the hashes of the parts.
static int64_t hash_value(V v) {
    if (own_of(v)->hash) {
        V hash = own_unary(own_of(v)->hash, v);
        return integer(hash);
    }
    if (!has_hash || !holds_hash(v)) return hash_of_text(display(v));
    V all = array_with_room(0, 4), opening = text_from(v.tag == T_ARRAY ? "[" : "{");
    if (v.tag == T_STRUCT || v.tag == T_SUM) {
        assign(&opening, text_from(shown_name(v)));
        if (v.tag == T_SUM) add_c(&opening, "."), add_c(&opening, shape_of(v)->name);
        add_c(&opening, "{");
    }
    push(&all, opening);
    for (int64_t i = 0; v.tag == T_ARRAY && i < AS(Array, v)->len; i++) push(&all, INT(hash_value(AS(Array, v)->items[i])));
    for (int64_t i = 0; v.tag == T_MAP && i < in_order(v)->len; i++) push(&all, INT(hash_value(AS(Map, v)->entries[i].value)));
    if (v.tag == T_STRUCT || v.tag == T_SUM) {
        for (int64_t i = 0; i < AS(Slots, v)->len; i++) push(&all, INT(hash_value(AS(Slots, v)->slots[shape_of(v)->order[i]])));
    }
    V text = display(all);
    drop(all);
    return hash_of_text(text);
}

LOCAL V joined(int64_t len, const V *parts) {
    int64_t room = 0;
    for (int64_t i = 0; i < len; i++) room += parts[i].tag == T_TEXT ? AS(Text, parts[i])->len : 16;
    V out = text_with_room(0, room);
    for (int64_t i = 0; i < len; i++) show(&out, parts[i], false, 0);
    return out;
}

// `place = "{place}…"`: a text grows where it is.
LOCAL void add_texts(V *place, int64_t len, const V *parts) {
    if (place->tag != T_TEXT) assign(place, display(*place));
    for (int64_t i = 0; i < len; i++) show(place, parts[i], false, 0);
}

static Task *now;

LOCAL void print(V v) {
    V text = display(v);
    if (!now->is_quiet) {
        print_bytes(AS(Text, text)->bytes, AS(Text, text)->len);
        print_bytes("\n", 1);
        if (is_terminal) send_printed();
    }
    drop(text);
}

LOCAL void assert_same(V a, V b) {
    is_loose = true;
    if (!same(a, b)) stop("assertion failed\n   left: %s\n  right: %s", AS(Text, debugged(a))->bytes, AS(Text, debugged(b))->bytes);
    is_loose = false;
}

// Methods that every value has. The arguments belong to them.

LOCAL V common_display(V v) {
    V text = display(v);
    drop(v);
    return text;
}

LOCAL V common_to_str(V v) { return common_display(v); }

LOCAL V common_debug(V v) {
    V text = debugged(v);
    drop(v);
    return text;
}

LOCAL V common_hash(V v) {
    int64_t hash = hash_value(v);
    drop(v);
    return INT(hash);
}

LOCAL V common_clone(V v) { return v; }

LOCAL V common_eq(V a, V b) {
    bool is_same = same(a, b);
    drop(a), drop(b);
    return BOOL(is_same);
}

LOCAL V common_cmp(V a, V b) {
    int found = order(a, b);
    drop(a), drop(b);
    return INT(found == 2 ? 0 : found);
}

LOCAL V common_abs(V v) {
    if (v.tag == T_DURATION) return v.i < 0 ? minus(DURATION(0), v) : v;
    need_number(v);
    if (v.tag == T_FLOAT) return FLOAT(fabs(v.f));
    return INT(v.i < 0 ? (int64_t)(0 - (uint64_t)v.i) : v.i);
}

LOCAL V common_round(V v, V places) {
    need_number(v);
    double factor = pow(10, (double)integer(places));
    return FLOAT(round(number(v) * factor) / factor);
}

// --- parts of values ---

// A text counts its bytes here, although its elements are characters.
// --- tasks ---

// A task runs until it waits for something; then another one goes on. Each has a stack of its own.

enum { GUARD = 1 << 16, KEPT_STACKS = 16 };
#define MAIN_STACK ((size_t)1 << 28)
#define TASK_STACK ((size_t)1 << 26)

// The values of the module that functions change.
extern V *const module_values[];
extern const int module_count;

static Task main_task, *now = &main_task;

// What the host does beside the tasks, as soon as `file` is ready or that time has come.
typedef struct Helper {
    struct Helper *next;
    int file;
    int64_t wakes_at;
    void (*work)(struct Helper *);
} Helper;

static Helper *helpers;
static Task *first_ready, *last_ready, *sleepers, *watchers, *gone;
static void *stacks[KEPT_STACKS];
static int stack_count;

static int64_t clock_now(void) {
    struct timespec time;
#ifdef __APPLE__
    // The other one counts whole microseconds there.
    clock_gettime(CLOCK_MONOTONIC_RAW, &time);
#else
    clock_gettime(CLOCK_MONOTONIC, &time);
#endif
    return (int64_t)time.tv_sec * 1000000000 + time.tv_nsec;
}

static void begin_ring(Wait *ring) { *ring = (Wait){.before = ring, .after = ring}; }

static void join_ring(Wait *ring, Wait *place) {
    *place = (Wait){.before = ring->before, .after = ring, .task = now};
    ring->before->after = place;
    ring->before = place;
}

static void leave_ring(Wait *place) {
    place->before->after = place->after;
    place->after->before = place->before;
}

static void make_ready(Task *task) {
    if (task->is_ready || task->is_over) return;
    task->is_ready = true;
    task->next = nullptr;
    if (first_ready) last_ready->next = task;
    else first_ready = task;
    last_ready = task;
}

static void wake_first(Wait *ring) { if (ring->after != ring) make_ready(ring->after->task); }
static void wake_all(Wait *ring) { for (Wait *at = ring->after; at != ring; at = at->after) make_ready(at->task); }

// The task that runs goes on at that time, if nothing wakes it before.
static void sleep_until(int64_t time) {
    Task **at = &sleepers;
    while (*at && (*at)->wakes_at <= time) at = &(*at)->next_sleeper;
    now->wakes_at = time;
    now->next_sleeper = *at;
    *at = now;
}

static void wake_up(void) {
    Task **at = &sleepers;
    while (*at && *at != now) at = &(*at)->next_sleeper;
    if (*at) *at = now->next_sleeper;
}

static bool look_away(void) {
    Task **at = &watchers;
    while (*at && *at != now) at = &(*at)->next_watcher;
    if (!*at) return false;
    *at = now->next_watcher;
    return true;
}

// When the first helper has to work even if its file is not ready.
static int64_t next_help(void) {
    int64_t time = INT64_MAX;
    for (Helper *h = helpers; h; h = h->next) if (h->wakes_at < time) time = h->wakes_at;
    return time;
}

// Looks at the files that tasks and helpers wait for, at most that long, or without an end if it is negative.
static void look_at_files(int64_t time) {
    static struct pollfd *all;
    static int64_t room;
    int64_t count = 0, helper_count = 0;
    for (Task *task = watchers; task; task = task->next_watcher) {
        if (count + task->file_count > room) all = room_for(all, (size_t)(room = (count + task->file_count) * 2) * sizeof *all);
        memcpy(all + count, task->files, (size_t)task->file_count * sizeof *all);
        count += task->file_count;
    }
    for (Helper *h = helpers; h; h = h->next, helper_count++) {
        if (count + helper_count == room) all = room_for(all, (size_t)(room = (room + 1) * 2) * sizeof *all);
        all[count + helper_count] = (struct pollfd){h->file, POLLIN, 0};
    }
    int limit = time < 0 || time / 1000000 >= INT32_MAX ? -1 : (int)((time + 999999) / 1000000);
    int found_count = poll(all, (nfds_t)(count + helper_count), limit);
    if (found_count < 0) return;
    struct pollfd *from = all + count;
    int64_t time_now = helpers ? clock_now() : 0;
    for (Helper *h = helpers, *next; h; h = next, from++) {
        next = h->next;
        if (from->revents || h->wakes_at <= time_now) h->work(h);
    }
    if (found_count == 0) return;
    from = all;
    for (Task **at = &watchers, *task; (task = *at); from += task->file_count) {
        bool found = false;
        for (int i = 0; i < task->file_count; i++) found |= (task->files[i].revents = from[i].revents) != 0;
        if (found) make_ready(task), *at = task->next_watcher;
        else at = &task->next_watcher;
    }
}

#if defined HAS_KQUEUE || defined _WIN32
// The tasks that wait for this file go on: here the end of a socket that is not connected wakes nobody.
static void wake_watchers(int file) {
    for (Task **at = &watchers, *task; (task = *at);) {
        bool found = false;
        for (int i = 0; i < task->file_count; i++) if (task->files[i].fd == file) task->files[i].revents = POLLHUP, found = true;
        if (found) make_ready(task), *at = task->next_watcher;
        else at = &task->next_watcher;
    }
}
#endif

static Task *next_ready(void) {
    static int turns;
    // Tasks that never wait must not keep those from going on that wait for a file.
    if ((watchers || helpers) && first_ready && ++turns % 64 == 0) look_at_files(0);
    for (;;) {
        for (int64_t time = sleepers ? clock_now() : 0; sleepers && sleepers->wakes_at <= time; sleepers = sleepers->next_sleeper) make_ready(sleepers);
        if (first_ready) break;
        send_printed();
        if (!sleepers && !watchers) {
            fputs("error: every task waits for another one\n", stderr);
            exit(1);
        }
        int64_t end = sleepers ? sleepers->wakes_at : INT64_MAX, help = next_help();
        if (help < end) end = help;
        int64_t left = end == INT64_MAX ? -1 : end - clock_now();
        if (end < INT64_MAX && left < 0) left = 0;
        if (watchers || helpers) look_at_files(left);
        else if (left > 0) nanosleep(&(struct timespec){.tv_sec = left / 1000000000, .tv_nsec = left % 1000000000}, nullptr);
    }
    Task *task = first_ready;
    first_ready = task->next;
    task->is_ready = false;
    return task;
}

#ifdef _WIN32

// The stack comes with the fiber.
static void *new_stack(size_t) { return nullptr; }

static void go_to(Place *from, Place *to) {
    *from = IsThreadAFiber() ? GetCurrentFiber() : ConvertThreadToFiberEx(nullptr, FIBER_FLAG_FLOAT_SWITCH);
    SwitchToFiber(*to);
}

static void WINAPI begin_fiber(void *code) {
    // So much is left for `on_fault` when the stack is full.
    ULONG room = 1 << 14;
    SetThreadStackGuarantee(&room);
    ((void (*)(void))code)();
}

static void set_out(Place *place, void *, size_t size, void (*code)(void)) {
    *place = CreateFiberEx(GUARD, size, FIBER_FLAG_FLOAT_SWITCH, begin_fiber, (void *)code);
    if (!*place) stop("there is no room for the stack of a task");
}

static void leave_stack(Task *task) { DeleteFiber(task->place); }

#else

static void leave_stack(Task *task) {
    if (stack_count < KEPT_STACKS) stacks[stack_count++] = task->stack;
    else munmap(task->stack, TASK_STACK);
}

static void *new_stack(size_t size) {
    if (size == TASK_STACK && stack_count) return stacks[--stack_count];
    void *stack = mmap(nullptr, size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0);
    if (stack == MAP_FAILED) stop("there is no room for the stack of a task");
    mprotect(stack, GUARD, PROT_NONE);
    return stack;
}

#ifdef OWN_SWITCH

// Keeps the registers that belong to the caller on its stack, whose top goes to `from`, and goes on at `to`.
void switch_stacks(Place *from, Place to) __asm__("super_switch_stacks");

#ifdef __aarch64__
__asm__(
    ".text\n.p2align 4\nsuper_switch_stacks:\n"
    "sub sp, sp, #160\n"
    "stp x19, x20, [sp]\nstp x21, x22, [sp, #16]\nstp x23, x24, [sp, #32]\nstp x25, x26, [sp, #48]\nstp x27, x28, [sp, #64]\n"
    "stp x29, x30, [sp, #80]\nstp d8, d9, [sp, #96]\nstp d10, d11, [sp, #112]\nstp d12, d13, [sp, #128]\nstp d14, d15, [sp, #144]\n"
    "mov x9, sp\nstr x9, [x0]\nmov sp, x1\n"
    "ldp x19, x20, [sp]\nldp x21, x22, [sp, #16]\nldp x23, x24, [sp, #32]\nldp x25, x26, [sp, #48]\nldp x27, x28, [sp, #64]\n"
    "ldp x29, x30, [sp, #80]\nldp d8, d9, [sp, #96]\nldp d10, d11, [sp, #112]\nldp d12, d13, [sp, #128]\nldp d14, d15, [sp, #144]\n"
    "add sp, sp, #160\nret\n"
);
enum { KEPT_WORDS = 20, RETURN_WORD = 11 };
#else
__asm__(
    ".text\n.p2align 4\nsuper_switch_stacks:\n"
    "pushq %rbp\npushq %rbx\npushq %r12\npushq %r13\npushq %r14\npushq %r15\n"
    "movq %rsp, (%rdi)\nmovq %rsi, %rsp\n"
    "popq %r15\npopq %r14\npopq %r13\npopq %r12\npopq %rbx\npopq %rbp\nretq\n"
);
// The last word is where a call would have put the way back.
enum { KEPT_WORDS = 8, RETURN_WORD = 6 };
#endif

static void set_out(Place *place, void *stack, size_t size, void (*code)(void)) {
    uintptr_t *top = (uintptr_t *)((char *)stack + size) - KEPT_WORDS;
    memset(top, 0, KEPT_WORDS * sizeof *top);
    top[RETURN_WORD] = (uintptr_t)code;
    *place = top;
}

static void go_to(Place *from, Place *to) { switch_stacks(from, *to); }

#else

static void go_to(Place *from, Place *to) { swapcontext(from, to); }

static void set_out(Place *place, void *stack, size_t size, void (*code)(void)) {
    getcontext(place);
    place->uc_stack = (stack_t){.ss_sp = stack, .ss_size = size};
    place->uc_link = nullptr;
    makecontext(place, code, 0);
}

#endif
#endif

// After a switch: the one before may have been at its end.
static void clear_gone(void) {
    Task *task = gone;
    if (!task) return;
    gone = nullptr;
    leave_stack(task);
    free(task->copies);
    drop((V){.tag = T_TASK, .b = &task->head});
}

static void run_task(void);

// Gives up until another task has made this one ready.
static void rest(void) {
    Task *before = now, *task = next_ready();
    if (task == before) return;
    for (int i = 0; i < module_count; i++) {
        if (!before->copies) before->copies = room_for(nullptr, (size_t)module_count * sizeof(V));
        before->copies[i] = *module_values[i];
        *module_values[i] = task->copies[i];
    }
    before->released = waiting;
    before->was_loose = is_loose;
    waiting = task->released;
    is_loose = task->was_loose;
    now = task;
    if (!task->has_begun) set_out(&task->place, task->stack = new_stack(TASK_STACK), TASK_STACK, run_task);
    task->has_begun = true;
    go_to(&before->place, &task->place);
    clear_gone();
}

static void wait_in(Wait *ring) {
    Wait here;
    join_ring(ring, &here);
    rest();
    leave_ring(&here);
}

// Lets the others that can go on do so first.
static void let_others(void) {
    if (!first_ready && !sleepers && !watchers) return;
    make_ready(now);
    rest();
}

// Until one of the files is ready or `end` is over; other tasks run meanwhile. False if the time is over.
static bool await_files(struct pollfd *files, int count, int64_t end) {
    now->files = files;
    now->file_count = count;
    now->next_watcher = watchers;
    watchers = now;
    if (end < INT64_MAX) sleep_until(end);
    rest();
    if (end < INT64_MAX) wake_up();
    return !look_away();
}

static bool close_handle(int64_t id);

// Answers the clients of the servers, whose program has failed. Gives the status that it ends with.
static int end_servers(void);

static V result_of(V work);

static void run_task(void) {
    clear_gone();
    Task *self = now;
    self->bottom = __builtin_frame_address(0);
    if (!setjmp(self->end)) self->result = result_of(self->work);
    clear(&self->work);
    while (self->scope) {
        Scope *scope = self->scope;
        self->scope = scope->outer;
        drop(scope->tasks);
        free(scope);
    }
    Task *tries_for = self->tries_for;
    for (int i = 0; i < module_count; i++) {
        if (tries_for) assign(&tries_for->copies[i], taken(module_values[i]));
        else clear(module_values[i]);
    }
    self->is_over = true;
    while (tries_for && tries_for != &main_task && self->closes.tag == T_ARRAY && AS(Array, self->closes)->len) {
        if (tries_for->closes.tag == T_NONE) tries_for->closes = array(0, nullptr);
        push(&tries_for->closes, popped(&self->closes));
    }
    while (!tries_for && self->closes.tag == T_ARRAY && AS(Array, self->closes)->len) close_handle(popped(&self->closes).i);
    clear(&self->closes);
    clear(&self->note);
    wake_all(&self->awaiting);
    gone = self;
    rest();
}

// What the function that a failing task leaves has held, the last variable first, and where its frame is.
static V left = NONE;
static uintptr_t left_frame;

static void leave_behind(V *place);

LOCAL void leave(V *place) {
    if (!now->is_failing) clear(place);
    else if (place->tag >= T_TEXT) leave_behind(place);
}

// The variables of a function let go of what they hold in their order.
static void drop_left(void) {
    if (left.tag != T_ARRAY) return;
    V all = taken(&left);
    now->is_failing = false;
    for (int64_t i = AS(Array, all)->len; i-- > 0;) clear(&AS(Array, all)->items[i]);
    now->is_failing = true;
    drop(all);
}

static void enter_left(uintptr_t frame) {
    if (frame != left_frame) drop_left();
    left_frame = frame;
    if (left.tag != T_ARRAY) left = array(0, nullptr);
}

[[noreturn]] static void end_failing(void) {
    clear(&left);
    now->is_failing = false;
    waiting = nullptr;
    is_loose = false;
    longjmp(now->end, 1);
}

#ifdef _WIN32

// Here nobody tells of the functions that a failing task leaves. So the variables look where they are, and the function
// that began it all has one of its own.

// The function of a variable is the first one whose frame ends above it.
typedef struct { uintptr_t place, frame; } Look;

static _Unwind_Reason_Code look_out(struct _Unwind_Context *context, void *to) {
    Look *look = to;
    look->frame = _Unwind_GetCFA(context);
    return look->frame <= look->place ? _URC_NO_REASON : _URC_END_OF_STACK;
}

static void leave_behind(V *place) {
    Look look = {.place = (uintptr_t)place};
    _Unwind_Backtrace(look_out, &look);
    enter_left(look.frame);
    push(&left, taken(place));
}

static void leave_work(char *) {
    if (now->is_failing) drop_left(), end_failing();
}

[[gnu::noinline]] static V result_of(V work) {
    [[gnu::cleanup(leave_work)]] char outermost;
    __asm__ volatile("" :: "r"(&outermost));
    return called(work, 0, nullptr);
}

static _Unwind_Reason_Code unwound(int, _Unwind_Action, _Unwind_Exception_Class, struct _Unwind_Exception *, struct _Unwind_Context *, void *) { return _URC_NO_REASON; }

#else

static void leave_behind(V *place) { push(&left, taken(place)); }
static V result_of(V work) { return called(work, 0, nullptr); }

static _Unwind_Reason_Code unwound(int, _Unwind_Action actions, _Unwind_Exception_Class, struct _Unwind_Exception *, struct _Unwind_Context *context, void *) {
    uintptr_t frame = _Unwind_GetCFA(context);
    enter_left(frame);
    if (actions & _UA_END_OF_STACK || (const char *)frame > now->bottom) end_failing();
    return _URC_NO_REASON;
}

#endif

// The end of the program, or only of the task that runs. That one drops all that it holds.
[[noreturn, gnu::cold]] static void failed(const char *kind, const char *text, int64_t len) {
    if (now == &main_task) {
        send_printed();
        fprintf(stderr, "error: %s", kind);
        fwrite(text, 1, (size_t)len, stderr);
        fputc('\n', stderr);
        exit(end_servers());
    }
    free(now->failure);
    now->failure = room_for(nullptr, strlen(kind) + (size_t)len + 1);
    strcpy(now->failure, kind);
    strncat(now->failure, text, (size_t)len);
    now->is_failing = true;
    _Unwind_ForcedUnwind(&now->unwinding, unwound, nullptr);
    abort();
}

LOCAL V started(V work) {
    static int64_t count;
    Task *task = block_for(sizeof(Task));
    *task = (Task){.head.cells = task->head.cells};
    V made_task = made(task, T_TASK, 0);
    task->id = ++count;
    task->work = work;
    task->is_quiet = now->is_quiet;
    begin_ring(&task->awaiting);
    if (module_count) task->copies = room_for(nullptr, (size_t)module_count * sizeof(V));
    for (int i = 0; i < module_count; i++) task->copies[i] = hold(*module_values[i]);
    // Until its end the task holds itself.
    hold(made_task);
    make_ready(task);
    if (now->scope) push(&now->scope->tasks, hold(made_task));
    return made_task;
}

static void await_end(Task *task) {
    task->is_awaited = true;
    while (!task->is_over) wait_in(&task->awaiting);
}

// How a call of `work` ends: "" if it gives `true`, "-" if it gives `false`, and "!" if it fails. It runs as a task,
// whose failure ends only that. What it changes in the module stays, and what it prints is not shown.
LOCAL V host_sys_attempt(V work) {
    if (work.tag != T_FN) {
        drop(work);
        return text_from("!");
    }
    Scope *scope = now->scope;
    now->scope = nullptr;
    HELD V attempt = started(work);
    now->scope = scope;
    Task *task = (Task *)attempt.b;
    task->tries_for = now;
    task->is_quiet = true;
    await_end(task);
    return text_from(task->failure ? "!" : truth(task->result) ? "" : "-");
}

LOCAL V awaited(V v) {
    if (v.tag != T_TASK) return hold(v);
    Task *task = (Task *)v.b;
    await_end(task);
    if (task->failure) failed("", task->failure, (int64_t)strlen(task->failure));
    return hold(task->result);
}

LOCAL void enter_scope(void) {
    Scope *scope = room_for(nullptr, sizeof(Scope));
    *scope = (Scope){.outer = now->scope, .tasks = array(0, nullptr)};
    now->scope = scope;
}

// Waits for all tasks of the scope, and then fails if one of them did.
LOCAL void leave_scope(void) {
    Scope *scope = now->scope;
    now->scope = scope->outer;
    V tasks = scope->tasks;
    free(scope);
    HELD V failure = NONE;
    for (int64_t i = 0; i < AS(Array, tasks)->len; i++) {
        Task *task = (Task *)AS(Array, tasks)->items[i].b;
        await_end(task);
        if (task->failure && failure.tag == T_NONE) failure = text_from(task->failure);
    }
    drop(tasks);
    if (failure.tag == T_TEXT) failed("", AS(Text, failure)->bytes, AS(Text, failure)->len);
}

// --- channels ---

LOCAL V channel(V room) {
    Channel *c = block_for(sizeof(Channel));
    int64_t wanted = integer(room);
    *c = (Channel){.head.cells = c->head.cells, .room = wanted > 1 ? wanted : 1};
    begin_ring(&c->receivers);
    begin_ring(&c->senders);
    return made(c, T_CHAN, 0);
}

// Who waits for what is there now can go on.
static void pass_on(Channel *c) {
    if (c->len || c->is_closed) wake_first(&c->receivers);
    if (c->len < c->room || c->is_closed) wake_first(&c->senders);
}

static bool put(Channel *c, V v) {
    if (c->is_closed) {
        drop(v);
        return false;
    }
    if (c->len == c->size) {
        int64_t size = c->size ? c->size * 2 : 8;
        V *items = room_for(nullptr, (size_t)size * sizeof(V));
        for (int64_t i = 0; i < c->len; i++) items[i] = c->items[(c->first + i) % c->size];
        free(c->items);
        c->items = items;
        c->size = size;
        c->first = 0;
    }
    c->items[(c->first + c->len++) % c->size] = v;
    pass_on(c);
    return true;
}

static V next_message(Channel *c) {
    V v = c->items[c->first];
    c->first = (c->first + 1) % c->size;
    c->len--;
    pass_on(c);
    return v;
}

static const V no_more = {.tag = T_NONE, .type = -1};

// The next message, or `no_more` if the channel is closed and empty.
static V receive(Channel *c) {
    while (!c->len && !c->is_closed) wait_in(&c->receivers);
    if (c->len) return next_message(c);
    pass_on(c);
    return no_more;
}

LOCAL bool is_end(V items, V message) {
    if (items.tag == T_CHAN) return message.tag == T_NONE && message.type == -1;
    return own_of(items)->next && is_absent(message);
}

// The channel and the message belong to these.

LOCAL V common_send(V v, V message) {
    if (v.tag != T_CHAN) {
        drop(message), drop(v);
        return BOOL(false);
    }
    Channel *c = AS(Channel, v);
    while (c->len >= c->room && !c->is_closed) wait_in(&c->senders);
    bool is_sent = put(c, message);
    drop(v);
    return BOOL(is_sent);
}

LOCAL V common_try_send(V v, V message) {
    if (v.tag == T_CHAN && AS(Channel, v)->len < AS(Channel, v)->room) return common_send(v, message);
    drop(message), drop(v);
    let_others();
    return BOOL(false);
}

LOCAL V common_recv(V v) {
    if (v.tag != T_CHAN) {
        drop(v);
        return NONE;
    }
    V message = receive(AS(Channel, v));
    drop(v);
    return message.tag == T_NONE ? NONE : message;
}

LOCAL V common_try_recv(V v) {
    if (v.tag == T_CHAN && AS(Channel, v)->len) return common_recv(v);
    drop(v);
    let_others();
    return NONE;
}

LOCAL V common_close(V v) {
    if (v.tag == T_CHAN) {
        Channel *c = AS(Channel, v);
        c->is_closed = true;
        wake_all(&c->receivers);
        wake_all(&c->senders);
    }
    drop(v);
    return NONE;
}

// A duration, or a number of milliseconds; at least 0.
static int64_t delay_of(V v) {
    double time = v.tag == T_DURATION ? (double)v.i : v.tag == T_INT ? (double)v.i * 1e6 : v.tag == T_FLOAT ? v.f * 1e6 : 0;
    return !(time > 0) ? 0 : time >= 9e18 ? INT64_MAX : v.tag == T_DURATION ? v.i : (int64_t)time;
}

static int64_t time_after(int64_t delay) {
    int64_t time;
    return ckd_add(&time, clock_now(), delay) ? INT64_MAX : time;
}

// The first arm whose channel has a message or is closed, or -1. `got` becomes the message.
static int arm_with_message(int count, const Arm *arms, V *got) {
    for (int i = 0; i < count; i++) {
        if (arms[i].kind != RECEIVES) continue;
        Channel *c = AS(Channel, arms[i].value);
        if (!c->len && !c->is_closed) continue;
        V message = receive(c);
        *got = message.tag == T_NONE ? NONE : message;
        return i;
    }
    return -1;
}

// The arm of a `select` that is taken.
LOCAL int chosen(int count, const Arm *arms, V *got) {
    int timer = -1, otherwise = -1;
    int64_t time = INT64_MAX;
    for (int i = 0; i < count; i++) {
        if (arms[i].kind == RECEIVES && arms[i].value.tag != T_CHAN) stop("select needs a channel, found %s", kind_name(arms[i].value));
        if (arms[i].kind == OTHERWISE && otherwise < 0) otherwise = i;
        if (arms[i].kind != AFTER) continue;
        int64_t end = time_after(delay_of(arms[i].value));
        if (end < time) time = end, timer = i;
    }
    Wait here[count + 1];
    int found;
    while ((found = arm_with_message(count, arms, got)) < 0) {
        if (otherwise >= 0) {
            let_others();
            return otherwise;
        }
        if (timer >= 0 && clock_now() >= time) return timer;
        for (int i = 0; i < count; i++) if (arms[i].kind == RECEIVES) join_ring(&AS(Channel, arms[i].value)->receivers, &here[i]);
        if (timer >= 0) sleep_until(time);
        rest();
        if (timer >= 0) wake_up();
        for (int i = 0; i < count; i++) if (arms[i].kind == RECEIVES) leave_ring(&here[i]);
    }
    // It may have been woken for another of its channels.
    for (int i = 0; i < count; i++) if (arms[i].kind == RECEIVES) pass_on(AS(Channel, arms[i].value));
    return found;
}

// --- shared cells ---

LOCAL V shared(V v) {
    Cell *cell = block_for(sizeof(Cell));
    cell->value = v;
    return made(cell, T_SHARED, 0);
}

// Does `v` hold the cell, however deep inside?
static bool reaches(V v, const Block *cell) {
    if (v.tag < T_ARRAY) return false;
    if (v.b == cell) return true;
    const V *parts = nullptr;
    int64_t len = 0;
    switch (v.tag) {
    case T_ARRAY: parts = AS(Array, v)->items, len = v.b->type == ANY_ITEMS ? AS(Array, v)->len : 0; break;
    case T_STRUCT: case T_SUM: parts = AS(Slots, v)->slots, len = AS(Slots, v)->len; break;
    case T_FN: parts = AS(Function, v)->held, len = AS(Function, v)->len; break;
    case T_SHARED: return reaches(AS(Cell, v)->value, cell);
    case T_MAP:
        for (int64_t i = 0; i < AS(Map, v)->len; i++) if (reaches(AS(Map, v)->entries[i].value, cell)) return true;
        return false;
    }
    for (int64_t i = 0; i < len; i++) if (reaches(parts[i], cell)) return true;
    return false;
}

// Where `@x += amount` stores: in the cell, if `x` is one.
LOCAL V *cell_place(V *place, V amount) {
    if (place->tag != T_SHARED) return place;
    if (reaches(amount, place->b)) stop("a shared cell cannot hold itself");
    return &AS(Cell, *place)->value;
}

// The content of a cell; any other value is its own.
LOCAL V loaded(V v) {
    if (v.tag != T_SHARED) return v;
    V content = hold(AS(Cell, v)->value);
    drop(v);
    return content;
}

LOCAL V common_load(V v) {
    // Who asks again and again may wait for another task.
    static int asked;
    if (v.tag == T_SHARED && ++asked % 64 == 0) let_others();
    return loaded(v);
}

// --- lists, maps and texts by position ---

LOCAL int64_t length(V v) {
    switch (v.tag) {
    case T_TEXT: return AS(Text, v)->len;
    case T_ARRAY: return AS(Array, v)->len;
    case T_BYTES: return AS(Bytes, v)->len;
    case T_MAP: return AS(Map, v)->len;
    case T_RANGE: return range_length(v);
    default: stop("a value of type %s has no length", kind_name(v));
    }
}

[[noreturn, gnu::cold]] LOCAL void outside(int64_t at, int64_t len) {
    stop("panic: index %lld is out of bounds for length %lld", (long long)at, (long long)len);
}

static int64_t position_in(int64_t len, V at) { return inside(integer(at), len); }

LOCAL int64_t own_position(V *place, int64_t at) {
    return position_in(own_array(place, 0)->len, INT(at));
}

[[noreturn, gnu::cold]] LOCAL void no_item(V v, int64_t at) {
    if (v.tag != T_ARRAY) stop("a value of type %s has no elements", kind_name(v));
    position_in(AS(Array, v)->len, INT(at));
    stop("expected a list of values, found numbers");
}

// The number of the field of a struct that has this name, or -1.
static int slot_named(V v, V name) {
    if (name.tag != T_TEXT) return -1;
    const Shape *shape = shape_of(v);
    for (int i = 0; i < shape->len; i++) if (strcmp(symbols[shape->fields[i]], AS(Text, name)->bytes) == 0) return i;
    return -1;
}

LOCAL V item(V v, V at) {
    if (own_of(v)->index) return own_binary(own_of(v)->index, v, at);
    if (v.tag == T_ARRAY) return item_of(AS(Array, v), position_in(AS(Array, v)->len, at));
    if (v.tag == T_TEXT) {
        int64_t i = integer(at);
        return i < 0 ? text_of("", 0) : part_of(AS(Text, v), i, i + 1);
    }
    if (v.tag == T_RANGE) return INT(AS(Range, v)->from + position_in(range_length(v), at));
    if (v.tag == T_BYTES) return INT(AS(Bytes, v)->items[position_in(AS(Bytes, v)->len, at)]);
    if (v.tag == T_STRUCT) {
        int i = slot_named(v, at);
        return i < 0 ? NONE : hold(AS(Slots, v)->slots[i]);
    }
    if (v.tag != T_MAP) stop("a value of type %s has no elements", kind_name(v));
    V key;
    if (!key_text(at, &key)) return NONE;
    int64_t found = entry_for(v, key);
    drop(key);
    return found < 0 ? NONE : hold(AS(Map, v)->entries[found].value);
}

LOCAL V slice(V v, V from, V to) {
    int64_t lo = integer(from), hi = integer(to);
    if (v.tag == T_TEXT) return part_of(AS(Text, v), lo, hi);
    if (v.tag != T_ARRAY && v.tag != T_RANGE && v.tag != T_BYTES) stop("a value of type %s has no slices", kind_name(v));
    if (lo < 0) lo = 0;
    if (hi > length(v)) hi = length(v);
    if (v.tag == T_BYTES) return hi > lo ? bytes_of(AS(Bytes, v)->items + lo, hi - lo) : bytes_of(nullptr, 0);
    if (hi <= lo) return array(0, nullptr);
    if (v.tag == T_RANGE) {
        V listed = range(INT(AS(Range, v)->from + lo), INT(AS(Range, v)->from + hi));
        list_out(&listed);
        return listed;
    }
    Array *a = AS(Array, v);
    V part = array_laid_out(a->head.type, hi - lo, hi - lo);
    size_t size = item_size(a->head.type);
    memcpy(AS(Array, part)->items, (const char *)a->items + (size_t)lo * size, (size_t)(hi - lo) * size);
    for (int64_t i = lo; a->head.type == ANY_ITEMS && i < hi; i++) hold(a->items[i]);
    return part;
}

// The two halves of `for`: how many elements, and one of them. A map gives its keys.
LOCAL int64_t element_count(V v) {
    if (v.tag == T_MAP) in_order(v);
    if (v.tag == T_CHAN || own_of(v)->next) return INT64_MAX;
    return v.tag == T_TEXT ? characters(AS(Text, v)) : length(v);
}

LOCAL V element(V v, int64_t at) {
    if (v.tag == T_ARRAY) return item_of(AS(Array, v), at);
    if (v.tag == T_MAP) return hold(AS(Map, v)->entries[at].key);
    if (v.tag == T_RANGE) return INT(AS(Range, v)->from + at);
    if (v.tag == T_BYTES) return INT(AS(Bytes, v)->items[at]);
    if (v.tag == T_CHAN) return receive(AS(Channel, v));
    return part_of(AS(Text, v), at, at + 1);
}

// The same for what may be a value of a type with a `next`.
LOCAL V next_element(V *place, int64_t at) { return own_of(*place)->next ? own_of(*place)->next(place) : element(*place, at); }

[[noreturn, gnu::cold]] static void set_by_name(V v) {
    stop("a field of a `%s` is set by its name, as in `value.field = 1`", kind_name(v));
}

LOCAL V *item_place(V *place, V at) {
    list_out(place);
    if (place->tag == T_STRUCT) set_by_name(*place);
    if (place->tag == T_ARRAY) {
        int64_t i = position_in(AS(Array, *place)->len, at);
        return &(place->b->type == ANY_ITEMS ? own_array(place, 0) : relaid(place, ANY_ITEMS, 0))->items[i];
    }
    V key;
    if (place->tag != T_MAP || !key_text(at, &key)) stop("cannot change an element of %s", kind_name(*place));
    int64_t found = entry_for(*place, key);
    if (found < 0) stop("there is no entry `%s`", AS(Text, key)->bytes);
    drop(key);
    return &own_map(place)->entries[found].value;
}

static unsigned char byte_stored(V value) {
    if (value.tag != T_INT && value.tag != T_CASE) not_as_known(value, "u8");
    return (unsigned char)within_u8(value.i);
}

LOCAL void set_item(V *place, V at, V value) {
    list_out(place);
    if (place->tag == T_ARRAY) {
        int64_t i = position_in(AS(Array, *place)->len, at);
        Array *a = array_for(place, value, 0);
        if (a->head.type == ANY_ITEMS) assign(&a->items[i], value);
        else put_item(a, i, value);
        return;
    }
    if (place->tag == T_BYTES) {
        int64_t i = position_in(AS(Bytes, *place)->len, at);
        own_bytes(place, 0)->items[i] = byte_stored(value);
        return;
    }
    if (place->tag == T_STRUCT) set_by_name(*place);
    V key;
    if (place->tag != T_MAP || !key_text(at, &key)) stop("cannot set an element of %s", kind_name(*place));
    put_entry(place, key, value);
}

// Is it an array whose items have no tags, so that none of them has a place of its own?
static bool is_bare_list(V v) { return v.tag == T_RANGE || v.tag == T_ARRAY && v.b->type != ANY_ITEMS; }

// `place[at] = change(place[at], amount)`
LOCAL void change_item(V *place, V at, V (*change)(V a, V b), V amount) {
    if (is_bare_list(*place) || place->tag == T_BYTES) return set_item(place, at, change(item(*place, at), amount));
    V *found = item_place(place, at);
    assign(found, change(*found, amount));
}

// `place[at] += v`, where `v` belongs to the item from here on.
LOCAL void append_item(V *place, V at, V v) {
    if (!is_bare_list(*place) && place->tag != T_BYTES) return append(item_place(place, at), v);
    V sum = item(*place, at);
    append(&sum, v);
    set_item(place, at, sum);
}

static int slot_called(V v, int symbol) {
    const Shape *shape = shape_of(v);
    for (int i = 0; i < shape->len; i++) if (shape->fields[i] == symbol) return i;
    stop("`%s` has no field `%s`", shape->name, symbols[symbol]);
}

LOCAL V field(V v, int symbol) {
    if (v.tag == T_STRUCT || v.tag == T_SUM) return AS(Slots, v)->slots[slot_called(v, symbol)];
    const char *name = symbols[symbol];
    if (v.tag == T_MAP) {
        int64_t size = (int64_t)strlen(name), at = entry_of(AS(Map, v), name, size, hash_of(name, size));
        if (at >= 0 || strcmp(name, "len")) return at < 0 ? NONE : AS(Map, v)->entries[at].value;
    }
    if (strcmp(name, "len")) stop("a value of type %s has no field `%s`", kind_name(v), name);
    return INT(length(v));
}

LOCAL V *field_place(V *place, int symbol) {
    if (place->tag == T_STRUCT || place->tag == T_SUM) {
        int at = slot_called(*place, symbol);
        return &own_slots(place)->slots[at];
    }
    V name = text_from(symbols[symbol]);
    V *found = item_place(place, name);
    drop(name);
    return found;
}

LOCAL void set_field(V *place, int symbol, V value) {
    if (place->tag == T_MAP) put_entry(place, text_from(symbols[symbol]), value);
    else assign(field_place(place, symbol), value);
}

// `place += v`: texts and arrays grow where they are.
LOCAL void append(V *place, V v) {
    if (place->tag == T_INT && v.tag == T_INT) {
        *place = plus(*place, v);
    } else if (own_of(*place)->add) {
        assign(place, plus(*place, v));
        drop(v);
    } else if (place->tag == T_TEXT || v.tag == T_TEXT || place->tag == T_BYTES || v.tag == T_BYTES) {
        if (place->tag != T_TEXT) assign(place, display(*place));
        if (v.tag == T_TEXT) add_bytes(place, AS(Text, v)->bytes, AS(Text, v)->len);
        else show(place, v, false, 0);
        drop(v);
    } else if (is_list(*place) && is_list(v)) {
        list_out(place), list_out(&v);
        Array *more = AS(Array, v), *a = AS(Array, *place);
        int64_t len = more->len;
        // When both are the same array, `more` is still held by `v` and `a` is a copy.
        if (!len) a = own_array(place, 0);
        else if (a->head.type == more->head.type || a->head.type == ANY_ITEMS && a->len) a = own_array(place, len);
        else if (a->len && takes_all(a->head.type, more)) a = own_array(place, len);
        else a = relaid(place, a->len ? layout_of_both(a->head.type, more->head.type) : more->head.type, len);
        if (a->head.type == more->head.type && a->head.type != ANY_ITEMS) {
            size_t size = item_size(a->head.type);
            memcpy((char *)a->items + (size_t)a->len * size, more->items, (size_t)len * size);
            a->len += len;
        } else {
            for (int64_t i = 0; i < len; i++) put_item(a, a->len++, item_of(more, i));
        }
        drop(v);
    } else {
        assign(place, plus(*place, v));
        drop(v);
    }
}

// `sum()` begins with 0, and there is no text to begin with.
LOCAL void add_up(V *total, V v) {
    if (v.tag == T_TEXT) stop("cannot compute str - i64");
    // The first element is the sum so far where a type says itself what adding is.
    if (total->tag == T_NONE && !is_number(v) || own_of(v)->add && total->tag == T_INT && total->i == 0) *total = hold(v);
    else append(total, hold(v));
}

LOCAL void multiply(V *total, V v) {
    if (own_of(v)->mul && (total->tag == T_NONE || total->tag == T_INT && total->i == 1)) *total = hold(v);
    else assign(total, times(*total, v));
}

// The mean of `count` elements, the last of which is `v`, and the sum of their squared distances from it.
LOCAL void add_to_mean(V *mean, double *spread, int64_t count, V v) {
    need_number(v);
    double distance = number(v) - mean->f;
    mean->f += distance / (double)count;
    *spread += distance * (number(v) - mean->f);
}

LOCAL void add_to_group(V *groups, V key, V v) {
    V name = display(key);
    int64_t at = entry_for(*groups, name);
    if (at < 0) {
        put_entry(groups, name, array(1, (V[]){hold(v)}));
        return;
    }
    drop(name);
    push(&own_map(groups)->entries[at].value, hold(v));
}

// What can be asked of a list, for a value that may also be of a type with a method of that name.
// The value belongs to them.

LOCAL V common_len(V v) {
    int64_t len = length(v);
    drop(v);
    return INT(len);
}

LOCAL V common_sum(V v) {
    V total = INT(0);
    int64_t len = element_count(v);
    for (int64_t i = 0; i < len; i++) {
        V one = element(v, i);
        add_up(&total, one);
        drop(one);
    }
    drop(v);
    return total;
}

LOCAL V common_product(V v) {
    V total = INT(1);
    int64_t len = element_count(v);
    for (int64_t i = 0; i < len; i++) {
        V one = element(v, i);
        multiply(&total, one);
        drop(one);
    }
    drop(v);
    return total;
}

// The first element that is `sign` times as large as all others.
static V extreme(V v, int sign) {
    V found = INT(0);
    int64_t len = element_count(v);
    for (int64_t i = 0; i < len; i++) {
        V one = element(v, i);
        if (i == 0 || (sign < 0 ? less(one, found) : less(found, one))) assign(&found, one);
        else drop(one);
    }
    drop(v);
    return found;
}

LOCAL V common_min(V v) { return extreme(v, -1); }
LOCAL V common_max(V v) { return extreme(v, 1); }

static V mean_of(V v, bool is_spread) {
    V mean = FLOAT(0);
    double spread = 0;
    int64_t len = element_count(v);
    for (int64_t i = 0; i < len; i++) {
        V one = element(v, i);
        add_to_mean(&mean, &spread, i + 1, one);
        drop(one);
    }
    drop(v);
    return is_spread ? FLOAT(len ? spread / (double)len : 0.0) : mean;
}

LOCAL V common_mean(V v) { return mean_of(v, false); }
LOCAL V common_variance(V v) { return mean_of(v, true); }

// Is there an element that is `wanted`?
static bool has_element(V v, bool wanted) {
    bool found = false;
    int64_t len = element_count(v);
    for (int64_t i = 0; i < len && !found; i++) {
        V one = element(v, i);
        found = truth(one) == wanted;
        drop(one);
    }
    drop(v);
    return found;
}

LOCAL V common_any(V v) { return BOOL(has_element(v, true)); }
LOCAL V common_all(V v) { return BOOL(!has_element(v, false)); }

LOCAL V added(V a, V b) {
    if (a.tag < T_TEXT && b.tag < T_TEXT || own_of(a)->add) return plus(a, b);
    V out = hold(a);
    append(&out, hold(b));
    return out;
}

// --- the beginning and the end ---

[[noreturn]] static void on_overflow(int) {
    static const char message[] = "error: panic: stack overflow\n";
    send_printed();
    write_all(2, message, sizeof message - 1);
    // What was running may have left something locked that an answer needs.
    alarm(5);
    _exit(end_servers());
}

#ifdef _WIN32
static void end_overflown(void) { on_overflow(0); }
#endif

static V arguments;

#ifdef _WIN32

// Made at the start: there is hardly any stack left when it is needed.
static Place last;

static LONG WINAPI on_fault(EXCEPTION_POINTERS *what) {
    if (what->ExceptionRecord->ExceptionCode != EXCEPTION_STACK_OVERFLOW) return EXCEPTION_CONTINUE_SEARCH;
    static Place unused;
    go_to(&unused, &last);
    return EXCEPTION_CONTINUE_SEARCH;
}

static void start(int, char **) {
    int count = 0;
    prepare_system();
    set_out(&last, nullptr, (size_t)1 << 20, end_overflown);
    AddVectoredExceptionHandler(1, on_fault);
    is_terminal = isatty(1);
    arguments = array(0, nullptr);
    wchar_t **args = CommandLineToArgvW(GetCommandLineW(), &count);
    for (int i = 0; i < count; i++) {
        char *text = narrow(args[i]);
        push(&arguments, text_from(text));
        free(text);
    }
    LocalFree(args);
}

#else

static void start(int count, char **args) {
    static char stack[1 << 18];
    sigaltstack(&(stack_t){.ss_sp = stack, .ss_size = sizeof stack}, nullptr);
    sigaction(SIGSEGV, &(struct sigaction){.sa_handler = on_overflow, .sa_flags = SA_ONSTACK}, nullptr);
#ifdef HAS_KQUEUE
    sigaction(SIGBUS, &(struct sigaction){.sa_handler = on_overflow, .sa_flags = SA_ONSTACK}, nullptr);
#endif
    signal(SIGPIPE, SIG_IGN);
    is_terminal = isatty(1);
    arguments = array(0, nullptr);
    for (int i = 0; i < count; i++) push(&arguments, text_from(args[i]));
}

#endif

static int (*whole_program)(void);

static void run_main(void) { exit(whole_program()); }

// `main` gets a stack of its own too, which is larger than those that systems give.
LOCAL int run(int count, char **args, int (*program)(void)) {
    start(count, args);
    whole_program = program;
    begin_ring(&main_task.awaiting);
    main_task.stack = new_stack(MAIN_STACK);
    main_task.has_begun = true;
    make_letters();
    set_out(&main_task.place, main_task.stack, MAIN_STACK, run_main);
    Place unused;
    go_to(&unused, &main_task.place);
    return 1;
}

LOCAL int finish(V result, bool is_status) {
    if (result.tag == T_ERROR) stop("%s", AS(Text, AS(Error, result)->message)->bytes);
    int status = is_status ? (int)(integer(result) & 255) : 0;
    drop(result);
    // A program that was started without an output has nowhere to write, and goes on.
    struct stat unused;
    if (send_printed() || fstat(1, &unused) != 0) return status;
    write_all(2, "error: cannot print: the output was not taken in full\n", 54);
    return 1;
}
