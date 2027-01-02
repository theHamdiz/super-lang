/* 15_physics2d_broadphase_solver - 6k circles/boxes: uniform spatial-hash broadphase,
   circle/box manifolds, sequential-impulse solver (4 iterations x 10 steps).
   Mirrors std.game.physics2d (grid build, candidate order, narrowphase, resolve). */
import java.util.Arrays
import kotlin.math.abs
import kotlin.math.floor
import kotlin.math.sqrt

const val COLS = 100
const val ROWS = 60
const val N_DYN = COLS * ROWS
const val FLOOR_TILES = 62
const val WALL_TILES = 40
const val STEPS = 10
const val ITERS = 4
const val MOD = 1000000007L

/** Restitution and friction are the same for every pair of bodies. */
const val E = 0.2
val MU = sqrt(0.4 * 0.4)

var rng = 150015
fun draw(m: Int): Int {
    rng = (rng * 1103515245 + 12345) and 0x7fffffff
    return (rng shr 8) % m
}

/** For a circle both half sizes are the radius. */
class Body(
    var x: Double, var y: Double, var vx: Double, var vy: Double, mass: Double,
    val hw: Double, val hh: Double, val box: Boolean,
) {
    val invMass = if (mass <= 0.0) 0.0 else 1.0 / mass
}

fun sign(v: Double) = if (v < 0.0) -1.0 else 1.0
fun clamp(v: Double, lo: Double, hi: Double) = if (v < lo) lo else if (v > hi) hi else v
fun pmax(a: Double, b: Double) = if (a > b) a else b

/** The last contact that was found: a normal from a to b and a depth. */
var cnx = 0.0
var cny = 0.0
var cdepth = 0.0

fun touch(nx: Double, ny: Double, depth: Double): Boolean {
    cnx = nx
    cny = ny
    cdepth = depth
    return true
}

fun collide(a: Body, b: Body): Boolean {
    val dx = b.x - a.x
    val ox = a.hw + b.hw - abs(dx)
    if (ox <= 0.0) return false
    val dy = b.y - a.y
    val oy = a.hh + b.hh - abs(dy)
    if (oy <= 0.0 || a.invMass + b.invMass == 0.0) return false
    if (!a.box && !b.box) {
        val rr = a.hw + b.hw
        val d2 = dx * dx + dy * dy
        if (d2 >= rr * rr) return false
        if (d2 == 0.0) return touch(1.0, 0.0, rr)
        val d = sqrt(d2)
        return touch(dx / d, dy / d, rr - d)
    }
    if (a.box && b.box) return if (ox < oy) touch(sign(dx), 0.0, ox) else touch(0.0, sign(dy), oy)
    val box = if (a.box) a else b
    val r = if (a.box) b.hw else a.hw
    // How far the middle of the circle is outside of the box.
    val px = abs(dx) - box.hw
    val py = abs(dy) - box.hh
    val fx = pmax(px, 0.0)
    val fy = pmax(py, 0.0)
    val d2 = fx * fx + fy * fy
    if (d2 > 0.0) {
        if (d2 >= r * r) return false
        val d = sqrt(d2)
        return touch(sign(dx) * fx / d, sign(dy) * fy / d, r - d)
    }
    return if (px > py) touch(sign(dx), 0.0, r - px) else touch(0.0, sign(dy), r - py)
}

fun resolve(a: Body, b: Body, nx: Double, ny: Double, depth: Double) {
    val ia = a.invMass
    val ib = b.invMass
    val isum = ia + ib
    val rvx = b.vx - a.vx
    val rvy = b.vy - a.vy
    val vn = rvx * nx + rvy * ny
    if (vn < 0.0) {
        val j = -(1.0 + E) * vn / isum
        a.vx -= j * ia * nx
        a.vy -= j * ia * ny
        b.vx += j * ib * nx
        b.vy += j * ib * ny
        var tx = rvx - vn * nx
        var ty = rvy - vn * ny
        val tl = sqrt(tx * tx + ty * ty)
        if (tl > 0.000001) {
            tx /= tl
            ty /= tl
            val lim = MU * j
            val jt = clamp(-(rvx * tx + rvy * ty) / isum, -lim, lim)
            a.vx -= jt * ia * tx
            a.vy -= jt * ia * ty
            b.vx += jt * ib * tx
            b.vy += jt * ib * ty
        }
    }
    val corr = pmax(depth - 0.01, 0.0) / isum * 0.8
    a.x -= corr * ia * nx
    a.y -= corr * ia * ny
    b.x += corr * ib * nx
    b.y += corr * ib * ny
}

/** The floor of what fits an Int, without a call. */
fun cellOf(v: Double): Int {
    val t = v.toInt()
    return if (t > v) t - 1 else t
}

/** A uniform spatial hash. */
class Grid(private val bodies: Array<Body>) {
    private val n = bodies.size
    private val heads = IntArray(Integer.highestOneBit(maxOf(2 * n, 16) - 1) * 2) // the newest entry of every bucket
    private var entries = IntArray(3 shl 14) // three numbers an entry: the next one of its bucket, cell, body
    private val mark = IntArray(n)
    private val cands = IntArray(n)
    private var inv = 1.0

    private fun bucket(cx: Int, cy: Int) = (cx * 73856093) xor (cy * 19349663) and (heads.size - 1)
    private fun key(cx: Int, cy: Int) = (cx shl 16) or (cy and 0xffff)

