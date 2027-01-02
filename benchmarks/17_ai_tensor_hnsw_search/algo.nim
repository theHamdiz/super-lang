# 17_ai_tensor_hnsw_search - fixed-point (Q10) transformer blocks (causal attention, softmax,
# ReLU FFN, RMS norm) on 12 sequences, then brute-force top-10 cosine search over 4096 unit
# vectors of dim 32 with the pooled embeddings as queries. Integers only.
import std/math

const
  Mod = 1_000_000_007
  Bias = 1 shl 40
  D = 32
  T = 16
  FF = 64
  Layers = 2
  Seqs = 12
  Vectors = 4096
  K = 10
  P = 2147483647'u32
  Lanes = 32 # random numbers drawn side by side

type
  # The next `Lanes` numbers, and the factor that leads to those after them.
  Lcg = object
    next: array[Lanes, uint32]
    jump: uint32
  Vec = array[D, int16]
  Matrix[E; N, M: static int] = array[N, array[M, E]]
  Hidden = Matrix[int32, T, D]
  Layer = object
    wq, wk, wv, wo: Matrix[int16, D, D]
    w1: Matrix[int16, D, FF]
    w2: Matrix[int16, FF, D]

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

# Fills `rows` with numbers from -half to half.
proc draw[N, M: static int](r: var Lcg; rows: var Matrix[int16, N, M]; half: static int32) {.inline.} =
  for row in rows.mitems:
    for i in countup(0, M - 1, Lanes):
      for l in 0..<Lanes:
        row[i + l] = int16(int32(r.next[l] mod uint32(2 * half + 1)) - half)
        r.next[l] = mulmod(r.next[l], r.jump)

# Exact, as a float holds every `n` here.
proc isqrt(n: int): int32 {.inline.} = int32(sqrt(float(n)))

# exp(-f/1024) in Q10 for f in 0..1024 via 6-term Taylor series.
proc expFrac(f: int32): int32 {.inline.} =
  var term, sum = 1024'i32
  for k in 1'i32..6:
    term = ((term * f) shr 10) div k
    sum += (if (k and 1) == 1: -term else: term)
  max(sum, 0)

# exp(x) in Q10 for x <= 0, without a branch, so that a row of them is worked out side by side; `e1` is exp(-1).
proc expQ(x, e1: int32): int32 {.inline.} =
  let n = -x shr 10
  result = expFrac(-x and 1023)
  for i in 0'i32..<15: result = if i < n: (result * e1) shr 10 else: result
  if n >= 16: result = 0

# y = x * w shr 10
proc matmul[I, O: static int](x: Matrix[int32, T, I]; w: Matrix[int16, I, O]; y: var Matrix[int32, T, O]) =
  for t in 0..<T:
    var s: array[O, int32]
    for i in 0..<I:
      for o in 0..<O: s[o] += x[t][i] * int32(w[i][o])
    for o in 0..<O: y[t][o] = s[o] shr 10

proc addNorm(h: var Hidden; more: Hidden) =
  for t in 0..<T:
    var ss = 0
    for d in 0..<D:
      h[t][d] += more[t][d]
      ss += int(h[t][d]) * int(h[t][d])
    let inv = (1 shl 20) div (int(isqrt(ss div D)) + 1)
    for d in 0..<D: h[t][d] = int32((int(h[t][d]) * inv) shr 10)

proc apply(ly: Layer; h: var Hidden; e1: int32) =
  var q {.noinit.}, k {.noinit.}, v {.noinit.}, at {.noinit.}, o {.noinit.}: Hidden
  var f {.noinit.}: Matrix[int32, T, FF]
  matmul(h, ly.wq, q)
  matmul(h, ly.wk, k)
  matmul(h, ly.wv, v)
  for t in 0..<T:
    var score {.noinit.}, prob {.noinit.}: array[T, int32]
    var best = low(int32)
    var sum = 0'i32
    var mix: array[D, int32]
    for j in 0..<T:
      var s = 0'i32
      for d in 0..<D: s += q[t][d] * k[j][d]
      score[j] = if j <= t: s shr 13 else: -(1 shl 30) # what comes later gets no weight
      best = max(best, score[j])
    for j in 0..<T:
      prob[j] = expQ(score[j] - best, e1)
      sum += prob[j]
    for j in 0..t:
      let p = prob[j] * 1024 div sum
      for d in 0..<D: mix[d] += p * v[j][d]
    for d in 0..<D: at[t][d] = mix[d] shr 10
  matmul(at, ly.wo, o)
  addNorm(h, o)
  matmul(h, ly.w1, f)
  for row in f.mitems:
    for x in row.mitems: x = max(x, 0)
  matmul(f, ly.w2, o)
  addNorm(h, o)

proc dot(a, b: Vec): int32 {.inline.} =
  for d in 0..<D: result += int32(a[d]) * int32(b[d])

proc normalize(v: var Vec) =
  let inv = (1'i32 shl 20) div (isqrt(dot(v, v)) + 1)
  for x in v.mitems: x = int16((int32(x) * inv) shr 10)

var layers: array[Layers, Layer]
var db: Matrix[int16, Vectors, D]

proc main() =
  var rng = initLcg(17017)
  let e1 = expFrac(1024)
  for ly in layers.mitems:
    rng.draw(ly.wq, 128)
    rng.draw(ly.wk, 128)
    rng.draw(ly.wv, 128)
    rng.draw(ly.wo, 128)
    rng.draw(ly.w1, 128)
    rng.draw(ly.w2, 128)
  rng.draw(db, 1024)
  for row in db.mitems: normalize(row)

  var cs = 0
  template fold(v: int) = cs = (cs * 131 + v + Bias) mod Mod
  for _ in 0..<Seqs:
    var start {.noinit.}: Matrix[int16, T, D]
    rng.draw(start, 1024)
    var h {.noinit.}: Hidden
    for t in 0..<T:
      for d in 0..<D: h[t][d] = start[t][d]
    for ly in layers: ly.apply(h, e1)
    var query: Vec
    for d in 0..<D:
      var sum = 0'i32
      for t in 0..<T: sum += h[t][d]
      query[d] = int16(sum shr 4)
      fold(int(query[d]))
    normalize(query)
    var topScore, topIndex: array[K, int32]
    for s in topScore.mitems: s = low(int32)
    for i in 0..<Vectors:
      let score = dot(query, db[i])
      if score <= topScore[K - 1]: continue
      var p = K - 1
      while p > 0 and topScore[p - 1] < score:
        topScore[p] = topScore[p - 1]
        topIndex[p] = topIndex[p - 1]
        dec p
      topScore[p] = score
      topIndex[p] = int32(i)
    for j in 0..<K:
      fold(topIndex[j])
      fold(topScore[j])
  echo "CHECKSUM=", cs

main()
