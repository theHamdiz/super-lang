-- 05_parallel_mapreduce — 64 KiB corpus, word + 3-gram frequencies: one table per part, merged
local ffi = require("ffi")
local bit = require("bit")
local band, bor, bxor = bit.band, bit.bor, bit.bxor

local CORPUS, BUCKETS, PARTS = 65536, 65536, 32
local WORDS = {"alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf", "hotel", "india", "juliet"}

ffi.cdef [[ typedef struct { uint32_t key; int32_t count; } Pair; ]]

-- FNV-1a; h * 16777619 mod 2^32 is exact in doubles, as 16777619 = 2^24 + 403.
local function hash_bytes(text, start, n)
  local h = 2166136261
  for i = start, start + n - 1 do
    h = bxor(h, text[i])
    h = bit.tobit(bit.lshift(h, 24) + h * 403)
  end
  return h % 4294967296
end

-- Open addressing; a slot with count 0 is free.
local function bump(tab, key, add)
  local at = band(key, BUCKETS - 1)
  while tab[at].count ~= 0 and tab[at].key ~= key do at = band(at + 1, BUCKETS - 1) end
  tab[at].key = key
  tab[at].count = tab[at].count + add
end

local function is_letter(c) return c >= 97 and c <= 122 end

local function scan(text, begin, stop, tab)
  local i = begin
  while i < stop do
    while i < stop and not is_letter(text[i]) do i = i + 1 end
    local start = i
    while i < stop and is_letter(text[i]) do i = i + 1 end
    local len = i - start
    if len > 0 then bump(tab, hash_bytes(text, start, len), 1) end
    if len >= 3 then bump(tab, bxor(hash_bytes(text, start, 3), 0xC0FFEE) % 4294967296, 1) end
  end
end

-- Add the counts of a part to `merged` and clear its table; most groups of four places are free.
local function merge(merged, tab)
  for at = 0, BUCKETS - 1, 4 do
    if bor(tab[at].count, tab[at + 1].count, tab[at + 2].count, tab[at + 3].count) ~= 0 then
      for k = at, at + 3 do
        if tab[k].count ~= 0 then bump(merged, tab[k].key, tab[k].count) end
        tab[k].count = 0
      end
    end
  end
end

local function summarize(tab)
  local total, best, best_key = 0, 0, 0
  for at = 0, BUCKETS - 1 do
    local count = tab[at].count
    if count ~= 0 then
      local key = tab[at].key
      total = total + count
      if count > best or (count == best and key < best_key) then best, best_key = count, key end
    end
  end
  return bxor(total + 0LL, best * 1315423911LL, best_key + 0LL)
end

local text = ffi.new("uint8_t[?]", CORPUS)
ffi.fill(text, CORPUS, string.byte("x"))
local rng, off = 370945LL, 0
while off + 16 < CORPUS do
  rng = band(rng * 1103515245LL + 12345LL, 0x7fffffffLL)
  local word = WORDS[tonumber(rng) % 10 + 1]
  ffi.copy(text + off, word, #word)
  off = off + #word + 1
  text[off - 1] = 32
end

-- Starting processes takes longer than all of the counting, so the parts are counted one after the other.
local tab, merged, part = ffi.new("Pair[?]", BUCKETS), ffi.new("Pair[?]", BUCKETS), CORPUS / PARTS
for p = 0, PARTS - 1 do
  scan(text, p * part, (p + 1) * part, tab)
  merge(merged, tab)
end
summarize(merged)

-- The parts may cut words, so the checksum comes from one more pass over the whole text.
scan(text, 0, CORPUS, tab)
print("CHECKSUM=" .. tostring(summarize(tab)):gsub("LL$", ""))