    private fun build() {
        var sum = 0.0
        var big = 0.0
        for (b in bodies) {
            val e = pmax(b.hw, b.hh)
            sum += e
            if (e > big) big = e
        }
        var cell = pmax(2.0 * sum / n, big / 8.0)
        if (cell < 0.000001) cell = 1.0
        inv = 1.0 / cell
        val inv = inv
        val pad = cell * 0.1
        Arrays.fill(heads, -1)
        var entries = entries
        var end = 0
        for (i in 0 until n) {
            val b = bodies[i]
            val cx0 = cellOf((b.x - b.hw - pad) * inv)
            val cx1 = cellOf((b.x + b.hw + pad) * inv)
            val cy0 = cellOf((b.y - b.hh - pad) * inv)
            val cy1 = cellOf((b.y + b.hh + pad) * inv)
            for (cy in cy0..cy1) for (cx in cx0..cx1) {
                if (end == entries.size) entries = Arrays.copyOf(entries, 2 * end)
                val slot = bucket(cx, cy)
                entries[end] = heads[slot]
                entries[end + 1] = key(cx, cy)
                entries[end + 2] = i
                heads[slot] = end
                end += 3
            }
        }
        this.entries = entries
    }

    /** Lists the bodies after i in the cells of body i, each once and in order; returns their number. */
    private fun candidates(i: Int): Int {
        val entries = entries
        val mark = mark
        val cands = cands
        val inv = inv
        val pad = 0.1 / inv
        val b = bodies[i]
        val cx0 = cellOf((b.x - b.hw - pad) * inv)
        val cx1 = cellOf((b.x + b.hw + pad) * inv)
        val cy0 = cellOf((b.y - b.hh - pad) * inv)
        val cy1 = cellOf((b.y + b.hh + pad) * inv)
        var count = 0
        for (cy in cy0..cy1) for (cx in cx0..cx1) {
            val key = key(cx, cy)
            var e = heads[bucket(cx, cy)]
            while (e >= 0) {
                // The bodies of a bucket come from the last to the first: those after i stand in front.
                val j = entries[e + 2]
                if (j <= i) break
                if (entries[e + 1] == key && mark[j] != i + 1) {
                    mark[j] = i + 1
                    // Put in order at once: the lists are short.
                    var at = count++
                    while (at > 0 && cands[at - 1] > j) {
                        cands[at] = cands[at - 1]
                        at--
                    }
                    cands[at] = j
                }
                e = entries[e]
            }
        }
        return count
    }

    /** Brings all bodies apart that touch; returns the number of contacts. */
    fun solve(): Int {
        build()
        Arrays.fill(mark, 0)
        var last = 0
        for (i in 0 until n) {
            val a = bodies[i]
            for (k in 0 until candidates(i)) {
                val b = bodies[cands[k]]
                if (collide(a, b)) {
                    resolve(a, b, cnx, cny, cdepth)
                    last++
                }
            }
        }
        return last
    }
}

fun posmod(v: Long) = ((v % MOD) + MOD) % MOD
fun fl(v: Double) = floor(v).toLong()

fun main() {
    val list = ArrayList<Body>()
    for (k in 0 until FLOOR_TILES) list.add(Body(1.0 + 2.0 * k, -1.0, 0.0, 0.0, 0.0, 1.0, 1.0, true))
    for (k in 0 until WALL_TILES) list.add(Body(-1.0, 1.0 + 2.0 * k, 0.0, 0.0, 0.0, 1.0, 1.0, true))
    for (k in 0 until WALL_TILES) list.add(Body(122.0, 1.0 + 2.0 * k, 0.0, 0.0, 0.0, 1.0, 1.0, true))
    for (i in 0 until N_DYN) {
        val col = (i % COLS).toDouble()
        val row = (i / COLS).toDouble()
        val kind = draw(3)
        val sw = 0.35 + draw(400001).toDouble() * 0.000001
        val sh = 0.35 + draw(400001).toDouble() * 0.000001
        val mass = 1.0 + draw(4).toDouble()
        val jx = (draw(600001) - 300000).toDouble() * 0.000001
        val jy = (draw(600001) - 300000).toDouble() * 0.000001
        val vx = (draw(8000001) - 4000000).toDouble() * 0.000001
        val vy = (draw(8000001) - 4000000).toDouble() * 0.000001
        val x = 0.75 + col * 1.2 + jx
        val y = 1.75 + row * 1.2 + jy
        list.add(Body(x, y, vx, vy, mass, sw, if (kind == 0) sh else sw, kind == 0))
    }
    val bodies = list.toTypedArray()
    val grid = Grid(bodies)
    var cs = 0L
    val dt = 1.0 / 60.0
    for (s in 0 until STEPS) {
        for (b in bodies) {
            if (b.invMass > 0.0) {
                b.vy += -9.81 * dt
                b.x += b.vx * dt
                b.y += b.vy * dt
            }
        }
        var last = 0
        repeat(ITERS) { last = grid.solve() }
        cs += last.toLong() * (s + 1)
    }
    var h = 0L
    var ke = 0.0
    for (b in bodies) {
        h = (h * 131 + posmod(fl(b.x * 1000.0))) % MOD
        h = (h * 131 + posmod(fl(b.y * 1000.0))) % MOD
        h = (h * 131 + posmod(fl(b.vx * 1000.0))) % MOD
        h = (h * 131 + posmod(fl(b.vy * 1000.0))) % MOD
        if (b.invMass > 0.0) ke += 0.5 * (b.vx * b.vx + b.vy * b.vy) / b.invMass
    }
    cs += h + fl(ke * 10.0)
    println("CHECKSUM=$cs")
}
