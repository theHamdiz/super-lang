// Windows: what a program shows, as a picture, and what the person at the screen does. Without a screen the picture is
// all there is.

// Letters of 8 x 8 points from `!` to `~`: each byte is a row, the highest first, and its lowest bit is on the left.
static const uint64_t letters[] = {
    0x00180018183c3c18, 0x0000000000003636, 0x0036367f367f3636, 0x000c1f301e033e0c, 0x0063660c18336300, 0x006e333b6e1c361c,
    0x0000000000030606, 0x00180c0606060c18, 0x00060c1818180c06, 0x0000663cff3c6600, 0x00000c0c3f0c0c00, 0x060c0c0000000000,
    0x000000003f000000, 0x000c0c0000000000, 0x000103060c183060, 0x003e676f7b73633e, 0x003f0c0c0c0c0e0c, 0x003f33061c30331e,
    0x001e33301c30331e, 0x0078307f33363c38, 0x001e3330301f033f, 0x001e33331f03061c, 0x000c0c0c1830333f, 0x001e33331e33331e,
    0x000e18303e33331e, 0x000c0c00000c0c00, 0x060c0c00000c0c00, 0x00180c0603060c18, 0x00003f00003f0000, 0x00060c1830180c06,
    0x000c000c1830331e, 0x001e037b7b7b633e, 0x0033333f33331e0c, 0x003f66663e66663f, 0x003c66030303663c, 0x001f36666666361f,
    0x007f46161e16467f, 0x000f06161e16467f, 0x007c66730303663c, 0x003333333f333333, 0x001e0c0c0c0c0c1e, 0x001e333330303078,
    0x006766361e366667, 0x007f66460606060f, 0x0063636b7f7f7763, 0x006363737b6f6763, 0x001c36636363361c, 0x000f06063e66663f,
    0x00381e3b3333331e, 0x006766363e66663f, 0x001e33380e07331e, 0x001e0c0c0c0c2d3f, 0x003f333333333333, 0x000c1e3333333333,
    0x0063777f6b636363, 0x0063361c1c366363, 0x001e0c0c1e333333, 0x007f664c1831637f, 0x001e06060606061e, 0x00406030180c0603,
    0x001e18181818181e, 0x0000000063361c08, 0xff00000000000000, 0x0000000000180c0c, 0x006e333e301e0000, 0x003b66663e060607,
    0x001e3303331e0000, 0x006e33333e303038, 0x001e033f331e0000, 0x000f06060f06361c, 0x1f303e33336e0000, 0x006766666e360607,
    0x001e0c0c0c0e000c, 0x1e33333030300030, 0x0067361e36660607, 0x001e0c0c0c0c0c0e, 0x00636b7f7f330000, 0x00333333331f0000,
    0x001e3333331e0000, 0x0f063e66663b0000, 0x78303e33336e0000, 0x000f06666e3b0000, 0x001f301e033e0000, 0x00182c0c0c3e0c08,
    0x006e333333330000, 0x000c1e3333330000, 0x00367f7f6b630000, 0x0063361c36630000, 0x1f303e3333330000, 0x003f260c193f0000,
    0x00380c0c070c0c38, 0x0018181800181818, 0x00070c0c380c0c07, 0x0000000000003b6e,
};

// The window of the program, of which there is one. All its tasks share it.
static struct {
    int width, height;
    uint32_t *points;  // 0x00RRGGBB
    V title, script, keys;
    bool quits;
    int64_t x, y, down;
} window = {.title = NONE, .script = NONE, .keys = NONE};

constexpr int WIDEST = 4096;

static uint32_t color(const int64_t *parts) {
    return (uint32_t)(clamped(parts[0], 0, 255) << 16 | clamped(parts[1], 0, 255) << 8 | clamped(parts[2], 0, 255));
}

static const int64_t background[] = {18, 18, 24};

static void paint(int64_t left, int64_t top, int64_t width, int64_t height, uint32_t with) {
    int64_t right = clamped(left + width, 0, window.width), bottom = clamped(top + height, 0, window.height);
    for (int64_t y = top > 0 ? top : 0; y < bottom; y++) {
        for (int64_t x = left > 0 ? left : 0; x < right; x++) window.points[y * window.width + x] = with;
    }
}

static void write_letters(int64_t x, int64_t y, const char *text, int64_t len, uint32_t with, int scale) {
    for (const char *at = text, *end = text + len; at < end; at++) {
        if ((*at & 0xc0) == 0x80) continue;
        uint64_t rows = *at > ' ' && *at < 127 ? letters[*at - '!'] : 0;
        for (int bit = 0; bit < 64; bit++) {
            if (rows >> bit & 1) paint(x + bit % 8 * scale, y + bit / 8 * scale, scale, scale, with);
        }
        x += 8 * scale;
    }
}

static bool is_blank(char c) { return c == ' ' || (c >= '\t' && c <= '\r'); }

