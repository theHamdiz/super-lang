# 08_ecs - 2000 entities x 20 ticks, spatial-grid neighbour queries (SoA)
import std/[bitops, math]

const
  N = 2000
  Ticks = 20
  Cell = 10.0
  Grid = 64
  W = Grid + 2  # a border of empty cells, so that every cell has eight neighbours
  Lanes = 8     # distances are taken for this many entities at a time

{.push header: "<immintrin.h>".}
type Reals {.importc: "__m512d".} = object
proc load(p: ptr float): Reals {.importc: "_mm512_loadu_pd".}
proc splat(v: float): Reals {.importc: "_mm512_set1_pd".}
proc `-`(a, b: Reals): Reals {.importc: "_mm512_sub_pd".}
proc `*`(a, b: Reals): Reals {.importc: "_mm512_mul_pd".}
proc mulAdd(a, b, c: Reals): Reals {.importc: "_mm512_fmadd_pd".}
proc less(a, b: Reals): uint8 {.importc: "_mm512_cmplt_pd_mask".}
proc lowBits(v, count: uint32): uint32 {.importc: "_bzhi_u32".}
{.pop.}

type
  Lcg = object
    state: uint64
  World = object
    px, py, vx, vy: array[N, float]
    hp: array[N, int32]
    cells: array[N, int32]
    # The entities ordered by cell: those of cell `c` are first[c] ..< first[c + 1].
    first: array[W * W + 2, int32]
    order: array[N, int32]
    sx, sy: array[N + Lanes, float]

proc next(r: var Lcg): uint64 {.inline.} =
  r.state = (r.state * 1103515245 + 12345) mod 2147483648'u64
  r.state

proc nextF(r: var Lcg): float {.inline.} =
  float(r.next) / 2147483648.0

proc lineOf(p: float): int32 {.inline.} =
  clamp(int32(p / Cell), 0, Grid - 1) + 1

proc move(w: var World) =
  for i in 0..<N:
    w.px[i] += w.vx[i]
    w.py[i] += w.vy[i]
    if w.px[i] < 0.0 or w.px[i] > 600.0: w.vx[i] = -w.vx[i]
    if w.py[i] < 0.0 or w.py[i] > 600.0: w.vy[i] = -w.vy[i]

# A counting sort by cell.
proc buildGrid(w: var World) =
  for i in 0..<N: w.cells[i] = lineOf(w.py[i]) * W + lineOf(w.px[i])
  reset w.first
  for cell in w.cells: inc w.first[cell + 2]
  for c in 2..<w.first.len: w.first[c] += w.first[c - 1]
  for i, cell in w.cells:
    let at = w.first[cell + 1]
    inc w.first[cell + 1]
    w.order[at] = int32(i)
    w.sx[at] = w.px[i]
    w.sy[at] = w.py[i]

# The entities of three cells in a row stand together.
proc hitsNear(w: World; x, y: float; cell: int): int {.inline.} =
  for row in [cell - W, cell, cell + W]:
    var at = w.first[row - 1]
    let last = w.first[row + 2]
    while true:
      let dx = splat(x) - load(addr w.sx[at])
      let dy = splat(y) - load(addr w.sy[at])
      let near = less(mulAdd(dx, dx, dy * dy), splat(4.0))
      result += countSetBits(lowBits(near, uint32(last - at)))
      at += Lanes
      if at >= last: break

proc main() =
  var rng = Lcg(state: 15482888)
  var w: World
  for i in 0..<N:
    w.px[i] = rng.nextF * 600.0
    w.py[i] = rng.nextF * 600.0
    w.vx[i] = (rng.nextF - 0.5) * 2.0
    w.vy[i] = (rng.nextF - 0.5) * 2.0
    w.hp[i] = 10 + int32(rng.next mod 20)

  for _ in 0..<Ticks:
    w.move()
    w.buildGrid()
    for k, i in w.order:
      # One of the hits is the entity itself.
      if w.hitsNear(w.sx[k], w.sy[k], w.cells[i]) > 4: dec w.hp[i]

  var cs = 0
  for i in 0..<N:
    cs += w.hp[i]
    cs += int(floor(w.px[i] * 10.0))
    cs += int(floor(w.py[i] * 10.0))
  echo "CHECKSUM=", cs

main()
