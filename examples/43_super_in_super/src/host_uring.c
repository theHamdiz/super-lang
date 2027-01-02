// The host: rings of work for the system. The program puts reads, writes and the like into a ring and hands all of them
// over with one call; what is done comes back with the token that it was given. Where the system has no such rings,
// or refuses them, the work is done here as soon as a file is ready for it.

#ifndef _WIN32
#include <sys/uio.h>
#endif
#ifdef __linux__
#include <linux/io_uring.h>
#include <linux/time_types.h>
#include <sys/eventfd.h>
#endif

typedef enum {
    DOES_NOTHING, READS, WRITES, READS_PARTS, WRITES_PARTS, READS_FIXED, WRITES_FIXED, ACCEPTS, GETS, PUTS, POLLS, SLEEPS, SYNCS,
} Deed;

// One piece of work with all the memory that the system touches for it.
typedef struct Work {
    struct Work *before, *after;
    int64_t token;
    Deed deed;
    // `slot` is the place of a registered file, or -1.
    int file, slot, fixed, part_count;
    int64_t offset, len, result, wakes_at;
    uint32_t events, flags;
    // What it writes, or room for what it reads.
    V data;
    struct iovec *parts;
    int64_t time[2];
} Work;

typedef struct { Work *first, *last; int64_t len; } WorkList;
typedef struct { unsigned char *bytes; bool is_busy; } FixedBuffer;

#ifdef __linux__
// The rings that this program shares with the system.
typedef struct {
    int file, bell;
    void *memory[3];
    size_t sizes[3];
    uint32_t *send_head, *send_tail, *send_flags, *send_array, *done_head, *done_tail;
    struct io_uring_sqe *entries;
    struct io_uring_cqe *done;
    uint32_t send_mask, done_mask, send_count, done_count, tail, unsent;
    bool has_thread;
} Native;
#else
typedef struct { bool has_thread; uint32_t unsent, done_count; } Native;
#endif

typedef struct Uring {
    struct Uring *next;
    int64_t id;
    bool is_native, is_closed;
    int users;
    Native native;
    // Without the system: what is not handed over yet, what waits for its file, and what is done.
    WorkList staged, pending, done;
    int64_t most, in_flight;
    // All that the system has, so that closing the ring can wait for it.
    WorkList given;
    FixedBuffer *buffers;
    int64_t buffer_count, buffer_size;
    // The handles that are registered, in the order of their slots, and their files.
    int64_t *handles;
    int *files;
    int64_t file_count;
} Uring;

static Uring *urings;

static void add_work(WorkList *list, Work *w) {
    w->before = list->last;
    w->after = nullptr;
    *(list->last ? &list->last->after : &list->first) = w;
    list->last = w;
    list->len++;
}

static void remove_work(WorkList *list, Work *w) {
    *(w->before ? &w->before->after : &list->first) = w->after;
    *(w->after ? &w->after->before : &list->last) = w->before;
    list->len--;
}

static void free_work(Work *w) {
    drop(w->data);
    free(w->parts);
    free(w);
}

static Uring *uring_of(V id) {
    for (Uring *u = urings; u; u = u->next) if (u->id == whole(id)) return u;
    return nullptr;
}

#ifdef __linux__
static V no_uring(void) { return problem("", "bad io_uring fd"); }
#else
static V no_uring(void) { return problem("", "io_uring is only available on Linux"); }
#endif

// --- the rings of the system ---

#ifdef __linux__

static int enter(const Native *n, uint32_t count, uint32_t least, uint32_t flags, const void *more, size_t size) {
    return (int)syscall(SYS_io_uring_enter, n->file, count, least, flags, more, size);
}

static void unmap_rings(Native *n) {
    for (int i = 0; i < 3; i++) if (n->memory[i]) munmap(n->memory[i], n->sizes[i]);
    if (n->bell >= 0) close(n->bell);
    close(n->file);
}

static void *mapped_ring(Native *n, int index, size_t size, int64_t offset) {
    void *memory = mmap(nullptr, size, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_POPULATE, n->file, offset);
    if (memory == MAP_FAILED) return nullptr;
    n->memory[index] = memory;
    n->sizes[index] = size;
    return memory;
}

