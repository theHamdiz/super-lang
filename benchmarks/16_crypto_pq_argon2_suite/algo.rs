// 16_crypto_pq_argon2_suite — Argon2id-like KDF (m=8KiB t=2 p=1) x32, SHA-256 Merkle of tags,
// toy lattice negacyclic NTT poly-mul (q=12289, n=256)
// Build: rustc -C opt-level=3 -C target-cpu=native algo.rs
use std::arch::x86_64::*;

const MOD: u64 = 1_000_000_007;
const NH: usize = 32;
const NB: usize = 32;
const PASSES: usize = 2;
const Q: u32 = 12289;
const N: usize = 256;
const PAIRS: usize = 6;

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u32 {
        self.0 = self.0 * 48271 % 2147483647;
        self.0 as u32
    }
}

#[repr(align(16))]
struct Rounds([u32; 64]);
static K: Rounds = Rounds([
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98,
    0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
    0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8,
    0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
    0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819,
    0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
    0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
    0xc67178f2,
]);

type Digest = [u8; 32];

/// The state of SHA-256 as the instructions of the processor keep it.
#[derive(Clone, Copy)]
struct State {
    abef: __m128i,
    cdgh: __m128i,
}

#[target_feature(enable = "sha,ssse3,sse4.1")]
fn compress(s: State, block: &[u8; 64]) -> State {
    let swap = _mm_set_epi64x(0x0c0d0e0f08090a0b, 0x0405060700010203);
    let (mut abef, mut cdgh) = (s.abef, s.cdgh);
    let mut w = [_mm_setzero_si128(); 4];
    for i in 0..4 {
        // SAFETY: the four vectors lie inside the block.
        w[i] = _mm_shuffle_epi8(unsafe { _mm_loadu_si128(block.as_ptr().cast::<__m128i>().add(i)) }, swap);
    }
    for i in 0..16 {
        // SAFETY: the sixteen vectors lie inside the table, which is aligned.
        let k = unsafe { _mm_load_si128(K.0.as_ptr().cast::<__m128i>().add(i)) };
        let (now, last) = (w[i & 3], w[(i + 3) & 3]);
        let wk = _mm_add_epi32(now, k);
        cdgh = _mm_sha256rnds2_epu32(cdgh, abef, wk);
        abef = _mm_sha256rnds2_epu32(abef, cdgh, _mm_shuffle_epi32::<0x0e>(wk));
        let sum = _mm_add_epi32(_mm_sha256msg1_epu32(now, w[(i + 1) & 3]), _mm_alignr_epi8::<4>(last, w[(i + 2) & 3]));
        w[i & 3] = _mm_sha256msg2_epu32(sum, last);
    }
    State { abef: _mm_add_epi32(s.abef, abef), cdgh: _mm_add_epi32(s.cdgh, cdgh) }
}

#[target_feature(enable = "sha,ssse3,sse4.1")]
fn hash(msg: &[u8]) -> Digest {
    let mut s = State {
        abef: _mm_set_epi32(0x6a09e667, 0xbb67ae85u32 as i32, 0x510e527f, 0x9b05688cu32 as i32),
        cdgh: _mm_set_epi32(0x3c6ef372, 0xa54ff53au32 as i32, 0x1f83d9ab, 0x5be0cd19),
    };
    let (blocks, rest) = msg.as_chunks::<64>();
    for block in blocks {
        s = compress(s, block);
    }
    let mut tail = [0u8; 64]; // no message here leaves more than 55 bytes over
    tail[..rest.len()].copy_from_slice(rest);
    tail[rest.len()] = 0x80;
    tail[56..].copy_from_slice(&(msg.len() as u64 * 8).to_be_bytes());
    s = compress(s, &tail);
    let swap = _mm_set_epi64x(0x08090a0b0c0d0e0f, 0x0001020304050607);
    let halves = [_mm_unpackhi_epi64(s.abef, s.cdgh), _mm_unpacklo_epi64(s.abef, s.cdgh)];
    // SAFETY: both types are 32 plain bytes.
    unsafe { std::mem::transmute(halves.map(|h| _mm_shuffle_epi8(h, swap))) }
}

fn sha256(msg: &[u8]) -> Digest {
    // SAFETY: the program is built for a processor with these instructions.
    unsafe { hash(msg) }
}

/// Eight rows of eight words.
type Block = [[u32; 8]; 8];
type Rows = [__m256i; 8];

#[target_feature(enable = "avx2,avx512f,avx512vl")]
fn blamka(x: __m256i, y: __m256i) -> __m256i {
    let low = _mm256_set1_epi32(0xFFFF);
    let product = _mm256_mullo_epi32(_mm256_and_si256(x, low), _mm256_and_si256(y, low));
    _mm256_add_epi32(_mm256_add_epi32(x, y), _mm256_slli_epi32::<1>(product))
}

