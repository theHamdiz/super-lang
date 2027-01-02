# 20_end_to_end_lakehouse_service - in-process pipeline:
# ingest JSONL customers + CSV order batches -> filter/join/group -> fixed-point gradient-descent
# linear fit on the per-product aggregates -> serve HTTP-like request bytes (bearer-token check via
# SHA-256, Merkle root of the group table in every response) -> checksum of response bytes.
import std/[bitops, endians, macros]

const
  Mod = 1_000_000_007
  Customers = 500
  Products = 50
  Regions = 8
  Tiers = 4
  Groups = Regions * Tiers
  Batches = 6
  BatchRows = 4000
  Requests = 3000
  Clients = 8
  Iters = 400
  P = 2147483647'u32
  Lanes = 32 # random numbers drawn side by side
  K = [
    0x428a2f98'u32, 0x71374491'u32, 0xb5c0fbcf'u32, 0xe9b5dba5'u32, 0x3956c25b'u32, 0x59f111f1'u32,
    0x923f82a4'u32, 0xab1c5ed5'u32, 0xd807aa98'u32, 0x12835b01'u32, 0x243185be'u32, 0x550c7dc3'u32,
    0x72be5d74'u32, 0x80deb1fe'u32, 0x9bdc06a7'u32, 0xc19bf174'u32, 0xe49b69c1'u32, 0xefbe4786'u32,
    0x0fc19dc6'u32, 0x240ca1cc'u32, 0x2de92c6f'u32, 0x4a7484aa'u32, 0x5cb0a9dc'u32, 0x76f988da'u32,
    0x983e5152'u32, 0xa831c66d'u32, 0xb00327c8'u32, 0xbf597fc7'u32, 0xc6e00bf3'u32, 0xd5a79147'u32,
    0x06ca6351'u32, 0x14292967'u32, 0x27b70a85'u32, 0x2e1b2138'u32, 0x4d2c6dfc'u32, 0x53380d13'u32,
    0x650a7354'u32, 0x766a0abb'u32, 0x81c2c92e'u32, 0x92722c85'u32, 0xa2bfe8a1'u32, 0xa81a664b'u32,
    0xc24b8b70'u32, 0xc76c51a3'u32, 0xd192e819'u32, 0xd6990624'u32, 0xf40e3585'u32, 0x106aa070'u32,
    0x19a4c116'u32, 0x1e376c08'u32, 0x2748774c'u32, 0x34b0bcb5'u32, 0x391c0cb3'u32, 0x4ed8aa4a'u32,
    0x5b9cca4f'u32, 0x682e6ff3'u32, 0x748f82ee'u32, 0x78a5636f'u32, 0x84c87814'u32, 0x8cc70208'u32,
    0x90befffa'u32, 0xa4506ceb'u32, 0xbef9a3f7'u32, 0xc67178f2'u32]

type
  M128i {.importc: "__m128i", header: "<immintrin.h>".} = object
  M512i {.importc: "__m512i", header: "<immintrin.h>".} = object
  # SHA-256 state as the processor's instructions keep it.
  State = object
    abef, cdgh: M128i
  Digest = array[32, byte]
  # The numbers at hand, how many of them are used up, and the factor that leads to those after them.
  Lcg = object
    next: array[Lanes, uint32]
    drawn: int
    jump: uint32
  # A text in a buffer of fixed size. Numbers go 8 digits at a time, so it needs 8 bytes to spare.
  Text[N: static int] = object
    b: array[N, char]
    len: int
  Customer = object
    region, tier: int
  Group = object
    count, qty, revenue: int
  Product = object
    count, qty, revenue, price: int
  Lake = object
    customers: array[Customers, Customer]
    groups: array[Groups, Group]
    products: array[Products, Product]
    regionRevenue: array[Regions, array[Products, int]]
    customerCount, orderId, rows, noCustomer, badQty, valid: int
  Model = object
    weight, bias, loss: int

