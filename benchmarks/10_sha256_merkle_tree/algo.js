/* 10_sha256_merkle — 1024 leaves × 64 bytes, SHA-256 Merkle root */
const LEAVES = 1024;
const LEAF_SZ = 64;

// All hashes of a level, one after the other; the next level is written over it.
const level = new Uint8Array(32 * LEAVES);
const leaf = new Uint8Array(LEAF_SZ);
for (let i = 0; i < LEAVES; i++) {
  for (let b = 0; b < LEAF_SZ; b++) leaf[b] = i * 131 + b * 17;
  Bun.SHA256.hash(leaf, level.subarray(32 * i, 32 * i + 32));
}

let n = LEAVES;
while (n > 1) {
  // The last hash of an odd level is its own partner.
  if (n % 2 === 1) level.copyWithin(32 * n, 32 * n - 32, 32 * n);
  n = (n + 1) >> 1;
  for (let i = 0; i < n; i++) {
    Bun.SHA256.hash(level.subarray(64 * i, 64 * i + 64), level.subarray(32 * i, 32 * i + 32));
  }
}

let cs = 0n;
for (let i = 0; i < 32; i++) cs = BigInt.asIntN(64, cs * 131n + BigInt(level[i]));
console.log(`CHECKSUM=${cs}`);
