// The host: memory at an address, mapped files and functions of C libraries. The addresses come from C or from the
// program; nothing here can tell whether one is right.

#ifndef _WIN32
#include <dlfcn.h>
#endif
#include <pthread.h>

// No system puts anything below this, and 0 is what C answers for nothing.
#define FIRST_ADDRESS ((uint64_t)4096)
// The longest single copy.
#define LONGEST ((int64_t)1 << 32)

// An error whose text is made as `printf` makes it.
[[gnu::format(printf, 1, 2)]] static V told(const char *format, ...) {
    char text[1024];
    va_list parts;
    va_start(parts, format);
    vsnprintf(text, sizeof text, format, parts);
    va_end(parts);
    return problem("", text);
}

// Whether `size` bytes at `address` can be memory; if not, `why` says so.
static bool can_be_at(uint64_t address, int64_t size, V *why) {
    if (address < FIRST_ADDRESS) *why = told("mem: 0x%llx is no address", (unsigned long long)address);
    else if (address + (uint64_t)size < address) *why = told("mem: %lld bytes at 0x%llx pass the end of the memory", (long long)size, (unsigned long long)address);
    else return true;
    return false;
}

static bool is_length(int64_t n, V *why) {
    bool fits = n >= 0 && n <= LONGEST;
    if (!fits) *why = told("mem: %lld is no length", (long long)n);
    return fits;
}

// --- numbers in memory ---

typedef enum { M_I8, M_U8, M_I16, M_U16, M_I32, M_U32, M_I64, M_U64, M_F32, M_F64, M_NONE } NumberKind;

// Finds out what `name` means, and whether such a number can be at `address`. A device answers only to an access of
// the right width, which has to be a multiple of it.
static NumberKind number_at(uint64_t address, V name, V *why) {
    static const char *const names[] = {"i8", "u8", "i16", "u16", "i32", "u32", "i64", "u64", "f32", "f64"};
    static const unsigned char sizes[] = {1, 1, 2, 2, 4, 4, 8, 8, 4, 8};
    int kind = 0;
    while (kind < M_NONE && strcmp(names[kind], as_text(name)->bytes) != 0) kind++;
    if (kind == M_NONE) *why = told("mem: `%s` is no kind of number", as_text(name)->bytes);
    else if (!can_be_at(address, sizes[kind], why)) kind = M_NONE;
    else if (address % sizes[kind]) *why = told("mem: 0x%llx is not a multiple of %d", (unsigned long long)address, sizes[kind]), kind = M_NONE;
    drop(name);
    return kind;
}

LOCAL V host_sys_mem_load(V address, V name) {
    uint64_t at = (uint64_t)whole(address);
    V why;
    switch (number_at(at, name, &why)) {
    case M_I8: return INT(*(volatile int8_t *)at);
    case M_U8: return INT(*(volatile uint8_t *)at);
    case M_I16: return INT(*(volatile int16_t *)at);
    case M_U16: return INT(*(volatile uint16_t *)at);
    case M_I32: return INT(*(volatile int32_t *)at);
    case M_U32: return INT(*(volatile uint32_t *)at);
    case M_I64: case M_U64: return INT(*(volatile int64_t *)at);
    case M_F32: return FLOAT(*(volatile float *)at);
    case M_F64: return FLOAT(*(volatile double *)at);
    default: return why;
    }
}

LOCAL V host_sys_mem_store(V address, V name, V value) {
    uint64_t at = (uint64_t)whole(address);
    int64_t n = whole(value);
    double x = is_number(value) ? number(value) : 0;
    V why;
    NumberKind kind = number_at(at, name, &why);
    drop(value);
    switch (kind) {
    case M_I8: case M_U8: *(volatile uint8_t *)at = (uint8_t)n; break;
    case M_I16: case M_U16: *(volatile uint16_t *)at = (uint16_t)n; break;
    case M_I32: case M_U32: *(volatile uint32_t *)at = (uint32_t)n; break;
    case M_I64: case M_U64: *(volatile int64_t *)at = n; break;
    case M_F32: *(volatile float *)at = (float)x; break;
    case M_F64: *(volatile double *)at = x; break;
    default: return why;
    }
    return BOOL(true);
}

LOCAL V host_sys_mem_read(V address, V count) {
    uint64_t at = (uint64_t)whole(address);
    int64_t n = whole(count);
    V why;
    return is_length(n, &why) && can_be_at(at, n, &why) ? bytes_of((const unsigned char *)at, n) : why;
}

LOCAL V host_sys_mem_write(V address, V v) {
    uint64_t at = (uint64_t)whole(address);
    V data = payload(v), done = BOOL(true);
    if (can_be_at(at, length(data), &done)) memcpy((void *)at, bytes_in(data), (size_t)length(data));
    drop(data);
    return done;
}

