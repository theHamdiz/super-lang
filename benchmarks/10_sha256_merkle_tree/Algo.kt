/* 10_sha256_merkle — 1024 leaves × 64 bytes, SHA-256 Merkle root */
const val LEAVES = 1024
const val LEAF_SZ = 64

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
fun compress(s: IntArray) {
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

/** The hash of the 16 words of [d] from [from] goes to [out] from [to]. */
fun sha256(d: IntArray, from: Int, out: IntArray, to: Int) {
    System.arraycopy(START, 0, state, 0, 8)
    System.arraycopy(d, from, words, 0, 16)
    compress(state)
    java.util.Arrays.fill(words, 0, 16, 0)
    words[0] = 1 shl 31
    words[15] = 8 * 64
    compress(state)
    System.arraycopy(state, 0, out, to, 8)
}

fun writeLeaf(leaf: IntArray, i: Int) {
    for (b in 0 until LEAF_SZ) leaf[b / 4] = (leaf[b / 4] shl 8) or (i * 131 + b * 17 and 0xff)
}

fun main() {
    // All hashes of a level, one after the other; the next level is written over it.
    val level = IntArray(8 * LEAVES)
    val leaf = IntArray(LEAF_SZ / 4)
    for (i in 0 until LEAVES) {
        writeLeaf(leaf, i)
        sha256(leaf, 0, level, 8 * i)
    }

    var n = LEAVES
    while (n > 1) {
        // The last hash of an odd level is its own partner.
        if (n % 2 == 1) System.arraycopy(level, 8 * (n - 1), level, 8 * n, 8)
        n = (n + 1) / 2
        for (i in 0 until n) sha256(level, 16 * i, level, 8 * i)
    }

    var cs = 0L
    for (i in 0 until 32) cs = cs * 131 + (level[i / 4] shr (24 - i % 4 * 8) and 0xff)
    println("CHECKSUM=$cs")
}
