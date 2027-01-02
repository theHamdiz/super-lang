// What the files of a program share: values, and what the code that this compiler writes calls. A program is one
// file, or several; then `SEVERAL_FILES` is defined, and `runtime.c` is one of them.

// GCC 16 takes the argument `x < 0 ? 0 : x` for 0 in all calls as soon as `x` is 0 in one of them.
#if defined(__GNUC__) && !defined(__clang__)
#pragma GCC optimize("no-ipa-bit-cp")
#endif
// In a function that reads anything `volatile`, GCC 15 deletes what is written into a new block although the function
// returns the block.
#if defined(__GNUC__) && !defined(__clang__) && __GNUC__ == 15
#pragma GCC optimize("no-tree-dse")
#endif

#define _GNU_SOURCE
#ifdef _WIN32
// These have names that get another meaning below.
#define _FILE_OFFSET_BITS 64
#define __USE_MINGW_ANSI_STDIO 1
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#undef _WIN32_WINNT
#define _WIN32_WINNT 0x0A00
#include <winsock2.h>
#include <ws2tcpip.h>
#include <mstcpip.h>
#include <windows.h>
#include <shellapi.h>
#include <commctrl.h>
#undef ERROR
#undef near
#undef far
#undef small
#undef interface
#undef environ
#endif
#include <math.h>
#include <stddef.h>
#include <stdint.h>

#ifdef SEVERAL_FILES
#define LOCAL
#define SHARED extern
#else
#define LOCAL static
#define SHARED static
#endif

// A duration is a number of nanoseconds. From `T_TEXT` on a value has a block.
enum { T_NONE, T_BOOL, T_INT, T_FLOAT, T_CASE, T_DURATION, T_TEXT, T_ARRAY, T_MAP, T_STRUCT, T_SUM, T_ERROR, T_RANGE, T_FN, T_CHAN, T_TASK, T_SHARED, T_BYTES };

// The count of a block that is part of the program is negative and never changes. A block that
// nobody holds any more uses the place of its count to wait for its release.
typedef struct Block {
    union { int64_t count; struct Block *next; };
    int16_t tag, type;
    // How much memory it has, in cells, if that is a small piece.
    int32_t cells;
} Block;

typedef struct V {
    int32_t tag;
    // The number of the type of a struct, a sum or a case.
    int32_t type;
    union { int64_t i; double f; Block *b; };
} V;

// `chars` is the number of characters, or -1. Character `mark` begins at byte `mark_at`: it is the one that was looked
// up last, so that a walk from character to character does not begin at the front each time.
typedef struct { Block head; int64_t len, room, chars, mark, mark_at; char bytes[]; } Text;
// How the items of an array are laid out, which is its `type`: as values, or without their tags where all are of one kind.
// From `FLAT_ITEMS` on they are structs of numbers: the number of their type comes on top.
// Numbers of a declared size take no more than that, which is enough for each of them.
enum {
    ANY_ITEMS, INT_ITEMS, FLOAT_ITEMS, BOOL_ITEMS,
    I8_ITEMS, I16_ITEMS, I32_ITEMS, U8_ITEMS, U16_ITEMS, U32_ITEMS, F32_ITEMS,
    FLAT_ITEMS
};
typedef struct { Block head; int64_t len, room; V items[]; } Array;
#define ITEMS(kind, array) ((kind *)(array)->items)
// Data from outside, such as the content of a file.
typedef struct { Block head; int64_t len, room; unsigned char items[]; } Bytes;
// What all copies of a value share whose type declares `Drop`: `drop` runs when the last of them goes.
typedef struct { int64_t holders; bool is_over; } Life;
// `at` is the case of a sum.
typedef struct { Block head; int64_t len, at; Life *life; V slots[]; } Slots;
typedef struct { Block head; int64_t from, to; } Range;
typedef struct { Block head; V message; } Error;
typedef V Code(V *held, V *args, int count);
typedef struct { Block head; Code *code; int64_t len; V held[]; } Function;
typedef struct { V key, value; uint64_t hash; } Entry;
// `index` finds entries by hash: 0 is free, -1 was used, n is entry n-1. Small maps have none.
typedef struct { Block head; int64_t len, room, slots, used; int32_t *index; bool sorted; Entry *entries; } Map;

