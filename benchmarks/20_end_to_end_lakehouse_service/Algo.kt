/* 20_end_to_end_lakehouse_service - in-process pipeline:
   ingest JSONL customers + CSV order batches -> filter/join/group -> fixed-point GD linear fit on the
   per-product aggregates -> serve HTTP-like request bytes (bearer-token check via SHA-256, Merkle root of
   the group table in every response) -> checksum of response bytes. */
import java.util.zip.CRC32

const val MOD = 1_000_000_007L
const val NCUST = 500
const val NPROD = 50
const val NREG = 8
const val NTIER = 4
const val NGRP = NREG * NTIER
const val BATCHES = 6
const val ROWS_PB = 4000
const val NREQ = 3000
const val NCLIENT = 8
const val ITERS = 400

var rng = 20020

/** The next number below [m]. The product modulo 2^31 - 1: the bits above the 31st count once more from below. */
fun draw(m: Int): Int {
    val x = rng * 48271L
    var s = (x.toInt() and Int.MAX_VALUE) - Int.MAX_VALUE + (x ushr 31).toInt()
    if (s < 0) s += Int.MAX_VALUE
    rng = s
    return s % m
}

/** Text as bytes: written at the end [n], read from the place [p]. */
class Text(size: Int) {
    val b = ByteArray(size)
    var n = 0
    var p = 0

    @Suppress("DEPRECATION", "PLATFORM_CLASS_MAPPED_TO_KOTLIN")
    fun put(s: String): Text {
        (s as java.lang.String).getBytes(0, s.length, b, n)
        n += s.length
        return this
    }

    fun put(d: ByteArray, count: Int): Text {
        System.arraycopy(d, 0, b, n, count)
        n += count
        return this
    }

    fun byte(c: Char): Text {
        b[n++] = c.code.toByte()
        return this
    }

    fun int(v: Int): Text {
        val b = b
        var rest = v
        var end = n + 1
        while (rest > 9) {
            rest /= 10
            end++
        }
        n = end
        rest = v
        do {
            val tens = rest / 10
            b[--end] = ('0'.code + rest - tens * 10).toByte()
            rest = tens
        } while (rest > 0)
        return this
    }

    /** The number at [p], which goes on behind its digits; -1 when there are none. */
    fun scan(): Int {
        val b = b
        val from = p
        var at = from
        var v = 0
        while (true) {
            val d = b[at] - '0'.code
            if (d < 0 || d > 9) break
            v = v * 10 + d
            at++
        }
        p = at
        return if (at > from) v else -1
    }

    /** The next number, whatever stands before it */
    fun next(): Int {
        while (b[p] < '0'.code || b[p] > '9'.code) p++
        return scan()
    }

    /** The number at [p]; [p] goes on behind the byte that ends it. */
    fun field(): Int {
        val v = scan()
        p++
        return v
    }

    fun holds(d: ByteArray, at: Int): Boolean {
        if (at + d.size > n) return false
        for (i in 0 until d.size) if (b[at + i] != d[i]) return false
        return true
    }

    /** The first place of [d] from [p] on, or -1 */
    fun find(d: ByteArray): Int {
        val b = b
        val first = d[0]
        for (i in p until n) if (b[i] == first && holds(d, i)) return i
        return -1
    }
}

val regionOf = IntArray(NCUST)
val tierOf = IntArray(NCUST)

/** Customers as JSONL: written, then read into the tables; returns their count. */
fun ingestCustomers(): Int {
    val text = Text(NCUST * 48)
    for (i in 0 until NCUST) {
        text.put("{\"id\":").int(i * 7919 % NCUST).put(",\"region\":").int(draw(NREG))
        text.put(",\"tier\":").int(draw(NTIER)).put("}\n")
    }
    var count = 0
    while (text.p < text.n) {
        val id = text.next()
        regionOf[id] = text.next()
        tierOf[id] = text.next()
        count++
        text.p += 2
    }
    return count
}

val grpCnt = IntArray(NGRP)
val grpQty = IntArray(NGRP)
val grpRev = IntArray(NGRP)
val prodCnt = IntArray(NPROD)
val prodRev = IntArray(NPROD)
val prodPrice = IntArray(NPROD)
val regProdRev = IntArray(NREG * NPROD)
var rows = 0
var nullCust = 0
var badQty = 0
var valid = 0