# a * b modulo P = 2^31 - 1: the bits above the 31st count once more from below.
proc mulmod(a, b: uint32): uint32 {.inline.} =
  let x = uint64(a) * uint64(b)
  let r = uint32((x and P) + (x shr 31))
  if r < P: r else: r - P

proc initLcg(seed: uint32): Lcg =
  var s = seed
  result.jump = 1
  for next in result.next.mitems:
    s = mulmod(s, 48271)
    next = s
    result.jump = mulmod(result.jump, 48271)

proc next(r: var Lcg; n: static uint32): int {.inline.} =
  if r.drawn == Lanes:
    for next in r.next.mitems: next = mulmod(next, r.jump)
    r.drawn = 0
  result = int(r.next[r.drawn] mod n)
  inc r.drawn

{.push header: "<immintrin.h>".}
proc mm_loadu_si128(p: pointer): M128i {.importc: "_mm_loadu_si128".}
proc mm_storeu_si128(p: pointer; a: M128i) {.importc: "_mm_storeu_si128".}
proc mm_set_epi64x(high, low: int64): M128i {.importc: "_mm_set_epi64x".}
proc mm_add_epi32(a, b: M128i): M128i {.importc: "_mm_add_epi32".}
proc mm_shuffle_epi8(a, order: M128i): M128i {.importc: "_mm_shuffle_epi8".}
proc mm_shuffle_epi32(a: M128i; order: cint): M128i {.importc: "_mm_shuffle_epi32".}
proc mm_alignr_epi8(a, b: M128i; n: cint): M128i {.importc: "_mm_alignr_epi8".}
proc mm_unpackhi_epi64(a, b: M128i): M128i {.importc: "_mm_unpackhi_epi64".}
proc mm_unpacklo_epi64(a, b: M128i): M128i {.importc: "_mm_unpacklo_epi64".}
proc mm_sha256msg1_epu32(a, b: M128i): M128i {.importc: "_mm_sha256msg1_epu32".}
proc mm_sha256msg2_epu32(a, b: M128i): M128i {.importc: "_mm_sha256msg2_epu32".}
proc mm_sha256rnds2_epu32(a, b, k: M128i): M128i {.importc: "_mm_sha256rnds2_epu32".}
proc mm_clmulepi64_si128(a, b: M128i; halves: cint): M128i {.importc: "_mm_clmulepi64_si128".}
proc mm_srli_si128(a: M128i; bytes: cint): M128i {.importc: "_mm_srli_si128".}
proc mm_extract_epi32(a: M128i; at: cint): uint32 {.importc: "_mm_extract_epi32".}
proc `xor`(a, b: M128i): M128i {.importc: "_mm_xor_si128".}
proc `and`(a, b: M128i): M128i {.importc: "_mm_and_si128".}
proc mm512_loadu_si512(p: pointer): M512i {.importc: "_mm512_loadu_si512".}
proc mm512_set1_epi8(c: char): M512i {.importc: "_mm512_set1_epi8".}
proc `<`(a, b: M512i): uint64 {.importc: "_mm512_cmplt_epu8_mask".}
proc `==`(a, b: M512i): uint64 {.importc: "_mm512_cmpeq_epi8_mask".}
{.pop.}

proc compress(st: var State; data: ptr UncheckedArray[byte]) =
  let swap = mm_set_epi64x(0x0c0d0e0f08090a0b, 0x0405060700010203)
  var w {.noinit.}: array[4, M128i]
  for i in 0..<4: w[i] = mm_shuffle_epi8(mm_loadu_si128(addr data[16 * i]), swap)
  var abef = st.abef
  var cdgh = st.cdgh
  for i in 0..<16:
    let now = w[i and 3]
    let last = w[(i + 3) and 3]
    let wk = mm_add_epi32(now, mm_loadu_si128(unsafeAddr K[4 * i]))
    cdgh = mm_sha256rnds2_epu32(cdgh, abef, wk)
    abef = mm_sha256rnds2_epu32(abef, cdgh, mm_shuffle_epi32(wk, 0x0e))
    let sum = mm_add_epi32(mm_sha256msg1_epu32(now, w[(i + 1) and 3]), mm_alignr_epi8(last, w[(i + 2) and 3], 4))
    w[i and 3] = mm_sha256msg2_epu32(sum, last)
  st.abef = mm_add_epi32(st.abef, abef)
  st.cdgh = mm_add_epi32(st.cdgh, cdgh)

