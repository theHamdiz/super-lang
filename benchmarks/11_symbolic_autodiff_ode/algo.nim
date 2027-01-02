# 11_symbolic_autodiff_ode - 20k random expressions: simplify + forward dual AD,
# then dual-RK4 sensitivities of a stiff-ish ODE
import std/math

const
  Exprs = 20000
  Points = 7
  Lanes = 8                          # the points, filled up to a full vector
  Traj = 1024
  Steps = 1000
  MaxNodes = 64
  Leaf = [0.0, 1.0, 2.0, 0.5, -1.0]

type
  Op = enum
    opConst, opVar, opAdd, opSub, opMul, opNeg, opSin
  Dual = object
    v, d: float
  Tree = object
    op: array[MaxNodes, Op]
    a, b: array[MaxNodes, uint8]
    c: array[MaxNodes, float]
    len: int
  Lane = array[Lanes, float]
  Duals = object
    v, d: Lane
  Forcing = tuple[sine, halfCos: float]
  Ensemble = array[Traj, float]
  Lcg = object
    state: uint64

const Kinds = [opAdd, opAdd, opAdd, opAdd, opSub, opMul, opMul, opMul, opNeg, opSin]

proc next(r: var Lcg): int {.inline.} =
  r.state = (r.state * 1103515245 + 12345) mod 2147483648'u64
  int(r.state shr 8)

# ---- dual numbers ----
proc dual(v, d: float): Dual {.inline.} = Dual(v: v, d: d)
proc `+`(a, b: Dual): Dual {.inline.} = dual(a.v + b.v, a.d + b.d)
proc `-`(a, b: Dual): Dual {.inline.} = dual(a.v - b.v, a.d - b.d)
proc `*`(a, b: Dual): Dual {.inline.} = dual(a.v * b.v, a.v * b.d + a.d * b.v)
proc `-`(a: Dual): Dual {.inline.} = dual(-a.v, -a.d)
proc `*`(a: Dual; k: float): Dual {.inline.} = dual(a.v * k, a.d * k)
proc `+`(a: Dual; k: float): Dual {.inline.} = dual(a.v + k, a.d)

proc fma(x, y, z: float): float {.importc, header: "<math.h>".}
proc rint(x: float): float {.importc, header: "<math.h>".}

# Sine and cosine without a branch, so that all points go through it side by side: the quarter turn n is
# taken off (pi/2 in two parts, exact for |x| < 1e6), then polynomials on [-pi/4, pi/4].
proc sin(a: Dual): Dual {.inline.} =
  let n = rint(a.v * 0.6366197723675814)
  let r = fma(-n, 6.123233995736766e-17, fma(-n, 1.5707963267948966, a.v))
  let z = r * r
  let s = r + r * z * (-1.66666666666666324348e-01 + z * (8.33333333332248946124e-03 +
    z * (-1.98412698298579493134e-04 + z * (2.75573137070700676789e-06 + z * (-2.50507602534068634195e-08 +
    z * 1.58969099521155010221e-10)))))
  let c = 1.0 - 0.5 * z + z * z * (4.16666666666666019037e-02 + z * (-1.38888888888741095749e-03 +
    z * (2.48015872894767294178e-05 + z * (-2.75573143513906633035e-07 + z * (2.08757232129817482790e-09 -
    z * 1.13596475577881948265e-11)))))
  let q = int(n)
  let sine = if (q and 1) != 0: c else: s
  let cosine = if (q and 1) != 0: s else: c
  dual(if (q and 2) != 0: -sine else: sine, a.d * (if ((q + 1) and 2) != 0: -cosine else: cosine))

# ---- expression trees: children always come before their parent ----
proc push(t: var Tree; op: Op; a = 0; b = 0; c = 0.0): int {.inline.} =
  result = t.len
  inc t.len
  t.op[result] = op
  t.a[result] = uint8(a)
  t.b[result] = uint8(b)
  t.c[result] = c

proc isConst(t: Tree; i: int; c: float): bool {.inline.} =
  t.op[i] == opConst and t.c[i] == c

proc gen(t: var Tree; rng: var Lcg; depth: int): int =
  let k = rng.next mod 10
  if k < 2 or depth == 0:
    let m = rng.next mod 8
    return if m < 3: t.push(opVar) else: t.push(opConst, c = Leaf[m - 3])
  let a = t.gen(rng, depth - 1)
  let b = if k < 8: t.gen(rng, depth - 1) else: 0
  t.push(Kinds[k], a, b)

