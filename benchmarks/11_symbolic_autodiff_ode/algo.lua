-- 11_symbolic_autodiff_ode — 20k random expressions: simplify + forward dual AD,
-- then dual-RK4 sensitivities of a stiff-ish ODE
local band = require("bit").band
local ffi = require("ffi")
local floor, sin, cos, abs = math.floor, math.sin, math.cos, math.abs
local OP_CONST, OP_VAR, OP_ADD, OP_SUB, OP_MUL, OP_NEG, OP_SIN = 0, 1, 2, 3, 4, 5, 6
local EXPRS, POINTS, TRAJ, STEPS, MAXN = 20000, 7, 1024, 1000, 64
local LEAF = {[0] = 0.0, 1.0, 2.0, 0.5, -1.0}

local rng = 20240611LL
local function lcg()
  rng = band(rng * 1103515245LL + 12345LL, 0x7fffffffLL)
  return tonumber(rng)
end

ffi.cdef("typedef struct { int32_t cnt; uint8_t op[64], a[64], b[64]; double cv[64]; } Tree;")

local function push(s, kind, a, b, c)
  local n = s.cnt
  s.cnt = n + 1
  s.op[n], s.a[n], s.b[n], s.cv[n] = kind, a, b, c
  return n
end

local KINDS = {[0] = OP_ADD, OP_ADD, OP_ADD, OP_ADD, OP_SUB, OP_MUL, OP_MUL, OP_MUL, OP_NEG, OP_SIN}

local function gen(t, depth)
  local k = floor(lcg() / 256) % 10
  if k < 2 or depth == 0 then
    local m = floor(lcg() / 256) % 8
    if m < 3 then return push(t, OP_VAR, 0, 0, 0.0) end
    return push(t, OP_CONST, 0, 0, LEAF[m - 3])
  end
  local a = gen(t, depth - 1)
  local b = k < 8 and gen(t, depth - 1) or 0
  return push(t, KINDS[k], a, b, 0.0)
end

local function is_const(s, i, c) return s.op[i] == OP_CONST and s.cv[i] == c end

local function simp_node(s, kind, cv, l, r)
  local sop, scv = s.op, s.cv
  if kind == OP_CONST then return push(s, OP_CONST, 0, 0, cv) end
  if kind == OP_VAR then return push(s, OP_VAR, 0, 0, 0.0) end
  if kind == OP_ADD then
    if is_const(s, l, 0.0) then return r end
    if is_const(s, r, 0.0) then return l end
    if sop[l] == OP_CONST and sop[r] == OP_CONST then return push(s, OP_CONST, 0, 0, scv[l] + scv[r]) end
    return push(s, OP_ADD, l, r, 0.0)
  elseif kind == OP_SUB then
    if is_const(s, r, 0.0) then return l end
    if sop[l] == OP_CONST and sop[r] == OP_CONST then return push(s, OP_CONST, 0, 0, scv[l] - scv[r]) end
    if l == r then return push(s, OP_CONST, 0, 0, 0.0) end
    return push(s, OP_SUB, l, r, 0.0)
  elseif kind == OP_MUL then
    if is_const(s, l, 0.0) or is_const(s, r, 0.0) then return push(s, OP_CONST, 0, 0, 0.0) end
    if is_const(s, l, 1.0) then return r end
    if is_const(s, r, 1.0) then return l end
    if sop[l] == OP_CONST and sop[r] == OP_CONST then return push(s, OP_CONST, 0, 0, scv[l] * scv[r]) end
    return push(s, OP_MUL, l, r, 0.0)
  elseif kind == OP_NEG then
    if sop[l] == OP_CONST then return push(s, OP_CONST, 0, 0, -scv[l]) end
    if sop[l] == OP_NEG then return s.a[l] end
    return push(s, OP_NEG, l, 0, 0.0)
  end
  if is_const(s, l, 0.0) then return push(s, OP_CONST, 0, 0, 0.0) end
  return push(s, OP_SIN, l, 0, 0.0)
end

local function simplify(t, s, rep)
  s.cnt = 0
  local op, a, b, cv = t.op, t.a, t.b, t.cv
  for i = 0, t.cnt - 1 do
    rep[i] = simp_node(s, op[i], cv[i], rep[a[i]], rep[b[i]])
  end
end

