/* 04_json_serde — 10k orders written as one JSON text and parsed again (no JSON in the standard library) */
const val N = 10000
val WORDS = arrayOf(
    "plain text", "say \"hi\"", "C:\\temp\\", "line\nbreak",
    "tab\there", "caf\u00e9 au lait", "a/b & <c>", "\u0001mark",
)

class Order(val id: Long, val total: Long, val qty: Long, val note: String)

var rng = 4861952L
fun lcg(): Long {
    rng = (rng * 1103515245L + 12345L) % 2147483648L
    return rng
}

// ---- writing ----

fun StringBuilder.putString(s: String) {
    append('"')
    var from = 0
    for (i in s.indices) {
        val c = s[i]
        if (c >= ' ' && c != '"' && c != '\\') continue
        append(s, from, i)
        from = i + 1
        when (c) {
            '"' -> append("\\\"")
            '\\' -> append("\\\\")
            '\n' -> append("\\n")
            '\t' -> append("\\t")
            '\r' -> append("\\r")
            '\b' -> append("\\b")
            '\u000c' -> append("\\f")
            else -> append("\\u").append(c.code.toString(16).padStart(4, '0'))
        }
    }
    append(s, from, s.length).append('"')
}

fun encode(orders: List<Order>): String = buildString {
    append("{\"orders\":[")
    for ((i, o) in orders.withIndex()) {
        if (i > 0) append(',')
        append("{\"id\":").append(o.id)
        append(",\"note\":")
        putString(o.note)
        append(",\"qty\":").append(o.qty)
        append(",\"total\":").append(o.total)
        append('}')
    }
    append("]}")
}

// ---- parsing ----

class Reader(private val text: String) {
    private var at = 0

    private fun bad(what: String): Nothing = throw IllegalArgumentException("$what at $at")

    private fun skipSpace() {
        while (at < text.length && (text[at] == ' ' || text[at] == '\n' || text[at] == '\t' || text[at] == '\r')) at++
    }

    /** Whether [c] comes next; if so, it is read. */
    private fun nextIs(c: Char): Boolean {
        skipSpace()
        if (at == text.length || text[at] != c) return false
        at++
        return true
    }

    private fun expect(c: Char) {
        if (!nextIs(c)) bad("expected '$c'")
    }

    private fun int(): Long {
        val negative = nextIs('-')
        val start = at
        var v = 0L
        while (at < text.length && text[at] in '0'..'9') v = Math.addExact(Math.multiplyExact(v, 10L), (text[at++] - '0').toLong())
        if (at == start) bad("expected a number")
        return if (negative) -v else v
    }

    private fun hex4(): Char {
        if (at + 4 > text.length) bad("short \\u escape")
        var v = 0
        repeat(4) {
            val d = Character.digit(text[at++], 16)
            if (d < 0) bad("bad \\u escape")
            v = v * 16 + d
        }
        return v.toChar()
    }

    private fun string(): String {
        expect('"')
        val from = at
        while (at < text.length && text[at] >= ' ' && text[at] != '"' && text[at] != '\\') at++
        // Without an escape, the string is a part of the text.
        if (at < text.length && text[at] == '"') return text.substring(from, at++)
        val out = StringBuilder().append(text, from, at)
        while (true) {
            if (at == text.length || text[at] < ' ') bad("string without an end")
            val c = text[at++]
            if (c == '"') return out.toString()
            if (c != '\\') {
                out.append(c)
                continue
            }
            if (at == text.length) bad("string without an end")
            when (val e = text[at++]) {
                '"', '\\', '/' -> out.append(e)
                'n' -> out.append('\n')
                't' -> out.append('\t')
                'r' -> out.append('\r')
                'b' -> out.append('\b')
                'f' -> out.append('\u000c')
                'u' -> out.append(hex4())
                else -> bad("unknown escape")
            }
        }
    }

    private fun order(): Order {
        var id = 0L
        var total = 0L
        var qty = 0L
        var note = ""
        expect('{')
        if (!nextIs('}')) {
            do {
                val key = string()
                expect(':')
                when (key) {
                    "id" -> id = int()
                    "total" -> total = int()
                    "qty" -> qty = int()
                    "note" -> note = string()
                    else -> bad("unknown key")
                }
            } while (nextIs(','))
            expect('}')
        }
        return Order(id, total, qty, note)
    }

    fun orders(): List<Order> {
        val out = ArrayList<Order>()
        expect('{')
        if (string() != "orders") bad("unknown key")
        expect(':')
        expect('[')
        if (!nextIs(']')) {
            do out.add(order()) while (nextIs(','))
            expect(']')
        }
        expect('}')
        skipSpace()
        if (at < text.length) bad("text after the end")
        return out
    }
}

fun main() {
    val made = List(N) {
        val id = lcg() % 1000000
        val total = lcg() % 100000
        val qty = lcg() % 8 + 1
        val a = WORDS[(lcg() / 256 % 8).toInt()]
        val b = WORDS[(lcg() / 256 % 8).toInt()]
        Order(id, total, qty, "$a, $b")
    }

    val text = encode(made)
    var cs = text.toByteArray().size.toLong()
    for (o in Reader(text).orders()) {
        val note = o.note.toByteArray()
        cs += 2 * (o.id + o.total + o.qty * 17) + note.size + note.last()
    }
    println("CHECKSUM=$cs")
}