// 0, or what the system says about it.
static int open_native(Native *n, uint32_t entries, bool wants_thread) {
    struct io_uring_params p = {.flags = wants_thread ? IORING_SETUP_SQPOLL : 0, .sq_thread_idle = wants_thread ? 100 : 0};
    int file = (int)syscall(SYS_io_uring_setup, entries, &p);
    if (file < 0) return errno;
    *n = (Native){.file = file, .bell = -1, .has_thread = wants_thread, .send_count = p.sq_entries, .done_count = p.cq_entries};
    size_t send_size = p.sq_off.array + p.sq_entries * sizeof(uint32_t), done_size = p.cq_off.cqes + p.cq_entries * sizeof(struct io_uring_cqe);
    bool is_single = p.features & IORING_FEAT_SINGLE_MMAP;
    if (is_single && done_size > send_size) send_size = done_size;
    char *sends = mapped_ring(n, 0, send_size, IORING_OFF_SQ_RING);
    char *done = is_single ? sends : mapped_ring(n, 1, done_size, IORING_OFF_CQ_RING);
    n->entries = mapped_ring(n, 2, p.sq_entries * sizeof(struct io_uring_sqe), (int64_t)IORING_OFF_SQES);
    // Older systems cannot wait for a limited time.
    if (!(p.features & IORING_FEAT_EXT_ARG) || !sends || !done || !n->entries) {
        int why = p.features & IORING_FEAT_EXT_ARG ? errno : ENOSYS;
        unmap_rings(n);
        return why;
    }
    n->send_head = (uint32_t *)(sends + p.sq_off.head), n->send_tail = (uint32_t *)(sends + p.sq_off.tail);
    n->send_flags = (uint32_t *)(sends + p.sq_off.flags), n->send_array = (uint32_t *)(sends + p.sq_off.array);
    n->send_mask = *(uint32_t *)(sends + p.sq_off.ring_mask);
    n->done_head = (uint32_t *)(done + p.cq_off.head), n->done_tail = (uint32_t *)(done + p.cq_off.tail);
    n->done_mask = *(uint32_t *)(done + p.cq_off.ring_mask);
    n->done = (struct io_uring_cqe *)(done + p.cq_off.cqes);
    n->tail = *n->send_tail;
    return 0;
}

static uint32_t done_waiting(const Native *n) { return __atomic_load_n(n->done_tail, __ATOMIC_ACQUIRE) - *n->done_head; }
static bool is_full(const Native *n) { return n->tail - __atomic_load_n(n->send_head, __ATOMIC_ACQUIRE) >= n->send_count; }

// Hands everything over and waits in the system until `least` are done, at most until `end`. Gives 0 or an error.
static int hand_over(Native *n, uint32_t least, int64_t end) {
    __atomic_store_n(n->send_tail, n->tail, __ATOMIC_RELEASE);
    for (;;) {
        uint32_t flags = IORING_ENTER_GETEVENTS, count = n->unsent;
        if (n->has_thread) {
            __atomic_thread_fence(__ATOMIC_SEQ_CST);
            flags = (least ? IORING_ENTER_GETEVENTS : 0) | (__atomic_load_n(n->send_flags, __ATOMIC_RELAXED) & IORING_SQ_NEED_WAKEUP ? IORING_ENTER_SQ_WAKEUP : 0);
            count = n->unsent = 0;
            if (!flags) return 0;
        }
        int64_t left = end == INT64_MAX ? 0 : end - clock_now();
        if (left < 0) left = 0;
        struct __kernel_timespec time = {left / 1000000000, left % 1000000000};
        struct io_uring_getevents_arg limit = {.ts = (uint64_t)(uintptr_t)&time};
        bool is_limited = least && end < INT64_MAX;
        int taken_now = enter(n, count, least, flags | (is_limited ? IORING_ENTER_EXT_ARG : 0), is_limited ? &limit : nullptr, is_limited ? sizeof limit : 8);
        // Time that is over, a signal or too much that is done are no mistakes: what is left stays.
        if (taken_now < 0) return errno == ETIME || errno == EINTR || errno == EAGAIN || errno == EBUSY ? 0 : errno;
        n->unsent -= (uint32_t)taken_now;
        if (!n->unsent || !taken_now) return 0;
    }
}

