// 12_sparse_fem_fft — 128x128 reaction-Poisson CSR, Jacobi-PCG x20, 2D FFT low-pass bank
const std = @import("std");
pub const std_options: std.Options = .{ .signal_stack_size = null };

const G = 128;
const N = 16384;
const ITERS = 20;
const PI = 3.141592653589793;
const LANES = 8;
const LEVELS = 7;
const Lanes = @Vector(LANES, f64);
const Vector = [N]f64;

// Every matrix entry is a multiple of 1/4, so an f32 holds it exactly; a column number fits 16 bits.
var indptr: [N + 1]u32 = undefined;
var indices: [5 * N]u16 = undefined;
var values: [5 * N]f32 = undefined;
var diag: [N]f32 = undefined;

fn buildSystem() void {
    var nz: u32 = 0;
    indptr[0] = 0;
    for (0..N) |i| {
        const row = i / G;
        const col = i % G;
        const d: f32 = 4.0 + @as(f32, @floatFromInt(i * 37 % 11)) * 0.25;
        diag[i] = d;
        if (row > 0) { indices[nz] = @intCast(i - G); values[nz] = -1.0; nz += 1; }
        if (col > 0) { indices[nz] = @intCast(i - 1); values[nz] = -1.0; nz += 1; }
        indices[nz] = @intCast(i); values[nz] = d; nz += 1;
        if (col < G - 1) { indices[nz] = @intCast(i + 1); values[nz] = -1.0; nz += 1; }
        if (row < G - 1) { indices[nz] = @intCast(i + G); values[nz] = -1.0; nz += 1; }
        indptr[i + 1] = nz;
    }
}

fn matvec(x: *const Vector, out: *Vector) void {
    for (0..N) |r| {
        var s: f64 = 0.0;
        for (values[indptr[r]..indptr[r + 1]], indices[indptr[r]..indptr[r + 1]]) |v, c| s += v * x[c];
        out[r] = s;
    }
}

/// Sums in 32 lanes, so that the additions do not wait for each other.
fn dot(a: *const Vector, b: *const Vector) f64 {
    const Wide = @Vector(4 * LANES, f64);
    var sum: Wide = @splat(0.0);
    var i: usize = 0;
    while (i < N) : (i += 4 * LANES) sum = @mulAdd(Wide, a[i..][0 .. 4 * LANES].*, b[i..][0 .. 4 * LANES].*, sum);
    return @reduce(.Add, sum);
}

/// p = z + beta p
fn redirect(p: *Vector, z: *const Vector, beta: f64) void {
    var i: usize = 0;
    while (i < N) : (i += LANES) {
        p[i..][0..LANES].* = @mulAdd(Lanes, p[i..][0..LANES].*, @splat(beta), z[i..][0..LANES].*);
    }
}

/// x += alpha p, r -= alpha ap, ap = r / diag
fn advance(x: *Vector, r: *Vector, p: *const Vector, ap: *Vector, alpha: f64) void {
    var i: usize = 0;
    while (i < N) : (i += LANES) {
        const d: Lanes = @floatCast(@as(@Vector(LANES, f32), diag[i..][0..LANES].*));
        const rest = @mulAdd(Lanes, ap[i..][0..LANES].*, @splat(-alpha), r[i..][0..LANES].*);
        x[i..][0..LANES].* = @mulAdd(Lanes, p[i..][0..LANES].*, @splat(alpha), x[i..][0..LANES].*);
        r[i..][0..LANES].* = rest;
        ap[i..][0..LANES].* = rest / d;
    }
}

/// Solves A x = r from x = 0; r becomes the residual. `ap` holds A p, then the preconditioned residual z.
fn pcg(x: *Vector, r: *Vector, p: *Vector, ap: *Vector) f64 {
    advance(x, r, p, ap, 0.0);
    redirect(p, ap, 0.0);
    var rz = dot(r, ap);
    for (0..ITERS) |_| {
        matvec(p, ap);
        const alpha = rz / dot(p, ap);
        advance(x, r, p, ap, alpha);
        const rz_new = dot(r, ap);
        redirect(p, ap, rz_new / rz);
        rz = rz_new;
    }
    return dot(r, r);
}

// Bit-reversed positions, and the twiddle factors of every level: level l has 2^l of them.
var bitrev: [G]u8 = undefined;
var twr: [LEVELS][G / 2]f64 = undefined;
var twi: [LEVELS][G / 2]f64 = undefined;

