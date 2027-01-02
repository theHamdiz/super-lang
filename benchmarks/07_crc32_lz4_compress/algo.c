/* 07_crc32 — IEEE CRC32 on expanded LCG-scrambled block (parity with py/js/sr) */
#include <immintrin.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* One byte after the other, without a table: for the last few. */
static uint32_t crc32_bytes(uint32_t crc, const uint8_t *data, size_t n) {
  for (size_t i = 0; i < n; i++) {
    crc ^= data[i];
    for (int k = 0; k < 8; k++) crc = crc >> 1 ^ (0xEDB88320u & -(crc & 1));
  }
  return crc;
}

/* A block of 16 bytes stands for all bytes before it: multiplying its halves without carry by two powers
   of x moves it over the next block. What the last one leaves is found byte by byte. `n` is at least 16. */
static uint32_t crc32(const uint8_t *data, size_t n) {
  const __m128i powers = _mm_set_epi64x(0x00ccaa009e, 0x01751997d0);
  __m128i block = _mm_xor_si128(_mm_loadu_si128((const __m128i *)data), _mm_cvtsi32_si128(-1));
  size_t i = 16;
  for (; i + 16 <= n; i += 16) {
    __m128i low = _mm_clmulepi64_si128(block, powers, 0x00), high = _mm_clmulepi64_si128(block, powers, 0x11);
    block = _mm_xor_si128(_mm_xor_si128(low, high), _mm_loadu_si128((const __m128i *)(data + i)));
  }
  uint32_t crc = crc32_bytes(0, (const uint8_t *)&block, sizeof block);
  return ~crc32_bytes(crc, data + i, n - i);
}

int main(void) {
  const char *seed = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ..";
  size_t seed_len = strlen(seed);
  size_t block_len = seed_len;
  for (int e = 0; e < 6; e++) block_len *= 2;
  uint8_t *block = (uint8_t *)malloc(block_len);
  if (!block) return 1;
  memcpy(block, seed, seed_len);
  size_t cur = seed_len;
  for (int e = 0; e < 6; e++) {
    memcpy(block + cur, block, cur);
    cur *= 2;
  }

  uint64_t rng = 8137778ULL;
  int64_t acc = 0;
  for (int i = 0; i < 4096; i++) {
    rng = (rng * 1103515245ULL + 12345ULL) % 2147483648ULL;
    acc += (int64_t)(rng % 255ULL) + (int64_t)block[i % block_len];
  }

  size_t payload_len = block_len * 9;
  uint8_t *payload = (uint8_t *)malloc(payload_len);
  if (!payload) {
    free(block);
    return 1;
  }
  for (int r = 0; r < 9; r++)
    memcpy(payload + (size_t)r * block_len, block, block_len);

  uint32_t c1 = crc32(payload, payload_len);
  uint32_t c2 = crc32(block, block_len);
  int64_t cs = (int64_t)c1 + (int64_t)c2 + (acc % 1000);
  printf("CHECKSUM=%lld\n", (long long)cs);

  free(payload);
  free(block);
  return 0;
}
