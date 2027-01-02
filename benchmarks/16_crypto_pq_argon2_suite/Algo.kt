/* 16_crypto_pq_argon2_suite — Argon2id-like KDF (m=8KiB t=2 p=1) x32, SHA-256 Merkle of tags,
   toy lattice negacyclic NTT poly-mul (q=12289, n=256) */

const val MOD = 1_000_000_007L
const val NH = 32
const val BW = 64
const val NB = 32
const val PASSES = 2
const val Q = 12289
const val N = 256
const val PAIRS = 6

var rng = 16001L
fun nextRand(): Int {
    rng = rng * 48271L % 2147483647L
    return rng.toInt()
}

fun intsOf(vararg v: Long) = IntArray(v.size) { v[it].toInt() }

/** SHA-256 of the program's own: that of the library is slow until the last compiler gets to it. */
val K = intsOf(
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
)
val START = intsOf(
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
)
val words = IntArray(64)
val state = IntArray(8)

/** Works the 16 words at the start of `words` into the state [s]. */
fun sha256Block(s: IntArray) {
    val w = words
    val k = K
    for (i in 16..63) {
        val x = w[i - 15]
        val y = w[i - 2]
        val s0 = Integer.rotateRight(x, 7) xor Integer.rotateRight(x, 18) xor (x ushr 3)
        val s1 = Integer.rotateRight(y, 17) xor Integer.rotateRight(y, 19) xor (y ushr 10)
        w[i] = w[i - 16] + s0 + w[i - 7] + s1
    }
    var a = s[0]
    var b = s[1]
    var c = s[2]
    var d = s[3]
    var e = s[4]
    var f = s[5]
    var g = s[6]
    var h = s[7]
    for (i in 0..63) {
        val s1 = Integer.rotateRight(e, 6) xor Integer.rotateRight(e, 11) xor Integer.rotateRight(e, 25)
        val t = h + s1 + (g xor (e and (f xor g))) + k[i] + w[i]
        val s0 = Integer.rotateRight(a, 2) xor Integer.rotateRight(a, 13) xor Integer.rotateRight(a, 22)
        val u = s0 + ((a and b) xor (c and (a xor b)))
        h = g
        g = f
        f = e
        e = d + t
        d = c
        c = b
        b = a
        a = t + u
    }
    s[0] += a
    s[1] += b
    s[2] += c
    s[3] += d
    s[4] += e
    s[5] += f
    s[6] += g
    s[7] += h
}

/** The hash of the first [len] bytes of the big-endian words [d]. */
fun sha256(d: IntArray, len: Int): IntArray {
    val hash = START.clone()
    for (block in 0..len + 8 step 64) {
        for (i in 0 until 16) {
            val at = block + 4 * i
            words[i] = if (at + 4 <= len) d[at / 4] else 0
            if (at <= len && at + 4 > len) {
                words[i] = 0x80 shl (24 - len % 4 * 8)
                if (at < len) words[i] = words[i] or d[at / 4]
            }
        }
        if (block + 64 > len + 8) words[15] = 8 * len
        sha256Block(hash)
    }
    return hash
}

fun rot32(x: Int, r: Int): Int = (x ushr r) or (x shl (32 - r))
fun blamka(x: Int, y: Int): Int = x + y + 2 * (x and 0xFFFF) * (y and 0xFFFF)

fun gMix(z: IntArray, ia: Int, ib: Int, ic: Int, id: Int) {
    var a = z[ia]
    var b = z[ib]
    var c = z[ic]
    var d = z[id]
    a = blamka(a, b)
    d = rot32(d xor a, 16)
    c = blamka(c, d)
    b = rot32(b xor c, 12)
    a = blamka(a, b)
    d = rot32(d xor a, 8)
    c = blamka(c, d)
    b = rot32(b xor c, 7)
    z[ia] = a
    z[ib] = b
    z[ic] = c
    z[id] = d
}

fun pRound(z: IntArray, base: Int, s: Int) {
    gMix(z, base, base + 2 * s, base + 4 * s, base + 6 * s)
    gMix(z, base + s, base + 3 * s, base + 5 * s, base + 7 * s)
    gMix(z, base, base + 3 * s, base + 4 * s, base + 7 * s)
    gMix(z, base + s, base + 2 * s, base + 5 * s, base + 6 * s)
}

/** Mix the blocks at `x` and `y` and add the result to the one at `out`; `mixed` is a block to work in. */
fun compress(m: IntArray, x: Int, y: Int, out: Int, mixed: IntArray) {
    for (i in 0 until BW) {
        mixed[i] = m[x + i] xor m[y + i]
        m[out + i] = m[out + i] xor mixed[i]
    }
    for (row in 0 until 8) pRound(mixed, 8 * row, 1)
    for (col in 0 until 8) pRound(mixed, col, 8)
    for (i in 0 until BW) m[out + i] = m[out + i] xor mixed[i]
}

/** Block j is a hash that a lagged generator stretches; there is room for j behind the hash [h0]. */
fun initBlock(h0: IntArray, j: Int, m: IntArray) {
    h0[8] = j shl 24
    val o = j * BW
    System.arraycopy(sha256(h0, 33), 0, m, o, 8)
    for (k in o + 8 until o + BW) m[k] = m[k - 8] + (m[k - 3] and 0xFFFF) * 40503 + (m[k - 1] ushr 16) * 69069
}

