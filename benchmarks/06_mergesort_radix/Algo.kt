/* 06_mergesort_radix — sort 50000 numbers, verify + checksum */
const val N = 50_000

/** Merge the sorted halves of `from` into `to`. */
fun merge(from: LongArray, to: LongArray, lo: Int, mid: Int, hi: Int) {
    var i = lo
    var j = mid
    var k = lo
    while (i < mid && j < hi) {
        val x = from[i]
        val y = from[j]
        if (x <= y) {
            to[k++] = x
            i++
        } else {
            to[k++] = y
            j++
        }
    }
    while (i < mid) to[k++] = from[i++]
    while (j < hi) to[k++] = from[j++]
}

/** Both arrays hold the same numbers; `to` gets them in order, and `from` is used up. */
fun mergesort(from: LongArray, to: LongArray, lo: Int, hi: Int) {
    if (hi - lo <= 1) return
    val mid = (lo + hi) / 2
    mergesort(to, from, lo, mid)
    mergesort(to, from, mid, hi)
    merge(from, to, lo, mid, hi)
}

fun main() {
    val a = LongArray(N)
    var rng = 395799
    for (i in 0 until N) {
        rng = (rng * 1103515245 + 12345) and 0x7fffffff
        a[i] = rng.toLong()
    }
    mergesort(a.clone(), a, 0, N)

    var cs = 0L
    var ok = 1L
    for (i in 0 until N) {
        cs = (cs xor (a[i] and 0xFFFFFFFFL)) * 131 + (a[i] ushr 32)
        if (i > 0 && a[i] < a[i - 1]) ok = 0
    }
    println("CHECKSUM=${cs xor ok}")
}