proc sha256(msg: openArray[byte]): Digest {.noinit.} =
  var st = State(abef: mm_set_epi64x(0x6a09e667bb67ae85, 0x510e527f9b05688c),
                 cdgh: mm_set_epi64x(0x3c6ef372a54ff53a, 0x1f83d9ab5be0cd19))
  let full = msg.len div 64 * 64
  let rest = msg.len - full
  for off in countup(0, full - 1, 64):
    st.compress(cast[ptr UncheckedArray[byte]](unsafeAddr msg[off]))
  var tail: array[64, byte] # no message here leaves more than 55 bytes over
  if rest > 0: copyMem(addr tail, unsafeAddr msg[full], rest)
  tail[rest] = 0x80
  var bits = uint64(msg.len) * 8
  bigEndian64(addr tail[56], addr bits)
  st.compress(cast[ptr UncheckedArray[byte]](addr tail))
  let swap = mm_set_epi64x(0x08090a0b0c0d0e0f, 0x0001020304050607)
  mm_storeu_si128(addr result, mm_shuffle_epi8(mm_unpackhi_epi64(st.abef, st.cdgh), swap))
  mm_storeu_si128(addr result[16], mm_shuffle_epi8(mm_unpacklo_epi64(st.abef, st.cdgh), swap))

# CRC-32 of 16 or more bytes: folds 16 at a time by multiplying without carry, then reduces what is left.
# Zeros in front change nothing once the start value stands in the message, so they fill up the first block.
proc crc32(d: openArray[char]): uint32 =
  let by16 = mm_set_epi64x(0x0ccaa009e, 0x1751997d0)
  let by8 = mm_set_epi64x(0, 0x163cd6124)
  let divisor = mm_set_epi64x(0x1f7011641, 0x1db710641)
  let low = mm_set_epi64x(0xffffffff, 0xffffffff)
  let part = d.len mod 16
  var head: array[32, byte]
  copyMem(addr head[16 - part], unsafeAddr d[0], 16 + part)
  for i in 16 - part..<20 - part: head[i] = not head[i]
  var a = mm_loadu_si128(addr head[0])
  var next = mm_loadu_si128(addr head[16])
  var at = 16 + part
  while true:
    a = mm_clmulepi64_si128(a, by16, 0x00) xor mm_clmulepi64_si128(a, by16, 0x11) xor next
    if at == d.len: break
    next = mm_loadu_si128(unsafeAddr d[at])
    at += 16
  a = mm_srli_si128(a, 8) xor mm_clmulepi64_si128(a, by16, 0x10)
  a = mm_srli_si128(a, 4) xor mm_clmulepi64_si128(a and low, by8, 0x00)
  let q = mm_clmulepi64_si128(a and low, divisor, 0x10) and low
  not mm_extract_epi32(a xor mm_clmulepi64_si128(q, divisor, 0x00), 1)

# ---- texts ----
proc add(t: var Text; s: static string) {.inline.} =
  copyMem(addr t.b[t.len], cstring(s), s.len)
  t.len += s.len

proc add(t: var Text; s: openArray[char]) {.inline.} =
  copyMem(addr t.b[t.len], unsafeAddr s[0], s.len)
  t.len += s.len

