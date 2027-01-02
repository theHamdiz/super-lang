/* 19_distributed_raft_wal_kv - single-process Raft log replication (leader + 2 followers):
   CRC32-protected WAL records, lossy/corrupting virtual links, majority commit, KV state machine. */
const MOD = 1000000007;
const P = 2 ** 31 - 1;
const TICKS = 6000, DRAIN = 200, REC = 20, BATCH = 4, KEYS = 512;
const DROP_PCT = 35, ACK_DROP_PCT = 15, CORRUPT_PCT = 3;
const CAP = TICKS * REC;

// CRC[256 * k + b] is the effect of byte b with k more bytes behind it: eight bytes at a time.
const CRC = new Int32Array(8 * 256);
for (let i = 0; i < 256; i++) {
  let c = i;
  for (let k = 0; k < 8; k++) c = (c >>> 1) ^ (-(c & 1) & 0xedb88320);
  CRC[i] = c;
}
for (let i = 256; i < 8 * 256; i++) CRC[i] = (CRC[i - 256] >>> 8) ^ CRC[CRC[i - 256] & 255];

// The checksum of the 16 bytes from `o`
function crc16(d, o) {
  let c = -1;
  for (const end = o + 16; o < end; o += 8) {
    c ^= d.getInt32(o, true);
    const n = d.getInt32(o + 4, true);
    c = CRC[1792 + (c & 255)] ^ CRC[1536 + ((c >> 8) & 255)] ^ CRC[1280 + ((c >> 16) & 255)] ^ CRC[1024 + (c >>> 24)] ^
      CRC[768 + (n & 255)] ^ CRC[512 + ((n >> 8) & 255)] ^ CRC[256 + ((n >> 16) & 255)] ^ CRC[n >>> 24];
  }
  return ~c;
}

let rng = 19019;
// The next number below m. The product modulo P: the bits above the 31st count once more from below.
function draw(m) {
  const high = ((rng * 48271) / 2 ** 31) | 0;
  rng = (Math.imul(rng, 48271) & P) - P + high;
  if (rng < 0) rng += P;
  return rng % m;
}

class Node {
  wal = new DataView(new ArrayBuffer(CAP));
  bytes = new Uint8Array(this.wal.buffer);
  kv = new Int32Array(KEYS);
  len = 0;
  applied = 0;
  match = 0;
  next = 1;

  applyUpto(upto) {
    const w = this.wal;
    for (; this.applied < upto; this.applied++) {
      const o = this.applied * REC;
      if (crc16(w, o) === w.getInt32(o + 16)) this.kv[w.getInt32(o + 8) % KEYS] = w.getInt32(o + 12);
    }
  }
}

const nodes = [new Node(), new Node(), new Node()];
const [leader, second, third] = nodes;
let commit = 0, sent = 0, dropped = 0, crcRejects = 0, acksLost = 0;

function append() {
  const w = leader.wal, o = leader.len * REC;
  w.setInt32(o, ++leader.len);
  w.setInt32(o + 4, 1);
  w.setInt32(o + 8, draw(KEYS));
  w.setInt32(o + 12, draw(1000000));
  w.setInt32(o + 16, crc16(w, o));
}

const msg = new DataView(new ArrayBuffer(BATCH * REC));

function replicate(f, leaderCommit) {
  const cnt = Math.min(leader.len - f.next + 1, BATCH);
  if (cnt <= 0) return;
  const drop = draw(100), corrupt = draw(100), loseAck = draw(100);
  sent++;
  if (drop < DROP_PCT) {
    dropped++;
    return;
  }
  const start = (f.next - 1) * REC;
  for (let o = 0; o < cnt * REC; o += 4) msg.setInt32(o, leader.wal.getInt32(start + o));
  if (corrupt < CORRUPT_PCT) {
    const at = draw(cnt * REC);
    msg.setUint8(at, msg.getUint8(at) ^ 0x5a);
  }
  for (let r = 0; r < cnt * REC; r += REC) {
    if (crc16(msg, r) !== msg.getInt32(r + 16)) {
      crcRejects++;
      break;
    }
    const idx = msg.getInt32(r);
    if (idx === f.len + 1) {
      const to = f.len * REC;
      for (let o = 0; o < REC; o += 4) f.wal.setInt32(to + o, msg.getInt32(r + o));
      f.len++;
    } else if (idx > f.len + 1) {
      break;
    }
  }
  f.applyUpto(Math.min(leaderCommit, f.len));
  if (loseAck < ACK_DROP_PCT) {
    acksLost++;
    return;
  }
  f.match = Math.max(f.match, f.len);
  f.next = f.len + 1;
}

const { min, max } = Math;
const median = (a, b, c) => max(min(a, b), min(max(a, b), c));

function tick(t) {
  if (t < TICKS) append();
  const leaderCommit = commit;
  replicate(second, leaderCommit);
  replicate(third, leaderCommit);
  commit = max(commit, median(leader.len, second.match, third.match));
  leader.applyUpto(commit);
}

for (let t = 0; t < TICKS + DRAIN; t++) tick(t);

const digest = (values) => values.reduce((h, v) => (h * 131 + v) % MOD, 0);
const checksum = (n) => Bun.hash.crc32(n.bytes.subarray(0, n.len * REC));
console.log(`CHECKSUM=${digest([
  ...nodes.map((n) => n.len), commit, ...nodes.map((n) => n.applied), sent, dropped, crcRejects, acksLost,
  ...nodes.map((n) => digest(n.kv)), checksum(leader), checksum(second),
])}`);
