-- 15_physics2d_broadphase_solver - 6k circles/boxes: uniform spatial-hash broadphase,
-- circle/box manifolds, sequential-impulse solver (4 iterations x 10 steps) (LuaJIT)
-- Mirrors std.game.physics2d (grid build, candidate order, narrowphase, resolve).
local bit = require("bit")
local ffi = require("ffi")
local bxor, band, bor, lshift, rshift = bit.bxor, bit.band, bit.bor, bit.lshift, bit.rshift
local floor, sqrt, abs, max, min = math.floor, math.sqrt, math.abs, math.max, math.min

local COLS, ROWS = 100, 60
local N_DYN = COLS * ROWS
local FLOOR_TILES, WALL_TILES = 62, 40
local N = FLOOR_TILES + 2 * WALL_TILES + N_DYN
local STEPS, ITERS = 10, 4
local MOD = 1000000007
local E, MU = 0.2, sqrt(0.4 * 0.4) -- the same for every pair of bodies

local rng = 150015LL
local function draw(m)
  rng = band(rng * 1103515245LL + 12345LL, 0x7fffffffLL)
  return rshift(tonumber(rng), 8) % m
end

-- For a circle both half sizes are the radius.
ffi.cdef("typedef struct { double x, y, vx, vy, im, hw, hh, box; } Body;")
local bodies = ffi.new("Body[?]", N)
local n = 0

local function add(x, y, vx, vy, mass, hw, hh, box)
  bodies[n] = { x, y, vx, vy, mass <= 0.0 and 0.0 or 1.0 / mass, hw, hh, box }
  n = n + 1
end

local function sign(v) return v < 0.0 and -1.0 or 1.0 end
local function clamp(v, lo, hi) return min(max(v, lo), hi) end

-- The last contact that was found: a normal from a to b and a depth.
local contact = ffi.new("struct { double nx, ny, depth; }")
local function touch(nx, ny, depth)
  contact.nx, contact.ny, contact.depth = nx, ny, depth
  return true
end

local function collide(a, b)
  local dx, dy = bodies[b].x - bodies[a].x, bodies[b].y - bodies[a].y
  local ox, oy = bodies[a].hw + bodies[b].hw - abs(dx), bodies[a].hh + bodies[b].hh - abs(dy)
  if ox <= 0.0 or oy <= 0.0 or bodies[a].im + bodies[b].im == 0.0 then return false end
  local boxes = bodies[a].box + bodies[b].box
  if boxes == 0.0 then
    local rr, d2 = bodies[a].hw + bodies[b].hw, dx * dx + dy * dy
    if d2 >= rr * rr then return false end
    if d2 == 0.0 then return touch(1.0, 0.0, rr) end
    local d = sqrt(d2)
    return touch(dx / d, dy / d, rr - d)
  end
  if boxes == 2.0 then
    if ox < oy then return touch(sign(dx), 0.0, ox) end
    return touch(0.0, sign(dy), oy)
  end
  local box, circle = a, b
  if bodies[a].box == 0.0 then box, circle = b, a end
  -- How far the middle of the circle is outside of the box.
  local r, px, py = bodies[circle].hw, abs(dx) - bodies[box].hw, abs(dy) - bodies[box].hh
  local fx, fy = max(px, 0.0), max(py, 0.0)
  local d2 = fx * fx + fy * fy
  if d2 > 0.0 then
    if d2 >= r * r then return false end
    local d = sqrt(d2)
    return touch(sign(dx) * fx / d, sign(dy) * fy / d, r - d)
  end
  if px > py then return touch(sign(dx), 0.0, r - px) end
  return touch(0.0, sign(dy), r - py)
end

local function resolve(a, b)
  local nx, ny = contact.nx, contact.ny
  local ia, ib = bodies[a].im, bodies[b].im
  local isum = ia + ib
  local rvx, rvy = bodies[b].vx - bodies[a].vx, bodies[b].vy - bodies[a].vy
  local vn = rvx * nx + rvy * ny
  if vn < 0.0 then
    local j = -(1.0 + E) * vn / isum
    local tx, ty = rvx - vn * nx, rvy - vn * ny
    local tl = sqrt(tx * tx + ty * ty)
    bodies[a].vx = bodies[a].vx - j * ia * nx
    bodies[a].vy = bodies[a].vy - j * ia * ny
    bodies[b].vx = bodies[b].vx + j * ib * nx
    bodies[b].vy = bodies[b].vy + j * ib * ny
    if tl > 0.000001 then
      tx, ty = tx / tl, ty / tl
      local jt = clamp(-(rvx * tx + rvy * ty) / isum, -MU * j, MU * j)
      bodies[a].vx = bodies[a].vx - jt * ia * tx
      bodies[a].vy = bodies[a].vy - jt * ia * ty
      bodies[b].vx = bodies[b].vx + jt * ib * tx
      bodies[b].vy = bodies[b].vy + jt * ib * ty
    end
  end
  local corr = max(contact.depth - 0.01, 0.0) / isum * 0.8
  bodies[a].x = bodies[a].x - corr * ia * nx
  bodies[a].y = bodies[a].y - corr * ia * ny
  bodies[b].x = bodies[b].x + corr * ib * nx
  bodies[b].y = bodies[b].y + corr * ib * ny
end

local size = 16
while size < N * 2 do size = size * 2 end
ffi.cdef("typedef struct { int32_t next, cell, body; } Entry;")
local heads = ffi.new("int32_t[?]", size) -- the newest entry of every bucket
local capacity = 40000
local entries = ffi.new("Entry[?]", capacity)
local mark = ffi.new("int32_t[?]", N)
local cands = ffi.new("int32_t[?]", N)

