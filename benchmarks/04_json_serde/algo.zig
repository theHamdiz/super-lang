// 04_json_serde — 10k orders written as one JSON text and parsed again; std.json takes much longer
const std = @import("std");

// Without it the program fills 256 KiB for a signal stack before it begins.
pub const std_options: std.Options = .{ .signal_stack_size = null };

const N = 10_000;
const WORDS = [8][]const u8{
    "plain text", "say \"hi\"",        "C:\\temp\\", "line\nbreak",
    "tab\there",  "caf\u{e9} au lait", "a/b & <c>",  "\x01mark",
};

/// So many bytes of a text are looked at together. As many zeros follow each text, so that this works everywhere.
const BLOCK = 64;
const Block = @Vector(BLOCK, u8);

/// `note` is the place of the note in the buffer that holds all of them.
const Order = struct { id: u32 = 0, total: u32 = 0, qty: u32 = 0, note: u32 = 0, note_len: u32 = 0 };

/// The letter after the backslash for a byte that has a short escape, and the byte for such a letter.
const PAIRS = "\"\"\\\\\nn\tt\rr\x08b\x0cf";
const ESCAPE = table(PAIRS, 0);
const UNESCAPE = table(PAIRS ++ "//", 1);

fn table(comptime pairs: []const u8, comptime from: usize) [256]u8 {
    var t: [256]u8 = @splat(0);
    var i: usize = 0;
    while (i < pairs.len) : (i += 2) t[pairs[i + from]] = pairs[i + 1 - from];
    return t;
}

var rng: u64 = 4861952;

fn lcg() u32 {
    rng = (rng * 1103515245 + 12345) % 2147483648;
    return @intCast(rng);
}

/// How many bytes come before the first that JSON escapes: a quote, a backslash or a control character.
inline fn plainBytes(bytes: Block) usize {
    const quote: u64 = @bitCast(bytes == @as(Block, @splat('"')));
    const slash: u64 = @bitCast(bytes == @as(Block, @splat('\\')));
    const control: u64 = @bitCast(bytes < @as(Block, @splat(' ')));
    return @ctz(quote | slash | control);
}

// ---- writing ----

const Writer = struct {
    out: [*]u8,
    len: usize = 0,

    inline fn put(w: *Writer, bytes: []const u8) void {
        @memcpy(w.out[w.len..][0..bytes.len], bytes);
        w.len += bytes.len;
    }

    fn putInt(w: *Writer, value: u32) void {
        var digits: [10]u8 = undefined;
        var first: usize = 10;
        var v = value;
        while (true) {
            first -= 1;
            digits[first] = '0' + @as(u8, @intCast(v % 10));
            v /= 10;
            if (v == 0) break;
        }
        for (digits[first..]) |digit| {
            w.out[w.len] = digit;
            w.len += 1;
        }
    }

    fn putString(w: *Writer, string: [*]const u8, len: usize) void {
        w.put("\"");
        var at: usize = 0;
        while (true) {
            // Copying the whole block is faster than copying the right number of bytes.
            const bytes: Block = string[at..][0..BLOCK].*;
            w.out[w.len..][0..BLOCK].* = bytes;
            const plain = plainBytes(bytes);
            w.len += @min(plain, len - at);
            at += plain;
            if (at >= len) break;
            if (plain == BLOCK) continue;
            const c = string[at];
            at += 1;
            if (ESCAPE[c] != 0) {
                w.put(&.{ '\\', ESCAPE[c] });
            } else {
                w.put("\\u00" ++ .{ std.fmt.digitToChar(c >> 4, .lower), std.fmt.digitToChar(c & 15, .lower) });
            }
        }
        w.put("\"");
    }
};

/// An order takes at most 64 bytes and 6 for each byte of the note; what is not used costs no memory.
fn encode(alloc: std.mem.Allocator, orders: []const Order, notes: []const u8) ![]u8 {
    const text = try alloc.alloc(u8, 64 * orders.len + 6 * notes.len + 2 * BLOCK);
    var w = Writer{ .out = text.ptr };
    w.put("{\"orders\":[");
    for (orders, 0..) |o, i| {
        if (i > 0) w.put(",");
        w.put("{\"id\":");
        w.putInt(o.id);
        w.put(",\"note\":");
        w.putString(notes.ptr + o.note, o.note_len);
        w.put(",\"qty\":");
        w.putInt(o.qty);
        w.put(",\"total\":");
        w.putInt(o.total);
        w.put("}");
    }
    w.put("]}");
    @memset(text[w.len..][0..BLOCK], 0);
    return text[0..w.len];
}

// ---- parsing ----

