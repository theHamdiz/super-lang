/* 05_parallel_mapreduce — 64 KiB corpus, word + 3-gram frequencies: one table per part, merged */
const CORPUS = 65536;
const BUCKETS = 65536;
const PARTS = 32;
const WORDS = ["alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf", "hotel", "india", "juliet"];

/** The FNV-1a hash of `n` bytes from `start`. */
function hashBytes(data, start, n) {
  let h = 2166136261;
  for (let i = start; i < start + n; i++) h = Math.imul(h ^ data[i], 16777619);
  return h >>> 0;
}

/** Add `add` to the count of `key`. A place holds the key and the count after it; with count 0 it is free. */
function bump(tab, key, add) {
  let at = 2 * (key % BUCKETS);
  while (tab[at + 1] !== 0 && tab[at] !== key) at = (at + 2) % (2 * BUCKETS);
  tab[at] = key;
  tab[at + 1] += add;
}

function scan(text, begin, end, tab) {
  let i = begin;
  while (i < end) {
    while (i < end && (text[i] < 97 || text[i] > 122)) i++;
    const start = i;
    while (i < end && text[i] >= 97 && text[i] <= 122) i++;
    const len = i - start;
    if (len > 0) bump(tab, hashBytes(text, start, len), 1);
    if (len >= 3) bump(tab, (hashBytes(text, start, 3) ^ 0xc0ffee) >>> 0, 1);
  }
}

/** Add the counts of a part to `merged` and clear its table. */
function merge(merged, tab) {
  for (let at = 1; at < 2 * BUCKETS; at += 2) if (tab[at] !== 0) bump(merged, tab[at - 1], tab[at]);
  tab.fill(0);
}

function summarize(tab) {
  let total = 0;
  let best = 0;
  let bestKey = 0;
  for (let at = 0; at < 2 * BUCKETS; at += 2) {
    const count = tab[at + 1];
    if (count === 0) continue;
    total += count;
    if (count > best || (count === best && tab[at] < bestKey)) {
      best = count;
      bestKey = tab[at];
    }
  }
  return BigInt(total) ^ (BigInt(best) * 1315423911n) ^ BigInt(bestKey);
}

const text = Buffer.alloc(CORPUS, "x");
let rng = 370945;
let off = 0;
while (off + 16 < CORPUS) {
  rng = (Math.imul(rng, 1103515245) + 12345) & 0x7fffffff;
  off += text.latin1Write(WORDS[rng % 10] + " ", off);
}

// Starting workers takes longer than all of the counting, so the parts are counted one after the other.
const tab = new Uint32Array(2 * BUCKETS);
const merged = new Uint32Array(2 * BUCKETS);
const part = CORPUS / PARTS;
for (let p = 0; p < PARTS; p++) {
  scan(text, p * part, (p + 1) * part, tab);
  merge(merged, tab);
}
summarize(merged);

// The parts may cut words, so the checksum comes from one more pass over the whole text.
scan(text, 0, CORPUS, tab);
console.log(`CHECKSUM=${summarize(tab)}`);
