// 15_physics2d_broadphase_solver - 6k circles/boxes: uniform spatial-hash broadphase,
// circle/box manifolds, sequential-impulse solver (4 iterations x 10 steps).
// Mirrors std.game.physics2d (grid build, candidate order, narrowphase, resolve).
use std::arch::x86_64::*;

const COLS: usize = 100;
const ROWS: usize = 60;
const N_DYN: usize = COLS * ROWS;
const FLOOR_TILES: usize = 62;
const WALL_TILES: usize = 40;
const STEPS: usize = 10;
const ITERS: usize = 4;
const MOD: i64 = 1_000_000_007;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Circle,
    Box,
}

struct Material {
    e: f64,
    mu: f64,
}
static MATERIALS: [Material; 1] = [Material { e: 0.2, mu: 0.4 }];

/// A body fills exactly one cache line. For a circle both half sizes are the radius.
#[derive(Clone, Copy)]
#[repr(align(64))]
struct Body {
    x: f64,
    y: f64,
    vx: f64,
    vy: f64,
    inv_mass: f64,
    hw: f64,
    hh: f64,
    shape: Shape,
    material: u8,
}

#[derive(Clone, Copy)]
struct Contact {
    nx: f64,
    ny: f64,
    depth: f64,
}

struct Rng(u64);
impl Rng {
    #[inline(always)]
    fn draw(&mut self, m: u64) -> i64 {
        self.0 = (self.0 * 1103515245 + 12345) % 2147483648;
        (self.0 / 256 % m) as i64
    }
}

fn inv(mass: f64) -> f64 {
    if mass <= 0.0 { 0.0 } else { 1.0 / mass }
}
fn circle(x: f64, y: f64, r: f64, mass: f64, vx: f64, vy: f64) -> Body {
    Body { x, y, vx, vy, inv_mass: inv(mass), hw: r, hh: r, shape: Shape::Circle, material: 0 }
}
fn aabb(x: f64, y: f64, hw: f64, hh: f64, mass: f64, vx: f64, vy: f64) -> Body {
    Body { x, y, vx, vy, inv_mass: inv(mass), hw, hh, shape: Shape::Box, material: 0 }
}

fn sign(v: f64) -> f64 {
    if v < 0.0 { -1.0 } else { 1.0 }
}
fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    if v < lo { lo } else if v > hi { hi } else { v }
}
fn pmax(a: f64, b: f64) -> f64 {
    if a > b { a } else { b }
}
fn pmin(a: f64, b: f64) -> f64 {
    if a < b { a } else { b }
}

fn circle_circle(a: &Body, b: &Body) -> Option<Contact> {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let rr = a.hw + b.hw;
    let d2 = dx * dx + dy * dy;
    if d2 >= rr * rr {
        return None;
    }
    if d2 == 0.0 {
        return Some(Contact { nx: 1.0, ny: 0.0, depth: rr });
    }
    let d = d2.sqrt();
    Some(Contact { nx: dx / d, ny: dy / d, depth: rr - d })
}

fn box_box(a: &Body, b: &Body) -> Option<Contact> {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let ox = a.hw + b.hw - dx.abs();
    let oy = a.hh + b.hh - dy.abs();
    if ox <= 0.0 || oy <= 0.0 {
        return None;
    }
    if ox < oy {
        return Some(Contact { nx: sign(dx), ny: 0.0, depth: ox });
    }
    Some(Contact { nx: 0.0, ny: sign(dy), depth: oy })
}

fn circle_box(a: &Body, b: &Body) -> Option<Contact> {
    let (lx, ly) = (a.x - b.x, a.y - b.y);
    let cx = clamp(lx, 0.0 - b.hw, b.hw);
    let cy = clamp(ly, 0.0 - b.hh, b.hh);
    let (fx, fy) = (lx - cx, ly - cy);
    let d2 = fx * fx + fy * fy;
    if d2 > 0.0 {
        if d2 >= a.hw * a.hw {
            return None;
        }
        let d = d2.sqrt();
        return Some(Contact { nx: (0.0 - fx) / d, ny: (0.0 - fy) / d, depth: a.hw - d });
    }
    let (px, py) = (b.hw - lx.abs(), b.hh - ly.abs());
    if px < py {
        return Some(Contact { nx: 0.0 - sign(lx), ny: 0.0, depth: px + a.hw });
    }
    Some(Contact { nx: 0.0, ny: 0.0 - sign(ly), depth: py + a.hw })
}

