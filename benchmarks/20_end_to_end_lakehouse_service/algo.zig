// 20_end_to_end_lakehouse_service — in-process pipeline:
// ingest JSONL customers + CSV order batches -> filter/join/group -> fixed-point GD linear fit on the
// per-product aggregates -> serve HTTP-like request bytes (bearer-token check via SHA-256, Merkle root of
// the group table in every response) -> checksum of response bytes.
// Build: zig build-exe -OReleaseFast algo.zig
const std = @import("std");
pub const std_options: std.Options = .{ .signal_stack_size = null };
const Sha256 = std.crypto.hash.sha2.Sha256;

const MOD: i64 = 1_000_000_007;
const NCUST = 500;
const NPROD = 50;
const NREG = 8;
const NTIER = 4;
const NGRP = NREG * NTIER;
const BATCHES = 6;
const ROWS_PB = 4000;
const NREQ = 3000;
const NCLIENT = 8;
const ITERS = 400;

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

inline fn draw(n: u32) i64 {
    if (drawn == LANES) refill();
    defer drawn += 1;
    return rng[drawn] % n;
}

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
/// Zeros in front change nothing once the start value stands in the message, so they fill up the first block.
fn crc32(d: []const u8) u32 {
    const by16: Pair = .{ 0x1751997d0, 0x0ccaa009e };
    const by8: Pair = .{ 0x163cd6124, 0 };
    const divisor: Pair = .{ 0x1db710641, 0x1f7011641 };
    const low: Pair = @splat(0xFFFFFFFF);
    const part = d.len % 16;
    var head: [32]u8 = @splat(0);
    @memcpy(head[16 - part ..], d[0 .. 16 + part]);
    for (head[16 - part ..][0..4]) |*b| b.* ^= 0xFF;
    var a: Pair = @bitCast(head[0..16].*);
    var next: Pair = @bitCast(head[16..].*);
    var at = 16 + part;
    while (true) : (at += 16) {
        a = clmul("0x00", a, by16) ^ clmul("0x11", a, by16) ^ next;
        if (at == d.len) break;
        next = @bitCast(d[at..][0..16].*);
    }
    a = Pair{ a[1], 0 } ^ clmul("0x10", a, by16);
    const w: Words = @bitCast(a);
    a = @as(Pair, @bitCast(Words{ w[1], w[2], w[3], 0 })) ^ clmul("0x00", a & low, by8);
    const q = clmul("0x10", a & low, divisor) & low;
    return ~@as(Words, @bitCast(a ^ clmul("0x00", q, divisor)))[1];
}

fn sha256(msg: []const u8) [32]u8 {
    var out: [32]u8 = undefined;
    Sha256.hash(msg, &out, .{});
    return out;
}

/// Fixed-capacity byte writer. Numbers go 8 digits at a time, so the buffer needs 8 bytes to spare.
const Out = struct {
    b: []u8,
    n: usize = 0,

    /// Writes the parts, which are strings and numbers, one after the other.
    inline fn put(self: *Out, parts: anytype) void {
        inline for (parts) |part| {
            switch (@typeInfo(@TypeOf(part))) {
                .int => self.int(part),
                else => {
                    @memcpy(self.b[self.n..][0..part.len], part);
                    self.n += part.len;
                },
            }
        }
    }
    /// The digits of a large number above the lowest eight.
    noinline fn above(self: *Out, v: i64) void {
        self.int(v);
    }
    inline fn int(self: *Out, v: i64) void {
        var low: u64 = @intCast(v);
        var end: u64 = 1 << 56; // where the count of leading zeros, which are left out, stops at the latest
        if (v >= 100_000_000) {
            self.above(@divTrunc(v, 100_000_000));
            low %= 100_000_000;
            end = 1;
        }
        var x = low / 10000 | (low % 10000) << 32; // two halves, then four pairs, then eight digits
        var q = (x * 10486 >> 20) & 0x7f0000007f;
        x = q | (x - q * 100) << 16;
        q = (x * 103 >> 10) & 0x000f000f000f000f;
        x = q | (x - q * 10) << 8;
        const zeros: u6 = @intCast(@ctz(x | end) / 8);
        x = (x | 0x3030303030303030) >> (8 * zeros);
        self.b[self.n..][0..8].* = @bitCast(x);
        self.n += 8 - @as(usize, zeros);
    }
    fn slice(self: *const Out) []const u8 {
        return self.b[0..self.n];
    }
};

