-- 17_ai_tensor_hnsw_search - fixed-point (Q10) transformer blocks (causal attention, softmax,
-- ReLU FFN, RMS norm) on 12 sequences, then brute-force top-10 cosine search over 4096 unit
-- vectors of dim 32 using the pooled embeddings as queries. Integer-only => bit-exact everywhere. (LuaJIT)
local ffi = require("ffi")
local floor, sqrt, max = math.floor, math.sqrt, math.max

local MOD = 1000000007
local BIAS = 2 ^ 40
local D, T, FF, LAYERS, SEQS, NV, K = 32, 16, 64, 2, 12, 4096, 10

-- Numbers that are read far more often than written; a float holds each of them exactly.
local function small(n) return ffi.new("float[?]", n) end
-- doubles hold every value of the products exactly (< 2^53)
local function wide(n) return ffi.new("double[?]", n) end

-- Fills `out` with n numbers from -half to half.
local rng = 17017
local function draw(out, n, half)
  local s = rng
  for i = 0, n - 1 do
    s = s * 48271 % 2147483647
    out[i] = s % (2 * half + 1) - half
  end
  rng = s
  return out
end

-- exp(-f/1024) in Q10 for f in [0,1024] via 6-term Taylor series
local function exp_frac(f)
  local term, sum = 1024, 1024
  for k = 1, 6 do
    term = floor(floor(term * f / 1024) / k)
    sum = sum + (1 - k % 2 * 2) * term
  end
  return max(sum, 0)
end

local E1 = exp_frac(1024)

-- exp(-a/1024) in Q10 for a >= 0
local function exp_q(a)
  local n = floor(a / 1024)
  if n >= 16 then return 0 end
  local r = exp_frac(a % 1024)
  for _ = 1, n do r = floor(r * E1 / 1024) end
  return r
end

-- y = x * w >> 10, four columns of the result at a time
local function matmul(x, w, y, din, dout)
  for t = 0, T - 1 do
    for o = 0, dout - 1, 4 do
      local s0, s1, s2, s3 = 0, 0, 0, 0
      local j = o
      for i = t * din, t * din + din - 1 do
        local v = x[i]
        s0 = s0 + v * w[j]
        s1 = s1 + v * w[j + 1]
        s2 = s2 + v * w[j + 2]
        s3 = s3 + v * w[j + 3]
        j = j + dout
      end
      local to = t * dout + o
      y[to], y[to + 1] = floor(s0 / 1024), floor(s1 / 1024)
      y[to + 2], y[to + 3] = floor(s2 / 1024), floor(s3 / 1024)
    end
  end
  return y
end

-- The product of the vectors of length D at `i` in a and at `j` in b.
local function dot(a, i, b, j)
  local s0, s1, s2, s3 = 0, 0, 0, 0
  for d = 0, D - 1, 4 do
    s0 = s0 + a[i + d] * b[j + d]
    s1 = s1 + a[i + d + 1] * b[j + d + 1]
    s2 = s2 + a[i + d + 2] * b[j + d + 2]
    s3 = s3 + a[i + d + 3] * b[j + d + 3]
  end
  return s0 + s1 + s2 + s3
end

-- Divides the vector of length D at `i` by the root of `square`.
local function scale(a, i, square)
  local inv = floor(1048576 / (floor(sqrt(square)) + 1))
  for d = i, i + D - 1 do a[d] = floor(a[d] * inv / 1024) end
end

local function add_norm(h, o)
  for i = 0, T * D - 1 do h[i] = h[i] + o[i] end
  for t = 0, T * D - 1, D do scale(h, t, floor(dot(h, t, h, t) / D)) end
end

local q, k, v, at, o, f = wide(T * D), wide(T * D), wide(T * D), wide(T * D), wide(T * D), wide(T * FF)
local sc = wide(T)

local function attention()
  for t = 0, T - 1 do
    local top, sum = -2 ^ 60, 0
    for j = 0, t do
      sc[j] = floor(dot(q, t * D, k, j * D) / 8192)
      top = max(top, sc[j])
    end
    for j = 0, t do
      sc[j] = exp_q(top - sc[j])
      sum = sum + sc[j]
    end
    for j = 0, t do sc[j] = floor(sc[j] * 1024 / sum) end
    for d = 0, D - 1 do
      local s = 0
      for j = 0, t do s = s + sc[j] * v[j * D + d] end
      at[t * D + d] = floor(s / 1024)
    end
  end
end

local function block(ly, h)
  matmul(h, ly.wq, q, D, D)
  matmul(h, ly.wk, k, D, D)
  matmul(h, ly.wv, v, D, D)
  attention()
  add_norm(h, matmul(at, ly.wo, o, D, D))
  matmul(h, ly.w1, f, D, FF)
  for i = 0, T * FF - 1 do f[i] = max(f[i], 0) end
  add_norm(h, matmul(f, ly.w2, o, FF, D))
end

local top_s, top_i = wide(K), wide(K)
local function search(query, db)
  ffi.fill(top_i, ffi.sizeof(top_i))
  for j = 0, K - 1 do top_s[j] = -2 ^ 60 end
  for i = 0, NV - 1 do
    local score = dot(query, 0, db, i * D)
    if score > top_s[K - 1] then
      local p = K - 1
      while p > 0 and top_s[p - 1] < score do
        top_s[p], top_i[p] = top_s[p - 1], top_i[p - 1]
        p = p - 1
      end
      top_s[p], top_i[p] = score, i
    end
  end
end

local function weights(din, dout) return draw(small(din * dout), din * dout, 128) end
local layers = {}
for l = 1, LAYERS do
  layers[l] = { wq = weights(D, D), wk = weights(D, D), wv = weights(D, D),
                wo = weights(D, D), w1 = weights(D, FF), w2 = weights(FF, D) }
end
local db = draw(small(NV * D), NV * D, 1024)
for i = 0, NV * D - 1, D do scale(db, i, dot(db, i, db, i)) end
local cs = 0
local function fold(x) cs = (cs * 131 + x + BIAS) % MOD end
local h, query = wide(T * D), wide(D)
for _ = 1, SEQS do
  draw(h, T * D, 1024)
  for l = 1, LAYERS do block(layers[l], h) end
  for d = 0, D - 1 do
    local sum = 0
    for t = 0, T - 1 do sum = sum + h[t * D + d] end
    query[d] = floor(sum / 16)
    fold(query[d])
  end
  scale(query, 0, dot(query, 0, query, 0))
  search(query, db)
  for j = 0, K - 1 do
    fold(top_i[j])
    fold(top_s[j])
  end
end
print(string.format("CHECKSUM=%d", cs))
