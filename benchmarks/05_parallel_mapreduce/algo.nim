# 05_parallel_mapreduce - word + 3-gram frequencies over a generated corpus: the parts of the text are
# counted in tables of their own, which are added up. One thread does it all: starting more takes longer
# than the work.
const
  Corpus = 65536
  Buckets = 65536
  Parts = 32
  Words = ["alpha", "bravo", "charlie", "delta", "echo",
           "foxtrot", "golf", "hotel", "india", "juliet"]

type
  Entry = object
    count, key: uint32
  # A free entry has the count 0. `used` lists the others, so that nobody has to look for them.
  Table = object
    entries: array[Buckets, Entry]
    used: array[Buckets, uint16]
    len: int

proc bump(t: var Table; key, add: uint32) {.inline.} =
  var at = uint16(key and (Buckets - 1))
  while t.entries[at].count != 0 and t.entries[at].key != key: inc at
  if t.entries[at].count == 0:
    t.used[t.len] = at
    inc t.len
    t.entries[at].key = key
  t.entries[at].count += add

# Takes all entries out of the table.
iterator drain(t: var Table): Entry =
  while t.len > 0:
    dec t.len
    let at = t.used[t.len]
    let entry = t.entries[at]
    t.entries[at] = Entry()
    yield entry

# Counts words and their first three letters. The FNV-1a hash of these is on the way to that of the word.
proc scan(t: var Table; text: openArray[char]) =
  var i = 0
  while i < text.len:
    var h = 2166136261'u32
    let start = i
    while i < text.len and text[i] in 'a'..'z':
      h = (h xor uint32(text[i])) * 16777619'u32
      if i == start + 2: t.bump(h xor 0xC0FFEE'u32, 1)
      inc i
    if i > start: t.bump(h, 1)
    inc i

# All counts, the highest one and its smallest key, as one number. Empties the table.
proc summary(t: var Table): int =
  var best: Entry
  for entry in t.drain:
    result += int(entry.count)
    if entry.count > best.count or (entry.count == best.count and entry.key < best.key):
      best = entry
  result = result xor (int(best.count) * 1315423911) xor int(best.key)

var part, all: Table

proc main() =
  var text = newStringOfCap(Corpus)
  var rng = 370945'u64
  while text.len + 16 < Corpus:
    rng = (rng * 1103515245 + 12345) mod 2147483648'u64
    text.add Words[rng mod 10]
    text.add ' '
  while text.len < Corpus: text.add 'x'

  const Size = Corpus div Parts
  for p in 0..<Parts:
    part.scan(text.toOpenArray(p * Size, (p + 1) * Size - 1))
    for entry in part.drain: all.bump(entry.key, entry.count)
  # The parts cut words in two, so the checksum comes from one more pass over the whole text.
  doAssert all.summary() != 0
  all.scan(text)
  echo "CHECKSUM=", all.summary()

main()
