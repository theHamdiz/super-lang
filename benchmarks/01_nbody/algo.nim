# 01_nbody - 64 bodies x 500 steps, soft gravity, SoA
import std/math

const
  N = 64
  Steps = 500
  Dt = 0.001
  Soft = 0.01

type
  Lcg = object
    state: uint64
  Vec = array[N, float]

proc nextF(r: var Lcg): float {.inline.} =
  r.state = (r.state * 1103515245 + 12345) mod 2147483648'u64
  float(r.state) / 2147483648.0

proc main() =
  var rng = Lcg(state: 12648430)
  var x, y, vx, vy, m: Vec
  for i in 0..<N:
    x[i] = rng.nextF * 2.0 - 1.0
    y[i] = rng.nextF * 2.0 - 1.0
    vx[i] = (rng.nextF - 0.5) * 0.01
    vy[i] = (rng.nextF - 0.5) * 0.01
    m[i] = 0.5 + rng.nextF

  for _ in 0..<Steps:
    # The inner loop goes over the bodies that are pulled: it has no sum in it and fits vectors.
    var ax, ay: Vec
    for j in 0..<N:
      let (xj, yj, mj) = (x[j], y[j], m[j])
      for i in 0..<N:
        let dx = xj - x[i]
        let dy = yj - y[i]
        let inv = 1.0 / sqrt(dx * dx + dy * dy + Soft)
        let pull = mj * inv * inv * inv
        ax[i] += dx * pull
        ay[i] += dy * pull
    for i in 0..<N:
      vx[i] += ax[i] * Dt
      vy[i] += ay[i] * Dt
    for i in 0..<N:
      x[i] += vx[i] * Dt
      y[i] += vy[i] * Dt

  var cs = 0
  for i in 0..<N:
    cs += int(floor(x[i] * 1000.0))
    cs += int(floor(y[i] * 1000.0))
    cs += int(floor(vx[i] * 1e6))
  echo "CHECKSUM=", cs

main()
