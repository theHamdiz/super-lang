# 15_physics2d_broadphase_solver - 6k circles/boxes: uniform spatial-hash broadphase,
# circle/box manifolds, sequential-impulse solver (4 iterations x 10 steps).
import std/[bitops, math]

const
  Cols = 100
  Rows = 60
  Dynamic = Cols * Rows
  FloorTiles = 62
  WallTiles = 40
  Steps = 10
  Iters = 4
  Mod = 1_000_000_007
  Bodies = FloorTiles + 2 * WallTiles + Dynamic
  Buckets = nextPowerOfTwo(2 * Bodies)
  Lanes = 16

type
  Shape = enum
    circle, box
  Material = object
    e, mu: float
  # A body fills exactly one cache line. For a circle both half sizes are the radius.
  Body = object
    x {.align: 64.}, y, vx, vy, invMass, hw, hh: float
    shape: Shape
    material: uint8
  Contact = object
    nx, ny, depth: float
  Cells = object
    x0, x1, y0, y1: int16
  # Uniform spatial hash. The entries of a bucket stand together, from start[bucket] on.
  Grid = object
    inv: float
    touched: array[Bodies, Cells]
    start: array[Buckets + 2, uint32]
    cells: seq[uint32]
    owners: seq[uint16]
    list: array[Bodies + Lanes, uint16]
    found: array[Bodies div 64 + 1, uint64] # a bit for every body: ascending and unique without sorting
  M256i {.importc: "__m256i", header: "<immintrin.h>".} = object
  M512i {.importc: "__m512i", header: "<immintrin.h>".} = object
  Lcg = object
    state: uint64

const Materials = [Material(e: 0.2, mu: 0.4)]

{.push header: "<immintrin.h>".}
proc mm256_loadu_si256(p: pointer): M256i {.importc: "_mm256_loadu_si256".}
proc mm512_loadu_si512(p: pointer): M512i {.importc: "_mm512_loadu_si512".}
proc mm256_storeu_si256(p: pointer; a: M256i) {.importc: "_mm256_storeu_si256".}
proc mm256_set1_epi16(v: int16): M256i {.importc: "_mm256_set1_epi16".}
proc mm512_set1_epi32(v: uint32): M512i {.importc: "_mm512_set1_epi32".}
proc mm512_cmpeq_epi32_mask(a, b: M512i): uint16 {.importc: "_mm512_cmpeq_epi32_mask".}
proc mm256_cmpgt_epu16_mask(a, b: M256i): uint16 {.importc: "_mm256_cmpgt_epu16_mask".}
proc mm256_maskz_compress_epi16(keep: uint16; a: M256i): M256i {.importc: "_mm256_maskz_compress_epi16".}
proc bzhi(bits, n: uint32): uint32 {.importc: "_bzhi_u32".}
{.pop.}

proc pick(r: var Lcg; n: static uint64): int {.inline.} =
  r.state = (r.state * 1103515245 + 12345) mod 2147483648'u64
  int(r.state div 256 mod n)

proc initBody(shape: Shape; x, y, hw, hh, mass, vx, vy: float): Body =
  Body(x: x, y: y, vx: vx, vy: vy, invMass: if mass <= 0.0: 0.0 else: 1.0 / mass,
       hw: hw, hh: hh, shape: shape)

proc initCircle(x, y, r, mass, vx, vy: float): Body = initBody(circle, x, y, r, r, mass, vx, vy)
proc initBox(x, y, hw, hh, mass, vx, vy: float): Body = initBody(box, x, y, hw, hh, mass, vx, vy)

proc sign(v: float): float {.inline.} = (if v < 0.0: -1.0 else: 1.0)

# ---- narrowphase: each proc returns false when the shapes do not touch ----
proc circleCircle(a, b: Body; c: var Contact): bool {.inline.} =
  let dx = b.x - a.x
  let dy = b.y - a.y
  let rr = a.hw + b.hw
  let d2 = dx * dx + dy * dy
  if d2 >= rr * rr: return false
  if d2 == 0.0:
    c = Contact(nx: 1.0, ny: 0.0, depth: rr)
  else:
    let d = sqrt(d2)
    c = Contact(nx: dx / d, ny: dy / d, depth: rr - d)
  true

proc boxBox(a, b: Body; c: var Contact): bool {.inline.} =
  let dx = b.x - a.x
  let dy = b.y - a.y
  let ox = a.hw + b.hw - abs(dx)
  let oy = a.hh + b.hh - abs(dy)
  if ox <= 0.0 or oy <= 0.0: return false
  c = if ox < oy: Contact(nx: sign(dx), ny: 0.0, depth: ox)
      else: Contact(nx: 0.0, ny: sign(dy), depth: oy)
  true

