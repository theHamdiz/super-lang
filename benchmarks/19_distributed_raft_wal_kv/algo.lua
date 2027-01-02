-- 19_distributed_raft_wal_kv - single-process Raft log replication (leader + 2 followers):
-- CRC32-protected WAL records, lossy/corrupting virtual links, majority commit, KV state machine. (LuaJIT)
local ffi = require("ffi")
local bit = require("bit")
local band, bxor, bnot, bswap, rshift = bit.band, bit.bxor, bit.bnot, bit.bswap, bit.rshift
local min, max = math.min, math.max

local MOD = 1000000007
local TICKS, DRAIN, WORDS, BATCH, KEYS = 6000, 200, 5, 4, 512
local DROP_PCT, ACK_DROP_PCT, CORRUPT_PCT = 35, 15, 3

-- CRC[k][b] is the effect of byte b with k more bytes behind it: four bytes at a time.
local CRC = ffi.new("int32_t[4][256]")
for i = 0, 255 do
  local c = i
  for _ = 1, 8 do c = bxor(rshift(c, 1), band(-band(c, 1), 0xEDB88320)) end
  CRC[0][i] = c
end
for k = 1, 3 do
  for i = 0, 255 do
    local c = CRC[k - 1][i]
    CRC[k][i] = bxor(rshift(c, 8), CRC[0][band(c, 255)])
  end
end

-- The checksum of n words from the word `o`
local function crc32(d, o, n)
  local t, c = CRC, -1
  for i = o, o + n - 1 do
    c = bxor(c, d[i])
    c = bxor(t[3][band(c, 255)], t[2][band(rshift(c, 8), 255)], t[1][band(rshift(c, 16), 255)], t[0][rshift(c, 24)])
  end
  return bnot(c)
end

local rng = 19019
local function draw(m)
  rng = rng * 48271 % 2147483647
  return rng % m
end

-- A record is five words, big-endian: number, term, key, value, checksum of these.
local Words = ffi.typeof("int32_t[?]")
local function node()
  return { wal = Words(TICKS * WORDS), kv = Words(KEYS), len = 0, applied = 0, match = 0, next = 1 }
end
local leader, second, third = node(), node(), node()
local commit, sent, dropped, crc_rejects, acks_lost = 0, 0, 0, 0, 0

local function apply_upto(n, upto)
  local w, kv = n.wal, n.kv
  for r = n.applied, upto - 1 do
    local o = r * WORDS
    if crc32(w, o, 4) == bswap(w[o + 4]) then kv[bswap(w[o + 2]) % KEYS] = bswap(w[o + 3]) end
  end
  n.applied = max(n.applied, upto)
end

local function append()
  local w, o = leader.wal, leader.len * WORDS
  leader.len = leader.len + 1
  w[o], w[o + 1] = bswap(leader.len), bswap(1)
  w[o + 2] = bswap(draw(KEYS))
  w[o + 3] = bswap(draw(1000000))
  w[o + 4] = bswap(crc32(w, o, 4))
end

local msg = Words(BATCH * WORDS)

-- Takes the records of the message that follow the log of f.
local function receive(f, cnt)
  local w = f.wal
  for r = 0, (cnt - 1) * WORDS, WORDS do
    if crc32(msg, r, 4) ~= bswap(msg[r + 4]) then
      crc_rejects = crc_rejects + 1
      return
    end
    local idx = bswap(msg[r])
    if idx == f.len + 1 then
      local o = f.len * WORDS
      w[o], w[o + 1], w[o + 2], w[o + 3], w[o + 4] = msg[r], msg[r + 1], msg[r + 2], msg[r + 3], msg[r + 4]
      f.len = idx
    elseif idx > f.len + 1 then
      return
    end
  end
end

local function replicate(f, leader_commit)
  local cnt = min(leader.len - f.next + 1, BATCH)
  if cnt <= 0 then return end
  local drop, corrupt, lose_ack = draw(100), draw(100), draw(100)
  sent = sent + 1
  if drop < DROP_PCT then
    dropped = dropped + 1
    return
  end
  local log, start = leader.wal, (f.next - 1) * WORDS
  for i = 0, cnt * WORDS - 1 do msg[i] = log[start + i] end
  if corrupt < CORRUPT_PCT then
    local at = draw(cnt * WORDS * 4)
    local bytes = ffi.cast("uint8_t *", msg)
    bytes[at] = bxor(bytes[at], 0x5A)
  end
  receive(f, cnt)
  apply_upto(f, min(leader_commit, f.len))
  if lose_ack < ACK_DROP_PCT then
    acks_lost = acks_lost + 1
    return
  end
  f.match = max(f.match, f.len)
  f.next = f.len + 1
end

for t = 0, TICKS + DRAIN - 1 do
  if t < TICKS then append() end
  local leader_commit = commit
  replicate(second, leader_commit)
  replicate(third, leader_commit)
  local a, b, c = leader.len, second.match, third.match
  commit = max(commit, min(a, b), min(max(a, b), c)) -- with the median of the three
  apply_upto(leader, commit)
end

local cs = 0
local function fold(v) cs = (cs * 131 + v) % MOD end
for _, v in ipairs({ leader.len, second.len, third.len, commit, leader.applied, second.applied, third.applied,
                     sent, dropped, crc_rejects, acks_lost }) do
  fold(v)
end
for _, n in ipairs({ leader, second, third }) do
  local d = 0
  for k = 0, KEYS - 1 do d = (d * 131 + n.kv[k]) % MOD end
  fold(d)
end
fold(crc32(leader.wal, 0, leader.len * WORDS) % 4294967296)
fold(crc32(second.wal, 0, second.len * WORDS) % 4294967296)
print(string.format("CHECKSUM=%d", cs))