/// The quarter-round on the words of four rows, for the 8 columns side by side.
#[target_feature(enable = "avx2,avx512f,avx512vl")]
fn mix(z: &mut Rows, ia: usize, ib: usize, ic: usize, id: usize) {
    let (mut a, mut b, mut c, mut d) = (z[ia], z[ib], z[ic], z[id]);
    a = blamka(a, b);
    d = _mm256_ror_epi32::<16>(_mm256_xor_si256(d, a));
    c = blamka(c, d);
    b = _mm256_ror_epi32::<12>(_mm256_xor_si256(b, c));
    a = blamka(a, b);
    d = _mm256_ror_epi32::<8>(_mm256_xor_si256(d, a));
    c = blamka(c, d);
    b = _mm256_ror_epi32::<7>(_mm256_xor_si256(b, c));
    z[ia] = a;
    z[ib] = b;
    z[ic] = c;
    z[id] = d;
}

#[target_feature(enable = "avx2,avx512f,avx512vl")]
fn mix_columns(z: &mut Rows) {
    mix(z, 0, 2, 4, 6);
    mix(z, 1, 3, 5, 7);
    mix(z, 0, 3, 4, 7);
    mix(z, 1, 2, 5, 6);
}

/// The rows turned over their diagonal: three rounds that interleave the halves of rows i and i + 4.
#[target_feature(enable = "avx2,avx512f,avx512vl")]
fn transpose(mut z: Rows) -> Rows {
    let low = _mm256_setr_epi32(0, 8, 1, 9, 2, 10, 3, 11);
    let high = _mm256_setr_epi32(4, 12, 5, 13, 6, 14, 7, 15);
    for _ in 0..3 {
        let old = z;
        for i in 0..4 {
            z[2 * i] = _mm256_permutex2var_epi32(old[i], low, old[i + 4]);
            z[2 * i + 1] = _mm256_permutex2var_epi32(old[i], high, old[i + 4]);
        }
    }
    z
}

fn xor(x: &Block, y: &Block) -> Block {
    std::array::from_fn(|i| std::array::from_fn(|k| x[i][k] ^ y[i][k]))
}

/// The rows of the block are mixed as the columns of the turned block.
#[target_feature(enable = "avx2,avx512f,avx512vl")]
fn permute(block: Block) -> Block {
    // SAFETY: both types are 256 plain bytes.
    let mut z = transpose(unsafe { std::mem::transmute::<Block, Rows>(block) });
    mix_columns(&mut z);
    z = transpose(z);
    mix_columns(&mut z);
    unsafe { std::mem::transmute(z) }
}

fn init_block(h0: &Digest, j: u8) -> Block {
    let mut msg = [0u8; 33];
    msg[..32].copy_from_slice(h0);
    msg[32] = j;
    let mut block = [[0; 8]; 8];
    let w = block.as_flattened_mut();
    for (w, bytes) in w.iter_mut().zip(sha256(&msg).as_chunks::<4>().0) {
        *w = u32::from_be_bytes(*bytes);
    }
    for k in 8..w.len() {
        w[k] = w[k - 8]
            .wrapping_add((w[k - 3] & 0xFFFF).wrapping_mul(40503))
            .wrapping_add((w[k - 1] >> 16).wrapping_mul(69069));
    }
    block
}

fn argon2_like(idx_pw: usize, rng: &mut Lcg) -> Digest {
    let mut msg = [0u8; 36];
    msg[..4].copy_from_slice(&[idx_pw as u8, (NB * 256 / 1024) as u8, PASSES as u8, 1]);
    for b in &mut msg[4..] {
        *b = rng.next() as u8;
    }
    let h0 = sha256(&msg);
    let mut b = [[[0; 8]; 8]; NB];
    b[0] = init_block(&h0, 0);
    b[1] = init_block(&h0, 1);
    for pass in 0..PASSES {
        for idx in (if pass == 0 { 2 } else { 0 })..NB {
            let prev = (idx + NB - 1) % NB;
            let r = if pass == 0 && idx < NB / 2 {
                ((pass * 131 + idx) as u32 * 40503 + 12345).wrapping_mul(69069)
            } else {
                b[prev][0][0]
            };
            let x = ((r >> 16) * (r >> 16)) >> 16;
            let area = if pass == 0 { idx as u32 - 1 } else { NB as u32 - 2 };
            let back = (area - 1 - ((area * x) >> 16)) as usize;
            let other = if pass == 0 { back } else { (idx + 1 + back) % NB };
            let mixed = xor(&b[prev], &b[other]);
            // SAFETY: the program is built for a processor with these instructions.
            let fresh = xor(&unsafe { permute(mixed) }, &mixed);
            b[idx] = if pass == 0 { fresh } else { xor(&b[idx], &fresh) };
        }
    }
    let mut bytes = [0u8; 256];
    for (bytes, w) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(b[NB - 1].as_flattened()) {
        *bytes = w.to_be_bytes();
    }
    sha256(&bytes)
}