// A place in a ring of tasks that wait for one thing. The ring begins at a place without a task.
typedef struct Task Task;
typedef struct Wait { struct Wait *before, *after; Task *task; } Wait;
// `tasks` are those that were started in it.
typedef struct Scope { struct Scope *outer; V tasks; } Scope;

// `holds` has the shapes of the fields, if the program puts something in fields of values that it knows nothing about.
typedef struct { const char *name; int len; const int *fields, *order; const char *const *holds; } Shape;
// The methods that a type has declared for operators and texts; the others are null.
typedef struct {
    Code *display, *to_str, *debug, *eq, *cmp, *hash, *add, *sub, *mul, *div, *rem, *neg, *index, *message;
    V (*drop)(V *self), (*next)(V *self);
} Own;
// How a struct of numbers lies in a list, and how it becomes a value and stops to be one.
typedef struct { size_t size; V (*box)(const void *); void (*bare)(void *, V); } Flat;
typedef struct { Shape shape; int len; const Shape *cases; const Own *own; const Flat *flat; } TypeInfo;
extern const TypeInfo types[];
// The functions that may be values, and the numbers in their texts; the last one has no code.
typedef struct { Code *code; int number; } Numbered;
extern const Numbered numbered[];
// Does any type of the program declare `Drop`, or `Hash`?
extern const bool has_drop, has_hash;
// Does the program ask how much memory it holds?
extern const bool counts_heap;
extern const char *const symbols[];
// The types with a condition: the name, the condition as it is written and the function for it.
typedef struct { const char *name, *written; V (*holds)(V v); } Condition;
extern const Condition conditions[];
// The numbers of the types that the standard library declares the methods of lists and maps for.
extern const int type_of_array, type_of_map;

#define NONE ((V){.tag = T_NONE})
#define BOOL(x) ((V){.tag = T_BOOL, .i = (x)})
#define INT(x) ((V){.tag = T_INT, .i = (x)})
#define FLOAT(x) ((V){.tag = T_FLOAT, .f = (x)})
#define DURATION(x) ((V){.tag = T_DURATION, .i = (x)})
#define CASE(t, at) ((V){.tag = T_CASE, .type = (t), .i = (at)})
#define TEXT(name) ((V){.tag = T_TEXT, .b = &name.head})
#define CONSTANT(name, size, text) static Text name = {{{-1}, T_TEXT, 0}, size, size, -1, 0, 0, text}
#define AS(kind, v) ((kind *)(v).b)
// A variable that lets go of what it holds when its block is left, also when a task fails.
#define HELD [[gnu::cleanup(leave)]]

typedef enum { RECEIVES, AFTER, OTHERWISE } ArmKind;
typedef struct { ArmKind kind; V value; } Arm;

// --- mistakes ---

[[noreturn, gnu::cold]] LOCAL void stop(const char *format, ...);
LOCAL const char *kind_name(V v);
[[noreturn, gnu::cold]] LOCAL void panic(V message);
[[noreturn, gnu::cold]] LOCAL void no_method(V v, const char *name);
LOCAL void expect_arguments(int count, int wanted);

// --- holding and releasing ---

LOCAL V drop_now(V *self, V (*code)(V *));
[[gnu::noinline]] LOCAL void release(Block *block);

// --- what types declare ---

LOCAL V own_binary(Code *code, V a, V b);

// --- numbers ---

[[noreturn, gnu::cold]] LOCAL void not_a_number(V v);
LOCAL V timed(V a, char op, V b);
LOCAL V divided(V a, V b);
LOCAL V remainder_of(V a, V b);
LOCAL V negated(V v);
LOCAL V bits_and(V a, V b);
LOCAL V bits_or(V a, V b);
LOCAL V bits_xor(V a, V b);
LOCAL V bits_not(V a);
LOCAL V shifted_left(V a, V b);
LOCAL V shifted_right(V a, V b);
LOCAL V shifted_down(V a, V b);

