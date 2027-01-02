/* 13_polars_data_pipeline - 64k orders: filter -> inner join -> group_by aggregates -> rolling-mean window */
const val ROWS = 64000
const val CUSTOMERS = 2000
const val KNOWN = 1800
const val REGIONS = 16
const val WINDOW = 8

/** One step of the generator; the random bits of a state are above the lowest eight. */
fun lcg(s: Int): Int = (s * 1103515245 + 12345) and 0x7fffffff

// The columns, each as narrow as its values allow; a Float holds every multiple of 1/4 here exactly.
val cust = ShortArray(ROWS)
val qty = ByteArray(ROWS)
val amtq = ShortArray(ROWS)
val amt = FloatArray(ROWS)

/** Fills the columns and returns the state of the generator after them. */
fun makeOrders(seed: Int): Int {
    val cust = cust
    val qty = qty
    val amtq = amtq
    val amt = amt
    var rng = seed
    for (i in 0 until ROWS) {
        rng = lcg(rng)
        cust[i] = ((rng shr 8) % CUSTOMERS).toShort()
        rng = lcg(rng)
        val q = 1 + (rng shr 8) % 9
        rng = lcg(rng)
        val p = q * ((rng shr 8) % 400)
        qty[i] = q.toByte()
        amtq[i] = p.toShort()
        amt[i] = p * 0.25f
    }
    return rng
}

class Group {
    var tot = 0L
    var n = 0
    var mx = 0
    var sumAmt = 0.0
    val ring = DoubleArray(WINDOW)
}

fun main() {
    var rng = makeOrders(130013)
    // dimension table: direct-address hash on customer id
    val groups = Array(REGIONS) { Group() }
    val groupOf = arrayOfNulls<Group>(CUSTOMERS)
    for (c in 0 until KNOWN) {
        rng = lcg(rng)
        groupOf[c] = groups[(rng shr 8) % REGIONS]
    }

    val cust = cust
    val qty = qty
    val amtq = amtq
    val amt = amt
    var big = 0L
    var joined = 0L
    var rollSum = 0L
    var rollCnt = 0L
    for (i in 0 until ROWS) {
        val a = amt[i]
        if (!(a >= 20.0f && qty[i] > 1)) continue
        big++
        val g = groupOf[cust[i].toInt()] ?: continue
        joined++
        val quarters = amtq[i].toInt()
        g.tot += quarters
        g.sumAmt += a
        if (quarters > g.mx) g.mx = quarters
        val ring = g.ring
        ring[g.n and WINDOW - 1] = a.toDouble()
        g.n++
        if (g.n >= WINDOW) {
            var s = 0.0
            for (v in ring) s += v
            rollSum += (s / WINDOW * 1024.0).toLong()
            rollCnt++
        }
    }

    var cs = big + joined * 3 + rollSum + 5 * rollCnt
    for (r in 0 until REGIONS) {
        val g = groups[r]
        if (g.n == 0) continue
        val avg = g.sumAmt / g.n
        cs += (r + 1) * (g.tot + 7 * g.n + (avg * 1024.0).toLong() + 13 * g.mx)
    }
    println("CHECKSUM=$cs")
}
