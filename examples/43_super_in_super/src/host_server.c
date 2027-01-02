// The host: servers for HTTP. A server takes connections, reads until a whole request is there, sends answers and
// watches the time; the program asks for one request after another. So a connection that is idle, slow or does not read
// holds up no other one. All of this happens when no task can go on.
//
// A connection holds one request with what one read delivers behind it, and one answer. It is offered again only once
// that answer has left, so that a client that never reads cannot make memory grow.

#include <ctype.h>
#ifndef _WIN32
#include <netinet/tcp.h>
#endif

// --- where a request ends ---

// The library reads and checks a request itself. Here only its end matters, so all that could be read in two ways is
// handed over at once, for the library to refuse.

typedef enum { HAS_LENGTH, IS_CHUNKED, IS_UNCLEAR } Framing;
typedef struct { Framing framing; int64_t length; bool wants_go_ahead; } HeadOfRequest;

typedef struct { const char *at; int64_t len; } Part;

static Part trimmed(Part p) {
    while (p.len && (*p.at == ' ' || *p.at == '\t')) p.at++, p.len--;
    while (p.len && (p.at[p.len - 1] == ' ' || p.at[p.len - 1] == '\t')) p.len--;
    return p;
}

static bool is_word(Part p, const char *word) { return p.len == (int64_t)strlen(word) && strncasecmp(p.at, word, (size_t)p.len) == 0; }

static bool ends_with(Part p, const char *end) {
    int64_t len = (int64_t)strlen(end);
    return p.len >= len && memcmp(p.at + p.len - len, end, (size_t)len) == 0;
}

// The digits as a number, or -1.
static int64_t number_in(Part p) {
    int64_t n = 0;
    if (!p.len) return -1;
    for (int64_t i = 0; i < p.len; i++) if (p.at[i] < '0' || p.at[i] > '9' || ckd_mul(&n, n, 10) || ckd_add(&n, n, p.at[i] - '0')) return -1;
    return n;
}

// `text` is the first line and the headers, without the empty line.
static HeadOfRequest head_in(Part text) {
    int64_t length = -1;
    bool is_first = true, is_chunked = false, is_unclear = false, wants_go_ahead = false, is_new = false;
    for (const char *end = text.at + text.len, *from = text.at; from <= end; is_first = false) {
        const char *stop_at = memchr(from, '\n', (size_t)(end - from));
        if (!stop_at) stop_at = end;
        Part line = {from, stop_at - from};
        from = stop_at + 1;
        if (ends_with(line, "\r")) line.len--;
        if (is_first) {
            is_new = ends_with(line, "HTTP/1.1");
            continue;
        }
        const char *colon = memchr(line.at, ':', (size_t)line.len);
        if (!colon) {
            is_unclear = true;
            continue;
        }
        Part name = {line.at, colon - line.at}, value = trimmed((Part){colon + 1, line.len - (colon + 1 - line.at)});
        if (is_word(trimmed(name), "content-length")) {
            is_unclear |= length >= 0;
            length = number_in(value);
            is_unclear |= length < 0;
        } else if (is_word(trimmed(name), "transfer-encoding")) {
            is_unclear |= is_chunked || !is_word(value, "chunked");
            is_chunked = true;
        } else if (is_word(name, "expect")) {
            wants_go_ahead = is_new && is_word(value, "100-continue");
        }
    }
    is_unclear |= is_chunked && length >= 0;
    return (HeadOfRequest){is_unclear ? IS_UNCLEAR : is_chunked ? IS_CHUNKED : HAS_LENGTH, length < 0 ? 0 : length, wants_go_ahead};
}

enum { SIZE_LINE = 1024, TRAILERS = 8192 };

// How far a chunked body has been read, so that every byte is looked at once.
typedef struct { enum { AT_SIZE, AT_DATA, AT_TRAILERS } part; int64_t at, size, body; } Chunks;

// `1a` or `1a;name=value`. A proxy may read anything else differently.
static int64_t chunk_size(Part line) {
    int64_t digits = 0, size = 0;
    for (; digits < line.len; digits++) {
        char c = line.at[digits], low = (char)(c | 32);
        if (c >= '0' && c <= '9') size = size << 4 | (c - '0');
        else if (low >= 'a' && low <= 'f') size = size << 4 | (low - 'a' + 10);
        else break;
        if (digits == 15) return -1;
    }
    Part more = trimmed((Part){line.at + digits, line.len - digits});
    if (!digits || more.len && *more.at != ';') return -1;
    for (int64_t i = 0; i < more.len; i++) if ((unsigned char)more.at[i] < 32 && more.at[i] != '\t') return -1;
    return size;
}

// Goes on in `text`, which begins where it did before. The result is where the body ends, 0 if more has to come, or -1
// if it is broken or larger than `most`.
static int64_t end_of_chunks(Chunks *c, Part text, int64_t most) {
    for (;;) {
        const char *from = text.at + c->at;
        int64_t left = text.len - c->at;
        if (c->part == AT_SIZE) {
            const char *line_end = memchr(from, '\n', (size_t)(left < SIZE_LINE ? left : SIZE_LINE));
            if (!line_end) return left >= SIZE_LINE ? -1 : 0;
            Part line = {from, line_end - from};
            if (!ends_with(line, "\r")) return -1;
            line.len--;
            c->size = chunk_size(line);
            if (c->size < 0 || ckd_add(&c->body, c->body, c->size) || c->body > most) return -1;
            c->at += line.len + 2;
            c->part = c->size ? AT_DATA : AT_TRAILERS;
        } else if (c->part == AT_DATA) {
            if (left < c->size + 2) return 0;
            if (memcmp(from + c->size, "\r\n", 2) != 0) return -1;
            c->at += c->size + 2;
            c->part = AT_SIZE;
        } else {
            if (left >= 2 && memcmp(from, "\r\n", 2) == 0) return c->at + 2;
            int64_t len = left < TRAILERS ? left : TRAILERS;
            const char *end = memmem(from, (size_t)len, "\r\n\r\n", 4);
            return end ? end + 4 - text.at : len == TRAILERS ? -1 : 0;
        }
    }
}

// Is this a request after which the connection surely stays open? It says nothing about the connection, and no line of
// it can be read in two ways.
static bool surely_stays(Part request) {
    const char *end = memmem(request.at, (size_t)request.len, "\r\n\r\n", 4);
    if (!end) return false;
    bool is_first = true;
    for (const char *from = request.at; from < end + 2; is_first = false) {
        const char *line_end = memmem(from, (size_t)(end + 2 - from), "\r\n", 2);
        Part line = {from, line_end - from};
        from = line_end + 2;
        for (int64_t i = 0; i < line.len; i++) if (line.at[i] == '\r' || line.at[i] == '\n' || !line.at[i]) return false;
        if (is_first) {
            if (!ends_with(line, " HTTP/1.1")) return false;
            continue;
        }
        const char *colon = memchr(line.at, ':', (size_t)line.len);
        if (!colon || colon == line.at) return false;
        Part name = {line.at, colon - line.at};
        for (int64_t i = 0; i < name.len; i++) if (!isalnum((unsigned char)name.at[i]) && name.at[i] != '-' && name.at[i] != '_') return false;
        if (is_word(name, "connection") || is_word(name, "upgrade")) return false;
    }
    return true;
}

// --- connections ---

