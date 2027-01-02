/* 18_stdlib_core_algorithms - one checksum from four std-style kernels:
   (A) field extraction with a KMP automaton over 3000 generated log lines,
   (B) strict UTF-8 validation/counting over 60 documents (some corrupted),
   (C) SQL-ish filter / group-by / order-by-limit over 6000 rows x 24 queries,
   (D) HM-style type unification (union-find, iterative) over 8504 type nodes. */
const val MOD = 1_000_000_007L
const val NL = 3000
const val NDOC = 60
const val PERDOC = 200
const val NR = 6000
const val NQ = 24
const val NVARS = 2500
const val NCOMP = 6000
const val NCON = 5000
const val NTOT = NVARS + 4 + NCOMP

var rng = 18018

/** The next number below [m]. The product modulo 2^31 - 1: the bits above the 31st count once more from below. */
fun draw(m: Int): Int {
    val x = rng * 48271L
    var s = (x.toInt() and Int.MAX_VALUE) - Int.MAX_VALUE + (x ushr 31).toInt()
    if (s < 0) s += Int.MAX_VALUE
    rng = s
    return s % m
}

var cs = 0L
fun fold(v: Int) {
    cs = (cs * 131 + v) % MOD
}

// ---------- (A) log extraction ----------
fun buildDfa(needle: String): ByteArray {
    val n = needle.length
    val dfa = ByteArray(n * 256)
    dfa[needle[0].code] = 1
    var x = 0
    for (j in 1 until n) {
        System.arraycopy(dfa, x * 256, dfa, j * 256, 256)
        dfa[j * 256 + needle[j].code] = (j + 1).toByte()
        x = dfa[x * 256 + needle[j].code].toInt()
    }
    return dfa
}

val line = ByteArray(160)

/** The number after the first needle of [n] bytes that digits follow, or -1. */
fun extract(line: ByteArray, e: Int, dfa: ByteArray, n: Int): Int {
    var st = 0
    var i = 0
    while (i < e) {
        st = dfa[st * 256 + line[i++]].toInt()
        if (st == n) {
            val start = i
            var v = 0
            while (i < e && line[i] in 48..57) v = v * 10 + (line[i++] - 48)
            if (i > start) return v
            st = 0
        }
    }
    return -1
}

@Suppress("DEPRECATION", "PLATFORM_CLASS_MAPPED_TO_KOTLIN")
fun put(at: Int, s: String): Int {
    (s as java.lang.String).getBytes(0, s.length, line, at)
    return at + s.length
}

fun putTwo(at: Int, v: Int) {
    line[at] = (48 + v / 10).toByte()
    line[at + 1] = (48 + v % 10).toByte()
}

fun putInt(at: Int, v: Int): Int {
    var end = at + 1
    var rest = v
    while (rest > 9) {
        rest /= 10
        end++
    }
    rest = v
    for (i in end - 1 downTo at) {
        line[i] = (48 + rest % 10).toByte()
        rest /= 10
    }
    return end
}

val LEVELS = arrayOf("INFO", "WARN", "ERROR", "DEBUG")
val CODES = intArrayOf(200, 201, 204, 301, 400, 401, 404, 500, 503)

/** Writes the log line [i] and returns its length. */
fun writeLine(i: Int): Int {
    putTwo(5, 1 + draw(12))
    putTwo(8, 1 + draw(28))
    putTwo(11, draw(24))
    putTwo(14, draw(60))
    putTwo(17, draw(60))
    var e = put(put(20, LEVELS[draw(4)]), " svc-")
    putTwo(e, draw(100))
    e = put(putInt(put(e + 2, " user="), draw(100000)), " status=")
    val code = CODES[draw(9)]
    val ms = draw(3000)
    e = if (i % 13 == 5) put(e, "abc") else putInt(e, code)
    return if (i % 17 == 3) e else put(putInt(put(e, " took="), ms), "ms")
}