// Reads the word at `*at` as a number.
static bool read_number(const char **at, const char *end, int64_t *n) {
    while (*at < end && is_blank(**at)) ++*at;
    const char *word = *at;
    while (*at < end && !is_blank(**at)) ++*at;
    bool is_negative = word < *at && *word == '-';
    if (word < *at && (*word == '-' || *word == '+')) word++;
    if (word == *at) return false;
    *n = 0;
    for (; word < *at; word++) {
        if (*word < '0' || *word > '9') return false;
        if (ckd_mul(n, *n, 10) || (is_negative ? ckd_sub(n, *n, *word - '0') : ckd_add(n, *n, *word - '0'))) return false;
    }
    return true;
}

static bool read_numbers(const char **at, const char *end, int64_t *numbers, int count) {
    for (int i = 0; i < count; i++) if (!read_number(at, end, &numbers[i])) return false;
    return true;
}

// Does the line begin with that word?
static bool begins_with(const char **at, const char *end, const char *word) {
    size_t len = strlen(word);
    if ((size_t)(end - *at) < len || memcmp(*at, word, len) != 0) return false;
    *at += len;
    return true;
}

static void draw_line(const char *at, const char *end) {
    int64_t n[7];
    if (begins_with(&at, end, "fill ")) {
        if (read_numbers(&at, end, n, 7)) paint((int32_t)n[0], (int32_t)n[1], (int32_t)n[2], (int32_t)n[3], color(n + 4));
    } else if (begins_with(&at, end, "rect ")) {
        if (!read_numbers(&at, end, n, 7)) return;
        int64_t x = (int32_t)n[0], y = (int32_t)n[1], width = (int32_t)n[2], height = (int32_t)n[3];
        if (width <= 0 || height <= 0) return;
        paint(x, y, width, 1, color(n + 4));
        paint(x, y + height - 1, width, 1, color(n + 4));
        paint(x, y, 1, height, color(n + 4));
        paint(x + width - 1, y, 1, height, color(n + 4));
    } else if (begins_with(&at, end, "sprite ")) {
        if (!read_numbers(&at, end, n, 4)) return;
        while (at < end && is_blank(*at)) at++;
        const char *name = at;
        while (at < end && !is_blank(*at)) at++;
        paint((int32_t)n[0], (int32_t)n[1], (int32_t)n[2], (int32_t)n[3], color((int64_t[]){80 + (name < at ? (unsigned char)*name * 3 % 160 : 0), 120, 160}));
        write_letters((int32_t)n[0], (int32_t)n[1], name, at - name, 0xffffff, 1);
    } else if (begins_with(&at, end, "text ")) {
        const char *bar = memchr(at, '|', (size_t)(end - at));
        if (bar && read_numbers(&at, bar, n, 5)) write_letters((int32_t)n[0], (int32_t)n[1], bar + 1, end - bar - 1, color(n + 2), 2);
    }
}

static void draw(V script) {
    paint(0, 0, window.width, window.height, color(background));
    const char *at = as_text(script)->bytes, *end = at + as_text(script)->len;
    while (at < end) {
        const char *next = memchr(at, '\n', (size_t)(end - at)), *stop = next ? next : end;
        const char *last = stop;
        while (at < last && is_blank(*at)) at++;
        while (last > at && is_blank(last[-1])) last--;
        draw_line(at, last);
        at = stop + 1;
    }
}

static void resize(V width, V height) {
    int w = (int)clamped(whole(width), 1, WIDEST), h = (int)clamped(whole(height), 1, WIDEST);
    if (window.points && window.width == w && window.height == h) return;
    free(window.points);
    window.width = w, window.height = h;
    window.points = room_for(nullptr, (size_t)w * (size_t)h * sizeof(uint32_t));
    paint(0, 0, w, h, color(background));
}

static bool is_shown_as(const char *how) {
    const char *wish = getenv("SUPER_GUI");
    return wish && strcmp(wish, how) == 0;
}

static bool is_given(const char *name) {
    const char *value = getenv(name);
    return value && *value;
}

// Windows and macOS always have one.
static bool has_screen(void) {
#if defined(_WIN32) || defined(__APPLE__)
    return true;
#else
    return is_given("DISPLAY") || is_given("WAYLAND_DISPLAY");
#endif
}

// Says once why there is no window.
static void miss_window(const char *why) {
    static bool is_told;
    if (!is_told) fprintf(stderr, "gui: %s\n", why);
    is_told = true;
}

static bool wants_screen(void) {
    if (!is_given("SUPER_GUI")) return has_screen();
    static const char *const wishes[] = {"1", "native", "window", "gtk", "wayland", "x11", "win32", "cocoa", "macos"};
    for (size_t i = 0; i < sizeof wishes / sizeof *wishes; i++) if (is_shown_as(wishes[i])) return true;
    return false;
}

// Opens the window if there is a screen for it. Is there one now?
static bool open_window(V width, V height, V title) {
    resize(width, height);
    assign(&window.title, common_display(title));
    window.quits = false;
    if (super_provider_live() || wants_screen()) {
        const char *name = as_text(window.title)->bytes;
        bool is_plain = (int64_t)strlen(name) == as_text(window.title)->len;
        if (is_plain && super_provider_open(window.width, window.height, name)) return true;
        miss_window("the system opened no window");
        return false;
    }
    if (!is_given("SUPER_GUI")) miss_window("no display, window not opened");
    return false;
}

