// 07_crc32: IEEE CRC32 of a repeated text block
const seed = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ..";
const block = Buffer.from(seed.repeat(64), "latin1");
const payload = Buffer.alloc(9 * block.length, block);
let rng = 8137778;
let acc = 0;
for (let i = 0; i < 4096; i++) {
  rng = (Math.imul(rng, 1103515245) + 12345) & 0x7fffffff;
  acc += (rng % 255) + block[i % block.length];
}
console.log(`CHECKSUM=${Bun.hash.crc32(payload) + Bun.hash.crc32(block) + (acc % 1000)}`);