proc circleBox(a, b: Body; c: var Contact): bool {.inline.} =
  let lx = a.x - b.x
  let ly = a.y - b.y
  let fx = lx - clamp(lx, -b.hw, b.hw)
  let fy = ly - clamp(ly, -b.hh, b.hh)
  let d2 = fx * fx + fy * fy
  if d2 > 0.0:
    if d2 >= a.hw * a.hw: return false
    let d = sqrt(d2)
    c = Contact(nx: (0.0 - fx) / d, ny: (0.0 - fy) / d, depth: a.hw - d)
  else:
    let px = b.hw - abs(lx)
    let py = b.hh - abs(ly)
    c = if px < py: Contact(nx: 0.0 - sign(lx), ny: 0.0, depth: px + a.hw)
        else: Contact(nx: 0.0, ny: 0.0 - sign(ly), depth: py + a.hw)
  true

proc collide(a, b: Body; c: var Contact): bool {.inline.} =
  case a.shape
  of circle:
    case b.shape
    of circle: circleCircle(a, b, c)
    of box: circleBox(a, b, c)
  of box:
    case b.shape
    of box: boxBox(a, b, c)
    of circle:
      if not circleBox(b, a, c): return false
      c.nx = 0.0 - c.nx
      c.ny = 0.0 - c.ny
      true

proc resolve(a, b: var Body; c: Contact) {.inline.} =
  let ia = a.invMass
  let ib = b.invMass
  let isum = ia + ib
  if isum == 0.0: return
  let rvx = b.vx - a.vx
  let rvy = b.vy - a.vy
  let vn = rvx * c.nx + rvy * c.ny
  if vn < 0.0:
    template ma: Material = Materials[a.material]
    template mb: Material = Materials[b.material]
    let j = -(1.0 + min(ma.e, mb.e)) * vn / isum
    a.vx -= j * ia * c.nx
    a.vy -= j * ia * c.ny
    b.vx += j * ib * c.nx
    b.vy += j * ib * c.ny
    var tx = rvx - vn * c.nx
    var ty = rvy - vn * c.ny
    let tl = sqrt(tx * tx + ty * ty)
    if tl > 0.000001:
      tx /= tl
      ty /= tl
      let lim = sqrt(ma.mu * mb.mu) * j
      let jt = clamp((0.0 - (rvx * tx + rvy * ty)) / isum, -lim, lim)
      a.vx -= jt * ia * tx
      a.vy -= jt * ia * ty
      b.vx += jt * ib * tx
      b.vy += jt * ib * ty
  let corr = max(c.depth - 0.01, 0.0) / isum * 0.8
  a.x -= corr * ia * c.nx
  a.y -= corr * ia * c.ny
  b.x += corr * ib * c.nx
  b.y += corr * ib * c.ny

# ---- broadphase ----
proc bucket(cx, cy: int16): int {.inline.} =
  ((int(cx) * 73856093) xor (int(cy) * 19349663)) and (Buckets - 1)

proc cellKey(cx, cy: int16): uint32 {.inline.} = cast[uint32](int32(cx)) shl 16 or cast[uint16](cy)

proc cellsOf(g: Grid; b: Body; pad: float): Cells {.inline.} =
  template cell(v: float): int16 = int16(floor(v * g.inv))
  Cells(x0: cell(b.x - b.hw - pad), x1: cell(b.x + b.hw + pad),
        y0: cell(b.y - b.hh - pad), y1: cell(b.y + b.hh + pad))

proc build(g: var Grid; bodies: seq[Body]) =
  var sum, big = 0.0
  for b in bodies:
    let e = max(b.hw, b.hh)
    sum += e
    big = max(big, e)
  var cell = max(2.0 * sum / float(bodies.len), big / 8.0)
  if cell < 0.000001: cell = 1.0
  g.inv = 1.0 / cell
  let pad = cell * 0.1
  # Count, add up, then place: a bucket's counter stands one further on until its entries are placed.
  zeroMem(addr g.start, sizeof(g.start))
  for i, b in bodies:
    let c = g.cellsOf(b, pad)
    g.touched[i] = c
    for cy in c.y0..c.y1:
      for cx in c.x0..c.x1: inc g.start[bucket(cx, cy) + 2]
  var len = 0'u32
  for s in g.start.mitems:
    len += s
    s = len
  g.cells.setLen(int(len) + Lanes) # so that a full vector can be read at every entry
  g.owners.setLen(int(len) + Lanes)
  for i in 0..<bodies.len:
    let c = g.touched[i]
    for cy in c.y0..c.y1:
      for cx in c.x0..c.x1:
        let slot = bucket(cx, cy) + 1
        let e = g.start[slot]
        g.cells[e] = cellKey(cx, cy)
        g.owners[e] = uint16(i)
        g.start[slot] = e + 1