enum {
    READ_AT_ONCE = 1 << 16,
    // So much is read from one connection before the others get their turn, and so many clients are taken.
    READ_TURN = 1 << 18, CLIENT_TURN = 64,
    WAITING_CLIENTS = 4096,
    // A client has to move so much, or finish, before its time is over.
    LEAST_PROGRESS = 1 << 16,
    // Larger buffers are given back when a connection becomes idle.
    KEPT_BUFFER = 1 << 16,
    LINGER_BYTES = 1 << 25,
    // So many clients above the limit are told so at a time; others are only closed.
    REFUSED_AT_ONCE = 128,
    // The status of a worker whose program failed after its server was open.
    FAILED_WHILE_SERVING = 75,
};
#define MILLISECOND ((int64_t)1000000)
#define SECOND ((int64_t)1000000000)
// How long a busy process leaves a new client to others at the same port.
#define LEFT_TO_OTHERS (100 * MILLISECOND)

typedef struct { unsigned char *bytes; int64_t len, room; } Buffer;

typedef enum {
    // It waits for the first byte of a request, or for more of one.
    CLIENT_IDLE, IN_HEAD, IN_BODY,
    // The request waits for the program, or the program works on it.
    IS_OFFERED, IS_WORKED_ON,
    IS_ANSWERED,
    // After a refusal: what still comes is thrown away, because closing now could destroy the answer on its way.
    IS_LINGERING,
    IS_GONE,
} Phase;

typedef struct Connection {
    // In the queue of those that have the same time to do something, or of those that wait for the program.
    struct Connection *before, *after;
    struct Queue *queue;
    // The end of its time, or since when it waits for the program.
    int64_t time;
    // The place in the list of connections, and how often that place was used before.
    int64_t place, uses;
    int file, tag;
    struct sockaddr_storage peer;
    Phase phase;
    Buffer input, output;
    // `end` is that of the request, or -1 when it is not there or has to be refused. `scanned` is where to look next.
    int64_t end, scanned, sent;
    bool is_chunked;
    Chunks chunks;
    // There may be input that was announced; the client will send no more; its end was read.
    bool is_readable, is_closing, is_at_end;
    bool closes, is_counted;
    // `moved` are the bytes since its time began, `held` its part of what the server holds.
    int64_t served, moved, discarded, held;
    Shield *shield;
} Connection;

// All of them have the same `limit`, so the first one is the first whose time is over.
typedef struct Queue { Connection *first, *last; int64_t limit, len; } Queue;

// What a client has time for: to send a request, to take an answer, to begin another request, to stop sending, and to
// begin one while the server stops.
enum { TO_SEND, TO_RECEIVE, TO_REST, TO_LINGER, TO_HURRY, LIMITS };

typedef struct { int file, tag; bool has_clients; } Port;

typedef struct Server {
    // The first member, so that a helper is its server.
    Helper helper;
    struct Server *next;
    int64_t id;
    int64_t max_connections, max_header, max_body, max_buffered, max_requests, queue_limit;
    // Other processes take clients from the same port.
    bool shares_port, leaves_clients;
    Port ports[2];
    int port_count;
    Connection **all;
    int64_t count, room;
    // Places in `all` that are free, and connections that have to be read again.
    int64_t *free, free_count, free_room, *again, again_count, again_room;
    Queue offered, limited[LIMITS];
    Wait askers;
    int asker_count;
    int64_t looked_at, retry_at, given_up_at, held_since;
    bool is_stop_asked, is_stopping, is_draining, is_failing, is_finished, is_closed;
    int64_t open, refusing, buffered;
    int64_t accepted, refused, requests, shed, timeouts, wakeups;
    // What protects its first port, or none, and the functions for that (`host/tls.sr`). `checked_at` is when the files of
    // the certificate were looked at.
    V guard, guard_step, shield_step, guard_error;
    int64_t checked_at, failed_shields, reloads;
} Server;

static Server *servers;

static void add_to(Queue *queue, Connection *c, int64_t time) {
    c->time = time;
    c->queue = queue;
    c->before = queue->last;
    c->after = nullptr;
    *(queue->last ? &queue->last->after : &queue->first) = c;
    queue->last = c;
    queue->len++;
}

static void take_out(Connection *c) {
    Queue *queue = c->queue;
    if (!queue) return;
    *(c->before ? &c->before->after : &queue->first) = c->after;
    *(c->after ? &c->after->before : &queue->last) = c->before;
    queue->len--;
    c->queue = nullptr;
}

// From now on `c` has the time for that.
static void give_time(Server *s, Connection *c, int what) {
    Queue *queue = &s->limited[what];
    take_out(c);
    c->moved = 0;
    add_to(queue, c, time_after(queue->limit));
}

static void put_in(Buffer *b, const void *bytes, int64_t len) {
    if (b->len + len > b->room) {
        b->room = b->len + len > b->room * 2 ? b->len + len : b->room * 2;
        b->bytes = room_for(b->bytes, (size_t)b->room);
    }
    if (len) memcpy(b->bytes + b->len, bytes, (size_t)len);
    b->len += len;
}

static void remove_front(Buffer *b, int64_t len) {
    b->len -= len;
    if (b->len) memmove(b->bytes, b->bytes + len, (size_t)b->len);
}

static void free_buffer(Buffer *b) {
    free(b->bytes);
    *b = (Buffer){};
}

static Part bytes_from(const Connection *c, int64_t len) { return (Part){(const char *)c->input.bytes, len}; }

static void add_place(int64_t **places, int64_t *count, int64_t *room, int64_t place) {
    if (*count == *room) *places = room_for(*places, (size_t)(*room = *room * 2 + 16) * sizeof(int64_t));
    (*places)[(*count)++] = place;
}

// What `c` holds has changed.
static void count_held(Server *s, Connection *c) {
    int64_t held = c->input.len + c->output.len - c->sent;
    s->buffered += held - c->held;
    c->held = held;
}

// Forgets the connection and gives its socket.
static int let_out(Server *s, Connection *c) {
    int file = c->file;
    take_out(c);
    c->phase = IS_GONE;
    c->file = -1;
    free_buffer(&c->input), free_buffer(&c->output);
    free_shield(c->shield);
    c->shield = nullptr;
    c->sent = 0;
    count_held(s, c);
    c->uses = (c->uses + 1) & INT32_MAX;
    add_place(&s->free, &s->free_count, &s->free_room, c->place);
    (c->is_counted ? &s->open : &s->refusing)[0]--;
    return file;
}


static void read_again(Server *s, Connection *c) { if (c->is_readable) add_place(&s->again, &s->again_count, &s->again_room, c->place); }

// How many of the bytes the socket takes now, or -1 when the connection is lost.
static int64_t sent_now(Connection *c, const unsigned char *bytes, int64_t len) {
    int64_t done = 0;
    while (done < len) {
        ssize_t n = send(c->file, bytes + done, (size_t)(len - done), MSG_NOSIGNAL);
        if (n > 0) done += n, c->moved += n;
        else if (n < 0 && errno == EAGAIN) break;
        else if (n == 0 || errno != EINTR) return -1;
    }
    return done;
}

// Sends what is left. The result is 1 if that was all, and -1 when the connection is lost.
static int send_rest(Connection *c) {
    int64_t n = sent_now(c, c->output.bytes + c->sent, c->output.len - c->sent);
    if (n < 0) return -1;
    c->sent += n;
    if (c->sent < c->output.len) return 0;
    c->output.len = c->sent = 0;
    return 1;
}

// Takes what the shield wants to send.
static void add_shielded(Connection *c) {
    Shield *s = c->shield;
    if (s->out.tag == T_NONE) return;
    put_in(&c->output, bytes_in(s->out), length(s->out));
    assign(&s->out, NONE);
}

static void end_connection(Server *s, Connection *c) {
    if (c->phase == IS_GONE) return;
    if (c->shield && c->shield->is_open && c->phase != IS_LINGERING) {
        drop(move_shield(c->shield, SHIELD_ENDS, NONE));
        add_shielded(c);
        send_rest(c);
    }
    close(let_out(s, c));
}

