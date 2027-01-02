-- 03_astar — 64×64 grid, 40 queries, binary min-heap (0-based cells)
local ffi = require("ffi")
local bit = require("bit")
local band, rshift, abs = bit.band, bit.rshift, math.abs

local S, CELLS, QUERIES, INF = 64, 4096, 40, 0x3fffffff
local rng = 10846167LL

local function next_cell()
  rng = band(rng * 1103515245LL + 12345LL, 0x7fffffffLL)
  return tonumber(rng) % CELLS
end

local wall = ffi.new("uint8_t[?]", CELLS)
local cost = ffi.new("int32_t[?]", CELLS)
-- The open cells, nearest first. An entry is the priority times CELLS plus the cell.
local heap = ffi.new("int32_t[?]", 4 * CELLS)
local size = 0

local function push(entry)
  local i = size
  size = size + 1
  while i > 0 do
    local parent = rshift(i - 1, 1)
    if heap[parent] <= entry then break end
    heap[i] = heap[parent]
    i = parent
  end
  heap[i] = entry
end

local function pop()
  size = size - 1
  local top, last, i, child = heap[0], heap[size], 0, 1
  while child < size do
    if child + 1 < size and heap[child + 1] < heap[child] then child = child + 1 end
    if heap[child] >= last then break end
    heap[i] = heap[child]
    i, child = child, 2 * child + 1
  end
  heap[i] = last
  return top
end

-- A step to the right, to the left, down and up.
local DX, DY = ffi.new("int[4]", 1, -1, 0, 0), ffi.new("int[4]", 0, 0, 1, -1)

local function dist(x, y, goal)
  return abs(x - band(goal, S - 1)) + abs(y - rshift(goal, 6))
end

-- The number of steps from `start` to `goal`, or -1.
local function astar(start, goal)
  for i = 0, CELLS - 1 do cost[i] = INF end
  size = 0
  cost[start] = 0
  push(dist(start % S, rshift(start, 6), goal) * CELLS + start)
  while size > 0 do
    local cell = band(pop(), CELLS - 1)
    if cell == goal then return cost[cell] end
    local steps = cost[cell] + 1
    for d = 0, 3 do
      local x, y = band(cell, S - 1) + DX[d], rshift(cell, 6) + DY[d]
      if x >= 0 and y >= 0 and x < S and y < S then
        local near = y * S + x
        if wall[near] == 0 and steps < cost[near] then
          cost[near] = steps
          push((steps + dist(x, y, goal)) * CELLS + near)
        end
      end
    end
  end
  return -1
end

for _ = 1, math.floor(CELLS / 5) do
  local cell = next_cell()
  if cell ~= 0 and cell ~= CELLS - 1 then wall[cell] = 1 end
end
local cs = 0
for _ = 1, QUERIES do
  local a, b = next_cell(), next_cell()
  while wall[a] == 1 do a = next_cell() end
  while wall[b] == 1 do b = next_cell() end
  cs = cs + astar(a, b)
end
print(string.format("CHECKSUM=%d", cs))
