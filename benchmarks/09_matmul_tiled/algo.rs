//! 09_matmul_tiled — 256×256 f64 cache-tiled multiply
use std::arch::x86_64::*;
use std::array::from_fn;

const N: usize = 256;
const TILE: usize = 32;
const ROWS: usize = 4;
const LANES: usize = 8;

type Strip = [__m512d; TILE / LANES];

fn load(from: &[f64]) -> Strip {
    let from: &[f64; TILE] = from.first_chunk().unwrap();
    // SAFETY: a strip has the size of TILE numbers.
    unsafe { from_fn(|v| _mm512_loadu_pd(&from[v * LANES])) }
}

/// Adds the product of ROWS rows of a tile of A and the tile `b` to C; the sums stay in registers.
fn multiply(a: &[f64], b: &[Strip; TILE], c: &mut [f64]) {
    let a: [&[f64; TILE]; ROWS] = from_fn(|r| a[r * N..].first_chunk().unwrap());
    let mut sums: [Strip; ROWS] = from_fn(|r| load(&c[r * N..]));
    for k in 0..TILE {
        for r in 0..ROWS {
            for v in 0..TILE / LANES {
                // SAFETY: plain arithmetic, for processors with AVX-512.
                sums[r][v] = unsafe { _mm512_fmadd_pd(_mm512_set1_pd(a[r][k]), b[k][v], sums[r][v]) };
            }
        }
    }
    for (r, sum) in sums.iter().enumerate() {
        for (to, lanes) in c[r * N..][..TILE].chunks_exact_mut(LANES).zip(sum) {
            // SAFETY: `to` has LANES places.
            unsafe { _mm512_storeu_pd(to.as_mut_ptr(), *lanes) };
        }
    }
}

fn main() {
    let a: Vec<f64> = (0..(N * N) as u32).map(|i| ((i * 17) % 100) as f64 / 100.0).collect();
    let b: Vec<f64> = (0..(N * N) as u32).map(|i| ((i * 31) % 100) as f64 / 100.0).collect();
    let mut c = vec![0f64; N * N];

    for jj in (0..N).step_by(TILE) {
        for kk in (0..N).step_by(TILE) {
            // Rows of B lie 2 KiB apart and would push each other out of the cache, so the tile gets its own place.
            let tile: [Strip; TILE] = from_fn(|k| load(&b[(kk + k) * N + jj..]));
            for i in (0..N).step_by(ROWS) {
                multiply(&a[i * N + kk..], &tile, &mut c[i * N + jj..]);
            }
        }
    }
    let fro: f64 = c.iter().fold(0.0, |s, &v| s + v * v);
    println!("CHECKSUM={}", (fro.sqrt() * 1000.0).floor() as i64);
}
