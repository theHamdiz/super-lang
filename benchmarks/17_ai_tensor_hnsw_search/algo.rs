// 17_ai_tensor_hnsw_search — fixed-point (Q10) transformer blocks (causal attention, softmax,
// ReLU FFN, RMS norm) on 12 sequences, then brute-force top-10 cosine search over 4096 unit
// vectors of dim 32 using the pooled embeddings as queries. Integer-only => bit-exact everywhere.
// Build: rustc -C opt-level=3 -C target-cpu=native algo.rs

const MOD: i64 = 1_000_000_007;
const BIAS: i64 = 1 << 40;
const D: usize = 32;
const T: usize = 16;
const FF: usize = 64;
const LAYERS: usize = 2;
const SEQS: usize = 12;
const NV: usize = 4096;
const K: usize = 10;
const P: u32 = 2147483647;
const LANES: usize = 32; // random numbers drawn side by side

/// a * b modulo P = 2^31 - 1: the bits above the 31st count once more from below.
fn mulmod(a: u32, b: u32) -> u32 {
    let x = a as u64 * b as u64;
    let r = (x as u32 & P) + (x >> 31) as u32;
    r.min(r.wrapping_sub(P))
}

/// The next LANES numbers, and the factor that leads to those after them.
struct Lcg {
    next: [u32; LANES],
    jump: u32,
}

impl Lcg {
    fn new(mut s: u32) -> Lcg {
        let mut rng = Lcg { next: [0; LANES], jump: 1 };
        for next in &mut rng.next {
            s = mulmod(s, 48271);
            *next = s;
            rng.jump = mulmod(rng.jump, 48271);
        }
        rng
    }

    /// Fills `out` with numbers from -half to half.
    #[inline(always)]
    fn draw(&mut self, out: &mut [i16], half: i32) {
        for lanes in out.as_chunks_mut::<LANES>().0 {
            for l in 0..LANES {
                lanes[l] = ((self.next[l] % (2 * half as u32 + 1)) as i32 - half) as i16;
                self.next[l] = mulmod(self.next[l], self.jump);
            }
        }
    }
}

/// Exact, as an f64 holds every `n` here.
fn isqrt(n: i64) -> i32 {
    (n as f64).sqrt() as i32
}

/// exp(-f/1024) in Q10 for f in [0,1024] via 6-term Taylor series.
#[inline(always)]
fn exp_frac(f: i32) -> i32 {
    let (mut term, mut sum) = (1024, 1024);
    for k in 1..=6 {
        term = ((term * f) >> 10) / k;
        sum += if k & 1 == 1 { -term } else { term };
    }
    sum.max(0)
}

/// exp(x/1024) in Q10 for x <= 0, without a branch, so that a row of them is worked out side by side.
#[inline(always)]
fn exp_q(x: i32, e1: i32) -> i32 {
    let n = -x >> 10;
    let mut r = exp_frac(-x & 1023);
    for i in 0..15 {
        r = if i < n { (r * e1) >> 10 } else { r };
    }
    if n >= 16 { 0 } else { r }
}

type Matrix<E, const N: usize, const M: usize> = [[E; M]; N];
type Hidden = Matrix<i32, T, D>;

/// x * w >> 10
fn matmul<const I: usize, const O: usize>(x: &Matrix<i32, T, I>, w: &Matrix<i16, I, O>) -> Matrix<i32, T, O> {
    x.map(|row| {
        let mut s = [0; O];
        for (x, w) in row.iter().zip(w) {
            for o in 0..O {
                s[o] += x * w[o] as i32;
            }
        }
        s.map(|s| s >> 10)
    })
}

fn add_norm(h: &mut Hidden, more: &Hidden) {
    for (row, more) in h.iter_mut().zip(more) {
        let mut ss = 0;
        for d in 0..D {
            row[d] += more[d];
            ss += row[d] as i64 * row[d] as i64;
        }
        let inv = ((1 << 20) / (isqrt(ss / D as i64) + 1)) as i64;
        *row = row.map(|v| ((v as i64 * inv) >> 10) as i32);
    }
}

