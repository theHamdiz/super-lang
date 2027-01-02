// The host: bytes in a ring, values that tasks share, scopes of requests, the terminal and signals.

#ifndef _WIN32
#include <sys/ioctl.h>
#include <termios.h>
#endif

// --- rings of bytes ---

struct Ring {
    int64_t room, first, len;
    unsigned char bytes[];
};

static Ring *ring_of(V id) {
    HostHandle *h = handle_of(whole(id), IS_RING);
    return h ? h->ring : nullptr;
}

static V no_ring(void) { return problem("", "bad ring buffer"); }

LOCAL V host_sys_rbuf_new(V room) {
    int64_t size = clamped(whole(room), 1, 1 << 26);
    Ring *ring = room_for(nullptr, sizeof(Ring) + (size_t)size);
    *ring = (Ring){.room = size};
    V id = new_handle(IS_RING, -1);
    handle_of(id.i, IS_RING)->ring = ring;
    return id;
}

LOCAL V host_sys_rbuf_close(V id) { return BOOL(ring_of(id) && close_handle(whole(id))); }

// How many of `n` bytes from `at` on lie before the end of the memory; the others are at its begin.
static int64_t in_first_part(const Ring *ring, int64_t at, int64_t n) { return n < ring->room - at ? n : ring->room - at; }

static int64_t end_of_ring(const Ring *ring) { return (ring->first + ring->len) % ring->room; }

// Takes as much as there is room for.
LOCAL V host_sys_rbuf_put(V id, V v) {
    Ring *ring = ring_of(id);
    V data = payload(v);
    int64_t n = 0;
    if (ring) {
        n = clamped(length(data), 0, ring->room - ring->len);
        int64_t at = end_of_ring(ring), part = in_first_part(ring, at, n);
        memcpy(ring->bytes + at, bytes_in(data), (size_t)part);
        memcpy(ring->bytes, bytes_in(data) + part, (size_t)(n - part));
        ring->len += n;
    }
    drop(data);
    return ring ? INT(n) : no_ring();
}

LOCAL V host_sys_rbuf_peek(V id, V count) {
    Ring *ring = ring_of(id);
    if (!ring) return no_ring();
    int64_t n = clamped(whole(count), 0, ring->len), part = in_first_part(ring, ring->first, n);
    V data = bytes_with_room(n, n);
    memcpy(AS(Bytes, data)->items, ring->bytes + ring->first, (size_t)part);
    memcpy(AS(Bytes, data)->items + part, ring->bytes, (size_t)(n - part));
    return data;
}

LOCAL V host_sys_rbuf_consume(V id, V count) {
    Ring *ring = ring_of(id);
    if (!ring) return no_ring();
    int64_t n = clamped(whole(count), 0, ring->len);
    ring->len -= n;
    ring->first = ring->len ? (ring->first + n) % ring->room : 0;
    return INT(n);
}

LOCAL V host_sys_rbuf_take(V id, V count) {
    V data = host_sys_rbuf_peek(id, count);
    if (data.tag == T_BYTES) host_sys_rbuf_consume(id, count);
    return data;
}

// Where the byte is, counted from the first one, or -1.
LOCAL V host_sys_rbuf_find(V id, V byte) {
    Ring *ring = ring_of(id);
    if (!ring) return no_ring();
    int64_t part = in_first_part(ring, ring->first, ring->len);
    int wanted = (unsigned char)whole(byte);
    const unsigned char *from = ring->bytes + ring->first, *at = memchr(from, wanted, (size_t)part);
    if (at) return INT(at - from);
    at = memchr(ring->bytes, wanted, (size_t)(ring->len - part));
    return INT(at ? at - ring->bytes + part : -1);
}

LOCAL V host_sys_rbuf_len(V id) { return ring_of(id) ? INT(ring_of(id)->len) : no_ring(); }
LOCAL V host_sys_rbuf_cap(V id) { return ring_of(id) ? INT(ring_of(id)->room) : no_ring(); }
LOCAL V host_sys_rbuf_free(V id) { return ring_of(id) ? INT(ring_of(id)->room - ring_of(id)->len) : no_ring(); }

LOCAL V host_sys_rbuf_clear(V id) {
    Ring *ring = ring_of(id);
    if (!ring) return no_ring();
    ring->first = ring->len = 0;
    return BOOL(true);
}

// What is in the ring, as one or two pieces.
LOCAL V host_sys_rbuf_segments(V id) {
    Ring *ring = ring_of(id);
    if (!ring) return no_ring();
    int64_t part = in_first_part(ring, ring->first, ring->len);
    V parts = array(1, (V[]){bytes_of(ring->bytes + ring->first, part)});
    if (part < ring->len) push(&parts, bytes_of(ring->bytes, ring->len - part));
    return parts;
}

