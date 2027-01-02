-- 13_polars_data_pipeline - 64k orders: filter -> inner join -> group_by aggregates -> rolling-mean window (LuaJIT)
local ffi = require("ffi")
local bit = require("bit")
local band, rshift, floor, max = bit.band, bit.rshift, math.floor, math.max
local ROWS, CUSTOMERS, KNOWN, REGIONS, WINDOW = 64000, 2000, 1800, 16, 8

local rng = 130013LL
local function draw(m)
  rng = band(rng * 1103515245LL + 12345LL, 0x7fffffffLL)
  return rshift(tonumber(rng), 8) % m
end

-- The columns, each as narrow as its values allow; a float holds every multiple of 1/4 here exactly.
local cust, qty = ffi.new("uint16_t[?]", ROWS), ffi.new("uint8_t[?]", ROWS)
local amtq, amt = ffi.new("uint16_t[?]", ROWS), ffi.new("float[?]", ROWS)
for i = 0, ROWS - 1 do
  cust[i] = draw(CUSTOMERS)
  local q = 1 + draw(9)
  local p = q * draw(400)
  qty[i], amtq[i], amt[i] = q, p, p * 0.25
end
-- dimension table: direct-address hash on customer id
local region_of = ffi.new("int8_t[?]", CUSTOMERS, -1)
for c = 0, KNOWN - 1 do region_of[c] = draw(REGIONS) end

local big, joined, roll_sum, roll_cnt = 0, 0, 0, 0
local groups = ffi.new("struct { double tot, n, mx, sum_amt; }[?]", REGIONS)
local ring = ffi.new("double[?]", REGIONS * WINDOW)
for i = 0, ROWS - 1 do
  if amt[i] >= 20.0 and qty[i] > 1 then
    big = big + 1
    local r = region_of[cust[i]]
    if r >= 0 then
      joined = joined + 1
      groups[r].tot = groups[r].tot + amtq[i]
      groups[r].sum_amt = groups[r].sum_amt + amt[i]
      groups[r].mx = max(groups[r].mx, amtq[i])
      local first, n = r * WINDOW, groups[r].n
      ring[first + n % WINDOW] = amt[i]
      groups[r].n = n + 1
      if n + 1 >= WINDOW then
        local s = 0.0
        for k = first, first + WINDOW - 1 do s = s + ring[k] end
        roll_sum = roll_sum + floor(s / WINDOW * 1024.0)
        roll_cnt = roll_cnt + 1
      end
    end
  end
end

local cs = big + joined * 3 + roll_sum + 5 * roll_cnt
for r = 0, REGIONS - 1 do
  local g = groups[r]
  if g.n > 0 then
    local avg = g.sum_amt / g.n
    cs = cs + (r + 1) * (g.tot + 7 * g.n + floor(avg * 1024.0) + 13 * g.mx)
  end
end
print(string.format("CHECKSUM=%d", cs))
