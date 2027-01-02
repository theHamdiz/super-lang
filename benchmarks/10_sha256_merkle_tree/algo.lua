-- 10_sha256_merkle — 1024 leaves × 64 bytes, SHA-256 Merkle root
local ffi = require("ffi")
local bit = require("bit")
local band, bxor, bswap, ror, rshift, tobit = bit.band, bit.bxor, bit.bswap, bit.ror, bit.rshift, bit.tobit

local LEAVES, LEAF_SZ = 1024, 64

local K = ffi.new("const int32_t[64]", {
  0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
  0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
  0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
  0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
  0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
  0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
  0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
  0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
})
local START = ffi.new("const int32_t[8]", {
  0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
})
local w, state = ffi.new("int32_t[64]"), ffi.new("int32_t[8]")

-- Work the 16 words at the start of `w` into the state `s`.
local function compress(s)
  for i = 16, 63 do
    local x, y = w[i - 15], w[i - 2]
    local s0 = bxor(ror(x, 7), ror(x, 18), rshift(x, 3))
    local s1 = bxor(ror(y, 17), ror(y, 19), rshift(y, 10))
    w[i] = tobit(w[i - 16] + s0 + w[i - 7] + s1)
  end
  local a, b, c, d, e, f, g, h = s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]
  for i = 0, 63 do
    local t = tobit(h + bxor(ror(e, 6), ror(e, 11), ror(e, 25)) + bxor(g, band(e, bxor(f, g))) + K[i] + w[i])
    h, g, f, e = g, f, e, tobit(d + t)
    d, c, b, a = c, b, a, tobit(t + bxor(ror(a, 2), ror(a, 13), ror(a, 22)) + bxor(band(a, b), band(c, bxor(a, b))))
  end
  s[0], s[1], s[2], s[3] = s[0] + a, s[1] + b, s[2] + c, s[3] + d
  s[4], s[5], s[6], s[7] = s[4] + e, s[5] + f, s[6] + g, s[7] + h
end

-- The hash of the 16 words of `message` from `from`, in the order of this machine, goes to `out` from `to`.
local function sha256(message, from, out, to)
  ffi.copy(state, START, 32)
  for i = 0, 15 do w[i] = bswap(message[from + i]) end
  compress(state)
  ffi.fill(w, 64)
  w[0], w[15] = 0x80000000, 512
  compress(state)
  for i = 0, 7 do out[to + i] = bswap(state[i]) end
end

-- All hashes of a level, one after the other; the next level is written over it.
local level = ffi.new("int32_t[?]", 8 * LEAVES)
local leaf = ffi.new("union { uint8_t bytes[64]; int32_t words[16]; }")
for i = 0, LEAVES - 1 do
  for b = 0, LEAF_SZ - 1 do leaf.bytes[b] = band(i * 131 + b * 17, 255) end
  sha256(leaf.words, 0, level, 8 * i)
end

local n = LEAVES
while n > 1 do
  -- The last hash of an odd level is its own partner.
  if n % 2 == 1 then ffi.copy(level + 8 * n, level + 8 * (n - 1), 32) end
  n = math.ceil(n / 2)
  for i = 0, n - 1 do sha256(level, 16 * i, level, 8 * i) end
end

local cs, root = 0LL, ffi.cast("uint8_t *", level)
for i = 0, 31 do cs = cs * 131LL + root[i] end
print("CHECKSUM=" .. tostring(cs):gsub("LL$", ""))
