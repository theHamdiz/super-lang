-- 01_nbody — 64 bodies × 500 steps, soft gravity, SoA
local ffi = require("ffi")
local bit = require("bit")
local floor, sqrt = math.floor, math.sqrt

local N, STEPS, DT, SOFT = 64, 500, 0.001, 0.01
local rng = 12648430LL

local function next_f()
  rng = bit.band(rng * 1103515245LL + 12345LL, 0x7fffffffLL)
  return tonumber(rng) / 2147483648.0
end

local bodies = ffi.typeof("double[$]", N)
local x, y, vx, vy, m = bodies(), bodies(), bodies(), bodies(), bodies()
for i = 0, N - 1 do
  x[i] = next_f() * 2.0 - 1.0
  y[i] = next_f() * 2.0 - 1.0
  vx[i] = (next_f() - 0.5) * 0.01
  vy[i] = (next_f() - 0.5) * 0.01
  m[i] = 0.5 + next_f()
end

for _ = 1, STEPS do
  for i = 0, N - 1 do
    local xi, yi, ax, ay = x[i], y[i], 0.0, 0.0
    -- For j = i both differences are 0 and nothing is added.
    for j = 0, N - 1 do
      local dx, dy = x[j] - xi, y[j] - yi
      local d2 = dx * dx + dy * dy + SOFT
      local f = m[j] / (d2 * sqrt(d2))
      ax = ax + dx * f
      ay = ay + dy * f
    end
    vx[i] = vx[i] + ax * DT
    vy[i] = vy[i] + ay * DT
  end
  for i = 0, N - 1 do
    x[i] = x[i] + vx[i] * DT
    y[i] = y[i] + vy[i] * DT
  end
end

local cs = 0
for i = 0, N - 1 do
  cs = cs + floor(x[i] * 1000.0) + floor(y[i] * 1000.0) + floor(vx[i] * 1e6)
end
print(string.format("CHECKSUM=%d", cs))