fn collide(a: &Body, b: &Body) -> Option<Contact> {
    match (a.shape, b.shape) {
        (Shape::Circle, Shape::Circle) => circle_circle(a, b),
        (Shape::Box, Shape::Box) => box_box(a, b),
        (Shape::Circle, Shape::Box) => circle_box(a, b),
        (Shape::Box, Shape::Circle) => {
            circle_box(b, a).map(|c| Contact { nx: 0.0 - c.nx, ny: 0.0 - c.ny, depth: c.depth })
        }
    }
}

fn resolve(a: &mut Body, b: &mut Body, c: Contact) {
    let (ia, ib) = (a.inv_mass, b.inv_mass);
    let isum = ia + ib;
    if isum == 0.0 {
        return;
    }
    let (rvx, rvy) = (b.vx - a.vx, b.vy - a.vy);
    let vn = rvx * c.nx + rvy * c.ny;
    if vn < 0.0 {
        let (ma, mb) = (&MATERIALS[a.material as usize], &MATERIALS[b.material as usize]);
        let e = pmin(ma.e, mb.e);
        let j = (0.0 - (1.0 + e)) * vn / isum;
        a.vx = a.vx - j * ia * c.nx;
        a.vy = a.vy - j * ia * c.ny;
        b.vx = b.vx + j * ib * c.nx;
        b.vy = b.vy + j * ib * c.ny;
        let (mut tx, mut ty) = (rvx - vn * c.nx, rvy - vn * c.ny);
        let tl = (tx * tx + ty * ty).sqrt();
        if tl > 0.000001 {
            tx /= tl;
            ty /= tl;
            let mut jt = (0.0 - (rvx * tx + rvy * ty)) / isum;
            let mu = (ma.mu * mb.mu).sqrt();
            let lim = mu * j;
            jt = clamp(jt, 0.0 - lim, lim);
            a.vx = a.vx - jt * ia * tx;
            a.vy = a.vy - jt * ia * ty;
            b.vx = b.vx + jt * ib * tx;
            b.vy = b.vy + jt * ib * ty;
        }
    }
    let corr = pmax(c.depth - 0.01, 0.0) / isum * 0.8;
    a.x = a.x - corr * ia * c.nx;
    a.y = a.y - corr * ia * c.ny;
    b.x = b.x + corr * ib * c.nx;
    b.y = b.y + corr * ib * c.ny;
}

fn bucket(cx: i16, cy: i16, mask: usize) -> usize {
    ((cx as i64 * 73856093) ^ (cy as i64 * 19349663)) as usize & mask
}

fn cell_key(cx: i16, cy: i16) -> u32 {
    (cx as u32) << 16 | cy as u16 as u32
}

/// The cells that a body touches: first and last column, first and last row.
#[derive(Clone, Copy, Default)]
struct Cells {
    x: (i16, i16),
    y: (i16, i16),
}

impl Cells {
    fn of(b: &Body, pad: f64, inv: f64) -> Cells {
        let cell = |v: f64| (v * inv).floor() as i64 as i16;
        Cells {
            x: (cell(b.x - b.hw - pad), cell(b.x + b.hw + pad)),
            y: (cell(b.y - b.hh - pad), cell(b.y + b.hh + pad)),
        }
    }

    #[inline(always)]
    fn each(self, mut visit: impl FnMut(i16, i16)) {
        for cy in self.y.0..self.y.1 + 1 {
            for cx in self.x.0..self.x.1 + 1 {
                visit(cx, cy);
            }
        }
    }
}

/// Uniform spatial hash. The entries of a bucket stand together, from `start[bucket]` on.
#[derive(Default)]
struct Grid {
    touched: Vec<Cells>,
    start: Vec<u32>,
    cells: Vec<u32>,
    owners: Vec<u16>,
    inv: f64,
    mask: usize,
}

