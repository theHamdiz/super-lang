# 12_sparse_fem_fft - 128x128 reaction-Poisson CSR, Jacobi-PCG x20, 2D FFT low-pass bank
import std/math

const
  G = 128
  N = G * G
  Iters = 20
  Levels = 7
  Lanes = 8

type
  F64x8 {.importc: "__m512d", header: "<immintrin.h>".} = object
  Vector = array[N, float]
  # Every matrix entry is a multiple of 1/4, so a float32 holds it exactly; a column number fits 16 bits.
  Csr = object
    len: int
    indptr: array[N + 1, uint32]
    indices: array[5 * N, uint16]
    values: array[5 * N, float32]
    diag: array[N, float32]
  Fft = object
    bitrev: array[G, int]
    wr, wi: array[Levels, array[G div 2, float]]

proc splat(x: float): F64x8 {.importc: "_mm512_set1_pd", header: "<immintrin.h>".}
proc `+`(a, b: F64x8): F64x8 {.importc: "_mm512_add_pd", header: "<immintrin.h>".}
proc `-`(a, b: F64x8): F64x8 {.importc: "_mm512_sub_pd", header: "<immintrin.h>".}
proc `*`(a, b: F64x8): F64x8 {.importc: "_mm512_mul_pd", header: "<immintrin.h>".}

proc buildSystem(m: var Csr) =
  template entry(col: int; v: float32) =
    m.indices[m.len] = uint16(col)
    m.values[m.len] = v
    inc m.len
  for i in 0..<N:
    let row = i div G
    let col = i mod G
    let d = float32(4.0 + float(i * 37 mod 11) * 0.25)
    m.diag[i] = d
    if row > 0: entry(i - G, -1.0)
    if col > 0: entry(i - 1, -1.0)
    entry(i, d)
    if col < G - 1: entry(i + 1, -1.0)
    if row < G - 1: entry(i + G, -1.0)
    m.indptr[i + 1] = uint32(m.len)

proc matvec(m: Csr; x: Vector; res: var Vector) =
  for r in 0..<N:
    var s = 0.0
    for k in m.indptr[r]..<m.indptr[r + 1]:
      s += float(m.values[k]) * x[m.indices[k]]
    res[r] = s

# Sums in 32 lanes, so that the additions do not wait for each other.
proc dot(a, b: Vector): float =
  var lane: array[4 * Lanes, float]
  for i in countup(0, N - 1, 4 * Lanes):
    for l in 0..<4 * Lanes: lane[l] += a[i + l] * b[i + l]
  sum(lane)

proc step(alpha: float; m: Csr; p: Vector; ap, x, r: var Vector) =
  for i in 0..<N:
    x[i] += alpha * p[i]
    r[i] -= alpha * ap[i]
    ap[i] = r[i] / float(m.diag[i])

proc redirect(beta: float; z: Vector; p: var Vector) =
  for i in 0..<N: p[i] = z[i] + beta * p[i]

# Solves m * x = r from x = 0; r becomes the residual, whose squared norm is returned.
# `ap` holds m * p, then the preconditioned residual z.
proc pcg(m: Csr; x, r, p, ap: var Vector): float =
  step(0.0, m, p, ap, x, r)
  p = ap
  var rz = dot(r, ap)
  for _ in 0..<Iters:
    m.matvec(p, ap)
    step(rz / dot(p, ap), m, p, ap, x, r)
    let rzNew = dot(r, ap)
    redirect(rzNew / rz, ap, p)
    rz = rzNew
  dot(r, r)

proc initFft(): Fft =
  for i in 0..<G:
    var v = i
    for _ in 0..<Levels:
      result.bitrev[i] = result.bitrev[i] shl 1 or (v and 1)
      v = v shr 1
  for level in 0..<Levels:
    let half = 1 shl level
    let ang = 0.0 - 2.0 * PI / float(2 * half)
    for k in 0..<half:
      result.wr[level][k] = cos(ang * float(k))
      result.wi[level][k] = sin(ang * float(k))

# Radix-2 FFT along one axis, eight lines side by side: elements of a line are `step` apart, lines `next`.
proc fftAxis(f: Fft; re, im: var Vector; step, next: static int) =
  var tr {.noinit.}, ti {.noinit.}: array[G, F64x8]
  template lane(v: F64x8; l: int): float = cast[ptr array[Lanes, float]](addr v)[l]
  for line in countup(0, G - 1, Lanes):
    for i in 0..<G:
      for l in 0..<Lanes:
        tr[i].lane(l) = re[f.bitrev[i] * step + (line + l) * next]
        ti[i].lane(l) = im[f.bitrev[i] * step + (line + l) * next]
    for level in 0..<Levels:
      let half = 1 shl level
      for start in countup(0, G - 1, 2 * half):
        for k in 0..<half:
          let wr = splat(f.wr[level][k])
          let wi = splat(f.wi[level][k])
          let a = start + k
          let b = a + half
          let r = tr[b] * wr - ti[b] * wi
          let i = tr[b] * wi + ti[b] * wr
          tr[b] = tr[a] - r
          ti[b] = ti[a] - i
          tr[a] = tr[a] + r
          ti[a] = ti[a] + i
    for i in 0..<G:
      for l in 0..<Lanes:
        re[i * step + (line + l) * next] = tr[i].lane(l)
        im[i * step + (line + l) * next] = ti[i].lane(l)

proc fft2(f: Fft; re, im: var Vector) =
  f.fftAxis(re, im, 1, G)
  f.fftAxis(re, im, G, 1)

var
  system: Csr
  x, r, p, ap: Vector

proc main() =
  for i in 0..<N: r[i] = float((i * 7 + (i div G) * 13) mod 17 - 8) / 8.0
  buildSystem(system)
  let res = sqrt(system.pcg(x, r, p, ap))
  let norm = sqrt(dot(x, x))

  # The solver is done: its vectors now hold the spectrum of x and its filtered copy.
  template sre: Vector = x
  template sim: Vector = r
  template fre: Vector = p
  template fim: Vector = ap
  let fft = initFft()
  zeroMem(addr sim, sizeof(sim))
  fft.fft2(sre, sim)

  var energy, corner = 0.0
  for cut in [64, 256, 1024]:
    for k in 0..<N:
      let ky = k div G
      let kx = k mod G
      let fy = if ky <= G div 2: ky else: G - ky
      let fx = if kx <= G div 2: kx else: G - kx
      let kept = fx * fx + fy * fy <= cut
      fre[k] = if kept: sre[k] / float(N) else: 0.0
      fim[k] = if kept: sim[k] / float(N) else: 0.0
    fft.fft2(fim, fre)               # with the parts exchanged it is the inverse transform
    energy += dot(fre, fre)
    corner += fre[0] + fre[N div 2 + G div 2] + fre[N - 1]

  echo "CHECKSUM=", int(floor(norm * 1000000.0)) + int(floor(energy * 1000.0)) +
    int(floor(corner * 1000000.0)) + int(floor(res * 1000000000.0))

main()