// The lengths of the pieces that are free.
LOCAL V host_sys_rbuf_free_segments(V id) {
    Ring *ring = ring_of(id);
    if (!ring) return no_ring();
    int64_t free = ring->room - ring->len, part = in_first_part(ring, end_of_ring(ring), free);
    V parts = array(0, nullptr);
    if (part) push(&parts, INT(part));
    if (part < free) push(&parts, INT(free - part));
    return parts;
}

// --- shelves ---
//
// Tasks take values from a shelf and put them back.

typedef struct Shelf {
    struct Shelf *next;
    int64_t id;
    // `label` is what the host knows about it.
    V values, label;
    bool is_open;
    int users;
    Wait takers;
} Shelf;

static Shelf *shelves[256];
static int64_t last_shelf;

static Shelf **place_of_shelf(int64_t id) {
    Shelf **at = &shelves[(uint64_t)id % 256];
    while (*at && (*at)->id != id) at = &(*at)->next;
    return at;
}

static Shelf *shelf_of(V id) { return *place_of_shelf(whole(id)); }

LOCAL V host_sys_shelf_new(void) {
    Shelf *shelf = room_for(nullptr, sizeof(Shelf));
    *shelf = (Shelf){.id = ++last_shelf, .values = array(0, nullptr), .label = NONE, .is_open = true};
    begin_ring(&shelf->takers);
    *place_of_shelf(shelf->id) = shelf;
    return INT(shelf->id);
}

static void end_shelf(Shelf *shelf) {
    if (shelf->is_open || shelf->users) return;
    drop(shelf->label);
    free(shelf);
}

LOCAL V host___label(V id, V label) {
    Shelf *shelf = shelf_of(id);
    if (shelf) assign(&shelf->label, label);
    else drop(label);
    return NONE;
}

LOCAL V host___label_of(V id) {
    Shelf *shelf = shelf_of(id);
    return shelf ? hold(shelf->label) : NONE;
}

LOCAL V host_sys_shelf_put(V id, V v) {
    Shelf *shelf = shelf_of(id);
    if (!shelf) return drop(v), BOOL(false);
    push(&shelf->values, v);
    wake_first(&shelf->takers);
    return BOOL(true);
}

// The value that was put there last. Waits for one for that many milliseconds, or without an end if it is negative.
LOCAL V host_sys_shelf_take(V id, V limit) {
    Shelf *shelf = shelf_of(id);
    int64_t end = whole(limit) < 0 ? INT64_MAX : time_after(limit_of(limit));
    if (!shelf) return problem("", "closed");
    shelf->users++;
    while (shelf->is_open && !AS(Array, shelf->values)->len && clock_now() < end) {
        if (end < INT64_MAX) sleep_until(end);
        wait_in(&shelf->takers);
        if (end < INT64_MAX) wake_up();
    }
    V found;
    if (!shelf->is_open) found = problem("", "closed");
    else if (!AS(Array, shelf->values)->len) found = problem("", "busy");
    else {
        found = popped(&shelf->values);
        // Another taker may have been woken for the same value, or for one that is still there.
        if (AS(Array, shelf->values)->len) wake_first(&shelf->takers);
    }
    shelf->users--;
    end_shelf(shelf);
    return found;
}

// The values that were still there. Whoever waits for one gets an error.
LOCAL V host_sys_shelf_close(V id) {
    Shelf **at = place_of_shelf(whole(id)), *shelf = *at;
    if (!shelf) return array(0, nullptr);
    *at = shelf->next;
    shelf->is_open = false;
    wake_all(&shelf->takers);
    V values = taken(&shelf->values);
    end_shelf(shelf);
    return values;
}

// What the host has to remember for the task that runs, such as why its last statement failed.
LOCAL V host___note(V note) {
    assign(&now->note, note);
    return NONE;
}

LOCAL V host___noted(void) { return hold(now->note); }

// Values by their names, for all tasks until the program ends.
static V kept;

LOCAL V host___keep(V name, V value) {
    if (kept.tag != T_MAP) kept = map(0, nullptr);
    put_entry(&kept, name, value);
    return NONE;
}

LOCAL V host___kept(V name) {
    HELD V key = name;
    return kept.tag == T_MAP ? item(kept, key) : NONE;
}

// --- scopes of requests and connections ---
//
// Values own their memory here, so a scope only knows whether it is open.

typedef struct { bool is_open; int64_t entered, left; } Extent;
static Extent request, connection;

