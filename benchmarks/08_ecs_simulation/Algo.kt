/* 08_ecs — 2000 entities × 20 ticks, spatial grid neighbor queries */
import java.util.Arrays
import kotlin.math.floor

const val N = 2000
const val TICKS = 20
const val CELL = 10
const val GRID = 64

// The grid has a border of empty cells, so that every cell has eight neighbours.
const val WIDE = GRID + 2

var rng = 15482888

fun nextU(): Int {
    rng = (rng * 1103515245 + 12345) and 0x7fffffff
    return rng
}

fun nextF(): Double = nextU() / 2147483648.0

fun cellOf(p: Double): Int = minOf(maxOf((p / CELL).toInt(), 0), GRID - 1) + 1

class World {
    val px = DoubleArray(N)
    val py = DoubleArray(N)
    val vx = DoubleArray(N)
    val vy = DoubleArray(N)
    val hp = IntArray(N)
    private val cells = IntArray(N)
    private val next = IntArray(N)
    private val heads = IntArray(WIDE * WIDE)

    fun integrate() {
        for (i in 0 until N) {
            val x = px[i] + vx[i]
            val y = py[i] + vy[i]
            px[i] = x
            py[i] = y
            if (x < 0 || x > 600) vx[i] = -vx[i]
            if (y < 0 || y > 600) vy[i] = -vy[i]
        }
    }

    fun rebuildGrid() {
        Arrays.fill(heads, -1)
        for (i in 0 until N) {
            val cell = cellOf(py[i]) * WIDE + cellOf(px[i])
            cells[i] = cell
            next[i] = heads[cell]
            heads[cell] = i
        }
    }

    fun collide() {
        for (i in 0 until N) if (neighbours(px[i], py[i], cells[i]) > 3) hp[i]--
    }

    private fun neighbours(x: Double, y: Double, cell: Int): Int {
        // Fields are read once, as the quick compiler reads them again in every round.
        val px = px
        val py = py
        val heads = heads
        val next = next
        // An entity finds itself too.
        var hits = -1
        for (row in -1..1) {
            for (near in cell + row * WIDE - 1..cell + row * WIDE + 1) {
                var id = heads[near]
                while (id >= 0) {
                    val dx = x - px[id]
                    val dy = y - py[id]
                    if (dx * dx + dy * dy < 4.0) hits++
                    id = next[id]
                }
            }
        }
        return hits
    }
}

fun main() {
    val w = World()
    for (i in 0 until N) {
        w.px[i] = nextF() * 600.0
        w.py[i] = nextF() * 600.0
        w.vx[i] = (nextF() - 0.5) * 2.0
        w.vy[i] = (nextF() - 0.5) * 2.0
        w.hp[i] = 10 + nextU() % 20
    }
    for (t in 0 until TICKS) {
        w.integrate()
        w.rebuildGrid()
        w.collide()
    }
    var cs = 0L
    for (i in 0 until N) cs += w.hp[i] + floor(w.px[i] * 10.0).toLong() + floor(w.py[i] * 10.0).toLong()
    println("CHECKSUM=$cs")
}
