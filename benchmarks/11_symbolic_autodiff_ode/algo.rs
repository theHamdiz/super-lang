// 11_symbolic_autodiff_ode — 20k random expressions: simplify + forward dual AD,
// then dual-RK4 sensitivities of a stiff-ish ODE
const EXPRS: usize = 20000;
const POINTS: usize = 7;
const LANES: usize = 8; // the points, filled up to a full vector
const TRAJ: usize = 1024;
const STEPS: usize = 1000;
const MAXN: usize = 64;
const LEAF: [f64; 5] = [0.0, 1.0, 2.0, 0.5, -1.0];
const KINDS: [Op; 10] =
    [Op::Add, Op::Add, Op::Add, Op::Add, Op::Sub, Op::Mul, Op::Mul, Op::Mul, Op::Neg, Op::Sin];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Op {
    Const,
    Var,
    Add,
    Sub,
    Mul,
    Neg,
    Sin,
}

#[derive(Clone, Copy)]
struct Dual {
    v: f64,
    d: f64,
}

impl Dual {
    fn add(self, o: Dual) -> Dual { Dual { v: self.v + o.v, d: self.d + o.d } }
    fn sub(self, o: Dual) -> Dual { Dual { v: self.v - o.v, d: self.d - o.d } }
    fn mul(self, o: Dual) -> Dual { Dual { v: self.v * o.v, d: self.v * o.d + self.d * o.v } }
    fn neg(self) -> Dual { Dual { v: -self.v, d: -self.d } }
    fn scale(self, k: f64) -> Dual { Dual { v: self.v * k, d: self.d * k } }
    fn shift(self, k: f64) -> Dual { Dual { v: self.v + k, d: self.d } }

    // Sine and cosine without a branch, so that all points go through it side by side: the quarter turn n is
    // taken off (pi/2 in two parts, exact for |x| < 1e6), then polynomials on [-pi/4, pi/4].
    #[inline(always)]
    fn sin(self) -> Dual {
        let n = (self.v * 0.6366197723675814).round_ties_even();
        let r = (-n).mul_add(6.123233995736766e-17, (-n).mul_add(1.5707963267948966, self.v));
        let z = r * r;
        let s = -1.66666666666666324348e-01 + z * (8.33333333332248946124e-03 + z * (-1.98412698298579493134e-04
            + z * (2.75573137070700676789e-06 + z * (-2.50507602534068634195e-08 + z * 1.58969099521155010221e-10))));
        let c = 4.16666666666666019037e-02 + z * (-1.38888888888741095749e-03 + z * (2.48015872894767294178e-05
            + z * (-2.75573143513906633035e-07 + z * (2.08757232129817482790e-09 - z * 1.13596475577881948265e-11))));
        let (s, c) = (r + r * z * s, 1.0 - 0.5 * z + z * z * c);
        let q = n as i64;
        let (a, b) = if q & 1 != 0 { (c, s) } else { (s, c) };
        Dual { v: if q & 2 != 0 { -a } else { a }, d: self.d * if (q + 1) & 2 != 0 { -b } else { b } }
    }
}

struct Tree {
    op: [Op; MAXN],
    a: [u8; MAXN],
    b: [u8; MAXN],
    cv: [f64; MAXN],
    cnt: usize,
}

impl Tree {
    fn new() -> Self {
        Tree { op: [Op::Const; MAXN], a: [0; MAXN], b: [0; MAXN], cv: [0.0; MAXN], cnt: 0 }
    }

    fn push(&mut self, kind: Op, a: usize, b: usize, c: f64) -> usize {
        let n = self.cnt;
        self.cnt += 1;
        self.op[n] = kind;
        self.a[n] = a as u8;
        self.b[n] = b as u8;
        self.cv[n] = c;
        n
    }

    fn is_const(&self, i: usize, c: f64) -> bool {
        self.op[i] == Op::Const && self.cv[i] == c
    }
}

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = (self.0 * 1103515245 + 12345) % 2147483648;
        self.0
    }
}

