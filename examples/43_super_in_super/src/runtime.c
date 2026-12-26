// What every program that this compiler writes needs. A value is a tag with a number or with a
// block; blocks are counted, and copied when they are changed while somebody else holds them.

#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <math.h>
#include <poll.h>
#include <signal.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

extern char **environ;

enum { T_NONE, T_BOOL, T_INT, T_FLOAT, T_CASE, T_TEXT, T_ARRAY, T_MAP, T_STRUCT, T_SUM, T_ERROR, T_RANGE, T_FN };

// The count of a block that is part of the program is negative and never changes. A block that
// nobody holds any more uses the place of its count to wait for its release.
typedef struct Block {
    union { int64_t count; struct Block *next; };
    int32_t tag, type;
} Block;

typedef struct V {
    int32_t tag;
    // The number of the type of a struct, a sum or a case.
    int32_t type;
    union { int64_t i; double f; Block *b; };
} V;

typedef struct { Block head; int64_t len, room, chars; char bytes[]; } Text;
typedef struct { Block head; int64_t len, room; V items[]; } Array;
// `at` is the case of a sum.
typedef struct { Block head; int64_t len, at; V slots[]; } Slots;
typedef struct { Block head; int64_t from, to; } Range;
typedef struct { Block head; V message; } Error;
typedef V Code(V *held, V *args, int count);
typedef struct { Block head; Code *code; int64_t len; V held[]; } Function;
typedef struct { V key, value; uint64_t hash; } Entry;
// `index` finds entries by hash: 0 is free, -1 was used, n is entry n-1. Small maps have none.
typedef struct { Block head; int64_t len, room, slots, used; int32_t *index; bool sorted; Entry *entries; } Map;

typedef struct { const char *name; int len; const int *fields, *order; } Shape;
typedef struct { Shape shape; int len; const Shape *cases; } TypeInfo;
extern const TypeInfo types[];
extern const char *const symbols[];

#define NONE ((V){.tag = T_NONE})
#define BOOL(x) ((V){.tag = T_BOOL, .i = (x)})
#define INT(x) ((V){.tag = T_INT, .i = (x)})
#define FLOAT(x) ((V){.tag = T_FLOAT, .f = (x)})
#define CASE(t, at) ((V){.tag = T_CASE, .type = (t), .i = (at)})
#define TEXT(name) ((V){.tag = T_TEXT, .b = &name.head})
#define CONSTANT(name, size, text) static Text name = {{{-1}, T_TEXT, 0}, size, size, -1, text}
#define AS(kind, v) ((kind *)(v).b)

// --- mistakes ---

static V display(V v);
static void drop(V v);

[[noreturn, gnu::cold]] static void stop(const char *format, ...) {
    fflush(stdout);
    va_list args;
    va_start(args, format);
    fputs("error: ", stderr);
    vfprintf(stderr, format, args);
    fputc('\n', stderr);
    va_end(args);
    exit(1);
}

static const char *kind_name(V v) {
    static const char *const names[] = {"none", "bool", "i64", "f64", "case", "str", "array", "map", "struct", "sum", "error", "range", "function"};
    return v.tag == T_STRUCT || v.tag == T_SUM || v.tag == T_CASE ? types[v.type].shape.name : names[v.tag];
}

[[noreturn, gnu::cold]] static void panic(V message) {
    Text *text = AS(Text, display(message));
    fflush(stdout);
    fputs("error: panic: ", stderr);
    fwrite(text->bytes, 1, (size_t)text->len, stderr);
    fputc('\n', stderr);
    exit(1);
}

[[noreturn, gnu::cold]] static void no_method(V v, const char *name) { stop("a value of type %s has no method `%s`", kind_name(v), name); }

static void expect_arguments(int count, int wanted) {
    if (count != wanted) stop("this function takes %d arguments, not %d", wanted, count);
}

static void *room_for(void *old, size_t size) {
    void *block = realloc(old, size);
    if (!block) stop("out of memory");
    return block;
}

// --- holding and releasing ---

static inline V hold(V v) {
    if (v.tag >= T_TEXT && v.b->count >= 0) v.b->count++;
    return v;
}

static Block *waiting = nullptr;

// Puts what `v` held into the queue, so that long chains need no deep stack.
static inline void let_go(V v) {
    if (v.tag < T_TEXT || v.b->count < 0 || --v.b->count > 0) return;
    v.b->next = waiting;
    waiting = v.b;
}

[[gnu::noinline]] static void release(Block *block) {
    Block *outer = waiting;
    block->next = nullptr;
    waiting = block;
    while (waiting) {
        block = waiting;
        waiting = block->next;
        switch (block->tag) {
        case T_ARRAY: {
            Array *a = (Array *)block;
            for (int64_t i = 0; i < a->len; i++) let_go(a->items[i]);
            break;
        }
        case T_MAP: {
            Map *m = (Map *)block;
            for (int64_t i = 0; i < m->len; i++) let_go(m->entries[i].key), let_go(m->entries[i].value);
            free(m->entries);
            free(m->index);
            break;
        }
        case T_STRUCT: case T_SUM: {
            Slots *s = (Slots *)block;
            for (int64_t i = 0; i < s->len; i++) let_go(s->slots[i]);
            break;
        }
        case T_ERROR: let_go(((Error *)block)->message); break;
        case T_FN: {
            Function *f = (Function *)block;
            for (int64_t i = 0; i < f->len; i++) let_go(f->held[i]);
            break;
        }
        }
        free(block);
    }
    waiting = outer;
}

static inline void drop(V v) {
    if (v.tag >= T_TEXT && v.b->count >= 0 && --v.b->count == 0) release(v.b);
}

static inline V made(void *block, int tag, int type) {
    Block *head = block;
    head->count = 1;
    head->tag = tag;
    head->type = type;
    return (V){.tag = tag, .type = type, .b = head};
}

static inline void assign(V *place, V v) {
    V old = *place;
    *place = v;
    drop(old);
}

static inline void clear(V *place) { assign(place, NONE); }

// The value itself; the place is empty until it gets the next one.
static inline V taken(V *place) {
    V v = *place;
    *place = NONE;
    return v;
}

