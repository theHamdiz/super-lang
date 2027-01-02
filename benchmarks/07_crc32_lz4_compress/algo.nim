# 07_crc32 - IEEE CRC32 on an expanded LCG-scrambled block
import std/strutils

const Seed = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ.."

{.push header: "<immintrin.h>".}
type Block {.importc: "__m128i".} = object
proc load(p: pointer): Block {.importc: "_mm_loadu_si128".}
proc toBlock(v: cint): Block {.importc: "_mm_cvtsi32_si128".}
proc toBlock(high, low: int64): Block {.importc: "_mm_set_epi64x".}
proc `xor`(a, b: Block): Block {.importc: "_mm_xor_si128".}
proc multiply(a, b: Block; which: cint): Block {.importc: "_mm_clmulepi64_si128".}
{.pop.}

# One byte after the other, without a table: for the last few.
proc crcBytes(start: uint32; data: openArray[char]): uint32 =
  result = start
  for c in data:
    result = result xor uint32(c)
    for _ in 0..<8: result = (result shr 1) xor (0xEDB88320'u32 and (0'u32 - (result and 1)))

# A block of 16 bytes stands for all bytes before it: multiplying its halves without carry by two powers of
# x moves it over the next block. What the last one leaves is found byte by byte. For 16 bytes and more.
proc crc32(data: string): uint32 =
  let powers = toBlock(0x00ccaa009e, 0x01751997d0)
  var sum = load(addr data[0]) xor toBlock(-1)
  var i = 16
  while i + 16 <= data.len:
    sum = multiply(sum, powers, 0x00) xor multiply(sum, powers, 0x11) xor load(addr data[i])
    i += 16
  let left = crcBytes(0, cast[array[16, char]](sum))
  not crcBytes(left, data.toOpenArray(i, data.high))

proc main() =
  var data = Seed
  for _ in 0..<6: data = data & data

  var rng = 8137778'u64
  var acc = 0
  for i in 0..<4096:
    rng = (rng * 1103515245 + 12345) mod 2147483648'u64
    acc += int(rng mod 255) + ord(data[i mod data.len])

  let payload = data.repeat(9)
  let c1 = crc32(payload)
  let c2 = crc32(data)
  echo "CHECKSUM=", int(c1) + int(c2) + acc mod 1000

main()
