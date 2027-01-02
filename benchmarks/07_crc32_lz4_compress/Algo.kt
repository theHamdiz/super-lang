/* 07_crc32 — IEEE CRC32 on expanded LCG-scrambled block */
import java.util.zip.CRC32

fun crc32(data: ByteArray): Long {
    val crc = CRC32()
    crc.update(data)
    return crc.value
}

fun main() {
    val seed = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ.."
    val block = seed.repeat(64).toByteArray()
    val payload = ByteArray(9 * block.size)
    for (i in 0 until 9) System.arraycopy(block, 0, payload, i * block.size, block.size)
    var rng = 8137778
    var acc = 0L
    for (i in 0 until 4096) {
        rng = (rng * 1103515245 + 12345) and 0x7fffffff
        acc += rng % 255 + block[i % block.size]
    }
    println("CHECKSUM=${crc32(payload) + crc32(block) + acc % 1000}")
}
