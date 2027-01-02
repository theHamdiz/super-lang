// 12_sparse_fem_fft — 128x128 reaction-Poisson CSR, Jacobi-PCG x20, 2D FFT low-pass bank
use std::f64::consts::PI;

const G: usize = 128;
const N: usize = 16384;
const ITERS: usize = 20;
const LANES: usize = 8;
const LEVELS: usize = 7;

// Vectors that begin on a cache line, so that no eight lanes reach over two.
#[repr(align(64))]
struct Aligned<T>(T);

type Vector = [f64; N]; // the known length spares the checks of every index

// Every matrix entry is a multiple of 1/4, so an f32 holds it exactly; a column number fits 16 bits.
struct Csr {
    indptr: Vec<u32>,
    indices: Vec<u16>,
    values: Vec<f32>,
    diag: [f32; N],
}

fn build_system() -> Csr {
    let mut m = Csr {
        indptr: Vec::with_capacity(N + 1),
        indices: Vec::with_capacity(5 * N),
        values: Vec::with_capacity(5 * N),
        diag: [0.0; N],
    };
    m.indptr.push(0);
    for i in 0..N {
        let (row, col) = (i / G, i % G);
        let d = 4.0 + (i * 37 % 11) as f32 * 0.25;
        let mut entry = |present: bool, column: usize, value: f32| {
            if present {
                m.indices.push(column as u16);
                m.values.push(value);
            }
        };
        entry(row > 0, i.wrapping_sub(G), -1.0);
        entry(col > 0, i.wrapping_sub(1), -1.0);
        entry(true, i, d);
        entry(col < G - 1, i + 1, -1.0);
        entry(row < G - 1, i + G, -1.0);
        m.indptr.push(m.indices.len() as u32);
        m.diag[i] = d;
    }
    m
}

fn matvec(a: &Csr, x: &Vector, out: &mut Vector) {
    for r in 0..N {
        let row = a.indptr[r] as usize..a.indptr[r + 1] as usize;
        let entries = a.values[row.clone()].iter().zip(&a.indices[row]);
        out[r] = entries.map(|(&v, &c)| v as f64 * x[c as usize]).sum();
    }
}

// Sums in 32 lanes, so that the additions do not wait for each other.
fn dot(a: &Vector, b: &Vector) -> f64 {
    const WIDE: usize = 4 * LANES;
    let mut sum = [0.0; WIDE];
    for (a, b) in a.as_chunks::<WIDE>().0.iter().zip(b.as_chunks::<WIDE>().0) {
        for l in 0..WIDE {
            sum[l] = a[l].mul_add(b[l], sum[l]);
        }
    }
    sum.iter().sum()
}

// Solves A x = r from x = 0; r becomes the residual. `ap` holds A p, then the preconditioned residual z.
fn pcg(a: &Csr, x: &mut Vector, r: &mut Vector, p: &mut Vector, ap: &mut Vector) -> f64 {
    for i in 0..N {
        ap[i] = r[i] / a.diag[i] as f64;
        p[i] = ap[i];
    }
    let mut rz = dot(r, ap);
    for _ in 0..ITERS {
        matvec(a, p, ap);
        let alpha = rz / dot(p, ap);
        for i in 0..N {
            x[i] += alpha * p[i];
            r[i] -= alpha * ap[i];
            ap[i] = r[i] / a.diag[i] as f64;
        }
        let rz_new = dot(r, ap);
        let beta = rz_new / rz;
        for i in 0..N {
            p[i] = ap[i] + beta * p[i];
        }
        rz = rz_new;
    }
    dot(r, r)
}

// Bit-reversed positions, and the twiddle factors (cos, sin) of every level: level l has 2^l of them.
struct Fft {
    bitrev: [usize; G],
    tw: [[(f64, f64); G / 2]; LEVELS],
}