// --- arrays ---

LOCAL V array(int64_t len, const V *items);
LOCAL V int_list(int64_t len, const int64_t *items);
LOCAL V float_list(int64_t len, const double *items);
LOCAL V bool_list(int64_t len, const bool *items);
LOCAL V repeated(V value, V count);
LOCAL void push(V *place, V value);

// --- maps ---

LOCAL V map(int64_t len, const V *parts);

// --- structs, sums, functions, ranges and errors ---

LOCAL V structure(int type, int64_t len, const V *values);
LOCAL V choice(int type, int at, int64_t len, const V *values);
LOCAL Slots *own_slots(V *place);
LOCAL V closure(Code *code, int64_t len, const V *held);
LOCAL V called(V function, int count, V *args);
LOCAL V step(V function, V element);
LOCAL V range(V from, V to);
LOCAL V failure(V message);
LOCAL V missing(const char *what);

// --- values that reach a place with a type ---

// `OUTSIDE` is a whole number that is too small or too large.
// `LIES_WIDE`: it fits, but the list can lie in memory in the way of its type, which the code for it is made for.
enum { FITS, LIES_WIDE, CONVERTS, MISFITS, OUTSIDE };

LOCAL int fit_of(V v, const char *shape, V *wrong);
LOCAL bool suits(V v, const char *shape, bool exactly);
[[noreturn, gnu::cold]] LOCAL void misfit(int found, V wrong, V v, const char *name);
LOCAL V fitted(V v, const char *shape, const char *name);
LOCAL V fitted_in(V v, V holder, int symbol, int depth);
LOCAL V problem_of(V *place);

// --- types with a condition ---

LOCAL bool holds(V v, int id);
LOCAL V meeting(V v, const char *shape);
LOCAL V tried(V v, int id);
LOCAL bool same(V a, V b);
LOCAL int order(V a, V b);
LOCAL bool matches(V subject, V pattern);

// --- showing ---

LOCAL V display(V v);
LOCAL V joined(int64_t len, const V *parts);
LOCAL void add_texts(V *place, int64_t len, const V *parts);
LOCAL void print(V v);
LOCAL void assert_same(V a, V b);
LOCAL V common_display(V v);
LOCAL V common_to_str(V v);
LOCAL V common_debug(V v);
LOCAL V common_hash(V v);
LOCAL V common_clone(V v);
LOCAL V common_eq(V a, V b);
LOCAL V common_cmp(V a, V b);
LOCAL V common_abs(V v);
LOCAL V common_round(V v, V places);

// --- tasks ---

LOCAL V started(V work);
LOCAL V awaited(V v);
LOCAL void enter_scope(void);
LOCAL void leave_scope(void);
LOCAL void leave(V *place);

// --- channels ---

LOCAL V channel(V room);
LOCAL bool is_end(V items, V message);
LOCAL V common_send(V v, V message);
LOCAL V common_try_send(V v, V message);
LOCAL V common_recv(V v);
LOCAL V common_try_recv(V v);
LOCAL V common_close(V v);
LOCAL int chosen(int count, const Arm *arms, V *got);

// --- shared cells ---

LOCAL V shared(V v);
LOCAL V *cell_place(V *place, V amount);
LOCAL V loaded(V v);
LOCAL V common_load(V v);

// --- lists, maps and texts by position ---

