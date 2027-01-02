// The host: functions that only the standard library calls. Their arguments belong to them. One that a caller leaves out
// is `none`.

// A number that may be missing.
static int64_t whole(V v) { return is_number(v) ? integer(v) : 0; }

// What the system gets as a name. One with a NUL in it is no name, and the system answers `EFAULT` for that.
[[gnu::noinline]] static const char *file_name(V path) {
    Text *t = as_text(path);
    return memchr(t->bytes, 0, (size_t)t->len) ? nullptr : t->bytes;
}

static int64_t clamped(int64_t n, int64_t low, int64_t high) { return n < low ? low : n > high ? high : n; }

// A time in milliseconds as nanoseconds.
static int64_t limit_of(V time) { return clamped(whole(time), 0, INT64_MAX / 2000000) * 1000000; }

static V done_or_fault(bool done) { return done ? BOOL(true) : fault("", errno); }

LOCAL V host_sys_arr_len(V a) {
    if (!is_list(a) && a.tag != T_MAP && a.tag != T_BYTES && a.tag != T_TEXT) no_method(a, "len");
    int64_t len = length(a);
    drop(a);
    return INT(len);
}

LOCAL V host_sys_arr_push(V a, V value) {
    push(&a, value);
    return a;
}

LOCAL V host_sys_arr_pop(V a) {
    list_out(&a);
    if (a.tag == T_BYTES && AS(Bytes, a)->len) {
        own_bytes(&a, 0)->len--;
        return a;
    }
    if (length(a) == 0) return a;
    drop(popped(&a));
    return a;
}

LOCAL V host_sys_arr_truncate(V a, V to) {
    list_out(&a);
    int64_t len = whole(to);
    if (len < 0) len = 0;
    if (length(a) <= len) return a;
    if (a.tag == T_BYTES) {
        own_bytes(&a, 0)->len = len;
        return a;
    }
    while (AS(Array, a)->len > len) drop(popped(&a));
    return a;
}

LOCAL V host_sys_arr_set(V a, V at, V value) {
    set_item(&a, at, value);
    return a;
}

LOCAL V host_sys_arr_new(V count, V value) {
    V v = repeated(value, count);
    drop(value);
    return v;
}

LOCAL V host_sys_arr_memset(V a, V count, V value) {
    list_out(&a);
    int64_t end = whole(count) < length(a) ? whole(count) : length(a);
    if (end > 0) set_item(&a, INT(0), INT(whole(value)));
    if (end > 0 && a.tag == T_ARRAY && a.b->type == U8_ITEMS) {
        Array *list = own_array(&a, 0);
        memset(list->items, ITEMS(uint8_t, list)[0], (size_t)end);
        return a;
    }
    if (end > 0 && a.tag == T_ARRAY && a.b->type == INT_ITEMS) {
        int64_t *items = ITEMS(int64_t, own_array(&a, 0)), with = whole(value);
        for (int64_t i = 1; i < end; i++) items[i] = with;
        return a;
    }
    for (int64_t i = 1; i < end; i++) set_item(&a, INT(i), INT(whole(value)));
    return a;
}

LOCAL V host___kind(V v) {
    static const char *const names[] = {"none", "bool", "i64", "f64", "enum", "duration", "str", "array", "map", "struct", "enum", "error", "range", "function", "channel", "task", "shared cell", "bytes"};
    V name = text_from(names[v.tag]);
    drop(v);
    return name;
}

// The upper half of the product of two numbers without signs.
LOCAL V host___high(V a, V b) { return INT(high_product(whole(a), whole(b))); }

// The fields of a record as a map; any other value stays.
LOCAL V host___map(V v) {
    if (v.tag != T_STRUCT) return v;
    const Shape *shape = shape_of(v);
    V all = map(0, nullptr);
    for (int i = 0; i < shape->len; i++) put_entry(&all, text_from(symbols[shape->fields[i]]), hold(AS(Slots, v)->slots[i]));
    drop(v);
    return all;
}

// Floats and the bits that they consist of.
LOCAL V host___bits(V x) { return INT(((union { double x; int64_t bits; }){.x = as_float(x).f}).bits); }
LOCAL V host___float(V bits) { return FLOAT(((union { int64_t bits; double x; }){.bits = whole(bits)}).x); }

// The number that a float of 32 bits shows: 1.1 for the one next to 1.1.
LOCAL V host___short_float(V bits) {
    float x = ((union { uint32_t bits; float x; }){.bits = (uint32_t)whole(bits)}).x;
    char digits[40];
    int precision = 5;
    do snprintf(digits, sizeof digits, "%.*g", precision, (double)x); while (isfinite(x) && strtof(digits, nullptr) != x && precision++ < 9);
    return FLOAT(strtod(digits, nullptr));
}

LOCAL V host_sys_map_has(V m, V at) {
    V key = NONE;
    bool found = m.tag == T_MAP ? key_text(at, &key) && entry_for(m, key) >= 0 : m.tag == T_STRUCT && slot_named(m, at) >= 0;
    drop(key);
    drop(m), drop(at);
    return BOOL(found);
}

