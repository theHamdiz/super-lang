/* 11_symbolic_autodiff_ode — 20k random expressions: simplify + forward dual AD,
   then dual-RK4 sensitivities of a stiff-ish ODE */
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.floor
import kotlin.math.sin

const val OP_CONST = 0
const val OP_VAR = 1
const val OP_ADD = 2
const val OP_SUB = 3
const val OP_MUL = 4
const val OP_NEG = 5
const val OP_SIN = 6
const val EXPRS = 20000
const val POINTS = 7
const val TRAJ = 1024
const val STEPS = 1000
const val MAXN = 64
val LEAF = doubleArrayOf(0.0, 1.0, 2.0, 0.5, -1.0)

val KINDS = intArrayOf(OP_ADD, OP_ADD, OP_ADD, OP_ADD, OP_SUB, OP_MUL, OP_MUL, OP_MUL, OP_NEG, OP_SIN)

var rng = 20240611
fun pick(n: Int): Int {
    rng = (rng * 1103515245 + 12345) and 0x7fffffff
    return (rng shr 8) % n
}

class Tree {
    val op = IntArray(MAXN)
    val a = IntArray(MAXN)
    val b = IntArray(MAXN)
    val cv = DoubleArray(MAXN)
    var cnt = 0
}

fun gen(t: Tree, depth: Int): Int {
    val k = pick(10)
    if (k < 2 || depth == 0) {
        val m = pick(8)
        return if (m < 3) push(t, OP_VAR, 0, 0, 0.0) else push(t, OP_CONST, 0, 0, LEAF[m - 3])
    }
    val a = gen(t, depth - 1)
    val b = if (k < 8) gen(t, depth - 1) else 0
    return push(t, KINDS[k], a, b, 0.0)
}

fun isConst(s: Tree, i: Int, c: Double) = s.op[i] == OP_CONST && s.cv[i] == c

fun push(s: Tree, kind: Int, a: Int, b: Int, c: Double): Int {
    val n = s.cnt++
    s.op[n] = kind
    s.a[n] = a
    s.b[n] = b
    s.cv[n] = c
    return n
}

fun simpNode(s: Tree, kind: Int, cv: Double, l: Int, r: Int): Int {
    when (kind) {
        OP_CONST -> return push(s, OP_CONST, 0, 0, cv)
        OP_VAR -> return push(s, OP_VAR, 0, 0, 0.0)
        OP_ADD -> {
            if (isConst(s, l, 0.0)) return r
            if (isConst(s, r, 0.0)) return l
            if (s.op[l] == OP_CONST && s.op[r] == OP_CONST) return push(s, OP_CONST, 0, 0, s.cv[l] + s.cv[r])
            return push(s, OP_ADD, l, r, 0.0)
        }
        OP_SUB -> {
            if (isConst(s, r, 0.0)) return l
            if (s.op[l] == OP_CONST && s.op[r] == OP_CONST) return push(s, OP_CONST, 0, 0, s.cv[l] - s.cv[r])
            if (l == r) return push(s, OP_CONST, 0, 0, 0.0)
            return push(s, OP_SUB, l, r, 0.0)
        }
        OP_MUL -> {
            if (isConst(s, l, 0.0) || isConst(s, r, 0.0)) return push(s, OP_CONST, 0, 0, 0.0)
            if (isConst(s, l, 1.0)) return r
            if (isConst(s, r, 1.0)) return l
            if (s.op[l] == OP_CONST && s.op[r] == OP_CONST) return push(s, OP_CONST, 0, 0, s.cv[l] * s.cv[r])
            return push(s, OP_MUL, l, r, 0.0)
        }
        OP_NEG -> {
            if (s.op[l] == OP_CONST) return push(s, OP_CONST, 0, 0, -s.cv[l])
            if (s.op[l] == OP_NEG) return s.a[l]
            return push(s, OP_NEG, l, 0, 0.0)
        }
        else -> {
            if (isConst(s, l, 0.0)) return push(s, OP_CONST, 0, 0, 0.0)
            return push(s, OP_SIN, l, 0, 0.0)
        }
    }
}

fun simplify(t: Tree, s: Tree, rep: IntArray) {
    s.cnt = 0
    for (i in 0 until t.cnt) rep[i] = simpNode(s, t.op[i], t.cv[i], rep[t.a[i]], rep[t.b[i]])
}

