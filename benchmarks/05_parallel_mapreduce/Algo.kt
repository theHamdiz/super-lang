/* 05_parallel_mapreduce — 64 KiB corpus, word + 3-gram frequencies: one table per part, merged */
import java.util.Arrays

const val CORPUS = 65536
const val BUCKETS = 65536
const val PARTS = 32
const val LOW = 0xFFFFFFFFL
val WORDS = arrayOf("alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf", "hotel", "india", "juliet")

/** Add `add` to the count of `key`. The upper half of an entry is the key, the lower the count; 0 is free. */
fun bump(tab: LongArray, key: Int, add: Int) {
    var at = key and (BUCKETS - 1)
    while (tab[at] != 0L && (tab[at] shr 32).toInt() != key) at = (at + 1) and (BUCKETS - 1)
    tab[at] = (key.toLong() shl 32) or ((tab[at] and LOW) + add)
}

/** The FNV-1a hash of `n` bytes from `start`. */
fun hashBytes(data: ByteArray, start: Int, n: Int): Int {
    var h = 0x811c9dc5.toInt()
    for (i in start until start + n) h = (h xor data[i].toInt()) * 16777619
    return h
}

fun isLetter(b: Byte): Boolean = b in 97..122

fun scan(text: ByteArray, begin: Int, end: Int, tab: LongArray) {
    var i = begin
    while (i < end) {
        while (i < end && !isLetter(text[i])) i++
        val start = i
        while (i < end && isLetter(text[i])) i++
        val len = i - start
        if (len > 0) bump(tab, hashBytes(text, start, len), 1)
        if (len >= 3) bump(tab, hashBytes(text, start, 3) xor 0xC0FFEE, 1)
    }
}

/** Add the counts of a part to `merged` and clear its table; most groups of four places are free. */
fun merge(merged: LongArray, tab: LongArray) {
    for (at in 0 until BUCKETS step 4) {
        if ((tab[at] or tab[at + 1] or tab[at + 2] or tab[at + 3]) == 0L) continue
        for (k in at until at + 4) {
            if (tab[k] != 0L) bump(merged, (tab[k] shr 32).toInt(), tab[k].toInt())
            tab[k] = 0
        }
    }
}

fun summarize(tab: LongArray): Long {
    var total = 0L
    var best = 0L
    var bestKey = 0L
    for (entry in tab) {
        if (entry == 0L) continue
        val key = entry ushr 32
        val count = entry and LOW
        total += count
        if (count > best || (count == best && key < bestKey)) {
            best = count
            bestKey = key
        }
    }
    return total xor (best * 1315423911L) xor bestKey
}

fun main() {
    val text = ByteArray(CORPUS)
    Arrays.fill(text, 'x'.code.toByte())
    var rng = 370945
    var off = 0
    while (off + 16 < CORPUS) {
        rng = (rng * 1103515245 + 12345) and 0x7fffffff
        for (c in WORDS[rng % 10]) text[off++] = c.code.toByte()
        text[off++] = ' '.code.toByte()
    }

    // Starting threads takes longer than all of the counting, so the parts are counted one after the other.
    val tab = LongArray(BUCKETS)
    val merged = LongArray(BUCKETS)
    val part = CORPUS / PARTS
    for (p in 0 until PARTS) {
        scan(text, p * part, (p + 1) * part, tab)
        merge(merged, tab)
    }
    summarize(merged)

    // The parts may cut words, so the checksum comes from one more pass over the whole text.
    scan(text, 0, CORPUS, tab)
    println("CHECKSUM=${summarize(tab)}")
}
