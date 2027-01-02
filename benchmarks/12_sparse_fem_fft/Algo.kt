/* 12_sparse_fem_fft - 128x128 reaction-Poisson CSR, Jacobi-PCG x20, 2D FFT low-pass bank */
import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.sin
import kotlin.math.sqrt

const val G = 128
const val N = G * G
const val ITERS = 20

// Every matrix entry is a multiple of 1/4, so a Float holds it exactly; a column number fits a Short.
val indptr = IntArray(N + 1)
val indices = ShortArray(5 * N)
val values = FloatArray(5 * N)
val diag = FloatArray(N)

fun buildSystem() {
    var nz = 0
    fun entry(col: Int, v: Float) {
        indices[nz] = col.toShort()
        values[nz++] = v
    }
    for (i in 0 until N) {
        val col = i % G
        diag[i] = 4.0f + (i * 37 % 11) * 0.25f
        if (i >= G) entry(i - G, -1.0f)
        if (col > 0) entry(i - 1, -1.0f)
        entry(i, diag[i])
        if (col < G - 1) entry(i + 1, -1.0f)
        if (i < N - G) entry(i + G, -1.0f)
        indptr[i + 1] = nz
    }
}

fun matvec(x: DoubleArray, out: DoubleArray) {
    val indptr = indptr
    val indices = indices
    val values = values
    var k = 0
    for (r in 0 until N) {
        val end = indptr[r + 1]
        var s = 0.0
        while (k < end) {
            s += values[k] * x[indices[k].toInt()]
            k++
        }
        out[r] = s
    }
}

/** Sums in four parts, so that the additions do not wait for each other. */
fun dot(a: DoubleArray, b: DoubleArray): Double {
    var s0 = 0.0
    var s1 = 0.0
    var s2 = 0.0
    var s3 = 0.0
    for (i in 0 until N step 4) {
        s0 += a[i] * b[i]
        s1 += a[i + 1] * b[i + 1]
        s2 += a[i + 2] * b[i + 2]
        s3 += a[i + 3] * b[i + 3]
    }
    return s0 + s1 + (s2 + s3)
}

/** Solves A x = r from x = 0; r becomes the residual. `ap` holds A p, then the preconditioned residual z. */
fun pcg(x: DoubleArray, r: DoubleArray, p: DoubleArray, ap: DoubleArray): Double {
    val diag = diag
    for (i in 0 until N) {
        ap[i] = r[i] / diag[i]
        p[i] = ap[i]
    }
    var rz = dot(r, ap)
    for (it in 0 until ITERS) {
        matvec(p, ap)
        val alpha = rz / dot(p, ap)
        for (i in 0 until N) {
            x[i] += alpha * p[i]
            val rest = r[i] - alpha * ap[i]
            r[i] = rest
            ap[i] = rest / diag[i]
        }
        val rzNew = dot(r, ap)
        val beta = rzNew / rz
        for (i in 0 until N) p[i] = ap[i] + beta * p[i]
        rz = rzNew
    }
    return dot(r, r)
}

/**
 * Two levels of the radix-2 FFT at once on four whole lines, [half] numbers apart, the first one at [start]:
 * the turn of the first level is (ur, ui), that of the second (wr, wi), and a quarter turn more.
 */
fun butterflies(re: DoubleArray, im: DoubleArray, start: Int, half: Int, u: Double) {
    val ur = cos(u)
    val ui = sin(u)
    val wr = cos(u / 2)
    val wi = sin(u / 2)
    for (a in start until start + G) {
        val b = a + half
        val c = b + half
        val d = c + half
        val br = re[b] * ur - im[b] * ui
        val bi = re[b] * ui + im[b] * ur
        val dr = re[d] * ur - im[d] * ui
        val di = re[d] * ui + im[d] * ur
        val er = re[a] + br
        val ei = im[a] + bi
        val fr = re[a] - br
        val fi = im[a] - bi
        val gr = re[c] + dr
        val gi = im[c] + di
        val hr = re[c] - dr
        val hi = im[c] - di
        val tr = gr * wr - gi * wi
        val ti = gr * wi + gi * wr
        val sr = hr * wi + hi * wr
        val si = hi * wi - hr * wr
        re[a] = er + tr
        im[a] = ei + ti
        re[b] = fr + sr
        im[b] = fi + si
        re[c] = er - tr
        im[c] = ei - ti
        re[d] = fr - sr
        im[d] = fi - si
    }
}

/** Transforms every line of a square and turns the square over: the lines of the result are the columns. */
fun fftLines(re: DoubleArray, im: DoubleArray, outRe: DoubleArray, outIm: DoubleArray) {
    for (i in 0 until G step 2) {
        val from = Integer.reverse(i) ushr 25
        for (j in 0 until G) {
            val k = j * G + from
            val to = i * G + j
            val ar = re[k]
            val ai = im[k]
            val br = re[k + G / 2] // the partner on the first level, where nothing is turned
            val bi = im[k + G / 2]
            outRe[to] = ar + br
            outIm[to] = ai + bi
            outRe[to + G] = ar - br
            outIm[to + G] = ai - bi
        }
    }
    var half = 2
    while (half < G) {
        for (k in 0 until half) {
            for (a in k until G step 4 * half) butterflies(outRe, outIm, a * G, half * G, -PI * k / half)
        }
        half *= 4
    }
}

fun main() {
    val x = DoubleArray(N)
    val r = DoubleArray(N) { i -> ((i * 7 + i / G * 13) % 17 - 8) / 8.0 }
    val p = DoubleArray(N)
    val ap = DoubleArray(N)
    buildSystem()
    val res = sqrt(pcg(x, r, p, ap))
    val norm = sqrt(dot(x, x))

    // The solver is done: its vectors take the spectrum of x, and the parts of every filtered copy.
    java.util.Arrays.fill(r, 0.0)
    fftLines(x, r, p, ap)
    fftLines(p, ap, x, r)
    val tre = DoubleArray(N)
    val tim = DoubleArray(N)
    var energy = 0.0
    var corner = 0.0
    for (cut in intArrayOf(64, 256, 1024)) {
        for (k in 0 until N) {
            val ky = k / G
            val kx = k % G
            val fy = minOf(ky, G - ky)
            val fx = minOf(kx, G - kx)
            val scale = if (fx * fx + fy * fy > cut) 0.0 else 1.0 / N
            p[k] = x[k] * scale
            ap[k] = r[k] * scale
        }
        // With the parts exchanged it is the inverse transform.
        fftLines(ap, p, tim, tre)
        fftLines(tim, tre, ap, p)
        energy += dot(p, p)
        corner += p[0] + p[N / 2 + G / 2] + p[N - 1]
    }

    val cs = (norm * 1000000.0).toLong() + (energy * 1000.0).toLong() +
        Math.floor(corner * 1000000.0).toLong() + (res * 1000000000.0).toLong()
    println("CHECKSUM=$cs")
}