/** Value and derivative of every node at all the points; those of one node stand side by side. */
fun evalDuals(t: Tree, ev: DoubleArray, ed: DoubleArray) {
    for (i in 0 until t.cnt) {
        val at = i * POINTS
        val end = at + POINTS
        val a = t.a[i] * POINTS - at
        val b = t.b[i] * POINTS - at
        when (t.op[i]) {
            OP_CONST -> {
                val c = t.cv[i]
                for (j in at until end) {
                    ev[j] = c
                    ed[j] = 0.0
                }
            }
            OP_VAR -> for (j in at until end) {
                ev[j] = (j - at - 3) / 4.0
                ed[j] = 1.0
            }
            OP_ADD -> for (j in at until end) {
                ev[j] = ev[j + a] + ev[j + b]
                ed[j] = ed[j + a] + ed[j + b]
            }
            OP_SUB -> for (j in at until end) {
                ev[j] = ev[j + a] - ev[j + b]
                ed[j] = ed[j + a] - ed[j + b]
            }
            OP_MUL -> for (j in at until end) {
                val u = ev[j + a]
                val v = ev[j + b]
                ev[j] = u * v
                ed[j] = u * ed[j + b] + ed[j + a] * v
            }
            OP_NEG -> for (j in at until end) {
                ev[j] = -ev[j + a]
                ed[j] = -ed[j + a]
            }
            else -> for (j in at until end) {
                val u = ev[j + a]
                ev[j] = sin(u)
                ed[j] = cos(u) * ed[j + a]
            }
        }
    }
}

/** One step of all trajectories of y' = -lam (y - sin t) + cos(t) / 2: they share the time, and so the forcing. */
fun rk4Step(t: Double, h: Double, yv: DoubleArray, yd: DoubleArray) {
    val hh = 0.5 * h
    val h6 = h / 6.0
    val s1 = sin(t)
    val s2 = sin(t + hh)
    val s4 = sin(t + h)
    val c1 = 0.5 * cos(t)
    val c2 = 0.5 * cos(t + hh)
    val c4 = 0.5 * cos(t + h)
    for (j in 0 until TRAJ) {
        val lam = 10.0 + j * 0.25
        val v = yv[j]
        val d = yd[j]
        val v1 = v - s1
        val k1v = c1 - lam * v1
        val k1d = -(lam * d + v1)
        val v2 = v + k1v * hh - s2
        val k2v = c2 - lam * v2
        val k2d = -(lam * (d + k1d * hh) + v2)
        val v3 = v + k2v * hh - s2
        val k3v = c2 - lam * v3
        val k3d = -(lam * (d + k2d * hh) + v3)
        val v4 = v + k3v * h - s4
        val k4v = c4 - lam * v4
        val k4d = -(lam * (d + k3d * h) + v4)
        yv[j] = v + (k1v + k2v * 2.0 + k3v * 2.0 + k4v) * h6
        yd[j] = d + (k1d + k2d * 2.0 + k3d * 2.0 + k4d) * h6
    }
}

fun differs(a: Double, b: Double) = abs(a - b) > 0.000000001 * (1.0 + abs(a))

fun main() {
    val t = Tree()
    val s = Tree()
    val rep = IntArray(MAXN)
    val ev = DoubleArray(MAXN * POINTS)
    val ed = DoubleArray(MAXN * POINTS)
    val sev = DoubleArray(MAXN * POINTS)
    val sed = DoubleArray(MAXN * POINTS)
    var origNodes = 0L
    var simpNodes = 0L
    var mismatch = 0L
    var accV = 0.0
    var accD = 0.0
    repeat(EXPRS) {
        t.cnt = 0
        gen(t, 4)
        simplify(t, s, rep)
        origNodes += t.cnt
        simpNodes += s.cnt
        evalDuals(t, ev, ed)
        evalDuals(s, sev, sed)
        val root = (t.cnt - 1) * POINTS
        val simple = rep[t.cnt - 1] * POINTS
        for (p in 0 until POINTS) {
            if (differs(ev[root + p], sev[simple + p])) mismatch++
            if (differs(ed[root + p], sed[simple + p])) mismatch++
            accV += sev[simple + p]
            accD += sed[simple + p]
        }
    }

    val yv = DoubleArray(TRAJ) { 1.0 }
    val yd = DoubleArray(TRAJ)
    for (k in 0 until STEPS) rk4Step(k * 0.002, 0.002, yv, yd)
    var sumY = 0.0
    var sumDy = 0.0
    for (j in 0 until TRAJ) {
        sumY += yv[j]
        sumDy += yd[j]
    }

    val q = floor(accV * 10000.0).toLong()
    val qd = floor(accD * 10000.0).toLong()
    val y1 = floor(sumY * 1000000.0).toLong()
    val y2 = floor(sumDy * 1000000000.0).toLong()
    val cs = origNodes + simpNodes * 7 + mismatch * 13 + q * 3 + qd * 5 + y1 * 11 + y2 * 17
    println("CHECKSUM=$cs")
}
