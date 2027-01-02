/* 17_ai_tensor_hnsw_search - fixed-point (Q10) transformer blocks (causal attention, softmax,
   ReLU FFN, RMS norm) on 12 sequences, then brute-force top-10 cosine search over 4096 unit
   vectors of dim 32 using the pooled embeddings as queries. Integer-only => bit-exact everywhere. */
import kotlin.math.sqrt

const val MOD = 1_000_000_007L
const val BIAS = 1L shl 40
const val D = 32
const val T = 16
const val FF = 64
const val LAYERS = 2
const val SEQS = 12
const val NV = 4096
const val K = 10

var rng = 17017

/** [n] numbers from -half to half. The product modulo 2^31 - 1: the bits above the 31st count once more from below. */
fun draw(n: Int, half: Int): IntArray {
    val out = IntArray(n)
    val span = 2 * half + 1
    var s = rng
    for (i in 0 until n) {
        val x = s * 48271L
        s = (x.toInt() and Int.MAX_VALUE) - Int.MAX_VALUE + (x ushr 31).toInt()
        if (s < 0) s += Int.MAX_VALUE
        out[i] = s % span - half
    }
    rng = s
    return out
}

/** exact, as a Double holds every n here */
fun isqrt(n: Long): Int = sqrt(n.toDouble()).toInt()

/** exp(-f/1024) in Q10 for f in [0,1024] via 6-term Taylor series */
fun expFrac(f: Int): Int {
    var term = 1024
    var sum = 1024
    for (k in 1..6) {
        term = ((term * f) shr 10) / k
        if (k and 1 == 1) sum -= term else sum += term
    }
    return if (sum < 0) 0 else sum
}

val E1 = expFrac(1024)

/** exp(-a/1024) in Q10 for a >= 0 */
fun expQ(a: Int): Int {
    val n = a shr 10
    if (n >= 16) return 0
    var r = expFrac(a and 1023)
    for (i in 0 until n) r = (r * E1) shr 10
    return r
}

/** y = x * w >> 10, four columns of the result at a time */
fun matmul(x: IntArray, w: IntArray, y: IntArray, din: Int, dout: Int) {
    for (t in 0 until T) {
        for (o in 0 until dout step 4) {
            var s0 = 0
            var s1 = 0
            var s2 = 0
            var s3 = 0
            var j = o
            for (i in t * din until t * din + din) {
                val v = x[i]
                s0 += v * w[j]
                s1 += v * w[j + 1]
                s2 += v * w[j + 2]
                s3 += v * w[j + 3]
                j += dout
            }
            val to = t * dout + o
            y[to] = s0 shr 10
            y[to + 1] = s1 shr 10
            y[to + 2] = s2 shr 10
            y[to + 3] = s3 shr 10
        }
    }
}

/** The product of the vectors of length D at [i] in a and at [j] in b. */
fun dot(a: IntArray, i: Int, b: IntArray, j: Int): Int {
    var s = 0
    for (d in 0 until D step 4) {
        s += a[i + d] * b[j + d] + a[i + d + 1] * b[j + d + 1] +
            a[i + d + 2] * b[j + d + 2] + a[i + d + 3] * b[j + d + 3]
    }
    return s
}

fun addNorm(h: IntArray, o: IntArray) {
    for (t in 0 until T * D step D) {
        var ss = 0L
        for (d in t until t + D) {
            val v = h[d] + o[d]
            h[d] = v
            ss += v.toLong() * v
        }
        val inv = (1 shl 20) / (isqrt(ss / D) + 1)
        for (d in t until t + D) h[d] = ((h[d].toLong() * inv) shr 10).toInt()
    }
}

class Layer {
    val wq = draw(D * D, 128)
    val wk = draw(D * D, 128)
    val wv = draw(D * D, 128)
    val wo = draw(D * D, 128)
    val w1 = draw(D * FF, 128)
    val w2 = draw(FF * D, 128)
}

val q = IntArray(T * D)
val k = IntArray(T * D)
val v = IntArray(T * D)
val at = IntArray(T * D)
val o = IntArray(T * D)
val f = IntArray(T * FF)

fun attention(q: IntArray, k: IntArray, v: IntArray, at: IntArray) {
    val sc = IntArray(T)
    for (t in 0 until T) {
        var top = Int.MIN_VALUE
        var sum = 0
        for (j in 0..t) {
            val s = dot(q, t * D, k, j * D) shr 13
            sc[j] = s
            if (s > top) top = s
        }
        for (j in 0..t) {
            sc[j] = expQ(top - sc[j])
            sum += sc[j]
        }
        for (j in 0..t) sc[j] = sc[j] * 1024 / sum
        for (d in 0 until D) {
            var s = 0
            for (j in 0..t) s += sc[j] * v[j * D + d]
            at[t * D + d] = s shr 10
        }
    }
}

fun block(ly: Layer, h: IntArray) {
    matmul(h, ly.wq, q, D, D)
    matmul(h, ly.wk, k, D, D)
    matmul(h, ly.wv, v, D, D)
    attention(q, k, v, at)
    matmul(at, ly.wo, o, D, D)
    addNorm(h, o)
    matmul(h, ly.w1, f, D, FF)
    for (i in 0 until T * FF) if (f[i] < 0) f[i] = 0
    matmul(f, ly.w2, o, FF, D)
    addNorm(h, o)
}

/** Divides the vector of length D at [i] by its length. */
fun normalize(a: IntArray, i: Int) {
    val inv = (1 shl 20) / (isqrt(dot(a, i, a, i).toLong()) + 1)
    for (d in i until i + D) a[d] = (a[d] * inv) shr 10
}

val topS = IntArray(K)
val topI = IntArray(K)

fun search(query: IntArray, db: IntArray) {
    for (j in 0 until K) topS[j] = Int.MIN_VALUE
    for (i in 0 until NV) {
        val score = dot(query, 0, db, i * D)
        if (score <= topS[K - 1]) continue
        var p = K - 1
        while (p > 0 && topS[p - 1] < score) {
            topS[p] = topS[p - 1]
            topI[p] = topI[p - 1]
            p--
        }
        topS[p] = score
        topI[p] = i
    }
}

var cs = 0L
fun fold(v: Int) {
    cs = (cs * 131 + v + BIAS) % MOD
}

fun main() {
    val layers = Array(LAYERS) { Layer() }
    val db = draw(NV * D, 1024)
    for (i in 0 until NV) normalize(db, i * D)
    val query = IntArray(D)
    for (s in 0 until SEQS) {
        val h = draw(T * D, 1024)
        for (ly in layers) block(ly, h)
        for (d in 0 until D) {
            var sum = 0
            for (t in 0 until T) sum += h[t * D + d]
            query[d] = sum shr 4
            fold(query[d])
        }
        normalize(query, 0)
        search(query, db)
        for (j in 0 until K) {
            fold(topI[j])
            fold(topS[j])
        }
    }
    println("CHECKSUM=$cs")
}
