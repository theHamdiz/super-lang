// 18_stdlib_core_algorithms — one checksum from four std-style kernels:
// (A) field extraction with a KMP automaton over 3000 generated log lines,
// (B) strict UTF-8 validation/counting over 60 documents (some corrupted),
// (C) SQL-ish filter / group-by / order-by-limit over 6000 rows x 24 queries,
// (D) HM-style type unification (union-find, iterative) over 8504 type nodes.
// Build: zig build-exe -OReleaseFast algo.zig
const std = @import("std");
pub const std_options: std.Options = .{ .signal_stack_size = null };

const MOD: i64 = 1_000_000_007;
const NL = 3000;
const NDOC = 60;
const PERDOC = 200;
const NR = 6000;
const NQ = 24;
const NVARS = 2500;
const NCOMP = 6000;
const NCON = 5000;
const NTOT = NVARS + 4 + NCOMP;

/// Random numbers, drawn LANES at a time side by side.
const LANES = 32;
const Lanes = @Vector(LANES, u32);
var rng: [LANES]u32 = undefined;
var drawn: usize = 0;
var jump: u32 = 1; // the factor that leads from the LANES numbers at hand to the next ones

fn seed(start: u64) void {
    var s = start;
    for (&rng) |*r| {
        s = s * 48271 % 2147483647;
        r.* = @intCast(s);
        jump = @intCast(@as(u64, jump) * 48271 % 2147483647);
    }
}

/// The product modulo P = 2^31 - 1, where the bits above the 31st count once more from below.
fn refill() void {
    const Wide = @Vector(LANES, u64);
    const p: Wide = @splat(2147483647);
    const x = @as(Wide, @as(Lanes, rng)) * @as(Wide, @splat(jump));
    const r = (x & p) + (x >> @splat(31));
    rng = @as(Lanes, @intCast(@min(r, r -% p)));
    drawn = 0;
}

inline fn draw(n: u32) u32 {
    if (drawn == LANES) refill();
    defer drawn += 1;
    return rng[drawn] % n;
}

var cs: i64 = 0;

fn fold(v: i64) void {
    cs = @rem(cs * 131 + v, MOD);
}

// ---------- (A) log extraction ----------
/// The KMP automaton of a needle. A state is the place of its 6 bits in a row, and the row of a byte holds the
/// next state for every state: row >> state. The last state, reached by the whole needle, is never left.
fn Automaton(comptime needle: []const u8) type {
    return struct {
        const last = 6 * needle.len;
        const rows: [256]u64 = blk: {
            @setEvalBranchQuota(20000);
            var next: [needle.len][256]u64 = @splat(@splat(0));
            next[0][needle[0]] = 6;
            var x: usize = 0;
            for (needle[1..], next[1..], 2..) |c, *state, following| {
                state.* = next[x];
                state[c] = 6 * following;
                x = next[x][c] / 6;
            }
            var packed_rows: [256]u64 = @splat(last << last);
            for (next, 0..) |state, j| {
                for (&packed_rows, state) |*row, n| row.* |= n << (6 * j);
            }
            break :blk packed_rows;
        };

        inline fn step(state: u64, byte: u8) u64 {
            return rows[byte] >> @truncate(state);
        }

        /// The number of up to 8 digits after the first match in line[0..len], if any.
        /// Takes 8 bytes at a time; 8 zeros follow the line.
        fn extract() ?i64 {
            var st: u64 = 0;
            var i: usize = 0;
            while (i < len) {
                const block = line[i..][0..8];
                var before = st;
                inline for (0..8) |k| st = step(st, block[k]);
                if (st & 63 != last) {
                    i += 8;
                    continue;
                }
                i += 1; // the needle ends in these 8 bytes; where?
                inline for (0..8) |k| {
                    before = step(before, block[k]);
                    i += @intFromBool(before & 63 != last);
                }
                // Digits become 0..9, so other bytes have a bit left after adding 6.
                var x = @as(u64, @bitCast(line[i..][0..8].*)) ^ 0x3030303030303030;
                const digits = @ctz(((x +% 0x0606060606060606) | x) & 0xf0f0f0f0f0f0f0f0) / 8;
                if (digits > 0) {
                    x <<= @intCast(64 - 8 * digits);
                    x = (x *% 10 +% (x >> 8)) & 0x00ff00ff00ff00ff; // pairs, then halves, then all of it
                    x = (x *% 100 +% (x >> 16)) & 0x0000ffff0000ffff;
                    return @intCast((x *% 10000 +% (x >> 32)) & 0xffffffff);
                }
                st = 0;
            }
            return null;
        }
    };
}

