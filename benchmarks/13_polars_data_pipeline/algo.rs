// 13_polars_data_pipeline — 64k orders: filter -> inner join -> group_by aggregates -> rolling-mean window
const ROWS: usize = 64000;
const CUSTOMERS: usize = 2000;
const KNOWN: usize = 1800;
const REGIONS: usize = 16;
const WINDOW: usize = 8;
const LANES: usize = 16; // rows generated side by side

/// The columns, each as narrow as its values allow; an f32 holds every multiple of 1/4 here exactly.
struct Orders {
    cust: [u16; ROWS],
    amtq: [u16; ROWS],
    qty: [u8; ROWS],
    amt: [f32; ROWS],
}

#[derive(Default, Clone, Copy)]
struct Group {
    tot: i64,
    n: usize,
    mx: u16,
    sum_amt: f64,
    ring: [f64; WINDOW],
}

/// `s` after one step of the generator with this factor and term, modulo 2^31.
fn step(s: u32, mul: u32, add: u32) -> u32 {
    s.wrapping_mul(mul).wrapping_add(add) & 0x7fff_ffff
}

/// The next state; the random bits are above the lowest eight.
fn lcg(s: u32) -> u32 {
    step(s, 1103515245, 12345)
}

/// Fills the rows and returns the state after them. Every lane jumps LANES rows, of three numbers each, at once.
fn generate(t: &mut Orders, mut rng: u32) -> u32 {
    let (mut state, mut mul, mut add) = ([0; LANES], 1u32, 0u32);
    for s in &mut state {
        *s = rng;
        for _ in 0..3 {
            rng = lcg(rng);
            add = lcg(add);
            mul = step(mul, 1103515245, 0);
        }
    }
    for i in (0..ROWS).step_by(LANES) {
        for l in 0..LANES {
            let c = lcg(state[l]);
            let q = lcg(c);
            let p = lcg(q);
            let q = 1 + (q >> 8) % 9;
            let p = q * ((p >> 8) % 400);
            t.cust[i + l] = ((c >> 8) % CUSTOMERS as u32) as u16;
            t.qty[i + l] = q as u8;
            t.amtq[i + l] = p as u16;
            t.amt[i + l] = p as f32 * 0.25;
            state[l] = step(state[l], mul, add);
        }
    }
    state[0]
}

fn main() {
    let mut t = Orders { cust: [0; ROWS], amtq: [0; ROWS], qty: [0; ROWS], amt: [0.0; ROWS] };
    let mut rng = generate(&mut t, 130013);
    // dimension table: direct-address hash on customer id, -1 for an unknown customer
    let mut region_of = [-1i8; CUSTOMERS];
    for slot in &mut region_of[..KNOWN] {
        rng = lcg(rng);
        *slot = ((rng >> 8) % REGIONS as u32) as i8;
    }

    let (mut big, mut joined, mut roll_sum, mut roll_cnt) = (0i64, 0i64, 0i64, 0i64);
    let mut groups = [Group::default(); REGIONS];
    for i in 0..ROWS {
        if !(t.amt[i] >= 20.0 && t.qty[i] > 1) {
            continue;
        }
        big += 1;
        let r = region_of[t.cust[i] as usize];
        if r < 0 {
            continue;
        }
        joined += 1;
        let g = &mut groups[r as usize];
        g.tot += t.amtq[i] as i64;
        g.sum_amt += t.amt[i] as f64;
        g.mx = g.mx.max(t.amtq[i]);
        g.ring[g.n % WINDOW] = t.amt[i] as f64;
        g.n += 1;
        if g.n >= WINDOW {
            let mut s = 0.0;
            for k in 0..WINDOW {
                s += g.ring[(g.n + k) % WINDOW];
            }
            roll_sum += (s / WINDOW as f64 * 1024.0).floor() as i64;
            roll_cnt += 1;
        }
    }
    let mut cs = big + joined * 3;
    for (r, g) in groups.iter().enumerate().filter(|(_, g)| g.n > 0) {
        let avg = g.sum_amt / g.n as f64;
        cs += (r as i64 + 1) * (g.tot + 7 * g.n as i64 + (avg * 1024.0).floor() as i64 + 13 * g.mx as i64);
    }
    cs += roll_sum + 5 * roll_cnt;
    println!("CHECKSUM={cs}");
}