/// The number whose digits are b[from..to], at most 8 of them, with 8 bytes or more before `to`; -1 if there are none.
inline fn digits(b: []const u8, from: usize, to: usize) i64 {
    if (from == to) return -1;
    const above: u6 = @intCast(64 - 8 * (to - from));
    var x: u64 = @bitCast(b[to - 8 ..][0..8].*);
    x = (x ^ 0x3030303030303030) >> above << above; // zeros for what stands before the number
    x = (x *% 10 +% (x >> 8)) & 0x00ff00ff00ff00ff; // pairs, then halves, then all of it
    x = (x *% 100 +% (x >> 16)) & 0x0000ffff0000ffff;
    return @intCast((x *% 10000 +% (x >> 32)) & 0xffffffff);
}

/// One bit for every ',' and '\n' among the 64 bytes from `at` on; both stand before '0'.
inline fn separators(b: []const u8, at: usize) u64 {
    const block: @Vector(64, u8) = b[at..][0..64].*;
    return @bitCast(block < @as(@Vector(64, u8), @splat('0')));
}

/// Parse the decimal run at `p.*` (advancing it); -1 when there are no digits.
fn scanInt(b: []const u8, p: *usize) i64 {
    var v: i64 = 0;
    var have = false;
    while (p.* < b.len and b[p.*] >= '0' and b[p.*] <= '9') {
        v = v * 10 + (b[p.*] - '0');
        p.* += 1;
        have = true;
    }
    return if (have) v else -1;
}
fn isDigit(c: u8) bool {
    return c >= '0' and c <= '9';
}
var cbuf: [NCUST * 48 + 1]u8 = undefined;
var obuf: [ROWS_PB * 40 + 160]u8 = undefined;
var region_of: [NCUST]i64 = undefined;
var tier_of: [NCUST]i64 = undefined;
var grp_cnt: [NGRP]i64 = @splat(0);
var grp_qty: [NGRP]i64 = @splat(0);
var grp_rev: [NGRP]i64 = @splat(0);
var prod_cnt: [NPROD]i64 = @splat(0);
var prod_rev: [NPROD]i64 = @splat(0);
var prod_price: [NPROD]i64 = @splat(0);
var reg_prod_rev: [(NREG * NPROD)]i64 = @splat(0);
var pred_cents: [NPROD]i64 = @splat(0);

fn emit(cs: i64) void {
    var io: std.Io.Threaded = .init_single_threaded; // its set-up costs nothing
    var buf: [64]u8 = undefined;
    const s = std.fmt.bufPrint(&buf, "CHECKSUM={d}\n", .{cs}) catch unreachable;
    std.Io.File.stdout().writeStreamingAll(io.io(), s) catch {};
}