var line: [160]u8 = undefined;
var len: usize = 0;

inline fn put(s: []const u8) void {
    @memcpy(line[len..][0..s.len], s);
    len += s.len;
}

inline fn putTwo(at: usize, v: u32) void {
    line[at..][0..2].* = .{ '0' + @as(u8, @intCast(v / 10)), '0' + @as(u8, @intCast(v % 10)) };
}

/// A number below 10^8. Writes 8 bytes, of which the digits count.
inline fn putInt(v: u64) void {
    var x = v / 10000 | (v % 10000) << 32; // two halves, then four pairs, then eight digits
    var q = (x * 10486 >> 20) & 0x7f0000007f;
    x = q | (x - q * 100) << 16;
    q = (x * 103 >> 10) & 0x000f000f000f000f;
    x = q | (x - q * 10) << 8;
    const zeros: u6 = @intCast(@ctz(x | 1 << 56) / 8);
    x = (x | 0x3030303030303030) >> (8 * zeros);
    line[len..][0..8].* = @bitCast(x);
    len += 8 - @as(usize, zeros);
}

fn partA() void {
    const levels = [_]*const [8]u8{ "INFO    ", "WARN    ", "ERROR   ", "DEBUG   " };
    const codes = [_]u16{ 200, 201, 204, 301, 400, 401, 404, 500, 503 };
    var cls: [8]i64 = @splat(0);
    var took_sum: i64 = 0;
    var took_max: i64 = 0;
    var took_n: i64 = 0;
    var user_sum: i64 = 0;
    var bad: i64 = 0;
    var total: usize = 0;
    put("2026-mm-dd hh:mm:ss ");
    for (0..NL) |i| {
        putTwo(5, 1 + draw(12));
        putTwo(8, 1 + draw(28));
        putTwo(11, draw(24));
        putTwo(14, draw(60));
        putTwo(17, draw(60));
        const level = levels[draw(4)];
        const svc = draw(100);
        const uid = draw(100000);
        const code = codes[draw(9)];
        const ms = draw(3000);
        line[20..28].* = level.*;
        len = 24 + @as(usize, @intFromBool(level[4] != ' '));
        put(" svc-");
        putTwo(len, svc);
        len += 2;
        put(" user=");
        putInt(uid);
        put(" status=");
        if (i % 13 == 5) put("abc") else putInt(code);
        if (i % 17 != 3) {
            put(" took=");
            putInt(ms);
            put("ms");
        }
        line[len..][0..8].* = @splat(0);
        if (Automaton("status=").extract()) |st| cls[@intCast(@divTrunc(st, 100))] += 1 else bad += 1;
        if (Automaton("took=").extract()) |tk| {
            took_sum += tk;
            took_n += 1;
            took_max = @max(took_max, tk);
        }
        user_sum += Automaton("user=").extract() orelse -1;
        total += len + 1;
    }
    for (cls) |v| fold(v);
    for ([_]i64{ took_sum, took_max, took_n, user_sum, bad, @intCast(total) }) |v| fold(v);
}

// ---------- (B) UTF-8 ----------
/// The number of code points in the text d[3 .. d.len - 3], if it is strict UTF-8. Every byte is judged by itself
/// and the three before it, so 64 are checked at once; the text has 3 zeros before it and 66 or more after it.
fn utf8Count(d: []const u8, end: usize) ?i64 {
    const Block = @Vector(64, u8);
    const all = struct {
        fn all(b: u8) Block {
            return @splat(b);
        }
    }.all;
    var bad: u64 = 0;
    var count: i64 = 0;
    var i: usize = 3;
    while (i < end + 3) : (i += 64) {
        const b: Block = d[i..][0..64].*;
        const before: Block = d[i - 1 ..][0..64].*;
        const two: Block = d[i - 2 ..][0..64].*;
        const three: Block = d[i - 3 ..][0..64].*;
        const cont = bits(b & all(0xC0) == all(0x80));
        bad |= cont ^ (bits(before >= all(0xC0)) | bits(two >= all(0xE0)) | bits(three >= all(0xF0)));
        bad |= bits(b == all(0xC0)) | bits(b == all(0xC1)) | bits(b >= all(0xF5));
        // Too long or surrogates; too long or too large.
        bad |= (bits(before == all(0xE0)) & bits(b < all(0xA0))) | (bits(before == all(0xED)) & bits(b >= all(0xA0)));
        bad |= (bits(before == all(0xF0)) & bits(b < all(0x90))) | (bits(before == all(0xF4)) & bits(b >= all(0x90)));
        count += @popCount(~cont);
    }
    return if (bad != 0) null else count - @as(i64, @intCast(i - end)); // without the zeros after the text
}

