// 07_crc32 — IEEE CRC32 on expanded LCG-scrambled block
const std = @import("std");

// Without it the program fills 256 KiB for a signal stack before it begins.
pub const std_options: std.Options = .{ .signal_stack_size = null };

const SEED = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ..";

const Block = @Vector(2, u64);

/// One byte after the other, without a table: for the last few.
fn crcBytes(start: u32, data: []const u8) u32 {
    var crc = start;
    for (data) |b| {
        crc ^= b;
        for (0..8) |_| crc = crc >> 1 ^ (0xEDB88320 & -%(crc & 1));
    }
    return crc;
}

/// The product without carry of the lower halves (`which` 0x00) or the upper ones (0x11).
inline fn multiply(a: Block, b: Block, comptime which: u8) Block {
    return asm ("vpclmulqdq %[which], %[b], %[a], %[out]"
        : [out] "=x" (-> Block),
        : [a] "x" (a),
          [b] "x" (b),
          [which] "i" (which),
    );
}

/// A block of 16 bytes stands for all bytes before it: multiplying its halves without carry by two powers
/// of x moves it over the next block. What the last one leaves is found byte by byte. For 16 bytes and more.
fn crc32(data: []const u8) u32 {
    const powers = Block{ 0x01751997d0, 0x00ccaa009e };
    var block: Block = @bitCast(data[0..16].*);
    block[0] ^= 0xFFFF_FFFF;
    var i: usize = 16;
    while (i + 16 <= data.len) : (i += 16) {
        const next: Block = @bitCast(data[i..][0..16].*);
        block = multiply(block, powers, 0x00) ^ multiply(block, powers, 0x11) ^ next;
    }
    return ~crcBytes(crcBytes(0, &@as([16]u8, @bitCast(block))), data[i..]);
}

fn emit(cs: i64) !void {
    var io: std.Io.Threaded = .init_single_threaded;
    var buf: [64]u8 = undefined;
    const s = try std.fmt.bufPrint(&buf, "CHECKSUM={d}\n", .{cs});
    try std.Io.File.stdout().writeStreamingAll(io.io(), s);
}

pub fn main() !void {
    const alloc = std.heap.page_allocator;
    const block_len = SEED.len << 6;
    const block = try alloc.alloc(u8, block_len);
    defer alloc.free(block);
    @memcpy(block[0..SEED.len], SEED);
    var cur: usize = SEED.len;
    for (0..6) |_| {
        @memcpy(block[cur..][0..cur], block[0..cur]);
        cur *= 2;
    }

    var rng: u64 = 8137778;
    var acc: i64 = 0;
    for (0..4096) |i| {
        rng = (rng *% 1103515245 +% 12345) % 2147483648;
        acc += @as(i64, @intCast(rng % 255)) + @as(i64, block[i % block_len]);
    }

    const payload = try alloc.alloc(u8, block_len * 9);
    defer alloc.free(payload);
    for (0..9) |r| @memcpy(payload[r * block_len ..][0..block_len], block);

    const c1 = crc32(payload);
    const c2 = crc32(block);
    const cs: i64 = @as(i64, c1) + @as(i64, c2) + @rem(acc, 1000);
    try emit(cs);
}
