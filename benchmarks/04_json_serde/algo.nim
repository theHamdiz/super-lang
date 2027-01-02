# 04_json_serde: 10k orders written as one JSON text and parsed again; std/json takes much longer.
import std/unicode

const
  N = 10_000
  Words = ["plain text", "say \"hi\"", "C:\\temp\\", "line\nbreak",
           "tab\there", "café au lait", "a/b & <c>", "\x01mark"]
  # So many bytes of a text are looked at together. As many zeros follow each text, so that this works everywhere.
  Block = 64
  # A byte that has a short escape, and the letter after the backslash.
  Escapes = {'"': '"', '\\': '\\', '\n': 'n', '\t': 't', '\r': 'r', '\b': 'b', '\f': 'f'}

{.push header: "<immintrin.h>".}
type Bytes {.importc: "__m512i".} = object
proc load(p: ptr char): Bytes {.importc: "_mm512_loadu_si512".}
proc store(p: ptr char; v: Bytes) {.importc: "_mm512_storeu_si512".}
proc splat(c: char): Bytes {.importc: "_mm512_set1_epi8".}
proc equal(a, b: Bytes): uint64 {.importc: "_mm512_cmpeq_epi8_mask".}
proc less(a, b: Bytes): uint64 {.importc: "_mm512_cmplt_epu8_mask".}
proc zerosBelow(mask: uint64): int {.importc: "_tzcnt_u64".}  # 64 for 0
{.pop.}

type
  Text = ptr UncheckedArray[char]
  # `note` is the place of the note in the buffer that holds all of them.
  Order = object
    id, total, qty, note, noteLen: uint32
  Writer = object
    text: Text
    len: int
  # Reads a text with zeros after it, which end every loop. Strings are decoded where they stand, as they
  # never get longer.
  Reader = object
    text: Text
    at: int

var escape, unescape: array[char, char]
for (c, letter) in Escapes:
  escape[c] = letter
  unescape[letter] = c
unescape['/'] = '/'

proc lcg(): int =
  var rng {.global.} = 4861952
  rng = (rng * 1103515245 + 12345) mod 2147483648
  rng

# How many bytes come before the first that JSON escapes: a quote, a backslash or a control character.
proc plainBytes(b: Bytes): int {.inline.} =
  zerosBelow(b.equal(splat('"')) or b.equal(splat('\\')) or b.less(splat(' ')))

# Writing

proc put(w: var Writer; c: char) {.inline.} =
  w.text[w.len] = c
  inc w.len

proc put(w: var Writer; s: static string) {.inline.} =
  copyMem(addr w.text[w.len], cstring(s), s.len)
  w.len += s.len

proc putInt(w: var Writer; value: uint32) =
  var digits {.noinit.}: array[10, char]
  var first = digits.len
  var v = value
  while true:
    dec first
    digits[first] = char(ord('0') + int(v mod 10))
    v = v div 10
    if v == 0: break
  for i in first..<digits.len: w.put digits[i]

proc putString(w: var Writer; s: Text; first, len: int) =
  var at = first
  let last = first + len
  w.put '"'
  while true:
    # Copying the whole block is faster than copying the right number of bytes.
    let bytes = load(addr s[at])
    let plain = plainBytes(bytes)
    store(addr w.text[w.len], bytes)
    w.len += min(plain, last - at)
    at += plain
    if at >= last: break
    if plain == Block: continue
    let c = s[at]
    inc at
    w.put '\\'
    if escape[c] != '\0':
      w.put escape[c]
    else:
      const Hex = "0123456789abcdef"
      w.put "u00"
      w.put Hex[ord(c) shr 4]
      w.put Hex[ord(c) and 15]
  w.put '"'

# An order takes at most 64 bytes and 6 for each byte of the note; what is not used costs no memory.
proc encode(orders: seq[Order]; notes: Text; notesLen: int): Writer =
  result.text = cast[Text](alloc(64 * orders.len + 6 * notesLen + 2 * Block))
  result.put "{\"orders\":["
  for i, o in orders:
    if i > 0: result.put ','
    result.put "{\"id\":"
    result.putInt o.id
    result.put ",\"note\":"
    result.putString(notes, int(o.note), int(o.noteLen))
    result.put ",\"qty\":"
    result.putInt o.qty
    result.put ",\"total\":"
    result.putInt o.total
    result.put '}'
  result.put "]}"
  zeroMem(addr result.text[result.len], Block)

# Parsing

proc bad(what: string) {.noreturn, noinline.} = quit("invalid JSON: " & what)

proc take(r: var Reader): char {.inline.} =
  result = r.text[r.at]
  inc r.at