inline fn bits(mask: @Vector(64, bool)) u64 {
    return @bitCast(mask);
}

/// Writes 4 bytes, of which as many count as it returns.
inline fn encode(cp: u32, o: *[4]u8) usize {
    const more = @as(u5, @intFromBool(cp >= 128)) + @intFromBool(cp >= 2048) + @intFromBool(cp >= 65536);
    const last = 0x80 | (cp & 0x3f);
    const mid = 0x80 | (cp >> 6 & 0x3f);
    const v = [4]u32{
        cp,
        (0xc0 | cp >> 6) << 8 | last,
        (0xe0 | cp >> 12) << 16 | mid << 8 | last,
        (0xf0 | cp >> 18) << 24 | (0x80 | (cp >> 12 & 0x3f)) << 16 | mid << 8 | last,
    };
    std.mem.writeInt(u32, o, v[more] << (24 - 8 * more), .big);
    return @as(usize, more) + 1;
}

fn partB() void {
    const badb = [_]u8{ 0x80, 0xC0, 0xC1, 0xF5, 0xFF, 0xE0 };
    var doc: [3 + PERDOC * 4 + 67]u8 = @splat(0);
    var valid_docs: i64 = 0;
    var total_cp: i64 = 0;
    for (0..NDOC) |d| {
        var end: usize = 3;
        for (0..PERDOC) |_| {
            const cat = draw(4);
            const r = draw(1 << 31);
            const cps = [4]u32{ r % 128, 128 + r % 1920, 2048 + r % 53248, 65536 + r % 1048576 };
            end += encode(cps[cat], doc[end..][0..4]);
        }
        @memset(doc[end..][0..67], 0);
        const n: u32 = @intCast(end - 3);
        if (d % 5 == 2) {
            const p = draw(n);
            doc[3 + p] = badb[draw(6)];
        }
        const count = utf8Count(&doc, end);
        const ok = @intFromBool(count != null);
        const cnt = count orelse 0;
        for ([_]i64{ ok, cnt, n }) |v| fold(v);
        valid_docs += ok;
        total_cp += cnt;
    }
    fold(valid_docs);
    fold(total_cp);
}

// ---------- (C) SQL-ish ----------
const Row = struct { sal: i32, dept: u8, age: u8, act: u8 };
const PerQuery = @Vector(NQ, i32);

