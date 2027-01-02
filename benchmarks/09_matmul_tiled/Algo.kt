/* 09_matmul_tiled — 256×256 f64 tiled multiply */
import kotlin.math.floor
import kotlin.math.sqrt

const val N = 256
const val TILE = 32

/** Add the product of one tile of a and one of b to c; four rows of b at a time, so c is touched less often. */
fun multiplyTile(a: DoubleArray, b: DoubleArray, c: DoubleArray, ii: Int, jj: Int, kk: Int) {
    for (i in ii until ii + TILE) {
        for (k in kk until kk + TILE step 4) {
            val a0 = a[i * N + k]
            val a1 = a[i * N + k + 1]
            val a2 = a[i * N + k + 2]
            val a3 = a[i * N + k + 3]
            val row = i * N
            val b0 = k * N
            for (j in jj until jj + TILE) {
                c[row + j] = c[row + j] + a0 * b[b0 + j] + a1 * b[b0 + N + j] +
                    a2 * b[b0 + 2 * N + j] + a3 * b[b0 + 3 * N + j]
            }
        }
    }
}

fun main() {
    val a = DoubleArray(N * N)
    val b = DoubleArray(N * N)
    val c = DoubleArray(N * N)
    for (i in 0 until N * N) {
        a[i] = ((i * 17) % 100) / 100.0
        b[i] = ((i * 31) % 100) / 100.0
    }
    for (ii in 0 until N step TILE) {
        for (jj in 0 until N step TILE) {
            for (kk in 0 until N step TILE) multiplyTile(a, b, c, ii, jj, kk)
        }
    }
    var fro = 0.0
    for (v in c) fro += v * v
    println("CHECKSUM=${floor(sqrt(fro) * 1000.0).toLong()}")
}