// --- text ---

static V text_with_room(int64_t len, int64_t room) {
    Text *t = room_for(nullptr, sizeof(Text) + (size_t)room + 1);
    t->len = len;
    t->room = room;
    t->chars = -1;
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
        t = room_for(t, sizeof(Text) + (size_t)t->room + 1);
        place->b = &t->head;
        if (inside) bytes = t->bytes + offset;
    }
    memmove(t->bytes + t->len, bytes, (size_t)len);
    t->len = whole;
    t->chars = -1;
    t->bytes[whole] = 0;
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
    int64_t at = 0;
    while (at < t->len) {
        if (starts_character(t->bytes[at]) && n-- == 0) break;
        at++;
    }
    return at;
}

static V part_of(Text *t, int64_t from, int64_t to) {
    int64_t end = characters(t), first = from < 0 ? 0 : from > end ? end : from, last = to > end ? end : to;
    if (last <= first) return text_of("", 0);
    int64_t lo = offset_of(t, first), hi = offset_of(t, last);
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

// --- numbers ---

static inline bool is_number(V v) { return v.tag >= T_BOOL && v.tag <= T_CASE; }

static inline double number(V v) { return v.tag == T_FLOAT ? v.f : (double)v.i; }

[[noreturn, gnu::cold]] static void not_a_number(V v) { stop("expected a number, found %s", kind_name(v)); }

static inline int64_t integer(V v) {
    if (v.tag == T_INT) return v.i;
    if (!is_number(v)) not_a_number(v);
    return v.tag == T_FLOAT ? (int64_t)v.f : v.i;
}

static inline void need_number(V v) {
    if (!is_number(v)) not_a_number(v);
}

static inline V as_float(V v) { return v.tag == T_INT ? FLOAT((double)v.i) : v; }

// Integers go around at their ends, so they are computed without a sign.
#define ARITHMETIC(name, op) \
    static inline V name(V a, V b) { \
        if (a.tag == T_INT && b.tag == T_INT) return INT((int64_t)((uint64_t)a.i op (uint64_t)b.i)); \
        if (!is_number(a)) not_a_number(a); \
        if (!is_number(b)) not_a_number(b); \
        if (a.tag == T_FLOAT || b.tag == T_FLOAT) return FLOAT(number(a) op number(b)); \
        return INT((int64_t)((uint64_t)a.i op (uint64_t)b.i)); \
    }
ARITHMETIC(plus, +)
ARITHMETIC(minus, -)
ARITHMETIC(times, *)

static V divided(V a, V b) {
    if (is_number(a) && is_number(b) && (a.tag == T_FLOAT || b.tag == T_FLOAT)) return FLOAT(number(a) / number(b));
    int64_t x = integer(a), y = integer(b);
    if (y == 0) stop("division by zero");
    return y == -1 ? INT((int64_t)(0 - (uint64_t)x)) : INT(x / y);
}

static V remainder_of(V a, V b) {
    if (is_number(a) && is_number(b) && (a.tag == T_FLOAT || b.tag == T_FLOAT)) return FLOAT(fmod(number(a), number(b)));
    int64_t x = integer(a), y = integer(b);
    if (y == 0) stop("division by zero");
    return y == -1 ? INT(0) : INT(x % y);
}

static V bits_and(V a, V b) { return INT(integer(a) & integer(b)); }
static V bits_or(V a, V b) { return INT(integer(a) | integer(b)); }
static V bits_xor(V a, V b) { return INT(integer(a) ^ integer(b)); }
static V bits_not(V a) { return INT(~integer(a)); }
static V shifted_left(V a, V b) { return INT((int64_t)((uint64_t)integer(a) << (integer(b) & 63))); }
static V shifted_right(V a, V b) { return INT(integer(a) >> (integer(b) & 63)); }
static V shifted_down(V a, V b) { return INT((int64_t)((uint64_t)integer(a) >> (integer(b) & 63))); }

// --- arrays ---

static V array_with_room(int64_t len, int64_t room) {
    Array *a = room_for(nullptr, sizeof(Array) + (size_t)room * sizeof(V));
    a->len = len;
    a->room = room;
    return made(a, T_ARRAY, 0);
}

// The values belong to the array from here on, as in all functions that make something of values.
static V array(int64_t len, const V *items) {
    V v = array_with_room(len, len);
    if (len) memcpy(AS(Array, v)->items, items, (size_t)len * sizeof(V));
    return v;
}

static V repeated(V value, V count) {
    int64_t len = integer(count);
    if (len < 0) len = 0;
    V v = array_with_room(len, len);
    for (int64_t i = 0; i < len; i++) AS(Array, v)->items[i] = hold(value);
    return v;
}

// The array at `place` for itself alone, with room for `more` elements.
static Array *own_array(V *place, int64_t more) {
    Array *a = AS(Array, *place);
    int64_t whole = a->len + more;
    if (a->head.count != 1) {
        V copy = array_with_room(a->len, more ? whole + whole / 2 + 2 : whole);
        for (int64_t i = 0; i < a->len; i++) AS(Array, copy)->items[i] = hold(a->items[i]);
        assign(place, copy);
        return AS(Array, copy);
    }
    if (whole > a->room) {
        a->room = whole + whole / 2 + 2;
        a = room_for(a, sizeof(Array) + (size_t)a->room * sizeof(V));
        place->b = &a->head;
    }
    return a;
}

static void push(V *place, V value) {
    if (place->tag != T_ARRAY) stop("expected an array, found %s", kind_name(*place));
    Array *a = own_array(place, 1);
    a->items[a->len++] = value;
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
    Map *m = room_for(nullptr, sizeof(Map));
    *m = (Map){.room = room, .sorted = true, .entries = room ? room_for(nullptr, (size_t)room * sizeof(Entry)) : nullptr};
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
        free(m->index);
        m->index = nullptr;
        m->slots = m->used = 0;
        return;
    }
    int64_t slots = 32;
    while (slots < m->len * 2) slots *= 2;
    m->index = room_for(m->index, (size_t)slots * sizeof(int32_t));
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
        m->room = m->room * 2 + 4;
        m->entries = room_for(m->entries, (size_t)m->room * sizeof(Entry));
    }
    if (m->len && m->sorted) m->sorted = compare_text(AS(Text, m->entries[m->len - 1].key), t) < 0;
    m->entries[m->len++] = (Entry){key, value, hash};
    if (m->len > 8 && (m->used + 1) * 4 > m->slots * 3) index_again(m);
    else if (m->index) place_in_index(m, m->len - 1);
}

