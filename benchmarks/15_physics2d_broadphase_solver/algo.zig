// 15_physics2d_broadphase_solver - 6k circles/boxes: uniform spatial-hash broadphase,
// circle/box manifolds, sequential-impulse solver (4 iterations x 10 steps).
// Mirrors std.game.physics2d (grid build, candidate order, narrowphase, resolve).
const std = @import("std");
pub const std_options: std.Options = .{ .signal_stack_size = null };

const COLS = 100;
const ROWS = 60;
const N_DYN = COLS * ROWS;
const FLOOR_TILES = 62;
const WALL_TILES = 40;
const N = FLOOR_TILES + 2 * WALL_TILES + N_DYN;
const STEPS = 10;
const ITERS = 4;
const MOD: i64 = 1000000007;
const BUCKETS = std.math.ceilPowerOfTwoAssert(usize, 2 * N);
const LANES = 16;
const MAX_ENTRIES = 100000;

const Shape = enum(u8) { circle, box };

const Material = struct { e: f64, mu: f64 };
const materials = [_]Material{.{ .e = 0.2, .mu = 0.4 }};

/// A body fills exactly one cache line. For a circle both half sizes are the radius.
const Body = struct {
    x: f64 align(64),
    y: f64,
    vx: f64,
    vy: f64,
    inv_mass: f64,
    hw: f64,
    hh: f64,
    shape: Shape,
    material: u8 = 0,
};

const Contact = struct { nx: f64, ny: f64, depth: f64 };

var bodies: [N]Body = undefined;
var nb: usize = 0;

var rng: u64 = 150015;
inline fn draw(m: u64) i64 {
    rng = (rng * 1103515245 + 12345) % 2147483648;
    return @intCast(rng / 256 % m);
}

fn inv(mass: f64) f64 {
    return if (mass <= 0.0) 0.0 else 1.0 / mass;
}
fn addCircle(x: f64, y: f64, r: f64, mass: f64, vx: f64, vy: f64) void {
    bodies[nb] = .{ .x = x, .y = y, .vx = vx, .vy = vy, .inv_mass = inv(mass), .shape = .circle, .hw = r, .hh = r };
    nb += 1;
}
fn addBox(x: f64, y: f64, hw: f64, hh: f64, mass: f64, vx: f64, vy: f64) void {
    bodies[nb] = .{ .x = x, .y = y, .vx = vx, .vy = vy, .inv_mass = inv(mass), .shape = .box, .hw = hw, .hh = hh };
    nb += 1;
}

fn sign(v: f64) f64 {
    return if (v < 0.0) -1.0 else 1.0;
}
fn clamp(v: f64, lo: f64, hi: f64) f64 {
    return if (v < lo) lo else if (v > hi) hi else v;
}
fn pmax(a: f64, b: f64) f64 {
    return if (a > b) a else b;
}
fn pmin(a: f64, b: f64) f64 {
    return if (a < b) a else b;
}

fn circleCircle(a: *const Body, b: *const Body) ?Contact {
    const dx = b.x - a.x;
    const dy = b.y - a.y;
    const rr = a.hw + b.hw;
    const d2 = dx * dx + dy * dy;
    if (d2 >= rr * rr) return null;
    if (d2 == 0.0) return .{ .nx = 1.0, .ny = 0.0, .depth = rr };
    const d = @sqrt(d2);
    return .{ .nx = dx / d, .ny = dy / d, .depth = rr - d };
}

fn boxBox(a: *const Body, b: *const Body) ?Contact {
    const dx = b.x - a.x;
    const dy = b.y - a.y;
    const ox = a.hw + b.hw - @abs(dx);
    const oy = a.hh + b.hh - @abs(dy);
    if (ox <= 0.0) return null;
    if (oy <= 0.0) return null;
    if (ox < oy) return .{ .nx = sign(dx), .ny = 0.0, .depth = ox };
    return .{ .nx = 0.0, .ny = sign(dy), .depth = oy };
}

