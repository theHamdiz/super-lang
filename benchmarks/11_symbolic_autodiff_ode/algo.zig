// 11_symbolic_autodiff_ode — 20k random expressions: simplify + forward dual AD,
// then dual-RK4 sensitivities of a stiff-ish ODE
const std = @import("std");
pub const std_options: std.Options = .{ .signal_stack_size = null };

const Op = enum(u8) { konst, variable, add, sub, mul, neg, sin };
const EXPRS = 20000;
const POINTS = 7;
const LANES = 8; // the points, filled up to a full vector
const Lanes = @Vector(LANES, f64);
const TRAJ = 1024;
const STEPS = 1000;
const MAXN = 64;
const LEAF = [5]f64{ 0.0, 1.0, 2.0, 0.5, -1.0 };
const KINDS = [10]Op{ .add, .add, .add, .add, .sub, .mul, .mul, .mul, .neg, .sin };

fn all(k: f64) Lanes {
    return @splat(k);
}

/// Dual numbers, one in every lane.
const Dual = struct {
    v: Lanes,
    d: Lanes,
    fn add(a: Dual, b: Dual) Dual { return .{ .v = a.v + b.v, .d = a.d + b.d }; }
    fn sub(a: Dual, b: Dual) Dual { return .{ .v = a.v - b.v, .d = a.d - b.d }; }
    fn mul(a: Dual, b: Dual) Dual { return .{ .v = a.v * b.v, .d = a.v * b.d + a.d * b.v }; }
    fn neg(a: Dual) Dual { return .{ .v = -a.v, .d = -a.d }; }
    fn scale(a: Dual, k: f64) Dual { return .{ .v = a.v * all(k), .d = a.d * all(k) }; }
    fn shift(a: Dual, k: f64) Dual { return .{ .v = a.v + all(k), .d = a.d }; }

    /// Sine and cosine without a branch: the quarter turn n is taken off (pi/2 in two parts, exact for
    /// |x| < 1e6), then polynomials on [-pi/4, pi/4].
    fn sin(a: Dual) Dual {
        const n = @round(a.v * all(0.6366197723675814));
        const r = @mulAdd(Lanes, -n, all(6.123233995736766e-17), @mulAdd(Lanes, -n, all(1.5707963267948966), a.v));
        const z = r * r;
        const s = r + r * z * poly(z, &.{
            -1.66666666666666324348e-01, 8.33333333332248946124e-03, -1.98412698298579493134e-04,
            2.75573137070700676789e-06, -2.50507602534068634195e-08, 1.58969099521155010221e-10,
        });
        const c = all(1.0) - all(0.5) * z + z * z * poly(z, &.{
            4.16666666666666019037e-02, -1.38888888888741095749e-03, 2.48015872894767294178e-05,
            -2.75573143513906633035e-07, 2.08757232129817482790e-09, -1.13596475577881948265e-11,
        });
        const q: @Vector(LANES, i64) = @intFromFloat(n);
        const one: @Vector(LANES, i64) = @splat(1);
        const two: @Vector(LANES, i64) = @splat(2);
        const odd = q & one == one;
        const sine = @select(f64, odd, c, s);
        const cosine = @select(f64, odd, s, c);
        return .{
            .v = @select(f64, q & two == two, -sine, sine),
            .d = a.d * @select(f64, (q + one) & two == two, -cosine, cosine),
        };
    }

    fn poly(z: Lanes, comptime coefs: []const f64) Lanes {
        var r = all(0.0);
        comptime var i = coefs.len;
        inline while (i > 0) : (i -= 1) r = r * z + all(coefs[i - 1]);
        return r;
    }
};

const Tree = struct {
    op: [MAXN]Op = @splat(.konst),
    a: [MAXN]u8 = @splat(0),
    b: [MAXN]u8 = @splat(0),
    cv: [MAXN]f64 = @splat(0.0),
    cnt: usize = 0,

    fn push(self: *Tree, kind: Op, a: usize, b: usize, c: f64) usize {
        const n = self.cnt;
        self.cnt += 1;
        self.op[n] = kind;
        self.a[n] = @intCast(a);
        self.b[n] = @intCast(b);
        self.cv[n] = c;
        return n;
    }

    fn isConst(self: *const Tree, i: usize, c: f64) bool {
        return self.op[i] == .konst and self.cv[i] == c;
    }
};

