// 20_end_to_end_lakehouse_service — in-process pipeline:
// ingest JSONL customers + CSV order batches -> filter/join/group -> fixed-point GD linear fit on the
// per-product aggregates -> serve HTTP-like request bytes (bearer-token check via SHA-256, Merkle root of
// the group table in every response) -> checksum of response bytes.
// Build: rustc -C opt-level=3 -C target-cpu=native algo.rs

use std::arch::x86_64::*;

const MOD: i64 = 1_000_000_007;
const NCUST: usize = 500;
const NPROD: usize = 50;
const NREG: usize = 8;
const NTIER: usize = 4;
const NGRP: usize = NREG * NTIER;
const BATCHES: usize = 6;
const ROWS_PB: usize = 4000;
const NREQ: usize = 3000;
const NCLIENT: usize = 8;
const ITERS: usize = 400;

const P: u32 = 2147483647;
const LANES: usize = 32; // random numbers drawn side by side

/// a * b modulo P = 2^31 - 1: the bits above the 31st count once more from below.
fn mulmod(a: u32, b: u32) -> u32 {
    let x = a as u64 * b as u64;
    let r = (x as u32 & P) + (x >> 31) as u32;
    r.min(r.wrapping_sub(P))
}

/// The next LANES numbers, and the factor that leads to those after them.
struct Rng {
    next: [u32; LANES],
    drawn: usize,
    jump: u32,
}

impl Rng {
    fn new(mut s: u32) -> Rng {
        let mut rng = Rng { next: [0; LANES], drawn: 0, jump: 1 };
        for next in &mut rng.next {
            s = mulmod(s, 48271);
            *next = s;
            rng.jump = mulmod(rng.jump, 48271);
        }
        rng
    }

