// 17_ai_tensor_hnsw_search — fixed-point (Q10) transformer blocks (causal attention, softmax,
// ReLU FFN, RMS norm) on 12 sequences, then brute-force top-10 cosine search over 4096 unit
// vectors of dim 32 using the pooled embeddings as queries. Integer-only => bit-exact everywhere.
// Build: zig build-exe -OReleaseFast algo.zig
const std = @import("std");
pub const std_options: std.Options = .{ .signal_stack_size = null };

const MOD: i64 = 1_000_000_007;
const BIAS: i64 = 1 << 40;
const D = 32;
const T = 16;
const FF = 64;
const LAYERS = 2;
const SEQS = 12;
const NV = 4096;
const K = 10;
const P = std.math.maxInt(u31);

fn Vec(comptime n: usize) type {
    return @Vector(n, i32);
}
/// The same number in every lane.
inline fn all(comptime V: type, v: anytype) V {
    return @splat(v);
}

/// D random numbers drawn side by side: the next ones, and the factor that leads to those after them.
const Lcg = struct {
    next: Lanes,
    jump: u32,

    const Lanes = @Vector(D, u32);
    const Wide = @Vector(D, u64);

    /// a * b modulo P = 2^31 - 1: the bits above the 31st count once more from below.
    inline fn mulmod(a: Lanes, b: u32) Lanes {
        const x = @as(Wide, a) * all(Wide, b);
        const r: Lanes = @intCast((x & all(Wide, P)) + (x >> @splat(31)));
        return @min(r, r -% all(Lanes, P));
    }

    fn init(seed: u32) Lcg {
        var first: [D]u32 = undefined;
        var s: u64 = seed;
        var jump: u64 = 1;
        for (&first) |*next| {
            s = s * 48271 % P;
            next.* = @intCast(s);
            jump = jump * 48271 % P;
        }
        return .{ .next = first, .jump = @intCast(jump) };
    }

    /// Fills `out` with numbers from -half to half.
    fn draw(self: *Lcg, out: anytype, comptime half: i32) void {
        const rows: [][D]i16 = @ptrCast(out);
        for (rows) |*row| {
            const v: Vec(D) = @intCast(self.next % all(Lanes, 2 * half + 1));
            row.* = @as(@Vector(D, i16), @intCast(v - all(Vec(D), half)));
            self.next = mulmod(self.next, self.jump);
        }
    }
};

/// Exact, as an f64 holds every `n` here.
fn isqrt(n: i64) i32 {
    return @intFromFloat(@sqrt(@as(f64, @floatFromInt(n))));
}

/// exp(-f/1024) in Q10 for f in [0,1024] via 6-term Taylor series.
inline fn expFrac(f: Vec(T)) Vec(T) {
    var term = all(Vec(T), 1024);
    var sum = term;
    inline for (1..7) |k| {
        term = @divTrunc((term * f) >> @splat(10), all(Vec(T), k));
        if (k & 1 == 1) sum -= term else sum += term;
    }
    return @max(sum, all(Vec(T), 0));
}

/// exp(x/1024) in Q10 for x <= 0; `e1` is exp(-1).
fn expQ(x: Vec(T), e1: Vec(T)) Vec(T) {
    const n = -x >> @splat(10);
    var r = expFrac(-x & all(Vec(T), 1023));
    inline for (0..15) |i| r = @select(i32, n > all(Vec(T), i), (r * e1) >> @splat(10), r);
    return @select(i32, n >= all(Vec(T), 16), all(Vec(T), 0), r);
}

/// y = x * w >> 10
fn matmul(
    comptime din: usize,
    comptime dout: usize,
    x: *const [T]Vec(din),
    w: *const [din][dout]i16,
    y: *[T]Vec(dout),
) void {
    for (x, y) |row, *out| {
        var s = all(Vec(dout), 0);
        inline for (0..din) |i| s += all(Vec(dout), row[i]) * @as(Vec(dout), @as(@Vector(dout, i16), w[i]));
        out.* = s >> @splat(10);
    }
}

const Hidden = [T]Vec(D);

fn addNorm(h: *Hidden, more: *const Hidden) void {
    const Wide = @Vector(D, i64);
    for (h, more) |*row, m| {
        const v: Wide = row.* + m;
        const inv = @divTrunc(1 << 20, isqrt(@divTrunc(@reduce(.Add, v * v), D)) + 1);
        row.* = @intCast((v * all(Wide, inv)) >> @splat(10));
    }
}