var rng_state: u64 = 20240611;
fn lcg() u64 {
    rng_state = (rng_state * 1103515245 + 12345) % 2147483648;
    return rng_state;
}

fn gen(t: *Tree, depth: u32) usize {
    const k = lcg() / 256 % 10;
    if (k < 2 or depth == 0) {
        const m = lcg() / 256 % 8;
        return if (m < 3) t.push(.variable, 0, 0, 0.0) else t.push(.konst, 0, 0, LEAF[m - 3]);
    }
    const a = gen(t, depth - 1);
    const b: usize = if (k < 8) gen(t, depth - 1) else 0;
    return t.push(KINDS[k], a, b, 0.0);
}

fn simpNode(s: *Tree, kind: Op, cv: f64, l: usize, r: usize) usize {
    switch (kind) {
        .konst => return s.push(.konst, 0, 0, cv),
        .variable => return s.push(.variable, 0, 0, 0.0),
        .add => {
            if (s.isConst(l, 0.0)) return r;
            if (s.isConst(r, 0.0)) return l;
            if (s.op[l] == .konst and s.op[r] == .konst) return s.push(.konst, 0, 0, s.cv[l] + s.cv[r]);
            return s.push(.add, l, r, 0.0);
        },
        .sub => {
            if (s.isConst(r, 0.0)) return l;
            if (s.op[l] == .konst and s.op[r] == .konst) return s.push(.konst, 0, 0, s.cv[l] - s.cv[r]);
            if (l == r) return s.push(.konst, 0, 0, 0.0);
            return s.push(.sub, l, r, 0.0);
        },
        .mul => {
            if (s.isConst(l, 0.0) or s.isConst(r, 0.0)) return s.push(.konst, 0, 0, 0.0);
            if (s.isConst(l, 1.0)) return r;
            if (s.isConst(r, 1.0)) return l;
            if (s.op[l] == .konst and s.op[r] == .konst) return s.push(.konst, 0, 0, s.cv[l] * s.cv[r]);
            return s.push(.mul, l, r, 0.0);
        },
        .neg => {
            if (s.op[l] == .konst) return s.push(.konst, 0, 0, -s.cv[l]);
            if (s.op[l] == .neg) return s.a[l];
            return s.push(.neg, l, 0, 0.0);
        },
        .sin => {
            if (s.isConst(l, 0.0)) return s.push(.konst, 0, 0, 0.0);
            return s.push(.sin, l, 0, 0.0);
        },
    }
}

fn simplify(t: *const Tree, s: *Tree, rep: *[MAXN]usize) void {
    s.cnt = 0;
    for (0..t.cnt) |i| {
        rep[i] = simpNode(s, t.op[i], t.cv[i], rep[t.a[i]], rep[t.b[i]]);
    }
}

/// The dual value of every node, at all the points.
fn evalDual(t: *const Tree, x: Lanes, e: *[MAXN]Dual) void {
    for (0..t.cnt) |i| {
        const a = &e[t.a[i]];
        const b = &e[t.b[i]];
        e[i] = switch (t.op[i]) {
            .konst => .{ .v = all(t.cv[i]), .d = all(0.0) },
            .variable => .{ .v = x, .d = all(1.0) },
            .add => a.add(b.*),
            .sub => a.sub(b.*),
            .mul => a.mul(b.*),
            .neg => a.neg(),
            .sin => a.sin(),
        };
    }
}

const Forcing = struct {
    sin: f64,
    half_cos: f64,
    fn at(t: f64) Forcing { return .{ .sin = @sin(t), .half_cos = 0.5 * @cos(t) }; }
};

/// y' = -lam (y - sin t) + cos(t) / 2
inline fn rhs(f: Forcing, y: Dual, lam: Dual) Dual {
    return lam.mul(y.shift(-f.sin)).neg().shift(f.half_cos);
}

