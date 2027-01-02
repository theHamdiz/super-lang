# 14_http_router_throughput - 30k simulated HTTP requests: parse bytes, radix route match,
# HMAC-SHA256 bearer-token check, JSON body validation, status-code checksum
import std/[endians, strutils]

const
  Requests = 30000
  Now = 1_700_000_000
  HexDigits = "0123456789abcdef"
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
  # SHA-256 state as the processor's instructions keep it.
  State = object
    abef, cdgh: M128i
  Digest = array[32, byte]
  Key = array[32, byte]
  # The states after the key block of the inner and the outer hash: the key is hashed only once.
  Hmac = object
    inner, outer: State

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

# Hashes `msg` as the rest of a message whose first 64 bytes are already in `start`.
proc finish(start: State; msg: openArray[byte]): Digest {.noinit.} =
  var st = start
  let full = msg.len div 64 * 64
  let rest = msg.len - full
  for off in countup(0, full - 1, 64):
    st.compress(cast[ptr UncheckedArray[byte]](unsafeAddr msg[off]))
  var tail: array[128, byte]
  if rest > 0: copyMem(addr tail, unsafeAddr msg[full], rest)
  tail[rest] = 0x80
  let tailLen = if rest + 9 <= 64: 64 else: 128
  var bits = uint64(64 + msg.len) * 8
  bigEndian64(addr tail[tailLen - 8], addr bits)
  for off in countup(0, tailLen - 1, 64):
    st.compress(cast[ptr UncheckedArray[byte]](addr tail[off]))
  let swap = mm_set_epi64x(0x08090a0b0c0d0e0f, 0x0001020304050607)
  mm_storeu_si128(addr result, mm_shuffle_epi8(mm_unpackhi_epi64(st.abef, st.cdgh), swap))
  mm_storeu_si128(addr result[16], mm_shuffle_epi8(mm_unpacklo_epi64(st.abef, st.cdgh), swap))

proc initHmac(key: Key): Hmac =
  result.inner = State(abef: mm_set_epi64x(0x6a09e667bb67ae85, 0x510e527f9b05688c),
                       cdgh: mm_set_epi64x(0x3c6ef372a54ff53a, 0x1f83d9ab5be0cd19))
  result.outer = result.inner
  var ipad, opad: array[64, byte]
  for i in 0..<64:
    let k = if i < 32: key[i] else: 0
    ipad[i] = k xor 0x36
    opad[i] = k xor 0x5c
  result.inner.compress(cast[ptr UncheckedArray[byte]](addr ipad))
  result.outer.compress(cast[ptr UncheckedArray[byte]](addr opad))

proc sign(mac: Hmac; msg: openArray[byte]): Digest {.noinit.} =
  mac.outer.finish(mac.inner.finish(msg))

# ---- simulated client ----
type
  Buffer = object
    data: array[512, char]
    len: int
  Client = object
    rng: uint64
    mac: Hmac
    req, body: Buffer

proc add(b: var Buffer; c: char) {.inline.} =
  b.data[b.len] = c
  inc b.len

proc add(b: var Buffer; s: openArray[char]) {.inline.} =
  if s.len > 0: copyMem(addr b.data[b.len], unsafeAddr s[0], s.len)
  b.len += s.len

proc addInt(b: var Buffer; v: int) =
  var digits {.noinit.}: array[20, char]
  var at = digits.len
  var rest = uint64(v)
  while at == digits.len or rest > 0:
    dec at
    digits[at] = char(ord('0') + int(rest mod 10))
    rest = rest div 10
  b.add digits.toOpenArray(at, digits.high)

template text(b: Buffer): untyped = b.data.toOpenArray(0, b.len - 1)

proc draw(c: var Client; n: int): int {.inline.} =
  c.rng = (c.rng * 1103515245 + 12345) mod 2147483648'u64
  int(c.rng div 256 mod uint64(n))

proc addId(c: var Client) =
  let bad = c.draw(50)
  let id = 1 + c.draw(99999)
  if bad == 0: c.req.add "abc"
  else: c.req.addInt id

proc letters(c: var Client; n: int): Buffer {.noinit.} =
  result.len = 0
  for _ in 0..<n: result.add char(ord('a') + c.draw(26))

# The token is signed where it stands.
proc addToken(c: var Client; kind, user, spread: int) =
  c.req.add "Authorization: Bearer "
  let claims = c.req.len
  c.req.addInt user
  c.req.add '.'
  c.req.addInt(if kind == 4: Now - 1 - spread else: Now + 1000 + spread)
  var mac = c.mac.sign(c.req.data.toOpenArrayByte(claims, c.req.len - 1))
  if kind < 4: mac[0] = mac[0] xor 1
  c.req.add '.'
  for m in mac.toOpenArray(0, 3):
    c.req.add HexDigits[m shr 4]
    c.req.add HexDigits[m and 15]
  c.req.add "\r\n"