local function bucket(cx, cy) return band(bxor(cx * 73856093, cy * 19349663), size - 1) end
local function key_of(cx, cy) return bor(lshift(cx, 16), band(cy, 0xffff)) end

local function build(pad, inv)
  ffi.fill(heads, ffi.sizeof(heads), 0xff)
  local len = 0
  for i = 0, N - 1 do
    local b = bodies[i]
    local cx0, cx1 = floor((b.x - b.hw - pad) * inv), floor((b.x + b.hw + pad) * inv)
    local cy0, cy1 = floor((b.y - b.hh - pad) * inv), floor((b.y + b.hh + pad) * inv)
    if len + (cx1 - cx0 + 1) * (cy1 - cy0 + 1) > capacity then
      local old = entries
      capacity = 2 * capacity + (cx1 - cx0 + 1) * (cy1 - cy0 + 1)
      entries = ffi.new("Entry[?]", capacity)
      ffi.copy(entries, old, len * ffi.sizeof("Entry"))
    end
    for cy = cy0, cy1 do
      for cx = cx0, cx1 do
        local slot = bucket(cx, cy)
        entries[len].next, entries[len].cell, entries[len].body = heads[slot], key_of(cx, cy), i
        heads[slot] = len
        len = len + 1
      end
    end
  end
end

-- Lists the bodies after i in the cells of body i, each once and in order; returns their number.
local function candidates(i, pad, inv)
  local b, count = bodies[i], 0
  local cx0, cx1 = floor((b.x - b.hw - pad) * inv), floor((b.x + b.hw + pad) * inv)
  local cy0, cy1 = floor((b.y - b.hh - pad) * inv), floor((b.y + b.hh + pad) * inv)
  for cy = cy0, cy1 do
    for cx = cx0, cx1 do
      local key, e = key_of(cx, cy), heads[bucket(cx, cy)]
      -- The bodies of a bucket come from the last to the first: those after i stand in front.
      while e >= 0 do
        local j = entries[e].body
        if j <= i then break end
        if entries[e].cell == key and mark[j] ~= i + 1 then
          mark[j] = i + 1
          -- Put in order at once: the lists are short.
          local at = count
          while at > 0 and cands[at - 1] > j do
            cands[at] = cands[at - 1]
            at = at - 1
          end
          cands[at] = j
          count = count + 1
        end
        e = entries[e].next
      end
    end
  end
  return count
end

local function solve_grid()
  local sum, big = 0.0, 0.0
  for i = 0, N - 1 do
    local e = max(bodies[i].hw, bodies[i].hh)
    sum, big = sum + e, max(big, e)
  end
  local cell = max(2.0 * sum / N, big / 8.0)
  if cell < 0.000001 then cell = 1.0 end
  local inv = 1.0 / cell
  build(cell * 0.1, inv)
  ffi.fill(mark, ffi.sizeof(mark))
  local last = 0
  for i = 0, N - 1 do
    for k = 0, candidates(i, 0.1 / inv, inv) - 1 do
      if collide(i, cands[k]) then
        resolve(i, cands[k])
        last = last + 1
      end
    end
  end
  return last
end

for k = 0, FLOOR_TILES - 1 do add(1.0 + 2.0 * k, -1.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1) end
for k = 0, WALL_TILES - 1 do add(-1.0, 1.0 + 2.0 * k, 0.0, 0.0, 0.0, 1.0, 1.0, 1) end
for k = 0, WALL_TILES - 1 do add(122.0, 1.0 + 2.0 * k, 0.0, 0.0, 0.0, 1.0, 1.0, 1) end
for i = 0, N_DYN - 1 do
  local col, row = i % COLS, floor(i / COLS)
  local kind = draw(3)
  local sw = 0.35 + draw(400001) * 0.000001
  local sh = 0.35 + draw(400001) * 0.000001
  local mass = 1.0 + draw(4)
  local jx = (draw(600001) - 300000) * 0.000001
  local jy = (draw(600001) - 300000) * 0.000001
  local vx = (draw(8000001) - 4000000) * 0.000001
  local vy = (draw(8000001) - 4000000) * 0.000001
  local x = 0.75 + col * 1.2 + jx
  local y = 1.75 + row * 1.2 + jy
  if kind == 0 then add(x, y, vx, vy, mass, sw, sh, 1) else add(x, y, vx, vy, mass, sw, sw, 0) end
end

local cs = 0
local dt = 1.0 / 60.0
for s = 0, STEPS - 1 do
  for i = 0, N - 1 do
    local b = bodies[i]
    if b.im > 0.0 then
      b.vy = b.vy + -9.81 * dt
      b.x = b.x + b.vx * dt
      b.y = b.y + b.vy * dt
    end
  end
  local last = 0
  for _ = 1, ITERS do last = solve_grid() end
  cs = cs + last * (s + 1)
end

local h, ke = 0, 0.0
local function mix(v) h = (h * 131 + floor(v * 1000.0) % MOD) % MOD end
for i = 0, N - 1 do
  local b = bodies[i]
  mix(b.x)
  mix(b.y)
  mix(b.vx)
  mix(b.vy)
  if b.im > 0.0 then ke = ke + 0.5 * (b.vx * b.vx + b.vy * b.vy) / b.im end
end
cs = cs + h + floor(ke * 10.0)
print(string.format("CHECKSUM=%d", cs))
