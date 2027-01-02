// 18_stdlib_core_algorithms — one checksum from four std-style kernels:
// (A) field extraction with a KMP automaton over 3000 generated log lines,
// (B) strict UTF-8 validation/counting over 60 documents (some corrupted),
// (C) SQL-ish filter / group-by / order-by-limit over 6000 rows x 24 queries,
// (D) HM-style type unification (union-find, iterative) over 8504 type nodes.
// Build: rustc -C opt-level=3 -C target-cpu=native algo.rs

use std::arch::x86_64::_pdep_u32;

const MOD: i64 = 1_000_000_007;
const NL: usize = 3000;
const NDOC: usize = 60;
const PERDOC: usize = 200;
const NR: usize = 6000;
const NQ: usize = 24;
const NVARS: usize = 2500;
const NCOMP: usize = 6000;
const NCON: usize = 5000;
const NTOT: usize = NVARS + 4 + NCOMP;

const P: u32 = 2147483647;
const LANES: usize = 32; // random numbers drawn side by side

/// a * b modulo P = 2^31 - 1: the bits above the 31st count once more from below.
fn mulmod(a: u32, b: u32) -> u32 {
    let x = a as u64 * b as u64;
    let r = (x as u32 & P) + (x >> 31) as u32;
    r.min(r.wrapping_sub(P))
}

/// The next LANES numbers, and the factor that leads to those after them.
struct Ctx {
    cs: i64,
    next: [u32; LANES],
    drawn: usize,
    jump: u32,
}

impl Ctx {
    fn new(mut s: u32) -> Ctx {
        let mut c = Ctx { cs: 0, next: [0; LANES], drawn: 0, jump: 1 };
        for next in &mut c.next {
            s = mulmod(s, 48271);
            *next = s;
            c.jump = mulmod(c.jump, 48271);
        }
        c
    }

    #[inline(always)]
    fn draw(&mut self) -> u32 {
        if self.drawn == LANES {
            for next in &mut self.next {
                *next = mulmod(*next, self.jump);
            }
            self.drawn = 0;
        }
        self.drawn += 1;
        self.next[self.drawn - 1]
    }

    fn fold(&mut self, v: i64) {
        self.cs = (self.cs * 131 + v) % MOD;
    }
}

// ---------- (A) log extraction ----------
/// The KMP automaton of a needle. A state is the place of its 6 bits in a row, and the row of a byte holds the
/// next state for every state: row >> state. The last state, reached by the whole needle, is never left.
struct Automaton {
    rows: [u64; 256],
    last: u64,
}

impl Automaton {
    fn new(needle: &[u8]) -> Automaton {
        let mut next = [[0u64; 256]; 10];
        next[0][needle[0] as usize] = 1;
        let mut x = 0;
        for j in 1..needle.len() {
            next[j] = next[x];
            next[j][needle[j] as usize] = j as u64 + 1;
            x = next[x][needle[j] as usize] as usize;
        }
        let last = 6 * needle.len() as u64;
        let mut rows = [last << last; 256];
        for (j, next) in next[..needle.len()].iter().enumerate() {
            for (row, n) in rows.iter_mut().zip(next) {
                *row |= 6 * n << (6 * j);
            }
        }
        Automaton { rows, last }
    }

    #[inline(always)]
    fn step(&self, state: u64, byte: u8) -> u64 {
        self.rows[byte as usize] >> (state & 63)
    }

    /// The number of up to 8 digits after the first match, if any. Takes 8 bytes at a time; 8 zeros follow the line.
    fn extract(&self, line: &Line) -> Option<i64> {
        let mut st = 0;
        let mut i = 0;
        while i < line.n {
            let block: &[u8; 8] = line.b[i..].first_chunk().unwrap();
            let mut before = st;
            for &b in block {
                st = self.step(st, b);
            }
            if st & 63 != self.last {
                i += 8;
                continue;
            }
            i += 1; // the needle ends in these 8 bytes; where?
            for &b in block {
                before = self.step(before, b);
                i += (before & 63 != self.last) as usize;
            }
            // Digits become 0..9, so other bytes have a bit left after adding 6.
            let mut x = u64::from_le_bytes(*line.b[i..].first_chunk().unwrap()) ^ 0x3030_3030_3030_3030;
            let other = (x.wrapping_add(0x0606_0606_0606_0606) | x) & 0xf0f0_f0f0_f0f0_f0f0;
            let digits = other.trailing_zeros() / 8;
            if digits > 0 {
                x <<= 64 - 8 * digits;
                x = (x * 10 + (x >> 8)) & 0x00ff_00ff_00ff_00ff; // pairs, then halves, then all of it
                x = (x * 100 + (x >> 16)) & 0x0000_ffff_0000_ffff;
                return Some(((x * 10000 + (x >> 32)) & 0xffff_ffff) as i64);
            }
            st = 0;
        }
        None
    }
}