LOCAL int64_t length(V v);
[[noreturn, gnu::cold]] LOCAL void no_item(V v, int64_t at);
LOCAL V item(V v, V at);
LOCAL V slice(V v, V from, V to);
LOCAL int64_t element_count(V v);
LOCAL V element(V v, int64_t at);
LOCAL V next_element(V *place, int64_t at);
LOCAL V *item_place(V *place, V at);
LOCAL void change_item(V *place, V at, V (*change)(V a, V b), V amount);
LOCAL void append_item(V *place, V at, V v);
LOCAL void set_item(V *place, V at, V value);
LOCAL V field(V v, int symbol);
LOCAL V *field_place(V *place, int symbol);
LOCAL void set_field(V *place, int symbol, V value);
LOCAL void append(V *place, V v);
LOCAL void add_up(V *total, V v);
LOCAL void multiply(V *total, V v);
LOCAL void add_to_mean(V *mean, double *spread, int64_t count, V v);
LOCAL void add_to_group(V *groups, V key, V v);
LOCAL V common_len(V v);
LOCAL V common_sum(V v);
LOCAL V common_product(V v);
LOCAL V common_min(V v);
LOCAL V common_max(V v);
LOCAL V common_mean(V v);
LOCAL V common_variance(V v);
LOCAL V common_any(V v);
LOCAL V common_all(V v);
LOCAL V added(V a, V b);

// --- the beginning and the end ---

LOCAL int run(int count, char **args, int (*program)(void));
LOCAL int finish(V result, bool is_status);

// --- what is small enough to be part of its callers ---

static const Own nothing_own;

static inline V hold(V v) {
    if (v.tag >= T_TEXT && v.b->count >= 0) v.b->count++;
    return v;
}