# Writes a number below 10^8; `last` is a bit where the count of leading zeros, which are left out, stops at the latest.
proc addEight(t: var Text; v: uint32; last: uint64) {.inline.} =
  var x = uint64(v div 10000) or uint64(v mod 10000) shl 32 # two halves, then four pairs, then eight digits
  var q = x * 10486 shr 20 and 0x7f0000007f'u64
  x = q or (x - q * 100) shl 16
  q = x * 103 shr 10 and 0x000f000f000f000f'u64
  x = q or (x - q * 10) shl 8
  let zeros = countTrailingZeroBits(x or last) div 8
  x = (x or 0x3030303030303030'u64) shr (8 * zeros)
  copyMem(addr t.b[t.len], addr x, 8)
  t.len += 8 - zeros

proc addLarge(t: var Text; v: int) {.noinline.} =
  t.addEight(uint32(v div 100_000_000), 1'u64 shl 56)
  t.addEight(uint32(v mod 100_000_000), 1)

proc add(t: var Text; v: int) {.inline.} =
  if v < 100_000_000: t.addEight(uint32(v), 1'u64 shl 56)
  else: t.addLarge(v)

# Adds the parts one after the other.
macro put(t: var Text; parts: varargs[untyped]) =
  result = newStmtList()
  for part in parts: result.add newCall(bindSym("add", brOpen), t, part)

proc hex[N: static int](d: openArray[byte]): array[N, char] =
  for i, c in result.mpairs: c = "0123456789abcdef"[d[i div 2] shr (4 - i mod 2 * 4) and 15]

template chars(t: Text): openArray[char] = t.b.toOpenArray(0, t.len - 1)

proc load(t: Text; at: int): M512i {.inline.} = mm512_loadu_si512(unsafeAddr t.b[at])

# The place of `sub` in the text from `start` on, or -1; looks at 64 places at a time.
proc find(t: Text; sub: static string; start: int): int {.inline.} =
  let first = mm512_set1_epi8(sub[0])
  let last = mm512_set1_epi8(sub[^1])
  for i in countup(start, t.len - 1, 64):
    var hits = (t.load(i) == first) and (t.load(i + sub.high) == last)
    while hits != 0:
      result = i + countTrailingZeroBits(hits)
      if result + sub.len <= t.len and equalMem(unsafeAddr t.b[result], cstring(sub), sub.len): return
      hits = hits and (hits - 1)
  result = -1

# The number whose digits are b[start..<stop], at most 8, with 8 bytes or more before `stop`; -1 if there are none.
proc digits(b: openArray[char]; start, stop: int): int {.inline.} =
  if start == stop: return -1
  var x {.noinit.}: uint64
  copyMem(addr x, unsafeAddr b[stop - 8], 8)
  let above = 64 - 8 * (stop - start)
  x = (x xor 0x3030303030303030'u64) shr above shl above # zeros for what stands before the number
  x = (x * 10 + x shr 8) and 0x00ff00ff00ff00ff'u64 # pairs, then halves, then all of it
  x = (x * 100 + x shr 16) and 0x0000ffff0000ffff'u64
  int((x * 10000 + x shr 32) and 0xffffffff'u64)

# Reads the decimal run at `p` and moves past it; -1 when there are no digits.
proc scanInt(b: openArray[char]; p: var int): int {.inline.} =
  let start = p
  while p < b.len and b[p] in '0'..'9':
    result = result * 10 + (ord(b[p]) - ord('0'))
    inc p
  if p == start: result = -1

proc skipToDigit(b: openArray[char]; p: var int) {.inline.} =
  while p < b.len and b[p] notin '0'..'9': inc p

# ---- ingest ----
proc ingestCustomers(lake: var Lake; rng: var Lcg) =
  var text = Text[Customers * 48]()
  for i in 0..<Customers:
    text.put "{\"id\":", i * 7919 mod Customers, ",\"region\":", rng.next(Regions), ",\"tier\":", rng.next(Tiers),
             "}\n"
  var p = 0
  while p < text.len:
    text.b.skipToDigit(p)
    let id = text.b.scanInt(p)
    text.b.skipToDigit(p)
    let region = text.b.scanInt(p)
    text.b.skipToDigit(p)
    let tier = text.b.scanInt(p)
    lake.customers[id] = Customer(region: region, tier: tier)
    inc lake.customerCount
    while p < text.len and text.b[p] != '\n': inc p
    inc p

proc ingestOrders(lake: var Lake; rng: var Lcg; text: var Text) =
  text.len = 0
  text.add "order_id,cust_id,product,qty,price_cents\n"
  for _ in 0..<BatchRows:
    let known = rng.next(100) != 0
    let customer = rng.next(Customers)
    let product = rng.next(Products)
    let qty = rng.next(9)
    text.put lake.orderId, ","
    if known: text.add customer
    text.put ",", product, ",", qty, ",", 100 + product * 37 + rng.next(200), "\n"
    inc lake.orderId
  var p = text.b.find('\n') + 1
  var at = p
  var ends = 0'u64 # one bit for every ',' and '\n' in the 64 bytes before `at`; both stand before '0'
  while p < text.len:
    var f {.noinit.}: array[5, int]
    for v in f.mitems:
      while ends == 0:
        ends = text.load(at) < mm512_set1_epi8('0')
        at += 64
      let stop = at - 64 + countTrailingZeroBits(ends)
      ends = ends and (ends - 1)
      v = text.b.digits(p, stop)
      p = stop + 1
    inc lake.rows
    if f[1] < 0:
      inc lake.noCustomer
      continue
    if f[3] <= 0:
      inc lake.badQty
      continue
    inc lake.valid
    let revenue = f[3] * f[4]
    let who = lake.customers[f[1]]
    template group: var Group = lake.groups[who.region * Tiers + who.tier]
    inc group.count
    group.qty += f[3]
    group.revenue += revenue
    template product: var Product = lake.products[f[2]]
    inc product.count
    product.qty += f[3]
    product.revenue += revenue
    product.price += f[4]
    lake.regionRevenue[who.region][f[2]] += revenue

# ---- fit y = weight * x + bias (weight in Q16) on the per-product averages ----
proc fit(products: openArray[Product]): Model =
  var xs, ys: seq[int]
  for p in products:
    if p.count > 0:
      xs.add p.price div p.count div 16
      ys.add p.revenue div p.count div 16
  let n = xs.len
  template error(m: Model; i: int): int = m.weight * xs[i] div 65536 + m.bias - ys[i]
  for _ in 0..<Iters:
    var gw, gb = 0
    for i in 0..<n:
      let e = error(result, i)
      gw += e * xs[i]
      gb += e
    result.weight -= gw * 65536 div (n * 8000)
    result.bias -= gb div (n * 4)
  for i in 0..<n:
    let e = error(result, i)
    result.loss += e * e

proc forecast(m: Model; p: Product): int =
  let x = if p.count > 0: p.price div p.count div 16 else: 0
  max(m.weight * x div 65536 + m.bias, 0) * 16

proc merkleRoot(groups: array[Groups, Group]): Digest =
  var level {.noinit.}: array[Groups, Digest]
  for g, node in level.mpairs:
    var leaf {.noinit.}: array[32, byte]
    for k, v in [g, groups[g].count, groups[g].qty, groups[g].revenue]: bigEndian64(addr leaf[8 * k], unsafeAddr v)
    node = sha256(leaf)
  var count = Groups
  while count > 1:
    count = count div 2
    for i in 0..<count:
      let pair = cast[ptr array[64, byte]](addr level[2 * i])
      level[i] = sha256(pair[])
  level[0]

proc main() =
  var rng = initLcg(20020)
  var lake: Lake
  lake.ingestCustomers(rng)
  var orders = Text[BatchRows * 40 + 128]()
  for _ in 0..<Batches: lake.ingestOrders(rng, orders)

  let model = fit(lake.products)
  var predicted: array[Products, int]
  for i, p in lake.products: predicted[i] = model.forecast(p)

  let root = merkleRoot(lake.groups)
  let rootHex = hex[64](root)
  var tokens: array[Clients, array[16, char]]
  for k, token in tokens.mpairs:
    token = hex[16](sha256([byte('k'), byte('e'), byte('y'), byte('-'), byte('0') + byte(k)]))

  # ---- serve ----
  var ok200, unauthorized, notFound, totalBytes, responseSum = 0
  var req, body: Text[512]
  var resp: Text[1024]
  for _ in 0..<Requests:
    let client = rng.next(Clients)
    let product = rng.next(60)
    let region = rng.next(Regions)
    let forged = rng.next(100) < 8
    let at = rng.next(16)
    req.len = 0
    req.put "GET /v1/product/", product, "?region=", region, " HTTP/1.1\r\nHost: lake\r\nX-Client: ", client,
            "\r\nAuthorization: Bearer "
    let tokenAt = req.len
    req.add tokens[client]
    if forged: req.b[tokenAt + at] = 'z'
    req.add "\r\n\r\n"

    # Server side: parse the request bytes.
    var status = 400
    var wantProduct, wantRegion = -1
    if equalMem(addr req.b, cstring("GET /v1/product/"), 16):
      var p = 16
      wantProduct = req.b.scanInt(p)
      p += 8
      wantRegion = req.b.scanInt(p)
      let clientAt = req.find("X-Client: ", p)
      let bearerAt = req.find("Bearer ", p)
      if clientAt >= 0 and bearerAt >= 0:
        p = clientAt + 10
        let id = req.b.scanInt(p)
        if id notin 0..<Clients or not equalMem(addr req.b[bearerAt + 7], addr tokens[id], 16):
          status = 401
        elif wantProduct in 0..<Products and wantRegion in 0..<Regions and
            lake.products[wantProduct].count > 0:
          status = 200
        else:
          status = 404

    var head = "HTTP/1.1 400 Bad Request"
    body.len = 0
    case status
    of 200:
      inc ok200
      head = "HTTP/1.1 200 OK"
      body.put "{\"product\":", wantProduct, ",\"region\":", wantRegion, ",\"orders\":",
               lake.products[wantProduct].count, ",\"revenue\":", lake.products[wantProduct].revenue,
               ",\"region_revenue\":", lake.regionRevenue[wantRegion][wantProduct], ",\"forecast\":",
               predicted[wantProduct], ",\"root\":\"", rootHex, "\"}"
    of 404:
      inc notFound
      head = "HTTP/1.1 404 Not Found"
      body.add "{\"error\":\"not found\"}"
    of 401:
      inc unauthorized
      head = "HTTP/1.1 401 Unauthorized"
      body.add "{\"error\":\"unauthorized\"}"
    else:
      body.add "{\"error\":\"bad request\"}"
    resp.len = 0
    resp.add head.toOpenArray(0, head.high)
    resp.put "\r\nContent-Length: ", body.len, "\r\n\r\n", body.chars
    totalBytes += resp.len
    responseSum = (responseSum * 131 + int(crc32(resp.chars))) mod Mod

  # ---- checksum ----
  var cs = 0
  template fold(v: int) = cs = (cs * 131 + v) mod Mod
  for v in [lake.customerCount, lake.rows, lake.noCustomer, lake.badQty, lake.valid]: fold(v)
  for g in lake.groups:
    fold(g.count)
    fold(g.qty)
    fold(g.revenue)
  for p in lake.products:
    fold(p.count)
    fold(p.revenue)
  for v in [model.weight, model.bias, model.loss]: fold(v)
  for b in root: fold(int(b))
  for v in [ok200, unauthorized, notFound, totalBytes, responseSum]: fold(v)
  echo "CHECKSUM=", cs

main()
