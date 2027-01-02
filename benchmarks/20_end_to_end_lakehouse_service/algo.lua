-- 20_end_to_end_lakehouse_service - in-process pipeline:
-- ingest JSONL customers + CSV order batches -> filter/join/group -> fixed-point GD linear fit on the
-- per-product aggregates -> serve HTTP-like request bytes (bearer-token check via SHA-256, Merkle root of
-- the group table in every response) -> checksum of response bytes. (LuaJIT)
local ffi = require("ffi")
local bit = require("bit")
local buffer = require("string.buffer")
local band, bnot, bxor, bswap, ror, rshift = bit.band, bit.bnot, bit.bxor, bit.bswap, bit.ror, bit.rshift
local tobit, tohex = bit.tobit, bit.tohex
local byte, floor = string.byte, math.floor

local MOD = 1000000007
local NCUST, NPROD, NREG, NTIER = 500, 50, 8, 4
local NGRP = NREG * NTIER
local BATCHES, ROWS_PB, NREQ, NCLIENT, ITERS = 6, 4000, 3000, 8, 400

local rng = 20020
-- The next number below m.
local function draw(m)
  rng = rng * 48271 % 2147483647
  return rng % m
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

-- The hash of the `len` bytes of `message` goes to `out`.
local block = ffi.cast("uint8_t *", w)
local function sha256(message, len, out)
  ffi.copy(state, START, 32)
  for at = 0, len + 8, 64 do
    local rest = len - at
    ffi.fill(block, 64)
    if rest > 0 then ffi.copy(block, message + at, math.min(rest, 64)) end
    if rest >= 0 and rest < 64 then block[rest] = 0x80 end
    for i = 0, 15 do w[i] = bswap(w[i]) end
    if rest < 56 then w[15] = 8 * len end
    compress(state)
  end
  for i = 0, 7 do out[i] = bswap(state[i]) end
end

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

local function crc32(d, n)
  local t, c = CRC, -1
  local words = ffi.cast("const int32_t *", d)
  local whole = rshift(n, 2)
  for i = 0, whole - 1 do
    c = bxor(c, words[i])
    c = bxor(t[3][band(c, 255)], t[2][band(rshift(c, 8), 255)], t[1][band(rshift(c, 16), 255)], t[0][rshift(c, 24)])
  end
  for i = 4 * whole, n - 1 do c = bxor(t[0][band(bxor(c, d[i]), 255)], rshift(c, 8)) end
  return bnot(c) % 4294967296
end

-- The number whose digits start at `p`, and the place behind it; -1 when there are none.
local function scan(d, p)
  local v, digit = 0, d[p] - 48
  if digit < 0 or digit > 9 then return -1, p end
  repeat
    v = v * 10 + digit
    p = p + 1
    digit = d[p] - 48
  until digit < 0 or digit > 9
  return v, p
end

-- The next number, whatever stands before it, and the place behind it
local function next_number(d, p)
  while d[p] < 48 or d[p] > 57 do p = p + 1 end
  return scan(d, p)
end

local function ints(n) return ffi.new("int32_t[?]", n) end
local text = buffer.new(ROWS_PB * 32)

-- ---- ingest customers (JSONL) ----
for i = 0, NCUST - 1 do
  local id, region = i * 7919 % NCUST, draw(NREG)
  text:put('{"id":', id, ',"region":', region, ',"tier":', draw(NTIER), "}\n")
end
local region_of, tier_of = ints(NCUST), ints(NCUST)
local ncust, p = 0, 0
local d, n = text:ref()
while p < n do
  local id, region, tier
  id, p = next_number(d, p)
  region, p = next_number(d, p)
  tier, p = next_number(d, p)
  region_of[id], tier_of[id] = region, tier
  ncust = ncust + 1
  p = p + 2
end

