// 09_matmul_tiled — 256×256 f64 cache-tiled multiply
const std = @import("std");

// Without it the program fills 256 KiB for a signal stack before it begins.
pub const std_options: std.Options = .{ .signal_stack_size = null };

const N = 256;
const TILE = 32;
const ROWS = 4;
const Strip = @Vector(TILE, f64);

var A: [N * N]f64 = undefined;
var B: [N * N]f64 = undefined;
var C: [N * N]f64 = undefined;

/// Adds the product of ROWS rows of a tile of A and the tile `b` to C; the sums stay in registers.
fn multiply(a: [*]const f64, b: *const [TILE]Strip, c: [*]f64) void {
    var sum: [ROWS]Strip = undefined;
    inline for (0..ROWS) |r| sum[r] = c[r * N ..][0..TILE].*;
    for (b, 0..) |strip, k| {
        inline for (0..ROWS) |r| {
            const ark: Strip = @splat(a[r * N + k]);
            sum[r] = @mulAdd(Strip, ark, strip, sum[r]);
        }
    }
    inline for (0..ROWS) |r| c[r * N ..][0..TILE].* = sum[r];
}

fn emit(cs: i64) !void {
    var io: std.Io.Threaded = .init_single_threaded;
    var buf: [64]u8 = undefined;
    const s = try std.fmt.bufPrint(&buf, "CHECKSUM={d}\n", .{cs});
    try std.Io.File.stdout().writeStreamingAll(io.io(), s);
}

pub fn main() !void {
    for (&A, &B, &C, 0..) |*a, *b, *c, at| {
        const i: u32 = @intCast(at);
        a.* = @as(f64, @floatFromInt((i * 17) % 100)) / 100.0;
        b.* = @as(f64, @floatFromInt((i * 31) % 100)) / 100.0;
        c.* = 0.0;
    }
    var jj: usize = 0;
    while (jj < N) : (jj += TILE) {
        var kk: usize = 0;
        while (kk < N) : (kk += TILE) {
            // Rows of B lie 2 KiB apart and would push each other out of the cache, so the tile gets its own place.
            var tile: [TILE]Strip = undefined;
            for (&tile, kk..) |*strip, k| strip.* = B[k * N + jj ..][0..TILE].*;
            var i: usize = 0;
            while (i < N) : (i += ROWS) multiply(A[i * N + kk ..].ptr, &tile, C[i * N + jj ..].ptr);
        }
    }
    var fro: f64 = 0.0;
    for (&C) |v| fro += v * v;
    try emit(@intFromFloat(@floor(@sqrt(fro) * 1000.0)));
}