const LANES: usize = 16;

impl Grid {
    fn build(&mut self, bodies: &[Body]) {
        let n = bodies.len();
        let (mut sum, mut big) = (0.0f64, 0.0f64);
        for b in bodies {
            let e = pmax(b.hw, b.hh);
            sum += e;
            big = pmax(big, e);
        }
        let mut cell = pmax(2.0 * sum / n as f64, big / 8.0);
        if cell < 0.000001 {
            cell = 1.0;
        }
        let inv = 1.0 / cell;
        let pad = cell * 0.1;
        let mut size = 16usize;
        while size < n * 2 {
            size *= 2;
        }
        self.inv = inv;
        self.mask = size - 1;
        let Grid { touched, start, cells, owners, .. } = self;
        touched.clear();
        touched.extend(bodies.iter().map(|b| Cells::of(b, pad, inv)));
        // count, add up, then place: a bucket's counter stands one further on until its entries are placed
        start.clear();
        start.resize(size + 2, 0);
        for c in touched.iter() {
            c.each(|cx, cy| start[bucket(cx, cy, size - 1) + 2] += 1);
        }
        let mut len = 0;
        for s in start.iter_mut() {
            len += *s;
            *s = len;
        }
        cells.resize(len as usize + LANES, 0); // so that a full vector can be read at every entry
        owners.resize(len as usize + LANES, 0);
        for (i, c) in touched.iter().enumerate() {
            c.each(|cx, cy| {
                let next = &mut start[bucket(cx, cy, size - 1) + 1];
                cells[*next as usize] = cell_key(cx, cy);
                owners[*next as usize] = i as u16;
                *next += 1;
            });
        }
    }

    /// Marks the bodies j > i whose registered cells overlap body i's padded AABB, one bit for each;
    /// returns the last word with a mark.
    #[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vbmi2,bmi2,popcnt")]
    fn candidates(&self, b: &Body, i: usize, list: &mut [u16], found: &mut [u64]) -> usize {
        let mut n = 0;
        let own = _mm256_set1_epi16(i as i16);
        let c = Cells::of(b, 0.1 / self.inv, self.inv);
        for cy in c.y.0..c.y.1 + 1 {
            for cx in c.x.0..c.x.1 + 1 {
                let slot = bucket(cx, cy, self.mask);
                let (first, end) = (self.start[slot] as usize, self.start[slot + 1] as usize);
                let key = _mm512_set1_epi32(cell_key(cx, cy) as i32);
                // 16 entries at a time, without a branch on what they hold
                for e in (first..end).step_by(LANES) {
                    // SAFETY: both tables go on for LANES entries after the last bucket.
                    let cells = unsafe { _mm512_loadu_epi32(self.cells.as_ptr().add(e).cast()) };
                    let owners = unsafe { _mm256_loadu_epi16(self.owners.as_ptr().add(e).cast()) };
                    let same = _mm512_cmpeq_epi32_mask(key, cells) & _mm256_cmpgt_epu16_mask(owners, own);
                    let hits = _bzhi_u32(same as u32, (end - e) as u32) as u16;
                    let room = &mut list[n..n + LANES];
                    // SAFETY: `room` holds a full vector.
                    unsafe { _mm256_storeu_epi16(room.as_mut_ptr().cast(), _mm256_maskz_compress_epi16(hits, owners)) };
                    n += hits.count_ones() as usize;
                }
            }
        }
        let mut last = 0;
        for &j in &list[..n] {
            let word = j as usize / 64;
            found[word] |= 1 << (j % 64);
            last = last.max(word);
        }
        last
    }
}

fn solve_pair(bodies: &mut [Body], i: usize, j: usize) -> i64 {
    let (lo, hi) = bodies.split_at_mut(j);
    let (a, b) = (&mut lo[i], &mut hi[0]);
    let near = ((b.x - a.x).abs() < a.hw + b.hw) & ((b.y - a.y).abs() < a.hh + b.hh);
    if near & (a.inv_mass + b.inv_mass > 0.0) {
        if let Some(c) = collide(a, b) {
            resolve(a, b, c);
            return 1;
        }
    }
    0
}

