-- 12_sparse_fem_fft - 128x128 reaction-Poisson CSR, Jacobi-PCG x20, 2D FFT low-pass bank (LuaJIT)
local ffi = require("ffi")
local floor, sqrt, cos, sin, pi, min = math.floor, math.sqrt, math.cos, math.sin, math.pi, math.min
local G, N, ITERS = 128, 16384, 20

-- Every matrix entry is a multiple of 1/4, so a float holds it exactly; a column number fits 16 bits.
local Vector = ffi.typeof("double[$]", N)
local indptr, indices = ffi.new("int32_t[?]", N + 1), ffi.new("uint16_t[?]", 5 * N)
local values, diag = ffi.new("float[?]", 5 * N), ffi.new("float[?]", N)

local function build_system()
  local nz = 0
  local function entry(col, v)
    indices[nz], values[nz] = col, v
    nz = nz + 1
  end
  for i = 0, N - 1 do
    local col = i % G
    diag[i] = 4.0 + ((i * 37) % 11) * 0.25
    if i >= G then entry(i - G, -1.0) end
    if col > 0 then entry(i - 1, -1.0) end
    entry(i, diag[i])
    if col < G - 1 then entry(i + 1, -1.0) end
    if i < N - G then entry(i + G, -1.0) end
    indptr[i + 1] = nz
  end
end

local function matvec(x, out)
  local k = 0
  for r = 0, N - 1 do
    local s, stop = 0.0, indptr[r + 1]
    while k < stop do
      s = s + values[k] * x[indices[k]]
      k = k + 1
    end
    out[r] = s
  end
end

-- Sums in four parts, so that the additions do not wait for each other.
local function dot(a, b)
  local s0, s1, s2, s3 = 0.0, 0.0, 0.0, 0.0
  for i = 0, N - 1, 4 do
    s0 = s0 + a[i] * b[i]
    s1 = s1 + a[i + 1] * b[i + 1]
    s2 = s2 + a[i + 2] * b[i + 2]
    s3 = s3 + a[i + 3] * b[i + 3]
  end
  return s0 + s1 + (s2 + s3)
end

-- Solves A x = r from x = 0; r becomes the residual. `ap` holds A p, then the preconditioned residual z.
local function pcg(x, r, p, ap)
  for i = 0, N - 1 do
    ap[i] = r[i] / diag[i]
    p[i] = ap[i]
  end
  local rz = dot(r, ap)
  for _ = 1, ITERS do
    matvec(p, ap)
    local alpha = rz / dot(p, ap)
    for i = 0, N - 1 do
      x[i] = x[i] + alpha * p[i]
      local rest = r[i] - alpha * ap[i]
      r[i] = rest
      ap[i] = rest / diag[i]
    end
    local rz_new = dot(r, ap)
    local beta = rz_new / rz
    for i = 0, N - 1 do p[i] = ap[i] + beta * p[i] end
    rz = rz_new
  end
  return dot(r, r)
end

local BITREV = { [0] = 0 }
for i = 1, G - 1 do BITREV[i] = floor(BITREV[floor(i / 2)] / 2) + i % 2 * G / 2 end

-- Two levels of the radix-2 FFT at once on four whole lines, `half` numbers apart, the first one at `a`:
-- the turn of the first level is (ur, ui), that of the second (wr, wi), and a quarter turn more.
local function butterflies(re, im, a, half, ur, ui, wr, wi)
  for a = a, a + G - 1 do
    local b, c, d = a + half, a + 2 * half, a + 3 * half
    local br, bi = re[b] * ur - im[b] * ui, re[b] * ui + im[b] * ur
    local dr, di = re[d] * ur - im[d] * ui, re[d] * ui + im[d] * ur
    local er, ei, fr, fi = re[a] + br, im[a] + bi, re[a] - br, im[a] - bi
    local gr, gi, hr, hi = re[c] + dr, im[c] + di, re[c] - dr, im[c] - di
    local tr, ti = gr * wr - gi * wi, gr * wi + gi * wr
    local sr, si = hr * wi + hi * wr, hi * wi - hr * wr
    re[a], im[a] = er + tr, ei + ti
    re[b], im[b] = fr + sr, fi + si
    re[c], im[c] = er - tr, ei - ti
    re[d], im[d] = fr - sr, fi - si
  end
end

-- Transforms every line of a square and turns the square over: the lines of the result are the columns.
local function fft_lines(re, im, out_re, out_im)
  for i = 0, G - 1, 2 do
    local from, to = BITREV[i], i * G
    for j = 0, N - 1, G do
      local k = j + from
      local ar, ai, br, bi = re[k], im[k], re[k + G / 2], im[k + G / 2]
      out_re[to], out_im[to] = ar + br, ai + bi -- the first level, where nothing is turned
      out_re[to + G], out_im[to + G] = ar - br, ai - bi
      to = to + 1
    end
  end
  local half = 2
  while half < G do
    for k = 0, half - 1 do
      local u = -pi * k / half
      local ur, ui, wr, wi = cos(u), sin(u), cos(u / 2), sin(u / 2)
      for a = k, G - 1, 4 * half do butterflies(out_re, out_im, a * G, half * G, ur, ui, wr, wi) end
    end
    half = half * 4
  end
end

local x, r, p, ap = Vector(), Vector(), Vector(), Vector()
for i = 0, N - 1 do r[i] = ((i * 7 + floor(i / G) * 13) % 17 - 8) / 8.0 end
build_system()
local res = sqrt(pcg(x, r, p, ap))
local norm = sqrt(dot(x, x))

-- The solver is done: its vectors take the spectrum of x, and the parts of every filtered copy.
ffi.fill(r, ffi.sizeof(r))
fft_lines(x, r, p, ap)
fft_lines(p, ap, x, r)
local tre, tim = Vector(), Vector()
local energy, corner = 0.0, 0.0
for _, cut in ipairs({ 64, 256, 1024 }) do
  for k = 0, N - 1 do
    local ky, kx = floor(k / G), k % G
    local fy, fx = min(ky, G - ky), min(kx, G - kx)
    local scale = fx * fx + fy * fy > cut and 0.0 or 1.0 / N
    p[k], ap[k] = x[k] * scale, r[k] * scale
  end
  -- With the parts exchanged it is the inverse transform.
  fft_lines(ap, p, tim, tre)
  fft_lines(tim, tre, ap, p)
  energy = energy + dot(p, p)
  corner = corner + p[0] + p[N / 2 + G / 2] + p[N - 1]
end

local cs = floor(norm * 1000000.0) + floor(energy * 1000.0) + floor(corner * 1000000.0) + floor(res * 1000000000.0)
print(string.format("CHECKSUM=%d", cs))