# Marks the bodies j > i that share a cell with body i; returns the last word with a mark.
proc candidates(g: var Grid; b: Body; i: int): int =
  let c = g.cellsOf(b, 0.1 / g.inv)
  let own = mm256_set1_epi16(cast[int16](i))
  var n = 0
  for cy in c.y0..c.y1:
    for cx in c.x0..c.x1:
      let slot = bucket(cx, cy)
      let stop = g.start[slot + 1]
      let key = mm512_set1_epi32(cellKey(cx, cy))
      var e = g.start[slot]
      while e < stop: # 16 entries at a time, without a branch on what they hold
        let owners = mm256_loadu_si256(addr g.owners[e])
        let same = mm512_cmpeq_epi32_mask(key, mm512_loadu_si512(addr g.cells[e]))
        let hits = uint16(bzhi(same and mm256_cmpgt_epu16_mask(owners, own), stop - e))
        mm256_storeu_si256(addr g.list[n], mm256_maskz_compress_epi16(hits, owners))
        n += countSetBits(hits)
        e += Lanes
  for k in 0..<n:
    let j = int(g.list[k])
    g.found[j div 64].setBit(j mod 64)
    result = max(result, j div 64)

proc solvePair(a, b: var Body): bool {.inline.} =
  # One branch for the three conditions, which `*` joins.
  if ord(abs(b.x - a.x) < a.hw + b.hw) * ord(abs(b.y - a.y) < a.hh + b.hh) * ord(a.invMass + b.invMass > 0.0) != 0:
    var c {.noinit.}: Contact
    if collide(a, b, c):
      resolve(a, b, c)
      return true

proc solve(bodies: var seq[Body]; g: var Grid): int =
  g.build(bodies)
  for i in 0..<bodies.len:
    for word in i div 64..g.candidates(bodies[i], i):
      var bits = g.found[word]
      g.found[word] = 0
      while bits != 0:
        if solvePair(bodies[i], bodies[word * 64 + countTrailingZeroBits(bits)]): inc result
        bits = bits and (bits - 1)

var grid: Grid

proc main() =
  var bodies = newSeqOfCap[Body](Bodies)
  for k in 0..<FloorTiles: bodies.add initBox(1.0 + 2.0 * float(k), -1.0, 1.0, 1.0, 0.0, 0.0, 0.0)
  for k in 0..<WallTiles: bodies.add initBox(-1.0, 1.0 + 2.0 * float(k), 1.0, 1.0, 0.0, 0.0, 0.0)
  for k in 0..<WallTiles: bodies.add initBox(122.0, 1.0 + 2.0 * float(k), 1.0, 1.0, 0.0, 0.0, 0.0)
  var rng = Lcg(state: 150015)
  for i in 0..<Dynamic:
    let kind = rng.pick(3)
    let sw = 0.35 + float(rng.pick(400001)) * 0.000001
    let sh = 0.35 + float(rng.pick(400001)) * 0.000001
    let mass = 1.0 + float(rng.pick(4))
    let jx = float(rng.pick(600001) - 300000) * 0.000001
    let jy = float(rng.pick(600001) - 300000) * 0.000001
    let vx = float(rng.pick(8000001) - 4000000) * 0.000001
    let vy = float(rng.pick(8000001) - 4000000) * 0.000001
    let x = 0.75 + float(i mod Cols) * 1.2 + jx
    let y = 1.75 + float(i div Cols) * 1.2 + jy
    bodies.add(if kind == 0: initBox(x, y, sw, sh, mass, vx, vy)
               else: initCircle(x, y, sw, mass, vx, vy))

  const dt = 1.0 / 60.0
  const damp = 1.0 / (1.0 + dt * 0.0)
  var cs = 0
  for s in 0..<Steps:
    for b in bodies.mitems:
      if b.invMass > 0.0:
        b.vx = (b.vx + 0.0 * dt) * damp
        b.vy = (b.vy + -9.81 * dt) * damp
        b.x += b.vx * dt
        b.y += b.vy * dt
    var last = 0
    for _ in 0..<Iters: last = solve(bodies, grid)
    cs += last * (s + 1)

  var h = 0
  var ke = 0.0
  for b in bodies:
    for v in [b.x, b.y, b.vx, b.vy]:
      h = (h * 131 + floorMod(int(floor(v * 1000.0)), Mod)) mod Mod
    if b.invMass > 0.0: ke += 0.5 * (b.vx * b.vx + b.vy * b.vy) / b.invMass
  echo "CHECKSUM=", cs + h + int(floor(ke * 10.0))

main()