static bool add_output(Connection *c, const void *bytes, int64_t len) {
    if (c->shield) {
        drop(move_shield(c->shield, SHIELD_WRITES, bytes_of(bytes, len)));
        add_shielded(c);
        return send_rest(c) >= 0;
    }
    int64_t done = c->output.len ? 0 : sent_now(c, bytes, len);
    if (done < 0) return false;
    put_in(&c->output, (const unsigned char *)bytes + done, len - done);
    return true;
}

static void linger(Server *s, Connection *c) {
    if (c->shield) {
        drop(move_shield(c->shield, SHIELD_ENDS, NONE));
        add_shielded(c);
        send_rest(c);
    }
    shutdown(c->file, SHUT_WR);
    c->phase = IS_LINGERING;
    free_buffer(&c->input);
    c->discarded = 0;
    give_time(s, c, TO_LINGER);
    read_again(s, c);
}

static void next_request(Server *s, Connection *c);

// Goes on once the answer has left.
static void after_answer(Server *s, Connection *c) {
    int done = send_rest(c);
    if (done < 0) {
        end_connection(s, c);
        return;
    }
    if (!done) {
        count_held(s, c);
        if (c->queue != &s->limited[TO_RECEIVE] || c->moved >= LEAST_PROGRESS) give_time(s, c, TO_RECEIVE);
        return;
    }
    bool was_refused = c->end < 0;
    if (!was_refused) remove_front(&c->input, c->end);
    c->end = -1;
    if (c->closes) {
        if (!c->is_at_end && (was_refused || c->input.len || c->is_readable)) linger(s, c);
        else end_connection(s, c);
        return;
    }
    if (c->output.room > KEPT_BUFFER) free_buffer(&c->output);
    if (c->input.room > KEPT_BUFFER && c->input.len < KEPT_BUFFER / 2) c->input.bytes = room_for(c->input.bytes, (size_t)(c->input.room = KEPT_BUFFER));
    next_request(s, c);
    if (c->phase != IS_GONE && c->phase != IS_OFFERED) read_again(s, c);
}

static void answer(Server *s, Connection *c, const void *bytes, int64_t len) {
    take_out(c);
    c->phase = IS_ANSWERED;
    c->moved = 0;
    if (add_output(c, bytes, len)) after_answer(s, c);
    else end_connection(s, c);
    count_held(s, c);
}

static const char *date_now(void) {
    static char text[40];
    static time_t of;
    time_t seconds = time(nullptr);
    struct tm parts;
    if (seconds != of) strftime(text, sizeof text, "%a, %d %b %Y %H:%M:%S GMT", gmtime_r(&seconds, &parts));
    of = seconds;
    return text;
}

// Answers without the program, and closes the connection afterwards.
static void refuse(Server *s, Connection *c, const char *status, const char *header, const char *why) {
    char text[512];
    int len = snprintf(text, sizeof text, "HTTP/1.1 %s\r\nContent-Type: text/plain\r\nContent-Length: %zu\r\nDate: %s\r\n%sConnection: close\r\n\r\n%s", status, strlen(why), date_now(), header, why);
    c->end = -1;
    c->closes = true;
    answer(s, c, text, len);
}

static void refuse_for_now(Server *s, Connection *c, const char *why) { refuse(s, c, "503 Service Unavailable", "Retry-After: 1\r\n", why); }

// The request has waited too long. The connection stays open if the client surely understands that, because connecting
// again costs more than this answer.
static void turn_away(Server *s, Connection *c) {
    s->shed++;
    if (c->end < 0 || c->served + 1 >= s->max_requests || c->is_at_end || s->is_stopping || !surely_stays(bytes_from(c, c->input.len))) {
        refuse_for_now(s, c, "server is overloaded");
        return;
    }
    char text[160];
    int len = snprintf(text, sizeof text, "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nDate: %s\r\nRetry-After: 1\r\n\r\n", date_now());
    c->served++;
    c->closes = false;
    answer(s, c, text, len);
}

// Hands the request over, whose end is -1 if it has to be refused.
static void offer(Server *s, Connection *c, int64_t end) {
    c->end = end;
    c->phase = IS_OFFERED;
    take_out(c);
    int done = send_rest(c);
    if (done < 0) {
        end_connection(s, c);
    } else if (!done) {
        // An earlier answer is still on its way.
        give_time(s, c, TO_RECEIVE);
    } else {
        add_to(&s->offered, c, clock_now());
        wake_first(&s->askers);
    }
}

// The head of the request ends at `at`.
static void begin_body(Server *s, Connection *c, int64_t at) {
    static const char go_ahead[] = "HTTP/1.1 100 Continue\r\n\r\n";
    HeadOfRequest head = head_in(bytes_from(c, at));
    int64_t start = at + 4;
    if (at > s->max_header || head.framing == IS_UNCLEAR || head.length > s->max_body) {
        offer(s, c, -1);
        return;
    }
    c->is_chunked = head.framing == IS_CHUNKED;
    c->chunks = (Chunks){.at = start};
    c->scanned = start + head.length;
    c->phase = IN_BODY;
    if (!c->is_chunked && c->input.len >= c->scanned) return;
    if (head.wants_go_ahead && c->input.len == start && !add_output(c, go_ahead, sizeof go_ahead - 1)) end_connection(s, c);
    else give_time(s, c, TO_SEND);
}

// Goes on with the request as far as the bytes that are there allow.
static void go_on_reading(Server *s, Connection *c) {
    if (c->phase == CLIENT_IDLE) {
        // Empty lines before a request do not count.
        int64_t skipped = 0;
        while (c->input.len - skipped >= 2 && memcmp(c->input.bytes + skipped, "\r\n", 2) == 0) skipped += 2;
        if (skipped) remove_front(&c->input, skipped);
        if (!c->input.len || c->input.len == 1 && *c->input.bytes == '\r') return;
        c->phase = IN_HEAD;
        c->scanned = 0;
        give_time(s, c, TO_SEND);
    }
    if (c->phase == IN_HEAD) {
        const unsigned char *end = memmem(c->input.bytes + c->scanned, (size_t)(c->input.len - c->scanned), "\r\n\r\n", 4);
        if (!end) {
            c->scanned = c->input.len > 3 ? c->input.len - 3 : 0;
            if (c->input.len > s->max_header) offer(s, c, -1);
            return;
        }
        begin_body(s, c, end - c->input.bytes);
    }
    if (c->phase != IN_BODY) return;
    int64_t end = c->input.len >= c->scanned ? c->scanned : 0, most;
    if (c->is_chunked) end = end_of_chunks(&c->chunks, bytes_from(c, c->input.len), s->max_body);
    // What frames the chunks counts too, or chunks of one byte would need room without a limit.
    if (ckd_mul(&most, s->max_body, 2) || ckd_add(&most, most, s->max_header + READ_AT_ONCE)) most = INT64_MAX;
    if (end || c->is_chunked && c->input.len > most) offer(s, c, end ? end : -1);
    else if (c->moved >= LEAST_PROGRESS) give_time(s, c, TO_SEND);
}

// Looks at what is there as the beginning of a new request.
static void next_request(Server *s, Connection *c) {
    c->phase = CLIENT_IDLE;
    take_out(c);
    go_on_reading(s, c);
    if (c->phase > IN_BODY) return;
    if (c->is_at_end || c->phase == CLIENT_IDLE && c->served && s->is_draining) end_connection(s, c);
    else if (c->phase == CLIENT_IDLE) give_time(s, c, s->is_draining ? TO_HURRY : c->served ? TO_REST : TO_SEND);
}

