// 19_distributed_raft_wal_kv — single-process Raft log replication (leader + 2 followers):
// CRC32-protected WAL records, lossy/corrupting virtual links, majority commit, KV state machine.
// Build: rustc -C opt-level=3 -C target-cpu=native algo.rs

use std::arch::x86_64::*;

const MOD: i64 = 1_000_000_007;
const TICKS: usize = 6000;
const DRAIN: usize = 200;
const REC: usize = 20;
const BATCH: usize = 4;
const KEYS: usize = 512;
const DROP_PCT: u32 = 35;
const ACK_DROP_PCT: u32 = 15;
const CORRUPT_PCT: u32 = 3;

/// CRC-32 of 16 or more bytes: folds 16 at a time by multiplying without carry, then reduces what is left.
#[target_feature(enable = "pclmulqdq,sse4.1")]
fn crc32_folded(d: &[u8]) -> u32 {
    // SAFETY: the vector lies inside the block.
    let load = |block: &[u8; 16]| unsafe { _mm_loadu_si128(block.as_ptr().cast()) };
    let by16 = _mm_set_epi64x(0x0ccaa009e, 0x1751997d0);
    let by8 = _mm_set_epi64x(0, 0x163cd6124);
    let divisor = _mm_set_epi64x(0x1f7011641, 0x1db710641);
    let low = _mm_set_epi32(0, -1, 0, -1);
    let (blocks, rest) = d.as_chunks::<16>();
    let mut a = _mm_xor_si128(load(&blocks[0]), _mm_cvtsi32_si128(-1));
    for block in &blocks[1..] {
        let folded = _mm_xor_si128(_mm_clmulepi64_si128::<0x00>(a, by16), _mm_clmulepi64_si128::<0x11>(a, by16));
        a = _mm_xor_si128(folded, load(block));
    }
    a = _mm_xor_si128(_mm_srli_si128::<8>(a), _mm_clmulepi64_si128::<0x10>(a, by16));
    a = _mm_xor_si128(_mm_srli_si128::<4>(a), _mm_clmulepi64_si128::<0x00>(_mm_and_si128(a, low), by8));
    let q = _mm_and_si128(_mm_clmulepi64_si128::<0x10>(_mm_and_si128(a, low), divisor), low);
    let mut c = _mm_extract_epi32::<1>(_mm_xor_si128(a, _mm_clmulepi64_si128::<0x00>(q, divisor))) as u32;
    for &b in rest {
        c ^= b as u32; // the last bytes, bit by bit
        for _ in 0..8 {
            c = if c & 1 == 1 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
        }
    }
    !c
}

fn crc32(d: &[u8]) -> u32 {
    // SAFETY: the program is built for a processor with these instructions.
    unsafe { crc32_folded(d) }
}

fn put32(p: &mut [u8], v: u32) {
    p[..4].copy_from_slice(&v.to_be_bytes());
}
fn get32(p: &[u8]) -> u32 {
    u32::from_be_bytes([p[0], p[1], p[2], p[3]])
}

type Record = [u8; REC];

fn intact(r: &Record) -> bool {
    crc32(&r[..16]) == get32(&r[16..])
}

struct Node {
    wal: Vec<Record>,
    applied: usize,
    kv: [u32; KEYS],
}

impl Node {
    fn new() -> Self {
        Node { wal: Vec::with_capacity(TICKS), applied: 0, kv: [0; KEYS] }
    }
    /// Apply WAL entries up to `upto` into the KV map, re-verifying each CRC.
    fn apply_upto(&mut self, upto: usize) {
        while self.applied < upto {
            let r = &self.wal[self.applied];
            if intact(r) {
                self.kv[get32(&r[8..]) as usize % KEYS] = get32(&r[12..]);
            }
            self.applied += 1;
        }
    }
}

struct Rng(u64);
impl Rng {
    #[inline(always)]
    fn draw(&mut self, n: u64) -> u32 {
        self.0 = self.0 * 48271 % 2147483647;
        (self.0 % n) as u32
    }
}

fn main() {
    let mut rng = Rng(19019);
    let mut nodes = [Node::new(), Node::new(), Node::new()];
    let mut nxt = [1usize; 3];
    let mut mtch = [0usize; 3];
    let (mut commit, mut sent, mut dropped, mut crc_rejects, mut acks_lost) = (0usize, 0i64, 0i64, 0i64, 0i64);
    for t in 0..TICKS + DRAIN {
        if t < TICKS {
            let mut r = [0; REC];
            put32(&mut r, nodes[0].wal.len() as u32 + 1);
            put32(&mut r[4..], 1);
            put32(&mut r[8..], rng.draw(KEYS as u64));
            put32(&mut r[12..], rng.draw(1_000_000));
            let crc = crc32(&r[..16]);
            put32(&mut r[16..], crc);
            nodes[0].wal.push(r);
        }
        let leader_commit = commit;
        for f in 1..=2 {
            let n0 = nxt[f];
            if n0 > nodes[0].wal.len() {
                continue;
            }
            let cnt = (nodes[0].wal.len() - n0 + 1).min(BATCH);
            let r1 = rng.draw(100);
            let r2 = rng.draw(100);
            let r3 = rng.draw(100);
            sent += 1;
            if r1 < DROP_PCT {
                dropped += 1;
                continue;
            }
            let mut msg = [[0; REC]; BATCH];
            msg[..cnt].copy_from_slice(&nodes[0].wal[n0 - 1..n0 - 1 + cnt]);
            if r2 < CORRUPT_PCT {
                msg.as_flattened_mut()[rng.draw((cnt * REC) as u64) as usize] ^= 0x5A;
            }
            let fol = &mut nodes[f];
            for r in &msg[..cnt] {
                if !intact(r) {
                    crc_rejects += 1;
                    break;
                }
                let idx = get32(r) as usize;
                if idx == fol.wal.len() + 1 {
                    fol.wal.push(*r);
                } else if idx > fol.wal.len() + 1 {
                    break;
                }
            }
            fol.apply_upto(leader_commit.min(fol.wal.len()));
            if r3 < ACK_DROP_PCT {
                acks_lost += 1;
                continue;
            }
            mtch[f] = mtch[f].max(fol.wal.len());
            nxt[f] = fol.wal.len() + 1;
        }
        let mut m = [nodes[0].wal.len(), mtch[1], mtch[2]];
        m.sort_unstable();
        commit = commit.max(m[1]);
        nodes[0].apply_upto(commit);
    }
    let mut cs = 0i64;
    let mut fold = |v: i64| cs = (cs * 131 + v) % MOD;
    for n in &nodes {
        fold(n.wal.len() as i64);
    }
    fold(commit as i64);
    for n in &nodes {
        fold(n.applied as i64);
    }
    for v in [sent, dropped, crc_rejects, acks_lost] {
        fold(v);
    }
    for n in &nodes {
        fold(n.kv.iter().fold(0i64, |d, &v| (d * 131 + v as i64) % MOD));
    }
    for n in &nodes[..2] {
        fold(crc32(n.wal.as_flattened()) as i64);
    }
    println!("CHECKSUM={cs}");
}
