-- 16_crypto_pq_argon2_suite — Argon2id-like KDF (m=8KiB t=2 p=1) x32, SHA-256 Merkle of tags,
-- toy lattice negacyclic NTT poly-mul (q=12289, n=256)
local ffi = require("ffi")
local bit = require("bit")
local band, bxor, rshift, tobit = bit.band, bit.bxor, bit.rshift, bit.tobit
local bswap, ror, floor = bit.bswap, bit.ror, math.floor

local MOD = 1000000007
local NH, BW, NB, PASSES = 32, 64, 32, 2
local Q, N, PAIRS = 12289, 256, 6

local rng = 16001
local function next_rand()
  rng = rng * 48271 % 2147483647
  return rng
end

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
local function sha_block(s)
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

local Bytes, Words = ffi.typeof("uint8_t[?]"), ffi.typeof("int32_t[?]")

-- The SHA-256 hash of `len` bytes, as 32 bytes; the end of the message and its length need at most one more block.
local function sha256(message, len)
  local total = 64 * floor((len + 72) / 64)
  local padded = Bytes(total)
  ffi.copy(padded, message, len)
  padded[len] = 0x80
  local words = ffi.cast("int32_t *", padded)
  words[total / 4 - 1] = bswap(8 * len)
  ffi.copy(state, START, 32)
  for block = 0, total / 4 - 1, 16 do
    for i = 0, 15 do w[i] = bswap(words[block + i]) end
    sha_block(state)
  end
  local out = Bytes(32)
  local out_words = ffi.cast("int32_t *", out)
  for i = 0, 7 do out_words[i] = bswap(state[i]) end
  return out
end

local function blamka(x, y) return tobit(x + y + 2 * band(x, 0xFFFF) * band(y, 0xFFFF)) end

local function g_mix(z, ia, ib, ic, id)
  local a, b, c, d = z[ia], z[ib], z[ic], z[id]
  a = blamka(a, b)
  d = ror(bxor(d, a), 16)
  c = blamka(c, d)
  b = ror(bxor(b, c), 12)
  a = blamka(a, b)
  d = ror(bxor(d, a), 8)
  c = blamka(c, d)
  b = ror(bxor(b, c), 7)
  z[ia], z[ib], z[ic], z[id] = a, b, c, d
end

local function p_round(z, base, s)
  g_mix(z, base, base + 2 * s, base + 4 * s, base + 6 * s)
  g_mix(z, base + s, base + 3 * s, base + 5 * s, base + 7 * s)
  g_mix(z, base, base + 3 * s, base + 4 * s, base + 7 * s)
  g_mix(z, base + s, base + 2 * s, base + 5 * s, base + 6 * s)
end

-- Mix the blocks at `x` and `y` and add the result to the one at `out`.
local mixed = Words(BW)
local function compress(m, x, y, out)
  for i = 0, BW - 1 do
    mixed[i] = bxor(m[x + i], m[y + i])
    m[out + i] = bxor(m[out + i], mixed[i])
  end
  for row = 0, BW - 1, 8 do p_round(mixed, row, 1) end
  for col = 0, 7 do p_round(mixed, col, 8) end
  for i = 0, BW - 1 do m[out + i] = bxor(m[out + i], mixed[i]) end
end

-- Block j is a hash that a lagged generator stretches.
local function init_block(h0, j, m)
  local msg = Bytes(33)
  ffi.copy(msg, h0, 32)
  msg[32] = j
  local d, o = ffi.cast("int32_t *", sha256(msg, 33)), j * BW
  for k = o, o + 7 do m[k] = bswap(d[k - o]) end
  for k = o + 8, o + BW - 1 do
    m[k] = tobit(m[k - 8] + band(m[k - 3], 0xFFFF) * 40503 + rshift(m[k - 1], 16) * 69069)
  end
end