static struct io_uring_sqe request_for(const Uring *u, const Work *w) {
    static const uint8_t codes[] = {
        IORING_OP_NOP, IORING_OP_READ, IORING_OP_WRITE, IORING_OP_READV, IORING_OP_WRITEV, IORING_OP_READ_FIXED, IORING_OP_WRITE_FIXED,
        IORING_OP_ACCEPT, IORING_OP_RECV, IORING_OP_SEND, IORING_OP_POLL_ADD, IORING_OP_TIMEOUT, IORING_OP_FSYNC,
    };
    struct io_uring_sqe e = {.opcode = codes[w->deed], .user_data = (uint64_t)(uintptr_t)w, .fd = w->slot < 0 ? w->file : w->slot};
    if (w->slot >= 0) e.flags = IOSQE_FIXED_FILE;
    switch (w->deed) {
    case READS: case WRITES: case GETS: case PUTS:
        e.off = w->deed == READS || w->deed == WRITES ? (uint64_t)w->offset : 0;
        e.addr = (uint64_t)(uintptr_t)w->parts->iov_base, e.len = (uint32_t)w->parts->iov_len;
        if (w->deed == PUTS) e.msg_flags = MSG_NOSIGNAL;
        break;
    case READS_PARTS: case WRITES_PARTS:
        e.off = (uint64_t)w->offset, e.addr = (uint64_t)(uintptr_t)w->parts, e.len = (uint32_t)w->part_count;
        break;
    case READS_FIXED: case WRITES_FIXED:
        e.off = (uint64_t)w->offset, e.addr = (uint64_t)(uintptr_t)u->buffers[w->fixed].bytes, e.len = (uint32_t)w->len;
        e.buf_index = (uint16_t)w->fixed;
        break;
    case ACCEPTS: e.accept_flags = SOCK_CLOEXEC; break;
    case POLLS: e.poll32_events = __BYTE_ORDER__ == __ORDER_BIG_ENDIAN__ ? w->events << 16 | w->events >> 16 : w->events; break;
    case SLEEPS: e.fd = -1, e.addr = (uint64_t)(uintptr_t)w->time, e.len = 1; break;
    case DOES_NOTHING: case SYNCS: break;
    }
    return e;
}

static int send_request(Native *n, struct io_uring_sqe entry) {
    if (is_full(n)) {
        int why = hand_over(n, 0, 0);
        if (why) return why;
        if (is_full(n) && n->has_thread) enter(n, 0, 0, IORING_ENTER_SQ_WAIT, nullptr, 8);
        if (is_full(n)) return EBUSY;
    }
    uint32_t index = n->tail++ & n->send_mask;
    n->entries[index] = entry;
    n->send_array[index] = index;
    n->unsent++;
    return 0;
}

// Moves what is done to the list of the ring, at most `most` pieces.
static void take_done(Uring *u, int64_t most) {
    Native *n = &u->native;
    uint32_t head = *n->done_head, tail = __atomic_load_n(n->done_tail, __ATOMIC_ACQUIRE);
    for (; head != tail && u->done.len < most; head++) {
        const struct io_uring_cqe *done = &n->done[head & n->done_mask];
        Work *w = (Work *)(uintptr_t)done->user_data;
        // Nothing asked for this but the end of the ring.
        if (!w) continue;
        w->result = done->res;
        w->flags = done->flags;
        remove_work(&u->given, w);
        add_work(&u->done, w);
    }
    __atomic_store_n(n->done_head, head, __ATOMIC_RELEASE);
}

// Other tasks run meanwhile, if there are any: then a bell tells of everything that is done.
static int wait_native(Uring *u, int64_t least, int64_t end) {
    Native *n = &u->native;
    if (!least || !first_ready && !sleepers && !watchers && !helpers) {
        if (least) send_printed();
        return hand_over(n, (uint32_t)least, end);
    }
    int why = hand_over(n, 0, 0);
    if (n->bell < 0 && !why) {
        n->bell = eventfd(0, EFD_CLOEXEC | EFD_NONBLOCK);
        if (syscall(SYS_io_uring_register, n->file, IORING_REGISTER_EVENTFD, &n->bell, 1) < 0) why = errno;
    }
    while (!why && done_waiting(n) < least && clock_now() < end) {
        uint64_t count;
        await_files(&(struct pollfd){n->bell, POLLIN, 0}, 1, end);
        if (u->is_closed) return 0;
        while (read(n->bell, &count, sizeof count) < 0 && errno == EINTR) {}
        why = hand_over(n, 0, 0);
    }
    return why;
}

// The system may still write into the memory of what it has, so that is called back and waited for. What does not
// come back keeps its memory.
static void close_native(Uring *u) {
    Native *n = &u->native;
    int64_t end = time_after(1000000000);
    // Entries that were never handed over are not the system's.
    uint32_t unsent = n->has_thread ? 0 : n->unsent;
    for (; unsent; unsent--) {
        Work *w = (Work *)(uintptr_t)n->entries[--n->tail & n->send_mask].user_data;
        remove_work(&u->given, w);
        free_work(w);
    }
    n->unsent = 0;
    for (Work *w = u->given.first; w; w = w->after) send_request(n, (struct io_uring_sqe){.opcode = IORING_OP_ASYNC_CANCEL, .fd = -1, .addr = (uint64_t)(uintptr_t)w});
    while (u->given.len && clock_now() < end && !hand_over(n, 1, end)) take_done(u, INT64_MAX);
    unmap_rings(n);
}

static int register_native(const Uring *u, unsigned what, const void *items, int64_t count) {
    return syscall(SYS_io_uring_register, u->native.file, what, items, (unsigned)count) < 0 ? errno : 0;
}

#else

