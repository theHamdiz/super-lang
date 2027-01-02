/* 14_http_router_throughput - 30k simulated HTTP requests: parse bytes, radix route match,
   HMAC-SHA256 bearer-token check, JSON body validation, status-code checksum */
import java.util.Arrays

const val NREQ = 30000
const val NOW = 1700000000
const val HEX = "0123456789abcdef"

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
val w = IntArray(64)

/** Works the 16 words at the start of `w` into the state [from]; the new state goes to [to]. */
fun compress(from: IntArray, to: IntArray) {
    val w = w
    val k = K
    for (i in 16..63) {
        val x = w[i - 15]
        val y = w[i - 2]
        val s0 = Integer.rotateRight(x, 7) xor Integer.rotateRight(x, 18) xor (x ushr 3)
        val s1 = Integer.rotateRight(y, 17) xor Integer.rotateRight(y, 19) xor (y ushr 10)
        w[i] = w[i - 16] + s0 + w[i - 7] + s1
    }
    var a = from[0]
    var b = from[1]
    var c = from[2]
    var d = from[3]
    var e = from[4]
    var f = from[5]
    var g = from[6]
    var h = from[7]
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
    to[0] = from[0] + a
    to[1] = from[1] + b
    to[2] = from[2] + c
    to[3] = from[3] + d
    to[4] = from[4] + e
    to[5] = from[5] + f
    to[6] = from[6] + g
    to[7] = from[7] + h
}

/** The state after the padded key; HMAC is the outer hash of the inner hash of a message. */
fun keyed(pad: Int): IntArray {
    Arrays.fill(w, 0)
    for (i in 0..63) put(i, (if (i < 32) (i * 37 + 11) % 256 else 0) xor pad)
    return IntArray(8).also { compress(START, it) }
}

fun put(at: Int, v: Int) {
    w[at / 4] = w[at / 4] or (v shl (24 - at % 4 * 8))
}

val INNER = keyed(0x36)
val OUTER = keyed(0x5c)
val state = IntArray(8)

/** The first four bytes of the code for the [len] bytes at [off]. */
fun hmac(b: ByteArray, off: Int, len: Int): Int {
    var from = INNER
    var at = 0
    do {
        Arrays.fill(w, 0, 16, 0)
        for (i in at until minOf(at + 64, len)) put(i - at, b[off + i].toInt() and 0xff)
        if (len in at until at + 64) put(len - at, 0x80)
        at += 64
        if (at >= len + 9) w[15] = 8 * (len + 64)
        compress(from, state)
        from = state
    } while (at < len + 9)
    System.arraycopy(state, 0, w, 0, 8)
    Arrays.fill(w, 8, 16, 0)
    w[8] = 1 shl 31
    w[15] = 8 * (64 + 32)
    compress(OUTER, state)
    return state[0]
}

var rng = 140014
fun draw(m: Int): Int {
    rng = (rng * 1103515245 + 12345) and 0x7fffffff
    return (rng shr 8) % m
}

/** Text as bytes, one after the other. */
class Writer(size: Int) {
    val b = ByteArray(size)
    var n = 0

    @Suppress("DEPRECATION", "PLATFORM_CLASS_MAPPED_TO_KOTLIN")
    fun text(s: String): Writer {
        (s as java.lang.String).getBytes(0, s.length, b, n)
        n += s.length
        return this
    }

    fun int(v: Int): Writer {
        var rest = v
        var end = n + 1
        while (rest > 9) {
            rest /= 10
            end++
        }
        n = end
        rest = v
        do {
            b[--end] = ('0'.code + rest % 10).toByte()
            rest /= 10
        } while (rest > 0)
        return this
    }

    fun letters(count: Int): Writer {
        for (i in 0 until count) b[n++] = ('a'.code + draw(26)).toByte()
        return this
    }

    fun hex(v: Int): Writer {
        for (shift in 28 downTo 0 step 4) b[n++] = HEX[v shr shift and 15].code.toByte()
        return this
    }

    fun add(o: Writer): Writer {
        System.arraycopy(o.b, 0, b, n, o.n)
        n += o.n
        return this
    }

    fun id(): Writer {
        val bad = draw(50)
        val id = 1 + draw(99999)
        return if (bad == 0) text("abc") else int(id)
    }
}

val wire = Writer(512)
val body = Writer(256)
val name = Writer(32)
val pass = Writer(32)