/** An order as a line of CSV */
fun writeOrder(text: Text, id: Int) {
    val nf = draw(100)
    val c = draw(NCUST)
    val p = draw(NPROD)
    val q = draw(9)
    text.int(id).byte(',')
    if (nf != 0) text.int(c)
    text.byte(',').int(p).byte(',').int(q).byte(',').int(100 + p * 37 + draw(200)).byte('\n')
}

/** Filters, joins and groups an order. */
fun readOrder(text: Text) {
    text.field()
    val cust = text.field()
    val p = text.field()
    val qty = text.field()
    val price = text.field()
    rows++
    if (cust < 0) {
        nullCust++
    } else if (qty <= 0) {
        badQty++
    } else {
        valid++
        val rev = qty * price
        val region = regionOf[cust]
        val g = region * NTIER + tierOf[cust]
        grpCnt[g]++
        grpQty[g] += qty
        grpRev[g] += rev
        prodCnt[p]++
        prodRev[p] += rev
        prodPrice[p] += price
        regProdRev[region * NPROD + p] += rev
    }
}

fun ingestOrders() {
    val text = Text(ROWS_PB * 32)
    for (b in 0 until BATCHES) {
        text.n = 0
        text.p = 0
        text.put("order_id,cust_id,product,qty,price_cents\n")
        for (i in 0 until ROWS_PB) writeOrder(text, b * ROWS_PB + i)
        while (text.b[text.p++] != '\n'.code.toByte()) continue
        while (text.p < text.n) readOrder(text)
    }
}

fun mean(sum: IntArray, p: Int) = if (prodCnt[p] > 0) sum[p] / prodCnt[p] / 16 else 0

var w = 0
var bias = 0
var loss = 0L

fun predict(x: Int) = w * x / 65536 + bias

/** Fits y = w*x + b (w in Q16) by gradient descent on the per-product aggregates. */
fun fit() {
    val xs = IntArray(NPROD)
    val ys = IntArray(NPROD)
    var n = 0
    for (p in 0 until NPROD) if (prodCnt[p] > 0) {
        xs[n] = mean(prodPrice, p)
        ys[n++] = mean(prodRev, p)
    }
    for (step in 0 until ITERS) {
        val w0 = w
        val bias0 = bias
        var gw = 0L
        var gb = 0
        for (i in 0 until n) {
            val err = w0 * xs[i] / 65536 + bias0 - ys[i]
            gw += err * xs[i]
            gb += err
        }
        w -= (gw * 65536 / (n * 8000)).toInt()
        bias -= gb / (n * 4)
    }
    for (i in 0 until n) {
        val err = (predict(xs[i]) - ys[i]).toLong()
        loss += err * err
    }
}

fun intsOf(vararg v: Long) = IntArray(v.size) { v[it].toInt() }

/** SHA-256 of the program's own: to load that of the library takes longer than all the hashes here. */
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

/** The hash of the [len] bytes of [d] from [from] goes to [out] from [to]. */
fun sha256(d: ByteArray, from: Int, len: Int, out: ByteArray, to: Int) {
    System.arraycopy(START, 0, state, 0, 8)
    for (block in 0..len + 8 step 64) {
        for (i in 0 until 16) {
            var v = 0
            for (at in block + 4 * i until block + 4 * i + 4) {
                v = (v shl 8) or (if (at < len) d[from + at].toInt() and 255 else if (at == len) 0x80 else 0)
            }
            words[i] = v
        }
        if (block + 64 > len + 8) words[15] = 8 * len
        compress(state)
    }
    for (i in 0 until 32) out[to + i] = (state[i / 4] shr (24 - i % 4 * 8)).toByte()
}

/** The Merkle root over the region x tier group table */
fun merkleRoot(): ByteArray {
    val level = ByteArray(32 * NGRP)
    for (g in 0 until NGRP) {
        val leaf = intArrayOf(0, g, 0, grpCnt[g], 0, grpQty[g], 0, grpRev[g])
        for (i in 0 until 32) level[32 * g + i] = (leaf[i / 4] shr (24 - i % 4 * 8)).toByte()
        sha256(level, 32 * g, 32, level, 32 * g)
    }
    var n = NGRP / 2
    while (n >= 1) {
        for (i in 0 until n) sha256(level, 64 * i, 64, level, 32 * i)
        n /= 2
    }
    return level
}

fun ascii(s: String) = Text(s.length).put(s).b

fun hex(d: ByteArray, count: Int) =
    ByteArray(2 * count) { "0123456789abcdef"[(d[it / 2].toInt() shr (4 - it % 2 * 4)) and 15].code.toByte() }