proc addOrder(c: var Client; variant: int; sp: string) =
  var user = 1 + c.draw(9999)
  var qty = 1 + c.draw(100)
  if variant == 0: qty = 0
  if variant == 3: user = 10000
  let sku = c.letters(4)
  c.body.add "{\"user\":"
  c.body.add sp
  c.body.addInt user
  c.body.add ','
  c.body.add sp
  c.body.add "\"qty\":"
  c.body.add sp
  c.body.addInt qty
  if variant != 1:
    c.body.add ','
    c.body.add sp
    c.body.add "\"sku\":"
    c.body.add sp
    c.body.add '"'
    c.body.add sku.text
    c.body.add '"'
  c.body.add '}'
  if variant == 2: dec c.body.len

proc addUpdate(c: var Client; variant: int; sp: string) =
  var qty = 1 + c.draw(100)
  let noteLen = 3 + c.draw(5)
  if variant == 0: qty = 101
  c.body.add '{'
  if variant != 1:
    c.body.add "\"qty\":"
    c.body.add sp
    c.body.addInt qty
    c.body.add ','
    c.body.add sp
  c.body.add "\"note\":"
  c.body.add sp
  c.body.add '"'
  let note = c.letters(noteLen)
  c.body.add note.text
  c.body.add "\"}"
  if variant == 2: dec c.body.len

proc addLogin(c: var Client; variant: int; sp: string) =
  let userLen = 4 + c.draw(6)
  let user = c.letters(userLen)
  let passLen = 6 + c.draw(7)
  let pass = c.letters(passLen)
  c.body.add '{'
  if variant != 1:
    c.body.add "\"user\":"
    c.body.add sp
    c.body.add '"'
    c.body.add user.text
    c.body.add "\","
    c.body.add sp
  c.body.add "\"pass\":"
  c.body.add sp
  c.body.add '"'
  if variant != 0: c.body.add pass.text
  c.body.add "\"}"
  if variant == 2: c.body.add 'x'

# Writes the request in its own order; only the body waits, since its length comes before it.
proc buildRequest(c: var Client) =
  c.req.len = 0
  c.body.len = 0
  var hasBody = false
  let a = c.draw(100)
  case a
  of 0..4: c.req.add "GET /health"
  of 5..14: c.req.add "GET /users"
  of 15..34:
    c.req.add "GET /users/"
    c.addId()
  of 35..44:
    c.req.add "GET /users/"
    c.addId()
    c.req.add "/orders"
  of 45..54:
    hasBody = true
    c.req.add "POST /orders"
  of 55..64:
    c.req.add "GET /orders/"
    c.addId()
  of 65..69:
    hasBody = true
    c.req.add "PUT /orders/"
    c.addId()
  of 70..74:
    c.req.add "DELETE /orders/"
    c.addId()
  of 75..84:
    c.req.add "GET /static/a"
    c.req.addInt c.draw(10)
    c.req.add "/f"
    c.req.addInt c.draw(100)
    c.req.add ".js"
  of 85..89:
    hasBody = true
    c.req.add "POST /auth/login"
  of 90..94:
    c.req.add "GET /v1/items/"
    c.addId()
    c.req.add "/tags/t"
    c.req.addInt c.draw(50)
  of 95..97:
    c.req.add "GET /nope/"
    c.addId()
  else: c.req.add "DELETE /users"
  c.req.add " HTTP/1.1\r\nHost: api.local\r\n"

  let kind = c.draw(20)
  let user = 1 + c.draw(9999)
  let spread = c.draw(1000)
  if kind >= 2: c.addToken(kind, user, spread)

  if hasBody:
    let variant = c.draw(10)
    let sp = if c.draw(2) == 1: " " else: ""
    case a
    of 45..54: c.addOrder(variant, sp)
    of 65..69: c.addUpdate(variant, sp)
    else: c.addLogin(variant, sp)

  if hasBody:
    c.req.add "Content-Length: "
    c.req.addInt c.body.len
    c.req.add "\r\n"
  c.req.add "\r\n"
  c.req.add c.body.text

# ---- radix router ----
type
  Kind = enum
    literal, param, wildcard
  Node = object
    kind: Kind
    text: string
    first, next: int32               # first child and next sibling, -1 when absent
    handlers: array[4, int32]        # route id per method, -1 when absent
  Router = object
    nodes: seq[Node]