enum { IORING_UNREGISTER_BUFFERS, IORING_REGISTER_BUFFERS, IORING_UNREGISTER_FILES, IORING_REGISTER_FILES };
static int open_native(Native *, uint32_t, bool) { return ENOSYS; }
static int hand_over(Native *, uint32_t, int64_t) { return 0; }
static void take_done(Uring *, int64_t) {}
static int wait_native(Uring *, int64_t, int64_t) { return 0; }
static void close_native(Uring *) {}
static int register_native(const Uring *, unsigned, const void *, int64_t) { return 0; }

#endif

// --- the same without the system ---

static int events_now(int file, uint32_t events) {
    struct pollfd at = {file, (short)events, 0};
    int found;
    while ((found = poll(&at, 1, 0)) < 0 && errno == EINTR) {}
    return found < 0 ? -errno : at.revents & POLLNVAL ? -EBADF : at.revents;
}

static bool writes(Deed deed) { return deed == WRITES || deed == WRITES_PARTS || deed == WRITES_FIXED || deed == PUTS; }

static ssize_t moved_now(int file, const Work *w) {
    struct stat info;
    int kind = fstat(file, &info) == 0 ? info.st_mode & S_IFMT : 0;
    struct msghdr message = {.msg_iov = w->parts, .msg_iovlen = (size_t)w->part_count};
    bool has_place = kind == S_IFREG && w->offset >= 0 && w->deed != PUTS && w->deed != GETS;
    if (writes(w->deed)) {
        if (kind == S_IFSOCK) return sendmsg(file, &message, MSG_DONTWAIT | MSG_NOSIGNAL);
        return has_place ? pwritev(file, w->parts, w->part_count, w->offset) : writev(file, w->parts, w->part_count);
    }
    if (kind == S_IFSOCK) return recvmsg(file, &message, MSG_DONTWAIT);
    return has_place ? preadv(file, w->parts, w->part_count, w->offset) : readv(file, w->parts, w->part_count);
}

// Does the work if it can be done now. Else `wanted` is what it waits for.
static bool done_now(const Uring *u, Work *w, struct pollfd *wanted) {
    int file = w->slot < 0 ? w->file : u->files[w->slot];
    w->result = 0;
    if (w->deed == DOES_NOTHING) return true;
    if (w->deed == SLEEPS) {
        w->result = -ETIME;
        return clock_now() >= w->wakes_at;
    }
    if (w->deed == SYNCS) {
        if (fsync(file)) w->result = -errno;
        return true;
    }
    uint32_t events = w->deed == POLLS ? w->events : writes(w->deed) ? POLLOUT : POLLIN;
    *wanted = (struct pollfd){file, (short)events, 0};
    int ready = events_now(file, events);
    if (ready >= 0 && !(ready & (int)(events | POLLERR | POLLHUP))) return false;
    w->result = ready;
    if (ready < 0 || w->deed == POLLS) return true;
    w->result = w->deed == ACCEPTS ? accept4(file, nullptr, nullptr, SOCK_CLOEXEC) : moved_now(file, w);
    if (w->result >= 0) return true;
    w->result = -errno;
    return w->result != -EAGAIN && w->result != -EINTR;
}

static int64_t stage_all(Uring *u) {
    int64_t count = u->staged.len;
    while (u->staged.first) {
        Work *w = u->staged.first;
        remove_work(&u->staged, w);
        if (w->deed == SLEEPS) w->wakes_at = time_after(w->offset);
        add_work(&u->pending, w);
    }
    return count;
}

static void wait_here(Uring *u, int64_t least, int64_t end) {
    stage_all(u);
    while (!u->is_closed) {
        struct pollfd *files = room_for(nullptr, (size_t)(u->pending.len + 1) * sizeof *files);
        int count = 0;
        int64_t next = end;
        for (Work *w = u->pending.first, *after; w; w = after) {
            after = w->after;
            if (done_now(u, w, &files[count])) remove_work(&u->pending, w), add_work(&u->done, w);
            else if (w->deed != SLEEPS) count++;
            else if (w->wakes_at < next) next = w->wakes_at;
        }
        bool is_over = u->done.len >= least || !u->pending.len || clock_now() >= end;
        if (!is_over) await_files(files, count, next);
        free(files);
        if (is_over) return;
    }
}

// --- what the program calls ---

LOCAL V host_sys_iouring_available(void) {
    Native n;
    if (open_native(&n, 2, false)) return BOOL(false);
#ifdef __linux__
    unmap_rings(&n);
#endif
    return BOOL(true);
}