static V map(int64_t len, const V *parts) {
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
    Slots *s = room_for(nullptr, sizeof(Slots) + (size_t)len * sizeof(V));
    s->len = len;
    s->at = at;
    if (len) memcpy(s->slots, values, (size_t)len * sizeof(V));
    return made(s, tag, type);
}

static V structure(int type, int64_t len, const V *values) { return slots_of(T_STRUCT, type, 0, len, values); }
static V choice(int type, int at, int64_t len, const V *values) { return slots_of(T_SUM, type, at, len, values); }

static Slots *own_slots(V *place) {
    Slots *s = AS(Slots, *place);
    if (s->head.count == 1) return s;
    V copy = slots_of(place->tag, place->type, s->at, s->len, s->slots);
    for (int64_t i = 0; i < s->len; i++) hold(s->slots[i]);
    assign(place, copy);
    return AS(Slots, copy);
}

static const Shape *shape_of(V v) {
    const TypeInfo *type = &types[v.type];
    return v.tag == T_STRUCT ? &type->shape : &type->cases[v.tag == T_CASE ? v.i : AS(Slots, v)->at];
}

static inline int type_number(V v) {
    if (v.tag == T_STRUCT || v.tag == T_SUM || v.tag == T_CASE) return v.type;
    return v.tag == T_ARRAY ? ARRAY_TYPE : v.tag == T_MAP ? MAP_TYPE : -1;
}

static inline bool is_case(V v, int type, int at) {
    if (v.tag == T_SUM) return v.type == type && AS(Slots, v)->at == at;
    // A number counts as the case at that position.
    if (v.tag == T_INT) return v.i == at;
    return v.tag == T_CASE && v.type == type && v.i == at;
}

// The pattern before has made sure that the slot is there.
static inline V part(V v, int slot) { return AS(Slots, v)->slots[slot]; }

static V closure(Code *code, int64_t len, const V *held) {
    Function *f = room_for(nullptr, sizeof(Function) + (size_t)len * sizeof(V));
    f->code = code;
    f->len = len;
    if (len) memcpy(f->held, held, (size_t)len * sizeof(V));
    return made(f, T_FN, 0);
}

static V called(V function, int count, V *args) {
    if (function.tag != T_FN) stop("a value of type %s is not a function", kind_name(function));
    return AS(Function, function)->code(AS(Function, function)->held, args, count);
}

// What a pipeline step without `it` gives: a function is called with the element.
static V step(V function, V element) {
    if (function.tag != T_FN) return hold(function);
    V args[] = {hold(element)};
    return called(function, 1, args);
}

static V range(V from, V to) {
    Range *r = room_for(nullptr, sizeof(Range));
    r->from = integer(from);
    r->to = integer(to);
    return made(r, T_RANGE, 0);
}

