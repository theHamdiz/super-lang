// 19_distributed_raft_wal_kv — single-process Raft log replication (leader + 2 followers):
// CRC32-protected WAL records, lossy/corrupting virtual links, majority commit, KV state machine.
// Build: zig build-exe -OReleaseFast algo.zig
const std = @import("std");
pub const std_options: std.Options = .{ .signal_stack_size = null };

const MOD: i64 = 1_000_000_007;
const TICKS = 6000;
const DRAIN = 200;
const REC = 20;
const BATCH = 4;
const KEYS = 512;
const DROP_PCT = 35;
const ACK_DROP_PCT = 15;
const CORRUPT_PCT = 3;
const CAP = TICKS * REC;

const Pair = @Vector(2, u64);
const Words = @Vector(4, u32);

/// The product without carry of one half of `a` and one half of `b`, which `halves` chooses.
inline fn clmul(comptime halves: []const u8, a: Pair, b: Pair) Pair {
    return asm ("vpclmulqdq $" ++ halves ++ ", %[b], %[a], %[out]"
        : [out] "=x" (-> Pair),
        : [a] "x" (a),
          [b] "x" (b),
    );
}

/// CRC-32 of 16 or more bytes: folds 16 at a time by multiplying without carry, then reduces what is left.
inline fn crc32(d: []const u8) u32 {
    const by16: Pair = .{ 0x1751997d0, 0x0ccaa009e };
    const by8: Pair = .{ 0x163cd6124, 0 };
    const divisor: Pair = .{ 0x1db710641, 0x1f7011641 };
    const low: Pair = @splat(0xFFFFFFFF);
    var a: Pair = @bitCast(d[0..16].*);
    a[0] ^= 0xFFFFFFFF;
    var at: usize = 16;
    while (at + 16 <= d.len) : (at += 16) {
        a = clmul("0x00", a, by16) ^ clmul("0x11", a, by16) ^ @as(Pair, @bitCast(d[at..][0..16].*));
    }
    a = Pair{ a[1], 0 } ^ clmul("0x10", a, by16);
    const w: Words = @bitCast(a);
    a = @as(Pair, @bitCast(Words{ w[1], w[2], w[3], 0 })) ^ clmul("0x00", a & low, by8);
    const q = clmul("0x10", a & low, divisor) & low;
    var c = @as(Words, @bitCast(a ^ clmul("0x00", q, divisor)))[1];
    for (d[at..]) |b| {
        c ^= b; // the last bytes, bit by bit
        for (0..8) |_| c = if (c & 1 == 1) (c >> 1) ^ 0xEDB88320 else c >> 1;
    }
    return ~c;
}

fn put32(p: []u8, v: u32) void {
    std.mem.writeInt(u32, p[0..4], v, .big);
}
fn get32(p: []const u8) u32 {
    return std.mem.readInt(u32, p[0..4], .big);
}

fn intact(r: *const [REC]u8) bool {
    return crc32(r[0..16]) == get32(r[16..]);
}

const Node = struct {
    wal: [CAP]u8 = undefined,
    len: usize = 0,
    applied: usize = 0,
    kv: [KEYS]u32 = @splat(0),

    fn applyUpto(self: *Node, upto: usize) void {
        while (self.applied < upto) {
            const r = self.wal[self.applied * REC ..][0..REC];
            if (intact(r)) self.kv[get32(r[8..]) % KEYS] = get32(r[12..]);
            self.applied += 1;
        }
    }
};

var rng: u64 = 19019;
inline fn draw(n: u64) u32 {
    rng = rng * 48271 % 2147483647;
    return @intCast(rng % n);
}

var nodes: [3]Node = .{ .{}, .{}, .{} };

fn emit(cs: i64) void {
    var io: std.Io.Threaded = .init_single_threaded; // its set-up costs nothing
    var buf: [64]u8 = undefined;
    const s = std.fmt.bufPrint(&buf, "CHECKSUM={d}\n", .{cs}) catch unreachable;
    std.Io.File.stdout().writeStreamingAll(io.io(), s) catch {};
}

pub fn main() !void {
    var nxt = [3]usize{ 1, 1, 1 };
    var mtch = [3]usize{ 0, 0, 0 };
    var commit: usize = 0;
    var sent: i64 = 0;
    var dropped: i64 = 0;
    var crc_rejects: i64 = 0;
    var acks_lost: i64 = 0;
    for (0..TICKS + DRAIN) |t| {
        if (t < TICKS) {
            const l = &nodes[0];
            const o = l.len * REC;
            put32(l.wal[o..], @intCast(l.len + 1));
            put32(l.wal[o + 4 ..], 1);
            put32(l.wal[o + 8 ..], draw(KEYS));
            put32(l.wal[o + 12 ..], draw(1000000));
            put32(l.wal[o + 16 ..], crc32(l.wal[o..][0..16]));
            l.len += 1;
        }
        const leader_commit = commit;
        for (1..3) |f| {
            const n0 = nxt[f];
            if (n0 > nodes[0].len) continue;
            const cnt: usize = @min(nodes[0].len - n0 + 1, BATCH);
            const r1 = draw(100);
            const r2 = draw(100);
            const r3 = draw(100);
            sent += 1;
            if (r1 < DROP_PCT) {
                dropped += 1;
                continue;
            }
            var msg: [BATCH * REC]u8 = undefined;
            @memcpy(msg[0 .. cnt * REC], nodes[0].wal[(n0 - 1) * REC ..][0 .. cnt * REC]);
            if (r2 < CORRUPT_PCT) msg[draw(cnt * REC)] ^= 0x5A;
            const fol = &nodes[f];
            for (0..cnt) |j| {
                const r = msg[j * REC ..][0..REC];
                if (!intact(r)) {
                    crc_rejects += 1;
                    break;
                }
                const idx: usize = get32(r);
                if (idx == fol.len + 1) {
                    @memcpy(fol.wal[fol.len * REC ..][0..REC], r);
                    fol.len += 1;
                } else if (idx > fol.len + 1) break;
            }
            fol.applyUpto(@min(leader_commit, fol.len));
            if (r3 < ACK_DROP_PCT) {
                acks_lost += 1;
                continue;
            }
            mtch[f] = @max(mtch[f], fol.len);
            nxt[f] = fol.len + 1;
        }
        const m1 = @min(mtch[1], mtch[2]);
        const m2 = @max(mtch[1], mtch[2]);
        commit = @max(commit, @min(@max(nodes[0].len, m1), m2)); // the median of the three
        nodes[0].applyUpto(commit);
    }
    var cs: i64 = 0;
    const fold = struct {
        fn f(c: *i64, v: i64) void {
            c.* = @rem(c.* * 131 + v, MOD);
        }
    }.f;
    for (&nodes) |*n| fold(&cs, @intCast(n.len));
    fold(&cs, @intCast(commit));
    for (&nodes) |*n| fold(&cs, @intCast(n.applied));
    for ([_]i64{ sent, dropped, crc_rejects, acks_lost }) |v| fold(&cs, v);
    for (&nodes) |*n| {
        var d: i64 = 0;
        for (n.kv) |v| d = @rem(d * 131 + v, MOD);
        fold(&cs, d);
    }
    for (nodes[0..2]) |*n| fold(&cs, crc32(n.wal[0 .. n.len * REC]));
    emit(cs);
}
