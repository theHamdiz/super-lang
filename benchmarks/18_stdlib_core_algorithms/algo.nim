# 18_stdlib_core_algorithms - one checksum from four kernels:
# (A) KMP-automaton field extraction over 3000 generated log lines,
# (B) strict UTF-8 validation/counting over 60 documents (some corrupted),
# (C) filter / group-by / order-by-limit over 6000 rows x 24 queries,
# (D) type unification (union-find, iterative) over 8504 type nodes.
import std/bitops

const
  Mod = 1_000_000_007
  Lines = 3000
  Docs = 60
  PerDoc = 200
  Rows = 6000
  Queries = 24
  Vars = 2500
  Bases = 4
  Total = Vars + Bases + 6000
  Constraints = 5000
  P = 2147483647'u32
  Lanes = 32 # random numbers drawn side by side

type Ctx = object
  # The numbers at hand, how many of them are used up, and the factor that leads to those after them.
  next: array[Lanes, uint32]
  drawn: int
  jump: uint32
  cs: int

# a * b modulo P = 2^31 - 1: the bits above the 31st count once more from below.
proc mulmod(a, b: uint32): uint32 {.inline.} =
  let x = uint64(a) * uint64(b)
  let r = uint32((x and P) + (x shr 31))
  if r < P: r else: r - P

proc initCtx(seed: uint32): Ctx =
  var s = seed
  result.jump = 1
  for next in result.next.mitems:
    s = mulmod(s, 48271)
    next = s
    result.jump = mulmod(result.jump, 48271)

proc draw(c: var Ctx): uint32 {.inline.} =
  if c.drawn == Lanes:
    for next in c.next.mitems: next = mulmod(next, c.jump)
    c.drawn = 0
  result = c.next[c.drawn]
  inc c.drawn

proc draw(c: var Ctx; n: int): int {.inline.} = int(c.draw() mod uint32(n))

proc fold(c: var Ctx; v: int) {.inline.} =
  c.cs = (c.cs * 131 + v) mod Mod

# ---- (A) log extraction ----
type
  # The KMP automaton of a needle. A state is the place of its 6 bits in a row, and the row of a byte holds the
  # next state for every state: row shr state. The last state, reached by the whole needle, is never left.
  Automaton = object
    rows: array[char, uint64]
    last: uint64
  Line = object
    b: array[160, char]
    len: int

proc initAutomaton(needle: string): Automaton =
  var next: array[10, array[char, uint64]]
  next[0][needle[0]] = 6
  var x = 0'u64
  for j in 1..<needle.len:
    next[j] = next[x]
    next[j][needle[j]] = uint64(6 * (j + 1))
    x = next[x][needle[j]] div 6
  result.last = uint64(6 * needle.len)
  for c, row in result.rows.mpairs:
    row = result.last shl result.last
    for j in 0..<needle.len: row = row or next[j][c] shl (6 * j)

proc step(a: Automaton; state: uint64; c: char): uint64 {.inline.} = a.rows[c] shr (state and 63)

proc load(line: Line; at: int): uint64 {.inline.} = copyMem(addr result, unsafeAddr line.b[at], 8)