/** The number of the block that `idx` is mixed with; `first` is the first word of the block before it. */
fun reference(pass: Int, idx: Int, first: Int): Int {
    val r = if (pass == 0 && idx < NB / 2) ((pass * 131 + idx) * 40503 + 12345) * 69069 else first
    val r16 = (r ushr 16).toLong()
    val area = if (pass == 0) idx - 1 else NB - 2
    val back = area - 1 - (area * (r16 * r16 shr 16) shr 16).toInt()
    return if (pass == 0) back else (idx + 1 + back) % NB
}

fun argon2Like(idxPw: Int, mixed: IntArray): IntArray {
    val msg = IntArray(9)
    msg[0] = (idxPw shl 24) or ((NB * 256 / 1024) shl 16) or (PASSES shl 8) or 1
    for (i in 4 until 36) msg[i / 4] = (msg[i / 4] shl 8) or (nextRand() and 0xff)
    val h0 = IntArray(9)
    System.arraycopy(sha256(msg, 36), 0, h0, 0, 8)
    val m = IntArray(NB * BW)
    initBlock(h0, 0, m)
    initBlock(h0, 1, m)
    for (pass in 0 until PASSES) {
        for (idx in (if (pass == 0) 2 else 0) until NB) {
            val prev = (idx + NB - 1) % NB * BW
            compress(m, prev, reference(pass, idx, m[prev]) * BW, idx * BW, mixed)
        }
    }
    System.arraycopy(m, (NB - 1) * BW, mixed, 0, BW)
    return sha256(mixed, 4 * BW)
}

fun powMod(base: Int, exponent: Int): Int {
    var r = 1
    var b = base
    var e = exponent
    while (e > 0) {
        if (e and 1 == 1) r = r * b % Q
        b = b * b % Q
        e = e shr 1
    }
    return r
}

fun ntt(a: IntArray, w: Int) {
    var j = 0
    for (i in 1 until N) {
        var bit = N shr 1
        while (j and bit != 0) {
            j = j xor bit
            bit = bit shr 1
        }
        j = j xor bit
        if (i < j) a[i] = a[j].also { a[j] = a[i] }
    }
    var len = 2
    while (len <= N) {
        val wl = powMod(w, N / len)
        val half = len / 2
        var wn = 1
        // All butterflies with the same factor, so that each factor is worked out once.
        for (k in 0 until half) {
            var i = k
            while (i < N) {
                val u = a[i]
                val v = a[i + half] * wn % Q
                a[i] = if (u + v >= Q) u + v - Q else u + v
                a[i + half] = if (u >= v) u - v else u - v + Q
                i += len
            }
            wn = wn * wl % Q
        }
        len *= 2
    }
}

fun polymul(a0: IntArray, b0: IntArray, psi: Int): IntArray {
    val psiInv = powMod(psi, Q - 2)
    val omega = psi * psi % Q
    val a = IntArray(N)
    val b = IntArray(N)
    var p = 1
    for (i in 0 until N) {
        a[i] = a0[i] * p % Q
        b[i] = b0[i] * p % Q
        p = p * psi % Q
    }
    ntt(a, omega)
    ntt(b, omega)
    for (i in 0 until N) a[i] = a[i] * b[i] % Q
    ntt(a, powMod(omega, Q - 2))
    p = powMod(N, Q - 2)
    for (i in 0 until N) {
        a[i] = a[i] * p % Q
        p = p * psiInv % Q
    }
    return a
}

/** x^N is -1, so what goes beyond x^(N-1) is taken off again; the sums stay far below 2^63. */
fun schoolbook(a: IntArray, b: IntArray): IntArray {
    val c = LongArray(N)
    for (i in 0 until N) {
        for (j in 0 until N - i) c[i + j] += (a[i] * b[j]).toLong()
        for (j in N - i until N) c[i + j - N] -= (a[i] * b[j]).toLong()
    }
    return IntArray(N) { Math.floorMod(c[it], Q) }
}

fun main() {
    val mixed = IntArray(BW)
    var level = Array(NH) { argon2Like(it, mixed) }
    while (level.size > 1) {
        val below = level
        level = Array((below.size + 1) / 2) { i ->
            System.arraycopy(below[2 * i], 0, mixed, 0, 8)
            System.arraycopy(below[minOf(2 * i + 1, below.size - 1)], 0, mixed, 8, 8)
            sha256(mixed, 64)
        }
    }
    var cs = 0L
    for (i in 0 until 32) cs = (cs * 131 + (level[0][i / 4] shr (24 - i % 4 * 8) and 0xff)) % MOD
    val psi = powMod(11, (Q - 1) / (2 * N))
    var ok = if (powMod(psi, N) == Q - 1) 1 else 0
    for (pair in 0 until PAIRS) {
        val a = IntArray(N) { nextRand() % Q }
        val b = IntArray(N) { nextRand() % Q }
        val c = polymul(a, b, psi)
        if (pair < 2 && !schoolbook(a, b).contentEquals(c)) ok = 0
        for (v in c) cs = (cs * 131 + v) % MOD
    }
    println("CHECKSUM=${(cs * 131 + ok) % MOD}")
}