-- ---- ingest + filter/join/group order batches (CSV) ----
local grp_cnt, grp_qty, grp_rev = ints(NGRP), ints(NGRP), ints(NGRP)
local prod_cnt, prod_rev, prod_price = ints(NPROD), ints(NPROD), ints(NPROD)
local reg_prod_rev = ints(NREG * NPROD)
local rows, null_cust, bad_qty, valid = 0, 0, 0, 0

local function write_orders(first)
  text:reset():put("order_id,cust_id,product,qty,price_cents\n")
  for id = first, first + ROWS_PB - 1 do
    local nf, c, product = draw(100), draw(NCUST), draw(NPROD)
    local q = draw(9)
    local price = 100 + product * 37 + draw(200)
    if nf ~= 0 then
      text:putf("%d,%d,%d,%d,%d\n", id, c, product, q, price)
    else
      text:putf("%d,,%d,%d,%d\n", id, product, q, price)
    end
  end
end

local function read_orders()
  local d, n = text:ref()
  local p = 0
  while d[p] ~= 10 do p = p + 1 end
  p = p + 1
  while p < n do
    local id, cust, product, qty, price
    id, p = scan(d, p)
    cust, p = scan(d, p + 1)
    product, p = scan(d, p + 1)
    qty, p = scan(d, p + 1)
    price, p = scan(d, p + 1)
    p = p + 1
    rows = rows + 1
    if cust < 0 then
      null_cust = null_cust + 1
    elseif qty <= 0 then
      bad_qty = bad_qty + 1
    else
      valid = valid + 1
      local rev, region = qty * price, region_of[cust]
      local g, cell = region * NTIER + tier_of[cust], region * NPROD + product
      grp_cnt[g], grp_qty[g], grp_rev[g] = grp_cnt[g] + 1, grp_qty[g] + qty, grp_rev[g] + rev
      prod_cnt[product], prod_rev[product] = prod_cnt[product] + 1, prod_rev[product] + rev
      prod_price[product] = prod_price[product] + price
      reg_prod_rev[cell] = reg_prod_rev[cell] + rev
    end
  end
end

for b = 0, BATCHES - 1 do
  write_orders(b * ROWS_PB)
  read_orders()
end

-- ---- fit y = w*x + b (w in Q16) by gradient descent on per-product aggregates ----
local function div(a, b) -- rounded toward zero
  local q = a / b
  return q >= 0 and floor(q) or -floor(-q)
end
local function mean(sum, product)
  if prod_cnt[product] == 0 then return 0 end
  return floor(floor(sum[product] / prod_cnt[product]) / 16)
end

local xs, ys, sold = ints(NPROD), ints(NPROD), 0
for product = 0, NPROD - 1 do
  if prod_cnt[product] > 0 then
    xs[sold], ys[sold] = mean(prod_price, product), mean(prod_rev, product)
    sold = sold + 1
  end
end
local slope, bias = 0, 0
local function predict(x) return div(slope * x, 65536) + bias end
for _ = 1, ITERS do
  local gw, gb = 0, 0
  for i = 0, sold - 1 do
    local err = predict(xs[i]) - ys[i]
    gw = gw + err * xs[i]
    gb = gb + err
  end
  slope = slope - div(gw * 65536, sold * 8000)
  bias = bias - div(gb, sold * 4)
end
local loss = 0
for i = 0, sold - 1 do loss = loss + (predict(xs[i]) - ys[i]) ^ 2 end
local forecast = ints(NPROD)
for product = 0, NPROD - 1 do forecast[product] = math.max(predict(mean(prod_price, product)), 0) * 16 end

-- ---- merkle root over the region x tier group table ----
local level = ints(8 * NGRP)
for g = 0, NGRP - 1 do
  local leaf = ints(8)
  leaf[1], leaf[3], leaf[5], leaf[7] = bswap(g), bswap(grp_cnt[g]), bswap(grp_qty[g]), bswap(grp_rev[g])
  sha256(ffi.cast("uint8_t *", leaf), 32, level + 8 * g)