fun orderBody(v: Int, sp: String) {
    var user = 1 + draw(9999)
    var qty = 1 + draw(100)
    if (v == 0) qty = 0
    if (v == 3) user = 10000
    body.text("{\"user\":").text(sp).int(user).text(",").text(sp).text("\"qty\":").text(sp).int(qty)
    name.n = 0
    name.letters(4)
    if (v != 1) body.text(",").text(sp).text("\"sku\":").text(sp).text("\"").add(name).text("\"")
    if (v != 2) body.text("}")
}

fun updateBody(v: Int, sp: String) {
    val qty = 1 + draw(100)
    val length = 3 + draw(5)
    body.text("{")
    if (v != 1) body.text("\"qty\":").text(sp).int(if (v == 0) 101 else qty).text(",").text(sp)
    body.text("\"note\":").text(sp).text("\"").letters(length).text("\"")
    if (v != 2) body.text("}")
}

fun loginBody(v: Int, sp: String) {
    name.n = 0
    name.letters(4 + draw(6))
    pass.n = 0
    pass.letters(6 + draw(7))
    if (v == 0) pass.n = 0
    body.text("{")
    if (v != 1) body.text("\"user\":").text(sp).text("\"").add(name).text("\",").text(sp)
    body.text("\"pass\":").text(sp).text("\"").add(pass).text("\"}")
    if (v == 2) body.text("x")
}

/** Writes a request to `wire`. */
fun buildRequest() {
    wire.n = 0
    body.n = 0
    val a = draw(100)
    when {
        a < 5 -> wire.text("GET /health")
        a < 15 -> wire.text("GET /users")
        a < 35 -> wire.text("GET /users/").id()
        a < 45 -> wire.text("GET /users/").id().text("/orders")
        a < 55 -> wire.text("POST /orders")
        a < 65 -> wire.text("GET /orders/").id()
        a < 70 -> wire.text("PUT /orders/").id()
        a < 75 -> wire.text("DELETE /orders/").id()
        a < 85 -> wire.text("GET /static/a").int(draw(10)).text("/f").int(draw(100)).text(".js")
        a < 90 -> wire.text("POST /auth/login")
        a < 95 -> wire.text("GET /v1/items/").id().text("/tags/t").int(draw(50))
        a < 98 -> wire.text("GET /nope/").id()
        else -> wire.text("DELETE /users")
    }
    wire.text(" HTTP/1.1\r\nHost: api.local\r\n")

    val t = draw(20)
    val uid = 1 + draw(9999)
    val ex = draw(1000)
    if (t >= 2) {
        wire.text("Authorization: Bearer ")
        val claims = wire.n
        wire.int(uid).text(".").int(if (t == 4) NOW - 1 - ex else NOW + 1000 + ex)
        val mac = hmac(wire.b, claims, wire.n - claims)
        wire.text(".").hex(if (t < 4) mac xor (1 shl 24) else mac).text("\r\n")
    }
    if (a in 45..54 || a in 65..69 || a in 85..89) {
        val v = draw(10)
        val sp = if (draw(2) == 1) " " else ""
        if (a < 55) orderBody(v, sp) else if (a < 70) updateBody(v, sp) else loginBody(v, sp)
        wire.text("Content-Length: ").int(body.n).text("\r\n")
    }
    wire.text("\r\n").add(body)
}

// ---- radix router ----
class Node(val kind: Int, val lit: String, var first: Int, val next: Int) {
    val h = intArrayOf(-1, -1, -1, -1)
}

val nodes = ArrayList<Node>().also { it.add(Node(0, "", -1, -1)) }

fun addRoute(tpl: String, method: Int, rid: Int) {
    var cur = 0
    for (seg in tpl.substring(1).split("/")) {
        val kind = when (seg[0]) { ':' -> 1; '*' -> 2; else -> 0 }
        val lit = if (kind == 0) seg else ""
        var found = -1
        var c = nodes[cur].first
        while (c >= 0 && found < 0) {
            val nd = nodes[c]
            if (nd.kind == kind && (kind != 0 || nd.lit == lit)) found = c
            c = nd.next
        }
        if (found < 0) {
            nodes.add(Node(kind, lit, -1, nodes[cur].first))
            found = nodes.size - 1
            nodes[cur].first = found
        }
        cur = found
    }
    nodes[cur].h[method] = rid
}

val AUTH = booleanArrayOf(false, true, true, true, true, true, true, true, false, false, true)