static void after_input(Server *s, Connection *c) {
    if (c->phase == IS_LINGERING) {
        if (c->is_at_end || c->discarded > LINGER_BYTES) end_connection(s, c);
        return;
    }
    go_on_reading(s, c);
    if (c->phase > IN_BODY) return;
    if (c->is_at_end) {
        // Half a request is none.
        end_connection(s, c);
    } else if (c->phase == IN_BODY && c->input.len > READ_AT_ONCE) {
        count_held(s, c);
        if (s->buffered <= s->max_buffered) return;
        s->refused++;
        refuse_for_now(s, c, "server is out of request buffer space");
    }
}

// What came through the shield. False if the connection is gone or was refused.
static bool take_shielded(Server *s, Connection *c, const unsigned char *bytes, int64_t len) {
    Shield *shield = c->shield;
    bool was_open = shield->is_open;
    // A record begins with a small number, so this is a request.
    if (!shield->has_begun && *bytes >= 'A' && *bytes <= 'Z') {
        s->failed_shields++;
        free_shield(shield);
        c->shield = nullptr;
        refuse(s, c, "400 Bad Request", "", "this port speaks HTTPS");
        return false;
    }
    shield->has_begun = true;
    V why = move_shield(shield, SHIELD_TAKES, bytes_of(bytes, len));
    bool is_good = !as_text(why)->len;
    drop(why);
    add_shielded(c);
    if (send_rest(c) < 0 || !is_good) {
        if (!was_open) s->failed_shields++;
        close(let_out(s, c));
        return false;
    }
    if (shield->plain.tag != T_NONE) put_in(&c->input, bytes_in(shield->plain), length(shield->plain));
    assign(&shield->plain, NONE);
    if (shield->is_ended) c->is_at_end = true;
    if (was_open || !shield->is_open) return true;
    if (!c->is_counted) refuse_for_now(s, c, "too many connections");
    return c->is_counted;
}

// Moves the connection as far as it goes without waiting.
static void move_on(Server *s, Connection *c) {
    static unsigned char room[READ_AT_ONCE];
    if (c->phase == IS_GONE || c->phase == IS_WORKED_ON) return;
    if (c->phase == IS_OFFERED) {
        if (c->queue == &s->limited[TO_RECEIVE]) offer(s, c, c->end);
        return;
    }
    if (c->phase == IS_ANSWERED) {
        after_answer(s, c);
    } else if (c->output.len && send_rest(c) < 0) {
        end_connection(s, c);
        return;
    }
    int64_t turn = 0;
    while (c->is_readable && (c->phase <= IN_BODY || c->phase == IS_LINGERING)) {
        if (turn >= READ_TURN) {
            read_again(s, c);
            break;
        }
        ssize_t got = recv(c->file, room, sizeof room, 0);
        if (got < 0 && errno == EINTR) continue;
        if (got < 0 && errno == EAGAIN) {
            c->is_readable = false;
            break;
        }
        if (got < 0) {
            end_connection(s, c);
            return;
        }
        // The system tells of every arrival, so a short read leaves nothing behind.
        if (got == 0) c->is_readable = false, c->is_at_end = true;
        else if (got < (ssize_t)sizeof room && !c->is_closing) c->is_readable = false;
        turn += got, c->moved += got;
        if (c->phase == IS_LINGERING) c->discarded += got;
        else if (c->shield && got) {
            if (!take_shielded(s, c, room, got)) break;
        }
        else put_in(&c->input, room, got);
        after_input(s, c);
    }
    count_held(s, c);
}

static void end_time(Server *s, Connection *c) {
    take_out(c);
    if (c->phase != CLIENT_IDLE && c->phase != IS_LINGERING) s->timeouts++;
    if (c->phase == IN_HEAD || c->phase == IN_BODY) refuse(s, c, "408 Request Timeout", "", "request timeout");
    else end_connection(s, c);
}

// --- the server ---

#if defined __linux__ || defined HAS_KQUEUE || defined _WIN32

// What the system gives back with an event: this, a port, or a connection.
enum { STOP_EVENT, PORT_EVENTS, CONNECTION_EVENTS = 4 };

// `has_come`: there is something to read, or a client. `has_ended`: the other side sends no more.
typedef struct { int64_t number; bool has_come, has_ended; } Arrival;
enum { EVENTS_AT_ONCE = 256 };

#ifndef HAS_KQUEUE

static int new_queue(void) { return epoll_create1(EPOLL_CLOEXEC); }

// From now on the queue tells of every arrival, and of room to `write` if that is wanted.
static bool watch(Server *s, int file, bool writes, int64_t number) {
    uint32_t events = EPOLLIN | EPOLLET | (writes ? EPOLLOUT | EPOLLRDHUP : 0);
    return epoll_ctl(s->helper.file, EPOLL_CTL_ADD, file, &(struct epoll_event){.events = events, .data.u64 = (uint64_t)number}) == 0;
}

static void unwatch(Server *s, int file) { epoll_ctl(s->helper.file, EPOLL_CTL_DEL, file, nullptr); }

static int take_events(int queue, Arrival *to) {
    struct epoll_event events[EVENTS_AT_ONCE];
    int count = epoll_wait(queue, events, EVENTS_AT_ONCE, 0);
    for (int i = 0; i < count; i++) {
        uint32_t what = events[i].events;
        to[i] = (Arrival){(int64_t)events[i].data.u64, what & (EPOLLIN | EPOLLERR), what & (EPOLLRDHUP | EPOLLHUP)};
    }
    return count;
}

#else

static int new_queue(void) {
    int file = kqueue();
    if (file >= 0) fcntl(file, F_SETFD, FD_CLOEXEC);
    return file;
}

static bool watch(Server *s, int file, bool writes, int64_t number) {
    return change_queue(s->helper.file, file, EVFILT_READ, EV_ADD | EV_CLEAR, number) && (!writes || change_queue(s->helper.file, file, EVFILT_WRITE, EV_ADD | EV_CLEAR, number));
}

static void unwatch(Server *s, int file) {
    change_queue(s->helper.file, file, EVFILT_READ, EV_DELETE, 0);
    change_queue(s->helper.file, file, EVFILT_WRITE, EV_DELETE, 0);
}

static int take_events(int queue, Arrival *to) {
    struct kevent events[EVENTS_AT_ONCE];
    int count = kevent(queue, nullptr, 0, events, EVENTS_AT_ONCE, &(struct timespec){});
    for (int i = 0; i < count; i++) {
        bool reads = events[i].filter == EVFILT_READ;
        to[i] = (Arrival){(int64_t)events[i].udata, reads, reads && events[i].flags & EV_EOF};
    }
    return count;
}

#endif

// A renewed certificate is for new connections. If its files are of no use, the old one stays.
static void look_at_guard(Server *s) {
    if (s->guard.tag == T_NONE || clock_now() < s->checked_at) return;
    s->checked_at = time_after(SECOND);
    V parts = called(s->guard_step, 2, (V[]){taken(&s->guard), BOOL(true)});
    V *items = AS(Array, parts)->items;
    s->guard = taken(&items[0]);
    s->reloads += items[1].i;
    assign(&s->guard_error, taken(&items[2]));
    drop(parts);
}

static V new_session(Server *s) {
    look_at_guard(s);
    return called(s->guard_step, 2, (V[]){hold(s->guard), BOOL(false)});
}