static inline void drop(V v) {
    if (v.tag >= T_TEXT && v.b->count >= 0 && --v.b->count == 0) release(v.b);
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

static inline const Own *own_of(V v) {
    const Own *own = v.tag == T_STRUCT || v.tag == T_SUM || v.tag == T_CASE ? types[v.type].own : nullptr;
    return own ? own : &nothing_own;
}

static inline bool is_number(V v) { return v.tag >= T_BOOL && v.tag <= T_CASE; }

static inline double number(V v) { return v.tag == T_FLOAT ? v.f : (double)v.i; }

static inline int64_t integer(V v) {
    if (v.tag == T_INT) return v.i;
    if (!is_number(v)) not_a_number(v);
    return v.tag == T_FLOAT ? (int64_t)v.f : v.i;
}

// The same for values that are known to be of one kind. They came through a place with a type.
[[noreturn, gnu::cold]] LOCAL void not_as_known(V v, const char *kind);

static inline int64_t int_in(V v) {
    if (v.tag != T_INT && v.tag != T_CASE) not_as_known(v, "i64");
    return v.i;
}

static inline double float_in(V v) {
    if (v.tag != T_FLOAT && v.tag != T_INT) not_as_known(v, "f64");
    return number(v);
}

static inline int64_t time_in(V v) {
    if (v.tag != T_DURATION) not_as_known(v, "duration");
    return v.i;
}

// Integers go around at their ends, so they are computed without a sign.
static inline int64_t add_i(int64_t a, int64_t b) { return (int64_t)((uint64_t)a + (uint64_t)b); }
static inline int64_t sub_i(int64_t a, int64_t b) { return (int64_t)((uint64_t)a - (uint64_t)b); }
static inline int64_t mul_i(int64_t a, int64_t b) { return (int64_t)((uint64_t)a * (uint64_t)b); }
static inline int64_t high_product(int64_t a, int64_t b) { return (int64_t)((unsigned __int128)(uint64_t)a * (uint64_t)b >> 64); }
static inline int64_t shl_i(int64_t a, int64_t b) { return (int64_t)((uint64_t)a << (b & 63)); }
static inline int64_t shr_i(int64_t a, int64_t b) { return a >> (b & 63); }
static inline int64_t shr_u(int64_t a, int64_t b) { return (int64_t)((uint64_t)a >> (b & 63)); }

[[noreturn, gnu::cold]] LOCAL void by_zero(int64_t a, char op);

static inline int64_t div_i(int64_t a, int64_t b) {
    if (b == 0) by_zero(a, '/');
    return b == -1 ? sub_i(0, a) : a / b;
}

static inline int64_t rem_i(int64_t a, int64_t b) {
    if (b == 0) by_zero(a, '%');
    return b == -1 ? 0 : a % b;
}

// Threads that share the rounds of a loop.
typedef struct SupShare SupShare;
LOCAL bool sup_rounds(SupShare *share, int64_t *from, int64_t *to);
LOCAL void sup_share(void (*run)(void *with, SupShare *share), void *with, int64_t first, int64_t end);
LOCAL void sup_share_lock(void);
LOCAL void sup_share_unlock(void);

// What lies outside the range of integers becomes the nearest one.
static inline int64_t nearest_integer(double x) {
    if (isnan(x)) return 0;
    if (x >= 0x1p63) return INT64_MAX;
    return x < -0x1p63 ? INT64_MIN : (int64_t)x;
}

// Functions of the host for values without tags.
LOCAL double remainder_from_0(double x, double y);
LOCAL int64_t byte_count(V v);
LOCAL int64_t characters_in(V v);
LOCAL int64_t byte_in(V v, int64_t at);
LOCAL int64_t byte_place(V v, V needle, int64_t from);
LOCAL bool has_bytes_at(V v, V needle, int64_t at);
LOCAL int64_t first_character(V v);
LOCAL int64_t byte_place_before(V v, V needle, int64_t from, int64_t limit);
LOCAL bool is_part_equal(V v, int64_t lo, int64_t hi, V part);
LOCAL bool are_parts_equal(V a, int64_t alo, int64_t ahi, V b, int64_t blo, int64_t bhi);
LOCAL void build_character(int64_t id, int64_t code);
LOCAL void build_both(int64_t id, int64_t from);
LOCAL void build_no_more(int64_t id);
LOCAL void build_anew(int64_t id);
LOCAL void build_number(int64_t id, int64_t number);
LOCAL int64_t built_length(int64_t id);
LOCAL void build_text(int64_t id, V v);

static inline bool is_timed(V a, V b) { return a.tag == T_DURATION || b.tag == T_DURATION; }

// Where the left side has a method of its own, the result belongs to the caller.
#define ARITHMETIC(name, op, method) \
    static inline V name(V a, V b) { \
        if (a.tag == T_INT && b.tag == T_INT) return INT((int64_t)((uint64_t)a.i op (uint64_t)b.i)); \
        if (own_of(a)->method) return own_binary(own_of(a)->method, a, b); \
        if (is_timed(a, b)) return timed(a, #op[0], b); \
        if (!is_number(a)) not_a_number(a); \
        if (!is_number(b)) not_a_number(b); \
        if (a.tag == T_FLOAT || b.tag == T_FLOAT) return FLOAT(number(a) op number(b)); \
        return INT((int64_t)((uint64_t)a.i op (uint64_t)b.i)); \
    }
ARITHMETIC(plus, +, add)
ARITHMETIC(minus, -, sub)
ARITHMETIC(times, *, mul)

static inline int type_number(V v) {
    if (v.tag == T_STRUCT || v.tag == T_SUM || v.tag == T_CASE) return v.type;
    return v.tag == T_ARRAY || v.tag == T_RANGE ? type_of_array : v.tag == T_MAP ? type_of_map : -1;
}

static inline bool is_case(V v, int type, int at) {
    if (v.tag == T_SUM) return v.type == type && AS(Slots, v)->at == at;
    // A number counts as the case at that position.
    if (v.tag == T_INT) return v.i == at;
    return v.tag == T_CASE && v.type == type && v.i == at;
}

// The pattern before has made sure that the slot is there.
static inline V part(V v, int slot) { return AS(Slots, v)->slots[slot]; }

static inline bool is_absent(V v) { return v.tag == T_NONE || v.tag == T_ERROR; }

// The same for a shape without numbers, which never changes the value.
static inline void check_fit(V v, const char *shape, const char *name) {
    V wrong = NONE;
    int found = fit_of(v, shape, &wrong);
    if (found >= MISFITS) misfit(found, wrong, v, name);
}

static inline V fitted_float(V v, const char *name) {
    if (v.tag == T_FLOAT) return v;
    if (v.tag != T_INT) misfit(MISFITS, v, v, name);
    return FLOAT((double)v.i);
}

// Whole numbers that reach a place of fewer than 64 bits.
[[noreturn, gnu::cold]] LOCAL void not_within(int64_t n, const char *name);
#define WITHIN(name, kind) \
    static inline int64_t within_##name(int64_t n) { \
        if (n != (kind)n) not_within(n, #name); \
        return n; \
    }
WITHIN(i8, int8_t)
WITHIN(i16, int16_t)
WITHIN(i32, int32_t)
WITHIN(u8, uint8_t)
WITHIN(u16, uint16_t)
WITHIN(u32, uint32_t)

// Makes `place` the single holder of its list, and gives the position that `at` stands for.
LOCAL int64_t own_position(V *place, int64_t at);
LOCAL V bare_list(int layout, int64_t len, const void *items);

// An item of a list whose items are known to be of one kind. The list may still be laid out in another way.
// `name_spot` is where it lies in a list that has no other holder, and nowhere if it is a value with a tag.
#define ITEM_AT(name, kind, layout, box, bare) \
    static inline kind name##_at(V v, int64_t at) { \
        if (v.tag == T_ARRAY && v.b->type == layout && (uint64_t)at < (uint64_t)AS(Array, v)->len) return ITEMS(kind, AS(Array, v))[at]; \
        V found = item(v, INT(at)); \
        kind x = bare(found); \
        drop(found); \
        return x; \
    } \
    static inline void put_##name(V *place, int64_t at, kind x) { \
        if (place->tag == T_ARRAY && place->b->type == layout && place->b->count == 1 && (uint64_t)at < (uint64_t)AS(Array, *place)->len) \
            ITEMS(kind, AS(Array, *place))[at] = x; \
        else set_item(place, INT(at), box(x)); \
    } \
    static inline kind *name##_spot(V *place, int64_t at) { \
        if (place->tag != T_ARRAY || place->b->type != layout) return nullptr; \
        if (place->b->count != 1 || (uint64_t)at >= (uint64_t)AS(Array, *place)->len) at = own_position(place, at); \
        return &ITEMS(kind, AS(Array, *place))[at]; \
    } \
    static inline void push_##name(V *place, kind x) { \
        Array *a = AS(Array, *place); \
        if (place->tag == T_ARRAY && a->head.type == layout && a->head.count == 1 && a->len < a->room) ITEMS(kind, a)[a->len++] = x; \
        else push(place, box(x)); \
    }

