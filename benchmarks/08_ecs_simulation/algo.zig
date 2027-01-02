// 08_ecs — 2000 entities × 20 ticks, spatial-grid neighbour queries (SoA)
const std = @import("std");

// Without it the program fills 256 KiB for a signal stack before it begins.
pub const std_options: std.Options = .{ .signal_stack_size = null };

const N = 2000;
const TICKS = 20;
const CELL: f64 = 10.0;
const GRID = 64;
/// The grid has a border of empty cells, so that every cell has eight neighbours.
const W = GRID + 2;
/// Distances are taken for this many entities at a time.
const LANES = 8;
const Reals = @Vector(LANES, f64);

const Lcg = struct {
    s: u64,
    fn nextU(self: *Lcg) u32 {
        self.s = (self.s *% 1103515245 +% 12345) % 2147483648;
        return @truncate(self.s);
    }
    fn nextF(self: *Lcg) f64 {
        return @as(f64, @floatFromInt(self.nextU())) / 2147483648.0;
    }
};

var px: [N]f64 = undefined;
var py: [N]f64 = undefined;
var vx: [N]f64 = undefined;
var vy: [N]f64 = undefined;
var hp: [N]i32 = undefined;
var cells: [N]u32 = undefined;
/// The entities ordered by cell: those of cell `c` are first[c]..first[c + 1].
var first: [W * W + 2]u32 = undefined;
var order: [N]u32 = undefined;
var sx: [N + LANES]f64 = undefined;
var sy: [N + LANES]f64 = undefined;

fn lineOf(p: f64) u32 {
    const c: i32 = @intFromFloat(p / CELL);
    return @intCast(std.math.clamp(c, 0, GRID - 1) + 1);
}

fn move() void {
    for (&px, &py, &vx, &vy) |*x, *y, *dx, *dy| {
        x.* += dx.*;
        y.* += dy.*;
        dx.* = if (x.* < 0 or x.* > 600) -dx.* else dx.*;
        dy.* = if (y.* < 0 or y.* > 600) -dy.* else dy.*;
    }
}

/// A counting sort by cell.
fn buildGrid() void {
    @memset(&first, 0);
    for (&cells, &px, &py) |*cell, x, y| {
        cell.* = lineOf(y) * W + lineOf(x);
        first[cell.* + 2] += 1;
    }
    for (2..first.len) |c| first[c] += first[c - 1];
    for (&cells, 0..) |cell, i| {
        const at = first[cell + 1];
        first[cell + 1] += 1;
        order[at] = @intCast(i);
        sx[at] = px[i];
        sy[at] = py[i];
    }
}

/// The entities of three cells in a row stand together.
fn hitsNear(x: f64, y: f64, cell: u32) u32 {
    var hits: u32 = 0;
    for ([_]u32{ cell - W, cell, cell + W }) |row| {
        var at = first[row - 1];
        const end = first[row + 2];
        while (true) {
            const dx = @as(Reals, @splat(x)) - @as(Reals, sx[at..][0..LANES].*);
            const dy = @as(Reals, @splat(y)) - @as(Reals, sy[at..][0..LANES].*);
            const near = dx * dx + dy * dy < @as(Reals, @splat(4.0));
            const valid = std.simd.iota(u32, LANES) < @as(@Vector(LANES, u32), @splat(end - at));
            hits += std.simd.countTrues(near & valid);
            at += LANES;
            if (at >= end) break;
        }
    }
    return hits;
}

fn emit(cs: i64) !void {
    var io: std.Io.Threaded = .init_single_threaded;
    var buf: [64]u8 = undefined;
    const s = try std.fmt.bufPrint(&buf, "CHECKSUM={d}\n", .{cs});
    try std.Io.File.stdout().writeStreamingAll(io.io(), s);
}

pub fn main() !void {
    var rng = Lcg{ .s = 15482888 };
    for (0..N) |i| {
        px[i] = rng.nextF() * 600.0;
        py[i] = rng.nextF() * 600.0;
        vx[i] = (rng.nextF() - 0.5) * 2.0;
        vy[i] = (rng.nextF() - 0.5) * 2.0;
        hp[i] = 10 + @as(i32, @intCast(rng.nextU() % 20));
    }
    for (0..TICKS) |_| {
        move();
        buildGrid();
        // One of the hits is the entity itself.
        for (&order, sx[0..N], sy[0..N]) |i, x, y| hp[i] -= @intFromBool(hitsNear(x, y, cells[i]) > 4);
    }
    var cs: i64 = 0;
    for (&hp, &px, &py) |h, x, y| {
        cs += h;
        cs += @as(i64, @intFromFloat(@floor(x * 10.0)));
        cs += @as(i64, @intFromFloat(@floor(y * 10.0)));
    }
    try emit(cs);
}