/// One step of all trajectories at once: they share the time, and so the forcing.
fn rk4Step(t: f64, h: f64, lams: []const Dual, ys: []Dual) void {
    const hh = 0.5 * h;
    const f1 = Forcing.at(t);
    const f2 = Forcing.at(t + hh);
    const f4 = Forcing.at(t + h);
    for (lams, ys) |lam, *y| {
        const k1 = rhs(f1, y.*, lam);
        const k2 = rhs(f2, y.add(k1.scale(hh)), lam);
        const k3 = rhs(f2, y.add(k2.scale(hh)), lam);
        const k4 = rhs(f4, y.add(k3.scale(h)), lam);
        y.* = y.add(k1.add(k2.scale(2.0)).add(k3.scale(2.0)).add(k4).scale(h / 6.0));
    }
}

pub fn main() !void {
    var t = Tree{};
    var s = Tree{};
    var rep: [MAXN]usize = @splat(0);
    var ev: [MAXN]Dual = undefined;
    var sev: [MAXN]Dual = undefined;
    const x = (std.simd.iota(f64, LANES) - all(3.0)) / all(4.0);
    var orig_nodes: i64 = 0;
    var simp_nodes: i64 = 0;
    var mismatch: i64 = 0;
    var acc_v: f64 = 0.0;
    var acc_d: f64 = 0.0;
    for (0..EXPRS) |_| {
        t.cnt = 0;
        _ = gen(&t, 4);
        const n = t.cnt;
        simplify(&t, &s, &rep);
        const m = s.cnt;
        orig_nodes += @intCast(n);
        simp_nodes += @intCast(m);
        evalDual(&t, x, &ev);
        evalDual(&s, x, &sev);
        const vos: [LANES]f64 = ev[n - 1].v;
        const dros: [LANES]f64 = ev[n - 1].d;
        const vss: [LANES]f64 = sev[rep[n - 1]].v;
        const dss: [LANES]f64 = sev[rep[n - 1]].d;
        for (vos[0..POINTS], dros[0..POINTS], vss[0..POINTS], dss[0..POINTS]) |vo, dro, vs, ds| {
            if (@abs(vo - vs) > 0.000000001 * (1.0 + @abs(vo))) mismatch += 1;
            if (@abs(dro - ds) > 0.000000001 * (1.0 + @abs(dro))) mismatch += 1;
            acc_v += vs;
            acc_d += ds;
        }
    }

    var lams: [TRAJ / LANES]Dual = undefined;
    var ys: [TRAJ / LANES]Dual = @splat(.{ .v = all(1.0), .d = all(0.0) });
    for (&lams, 0..) |*lam, j| {
        const first: f64 = @floatFromInt(j * LANES);
        lam.* = .{ .v = all(10.0) + (all(first) + std.simd.iota(f64, LANES)) * all(0.25), .d = all(1.0) };
    }
    const h = 0.002;
    for (0..STEPS) |k| rk4Step(@as(f64, @floatFromInt(k)) * h, h, &lams, &ys);
    var sum_y: f64 = 0.0;
    var sum_dy: f64 = 0.0;
    for (ys) |y| {
        inline for (0..LANES) |l| {
            sum_y += y.v[l];
            sum_dy += y.d[l];
        }
    }

    const q: i64 = @intFromFloat(@floor(acc_v * 10000.0));
    const qd: i64 = @intFromFloat(@floor(acc_d * 10000.0));
    const y1: i64 = @intFromFloat(@floor(sum_y * 1000000.0));
    const y2: i64 = @intFromFloat(@floor(sum_dy * 1000000000.0));
    const cs: i64 = orig_nodes + simp_nodes * 7 + mismatch * 13 + q * 3 + qd * 5 + y1 * 11 + y2 * 17;
    var buf: [64]u8 = undefined;
    var io: std.Io.Threaded = .init_single_threaded; // its set-up costs nothing
    var w = std.Io.File.stdout().writer(io.io(), &buf);
    try w.interface.print("CHECKSUM={d}\n", .{cs});
    try w.interface.flush();
}