static void add_client(Server *s, int file, int tag, const struct sockaddr_storage *peer, bool is_counted) {
    int one = 1;
    setsockopt(file, IPPROTO_TCP, TCP_NODELAY, &one, sizeof one);
    if (!s->free_count) {
        if (s->count == s->room) s->all = room_for(s->all, (size_t)(s->room = s->room * 2 + 16) * sizeof *s->all);
        Connection *made_now = room_for(nullptr, sizeof(Connection));
        *made_now = (Connection){.place = s->count, .phase = IS_GONE};
        add_place(&s->free, &s->free_count, &s->free_room, s->count);
        s->all[s->count++] = made_now;
    }
    int64_t place = s->free[s->free_count - 1];
    if (!watch(s, file, true, CONNECTION_EVENTS + place)) {
        close(file);
        return;
    }
    s->free_count--;
    Connection *c = s->all[place];
    *c = (Connection){.place = place, .uses = c->uses, .file = file, .tag = tag, .peer = *peer, .end = -1, .is_counted = is_counted};
    (is_counted ? &s->open : &s->refusing)[0]++;
    give_time(s, c, TO_SEND);
    if (tag == 0 && s->guard.tag != T_NONE) c->shield = new_shield(new_session(s), hold(s->shield_step));
    else if (!is_counted) refuse_for_now(s, c, "too many connections");
}

// How many clients to take now. The system tells every process that shares a port of a new client, and the first one
// gets it, which should not be one that is busy. But nobody else may have time for it either.
static int clients_welcome(Server *s) {
    if (!s->shares_port || s->is_draining || !s->offered.first && s->open < s->max_connections) {
        s->held_since = 0;
        return CLIENT_TURN;
    }
    int64_t time = clock_now();
    if (!s->held_since) s->held_since = time;
    if (time < s->held_since + LEFT_TO_OTHERS) return 0;
    s->held_since = 0;
    return (int)clamped(1 + s->offered.len / 2, 1, CLIENT_TURN);
}

static bool has_clients(const Server *s) {
    for (int i = 0; i < s->port_count; i++) if (s->ports[i].has_clients) return true;
    return false;
}

static void take_clients(Server *s) {
    if (!has_clients(s) || s->retry_at && clock_now() < s->retry_at) return;
    s->retry_at = 0;
    int turn = clients_welcome(s);
    for (Port *port = s->ports; port < s->ports + s->port_count; port++) {
        for (int i = 0; i < turn && port->has_clients; i++) {
            struct sockaddr_storage peer = {};
            socklen_t len = sizeof peer;
            int file = accept4(port->file, (struct sockaddr *)&peer, &len, SOCK_CLOEXEC | SOCK_NONBLOCK);
            if (file >= 0) {
                s->accepted++;
                bool is_full = s->open >= s->max_connections;
                if (is_full) s->refused++;
                if (is_full && s->refusing >= REFUSED_AT_ONCE) close(file);
                else add_client(s, file, port->tag, &peer, !is_full);
            } else if (errno == EAGAIN) {
                port->has_clients = false;
            } else if (errno != EINTR && errno != ECONNABORTED && errno != ECONNRESET && errno != EHOSTUNREACH && errno != ENETUNREACH) {
                // There is no room for more: some connections have to end first.
                s->retry_at = time_after(100 * MILLISECOND);
                return;
            }
        }
    }
}

// Clients that the system has connected already are served; then the ports are free for others.
static void close_ports(Server *s) {
    for (int i = 0; i < s->port_count; i++) s->ports[i].has_clients = !(s->is_failing && s->leaves_clients);
    for (s->retry_at = 0; has_clients(s) && !s->retry_at;) take_clients(s);
    while (s->port_count) close(s->ports[--s->port_count].file);
    s->retry_at = 0;
    for (int64_t i = 0; i < s->count; i++) {
        Connection *c = s->all[i];
        if (c->phase != CLIENT_IDLE) continue;
        if (c->served) end_connection(s, c);
        else give_time(s, c, TO_HURRY);
    }
}

static void finish_server(Server *s) {
    for (int64_t i = 0; i < s->count; i++) end_connection(s, s->all[i]);
    while (s->port_count) close(s->ports[--s->port_count].file);
    s->is_finished = true;
    wake_all(&s->askers);
}

// When something has to happen although nothing arrives.
static int64_t next_time(Server *s) {
    int64_t time = INT64_MAX;
    if (s->is_finished) return time;
    if (s->again_count) return 0;
    if (has_clients(s)) time = s->retry_at ? s->retry_at : s->held_since ? s->held_since + LEFT_TO_OTHERS : 0;
    if (s->is_draining && s->given_up_at < time) time = s->given_up_at;
    for (int i = 0; i < LIMITS; i++) if (s->limited[i].first && s->limited[i].first->time < time) time = s->limited[i].first->time;
    return time;
}

// Everything that a server can do now without the program.
static void work_of_server(Helper *helper) {
    Server *s = (Server *)helper;
    Arrival events[EVENTS_AT_ONCE];
    if (s->is_finished) return;
    int count = take_events(helper->file, events);
    s->wakeups++;
    for (int i = 0; i < count; i++) {
        int64_t number = events[i].number;
        if (number == STOP_EVENT) {
            s->is_stopping = s->is_stop_asked = true;
            wake_first(&s->askers);
        } else if (number < CONNECTION_EVENTS) {
            for (int p = 0; p < s->port_count; p++) if (s->ports[p].tag == number - PORT_EVENTS) s->ports[p].has_clients = true;
        } else {
            Connection *c = s->all[number - CONNECTION_EVENTS];
            c->is_closing |= events[i].has_ended;
            c->is_readable |= c->is_closing || events[i].has_come;
            move_on(s, c);
        }
    }
    take_clients(s);
    // Those that have more after this turn are for the next one.
    int64_t again = s->again_count;
    for (int64_t i = 0; i < again; i++) move_on(s, s->all[s->again[i]]);
    s->again_count -= again;
    if (s->again_count) memmove(s->again, s->again + again, (size_t)s->again_count * sizeof(int64_t));
    int64_t time = s->looked_at = clock_now();
    for (int i = 0; i < LIMITS; i++) while (s->limited[i].first && s->limited[i].first->time <= time) end_time(s, s->limited[i].first);
    if (s->is_draining) {
        if (s->port_count) close_ports(s);
        if (time >= s->given_up_at || s->open == 0) finish_server(s);
    }
    helper->wakes_at = next_time(s);
}

// Every connection needs a file, and many systems allow few of them at first.
static void allow_files([[maybe_unused]] int64_t count) {
#ifndef _WIN32
    struct rlimit limit;
    if (getrlimit(RLIMIT_NOFILE, &limit) || limit.rlim_cur >= (rlim_t)count) return;
    limit.rlim_cur = limit.rlim_max < (rlim_t)count ? limit.rlim_max : (rlim_t)count;
    setrlimit(RLIMIT_NOFILE, &limit);
#endif
}

static Server *server_of(V id) {
    for (Server *s = servers; s; s = s->next) if (s->id == whole(id)) return s;
    return nullptr;
}

static V no_server(void) { return problem("", "bad server handle"); }
static V no_request(void) { return problem("", "bad request id"); }

// The connection whose request has this number, if the program works on it.
static Connection *request_of(V server, V id) {
    Server *s = server_of(server);
    int64_t number = whole(id), place = (number & UINT32_MAX) - 1;
    Connection *c = s && place >= 0 && place < s->count ? s->all[place] : nullptr;
    return c && c->uses == number >> 32 && c->phase == IS_WORKED_ON ? c : nullptr;
}

static V option(V options, const char *name) {
    if (options.tag != T_MAP && options.tag != T_STRUCT) return NONE;
    HELD V key = text_from(name);
    return item(options, key);
}

static int64_t number_option(V options, const char *name, int64_t otherwise) {
    HELD V v = option(options, name);
    return v.tag != T_NONE && whole(v) > 0 ? whole(v) : otherwise;
}

static bool has_text_option(V options, const char *name) {
    HELD V v = option(options, name);
    return v.tag == T_TEXT && AS(Text, v)->len > 0;
}

// The socket of a port, which belongs to the server from now on; -1 if there is none.
static int taken_port(int64_t id) {
    HostHandle **at = place_of_handle(id), *h = *at;
    if (!h || h->kind != IS_LISTENER) return -1;
    set_waiting(h, false);
    int file = fcntl(h->file, F_DUPFD_CLOEXEC, 3);
    *at = h->next;
    h->is_closed = true;
    end_handle(h);
    return file;
}

