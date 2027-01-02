// The host: files and sockets that a program holds by a number, and waiting for several of them.

#ifndef _WIN32
#include <netdb.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <arpa/inet.h>
#include <sys/socket.h>
#endif
#ifdef __linux__
#include <sys/epoll.h>
#endif

typedef enum { IS_FILE, IS_LISTENER, IS_STREAM, IS_UDP, IS_POLLER, IS_RING } HandleKind;
typedef struct Ring Ring;

// What keeps a connection secret: its session (`host/tls.sr`), and the function that takes the session further.
typedef struct {
    V session, step;
    // What the program has not read yet, from `at`, and what the socket has not taken yet, from `sent`.
    V plain, out;
    int64_t at, sent;
    // `has_begun`: something has come through it.
    bool is_open, is_ended, has_begun;
} Shield;

// What a step is for.
enum { SHIELD_TAKES, SHIELD_WRITES, SHIELD_ENDS };

// `users` are calls that wait in it. It ends when it is closed and the last of them is gone.
typedef struct HostHandle {
    struct HostHandle *next;
    int64_t id;
    HandleKind kind;
    int file, users;
    // `is_eager`: the program asked for calls that do not wait. `waits`: calls wait in the system.
    bool is_eager, is_closed, waits;
    // In nanoseconds, or 0.
    int64_t read_limit, write_limit;
    // Bytes instead of a file.
    Ring *ring;
    Shield *shield;
} HostHandle;

static HostHandle *handles[1024];
static int64_t last_handle;

static HostHandle **place_of_handle(int64_t id) {
    HostHandle **at = &handles[(uint64_t)id % 1024];
    while (*at && (*at)->id != id) at = &(*at)->next;
    return at;
}

static HostHandle *handle_of(int64_t id, HandleKind kind) {
    HostHandle *h = *place_of_handle(id);
    return h && h->kind == kind ? h : nullptr;
}

static V new_handle(HandleKind kind, int file) {
    HostHandle *h = room_for(nullptr, sizeof(HostHandle));
    *h = (HostHandle){.id = ++last_handle, .kind = kind, .file = file};
    HostHandle **at = place_of_handle(h->id);
    h->next = *at;
    *at = h;
    return INT(h->id);
}

static int64_t bytes_left(V data, int64_t from) { return data.tag == T_NONE ? 0 : length(data) - from; }

static void join_bytes(V *data, int64_t *from, V more) {
    if (!bytes_left(more, 0)) {
        drop(more);
        return;
    }
    if (bytes_left(*data, *from)) {
        *data = host_sys_bytes_concat(taken(data), more);
        return;
    }
    assign(data, more);
    *from = 0;
}

// The result is what went wrong, or none. There may be something to send all the same.
static V move_shield(Shield *s, int what, V data) {
    V parts = called(s->step, 3, (V[]){taken(&s->session), INT(what), data});
    V *items = AS(Array, parts)->items;
    s->session = taken(&items[0]);
    join_bytes(&s->plain, &s->at, taken(&items[1]));
    join_bytes(&s->out, &s->sent, taken(&items[2]));
    V why = taken(&items[3]);
    s->is_open = items[4].i & 1, s->is_ended = items[4].i & 2;
    drop(parts);
    return why;
}

// `session` as one that has begun.
static Shield *new_shield(V session, V step) {
    Shield *s = room_for(nullptr, sizeof(Shield));
    *s = (Shield){.session = session, .step = step, .plain = NONE, .out = NONE};
    drop(move_shield(s, SHIELD_WRITES, bytes_of("", 0)));
    return s;
}

static void free_shield(Shield *s) {
    if (!s) return;
    drop(s->session), drop(s->step), drop(s->plain), drop(s->out);
    free(s);
}

static void end_handle(HostHandle *h) {
    if (!h->is_closed || h->users) return;
    free_shield(h->shield);
    if (h->ring) free(h->ring);
    else close(h->file);
    free(h);
}

// Sends what the socket takes now. The result is 1 if that was all, 0 if not, and -1 for an error.
static int send_shielded(int file, Shield *s) {
    int64_t left;
    while ((left = bytes_left(s->out, s->sent)) > 0) {
        ssize_t n = send(file, bytes_in(s->out) + s->sent, (size_t)left, MSG_DONTWAIT | MSG_NOSIGNAL);
        if (n > 0) s->sent += n;
        else if (errno != EINTR) return errno == EAGAIN ? 0 : -1;
    }
    assign(&s->out, NONE);
    s->sent = 0;
    return 1;
}