LOCAL V host_sys_mem_text(V address) {
    uint64_t at = (uint64_t)whole(address);
    V why;
    return can_be_at(at, 1, &why) ? text_of_bytes((const unsigned char *)at, (int64_t)strnlen((const char *)at, (size_t)LONGEST)) : why;
}

// The blocks that programs own, by their address; a place is empty if nothing is at 0.
static void **memory;
static int64_t memory_count, memory_room;

static int64_t place_of_memory(const void *at) {
    int64_t place = (int64_t)((uintptr_t)at / 16 * 0x9e3779b97f4a7c15u >> 20) & (memory_room - 1);
    while (memory[place] && memory[place] != at) place = (place + 1) & (memory_room - 1);
    return place;
}

static void place_memory(void **old, int64_t old_room) {
    memory = room_for(nullptr, (size_t)memory_room * sizeof(void *));
    memset(memory, 0, (size_t)memory_room * sizeof(void *));
    for (int64_t i = 0; i < old_room; i++) if (old[i]) memory[place_of_memory(old[i])] = old[i];
    free(old);
}

LOCAL V host_sys_mem_new(V size) {
    int64_t n = whole(size);
    V why;
    if (!is_length(n, &why)) return why;
    // Blocks have the alignment that C expects of any memory.
    void *block = calloc((size_t)(n ? (n + 15) / 16 : 1), 16);
    if (!block) return told("mem: %lld bytes are too many", (long long)n);
    if (++memory_count * 2 > memory_room) {
        int64_t old_room = memory_room;
        memory_room = old_room ? old_room * 2 : 64;
        place_memory(memory, old_room);
    }
    memory[place_of_memory(block)] = block;
    return INT((int64_t)(uintptr_t)block);
}

LOCAL V host_sys_mem_free(V address) {
    void *at = (void *)(uintptr_t)whole(address);
    if (!at || !memory_count) return BOOL(false);
    int64_t place = place_of_memory(at);
    if (!memory[place]) return BOOL(false);
    free(at);
    memory_count--;
    // Those behind it move up, so that a search still finds them.
    for (int64_t next = place;;) {
        memory[place] = nullptr;
        void *moved;
        do {
            next = (next + 1) & (memory_room - 1);
            moved = memory[next];
            if (!moved) return BOOL(true);
        } while (place_of_memory(moved) == next);
        memory[place_of_memory(moved)] = moved;
        place = next;
    }
}

// --- mapped files ---

enum { MAY_READ = 1, MAY_WRITE = 2, MAY_RUN = 4 };

typedef struct { unsigned char *at; int64_t size, rights; bool is_open; } Mapping;

// By number; the first one is 1.
static Mapping *mappings;
static int64_t mapping_count, mapping_room;

static Mapping *mapping_of(V id) {
    int64_t at = whole(id) - 1;
    return at >= 0 && at < mapping_count && mappings[at].is_open ? &mappings[at] : nullptr;
}

static V no_mapping(void) { return problem("", "mmap: region is unmapped"); }

// `file` is closed here, and -1 stands for memory of its own.
static V mapped(const char *what, int file, int64_t size, int64_t rights, bool is_shared) {
    void *at = nullptr;
    if (size > 0) {
        int access = (rights & MAY_READ ? PROT_READ : 0) | (rights & MAY_WRITE ? PROT_WRITE : 0) | (rights & MAY_RUN ? PROT_EXEC : 0);
        at = mmap(nullptr, (size_t)size, access, (is_shared ? MAP_SHARED : MAP_PRIVATE) | (file < 0 ? MAP_ANONYMOUS : 0), file, 0);
    }
    int why = errno;
    if (file >= 0) close(file);
    if (at == MAP_FAILED) return fault(what, why);
    if (mapping_count == mapping_room) mappings = room_for(mappings, (size_t)(mapping_room = mapping_room ? mapping_room * 2 : 16) * sizeof(Mapping));
    mappings[mapping_count++] = (Mapping){at, size, rights, true};
    return array(2, (V[]){INT(mapping_count), INT(size)});
}

// `mmap: cannot map NAME`; `name` belongs to it.
static V about_mapping(V name) {
    V about = text_from("mmap: cannot map ");
    add_bytes(&about, as_text(name)->bytes, as_text(name)->len);
    drop(name);
    return about;
}

LOCAL V host_sys_mmap_anon(V size, V rights, V is_shared) {
    int64_t n = whole(size);
    if (n < 0) return told("mmap: %lld is no size", (long long)n);
    return mapped("mmap: cannot map memory", -1, n, whole(rights), truth(is_shared));
}