struct Line {
    b: [u8; 160],
    n: usize,
}

impl Line {
    #[inline(always)]
    fn put(&mut self, s: &str) {
        self.b[self.n..self.n + s.len()].copy_from_slice(s.as_bytes());
        self.n += s.len();
    }

    #[inline(always)]
    fn two(&mut self, at: usize, v: u32) {
        self.b[at..at + 2].copy_from_slice(&[b'0' + (v / 10) as u8, b'0' + (v % 10) as u8]);
    }

    /// A number below 10^8. Writes 8 bytes, of which the digits count.
    #[inline(always)]
    fn int(&mut self, v: u32) {
        let mut x = (v / 10000) as u64 | ((v % 10000) as u64) << 32; // two halves, then four pairs, then eight digits
        let mut q = (x * 10486 >> 20) & 0x7f_0000_007f;
        x = q | (x - q * 100) << 16;
        q = (x * 103 >> 10) & 0x000f_000f_000f_000f;
        x = q | (x - q * 10) << 8;
        let zeros = (x | 1 << 56).trailing_zeros() as usize / 8;
        x = (x | 0x3030_3030_3030_3030) >> (8 * zeros);
        self.b[self.n..self.n + 8].copy_from_slice(&x.to_le_bytes());
        self.n += 8 - zeros;
    }
}

fn part_a(c: &mut Ctx) {
    const LEVELS: [&[u8; 8]; 4] = [b"INFO    ", b"WARN    ", b"ERROR   ", b"DEBUG   "];
    const CODES: [u32; 9] = [200, 201, 204, 301, 400, 401, 404, 500, 503];
    let (status, took, user) = (Automaton::new(b"status="), Automaton::new(b"took="), Automaton::new(b"user="));
    let mut cls = [0i64; 8];
    let (mut took_sum, mut took_max, mut took_n) = (0i64, 0i64, 0i64);
    let (mut user_sum, mut bad, mut total) = (0i64, 0i64, 0i64);
    let mut line = Line { b: [0; 160], n: 0 };
    line.put("2026-mm-dd hh:mm:ss ");
    for i in 0..NL {
        line.two(5, 1 + c.draw() % 12);
        line.two(8, 1 + c.draw() % 28);
        line.two(11, c.draw() % 24);
        line.two(14, c.draw() % 60);
        line.two(17, c.draw() % 60);
        let (level, svc, uid) = (LEVELS[c.draw() as usize % 4], c.draw() % 100, c.draw() % 100000);
        let (sidx, ms) = (c.draw() as usize % 9, c.draw() % 3000);
        line.b[20..28].copy_from_slice(level);
        line.n = 24 + (level[4] != b' ') as usize;
        line.put(" svc-");
        line.two(line.n, svc);
        line.n += 2;
        line.put(" user=");
        line.int(uid);
        line.put(" status=");
        if i % 13 == 5 {
            line.put("abc");
        } else {
            line.int(CODES[sidx]);
        }
        if i % 17 != 3 {
            line.put(" took=");
            line.int(ms);
            line.put("ms");
        }
        line.b[line.n..line.n + 8].fill(0);
        match status.extract(&line) {
            Some(st) => cls[(st / 100) as usize] += 1,
            None => bad += 1,
        }
        if let Some(tk) = took.extract(&line) {
            took_sum += tk;
            took_n += 1;
            took_max = took_max.max(tk);
        }
        user_sum += user.extract(&line).unwrap_or(-1);
        total += line.n as i64 + 1;
    }
    for v in cls {
        c.fold(v);
    }
    for v in [took_sum, took_max, took_n, user_sum, bad, total] {
        c.fold(v);
    }
}