// The texts of one ASCII character, which like constants never change and never go.
enum { LETTERS = 128 };
typedef union { Text text; char room[sizeof(Text) + 8]; } Letter;
SHARED Letter letter_texts[LETTERS];
#define LETTER(c) ((V){.tag = T_TEXT, .b = &letter_texts[c].text.head})

// A character of a text. One whose characters all have one byte is the quick one.
static inline V letter_at(V v, int64_t at) {
    const Text *t = AS(Text, v);
    if (v.tag != T_TEXT || (uint64_t)at >= (uint64_t)t->len || t->chars != t->len || t->bytes[at] < 0) return item(v, INT(at));
    return LETTER((unsigned char)t->bytes[at]);
}

static inline bool truth(V v) { return v.tag != T_NONE && (v.tag > T_INT || v.i != 0); }

ITEM_AT(int, int64_t, INT_ITEMS, INT, int_in)
ITEM_AT(float, double, FLOAT_ITEMS, FLOAT, float_in)
ITEM_AT(bool, bool, BOOL_ITEMS, BOOL, truth)

// Where the items are of a list that stays where it is for a while. Without tags of the right kind there are none, and
// every look at an item goes the long way. A list that is written has to have a single holder.
#define VIEW_OF(name, kind, layout) \
    static inline kind *name##_view(V v, bool is_written, int64_t *len) { \
        bool is_plain = v.tag == T_ARRAY && v.b->type == layout && (!is_written || v.b->count == 1); \
        *len = is_plain ? AS(Array, v)->len : 0; \
        return is_plain ? ITEMS(kind, AS(Array, v)) : nullptr; \
    } \
    [[gnu::always_inline]] static inline kind name##_seen(const kind *items, int64_t len, V v, int64_t at) { \
        return __builtin_expect((uint64_t)at < (uint64_t)len, true) ? items[at] : name##_at(v, at); \
    }