LOCAL V host_sys_mmap_file(V path, V rights, V is_shared) {
    const char *name = file_name(path);
    int64_t allowed = whole(rights);
    int file = open(name, (truth(is_shared) && allowed & MAY_WRITE ? O_RDWR : O_RDONLY) | O_CLOEXEC);
    struct stat about;
    bool is_there = file >= 0 && fstat(file, &about) == 0;
    int why = errno;
    V what = about_mapping(path);
    V made = is_there ? mapped(as_text(what)->bytes, file, about.st_size, allowed, truth(is_shared)) : fault(as_text(what)->bytes, why);
    drop(what);
    return made;
}

LOCAL V host_sys_mmap_named(V path, V size, V rights) {
    int64_t n = whole(size);
    const char *name = file_name(path);
    if (n < 0) {
        drop(path);
        return told("mmap: %lld is no size", (long long)n);
    }
    int file = name ? shm_open(name, O_RDWR | O_CREAT | O_CLOEXEC, 0600) : (errno = EFAULT, -1);
    struct stat about;
    // Some systems set the size of such memory only once.
    bool is_there = file >= 0 && fstat(file, &about) == 0 && (about.st_size >= n || ftruncate(file, n) == 0);
    int why = errno;
    V what = about_mapping(path);
    if (!is_there && file >= 0) close(file);
    V made = is_there ? mapped(as_text(what)->bytes, file, n, whole(rights), true) : fault(as_text(what)->bytes, why);
    drop(what);
    return made;
}

LOCAL V host_sys_mmap_forget(V path) {
    const char *name = file_name(path);
    bool done = name ? shm_unlink(name) == 0 : (errno = EFAULT, false);
    int why = errno;
    drop(path);
    return done ? BOOL(true) : fault("mmap", why);
}

// Whether `n` bytes from `from` on are inside, and may be used in this way.
static bool is_inside(const Mapping *m, int64_t right, int64_t from, int64_t n, V *why) {
    bool reads = right == MAY_READ;
    if (!(m->rights & right)) *why = problem("", reads ? "mmap: region is not readable" : "mmap: region is not writable");
    else if (n < 0 || from < 0 || from > m->size || n > m->size - from) *why = problem("", reads ? "mmap: read out of range" : "mmap: write out of range");
    else return true;
    return false;
}

LOCAL V host_sys_mmap_read(V id, V from, V count) {
    Mapping *m = mapping_of(id);
    V why;
    if (whole(count) < 0) return problem("", "mmap: read out of range");
    if (!m) return no_mapping();
    return is_inside(m, MAY_READ, whole(from), whole(count), &why) ? bytes_of(m->at + whole(from), whole(count)) : why;
}

LOCAL V host_sys_mmap_write(V id, V from, V v) {
    Mapping *m = mapping_of(id);
    V data = payload(v), done = INT(length(data));
    if (!m) done = no_mapping();
    else if (is_inside(m, MAY_WRITE, whole(from), length(data), &done) && length(data)) memcpy(m->at + whole(from), bytes_in(data), (size_t)length(data));
    drop(data);
    return done;
}

LOCAL V host_sys_mmap_address(V id) {
    Mapping *m = mapping_of(id);
    return m ? INT((int64_t)(uintptr_t)m->at) : no_mapping();
}

LOCAL V host_sys_mmap_sync(V id) {
    Mapping *m = mapping_of(id);
    if (!m) return no_mapping();
    return m->size && msync(m->at, (size_t)m->size, MS_SYNC) != 0 ? fault("mmap: sync failed", errno) : BOOL(true);
}

LOCAL V host_sys_mmap_close(V id) {
    Mapping *m = mapping_of(id);
    if (!m) return BOOL(false);
    if (m->size) munmap(m->at, (size_t)m->size);
    *m = (Mapping){};
    return BOOL(true);
}

// --- C libraries ---

// By number; the first one is 1. Calls that are under way have numbers of their own.
static void **libraries;
static int64_t library_count, library_room;

static void **library_of(V id) {
    int64_t at = whole(id) - 1;
    return at >= 0 && at < library_count && libraries[at] ? &libraries[at] : nullptr;
}

static const char *why_not_loaded(void) {
    const char *why = dlerror();
    return why ? why : "the system gives no reason";
}

LOCAL V host_sys_ffi_open(V name) {
    const char *path = file_name(name);
    void *library = path ? dlopen(*path ? path : nullptr, RTLD_NOW | RTLD_LOCAL) : nullptr;
    if (!library) {
        V about = text_from("ffi: cannot open ");
        show(&about, name, true, 0);
        V why = problem(as_text(about)->bytes, path ? why_not_loaded() : "the name has a NUL in it");
        drop(about), drop(name);
        return why;
    }
    drop(name);
    if (library_count == library_room) libraries = room_for(libraries, (size_t)(library_room = library_room ? library_room * 2 : 16) * sizeof(void *));
    libraries[library_count++] = library;
    return INT(library_count);
}

