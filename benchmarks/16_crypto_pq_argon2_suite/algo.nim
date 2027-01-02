# 16_crypto_pq_argon2_suite - Argon2id-like KDF (m=8KiB t=2 p=1) x32, SHA-256 Merkle of tags,
# toy lattice negacyclic NTT poly-mul (q=12289, n=256)
import std/[bitops, endians, math]

const
  Mod = 1_000_000_007'u64
  Passwords = 32
  Words = 64
  Blocks = 32
  Passes = 2
  Q = 12289'u32
  N = 256
  Pairs = 6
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
  # The 8 words of a row, or one word of each of 8 columns.
  Row {.importc: "__m256i", header: "<immintrin.h>".} = object
  # SHA-256 state as the processor's instructions keep it.
  State = object
    abef, cdgh: M128i
  Digest = array[32, byte]
  Rows = array[8, Row]
  Block {.union.} = object
    rows: Rows
    words: array[Words, uint32]
  Poly = array[N, uint32]
  Lcg = object
    state: uint64

proc next(r: var Lcg): uint32 {.inline.} =
  r.state = r.state * 48271 mod 2147483647
  uint32(r.state)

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
proc shuffleRows(a, order, b: Row): Row {.importc: "_mm256_permutex2var_epi32".}
proc product(a, b: Row): Row {.importc: "_mm256_mullo_epi32".}
proc `+`(a, b: Row): Row {.importc: "_mm256_add_epi32".}
proc `and`(a, b: Row): Row {.importc: "_mm256_and_si256".}
proc `xor`(a, b: Row): Row {.importc: "_mm256_xor_si256".}
proc rot(a: Row; n: cint): Row {.importc: "_mm256_ror_epi32".}
proc row(v: cint): Row {.importc: "_mm256_set1_epi32".}
proc row(a, b, c, d, e, f, g, h: cint): Row {.importc: "_mm256_setr_epi32".}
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

# ---- Argon2-like KDF ----
proc blamka(x, y: Row): Row {.inline.} =
  let low = row(0xffff)
  let half = product(x and low, y and low)
  x + y + half + half

# The quarter-round on the words of four rows, for the 8 columns side by side.
proc mix(z: var Rows; ia, ib, ic, id: static int) {.inline.} =
  var (a, b, c, d) = (z[ia], z[ib], z[ic], z[id])
  a = blamka(a, b)
  d = rot(d xor a, 16)
  c = blamka(c, d)
  b = rot(b xor c, 12)
  a = blamka(a, b)
  d = rot(d xor a, 8)
  c = blamka(c, d)
  b = rot(b xor c, 7)
  z[ia] = a
  z[ib] = b
  z[ic] = c
  z[id] = d

proc mixColumns(z: var Rows) {.inline.} =
  z.mix(0, 2, 4, 6)
  z.mix(1, 3, 5, 7)
  z.mix(0, 3, 4, 7)
  z.mix(1, 2, 5, 6)

# The rows turned over their diagonal: three rounds that interleave the halves of rows i and i + 4.
proc transpose(rows: Rows): Rows {.inline, noinit.} =
  let low = row(0, 8, 1, 9, 2, 10, 3, 11)
  let high = row(4, 12, 5, 13, 6, 14, 7, 15)
  result = rows
  for round in 0..<3:
    let old = result
    for i in 0..<4:
      result[2 * i] = shuffleRows(old[i], low, old[i + 4])
      result[2 * i + 1] = shuffleRows(old[i], high, old[i + 4])

# The rows are mixed as the columns of the turned block.
proc fill(x, y: Block; res: var Block; first: bool) =
  var r {.noinit.}: Rows
  for i in 0..<8: r[i] = x.rows[i] xor y.rows[i]
  var z = transpose(r)
  z.mixColumns
  z = transpose(z)
  z.mixColumns
  for i in 0..<8:
    let fresh = z[i] xor r[i]
    res.rows[i] = if first: fresh else: res.rows[i] xor fresh

proc initBlock(b: var Block; h0: Digest; index: byte) =
  var msg {.noinit.}: array[33, byte]
  copyMem(addr msg, unsafeAddr h0, 32)
  msg[32] = index
  let d = sha256(msg)
  for k in 0..<8: bigEndian32(addr b.words[k], unsafeAddr d[4 * k])
  for k in 8..<Words:
    b.words[k] = b.words[k - 8] + (b.words[k - 3] and 0xffff) * 40503 + (b.words[k - 1] shr 16) * 69069