// ---- negacyclic NTT over Z_12289[x]/(x^256+1); a product of two residues fits 32 bits ----
type Poly = [u32; N];

fn pow_mod(mut b: u32, mut e: u32) -> u32 {
    let mut r = 1;
    while e > 0 {
        if e & 1 == 1 {
            r = r * b % Q;
        }
        b = b * b % Q;
        e >>= 1;
    }
    r
}

/// Fills `v` with first * w^i.
fn powers(v: &mut [u32], mut first: u32, w: u32) {
    for x in v {
        *x = first;
        first = first * w % Q;
    }
}

/// The powers of `w` that the stage with butterflies of width `half` needs stand from `half` on.
fn roots(mut w: u32) -> Poly {
    let mut roots = [0; N];
    let mut half = N / 2;
    while half > 0 {
        powers(&mut roots[half..2 * half], 1, w);
        w = w * w % Q;
        half /= 2;
    }
    roots
}

fn times(a: &Poly, b: &Poly) -> Poly {
    let mut c = [0; N];
    for i in 0..N {
        c[i] = a[i] * b[i] % Q;
    }
    c
}

fn ntt(a: &mut Poly, roots: &Poly) {
    for i in 0..N {
        let j = (i as u8).reverse_bits() as usize; // N is 2^8
        if i < j {
            a.swap(i, j);
        }
    }
    let mut half = 1;
    while half < N {
        for block in a.chunks_exact_mut(2 * half) {
            let (low, high) = block.split_at_mut(half);
            for ((x, y), w) in low.iter_mut().zip(high).zip(&roots[half..]) {
                let (u, v) = (*x, *y * w % Q);
                let (sum, diff) = (u + v, u + Q - v);
                *x = if sum < Q { sum } else { sum - Q };
                *y = if diff < Q { diff } else { diff - Q };
            }
        }
        half *= 2;
    }
}

/// psi^i, psi^-i / N, and the roots of the two transforms.
struct Ring {
    twist: Poly,
    untwist: Poly,
    roots: Poly,
    inv_roots: Poly,
}

impl Ring {
    fn new(psi: u32) -> Ring {
        let psi_inv = pow_mod(psi, Q - 2);
        let (mut twist, mut untwist) = ([0; N], [0; N]);
        powers(&mut twist, 1, psi);
        powers(&mut untwist, pow_mod(N as u32, Q - 2), psi_inv);
        Ring { twist, untwist, roots: roots(psi * psi % Q), inv_roots: roots(psi_inv * psi_inv % Q) }
    }

    fn mul(&self, a: &Poly, b: &Poly) -> Poly {
        let (mut a, mut b) = (times(a, &self.twist), times(b, &self.twist));
        ntt(&mut a, &self.roots);
        ntt(&mut b, &self.roots);
        let mut c = times(&a, &b);
        ntt(&mut c, &self.inv_roots);
        times(&c, &self.untwist)
    }
}

/// x^N = -1, so the upper half of the plain product is taken off the lower one. All sums fit into 37 bits.
fn schoolbook(a: &Poly, b: &Poly) -> Poly {
    let mut full = [0i64; 2 * N];
    for i in 0..N {
        for (sum, &y) in full[i..i + N].iter_mut().zip(b) {
            *sum += (a[i] as u64 * y as u64) as i64;
        }
    }
    let mut c = [0; N];
    for i in 0..N {
        c[i] = (full[i] - full[i + N]).rem_euclid(Q as i64) as u32;
    }
    c
}

fn main() {
    let mut rng = Lcg(16001);
    let mut level = [[0u8; 32]; NH];
    for (i, tag) in level.iter_mut().enumerate() {
        *tag = argon2_like(i, &mut rng);
    }
    let mut n = NH;
    while n > 1 {
        n /= 2;
        for i in 0..n {
            level[i] = sha256(level[2 * i..2 * i + 2].as_flattened());
        }
    }
    let mut cs = 0;
    for byte in level[0] {
        cs = (cs * 131 + byte as u64) % MOD;
    }
    let psi = pow_mod(11, (Q - 1) / (2 * N as u32));
    let ring = Ring::new(psi);
    let mut ok = pow_mod(psi, N as u32) == Q - 1;
    for pr in 0..PAIRS {
        let mut draw = || std::array::from_fn(|_| rng.next() % Q);
        let (a, b): (Poly, Poly) = (draw(), draw());
        let c = ring.mul(&a, &b);
        ok &= pr >= 2 || schoolbook(&a, &b) == c;
        for v in c {
            cs = (cs * 131 + v as u64) % MOD;
        }
    }
    cs = (cs * 131 + ok as u64) % MOD;
    println!("CHECKSUM={cs}");
}
