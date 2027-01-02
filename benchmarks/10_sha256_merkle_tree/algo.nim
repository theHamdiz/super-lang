# 10_sha256_merkle - 1024 leaves x 64 bytes, SHA-256 Merkle root; Lanes messages are hashed side by side
const
  Leaves = 1024
  Lanes = 16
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
  H0 = [
    0x6a09e667'u32, 0xbb67ae85'u32, 0x3c6ef372'u32, 0xa54ff53a'u32,
    0x510e527f'u32, 0x9b05688c'u32, 0x1f83d9ab'u32, 0x5be0cd19'u32]


{.push header: "<immintrin.h>".}
type Words {.importc: "__m512i".} = object  # one word of each message
proc load(p: ptr uint32): Words {.importc: "_mm512_loadu_epi32".}
proc store(p: ptr uint32; v: Words) {.importc: "_mm512_storeu_epi32".}
proc splat(v: uint32): Words {.importc: "_mm512_set1_epi32".}
proc `+`(a, b: Words): Words {.importc: "_mm512_add_epi32".}
proc `shr`(v: Words; n: cuint): Words {.importc: "_mm512_srli_epi32".}
proc rotr(v: Words; n: cint): Words {.importc: "_mm512_ror_epi32".}
proc bitwise(a, b, c: Words; truth: cint): Words {.importc: "_mm512_ternarylogic_epi32".}
{.pop.}

template xor3(a, b, c: Words): Words = bitwise(a, b, c, 0x96)
template choose(a, b, c: Words): Words = bitwise(a, b, c, 0xCA)
template majority(a, b, c: Words): Words = bitwise(a, b, c, 0xE8)

type
  State = array[8, Words]
  Messages = array[16, array[Lanes, uint32]]
  # Word `k` of node `i` is nodes[k][i].
  Nodes = array[8, array[Leaves, uint32]]

proc compress(st: var State; message: array[16, Words]) =
  var w {.noinit.}: array[64, Words]
  for i in 0..<16: w[i] = message[i]
  for i in 16..<64:
    let s0 = xor3(rotr(w[i - 15], 7), rotr(w[i - 15], 18), w[i - 15] shr 3)
    let s1 = xor3(rotr(w[i - 2], 17), rotr(w[i - 2], 19), w[i - 2] shr 10)
    w[i] = w[i - 16] + s0 + w[i - 7] + s1
  var (a, b, c, d) = (st[0], st[1], st[2], st[3])
  var (e, f, g, h) = (st[4], st[5], st[6], st[7])
  for i in 0..<64:
    let s1 = xor3(rotr(e, 6), rotr(e, 11), rotr(e, 25))
    let t1 = h + s1 + choose(e, f, g) + splat(K[i]) + w[i]
    let s0 = xor3(rotr(a, 2), rotr(a, 13), rotr(a, 22))
    let t2 = s0 + majority(a, b, c)
    h = g
    g = f
    f = e
    e = d + t1
    d = c
    c = b
    b = a
    a = t1 + t2
  for i, v in [a, b, c, d, e, f, g, h]: st[i] = st[i] + v

# Puts the SHA-256 of messages of 64 bytes at the nodes from `first`. The second block holds only the
# padding and the length in bits.
proc sha256(nodes: var Nodes; messages: Messages; first: int) =
  var st {.noinit.}: State
  var message {.noinit.}, padding {.noinit.}: array[16, Words]
  for i in 0..<8: st[i] = splat(H0[i])
  for i in 0..<16:
    message[i] = load(addr messages[i][0])
    padding[i] = splat(if i == 0: 0x80000000'u32 elif i == 15: 512 else: 0)
  st.compress(message)
  st.compress(padding)
  for i in 0..<8: store(addr nodes[i][first], st[i])

proc main() =
  var nodes {.noinit.}: Nodes
  var w {.noinit.}: Messages
  for i in countup(0, Leaves - 1, Lanes):
    for k in 0..<16:
      for l in 0..<Lanes:
        var word = 0'u32
        for b in 0..<4: word = word shl 8 or uint32((i + l) * 131 + (4 * k + b) * 17) and 255
        w[k][l] = word
    nodes.sha256(w, i)
  var n = Leaves
  while n > 1:
    # An odd node at the end is paired with itself.
    if n mod 2 == 1:
      for row in nodes.mitems: row[n] = row[n - 1]
    for i in countup(0, n - 1, 2 * Lanes):
      for k in 0..<8:
        for l in 0..<Lanes:
          w[k][l] = nodes[k][i + 2 * l]
          w[k + 8][l] = nodes[k][i + 2 * l + 1]
      nodes.sha256(w, i div 2)
    n = (n + 1) div 2
  var cs = 0
  for row in nodes:
    for shift in [24, 16, 8, 0]: cs = cs *% 131 +% int(row[0] shr shift and 255)
  echo "CHECKSUM=", cs

main()
