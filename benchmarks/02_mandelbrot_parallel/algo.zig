// 02_mandelbrot — 1024×1024 maxiter 128, threads take every n-th row, 32 points of a row at a time
const std = @import("std");
// Without it every thread fills 256 KiB for a signal stack before it begins.
pub const std_options: std.Options = .{ .signal_stack_size = null };

const W = 1024;
const H = 1024;
const MAXIT = 128;
const LANES = 32;
const MAX_THREADS = 64;

const Reals = @Vector(LANES, f64);

inline fn splat(v: f64) Reals {
    return @splat(v);
}

/// A block of points runs until the last of them has escaped; `inside` holds those still counting.
fn row(y: usize) u64 {
    const cy = splat((@as(f64, @floatFromInt(y)) / H) * 2.0 - 1.0);
    const steps: Reals = @floatFromInt(std.simd.iota(u16, LANES));
    var sum: u64 = 0;
    var x: usize = 0;
    while (x < W) : (x += LANES) {
        const cx = (splat(@floatFromInt(x)) + steps) / splat(W) * splat(3.5) - splat(2.5);
        var zx = splat(0.0);
        var zy = splat(0.0);
        var inside: @Vector(LANES, bool) = @splat(true);
        for (0..MAXIT) |_| {
            const zx2 = zx * zx;
            const zy2 = zy * zy;
            inside = inside & (zx2 + zy2 <= splat(4.0));
            const left = std.simd.countTrues(inside);
            if (left == 0) break;
            sum += left;
            zy = splat(2.0) * zx * zy + cy;
            zx = zx2 - zy2 + cx;
        }
    }
    return sum;
}

fn work(first: usize, step: usize, sum: *u64) void {
    var own: u64 = 0;
    var y = first;
    while (y < H) : (y += step) own += row(y);
    sum.* = own;
}

fn emit(cs: u64) !void {
    var io: std.Io.Threaded = .init_single_threaded;
    var buf: [64]u8 = undefined;
    const s = try std.fmt.bufPrint(&buf, "CHECKSUM={d}\n", .{cs});
    try std.Io.File.stdout().writeStreamingAll(io.io(), s);
}

pub fn main() !void {
    // Two hardware threads share the vector units of one core.
    const n = std.math.clamp((std.Thread.getCpuCount() catch 1) / 2, 1, MAX_THREADS);
    var sums: [MAX_THREADS]u64 = undefined;
    var threads: [MAX_THREADS]std.Thread = undefined;
    for (1..n) |t| threads[t] = try std.Thread.spawn(.{ .stack_size = 128 * 1024 }, work, .{ t, n, &sums[t] });
    work(0, n, &sums[0]);
    var cs = sums[0];
    for (threads[1..n], sums[1..n]) |thread, *sum| {
        thread.join();
        cs += sum.*;
    }
    try emit(cs);
}