static void free_server(Server *s) {
    if (s->asker_count) return;
    for (int64_t i = 0; i < s->count; i++) free(s->all[i]);
    free(s->all), free(s->free), free(s->again);
    drop(s->guard), drop(s->guard_step), drop(s->shield_step), drop(s->guard_error);
    free(s);
}

static void close_server(Server *s) {
    for (Server **at = &servers; *at; at = &(*at)->next) {
        if (*at != s) continue;
        *at = s->next;
        break;
    }
    for (Helper **at = &helpers; *at; at = &(*at)->next) {
        if (*at != &s->helper) continue;
        *at = s->helper.next;
        break;
    }
    finish_server(s);
    close(s->helper.file);
    s->is_closed = true;
    free_server(s);
}

static int64_t time_option(V options, const char *name, int64_t otherwise) { return clamped(number_option(options, name, otherwise), 0, INT64_MAX / 2000000) * MILLISECOND; }

// `guard` is none for a server that speaks without TLS.
LOCAL V host___srv_open(V listener, V options, V guard, V guard_step, V shield_step) {
    HELD V given = options, first = guard, second = guard_step, third = shield_step;
    HELD V stop_fd = option(given, "stop_fd"), plain = option(given, "plain_listener");
    Server *s = room_for(nullptr, sizeof(Server));
    const char *shared_ports = getenv("SUPER_HTTP_SOCKETS");
    *s = (Server){
        .max_connections = number_option(given, "max_connections", 10000), .max_header = number_option(given, "max_header_bytes", 1 << 16),
        .max_body = number_option(given, "max_body_bytes", 10 << 20), .max_buffered = number_option(given, "max_buffered_bytes", 512 << 20),
        .max_requests = number_option(given, "max_requests", 1000), .queue_limit = time_option(given, "queue_timeout_ms", 10000),
        .limited[TO_SEND].limit = time_option(given, "read_timeout_ms", 30000), .limited[TO_RECEIVE].limit = time_option(given, "write_timeout_ms", 30000),
        .limited[TO_REST].limit = time_option(given, "idle_timeout_ms", 60000), .limited[TO_LINGER].limit = 2 * SECOND, .limited[TO_HURRY].limit = 500 * MILLISECOND,
        .guard = hold(first), .guard_step = hold(second), .shield_step = hold(third), .guard_error = text_from(""), .checked_at = time_after(SECOND),
        .shares_port = getenv("SUPER_HTTP_TURNS") != nullptr, .leaves_clients = shared_ports && *shared_ports && !strstr(shared_ports, "\treuse"),
    };
    begin_ring(&s->askers);
    int64_t ids[2] = {whole(listener), plain.tag == T_NONE ? -1 : whole(plain)};
    for (int i = 0; i < (ids[1] < 0 ? 1 : 2); i++) {
        int file = taken_port(ids[i]);
        if (file < 0) {
            while (s->port_count) close(s->ports[--s->port_count].file);
            free_server(s);
            return problem("", "bad listen fd");
        }
        s->ports[s->port_count++] = (Port){file, i, true};
    }
    s->helper = (Helper){.next = helpers, .file = new_queue(), .work = work_of_server};
    bool is_good = s->helper.file >= 0 && (stop_fd.tag == T_NONE || whole(stop_fd) < 0 || watch(s, (int)whole(stop_fd), false, STOP_EVENT));
    for (int i = 0; i < s->port_count && is_good; i++) {
        // So that a burst of clients does not have to try again after a second.
        listen(s->ports[i].file, WAITING_CLIENTS);
        is_good = watch(s, s->ports[i].file, false, PORT_EVENTS + i);
    }
    helpers = &s->helper;
    s->next = servers;
    servers = s;
    if (!is_good) {
        V why = fault("http", errno);
        close_server(s);
        return why;
    }
    allow_files(s->max_connections + 256);
    return INT(s->id = ++last_handle);
}

// The number of the next request; 0 if none came in that time, -1 after the end, and -2, once, when the program was
// asked to stop. Who has more requests waits behind the others after each one.
LOCAL V host_sys_srv_next(V id, V limit) {
    Server *s = server_of(id);
    if (!s) return no_server();
    int64_t end = time_after(clamped(whole(limit), 0, 86400000) * MILLISECOND);
    int64_t found = 0;
    s->asker_count++;
    for (;;) {
        // Under load the queue may never be empty, and the clients must not wait for that.
        if (!s->is_finished && (!s->offered.first || clock_now() - s->looked_at > MILLISECOND)) work_of_server(&s->helper);
        if (s->is_stop_asked) {
            s->is_stop_asked = false;
            found = -2;
            break;
        }
        Connection *c = s->offered.first;
        if (c) {
            bool is_late = clock_now() - c->time > s->queue_limit;
            take_out(c);
            if (is_late) {
                turn_away(s, c);
                continue;
            }
            c->phase = IS_WORKED_ON;
            s->requests++;
            found = c->uses << 32 | (c->place + 1);
            break;
        }
        if (s->is_finished) {
            found = -1;
            break;
        }
        if (clock_now() >= end) break;
        sleep_until(end);
        wait_in(&s->askers);
        wake_up();
    }
    if (!s->is_finished) s->helper.wakes_at = next_time(s);
    s->asker_count--;
    if (s->is_closed) free_server(s);
    return INT(found);
}

// The request, or as much of a bad one as an answer needs.
LOCAL V host_sys_srv_data(V server, V id) {
    Connection *c = request_of(server, id);
    if (!c) return no_request();
    int64_t most = server_of(server)->max_header + READ_AT_ONCE;
    return bytes_of(c->input.bytes, c->end >= 0 ? c->end : c->input.len < most ? c->input.len : most);
}

// What came behind it.
LOCAL V host_sys_srv_pending(V server, V id) {
    Connection *c = request_of(server, id);
    if (!c) return no_request();
    int64_t from = c->end >= 0 ? c->end : c->input.len;
    return bytes_of(c->input.bytes + from, c->input.len - from);
}

LOCAL V host_sys_srv_peer(V server, V id) {
    Connection *c = request_of(server, id);
    return c ? address_text(&c->peer) : no_request();
}

// 0 for the port of the server, 1 for the plain one beside it.
LOCAL V host_sys_srv_tag(V server, V id) {
    Connection *c = request_of(server, id);
    return INT(c ? c->tag : -1);
}

// May the connection stay open after this answer?
LOCAL V host_sys_srv_keep(V server, V id) {
    Connection *c = request_of(server, id);
    Server *s = server_of(server);
    return BOOL(c && c->end >= 0 && !(c->is_at_end && c->end == c->input.len) && c->served + 1 < s->max_requests && !s->is_stopping);
}

// Sends the whole answer; what the socket does not take now follows later. False when the client is gone.
LOCAL V host_sys_srv_send(V server, V id, V bytes, V closes) {
    HELD V data = payload(bytes);
    bool is_last = truth(closes);
    drop(closes);
    if (!server_of(server)) return no_server();
    Connection *c = request_of(server, id);
    if (!c) return BOOL(false);
    c->served++;
    c->closes = is_last || c->end < 0;
    Server *s = server_of(server);
    answer(s, c, bytes_in(data), length(data));
    s->helper.wakes_at = next_time(s);
    return BOOL(c->phase != IS_GONE || c->closes);
}

