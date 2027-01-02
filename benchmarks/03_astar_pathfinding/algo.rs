//! 03_astar — 64×64 grid, 40 queries, binary min-heap (lazy duplicates, as in C)
const S: u32 = 64;
const CELLS: u32 = S * S;
const QUERIES: usize = 40;
/// The grid has a border of walls, so that a step never leaves it.
const W: u32 = S + 2;
const AREA: u32 = W * W;

struct Lcg(u64);

impl Lcg {
    fn cell(&mut self) -> u32 {
        self.0 = (self.0.wrapping_mul(1103515245).wrapping_add(12345)) % 2147483648;
        self.0 as u32 % CELLS
    }
}

/// The open cells, nearest first. An entry is priority * AREA + place.
struct Heap {
    items: [u32; CELLS as usize],
    len: usize,
}

impl Heap {
    fn push(&mut self, entry: u32) {
        let mut i = self.len;
        self.len += 1;
        while i > 0 && self.items[(i - 1) / 2] > entry {
            self.items[i] = self.items[(i - 1) / 2];
            i = (i - 1) / 2;
        }
        self.items[i] = entry;
    }

    fn pop(&mut self) -> Option<u32> {
        self.len = self.len.checked_sub(1)?;
        let items = &mut self.items[..=self.len];
        let (top, last) = (items[0], items[self.len]);
        let (mut i, mut child) = (0, 1);
        while child < self.len {
            child += (items[child + 1] < items[child]) as usize;
            if items[child] >= last {
                break;
            }
            items[i] = items[child];
            i = child;
            child = 2 * child + 1;
        }
        items[i] = last;
        Some(top)
    }
}

fn place(cell: u32) -> usize {
    ((cell / S + 1) * W + cell % S + 1) as usize
}

fn distance(a: u32, b: u32) -> u32 {
    (a % W).abs_diff(b % W) + (a / W).abs_diff(b / W)
}

/// The cost of a wall in `fresh` is 0 from the start: no path is shorter.
fn astar(fresh: &[u16; AREA as usize], heap: &mut Heap, start: u32, goal: u32) -> i64 {
    let mut cost = *fresh;
    heap.len = 0;
    cost[start as usize] = 0;
    heap.push(distance(start, goal) * AREA + start);
    while let Some(entry) = heap.pop() {
        let cur = entry % AREA;
        let steps = cost[cur as usize] + 1;
        if cur == goal {
            return steps as i64 - 1;
        }
        for next in [cur + 1, cur - 1, cur + W, cur - W] {
            if steps < cost[next as usize] {
                cost[next as usize] = steps;
                heap.push((steps as u32 + distance(next, goal)) * AREA + next);
            }
        }
    }
    -1
}

fn main() {
    let mut rng = Lcg(10846167);
    let mut fresh = [0u16; AREA as usize];
    let mut heap = Heap { items: [0; CELLS as usize], len: 0 };
    for cell in 0..CELLS {
        fresh[place(cell)] = u16::MAX;
    }
    for _ in 0..CELLS / 5 {
        let cell = rng.cell();
        if cell != 0 && cell != CELLS - 1 {
            fresh[place(cell)] = 0;
        }
    }
    let mut cs = 0;
    for _ in 0..QUERIES {
        let mut a = rng.cell();
        let mut b = rng.cell();
        while fresh[place(a)] == 0 {
            a = rng.cell();
        }
        while fresh[place(b)] == 0 {
            b = rng.cell();
        }
        cs += astar(&fresh, &mut heap, place(a) as u32, place(b) as u32);
    }
    println!("CHECKSUM={cs}");
}
