//! 10_sha256_merkle — 1024 leaves × 64 bytes, SHA-256 Merkle root; LANES messages are hashed side by side
use std::arch::x86_64::*;

const LEAVES: usize = 1024;
const LANES: usize = 16;

/// One word of each message.
type Words = __m512i;

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

const H0: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

fn splat(v: u32) -> Words {
    // SAFETY: plain arithmetic, for processors with AVX-512; so are the functions below.
    unsafe { _mm512_set1_epi32(v as i32) }
}

fn sum<const M: usize>(parts: [Words; M]) -> Words {
    parts.iter().fold(splat(0), |sum, &v| unsafe { _mm512_add_epi32(sum, v) })
}

fn xor(a: Words, b: Words, c: Words) -> Words {
    unsafe { _mm512_ternarylogic_epi32::<0x96>(a, b, c) }
}

/// The bits of `b` where `a` has a 1 and those of `c` elsewhere.
fn choose(a: Words, b: Words, c: Words) -> Words {
    unsafe { _mm512_ternarylogic_epi32::<0xCA>(a, b, c) }
}

fn majority(a: Words, b: Words, c: Words) -> Words {
    unsafe { _mm512_ternarylogic_epi32::<0xE8>(a, b, c) }
}

fn rotr<const N: i32>(v: Words) -> Words {
    unsafe { _mm512_ror_epi32::<N>(v) }
}

fn shr<const N: u32>(v: Words) -> Words {
    unsafe { _mm512_srli_epi32::<N>(v) }
}

fn compress(h: &mut [Words; 8], block: &[Words; 16]) {
    let mut w = [splat(0); 64];
    w[..16].copy_from_slice(block);
    for i in 16..64 {
        let s0 = xor(rotr::<7>(w[i - 15]), rotr::<18>(w[i - 15]), shr::<3>(w[i - 15]));
        let s1 = xor(rotr::<17>(w[i - 2]), rotr::<19>(w[i - 2]), shr::<10>(w[i - 2]));
        w[i] = sum([w[i - 16], s0, w[i - 7], s1]);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut last] = *h;
    for i in 0..64 {
        let s1 = xor(rotr::<6>(e), rotr::<11>(e), rotr::<25>(e));
        let t1 = sum([last, s1, choose(e, f, g), splat(K[i]), w[i]]);
        let s0 = xor(rotr::<2>(a), rotr::<13>(a), rotr::<22>(a));
        let t2 = sum([s0, majority(a, b, c)]);
        last = g;
        g = f;
        f = e;
        e = sum([d, t1]);
        d = c;
        c = b;
        b = a;
        a = sum([t1, t2]);
    }
    for (x, y) in h.iter_mut().zip([a, b, c, d, e, f, g, last]) {
        *x = sum([*x, y]);
    }
}

/// The SHA-256 of messages of 64 bytes, given as 16 words: the second block holds only the padding and the
/// length in bits.
fn sha256(messages: &[[u32; LANES]; 16]) -> [[u32; LANES]; 8] {
    let mut h = H0.map(splat);
    // SAFETY: vectors and arrays of LANES words have the same bits.
    compress(&mut h, &messages.map(|words| unsafe { std::mem::transmute(words) }));
    let mut end = [splat(0); 16];
    end[0] = splat(0x8000_0000);
    end[15] = splat(512);
    compress(&mut h, &end);
    h.map(|words| unsafe { std::mem::transmute(words) })
}

fn main() {
    // Word `k` of node `i` is nodes[k][i].
    let mut nodes = [[0u32; LEAVES]; 8];
    let mut w = [[0u32; LANES]; 16];
    for i in (0..LEAVES).step_by(LANES) {
        for k in 0..16 {
            for l in 0..LANES {
                let byte = |b| ((i + l) * 131 + (4 * k + b) * 17) as u8;
                w[k][l] = u32::from_be_bytes([byte(0), byte(1), byte(2), byte(3)]);
            }
        }
        for (row, words) in nodes.iter_mut().zip(sha256(&w)) {
            row[i..i + LANES].copy_from_slice(&words);
        }
    }
    let mut n = LEAVES;
    while n > 1 {
        if n % 2 == 1 {
            // The last node is paired with itself.
            nodes.iter_mut().for_each(|row| row[n] = row[n - 1]);
        }
        for i in (0..n).step_by(2 * LANES) {
            for k in 0..8 {
                for l in 0..LANES {
                    w[k][l] = nodes[k][i + 2 * l];
                    w[k + 8][l] = nodes[k][i + 2 * l + 1];
                }
            }
            for (row, words) in nodes.iter_mut().zip(sha256(&w)) {
                row[i / 2..i / 2 + LANES].copy_from_slice(&words);
            }
        }
        n = n.div_ceil(2);
    }
    let root = nodes.iter().flat_map(|row| row[0].to_be_bytes());
    println!("CHECKSUM={}", root.fold(0i64, |cs, b| cs.wrapping_mul(131).wrapping_add(b as i64)));
}
