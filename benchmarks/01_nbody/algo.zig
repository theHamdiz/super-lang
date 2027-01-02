// 01_nbody — 64 bodies × 500 steps, soft gravity, SoA
const std = @import("std");

// Without it the program fills 256 KiB for a signal stack before it begins.
pub const std_options: std.Options = .{ .signal_stack_size = null };

const N = 64;
const STEPS = 500;
const DT: f64 = 0.001;
const SOFT: f64 = 0.01;
const V = @Vector(N, f64);

inline fn splat(v: f64) V {
    return @splat(v);
}

const Lcg = struct {
    s: u64,
    inline fn nextU(self: *Lcg) u32 {
        self.s = (self.s *% 1103515245 +% 12345) % 2147483648;
        return @truncate(self.s);
    }
    inline fn nextF(self: *Lcg) f64 {
        return @as(f64, @floatFromInt(self.nextU())) / 2147483648.0;
    }
};

fn emit(cs: i64) !void {
    var io: std.Io.Threaded = .init_single_threaded;
    var buf: [64]u8 = undefined;
    const s = try std.fmt.bufPrint(&buf, "CHECKSUM={d}\n", .{cs});
    try std.Io.File.stdout().writeStreamingAll(io.io(), s);
}

pub fn main() !void {
    var rng = Lcg{ .s = 12648430 };
    var x: [N]f64 = undefined;
    var y: [N]f64 = undefined;
    var vx: [N]f64 = undefined;
    var vy: [N]f64 = undefined;
    var m: [N]f64 = undefined;
    for (0..N) |i| {
        x[i] = rng.nextF() * 2.0 - 1.0;
        y[i] = rng.nextF() * 2.0 - 1.0;
        vx[i] = (rng.nextF() - 0.5) * 0.01;
        vy[i] = (rng.nextF() - 0.5) * 0.01;
        m[i] = 0.5 + rng.nextF();
    }
    for (0..STEPS) |_| {
        // One step pulls all bodies towards body `j` at once: each sum keeps its order.
        const px: V = x;
        const py: V = y;
        var ax: V = @splat(0.0);
        var ay: V = @splat(0.0);
        for (&x, &y, &m) |xj, yj, mj| {
            const dx = splat(xj) - px;
            const dy = splat(yj) - py;
            const inv = splat(1.0) / @sqrt(dx * dx + dy * dy + splat(SOFT));
            const pull = splat(mj) * inv * inv * inv;
            ax += dx * pull;
            ay += dy * pull;
        }
        vx = @as(V, vx) + ax * splat(DT);
        vy = @as(V, vy) + ay * splat(DT);
        x = px + @as(V, vx) * splat(DT);
        y = py + @as(V, vy) * splat(DT);
    }
    var cs: i64 = 0;
    for (0..N) |i| {
        cs += @as(i64, @intFromFloat(@floor(x[i] * 1000.0)));
        cs += @as(i64, @intFromFloat(@floor(y[i] * 1000.0)));
        cs += @as(i64, @intFromFloat(@floor(vx[i] * 1e6)));
    }
    try emit(cs);
}