impl Fft {
    fn new() -> Self {
        let mut f = Fft { bitrev: [0; G], tw: [[(0.0, 0.0); G / 2]; LEVELS] };
        for i in 0..G {
            f.bitrev[i] = i.reverse_bits() >> (usize::BITS as usize - LEVELS);
        }
        for lvl in 0..LEVELS {
            let half = 1 << lvl;
            let ang = 0.0 - 2.0 * PI / (2 * half) as f64;
            for k in 0..half {
                let t = ang * k as f64;
                f.tw[lvl][k] = (t.cos(), t.sin());
            }
        }
        f
    }

    // Radix-2 FFT along one axis, eight lines side by side: elements of a line are `step` apart, lines `next`.
    fn axis(&self, re: &mut Vector, im: &mut Vector, step: usize, next: usize) {
        let mut buffer = Aligned([[[0.0f64; LANES]; G]; 2]);
        let [tr, ti] = &mut buffer.0;
        for line in (0..G).step_by(LANES) {
            for i in 0..G {
                for l in 0..LANES {
                    let at = self.bitrev[i] * step + (line + l) * next;
                    tr[i][l] = re[at];
                    ti[i][l] = im[at];
                }
            }
            for lvl in 0..LEVELS {
                let half = 1 << lvl;
                for start in (0..G).step_by(2 * half) {
                    for k in 0..half {
                        let (wr, wi) = self.tw[lvl][k];
                        let (a, b) = (start + k, start + k + half);
                        let (ar, ai, br, bi) = (tr[a], ti[a], tr[b], ti[b]);
                        for l in 0..LANES {
                            let r = br[l].mul_add(wr, -(bi[l] * wi));
                            let i = br[l].mul_add(wi, bi[l] * wr);
                            tr[b][l] = ar[l] - r;
                            ti[b][l] = ai[l] - i;
                            tr[a][l] = ar[l] + r;
                            ti[a][l] = ai[l] + i;
                        }
                    }
                }
            }
            for i in 0..G {
                for l in 0..LANES {
                    let at = i * step + (line + l) * next;
                    re[at] = tr[i][l];
                    im[at] = ti[i][l];
                }
            }
        }
    }

    fn fft2(&self, re: &mut Vector, im: &mut Vector) {
        self.axis(re, im, 1, G);
        self.axis(re, im, G, 1);
    }
}

fn main() {
    let mut vectors = Aligned([[0.0f64; N]; 4]);
    let [x, r, p, ap] = &mut vectors.0;
    for i in 0..N {
        r[i] = (((i * 7 + (i / G) * 13) % 17) as f64 - 8.0) / 8.0;
    }
    let res = pcg(&build_system(), x, r, p, ap).sqrt();
    let xs = dot(x, x);

    // The solver is done: its vectors now hold the spectrum of x and its filtered copy.
    let (sre, sim, fre, fim) = (x, r, p, ap);
    let fft = Fft::new();
    sim.fill(0.0);
    fft.fft2(sre, sim);

    let (mut energy, mut corner) = (0.0f64, 0.0f64);
    for cut in [64usize, 256, 1024] {
        for k in 0..N {
            let (ky, kx) = (k / G, k % G);
            let fy = if ky <= G / 2 { ky } else { G - ky };
            let fx = if kx <= G / 2 { kx } else { G - kx };
            let kept = fx * fx + fy * fy <= cut;
            fre[k] = if kept { sre[k] / N as f64 } else { 0.0 };
            fim[k] = if kept { sim[k] / N as f64 } else { 0.0 };
        }
        fft.fft2(fim, fre); // with the parts exchanged it is the inverse transform
        energy += dot(fre, fre);
        corner += fre[0] + fre[N / 2 + G / 2] + fre[N - 1];
    }

    let cs = (xs.sqrt() * 1000000.0).floor() as i64
        + (energy * 1000.0).floor() as i64
        + (corner * 1000000.0).floor() as i64
        + (res * 1000000000.0).floor() as i64;
    println!("CHECKSUM={cs}");
}