LOCAL V host_sys_map_remove(V v, V key) {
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

LOCAL V host_sys_str_len(V v) {
    V text = display(v);
    int64_t len = characters(AS(Text, text));
    drop(text), drop(v);
    return INT(len);
}

LOCAL int64_t characters_in(V v) { return characters(as_text(v)); }

LOCAL int64_t byte_count(V v) { return as_text(v)->len; }

LOCAL int64_t byte_in(V v, int64_t at) {
    Text *t = as_text(v);
    return (uint64_t)at < (uint64_t)t->len ? (unsigned char)t->bytes[at] : -1;
}

LOCAL V host_sys_byte_len(V v) {
    int64_t len = as_text(v)->len;
    drop(v);
    return INT(len);
}

LOCAL V host_sys_byte_at(V v, V at) {
    int64_t byte = byte_in(v, whole(at));
    drop(v);
    return INT(byte);
}

LOCAL V host_sys_byte_slice(V v, V from, V to) {
    Text *t = as_text(v);
    int64_t lo = whole(from), hi = whole(to);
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
    // The first byte is looked for on its own as long as it leads somewhere.
    for (int tries = 0; tries < 8; tries++) {
        const char *found = memchr(hay + from, needle->bytes[0], (size_t)(len - from));
        if (!found || hay + len - found < needle->len) return -1;
        if (needle->len == 1 || memcmp(found + 1, needle->bytes + 1, (size_t)needle->len - 1) == 0) return found - hay;
        from = found - hay + 1;
    }
    const char *found = memmem(hay + from, (size_t)(len - from), needle->bytes, (size_t)needle->len);
    return found ? found - hay : -1;
}

LOCAL int64_t byte_place(V v, V needle, int64_t from) {
    Text *t = as_text(v);
    return find_bytes(t->bytes, from < 0 ? 0 : from, t->len, as_text(needle));
}

LOCAL int64_t byte_place_before(V v, V needle, int64_t from, int64_t limit) {
    Text *t = as_text(v);
    return find_bytes(t->bytes, from < 0 ? 0 : from, limit < t->len ? limit : t->len, as_text(needle));
}

LOCAL V host_sys_byte_find_limit(V v, V needle, V from, V limit) {
    int64_t at = byte_place_before(v, needle, whole(from), whole(limit));
    drop(v), drop(needle);
    return INT(at);
}

LOCAL V host_sys_byte_find(V v, V needle, V from) { return host_sys_byte_find_limit(v, needle, from, INT(INT64_MAX)); }

static bool has_at(Text *t, Text *part, int64_t at) {
    return part->len == 0 || at >= 0 && at <= t->len - part->len && memcmp(t->bytes + at, part->bytes, (size_t)part->len) == 0;
}

LOCAL bool has_bytes_at(V v, V needle, int64_t at) { return has_at(as_text(v), as_text(needle), at); }

LOCAL V host_sys_byte_match_at(V v, V needle, V at) {
    bool found = has_bytes_at(v, needle, whole(at));
    drop(v), drop(needle);
    return BOOL(found);
}

LOCAL V host_sys_str_match_at(V v, V needle, V at) {
    int64_t n = whole(at);
    Text *t = as_text(v), *part = as_text(needle);
    bool found = part->len == 0 || n >= 0 && n <= characters(t) && has_at(t, part, offset_of(t, n));
    drop(v), drop(needle);
    return BOOL(found);
}

LOCAL V host_sys_str_find(V v, V needle, V from) {
    int64_t n = whole(from);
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

LOCAL bool are_parts_equal(V a, int64_t alo, int64_t ahi, V b, int64_t blo, int64_t bhi) {
    Text *x = as_text(a), *y = as_text(b);
    int64_t n = ahi - alo, m = bhi - blo;
    return alo >= 0 && blo >= 0 && n >= 0 && n == m && alo + n <= x->len && blo + m <= y->len && memcmp(x->bytes + alo, y->bytes + blo, (size_t)n) == 0;
}

LOCAL bool is_part_equal(V v, int64_t lo, int64_t hi, V part) { return are_parts_equal(v, lo, hi, part, 0, as_text(part)->len); }

LOCAL V host_sys_byte_eq_ranges(V a, V alo, V ahi, V b, V blo, V bhi) {
    bool same = are_parts_equal(a, whole(alo), whole(ahi), b, whole(blo), whole(bhi));
    drop(a), drop(b);
    return BOOL(same);
}

LOCAL V host_sys_byte_eq_range(V v, V lo, V hi, V part) {
    bool same = is_part_equal(v, whole(lo), whole(hi), part);
    drop(v), drop(part);
    return BOOL(same);
}

static int encode(int64_t code, char *out) {
    if (code < 0 || code > 0x10FFFF || code >= 0xD800 && code <= 0xDFFF) return 0;
    if (code < 0x80) return out[0] = (char)code, 1;
    if (code < 0x800) return out[0] = (char)(0xC0 | code >> 6), out[1] = (char)(0x80 | (code & 63)), 2;
    if (code < 0x10000) return out[0] = (char)(0xE0 | code >> 12), out[1] = (char)(0x80 | (code >> 6 & 63)), out[2] = (char)(0x80 | (code & 63)), 3;
    out[0] = (char)(0xF0 | code >> 18), out[1] = (char)(0x80 | (code >> 12 & 63)), out[2] = (char)(0x80 | (code >> 6 & 63)), out[3] = (char)(0x80 | (code & 63));
    return 4;
}

LOCAL V host_sys_chr(V code) {
    char bytes[4];
    return text_of(bytes, encode(whole(code), bytes));
}

LOCAL V host_sys_str_push_ascii(V v, V code) {
    char bytes[4];
    as_text(v);
    add_bytes(&v, bytes, encode(whole(code) & 255, bytes));
    return v;
}

LOCAL V host_sys_str_push_i64(V v, V number) {
    char digits[24];
    as_text(v);
    digits[number_as_text(digits, whole(number))] = 0;
    add_c(&v, digits);
    return v;
}

// How many bytes the character has that begins here, or 0 if this is none. `bad` gets the number of
// bytes that one sign stands for then.
static int size_of_character(const unsigned char *at, int64_t left, int *bad) {
    unsigned char first = at[0];
    int size = first < 0x80 ? 1 : first < 0xC2 ? 0 : first < 0xE0 ? 2 : first < 0xF0 ? 3 : first < 0xF5 ? 4 : 0;
    *bad = 1;
    for (int i = 1; i < size; i++) {
        unsigned char low = 0x80, high = 0xBF;
        if (i == 1 && first == 0xE0) low = 0xA0;
        if (i == 1 && first == 0xED) high = 0x9F;
        if (i == 1 && first == 0xF0) low = 0x90;
        if (i == 1 && first == 0xF4) high = 0x8F;
        if (i >= left || at[i] < low || at[i] > high) return 0;
        *bad = i + 1;
    }
    return size;
}

// A sign stands for each part that is no text.
static V text_of_bytes(const unsigned char *bytes, int64_t len) {
    V text = text_with_room(0, len);
    for (int64_t i = 0; i < len;) {
        int64_t from = i;
        int bad = 0, size = 1;
        while (i < len && (size = size_of_character(bytes + i, len - i, &bad))) i += size;
        add_bytes(&text, (const char *)bytes + from, i - from);
        if (size) continue;
        add_c(&text, "\xEF\xBF\xBD");
        i += bad;
    }
    return text;
}

// The bytes of data, of a list of numbers, or of the text of anything else, as a text or as bytes.
static V payload(V v) {
    if (v.tag == T_TEXT || v.tag == T_BYTES) return v;
    if (!is_list(v)) return common_display(v);
    int64_t len = list_length(v);
    V bytes = bytes_with_room(len, len);
    unsigned char *to = AS(Bytes, bytes)->items;
    if (v.tag == T_ARRAY && v.b->type == U8_ITEMS) memcpy(to, AS(Array, v)->items, (size_t)len);
    else if (v.tag == T_ARRAY && v.b->type == INT_ITEMS) for (int64_t i = 0; i < len; i++) to[i] = (unsigned char)ITEMS(int64_t, AS(Array, v))[i];
    else for (int64_t i = 0; i < len; i++) to[i] = (unsigned char)whole(element(v, i));
    drop(v);
    return bytes;
}

static const unsigned char *bytes_in(V payload) {
    return payload.tag == T_TEXT ? (unsigned char *)AS(Text, payload)->bytes : AS(Bytes, payload)->items;
}

LOCAL V host_sys_str_to_bytes(V v) {
    V data = payload(v);
    int64_t len = length(data);
    V list = bare_list(U8_ITEMS, len, bytes_in(data));
    drop(data);
    return list;
}

LOCAL V host_sys_bytes_to_str(V v) {
    if (v.tag == T_TEXT) return v;
    V data = payload(v), text = text_of_bytes(bytes_in(data), length(data));
    drop(data);
    return text;
}

LOCAL V host_sys_hex_encode(V v) {
    static const char digits[] = "0123456789abcdef";
    V data = payload(v);
    int64_t len = length(data);
    V text = text_with_room(2 * len, 2 * len);
    for (int64_t i = 0; i < len; i++) {
        AS(Text, text)->bytes[2 * i] = digits[bytes_in(data)[i] >> 4];
        AS(Text, text)->bytes[2 * i + 1] = digits[bytes_in(data)[i] & 15];
    }
    drop(data);
    return text;
}

LOCAL V host_sys_hex_decode(V v) {
    V text = common_display(v);
    int64_t len = length(text);
    V data = bytes_with_room(len / 2, len / 2);
    bool is_hex = len % 2 == 0;
    for (int64_t i = 0; is_hex && i < len; i++) {
        unsigned char c = (unsigned char)AS(Text, text)->bytes[i], small = c | 0x20;
        int digit = c >= '0' && c <= '9' ? c - '0' : small >= 'a' && small <= 'f' ? small - 'a' + 10 : -1;
        unsigned char *place = &AS(Bytes, data)->items[i / 2];
        *place = (unsigned char)(i % 2 ? *place << 4 | digit : digit);
        is_hex = digit >= 0;
    }
    drop(text);
    if (is_hex) return data;
    drop(data);
    return problem("", "bad hex");
}

LOCAL V host_sys_bytes_new(V count) {
    int64_t len = clamped(whole(count), 0, 1 << 28);
    V data = bytes_with_room(len, len);
    memset(AS(Bytes, data)->items, 0, (size_t)len);
    return data;
}

LOCAL V host_sys_bytes_concat(V a, V b) {
    V data = payload(a), more = payload(b);
    int64_t len = length(data), extra = length(more);
    if (data.tag == T_TEXT) assign(&data, bytes_of(bytes_in(data), len));
    Bytes *own = own_bytes(&data, extra);
    memcpy(own->items + len, bytes_in(more), (size_t)extra);
    own->len += extra;
    drop(more);
    return data;
}

LOCAL V host_sys_bytes_find(V a, V b, V from) {
    V data = payload(a), needle = payload(b);
    int64_t start = clamped(whole(from), 0, INT64_MAX), len = length(data), size = length(needle);
    const unsigned char *found = size == 0 || start >= len ? nullptr : memmem(bytes_in(data) + start, (size_t)(len - start), bytes_in(needle), (size_t)size);
    int64_t at = found ? found - bytes_in(data) : -1;
    drop(data), drop(needle);
    return INT(at);
}

LOCAL V host_sys_bytes_slice(V v, V from, V to) {
    V data = payload(v);
    int64_t end = clamped(whole(to), 0, length(data)), start = clamped(whole(from), 0, end);
    V part = bytes_of(bytes_in(data) + start, end - start);
    drop(data);
    return part;
}

// What the processor can do is asked while the program runs, so that it also works on another one.
#if defined __x86_64__
#include <cpuid.h>
#include <immintrin.h>
#define HAS_CRYPTO 1
#define WITH_SHA [[gnu::target("sha,sse4.1")]]
#define WITH_AES [[gnu::target("aes,pclmul,sse4.1")]]

typedef struct { bool asked, sha, aes; } Abilities;

static const Abilities *abilities(void) {
    static Abilities own;
    unsigned a, b, c, d;
    if (own.asked) return &own;
    own.asked = true;
    if (!__get_cpuid(1, &a, &b, &c, &d) || !(c & bit_SSE4_1)) return &own;
    own.aes = (c & bit_AES) && (c & bit_PCLMUL);
    own.sha = __get_cpuid_count(7, 0, &a, &b, &c, &d) && (b & 1u << 29);
    return &own;
}
#endif

#ifdef HAS_CRYPTO

static const uint32_t SHA256_ROUNDS[64] = {
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
};

// The instructions want the words of the state as `abef` and `cdgh`.
WITH_SHA static void mix_blocks(uint32_t *state, const unsigned char *data, int64_t count) {
    const __m128i turn = _mm_set_epi64x(0x0c0d0e0f08090a0b, 0x0405060700010203);
    __m128i badc = _mm_shuffle_epi32(_mm_loadu_si128((__m128i *)state), 0xB1);
    __m128i hgfe = _mm_shuffle_epi32(_mm_loadu_si128((__m128i *)(state + 4)), 0x1B);
    __m128i abef = _mm_alignr_epi8(badc, hgfe, 8), cdgh = _mm_blend_epi16(hgfe, badc, 0xF0);
    for (; count > 0; count--, data += 64) {
        __m128i w[4], first = abef, second = cdgh;
#pragma GCC unroll 16
        for (int i = 0; i < 16; i++) {
            __m128i *now = &w[i & 3], before = w[(i + 3) & 3];
            if (i < 4) {
                *now = _mm_shuffle_epi8(_mm_loadu_si128((const __m128i *)(data + 16 * i)), turn);
            } else {
                __m128i sum = _mm_add_epi32(_mm_sha256msg1_epu32(*now, w[(i + 1) & 3]), _mm_alignr_epi8(before, w[(i + 2) & 3], 4));
                *now = _mm_sha256msg2_epu32(sum, before);
            }
            __m128i added = _mm_add_epi32(*now, _mm_loadu_si128((const __m128i *)(SHA256_ROUNDS + 4 * i)));
            cdgh = _mm_sha256rnds2_epu32(cdgh, abef, added);
            abef = _mm_sha256rnds2_epu32(abef, cdgh, _mm_shuffle_epi32(added, 0x0E));
        }
        abef = _mm_add_epi32(abef, first), cdgh = _mm_add_epi32(cdgh, second);
    }
    __m128i feba = _mm_shuffle_epi32(abef, 0x1B), dchg = _mm_shuffle_epi32(cdgh, 0xB1);
    _mm_storeu_si128((__m128i *)state, _mm_blend_epi16(feba, dchg, 0xF0));
    _mm_storeu_si128((__m128i *)(state + 4), _mm_alignr_epi8(dchg, feba, 8));
}

// The end of a message that began with `before` bytes: what is left, one bit, and the length in bits.
WITH_SHA static void mix_end(uint32_t *words, const unsigned char *data, int64_t len, int64_t before) {
    unsigned char end[128] = {0};
    int64_t left = len % 64, size = left + 9 > 64 ? 128 : 64;
    if (len >= 64) mix_blocks(words, data, len / 64);
    memcpy(end, data + len - left, (size_t)left);
    end[left] = 128;
    uint64_t bits = __builtin_bswap64((uint64_t)(before + len) * 8);
    memcpy(end + size - 8, &bits, 8);
    mix_blocks(words, end, size / 64);
}
#endif

#ifdef HAS_CRYPTO
// `powers` are those of the key for marks, the highest first.
typedef struct { __m128i rounds[15], powers[8]; int count; } GcmKey;

// Products of polynomials whose sum is not reduced yet.
typedef struct { __m128i low, middle, high; } WideSum;

WITH_AES static uint32_t replaced_bytes(uint32_t word) { return (uint32_t)_mm_cvtsi128_si32(_mm_aeskeygenassist_si128(_mm_set1_epi32((int)word), 0)); }

WITH_AES static __m128i hidden_block(const GcmKey *k, __m128i block) {
    block = _mm_xor_si128(block, k->rounds[0]);
    for (int i = 1; i < k->count; i++) block = _mm_aesenc_si128(block, k->rounds[i]);
    return _mm_aesenclast_si128(block, k->rounds[k->count]);
}

WITH_AES static __m128i bytes_turned(__m128i x) { return _mm_shuffle_epi8(x, _mm_set_epi64x(0x0001020304050607, 0x08090a0b0c0d0e0f)); }

WITH_AES static void add_product(WideSum *sum, __m128i a, __m128i b) {
    sum->low = _mm_xor_si128(sum->low, _mm_clmulepi64_si128(a, b, 0x00));
    sum->high = _mm_xor_si128(sum->high, _mm_clmulepi64_si128(a, b, 0x11));
    sum->middle = _mm_xor_si128(sum->middle, _mm_xor_si128(_mm_clmulepi64_si128(a, b, 0x01), _mm_clmulepi64_si128(a, b, 0x10)));
}

// The bits stand from the highest down, so a product is one bit too low.
WITH_AES static __m128i reduced(const WideSum *sum) {
    __m128i low = _mm_xor_si128(sum->low, _mm_slli_si128(sum->middle, 8)), high = _mm_xor_si128(sum->high, _mm_srli_si128(sum->middle, 8));
    __m128i over_low = _mm_srli_epi32(low, 31), over_high = _mm_srli_epi32(high, 31);
    low = _mm_or_si128(_mm_slli_epi32(low, 1), _mm_slli_si128(over_low, 4));
    high = _mm_or_si128(_mm_or_si128(_mm_slli_epi32(high, 1), _mm_slli_si128(over_high, 4)), _mm_srli_si128(over_low, 12));
    __m128i folded = _mm_xor_si128(_mm_xor_si128(_mm_slli_epi32(low, 31), _mm_slli_epi32(low, 30)), _mm_slli_epi32(low, 25));
    low = _mm_xor_si128(low, _mm_slli_si128(folded, 12));
    __m128i rest = _mm_xor_si128(_mm_xor_si128(_mm_srli_epi32(low, 1), _mm_srli_epi32(low, 2)), _mm_srli_epi32(low, 7));
    return _mm_xor_si128(high, _mm_xor_si128(low, _mm_xor_si128(rest, _mm_srli_si128(folded, 4))));
}

WITH_AES static __m128i one_product(__m128i a, __m128i b) {
    WideSum sum = {};
    add_product(&sum, a, b);
    return reduced(&sum);
}

WITH_AES static void set_key(GcmKey *k, const unsigned char *key, int size) {
    uint32_t words[60], more = 1;
    int first = size / 4, all = 4 * (first + 7);
    memcpy(words, key, (size_t)size);
    for (int i = first; i < all; i++) {
        uint32_t word = words[i - 1];
        if (i % first == 0) word = replaced_bytes(word >> 8 | word << 24) ^ more, more = more << 1 ^ (more >> 7) * 0x11B;
        else if (first == 8 && i % 8 == 4) word = replaced_bytes(word);
        words[i] = words[i - first] ^ word;
    }
    k->count = first + 6;
    memcpy(k->rounds, words, (size_t)all * 4);
    k->powers[7] = bytes_turned(hidden_block(k, _mm_setzero_si128()));
    for (int i = 6; i >= 0; i--) k->powers[i] = one_product(k->powers[i + 1], k->powers[7]);
    explicit_bzero(words, sizeof words);
}

WITH_AES static __m128i add_to_mark(const GcmKey *k, __m128i mark, const unsigned char *data, int64_t len) {
    while (len > 0) {
        unsigned char last[16] = {};
        int count = len >= 128 ? 8 : len >= 16 ? (int)(len / 16) : 1;
        WideSum sum = {};
        if (len < 16) memcpy(last, data, (size_t)len);
        for (int i = 0; i < count; i++) {
            __m128i block = bytes_turned(_mm_loadu_si128((const __m128i *)(len < 16 ? last : data + 16 * i)));
            add_product(&sum, i ? block : _mm_xor_si128(block, mark), k->powers[8 - count + i]);
        }
        mark = reduced(&sum);
        data += 16 * count, len -= 16 * count;
    }
    return mark;
}

WITH_AES static __m128i counted(__m128i start, uint32_t n) { return _mm_insert_epi32(start, (int)__builtin_bswap32(n), 3); }

WITH_AES static void cross(const GcmKey *k, __m128i start, const unsigned char *from, unsigned char *to, int64_t len) {
    uint32_t n = 2;
    for (; len >= 128; len -= 128, from += 128, to += 128) {
        __m128i blocks[8];
        for (int i = 0; i < 8; i++) blocks[i] = _mm_xor_si128(counted(start, n++), k->rounds[0]);
        for (int r = 1; r < k->count; r++) for (int i = 0; i < 8; i++) blocks[i] = _mm_aesenc_si128(blocks[i], k->rounds[r]);
        for (int i = 0; i < 8; i++) {
            __m128i block = _mm_aesenclast_si128(blocks[i], k->rounds[k->count]);
            _mm_storeu_si128((__m128i *)(to + 16 * i), _mm_xor_si128(block, _mm_loadu_si128((const __m128i *)(from + 16 * i))));
        }
    }
    while (len > 0) {
        unsigned char stream[16];
        int64_t part = len < 16 ? len : 16;
        _mm_storeu_si128((__m128i *)stream, hidden_block(k, counted(start, n++)));
        for (int64_t i = 0; i < part; i++) to[i] = from[i] ^ stream[i];
        len -= part, from += part, to += part;
    }
}

WITH_AES static V by_gcm(V key, V nonce, V extra, V data, bool opens) {
    int64_t len = length(data), size = opens ? len - 16 : len;
    if (size < 0) return BOOL(false);
    GcmKey k;
    unsigned char block[16] = {};
    memcpy(block, bytes_in(nonce), 12);
    __m128i start = _mm_loadu_si128((__m128i *)block);
    set_key(&k, bytes_in(key), (int)length(key));
    V result = bytes_with_room(0, size + 16);
    Bytes *out = AS(Bytes, result);
    if (!opens) cross(&k, start, bytes_in(data), out->items, size);
    __m128i mark = add_to_mark(&k, _mm_setzero_si128(), bytes_in(extra), length(extra));
    mark = add_to_mark(&k, mark, opens ? bytes_in(data) : out->items, size);
    mark = _mm_xor_si128(mark, _mm_set_epi64x(8 * length(extra), 8 * size));
    mark = _mm_xor_si128(bytes_turned(one_product(mark, k.powers[7])), hidden_block(&k, counted(start, 1)));
    if (!opens) {
        _mm_storeu_si128((__m128i *)(out->items + size), mark);
        out->len = size + 16;
    } else if (_mm_movemask_epi8(_mm_cmpeq_epi8(mark, _mm_loadu_si128((const __m128i *)(bytes_in(data) + size)))) == 0xFFFF) {
        cross(&k, start, bytes_in(data), out->items, size);
        out->len = size;
    } else {
        drop(result);
        result = BOOL(false);
    }
    explicit_bzero(&k, sizeof k);
    return result;
}
#endif

// AES-GCM with the instructions of the processor: what is sealed or opened, `false` for a wrong mark, and `none` where
// there are no such instructions.
LOCAL V host_gcm_by_processor(V key, V nonce, V extra, V v, V opens) {
    HELD V given_key = key, given_nonce = nonce, given_extra = extra, data = payload(v);
#ifdef HAS_CRYPTO
    if (abilities()->aes) return by_gcm(given_key, given_nonce, given_extra, data, truth(opens));
#endif
    return NONE;
}

// SHA-256 with the instructions of the processor: the state after `data`, the end of a message that began with `before`
// bytes. A list of sixteen numbers stands for one block, which is not the end. It gives `none` where there are no such
// instructions.
LOCAL V host_sha256_by_processor(V state, V data, V before) {
    V result = NONE;
#ifdef HAS_CRYPTO
    if (abilities()->sha) {
        uint32_t words[8];
        for (int i = 0; i < 8; i++) words[i] = (uint32_t)int_at(state, i);
        if (is_list(data)) {
            uint32_t block[16];
            for (int i = 0; i < 16; i++) block[i] = __builtin_bswap32((uint32_t)int_at(data, i));
            mix_blocks(words, (unsigned char *)block, 1);
        } else {
            mix_end(words, bytes_in(data), length(data), whole(before));
        }
        result = array_laid_out(INT_ITEMS, 8, 8);
        for (int i = 0; i < 8; i++) ITEMS(int64_t, AS(Array, result))[i] = words[i];
    }
#endif
    drop(state), drop(data);
    return result;
}

// The code for `data` by HMAC, with the states after the two blocks of the key.
LOCAL V host_mac_by_processor(V inner, V outer, V data) {
    V result = NONE;
#ifdef HAS_CRYPTO
    if (abilities()->sha) {
        uint32_t words[8], last[16] = {[8] = 0x80, [15] = __builtin_bswap32(768)};
        for (int i = 0; i < 8; i++) words[i] = (uint32_t)int_at(inner, i);
        mix_end(words, bytes_in(data), length(data), 64);
        for (int i = 0; i < 8; i++) last[i] = __builtin_bswap32(words[i]), words[i] = (uint32_t)int_at(outer, i);
        mix_blocks(words, (unsigned char *)last, 1);
        for (int i = 0; i < 8; i++) words[i] = __builtin_bswap32(words[i]);
        result = bytes_of((unsigned char *)words, 32);
    }
#endif
    drop(inner), drop(outer), drop(data);
    return result;
}

LOCAL V host_sys_io_bytes_to_array(V v) { return host_sys_str_to_bytes(v); }

LOCAL V host_sys_io_array_to_bytes(V v) {
    V data = payload(v);
    if (data.tag == T_TEXT) assign(&data, bytes_of(bytes_in(data), length(data)));
    return data;
}

LOCAL int64_t first_character(V v) {
    Text *t = as_text(v);
    unsigned char first = t->len ? (unsigned char)t->bytes[0] : 0;
    int more = first < 0xC0 ? 0 : first < 0xE0 ? 1 : first < 0xF0 ? 2 : 3;
    int64_t code = !t->len ? -1 : more == 0 ? first : first & 0x3F >> more;
    for (int i = 1; i <= more; i++) code = code << 6 | (t->bytes[i] & 63);
    return code;
}

LOCAL V host_sys_ord(V v) {
    int64_t code = first_character(v);
    drop(v);
    return INT(code);
}

LOCAL V host_sys_parse_float(V v) {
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

// The content of a file as bytes, or an error.
static V content_of(V path) {
    int file = open(file_name(path), O_RDONLY | O_CLOEXEC);
    drop(path);
    if (file < 0) return fault("", errno);
    struct stat info;
    V data = bytes_with_room(0, fstat(file, &info) == 0 && info.st_size > 0 ? info.st_size + 1 : 0);
    ssize_t got = 1;
    while (got > 0 || got < 0 && errno == EINTR) {
        Bytes *b = own_bytes(&data, AS(Bytes, data)->room > AS(Bytes, data)->len ? 1 : 1 << 16);
        got = read(file, b->items + b->len, (size_t)(b->room - b->len));
        if (got > 0) b->len += got;
    }
    int why = errno;
    close(file);
    if (got == 0) return data;
    drop(data);
    return fault("", why);
}

LOCAL V host_sys_read_bytes(V path) { return content_of(path); }

LOCAL V host_sys_read_str(V path) {
    V data = content_of(path);
    if (data.tag != T_BYTES) return data;
    Bytes *b = AS(Bytes, data);
    V text = is_utf8(b->items, b->len) ? text_of((char *)b->items, b->len) : problem("", "stream did not contain valid UTF-8");
    drop(data);
    return text;
}

// Puts `data` into a file that is opened with these flags. With `is_kept` it is on the disk afterwards.
static V put_into(V path, V data, int flags, int mode, bool is_kept) {
    int file = open(file_name(path), O_WRONLY | O_CREAT | O_CLOEXEC | flags, mode);
    bool done = file >= 0 && write_all(file, (char *)bytes_in(data), length(data)) && (!is_kept || fsync(file) == 0);
    V result = done_or_fault(done);
    if (file >= 0) close(file);
    drop(path), drop(data);
    return result;
}

LOCAL V host_sys_write_str(V path, V text) { return put_into(path, common_display(text), O_TRUNC, 0666, false); }
LOCAL V host_sys_write_bytes(V path, V data) { return put_into(path, payload(data), O_TRUNC, 0666, false); }
LOCAL V host_sys_append_bytes(V path, V data) { return put_into(path, payload(data), O_APPEND, 0666, false); }

// Only the owner of a new `private` file can read it, and the text is on the disk before this returns.
LOCAL V host_sys_append_str(V path, V text, V private) {
    return put_into(path, common_display(text), O_APPEND, truth(private) ? 0600 : 0666, truth(private));
}

// What the system knows about a file; the path goes. `errno` says why it is not there.
static bool look_up(V path, struct stat *info) {
    const char *name = file_name(path);
    bool found = name && stat(name, info) == 0;
    int why = name ? errno : EFAULT;
    drop(path);
    errno = why;
    return found;
}

LOCAL V host_sys_exists(V path) {
    struct stat info;
    return BOOL(look_up(path, &info));
}

LOCAL V host_sys_is_dir(V path) {
    struct stat info;
    return BOOL(look_up(path, &info) && S_ISDIR(info.st_mode));
}

LOCAL V host_sys_is_file(V path) {
    struct stat info;
    return BOOL(look_up(path, &info) && S_ISREG(info.st_mode));
}

LOCAL V host_sys_is_link(V path) {
    struct stat info;
    bool found = lstat(file_name(path), &info) == 0 && S_ISLNK(info.st_mode);
    drop(path);
    return BOOL(found);
}

LOCAL V host_sys_file_size(V path) {
    struct stat info;
    return look_up(path, &info) ? INT(info.st_size) : fault("", errno);
}

LOCAL V host_sys_mtime_unix(V path) {
    struct stat info;
    return look_up(path, &info) ? INT(info.st_mtime < 0 ? 0 : info.st_mtime) : fault("", errno);
}

// `id` tells a file from every other one, however its path is written.
LOCAL V host_sys_metadata(V path) {
    struct stat info;
    char id[512];
    const char *name = file_name(path);
    int why = !name ? EFAULT : stat(name, &info) ? errno : 0;
    if (!why) identify(name, &info, id, sizeof id);
    drop(path);
    if (why) return fault("", why);
    return map(4, (V[]){text_from("len"), INT(info.st_size), text_from("is_file"), BOOL(S_ISREG(info.st_mode)), text_from("is_dir"), BOOL(S_ISDIR(info.st_mode)), text_from("id"), text_from(id)});
}

static V copied_file(int from, int to) {
    static char bytes[1 << 16];
    int64_t count = 0;
    for (;;) {
        ssize_t got = read(from, bytes, sizeof bytes);
        if (got < 0 && errno == EINTR) continue;
        if (got < 0 || !write_all(to, bytes, got)) return fault("", errno);
        if (got == 0) return INT(count);
        count += got;
    }
}

LOCAL V host_sys_copy_file(V from, V to) {
    struct stat info, other;
    int source = open(file_name(from), O_RDONLY | O_CLOEXEC);
    V result;
    if (source < 0 || fstat(source, &info)) {
        result = fault("", errno);
    } else if (stat(file_name(to), &other) == 0 && is_same_file(source, &info, file_name(to), &other)) {
        // Opening the target would empty it.
        result = problem("", "source and target are the same file");
    } else if (!S_ISREG(info.st_mode)) {
        result = problem("", "the source path is neither a regular file nor a symlink to a regular file");
    } else {
        int target = open(file_name(to), O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, info.st_mode & 07777);
        if (target >= 0 && fstat(target, &other) == 0 && S_ISREG(other.st_mode)) fchmod(target, info.st_mode & 07777);
        result = target < 0 ? fault("", errno) : copied_file(source, target);
        if (target >= 0) close(target);
    }
    if (source >= 0) close(source);
    drop(from), drop(to);
    return result;
}

LOCAL V host_sys_temp_dir(void) {
#ifdef _WIN32
    const char *where = getenv("TEMP");
    if (!where) where = getenv("TMP");
#else
    const char *where = getenv("TMPDIR");
#endif
    return text_from(where ? where : "/tmp");
}

LOCAL V host_sys_cwd(void) {
    char *where = getcwd(nullptr, 0);
    V path = where ? text_from(where) : fault("", errno);
    (free)(where);
    return path;
}

LOCAL V host_sys_chdir(V path) {
    V result = done_or_fault(chdir(file_name(path)) == 0);
    drop(path);
    return result;
}

LOCAL V host___is_err(V v) {
    bool is_error = v.tag == T_ERROR;
    drop(v);
    return BOOL(is_error);
}

LOCAL V host___err_text(V v) {
    if (v.tag == T_TEXT) return v;
    V text = v.tag == T_ERROR ? hold(AS(Error, v)->message) : text_from("");
    drop(v);
    return text;
}

LOCAL V host_sys_list_dir(V path) {
    const char *name = file_name(path);
    DIR *dir = name ? opendir(name) : (errno = EFAULT, nullptr);
    drop(path);
    if (dir == nullptr) return fault("", errno);
    V names = array_with_room(0, 0);
    for (struct dirent *entry; (entry = readdir(dir)) != nullptr;) {
        if (strcmp(entry->d_name, ".") != 0 && strcmp(entry->d_name, "..") != 0) push(&names, text_from(entry->d_name));
    }
    closedir(dir);
    return names;
}

LOCAL V host_sys_watch_dir_snapshot(V path) {
    V names = host_sys_list_dir(hold(path)), all = array(0, nullptr);
    for (int64_t i = 0; names.tag == T_ARRAY && i < length(names); i++) {
        V name = hold(AS(Array, names)->items[i]), whole_path = hold(path);
        add_c(&whole_path, "/");
        append(&whole_path, name);
        bool is_dir = host_sys_is_dir(whole_path).i;
        push(&all, map(2, (V[]){text_from("name"), hold(name), text_from("kind"), text_from(is_dir ? "dir" : "file")}));
    }
    drop(path);
    if (names.tag != T_ARRAY) return drop(all), names;
    drop(names);
    return all;
}

LOCAL V host_sys_mkdir(V path) {
    V result = done_or_fault(mkdir(file_name(path), 0777) == 0);
    drop(path);
    return result;
}

static bool parts_a_path(char c) {
#ifdef _WIN32
    if (c == '\\') return true;
#endif
    return c == '/';
}

// Makes `path` and what is missing before it, and gives 0 or the `errno`. It begins at the end: of `C:` and of the name
// of a server, nobody can say whether they are there.
static int make_all(char *path) {
    size_t n = strlen(path);
    while (n > 1 && parts_a_path(path[n - 1])) path[--n] = 0;
    if (n == 0 || mkdir(path, 0777) == 0) return 0;
    int why = errno;
    struct stat info;
    if (stat(path, &info) == 0 && S_ISDIR(info.st_mode)) return 0;
    while (n > 0 && !parts_a_path(path[n - 1])) n--;
    if (why != ENOENT || n == 0) return why;
    while (n > 1 && parts_a_path(path[n - 1])) n--;
    char next = path[n];
    path[n] = 0;
    int before = make_all(path);
    path[n] = next;
    if (before) return before;
    // Another program may have been faster.
    return mkdir(path, 0777) == 0 || errno == EEXIST ? 0 : errno;
}

LOCAL V host_sys_mkdir_all(V path) {
    const char *given = file_name(path);
    int why = EFAULT;
    if (given) {
        size_t size = strlen(given) + 1;
        char *name = memcpy(room_for(nullptr, size), given, size);
        why = make_all(name);
        free(name);
    }
    drop(path);
    return why ? fault("", why) : BOOL(true);
}

static int remove_one(const char *path, const struct stat *, int, struct FTW *) { return remove(path); }

// A directory goes with all that is in it.
LOCAL V host_sys_remove(V path) {
    struct stat info;
    const char *name = file_name(path);
    bool is_dir = stat(name, &info) == 0 && S_ISDIR(info.st_mode);
    V result = done_or_fault((is_dir ? nftw(name, remove_one, 32, FTW_DEPTH | FTW_PHYS) : unlink(name)) == 0);
    drop(path);
    return result;
}

LOCAL V host_sys_rename(V from, V to) {
    V result = done_or_fault(rename(file_name(from), file_name(to)) == 0);
    drop(from), drop(to);
    return result;
}

LOCAL V host_sys_args(void) { return hold(arguments); }

#define ONE_NUMBER(name, function) \
    LOCAL V host_sys_##name(V v) { need_number(v); return FLOAT(function(number(v))); }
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

// The remainder that is not less than 0.
LOCAL double remainder_from_0(double x, double y) {
    double left = fmod(x, y);
    return left < 0 ? left + fabs(y) : left;
}

#define TWO_NUMBERS(name, function) \
    LOCAL V host_sys_##name(V a, V b) { \
        need_number(a); \
        need_number(b); \
        return FLOAT(function(number(a), number(b))); \
    }
TWO_NUMBERS(atan2, atan2)
TWO_NUMBERS(fmod, remainder_from_0)
TWO_NUMBERS(pow, pow)
TWO_NUMBERS(hypot, hypot)

LOCAL V host_sys_to_int(V v) {
    need_number(v);
    return INT(v.tag == T_FLOAT ? nearest_integer(v.f) : v.i);
}

LOCAL V host_sys_unix_ns(void) {
    struct timespec time;
    clock_gettime(CLOCK_REALTIME, &time);
    return INT((int64_t)time.tv_sec * 1000000000 + time.tv_nsec);
}

// Counts from its first use.
LOCAL V host_sys_mono_ns(void) {
    static int64_t start;
    int64_t time = clock_now();
    if (!start) start = time;
    return INT(time - start);
}

static V slept(int64_t time) {
    sleep_until(time_after(time));
    rest();
    return BOOL(true);
}

LOCAL V host_sys_sleep_ms(V time) { return slept(limit_of(time)); }
LOCAL V host_sys_sleep_ns(V time) { return slept(whole(time) < 0 ? 0 : whole(time)); }

LOCAL V host_sys_rand_bytes(V count) {
    int64_t len = clamped(whole(count), 0, 1 << 20);
    V data = bytes_with_room(len, len);
    for (int64_t at = 0; at < len; at += 256) {
        if (getentropy(AS(Bytes, data)->items + at, (size_t)(len - at < 256 ? len - at : 256)) == 0) continue;
        drop(data);
        return problem("", "csprng: OS entropy unavailable");
    }
    return data;
}

LOCAL V host_sys_pid(void) { return INT(getpid()); }

LOCAL V host_sys_os_name(void) {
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

LOCAL V host_sys_arch_name(void) {
#if defined(__aarch64__)
    return text_from("aarch64");
#else
    return text_from("x86_64");
#endif
}

LOCAL V host_sys_env_get(V name) {
    const char *value = getenv(as_text(name)->bytes);
    drop(name);
    return value ? text_from(value) : NONE;
}

LOCAL V host_sys_env_set(V name, V value) {
    Text *n = as_text(name), *v = as_text(value);
    bool is_name = n->len && !memchr(n->bytes, '=', (size_t)n->len) && file_name(name) && file_name(value);
    if (is_name) {
        setenv(n->bytes, v->bytes, 1);
        drop(name), drop(value);
        return BOOL(true);
    }
    V message = common_debug(name);
    add_c(&message, " cannot be an environment variable");
    drop(value);
    return failure(message);
}

LOCAL V host_sys_env_all(void) {
    V all = map(0, nullptr);
    for (char **at = environ; *at; at++) {
        const char *sign = strchr(*at, '=');
        if (sign) set_item(&all, text_of_bytes((unsigned char *)*at, sign - *at), text_of_bytes((unsigned char *)sign + 1, (int64_t)strlen(sign + 1)));
    }
    return all;
}

LOCAL V host_sys_cpu_count(void) {
#ifdef __linux__
    cpu_set_t those;
    if (sched_getaffinity(0, sizeof those, &those) == 0) return INT(CPU_COUNT(&those));
#endif
    return INT(sysconf(_SC_NPROCESSORS_ONLN));
}

[[noreturn]] LOCAL V host_sys_exit(V code) {
    send_printed();
    exit((int)whole(code));
}