end
local width = NGRP / 2
while width >= 1 do
  for i = 0, width - 1 do sha256(ffi.cast("uint8_t *", level + 16 * i), 64, level + 8 * i) end
  width = width / 2
end
local root_hex = ""
for i = 0, 7 do root_hex = root_hex .. tohex(bswap(level[i])) end

-- ---- client tokens ----
local tokens = {}
for k = 0, NCLIENT - 1 do
  local key, digest = "key-" .. k, ints(8)
  sha256(ffi.cast("const uint8_t *", key), #key, digest)
  tokens[k] = tohex(bswap(digest[0])) .. tohex(bswap(digest[1]))
end

-- ---- serve ----
local REQUEST = "GET /v1/product/%d?region=%d HTTP/1.1\r\nHost: lake\r\nX-Client: %d\r\n" ..
  "Authorization: Bearer %s\r\n\r\n"
local ORDERS = '{"product":%d,"region":%d,"orders":%d,"revenue":%d,"region_revenue":%d,"forecast":%d,"root":"%s"}'
local function make_request()
  local k, product, region = draw(NCLIENT), draw(60), draw(NREG)
  local bad, at = draw(100), draw(16)
  local token = tokens[k]
  if bad < 8 then token = token:sub(1, at) .. "z" .. token:sub(at + 2) end
  return REQUEST:format(product, region, k, token)
end

-- The number whose digits start at `p` of a string, and the place behind it; -1 when there are none.
local function digits(s, p)
  local from, v, c = p, 0, byte(s, p)
  while c and c >= 48 and c <= 57 do
    v = v * 10 + c - 48
    p = p + 1
    c = byte(s, p)
  end
  return p > from and v or -1, p
end

-- The status and the body of the answer
local function handle(req)
  if req:sub(1, 16) == "GET /v1/product/" then
    local product, at = digits(req, 17)
    local region
    region, at = digits(req, at + 8)
    local client, bearer = req:find("X-Client: ", at, true), req:find("Bearer ", at, true)
    if client and bearer then
      local k = digits(req, client + 10)
      if k < 0 or k >= NCLIENT or req:sub(bearer + 7, bearer + 22) ~= tokens[k] then
        return 401, '{"error":"unauthorized"}'
      end
      if product < 0 or product >= NPROD or region < 0 or region >= NREG or prod_cnt[product] == 0 then
        return 404, '{"error":"not found"}'
      end
      return 200, ORDERS:format(product, region, prod_cnt[product], prod_rev[product],
        reg_prod_rev[region * NPROD + product], forecast[product], root_hex)
    end
  end
  return 400, '{"error":"bad request"}'
end

local REASON = { [200] = "200 OK", [400] = "400 Bad Request", [401] = "401 Unauthorized", [404] = "404 Not Found" }
local served = { [200] = 0, [400] = 0, [401] = 0, [404] = 0 }
local total_bytes, resp_cs = 0, 0
for _ = 1, NREQ do
  local status, body = handle(make_request())
  served[status] = served[status] + 1
  text:reset():put("HTTP/1.1 ", REASON[status], "\r\nContent-Length: ", #body, "\r\n\r\n", body)
  total_bytes = total_bytes + #text
  resp_cs = (resp_cs * 131 + crc32(text:ref())) % MOD
end

-- ---- checksum ----
local cs = 0
local function fold(...)
  for _, v in ipairs({ ... }) do cs = (cs * 131 + v) % MOD end
end
fold(ncust, rows, null_cust, bad_qty, valid)
for g = 0, NGRP - 1 do fold(grp_cnt[g], grp_qty[g], grp_rev[g]) end
for product = 0, NPROD - 1 do fold(prod_cnt[product], prod_rev[product]) end
fold(slope, bias, loss)
fold(byte(ffi.string(level, 32), 1, 32))
fold(served[200], served[401], served[404], total_bytes, resp_cs)
print(string.format("CHECKSUM=%d", cs))
