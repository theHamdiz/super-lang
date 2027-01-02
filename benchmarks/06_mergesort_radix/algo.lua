-- 06_mergesort_radix — sort 50000 numbers, verify + checksum
local ffi = require("ffi")
local bit = require("bit")

local min, max = math.min, math.max
local N = 50000

-- Merge the sorted halves of `from` into `to`.
local function merge(from, to, lo, mid, hi)
  local i, j, k = lo, mid, lo
  while i < mid and j < hi do
    local x, y = from[i], from[j]
    -- -1 when y is smaller; no processor can guess it, so there is no branch.
    local s = max(min(y - x, 0), -1)
    to[k] = min(x, y)
    i, j = i + 1 + s, j - s
    k = k + 1
  end
  while i < mid do
    to[k] = from[i]
    i, k = i + 1, k + 1
  end
  while j < hi do
    to[k] = from[j]
    j, k = j + 1, k + 1
  end
end

-- Both arrays hold the same numbers; `to` gets them in order, and `from` is used up.
local function mergesort(from, to, lo, hi)
  if hi - lo <= 1 then return end
  local mid = bit.rshift(lo + hi, 1)
  mergesort(to, from, lo, mid)
  mergesort(to, from, mid, hi)
  merge(from, to, lo, mid, hi)
end

-- Numbers up to 2^53 are exact in a double, and need no boxed integers.
local a, tmp = ffi.new("double[?]", N), ffi.new("double[?]", N)
local rng = 395799LL
for i = 0, N - 1 do
  rng = bit.band(rng * 1103515245LL + 12345LL, 0x7fffffffLL)
  a[i] = tonumber(rng)
end
ffi.copy(tmp, a, ffi.sizeof(a))
mergesort(tmp, a, 0, N)

local cs, ok = 0LL, 1
for i = 0, N - 1 do
  cs = bit.bxor(cs, a[i] % 2 ^ 32 + 0LL) * 131LL + math.floor(a[i] / 2 ^ 32)
  if i > 0 and a[i] < a[i - 1] then ok = 0 end
end
print("CHECKSUM=" .. tostring(bit.bxor(cs, ok + 0LL)):gsub("LL$", ""))