static V enter_extent(Extent *extent) {
    extent->entered++;
    if (extent->is_open) return INT(-1);
    extent->is_open = true;
    return INT(0);
}

static void leave_extent(Extent *extent, V mark) {
    if (whole(mark) == -1 || !extent->is_open) return;
    extent->is_open = false;
    extent->left++;
}

LOCAL V host_sys_req_enter(void) { return enter_extent(&request); }
LOCAL V host_sys_req_leave(V mark) { return leave_extent(&request, mark), BOOL(true); }
LOCAL V host_sys_req_keep_str(V v) { return v; }
LOCAL V host_sys_req_promote(V v) { return v; }
LOCAL V host_sys_conn_enter(void) { return enter_extent(&connection); }
LOCAL V host_sys_conn_leave(V mark) { return leave_extent(&connection, mark), INT(0); }

LOCAL V host_sys_req_stats(void) {
    return map(3, (V[]){text_from("arena_bytes"), INT(0), text_from("promoted_objs"), INT(0), text_from("stay_objs"), INT(0)});
}

LOCAL V host_sys_conn_stats(void) {
    return map(4, (V[]){text_from("arena_bytes"), INT(0), text_from("reclaimed_bytes"), INT(0), text_from("enter_count"), INT(connection.entered), text_from("leave_count"), INT(connection.left)});
}

// --- the terminal ---

// What a test has typed, and what was written since; both are texts, or nothing.
static V typed = NONE, screen = NONE;
static bool is_raw;

#ifdef _WIN32

struct winsize { int ws_col, ws_row; };
static DWORD usual_terminal;

static struct winsize terminal_size(void) {
    CONSOLE_SCREEN_BUFFER_INFO about;
    if (!GetConsoleScreenBufferInfo(handle_in(1), &about)) return (struct winsize){.ws_col = 80, .ws_row = 24};
    return (struct winsize){.ws_col = about.srWindow.Right - about.srWindow.Left + 1, .ws_row = about.srWindow.Bottom - about.srWindow.Top + 1};
}

static bool set_terminal(const DWORD *mode) { return SetConsoleMode(handle_in(0), *mode); }

static bool make_raw(void) {
    if (!GetConsoleMode(handle_in(0), &usual_terminal)) return false;
    DWORD raw = usual_terminal & ~(DWORD)(ENABLE_ECHO_INPUT | ENABLE_LINE_INPUT | ENABLE_PROCESSED_INPUT);
    return set_terminal(&(DWORD){raw | ENABLE_VIRTUAL_TERMINAL_INPUT});
}

#else

static struct termios usual_terminal;

static struct winsize terminal_size(void) {
    struct winsize size = {};
    if (ioctl(0, TIOCGWINSZ, &size) != 0 || !size.ws_col || !size.ws_row) size = (struct winsize){.ws_col = 80, .ws_row = 24};
    return size;
}

static bool set_terminal(const struct termios *mode) { return tcsetattr(0, TCSANOW, mode) == 0; }

static bool make_raw(void) {
    if (tcgetattr(0, &usual_terminal) != 0) return false;
    struct termios raw = usual_terminal;
    raw.c_iflag &= ~(tcflag_t)(IGNBRK | BRKINT | PARMRK | ISTRIP | INLCR | IGNCR | ICRNL | IXON);
    raw.c_oflag &= ~(tcflag_t)OPOST;
    raw.c_lflag &= ~(tcflag_t)(ECHO | ECHONL | ICANON | ISIG | IEXTEN);
    raw.c_cflag = raw.c_cflag & ~(tcflag_t)(CSIZE | PARENB) | CS8;
    raw.c_cc[VMIN] = raw.c_cc[VTIME] = 0;
    return set_terminal(&raw);
}

#endif

LOCAL V host_sys_term_cols(void) { return INT(terminal_size().ws_col); }
LOCAL V host_sys_term_rows(void) { return INT(terminal_size().ws_row); }
LOCAL V host_sys_term_isatty(void) { return BOOL(isatty(0) == 1); }

static void usual_again(void) {
    if (is_raw) set_terminal(&usual_terminal);
    is_raw = false;
}

LOCAL V host_sys_term_raw(V on) {
    if (isatty(0) != 1) return BOOL(false);
    if (whole(on) == 0) return usual_again(), BOOL(true);
    if (is_raw) return BOOL(true);
    return BOOL(is_raw = make_raw());
}

