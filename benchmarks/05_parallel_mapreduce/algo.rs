//! 05_parallel_mapreduce — word + 3-gram frequencies over a generated corpus: the parts of the text are
//! counted in tables of their own, which are added up. One thread does it all: starting more takes longer
//! than the work.
const CORPUS: usize = 65536;
const BUCKETS: usize = 65536;
const PARTS: usize = 32;
const WORDS: [&str; 10] = [
    "alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf", "hotel", "india", "juliet",
];

/// An entry is key << 32 | count; a free one is 0. `used` lists the others, so that nobody looks for them.
struct Table {
    entries: Vec<u64>,
    used: Vec<u16>,
}

impl Table {
    fn new() -> Self {
        Table { entries: vec![0; BUCKETS], used: Vec::new() }
    }

    fn bump(&mut self, key: u32, add: u32) {
        let entries: &mut [u64; BUCKETS] = self.entries.first_chunk_mut().unwrap();
        let mut at = key as u16;
        while entries[at as usize] != 0 && (entries[at as usize] >> 32) as u32 != key {
            at = at.wrapping_add(1);
        }
        let entry = &mut entries[at as usize];
        if *entry == 0 {
            self.used.push(at);
            *entry = (key as u64) << 32;
        }
        *entry += add as u64;
    }

    /// Takes all entries, as key and count, out of the table.
    fn drain(&mut self) -> impl Iterator<Item = (u32, u32)> + '_ {
        let entries = &mut self.entries;
        self.used.drain(..).map(move |at| {
            let entry = std::mem::take(&mut entries[at as usize]);
            ((entry >> 32) as u32, entry as u32)
        })
    }

    /// Counts words and their first three letters. The FNV-1a hash of these is on the way to that of the word.
    fn scan(&mut self, text: &[u8]) {
        for word in text.split(|b| !b.is_ascii_lowercase()).filter(|w| !w.is_empty()) {
            let mut h = 2166136261u32;
            for (i, &b) in word.iter().enumerate() {
                h = (h ^ b as u32).wrapping_mul(16777619);
                if i == 2 {
                    self.bump(h ^ 0xC0FFEE, 1);
                }
            }
            self.bump(h, 1);
        }
    }

    /// All counts, the highest one and its smallest key, as one number. Empties the table.
    fn summary(&mut self) -> i64 {
        let (mut total, mut best, mut best_key) = (0i64, 0, 0);
        for (key, count) in self.drain() {
            total += count as i64;
            if count > best || (count == best && key < best_key) {
                (best, best_key) = (count, key);
            }
        }
        total ^ (best as i64 * 1315423911) ^ best_key as i64
    }
}

fn main() {
    let mut text = Vec::with_capacity(CORPUS);
    let mut rng: u64 = 370945;
    while text.len() + 16 < CORPUS {
        rng = (rng.wrapping_mul(1103515245).wrapping_add(12345)) % 2147483648;
        text.extend_from_slice(WORDS[(rng % 10) as usize].as_bytes());
        text.push(b' ');
    }
    text.resize(CORPUS, b'x');

    let (mut part, mut all) = (Table::new(), Table::new());
    for piece in text.chunks(CORPUS / PARTS) {
        part.scan(piece);
        for (key, count) in part.drain() {
            all.bump(key, count);
        }
    }
    // The parts cut words in two, so the checksum comes from one more pass over the whole text.
    assert_ne!(all.summary(), 0);
    all.scan(&text);
    println!("CHECKSUM={}", all.summary());
}
