// 13_polars_data_pipeline — 64k orders: filter -> inner join -> group_by aggregates -> rolling-mean window
const std = @import("std");
pub const std_options: std.Options = .{ .signal_stack_size = null };

const ROWS: comptime_int = 64000;
const CUSTOMERS: comptime_int = 2000;
const KNOWN: comptime_int = 1800;
const REGIONS: comptime_int = 16;
const WINDOW: comptime_int = 8;
const AMT_FLOOR: comptime_float = 20.0;
const QTY_FLOOR: comptime_int = 1;
const ROLL_SCALE: comptime_float = 1024.0;

const LANES = 16; // rows generated side by side
const Lanes = @Vector(LANES, u32);

/// One step of the generator, modulo 2^31; the random bits are above the lowest eight.
fn lcg(s: anytype) @TypeOf(s) {
    return if (@TypeOf(s) == u32) step(s, 1103515245, 12345) else step(s, @splat(1103515245), @splat(12345));
}
fn step(s: anytype, mul: @TypeOf(s), add: @TypeOf(s)) @TypeOf(s) {
    const mask = std.math.maxInt(u31);
    return (s *% mul +% add) & if (@TypeOf(s) == u32) mask else @as(Lanes, @splat(mask));
}
/// A number below `n` in every lane.
fn pick(s: Lanes, n: u32) Lanes {
    return (s >> @splat(8)) % @as(Lanes, @splat(n));
}

const Group = struct {
    tot: i64 = 0,
    n: usize = 0,
    mx: u16 = 0,
    sum_amt: f64 = 0.0,
    ring: [WINDOW]f64 = @splat(0.0),
};

// The columns, each as narrow as its values allow; an f32 holds every multiple of 1/4 here exactly.
var cust: [ROWS]u16 = undefined;
var amtq: [ROWS]u16 = undefined;
var qty: [ROWS]u8 = undefined;
var amt: [ROWS]f32 = undefined;

/// Fills the rows and returns the state after them. Every lane jumps LANES rows, of three numbers each, at once.
fn generate(seed: u32) u32 {
    var rng = seed;
    var first: [LANES]u32 = undefined;
    var mul: u32 = 1;
    var add: u32 = 0;
    for (&first) |*s| {
        s.* = rng;
        for (0..3) |_| {
            rng = lcg(rng);
            add = lcg(add);
            mul = step(mul, 1103515245, 0);
        }
    }
    var state: Lanes = first;
    var i: usize = 0;
    while (i < ROWS) : (i += LANES) {
        const c = lcg(state);
        const q = lcg(c);
        const p = lcg(q);
        const amount = @as(Lanes, @splat(1)) + pick(q, 9);
        const total = amount * pick(p, 400);
        cust[i..][0..LANES].* = @as(@Vector(LANES, u16), @intCast(pick(c, CUSTOMERS)));
        qty[i..][0..LANES].* = @as(@Vector(LANES, u8), @intCast(amount));
        amtq[i..][0..LANES].* = @as(@Vector(LANES, u16), @intCast(total));
        const quarters: @Vector(LANES, f32) = @floatFromInt(total);
        amt[i..][0..LANES].* = quarters * @as(@Vector(LANES, f32), @splat(0.25));
        state = step(state, @splat(mul), @splat(add));
    }
    return state[0];
}

pub fn main() !void {
    var rng = generate(130013);
    // dimension table: direct-address hash on customer id, -1 for an unknown customer
    var region_of: [CUSTOMERS]i8 = @splat(-1);
    for (region_of[0..KNOWN]) |*region| {
        rng = lcg(rng);
        region.* = @intCast((rng >> 8) % REGIONS);
    }

    var big: i64 = 0;
    var joined: i64 = 0;
    var roll_sum: i64 = 0;
    var roll_cnt: i64 = 0;
    var groups: [REGIONS]Group = @splat(.{});
    for (0..ROWS) |i| {
        if (!(amt[i] >= AMT_FLOOR and qty[i] > QTY_FLOOR)) continue;
        big += 1;
        const r = region_of[cust[i]];
        if (r < 0) continue;
        joined += 1;
        const g = &groups[@intCast(r)];
        g.tot += amtq[i];
        g.sum_amt += amt[i];
        g.mx = @max(g.mx, amtq[i]);
        g.ring[g.n % WINDOW] = amt[i];
        g.n += 1;
        if (g.n >= WINDOW) {
            var s: f64 = 0.0;
            inline for (0..WINDOW) |k| s += g.ring[(g.n + k) % WINDOW];
            roll_sum += @as(i64, @intFromFloat(@floor(s / @as(f64, WINDOW) * ROLL_SCALE)));
            roll_cnt += 1;
        }
    }
    var cs: i64 = big + joined * 3;
    for (groups, 0..) |g, r| {
        if (g.n == 0) continue;
        const avg = g.sum_amt / @as(f64, @floatFromInt(g.n));
        cs += (@as(i64, @intCast(r)) + 1) *
            (g.tot + 7 * @as(i64, @intCast(g.n)) + @as(i64, @intFromFloat(@floor(avg * ROLL_SCALE))) +
                13 * @as(i64, g.mx));
    }
    cs += roll_sum + 5 * roll_cnt;
    var buf: [64]u8 = undefined;
    var io: std.Io.Threaded = .init_single_threaded; // its set-up costs nothing
    var w = std.Io.File.stdout().writer(io.io(), &buf);
    try w.interface.print("CHECKSUM={d}\n", .{cs});
    try w.interface.flush();
}
