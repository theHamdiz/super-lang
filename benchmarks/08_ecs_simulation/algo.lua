-- 08_ecs — 2000 entities × 20 ticks, spatial grid neighbor queries
local ffi = require("ffi")
local bit = require("bit")
local floor, min, max = math.floor, math.min, math.max

local N, TICKS, CELL, GRID = 2000, 20, 10, 64
-- The grid has a border of empty cells, so that every cell has eight neighbours.
local WIDE = GRID + 2
local rng = 15482888LL

local function next_u()
  rng = bit.band(rng * 1103515245LL + 12345LL, 0x7fffffffLL)
  return tonumber(rng)
end
local function next_f() return next_u() / 2147483648.0 end

local Numbers, Ids = ffi.typeof("double[?]"), ffi.typeof("int32_t[?]")
local px, py, vx, vy = Numbers(N), Numbers(N), Numbers(N), Numbers(N)
local hp, cells, nxt, heads = Ids(N), Ids(N), Ids(N), Ids(WIDE * WIDE)

local function cell_of(p) return min(max(floor(p / CELL), 0), GRID - 1) + 1 end

for i = 0, N - 1 do
  px[i] = next_f() * 600.0
  py[i] = next_f() * 600.0
  vx[i] = (next_f() - 0.5) * 2.0
  vy[i] = (next_f() - 0.5) * 2.0
  hp[i] = 10 + next_u() % 20
end

for _ = 1, TICKS do
  ffi.fill(heads, ffi.sizeof(heads), -1)
  for i = 0, N - 1 do
    local x, y = px[i] + vx[i], py[i] + vy[i]
    px[i], py[i] = x, y
    if x < 0 or x > 600 then vx[i] = -vx[i] end
    if y < 0 or y > 600 then vy[i] = -vy[i] end
    local cell = cell_of(y) * WIDE + cell_of(x)
    cells[i] = cell
    nxt[i] = heads[cell]
    heads[cell] = i
  end
  for i = 0, N - 1 do
    -- An entity finds itself too.
    local x, y, cell, hits = px[i], py[i], cells[i], -1
    for row = cell - WIDE - 1, cell + WIDE - 1, WIDE do
      for near = row, row + 2 do
        local id = heads[near]
        while id >= 0 do
          local dx, dy = x - px[id], y - py[id]
          if dx * dx + dy * dy < 4.0 then hits = hits + 1 end
          id = nxt[id]
        end
      end
    end
    if hits > 3 then hp[i] = hp[i] - 1 end
  end
end

local cs = 0
for i = 0, N - 1 do cs = cs + hp[i] + floor(px[i] * 10.0) + floor(py[i] * 10.0) end
print(string.format("CHECKSUM=%d", cs))