// Tells the other side that this was all.
static void say_end(int file, Shield *s) {
    if (!s) return;
    drop(move_shield(s, SHIELD_ENDS, NONE));
    send_shielded(file, s);
}

#ifdef HAS_KQUEUE
// What a program wants to know of a socket, which a queue of the system keeps for each direction.
typedef struct Wish { struct Wish *next; int64_t poller, handle, token; uint32_t events; } Wish;
static Wish *wishes;

static Wish **place_of_wish(int64_t poller, int64_t handle) {
    Wish **at = &wishes;
    while (*at && ((*at)->poller != poller || (*at)->handle != handle)) at = &(*at)->next;
    return at;
}

static void forget_wish(Wish **at) {
    Wish *w = *at;
    *at = w->next;
    free(w);
}

static void forget_wishes(int64_t id) {
    for (Wish **at = &wishes; *at;) {
        if ((*at)->poller == id || (*at)->handle == id) forget_wish(at);
        else at = &(*at)->next;
    }
}

static bool change_queue(int queue, int file, int filter, int flags, int64_t number) {
    struct kevent change;
    EV_SET(&change, file, filter, flags, 0, 0, (void *)number);
    return kevent(queue, &change, 1, nullptr, 0, nullptr) == 0;
}
#endif

static bool close_handle(int64_t id) {
    HostHandle **at = place_of_handle(id), *h = *at;
    if (!h) return false;
    say_end(h->file, h->shield);
    *at = h->next;
    h->is_closed = true;
    // This wakes those that wait in it.
    if (h->users && h->kind != IS_FILE && h->kind != IS_POLLER) {
        shutdown(h->file, SHUT_RDWR);
#if defined HAS_KQUEUE || defined _WIN32
        wake_watchers(h->file);
#endif
    }
#ifdef HAS_KQUEUE
    forget_wishes(id);
#endif
    end_handle(h);
    return true;
}

// Waits after a call that found nothing. False if there is no reason to call again; `errno` stays for the error.
static bool await_handle(HostHandle *h, short events, int64_t end) {
    if (errno == EINTR) return true;
    if (errno != EAGAIN || h->is_eager) return false;
    struct pollfd file = {h->file, events, 0};
    h->users++;
    bool is_ready = await_files(&file, 1, end);
    // Only a connection says at its next call that it was closed.
    is_ready &= !h->is_closed || h->kind == IS_STREAM;
    h->users--;
    errno = EAGAIN;
    return is_ready;
}

// An accept in a ring has to wait in the system, any other must not.
static void set_waiting(HostHandle *h, bool waits) {
    if (h->waits != waits) fcntl(h->file, F_SETFL, waits ? 0 : O_NONBLOCK);
    h->waits = waits;
}

static int64_t end_after(int64_t limit) { return limit ? time_after(limit) : INT64_MAX; }

// --- files ---

LOCAL V host_sys_fd_open(V path, V mode) {
    static const struct { const char *name; int flags; } modes[] = {
        {"r", O_RDONLY}, {"w", O_WRONLY | O_CREAT | O_TRUNC}, {"a", O_WRONLY | O_CREAT | O_APPEND},
        {"rw", O_RDWR | O_CREAT}, {"w+", O_RDWR | O_CREAT | O_TRUNC}, {"x", O_RDWR | O_CREAT | O_EXCL},
    };
    V name = common_display(mode);
    const char *wanted = is_absent(mode) || !as_text(name)->len ? "r" : AS(Text, name)->bytes;
    int flags = -1;
    for (int i = 0; i < 6; i++) if (strcmp(modes[i].name, wanted) == 0) flags = modes[i].flags;
    V result;
    if (flags < 0) {
        V message = text_from("bad open mode '");
        add_c(&message, wanted), add_c(&message, "'");
        result = failure(message);
    } else {
        int file = open(file_name(path), flags | O_CLOEXEC, 0666);
        result = file < 0 ? fault("", errno) : new_handle(IS_FILE, file);
    }
    drop(path), drop(name);
    return result;
}

LOCAL V host_sys_fd_close(V id) { return BOOL(close_handle(whole(id))); }

// Closes `id` once `task` has ended, however it ends.
LOCAL V host_sys_fd_close_after(V id, V task) {
    if (task.tag == T_TASK) {
        Task *t = (Task *)task.b;
        if (t->is_over) close_handle(whole(id));
        else {
            if (t->closes.tag == T_NONE) t->closes = array(0, nullptr);
            push(&t->closes, INT(whole(id)));
        }
    }
    drop(task);
    return NONE;
}