// ---------- (B) UTF-8 ----------
/// The number of code points in the text d[3..d.len() - 3], if it is strict UTF-8. Every byte is judged by itself
/// and the three before it, so many are checked at once; the text has 3 zeros before and after it.
fn utf8_count(d: &[u8]) -> Option<i64> {
    let n = d.len() - 3;
    let (mut bad, mut count) = (false, 0u32);
    for (((&b, &before), &two), &three) in d[3..].iter().zip(&d[2..n + 2]).zip(&d[1..n + 1]).zip(&d[..n]) {
        let cont = b & 0xC0 == 0x80;
        let due = (before >= 0xC0) | (two >= 0xE0) | (three >= 0xF0);
        bad |= (cont != due) | (b == 0xC0) | (b == 0xC1) | (b >= 0xF5);
        bad |= (before == 0xE0) & (b < 0xA0) | (before == 0xED) & (b >= 0xA0); // too long; surrogates
        bad |= (before == 0xF0) & (b < 0x90) | (before == 0xF4) & (b >= 0x90); // too long; too large
        count += !cont as u32;
    }
    if bad { None } else { Some(count as i64 - 3) }
}

/// The bytes of a code point and how many of them count.
#[inline(always)]
fn encode(cp: u32) -> ([u8; 4], usize) {
    const BITS: [u32; 4] = [0x7f, 0x1f3f, 0x0f3f3f, 0x073f3f3f];
    const MARKS: [u32; 4] = [0, 0xc080, 0xe08080, 0xf0808080];
    let more = (cp >= 128) as usize + (cp >= 2048) as usize + (cp >= 65536) as usize;
    // SAFETY: the program is built for a processor with this instruction.
    let v = unsafe { _pdep_u32(cp, BITS[more]) } | MARKS[more];
    ((v << (24 - 8 * more)).to_be_bytes(), more + 1)
}

fn part_b(c: &mut Ctx) {
    const BADB: [u8; 6] = [0x80, 0xC0, 0xC1, 0xF5, 0xFF, 0xE0];
    let (mut valid_docs, mut total_cp) = (0i64, 0i64);
    let mut doc = [0; 3 + PERDOC * 4 + 4];
    for d in 0..NDOC {
        let mut end = 3;
        for _ in 0..PERDOC {
            let (cat, r) = (c.draw() as usize % 4, c.draw());
            let (bytes, n) = encode([r % 128, 128 + r % 1920, 2048 + r % 53248, 65536 + r % 1048576][cat]);
            doc[end..end + 4].copy_from_slice(&bytes);
            end += n;
        }
        doc[end..end + 3].fill(0);
        let n = end - 3;
        if d % 5 == 2 {
            let p = c.draw() as usize % n;
            doc[3 + p] = BADB[c.draw() as usize % 6];
        }
        let count = utf8_count(&doc[..end + 3]);
        let (ok, cnt) = (count.is_some() as i64, count.unwrap_or(0));
        for v in [ok, cnt, n as i64] {
            c.fold(v);
        }
        valid_docs += ok;
        total_cp += cnt;
    }
    c.fold(valid_docs);
    c.fold(total_cp);
}

// ---------- (C) SQL-ish ----------
#[derive(Clone, Copy, Default)]
struct Row {
    sal: i32,
    dept: u8,
    age: u8,
    act: u8,
}

/// The aggregates of one group, for all queries.
#[derive(Clone, Copy, Default)]
struct Group {
    cnt: [i32; NQ],
    sum: [i32; NQ],
    mx: [i32; NQ],
}

fn part_c(c: &mut Ctx) {
    let mut rows = [Row::default(); NR];
    for row in &mut rows {
        row.dept = (c.draw() % 16) as u8;
        row.age = (18 + c.draw() % 50) as u8;
        row.sal = (30000 + c.draw() % 90000) as i32;
        row.act = (c.draw() % 10 != 0) as u8;
    }
    let (mut age_lo, mut sal_max, mut need) = ([0; NQ], [0; NQ], [0; NQ]);
    for q in 0..NQ {
        age_lo[q] = (18 + c.draw() % 30) as i32;
        sal_max[q] = (40000 + c.draw() % 80000) as i32;
        need[q] = (c.draw() % 2) as i32;
    }
    // One pass over the rows answers all queries side by side.
    let mut groups = [Group::default(); 16];
    for row in &rows {
        let (age, act) = (row.age as i32, row.act as i32);
        let g = &mut groups[row.dept as usize];
        for q in 0..NQ {
            let hit = -(((age >= age_lo[q]) & (row.sal < sal_max[q]) & (act >= need[q])) as i32);
            g.cnt[q] -= hit;
            g.sum[q] += row.sal & hit;
            g.mx[q] = g.mx[q].max(age & hit);
        }
    }
    for q in 0..NQ {
        let mut taken = [false; 16];
        for _ in 0..3 {
            let mut best: Option<usize> = None;
            for (g, group) in groups.iter().enumerate() {
                if group.cnt[q] >= 5 && !taken[g] && best.is_none_or(|b| group.sum[q] > groups[b].sum[q]) {
                    best = Some(g);
                }
            }
            if let Some(b) = best {
                taken[b] = true;
                let (cnt, sum, mx) = (groups[b].cnt[q], groups[b].sum[q], groups[b].mx[q]);
                for v in [b as i32, cnt, sum, mx, sum / ((b as i32 + 1) * 1000)] {
                    c.fold(v as i64);
                }
            } else {
                c.fold(999);
            }
        }
    }
}

