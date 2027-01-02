/* 10_sha256_merkle — 1024 leaves × 64 bytes, SHA-256 Merkle root; LANES messages are hashed side by side */
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#define LEAVES 1024
#define LANES 16

/* One word of each message. */
typedef uint32_t Words __attribute__((vector_size(4 * LANES)));

static const uint32_t K[64] = {
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2};
static const uint32_t H0[8] = {0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
                               0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19};

static Words rotr(Words x, int n) { return (x >> n) | (x << (32 - n)); }

static void compress(Words h[8], const Words block[16]) {
  Words w[64];
  memcpy(w, block, 16 * sizeof w[0]);
  for (int i = 16; i < 64; i++) {
    Words x = w[i - 15], y = w[i - 2];
    w[i] = w[i - 16] + (rotr(x, 7) ^ rotr(x, 18) ^ (x >> 3)) + w[i - 7] + (rotr(y, 17) ^ rotr(y, 19) ^ (y >> 10));
  }
  Words a = h[0], b = h[1], c = h[2], d = h[3], e = h[4], f = h[5], g = h[6], last = h[7];
  for (int i = 0; i < 64; i++) {
    Words t1 = last + (rotr(e, 6) ^ rotr(e, 11) ^ rotr(e, 25)) + ((e & f) ^ (~e & g)) + K[i] + w[i];
    Words t2 = (rotr(a, 2) ^ rotr(a, 13) ^ rotr(a, 22)) + ((a & b) ^ (a & c) ^ (b & c));
    last = g;
    g = f;
    f = e;
    e = d + t1;
    d = c;
    c = b;
    b = a;
    a = t1 + t2;
  }
  Words done[8] = {a, b, c, d, e, f, g, last};
  for (int i = 0; i < 8; i++) h[i] += done[i];
}

/* The SHA-256 of messages of 64 bytes: the second block holds only the padding and the length in bits. */
static void sha256(const Words w[16], Words h[8]) {
  for (int i = 0; i < 8; i++) h[i] = (Words){0} + H0[i];
  compress(h, w);
  Words end[16] = {0};
  end[0] += 0x80000000u;
  end[15] += 512;
  compress(h, end);
}

int main(void) {
  /* Word `k` of node `i` is nodes[k][i]. */
  static uint32_t nodes[8][LEAVES];
  Words w[16], h[8];
  for (int i = 0; i < LEAVES; i += LANES) {
    for (int k = 0; k < 16; k++)
      for (int l = 0; l < LANES; l++) {
        uint32_t first = (uint32_t)((i + l) * 131 + k * 68);
        w[k][l] = (first & 255) << 24 | ((first + 17) & 255) << 16 | ((first + 34) & 255) << 8 | ((first + 51) & 255);
      }
    sha256(w, h);
    for (int k = 0; k < 8; k++) memcpy(&nodes[k][i], &h[k], sizeof h[k]);
  }
  for (int n = LEAVES; n > 1; n = (n + 1) / 2) {
    /* An odd node at the end is paired with itself. */
    for (int k = 0; k < 8 && n % 2; k++) nodes[k][n] = nodes[k][n - 1];
    for (int i = 0; i < n; i += 2 * LANES) {
      for (int k = 0; k < 8; k++)
        for (int l = 0; l < LANES; l++) {
          w[k][l] = nodes[k][i + 2 * l];
          w[k + 8][l] = nodes[k][i + 2 * l + 1];
        }
      sha256(w, h);
      for (int k = 0; k < 8; k++) memcpy(&nodes[k][i / 2], &h[k], sizeof h[k]);
    }
  }
  uint64_t cs = 0;
  for (int i = 0; i < 32; i++) cs = cs * 131 + (nodes[i / 4][0] >> (24 - i % 4 * 8) & 255);
  printf("CHECKSUM=%lld\n", (long long)cs);
  return 0;
}