fn gen(t: &mut Tree, rng: &mut Lcg, depth: u32) -> usize {
    let k = rng.next() / 256 % 10;
    if k < 2 || depth == 0 {
        let m = (rng.next() / 256 % 8) as usize;
        return if m < 3 { t.push(Op::Var, 0, 0, 0.0) } else { t.push(Op::Const, 0, 0, LEAF[m - 3]) };
    }
    let a = gen(t, rng, depth - 1);
    let b = if k < 8 { gen(t, rng, depth - 1) } else { 0 };
    t.push(KINDS[k as usize], a, b, 0.0)
}

// Algebraic rewrite of one node given the images `l`, `r` of its children.
fn simp_node(s: &mut Tree, kind: Op, cv: f64, l: usize, r: usize) -> usize {
    match kind {
        Op::Const => s.push(Op::Const, 0, 0, cv),
        Op::Var => s.push(Op::Var, 0, 0, 0.0),
        Op::Add => {
            if s.is_const(l, 0.0) { return r; }
            if s.is_const(r, 0.0) { return l; }
            if s.op[l] == Op::Const && s.op[r] == Op::Const { return s.push(Op::Const, 0, 0, s.cv[l] + s.cv[r]); }
            s.push(Op::Add, l, r, 0.0)
        }
        Op::Sub => {
            if s.is_const(r, 0.0) { return l; }
            if s.op[l] == Op::Const && s.op[r] == Op::Const { return s.push(Op::Const, 0, 0, s.cv[l] - s.cv[r]); }
            if l == r { return s.push(Op::Const, 0, 0, 0.0); }
            s.push(Op::Sub, l, r, 0.0)
        }
        Op::Mul => {
            if s.is_const(l, 0.0) || s.is_const(r, 0.0) { return s.push(Op::Const, 0, 0, 0.0); }
            if s.is_const(l, 1.0) { return r; }
            if s.is_const(r, 1.0) { return l; }
            if s.op[l] == Op::Const && s.op[r] == Op::Const { return s.push(Op::Const, 0, 0, s.cv[l] * s.cv[r]); }
            s.push(Op::Mul, l, r, 0.0)
        }
        Op::Neg => {
            if s.op[l] == Op::Const { return s.push(Op::Const, 0, 0, -s.cv[l]); }
            if s.op[l] == Op::Neg { return s.a[l] as usize; }
            s.push(Op::Neg, l, 0, 0.0)
        }
        Op::Sin => {
            if s.is_const(l, 0.0) { return s.push(Op::Const, 0, 0, 0.0); }
            s.push(Op::Sin, l, 0, 0.0)
        }
    }
}

fn simplify(t: &Tree, s: &mut Tree, rep: &mut [usize; MAXN]) {
    s.cnt = 0;
    for i in 0..t.cnt {
        rep[i] = simp_node(s, t.op[i], t.cv[i], rep[t.a[i] as usize], rep[t.b[i] as usize]);
    }
}

// Values and derivatives of one node at all the points.
#[derive(Clone, Copy)]
struct Duals {
    v: [f64; LANES],
    d: [f64; LANES],
}

impl Duals {
    fn at(&self, p: usize) -> Dual { Dual { v: self.v[p], d: self.d[p] } }
}

fn each(f: impl Fn(usize) -> Dual) -> Duals {
    let mut r = Duals { v: [0.0; LANES], d: [0.0; LANES] };
    for p in 0..LANES {
        let x = f(p);
        r.v[p] = x.v;
        r.d[p] = x.d;
    }
    r
}

fn eval_duals(t: &Tree, x: &[f64; LANES], e: &mut [Duals; MAXN]) {
    for i in 0..t.cnt {
        let (a, b) = (&e[t.a[i] as usize], &e[t.b[i] as usize]);
        e[i] = match t.op[i] {
            Op::Const => each(|_| Dual { v: t.cv[i], d: 0.0 }),
            Op::Var => each(|p| Dual { v: x[p], d: 1.0 }),
            Op::Add => each(|p| a.at(p).add(b.at(p))),
            Op::Sub => each(|p| a.at(p).sub(b.at(p))),
            Op::Mul => each(|p| a.at(p).mul(b.at(p))),
            Op::Neg => each(|p| a.at(p).neg()),
            Op::Sin => each(|p| a.at(p).sin()),
        };
    }
}