const Layer = struct {
    wq: [D][D]i16,
    wk: [D][D]i16,
    wv: [D][D]i16,
    wo: [D][D]i16,
    w1: [D][FF]i16,
    w2: [FF][D]i16,
};

fn block(ly: *const Layer, h: *Hidden, e1: Vec(T)) void {
    var q: Hidden = undefined;
    var k: Hidden = undefined;
    var v: Hidden = undefined;
    var at: Hidden = undefined;
    var o: Hidden = undefined;
    var f: [T]Vec(FF) = undefined;
    matmul(D, D, h, &ly.wq, &q);
    matmul(D, D, h, &ly.wk, &k);
    matmul(D, D, h, &ly.wv, &v);
    for (0..T) |t| {
        var score: [T]i32 = @splat(-(1 << 30)); // what comes later gets no weight
        for (0..t + 1) |j| score[j] = @reduce(.Add, q[t] * k[j]) >> 13;
        const best = @reduce(.Max, @as(Vec(T), score));
        const prob = expQ(@as(Vec(T), score) - all(Vec(T), best), e1);
        const share: [T]i32 = @divTrunc(prob * all(Vec(T), 1024), all(Vec(T), @reduce(.Add, prob)));
        var mix = all(Vec(D), 0);
        for (0..t + 1) |j| mix += all(Vec(D), share[j]) * v[j];
        at[t] = mix >> @splat(10);
    }
    matmul(D, D, &at, &ly.wo, &o);
    addNorm(h, &o);
    matmul(D, FF, h, &ly.w1, &f);
    for (&f) |*x| x.* = @max(x.*, all(Vec(FF), 0));
    matmul(FF, D, &f, &ly.w2, &o);
    addNorm(h, &o);
}

inline fn dot(a: *const [D]i16, b: *const [D]i16) i32 {
    return @reduce(.Add, @as(Vec(D), @as(@Vector(D, i16), a.*)) * @as(Vec(D), @as(@Vector(D, i16), b.*)));
}

fn normalize(v: *[D]i16) void {
    const inv = @divTrunc(1 << 20, isqrt(dot(v, v)) + 1);
    const wide: Vec(D) = @as(@Vector(D, i16), v.*);
    v.* = @as(@Vector(D, i16), @intCast((wide * all(Vec(D), inv)) >> @splat(10)));
}

var layers: [LAYERS]Layer = undefined;
var db: [NV][D]i16 = undefined;
var cs: i64 = 0;

fn fold(v: i64) void {
    cs = @mod(cs * 131 + v + BIAS, MOD);
}

pub fn main() !void {
    var rng: Lcg = .init(17017);
    const e1 = expFrac(@splat(1024));
    for (&layers) |*ly| {
        inline for (.{ &ly.wq, &ly.wk, &ly.wv, &ly.wo, &ly.w1, &ly.w2 }) |w| rng.draw(w, 128);
    }
    for (&db) |*row| {
        rng.draw(row, 1024);
        normalize(row);
    }
    for (0..SEQS) |_| {
        var start: [T][D]i16 = undefined;
        rng.draw(&start, 1024);
        var h: Hidden = undefined;
        for (&h, start) |*row, first| row.* = @as(@Vector(D, i16), first);
        for (&layers) |*ly| block(ly, &h, e1);
        var sum = all(Vec(D), 0);
        for (h) |row| sum += row;
        var query: [D]i16 = @as(@Vector(D, i16), @intCast(sum >> @splat(4)));
        for (query) |v| fold(v);
        normalize(&query);
        var top_s: [K]i32 = @splat(std.math.minInt(i32));
        var top_i: [K]usize = undefined;
        for (&db, 0..) |*row, i| {
            const sc = dot(&query, row);
            if (sc <= top_s[K - 1]) continue;
            var p: usize = K - 1;
            while (p > 0 and top_s[p - 1] < sc) : (p -= 1) {
                top_s[p] = top_s[p - 1];
                top_i[p] = top_i[p - 1];
            }
            top_s[p] = sc;
            top_i[p] = i;
        }
        for (top_i, top_s) |i, score| {
            fold(@intCast(i));
            fold(score);
        }
    }
    var io: std.Io.Threaded = .init_single_threaded; // its set-up costs nothing
    var buf: [64]u8 = undefined;
    var w = std.Io.File.stdout().writer(io.io(), &buf);
    try w.interface.print("CHECKSUM={d}\n", .{cs});
    try w.interface.flush();
}