fn circleBox(a: *const Body, b: *const Body) ?Contact {
    const lx = a.x - b.x;
    const ly = a.y - b.y;
    const cx = clamp(lx, 0.0 - b.hw, b.hw);
    const cy = clamp(ly, 0.0 - b.hh, b.hh);
    const fx = lx - cx;
    const fy = ly - cy;
    const d2 = fx * fx + fy * fy;
    if (d2 > 0.0) {
        if (d2 >= a.hw * a.hw) return null;
        const d = @sqrt(d2);
        return .{ .nx = (0.0 - fx) / d, .ny = (0.0 - fy) / d, .depth = a.hw - d };
    }
    const px = b.hw - @abs(lx);
    const py = b.hh - @abs(ly);
    if (px < py) return .{ .nx = 0.0 - sign(lx), .ny = 0.0, .depth = px + a.hw };
    return .{ .nx = 0.0, .ny = 0.0 - sign(ly), .depth = py + a.hw };
}

fn collide(a: *const Body, b: *const Body) ?Contact {
    switch (a.shape) {
        .circle => switch (b.shape) {
            .circle => return circleCircle(a, b),
            .box => return circleBox(a, b),
        },
        .box => switch (b.shape) {
            .box => return boxBox(a, b),
            .circle => {
                const c = circleBox(b, a) orelse return null;
                return .{ .nx = 0.0 - c.nx, .ny = 0.0 - c.ny, .depth = c.depth };
            },
        },
    }
}

fn resolve(a: *Body, b: *Body, c: Contact) void {
    const ia = a.inv_mass;
    const ib = b.inv_mass;
    const isum = ia + ib;
    if (isum == 0.0) return;
    const rvx = b.vx - a.vx;
    const rvy = b.vy - a.vy;
    const vn = rvx * c.nx + rvy * c.ny;
    if (vn < 0.0) {
        const ma = &materials[a.material];
        const mb = &materials[b.material];
        const e = pmin(ma.e, mb.e);
        const j = (0.0 - (1.0 + e)) * vn / isum;
        a.vx = a.vx - j * ia * c.nx;
        a.vy = a.vy - j * ia * c.ny;
        b.vx = b.vx + j * ib * c.nx;
        b.vy = b.vy + j * ib * c.ny;
        var tx = rvx - vn * c.nx;
        var ty = rvy - vn * c.ny;
        const tl = @sqrt(tx * tx + ty * ty);
        if (tl > 0.000001) {
            tx = tx / tl;
            ty = ty / tl;
            var jt = (0.0 - (rvx * tx + rvy * ty)) / isum;
            const mu = @sqrt(ma.mu * mb.mu);
            const lim = mu * j;
            jt = clamp(jt, 0.0 - lim, lim);
            a.vx = a.vx - jt * ia * tx;
            a.vy = a.vy - jt * ia * ty;
            b.vx = b.vx + jt * ib * tx;
            b.vy = b.vy + jt * ib * ty;
        }
    }
    const corr = pmax(c.depth - 0.01, 0.0) / isum * 0.8;
    a.x = a.x - corr * ia * c.nx;
    a.y = a.y - corr * ia * c.ny;
    b.x = b.x + corr * ib * c.nx;
    b.y = b.y + corr * ib * c.ny;
}

// ---- broadphase: uniform spatial hash; the entries of a bucket stand together, from start[bucket] on ----
var start: [BUCKETS + 2]u32 = undefined;
var cells: [MAX_ENTRIES]u32 = undefined;
var owners: [MAX_ENTRIES]u16 = undefined;
var touched: [N]Cells = undefined;
var ginv: f64 = 1.0;

fn bucket(cx: i16, cy: i16) usize {
    const hash = (@as(i64, cx) * 73856093) ^ (@as(i64, cy) * 19349663);
    return @as(usize, @bitCast(hash)) % BUCKETS;
}