// Sine and half the cosine of the time.
fn forcing(t: f64) -> (f64, f64) {
    (t.sin(), 0.5 * t.cos())
}

// y' = -lam (y - sin t) + cos(t) / 2
fn rhs(f: (f64, f64), y: Dual, lam: Dual) -> Dual {
    lam.mul(y.shift(-f.0)).neg().shift(f.1)
}

// One step of all trajectories at once: they share the time, and so the forcing.
fn rk4_step(t: f64, h: f64, lam: &[f64; TRAJ], yv: &mut [f64; TRAJ], yd: &mut [f64; TRAJ]) {
    let (hh, h6) = (0.5 * h, h / 6.0);
    let (f1, f2, f4) = (forcing(t), forcing(t + hh), forcing(t + h));
    for j in 0..TRAJ {
        let ld = Dual { v: lam[j], d: 1.0 };
        let y = Dual { v: yv[j], d: yd[j] };
        let k1 = rhs(f1, y, ld);
        let k2 = rhs(f2, y.add(k1.scale(hh)), ld);
        let k3 = rhs(f2, y.add(k2.scale(hh)), ld);
        let k4 = rhs(f4, y.add(k3.scale(h)), ld);
        let y = y.add(k1.add(k2.scale(2.0)).add(k3.scale(2.0)).add(k4).scale(h6));
        yv[j] = y.v;
        yd[j] = y.d;
    }
}

fn main() {
    let mut rng = Lcg(20240611);
    let (mut t, mut s) = (Tree::new(), Tree::new());
    let mut rep = [0usize; MAXN];
    let zero = Duals { v: [0.0; LANES], d: [0.0; LANES] };
    let (mut ev, mut sev) = ([zero; MAXN], [zero; MAXN]);
    let x: [f64; LANES] = std::array::from_fn(|p| (p as f64 - 3.0) / 4.0);
    let (mut orig_nodes, mut simp_nodes, mut mismatch) = (0i64, 0i64, 0i64);
    let (mut acc_v, mut acc_d) = (0.0f64, 0.0f64);
    for _ in 0..EXPRS {
        t.cnt = 0;
        gen(&mut t, &mut rng, 4);
        let n = t.cnt;
        simplify(&t, &mut s, &mut rep);
        let m = s.cnt;
        orig_nodes += n as i64;
        simp_nodes += m as i64;
        eval_duals(&t, &x, &mut ev);
        eval_duals(&s, &x, &mut sev);
        for p in 0..POINTS {
            let (Dual { v: vo, d: dro }, Dual { v: vs, d: ds }) = (ev[n - 1].at(p), sev[rep[n - 1]].at(p));
            if (vo - vs).abs() > 0.000000001 * (1.0 + vo.abs()) { mismatch += 1; }
            if (dro - ds).abs() > 0.000000001 * (1.0 + dro.abs()) { mismatch += 1; }
            acc_v += vs;
            acc_d += ds;
        }
    }

    let lam: [f64; TRAJ] = std::array::from_fn(|j| 10.0 + j as f64 * 0.25);
    let (mut yv, mut yd, h) = ([1.0; TRAJ], [0.0; TRAJ], 0.002);
    for k in 0..STEPS {
        rk4_step(k as f64 * h, h, &lam, &mut yv, &mut yd);
    }
    let (sum_y, sum_dy) = (yv.iter().sum::<f64>(), yd.iter().sum::<f64>());

    let q = (acc_v * 10000.0).floor() as i64;
    let qd = (acc_d * 10000.0).floor() as i64;
    let y1 = (sum_y * 1000000.0).floor() as i64;
    let y2 = (sum_dy * 1000000000.0).floor() as i64;
    let cs = orig_nodes + simp_nodes * 7 + mismatch * 13 + q * 3 + qd * 5 + y1 * 11 + y2 * 17;
    println!("CHECKSUM={cs}");
}