static void add_key(V key) {
    if (window.keys.tag == T_NONE) window.keys = array(0, nullptr);
    push(&window.keys, key);
}

// What happened since the last time.
static void look_at_window(void) {
    if (!super_provider_live()) return;
    if (super_provider_pump()) window.quits = true;
    int x, y, down;
    super_provider_mouse(&x, &y, &down);
    window.x = x, window.y = y, window.down = down;
    char key[256];
    for (int len; (len = super_provider_take_key(key, sizeof key)) > 0;) {
        add_key(text_of_bytes((unsigned char *)key, len));
    }
}

static void write_picture(void) {
    const char *path = getenv("SUPER_GUI_OUT");
    FILE *file = fopen(path ? path : "super-gui.ppm", "wb");
    if (!file) return;
    fprintf(file, "P6\n%d %d\n255\n", window.width, window.height);
    for (int64_t i = 0; i < (int64_t)window.width * window.height; i++) {
        uint32_t point = window.points[i];
        fwrite((unsigned char[]){point >> 16 & 255, point >> 8 & 255, point & 255}, 1, 3, file);
    }
    fclose(file);
}

LOCAL V host_sys_gui_open(V width, V height, V title) { return BOOL(open_window(width, height, title)); }

LOCAL V host_sys_window_open(V width, V height, V title) {
    bool is_open = open_window(width, height, title);
    return map(4, (V[]){
        text_from("width"), INT(window.width), text_from("height"), INT(window.height), text_from("title"), hold(window.title),
        text_from("headless"), BOOL(!is_open),
    });
}

LOCAL V host_sys_window_poll(void) {
    look_at_window();
    return map(4, (V[]){
        text_from("quit"), BOOL(window.quits), text_from("keys"), array(0, nullptr), text_from("mouse_x"), FLOAT((double)window.x),
        text_from("mouse_y"), FLOAT((double)window.y),
    });
}

LOCAL V host_sys_gui_present(V width, V height, V script) {
    resize(width, height);
    assign(&window.script, common_display(script));
    draw(window.script);
    const char *text = as_text(window.script)->bytes;
    if (super_provider_live()) {
        if ((int64_t)strlen(text) == as_text(window.script)->len) {
            super_provider_present(window.width, window.height, text, window.points, window.width, window.height);
        }
        look_at_window();
    }
    if (is_shown_as("ppm")) write_picture();
    return BOOL(true);
}

LOCAL V host_sys_gui_pixel(V a, V b) {
    int64_t x = whole(a), y = whole(b);
    bool is_inside = window.points && x >= 0 && y >= 0 && x < window.width && y < window.height;
    return INT(is_inside ? window.points[y * window.width + x] : 0);
}

LOCAL V host_sys_gui_last(void) { return window.script.tag == T_NONE ? text_from("") : hold(window.script); }

LOCAL V host_sys_gui_quit(void) {
    look_at_window();
    return BOOL(window.quits);
}

LOCAL V host_sys_gui_mouse_x(void) {
    look_at_window();
    return INT(window.x);
}

LOCAL V host_sys_gui_mouse_y(void) {
    look_at_window();
    return INT(window.y);
}

LOCAL V host_sys_gui_mouse_down(void) {
    look_at_window();
    return INT(window.down);
}

LOCAL V host_sys_gui_key(void) {
    look_at_window();
    if (window.keys.tag == T_NONE || list_length(window.keys) == 0) return text_from("");
    V key = element(window.keys, 0), rest = array(0, nullptr);
    for (int64_t i = 1; i < list_length(window.keys); i++) push(&rest, element(window.keys, i));
    assign(&window.keys, rest);
    return key;
}

LOCAL V host_sys_gui_click(void) {
    char name[256];
    int len = super_provider_take_click(name, sizeof name);
    return text_of_bytes((unsigned char *)name, len > 0 ? len : 0);
}

LOCAL V host_sys_gui_value(V v) {
    char value[1024];
    V name = common_display(v);
    int len = super_provider_value(as_text(name)->bytes, value, sizeof value);
    drop(name);
    return text_of_bytes((unsigned char *)value, len > 0 ? len : 0);
}

LOCAL V host_sys_gui_backend(void) { return text_from(super_provider_backend()); }

LOCAL V host_sys_gui_feed_key(V key) {
    add_key(common_display(key));
    return BOOL(true);
}

LOCAL V host_sys_gui_feed_mouse(V x, V y, V down) {
    window.x = whole(x), window.y = whole(y), window.down = whole(down);
    return BOOL(true);
}

LOCAL V host_sys_gui_feed_quit(V quits) {
    window.quits = whole(quits) != 0;
    return BOOL(true);
}

LOCAL V host_sys_gui_reset(void) {
    super_provider_close();
    free(window.points);
    drop(window.title);
    drop(window.script);
    drop(window.keys);
    memset(&window, 0, sizeof window);
    window.title = window.script = window.keys = NONE;
    return BOOL(true);
}
