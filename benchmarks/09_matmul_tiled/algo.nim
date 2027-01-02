# 09_matmul_tiled - 256x256 float64 cache-tiled multiply
import std/math

const
  N = 256
  Tile = 32
  Lanes = 8
  Rows = 4
  Cols = Tile div Lanes

{.push header: "<immintrin.h>".}
type Reals {.importc: "__m512d".} = object
proc load(p: ptr float): Reals {.importc: "_mm512_loadu_pd".}
proc store(p: ptr float; v: Reals) {.importc: "_mm512_storeu_pd".}
proc splat(v: float): Reals {.importc: "_mm512_set1_pd".}
proc mulAdd(a, b, c: Reals): Reals {.importc: "_mm512_fmadd_pd".}
{.pop.}

type
  Matrix = array[N * N, float]
  TileOfB = array[Tile, array[Cols, Reals]]

# Adds the product of Rows rows of a tile of A and the tile `b` to C; the sums stay in registers.
proc multiply(a: Matrix; b: TileOfB; c: var Matrix; i, kk, jj: int) =
  var sum {.noinit.}: array[Rows, array[Cols, Reals]]
  for r in 0..<Rows:
    for v in 0..<Cols: sum[r][v] = load(addr c[(i + r) * N + jj + v * Lanes])
  for k in 0..<Tile:
    for r in 0..<Rows:
      let ark = splat(a[(i + r) * N + kk + k])
      for v in 0..<Cols: sum[r][v] = mulAdd(ark, b[k][v], sum[r][v])
  for r in 0..<Rows:
    for v in 0..<Cols: store(addr c[(i + r) * N + jj + v * Lanes], sum[r][v])

proc main() =
  var a {.global, noinit.}, b {.global, noinit.}, c {.global, noinit.}: Matrix
  for i in 0'i32 ..< N * N:
    a[i] = float(i * 17 mod 100) / 100.0
    b[i] = float(i * 31 mod 100) / 100.0
    c[i] = 0.0

  for jj in countup(0, N - 1, Tile):
    for kk in countup(0, N - 1, Tile):
      # Rows of B lie 2 KiB apart and would push each other out of the cache, so the tile gets its own place.
      var tile {.noinit.}: TileOfB
      for k in 0..<Tile:
        for v in 0..<Cols: tile[k][v] = load(addr b[(kk + k) * N + jj + v * Lanes])
      for i in countup(0, N - 1, Rows): multiply(a, tile, c, i, kk, jj)

  var fro = 0.0
  for v in c: fro += v * v
  echo "CHECKSUM=", int(floor(sqrt(fro) * 1000.0))

main()
