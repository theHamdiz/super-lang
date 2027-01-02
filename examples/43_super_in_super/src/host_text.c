// The host: texts that grow behind a number, values as JSON, and the streams of the program.

// --- builders ---

// One that has ended makes room for another: `use` counts them, and `next` is the place of the next free one, from 1 on.
typedef struct { char *bytes; int64_t len, room, use, next; bool is_open, is_fixed; } Builder;

// The number of a builder is its place, from 1 on, and above that its use.
static Builder *builders;
static int64_t builder_count, builder_room, free_builder;

static Builder *builder_at(int64_t id) {
    int64_t at = (id & UINT32_MAX) - 1;
    if (id < 0 || at < 0 || at >= builder_count) return nullptr;
    Builder *b = &builders[at];
    return b->is_open && b->use == id >> 32 ? b : nullptr;
}

static void end_builder(Builder *b) {
    free(b->bytes);
    *b = (Builder){.use = b->use + 1, .next = free_builder};
    // After that many its first numbers would fit again.
    if (b->use < INT32_MAX) free_builder = b - builders + 1;
}

static Builder *builder_of(V id) { return builder_at(whole(id)); }

static V new_builder(V room, bool is_fixed) {
    int64_t place = free_builder;
    if (place) {
        free_builder = builders[place - 1].next;
    } else {
        if (builder_count == builder_room) builders = room_for(builders, (size_t)(builder_room = builder_room ? builder_room * 2 : 16) * sizeof(Builder));
        place = ++builder_count;
        builders[place - 1] = (Builder){};
    }
    Builder *b = &builders[place - 1];
    int64_t size = clamped(whole(room), 64, 1 << 30);
    // `cut_off` may write each byte as two.
    size_t bytes = (size_t)(is_fixed ? size * 2 : size);
    *b = (Builder){.bytes = room_for(nullptr, bytes), .room = size, .use = b->use, .is_open = true, .is_fixed = is_fixed};
    return INT(b->use << 32 | place);
}

LOCAL V host_sys_sb_new(V room) { return new_builder(room, false); }
// This one never grows: what does not fit is cut off.
LOCAL V host_sys_sb_stack(V room) { return new_builder(room, true); }

// The beginning of a text that does not fit. When the cut is inside of a character, each byte becomes a character.
static void cut_off(Builder *b, const char *bytes, int64_t len) {
    if (starts_character(bytes[len])) {
        memcpy(b->bytes + b->len, bytes, (size_t)len);
        b->len += len;
        return;
    }
    for (int64_t i = 0; i < len; i++) b->len += encode((unsigned char)bytes[i], b->bytes + b->len);
}

static void build(Builder *b, const char *bytes, int64_t len) {
    if (b->is_fixed && len > b->room - b->len) {
        if (b->len < b->room) cut_off(b, bytes, b->room - b->len);
        return;
    }
    if (len > b->room - b->len) b->bytes = room_for(b->bytes, (size_t)(b->room = (b->len + len) * 2));
    memcpy(b->bytes + b->len, bytes, (size_t)len);
    b->len += len;
}

LOCAL void build_text(int64_t id, V v) {
    Builder *b = builder_at(id);
    if (b) build(b, AS(Text, v)->bytes, AS(Text, v)->len);
}

LOCAL V host_sys_sb_lit(V id, V v) {
    V text = common_display(v);
    build_text(whole(id), text);
    drop(text);
    return NONE;
}

LOCAL void build_character(int64_t id, int64_t code) {
    Builder *b = builder_at(id);
    if (!b) return;
    if (b->len < b->room && (code & 255) < 128) {
        b->bytes[b->len++] = (char)(code & 255);
        return;
    }
    char bytes[4];
    int len = encode(code & 255, bytes);
    // The last character of a fixed one may take a byte more.
    if (b->is_fixed && b->len == b->room - 1) b->len += encode(code & 255, b->bytes + b->len);
    else build(b, bytes, len);
}

LOCAL V host_sys_sb_ascii(V id, V code) {
    build_character(whole(id), whole(code));
    return NONE;
}

LOCAL void build_number(int64_t id, int64_t number) {
    Builder *b = builder_at(id);
    char digits[24];
    if (b) build(b, digits, number_as_text(digits, number));
}

LOCAL V host_sys_sb_i64(V id, V number) {
    build_number(whole(id), whole(number));
    return NONE;
}

// Changes one byte; the text stays one.
LOCAL V host_sys_sb_set(V id, V at, V code) {
    Builder *b = builder_of(id);
    int64_t i = whole(at), byte = whole(code) & 255;
    if (b && i >= 0 && i < b->len && byte < 128 && !(b->bytes[i] & 0x80)) b->bytes[i] = (char)byte;
    return NONE;
}