LOCAL V host_sys_ffi_symbol(V id, V name) {
    void **library = library_of(id);
    const char *symbol = file_name(name);
    void *at = library && symbol ? dlsym(*library, symbol) : nullptr;
    V found = at ? INT((int64_t)(uintptr_t)at)
        : !library ? problem("", "ffi: the library is closed")
        : told("ffi: there is no `%s`: %s", as_text(name)->bytes, symbol ? why_not_loaded() : "the name has a NUL in it");
    drop(name);
    return found;
}

LOCAL V host_sys_ffi_close(V id) {
    void **library = library_of(id);
    if (!library) return BOOL(false);
    dlclose(*library);
    *library = nullptr;
    return BOOL(true);
}

// --- calls of C ---
//
// A function is called as one that takes every register for arguments and 16 more words. That is right for each
// function: an integer or an address takes a whole integer register, a floating point number a whole one of its own,
// what is left a word of the stack, and nobody looks at those that are too many.
//
// On Windows the first four arguments take a register by their place, an integer one or one for floating point numbers.
// A function with `...` gets them in both, so every function is called as one of these.

#if defined _WIN32 && defined __x86_64__
#define BY_PLACE 1
#endif

#if defined BY_PLACE
#define INTEGERS 4
#elif defined __aarch64__
#define INTEGERS 8
#define INTEGER_TYPES int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t
#define INTEGER_NAMES int64_t n0, int64_t n1, int64_t n2, int64_t n3, int64_t n4, int64_t n5, int64_t n6, int64_t n7
#define INTEGER_VALUES n0, n1, n2, n3, n4, n5, n6, n7
#define INTEGER_PLACES(n) n[0], n[1], n[2], n[3], n[4], n[5], n[6], n[7]
#else
#define INTEGERS 6
#define INTEGER_TYPES int64_t, int64_t, int64_t, int64_t, int64_t, int64_t
#define INTEGER_NAMES int64_t n0, int64_t n1, int64_t n2, int64_t n3, int64_t n4, int64_t n5
#define INTEGER_VALUES n0, n1, n2, n3, n4, n5
#define INTEGER_PLACES(n) n[0], n[1], n[2], n[3], n[4], n[5]
#endif

#if defined __APPLE__
enum { IS_APPLE = true };
#else
enum { IS_APPLE = false };
#endif

#if defined __aarch64__ || defined __x86_64__
enum { CALLS_C = true };
#else
enum { CALLS_C = false };
#endif

enum { FLOATS = 8, ON_STACK = 16, CALLBACKS = 64 };

#define WORDS int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t, int64_t
#define REALS double, double, double, double, double, double, double, double
#ifdef BY_PLACE
typedef int64_t GivesInteger(...);
typedef double GivesFloat(...);
#else
typedef int64_t GivesInteger(INTEGER_TYPES, REALS, WORDS, WORDS);
typedef double GivesFloat(INTEGER_TYPES, REALS, WORDS, WORDS);
#endif

// A number without a type, as it is in a register.
typedef union { int64_t n; double d; float f; } Bits;

// A call that is ready to be made. `texts` holds what some of its arguments point to.
typedef struct {
    uintptr_t at;
    int64_t integers[INTEGERS], stack[ON_STACK];
    double floats[FLOATS];
    char result;
    V texts;
} Ready;

// A module of the host calls, which may give C the place of a value.
static bool takes_places;

// What a declaration says about a value is one letter.
static bool is_kind(V letters, V *why) {
    for (const char *c = as_text(letters)->bytes; *c; c++) if (!strchr("v?bBhHiIlfdszc", *c) && !(*c == 'a' && takes_places)) {
        const char *end = c + 1;
        while (!starts_character(*end)) end++;
        *why = told("ffi: `%.*s` is no kind of value", (int)(end - c), c);
        return false;
    }
    return true;
}

static bool is_float_kind(char kind) { return kind == 'f' || kind == 'd'; }

// A text for C: it stays in `texts` until the call is over.
static bool text_bits(char kind, V v, V *texts, Bits *bits, V *why) {
    if (kind == 'z' && v.tag == T_NONE) return true;
    if (v.tag != T_TEXT) *why = problem("", "ffi: this parameter is a text");
    else if (!file_name(v)) *why = problem("", "ffi: C would cut a text with a NUL in it");
    else {
        push(texts, hold(v));
        bits->n = (int64_t)(uintptr_t)AS(Text, v)->bytes;
        return true;
    }
    return false;
}

