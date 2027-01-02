//! 08_ecs — 2000 entities × 20 ticks, spatial-grid neighbour queries (SoA)
use std::arch::x86_64::*;
use std::array::from_fn;

const N: usize = 2000;
const TICKS: usize = 20;
const CELL: f64 = 10.0;
const GRID: i32 = 64;
/// The grid has a border of empty cells, so that every cell has eight neighbours.
const W: usize = GRID as usize + 2;
/// Distances are taken for this many entities at a time.
const LANES: usize = 8;

struct Lcg(u64);

impl Lcg {
    fn next_u(&mut self) -> u32 {
        self.0 = (self.0.wrapping_mul(1103515245).wrapping_add(12345)) % 2147483648;
        self.0 as u32
    }

    fn next_f(&mut self) -> f64 {
        self.next_u() as f64 / 2147483648.0
    }
}

/// The entities ordered by cell: those of cell `c` are first[c]..first[c + 1].
struct Grid {
    cells: [u32; N],
    first: [u32; W * W + 2],
    order: [u32; N],
    x: [f64; N + LANES],
    y: [f64; N + LANES],
}

fn line_of(p: f64) -> u32 {
    ((p / CELL) as i32).clamp(0, GRID - 1) as u32 + 1
}

impl Grid {
    /// A counting sort by cell.
    fn build(&mut self, px: &[f64; N], py: &[f64; N]) {
        self.cells = from_fn(|i| line_of(py[i]) * W as u32 + line_of(px[i]));
        self.first.fill(0);
        for &cell in &self.cells {
            self.first[cell as usize + 2] += 1;
        }
        let mut sum = 0;
        for first in &mut self.first {
            sum += *first;
            *first = sum;
        }
        for i in 0..N {
            let first = &mut self.first[self.cells[i] as usize + 1];
            let at = *first as usize;
            *first += 1;
            self.order[at] = i as u32;
            self.x[at] = px[i];
            self.y[at] = py[i];
        }
    }

    /// The entities of three cells in a row stand together.
    fn hits_near(&self, x: f64, y: f64, cell: usize) -> u32 {
        let mut hits = 0;
        for row in [cell - W, cell, cell + W] {
            let mut at = self.first[row - 1] as usize;
            let end = self.first[row + 2] as usize;
            loop {
                // SAFETY: a block begins at most at N, and LANES more places follow there.
                let near = unsafe {
                    let dx = _mm512_sub_pd(_mm512_set1_pd(x), _mm512_loadu_pd(&self.x[at]));
                    let dy = _mm512_sub_pd(_mm512_set1_pd(y), _mm512_loadu_pd(&self.y[at]));
                    let d2 = _mm512_fmadd_pd(dx, dx, _mm512_mul_pd(dy, dy));
                    _mm512_cmp_pd_mask::<_CMP_LT_OQ>(d2, _mm512_set1_pd(4.0))
                };
                hits += (near as u32 & ((1 << (end - at).min(LANES)) - 1)).count_ones();
                at += LANES;
                if at >= end {
                    break;
                }
            }
        }
        hits
    }
}

fn main() {
    let mut rng = Lcg(15482888);
    let (mut px, mut py, mut vx, mut vy) = ([0f64; N], [0f64; N], [0f64; N], [0f64; N]);
    let mut hp = [0i32; N];
    for i in 0..N {
        px[i] = rng.next_f() * 600.0;
        py[i] = rng.next_f() * 600.0;
        vx[i] = (rng.next_f() - 0.5) * 2.0;
        vy[i] = (rng.next_f() - 0.5) * 2.0;
        hp[i] = 10 + (rng.next_u() % 20) as i32;
    }
    let mut grid =
        Grid { cells: [0; N], first: [0; W * W + 2], order: [0; N], x: [0.0; N + LANES], y: [0.0; N + LANES] };

    for _ in 0..TICKS {
        for i in 0..N {
            px[i] += vx[i];
            py[i] += vy[i];
            vx[i] = if px[i] < 0.0 || px[i] > 600.0 { -vx[i] } else { vx[i] };
            vy[i] = if py[i] < 0.0 || py[i] > 600.0 { -vy[i] } else { vy[i] };
        }
        grid.build(&px, &py);
        for k in 0..N {
            // One of the hits is the entity itself.
            let i = grid.order[k] as usize;
            hp[i] -= (grid.hits_near(grid.x[k], grid.y[k], grid.cells[i] as usize) > 4) as i32;
        }
    }
    let mut cs: i64 = 0;
    for i in 0..N {
        cs += hp[i] as i64;
        cs += (px[i] * 10.0).floor() as i64;
        cs += (py[i] * 10.0).floor() as i64;
    }
    println!("CHECKSUM={cs}");
}
