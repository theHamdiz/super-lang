/* 01_nbody — 64 bodies × 500 steps, soft gravity, SoA */
import kotlin.math.floor
import kotlin.math.sqrt

const val N = 64
const val STEPS = 500
const val DT = 0.001
const val SOFT = 0.01

var rng = 12648430

fun nextF(): Double {
    rng = (rng * 1103515245 + 12345) and 0x7fffffff
    return rng / 2147483648.0
}

fun step(x: DoubleArray, y: DoubleArray, vx: DoubleArray, vy: DoubleArray, m: DoubleArray) {
    for (i in 0 until N) {
        val xi = x[i]
        val yi = y[i]
        var ax = 0.0
        var ay = 0.0
        // For j = i both differences are 0 and nothing is added.
        for (j in 0 until N) {
            val dx = x[j] - xi
            val dy = y[j] - yi
            val d2 = dx * dx + dy * dy + SOFT
            val inv = 1.0 / sqrt(d2)
            val inv3 = inv * inv * inv
            ax += m[j] * dx * inv3
            ay += m[j] * dy * inv3
        }
        vx[i] += ax * DT
        vy[i] += ay * DT
    }
    for (i in 0 until N) {
        x[i] += vx[i] * DT
        y[i] += vy[i] * DT
    }
}

fun main() {
    val x = DoubleArray(N)
    val y = DoubleArray(N)
    val vx = DoubleArray(N)
    val vy = DoubleArray(N)
    val m = DoubleArray(N)
    for (i in 0 until N) {
        x[i] = nextF() * 2.0 - 1.0
        y[i] = nextF() * 2.0 - 1.0
        vx[i] = (nextF() - 0.5) * 0.01
        vy[i] = (nextF() - 0.5) * 0.01
        m[i] = 0.5 + nextF()
    }
    for (s in 0 until STEPS) step(x, y, vx, vy, m)

    var cs = 0L
    for (i in 0 until N) {
        cs += floor(x[i] * 1000.0).toLong() + floor(y[i] * 1000.0).toLong() + floor(vx[i] * 1e6).toLong()
    }
    println("CHECKSUM=$cs")
}