val PATH = ascii("GET /v1/product/")
val CLIENT = ascii("X-Client: ")
val BEARER = ascii("Bearer ")
val tokens = Array(NCLIENT) {
    val digest = ByteArray(32)
    sha256(Text(5).put("key-").int(it).b, 0, 5, digest, 0)
    hex(digest, 8)
}

fun writeRequest(req: Text) {
    val k = draw(NCLIENT)
    val p = draw(60)
    val region = draw(NREG)
    val bad = draw(100)
    val at = draw(16)
    req.n = 0
    req.put("GET /v1/product/").int(p).put("?region=").int(region)
    req.put(" HTTP/1.1\r\nHost: lake\r\nX-Client: ").int(k).put("\r\nAuthorization: Bearer ")
    val token = req.n
    req.put(tokens[k], 16).put("\r\n\r\n")
    if (bad < 8) req.b[token + at] = 'z'.code.toByte()
}

/** Reads the request and writes the body of the answer; returns the status. */
fun handle(req: Text, body: Text, forecast: IntArray, rootHex: ByteArray): Int {
    body.n = 0
    if (req.holds(PATH, 0)) {
        req.p = 16
        val p = req.scan()
        req.p += 8
        val region = req.scan()
        val client = req.find(CLIENT)
        val bearer = req.find(BEARER)
        if (client >= 0 && bearer >= 0) {
            req.p = client + 10
            val k = req.scan()
            if (k < 0 || k >= NCLIENT || !req.holds(tokens[k], bearer + 7)) {
                body.put("{\"error\":\"unauthorized\"}")
                return 401
            }
            if (p < 0 || p >= NPROD || region < 0 || region >= NREG || prodCnt[p] == 0) {
                body.put("{\"error\":\"not found\"}")
                return 404
            }
            body.put("{\"product\":").int(p).put(",\"region\":").int(region).put(",\"orders\":").int(prodCnt[p])
            body.put(",\"revenue\":").int(prodRev[p]).put(",\"region_revenue\":").int(regProdRev[region * NPROD + p])
            body.put(",\"forecast\":").int(forecast[p]).put(",\"root\":\"").put(rootHex, 64).put("\"}")
            return 200
        }
    }
    body.put("{\"error\":\"bad request\"}")
    return 400
}

var cs = 0L
fun fold(v: Long) {
    cs = (cs * 131 + v) % MOD
}

fun main() {
    val ncust = ingestCustomers()
    ingestOrders()
    fit()
    val forecast = IntArray(NPROD) { maxOf(predict(mean(prodPrice, it)), 0) * 16 }
    val root = merkleRoot()
    val rootHex = hex(root, 32)

    var ok200 = 0
    var un401 = 0
    var nf404 = 0
    var totalBytes = 0
    var respCs = 0L
    val req = Text(256)
    val body = Text(256)
    val resp = Text(512)
    val crc = CRC32()
    for (i in 0 until NREQ) {
        writeRequest(req)
        val status = handle(req, body, forecast, rootHex)
        resp.n = 0
        when (status) {
            200 -> {
                ok200++
                resp.put("HTTP/1.1 200 OK")
            }
            401 -> {
                un401++
                resp.put("HTTP/1.1 401 Unauthorized")
            }
            404 -> {
                nf404++
                resp.put("HTTP/1.1 404 Not Found")
            }
            else -> resp.put("HTTP/1.1 400 Bad Request")
        }
        resp.put("\r\nContent-Length: ").int(body.n).put("\r\n\r\n").put(body.b, body.n)
        totalBytes += resp.n
        crc.reset()
        crc.update(resp.b, 0, resp.n)
        respCs = (respCs * 131 + crc.value) % MOD
    }

    for (v in intArrayOf(ncust, rows, nullCust, badQty, valid)) fold(v.toLong())
    for (g in 0 until NGRP) {
        fold(grpCnt[g].toLong())
        fold(grpQty[g].toLong())
        fold(grpRev[g].toLong())
    }
    for (p in 0 until NPROD) {
        fold(prodCnt[p].toLong())
        fold(prodRev[p].toLong())
    }
    fold(w.toLong())
    fold(bias.toLong())
    fold(loss)
    for (i in 0 until 32) fold(root[i].toLong() and 255)
    for (v in longArrayOf(ok200.toLong(), un401.toLong(), nf404.toLong(), totalBytes.toLong(), respCs)) fold(v)
    println("CHECKSUM=$cs")
}