LOCAL V host_sys_iouring_create(V wanted, V how) {
    enum { WANTS_THREAD = 1, ONLY_HERE = 2, ONLY_NATIVE = 4 };
#ifndef __linux__
    return no_uring();
#endif
    int64_t flags = whole(how), entries = whole(wanted) > 0 ? clamped(whole(wanted), 1, 4096) : 256;
    Uring *u = room_for(nullptr, sizeof(Uring));
    *u = (Uring){.most = entries * 2};
    int why = 0;
    if (!(flags & ONLY_HERE)) {
        u->is_native = flags & WANTS_THREAD && !open_native(&u->native, (uint32_t)entries, true);
        if (!u->is_native) why = open_native(&u->native, (uint32_t)entries, false);
        u->is_native |= !why;
    }
    if (u->is_native) u->most = u->native.done_count;
    // With these the system only says that it has no rings for this program.
    bool is_refusal = why == ENOSYS || why == EPERM || why == EACCES || why == EINVAL || why == EOPNOTSUPP || why == ENOMEM;
    if (why && (flags & ONLY_NATIVE || !is_refusal)) {
        free(u);
        return fault("", why);
    }
    u->id = ++last_handle;
    u->next = urings;
    urings = u;
    return INT(u->id);
}

LOCAL V host_sys_iouring_backend(V id) {
    Uring *u = uring_of(id);
    return u ? text_from(u->is_native ? "io_uring" : "epoll") : no_uring();
}

LOCAL V host_sys_iouring_is_native(V id) {
    Uring *u = uring_of(id);
    return u ? BOOL(u->is_native) : no_uring();
}

LOCAL V host_sys_iouring_sqpoll(V id) {
    Uring *u = uring_of(id);
    return u ? BOOL(u->is_native && u->native.has_thread) : no_uring();
}

// What is not taken yet, whether it is done or not.
LOCAL V host_sys_iouring_inflight(V id) {
    Uring *u = uring_of(id);
    return u ? INT(u->in_flight) : no_uring();
}

LOCAL V host_sys_iouring_queued(V id) {
    Uring *u = uring_of(id);
    return u ? INT(u->is_native ? u->native.unsent : u->staged.len) : no_uring();
}

static int stage_work(Uring *u, Work *w) {
#ifdef __linux__
    if (u->is_native) {
        int why = send_request(&u->native, request_for(u, w));
        if (!why) add_work(&u->given, w);
        return why;
    }
#endif
    if (u->staged.len >= u->most / 2) return EBUSY;
    add_work(&u->staged, w);
    return 0;
}

static int trouble_with(const Uring *u, const Work *w) {
    if (u->in_flight >= u->most) return EBUSY;
    if (w->deed == READS_PARTS || w->deed == WRITES_PARTS) return w->part_count < 1 || w->part_count > 1024 ? EINVAL : 0;
    if (w->deed != READS_FIXED && w->deed != WRITES_FIXED) return 0;
    if (w->fixed >= u->buffer_count) return EINVAL;
    return u->buffers[w->fixed].is_busy ? EBUSY : w->len > u->buffer_size ? EINVAL : 0;
}

// Puts the work into the ring; its memory belongs to it from now on.
static V put_work(Uring *u, Work given) {
    Work *w = room_for(nullptr, sizeof(Work));
    *w = given;
    int why = trouble_with(u, w);
    bool is_fixed = w->deed == READS_FIXED || w->deed == WRITES_FIXED;
    if (!why && is_fixed) {
        unsigned char *bytes = u->buffers[w->fixed].bytes;
        if (w->deed == WRITES_FIXED && w->len) memcpy(bytes, bytes_in(w->data), (size_t)w->len);
        w->parts = room_for(nullptr, sizeof *w->parts);
        w->parts[0] = (struct iovec){bytes, (size_t)w->len};
        w->part_count = 1;
    }
    if (!why) why = stage_work(u, w);
    if (why) {
        free_work(w);
        return fault("", why);
    }
    if (is_fixed) u->buffers[w->fixed].is_busy = true;
    u->in_flight++;
    return BOOL(true);
}

// Finds the ring and the file, or says in `why` what is wrong with them.
static Uring *ring_and_file(V id, V handle, Work *w, V *why) {
    Uring *u = uring_of(id);
    if (!u) return *why = no_uring(), nullptr;
    w->slot = -1;
    for (int64_t i = 0; i < u->file_count && w->slot < 0; i++) if (u->handles[i] == whole(handle)) w->slot = (int)i;
    if (w->slot >= 0) return u;
    HostHandle *h = *place_of_handle(whole(handle));
    if (!h || h->kind == IS_POLLER || h->ring) return *why = problem("", "bad fd"), nullptr;
    w->file = h->file;
    if (h->kind == IS_LISTENER && !h->is_eager) set_waiting(h, true);
    return u;
}

static int64_t place_in_file(V offset) { return whole(offset) < 0 ? -1 : whole(offset); }