static V no_file(void) { return problem("", "bad file fd"); }

LOCAL V host_sys_fd_size(V id) {
    HostHandle *h = handle_of(whole(id), IS_FILE);
    struct stat info;
    if (!h) return no_file();
    return fstat(h->file, &info) == 0 ? INT(info.st_size) : fault("", errno);
}

LOCAL V host_sys_fd_read(V id, V count, V offset) {
    HostHandle *h = handle_of(whole(id), IS_FILE);
    if (!h) return no_file();
    int64_t len = clamped(whole(count), 1, 1 << 26), from = whole(offset);
    struct stat info;
    // Room for what is there, not for all that was asked for.
    if (fstat(h->file, &info) == 0 && S_ISREG(info.st_mode) && info.st_size < len) len = info.st_size + 1;
    V data = bytes_with_room(0, len);
    Bytes *b = AS(Bytes, data);
    ssize_t got;
    do got = from < 0 ? read(h->file, b->items, (size_t)len) : pread(h->file, b->items, (size_t)len, from); while (got < 0 && errno == EINTR);
    if (got >= 0) {
        b->len = got;
        return data;
    }
    int why = errno;
    drop(data);
    return fault("", why);
}

LOCAL V host_sys_fd_write(V id, V v, V offset) {
    V data = payload(v);
    int64_t from = whole(offset), len = length(data), done = 0;
    HostHandle *h = handle_of(whole(id), IS_FILE);
    int why = 0;
    while (h && done < len && !why) {
        const unsigned char *bytes = bytes_in(data) + done;
        ssize_t n = from < 0 ? write(h->file, bytes, (size_t)(len - done)) : pwrite(h->file, bytes, (size_t)(len - done), from + done);
        if (n >= 0) done += n;
        else if (errno != EINTR) why = errno;
    }
    drop(data);
    return !h ? no_file() : why ? fault("", why) : INT(len);
}

LOCAL V host_sys_fd_sync(V id) {
    HostHandle *h = handle_of(whole(id), IS_FILE);
    if (!h) return no_file();
    return fsync(h->file) == 0 ? BOOL(true) : fault("", errno);
}

LOCAL V host_sys_fd_truncate(V id, V len) {
    HostHandle *h = handle_of(whole(id), IS_FILE);
    if (!h) return no_file();
    return ftruncate(h->file, clamped(whole(len), 0, INT64_MAX)) == 0 ? BOOL(true) : fault("", errno);
}

// --- addresses ---

static V address_text(const struct sockaddr_storage *a) {
    char host[INET6_ADDRSTRLEN], text[INET6_ADDRSTRLEN + 32], scope[16] = "";
    if (a->ss_family == AF_INET) {
        const struct sockaddr_in *four = (const struct sockaddr_in *)a;
        inet_ntop(AF_INET, &four->sin_addr, host, sizeof host);
        snprintf(text, sizeof text, "%s:%d", host, ntohs(four->sin_port));
    } else {
        const struct sockaddr_in6 *six = (const struct sockaddr_in6 *)a;
        inet_ntop(AF_INET6, &six->sin6_addr, host, sizeof host);
        if (six->sin6_scope_id) snprintf(scope, sizeof scope, "%%%u", (unsigned)six->sin6_scope_id);
        snprintf(text, sizeof text, "[%s%s]:%d", host, scope, ntohs(six->sin6_port));
    }
    return text_from(text);
}

// The addresses of `host:port`; else `why` says what is wrong with it.
static struct addrinfo *addresses_of(V address, int kind, V *why) {
    Text *t = as_text(address);
    const char *colon = memrchr(t->bytes, ':', (size_t)t->len);
    *why = NONE;
    if (!colon || memchr(t->bytes, 0, (size_t)t->len)) return *why = problem("", "invalid socket address"), nullptr;
    const char *port = colon + 1, *digits = *port == '+' ? port + 1 : port;
    if (!*digits || strspn(digits, "0123456789") != strlen(digits) || strtoul(digits, nullptr, 10) > 65535 || strlen(digits) > 18) return *why = problem("", "invalid port value"), nullptr;
    bool in_brackets = t->bytes[0] == '[' && colon > t->bytes && colon[-1] == ']';
    V host = in_brackets ? text_of(t->bytes + 1, colon - t->bytes - 2) : text_of(t->bytes, colon - t->bytes);
    struct addrinfo wanted = {.ai_socktype = kind}, *found = nullptr;
    int failed = getaddrinfo(AS(Text, host)->bytes, digits, &wanted, &found);
    drop(host);
    if (!failed) return found;
#ifdef _WIN32
    failed_as((DWORD)failed);
    *why = fault("", errno);
#else
    *why = problem("failed to lookup address information", failed == EAI_SYSTEM ? strerror(errno) : gai_strerror(failed));
#endif
    return nullptr;
}