local function argon2_like(idx_pw)
  local msg = Bytes(36)
  msg[0], msg[1], msg[2], msg[3] = idx_pw, NB * 256 / 1024, PASSES, 1
  for i = 4, 35 do msg[i] = next_rand() % 256 end
  local h0, m = sha256(msg, 36), Words(NB * BW)
  init_block(h0, 0, m)
  init_block(h0, 1, m)
  for pass = 0, PASSES - 1 do
    for idx = (pass == 0 and 2 or 0), NB - 1 do
      local prev = (idx + NB - 1) % NB * BW
      local r = m[prev]
      if pass == 0 and idx < NB / 2 then r = tobit(((pass * 131 + idx) * 40503 + 12345) * 69069) end
      local x, area = floor(rshift(r, 16) ^ 2 / 65536), pass == 0 and idx - 1 or NB - 2
      local ref = area - 1 - floor(area * x / 65536)
      if pass > 0 then ref = (idx + 1 + ref) % NB end
      compress(m, prev, ref * BW, idx * BW)
    end
  end
  local last = Words(BW)
  for i = 0, BW - 1 do last[i] = bswap(m[(NB - 1) * BW + i]) end
  return sha256(last, 4 * BW)
end

local function pow_mod(b, e)
  local r = 1
  while e > 0 do
    if e % 2 == 1 then r = r * b % Q end
    b = b * b % Q
    e = floor(e / 2)
  end
  return r
end

local function ntt(a, w)
  local j = 0
  for i = 1, N - 1 do
    local b = N / 2
    while band(j, b) ~= 0 do
      j = bxor(j, b)
      b = b / 2
    end
    j = bxor(j, b)
    if i < j then a[i], a[j] = a[j], a[i] end
  end
  local len = 2
  while len <= N do
    local wl, half, wn = pow_mod(w, N / len), len / 2, 1
    -- All butterflies with the same factor, so that each factor is worked out once.
    for k = 0, half - 1 do
      for i = k, N - 1, len do
        local u, v = a[i], a[i + half] * wn % Q
        a[i], a[i + half] = (u + v) % Q, (u + Q - v) % Q
      end
      wn = wn * wl % Q
    end
    len = len * 2
  end
end

local function polymul(a0, b0, psi)
  local psi_inv, omega = pow_mod(psi, Q - 2), psi * psi % Q
  local a, b, p = Words(N), Words(N), 1
  for i = 0, N - 1 do
    a[i], b[i] = a0[i] * p % Q, b0[i] * p % Q
    p = p * psi % Q
  end
  ntt(a, omega)
  ntt(b, omega)
  for i = 0, N - 1 do a[i] = a[i] * b[i] % Q end
  ntt(a, pow_mod(omega, Q - 2))
  p = pow_mod(N, Q - 2)
  for i = 0, N - 1 do
    a[i] = a[i] * p % Q
    p = p * psi_inv % Q
  end
  return a
end

-- x^N is -1, so what goes beyond x^(N-1) is taken off again; the sums stay far below 2^53.
local function schoolbook(a, b)
  local c = ffi.new("double[?]", N)
  for i = 0, N - 1 do
    for j = 0, N - 1 - i do c[i + j] = c[i + j] + a[i] * b[j] end
    for j = N - i, N - 1 do c[i + j - N] = c[i + j - N] - a[i] * b[j] end
  end
  for i = 0, N - 1 do c[i] = c[i] % Q end
  return c
end

local level = {}
for i = 1, NH do level[i] = argon2_like(i - 1) end
while #level > 1 do
  local above, pair = {}, Bytes(64)
  for i = 1, #level, 2 do
    ffi.copy(pair, level[i], 32)
    ffi.copy(pair + 32, level[i + 1] or level[i], 32)
    above[#above + 1] = sha256(pair, 64)
  end
  level = above
end
local cs = 0
for i = 0, 31 do cs = (cs * 131 + level[1][i]) % MOD end

local psi = pow_mod(11, (Q - 1) / (2 * N))
local ok = (pow_mod(psi, N) == Q - 1) and 1 or 0
for pair = 1, PAIRS do
  local a, b = Words(N), Words(N)
  for i = 0, N - 1 do a[i] = next_rand() % Q end
  for i = 0, N - 1 do b[i] = next_rand() % Q end
  local c = polymul(a, b, psi)
  if pair <= 2 then
    local want = schoolbook(a, b)
    for i = 0, N - 1 do if want[i] ~= c[i] then ok = 0 end end
  end
  for i = 0, N - 1 do cs = (cs * 131 + c[i]) % MOD end
end
print(string.format("CHECKSUM=%d", (cs * 131 + ok) % MOD))
