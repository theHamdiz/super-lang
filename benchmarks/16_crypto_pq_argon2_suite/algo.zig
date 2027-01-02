// 16_crypto_pq_argon2_suite — Argon2id-like KDF (m=8KiB t=2 p=1) x32, SHA-256 Merkle of tags,
// toy lattice negacyclic NTT poly-mul (q=12289, n=256)
// Build: zig build-exe -OReleaseFast algo.zig
const std = @import("std");
pub const std_options: std.Options = .{ .signal_stack_size = null };
const Sha256 = std.crypto.hash.sha2.Sha256;

const MOD = 1_000_000_007;
const NH = 32;
const BW = 64;
const NB = 32;
const PASSES = 2;
const Q = 12289;
const N = 256;
const PAIRS = 6;

const Digest = [32]u8;

const Lcg = struct {
    s: u64,
    fn next(self: *Lcg) u32 {
        self.s = self.s * 48271 % 2147483647;
        return @intCast(self.s);
    }
};

fn sha256(msg: []const u8) Digest {
    var out: Digest = undefined;
    Sha256.hash(msg, &out, .{});
    return out;
}

/// The 8 words of a row, or one word of each of 8 columns.
const Row = @Vector(8, u32);
const Rows = [8]Row;
const Block = [BW]u32;

inline fn blamka(x: Row, y: Row) Row {
    const low: Row = @splat(0xFFFF);
    const two: Row = @splat(2);
    return x +% y +% two *% (x & low) *% (y & low);
}

inline fn mix(z: *Rows, ia: usize, ib: usize, ic: usize, id: usize) void {
    var a = z[ia];
    var b = z[ib];
    var c = z[ic];
    var d = z[id];
    a = blamka(a, b);
    d = std.math.rotr(Row, d ^ a, 16);
    c = blamka(c, d);
    b = std.math.rotr(Row, b ^ c, 12);
    a = blamka(a, b);
    d = std.math.rotr(Row, d ^ a, 8);
    c = blamka(c, d);
    b = std.math.rotr(Row, b ^ c, 7);
    z[ia] = a;
    z[ib] = b;
    z[ic] = c;
    z[id] = d;
}

/// Mixes the 8 columns side by side.
inline fn mixColumns(z: *Rows) void {
    mix(z, 0, 2, 4, 6);
    mix(z, 1, 3, 5, 7);
    mix(z, 0, 3, 4, 7);
    mix(z, 1, 2, 5, 6);
}

/// The rows turned over their diagonal: three rounds that interleave the halves of rows i and i + 4.
inline fn transpose(rows: Rows) Rows {
    var z = rows;
    inline for (0..3) |_| {
        const old = z;
        inline for (0..4) |i| {
            z[2 * i] = @shuffle(u32, old[i], old[i + 4], [8]i32{ 0, -1, 1, -2, 2, -3, 3, -4 });
            z[2 * i + 1] = @shuffle(u32, old[i], old[i + 4], [8]i32{ 4, -5, 5, -6, 6, -7, 7, -8 });
        }
    }
    return z;
}

/// The rows are mixed as the columns of the turned block.
fn fill(x: *const Block, y: *const Block, out: *Block, first: bool) void {
    var r: Rows = undefined;
    for (&r, 0..) |*row, i| row.* = @as(Row, x[8 * i ..][0..8].*) ^ @as(Row, y[8 * i ..][0..8].*);
    var z = transpose(r);
    mixColumns(&z);
    z = transpose(z);
    mixColumns(&z);
    for (z, r, 0..) |mixed, row, i| {
        const old: Row = if (first) @splat(0) else out[8 * i ..][0..8].*;
        out[8 * i ..][0..8].* = old ^ mixed ^ row;
    }
}

fn initBlock(h0: Digest, j: u8) Block {
    const d = sha256(&(h0 ++ [1]u8{j}));
    var w: Block = undefined;
    for (0..8) |k| w[k] = std.mem.readInt(u32, d[4 * k ..][0..4], .big);
    for (8..BW) |k| w[k] = w[k - 8] +% (w[k - 3] & 0xFFFF) *% 40503 +% (w[k - 1] >> 16) *% 69069;
    return w;
}

fn argon2Like(idx_pw: usize, rng: *Lcg) Digest {
    var msg: [36]u8 = undefined;
    msg[0..4].* = .{ @intCast(idx_pw), NB * 256 / 1024, PASSES, 1 };
    for (msg[4..]) |*b| b.* = @truncate(rng.next());
    const h0 = sha256(&msg);
    var b: [NB]Block = undefined;
    b[0] = initBlock(h0, 0);
    b[1] = initBlock(h0, 1);
    for (0..PASSES) |pass| {
        for (if (pass == 0) 2 else 0..NB) |idx| {
            const prev = &b[(idx + NB - 1) % NB];
            const r: u32 = if (pass == 0 and idx < NB / 2)
                @truncate(((pass * 131 + idx) * 40503 + 12345) * 69069)
            else
                prev[0];
            const r16: usize = r >> 16;
            const x = (r16 * r16) >> 16;
            const area = if (pass == 0) idx - 1 else NB - 2;
            const back = area - 1 - ((area * x) >> 16);
            const other = if (pass == 0) back else (idx + 1 + back) % NB;
            fill(prev, &b[other], &b[idx], pass == 0);
        }
    }
    const last = &b[NB - 1];
    for (last) |*w| w.* = std.mem.nativeToBig(u32, w.*);
    return sha256(std.mem.asBytes(last));
}

// ---- negacyclic NTT over Z_12289[x]/(x^256+1); a product of two residues fits 32 bits ----
const Poly = [N]u32;