LOCAL V array_laid_out(int layout, int64_t len, int64_t room);

// The same for numbers that are stored as a `kind` and read as a `wide`. One that does not fit, which only code without
// types can bring, makes the list one of larger numbers.
#define SMALL_ITEM(name, kind, wide, layout, box, bare) \
    static inline wide name##_at(V v, int64_t at) { \
        if (v.tag == T_ARRAY && v.b->type == layout && (uint64_t)at < (uint64_t)AS(Array, v)->len) return ITEMS(kind, AS(Array, v))[at]; \
        V found = item(v, INT(at)); \
        wide x = bare(found); \
        drop(found); \
        return x; \
    } \
    static inline void put_##name(V *place, int64_t at, wide x) { \
        if (place->tag == T_ARRAY && place->b->type == layout && place->b->count == 1 && (uint64_t)at < (uint64_t)AS(Array, *place)->len && (wide)(kind)x == x) \
            ITEMS(kind, AS(Array, *place))[at] = (kind)x; \
        else set_item(place, INT(at), box(x)); \
    } \
    static inline void push_##name(V *place, wide x) { \
        Array *a = AS(Array, *place); \
        if (place->tag == T_ARRAY && a->head.type == layout && a->head.count == 1 && a->len < a->room && (wide)(kind)x == x) ITEMS(kind, a)[a->len++] = (kind)x; \
        else push_small(place, layout, box(x)); \
    } \
    static inline V name##_list(int64_t len, const kind *items) { return bare_list(layout, len, items); } \
    static inline V name##_row(wide value, int64_t count) { \
        int64_t len = count < 0 ? 0 : count; \
        V v = array_laid_out(layout, len, len); \
        kind *items = ITEMS(kind, AS(Array, v)); \
        for (int64_t i = 0; i < len; i++) items[i] = (kind)value; \
        return v; \
    } \
    static inline kind *name##_view(V v, bool is_written, int64_t *len) { \
        bool is_plain = v.tag == T_ARRAY && v.b->type == layout && (!is_written || v.b->count == 1); \
        *len = is_plain ? AS(Array, v)->len : 0; \
        return is_plain ? ITEMS(kind, AS(Array, v)) : nullptr; \
    } \
    [[gnu::always_inline]] static inline wide name##_seen(const kind *items, int64_t len, V v, int64_t at) { \
        return __builtin_expect((uint64_t)at < (uint64_t)len, true) ? items[at] : name##_at(v, at); \
    }

// Puts `x` at the end of a list, which is laid out in this way if it was empty.
LOCAL void push_small(V *place, int layout, V x);
SMALL_ITEM(i8, int8_t, int64_t, I8_ITEMS, INT, int_in)
SMALL_ITEM(i16, int16_t, int64_t, I16_ITEMS, INT, int_in)
SMALL_ITEM(i32, int32_t, int64_t, I32_ITEMS, INT, int_in)
SMALL_ITEM(u8, uint8_t, int64_t, U8_ITEMS, INT, int_in)
SMALL_ITEM(u16, uint16_t, int64_t, U16_ITEMS, INT, int_in)
SMALL_ITEM(u32, uint32_t, int64_t, U32_ITEMS, INT, int_in)
SMALL_ITEM(f32, float, double, F32_ITEMS, FLOAT, float_in)

// `[value; count]`
#define ROW_OF(name, kind, layout) \
    static inline V name##_row(kind value, int64_t count) { \
        int64_t len = count < 0 ? 0 : count; \
        V v = array_laid_out(layout, len, len); \
        kind *items = ITEMS(kind, AS(Array, v)); \
        for (int64_t i = 0; i < len; i++) items[i] = value; \
        return v; \
    }
