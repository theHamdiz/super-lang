// 05_parallel_mapreduce — word + 3-gram frequencies over a generated corpus: the parts of the text are
// counted in tables of their own, which are added up. One thread does it all: starting more takes longer
// than the work.
const std = @import("std");

// Without it the program fills 256 KiB for a signal stack before it begins.
pub const std_options: std.Options = .{ .signal_stack_size = null };

const CORPUS = 65536;
const BUCKETS = 65536;
const PARTS = 32;
const WORDS = [_][]const u8{
    "alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf", "hotel", "india", "juliet",
};

const Entry = packed struct(u64) { count: u32 = 0, key: u32 = 0 };

/// A free entry has the count 0. `used` lists the others, so that nobody has to look for them.
const Table = struct {
    entries: [BUCKETS]Entry = @splat(.{}),
    used: [BUCKETS]u16 = @splat(0),
    len: usize = 0,

    fn bump(self: *Table, key: u32, add: u32) void {
        var at: u16 = @truncate(key);
        while (self.entries[at].count != 0 and self.entries[at].key != key) at +%= 1;
        const entry = &self.entries[at];
        if (entry.count == 0) {
            self.used[self.len] = at;
            self.len += 1;
        }
        entry.* = .{ .key = key, .count = entry.count + add };
    }

    /// Takes an entry out of the table; any order will do, as they all leave.
    fn pop(self: *Table) ?Entry {
        if (self.len == 0) return null;
        self.len -= 1;
        const at = self.used[self.len];
        defer self.entries[at] = .{};
        return self.entries[at];
    }

    /// Counts words and their first three letters. The FNV-1a hash of these is on the way to that of the word.
    fn scan(self: *Table, text: []const u8) void {
        var i: usize = 0;
        while (i < text.len) : (i += 1) {
            var h: u32 = 2166136261;
            const start = i;
            while (i < text.len and std.ascii.isLower(text[i])) : (i += 1) {
                h = (h ^ text[i]) *% 16777619;
                if (i == start + 2) self.bump(h ^ 0xC0FFEE, 1);
            }
            if (i > start) self.bump(h, 1);
        }
    }

    /// All counts, the highest one and its smallest key, as one number. Empties the table.
    fn summary(self: *Table) i64 {
        var total: i64 = 0;
        var best = Entry{};
        while (self.pop()) |entry| {
            total += entry.count;
            if (entry.count > best.count or (entry.count == best.count and entry.key < best.key)) best = entry;
        }
        return total ^ (@as(i64, best.count) * 1315423911) ^ best.key;
    }
};

fn emit(cs: i64) !void {
    var io: std.Io.Threaded = .init_single_threaded;
    var buf: [64]u8 = undefined;
    const s = try std.fmt.bufPrint(&buf, "CHECKSUM={d}\n", .{cs});
    try std.Io.File.stdout().writeStreamingAll(io.io(), s);
}

var part: Table = .{};
var all: Table = .{};

pub fn main() !void {
    var text: [CORPUS]u8 = undefined;
    var rng: u64 = 370945;
    var off: usize = 0;
    while (off + 16 < CORPUS) {
        rng = (rng *% 1103515245 +% 12345) % 2147483648;
        const w = WORDS[rng % 10];
        @memcpy(text[off..][0..w.len], w);
        off += w.len;
        text[off] = ' ';
        off += 1;
    }
    @memset(text[off..], 'x');

    var pieces = std.mem.window(u8, &text, CORPUS / PARTS, CORPUS / PARTS);
    while (pieces.next()) |piece| {
        part.scan(piece);
        while (part.pop()) |entry| all.bump(entry.key, entry.count);
    }
    // The parts cut words in two, so the checksum comes from one more pass over the whole text.
    if (all.summary() == 0) return error.Empty;
    all.scan(&text);
    try emit(all.summary());
}
