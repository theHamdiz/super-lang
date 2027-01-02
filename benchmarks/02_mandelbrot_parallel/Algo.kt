/* 02_mandelbrot — 1024×1024 maxiter 128, parallel by row */
import java.util.concurrent.atomic.AtomicInteger

const val W = 1024
const val H = 1024
const val MAX_IT = 128

/** The iterations of a point from the state after `done` of them. */
fun rest(cx: Double, cy: Double, x: Double, y: Double, done: Int): Int {
    var zx = x
    var zy = y
    var it = done
    while (it < MAX_IT) {
        val zx2 = zx * zx
        val zy2 = zy * zy
        if (zx2 + zy2 > 4.0) break
        zy = 2.0 * zx * zy + cy
        zx = zx2 - zy2 + cx
        it++
    }
    return it
}

/** The iterations of row `y`; two points at a time, because one point does not fill the processor. */
fun row(y: Int): Int {
    val cy = (y.toDouble() / H) * 2.0 - 1.0
    var sum = 0
    for (x in 0 until W step 2) {
        val ca = (x.toDouble() / W) * 3.5 - 2.5
        val cb = ((x + 1).toDouble() / W) * 3.5 - 2.5
        var ax = 0.0
        var ay = 0.0
        var bx = 0.0
        var by = 0.0
        var it = 0
        while (it < MAX_IT) {
            val ax2 = ax * ax
            val ay2 = ay * ay
            val bx2 = bx * bx
            val by2 = by * by
            if (ax2 + ay2 > 4.0 || bx2 + by2 > 4.0) break
            ay = 2.0 * ax * ay + cy
            ax = ax2 - ay2 + ca
            by = 2.0 * bx * by + cy
            bx = bx2 - by2 + cb
            it++
        }
        sum += rest(ca, cy, ax, ay, it) + rest(cb, cy, bx, by, it)
    }
    return sum
}

class Rows(val next: AtomicInteger, val sum: AtomicInteger) : Thread() {
    override fun run() {
        while (true) {
            val y = next.getAndIncrement()
            if (y >= H) break
            sum.addAndGet(row(y))
        }
    }
}

fun main() {
    val next = AtomicInteger()
    val sum = AtomicInteger()
    val workers = Array(Runtime.getRuntime().availableProcessors()) { Rows(next, sum) }
    for (w in workers) w.start()
    for (w in workers) w.join()
    println("CHECKSUM=$sum")
}