static bool to_bits(char kind, V v, V *texts, Bits *bits, V *why) {
    int64_t n = whole(v);
    *bits = (Bits){.n = n};
    switch (kind) {
    case 'v': *why = problem("", "ffi: a parameter needs a type"); return false;
    case '?': bits->n = truth(v); break;
    case 'b': bits->n = (int8_t)n; break;
    case 'B': bits->n = (uint8_t)n; break;
    case 'h': bits->n = (int16_t)n; break;
    case 'H': bits->n = (uint16_t)n; break;
    case 'i': bits->n = (int32_t)n; break;
    case 'I': bits->n = (uint32_t)n; break;
    case 'f': bits->n = 0, bits->f = is_number(v) ? (float)number(v) : 0; break;
    case 'd': bits->d = is_number(v) ? number(v) : 0; break;
    case 's': case 'z': bits->n = 0; return text_bits(kind, v, texts, bits, why);
    // Only for modules of the host: where the bytes of a text or of bytes are, whatever is in them.
    case 'a':
        push(texts, hold(v));
        bits->n = (int64_t)(uintptr_t)bytes_in(v);
        break;
    }
    return true;
}

// The value in a register, whose bits above a smaller number mean nothing.
static V from_bits(char kind, Bits bits) {
    switch (kind) {
    case 'v': return NONE;
    case '?': return BOOL((uint8_t)bits.n != 0);
    case 'b': return INT((int8_t)bits.n);
    case 'B': return INT((uint8_t)bits.n);
    case 'h': return INT((int16_t)bits.n);
    case 'H': return INT((uint16_t)bits.n);
    case 'i': return INT((int32_t)bits.n);
    case 'I': return INT((uint32_t)bits.n);
    case 'f': return FLOAT(bits.f);
    case 'd': return FLOAT(bits.d);
    case 's': case 'z':
        if (bits.n == 0) return kind == 'z' ? NONE : problem("", "ffi: C answered no text");
        return text_of_bytes((const unsigned char *)bits.n, (int64_t)strlen((const char *)bits.n));
    default: return INT(bits.n);
    }
}

static bool put_argument(Ready *ready, int *used, char kind, Bits bits, V *why) {
#ifdef BY_PLACE
    if (used[1] < INTEGERS) return ready->integers[used[1]++] = bits.n, true;
#endif
    if (is_float_kind(kind) && used[0] < FLOATS) ready->floats[used[0]++] = bits.d;
    else if (!is_float_kind(kind) && used[1] < INTEGERS) ready->integers[used[1]++] = bits.n;
    else if (used[2] == ON_STACK) *why = problem("", "ffi: too many arguments");
    else if (IS_APPLE && strchr("?bBhHiIf", kind)) *why = problem("", "ffi: here, an argument that is not in a register has to be 64 bits wide");
    else ready->stack[used[2]++] = bits.n;
    return why->tag == T_NONE;
}

// Fills `ready`. The arguments belong to the caller; `callbacks` are the addresses for those that are functions.
static bool prepared(Ready *ready, V address, V params, V result, V values, const uintptr_t *callbacks, int callback_count, V *why) {
    *ready = (Ready){.at = (uintptr_t)whole(address), .result = 'v', .texts = array(0, nullptr)};
    *why = NONE;
    if (!can_be_at(ready->at, 1, why) || !is_kind(params, why) || !is_kind(result, why)) return false;
    if (AS(Text, result)->len) ready->result = AS(Text, result)->bytes[0];
    int64_t count = is_list(values) ? list_length(values) : 0;
    if (!CALLS_C) return *why = problem("", "ffi: C functions cannot be called on this processor"), false;
    if (AS(Text, params)->len != count) return *why = told("ffi: %lld arguments for a function that takes %lld", (long long)count, (long long)AS(Text, params)->len), false;
    int used[3] = {}, next = 0;
    for (int64_t i = 0; i < count; i++) {
        char kind = AS(Text, params)->bytes[i];
        Bits bits;
        if (kind == 'c') {
            if (next == callback_count) return *why = problem("", "ffi: a callback is missing"), false;
            bits.n = (int64_t)callbacks[next++];
        } else {
            V value = element(values, i);
            bool fits = to_bits(kind, value, &ready->texts, &bits, why);
            drop(value);
            if (!fits) return false;
        }
        if (!put_argument(ready, used, kind, bits, why)) return false;
    }
    return true;
}

// Where these bytes are, as long as somebody holds them.
LOCAL V host___address(V data) {
    int64_t at = (int64_t)(uintptr_t)bytes_in(data);
    drop(data);
    return INT(at);
}

