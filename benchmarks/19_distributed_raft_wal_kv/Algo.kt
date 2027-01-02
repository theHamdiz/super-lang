/* 19_distributed_raft_wal_kv - single-process Raft log replication (leader + 2 followers):
   CRC32-protected WAL records, lossy/corrupting virtual links, majority commit, KV state machine. */
import java.util.zip.CRC32

const val MOD = 1_000_000_007L
const val TICKS = 6000
const val DRAIN = 200
const val REC = 20
const val BATCH = 4
const val KEYS = 512
const val DROP_PCT = 35
const val ACK_DROP_PCT = 15
const val CORRUPT_PCT = 3
const val CAP = TICKS * REC

val CRC = CRC32()

fun crc32(d: ByteArray, off: Int, n: Int): Int {
    CRC.reset()
    CRC.update(d, off, n)
    return CRC.value.toInt()
}

fun put32(p: ByteArray, o: Int, v: Int) {
    p[o] = (v shr 24).toByte()
    p[o + 1] = (v shr 16).toByte()
    p[o + 2] = (v shr 8).toByte()
    p[o + 3] = v.toByte()
}

fun get32(p: ByteArray, o: Int): Int =
    (p[o].toInt() shl 24) or ((p[o + 1].toInt() and 255) shl 16) or
        ((p[o + 2].toInt() and 255) shl 8) or (p[o + 3].toInt() and 255)

fun intact(p: ByteArray, o: Int) = crc32(p, o, 16) == get32(p, o + 16)

var rng = 19019

/** The next number below [m]. The product modulo 2^31 - 1: the bits above the 31st count once more from below. */
fun draw(m: Int): Int {
    val x = rng * 48271L
    var s = (x.toInt() and Int.MAX_VALUE) - Int.MAX_VALUE + (x ushr 31).toInt()
    if (s < 0) s += Int.MAX_VALUE
    rng = s
    return s % m
}

class Node {
    val wal = ByteArray(CAP)
    val kv = IntArray(KEYS)
    var len = 0
    var applied = 0
    var match = 0
    var next = 1

    fun applyUpto(upto: Int) {
        while (applied < upto) {
            val o = applied * REC
            if (intact(wal, o)) kv[get32(wal, o + 8) % KEYS] = get32(wal, o + 12)
            applied++
        }
    }
}

val leader = Node()
val followers = arrayOf(Node(), Node())
var commit = 0
var sent = 0
var dropped = 0
var crcRejects = 0
var acksLost = 0

fun append() {
    val w = leader.wal
    val o = leader.len * REC
    put32(w, o, ++leader.len)
    put32(w, o + 4, 1)
    put32(w, o + 8, draw(KEYS))
    put32(w, o + 12, draw(1000000))
    put32(w, o + 16, crc32(w, o, 16))
}

val msg = ByteArray(BATCH * REC)

/** Takes the records of the message that follow the log of [f]. */
fun receive(f: Node, size: Int) {
    for (o in 0 until size step REC) {
        if (!intact(msg, o)) {
            crcRejects++
            return
        }
        val idx = get32(msg, o)
        if (idx == f.len + 1) {
            System.arraycopy(msg, o, f.wal, f.len * REC, REC)
            f.len++
        } else if (idx > f.len + 1) return
    }
}

fun replicate(f: Node, leaderCommit: Int) {
    val size = minOf(leader.len - f.next + 1, BATCH) * REC
    if (size <= 0) return
    val drop = draw(100)
    val corrupt = draw(100)
    val loseAck = draw(100)
    sent++
    if (drop < DROP_PCT) {
        dropped++
        return
    }
    System.arraycopy(leader.wal, (f.next - 1) * REC, msg, 0, size)
    if (corrupt < CORRUPT_PCT) {
        val at = draw(size)
        msg[at] = (msg[at].toInt() xor 0x5A).toByte()
    }
    receive(f, size)
    f.applyUpto(minOf(leaderCommit, f.len))
    if (loseAck < ACK_DROP_PCT) {
        acksLost++
        return
    }
    f.match = maxOf(f.match, f.len)
    f.next = f.len + 1
}

fun median(a: Int, b: Int, c: Int) = maxOf(minOf(a, b), minOf(maxOf(a, b), c))

fun main() {
    val (second, third) = followers
    for (t in 0 until TICKS + DRAIN) {
        if (t < TICKS) append()
        val leaderCommit = commit
        replicate(second, leaderCommit)
        replicate(third, leaderCommit)
        commit = maxOf(commit, median(leader.len, second.match, third.match))
        leader.applyUpto(commit)
    }

    var cs = 0L
    fun fold(v: Int) {
        cs = (cs * 131 + Integer.toUnsignedLong(v)) % MOD
    }
    val nodes = arrayOf(leader, second, third)
    for (n in nodes) fold(n.len)
    fold(commit)
    for (n in nodes) fold(n.applied)
    for (v in intArrayOf(sent, dropped, crcRejects, acksLost)) fold(v)
    for (n in nodes) {
        var d = 0L
        for (v in n.kv) d = (d * 131 + v) % MOD
        fold(d.toInt())
    }
    for (n in arrayOf(leader, second)) fold(crc32(n.wal, 0, n.len * REC))
    println("CHECKSUM=$cs")
}