pub fn main() !void {
    seed(20020);
    var cs: i64 = 0;
    const fold = struct {
        fn f(c: *i64, v: i64) void {
            c.* = @rem(c.* * 131 + v, MOD);
        }
    }.f;

    // ---- ingest customers (JSONL) ----
    var cw = Out{ .b = &cbuf };
    for (0..NCUST) |i| {
        const id: i64 = @intCast(i * 7919 % NCUST);
        const r = draw(NREG);
        const t = draw(NTIER);
        cw.put(.{ "{\"id\":", id, ",\"region\":", r, ",\"tier\":", t, "}\n" });
    }
    const clen = cw.n;
    cbuf[clen] = 0;
    @memset(&region_of, -1);
    @memset(&tier_of, -1);
    var ncust: i64 = 0;
    var p: usize = 0;
    while (p < clen) {
        while (p < clen and !isDigit(cbuf[p])) p += 1;
        const id = scanInt(&cbuf, &p);
        while (!isDigit(cbuf[p])) p += 1;
        const r = scanInt(&cbuf, &p);
        while (!isDigit(cbuf[p])) p += 1;
        const t = scanInt(&cbuf, &p);
        region_of[@intCast(id)] = r;
        tier_of[@intCast(id)] = t;
        ncust += 1;
        while (p < clen and cbuf[p] != '\n') p += 1;
        p += 1;
    }

    // ---- ingest + filter/join/group order batches (CSV) ----
    var oid: i64 = 0;
    var rows: i64 = 0;
    var null_cust: i64 = 0;
    var bad_qty: i64 = 0;
    var valid: i64 = 0;
    for (0..BATCHES) |_| {
        var ow = Out{ .b = &obuf };
        ow.put(.{"order_id,cust_id,product,qty,price_cents\n"});
        for (0..ROWS_PB) |_| {
            const nf = draw(100);
            const c = draw(NCUST);
            const pr = draw(NPROD);
            const q = draw(9);
            const price = 100 + pr * 37 + draw(200);
            ow.put(.{ oid, "," });
            if (nf != 0) ow.put(.{c});
            ow.put(.{ ",", pr, ",", q, ",", price, "\n" });
            oid += 1;
        }
        const olen = ow.n;
        var pos: usize = 0;
        while (obuf[pos] != '\n') pos += 1;
        pos += 1;
        var at = pos;
        var ends: u64 = 0; // the separators in the 64 bytes before `at`
        while (pos < olen) {
            var f: [5]i64 = undefined;
            for (&f) |*v| {
                while (ends == 0) : (at += 64) ends = separators(&obuf, at);
                const end = at - 64 + @ctz(ends);
                ends &= ends - 1;
                v.* = digits(&obuf, pos, end);
                pos = end + 1;
            }
            rows += 1;
            if (f[1] < 0) {
                null_cust += 1;
                continue;
            }
            if (f[3] <= 0) {
                bad_qty += 1;
                continue;
            }
            valid += 1;
            const rev = f[3] * f[4];
            const reg = region_of[@intCast(f[1])];
            const g: usize = @intCast(reg * NTIER + tier_of[@intCast(f[1])]);
            grp_cnt[g] += 1;
            grp_qty[g] += f[3];
            grp_rev[g] += rev;
            const pd: usize = @intCast(f[2]);
            prod_cnt[pd] += 1;
            prod_rev[pd] += rev;
            prod_price[pd] += f[4];
            reg_prod_rev[@as(usize, @intCast(reg)) * NPROD + pd] += rev;
        }
    }

    // ---- fit y = w*x + b (w in Q16) by gradient descent on per-product aggregates ----
    var xs: [NPROD]i64 = undefined;
    var ys: [NPROD]i64 = undefined;
    var n: usize = 0;
    for (0..NPROD) |pd| {
        if (prod_cnt[pd] > 0) {
            xs[n] = @divTrunc(@divTrunc(prod_price[pd], prod_cnt[pd]), 16);
            ys[n] = @divTrunc(@divTrunc(prod_rev[pd], prod_cnt[pd]), 16);
            n += 1;
        }
    }
    const ni: i64 = @intCast(n);
    var w: i64 = 0;
    var bias: i64 = 0;
    for (0..ITERS) |_| {
        var gw: i64 = 0;
        var gb: i64 = 0;
        for (0..n) |i| {
            const err = @divTrunc(w * xs[i], 65536) + bias - ys[i];
            gw += err * xs[i];
            gb += err;
        }
        w -= @divTrunc(gw * 65536, ni * 8000);
        bias -= @divTrunc(gb, ni * 4);
    }
    var loss: i64 = 0;
    for (0..n) |i| {
        const err = @divTrunc(w * xs[i], 65536) + bias - ys[i];
        loss += err * err;
    }
    for (0..NPROD) |pd| {
        const x: i64 = if (prod_cnt[pd] > 0) @divTrunc(@divTrunc(prod_price[pd], prod_cnt[pd]), 16) else 0;
        const y = @divTrunc(w * x, 65536) + bias;
        pred_cents[pd] = @max(y, 0) * 16;
    }

    // ---- merkle root over the region x tier group table ----
    var level: [NGRP][32]u8 = undefined;
    for (0..NGRP) |g| {
        var leaf: [32]u8 = undefined;
        const vals = [4]i64{ @intCast(g), grp_cnt[g], grp_qty[g], grp_rev[g] };
        for (vals, 0..) |v, k| std.mem.writeInt(u64, leaf[k * 8 ..][0..8], @intCast(v), .big);
        level[g] = sha256(&leaf);
    }
    var m: usize = NGRP;
    while (m > 1) : (m /= 2) {
        for (0..m / 2) |i| level[i] = sha256(std.mem.asBytes(level[2 * i ..][0..2]));
    }
    const root = level[0];
    const root_hex = std.fmt.bytesToHex(root, .lower);

    // ---- client tokens ----
    var tokens: [NCLIENT][16]u8 = undefined;
    for (&tokens, 0..) |*token, k| {
        const digest = sha256(&.{ 'k', 'e', 'y', '-', '0' + @as(u8, @intCast(k)) });
        token.* = std.fmt.bytesToHex(digest[0..8], .lower);
    }

    // ---- serve ----
    var ok200: i64 = 0;
    var un401: i64 = 0;
    var nf404: i64 = 0;
    var total_bytes: i64 = 0;
    var resp_cs: i64 = 0;
    var reqb: [512]u8 = undefined;
    var bodyb: [512]u8 = undefined;
    var respb: [1024]u8 = undefined;
    for (0..NREQ) |_| {
        const k: usize = @intCast(draw(NCLIENT));
        const pq = draw(60);
        const rg = draw(NREG);
        const bad = draw(100);
        const at: usize = @intCast(draw(16));
        var rq = Out{ .b = &reqb };
        rq.put(.{
            "GET /v1/product/", pq, "?region=", rg, " HTTP/1.1\r\nHost: lake\r\nX-Client: ", @as(i64, @intCast(k)),
            "\r\nAuthorization: Bearer ",
        });
        const tpos = rq.n;
        rq.put(.{&tokens[k]});
        if (bad < 8) reqb[tpos + at] = 'z';
        rq.put(.{"\r\n\r\n"});
        const req = rq.slice();
        // server side: parse request bytes
        var status: i64 = 400;
        var pp: i64 = -1;
        var rr: i64 = -1;
        if (req.len > 16 and std.mem.startsWith(u8, req, "GET /v1/product/")) {
            var q: usize = 16;
            pp = scanInt(req, &q);
            q += 8;
            rr = scanInt(req, &q);
            const xc = std.mem.findPos(u8, req, q, "X-Client: ");
            const bt = std.mem.findPos(u8, req, q, "Bearer ");
            if (xc != null and bt != null) {
                var a: usize = xc.? + 10;
                const kk = scanInt(req, &a);
                const good = kk >= 0 and kk < NCLIENT and bt.? + 7 + 16 <= req.len and
                    std.mem.eql(u8, req[bt.? + 7 ..][0..16], &tokens[@intCast(kk)]);
                const known = pp >= 0 and pp < NPROD and rr >= 0 and rr < NREG and prod_cnt[@intCast(pp)] > 0;
                status = if (!good) 401 else if (known) 200 else 404;
            }
        }
        var bw = Out{ .b = &bodyb };
        var head: []const u8 = "HTTP/1.1 400 Bad Request";
        if (status == 200) {
            const pi: usize = @intCast(pp);
            bw.put(.{
                "{\"product\":", pp, ",\"region\":", rr, ",\"orders\":", prod_cnt[pi], ",\"revenue\":",
                prod_rev[pi], ",\"region_revenue\":", reg_prod_rev[@as(usize, @intCast(rr)) * NPROD + pi],
                ",\"forecast\":", pred_cents[pi], ",\"root\":\"", &root_hex, "\"}",
            });
            ok200 += 1;
            head = "HTTP/1.1 200 OK";
        } else if (status == 404) {
            bw.put(.{"{\"error\":\"not found\"}"});
            nf404 += 1;
            head = "HTTP/1.1 404 Not Found";
        } else if (status == 401) {
            bw.put(.{"{\"error\":\"unauthorized\"}"});
            un401 += 1;
            head = "HTTP/1.1 401 Unauthorized";
        } else {
            bw.put(.{"{\"error\":\"bad request\"}"});
        }
        var rw = Out{ .b = &respb };
        rw.put(.{ head, "\r\nContent-Length: ", @as(i64, @intCast(bw.n)), "\r\n\r\n", bw.slice() });
        total_bytes += @intCast(rw.n);
        resp_cs = @rem(resp_cs * 131 + crc32(rw.slice()), MOD);
    }

    // ---- checksum ----
    for ([_]i64{ ncust, rows, null_cust, bad_qty, valid }) |v| fold(&cs, v);
    for (0..NGRP) |g| {
        fold(&cs, grp_cnt[g]);
        fold(&cs, grp_qty[g]);
        fold(&cs, grp_rev[g]);
    }
    for (0..NPROD) |pd| {
        fold(&cs, prod_cnt[pd]);
        fold(&cs, prod_rev[pd]);
    }
    for ([_]i64{ w, bias, loss }) |v| fold(&cs, v);
    for (root) |b| fold(&cs, b);
    for ([_]i64{ ok200, un401, nf404, total_bytes, resp_cs }) |v| fold(&cs, v);
    emit(cs);
}