LOCAL int64_t built_length(int64_t id) {
    Builder *b = builder_at(id);
    return b ? b->len : 0;
}

LOCAL V host_sys_sb_len(V id) { return INT(built_length(whole(id))); }

LOCAL void build_anew(int64_t id) {
    Builder *b = builder_at(id);
    if (b) b->len = 0;
}

LOCAL V host_sys_sb_clear(V id) {
    build_anew(whole(id));
    return NONE;
}

LOCAL V host_sys_sb_cstr(V id) {
    Builder *b = builder_of(id);
    return b ? text_of(b->bytes, b->len) : text_from("");
}

LOCAL V host_sys_sb_cat(V to, V from) { return host_sys_sb_lit(to, host_sys_sb_cstr(from)); }

LOCAL void build_both(int64_t id, int64_t from) {
    Builder *b = builder_at(id), *other = builder_at(from);
    if (b == other) host_sys_sb_cat(INT(id), INT(from));
    else if (b && other) build(b, other->bytes, other->len);
}

// The text; the builder ends, but for one of a fixed size, which is empty then.
LOCAL V host_sys_sb_finish(V id) {
    Builder *b = builder_of(id);
    V text = host_sys_sb_cstr(id);
    if (b) b->len = 0;
    if (b && !b->is_fixed) end_builder(b);
    return text;
}

// The builder goes out of scope, finished or not.
LOCAL void build_no_more(int64_t id) {
    Builder *b = builder_at(id);
    if (b) end_builder(b);
}

LOCAL V host_sys_sb_free(V id) {
    build_no_more(whole(id));
    return NONE;
}

// --- JSON ---

static void json_text(V *out, const char *bytes, int64_t len) {
    static const char digits[] = "0123456789abcdef";
    add_c(out, "\"");
    int64_t from = 0;
    for (int64_t i = 0; i < len; i++) {
        unsigned char c = (unsigned char)bytes[i];
        if (c >= ' ' && c != '"' && c != '\\') continue;
        add_bytes(out, bytes + from, i - from);
        from = i + 1;
        const char *found = memchr("\"\"\\\\\nn\rr\tt", c, 10);
        char escape[7] = {'\\', found ? found[1] : 'u', '0', '0', digits[c >> 4], digits[c & 15]};
        add_bytes(out, escape, found ? 2 : 6);
    }
    add_bytes(out, bytes + from, len - from);
    add_c(out, "\"");
}

// The shortest digits that give the number again, with an exponent if it is very large or small.
static void json_float(V *out, double x) {
    char last[16], plain[24];
    if (!isfinite(x)) return add_c(out, "null");
    if (x == 0) return add_c(out, signbit(x) ? "-0.0" : "0.0");
    int exponent, n = shortest(x, plain, &exponent, false);
    if (x < 0) add_c(out, "-");
    if (exponent > -6 && exponent < 16) {
        add_plain(out, plain, n, exponent);
        if (n <= exponent + 1) add_c(out, ".0");
        return;
    }
    add_bytes(out, plain, 1);
    if (n > 1) add_c(out, "."), add_bytes(out, plain + 1, n - 1);
    add_bytes(out, last, snprintf(last, sizeof last, "e%d", exponent));
}

static void add_json(V *out, V v);

static void json_slots(V *out, V v) {
    const Shape *shape = shape_of(v);
    add_c(out, "{");
    for (int i = 0; i < shape->len; i++) {
        const char *name = symbols[shape->fields[shape->order[i]]];
        if (i) add_c(out, ",");
        json_text(out, name, (int64_t)strlen(name));
        add_c(out, ":");
        add_json(out, AS(Slots, v)->slots[shape->order[i]]);
    }
    add_c(out, "}");
}