fun parseDigits(b: ByteArray, p: Int, e: Int): Long {
    if (e <= p || e - p > 10) return -1
    var v = 0L
    for (i in p until e) {
        val c = b[i].toInt()
        if (c < 48 || c > 57) return -1
        v = v * 10 + (c - 48)
    }
    return v
}

/** Whether the text [lit] stands at [p], before [n]. */
fun startsAt(b: ByteArray, n: Int, p: Int, lit: String): Boolean {
    if (p + lit.length > n) return false
    for (i in lit.indices) if (b[p + i].toInt() != lit[i].code) return false
    return true
}

/** The user of a token `uid.exp.signature`, or -1 when it is wrong or too old. */
fun verifyToken(b: ByteArray, off: Int, e: Int): Long {
    var d1 = -1
    var d2 = -1
    for (i in off until e) {
        if (b[i].toInt() == 46) {
            if (d1 < 0) d1 = i else if (d2 < 0) d2 = i else return -1
        }
    }
    if (d1 < 0 || d2 < 0 || e - d2 - 1 != 8) return -1
    val u = parseDigits(b, off, d1)
    val ex = parseDigits(b, d1 + 1, d2)
    if (u < 0 || ex < 0) return -1
    val mac = hmac(b, off, d2 - off)
    for (i in 0 until 8) if (b[d2 + 1 + i].toInt() != HEX[mac shr (28 - 4 * i) and 15].code) return -1
    if (ex <= NOW) return -1
    return u
}

fun skipWs(b: ByteArray, p0: Int, e: Int): Int {
    var p = p0
    while (p < e && (b[p].toInt() == 32 || b[p].toInt() == 9 || b[p].toInt() == 10 || b[p].toInt() == 13)) p++
    return p
}

/** The place of the quote that ends the text from [p0], or -1; a backslash is not allowed. */
fun textEnd(b: ByteArray, p0: Int, e: Int): Int {
    var p = p0
    while (p < e && b[p].toInt() != 34 && b[p].toInt() != 92) p++
    return if (p < e && b[p].toInt() == 34) p else -1
}

val KEYS = arrayOf("", "user", "qty", "sku", "note", "pass")
fun keyId(b: ByteArray, p: Int, e: Int): Int {
    for (id in 1..5) if (KEYS[id].length == e - p && startsAt(b, e, p, KEYS[id])) return id
    return 0
}

/**
 * What the last body held, by the number of the key: 1 for a number, 2 for a text, 0 for nothing;
 * and the number or the length of the text.
 */
val types = IntArray(6)
val values = LongArray(6)

/** Reads a JSON object to `types` and `values`; returns whether it is well formed. */
fun parseJson(b: ByteArray, off: Int, e: Int): Boolean {
    Arrays.fill(types, 0)
    var p = skipWs(b, off, e)
    if (p >= e || b[p].toInt() != 123) return false
    p = skipWs(b, p + 1, e)
    if (p < e && b[p].toInt() == 125) return skipWs(b, p + 1, e) == e
    while (true) {
        if (p >= e || b[p].toInt() != 34) return false
        var end = textEnd(b, p + 1, e)
        if (end < 0) return false
        val key = keyId(b, p + 1, end)
        p = skipWs(b, end + 1, e)
        if (p >= e || b[p].toInt() != 58) return false
        p = skipWs(b, p + 1, e)
        if (p < e && b[p].toInt() == 34) {
            end = textEnd(b, p + 1, e)
            if (end < 0) return false
            types[key] = 2
            values[key] = (end - p - 1).toLong()
            p = end + 1
        } else {
            val start = if (p < e && b[p].toInt() == 45) p + 1 else p
            end = start
            while (end < e && b[end] in 48..57) end++
            val v = parseDigits(b, start, end)
            if (v < 0) return false
            types[key] = 1
            values[key] = if (start > p) -v else v
            p = end
        }
        p = skipWs(b, p, e)
        if (p >= e) return false
        val c = b[p].toInt()
        p = skipWs(b, p + 1, e)
        if (c == 125) return p == e
        if (c != 44) return false
    }
}

fun hasInt(id: Int, lo: Long, hi: Long) = types[id] == 1 && values[id] in lo..hi
fun hasStr(id: Int, lo: Long, hi: Long) = types[id] == 2 && values[id] in lo..hi