fn random<const N: usize, const M: usize>(rng: &mut Lcg) -> Matrix<i16, N, M> {
    let mut w = [[0; M]; N];
    rng.draw(w.as_flattened_mut(), 128);
    w
}

struct Layer {
    wq: Matrix<i16, D, D>,
    wk: Matrix<i16, D, D>,
    wv: Matrix<i16, D, D>,
    wo: Matrix<i16, D, D>,
    w1: Matrix<i16, D, FF>,
    w2: Matrix<i16, FF, D>,
}

impl Layer {
    fn random(rng: &mut Lcg) -> Layer {
        Layer { wq: random(rng), wk: random(rng), wv: random(rng), wo: random(rng), w1: random(rng), w2: random(rng) }
    }

    fn apply(&self, h: &mut Hidden, e1: i32) {
        let (q, k, v) = (matmul(h, &self.wq), matmul(h, &self.wk), matmul(h, &self.wv));
        let mut at = [[0; D]; T];
        for t in 0..T {
            let mut score = [-(1 << 30); T]; // what comes later gets no weight
            for j in 0..=t {
                let mut s = 0;
                for d in 0..D {
                    s += q[t][d] * k[j][d];
                }
                score[j] = s >> 13;
            }
            let best = score.iter().fold(i32::MIN, |best, &s| best.max(s));
            let prob = score.map(|s| exp_q(s - best, e1));
            let sum: i32 = prob.iter().sum();
            for j in 0..=t {
                let p = prob[j] * 1024 / sum;
                for d in 0..D {
                    at[t][d] += p * v[j][d];
                }
            }
            at[t] = at[t].map(|s| s >> 10);
        }
        add_norm(h, &matmul(&at, &self.wo));
        let f = matmul(h, &self.w1).map(|row| row.map(|v| v.max(0)));
        add_norm(h, &matmul(&f, &self.w2));
    }
}

fn dot(a: &[i16; D], b: &[i16; D]) -> i32 {
    let mut s = 0;
    for d in 0..D {
        s += a[d] as i32 * b[d] as i32;
    }
    s
}

fn normalize(v: &mut [i16; D]) {
    let inv = (1 << 20) / (isqrt(dot(v, v) as i64) + 1);
    *v = v.map(|v| ((v as i32 * inv) >> 10) as i16);
}

fn main() {
    let mut rng = Lcg::new(17017);
    let e1 = exp_frac(1024);
    let layers: [Layer; LAYERS] = std::array::from_fn(|_| Layer::random(&mut rng));
    let mut db = [[0; D]; NV];
    for row in &mut db {
        rng.draw(row, 1024);
        normalize(row);
    }
    let mut cs = 0;
    let mut fold = |v: i32| cs = (cs * 131 + v as i64 + BIAS) % MOD;
    for _ in 0..SEQS {
        let mut start = [[0; D]; T];
        rng.draw(start.as_flattened_mut(), 1024);
        let mut h = start.map(|row| row.map(|v| v as i32));
        for ly in &layers {
            ly.apply(&mut h, e1);
        }
        let mut query = [0; D];
        for d in 0..D {
            query[d] = (h.iter().map(|row| row[d]).sum::<i32>() >> 4) as i16;
            fold(query[d] as i32);
        }
        normalize(&mut query);
        let (mut top_s, mut top_i) = ([i32::MIN; K], [0; K]);
        for (i, row) in db.iter().enumerate() {
            let sc = dot(&query, row);
            if sc <= top_s[K - 1] {
                continue;
            }
            let mut p = K - 1;
            while p > 0 && top_s[p - 1] < sc {
                top_s[p] = top_s[p - 1];
                top_i[p] = top_i[p - 1];
                p -= 1;
            }
            top_s[p] = sc;
            top_i[p] = i as i32;
        }
        for j in 0..K {
            fold(top_i[j]);
            fold(top_s[j]);
        }
    }
    println!("CHECKSUM={cs}");
}
