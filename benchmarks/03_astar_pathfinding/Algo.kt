/* 03_astar — 64×64 grid, 40 queries, binary min-heap */
import java.util.Arrays
import kotlin.math.abs

const val S = 64
const val CELLS = S * S
const val QUERIES = 40
const val INF = 0x3fffffff

var rng = 10846167

fun nextCell(): Int {
    rng = (rng * 1103515245 + 12345) and 0x7fffffff
    return rng % CELLS
}

/** The open cells, nearest first. An entry is the priority times CELLS plus the cell. */
class Open {
    private val items = IntArray(4 * CELLS)
    var size = 0

    fun push(entry: Int) {
        var i = size++
        while (i > 0) {
            val parent = (i - 1) shr 1
            if (items[parent] <= entry) break
            items[i] = items[parent]
            i = parent
        }
        items[i] = entry
    }

    fun pop(): Int {
        val top = items[0]
        val last = items[--size]
        var i = 0
        var child = 1
        while (child < size) {
            if (child + 1 < size && items[child + 1] < items[child]) child++
            if (items[child] >= last) break
            items[i] = items[child]
            i = child
            child = 2 * child + 1
        }
        items[i] = last
        return top
    }
}

class Search(private val wall: BooleanArray) {
    private val cost = IntArray(CELLS)
    private val open = Open()

    /** The cell at (x, y) can be reached in `steps`. */
    private fun visit(x: Int, y: Int, steps: Int, goal: Int) {
        if (x < 0 || y < 0 || x >= S || y >= S) return
        val cell = y * S + x
        if (wall[cell] || steps >= cost[cell]) return
        cost[cell] = steps
        open.push((steps + abs(x - goal % S) + abs(y - goal / S)) * CELLS + cell)
    }

    /** The number of steps from `start` to `goal`, or -1. */
    fun astar(start: Int, goal: Int): Int {
        Arrays.fill(cost, INF)
        open.size = 0
        visit(start % S, start / S, 0, goal)
        while (open.size > 0) {
            val cell = open.pop() % CELLS
            if (cell == goal) return cost[cell]
            val x = cell % S
            val y = cell / S
            val steps = cost[cell] + 1
            visit(x + 1, y, steps, goal)
            visit(x - 1, y, steps, goal)
            visit(x, y + 1, steps, goal)
            visit(x, y - 1, steps, goal)
        }
        return -1
    }
}

fun main() {
    val wall = BooleanArray(CELLS)
    for (i in 0 until CELLS / 5) {
        val cell = nextCell()
        if (cell != 0 && cell != CELLS - 1) wall[cell] = true
    }
    val search = Search(wall)
    var cs = 0
    for (q in 0 until QUERIES) {
        var a = nextCell()
        var b = nextCell()
        while (wall[a]) a = nextCell()
        while (wall[b]) b = nextCell()
        cs += search.astar(a, b)
    }
    println("CHECKSUM=$cs")
}
