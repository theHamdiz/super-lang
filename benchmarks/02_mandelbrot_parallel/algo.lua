-- 02_mandelbrot — 1024×1024 maxiter 128, parallel by row
local ffi = require("ffi")
local C = ffi.C

local W, H, MAXIT = 1024, 1024, 128

-- Lua has no threads; processes share the counts instead.
ffi.cdef [[
int fork(void);
int wait(int *status);
void _exit(int status);
int get_nprocs(void);
void *mmap(void *addr, size_t length, int prot, int flags, int fd, long offset);
]]
local WORKERS = C.get_nprocs()
local PROT_READ_WRITE, MAP_SHARED_ANONYMOUS = 3, 0x21

-- The iterations of a point from the state after `it` of them.
local function rest(cx, cy, zx, zy, it)
  while it < MAXIT do
    local zx2, zy2 = zx * zx, zy * zy
    if zx2 + zy2 > 4.0 then break end
    zx, zy = zx2 - zy2 + cx, 2.0 * zx * zy + cy
    it = it + 1
  end
  return it
end

-- The iterations of row `y`; two points at a time, because one point does not fill the processor.
local function row(y)
  local sum, cy = 0, (y / H) * 2.0 - 1.0
  for x = 0, W - 1, 2 do
    local ca, cb = (x / W) * 3.5 - 2.5, ((x + 1) / W) * 3.5 - 2.5
    local ax, ay, bx, by, it = 0.0, 0.0, 0.0, 0.0, 0
    while it < MAXIT do
      local ax2, ay2, bx2, by2 = ax * ax, ay * ay, bx * bx, by * by
      if ax2 + ay2 > 4.0 or bx2 + by2 > 4.0 then break end
      ax, ay = ax2 - ay2 + ca, 2.0 * ax * ay + cy
      bx, by = bx2 - by2 + cb, 2.0 * bx * by + cy
      it = it + 1
    end
    sum = sum + rest(ca, cy, ax, ay, it) + rest(cb, cy, bx, by, it)
  end
  return sum
end

local sums = ffi.cast("int32_t *", C.mmap(nil, 4 * WORKERS, PROT_READ_WRITE, MAP_SHARED_ANONYMOUS, -1, 0))
for w = 0, WORKERS - 1 do
  if C.fork() == 0 then
    for y = w, H - 1, WORKERS do sums[w] = sums[w] + row(y) end
    C._exit(0)
  end
end
local cs = 0
for _ = 1, WORKERS do C.wait(nil) end
for w = 0, WORKERS - 1 do cs = cs + sums[w] end
print(string.format("CHECKSUM=%d", cs))