# Rewrites one node; `l` and `r` are the already simplified children.
proc simplifyNode(s: var Tree; op: Op; c: float; l, r: int): int =
  template bothConst: bool = s.op[l] == opConst and s.op[r] == opConst
  case op
  of opConst: s.push(opConst, c = c)
  of opVar: s.push(opVar)
  of opAdd:
    if s.isConst(l, 0.0): r
    elif s.isConst(r, 0.0): l
    elif bothConst: s.push(opConst, c = s.c[l] + s.c[r])
    else: s.push(opAdd, l, r)
  of opSub:
    if s.isConst(r, 0.0): l
    elif bothConst: s.push(opConst, c = s.c[l] - s.c[r])
    elif l == r: s.push(opConst)
    else: s.push(opSub, l, r)
  of opMul:
    if s.isConst(l, 0.0) or s.isConst(r, 0.0): s.push(opConst)
    elif s.isConst(l, 1.0): r
    elif s.isConst(r, 1.0): l
    elif bothConst: s.push(opConst, c = s.c[l] * s.c[r])
    else: s.push(opMul, l, r)
  of opNeg:
    if s.op[l] == opConst: s.push(opConst, c = -s.c[l])
    elif s.op[l] == opNeg: int(s.a[l])
    else: s.push(opNeg, l)
  of opSin:
    if s.isConst(l, 0.0): s.push(opConst)
    else: s.push(opSin, l)

proc simplify(t: Tree; s: var Tree; rep: var array[MaxNodes, int]) =
  s.len = 0
  for i in 0..<t.len:
    rep[i] = s.simplifyNode(t.op[i], t.c[i], rep[t.a[i]], rep[t.b[i]])

# Values and derivatives of every node at all the points: each node is decoded once.
proc eval(t: Tree; x: Lane; e: var array[MaxNodes, Duals]) =
  for i in 0..<t.len:
    template a: Dual = dual(e[t.a[i]].v[p], e[t.a[i]].d[p])
    template b: Dual = dual(e[t.b[i]].v[p], e[t.b[i]].d[p])
    template each(value: untyped) =
      var res {.noinit.}: Duals
      for p {.inject.} in 0..<Lanes:
        let r = value
        res.v[p] = r.v
        res.d[p] = r.d
      e[i] = res
    case t.op[i]
    of opConst: each dual(t.c[i], 0.0)
    of opVar: each dual(x[p], 1.0)
    of opAdd: each a + b
    of opSub: each a - b
    of opMul: each a * b
    of opNeg: each -a
    of opSin: each sin(a)

# ---- y' = -lam (y - sin t) + cos(t) / 2 ----
proc forcing(t: float): Forcing = (sin(t), 0.5 * cos(t))

proc rhs(f: Forcing; y, lam: Dual): Dual {.inline.} =
  -(lam * (y + -f.sine)) + f.halfCos

# One step of all trajectories at once: they share the time, and so the forcing.
proc rk4Step(t, h: float; lam: Ensemble; yv, yd: var Ensemble) =
  let hh = 0.5 * h
  let h6 = h / 6.0
  let f1 = forcing(t)
  let f2 = forcing(t + hh)
  let f4 = forcing(t + h)
  for j in 0..<Traj:
    let ld = dual(lam[j], 1.0)
    let y = dual(yv[j], yd[j])
    let k1 = rhs(f1, y, ld)
    let k2 = rhs(f2, y + k1 * hh, ld)
    let k3 = rhs(f2, y + k2 * hh, ld)
    let k4 = rhs(f4, y + k3 * h, ld)
    let next = y + (k1 + k2 * 2.0 + k3 * 2.0 + k4) * h6
    yv[j] = next.v
    yd[j] = next.d

proc drifted(a, b: float): bool {.inline.} =
  abs(a - b) > 0.000000001 * (1.0 + abs(a))

proc main() =
  var rng = Lcg(state: 20240611)
  var t, s: Tree
  var rep: array[MaxNodes, int]
  var ev, sev: array[MaxNodes, Duals]
  var x: Lane
  for p in 0..<Lanes: x[p] = float(p - 3) / 4.0
  var origNodes, simpNodes, mismatch = 0
  var accV, accD = 0.0
  for _ in 0..<Exprs:
    t.len = 0
    discard t.gen(rng, 4)
    t.simplify(s, rep)
    origNodes += t.len
    simpNodes += s.len
    let last = t.len - 1
    t.eval(x, ev)
    s.eval(x, sev)
    for p in 0..<Points:
      let vs = sev[rep[last]].v[p]
      let ds = sev[rep[last]].d[p]
      if drifted(ev[last].v[p], vs): inc mismatch
      if drifted(ev[last].d[p], ds): inc mismatch
      accV += vs
      accD += ds

  const h = 0.002
  var lam, yv, yd: Ensemble
  for j in 0..<Traj:
    lam[j] = 10.0 + float(j) * 0.25
    yv[j] = 1.0
  for k in 0..<Steps: rk4Step(float(k) * h, h, lam, yv, yd)
  let sumY = sum(yv)
  let sumDy = sum(yd)

  let q = int(floor(accV * 10000.0))
  let qd = int(floor(accD * 10000.0))
  let y1 = int(floor(sumY * 1000000.0))
  let y2 = int(floor(sumDy * 1000000000.0))
  echo "CHECKSUM=", origNodes + simpNodes * 7 + mismatch * 13 + q * 3 + qd * 5 + y1 * 11 + y2 * 17

main()