fun bodyValid(rid: Int, b: ByteArray, off: Int, e: Int): Boolean {
    if (!parseJson(b, off, e)) return false
    if (rid == 4) return hasInt(1, 1, 9999) && hasInt(2, 1, 100) && hasStr(3, 4, 4)
    if (rid == 6) return hasInt(2, 1, 100) && (types[4] == 0 || hasStr(4, 0, 1000))
    return hasStr(1, 1, 64) && hasStr(5, 1, 64)
}

val VERBS = arrayOf("GET ", "POST ", "PUT ", "DELETE ")
var pidOut = 0L

fun handle(b: ByteArray, n: Int): Int {
    pidOut = 0
    var method = 0
    while (method < 4 && !startsAt(b, n, 0, VERBS[method])) method++
    if (method == 4) return 400
    var p = VERBS[method].length
    val po = p
    while (p < n && b[p].toInt() != 32) p++
    val pe = p
    while (p < n && b[p].toInt() != 13) p++
    p += 2

    var tokOff = -1
    var tokEnd = -1
    var clen = -1L
    while (p < n && b[p].toInt() != 13) {
        var le = p
        while (le < n && b[le].toInt() != 13) le++
        if (startsAt(b, le, p, "Authorization: Bearer ")) {
            tokOff = p + 22
            tokEnd = le
        } else if (startsAt(b, le, p, "Content-Length: ")) clen = parseDigits(b, p + 16, le)
        p = le + 2
    }
    p = minOf(p + 2, n) // the body goes from here to the end
    if (clen >= 0 && clen != (n - p).toLong()) return 400

    if (pe == po || b[po].toInt() != 47) return 404
    var cur = 0
    var nparam = 0
    var badId = false
    var pid = -1L
    var i = po + 1
    while (i <= pe) {
        var e = i
        while (e < pe && b[e].toInt() != 47) e++
        if (e == i) return 404
        var st = -1
        var pm = -1
        var wc = -1
        var c = nodes[cur].first
        while (c >= 0 && st < 0) {
            val nd = nodes[c]
            if (nd.kind == 1) pm = c
            else if (nd.kind == 2) wc = c
            else if (nd.lit.length == e - i && startsAt(b, e, i, nd.lit)) st = c
            c = nd.next
        }
        if (st >= 0) cur = st
        else if (pm >= 0) {
            cur = pm
            if (nparam == 0) {
                pid = parseDigits(b, i, e)
                badId = pid < 0
            }
            nparam++
        } else if (wc >= 0) {
            cur = wc
            break
        } else return 404
        i = e + 1
    }
    val hs = nodes[cur].h
    val rid = hs[method]
    if (rid < 0) return if (hs.any { it >= 0 }) 405 else 404
    pidOut = if (badId || pid < 0) 0 else pid

    if (AUTH[rid]) {
        if (tokOff < 0) return 401
        val uid = verifyToken(b, tokOff, tokEnd)
        if (uid < 0) return 401
        if ((rid == 6 || rid == 7) && uid % 13 == 0L) return 403
    }
    if (badId) return 400
    if ((rid == 4 || rid == 6 || rid == 9) && !bodyValid(rid, b, p, n)) return 400
    if (rid == 2 && pid > 90000) return 404
    if (rid == 4) return 201
    if (rid == 5 && pid % 7 == 0L) return 404
    if (rid == 7) return 204
    return 200
}

fun main() {
    addRoute("/health", 0, 0)
    addRoute("/users", 0, 1)
    addRoute("/users/:id", 0, 2)
    addRoute("/users/:id/orders", 0, 3)
    addRoute("/orders", 1, 4)
    addRoute("/orders/:id", 0, 5)
    addRoute("/orders/:id", 2, 6)
    addRoute("/orders/:id", 3, 7)
    addRoute("/static/*path", 0, 8)
    addRoute("/auth/login", 1, 9)
    addRoute("/v1/items/:id/tags/:tag", 0, 10)

    var cs = 0L
    var sumPid = 0L
    var ok2xx = 0L
    val byStatus = LongArray(600)
    for (i in 0 until NREQ) {
        buildRequest()
        val st = handle(wire.b, wire.n)
        byStatus[st]++
        cs += st.toLong() * (i % 97 + 1)
        sumPid += pidOut
        if (st < 300) ok2xx++
    }
    var mix = 0L
    for (s in 0 until 600) mix += byStatus[s] * (s % 53 + 1) * (s / 100 + 1)
    cs += sumPid + 5 * ok2xx + 7 * mix
    println("CHECKSUM=$cs")
}