fn partC() void {
    var rows: [NR]Row = undefined;
    for (&rows) |*row| {
        row.dept = @intCast(draw(16));
        row.age = @intCast(18 + draw(50));
        row.sal = @intCast(30000 + draw(90000));
        row.act = @intFromBool(draw(10) != 0);
    }
    var age_los: [NQ]i32 = undefined;
    var sal_maxs: [NQ]i32 = undefined;
    var needs: [NQ]i32 = undefined;
    for (&age_los, &sal_maxs, &needs) |*age_lo, *sal_max, *need| {
        age_lo.* = @intCast(18 + draw(30));
        sal_max.* = @intCast(40000 + draw(80000));
        need.* = @intCast(draw(2));
    }
    // One pass over the rows answers all queries side by side.
    const age_lo: PerQuery = age_los;
    const sal_max: PerQuery = sal_maxs;
    const need: PerQuery = needs;
    const zero: PerQuery = @splat(0);
    var cnts: [16][NQ]i32 = @splat(zero);
    var sums: [16][NQ]i32 = @splat(zero);
    var mxs: [16][NQ]i32 = @splat(zero);
    for (&rows) |row| {
        const age: PerQuery = @splat(row.age);
        const sal: PerQuery = @splat(row.sal);
        const hit = (age >= age_lo) & (sal < sal_max) & (@as(PerQuery, @splat(row.act)) >= need);
        const g = row.dept;
        cnts[g] = @as(PerQuery, cnts[g]) + @intFromBool(hit);
        sums[g] = @as(PerQuery, sums[g]) + @select(i32, hit, sal, zero);
        mxs[g] = @max(@as(PerQuery, mxs[g]), @select(i32, hit, age, zero));
    }
    for (0..NQ) |q| {
        var taken: [16]bool = @splat(false);
        for (0..3) |_| {
            var best: ?usize = null;
            for (0..16) |g| {
                if (cnts[g][q] >= 5 and !taken[g] and (best == null or sums[g][q] > sums[best.?][q])) best = g;
            }
            if (best) |b| {
                taken[b] = true;
                const sum: i64 = sums[b][q];
                const place: i64 = @intCast(b);
                for ([_]i64{ place, cnts[b][q], sum, mxs[b][q], @divTrunc(sum, (place + 1) * 1000) }) |v| fold(v);
            } else fold(999);
        }
    }
}

// ---------- (D) HM unification ----------
const Pair = struct { a: u16, b: u16 };
var kind: [NTOT]u8 = @splat(0); // 0 variable, 1 base, 2 compound
var args: [NTOT]Pair = @splat(.{ .a = 0, .b = 0 });
var parent: [NTOT]u16 = undefined;
var stack: [NTOT + 2]Pair = undefined; // every pair that is pushed belongs to a union of two compounds
var unions: i64 = 0;

/// Goes two steps at a time, which most often is all it takes, and shortens the path.
inline fn find(start: u16) u16 {
    var x = start;
    while (true) {
        const up = parent[parent[x]];
        parent[x] = up;
        x = up;
        if (parent[x] == x) return x;
    }
}

fn unify(x: u16, y: u16) bool {
    stack[0] = .{ .a = x, .b = y };
    var sp: usize = 1;
    while (sp > 0) {
        sp -= 1;
        const top = stack[sp];
        const rx = find(top.a);
        const ry = find(top.b);
        if (rx == ry) continue;
        const kx = kind[rx];
        const ky = kind[ry];
        if (kx != 0 and ky != 0 and (kx != ky or (kx == 1 and args[rx].a != args[ry].a))) return false;
        // A variable goes below the other one.
        parent[if (kx == 0) rx else ry] = if (kx == 0) ry else rx;
        unions += 1;
        stack[sp] = .{ .a = args[rx].a, .b = args[ry].a }; // stays on the stack only if both are compounds
        stack[sp + 1] = .{ .a = args[rx].b, .b = args[ry].b };
        sp += kx & ky & 2;
    }
    return true;
}

fn partD() void {
    for (&parent, 0..) |*p, i| p.* = @intCast(i);
    for (0..4) |k| {
        kind[NVARS + k] = 1;
        args[NVARS + k].a = @intCast(k);
    }
    for (NVARS + 4..NTOT) |i| {
        kind[i] = 2;
        args[i].a = @intCast(draw(@intCast(i)));
        args[i].b = @intCast(draw(@intCast(i)));
    }
    var fails: i64 = 0;
    for (0..NCON) |_| {
        const x = if (draw(2) == 0) draw(NVARS) else draw(NTOT);
        const y = draw(NTOT);
        if (!unify(@intCast(x), @intCast(y))) fails += 1;
    }
    fold(fails);
    fold(unions);
    var classes: i64 = 0;
    for (0..NTOT) |i| {
        const r = find(@intCast(i));
        if (r == i) classes += 1;
        fold(@as(i64, r) * 3 + kind[r]);
    }
    fold(classes);
}

pub fn main() !void {
    seed(18018);
    partA();
    partB();
    partC();
    partD();
    var buf: [64]u8 = undefined;
    const s = try std.fmt.bufPrint(&buf, "CHECKSUM={d}\n", .{cs});
    var io: std.Io.Threaded = .init_single_threaded; // its set-up costs nothing
    try std.Io.File.stdout().writeStreamingAll(io.io(), s);
}