LOCAL V host_sys_dns_lookup(V address) {
    V why, all = array(0, nullptr);
    struct addrinfo *found = addresses_of(address, SOCK_STREAM, &why);
    for (struct addrinfo *at = found; at; at = at->ai_next) push(&all, address_text((struct sockaddr_storage *)at->ai_addr));
    if (found) freeaddrinfo(found);
    drop(address);
    if (why.tag == T_NONE) return all;
    drop(all);
    return why;
}

// `what: address: message`, and the address goes.
static V about_address(const char *what, V address, V why) {
    V message = text_from(what);
    append(&message, address);
    add_c(&message, ": ");
    append(&message, hold(AS(Error, why)->message));
    drop(why);
    return failure(message);
}

// A socket of that kind at one of the addresses, or -1 and why there is none. Several may be at one address if all of
// them `share` it.
static int open_socket(HandleKind kind, V address, bool shares, bool listens, V *why) {
    int type = kind == IS_UDP ? SOCK_DGRAM : SOCK_STREAM, file = -1, one = 1, code = 0;
    struct addrinfo *found = addresses_of(address, type, why);
    for (struct addrinfo *at = found; at && file < 0; at = at->ai_next) {
        file = new_socket(at->ai_family, type | SOCK_CLOEXEC | (kind == IS_LISTENER ? SOCK_NONBLOCK : 0), 0);
        if (file >= 0 && kind == IS_LISTENER) setsockopt(file, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one);
        if (file >= 0 && shares) setsockopt(file, SOL_SOCKET, SO_REUSEPORT, &one, sizeof one);
        if (file >= 0 && bind(file, at->ai_addr, at->ai_addrlen) == 0 && (!listens || listen(file, SOMAXCONN) == 0)) break;
        code = errno;
        if (file >= 0) close(file);
        file = -1;
    }
    if (found) freeaddrinfo(found);
    if (file < 0 && why->tag == T_NONE) *why = fault("", code);
    return file;
}

// `what` stands before the message of an error, unless it is null.
static V bound(HandleKind kind, V address, const char *what) {
    V why;
    int file = open_socket(kind, address, false, kind == IS_LISTENER, &why);
    if (file >= 0 || !what) {
        drop(address);
        return file >= 0 ? new_handle(kind, file) : why;
    }
    return about_address(what, address, why);
}

LOCAL V host_sys_tcp_listen(V address) { return bound(IS_LISTENER, address, "bind "); }
LOCAL V host_sys_udp_bind(V address) { return bound(IS_UDP, address, nullptr); }

static V no_socket(void) { return problem("", "bad socket fd"); }

typedef int NameOf(int file, struct sockaddr *address, socklen_t *len);

static V end_of_socket(HostHandle *h, NameOf *name_of) {
    struct sockaddr_storage address;
    socklen_t len = sizeof address;
    return name_of(h->file, (struct sockaddr *)&address, &len) == 0 ? address_text(&address) : fault("", errno);
}

LOCAL V host_sys_fd_local_addr(V id) {
    HostHandle *h = *place_of_handle(whole(id));
    return h && h->kind != IS_FILE && h->kind != IS_POLLER ? end_of_socket(h, getsockname) : no_socket();
}

LOCAL V host_sys_fd_peer_addr(V id) {
    HostHandle *h = handle_of(whole(id), IS_STREAM);
    return h ? end_of_socket(h, getpeername) : problem("", "bad tcp fd");
}

LOCAL V host_sys_fd_raw(V id) {
    HostHandle *h = *place_of_handle(whole(id));
    return h && h->kind != IS_POLLER && !h->ring ? INT(h->file) : problem("", "bad fd");
}

// --- streams ---

LOCAL V host_sys_tcp_accept(V id) {
    HostHandle *h = handle_of(whole(id), IS_LISTENER);
    if (!h) return problem("", "bad listen fd");
    set_waiting(h, false);
    h->users++;
    int file;
    do file = accept4(h->file, nullptr, nullptr, SOCK_CLOEXEC); while (file < 0 && await_handle(h, POLLIN, INT64_MAX));
    int why = errno;
    bool is_closed = h->is_closed;
    h->users--;
    end_handle(h);
    return file >= 0 ? new_handle(IS_STREAM, file) : is_closed ? problem("", "the socket was closed") : fault("", why);
}