# The number of up to 8 digits after the first match in `line`, -1 when there is none.
# Takes 8 bytes at a time; 8 zeros follow the line.
proc extract(line: Line; a: Automaton): int {.inline.} =
  var state = 0'u64
  var i = 0
  while i < line.len:
    var before = state
    for k in 0..<8: state = a.step(state, line.b[i + k])
    if (state and 63) != a.last:
      i += 8
      continue
    var at = i + 1 # the needle ends in these 8 bytes; where?
    for k in 0..<8:
      before = a.step(before, line.b[i + k])
      at += ord((before and 63) != a.last)
    # Digits become 0..9, so other bytes have a bit left after adding 6.
    var x = line.load(at) xor 0x3030303030303030'u64
    let digits = countTrailingZeroBits(((x + 0x0606060606060606'u64) or x) and 0xf0f0f0f0f0f0f0f0'u64) div 8
    if digits > 0:
      x = x shl (64 - 8 * digits)
      x = (x * 10 + x shr 8) and 0x00ff00ff00ff00ff'u64 # pairs, then halves, then all of it
      x = (x * 100 + x shr 16) and 0x0000ffff0000ffff'u64
      return int((x * 10000 + x shr 32) and 0xffffffff'u64)
    state = 0
    i = at
  -1

proc add(line: var Line; s: static string) {.inline.} =
  copyMem(addr line.b[line.len], cstring(s), s.len)
  line.len += s.len

proc putTwo(line: var Line; at, v: int) {.inline.} =
  line.b[at] = char(ord('0') + v div 10)
  line.b[at + 1] = char(ord('0') + v mod 10)

# A number below 10^8. Writes 8 bytes, of which the digits count.
proc add(line: var Line; v: int) {.inline.} =
  let v = uint32(v)
  var x = uint64(v div 10000) or uint64(v mod 10000) shl 32 # two halves, then four pairs, then eight digits
  var q = x * 10486 shr 20 and 0x7f0000007f'u64
  x = q or (x - q * 100) shl 16
  q = x * 103 shr 10 and 0x000f000f000f000f'u64
  x = q or (x - q * 10) shl 8
  let zeros = countTrailingZeroBits(x or 1'u64 shl 56) div 8
  x = (x or 0x3030303030303030'u64) shr (8 * zeros)
  copyMem(addr line.b[line.len], addr x, 8)
  line.len += 8 - zeros

proc logLines(c: var Ctx) =
  const
    Levels: array[4, array[8, char]] = [
      ['I', 'N', 'F', 'O', ' ', ' ', ' ', ' '], ['W', 'A', 'R', 'N', ' ', ' ', ' ', ' '],
      ['E', 'R', 'R', 'O', 'R', ' ', ' ', ' '], ['D', 'E', 'B', 'U', 'G', ' ', ' ', ' ']]
    Codes = [200'i16, 201, 204, 301, 400, 401, 404, 500, 503]
  let status = initAutomaton("status=")
  let took = initAutomaton("took=")
  let user = initAutomaton("user=")
  var classes: array[8, int]
  var tookSum, tookMax, tookCount, userSum, bad, bytes = 0
  var line: Line
  line.add "2026-mm-dd hh:mm:ss "
  for i in 0..<Lines:
    line.putTwo 5, 1 + c.draw(12)
    line.putTwo 8, 1 + c.draw(28)
    line.putTwo 11, c.draw(24)
    line.putTwo 14, c.draw(60)
    line.putTwo 17, c.draw(60)
    let level = c.draw(4)
    let service = c.draw(100)
    let uid = c.draw(100000)
    let code = c.draw(9)
    let ms = c.draw(3000)
    copyMem(addr line.b[20], unsafeAddr Levels[level], 8)
    line.len = 24 + ord(Levels[level][4] != ' ')
    line.add " svc-"
    line.putTwo line.len, service
    line.len += 2
    line.add " user="
    line.add uid
    line.add " status="
    if i mod 13 == 5: line.add "abc"
    else: line.add int(Codes[code])
    if i mod 17 != 3:
      line.add " took="
      line.add ms
      line.add "ms"
    zeroMem(addr line.b[line.len], 8)
    let st = line.extract(status)
    let tk = line.extract(took)
    if st < 0: inc bad
    else: inc classes[st div 100]
    if tk >= 0:
      tookSum += tk
      inc tookCount
      tookMax = max(tookMax, tk)
    userSum += line.extract(user)
    bytes += line.len + 1
  for v in classes: c.fold v
  for v in [tookSum, tookMax, tookCount, userSum, bad, bytes]: c.fold v

# ---- (B) UTF-8 ----
type
  # The text begins at b[3], as 3 zeros stand before and after it.
  Document = object
    b: array[3 + PerDoc * 4 + 4, byte]
    len: int

proc pdep(v, mask: uint32): uint32 {.importc: "_pdep_u32", header: "<immintrin.h>".}
proc byteSwap(v: uint32): uint32 {.importc: "__builtin_bswap32", nodecl.}

# The number of code points, or -1 if the text is not strict UTF-8. Every byte is judged by itself and the three
# before it, so many are checked at once.
proc countUtf8(d: Document): int =
  var bad = 0'u8
  var count = 0'u32
  template on(condition: bool): uint8 = uint8(ord(condition))
  for i in 3..<d.len + 6:
    let b = d.b[i]
    let before = d.b[i - 1]
    let cont = on((b and 0xC0) == 0x80)
    let due = on(before >= 0xC0) or on(d.b[i - 2] >= 0xE0) or on(d.b[i - 3] >= 0xF0)
    bad = bad or (cont xor due) or on(b == 0xC0) or on(b == 0xC1) or on(b >= 0xF5)
    # Too long or surrogates; too long or too large.
    bad = bad or on(before == 0xE0) * on(b < 0xA0) or on(before == 0xED) * on(b >= 0xA0)
    bad = bad or on(before == 0xF0) * on(b < 0x90) or on(before == 0xF4) * on(b >= 0x90)
    count += 1 - uint32(cont)
  if bad != 0: -1 else: int(count) - 3

# Writes 4 bytes, of which as many count as the code point has.
proc add(d: var Document; cp: uint32) {.inline.} =
  const Bits = [0x7f'u32, 0x1f3f, 0x0f3f3f, 0x073f3f3f]
  const Marks = [0'u32, 0xc080, 0xe08080, 0xf0808080'u32]
  let more = ord(cp >= 128) + ord(cp >= 2048) + ord(cp >= 65536)
  let v = byteSwap((pdep(cp, Bits[more]) or Marks[more]) shl (24 - 8 * more))
  copyMem(addr d.b[3 + d.len], unsafeAddr v, 4)
  d.len += more + 1

proc documents(c: var Ctx) =
  const Broken = [0x80'u8, 0xC0, 0xC1, 0xF5, 0xFF, 0xE0]
  var validDocs, points = 0
  var doc: Document
  for d in 0..<Docs:
    doc.len = 0
    for _ in 0..<PerDoc:
      let category = c.draw(4)
      let r = c.draw()
      doc.add [r mod 128, 128 + r mod 1920, 2048 + r mod 53248, 65536 + r mod 1048576][category]
    zeroMem(addr doc.b[3 + doc.len], 3)
    if d mod 5 == 2:
      let at = c.draw(doc.len)
      doc.b[3 + at] = Broken[c.draw(6)]
    var count = countUtf8(doc)
    let ok = count >= 0
    if not ok: count = 0
    c.fold ord(ok)
    c.fold count
    c.fold doc.len
    validDocs += ord(ok)
    points += count
  c.fold validDocs
  c.fold points

# ---- (C) queries ----
type
  Row = object
    salary: int32
    dept, age, active: uint8
  PerQuery = array[Queries, int32]

proc queries(c: var Ctx) =
  var rows {.noinit.}: array[Rows, Row]
  for row in rows.mitems:
    row.dept = uint8(c.draw(16))
    row.age = uint8(18 + c.draw(50))
    row.salary = int32(30000 + c.draw(90000))
    row.active = uint8(c.draw(10) != 0)
  var minAge, maxSalary, needActive: PerQuery
  for q in 0..<Queries:
    minAge[q] = int32(18 + c.draw(30))
    maxSalary[q] = int32(40000 + c.draw(80000))
    needActive[q] = int32(c.draw(2))
  # One pass over the rows answers all queries side by side.
  var count, sum, oldest: array[16, PerQuery]
  for row in rows:
    let g = row.dept
    let age = int32(row.age)
    let active = int32(row.active)
    for q in 0..<Queries:
      let hit = int32(ord(age >= minAge[q]) * ord(row.salary < maxSalary[q]) * ord(active >= needActive[q]))
      count[g][q] += hit
      sum[g][q] += row.salary and -hit
      oldest[g][q] = max(oldest[g][q], age and -hit)
  for q in 0..<Queries:
    var taken: array[16, bool]
    for _ in 0..<3:
      var best = -1
      for g in 0..<16:
        if count[g][q] >= 5 and not taken[g] and (best < 0 or sum[g][q] > sum[best][q]): best = g
      if best < 0:
        c.fold 999
      else:
        taken[best] = true
        let total = int(sum[best][q])
        for v in [best, int(count[best][q]), total, int(oldest[best][q]), total div ((best + 1) * 1000)]:
          c.fold v

# ---- (D) unification ----
type
  Kind = enum
    variable, base, compound
  Pair = tuple[a, b: uint16]
  Types = object
    kind: array[Total, Kind]
    args: array[Total, Pair]
    parent: array[Total, uint16]
    stack: array[Total + 2, Pair] # every pair that is pushed belongs to a union of two compounds
    unions: int

# Goes two steps at a time, which most often is all it takes, and shortens the path.
proc find(t: var Types; x: uint16): uint16 {.inline.} =
  result = x
  while true:
    let up = t.parent[t.parent[result]]
    t.parent[result] = up
    result = up
    if t.parent[result] == result: return

proc unify(t: var Types; x, y: uint16): bool =
  t.stack[0] = (x, y)
  var sp = 1
  while sp > 0:
    dec sp
    let (p, q) = t.stack[sp]
    let rx = t.find(p)
    let ry = t.find(q)
    if rx == ry: continue
    let kx = t.kind[rx]
    let ky = t.kind[ry]
    if kx == variable:
      t.parent[rx] = ry
    elif ky == variable:
      t.parent[ry] = rx
    elif kx == base or ky == base:
      if kx != ky or t.args[rx].a != t.args[ry].a: return false
      t.parent[ry] = rx
    else:
      t.parent[ry] = rx
      t.stack[sp] = (t.args[rx].a, t.args[ry].a)
      t.stack[sp + 1] = (t.args[rx].b, t.args[ry].b)
      sp += 2
    inc t.unions
  true

proc unification(c: var Ctx) =
  var t {.global.}: Types
  for i in 0..<Total:
    t.parent[i] = uint16(i)
    if i >= Vars + Bases:
      t.kind[i] = compound
      t.args[i].a = uint16(c.draw(i))
      t.args[i].b = uint16(c.draw(i))
    elif i >= Vars:
      t.kind[i] = base
      t.args[i].a = uint16(i - Vars)
  var fails = 0
  for _ in 0..<Constraints:
    let x = if c.draw(2) == 0: c.draw(Vars) else: c.draw(Total)
    let y = c.draw(Total)
    if not t.unify(uint16(x), uint16(y)): inc fails
  c.fold fails
  c.fold t.unions
  var classes = 0
  for i in 0..<Total:
    let r = int(t.find(uint16(i)))
    if r == i: inc classes
    c.fold r * 3 + ord(t.kind[r])
  c.fold classes

proc main() =
  var c = initCtx(18018)
  c.logLines()
  c.documents()
  c.queries()
  c.unification()
  echo "CHECKSUM=", c.cs

main()
