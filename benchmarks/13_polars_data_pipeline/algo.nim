# 13_polars_data_pipeline - 64k orders: filter -> inner join -> group-by aggregates -> rolling-mean window
import std/math

const
  Rows = 64000
  Customers = 2000
  Known = 1800
  Regions = 16
  Window = 8
  Lanes = 16                         # rows generated side by side

type
  # The columns, each as narrow as its values allow; a float32 holds every multiple of 1/4 here exactly.
  Orders = object
    cust, amtq: array[Rows, uint16]
    qty: array[Rows, uint8]
    amt: array[Rows, float32]
  Group = object
    total, largest: int
    count: uint
    amount: float
    ring: array[Window, float]

# One step of the generator, modulo 2^31; the random bits are above the lowest eight.
proc lcg(s: uint32; factor = 1103515245'u32; term = 12345'u32): uint32 {.inline.} =
  (s * factor + term) and 0x7fffffff

# Fills the rows and returns the state after them. Every lane jumps `Lanes` rows, of three numbers each, at once.
proc generate(t: var Orders; seed: uint32): uint32 =
  var rng = seed
  var state: array[Lanes, uint32]
  var factor = 1'u32
  var term = 0'u32
  for s in state.mitems:
    s = rng
    for _ in 0..<3:
      rng = lcg(rng)
      term = lcg(term)
      factor = lcg(factor, term = 0)
  for i in countup(0, Rows - 1, Lanes):
    for l in 0..<Lanes:
      let c = lcg(state[l])
      let q = lcg(c)
      let p = lcg(q)
      let amount = 1 + (q shr 8) mod 9
      let total = amount * ((p shr 8) mod 400)
      t.cust[i + l] = uint16((c shr 8) mod Customers)
      t.qty[i + l] = uint8(amount)
      t.amtq[i + l] = uint16(total)
      t.amt[i + l] = float32(total) * 0.25'f32
      state[l] = lcg(state[l], factor, term)
  state[0]

var orders: Orders

proc main() =
  var rng = generate(orders, 130013)

  # Dimension table: customer id -> region, -1 when unknown.
  var regionOf: array[Customers, int8]
  for c, region in regionOf.mpairs:
    rng = lcg(rng)
    region = if c < Known: int8((rng shr 8) mod Regions) else: -1

  var big, joined, rollSum, rollCount = 0
  var groups: array[Regions, Group]
  for i in 0..<Rows:
    if orders.amt[i] < 20.0 or orders.qty[i] <= 1: continue
    inc big
    let r = regionOf[orders.cust[i]]
    if r < 0: continue
    inc joined
    template g: var Group = groups[r]
    g.total += int(orders.amtq[i])
    g.amount += orders.amt[i]
    g.largest = max(g.largest, int(orders.amtq[i]))
    g.ring[g.count mod Window] = orders.amt[i]
    inc g.count
    if g.count >= Window:
      var s = 0.0
      for k in 0'u..<Window: s += g.ring[(g.count + k) mod Window]
      rollSum += int(floor(s / Window * 1024.0))
      inc rollCount

  var cs = big + joined * 3
  for r, g in groups:
    if g.count == 0: continue
    let avg = g.amount / float(g.count)
    cs += (r + 1) * (g.total + 7 * int(g.count) + int(floor(avg * 1024.0)) + 13 * g.largest)
  cs += rollSum + 5 * rollCount
  echo "CHECKSUM=", cs

main()