// Makes the connection an ordinary one of the program.
LOCAL V host_sys_srv_detach(V server, V id) {
    Server *s = server_of(server);
    if (!s) return no_server();
    Connection *c = request_of(server, id);
    if (!c) return problem("", "http: no such request");
    Shield *shield = c->shield;
    c->shield = nullptr;
    int file = let_out(s, c);
    unwatch(s, file);
    fcntl(file, F_SETFL, USUAL_FLAGS);
    V stream = new_handle(IS_STREAM, file);
    HostHandle *h = handle_of(stream.i, IS_STREAM);
    h->shield = shield;
    h->read_limit = s->limited[TO_SEND].limit, h->write_limit = s->limited[TO_RECEIVE].limit;
    return stream;
}

static void stop_server(Server *s, int64_t time) {
    s->given_up_at = time_after(time);
    s->is_stopping = s->is_draining = true;
    s->helper.wakes_at = 0;
}

// Takes no more clients, finishes what has begun, and gives up after that time.
LOCAL V host_sys_srv_stop(V id, V time) {
    Server *s = server_of(id);
    if (s) stop_server(s, limit_of(time));
    return BOOL(s != nullptr);
}

LOCAL V host_sys_srv_stats(V id) {
    Server *s = server_of(id);
    if (!s) return no_server();
    look_at_guard(s);
    return map(12, (V[]){
        text_from("open"), INT(s->open), text_from("ready"), INT(s->offered.len), text_from("buffered"), INT(s->buffered),
        text_from("accepted"), INT(s->accepted), text_from("refused"), INT(s->refused), text_from("requests"), INT(s->requests),
        text_from("shed"), INT(s->shed), text_from("timeouts"), INT(s->timeouts), text_from("tls_failures"), INT(s->failed_shields),
        text_from("tls_reloads"), INT(s->reloads), text_from("wakeups"), INT(s->wakeups), text_from("tls_error"), hold(s->guard_error),
    });
}

LOCAL V host_sys_srv_free(V id) {
    Server *s = server_of(id);
    if (s) close_server(s);
    return BOOL(s != nullptr);
}

// The clients whose requests the program had are told that it failed, those that wait may come again, and answers on
// their way arrive.
static void fail_server(Server *s) {
    s->is_failing = true;
    stop_server(s, SECOND);
    work_of_server(&s->helper);
    for (int64_t i = 0; i < s->count; i++) if (s->all[i]->phase == IS_WORKED_ON) refuse(s, s->all[i], "500 Internal Server Error", "", "internal server error");
    for (int64_t end = time_after(3 * SECOND / 2); !s->is_finished && clock_now() < end;) {
        while (s->offered.first) refuse_for_now(s, s->offered.first, "server is restarting");
        work_of_server(&s->helper);
        if (s->is_finished || s->offered.first) continue;
        int64_t left = s->helper.wakes_at - clock_now();
        poll(&(struct pollfd){s->helper.file, POLLIN, 0}, 1, (int)clamped(left / MILLISECOND + 1, 0, 100));
    }
}

static int end_servers(void) {
    if (!servers) return 1;
    while (servers) {
        Server *s = servers;
        fail_server(s);
        close_server(s);
    }
    return getenv("SUPER_HTTP_WORKER") ? FAILED_WHILE_SERVING : 1;
}

#else

static int end_servers(void) { return 1; }
static V no_servers(void) { return problem("", "the runtime of this compiler has no server for this platform"); }
LOCAL V host___srv_open(V, V options, V guard, V guard_step, V shield_step) {
    drop(options), drop(guard), drop(guard_step), drop(shield_step);
    return no_servers();
}
LOCAL V host_sys_srv_next(V, V) { return no_servers(); }
LOCAL V host_sys_srv_data(V, V) { return no_servers(); }
LOCAL V host_sys_srv_pending(V, V) { return no_servers(); }
LOCAL V host_sys_srv_peer(V, V) { return no_servers(); }
LOCAL V host_sys_srv_tag(V, V) { return no_servers(); }
LOCAL V host_sys_srv_keep(V, V) { return no_servers(); }
LOCAL V host_sys_srv_send(V, V, V data, V) { return drop(data), no_servers(); }
LOCAL V host_sys_srv_detach(V, V) { return no_servers(); }
LOCAL V host_sys_srv_stop(V, V) { return no_servers(); }
LOCAL V host_sys_srv_stats(V) { return no_servers(); }
LOCAL V host_sys_srv_free(V) { return no_servers(); }

#endif

// --- several processes ---

// The first process starts the same program again for each worker and serves nobody itself. Each worker has a socket
// of its own at the address, and the system divides the clients; a single worker gets the socket of the first process,
// where clients wait while it starts again. The standard input of a worker is a pipe whose end means that it stops.

LOCAL V host_sys_srv_worker(void) {
    const char *index = getenv("SUPER_HTTP_WORKER");
    return INT(index && *index && strspn(index, "0123456789") == strlen(index) ? strtoll(index, nullptr, 10) : -1);
}

typedef struct { int file; V line; } SharedPort;
typedef struct { pid_t pid; int input; int64_t started, delay, starts_at; } Worker;

// Claims the address, and tells of a bad or busy one before any worker starts.
static V claimed(SharedPort *port, V address, bool may_divide) {
    const char *how = getenv("SUPER_HTTP_SHARE");
    // macOS gives all clients to one of the sockets that share an address, and Windows to any.
#if defined __APPLE__ || defined _WIN32
    may_divide = false;
#endif
    bool divides = may_divide && !(how && strcmp(how, "inherit") == 0);
    V why;
    port->file = open_socket(IS_LISTENER, address, divides, !divides, &why);
    if (port->file < 0) return about_address("bind ", hold(address), why);
    struct sockaddr_storage at;
    socklen_t len = sizeof at;
    getsockname(port->file, (struct sockaddr *)&at, &len);
    port->line = text_from("");
    append(&port->line, hold(address));
    add_c(&port->line, "\t");
    append(&port->line, address_text(&at));
    add_c(&port->line, "\t");
    if (divides) {
        add_c(&port->line, "reuse");
    } else {
        fcntl(port->file, F_SETFD, 0);
        append(&port->line, INT(number_to_share(port->file)));
    }
    return NONE;
}

static bool start_worker(Worker *w, int index, bool take_turns, V lines) {
    char number[16];
    int pipes[2];
    char **words = room_for(nullptr, (size_t)(AS(Array, arguments)->len + 1) * sizeof(char *));
    for (int64_t i = 0; i < AS(Array, arguments)->len; i++) words[i] = AS(Text, AS(Array, arguments)->items[i])->bytes;
    words[AS(Array, arguments)->len] = nullptr;
    snprintf(number, sizeof number, "%d", index);
    send_printed();
    if (pipe2(pipes, O_CLOEXEC)) return free(words), false;
#ifdef _WIN32
    words[0] = (char *)own_path();
    setenv("SUPER_HTTP_WORKER", number, 1);
    setenv("SUPER_HTTP_SOCKETS", AS(Text, lines)->bytes, 1);
    if (take_turns) setenv("SUPER_HTTP_TURNS", "1", 1);
    w->pid = start_program((const char **)words, "", (int[]){pipes[0], 1, 2}, false, true, nullptr);
    int cause = errno;
    unsetenv("SUPER_HTTP_WORKER"), unsetenv("SUPER_HTTP_SOCKETS"), unsetenv("SUPER_HTTP_TURNS");
    errno = cause;
#else
    w->pid = fork();
    if (w->pid == 0) {
        dup2(pipes[0], 0);
        signal(SIGPIPE, SIG_DFL);
        setenv("SUPER_HTTP_WORKER", number, 1);
        setenv("SUPER_HTTP_SOCKETS", AS(Text, lines)->bytes, 1);
        if (take_turns) setenv("SUPER_HTTP_TURNS", "1", 1);
        execv(own_path(), words);
        _exit(127);
    }
#endif
    int why = errno;
    close(pipes[0]);
    free(words);
    if (w->pid < 0) close(pipes[1]);
    errno = why;
    if (w->pid < 0) return false;
    w->input = pipes[1];
    w->started = clock_now();
    return true;
}