    #[inline(always)]
    fn draw(&mut self, n: u32) -> i64 {
        if self.drawn == LANES {
            for next in &mut self.next {
                *next = mulmod(*next, self.jump);
            }
            self.drawn = 0;
        }
        let v = self.next[self.drawn] % n;
        self.drawn += 1;
        v as i64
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

/// CRC-32 of 16 or more bytes: folds 16 at a time by multiplying without carry, then reduces what is left.
/// Zeros in front change nothing once the start value stands in the message, so they fill up the first block.
#[target_feature(enable = "pclmulqdq,sse4.1")]
fn crc32_folded(d: &[u8]) -> u32 {
    // SAFETY: the vector lies inside the block.
    let load = |block: &[u8; 16]| unsafe { _mm_loadu_si128(block.as_ptr().cast()) };
    let by16 = _mm_set_epi64x(0x0ccaa009e, 0x1751997d0);
    let by8 = _mm_set_epi64x(0, 0x163cd6124);
    let divisor = _mm_set_epi64x(0x1f7011641, 0x1db710641);
    let low = _mm_set_epi32(0, -1, 0, -1);
    let part = d.len() % 16;
    let (front, rest) = d.split_at(16 + part);
    let mut head = [0; 32];
    head[16 - part..].copy_from_slice(front);
    for b in &mut head[16 - part..20 - part] {
        *b ^= 0xFF;
    }
    let head = head.as_chunks::<16>().0;
    let mut a = load(&head[0]);
    for block in head[1..].iter().chain(rest.as_chunks::<16>().0) {
        let folded = _mm_xor_si128(_mm_clmulepi64_si128::<0x00>(a, by16), _mm_clmulepi64_si128::<0x11>(a, by16));
        a = _mm_xor_si128(folded, load(block));
    }
    a = _mm_xor_si128(_mm_srli_si128::<8>(a), _mm_clmulepi64_si128::<0x10>(a, by16));
    a = _mm_xor_si128(_mm_srli_si128::<4>(a), _mm_clmulepi64_si128::<0x00>(_mm_and_si128(a, low), by8));
    let q = _mm_and_si128(_mm_clmulepi64_si128::<0x10>(_mm_and_si128(a, low), divisor), low);
    !_mm_extract_epi32::<1>(_mm_xor_si128(a, _mm_clmulepi64_si128::<0x00>(q, divisor))) as u32
}

fn crc32(d: &[u8]) -> u32 {
    // SAFETY: the program is built for a processor with these instructions.
    unsafe { crc32_folded(d) }
}

/// A text in a buffer of fixed size. Numbers go 8 digits at a time, so it needs 8 bytes to spare.
struct Text<const N: usize> {
    b: [u8; N],
    n: usize,
}

impl<const N: usize> Text<N> {
    fn new() -> Self {
        Text { b: [0; N], n: 0 }
    }

    /// The digits of a large number above the lowest eight.
    #[cold]
    #[inline(never)]
    fn above(&mut self, v: i64) {
        self.int(v);
    }

    #[inline(always)]
    fn int(&mut self, mut v: i64) {
        let mut end = 1 << 56; // where the count of leading zeros, which are left out, stops at the latest
        if v >= 100_000_000 {
            self.above(v / 100_000_000);
            v %= 100_000_000;
            end = 1;
        }
        let v = v as u32;
        let mut x = (v / 10000) as u64 | ((v % 10000) as u64) << 32; // two halves, then four pairs, then eight digits
        let mut q = (x * 10486 >> 20) & 0x7f_0000_007f;
        x = q | (x - q * 100) << 16;
        q = (x * 103 >> 10) & 0x000f_000f_000f_000f;
        x = q | (x - q * 10) << 8;
        let zeros = (x | end).trailing_zeros() as usize / 8;
        x = (x | 0x3030_3030_3030_3030) >> (8 * zeros);
        self.b[self.n..self.n + 8].copy_from_slice(&x.to_le_bytes());
        self.n += 8 - zeros;
    }

    fn bytes(&self) -> &[u8] {
        &self.b[..self.n]
    }
}

/// What a text is put together from: strings, bytes and numbers.
trait Part {
    fn add_to<const N: usize>(self, text: &mut Text<N>);
}
impl Part for &[u8] {
    #[inline(always)]
    fn add_to<const N: usize>(self, text: &mut Text<N>) {
        text.b[text.n..text.n + self.len()].copy_from_slice(self);
        text.n += self.len();
    }
}
impl Part for &str {
    #[inline(always)]
    fn add_to<const N: usize>(self, text: &mut Text<N>) {
        self.as_bytes().add_to(text);
    }
}
impl Part for i64 {
    #[inline(always)]
    fn add_to<const N: usize>(self, text: &mut Text<N>) {
        text.int(self);
    }
}

/// Puts the parts at the end of the text.
macro_rules! put {
    ($text:expr, $($part:expr),+) => { $($part.add_to(&mut $text);)+ };
}

fn hex<const N: usize>(d: &[u8]) -> [u8; N] {
    std::array::from_fn(|i| b"0123456789abcdef"[(d[i / 2] >> (4 - i % 2 * 4) & 15) as usize])
}

/// The number whose digits are b[from..to], at most 8 of them, with 8 bytes or more before `to`; -1 if there are none.
#[inline(always)]
fn digits(b: &[u8], from: usize, to: usize) -> i64 {
    if from == to {
        return -1;
    }
    let above = 64 - 8 * (to - from) as u32;
    let mut x = u64::from_le_bytes(*b[to - 8..].first_chunk().unwrap());
    x = (x ^ 0x3030_3030_3030_3030) >> above << above; // zeros for what stands before the number
    x = (x * 10 + (x >> 8)) & 0x00ff_00ff_00ff_00ff; // pairs, then halves, then all of it
    x = (x * 100 + (x >> 16)) & 0x0000_ffff_0000_ffff;
    ((x * 10000 + (x >> 32)) & 0xffff_ffff) as i64
}

/// The 64 bytes of `b` from `at` on.
fn load(b: &[u8], at: usize) -> __m512i {
    let block: &[u8; 64] = b[at..].first_chunk().unwrap();
    // SAFETY: the vector is the block, and the program is built for a processor with these instructions.
    unsafe { _mm512_loadu_epi8(block.as_ptr().cast()) }
}

/// One bit for every byte of `block` that stands before '0', as ',' and '\n' do.
fn separators(block: __m512i) -> u64 {
    // SAFETY: as in `load`.
    unsafe { _mm512_cmplt_epu8_mask(block, _mm512_set1_epi8(b'0' as i8)) }
}

/// One bit for every byte of `block` that is `c`.
fn places(block: __m512i, c: u8) -> u64 {
    // SAFETY: as in `load`.
    unsafe { _mm512_cmpeq_epi8_mask(block, _mm512_set1_epi8(c as i8)) }
}

/// Parse the decimal run at `*p` (advancing it); -1 when there are no digits.
fn scan_int(b: &[u8], p: &mut usize) -> i64 {
    let mut v = 0;
    let from = *p;
    while *p < b.len() && b[*p].is_ascii_digit() {
        v = v * 10 + (b[*p] - b'0') as i64;
        *p += 1;
    }
    if *p > from { v } else { -1 }
}

/// Where `pat` stands in the text from `from` on; looks at 64 places at a time.
#[inline(always)]
fn index_of<const N: usize>(text: &Text<N>, pat: &[u8], from: usize) -> Option<usize> {
    let last = pat.len() - 1;
    for i in (from..text.n).step_by(64) {
        let mut hits = places(load(&text.b, i), pat[0]) & places(load(&text.b, i + last), pat[last]);
        while hits != 0 {
            let at = i + hits.trailing_zeros() as usize;
            if text.bytes()[at.min(text.n)..].starts_with(pat) {
                return Some(at);
            }
            hits &= hits - 1;
        }
    }
    None
}

fn main() {
    let mut rng = Rng::new(20020);
    let mut cs = 0i64;
    let mut fold = |v: i64| cs = (cs * 131 + v) % MOD;

    // ---- ingest customers (JSONL) ----
    let mut customers = Text::<{ NCUST * 48 }>::new();
    for i in 0..NCUST {
        let id = i as i64 * 7919 % NCUST as i64;
        let r = rng.draw(NREG as u32);
        let t = rng.draw(NTIER as u32);
        put!(customers, "{\"id\":", id, ",\"region\":", r, ",\"tier\":", t, "}\n");
    }
    let cb = customers.bytes();
    let clen = cb.len();
    let mut region_of = [-1i64; NCUST];
    let mut tier_of = [-1i64; NCUST];
    let mut ncust = 0i64;
    let mut p = 0usize;
    while p < clen {
        while p < clen && !cb[p].is_ascii_digit() { p += 1; }
        let id = scan_int(cb, &mut p);
        while !cb[p].is_ascii_digit() { p += 1; }
        let r = scan_int(cb, &mut p);
        while !cb[p].is_ascii_digit() { p += 1; }
        let t = scan_int(cb, &mut p);
        region_of[id as usize] = r;
        tier_of[id as usize] = t;
        ncust += 1;
        while p < clen && cb[p] != b'\n' { p += 1; }
        p += 1;
    }

    // ---- ingest + filter/join/group order batches (CSV) ----
    let (mut grp_cnt, mut grp_qty, mut grp_rev) = ([0i64; NGRP], [0i64; NGRP], [0i64; NGRP]);
    let (mut prod_cnt, mut prod_rev, mut prod_price) = ([0i64; NPROD], [0i64; NPROD], [0i64; NPROD]);
    let mut reg_prod_rev = [0i64; NREG * NPROD];
    let (mut oid, mut rows, mut null_cust, mut bad_qty, mut valid) = (0i64, 0i64, 0i64, 0i64, 0i64);
    let mut orders = Text::<{ ROWS_PB * 40 + 128 }>::new();
    for _ in 0..BATCHES {
        orders.n = 0;
        put!(orders, "order_id,cust_id,product,qty,price_cents\n");
        for _ in 0..ROWS_PB {
            let nf = rng.draw(100);
            let c = rng.draw(NCUST as u32);
            let pr = rng.draw(NPROD as u32);
            let q = rng.draw(9);
            let price = 100 + pr * 37 + rng.draw(200);
            put!(orders, oid, ",");
            if nf != 0 {
                put!(orders, c);
            }
            put!(orders, ",", pr, ",", q, ",", price, "\n");
            oid += 1;
        }
        let mut pos = orders.bytes().iter().position(|&b| b == b'\n').unwrap() + 1;
        let (mut at, mut ends) = (pos, 0u64); // `ends`: the separators in the 64 bytes before `at`
        while pos < orders.n {
            let mut f = [0; 5];
            for v in &mut f {
                while ends == 0 {
                    ends = separators(load(&orders.b, at));
                    at += 64;
                }
                let end = at - 64 + ends.trailing_zeros() as usize;
                ends &= ends - 1;
                *v = digits(&orders.b, pos, end);
                pos = end + 1;
            }
            rows += 1;
            if f[1] < 0 { null_cust += 1; continue; }
            if f[3] <= 0 { bad_qty += 1; continue; }
            valid += 1;
            let rev = f[3] * f[4];
            let reg = region_of[f[1] as usize];
            let g = (reg * NTIER as i64 + tier_of[f[1] as usize]) as usize;
            grp_cnt[g] += 1; grp_qty[g] += f[3]; grp_rev[g] += rev;
            let pd = f[2] as usize;
            prod_cnt[pd] += 1; prod_rev[pd] += rev; prod_price[pd] += f[4];
            reg_prod_rev[reg as usize * NPROD + pd] += rev;
        }
    }

    // ---- fit y = w*x + b (w in Q16) by gradient descent on per-product aggregates ----
    let (mut xs, mut ys) = (Vec::new(), Vec::new());
    for p in 0..NPROD {
        if prod_cnt[p] > 0 {
            xs.push(prod_price[p] / prod_cnt[p] / 16);
            ys.push(prod_rev[p] / prod_cnt[p] / 16);
        }
    }
    let n = xs.len() as i64;
    let (mut w, mut bias) = (0i64, 0i64);
    for _ in 0..ITERS {
        let (mut gw, mut gb) = (0i64, 0i64);
        for (&x, &y) in xs.iter().zip(&ys) {
            let err = w * x / 65536 + bias - y;
            gw += err * x;
            gb += err;
        }
        w -= gw * 65536 / (n * 8000);
        bias -= gb / (n * 4);
    }
    let mut loss = 0i64;
    for (&x, &y) in xs.iter().zip(&ys) {
        let err = w * x / 65536 + bias - y;
        loss += err * err;
    }
    let mut pred_cents = [0i64; NPROD];
    for p in 0..NPROD {
        let x = if prod_cnt[p] > 0 { prod_price[p] / prod_cnt[p] / 16 } else { 0 };
        let y = w * x / 65536 + bias;
        pred_cents[p] = y.max(0) * 16;
    }

    // ---- merkle root over the region x tier group table ----
    let mut level = [[0; 32]; NGRP];
    for g in 0..NGRP {
        let leaf = [g as i64, grp_cnt[g], grp_qty[g], grp_rev[g]].map(i64::to_be_bytes);
        level[g] = sha256(leaf.as_flattened());
    }
    let mut m = NGRP;
    while m > 1 {
        m /= 2;
        for i in 0..m {
            level[i] = sha256(level[2 * i..2 * i + 2].as_flattened());
        }
    }
    let root = level[0];
    let root_hex: [u8; 64] = hex(&root);

    // ---- client tokens ----
    let tokens: [[u8; 16]; NCLIENT] = std::array::from_fn(|k| hex(&sha256(&[b'k', b'e', b'y', b'-', b'0' + k as u8])));

    // ---- serve ----
    let (mut ok200, mut un401, mut nf404, mut total_bytes, mut resp_cs) = (0i64, 0i64, 0i64, 0i64, 0i64);
    let (mut request, mut body) = (Text::<512>::new(), Text::<512>::new());
    let mut resp = Text::<1024>::new();
    for _ in 0..NREQ {
        let k = rng.draw(NCLIENT as u32) as usize;
        let p = rng.draw(60);
        let rg = rng.draw(NREG as u32);
        let bad = rng.draw(100);
        let at = rng.draw(16) as usize;
        request.n = 0;
        put!(
            request, "GET /v1/product/", p, "?region=", rg, " HTTP/1.1\r\nHost: lake\r\nX-Client: ", k as i64,
            "\r\nAuthorization: Bearer "
        );
        let token_at = request.n;
        put!(request, &tokens[k][..]);
        if bad < 8 {
            request.b[token_at + at] = b'z';
        }
        put!(request, "\r\n\r\n");
        let req = request.bytes();
        // server side: parse request bytes
        let mut status = 400;
        let (mut pp, mut rr) = (-1i64, -1i64);
        if req.len() > 16 && req.starts_with(b"GET /v1/product/") {
            let mut q = 16usize;
            pp = scan_int(req, &mut q);
            q += 8;
            rr = scan_int(req, &mut q);
            if let (Some(xc), Some(bt)) = (index_of(&request, b"X-Client: ", q), index_of(&request, b"Bearer ", q)) {
                let mut a = xc + 10;
                let kk = scan_int(req, &mut a);
                let good = (0..NCLIENT as i64).contains(&kk) && req[bt + 7..].starts_with(&tokens[kk as usize]);
                status = if good {
                    let known = (0..NPROD as i64).contains(&pp) && (0..NREG as i64).contains(&rr);
                    if known && prod_cnt[pp as usize] > 0 { 200 } else { 404 }
                } else {
                    401
                };
            }
        }
        body.n = 0;
        let head = match status {
            200 => {
                ok200 += 1;
                let pi = pp as usize;
                put!(
                    body, "{\"product\":", pp, ",\"region\":", rr, ",\"orders\":", prod_cnt[pi], ",\"revenue\":",
                    prod_rev[pi], ",\"region_revenue\":", reg_prod_rev[rr as usize * NPROD + pi], ",\"forecast\":",
                    pred_cents[pi], ",\"root\":\"", &root_hex[..], "\"}"
                );
                "HTTP/1.1 200 OK"
            }
            404 => {
                nf404 += 1;
                put!(body, "{\"error\":\"not found\"}");
                "HTTP/1.1 404 Not Found"
            }
            401 => {
                un401 += 1;
                put!(body, "{\"error\":\"unauthorized\"}");
                "HTTP/1.1 401 Unauthorized"
            }
            _ => {
                put!(body, "{\"error\":\"bad request\"}");
                "HTTP/1.1 400 Bad Request"
            }
        };
        resp.n = 0;
        put!(resp, head, "\r\nContent-Length: ", body.n as i64, "\r\n\r\n", body.bytes());
        total_bytes += resp.n as i64;
        resp_cs = (resp_cs * 131 + crc32(resp.bytes()) as i64) % MOD;
    }

    // ---- checksum ----
    for v in [ncust, rows, null_cust, bad_qty, valid] { fold(v); }
    for g in 0..NGRP { fold(grp_cnt[g]); fold(grp_qty[g]); fold(grp_rev[g]); }
    for p in 0..NPROD { fold(prod_cnt[p]); fold(prod_rev[p]); }
    for v in [w, bias, loss] { fold(v); }
    for b in root { fold(b as i64); }
    for v in [ok200, un401, nf404, total_bytes, resp_cs] { fold(v); }
    println!("CHECKSUM={cs}");
}
