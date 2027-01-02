//! 07_crc32 — IEEE CRC32 on expanded LCG-scrambled block
use std::arch::x86_64::*;

const SEED: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ..";

/// One byte after the other, without a table: for the last few.
fn crc32_bytes(crc: u32, data: &[u8]) -> u32 {
    data.iter().fold(crc, |crc, &b| (0..8).fold(crc ^ b as u32, |c, _| c >> 1 ^ (0xEDB88320 & (c & 1).wrapping_neg())))
}

/// A block of 16 bytes stands for all bytes before it: multiplying its halves without carry by two powers
/// of x moves it over the next block. What the last one leaves is found byte by byte.
fn crc32(data: &[u8]) -> u32 {
    let (blocks, rest) = data.as_chunks::<16>();
    let Some((first, others)) = blocks.split_first() else { return !crc32_bytes(!0, rest) };
    // SAFETY: a block has 16 bytes; for processors with carry-less multiplication.
    let last: [u8; 16] = unsafe {
        let powers = _mm_set_epi64x(0x00ccaa009e, 0x01751997d0);
        let mut sum = _mm_xor_si128(_mm_loadu_si128(first.as_ptr().cast()), _mm_cvtsi32_si128(-1));
        for next in others {
            let low = _mm_clmulepi64_si128::<0x00>(sum, powers);
            let high = _mm_clmulepi64_si128::<0x11>(sum, powers);
            sum = _mm_xor_si128(_mm_xor_si128(low, high), _mm_loadu_si128(next.as_ptr().cast()));
        }
        std::mem::transmute(sum)
    };
    !crc32_bytes(crc32_bytes(0, &last), rest)
}

fn main() {
    let mut block = SEED.to_vec();
    for _ in 0..6 {
        block.extend_from_within(..);
    }
    let block_len = block.len();

    let mut rng: u64 = 8137778;
    let mut acc: i64 = 0;
    for i in 0..4096usize {
        rng = (rng.wrapping_mul(1103515245).wrapping_add(12345)) % 2147483648;
        acc += (rng % 255) as i64 + block[i % block_len] as i64;
    }

    let payload = block.repeat(9);
    let c1 = crc32(&payload);
    let c2 = crc32(&block);
    let cs = c1 as i64 + c2 as i64 + (acc % 1000);
    println!("CHECKSUM={cs}");
}