// ---------- (D) HM unification ----------
/// `kind` is 0 for a variable, 1 for a base type and 2 for a compound of two others.
struct Types {
    kind: [u8; NTOT],
    args: [(u16, u16); NTOT],
    parent: [u16; NTOT],
    unions: i64,
}

impl Types {
    /// Goes two steps at a time, which most often is all it takes, and shortens the path.
    #[inline(always)]
    fn find(&mut self, mut x: u16) -> u16 {
        loop {
            let up = self.parent[self.parent[x as usize] as usize];
            self.parent[x as usize] = up;
            x = up;
            if self.parent[x as usize] == x {
                return x;
            }
        }
    }

    /// Every pair that is pushed on the stack belongs to a union of two compounds, so NTOT + 2 are enough.
    fn unify(&mut self, stack: &mut [(u16, u16); NTOT + 2], x: u16, y: u16) -> bool {
        stack[0] = (x, y);
        let mut sp = 1;
        while sp > 0 {
            sp -= 1;
            let (a, b) = stack[sp];
            let (rx, ry) = (self.find(a), self.find(b));
            if rx == ry {
                continue;
            }
            let (kx, ky) = (self.kind[rx as usize], self.kind[ry as usize]);
            let (ax, ay) = (self.args[rx as usize], self.args[ry as usize]);
            if kx != 0 && ky != 0 && (kx != ky || kx == 1 && ax.0 != ay.0) {
                return false;
            }
            let (below, above) = if kx == 0 { (rx, ry) } else { (ry, rx) }; // a variable goes below the other one
            self.parent[below as usize] = above;
            self.unions += 1;
            stack[sp] = (ax.0, ay.0); // stays on the stack only if both are compounds
            stack[sp + 1] = (ax.1, ay.1);
            sp += (kx & ky & 2) as usize;
        }
        true
    }
}

fn part_d(c: &mut Ctx) {
    let mut t = Types {
        kind: [0; NTOT],
        args: [(0, 0); NTOT],
        parent: std::array::from_fn(|i| i as u16),
        unions: 0,
    };
    for k in 0..4 {
        t.kind[NVARS + k] = 1;
        t.args[NVARS + k].0 = k as u16;
    }
    for i in NVARS + 4..NTOT {
        t.kind[i] = 2;
        t.args[i] = ((c.draw() % i as u32) as u16, (c.draw() % i as u32) as u16);
    }
    let mut stack = [(0, 0); NTOT + 2];
    let mut fails = 0i64;
    for _ in 0..NCON {
        let (tsel, r) = (c.draw() % 2, c.draw());
        let x = if tsel == 0 { r % NVARS as u32 } else { r % NTOT as u32 };
        let y = c.draw() % NTOT as u32;
        if !t.unify(&mut stack, x as u16, y as u16) {
            fails += 1;
        }
    }
    c.fold(fails);
    c.fold(t.unions);
    let mut classes = 0i64;
    for i in 0..NTOT {
        let r = t.find(i as u16) as usize;
        if r == i {
            classes += 1;
        }
        c.fold(r as i64 * 3 + t.kind[r] as i64);
    }
    c.fold(classes);
}

fn main() {
    let mut c = Ctx::new(18018);
    part_a(&mut c);
    part_b(&mut c);
    part_c(&mut c);
    part_d(&mut c);
    println!("CHECKSUM={}", c.cs);
}