proc skipSpace(r: var Reader) {.inline.} =
  while r.text[r.at] in {' ', '\n', '\t', '\r'}: inc r.at

# Whether `c` comes next; if so, it is read.
proc nextIs(r: var Reader; c: char): bool {.inline.} =
  r.skipSpace()
  result = r.text[r.at] == c
  if result: inc r.at

proc expect(r: var Reader; c: char) {.inline.} =
  if not r.nextIs(c): bad("unexpected character")

proc readInt(r: var Reader): uint32 =
  r.skipSpace()
  if r.text[r.at] notin {'0'..'9'}: bad("expected a number")
  var v = 0'u64
  while r.text[r.at] in {'0'..'9'}:
    v = v * 10 + uint64(ord(r.take()) - ord('0'))
    if v > high(uint32): bad("number too large")
  uint32(v)

proc readHex4(r: var Reader): int =
  for _ in 0..<4:
    let c = r.take()
    let digit = case c
      of '0'..'9': ord(c) - ord('0')
      of 'a'..'f': ord(c) - ord('a') + 10
      of 'A'..'F': ord(c) - ord('A') + 10
      else: bad("bad \\u escape")
    result = result shl 4 or digit

# Reads the digits of a \u escape and puts the character at `to`.
proc readUnicode(r: var Reader; to: var int) =
  var v = r.readHex4()
  if v in 0xd800..0xdfff:
    if v >= 0xdc00 or r.take() != '\\' or r.take() != 'u': bad("lone surrogate")
    let low = r.readHex4()
    if low notin 0xdc00..0xdfff: bad("lone surrogate")
    v = 0x10000 + ((v - 0xd800) shl 10) + (low - 0xdc00)
  for c in Rune(v).toUTF8:
    r.text[to] = c
    inc to

# Reads a string: where it begins and ends now.
proc readString(r: var Reader): Slice[int] =
  r.expect '"'
  let first = r.at
  var to = first
  while true:
    let plain = plainBytes(load(addr r.text[r.at]))
    if to != r.at: moveMem(addr r.text[to], addr r.text[r.at], plain)
    to += plain
    r.at += plain
    if plain == Block: continue
    case r.take()
    of '"': return first..<to
    of '\\': discard
    else: bad("string without an end")
    let letter = r.take()
    if unescape[letter] != '\0':
      r.text[to] = unescape[letter]
      inc to
    elif letter == 'u': r.readUnicode(to)
    else: bad("unknown escape")

proc isKey(r: Reader; found: Slice[int]; key: static string): bool {.inline.} =
  found.len == key.len and equalMem(addr r.text[found.a], cstring(key), key.len)

proc readOrder(r: var Reader): Order =
  r.expect '{'
  if r.nextIs('}'): return
  while true:
    let key = r.readString()
    r.expect ':'
    if r.isKey(key, "id"): result.id = r.readInt()
    elif r.isKey(key, "total"): result.total = r.readInt()
    elif r.isKey(key, "qty"): result.qty = r.readInt()
    elif r.isKey(key, "note"):
      let note = r.readString()
      result.note = uint32(note.a)
      result.noteLen = uint32(note.len)
    else: bad("unknown key")
    if not r.nextIs(','): break
  r.expect '}'

# The notes of the orders are in `text` afterwards.
proc decode(text: Text; len: int): seq[Order] =
  var r = Reader(text: text)
  r.expect '{'
  if not r.isKey(r.readString(), "orders"): bad("unknown key")
  r.expect ':'
  r.expect '['
  if not r.nextIs(']'):
    while true:
      result.add r.readOrder()
      if not r.nextIs(','): break
    r.expect ']'
  r.expect '}'
  r.skipSpace()
  if r.at != len: bad("text after the end")

proc main() =
  var made = newSeqOfCap[Order](N)
  var notes = newStringOfCap(32 * N + Block)
  for _ in 0..<N:
    var o = Order(id: uint32(lcg() mod 1_000_000), total: uint32(lcg() mod 100_000), qty: uint32(lcg() mod 8 + 1))
    o.note = uint32(notes.len)
    notes.add Words[lcg() div 256 mod 8]
    notes.add ", "
    notes.add Words[lcg() div 256 mod 8]
    o.noteLen = uint32(notes.len) - o.note
    made.add o
  let notesLen = notes.len
  for _ in 0..<Block: notes.add '\0'

  let text = encode(made, cast[Text](addr notes[0]), notesLen)
  var cs = text.len
  for o in decode(text.text, text.len):
    cs += 2 * (int(o.id) + int(o.total) + int(o.qty) * 17) + int(o.noteLen) + ord(text.text[o.note + o.noteLen - 1])
  echo "CHECKSUM=", cs

main()