// What there is to read now.
LOCAL V host_sys_term_read(V most) {
    int64_t max = clamped(whole(most), 1, 4096);
    unsigned char bytes[4096];
    if (typed.tag == T_TEXT && AS(Text, typed)->len) {
        Text *t = AS(Text, typed);
        int64_t n = max < t->len ? max : t->len;
        V part = text_of_bytes((unsigned char *)t->bytes, n);
        assign(&typed, text_of(t->bytes + n, t->len - n));
        return part;
    }
    struct pollfd file = {0, POLLIN, 0};
    ssize_t got = poll(&file, 1, 0) > 0 ? read(0, bytes, (size_t)max) : 0;
    return text_of_bytes(bytes, got > 0 ? got : 0);
}

LOCAL V host_sys_term_write(V v) {
    V text = common_display(v);
    int64_t len = AS(Text, text)->len;
    bool done = true;
    if (screen.tag == T_TEXT) add_bytes(&screen, AS(Text, text)->bytes, len);
    else print_bytes(AS(Text, text)->bytes, len), done = send_printed();
    drop(text);
    return done ? INT(len) : fault("", errno);
}

// For tests: the text is read as if it was typed, and what is written from now on is kept.
LOCAL V host_sys_term_feed(V v) {
    V text = common_display(v);
    if (typed.tag == T_NONE) typed = text_from("");
    if (screen.tag == T_NONE) screen = text_from("");
    add_bytes(&typed, AS(Text, text)->bytes, AS(Text, text)->len);
    drop(text);
    return BOOL(true);
}

LOCAL V host_sys_term_written(void) {
    if (screen.tag == T_NONE) return text_from("");
    V text = taken(&screen);
    screen = text_from("");
    return text;
}

LOCAL V host_sys_term_reset(void) {
    usual_again();
    clear(&typed), clear(&screen);
    return BOOL(true);
}

// --- signals ---
//
// A signal writes its number into a pipe, from which the program reads it.

static int signal_pipe[2] = {-1, -1};
static volatile sig_atomic_t signal_end = -1, last_signal;

static void on_signal(int number) {
    int why = errno, end = signal_end;
    if (end < 0) {
        // Nobody listens any more, so it means what it usually does.
        signal(number, SIG_DFL);
        raise(number);
        return;
    }
    last_signal = number;
    write(end, &(unsigned char){(unsigned char)number}, 1);
    errno = why;
}

LOCAL V host_sys_signal_close(void) {
    if (signal_pipe[0] < 0) return BOOL(false);
    signal_end = -1;
    close(signal_pipe[0]), close(signal_pipe[1]);
    signal_pipe[0] = signal_pipe[1] = -1;
    return BOOL(true);
}

LOCAL V host_sys_signal_arm(V numbers) {
    if (!is_list(numbers)) numbers = array(1, &numbers);
    int ends[2];
    if (pipe2(ends, O_CLOEXEC | O_NONBLOCK) != 0) return drop(numbers), fault("", errno);
    host_sys_signal_close();
    signal_pipe[0] = ends[0], signal_pipe[1] = ends[1];
    last_signal = 0;
    signal_end = ends[1];
    V done = INT(ends[0]);
    for (int64_t i = 0; i < list_length(numbers) && done.tag == T_INT; i++) {
        int64_t number = whole(element(numbers, i));
        if (number > 0 && sigaction((int)number, &(struct sigaction){.sa_handler = on_signal}, nullptr) != 0) done = fault("", errno);
    }
    drop(numbers);
    return done;
}

LOCAL V host_sys_signal_fd(void) { return INT(signal_pipe[0]); }

LOCAL V host_sys_signal_recv(void) {
    if (signal_pipe[0] < 0) return problem("", "signal not armed");
    struct pollfd file = {signal_pipe[0], POLLIN, 0};
    unsigned char number = 0;
    ssize_t got;
    while ((got = read(file.fd, &number, 1)) < 0 && (errno == EAGAIN || errno == EINTR)) await_files(&file, 1, INT64_MAX);
    return got < 0 ? fault("", errno) : got == 0 ? problem("", "signal pipe closed") : INT(number ? number : last_signal);
}

LOCAL V host_sys_signal_signaled(void) { return BOOL(last_signal != 0); }
LOCAL V host_sys_signal_last(void) { return INT(last_signal); }

// For tests: as if the signal had come.
LOCAL V host_sys_signal_inject(V v) {
    if (signal_pipe[0] < 0) return problem("", "signal not armed");
    unsigned char number = (unsigned char)(v.tag == T_NONE ? SIGTERM : whole(v));
    last_signal = v.tag == T_NONE ? SIGTERM : (int)whole(v);
    return write(signal_pipe[1], &number, 1) < 0 ? fault("", errno) : BOOL(true);
}

LOCAL V host_sys_isatty_fd(V file) { return BOOL(isatty(file.tag == T_NONE ? 2 : (int)whole(file)) == 1); }
