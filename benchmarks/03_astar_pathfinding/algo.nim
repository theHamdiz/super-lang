# 03_astar - 64x64 grid, 40 queries, binary min-heap with lazy duplicates
const
  S = 64
  Cells = S * S
  Queries = 40
  # The grid has a border of walls, so that a step never leaves it.
  W = S + 2
  Area = W * W

type
  Lcg = object
    state: uint64
  Costs = array[Area, uint16]
  # The open cells, nearest first. An entry is priority * Area + place.
  Heap = object
    items: array[Cells, uint32]
    len: int

proc cell(r: var Lcg): int {.inline.} =
  r.state = (r.state * 1103515245 + 12345) mod 2147483648'u64
  int(r.state mod Cells)

proc place(cell: int): int {.inline.} =
  (cell div S + 1) * W + cell mod S + 1

proc distance(a, b: int): int {.inline.} =
  abs(a mod W - b mod W) + abs(a div W - b div W)

proc push(h: var Heap; priority, place: int) =
  let entry = uint32(priority * Area + place)
  var i = h.len
  inc h.len
  while i > 0 and h.items[(i - 1) shr 1] > entry:
    h.items[i] = h.items[(i - 1) shr 1]
    i = (i - 1) shr 1
  h.items[i] = entry

proc pop(h: var Heap): int =
  result = int(h.items[0] mod Area)
  dec h.len
  let last = h.items[h.len]
  var i = 0
  var child = 1
  while child < h.len:
    # For the last child the other one is `last` itself.
    child += int(h.items[child + 1] < h.items[child])
    if h.items[child] >= last: break
    h.items[i] = h.items[child]
    i = child
    child = 2 * child + 1
  h.items[i] = last

# The cost of a wall in `fresh` is 0 from the start: no path is shorter.
proc astar(fresh: Costs; heap: var Heap; start, goal: int): int =
  var cost = fresh
  heap.len = 0
  cost[start] = 0
  heap.push(distance(start, goal), start)
  while heap.len > 0:
    let cur = heap.pop()
    if cur == goal: return int(cost[cur])
    let steps = cost[cur] + 1
    for next in [cur + 1, cur - 1, cur + W, cur - W]:
      if steps < cost[next]:
        cost[next] = steps
        heap.push(int(steps) + distance(next, goal), next)
  result = -1

proc main() =
  var rng = Lcg(state: 10846167)
  var fresh: Costs
  var heap: Heap
  for cell in 0..<Cells: fresh[place(cell)] = high(uint16)
  for _ in 0..<Cells div 5:
    let cell = rng.cell
    if cell != 0 and cell != Cells - 1: fresh[place(cell)] = 0
  var cs = 0
  for _ in 0..<Queries:
    var a = rng.cell
    var b = rng.cell
    while fresh[place(a)] == 0: a = rng.cell
    while fresh[place(b)] == 0: b = rng.cell
    cs += astar(fresh, heap, place(a), place(b))
  echo "CHECKSUM=", cs

main()