proc deriveTag(password: int; rng: var Lcg): Digest =
  var msg {.noinit.}: array[36, byte]
  msg[0] = byte(password)
  msg[1] = byte(Blocks * 256 div 1024)
  msg[2] = Passes
  msg[3] = 1
  for i in 4..<msg.len: msg[i] = byte(rng.next and 255)
  let h0 = sha256(msg)
  var b {.noinit.}: array[Blocks, Block]
  b[0].initBlock(h0, 0)
  b[1].initBlock(h0, 1)
  for pass in 0..<Passes:
    for idx in (if pass == 0: 2 else: 0)..<Blocks:
      let prev = (idx + Blocks - 1) mod Blocks
      let r =
        if pass == 0 and idx < Blocks div 2: # data-independent half pass
          (uint32(pass * 131 + idx) * 40503 + 12345) * 69069
        else:
          b[prev].words[0]
      let r16 = int(r shr 16)
      let x = (r16 * r16) shr 16
      let area = if pass == 0: idx - 1 else: Blocks - 2
      let back = area - 1 - ((area * x) shr 16)
      let other = if pass == 0: back else: (idx + 1 + back) mod Blocks
      fill(b[prev], b[other], b[idx], pass == 0)
  var bytes {.noinit.}: array[Words * 4, byte]
  for i in 0..<Words: bigEndian32(addr bytes[4 * i], addr b[Blocks - 1].words[i])
  sha256(bytes)

# ---- lattice polynomial product modulo x^N + 1; a product of two residues fits 32 bits ----
proc power(b, e: uint32): uint32 =
  var b = b
  var e = e
  result = 1
  while e > 0:
    if (e and 1) == 1: result = result * b mod Q
    b = b * b mod Q
    e = e shr 1

# first * w^i
proc powers(first, w: uint32): Poly {.noinit.} =
  var p = first
  for x in result.mitems:
    x = p
    p = p * w mod Q

# The powers of `w` that the stage with butterflies of width `half` needs stand from `half` on.
proc rootsOf(w: uint32): Poly {.noinit.} =
  let all = powers(1, w)
  var half = N div 2
  while half > 0:
    for k in 0..<half: result[half + k] = all[k * (N div 2 div half)]
    half = half div 2

proc `*`(a, b: Poly): Poly {.noinit.} =
  for i in 0..<N: result[i] = a[i] * b[i] mod Q

proc ntt(a: var Poly; roots: Poly) =
  for i in 0..<N:
    let j = int(reverseBits(uint8(i))) # N is 2^8
    if i < j: swap(a[i], a[j])
  var half = 1
  while half < N:
    for i in countup(0, N - 1, 2 * half):
      for k in 0..<half:
        let u = a[i + k]
        let v = a[i + k + half] * roots[half + k] mod Q
        let sum = u + v
        let diff = u + Q - v
        a[i + k] = if sum < Q: sum else: sum - Q
        a[i + k + half] = if diff < Q: diff else: diff - Q
    half = half * 2

# x^N = -1, so the upper half of the plain product is taken off the lower one. All sums fit into 37 bits.
proc schoolbook(a, b: Poly): Poly {.noinit.} =
  var full: array[2 * N, int]
  for i in 0..<N:
    for j in 0..<N: full[i + j] += int(uint64(a[i]) * b[j])
  for i in 0..<N: result[i] = uint32(floorMod(full[i] - full[i + N], int(Q)))

proc main() =
  var rng = Lcg(state: 16001)
  var level {.noinit.}: array[Passwords * 32, byte] # the hashes of a level, one after the other
  template hashAt(i: int): Digest = cast[ptr Digest](addr level[32 * i])[]
  for i in 0..<Passwords: hashAt(i) = deriveTag(i, rng)
  var n = Passwords div 2
  while n > 0:
    for i in 0..<n: hashAt(i) = sha256(level.toOpenArray(64 * i, 64 * i + 63))
    n = n div 2

  var cs = 0'u64
  template fold(v: uint64) = cs = (cs * 131 + v) mod Mod
  for b in hashAt(0): fold(uint64(b))
  let psi = power(11, (Q - 1) div (2 * N))
  let psiInv = power(psi, Q - 2)
  let twist = powers(1, psi)
  let untwist = powers(power(N, Q - 2), psiInv)
  let roots = rootsOf(psi * psi mod Q)
  let invRoots = rootsOf(psiInv * psiInv mod Q)
  var ok = power(psi, N) == Q - 1
  for pair in 0..<Pairs:
    var a {.noinit.}, b {.noinit.}: Poly
    for v in a.mitems: v = rng.next mod Q
    for v in b.mitems: v = rng.next mod Q
    var x = a * twist
    var y = b * twist
    ntt(x, roots)
    ntt(y, roots)
    var c = x * y
    ntt(c, invRoots)
    c = c * untwist
    if pair < 2 and schoolbook(a, b) != c: ok = false
    for v in c: fold(v)
  fold(uint64(ok))
  echo "CHECKSUM=", cs

main()