static int last_error;

static Bits call_c(const Ready *r, int *error) {
    Bits bits;
#ifdef BY_PLACE
    double n[INTEGERS], s[ON_STACK];
    memcpy(n, r->integers, sizeof n), memcpy(s, r->stack, sizeof s);
#define ARGUMENTS n[0], n[1], n[2], n[3], s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7], s[8], s[9], s[10], s[11], s[12], s[13], s[14], s[15]
#else
    const int64_t *n = r->integers, *s = r->stack;
    const double *f = r->floats;
#define ARGUMENTS INTEGER_PLACES(n), f[0], f[1], f[2], f[3], f[4], f[5], f[6], f[7], s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7], s[8], s[9], s[10], s[11], s[12], s[13], s[14], s[15]
#endif
    if (is_float_kind(r->result)) bits.d = ((GivesFloat *)r->at)(ARGUMENTS);
    else bits.n = ((GivesInteger *)r->at)(ARGUMENTS);
    *error = errno;
    return bits;
}

LOCAL V host_sys_ffi_call(V address, V params, V result, V values) {
    Ready ready;
    V value;
    // What the program has printed comes before what C prints.
    send_printed();
    if (prepared(&ready, address, params, result, values, nullptr, 0, &value)) value = from_bits(ready.result, call_c(&ready, &last_error));
    drop(ready.texts), drop(params), drop(result), drop(values);
    return value;
}

LOCAL V host___ffi_call(V address, V params, V result, V values) {
    takes_places = true;
    V value = host_sys_ffi_call(address, params, result, values);
    takes_places = false;
    return value;
}

LOCAL V host_sys_ffi_error(void) { return INT(last_error); }

// --- calls from C ---
//
// C can call back, on any thread. The program runs one thing at a time, so a function that is given callbacks runs on
// a thread of its own, and the program answers its calls until it returns. The two send each other events through a
// pipe, which other tasks of the program do not wait for.

typedef struct {
    // The callback that C has called, or -1 when the function has returned.
    int which;
    Bits parts[INTEGERS + FLOATS], answer;
    bool is_answered;
} Event;

typedef struct Running Running;

// A place for one of the callbacks that C may call now.
typedef struct { Running *call; int which; char params[INTEGERS + FLOATS + 1]; char result; } Listening;

struct Running {
    Ready ready;
    int pipe[2], error;
    Event end, *asked;
    Bits value;
    int places[CALLBACKS], place_count;
    pthread_t thread;
};

static Listening listening[CALLBACKS];
// Guards `listening` and the answers; `answered` tells of a new one.
static pthread_mutex_t callback_lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t answered = PTHREAD_COND_INITIALIZER;

// By number; the first one is 1.
static Running **calls;
static int64_t call_count, call_room;

static Running **call_of(V id) {
    int64_t at = whole(id) - 1;
    return at >= 0 && at < call_count && calls[at] ? &calls[at] : nullptr;
}

static V no_call(void) { return problem("", "ffi: this call is over"); }

static void send_event(Running *call, Event *event) { write_all(call->pipe[1], (const char *)&event, sizeof event); }

// C has called callback `n`. When its call is over, nobody is there to answer, and it gets 0.
#ifdef BY_PLACE
// `integers` has all arguments, but the floating point numbers among the first four are in `floats`.
#define PART(i, is_float) ((is_float) && (i) < INTEGERS ? (Bits){.d = floats[i]} : (Bits){.n = integers[i]})
#else
#define PART(i, is_float) ((is_float) ? (Bits){.d = *floats++} : (Bits){.n = *integers++})
#endif
[[maybe_unused]] static Bits called_back(int n, const int64_t *integers, const double *floats) {
    Event event = {};
    pthread_mutex_lock(&callback_lock);
    const Listening *callback = &listening[n];
    if (callback->call) {
        event.which = callback->which;
        for (int i = 0; callback->params[i]; i++) event.parts[i] = PART(i, is_float_kind(callback->params[i]));
        send_event(callback->call, &event);
        while (!event.is_answered) pthread_cond_wait(&answered, &callback_lock);
    }
    pthread_mutex_unlock(&callback_lock);
    return event.answer;
}

// C finds each callback at an address of its own.
// The numbers are octal.
#define EACH_OF_8(DO, n) DO(n##0) DO(n##1) DO(n##2) DO(n##3) DO(n##4) DO(n##5) DO(n##6) DO(n##7)
#define EACH_CALLBACK(DO) EACH_OF_8(DO, 0) EACH_OF_8(DO, 1) EACH_OF_8(DO, 2) EACH_OF_8(DO, 3) EACH_OF_8(DO, 4) EACH_OF_8(DO, 5) EACH_OF_8(DO, 6) EACH_OF_8(DO, 7)
#ifdef BY_PLACE