// The result is 0 or what went wrong; -1 if the time is over.
static int connected(int file, const struct addrinfo *to, int64_t end) {
    if (connect(file, to->ai_addr, to->ai_addrlen) == 0) return 0;
    if (errno != EINPROGRESS && errno != EINTR) return errno;
    struct pollfd wanted = {file, POLLOUT, 0};
    int why = 0;
    socklen_t len = sizeof why;
#ifdef _WIN32
    // Before the version of 2020, the system tells of a failure only to who asks.
    for (;;) {
        int64_t next = time_after(50000000);
        if (await_files(&wanted, 1, next < end ? next : end)) break;
        if (getsockopt(file, SOL_SOCKET, SO_ERROR, &why, &len) == 0 && why) return why;
        if (clock_now() >= end) return -1;
    }
#else
    if (!await_files(&wanted, 1, end)) return -1;
#endif
    getsockopt(file, SOL_SOCKET, SO_ERROR, &why, &len);
    return why;
}

LOCAL V host_sys_tcp_connect(V address, V limit) {
    int64_t end = whole(limit) > 0 ? end_of(whole(limit)) : INT64_MAX;
    int file = -1, code = 0;
    V why;
    struct addrinfo *found = addresses_of(address, SOCK_STREAM, &why);
    for (struct addrinfo *at = found; at && file < 0 && code >= 0; at = at->ai_next) {
        file = new_socket(at->ai_family, SOCK_STREAM | SOCK_CLOEXEC | SOCK_NONBLOCK, 0);
        code = file < 0 ? errno : connected(file, at, end);
        if (code && file >= 0) close(file), file = -1;
    }
    if (found) freeaddrinfo(found);
    if (file < 0) return about_address("connect ", address, why.tag == T_ERROR ? why : code < 0 ? problem("", "connection timed out") : fault("", code));
    drop(address);
    fcntl(file, F_SETFL, USUAL_FLAGS);
    return new_handle(IS_STREAM, file);
}

// Sends everything that waits in the shield. False if the time was over or the connection is lost.
static bool send_waiting(HostHandle *h, int64_t end) {
    for (;;) {
        int done = send_shielded(h->file, h->shield);
        if (done > 0) return true;
        if (done < 0 || !await_handle(h, POLLOUT, end)) return false;
    }
}

static V read_shielded(HostHandle *h, unsigned char *room, int64_t len, int64_t end) {
    Shield *s = h->shield;
    for (;;) {
        int64_t left = bytes_left(s->plain, s->at);
        if (left > 0) {
            int64_t taken_now = left < len ? left : len;
            V data = s->at || taken_now < left ? bytes_of(bytes_in(s->plain) + s->at, taken_now) : taken(&s->plain);
            s->at += taken_now;
            if (taken_now == left) assign(&s->plain, NONE), s->at = 0;
            return data;
        }
        if (s->is_ended || h->is_closed) return bytes_of("", 0);
        ssize_t got;
        do got = recv(h->file, room, 1 << 16, MSG_DONTWAIT); while (got < 0 && await_handle(h, POLLIN, end));
        if (got < 0) return fault("", errno);
        V why = move_shield(s, SHIELD_TAKES, bytes_of(room, got));
        // An answer that the socket does not take now goes out with the next write.
        send_shielded(h->file, s);
        if (as_text(why)->len) return failure(why);
        drop(why);
    }
}

LOCAL V host_sys_tcp_read(V id, V count) {
    HostHandle *h = handle_of(whole(id), IS_STREAM);
    if (!h) return problem("", "bad tcp fd");
    int64_t len = clamped(whole(count), 1, 1 << 20), end = end_after(h->read_limit);
    // Most reads get little, and what they get may stay for long.
    static unsigned char *room;
    if (!room) room = room_for(nullptr, 1 << 20);
    h->users++;
    if (h->shield) {
        V data = read_shielded(h, room, len, end);
        h->users--;
        end_handle(h);
        return data;
    }
    ssize_t got;
    do got = recv(h->file, room, (size_t)len, MSG_DONTWAIT); while (got < 0 && await_handle(h, POLLIN, end));
    int why = errno;
    V data = got < 0 ? fault("", why) : bytes_of(room, got);
    h->users--;
    end_handle(h);
    return data;
}