fn solve_grid(bodies: &mut [Body], g: &mut Grid, list: &mut [u16], found: &mut [u64]) -> i64 {
    g.build(bodies);
    let mut last = 0;
    for i in 0..bodies.len() {
        // SAFETY: the program is built for a processor with these instructions.
        let end = unsafe { g.candidates(&bodies[i], i, list, found) };
        for word in i / 64..end + 1 {
            let mut bits = std::mem::take(&mut found[word]);
            while bits != 0 {
                last += solve_pair(bodies, i, word * 64 + bits.trailing_zeros() as usize);
                bits &= bits - 1;
            }
        }
    }
    last
}

fn posmod(v: i64) -> i64 {
    ((v % MOD) + MOD) % MOD
}

fn fl(v: f64) -> i64 {
    v.floor() as i64
}

fn main() {
    let mut bodies: Vec<Body> = Vec::with_capacity(FLOOR_TILES + 2 * WALL_TILES + N_DYN);
    for k in 0..FLOOR_TILES {
        bodies.push(aabb(1.0 + 2.0 * k as f64, -1.0, 1.0, 1.0, 0.0, 0.0, 0.0));
    }
    for k in 0..WALL_TILES {
        bodies.push(aabb(-1.0, 1.0 + 2.0 * k as f64, 1.0, 1.0, 0.0, 0.0, 0.0));
    }
    for k in 0..WALL_TILES {
        bodies.push(aabb(122.0, 1.0 + 2.0 * k as f64, 1.0, 1.0, 0.0, 0.0, 0.0));
    }
    let mut r = Rng(150015);
    for i in 0..N_DYN {
        let (col, row) = ((i % COLS) as f64, (i / COLS) as f64);
        let kind = r.draw(3);
        let sw = 0.35 + r.draw(400001) as f64 * 0.000001;
        let sh = 0.35 + r.draw(400001) as f64 * 0.000001;
        let mass = 1.0 + r.draw(4) as f64;
        let jx = (r.draw(600001) - 300000) as f64 * 0.000001;
        let jy = (r.draw(600001) - 300000) as f64 * 0.000001;
        let vx = (r.draw(8000001) - 4000000) as f64 * 0.000001;
        let vy = (r.draw(8000001) - 4000000) as f64 * 0.000001;
        let x = 0.75 + col * 1.2 + jx;
        let y = 1.75 + row * 1.2 + jy;
        bodies.push(if kind == 0 { aabb(x, y, sw, sh, mass, vx, vy) } else { circle(x, y, sw, mass, vx, vy) });
    }

    let n = bodies.len();
    let mut grid = Grid::default();
    let mut list = vec![0; n + LANES];
    let mut found = vec![0; n / 64 + 1];
    let (mut cs, dt) = (0i64, 1.0f64 / 60.0);
    let damp = 1.0 / (1.0 + dt * 0.0);
    for s in 0..STEPS {
        for b in bodies.iter_mut().filter(|b| b.inv_mass > 0.0) {
            b.vx = (b.vx + 0.0 * dt) * damp;
            b.vy = (b.vy + -9.81 * dt) * damp;
            b.x = b.x + b.vx * dt;
            b.y = b.y + b.vy * dt;
        }
        let mut last = 0;
        for _ in 0..ITERS {
            last = solve_grid(&mut bodies, &mut grid, &mut list, &mut found);
        }
        cs += last * (s as i64 + 1);
    }
    let (mut h, mut ke) = (0i64, 0.0f64);
    for b in &bodies {
        for v in [b.x, b.y, b.vx, b.vy] {
            h = (h * 131 + posmod(fl(v * 1000.0))) % MOD;
        }
        if b.inv_mass > 0.0 {
            ke += 0.5 * (b.vx * b.vx + b.vy * b.vy) / b.inv_mass;
        }
    }
    cs += h + fl(ke * 10.0);
    println!("CHECKSUM={cs}");
}