[[gnu::used]] static int64_t called_by_place(int n, const int64_t *places, const double *floats) { return called_back(n, places, floats).n; }

// The caller leaves room for the four registers below the arguments on the stack, so that all of them lie in a row. The
// answer goes into both registers where one can be.
__asm__(
    ".text\n"
    "any_callback:\n"
    "    movq %rcx, 8(%rsp)\n"
    "    movq %rdx, 16(%rsp)\n"
    "    movq %r8, 24(%rsp)\n"
    "    movq %r9, 32(%rsp)\n"
    "    leaq 8(%rsp), %rdx\n"
    "    subq $72, %rsp\n"
    "    movsd %xmm0, 32(%rsp)\n"
    "    movsd %xmm1, 40(%rsp)\n"
    "    movsd %xmm2, 48(%rsp)\n"
    "    movsd %xmm3, 56(%rsp)\n"
    "    leaq 32(%rsp), %r8\n"
    "    movl %eax, %ecx\n"
    "    call called_by_place\n"
    "    movq %rax, %xmm0\n"
    "    addq $72, %rsp\n"
    "    ret\n");
#define ENTRANCE(place) \
    [[gnu::naked]] static void callback_##place(void) { __asm__("movl %0, %%eax\n jmp any_callback" :: "i"(0##place)); }
#define ADDRESSES(n) {(uintptr_t)callback_##n, (uintptr_t)callback_##n},

#else
#define CALLBACK_REALS double f0, double f1, double f2, double f3, double f4, double f5, double f6, double f7
#define CALLBACK_VALUES (int64_t[]){INTEGER_VALUES}, (double[]){f0, f1, f2, f3, f4, f5, f6, f7}
#define ENTRANCE(place) \
    static int64_t gives_integer_##place(INTEGER_NAMES, CALLBACK_REALS) { return called_back(0##place, CALLBACK_VALUES).n; } \
    static double gives_float_##place(INTEGER_NAMES, CALLBACK_REALS) { return called_back(0##place, CALLBACK_VALUES).d; }
#define ADDRESSES(n) {(uintptr_t)gives_integer_##n, (uintptr_t)gives_float_##n},
#endif
EACH_CALLBACK(ENTRANCE)
static const uintptr_t callback_addresses[CALLBACKS][2] = {EACH_CALLBACK(ADDRESSES)};

static bool callback_fits(V params, V result, V *why) {
    int floats = 0, integers = 0;
    if (!is_kind(params, why) || !is_kind(result, why)) return false;
    for (const char *c = AS(Text, params)->bytes; *c; c++) is_float_kind(*c) ? floats++ : integers++;
    char kind = AS(Text, result)->bytes[0];
#ifdef BY_PLACE
    bool is_long = floats + integers > INTEGERS + FLOATS;
#else
    bool is_long = floats > FLOATS || integers > INTEGERS;
#endif
    if (is_long) *why = problem("", "ffi: a callback has too many parameters");
    else if (kind == 's' || kind == 'z' || kind == 'c') *why = problem("", "ffi: a callback cannot answer a text, which nobody would own");
    else return true;
    return false;
}

// Takes a place for callback `which` of `call`; its address, or 0.
static uintptr_t listen_for(Running *call, int which, V params, V result, V *why) {
    params = display(params), result = display(result);
    uintptr_t address = 0;
    if (callback_fits(params, result, why)) {
        char kind = AS(Text, result)->len ? AS(Text, result)->bytes[0] : 'v';
        pthread_mutex_lock(&callback_lock);
        int n = 0;
        while (n < CALLBACKS && listening[n].call) n++;
        if (n < CALLBACKS) {
            listening[n] = (Listening){.call = call, .which = which, .result = kind};
            strcpy(listening[n].params, AS(Text, params)->bytes);
            call->places[call->place_count++] = n;
            address = callback_addresses[n][is_float_kind(kind)];
        } else *why = told("ffi: more than %d callbacks at a time", CALLBACKS);
        pthread_mutex_unlock(&callback_lock);
    }
    drop(params), drop(result);
    return address;
}

static void stop_listening(Running *call) {
    pthread_mutex_lock(&callback_lock);
    for (int i = 0; i < call->place_count; i++) listening[call->places[i]].call = nullptr;
    pthread_mutex_unlock(&callback_lock);
}

static void *run_c(void *of) {
    Running *call = of;
    call->value = call_c(&call->ready, &call->error);
    stop_listening(call);
    send_event(call, &call->end);
    return nullptr;
}