fun partA() {
    val dStatus = buildDfa("status=")
    val dTook = buildDfa("took=")
    val dUser = buildDfa("user=")
    val cls = IntArray(8)
    var tookSum = 0
    var tookMax = 0
    var tookN = 0
    var userSum = 0
    var bad = 0
    var total = 0
    put(0, "2026-mm-dd hh:mm:ss ")
    for (i in 0 until NL) {
        val e = writeLine(i)
        val st = extract(line, e, dStatus, 7)
        if (st < 0) bad++ else cls[st / 100]++
        val tk = extract(line, e, dTook, 5)
        if (tk >= 0) {
            tookSum += tk
            tookN++
            tookMax = maxOf(tookMax, tk)
        }
        userSum += extract(line, e, dUser, 5)
        total += e + 1
    }
    for (c in cls) fold(c)
    for (v in intArrayOf(tookSum, tookMax, tookN, userSum, bad, total)) fold(v)
}

// ---------- (B) UTF-8 ----------
fun cont(b: Byte) = b < -64

fun utf8Valid(d: ByteArray, n: Int): Boolean {
    var i = 0
    while (i < n) {
        val b0 = d[i].toInt() and 255
        if (b0 < 128) {
            i++
        } else if (b0 < 194) {
            return false
        } else if (b0 < 224) {
            if (i + 1 >= n || !cont(d[i + 1])) return false
            i += 2
        } else if (b0 < 240) {
            if (i + 2 >= n || !cont(d[i + 1]) || !cont(d[i + 2])) return false
            val cp = ((b0 and 15) shl 12) or ((d[i + 1].toInt() and 63) shl 6) or (d[i + 2].toInt() and 63)
            if (cp < 2048 || cp in 55296..57343) return false
            i += 3
        } else if (b0 < 245) {
            if (i + 3 >= n || !cont(d[i + 1]) || !cont(d[i + 2]) || !cont(d[i + 3])) return false
            val cp = ((b0 and 7) shl 18) or ((d[i + 1].toInt() and 63) shl 12) or
                ((d[i + 2].toInt() and 63) shl 6) or (d[i + 3].toInt() and 63)
            if (cp < 65536 || cp > 1114111) return false
            i += 4
        } else {
            return false
        }
    }
    return true
}

fun utf8Count(d: ByteArray, n: Int): Int {
    var c = 0
    for (i in 0 until n) if (!cont(d[i])) c++
    return c
}

/** Writes a code point and returns the place after it. */
fun encode(cp: Int, o: ByteArray, start: Int): Int {
    var at = start
    if (cp < 128) {
        o[at] = cp.toByte()
        return at + 1
    }
    if (cp < 2048) {
        o[at] = (192 or (cp shr 6)).toByte()
    } else {
        if (cp < 65536) {
            o[at] = (224 or (cp shr 12)).toByte()
        } else {
            o[at++] = (240 or (cp shr 18)).toByte()
            o[at] = (128 or ((cp shr 12) and 63)).toByte()
        }
        o[++at] = (128 or ((cp shr 6) and 63)).toByte()
    }
    o[at + 1] = (128 or (cp and 63)).toByte()
    return at + 2
}

fun partB() {
    val badb = intArrayOf(0x80, 0xC0, 0xC1, 0xF5, 0xFF, 0xE0)
    val doc = ByteArray(PERDOC * 4)
    var validDocs = 0
    var totalCp = 0
    for (d in 0 until NDOC) {
        var n = 0
        for (k in 0 until PERDOC) {
            val cat = draw(4)
            val r = draw(Int.MAX_VALUE)
            val cp = when (cat) {
                0 -> r % 128
                1 -> 128 + r % 1920
                2 -> 2048 + r % 53248
                else -> 65536 + r % 1048576
            }
            n = encode(cp, doc, n)
        }
        if (d % 5 == 2) {
            val p = draw(n)
            doc[p] = badb[draw(6)].toByte()
        }
        val ok = utf8Valid(doc, n)
        val cnt = if (ok) utf8Count(doc, n) else 0
        fold(if (ok) 1 else 0)
        fold(cnt)
        fold(n)
        if (ok) validDocs++
        totalCp += cnt
    }
    fold(validDocs)
    fold(totalCp)
}