static V failure(V message) {
    Error *e = room_for(nullptr, sizeof(Error));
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

static inline bool is_absent(V v) { return v.tag == T_NONE || v.tag == T_ERROR; }

// What `err` is after `or err`; the place is empty then.
static V problem_of(V *place) {
    V message = place->tag == T_ERROR ? hold(AS(Error, *place)->message) : NONE;
    clear(place);
    return message;
}

// --- comparing ---

static bool same(V a, V b);

static bool same_all(const V *a, const V *b, int64_t len) {
    for (int64_t i = 0; i < len; i++) if (!same(a[i], b[i])) return false;
    return true;
}

static bool same(V a, V b) {
    if (a.tag == T_FLOAT || b.tag == T_FLOAT) {
        bool numbers = (a.tag == T_FLOAT || a.tag == T_INT) && (b.tag == T_FLOAT || b.tag == T_INT);
        return numbers && number(a) == number(b);
    }
    // A case without values counts as its position, and stands for the same case with values.
    if (a.tag == T_INT && b.tag == T_CASE || a.tag == T_CASE && b.tag == T_INT) return a.i == b.i;
    if (a.tag == T_CASE && b.tag == T_SUM) return is_case(b, a.type, (int)a.i);
    if (a.tag == T_SUM && b.tag == T_CASE) return is_case(a, b.type, (int)b.i);
    if (a.tag != b.tag || a.type != b.type) return false;
    if (a.tag < T_TEXT) return a.i == b.i;
    if (a.b == b.b) return true;
    switch (a.tag) {
    case T_TEXT: return same_text(AS(Text, a), AS(Text, b));
    case T_ARRAY: return AS(Array, a)->len == AS(Array, b)->len && same_all(AS(Array, a)->items, AS(Array, b)->items, AS(Array, a)->len);
    case T_STRUCT: case T_SUM: return AS(Slots, a)->at == AS(Slots, b)->at && same_all(AS(Slots, a)->slots, AS(Slots, b)->slots, AS(Slots, a)->len);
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
    case T_RANGE: return AS(Range, a)->from == AS(Range, b)->from && AS(Range, a)->to == AS(Range, b)->to;
    case T_ERROR: return same(AS(Error, a)->message, AS(Error, b)->message);
    default: return false;
    }
}

// -1, 0 or 1, and 2 when a number is not one.
static int order(V a, V b) {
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
    if (a.tag == T_ARRAY && b.tag == T_ARRAY) {
        Array *x = AS(Array, a), *y = AS(Array, b);
        for (int64_t i = 0; i < x->len && i < y->len; i++) {
            int found = order(x->items[i], y->items[i]);
            if (found) return found;
        }
        return (x->len > y->len) - (x->len < y->len);
    }
    stop("%s and %s have no order between them", kind_name(a), kind_name(b));
}

static inline bool less(V a, V b) { return a.tag == T_INT && b.tag == T_INT ? a.i < b.i : order(a, b) == -1; }

static inline bool at_most(V a, V b) {
    if (a.tag == T_INT && b.tag == T_INT) return a.i <= b.i;
    int found = order(a, b);
    return found == -1 || found == 0;
}

static inline bool truth(V v) { return v.tag != T_NONE && (v.tag > T_INT || v.i != 0); }

// Is an arm taken whose pattern is a condition, or a value to compare with?
static bool matches(V subject, V pattern) { return pattern.tag == T_BOOL ? pattern.i : same(subject, pattern); }

// --- showing ---

static void show(V *out, V v, bool quote);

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

// The shortest digits that give the same number again, never with an exponent.
static void show_float(V *out, double x) {
    char digits[40], text[400];
    if (isnan(x)) { add_c(out, "NaN"); return; }
    if (isinf(x)) { add_c(out, x < 0 ? "-inf" : "inf"); return; }
    if (x == trunc(x) && fabs(x) < 1e15) {
        snprintf(text, sizeof text, "%lld", (long long)x);
        add_c(out, text);
        return;
    }
    int precision = 0;
    do snprintf(digits, sizeof digits, "%.*e", precision, x); while (strtod(digits, nullptr) != x && precision++ < 17);
    int exponent = atoi(strchr(digits, 'e') + 1);
    int n = 0;
    char plain[24];
    for (char *c = digits; *c != 'e'; c++) if (*c >= '0' && *c <= '9') plain[n++] = *c;
    char *to = text;
    if (x < 0) *to++ = '-';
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

static void show_slots(V *out, V v) {
    const Shape *shape = shape_of(v);
    add_c(out, "{");
    for (int i = 0; i < shape->len; i++) {
        int at = shape->order[i];
        if (i) add_c(out, ", ");
        add_c(out, symbols[shape->fields[at]]);
        add_c(out, ": ");
        show(out, AS(Slots, v)->slots[at], true);
    }
    add_c(out, "}");
}

static void show(V *out, V v, bool quote) {
    char digits[32];
    switch (v.tag) {
    case T_NONE: add_c(out, "none"); break;
    case T_BOOL: add_c(out, v.i ? "true" : "false"); break;
    case T_INT:
        add_bytes(out, digits, snprintf(digits, sizeof digits, "%lld", (long long)v.i));
        break;
    case T_FLOAT: show_float(out, v.f); break;
    case T_TEXT:
        if (quote) show_text(out, AS(Text, v));
        else add_bytes(out, AS(Text, v)->bytes, AS(Text, v)->len);
        break;
    case T_ARRAY:
        add_c(out, "[");
        for (int64_t i = 0; i < AS(Array, v)->len; i++) {
            if (i) add_c(out, ", ");
            show(out, AS(Array, v)->items[i], true);
        }
        add_c(out, "]");
        break;
    case T_MAP: {
        Map *m = in_order(v);
        add_c(out, "{");
        for (int64_t i = 0; i < m->len; i++) {
            if (i) add_c(out, ", ");
            show(out, m->entries[i].key, false);
            add_c(out, ": ");
            show(out, m->entries[i].value, true);
        }
        add_c(out, "}");
        break;
    }
    case T_STRUCT:
        add_c(out, types[v.type].shape.name);
        show_slots(out, v);
        break;
    case T_CASE: case T_SUM:
        add_c(out, types[v.type].shape.name);
        add_c(out, ".");
        add_c(out, shape_of(v)->name);
        if (v.tag == T_SUM) show_slots(out, v);
        break;
    case T_ERROR:
        add_c(out, "error(");
        show_text(out, AS(Text, AS(Error, v)->message));
        add_c(out, ")");
        break;
    case T_RANGE:
        show(out, INT(AS(Range, v)->from), false);
        add_c(out, "..");
        show(out, INT(AS(Range, v)->to), false);
        break;
    case T_FN: add_c(out, "function"); break;
    }
}

static V display(V v) {
    if (v.tag == T_TEXT) return hold(v);
    V out = text_with_room(0, 24);
    show(&out, v, false);
    return out;
}

static V joined(int64_t len, const V *parts) {
    int64_t room = 0;
    for (int64_t i = 0; i < len; i++) room += parts[i].tag == T_TEXT ? AS(Text, parts[i])->len : 16;
    V out = text_with_room(0, room);
    for (int64_t i = 0; i < len; i++) show(&out, parts[i], false);
    return out;
}

static void print(V v) {
    V text = display(v);
    fwrite(AS(Text, text)->bytes, 1, (size_t)AS(Text, text)->len, stdout);
    fputc('\n', stdout);
    drop(text);
}

// --- parts of values ---

// A text counts its bytes here, although its elements are characters.
static int64_t length(V v) {
    switch (v.tag) {
    case T_TEXT: return AS(Text, v)->len;
    case T_ARRAY: return AS(Array, v)->len;
    case T_MAP: return AS(Map, v)->len;
    case T_RANGE: return AS(Range, v)->to > AS(Range, v)->from ? AS(Range, v)->to - AS(Range, v)->from : 0;
    default: stop("a value of type %s has no length", kind_name(v));
    }
}

static V *item_in(Array *a, V at) {
    int64_t i = integer(at);
    if (i < 0 || i >= a->len) stop("index %lld is out of bounds for length %lld", (long long)i, (long long)a->len);
    return &a->items[i];
}

static V item(V v, V at) {
    if (v.tag == T_ARRAY) return hold(*item_in(AS(Array, v), at));
    if (v.tag == T_TEXT) {
        int64_t i = integer(at);
        return i < 0 ? text_of("", 0) : part_of(AS(Text, v), i, i + 1);
    }
    if (v.tag != T_MAP) stop("a value of type %s has no elements", kind_name(v));
    V key;
    if (!key_text(at, &key)) return NONE;
    int64_t found = entry_for(v, key);
    drop(key);
    return found < 0 ? NONE : hold(AS(Map, v)->entries[found].value);
}

static V slice(V v, V from, V to) {
    int64_t lo = integer(from), hi = integer(to);
    if (v.tag == T_TEXT) return part_of(AS(Text, v), lo, hi);
    if (v.tag != T_ARRAY) stop("a value of type %s has no slices", kind_name(v));
    Array *a = AS(Array, v);
    if (lo < 0) lo = 0;
    if (hi > a->len) hi = a->len;
    if (hi <= lo) return array(0, nullptr);
    for (int64_t i = lo; i < hi; i++) hold(a->items[i]);
    return array(hi - lo, a->items + lo);
}

// The two halves of `for`: how many elements, and one of them. A map gives its keys.
static int64_t element_count(V v) {
    if (v.tag == T_MAP) in_order(v);
    return v.tag == T_TEXT ? characters(AS(Text, v)) : length(v);
}

static V element(V v, int64_t at) {
    if (v.tag == T_ARRAY) return hold(AS(Array, v)->items[at]);
    if (v.tag == T_MAP) return hold(AS(Map, v)->entries[at].key);
    if (v.tag == T_RANGE) return INT(AS(Range, v)->from + at);
    return part_of(AS(Text, v), at, at + 1);
}

static V *item_place(V *place, V at) {
    if (place->tag == T_ARRAY) return item_in(own_array(place, 0), at);
    V key;
    if (place->tag != T_MAP || !key_text(at, &key)) stop("cannot change an element of %s", kind_name(*place));
    int64_t found = entry_for(*place, key);
    if (found < 0) stop("there is no entry `%s`", AS(Text, key)->bytes);
    drop(key);
    return &own_map(place)->entries[found].value;
}

static void set_item(V *place, V at, V value) {
    if (place->tag == T_ARRAY) {
        assign(item_in(own_array(place, 0), at), value);
        return;
    }
    if (place->tag == T_RANGE) {
        V listed = array(0, nullptr);
        for (int64_t i = 0, n = length(*place); i < n; i++) push(&listed, element(*place, i));
        assign(place, listed);
        set_item(place, at, value);
        return;
    }
    V key;
    if (place->tag != T_MAP || !key_text(at, &key)) stop("cannot set an element of %s", kind_name(*place));
    put_entry(place, key, value);
}

static inline V *slot(V v, int type, int at) {
    if (v.tag != T_STRUCT || v.type != type) stop("expected %s, found %s", types[type].shape.name, kind_name(v));
    return &AS(Slots, v)->slots[at];
}

static inline V *slot_place(V *place, int type, int at) {
    slot(*place, type, at);
    return &own_slots(place)->slots[at];
}

static int slot_called(V v, int symbol) {
    const Shape *shape = shape_of(v);
    for (int i = 0; i < shape->len; i++) if (shape->fields[i] == symbol) return i;
    stop("`%s` has no field `%s`", shape->name, symbols[symbol]);
}

static V *field(V v, int symbol) {
    static V none, len;
    if (v.tag == T_STRUCT || v.tag == T_SUM) return &AS(Slots, v)->slots[slot_called(v, symbol)];
    const char *name = symbols[symbol];
    if (v.tag == T_MAP) {
        int64_t size = (int64_t)strlen(name), at = entry_of(AS(Map, v), name, size, hash_of(name, size));
        none = NONE;
        return at < 0 ? &none : &AS(Map, v)->entries[at].value;
    }
    if (strcmp(name, "len")) stop("a value of type %s has no field `%s`", kind_name(v), name);
    len = INT(length(v));
    return &len;
}

static V *field_place(V *place, int symbol) {
    if (place->tag == T_STRUCT) {
        int at = slot_called(*place, symbol);
        return &own_slots(place)->slots[at];
    }
    V name = text_from(symbols[symbol]);
    V *found = item_place(place, name);
    drop(name);
    return found;
}

static void set_field(V *place, int symbol, V value) {
    if (place->tag == T_MAP) put_entry(place, text_from(symbols[symbol]), value);
    else assign(field_place(place, symbol), value);
}

// `place += v`: texts and arrays grow where they are.
static void append(V *place, V v) {
    if (place->tag == T_INT && v.tag == T_INT) {
        *place = plus(*place, v);
    } else if (place->tag == T_TEXT || v.tag == T_TEXT) {
        if (place->tag != T_TEXT) assign(place, display(*place));
        if (v.tag == T_TEXT) add_bytes(place, AS(Text, v)->bytes, AS(Text, v)->len);
        else show(place, v, false);
        drop(v);
    } else if (place->tag == T_ARRAY && v.tag == T_ARRAY) {
        Array *more = AS(Array, v), *a = own_array(place, more->len);
        int64_t len = more->len;
        // When both are the same array, `more` is still held by `v` and `a` is a copy.
        for (int64_t i = 0; i < len; i++) a->items[a->len++] = hold(more->items[i]);
        drop(v);
    } else {
        *place = plus(*place, v);
    }
}

// `sum()` begins with 0, and there is no text to begin with.
static void add_up(V *total, V v) {
    if (v.tag == T_TEXT) stop("cannot compute str - i64");
    append(total, hold(v));
}

static V added(V a, V b) {
    if (a.tag < T_TEXT && b.tag < T_TEXT) return plus(a, b);
    V out = hold(a);
    append(&out, hold(b));
    return out;
}

// --- the host: functions that only the standard library calls. Their arguments belong to them. ---

static V host_sys_arr_len(V a) {
    int64_t len = a.tag == T_ARRAY || a.tag == T_MAP ? length(a) : 0;
    drop(a);
    return INT(len);
}

static V host_sys_arr_push(V a, V value) {
    push(&a, value);
    return a;
}

static V host_sys_arr_pop(V a) {
    if (length(a) == 0) return a;
    Array *own = own_array(&a, 0);
    drop(own->items[--own->len]);
    return a;
}

static V host_sys_arr_truncate(V a, V to) {
    int64_t len = integer(to);
    if (len < 0) len = 0;
    if (length(a) <= len) return a;
    Array *own = own_array(&a, 0);
    while (own->len > len) drop(own->items[--own->len]);
    return a;
}

static V host_sys_arr_set(V a, V at, V value) {
    set_item(&a, at, value);
    return a;
}

static V host_sys_map_has(V m, V at) {
    V key;
    bool found = m.tag == T_MAP && key_text(at, &key) && (entry_for(m, key) >= 0);
    if (m.tag == T_MAP) drop(key);
    drop(m), drop(at);
    return BOOL(found);
}

static V host_sys_map_remove(V v, V key) {
    as_text(key);
    int64_t at = v.tag == T_MAP ? entry_for(v, key) : -1;
    if (at >= 0) {
        Map *m = own_map(&v);
        drop(m->entries[at].key), drop(m->entries[at].value);
        m->len--;
        // The last one fills the gap.
        if (at < m->len) m->entries[at] = m->entries[m->len], m->sorted = false;
        index_again(m);
    }
    drop(key);
    return v;
}

static V host_sys_str_len(V v) {
    V text = display(v);
    int64_t len = characters(AS(Text, text));
    drop(text), drop(v);
    return INT(len);
}

static V host_sys_byte_len(V v) {
    int64_t len = as_text(v)->len;
    drop(v);
    return INT(len);
}

static V host_sys_byte_at(V v, V at) {
    Text *t = as_text(v);
    int64_t i = integer(at), byte = i < 0 || i >= t->len ? -1 : (unsigned char)t->bytes[i];
    drop(v);
    return INT(byte);
}

static V host_sys_byte_slice(V v, V from, V to) {
    Text *t = as_text(v);
    int64_t lo = integer(from), hi = integer(to);
    if (lo < 0) lo = 0;
    if (hi > t->len) hi = t->len;
    if (lo == 0 && hi == t->len) return v;
    // Only whole characters are text.
    bool whole = hi > lo && starts_character(t->bytes[lo]) && (hi == t->len || starts_character(t->bytes[hi]));
    V out = whole ? text_of(t->bytes + lo, hi - lo) : text_of("", 0);
    drop(v);
    return out;
}

static int64_t find_bytes(const char *hay, int64_t from, int64_t len, Text *needle) {
    if (needle->len == 0 || from >= len) return -1;
    const char *found = memmem(hay + from, (size_t)(len - from), needle->bytes, (size_t)needle->len);
    return found ? found - hay : -1;
}

static V host_sys_byte_find_limit(V v, V needle, V from, V limit) {
    Text *t = as_text(v);
    int64_t start = integer(from), end = integer(limit);
    int64_t at = find_bytes(t->bytes, start < 0 ? 0 : start, end < t->len ? end : t->len, as_text(needle));
    drop(v), drop(needle);
    return INT(at);
}

static V host_sys_byte_find(V v, V needle, V from) { return host_sys_byte_find_limit(v, needle, from, INT(INT64_MAX)); }

static bool has_at(Text *t, Text *part, int64_t at) {
    return part->len == 0 || at >= 0 && at <= t->len - part->len && memcmp(t->bytes + at, part->bytes, (size_t)part->len) == 0;
}

static V host_sys_byte_match_at(V v, V needle, V at) {
    bool found = has_at(as_text(v), as_text(needle), integer(at));
    drop(v), drop(needle);
    return BOOL(found);
}

static V host_sys_str_match_at(V v, V needle, V at) {
    int64_t n = integer(at);
    Text *t = as_text(v), *part = as_text(needle);
    bool found = part->len == 0 || n >= 0 && n <= characters(t) && has_at(t, part, offset_of(t, n));
    drop(v), drop(needle);
    return BOOL(found);
}

static V host_sys_str_find(V v, V needle, V from) {
    int64_t n = integer(from);
    Text *t = as_text(v);
    if (as_text(needle)->len == 0) {
        drop(v), drop(needle);
        return INT(n);
    }
    if (n < 0) n = 0;
    int64_t at = n > characters(t) ? -1 : find_bytes(t->bytes, offset_of(t, n), t->len, as_text(needle));
    int64_t chars = 0;
    for (int64_t i = 0; i < at; i++) chars += starts_character(t->bytes[i]);
    drop(v), drop(needle);
    return INT(at < 0 ? -1 : chars);
}

static V host_sys_byte_eq_ranges(V a, V alo, V ahi, V b, V blo, V bhi) {
    Text *x = as_text(a), *y = as_text(b);
    int64_t p = integer(alo), q = integer(blo), n = integer(ahi) - p, m = integer(bhi) - q;
    bool same = p >= 0 && q >= 0 && n >= 0 && n == m && p + n <= x->len && q + m <= y->len && memcmp(x->bytes + p, y->bytes + q, (size_t)n) == 0;
    drop(a), drop(b);
    return BOOL(same);
}

static V host_sys_byte_eq_range(V v, V lo, V hi, V part) {
    V len = INT(as_text(part)->len);
    return host_sys_byte_eq_ranges(v, lo, hi, part, INT(0), len);
}

static int encode(int64_t code, char *out) {
    if (code < 0 || code > 0x10FFFF || code >= 0xD800 && code <= 0xDFFF) return 0;
    if (code < 0x80) return out[0] = (char)code, 1;
    if (code < 0x800) return out[0] = (char)(0xC0 | code >> 6), out[1] = (char)(0x80 | (code & 63)), 2;
    if (code < 0x10000) return out[0] = (char)(0xE0 | code >> 12), out[1] = (char)(0x80 | (code >> 6 & 63)), out[2] = (char)(0x80 | (code & 63)), 3;
    out[0] = (char)(0xF0 | code >> 18), out[1] = (char)(0x80 | (code >> 12 & 63)), out[2] = (char)(0x80 | (code >> 6 & 63)), out[3] = (char)(0x80 | (code & 63));
    return 4;
}

static V host_sys_chr(V code) {
    char bytes[4];
    return text_of(bytes, encode(integer(code), bytes));
}

static V host_sys_str_push_ascii(V v, V code) {
    char bytes[4];
    as_text(v);
    add_bytes(&v, bytes, encode(integer(code) & 255, bytes));
    return v;
}

static V host_sys_ord(V v) {
    Text *t = as_text(v);
    unsigned char first = t->len ? (unsigned char)t->bytes[0] : 0;
    int more = first < 0xC0 ? 0 : first < 0xE0 ? 1 : first < 0xF0 ? 2 : 3;
    int64_t code = !t->len ? -1 : more == 0 ? first : first & 0x3F >> more;
    for (int i = 1; i <= more; i++) code = code << 6 | (t->bytes[i] & 63);
    drop(v);
    return INT(code);
}

static V host_sys_parse_float(V v) {
    Text *t = as_text(v);
    // Decimal digits only: C would read hexadecimal numbers, spaces and words too.
    bool plain = t->len > 0 && strspn(t->bytes, "0123456789+-.eE") == (size_t)t->len && strpbrk(t->bytes, "0123456789");
    char *end;
    double x = strtod(t->bytes, &end);
    plain = plain && *end == 0;
    drop(v);
    return plain ? FLOAT(x) : NONE;
}

// `chars` of a text that is not UTF-8 would mean nothing.
static bool is_utf8(const unsigned char *s, int64_t len) {
    for (int64_t i = 0; i < len;) {
        unsigned char c = s[i];
        int more = c < 0x80 ? 0 : c >= 0xC2 && c < 0xE0 ? 1 : c >= 0xE0 && c < 0xF0 ? 2 : c >= 0xF0 && c < 0xF5 ? 3 : -1;
        if (more < 0 || i + more >= len) return false;
        for (int k = 1; k <= more; k++) if ((s[i + k] & 0xC0) != 0x80) return false;
        if (c == 0xE0 && s[i + 1] < 0xA0 || c == 0xED && s[i + 1] > 0x9F || c == 0xF0 && s[i + 1] < 0x90 || c == 0xF4 && s[i + 1] > 0x8F) return false;
        i += more + 1;
    }
    return true;
}

// Reads what comes from `file` until it ends; false after an error.
static bool read_more(int file, V *into) {
    static char bytes[1 << 16];
    ssize_t got;
    do got = read(file, bytes, sizeof bytes); while (got < 0 && errno == EINTR);
    if (got > 0) add_bytes(into, bytes, got);
    return got > 0;
}

static V host_sys_read_str(V path) {
    int file = open(as_text(path)->bytes, O_RDONLY | O_CLOEXEC);
    drop(path);
    if (file < 0) return problem("", strerror(errno));
    struct stat info;
    V text = text_with_room(0, fstat(file, &info) == 0 && info.st_size > 0 ? info.st_size : 0);
    errno = 0;
    while (read_more(file, &text));
    int failed = errno;
    close(file);
    if (!failed && is_utf8((unsigned char *)AS(Text, text)->bytes, AS(Text, text)->len)) return text;
    drop(text);
    return problem("", failed ? strerror(failed) : "stream did not contain valid UTF-8");
}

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

static V host_sys_write_str(V path, V text) {
    int file = open(as_text(path)->bytes, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0666);
    bool done = file >= 0 && write_all(file, as_text(text)->bytes, as_text(text)->len);
    int failed = errno;
    if (file >= 0) close(file);
    drop(path), drop(text);
    return done ? BOOL(true) : problem("", strerror(failed));
}

static V host_sys_exists(V path) {
    bool found = access(as_text(path)->bytes, F_OK) == 0;
    drop(path);
    return BOOL(found);
}

static V host_sys_is_dir(V path) {
    struct stat info;
    bool found = stat(as_text(path)->bytes, &info) == 0 && S_ISDIR(info.st_mode);
    drop(path);
    return BOOL(found);
}

static V host_sys_is_link(V path) {
    struct stat info;
    bool found = lstat(as_text(path)->bytes, &info) == 0 && S_ISLNK(info.st_mode);
    drop(path);
    return BOOL(found);
}

static V host_sys_mkdir(V path) {
    bool done = mkdir(as_text(path)->bytes, 0777) == 0;
    drop(path);
    return done ? BOOL(true) : problem("", strerror(errno));
}

static V host_sys_remove(V path) {
    bool done = remove(as_text(path)->bytes) == 0;
    drop(path);
    return done ? BOOL(true) : problem("", strerror(errno));
}

static V arguments;

static V host_sys_args(void) { return hold(arguments); }

#define ONE_NUMBER(name, function) \
    static V host_sys_##name(V v) { need_number(v); return FLOAT(function(number(v))); }
ONE_NUMBER(sqrt, sqrt)
ONE_NUMBER(cbrt, cbrt)
ONE_NUMBER(sin, sin)
ONE_NUMBER(cos, cos)
ONE_NUMBER(tan, tan)
ONE_NUMBER(asin, asin)
ONE_NUMBER(acos, acos)
ONE_NUMBER(atan, atan)
ONE_NUMBER(sinh, sinh)
ONE_NUMBER(cosh, cosh)
ONE_NUMBER(tanh, tanh)
ONE_NUMBER(floor, floor)
ONE_NUMBER(ceil, ceil)
ONE_NUMBER(trunc, trunc)
ONE_NUMBER(round, round)
ONE_NUMBER(exp, exp)
ONE_NUMBER(ln, log)
ONE_NUMBER(log2, log2)
ONE_NUMBER(log10, log10)
ONE_NUMBER(abs, fabs)
ONE_NUMBER(to_float, )

#define TWO_NUMBERS(name, function) \
    static V host_sys_##name(V a, V b) { \
        need_number(a); \
        need_number(b); \
        return FLOAT(function(number(a), number(b))); \
    }
TWO_NUMBERS(atan2, atan2)
TWO_NUMBERS(pow, pow)
TWO_NUMBERS(hypot, hypot)

static V host_sys_to_int(V v) {
    need_number(v);
    if (v.tag != T_FLOAT) return INT(v.i);
    if (isnan(v.f)) return INT(0);
    // What lies outside the range of integers becomes the nearest one.
    if (v.f >= 0x1p63) return INT(INT64_MAX);
    return INT(v.f < -0x1p63 ? INT64_MIN : (int64_t)v.f);
}

static V nanoseconds(clockid_t clock) {
    struct timespec now;
    clock_gettime(clock, &now);
    return INT((int64_t)now.tv_sec * 1000000000 + now.tv_nsec);
}

static V host_sys_unix_ns(void) { return nanoseconds(CLOCK_REALTIME); }
static V host_sys_mono_ns(void) { return nanoseconds(CLOCK_MONOTONIC); }

static V host_sys_pid(void) { return INT(getpid()); }

static V host_sys_os_name(void) {
#if defined(__APPLE__)
    return text_from("macos");
#elif defined(__FreeBSD__)
    return text_from("freebsd");
#elif defined(_WIN32)
    return text_from("windows");
#else
    return text_from("linux");
#endif
}

static V host_sys_arch_name(void) {
#if defined(__aarch64__)
    return text_from("aarch64");
#else
    return text_from("x86_64");
#endif
}

static V host_sys_env_get(V name) {
    const char *value = getenv(as_text(name)->bytes);
    drop(name);
    return value ? text_from(value) : NONE;
}

static V host_sys_stdio_flush(void) { return fflush(stdout) == 0 ? BOOL(true) : problem("", strerror(errno)); }

static V written(FILE *file, V text) {
    int64_t len = as_text(text)->len;
    bool done = fwrite(as_text(text)->bytes, 1, (size_t)len, file) == (size_t)len;
    drop(text);
    return done ? INT(len) : problem("", strerror(errno));
}

static V host_sys_stdout_write(V text) { return written(stdout, text); }

static V host_sys_stderr_write(V text) {
    fflush(stdout);
    return written(stderr, text);
}

[[noreturn]] static V host_sys_exit(V code) {
    fflush(stdout);
    exit((int)integer(code));
}

static const char **c_strings(V list, int64_t extra) {
    if (list.tag != T_ARRAY) stop("expected an array, found %s", kind_name(list));
    Array *a = AS(Array, list);
    const char **out = room_for(nullptr, (size_t)(a->len + extra + 1) * sizeof(char *));
    for (int64_t i = 0; i < a->len; i++) out[i + extra] = as_text(a->items[i])->bytes;
    out[a->len + extra] = nullptr;
    return out;
}

// Starts a program without a shell, feeds and reads it, and waits for its end.
static V host_sys_spawn_process(V command, V args, V input, V cwd, V env) {
    const char *name = as_text(command)->bytes, *where = as_text(cwd)->bytes;
    const char **words = c_strings(args, 1);
    words[0] = name;
    int in[2], out[2], err[2], fault[2];
    if (pipe2(in, O_CLOEXEC) || pipe2(out, O_CLOEXEC) || pipe2(err, O_CLOEXEC) || pipe2(fault, O_CLOEXEC)) stop("pipe: %s", strerror(errno));
    fflush(stdout);
    pid_t child = fork();
    if (child == 0) {
        dup2(in[0], 0), dup2(out[1], 1), dup2(err[1], 2);
        Map *m = env.tag == T_MAP ? AS(Map, env) : nullptr;
        for (int64_t i = 0; m && i < m->len; i++) setenv(AS(Text, m->entries[i].key)->bytes, as_text(m->entries[i].value)->bytes, 1);
        if (!*where || chdir(where) == 0) execvp(name, (char **)words);
        int why = errno;
        write_all(fault[1], (char *)&why, sizeof why);
        _exit(127);
    }
    int why = child < 0 ? errno : 0;
    close(in[0]), close(out[1]), close(err[1]), close(fault[1]);
    if (child > 0 && read(fault[0], &why, sizeof why) != sizeof why) why = 0;
    close(fault[0]);
    V result;
    if (why) {
        close(in[1]), close(out[0]), close(err[0]);
        if (child > 0) waitpid(child, nullptr, 0);
        result = problem(name, strerror(why));
    } else {
        V texts[] = {text_with_room(0, 256), text_with_room(0, 256)};
        Text *feed = as_text(input);
        int64_t fed = 0;
        fcntl(in[1], F_SETFL, O_NONBLOCK);
        struct pollfd files[] = {{in[1], POLLOUT, 0}, {out[0], POLLIN, 0}, {err[0], POLLIN, 0}};
        while (files[0].fd >= 0 || files[1].fd >= 0 || files[2].fd >= 0) {
            if (files[0].fd >= 0 && fed == feed->len) close(files[0].fd), files[0].fd = -1;
            if (poll(files, 3, -1) < 0) continue;
            if (files[0].fd >= 0 && files[0].revents) {
                ssize_t done = write(files[0].fd, feed->bytes + fed, (size_t)(feed->len - fed));
                if (done >= 0) fed += done;
                else if (errno != EAGAIN && errno != EINTR) fed = feed->len;
            }
            for (int i = 1; i < 3; i++) {
                if (files[i].fd < 0 || !files[i].revents) continue;
                if (!read_more(files[i].fd, &texts[i - 1])) close(files[i].fd), files[i].fd = -1;
            }
        }
        int status = 0;
        while (waitpid(child, &status, 0) < 0 && errno == EINTR);
        int code = WIFSIGNALED(status) ? 128 + WTERMSIG(status) : WEXITSTATUS(status);
        result = map(3, (V[]){text_from("status"), INT(code), text_from("stdout"), texts[0], text_from("stderr"), texts[1]});
    }
    free(words);
    drop(command), drop(args), drop(input), drop(cwd), drop(env);
    return result;
}

// --- the beginning and the end ---

[[noreturn]] static void on_overflow(int) {
    static const char message[] = "error: stack overflow\n";
    write_all(2, message, sizeof message - 1);
    _exit(1);
}

static void start(int count, char **args) {
    static char stack[1 << 16];
    sigaltstack(&(stack_t){.ss_sp = stack, .ss_size = sizeof stack}, nullptr);
    sigaction(SIGSEGV, &(struct sigaction){.sa_handler = on_overflow, .sa_flags = SA_ONSTACK}, nullptr);
    signal(SIGPIPE, SIG_IGN);
    arguments = array(0, nullptr);
    for (int i = 0; i < count; i++) push(&arguments, text_from(args[i]));
}

static int finish(V result, bool is_status) {
    if (result.tag == T_ERROR) stop("%s", AS(Text, AS(Error, result)->message)->bytes);
    int status = is_status ? (int)(integer(result) & 255) : 0;
    return fflush(stdout) == 0 ? status : 1;
}
