-- 09_matmul_tiled — 256×256 f64 tiled multiply
local ffi = require("ffi")

local N, TILE = 256, 32
local Matrix = ffi.typeof("double[$]", N * N)

-- Add the product of one tile of A and one of B to C; four rows of B at a time, so C is touched less often.
local function multiply_tile(A, B, C, ii, jj, kk)
  for i = ii * N, (ii + TILE - 1) * N, N do
    for k = kk, kk + TILE - 1, 4 do
      local a0, a1, a2, a3 = A[i + k], A[i + k + 1], A[i + k + 2], A[i + k + 3]
      local b0, b1, b2, b3 = k * N, (k + 1) * N, (k + 2) * N, (k + 3) * N
      for j = jj, jj + TILE - 1 do
        C[i + j] = C[i + j] + a0 * B[b0 + j] + a1 * B[b1 + j] + a2 * B[b2 + j] + a3 * B[b3 + j]
      end
    end
  end
end

local A, B, C = Matrix(), Matrix(), Matrix()
for i = 0, N * N - 1 do
  A[i] = ((i * 17) % 100) / 100.0
  B[i] = ((i * 31) % 100) / 100.0
end
for ii = 0, N - 1, TILE do
  for jj = 0, N - 1, TILE do
    for kk = 0, N - 1, TILE do multiply_tile(A, B, C, ii, jj, kk) end
  end
end
local fro = 0.0
for i = 0, N * N - 1 do fro = fro + C[i] * C[i] end
print(string.format("CHECKSUM=%d", math.floor(math.sqrt(fro) * 1000.0)))