static void end_call(Running *call) {
    if (call->pipe[0] >= 0) close(call->pipe[0]), close(call->pipe[1]);
    drop(call->ready.texts);
    free(call);
}

static bool start_thread(Running *call, V *why) {
    pthread_attr_t about;
    if (pipe2(call->pipe, O_CLOEXEC) != 0) return call->pipe[0] = -1, *why = fault("ffi", errno), false;
    pthread_attr_init(&about);
    pthread_attr_setstacksize(&about, (size_t)8 << 20);
    int code = pthread_create(&call->thread, &about, run_c, call);
    pthread_attr_destroy(&about);
    if (code) *why = fault("ffi", code);
    return code == 0;
}

// Starts a function with callbacks. `declared` has two texts for each of them: its parameters and its result.
LOCAL V host_sys_ffi_start(V address, V params, V result, V values, V declared) {
    Running *call = room_for(nullptr, sizeof(Running));
    *call = (Running){.pipe = {-1, -1}, .end.which = -1, .ready.texts = NONE};
    uintptr_t addresses[CALLBACKS];
    int count = 0;
    int64_t len = is_list(declared) ? list_length(declared) : 0;
    V why = NONE;
    for (int64_t i = 0; i < len && why.tag == T_NONE; i += 2) {
        if (i + 1 == len) why = problem("", "ffi: a callback needs its parameters and its result");
        else if ((addresses[count < CALLBACKS ? count : 0] = listen_for(call, count, element(declared, i), element(declared, i + 1), &why))) count++;
    }
    bool is_started = why.tag == T_NONE && prepared(&call->ready, address, params, result, values, addresses, count, &why) && start_thread(call, &why);
    drop(params), drop(result), drop(values), drop(declared);
    if (!is_started) {
        stop_listening(call);
        end_call(call);
        return why;
    }
    if (call_count == call_room) calls = room_for(calls, (size_t)(call_room = call_room ? call_room * 2 : 16) * sizeof(Running *));
    calls[call_count++] = call;
    return INT(call_count);
}

static void answer_c(Running *call, Bits bits) {
    pthread_mutex_lock(&callback_lock);
    call->asked->answer = bits;
    call->asked->is_answered = true;
    call->asked = nullptr;
    pthread_cond_broadcast(&answered);
    pthread_mutex_unlock(&callback_lock);
}

// Waits for what C does next. A call that nobody has answered gets 0.
static Event *next_event(Running *call) {
    Event *event;
    if (call->asked) answer_c(call, (Bits){});
    struct pollfd file = {call->pipe[0], POLLIN, 0};
    await_files(&file, 1, INT64_MAX);
    ssize_t got;
    do got = read(call->pipe[0], &event, sizeof event); while (got < 0 && errno == EINTR);
    if (event->which < 0) pthread_join(call->thread, nullptr);
    else call->asked = event;
    return event;
}

// A list of the number of the callback that C has called and its arguments, or of the result alone.
LOCAL V host_sys_ffi_next(V id) {
    Running **place = call_of(id);
    if (!place) return no_call();
    Running *call = *place;
    *place = nullptr;
    Event *event = next_event(call);
    if (event->which < 0) {
        V value = from_bits(call->ready.result, call->value);
        last_error = call->error;
        end_call(call);
        return value.tag == T_ERROR ? value : array(1, &value);
    }
    calls[whole(id) - 1] = call;
    const char *params = listening[call->places[event->which]].params;
    V parts = array(0, nullptr);
    for (int i = 0; params[i]; i++) {
        V part = from_bits(params[i], event->parts[i]);
        if (part.tag == T_ERROR) {
            drop(parts);
            return part;
        }
        push(&parts, part);
    }
    return array(2, (V[]){INT(event->which), parts});
}

LOCAL V host_sys_ffi_reply(V id, V value) {
    Running **place = call_of(id);
    Bits bits = {};
    V why = NONE;
    if (!place) why = no_call();
    else if (!(*place)->asked) why = problem("", "ffi: C waits for no answer");
    else {
        char kind = listening[(*place)->places[(*place)->asked->which]].result;
        if (kind != 'v') to_bits(kind, value, &(*place)->ready.texts, &bits, &why);
        // Without an answer that fits, C gets 0.
        answer_c(*place, bits);
    }
    drop(value);
    return why.tag == T_NONE ? BOOL(true) : why;
}

// Lets C run to its end when the program gives up on the call: its callbacks answer 0 from now on.
LOCAL V host_sys_ffi_finish(V id) {
    Running **place = call_of(id);
    if (!place) return BOOL(false);
    Running *call = *place;
    *place = nullptr;
    while (next_event(call)->which >= 0) {}
    end_call(call);
    return BOOL(true);
}