static void set_part(Work *w, void *bytes, int64_t len) {
    w->parts = room_for(nullptr, sizeof *w->parts);
    w->parts[0] = (struct iovec){bytes, (size_t)len};
    w->part_count = 1;
}

LOCAL V host_sys_iouring_submit_nop(V id, V token) {
    Uring *u = uring_of(id);
    return u ? put_work(u, (Work){.token = whole(token), .slot = -1}) : no_uring();
}

LOCAL V host_sys_iouring_submit_timeout(V id, V time, V token) {
    Uring *u = uring_of(id);
    if (!u) return no_uring();
    if (whole(time) < 0) return problem("", "negative timeout");
    int64_t limit = limit_of(time);
    return put_work(u, (Work){.token = whole(token), .deed = SLEEPS, .slot = -1, .offset = limit, .time = {limit / 1000000000, limit % 1000000000}});
}

LOCAL V host_sys_iouring_submit_poll_add(V id, V file, V events, V token) {
    Work w = {.token = whole(token), .deed = POLLS, .events = (uint32_t)whole(events)};
    V why;
    Uring *u = ring_and_file(id, file, &w, &why);
    return u ? put_work(u, w) : why;
}

LOCAL V host_sys_iouring_submit_accept(V id, V file, V token) {
    Work w = {.token = whole(token), .deed = ACCEPTS};
    V why;
    Uring *u = ring_and_file(id, file, &w, &why);
    return u ? put_work(u, w) : why;
}

LOCAL V host_sys_iouring_submit_fsync(V id, V file, V token) {
    Work w = {.token = whole(token), .deed = SYNCS};
    V why;
    Uring *u = ring_and_file(id, file, &w, &why);
    return u ? put_work(u, w) : why;
}

enum { MOST_AT_ONCE = 1 << 26 };

static V put_read(V id, V file, V count, V offset, V token, Deed deed) {
    Work w = {.token = whole(token), .deed = deed, .offset = place_in_file(offset)};
    V why;
    Uring *u = ring_and_file(id, file, &w, &why);
    if (!u) return why;
    int64_t len = clamped(whole(count), 1, MOST_AT_ONCE);
    w.data = bytes_with_room(0, len);
    set_part(&w, AS(Bytes, w.data)->items, len);
    return put_work(u, w);
}

static V put_write(V id, V file, V v, V offset, V token, Deed deed) {
    Work w = {.token = whole(token), .deed = deed, .offset = place_in_file(offset), .data = payload(v)};
    V why;
    Uring *u = ring_and_file(id, file, &w, &why);
    if (!u) {
        drop(w.data);
        return why;
    }
    set_part(&w, (void *)bytes_in(w.data), length(w.data));
    return put_work(u, w);
}

LOCAL V host_sys_iouring_submit_read(V id, V file, V len, V offset, V token) { return put_read(id, file, len, offset, token, READS); }
LOCAL V host_sys_iouring_submit_recv(V id, V file, V len, V token) { return put_read(id, file, len, INT(-1), token, GETS); }
LOCAL V host_sys_iouring_submit_write(V id, V file, V v, V offset, V token) { return put_write(id, file, v, offset, token, WRITES); }
LOCAL V host_sys_iouring_submit_send(V id, V file, V v, V token) { return put_write(id, file, v, INT(-1), token, PUTS); }

// Fills several parts, whose bytes come back as one.
LOCAL V host_sys_iouring_submit_readv(V id, V file, V lens, V offset, V token) {
    HELD V all = lens;
    Work w = {.token = whole(token), .deed = READS_PARTS, .offset = place_in_file(offset)};
    V why;
    Uring *u = ring_and_file(id, file, &w, &why);
    if (!u) return why;
    int64_t count = is_list(all) ? list_length(all) : 0, total = 0;
    w.part_count = (int)clamped(count, 0, 1025);
    w.parts = room_for(nullptr, (size_t)(w.part_count + 1) * sizeof *w.parts);
    for (int i = 0; i < w.part_count; i++) total += (int64_t)(w.parts[i].iov_len = (size_t)clamped(whole(element(all, i)), 1, MOST_AT_ONCE));
    w.data = bytes_with_room(0, total);
    unsigned char *at = AS(Bytes, w.data)->items;
    for (int i = 0; i < w.part_count; i++) w.parts[i].iov_base = at, at += w.parts[i].iov_len;
    return put_work(u, w);
}