fn initFft() void {
    for (&bitrev, 0..) |*r, i| r.* = @bitReverse(@as(u7, @intCast(i)));
    for (0..LEVELS) |lvl| {
        const half = @as(usize, 1) << @intCast(lvl);
        const ang: f64 = 0.0 - 2.0 * PI / @as(f64, @floatFromInt(2 * half));
        for (0..half) |k| {
            const t = ang * @as(f64, @floatFromInt(k));
            twr[lvl][k] = @cos(t);
            twi[lvl][k] = @sin(t);
        }
    }
}

/// Radix-2 FFT along one axis, eight lines side by side: elements of a line are `step` apart, lines `next`.
fn fftAxis(re: *Vector, im: *Vector, comptime step: usize, comptime next: usize) void {
    var tr: [G]Lanes = undefined;
    var ti: [G]Lanes = undefined;
    var line: usize = 0;
    while (line < G) : (line += LANES) {
        for (bitrev, &tr, &ti) |from, *r, *i| {
            inline for (0..LANES) |l| {
                r[l] = re[from * step + (line + l) * next];
                i[l] = im[from * step + (line + l) * next];
            }
        }
        for (0..LEVELS) |lvl| {
            const half = @as(usize, 1) << @intCast(lvl);
            var start: usize = 0;
            while (start < G) : (start += 2 * half) {
                for (start.., twr[lvl][0..half], twi[lvl][0..half]) |a, wr1, wi1| {
                    const b = a + half;
                    const wr: Lanes = @splat(wr1);
                    const wi: Lanes = @splat(wi1);
                    const r = @mulAdd(Lanes, tr[b], wr, -(ti[b] * wi));
                    const i = @mulAdd(Lanes, tr[b], wi, ti[b] * wr);
                    tr[b] = tr[a] - r;
                    ti[b] = ti[a] - i;
                    tr[a] += r;
                    ti[a] += i;
                }
            }
        }
        for (tr, ti, 0..) |r, i, to| {
            inline for (0..LANES) |l| {
                re[to * step + (line + l) * next] = r[l];
                im[to * step + (line + l) * next] = i[l];
            }
        }
    }
}

fn fft2(re: *Vector, im: *Vector) void {
    fftAxis(re, im, 1, G);
    fftAxis(re, im, G, 1);
}

var vectors: [4]Vector align(64) = undefined;

pub fn main() !void {
    const x, const r, const p, const ap = .{ &vectors[0], &vectors[1], &vectors[2], &vectors[3] };
    @memset(x, 0.0);
    @memset(p, 0.0);
    @memset(ap, 0.0);
    for (r, 0..) |*v, i| v.* = (@as(f64, @floatFromInt((i * 7 + (i / G) * 13) % 17)) - 8.0) / 8.0;
    buildSystem();
    const res = @sqrt(pcg(x, r, p, ap));
    const xs = dot(x, x);

    // The solver is done: its vectors now hold the spectrum of x and its filtered copy.
    const sre, const sim, const fre, const fim = .{ x, r, p, ap };
    initFft();
    @memset(sim, 0.0);
    fft2(sre, sim);

    var energy: f64 = 0.0;
    var corner: f64 = 0.0;
    for ([3]usize{ 64, 256, 1024 }) |cut| {
        for (0..N) |k| {
            const ky = k / G;
            const kx = k % G;
            const fy = if (ky <= G / 2) ky else G - ky;
            const fx = if (kx <= G / 2) kx else G - kx;
            const kept = fx * fx + fy * fy <= cut;
            fre[k] = if (kept) sre[k] / N else 0.0;
            fim[k] = if (kept) sim[k] / N else 0.0;
        }
        fft2(fim, fre); // with the parts exchanged it is the inverse transform
        energy += dot(fre, fre);
        corner += fre[0] + fre[N / 2 + G / 2] + fre[N - 1];
    }

    const cs: i64 = @as(i64, @intFromFloat(@floor(@sqrt(xs) * 1000000.0))) +
        @as(i64, @intFromFloat(@floor(energy * 1000.0))) +
        @as(i64, @intFromFloat(@floor(corner * 1000000.0))) +
        @as(i64, @intFromFloat(@floor(res * 1000000000.0)));
    var buf: [64]u8 = undefined;
    var io: std.Io.Threaded = .init_single_threaded; // its set-up costs nothing
    var w = std.Io.File.stdout().writer(io.io(), &buf);
    try w.interface.print("CHECKSUM={d}\n", .{cs});
    try w.interface.flush();
}