// Gives how much was sent: all of it, unless the time was over or the socket does not wait.
LOCAL V host_sys_tcp_write(V id, V v) {
    V data = payload(v);
    HostHandle *h = handle_of(whole(id), IS_STREAM);
    int64_t len = length(data), done = 0;
    if (!h) {
        drop(data);
        return problem("", "bad tcp fd");
    }
    h->users++;
    bool goes_on = true;
    // What the shield has taken counts as sent: it cannot be taken back.
    while (h->shield && done < len && (goes_on = send_waiting(h, end_after(h->write_limit)))) {
        int64_t part = len - done < 1 << 18 ? len - done : 1 << 18;
        drop(move_shield(h->shield, SHIELD_WRITES, done || part < len ? bytes_of(bytes_in(data) + done, part) : hold(data)));
        done += part;
        // If it does not wait, the rest goes out with the next call.
        goes_on = send_waiting(h, end_after(h->write_limit)) || errno == EAGAIN && h->is_eager;
    }
    while (done < len && goes_on) {
        ssize_t n = send(h->file, bytes_in(data) + done, (size_t)(len - done), MSG_DONTWAIT | MSG_NOSIGNAL);
        if (n >= 0) done += n;
        else goes_on = await_handle(h, POLLOUT, end_after(h->write_limit));
    }
    int why = errno;
    if (why == EAGAIN && done && (!h->shield || h->is_eager)) goes_on = true;
    h->users--;
    end_handle(h);
    drop(data);
    return goes_on ? INT(done) : fault("", why);
}

LOCAL V host_sys_tcp_shutdown(V id, V how) {
    HostHandle *h = handle_of(whole(id), IS_STREAM);
    if (!h) return problem("", "bad tcp fd");
    int64_t half = whole(how);
    if (half) say_end(h->file, h->shield);
    return shutdown(h->file, half == 0 ? SHUT_RD : half == 1 ? SHUT_WR : SHUT_RDWR) == 0 ? BOOL(true) : fault("", errno);
}

LOCAL V host_sys_socket_set_timeout(V id, V read, V write) {
    HostHandle *h = *place_of_handle(whole(id));
    if (!h || h->kind != IS_STREAM && h->kind != IS_UDP) return no_socket();
    h->read_limit = limit_of(read);
    h->write_limit = limit_of(write);
    return BOOL(true);
}

// For a connection that stays open: small messages go out at once, and a peer that is gone is noticed.
LOCAL V host___keep_alive(V id) {
    HostHandle *h = handle_of(whole(id), IS_STREAM);
    int one = 1, seconds = 60;
    if (!h) return BOOL(false);
    setsockopt(h->file, IPPROTO_TCP, TCP_NODELAY, &one, sizeof one);
    setsockopt(h->file, SOL_SOCKET, SO_KEEPALIVE, &one, sizeof one);
#if defined __APPLE__
    setsockopt(h->file, IPPROTO_TCP, TCP_KEEPALIVE, &seconds, sizeof seconds);
#elif defined TCP_KEEPIDLE
    setsockopt(h->file, IPPROTO_TCP, TCP_KEEPIDLE, &seconds, sizeof seconds);
#endif
    return BOOL(true);
}

LOCAL V host_sys_socket_set_nonblock(V id, V on) {
    HostHandle *h = *place_of_handle(whole(id));
    if (!h || h->kind == IS_FILE || h->kind == IS_POLLER) return no_socket();
    h->is_eager = on.tag == T_NONE || truth(on);
    // Calls on the others never wait in the system: `await_handle` does that.
    if (h->kind == IS_STREAM) fcntl(h->file, F_SETFL, h->is_eager ? O_NONBLOCK : USUAL_FLAGS);
    drop(on);
    return BOOL(true);
}

// Everything on the connection goes through the session from now on.
LOCAL V host___secure(V id, V session, V step) {
    HostHandle *h = handle_of(whole(id), IS_STREAM);
    if (!h || h->shield) {
        drop(session), drop(step);
        return problem("", "bad tcp fd");
    }
    h->shield = new_shield(session, step);
    return NONE;
}

// The session of a connection, or none.
LOCAL V host___peer(V id) {
    HostHandle *h = handle_of(whole(id), IS_STREAM);
    return !h ? problem("", "bad tcp fd") : h->shield ? hold(h->shield->session) : NONE;
}

// --- datagrams ---

LOCAL V host_sys_udp_send_to(V id, V v, V address) {
    V data = payload(v), why = NONE;
    HostHandle *h = handle_of(whole(id), IS_UDP);
    struct addrinfo *found = h ? addresses_of(address, SOCK_DGRAM, &why) : nullptr;
    V result = why;
    if (found) {
        h->users++;
        ssize_t sent;
        do sent = sendto(h->file, bytes_in(data), (size_t)length(data), MSG_NOSIGNAL | MSG_DONTWAIT, found->ai_addr, found->ai_addrlen);
        while (sent < 0 && await_handle(h, POLLOUT, end_after(h->write_limit)));
        result = sent < 0 ? fault("", errno) : INT(sent);
        h->users--;
        end_handle(h);
        freeaddrinfo(found);
    }
    drop(data), drop(address);
    return h ? result : problem("", "bad udp fd");
}