/// Reads a text with zeros after it, which end every loop. Strings are decoded where they stand, as they
/// never get longer.
const Reader = struct {
    text: [*]u8,
    at: usize = 0,

    inline fn take(r: *Reader) u8 {
        r.at += 1;
        return r.text[r.at - 1];
    }

    inline fn skipSpace(r: *Reader) void {
        while (r.text[r.at] == ' ' or r.text[r.at] == '\n' or r.text[r.at] == '\t' or r.text[r.at] == '\r') r.at += 1;
    }

    /// Whether `c` comes next; if so, it is read.
    inline fn nextIs(r: *Reader, c: u8) bool {
        r.skipSpace();
        const found = r.text[r.at] == c;
        r.at += @intFromBool(found);
        return found;
    }

    inline fn expect(r: *Reader, c: u8) !void {
        if (!r.nextIs(c)) return error.UnexpectedCharacter;
    }

    fn int(r: *Reader) !u32 {
        r.skipSpace();
        const start = r.at;
        var v: u64 = 0;
        while (std.ascii.isDigit(r.text[r.at]) and v <= std.math.maxInt(u32)) v = v * 10 + r.take() - '0';
        if (r.at == start) return error.ExpectedNumber;
        return std.math.cast(u32, v) orelse error.NumberTooLarge;
    }

    fn hex4(r: *Reader) !u21 {
        var v: u21 = 0;
        for (0..4) |_| v = v << 4 | try std.fmt.charToDigit(r.take(), 16);
        return v;
    }

    /// Reads the digits of a \u escape and puts the character at `to`: how many bytes it takes.
    fn unicode(r: *Reader, to: usize) !u3 {
        var v = try r.hex4();
        if (v >= 0xd800 and v < 0xdc00 and r.text[r.at] == '\\' and r.text[r.at + 1] == 'u') {
            r.at += 2;
            const low = try r.hex4();
            if (low < 0xdc00 or low >= 0xe000) return error.LoneSurrogate;
            v = 0x10000 + ((v - 0xd800) << 10) + (low - 0xdc00);
        }
        return std.unicode.utf8Encode(v, r.text[to..][0..4]);
    }

    fn string(r: *Reader) ![]const u8 {
        try r.expect('"');
        const start = r.at;
        var to = start;
        while (true) {
            const plain = plainBytes(r.text[r.at..][0..BLOCK].*);
            if (to != r.at) std.mem.copyForwards(u8, r.text[to..][0..plain], r.text[r.at..][0..plain]);
            to += plain;
            r.at += plain;
            if (plain == BLOCK) continue;
            switch (r.take()) {
                '"' => return r.text[start..to],
                '\\' => {},
                else => return error.StringWithoutEnd,
            }
            const letter = r.take();
            if (UNESCAPE[letter] != 0) {
                r.text[to] = UNESCAPE[letter];
                to += 1;
            } else if (letter == 'u') {
                to += try r.unicode(to);
            } else return error.UnknownEscape;
        }
    }

    fn order(r: *Reader) !Order {
        var o = Order{};
        try r.expect('{');
        if (r.nextIs('}')) return o;
        while (true) {
            const key = try r.string();
            try r.expect(':');
            if (std.mem.eql(u8, key, "id")) {
                o.id = try r.int();
            } else if (std.mem.eql(u8, key, "total")) {
                o.total = try r.int();
            } else if (std.mem.eql(u8, key, "qty")) {
                o.qty = try r.int();
            } else if (std.mem.eql(u8, key, "note")) {
                const note = try r.string();
                o.note = @intCast(note.ptr - r.text);
                o.note_len = @intCast(note.len);
            } else return error.UnknownKey;
            if (!r.nextIs(',')) break;
        }
        try r.expect('}');
        return o;
    }
};

/// The notes of the orders are in `text` afterwards.
fn decode(alloc: std.mem.Allocator, text: []u8) ![]Order {
    var r = Reader{ .text = text.ptr };
    var orders: std.ArrayList(Order) = .empty;
    try r.expect('{');
    if (!std.mem.eql(u8, try r.string(), "orders")) return error.UnknownKey;
    try r.expect(':');
    try r.expect('[');
    if (!r.nextIs(']')) {
        while (true) {
            try orders.append(alloc, try r.order());
            if (!r.nextIs(',')) break;
        }
        try r.expect(']');
    }
    try r.expect('}');
    r.skipSpace();
    if (r.at != text.len) return error.TextAfterEnd;
    return orders.items;
}

pub fn main() !void {
    const alloc = std.heap.page_allocator;
    const made = try alloc.alloc(Order, N);
    var notes = try std.ArrayList(u8).initCapacity(alloc, 32 * N + BLOCK);
    for (made) |*o| {
        o.* = .{ .id = lcg() % 1000000, .total = lcg() % 100000, .qty = lcg() % 8 + 1 };
        o.note = @intCast(notes.items.len);
        notes.appendSliceAssumeCapacity(WORDS[lcg() / 256 % 8]);
        notes.appendSliceAssumeCapacity(", ");
        notes.appendSliceAssumeCapacity(WORDS[lcg() / 256 % 8]);
        o.note_len = @as(u32, @intCast(notes.items.len)) - o.note;
    }
    notes.appendNTimesAssumeCapacity(0, BLOCK);

    const text = try encode(alloc, made, notes.items);
    var cs: i64 = @intCast(text.len);
    for (try decode(alloc, text)) |o| {
        cs += 2 * (@as(i64, o.id) + o.total + o.qty * 17) + o.note_len;
        cs += text[o.note + o.note_len - 1];
    }

    var io: std.Io.Threaded = .init_single_threaded;
    var buf: [64]u8 = undefined;
    const line = try std.fmt.bufPrint(&buf, "CHECKSUM={d}\n", .{cs});
    try std.Io.File.stdout().writeStreamingAll(io.io(), line);
}
