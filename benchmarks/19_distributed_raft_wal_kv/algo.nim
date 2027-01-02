# 19_distributed_raft_wal_kv - single-process Raft log replication (leader + 2 followers):
# CRC32-protected WAL records, lossy/corrupting virtual links, majority commit, KV state machine.
import std/endians

const
  Mod = 1_000_000_007
  Ticks = 6000
  Drain = 200
  Rec = 20
  Batch = 4
  Keys = 512
  DropPct = 35
  AckDropPct = 15
  CorruptPct = 3

type
  M128i {.importc: "__m128i", header: "<immintrin.h>".} = object
  Node = object
    wal: seq[byte]
    len, applied: int
    kv: array[Keys, uint32]
  Lcg = object
    state: uint64

proc next(r: var Lcg; n: int): int {.inline.} =
  r.state = r.state * 48271 mod 2147483647
  int(r.state mod uint64(n))

{.push header: "<immintrin.h>".}
proc mm_loadu_si128(p: pointer): M128i {.importc: "_mm_loadu_si128".}
proc mm_set_epi64x(high, low: int64): M128i {.importc: "_mm_set_epi64x".}
proc mm_clmulepi64_si128(a, b: M128i; halves: cint): M128i {.importc: "_mm_clmulepi64_si128".}
proc mm_srli_si128(a: M128i; bytes: cint): M128i {.importc: "_mm_srli_si128".}
proc mm_extract_epi32(a: M128i; at: cint): uint32 {.importc: "_mm_extract_epi32".}
proc `xor`(a, b: M128i): M128i {.importc: "_mm_xor_si128".}
proc `and`(a, b: M128i): M128i {.importc: "_mm_and_si128".}
{.pop.}

# CRC-32 of 16 or more bytes: folds 16 at a time by multiplying without carry, then reduces what is left.
proc crc32(d: openArray[byte]): uint32 =
  let by16 = mm_set_epi64x(0x0ccaa009e, 0x1751997d0)
  let by8 = mm_set_epi64x(0, 0x163cd6124)
  let divisor = mm_set_epi64x(0x1f7011641, 0x1db710641)
  let low = mm_set_epi64x(0xffffffff, 0xffffffff)
  var a = mm_loadu_si128(unsafeAddr d[0]) xor mm_set_epi64x(0, 0xffffffff)
  var at = 16
  while at + 16 <= d.len:
    let folded = mm_clmulepi64_si128(a, by16, 0x00) xor mm_clmulepi64_si128(a, by16, 0x11)
    a = folded xor mm_loadu_si128(unsafeAddr d[at])
    at += 16
  a = mm_srli_si128(a, 8) xor mm_clmulepi64_si128(a, by16, 0x10)
  a = mm_srli_si128(a, 4) xor mm_clmulepi64_si128(a and low, by8, 0x00)
  let q = mm_clmulepi64_si128(a and low, divisor, 0x10) and low
  result = mm_extract_epi32(a xor mm_clmulepi64_si128(q, divisor, 0x00), 1)
  for i in at..<d.len: # the last bytes, bit by bit
    result = result xor d[i]
    for _ in 0..<8:
      result = if (result and 1) == 1: (result shr 1) xor 0xEDB88320'u32 else: result shr 1
  result = not result

proc put32(p: var openArray[byte]; at: int; v: uint32) {.inline.} = bigEndian32(addr p[at], unsafeAddr v)

proc get32(p: openArray[byte]; at: int): uint32 {.inline.} = bigEndian32(addr result, unsafeAddr p[at])

proc intact(p: openArray[byte]; at: int): bool {.inline.} =
  crc32(p.toOpenArray(at, at + 15)) == p.get32(at + 16)

# Applies log entries up to `upto` to the KV map and checks each CRC again.
proc applyUpto(n: var Node; upto: int) =
  while n.applied < upto:
    let at = n.applied * Rec
    if n.wal.intact(at):
      n.kv[n.wal.get32(at + 8) mod Keys] = n.wal.get32(at + 12)
    inc n.applied

proc append(n: var Node; rng: var Lcg) =
  let at = n.len * Rec
  n.wal.put32(at, uint32(n.len + 1))
  n.wal.put32(at + 4, 1)
  n.wal.put32(at + 8, uint32(rng.next(Keys)))
  n.wal.put32(at + 12, uint32(rng.next(1_000_000)))
  n.wal.put32(at + 16, crc32(n.wal.toOpenArray(at, at + 15)))
  inc n.len

proc main() =
  var rng = Lcg(state: 19019)
  var nodes: array[3, Node]
  for n in nodes.mitems: n.wal = newSeq[byte](Ticks * Rec)
  var nextIndex = [1, 1, 1]
  var matched: array[3, int]
  var commit, sent, dropped, rejected, acksLost = 0
  for t in 0..<Ticks + Drain:
    if t < Ticks: nodes[0].append(rng)
    let leaderCommit = commit
    for f in 1..2:
      let first = nextIndex[f]
      if first > nodes[0].len: continue
      let count = min(nodes[0].len - first + 1, Batch)
      let r1 = rng.next(100)
      let r2 = rng.next(100)
      let r3 = rng.next(100)
      inc sent
      if r1 < DropPct:
        inc dropped
        continue
      var msg {.noinit.}: array[Batch * Rec, byte]
      let src = (first - 1) * Rec
      copyMem(addr msg, addr nodes[0].wal[src], count * Rec)
      if r2 < CorruptPct:
        let at = rng.next(count * Rec)
        msg[at] = msg[at] xor 0x5A
      template follower: var Node = nodes[f]
      for j in 0..<count:
        let at = j * Rec
        if not msg.intact(at):
          inc rejected
          break
        let index = int(msg.get32(at))
        if index == follower.len + 1:
          copyMem(addr follower.wal[follower.len * Rec], addr msg[at], Rec)
          inc follower.len
        elif index > follower.len + 1:
          break
      follower.applyUpto(min(leaderCommit, follower.len))
      if r3 < AckDropPct:
        inc acksLost
        continue
      matched[f] = max(matched[f], follower.len)
      nextIndex[f] = follower.len + 1
    # An entry is committed once two of the three nodes hold it.
    let (a, b, c) = (nodes[0].len, matched[1], matched[2])
    let median = max(min(a, b), min(max(a, b), c))
    commit = max(commit, median)
    nodes[0].applyUpto(commit)

  var cs = 0
  template fold(v: int) = cs = (cs * 131 + v) mod Mod
  for n in nodes: fold(n.len)
  fold(commit)
  for n in nodes: fold(n.applied)
  for v in [sent, dropped, rejected, acksLost]: fold(v)
  for n in nodes:
    var d = 0
    for v in n.kv: d = (d * 131 + int(v)) mod Mod
    fold(d)
  for i in 0..1: fold(int(crc32(nodes[i].wal.toOpenArray(0, nodes[i].len * Rec - 1))))
  echo "CHECKSUM=", cs

main()