static void add_json(V *out, V v) {
    char digits[32];
    switch (v.tag) {
    case T_BOOL: add_c(out, v.i ? "true" : "false"); break;
    case T_INT: case T_DURATION: add_bytes(out, digits, number_as_text(digits, v.i)); break;
    case T_FLOAT: json_float(out, v.f); break;
    case T_TEXT: json_text(out, AS(Text, v)->bytes, AS(Text, v)->len); break;
    case T_ERROR: add_json(out, AS(Error, v)->message); break;
    case T_BYTES: {
        V text = text_of_bytes(AS(Bytes, v)->items, AS(Bytes, v)->len);
        add_json(out, text);
        drop(text);
        break;
    }
    case T_ARRAY:
        add_c(out, "[");
        for (int64_t i = 0; i < AS(Array, v)->len; i++) {
            if (i) add_c(out, ",");
            V one = item_of(AS(Array, v), i);
            add_json(out, one);
            drop(one);
        }
        add_c(out, "]");
        break;
    case T_RANGE: add_bytes(out, digits, snprintf(digits, sizeof digits, "[%lld,%lld]", (long long)AS(Range, v)->from, (long long)AS(Range, v)->to)); break;
    case T_MAP: {
        Map *m = in_order(v);
        add_c(out, "{");
        for (int64_t i = 0; i < m->len; i++) {
            if (i) add_c(out, ",");
            add_json(out, m->entries[i].key);
            add_c(out, ":");
            add_json(out, m->entries[i].value);
        }
        add_c(out, "}");
        break;
    }
    case T_STRUCT: json_slots(out, v); break;
    case T_CASE: case T_SUM: {
        const char *name = shape_of(v)->name;
        bool has_slots = v.tag == T_SUM && AS(Slots, v)->len;
        if (has_slots) add_c(out, "{");
        json_text(out, name, (int64_t)strlen(name));
        if (has_slots) add_c(out, ":"), json_slots(out, v), add_c(out, "}");
        break;
    }
    // What lives only in the program has no text.
    default: add_c(out, "null");
    }
}

LOCAL V host_sys_json_encode(V v) {
    V text = text_with_room(0, 64);
    add_json(&text, v);
    drop(v);
    return text;
}

// A text stands for itself.
LOCAL V host_sys_json_body(V v) { return v.tag == T_TEXT ? v : host_sys_json_encode(v); }

// --- the streams of the program ---

// What was written while the output is caught, or nothing.
static V caught[2] = {NONE, NONE};
static bool is_caught;
// What a test has given instead of the input.
static V given = NONE;
static int64_t given_from;

static V sent(int stream, V v) {
    V data = payload(v);
    int64_t len = length(data);
    bool done = true;
    if (is_caught) add_bytes(&caught[stream], (const char *)bytes_in(data), len);
    else if (stream == 0) print_bytes((const char *)bytes_in(data), len), done = !is_terminal || send_printed();
    else send_printed(), done = write_all(2, (const char *)bytes_in(data), len);
    drop(data);
    return done ? INT(len) : fault("", errno);
}

LOCAL V host_sys_stdout_write(V v) { return sent(0, v); }
LOCAL V host_sys_stderr_write(V v) { return sent(1, v); }
LOCAL V host_sys_stdio_flush(void) { return done_or_fault(is_caught || send_printed()); }

LOCAL V host_sys_stdio_capture_begin(void) {
    if (is_caught) return problem("", "stdio capture already active");
    is_caught = true;
    for (int i = 0; i < 2; i++) caught[i] = text_from("");
    return BOOL(true);
}

LOCAL V host_sys_stdio_capture_drain(V which) {
    int64_t stream = whole(which);
    if (!is_caught) return problem("", "stdio capture not active");
    if (stream != 0 && stream != 1) return problem("", "stdio capture stream must be 0 (stdout) or 1 (stderr)");
    Text *t = AS(Text, caught[stream]);
    V text = text_of_bytes((unsigned char *)t->bytes, t->len);
    assign(&caught[stream], text_from(""));
    return text;
}

LOCAL V host_sys_stdio_capture_end(void) {
    is_caught = false;
    for (int i = 0; i < 2; i++) clear(&caught[i]);
    return BOOL(true);
}

LOCAL V host_sys_stdin_feed(V v) {
    V data = host_sys_io_array_to_bytes(v);
    assign(&given, given.tag == T_NONE ? hold(data) : host_sys_bytes_concat(hold(given), hold(data)));
    drop(data);
    return BOOL(true);
}

LOCAL V host_sys_stdin_read(V most) {
    int64_t max = clamped(whole(most), 0, 1 << 20);
    if (max == 0) return bytes_of(nullptr, 0);
    if (given.tag != T_NONE) {
        V part = host_sys_bytes_slice(hold(given), INT(given_from), INT(given_from + max));
        given_from += length(part);
        return part;
    }
    struct pollfd file = {0, POLLIN, 0};
    await_files(&file, 1, INT64_MAX);
    V data = bytes_with_room(max, max);
    ssize_t got;
    do got = read(0, AS(Bytes, data)->items, (size_t)max); while (got < 0 && errno == EINTR);
    int why = errno;
    V part = got < 0 ? fault("", why) : host_sys_bytes_slice(hold(data), INT(0), INT(got));
    drop(data);
    return part;
}

LOCAL V host_sys_wants_color(void) {
    const char *forced = getenv("FORCE_COLOR");
    return BOOL(forced && *forced && strcmp(forced, "0") != 0 || !getenv("NO_COLOR") && isatty(2));
}