/// Every cell that a body touches, row by row.
const Cells = struct {
    x0: i16,
    x1: i16,
    y1: i16,
    x: i16,
    y: i16,

    fn of(b: *const Body, pad: f64) Cells {
        const edges: @Vector(4, f64) = .{ b.x - b.hw - pad, b.x + b.hw + pad, b.y - b.hh - pad, b.y + b.hh + pad };
        const c: @Vector(4, i16) = @intFromFloat(@floor(edges * @as(@Vector(4, f64), @splat(ginv))));
        return .{ .x0 = c[0], .x1 = c[1], .y1 = c[3], .x = c[0], .y = c[2] };
    }

    inline fn next(self: *Cells) ?struct { slot: usize, key: u32 } {
        if (self.x > self.x1) {
            self.x = self.x0;
            self.y += 1;
        }
        if (self.y > self.y1) return null;
        defer self.x += 1;
        return .{ .slot = bucket(self.x, self.y), .key = @bitCast([2]i16{ self.y, self.x }) };
    }
};

fn gridBuild() void {
    var sum: f64 = 0.0;
    var big: f64 = 0.0;
    for (bodies[0..nb]) |*b| {
        const e = pmax(b.hw, b.hh);
        sum += e;
        big = pmax(big, e);
    }
    var cell = pmax(2.0 * sum / @as(f64, @floatFromInt(nb)), big / 8.0);
    if (cell < 0.000001) cell = 1.0;
    ginv = 1.0 / cell;
    const pad = cell * 0.1;
    // count, add up, then place: a bucket's counter stands one further on until its entries are placed
    @memset(&start, 0);
    for (bodies[0..nb], touched[0..nb]) |*b, *t| {
        t.* = .of(b, pad);
        var all = t.*;
        while (all.next()) |c| start[c.slot + 2] += 1;
    }
    var len: u32 = 0;
    for (&start) |*s| {
        len += s.*;
        s.* = len;
    }
    for (touched[0..nb], 0..) |*t, i| {
        while (t.next()) |c| {
            const e = start[c.slot + 1];
            cells[e] = c.key;
            owners[e] = @intCast(i);
            start[c.slot + 1] = e + 1;
        }
    }
}

/// The elements of `v` whose bit is set, moved to the front.
inline fn compress(v: @Vector(LANES, u16), bits: u16) @Vector(LANES, u16) {
    return asm ("vpcompressw %[v], %[out]{%[bits]}{z}"
        : [out] "=x" (-> @Vector(LANES, u16)),
        : [v] "x" (v),
          [bits] "^Yk" (bits),
    );
}

var list: [N + LANES]u16 = undefined;
var found: [N / 64 + 1]u64 = @splat(0); // a bit for every body: ascending and unique without sorting

/// Marks the bodies j > i whose registered cells overlap body i's padded AABB; returns the last word with a mark.
fn gridCandidates(i: usize) usize {
    var n: usize = 0;
    var around: Cells = .of(&bodies[i], 0.1 / ginv);
    while (around.next()) |c| {
        const end = start[c.slot + 1];
        var e = start[c.slot];
        while (e < end) : (e += LANES) { // 16 entries at a time, without a branch on what they hold
            const owner: @Vector(LANES, u16) = owners[e..][0..LANES].*;
            const keys: @Vector(LANES, u32) = cells[e..][0..LANES].*;
            const same: u16 = @bitCast(keys == @as(@Vector(LANES, u32), @splat(c.key)));
            const higher: u16 = @bitCast(owner > @as(@Vector(LANES, u16), @splat(@intCast(i))));
            const inside = if (end - e < LANES) (@as(u16, 1) << @intCast(end - e)) - 1 else 0xffff;
            const hits = same & higher & inside;
            list[n..][0..LANES].* = compress(owner, hits);
            n += @popCount(hits);
        }
    }
    var last: usize = 0;
    for (list[0..n]) |j| {
        found[j / 64] |= @as(u64, 1) << @intCast(j % 64);
        last = @max(last, j / 64);
    }
    return last;
}

fn solvePair(i: usize, j: usize) i64 {
    const a = &bodies[i];
    const b = &bodies[j];
    const near = @intFromBool(@abs(b.x - a.x) < a.hw + b.hw) & @intFromBool(@abs(b.y - a.y) < a.hh + b.hh);
    if (near & @intFromBool(a.inv_mass + b.inv_mass > 0.0) != 0) {
        if (collide(a, b)) |c| {
            resolve(a, b, c);
            return 1;
        }
    }
    return 0;
}