ROW_OF(int, int64_t, INT_ITEMS)
ROW_OF(float, double, FLOAT_ITEMS)
ROW_OF(bool, bool, BOOL_ITEMS)
VIEW_OF(int, int64_t, INT_ITEMS)
VIEW_OF(float, double, FLOAT_ITEMS)
VIEW_OF(bool, bool, BOOL_ITEMS)

[[noreturn, gnu::cold]] LOCAL void outside(int64_t at, int64_t len);

// `at`, if there is an item there in a list of the length `len`.
[[gnu::always_inline]] static inline int64_t inside(int64_t at, int64_t len) {
    if (__builtin_expect((uint64_t)at >= (uint64_t)len, false)) outside(at, len);
    return at;
}

// Makes `place` the single holder of its list.
LOCAL void own_list(V *place);

// The same if the compiler does not see how long the list is: otherwise it knows more about each place than this tells.
#define IS_ROW(first, second, count, len) (!__builtin_constant_p(len) && is_row(first, second, count, len))

// Do the places `first`, `second` and so on, `count` of them, all lie in a list of the length `len`?
static inline bool is_row(int64_t first, int64_t second, __int128 count, int64_t len) {
    if (first < 0 || first >= len) return false;
    int64_t step = (int64_t)((uint64_t)second - (uint64_t)first);
    if (step > len || step < -len) return count == 1;
    __int128 last = first + step * (count - 1);
    return last >= 0 && last < len;
}

// An item that has a block, and that still belongs to the list.
static inline V item_in(V v, int64_t at) {
    if (v.tag != T_ARRAY || v.b->type != ANY_ITEMS || (uint64_t)at >= (uint64_t)AS(Array, v)->len) no_item(v, at);
    return AS(Array, v)->items[at];
}

// An item of any value. Data and lists of integers are the quick ones.
static inline V item_at(V v, int64_t at) {
    if (v.tag == T_BYTES && (uint64_t)at < (uint64_t)AS(Bytes, v)->len) return INT(AS(Bytes, v)->items[at]);
    if (v.tag == T_ARRAY && v.b->type == INT_ITEMS && (uint64_t)at < (uint64_t)AS(Array, v)->len) return INT(ITEMS(int64_t, AS(Array, v))[at]);
    return item(v, INT(at));
}

static inline void set_item_at(V *place, int64_t at, V value) {
    if (value.tag == T_INT && place->tag == T_BYTES && (uint64_t)value.i < 256 && place->b->count == 1 && (uint64_t)at < (uint64_t)AS(Bytes, *place)->len) AS(Bytes, *place)->items[at] = (unsigned char)value.i;
    else if (value.tag == T_INT && place->tag == T_ARRAY && place->b->type == INT_ITEMS && place->b->count == 1 && (uint64_t)at < (uint64_t)AS(Array, *place)->len) ITEMS(int64_t, AS(Array, *place))[at] = value.i;
    else set_item(place, INT(at), value);
}

static inline bool less(V a, V b) { return a.tag == T_INT && b.tag == T_INT ? a.i < b.i : order(a, b) == -1; }

static inline bool at_most(V a, V b) {
    if (a.tag == T_INT && b.tag == T_INT) return a.i <= b.i;
    int found = order(a, b);
    return found == -1 || found == 0;
}

static inline V *slot(V v, int type, int at) {
    if (v.tag != T_STRUCT || v.type != type) stop("expected %s, found %s", types[type].shape.name, kind_name(v));
    return &AS(Slots, v)->slots[at];
}

static inline V *slot_place(V *place, int type, int at) {
    slot(*place, type, at);
    return &own_slots(place)->slots[at];
}

// Where the number in a slot is, if it is one of this kind.
static inline int64_t *int_place(V *slot) { return slot->tag == T_INT ? &slot->i : nullptr; }

static inline double *float_place(V *slot) { return slot->tag == T_FLOAT ? &slot->f : nullptr; }
