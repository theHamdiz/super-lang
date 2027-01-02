-- 07_crc32 — IEEE CRC32 on expanded LCG-scrambled block
local ffi = require("ffi")
local bit = require("bit")
local band, bxor, rshift = bit.band, bit.bxor, bit.rshift

-- crc_table[k][b] is the effect of byte b with k more bytes behind it: eight bytes at a time.
local crc_table = ffi.new("int32_t[8][256]")
for i = 0, 255 do
  local c = i
  for _ = 1, 8 do c = bxor(rshift(c, 1), band(-band(c, 1), 0xEDB88320)) end
  crc_table[0][i] = c
end
for k = 1, 7 do
  for i = 0, 255 do
    local c = crc_table[k - 1][i]
    crc_table[k][i] = bxor(rshift(c, 8), crc_table[0][band(c, 255)])
  end
end

local function crc32(s)
  local t, words, bytes = crc_table, ffi.cast("const int32_t *", s), ffi.cast("const uint8_t *", s)
  local crc = -1
  for i = 0, rshift(#s, 3) - 1 do
    local a, b = bxor(crc, words[2 * i]), words[2 * i + 1]
    crc = bxor(t[7][band(a, 255)], t[6][band(rshift(a, 8), 255)], t[5][band(rshift(a, 16), 255)], t[4][rshift(a, 24)],
      t[3][band(b, 255)], t[2][band(rshift(b, 8), 255)], t[1][band(rshift(b, 16), 255)], t[0][rshift(b, 24)])
  end
  for i = band(#s, -8), #s - 1 do crc = bxor(t[0][band(bxor(crc, bytes[i]), 255)], rshift(crc, 8)) end
  return bit.bnot(crc) % 4294967296
end

local seed = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ.."
local block = seed:rep(64)
local payload = block:rep(9)

local rng, acc = 8137778LL, 0
for i = 0, 4095 do
  rng = band(rng * 1103515245LL + 12345LL, 0x7fffffffLL)
  acc = acc + tonumber(rng) % 255 + block:byte(i % #block + 1)
end
print(string.format("CHECKSUM=%d", crc32(payload) + crc32(block) + acc % 1000))