fn powMod(b0: u32, e0: u32) u32 {
    var r: u32 = 1;
    var b = b0;
    var e = e0;
    while (e > 0) : (e >>= 1) {
        if (e & 1 == 1) r = r * b % Q;
        b = b * b % Q;
    }
    return r;
}

/// Fills `v` with first * w^i.
fn powers(v: []u32, first: u32, w: u32) void {
    var p = first;
    for (v) |*x| {
        x.* = p;
        p = p * w % Q;
    }
}

/// The powers of `w` that the stage with butterflies of width `half` needs stand from `half` on.
fn rootsOf(w: u32) Poly {
    var roots: Poly = undefined;
    var root = w;
    var half: usize = N / 2;
    while (half > 0) : (half /= 2) {
        powers(roots[half..][0..half], 1, root);
        root = root * root % Q;
    }
    return roots;
}

fn times(a: Poly, b: Poly) Poly {
    const q: @Vector(N, u32) = @splat(Q);
    return @as(@Vector(N, u32), a) * @as(@Vector(N, u32), b) % q;
}

/// The butterflies of one block, `lanes` of them at a time.
inline fn butterflies(comptime lanes: usize, low: []u32, high: []u32, roots: []const u32) void {
    const V = @Vector(lanes, u32);
    const q: V = @splat(Q);
    var k: usize = 0;
    while (k < low.len) : (k += lanes) {
        const u: V = low[k..][0..lanes].*;
        const v = @as(V, high[k..][0..lanes].*) * @as(V, roots[k..][0..lanes].*) % q;
        low[k..][0..lanes].* = @min(u + v, u +% v -% q); // the smaller one is the one reduced
        high[k..][0..lanes].* = @min(u + q - v, u -% v);
    }
}

fn ntt(a: *Poly, roots: *const Poly) void {
    for (0..N) |i| {
        const j = @bitReverse(@as(u8, @intCast(i))); // N is 2^8
        if (i < j) std.mem.swap(u32, &a[i], &a[j]);
    }
    var half: usize = 1;
    while (half < N) : (half *= 2) {
        var i: usize = 0;
        while (i < N) : (i += 2 * half) {
            const low = a[i..][0..half];
            const high = a[i + half ..][0..half];
            const w = roots[half..][0..half];
            if (half < 8) butterflies(1, low, high, w) else butterflies(8, low, high, w);
        }
    }
}

/// psi^i, psi^-i / N, and the roots of the two transforms.
const Ring = struct {
    twist: Poly,
    untwist: Poly,
    roots: Poly,
    inv_roots: Poly,

    fn init(psi: u32) Ring {
        const psi_inv = powMod(psi, Q - 2);
        var ring: Ring = undefined;
        powers(&ring.twist, 1, psi);
        powers(&ring.untwist, powMod(N, Q - 2), psi_inv);
        ring.roots = rootsOf(psi * psi % Q);
        ring.inv_roots = rootsOf(psi_inv * psi_inv % Q);
        return ring;
    }

    fn mul(ring: *const Ring, a0: Poly, b0: Poly) Poly {
        var a = times(a0, ring.twist);
        var b = times(b0, ring.twist);
        ntt(&a, &ring.roots);
        ntt(&b, &ring.roots);
        var c = times(a, b);
        ntt(&c, &ring.inv_roots);
        return times(c, ring.untwist);
    }
};

/// x^N = -1, so the upper half of the plain product is taken off the lower one. All sums fit into 37 bits.
fn schoolbook(a: *const Poly, b: Poly) Poly {
    const Sums = @Vector(N, i64);
    const wide: Sums = @as(@Vector(N, u32), b);
    var full: [2 * N]i64 = @splat(0);
    for (a, 0..) |x, i| {
        full[i..][0..N].* = @as(Sums, full[i..][0..N].*) + wide * @as(Sums, @splat(x));
    }
    var c: Poly = undefined;
    for (&c, full[0..N], full[N..]) |*v, low, high| v.* = @intCast(@mod(low - high, Q));
    return c;
}

fn emit(cs: u64) void {
    var io: std.Io.Threaded = .init_single_threaded; // its set-up costs nothing
    var buf: [64]u8 = undefined;
    const s = std.fmt.bufPrint(&buf, "CHECKSUM={d}\n", .{cs}) catch unreachable;
    std.Io.File.stdout().writeStreamingAll(io.io(), s) catch {};
}

pub fn main() !void {
    var rng = Lcg{ .s = 16001 };
    var level: [NH]Digest = undefined;
    for (&level, 0..) |*tag, i| tag.* = argon2Like(i, &rng);
    var n: usize = NH / 2;
    while (n > 0) : (n /= 2) {
        for (0..n) |i| level[i] = sha256(std.mem.asBytes(level[2 * i ..][0..2]));
    }
    var cs: u64 = 0;
    for (level[0]) |byte| cs = (cs * 131 + byte) % MOD;

    const psi = powMod(11, (Q - 1) / (2 * N));
    const ring = Ring.init(psi);
    var ok = powMod(psi, N) == Q - 1;
    for (0..PAIRS) |pr| {
        var a: Poly = undefined;
        var b: Poly = undefined;
        for (&a) |*v| v.* = rng.next() % Q;
        for (&b) |*v| v.* = rng.next() % Q;
        const c = ring.mul(a, b);
        if (pr < 2 and !std.mem.eql(u32, &schoolbook(&a, b), &c)) ok = false;
        for (c) |v| cs = (cs * 131 + v) % MOD;
    }
    cs = (cs * 131 + @intFromBool(ok)) % MOD;
    emit(cs);
}