LOCAL V host_sys_udp_recv_from(V id, V count) {
    HostHandle *h = handle_of(whole(id), IS_UDP);
    if (!h) return problem("", "bad udp fd");
    int64_t len = clamped(whole(count), 1, 1 << 16), end = end_after(h->read_limit);
    unsigned char room[1 << 16];
    struct sockaddr_storage from;
    socklen_t size;
    h->users++;
    ssize_t got;
    do size = sizeof from, got = recvfrom(h->file, room, (size_t)len, MSG_DONTWAIT, (struct sockaddr *)&from, &size);
    while (got < 0 && await_handle(h, POLLIN, end));
    int why = errno;
    bool is_closed = h->is_closed;
    h->users--;
    end_handle(h);
    // Without a sender nobody sent this: the socket was closed.
    if (is_closed || got >= 0 && size == 0) return problem("", "the socket was closed");
    if (got < 0) return fault("", why);
    return map(2, (V[]){text_from("data"), bytes_of(room, got), text_from("addr"), address_text(&from)});
}

// --- several at a time ---

enum { HAS_SOMETHING = POLLIN | POLLERR | POLLHUP };

// Waits for `a`, a number of this program, or `b`, one of the system. The result is 1 for `a` and 2 for `b`, added up.
LOCAL V host_sys_net_poll2(V a, V b, V limit) {
    HostHandle *h = *place_of_handle(whole(a));
    struct pollfd files[2] = {{h ? h->file : (int)whole(a), POLLIN, 0}, {(int)whole(b), POLLIN, 0}};
    // Without a limit to wait for, or if something is there already, the other tasks have no turn.
    bool has_plain = h && h->shield && (bytes_left(h->shield->plain, h->shield->at) || h->shield->is_ended);
    if (poll(files, 2, 0) == 0 && whole(limit) && !has_plain) {
        if (h) h->users++;
        await_files(files, 2, end_of(whole(limit)));
        if (h) h->users--, end_handle(h);
    }
    return INT((has_plain || files[0].revents & HAS_SOMETHING ? 1 : 0) | (files[1].revents & HAS_SOMETHING ? 2 : 0));
}

#if defined __linux__ || defined _WIN32

LOCAL V host_sys_epoll_create(void) {
    int file = epoll_create1(EPOLL_CLOEXEC);
    return file < 0 ? fault("", errno) : new_handle(IS_POLLER, file);
}

LOCAL V host_sys_epoll_ctl(V poller, V what, V id, V events, V token) {
    int64_t action = whole(what);
    if (action < EPOLL_CTL_ADD || action > EPOLL_CTL_MOD) return problem("", "invalid epoll operation");
    HostHandle *h = *place_of_handle(whole(id)), *p = handle_of(whole(poller), IS_POLLER);
    if (!h || h->kind == IS_POLLER) return no_socket();
    if (!p) return problem("", "bad poll handle");
    struct epoll_event event = {.events = (uint32_t)whole(events) & (EPOLLIN | EPOLLOUT | EPOLLERR | EPOLLHUP | EPOLLET), .data.u64 = (uint64_t)whole(token)};
    return epoll_ctl(p->file, (int)action, h->file, &event) == 0 ? BOOL(true) : fault("", errno);
}

LOCAL V host_sys_epoll_wait(V poller, V most, V limit) {
    HostHandle *p = handle_of(whole(poller), IS_POLLER);
    if (!p) return problem("", "bad poll handle");
    int64_t count = clamped(whole(most), 1, 4096);
    struct epoll_event events[4096];
    struct pollfd file = {p->file, POLLIN, 0};
    p->users++;
    int found = whole(limit) == 0 || await_files(&file, 1, end_of(whole(limit))) ? epoll_wait(p->file, events, (int)count, 0) : 0;
    int why = errno;
    p->users--;
    end_handle(p);
    if (found < 0) return fault("", why);
    V all = array(0, nullptr);
    for (int i = 0; i < found; i++) push(&all, map(2, (V[]){text_from("token"), INT((int64_t)events[i].data.u64), text_from("events"), INT(events[i].events)}));
    return all;
}

#elif defined HAS_KQUEUE