// As an error, which `told` makes.
static V described_end(int status) {
    if (WIFEXITED(status)) return WEXITSTATUS(status) == FAILED_WHILE_SERVING ? told("failed") : told("ended: exit status: %d", WEXITSTATUS(status));
    const char *name = signal_name(WTERMSIG(status));
    return told("ended: signal: %d (SIG%s)%s", WTERMSIG(status), name ? name : "?", WCOREDUMP(status) ? " (core dumped)" : "");
}

static void nap(int64_t time) { await_files(nullptr, 0, time_after(time)); }

// Keeps `count` workers running until a signal asks to stop. The result is what went wrong, or none.
static V kept_running(Worker *workers, int count, V lines, bool take_turns) {
    enum { FAILED_STARTS = 5 };
    bool is_proven = false;
    int64_t failures = 0;
    for (; !last_signal; nap(100 * MILLISECOND)) {
        for (int i = 0; i < count; i++) {
            Worker *w = &workers[i];
            HELD V why = NONE;
            int status = 0;
            if (w->pid) {
                pid_t ended = waitpid(w->pid, &status, WNOHANG);
                bool is_healthy = clock_now() - w->started > 2 * SECOND;
                if (ended == 0 && is_healthy) is_proven = true, w->delay = 100 * MILLISECOND;
                if (ended == 0) continue;
                why = described_end(status);
                is_proven |= WIFEXITED(status) && WEXITSTATUS(status) == FAILED_WHILE_SERVING;
                close(w->input);
                w->pid = 0;
            } else if (clock_now() < w->starts_at || start_worker(w, i, take_turns, lines)) {
                continue;
            } else {
                why = told("did not start: %s", strerror(errno));
            }
            // A signal for the whole group ends workers too.
            if (last_signal) return NONE;
            if (!is_proven && ++failures >= FAILED_STARTS * count) return told("http: workers keep failing at start; the last one %s", AS(Text, AS(Error, why)->message)->bytes);
            fprintf(stderr, "http: worker %d %s; starting another in %lld ms\n", i, AS(Text, AS(Error, why)->message)->bytes, (long long)(w->delay / MILLISECOND));
            w->starts_at = time_after(w->delay);
            w->delay = w->delay * 2 < 5 * SECOND ? w->delay * 2 : 5 * SECOND;
        }
    }
    return NONE;
}

static void stop_workers(Worker *workers, int count, int64_t time) {
    for (int i = 0; i < count; i++) if (workers[i].pid) close(workers[i].input);
    int64_t end = time_after(time);
    for (int i = 0; i < count; i++) {
        while (workers[i].pid && waitpid(workers[i].pid, nullptr, WNOHANG) == 0) {
            if (clock_now() < end) {
                nap(20 * MILLISECOND);
                continue;
            }
            kill(workers[i].pid, SIGKILL);
            waitpid(workers[i].pid, nullptr, 0);
            break;
        }
    }
}

// Keeps so many workers for the addresses, one for each processor if it is 0, until a signal asks to stop.
LOCAL V host_sys_srv_supervise(V wanted, V addresses, V time) {
    HELD V all = is_list(addresses) ? addresses : array(1, (V[]){addresses});
    HELD V processors = host_sys_cpu_count();
    int count = (int)clamped(whole(wanted) > 0 ? whole(wanted) : processors.i, 1, 4096), port_count = (int)list_length(all);
    SharedPort *ports = room_for(nullptr, (size_t)(port_count + 1) * sizeof *ports);
    Worker *workers = room_for(nullptr, (size_t)count * sizeof *workers);
    HELD V lines = text_from("");
    V why = NONE;
    bool take_turns = false;
    int claimed_count = 0;
    while (claimed_count < port_count && why.tag == T_NONE) {
        SharedPort *port = &ports[claimed_count];
        HELD V address = common_display(element(all, claimed_count));
        why = claimed(port, address, count > 1);
        if (why.tag != T_NONE) break;
        if (claimed_count++) add_c(&lines, "\n");
        take_turns = count > 1 && !strstr(AS(Text, port->line)->bytes, "\treuse");
        append(&lines, port->line);
    }
    for (int i = 0; i < count; i++) workers[i] = (Worker){.delay = 100 * MILLISECOND};
    if (why.tag == T_NONE) why = kept_running(workers, count, lines, take_turns);
    // A port that the workers have closed must not stay open here.
    while (claimed_count) close(ports[--claimed_count].file);
    stop_workers(workers, count, limit_of(time) + 2 * SECOND);
    free(ports), free(workers);
    return why.tag == T_NONE ? BOOL(true) : why;
}

// Runs beside the program in a worker: when the input ends, the program has to stop, and it is given only so long.
static void *await_supervisor(void *drain) {
    char rest[64];
    ssize_t got;
    while ((got = read(0, rest, sizeof rest)) > 0 || got < 0 && errno == EINTR) {}
    // The server may still be starting.
    while (signal_end < 0) usleep(50000);
    on_signal(SIGTERM);
    int64_t time = (int64_t)(intptr_t)drain + 2 * SECOND;
    nanosleep(&(struct timespec){.tv_sec = time / SECOND, .tv_nsec = time % SECOND}, nullptr);
    _exit(1);
}

// The socket that the supervisor has passed on under that number.
static int taken_over(const char *how, const char *wanted, V address, V *why) {
    int file = shared_file(strtoll(how, nullptr, 10));
    struct sockaddr_storage at;
    socklen_t len = sizeof at;
    HELD V found = getsockname(file, (struct sockaddr *)&at, &len) == 0 ? address_text(&at) : text_from("");
    if (strcmp(AS(Text, found)->bytes, wanted) != 0) {
        *why = told("share %s: the inherited descriptor is not bound to %s", AS(Text, address)->bytes, wanted);
        return -1;
    }
    fcntl(file, F_SETFD, FD_CLOEXEC);
    fcntl(file, F_SETFL, O_NONBLOCK);
    return file;
}

// The port of a worker at `address`. Each of them is given once, so that closing the server frees it.
LOCAL V host_sys_srv_worker_listen(V address, V drain) {
    static char *lines;
    HELD V wanted = common_display(address);
    if (!lines) {
        const char *given = getenv("SUPER_HTTP_SOCKETS");
        lines = strdup(given ? given : "");
        pthread_t thread;
        if (pthread_create(&thread, nullptr, await_supervisor, (void *)(intptr_t)limit_of(drain)) == 0) pthread_detach(thread);
    }
    for (char *line = lines, *next; line && *line; line = next) {
        next = strchr(line, '\n');
        if (next) next++;
        int64_t len = next ? next - line - 1 : (int64_t)strlen(line);
        HELD V text = text_of(line, len);
        char *name = AS(Text, text)->bytes, *at = strchr(name, '\t'), *how = at ? strchr(at + 1, '\t') : nullptr;
        if (!how) return problem("", "http: malformed worker environment");
        *at++ = 0, *how++ = 0;
        if (strcmp(name, AS(Text, wanted)->bytes) != 0) continue;
        memset(line, 'x', (size_t)(strchr(line, '\t') - line));
        V why = NONE;
        HELD V place = text_from(at);
        bool divides = strcmp(how, "reuse") == 0;
        int file = divides ? open_socket(IS_LISTENER, place, true, true, &why) : taken_over(how, at, wanted, &why);
        return file >= 0 ? new_handle(IS_LISTENER, file) : divides ? about_address("bind ", hold(place), why) : why;
    }
    return told("http: worker asked for `%s`, which the supervisor does not share (any more)", AS(Text, wanted)->bytes);
}