proc initNode(kind: Kind; text: string; next: int32): Node =
  Node(kind: kind, text: text, first: -1, next: next, handlers: [-1'i32, -1, -1, -1])

proc add(r: var Router; tpl: string; verb: int; route: int32) =
  var cur = 0
  for seg in tpl[1..^1].split('/'):
    let kind = case seg[0]
      of ':': param
      of '*': wildcard
      else: literal
    let text = if kind == literal: seg else: ""
    var found = r.nodes[cur].first
    while found >= 0 and (r.nodes[found].kind != kind or r.nodes[found].text != text):
      found = r.nodes[found].next
    if found < 0:
      found = int32(r.nodes.len)
      r.nodes.add initNode(kind, text, r.nodes[cur].first)
      r.nodes[cur].first = found
    cur = found
  r.nodes[cur].handlers[verb] = route

proc continues(b: openArray[char]; s: string; first: int): bool {.inline.} =
  first + s.len <= b.len and equalMem(unsafeAddr b[first], cstring(s), s.len)

# ---- request parsing; ranges are half open: first..<stop ----
proc parseDigits(b: openArray[char]; first, stop: int): int =
  if stop <= first or stop - first > 10: return -1
  for i in first..<stop:
    if b[i] notin '0'..'9': return -1
    result = result * 10 + (ord(b[i]) - ord('0'))

proc verifyToken(b: openArray[char]; first, stop: int; mac: Hmac): int =
  var d1, d2 = -1
  for i in first..<stop:
    if b[i] == '.':
      if d1 < 0: d1 = i
      elif d2 < 0: d2 = i
      else: return -1
  if d1 < 0 or d2 < 0 or stop - d2 - 1 != 8: return -1
  let user = b.parseDigits(first, d1)
  let expires = b.parseDigits(d1 + 1, d2)
  if user < 0 or expires < 0: return -1
  let digest = mac.sign(b.toOpenArrayByte(first, d2 - 1))
  for i in 0..<4:
    if b[d2 + 1 + 2 * i] != HexDigits[digest[i] shr 4] or b[d2 + 2 + 2 * i] != HexDigits[digest[i] and 15]:
      return -1
  if expires <= Now: -1 else: user

type
  FieldKind = enum
    absent, number, text
  Name = enum
    unknown, user, qty, sku, note, pass
  Field = object
    kind: FieldKind
    value: int                       # the number, or the length of the text
  Fields = array[Name, Field]

proc skipSpace(b: openArray[char]; p, stop: int): int {.inline.} =
  result = p
  while result < stop and b[result] in {' ', '\t', '\n', '\r'}: inc result

proc isAt(b: openArray[char]; s: string; first, stop: int): bool {.inline.} =
  stop - first == s.len and equalMem(unsafeAddr b[first], cstring(s), s.len)

proc nameOf(b: openArray[char]; first, stop: int): Name =
  if b.isAt("user", first, stop): user
  elif b.isAt("qty", first, stop): qty
  elif b.isAt("sku", first, stop): sku
  elif b.isAt("note", first, stop): note
  elif b.isAt("pass", first, stop): pass
  else: unknown

# Moves `p` past a string whose opening quote was already read; false when it is broken.
proc skipString(b: openArray[char]; p: var int; stop: int): bool =
  while p < stop and b[p] != '"':
    if b[p] == '\\': return false
    inc p
  result = p < stop
  inc p

proc parseJson(b: openArray[char]; first: int; f: var Fields): bool =
  let stop = b.len
  var p = b.skipSpace(first, stop)
  if p >= stop or b[p] != '{': return false
  p = b.skipSpace(p + 1, stop)
  if p < stop and b[p] == '}': return b.skipSpace(p + 1, stop) == stop
  while true:
    if p >= stop or b[p] != '"': return false
    inc p
    let nameStart = p
    if not b.skipString(p, stop): return false
    let name = b.nameOf(nameStart, p - 1)
    p = b.skipSpace(p, stop)
    if p >= stop or b[p] != ':': return false
    p = b.skipSpace(p + 1, stop)
    if p >= stop: return false
    var field: Field
    if b[p] == '"':
      inc p
      let start = p
      if not b.skipString(p, stop): return false
      field = Field(kind: text, value: p - 1 - start)
    else:
      let negative = b[p] == '-'
      if negative: inc p
      let start = p
      while p < stop and b[p] in '0'..'9': inc p
      let v = b.parseDigits(start, p)
      if v < 0: return false
      field = Field(kind: number, value: if negative: -v else: v)
    if name != unknown: f[name] = field
    p = b.skipSpace(p, stop)
    if p >= stop: return false
    case b[p]
    of ',': p = b.skipSpace(p + 1, stop)
    of '}': return b.skipSpace(p + 1, stop) == stop
    else: return false

proc isNumber(f: Field; allowed: Slice[int]): bool = f.kind == number and f.value in allowed
proc isText(f: Field; allowed: Slice[int]): bool = f.kind == text and f.value in allowed

proc bodyValid(route: int; b: openArray[char]; first: int): bool =
  var f: Fields
  if not b.parseJson(first, f): return false
  case route
  of 4: f[user].isNumber(1..9999) and f[qty].isNumber(1..100) and f[sku].isText(4..4)
  of 6: f[qty].isNumber(1..100) and (f[note].kind == absent or f[note].isText(0..1000))
  else: f[user].isText(1..64) and f[pass].isText(1..64)

proc handle(b: openArray[char]; router: Router; mac: Hmac): tuple[status, id: int] =
  const NeedsToken = {1..7, 10}
  let (verb, pathStart) =
    if b.continues("GET ", 0): (0, 4)
    elif b.continues("POST ", 0): (1, 5)
    elif b.continues("PUT ", 0): (2, 4)
    elif b.continues("DELETE ", 0): (3, 7)
    else: return (400, 0)
  var p = pathStart
  while p < b.len and b[p] != ' ': inc p
  let pathStop = p
  while p < b.len and b[p] != '\r': inc p
  p += 2

  var tokenStart, tokenStop, contentLen = -1
  while p < b.len:
    if b[p] == '\r':
      p += 2
      break
    var lineStop = p
    while lineStop < b.len and b[lineStop] != '\r': inc lineStop
    if b.continues("Authorization: Bearer ", p):
      tokenStart = p + 22
      tokenStop = lineStop
    elif b.continues("Content-Length: ", p):
      contentLen = b.parseDigits(p + 16, lineStop)
    p = lineStop + 2
  let bodyStart = p
  if contentLen >= 0 and contentLen != b.len - bodyStart: return (400, 0)

  if pathStop == pathStart or b[pathStart] != '/': return (404, 0)
  var cur = 0
  var params = 0
  var badId = false
  var id = -1
  var first = pathStart + 1
  while first <= pathStop:
    var stop = first
    while stop < pathStop and b[stop] != '/': inc stop
    if stop == first: return (404, 0)
    var exact, viaParam, viaWildcard = -1
    var c = int(router.nodes[cur].first)
    while c >= 0:
      template node: Node = router.nodes[c]
      case node.kind
      of literal:
        if b.isAt(node.text, first, stop):
          exact = c
          break
      of param: viaParam = c
      of wildcard: viaWildcard = c
      c = node.next
    if exact >= 0:
      cur = exact
    elif viaParam >= 0:
      cur = viaParam
      if params == 0:
        id = b.parseDigits(first, stop)
        badId = id < 0
      inc params
    elif viaWildcard >= 0:
      cur = viaWildcard
      break
    else:
      return (404, 0)
    first = stop + 1

  let handlers = router.nodes[cur].handlers
  let route = int(handlers[verb])
  if route < 0:
    for h in handlers:
      if h >= 0: return (405, 0)
    return (404, 0)
  let shown = max(id, 0)
  if route in NeedsToken:
    if tokenStart < 0: return (401, shown)
    let user = b.verifyToken(tokenStart, tokenStop, mac)
    if user < 0: return (401, shown)
    if route in 6..7 and user mod 13 == 0: return (403, shown)
  if badId: return (400, shown)
  if route in {4, 6, 9} and not bodyValid(route, b, bodyStart): return (400, shown)
  let status = case route
    of 2: (if id > 90000: 404 else: 200)
    of 4: 201
    of 5: (if id mod 7 == 0: 404 else: 200)
    of 7: 204
    else: 200
  (status, shown)

proc main() =
  var key: Key
  for i, k in key.mpairs: k = byte((i * 37 + 11) mod 256)
  var client = Client(rng: 140014, mac: initHmac(key))
  var router = Router(nodes: @[initNode(literal, "", -1)])
  router.add("/health", 0, 0)
  router.add("/users", 0, 1)
  router.add("/users/:id", 0, 2)
  router.add("/users/:id/orders", 0, 3)
  router.add("/orders", 1, 4)
  router.add("/orders/:id", 0, 5)
  router.add("/orders/:id", 2, 6)
  router.add("/orders/:id", 3, 7)
  router.add("/static/*path", 0, 8)
  router.add("/auth/login", 1, 9)
  router.add("/v1/items/:id/tags/:tag", 0, 10)

  var cs, idSum, good = 0
  var byStatus: array[600, int]
  for i in 0..<Requests:
    client.buildRequest()
    let (status, id) = handle(client.req.text, router, client.mac)
    inc byStatus[status]
    cs += status * (i mod 97 + 1)
    idSum += id
    if status < 300: inc good
  var mix = 0
  for s, count in byStatus: mix += count * (s mod 53 + 1) * (s div 100 + 1)
  echo "CHECKSUM=", cs + idSum + 5 * good + 7 * mix

main()