// ---------- (C) SQL-ish ----------
fun partC() {
    val dept = ByteArray(NR)
    val age = ByteArray(NR)
    val act = ByteArray(NR)
    val sal = IntArray(NR)
    for (i in 0 until NR) {
        dept[i] = draw(16).toByte()
        age[i] = (18 + draw(50)).toByte()
        sal[i] = 30000 + draw(90000)
        act[i] = if (draw(10) != 0) 1 else 0
    }
    for (q in 0 until NQ) {
        val ageLo = 18 + draw(30)
        val salMax = 40000 + draw(80000)
        val need = draw(2)
        val cnt = IntArray(16)
        val sum = IntArray(16)
        val mx = IntArray(16)
        for (i in 0 until NR) {
            // Without a jump, as no processor can guess it: all bits set for a row that counts, none for another.
            val g = dept[i].toInt()
            val a = age[i].toInt()
            val s = sal[i]
            val hit = (((a - ageLo) or (salMax - 1 - s) or (act[i] - need)) shr 31).inv()
            cnt[g] -= hit
            sum[g] += s and hit
            if (a and hit > mx[g]) mx[g] = a
        }
        for (pick in 0 until 3) {
            var best = -1
            for (g in 0 until 16) if (cnt[g] >= 5 && (best < 0 || sum[g] > sum[best])) best = g
            if (best >= 0) {
                fold(best)
                fold(cnt[best])
                fold(sum[best])
                fold(mx[best])
                fold(sum[best] / ((best + 1) * 1000))
                cnt[best] = 0 // taken
            } else {
                fold(999)
            }
        }
    }
}

// ---------- (D) HM unification ----------
val kind = ByteArray(NTOT) // 0 variable, 1 base, 2 compound
val na = IntArray(NTOT)
val nb = IntArray(NTOT)
val parent = IntArray(NTOT) { it }
val stkA = IntArray(NTOT + 2)
val stkB = IntArray(NTOT + 2)
var unions = 0

fun find(parent: IntArray, start: Int): Int {
    var x = start
    while (true) {
        val up = parent[x]
        if (up == x) return x
        val next = parent[up]
        parent[x] = next
        x = next
    }
}

fun unify(x: Int, y: Int): Boolean {
    stkA[0] = x
    stkB[0] = y
    var sp = 1
    while (sp > 0) {
        sp--
        val rx = find(parent, stkA[sp])
        val ry = find(parent, stkB[sp])
        if (rx == ry) continue
        val kx = kind[rx].toInt()
        val ky = kind[ry].toInt()
        if (kx == 0) {
            parent[rx] = ry
        } else if (ky == 0) {
            parent[ry] = rx
        } else if (kx != ky || (kx == 1 && na[rx] != na[ry])) {
            return false
        } else {
            parent[ry] = rx
            if (kx == 2) {
                stkA[sp] = na[rx]
                stkB[sp++] = na[ry]
                stkA[sp] = nb[rx]
                stkB[sp++] = nb[ry]
            }
        }
        unions++
    }
    return true
}

fun partD() {
    for (c in 0 until 4) {
        kind[NVARS + c] = 1
        na[NVARS + c] = c
    }
    for (i in NVARS + 4 until NTOT) {
        kind[i] = 2
        na[i] = draw(i)
        nb[i] = draw(i)
    }
    var fails = 0
    for (c in 0 until NCON) {
        val x = draw(if (draw(2) == 0) NVARS else NTOT)
        if (!unify(x, draw(NTOT))) fails++
    }
    fold(fails)
    fold(unions)
    var classes = 0
    for (i in 0 until NTOT) {
        val r = find(parent, i)
        if (r == i) classes++
        fold(r * 3 + kind[r])
    }
    fold(classes)
}

fun main() {
    partA()
    partB()
    partC()
    partD()
    println("CHECKSUM=$cs")
}