// The numbers that Linux has for these.
enum { WANTS_ADDED = 1, WANTS_GONE, WANTS_CHANGED, CAN_READ = 1, CAN_WRITE = 4, HAS_ERROR = 8, HAS_ENDED = 16 };
#define ON_CHANGES (1u << 31)

LOCAL V host_sys_epoll_create(void) {
    int file = kqueue();
    if (file < 0) return fault("", errno);
    fcntl(file, F_SETFD, FD_CLOEXEC);
    return new_handle(IS_POLLER, file);
}

LOCAL V host_sys_epoll_ctl(V poller, V what, V id, V events, V token) {
    int64_t action = whole(what);
    if (action < WANTS_ADDED || action > WANTS_CHANGED) return problem("", "invalid epoll operation");
    HostHandle *h = *place_of_handle(whole(id)), *p = handle_of(whole(poller), IS_POLLER);
    if (!h || h->kind == IS_POLLER) return no_socket();
    if (!p) return problem("", "bad poll handle");
    Wish **at = place_of_wish(p->id, h->id);
    if ((action == WANTS_ADDED) == (*at != nullptr)) return fault("", *at ? EEXIST : ENOENT);
    uint32_t before = *at ? (*at)->events : 0, after = action == WANTS_GONE ? 0 : (uint32_t)whole(events);
    static const struct { uint32_t event; int filter; } ways[] = {{CAN_READ, EVFILT_READ}, {CAN_WRITE, EVFILT_WRITE}};
    for (int i = 0; i < 2; i++) {
        // A change of the flags needs a new entry.
        if (before & ways[i].event) change_queue(p->file, h->file, ways[i].filter, EV_DELETE, 0);
        int flags = after & ON_CHANGES ? EV_ADD | EV_CLEAR : EV_ADD;
        if (after & ways[i].event && !change_queue(p->file, h->file, ways[i].filter, flags, h->id)) return fault("", errno);
    }
    if (action == WANTS_GONE) {
        forget_wish(at);
    } else if (*at) {
        (*at)->events = after, (*at)->token = whole(token);
    } else {
        *at = room_for(nullptr, sizeof(Wish));
        **at = (Wish){.poller = p->id, .handle = h->id, .token = whole(token), .events = after};
    }
    return BOOL(true);
}

LOCAL V host_sys_epoll_wait(V poller, V most, V limit) {
    HostHandle *p = handle_of(whole(poller), IS_POLLER);
    if (!p) return problem("", "bad poll handle");
    static struct kevent events[4096];
    struct pollfd file = {p->file, POLLIN, 0};
    int64_t count = clamped(whole(most), 1, 4096), id = p->id;
    p->users++;
    bool is_ready = whole(limit) == 0 || await_files(&file, 1, end_of(whole(limit)));
    int found = is_ready ? kevent(p->file, nullptr, 0, events, (int)count, &(struct timespec){}) : 0, why = errno;
    p->users--;
    end_handle(p);
    if (found < 0) return fault("", why);
    V all = array(0, nullptr);
    for (int i = 0; i < found; i++) {
        // Both directions of a socket are one event.
        int64_t handle = (int64_t)events[i].udata;
        uint32_t what = 0;
        for (int k = i; k < found; k++) {
            if (events[k].filter == 0 || (int64_t)events[k].udata != handle) continue;
            what |= events[k].filter == EVFILT_READ ? CAN_READ : CAN_WRITE;
            if (events[k].flags & EV_ERROR) what |= HAS_ERROR;
            // A peer that only sends no more still reads: the end of what it sent is something to read, as elsewhere.
            if (events[k].flags & EV_EOF && (events[k].filter == EVFILT_WRITE || events[k].fflags)) what |= HAS_ENDED;
            if (events[k].flags & EV_EOF && events[k].fflags) what |= HAS_ERROR;
            events[k].filter = 0;
        }
        const Wish *w = *place_of_wish(id, handle);
        if (what && w) push(&all, map(2, (V[]){text_from("token"), INT(w->token), text_from("events"), INT(what)}));
    }
    return all;
}

#else

static V no_poller(void) { return problem("", "socket readiness is unsupported on this platform"); }
LOCAL V host_sys_epoll_create(void) { return no_poller(); }
LOCAL V host_sys_epoll_ctl(V, V, V, V, V) { return no_poller(); }
LOCAL V host_sys_epoll_wait(V, V, V) { return no_poller(); }

#endif

LOCAL V host_sys_epoll_close(V poller) { return BOOL(handle_of(whole(poller), IS_POLLER) && close_handle(whole(poller))); }
