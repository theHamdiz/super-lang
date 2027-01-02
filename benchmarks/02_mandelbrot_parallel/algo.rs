//! 02_mandelbrot — 1024×1024 maxiter 128, threads take every n-th row, 32 points of a row at a time
use std::array::from_fn;
use std::thread;

const W: usize = 1024;
const H: usize = 1024;
const MAXIT: usize = 128;
const LANES: usize = 32;

/// A block of points runs until the last of them has escaped; `inside` is 1 for those still counting.
fn row(y: usize) -> u64 {
    let cy = (y as f64 / H as f64) * 2.0 - 1.0;
    let mut count = [0u64; LANES];
    for x in (0..W).step_by(LANES) {
        let cx: [f64; LANES] = from_fn(|i| ((x + i) as f64 / W as f64) * 3.5 - 2.5);
        let (mut zx, mut zy) = ([0f64; LANES], [0f64; LANES]);
        let mut inside = [1u64; LANES];
        for _ in 0..MAXIT {
            let mut left = 0;
            for i in 0..LANES {
                let (zx2, zy2) = (zx[i] * zx[i], zy[i] * zy[i]);
                inside[i] &= (zx2 + zy2 <= 4.0) as u64;
                count[i] += inside[i];
                left |= inside[i];
                zy[i] = (2.0 * zx[i]).mul_add(zy[i], cy);
                zx[i] = zx2 - zy2 + cx[i];
            }
            if left == 0 {
                break;
            }
        }
    }
    count.iter().sum()
}

fn main() {
    // Two hardware threads share the vector units of one core.
    let n = thread::available_parallelism().map_or(1, |n| n.get().div_ceil(2));
    let share = |t: usize| (t..H).step_by(n).map(row).sum::<u64>();
    let cs: u64 = thread::scope(|s| {
        let others: Vec<_> = (1..n).map(|t| s.spawn(move || share(t))).collect();
        share(0) + others.into_iter().map(|h| h.join().unwrap()).sum::<u64>()
    });
    println!("CHECKSUM={cs}");
}