LOCAL V host_sys_iouring_submit_writev(V id, V file, V parts, V offset, V token) {
    HELD V all = parts;
    Work w = {.token = whole(token), .deed = WRITES_PARTS, .offset = place_in_file(offset)};
    V why;
    Uring *u = ring_and_file(id, file, &w, &why);
    if (!u) return why;
    w.part_count = (int)clamped(is_list(all) ? list_length(all) : 0, 0, 1025);
    w.parts = room_for(nullptr, (size_t)(w.part_count + 1) * sizeof *w.parts);
    w.data = array_with_room(0, w.part_count);
    for (int i = 0; i < w.part_count; i++) {
        V part = payload(element(all, i));
        w.parts[i] = (struct iovec){(void *)bytes_in(part), (size_t)length(part)};
        push(&w.data, part);
    }
    return put_work(u, w);
}

static V bad_buffer(void) { return problem("", "bad buffer index"); }

LOCAL V host_sys_iouring_submit_read_fixed(V id, V file, V buffer, V len, V offset, V token) {
    Work w = {.token = whole(token), .deed = READS_FIXED, .offset = place_in_file(offset), .len = clamped(whole(len), 1, MOST_AT_ONCE)};
    V why;
    Uring *u = ring_and_file(id, file, &w, &why);
    if (!u) return why;
    if (whole(buffer) < 0 || whole(buffer) > UINT16_MAX) return bad_buffer();
    w.fixed = (int)whole(buffer);
    return put_work(u, w);
}

LOCAL V host_sys_iouring_submit_write_fixed(V id, V file, V buffer, V v, V offset, V token) {
    Work w = {.token = whole(token), .deed = WRITES_FIXED, .offset = place_in_file(offset), .data = payload(v)};
    V why;
    Uring *u = ring_and_file(id, file, &w, &why);
    bool is_good = whole(buffer) >= 0 && whole(buffer) <= UINT16_MAX;
    if (!u || !is_good) {
        drop(w.data);
        return u ? bad_buffer() : why;
    }
    w.fixed = (int)whole(buffer);
    w.len = length(w.data);
    return put_work(u, w);
}

LOCAL V host_sys_iouring_submit(V id) {
    Uring *u = uring_of(id);
    if (!u) return no_uring();
    if (!u->is_native) return INT(stage_all(u));
    int64_t count = u->native.unsent;
    int why = hand_over(&u->native, 0, 0);
    return why ? fault("", why) : INT(count - u->native.unsent);
}

// What the program gets for a piece of work that is done, which ends here.
static V completion(Uring *u, Work *w) {
    V data = NONE;
    int64_t result = w->result;
    if (w->deed == READS_FIXED && result > 0) data = bytes_of(u->buffers[w->fixed].bytes, result);
    if (w->deed == READS_FIXED || w->deed == WRITES_FIXED) u->buffers[w->fixed].is_busy = false;
    if ((w->deed == READS || w->deed == GETS || w->deed == READS_PARTS) && result > 0) {
        data = taken(&w->data);
        AS(Bytes, data)->len = result;
    }
    if (data.tag == T_NONE) data = bytes_of(nullptr, 0);
    if (w->deed == ACCEPTS && result >= 0) result = new_handle(IS_STREAM, (int)result).i;
    V made_now = map(5, (V[]){
        text_from("token"), INT(w->token), text_from("result"), INT(result), text_from("events"), INT(w->deed == POLLS && result > 0 ? result : 0),
        text_from("flags"), INT(w->flags), text_from("data"), data,
    });
    free_work(w);
    u->in_flight--;
    return made_now;
}

static void free_uring(Uring *u) {
    WorkList *lists[] = {&u->staged, &u->pending, &u->done};
    for (int i = 0; i < 3; i++) for (Work *w = lists[i]->first, *next; w; w = next) next = w->after, free_work(w);
    // What the system still has may use these.
    for (int64_t i = 0; i < u->buffer_count && !u->given.len; i++) free(u->buffers[i].bytes);
    for (int64_t i = 0; i < u->file_count && !u->is_native; i++) close(u->files[i]);
    free(u->buffers), free(u->files), free(u->handles);
    free(u);
}

static V finished_work(Uring *u, int64_t least, int64_t most, int64_t limit) {
    if (least > u->in_flight) least = u->in_flight;
    int64_t end = end_of(limit);
    int why = 0;
    u->users++;
    if (u->is_native) why = wait_native(u, least, end);
    else wait_here(u, least, end);
    u->users--;
    if (u->is_closed) {
        if (!u->users) free_uring(u);
        return no_uring();
    }
    if (why) return fault("", why);
    if (u->is_native) take_done(u, most);
    V all = array(0, nullptr);
    for (int64_t i = 0; i < most && u->done.first; i++) {
        Work *w = u->done.first;
        remove_work(&u->done, w);
        push(&all, completion(u, w));
    }
    return all;
}