-- Value and derivative of every node at all the points; those of one node stand side by side.
local function eval_duals(t, ev, ed)
  for i = 0, t.cnt - 1 do
    local k, at = t.op[i], i * POINTS
    local a, b, last = t.a[i] * POINTS - at, t.b[i] * POINTS - at, at + POINTS - 1
    if k == OP_CONST then
      local c = t.cv[i]
      for j = at, last do ev[j], ed[j] = c, 0.0 end
    elseif k == OP_VAR then
      for j = at, last do ev[j], ed[j] = (j - at - 3) / 4.0, 1.0 end
    elseif k == OP_ADD then
      for j = at, last do ev[j], ed[j] = ev[j + a] + ev[j + b], ed[j + a] + ed[j + b] end
    elseif k == OP_SUB then
      for j = at, last do ev[j], ed[j] = ev[j + a] - ev[j + b], ed[j + a] - ed[j + b] end
    elseif k == OP_MUL then
      for j = at, last do
        local u, v = ev[j + a], ev[j + b]
        ev[j], ed[j] = u * v, u * ed[j + b] + ed[j + a] * v
      end
    elseif k == OP_NEG then
      for j = at, last do ev[j], ed[j] = -ev[j + a], -ed[j + a] end
    else
      for j = at, last do
        local u = ev[j + a]
        ev[j], ed[j] = sin(u), cos(u) * ed[j + a]
      end
    end
  end
end

-- One step of all trajectories of y' = -lam (y - sin t) + cos(t) / 2: they share the time, and so the forcing.
local function rk4_step(t, h, yv, yd)
  local hh, h6 = 0.5 * h, h / 6.0
  local s1, s2, s4 = sin(t), sin(t + hh), sin(t + h)
  local c1, c2, c4 = 0.5 * cos(t), 0.5 * cos(t + hh), 0.5 * cos(t + h)
  for j = 0, TRAJ - 1 do
    local lam, v, d = 10.0 + j * 0.25, yv[j], yd[j]
    local v1 = v - s1
    local k1v, k1d = c1 - lam * v1, -(lam * d + v1)
    local v2 = v + k1v * hh - s2
    local k2v, k2d = c2 - lam * v2, -(lam * (d + k1d * hh) + v2)
    local v3 = v + k2v * hh - s2
    local k3v, k3d = c2 - lam * v3, -(lam * (d + k2d * hh) + v3)
    local v4 = v + k3v * h - s4
    local k4v, k4d = c4 - lam * v4, -(lam * (d + k3d * h) + v4)
    yv[j] = v + (k1v + k2v * 2.0 + k3v * 2.0 + k4v) * h6
    yd[j] = d + (k1d + k2d * 2.0 + k3d * 2.0 + k4d) * h6
  end
end

local function differs(a, b) return abs(a - b) > 0.000000001 * (1.0 + abs(a)) end

local t, s, rep = ffi.new("Tree"), ffi.new("Tree"), ffi.new("uint8_t[?]", MAXN)
local ev, ed = ffi.new("double[?]", MAXN * POINTS), ffi.new("double[?]", MAXN * POINTS)
local sev, sed = ffi.new("double[?]", MAXN * POINTS), ffi.new("double[?]", MAXN * POINTS)
local orig_nodes, simp_nodes, mismatch, acc_v, acc_d = 0, 0, 0, 0.0, 0.0
for _ = 1, EXPRS do
  t.cnt = 0
  gen(t, 4)
  simplify(t, s, rep)
  orig_nodes = orig_nodes + t.cnt
  simp_nodes = simp_nodes + s.cnt
  eval_duals(t, ev, ed)
  eval_duals(s, sev, sed)
  local root, simple = (t.cnt - 1) * POINTS, rep[t.cnt - 1] * POINTS
  for p = 0, POINTS - 1 do
    local vs, ds = sev[simple + p], sed[simple + p]
    if differs(ev[root + p], vs) then mismatch = mismatch + 1 end
    if differs(ed[root + p], ds) then mismatch = mismatch + 1 end
    acc_v, acc_d = acc_v + vs, acc_d + ds
  end
end

local yv, yd = ffi.new("double[?]", TRAJ), ffi.new("double[?]", TRAJ)
for j = 0, TRAJ - 1 do yv[j] = 1.0 end
for k = 0, STEPS - 1 do rk4_step(k * 0.002, 0.002, yv, yd) end
local sum_y, sum_dy = 0.0, 0.0
for j = 0, TRAJ - 1 do sum_y, sum_dy = sum_y + yv[j], sum_dy + yd[j] end

local q = floor(acc_v * 10000.0)
local qd = floor(acc_d * 10000.0)
local y1 = floor(sum_y * 1000000.0)
local y2 = floor(sum_dy * 1000000000.0)
local cs = orig_nodes + simp_nodes * 7 + mismatch * 13 + q * 3 + qd * 5 + y1 * 11 + y2 * 17
print(string.format("CHECKSUM=%d", cs))