fn solveGrid() i64 {
    gridBuild();
    var last: i64 = 0;
    for (0..nb) |i| {
        const end = gridCandidates(i);
        var word = i / 64;
        while (word <= end) : (word += 1) {
            var bits = found[word];
            found[word] = 0;
            while (bits != 0) : (bits &= bits - 1) last += solvePair(i, word * 64 + @ctz(bits));
        }
    }
    return last;
}

fn fl(v: f64) i64 {
    return @intFromFloat(@floor(v));
}
fn posmod(v: i64) i64 {
    return @mod(@mod(v, MOD) + MOD, MOD);
}

pub fn main() !void {
    var k: usize = 0;
    while (k < FLOOR_TILES) : (k += 1) addBox(1.0 + 2.0 * @as(f64, @floatFromInt(k)), -1.0, 1.0, 1.0, 0.0, 0.0, 0.0);
    k = 0;
    while (k < WALL_TILES) : (k += 1) addBox(-1.0, 1.0 + 2.0 * @as(f64, @floatFromInt(k)), 1.0, 1.0, 0.0, 0.0, 0.0);
    k = 0;
    while (k < WALL_TILES) : (k += 1) addBox(122.0, 1.0 + 2.0 * @as(f64, @floatFromInt(k)), 1.0, 1.0, 0.0, 0.0, 0.0);
    for (0..N_DYN) |i| {
        const col: f64 = @floatFromInt(i % COLS);
        const row: f64 = @floatFromInt(i / COLS);
        const kind = draw(3);
        const sw = 0.35 + @as(f64, @floatFromInt(draw(400001))) * 0.000001;
        const sh = 0.35 + @as(f64, @floatFromInt(draw(400001))) * 0.000001;
        const mass = 1.0 + @as(f64, @floatFromInt(draw(4)));
        const jx = @as(f64, @floatFromInt(draw(600001) - 300000)) * 0.000001;
        const jy = @as(f64, @floatFromInt(draw(600001) - 300000)) * 0.000001;
        const vx = @as(f64, @floatFromInt(draw(8000001) - 4000000)) * 0.000001;
        const vy = @as(f64, @floatFromInt(draw(8000001) - 4000000)) * 0.000001;
        const x = 0.75 + col * 1.2 + jx;
        const y = 1.75 + row * 1.2 + jy;
        if (kind == 0) addBox(x, y, sw, sh, mass, vx, vy) else addCircle(x, y, sw, mass, vx, vy);
    }

    var cs: i64 = 0;
    const dt: f64 = 1.0 / 60.0;
    const damp: f64 = 1.0 / (1.0 + dt * 0.0);
    for (0..STEPS) |s| {
        for (bodies[0..nb]) |*b| {
            if (b.inv_mass > 0.0) {
                b.vx = (b.vx + 0.0 * dt) * damp;
                b.vy = (b.vy + -9.81 * dt) * damp;
                b.x = b.x + b.vx * dt;
                b.y = b.y + b.vy * dt;
            }
        }
        var last: i64 = 0;
        for (0..ITERS) |_| last = solveGrid();
        cs += last * @as(i64, @intCast(s + 1));
    }
    var h: i64 = 0;
    var ke: f64 = 0.0;
    for (bodies[0..nb]) |b| {
        h = @mod(h * 131 + posmod(fl(b.x * 1000.0)), MOD);
        h = @mod(h * 131 + posmod(fl(b.y * 1000.0)), MOD);
        h = @mod(h * 131 + posmod(fl(b.vx * 1000.0)), MOD);
        h = @mod(h * 131 + posmod(fl(b.vy * 1000.0)), MOD);
        if (b.inv_mass > 0.0) ke += 0.5 * (b.vx * b.vx + b.vy * b.vy) / b.inv_mass;
    }
    cs += h + fl(ke * 10.0);

    var buf: [64]u8 = undefined;
    var io: std.Io.Threaded = .init_single_threaded; // its set-up costs nothing
    var w = std.Io.File.stdout().writer(io.io(), &buf);
    try w.interface.print("CHECKSUM={d}\n", .{cs});
    try w.interface.flush();
}