LOCAL V host_sys_iouring_submit_and_wait(V id, V least, V most, V limit) {
    Uring *u = uring_of(id);
    return u ? finished_work(u, clamped(whole(least), 0, INT32_MAX), clamped(whole(most), 1, 4096), whole(limit)) : no_uring();
}

LOCAL V host_sys_iouring_wait(V id, V most, V limit) {
    Uring *u = uring_of(id);
    return u ? finished_work(u, whole(limit) != 0, clamped(whole(most), 1, 4096), whole(limit)) : no_uring();
}

LOCAL V host_sys_iouring_register_buffers(V id, V count, V size) {
    Uring *u = uring_of(id);
    if (!u) return no_uring();
    if (u->buffer_count) return fault("", EBUSY);
    int64_t len = whole(count), each = whole(size);
    if (len < 1 || len > UINT16_MAX || each < 1 || each > 1 << 30) return fault("", EINVAL);
    FixedBuffer *buffers = room_for(nullptr, (size_t)len * sizeof *buffers);
    struct iovec *parts = room_for(nullptr, (size_t)len * sizeof *parts);
    for (int64_t i = 0; i < len; i++) {
        buffers[i] = (FixedBuffer){.bytes = calloc((size_t)each, 1)};
        if (!buffers[i].bytes) stop("panic: out of memory");
        parts[i] = (struct iovec){buffers[i].bytes, (size_t)each};
    }
    int why = u->is_native ? register_native(u, IORING_REGISTER_BUFFERS, parts, len) : 0;
    free(parts);
    if (why) {
        for (int64_t i = 0; i < len; i++) free(buffers[i].bytes);
        free(buffers);
        return fault("", why);
    }
    u->buffers = buffers, u->buffer_count = len, u->buffer_size = each;
    return BOOL(true);
}

LOCAL V host_sys_iouring_unregister_buffers(V id) {
    Uring *u = uring_of(id);
    if (!u) return no_uring();
    for (int64_t i = 0; i < u->buffer_count; i++) if (u->buffers[i].is_busy) return fault("", EBUSY);
    if (!u->buffer_count) return BOOL(true);
    int why = u->is_native ? register_native(u, IORING_UNREGISTER_BUFFERS, nullptr, 0) : 0;
    if (why) return fault("", why);
    while (u->buffer_count) free(u->buffers[--u->buffer_count].bytes);
    free(u->buffers);
    u->buffers = nullptr;
    return BOOL(true);
}

LOCAL V host_sys_iouring_register_files(V id, V all) {
    HELD V wanted = all;
    Uring *u = uring_of(id);
    if (!u) return no_uring();
    int64_t count = is_list(wanted) ? list_length(wanted) : 0;
    int64_t *handles = room_for(nullptr, (size_t)(count + 1) * sizeof *handles);
    int *files = room_for(nullptr, (size_t)(count + 1) * sizeof *files), why = 0;
    bool is_good = true;
    for (int64_t i = 0; i < count && is_good; i++) {
        handles[i] = whole(element(wanted, i));
        HostHandle *h = *place_of_handle(handles[i]);
        is_good = h && h->kind != IS_POLLER && !h->ring;
        if (is_good && h->kind == IS_LISTENER && !h->is_eager) set_waiting(h, true);
        if (is_good) files[i] = h->file;
    }
    if (is_good) why = u->file_count ? EBUSY : !count ? EINVAL : u->is_native ? register_native(u, IORING_REGISTER_FILES, files, count) : 0;
    // As the system does, this keeps the files open.
    for (int64_t i = 0; i < count && is_good && !why && !u->is_native; i++) files[i] = fcntl(files[i], F_DUPFD_CLOEXEC, 0);
    if (!is_good || why) {
        free(handles), free(files);
        return is_good ? fault("", why) : problem("", "bad fd");
    }
    u->handles = handles, u->files = files, u->file_count = count;
    return BOOL(true);
}

LOCAL V host_sys_iouring_unregister_files(V id) {
    Uring *u = uring_of(id);
    if (!u) return no_uring();
    int why = u->file_count && u->is_native ? register_native(u, IORING_UNREGISTER_FILES, nullptr, 0) : 0;
    if (why) return fault("", why);
    for (int64_t i = 0; i < u->file_count && !u->is_native; i++) close(u->files[i]);
    free(u->files), free(u->handles);
    u->files = nullptr, u->handles = nullptr, u->file_count = 0;
    return BOOL(true);
}

LOCAL V host_sys_iouring_close(V id) {
    Uring *u = uring_of(id);
    if (!u) return BOOL(false);
    for (Uring **at = &urings; *at; at = &(*at)->next) {
        if (*at != u) continue;
        *at = u->next;
        break;
    }
    u->is_closed = true;
    if (u->is_native) close_native(u);
    if (!u->users) free_uring(u);
    return BOOL(true);
}
