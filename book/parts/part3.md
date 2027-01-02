# Part III — The Standard Library Cookbook

This part is a cookbook. Each chapter takes one corner of the library and shows complete programs: paste one into a file, run it with `super run`, and test it with `super test`. The output under a program is what it printed.

The library is written in Super. Every file under `stdlib/` has its own `test` blocks, so you can open one and see how it is used.

## Before you start

**Imports.** The modules are grouped, and the group is part of the import:

| Group | Import lines |
|---|---|
| core | `use std.core.str`, `use std.core.bytes`, `use std.core.collections`, `use std.core.regex`, `use std.core.uuid`, `use std.core.tasks`, `use std.core.cache`, `use std.core.trie`, `use std.core.fuzzy`, `use std.core.graph`, `use std.core.sketch` |
| fmt | `use std.fmt.json`, `use std.fmt.csv`, `use std.fmt.toml`, `use std.fmt.bin`, `use std.fmt.compress`, `use std.fmt.cbor`, `use std.fmt.snappy`, `use std.fmt.zstd`, `use std.fmt.markdown`, `use std.fmt.diff`, `use std.fmt.semver` |
| datetime | `use std.datetime`, `use std.datetime.cron`, `use std.datetime.local` |
| io | `use std.io.buf`, `use std.io.poll`, `use std.io.stdio`, `use std.io.archive`, `use std.io.walk`, `use std.io.watch`; on Linux also `std.sys.epoll` and `std.sys.io_uring` |
| net | `use std.net.http`, `use std.net.ws`, `use std.net.tcp`, `use std.net.udp`, `use std.net.url`, `use std.net.retry`, `use std.net.ratelimit`, `use std.net.jsonrpc` |
| db | `use std.db.sqlite`, `use std.db.pg`, `use std.db.mysql`, `use std.db.redis`, `use std.db.clickhouse`, `use std.db.migrate` |
| game | `use std.game.ecs`, `use std.game.app`, `use std.game.physics2d`, `use std.game.ai`, `use std.game.tilemap`, `use std.game.assets`, `use std.game.fx` |
| sec | `use std.sec.crypto`, `use std.sec.encoding`, `use std.sec.jwt`, `use std.sec.hash`, `use std.sec.sha2`, `use std.sec.pq`, `use std.sec.x509`, `use std.sec.otp`, `use std.sec.merkle` |
| math | `use std.math.core`, `use std.math.linalg`, `use std.math.rand`, `use std.math.noise`, `use std.math.stats`, `use std.math.geom`, `use std.math.quat`, `use std.math.complex`, `use std.math.bigint`, `use std.math.rational`, `use std.math.color` |
| diag | `use std.diag.test`, `use std.diag.log`, `use std.diag.metrics`, `use std.diag.sim`, `use std.diag.model`, `use std.diag.trace` |
| interfaces | `use std.cli.cmd` (also `use std.cli` or `use std.clap`), `use std.tui`, `use std.gui`, `use std.gui.widgets` |

**Names.** After `use std.sec.crypto` you can write `sha256_hex(x)` or `crypto.sha256_hex(x)`. The long form is needed when two imported modules export the same name: `std.fmt.bin` and `std.fmt.compress` both have an `adler32`, and a bare `adler32(…)` is then E0102. Write `bin.adler32(…)` or `compress.adler32(…)`. A local variable hides an imported function of the same name.

**Changes.** A method that changes its value is called with `@`: `@room.join(101)`, `@w.spawn()`. The others are called without: `w.count()`.

---

## 16. `std.core` and `std.fmt`: text, containers, bytes, and wire formats

`core` has text, containers, byte buffers, regular expressions, and UUIDs. `fmt` turns values into JSON, CSV, TOML, binary frames, and compressed data, and back again.

### 16.1 A text toolkit

Everything in `std.core.str` is a plain function over `str`, so `trim(x)` and `x.trim()` are the same. This recipe turns a title into a URL slug, pulls cells out of a comma-separated line, and parses a number with a fallback.

```super
use std.core.str.{
    ends_with, pad_left, repeat, replace, split_nth, starts_with, to_i64, to_lower, trim,
}

+slug(title: str) : str {
    lowered = to_lower(trim(title))
    replace(lowered, " ", "-")
}

+csv_cell(line: str, n: i64) : str  => trim(split_nth(line, ",", n))

+main() {
    print(slug("  Hello Super World  "))
    print(pad_left("42", 6, "0"))
    print(repeat("=", 12))
    line = "amina, 31 , cairo"
    print("{csv_cell(line, 0)}|{csv_cell(line, 1)}|{csv_cell(line, 2)}")
    age = to_i64(csv_cell(line, 1)) or 0
    print("age + 1 = {age + 1}")
    is_toml = starts_with("super.toml", "super")
    is_sr = ends_with("main.sr", ".sr")
    print("{is_toml} {is_sr}")
}

test "slug normalizes titles" {
    assert_eq(slug("  Hello Super World  "), "hello-super-world")
}

test "csv cell trims whitespace" {
    assert_eq(csv_cell("amina, 31 , cairo", 1), "31")
}
```

Running it prints:

```text
hello-super-world
000042
============
amina|31|cairo
age + 1 = 32
true true
```

`to_i64(...)` returns a value-error type (`i64!`), so the `or 0` is required. `split_nth` reads one field of a delimited line without building an array of every field; reach for `split` only when you truly need every field.

### 16.2 Containers: sets, maps, rings, and priority queues

Arrays and maps are part of the language (Chapter 8). The keys of such a map are text. `std.core.collections` adds containers for the other cases. All of them take values of any type:

| Container | What it is for |
|---|---|
| `HashMap` | Finds a value by a key of any type. Keeps the order in which keys were added. |
| `Set` | Holds each value once, in the order of adding, with `union`, `intersect` and `difference`. |
| `SortedMap` | Keeps its keys in order: `first`, `last`, `range(from, to)`, `nth`. |
| `Deque` | A queue open at both ends. |
| `RingBuf` | The newest values, up to a fixed number. |
| `PriorityQueue` | Gives the value with the *smallest* priority first. |
| `LruCache` | A fixed number of entries; the least recently used one goes first. |
| `IntMap`, `BitSet`, `SpatialGrid` | Integers to integers, a set of small integers, and points on a plane, in plain number arrays. |

```super
use std.core.collections.{Deque, HashMap, PriorityQueue, RingBuf, Set, SortedMap}

Point: Eq, Hash = {
    x: i64
    y: i64

    eq(self, other) : bool => self.x == other.x && self.y == other.y
    hash(self) : i64 => self.x * 31 + self.y
}

+main() {
    seen = Set.of(["ana", "bo", "ana", "cy"])
    print("{seen} has {len(seen)} names")

    names = HashMap.new()
    @names.put(Point{x: 0, y: 0}, "origin")
    @names.put(Point{x: 3, y: 4}, "harbor")
    print(names.get(Point{x: 3, y: 4}) or "nowhere")

    counts = HashMap.new()
    for ["pear", "fig", "pear"] { @counts.update(it, 0, |n| => n + 1) }
    for entry in counts { print("{entry.key}: {entry.value}") }

    prices = SortedMap.new()
    for [30, 10, 20, 40] { @prices.put(it, "lot {it}") }
    print(prices.range(15, 40).map(it.value))

    recent = RingBuf.new(3)
    for 1..6 { @recent.push_overwrite(it) }
    print("the newest are {recent.items()}")

    jobs = PriorityQueue.new()
    @jobs.push(30, "sweep")
    @jobs.push(10, "bake")
    @jobs.push(20, "sell")
    for job in jobs { print("next: {job}") }
}

test "a set holds each value once" {
    s = Set.of([1, 1, 2])
    assert_eq(len(s), 2)
    assert_eq(s, Set.of([2, 1]))
}

test "a deque works at both ends" {
    line = Deque.new()
    @line.push("second")
    @line.push_front("first")
    assert_eq(@line.pop_front(), "first")
    assert_eq(@line.pop(), "second")
    assert_eq(@line.pop(), none)
}
```

```text
{ana, bo, cy} has 3 names
harbor
pear: 2
fig: 1
["lot 20", "lot 30"]
the newest are [3, 4, 5]
next: bake
next: sell
next: sweep
```

A type of your own is a key when it declares `Hash` and `Eq`; without them two values are the same key when all their fields are equal. `for` goes through a copy, so `jobs` still holds its three entries after the loop. What may be missing is an optional: `names.get(…)` when there is no such key, `@line.pop()` when the queue is empty. `or` deals with both.

### 16.3 Building and reading binary packets

`ByteBuf` is a growable byte builder with explicit endianness, and `ByteReader` reads such bytes. Every read returns a value or an error, so a packet that was cut short is a case you handle with `or`.

```super
use std.core.bytes.{ByteBuf, reader}
use std.core.str.{byte_len}

+encode_hello(version: i64, id: i64, name: str) {
    buf = ByteBuf.new()
    @buf.put_u8(version)
    @buf.put_u32_be(id)
    @buf.put_u16_le(byte_len(name))
    @buf.put_str(name)
    buf
}

+main() {
    buf = encode_hello(2, 70000, "amina")
    print("packet is {buf.size()} bytes")
    r = reader(buf.data)
    version = @r.read_u8() or 0
    id = @r.read_u32_be() or 0
    n = @r.read_u16_le() or 0
    print("version={version} id={id} name_len={n} left={r.remaining()}")
}

test "packet header round trips" {
    buf = encode_hello(2, 70000, "amina")
    assert_eq(buf.size(), 12)
    r = reader(buf.data)
    assert_eq(@r.read_u8() or 0, 2)
    assert_eq(@r.read_u32_be() or 0, 70000)
    assert_eq(@r.read_u16_le() or 0, 5)
}
```

```text
packet is 12 bytes
version=2 id=70000 name_len=5 left=5
```

The header is 1 + 4 + 2 bytes and the name is 5, hence 12 in total and 5 left for the reader after the header is consumed.

### 16.4 Regular expressions for log lines

`std.core.regex` has character classes, repetition (`+`, `*`, `?`, `{2,5}`), groups, alternatives (`GET|POST`), anchors, and the usual functions for searching. `compile` gives a pattern or an error; `regex_none()` is a pattern that matches nothing. A search takes time in proportion to the text, so a pattern cannot be made to hang by the text it reads. What the engine does not have, such as `\1` or `(?=…)`, is an error of `compile`.

```super
use std.core.regex.{compile, count_matches, is_match, match_text, regex_none}
use std.core.str.{to_i64}

+status_of(line: str) : i64 {
    re = compile("[0-9][0-9][0-9]") or regex_none()
    if is_match(re, line) {
        return to_i64(match_text(re, line)) or 0
    }
    0
}

+main() {
    entries = ["GET /health 200 3ms", "POST /orders 503 120ms", "GET /missing 404 1ms"]
    bad = 0
    for line in entries {
        s = status_of(line)
        if s >= 400 { bad += 1 }
    }
    print("{bad} of 3 requests failed")
    digits = compile("[0-9]+") or regex_none()
    print("matches in first line: {count_matches(digits, entries[0])}")
}

test "status extraction" {
    assert_eq(status_of("POST /orders 503 120ms"), 503)
    assert_eq(status_of("no digits here"), 0)
}
```

```text
2 of 3 requests failed
matches in first line: 2
```

Parts in parentheses are groups. `captures` gives the first match with its groups, `captures_all` every match; `(?<name>…)` gives a group a name. A group that took no part in the match has no text, so `or` can choose between alternatives. `replace_with` calls a function for each match, and `replace_template` fills in `$1` or `${name}`. In a Super string, `{` is written `\{` where it would begin an expression.

```super
use std.core.regex.{captures_all, compile, regex_none, replace_template, replace_with}

/// `2026-12-25` as `25.12.2026`, wherever it stands.
+german_dates(text: str) : str {
    date = compile("(?<year>\\d\{4})-(?<month>\\d\\d)-(?<day>\\d\\d)") or regex_none()
    replace_template(date, text, "$\{day}.$\{month}.$\{year}") or text
}

+main() {
    pair = compile("(?<key>\\w+)=(\"([^\"]*)\"|\\S+)") or regex_none()
    line = "level=warn msg=\"disk is full\" free=12"
    for captures_all(pair, line) {
        key = it.named("key") or ""
        value = it.group(3) or it.group(2) or ""
        print("{key}: {value}")
    }
    digits = compile("\\d+") or regex_none()
    print(replace_with(digits, "3 of 20", |m| => "<{m.group(0) or \"\"}>"))
    print(german_dates("from 2026-12-25 to 2027-01-06"))
}

test "dates" {
    assert_eq(german_dates("on 2026-02-03."), "on 03.02.2026.")
    assert_eq(german_dates("no date"), "no date")
}
```

```text
level: warn
msg: disk is full
free: 12
<3> of <20>
from 25.12.2026 to 06.01.2027
```

### 16.5 JSON in both directions

`JsonObj` writes an object member by member: `@o.str(...)`, `@o.int(...)`, `@o.float(...)`, `@o.bool(...)`. `json_get_int`, `json_get_str`, `json_get_float` and `json_get_bool` pick single members out of a text. They return an optional, so `or` supplies a value for a missing member. In a web handler you will rather use `req.json(Task)`, which fills a struct (Chapter 18).

```super
use std.fmt.json.{
    json_array_at, json_array_len, json_get_bool, json_get_float, json_get_int, json_get_str,
    json_valid, JsonObj,
}

+order_json(id: i64, customer: str, total: f64, paid: bool) : str {
    o = JsonObj.new()
    @o.int("id", id)
    @o.str("customer", customer)
    @o.float("total", total)
    @o.bool("paid", paid)
    o.end()
}

+main() {
    body = order_json(9001, "Amina", 120.5, true)
    print(body)
    print("valid = {json_valid(body)}")
    id = json_get_int(body, "id") or -1
    who = json_get_str(body, "customer") or "anonymous"
    total = json_get_float(body, "total") or 0.0
    print("{id} {who} {total}")
    missing = json_get_int(body, "coupon") or 0
    print("coupon = {missing}")
    items = "[10, 20, 30]"
    second = json_array_at(items, 1) or "none"
    print("items = {json_array_len(items)}, second = {second}")
}

test "built documents validate and parse back" {
    body = order_json(7, "Bo \"B\"", 9.25, false)
    #assert(json_valid(body))
    assert_eq(json_get_int(body, "id") or -1, 7)
    assert_eq(json_get_str(body, "customer") or "", "Bo \"B\"")
    assert_eq(json_get_bool(body, "paid") or true, false)
}

test "malformed json is rejected" {
    assert_eq(json_valid("{\"a\":1,}"), false)
    #assert(!(json_valid("[1 2]")))
}
```

```text
{"id":9001,"customer":"Amina","total":120.5,"paid":true}
valid = true
9001 Amina 120.5
coupon = 0
items = 3, second = 20
```

`json_valid` checks the whole text: structure, escapes, and that nothing follows the end. Call it first for input that you do not trust.

### 16.6 Configuration files: TOML and CSV

TOML parsing yields a `TomlDoc` with typed getters addressed by dotted key (`server.limits.rate`). CSV parsing yields rows you address by row and column, or by header name once you know the column.

```super
use std.fmt.toml.{toml_parse, TomlDoc}
use std.fmt.csv.{csv_cell, csv_col, csv_get, csv_parse, csv_row_count}

+CONFIG = "title = \"inventory\"\n[server]\nhost = \"0.0.0.0\"\nport = 8_080\ntls = true\n[server.limits]\nrate = 2.5\n"

+REPORT = "sku,name,qty\nA-1,Widget,12\nB-2,\"Gadget, large\",3\n"

+main() {
    doc = toml_parse(CONFIG) or TomlDoc.new()
    host = doc.get_str("server.host") or "127.0.0.1"
    port = doc.get_int("server.port") or 80
    tls = doc.get_bool("server.tls") or false
    rate = doc.get_float("server.limits.rate") or 1.0
    print("{host}:{port} tls={tls} rate={rate}")

    rows = csv_parse(REPORT)
    print("rows = {csv_row_count(rows)}")
    print("row 2 name = {csv_cell(rows, 2, 1)}")
    qty_col = csv_col(rows, "qty")
    print("qty column = {qty_col}")
}

test "toml scalars" {
    doc = toml_parse(CONFIG) or TomlDoc.new()
    assert_eq(doc.get_int("server.port") or 0, 8080)
    assert_eq(doc.get_str("title") or "", "inventory")
}

test "csv handles quoted commas" {
    rows = csv_parse(REPORT)
    assert_eq(csv_cell(rows, 2, 1), "Gadget, large")
    assert_eq(csv_get(rows, 1, "qty"), "12")
}
```

```text
0.0.0.0:8080 tls=true rate=2.5
rows = 3
row 2 name = Gadget, large
qty column = 2
```

Quoted fields keep their commas (`"Gadget, large"` stays one cell), and underscores in TOML integers (`8_080`) are honored.

A table that is there several times, `[[server]]`, has its number in the key. `doc.table_count` tells how many there are, and `toml_table` reads a table in braces:

```super
use std.fmt.toml.{toml_encode, toml_parse, toml_table}

+SERVERS = "[[server]]\nname = \"alpha\"\nports = [80, 443]\n[[server]]\nname = \"beta\"\nlimits = \{ rate = 5 }\n"

+main() {
    doc = toml_parse(SERVERS) or err { return print("bad: {err}") }
    for 0..doc.table_count("server") { print(doc.get_str("server.{it}.name") or "?") }
    limits = toml_table(doc.get_raw("server.1.limits") or "") or err { return print("bad: {err}") }
    print(limits.get_int("rate") or 0)
    print(len(toml_encode(doc)) > 0)
}
```

```text
alpha
beta
5
true
```

`toml_parse` fails with the line when a key or a table is given twice, when a line goes on after its value, and when a text or a list is not closed. `csv_parse` always gives rows; use `csv_try_parse` for files that you do not trust, which fails when a quote is not closed.

### 16.7 Compact frames: varints, zigzag, and checksums

`std.fmt.bin` is the toolbox for hand-rolled protocols: LEB128-style varints, zigzag encoding for signed numbers, a length-prefixed `frame`/`unframe` pair, and `adler32` and `fnv1a32` checksums over byte arrays.

```super
use std.fmt.bin.{adler32, bin_len, frame, unframe, varint_decode, varint_encode, zigzag_encode}

+main() {
    payload = [1, 2, 3, 250]
    wire = frame(payload)
    back = unframe(wire) or []
    print("framed {bin_len(wire)} bytes, decoded {bin_len(back)} bytes")

    enc = varint_encode(300)
    first = varint_decode(enc, 0) or -1
    print("300 -> {bin_len(enc)} bytes -> {first}")
    print("zigzag(-3) => {zigzag_encode(-3)}")
    print("adler32 = {adler32(payload)}")
}

test "frame round trip" {
    back = unframe(frame([9, 8, 7])) or []
    assert_eq(bin_len(back), 3)
    assert_eq(back[0], 9)
}

test "varints are compact" {
    assert_eq(bin_len(varint_encode(127)), 1)
    assert_eq(bin_len(varint_encode(128)), 2)
    assert_eq(varint_decode(varint_encode(1234567890), 0) or -1, 1234567890)
}
```

```text
framed 9 bytes, decoded 4 bytes
300 -> 2 bytes -> 300
zigzag(-3) => 5
adler32 = 17694977
```

`frame` prefixes the payload with a varint length and appends a four-byte Adler-32 trailer, so a four-byte payload becomes a 1 + 4 + 4 = nine-byte frame. The zigzag code turns small negative numbers into small positive ones: `-3` becomes `5`.

### 16.8 Compressed snapshots

`std.fmt.compress` pairs an LZ4 block codec with CRC-32 and Adler-32. `compress_frame` wraps the compressed bytes with a checksum, and `decompress_frame` verifies it on the way back.

```super
use std.fmt.compress.{compress_frame, crc32_str, decompress_frame, lz4_compress, lz4_decompress}

+main() {
    text = "snapshot-payload-aaaa-bbbb-aaaa"
    packed = compress_frame(text)
    unpacked = decompress_frame(packed) or ""
    print("round trip ok = {unpacked == text}")
    ca = crc32_str("a")
    cb = crc32_str("b")
    print("crc differs = {ca != cb}")
}

test "lz4 round trip" {
    s = "hello hello hello super compress"
    assert_eq(lz4_decompress(lz4_compress(s)) or "", s)
}

test "framed payload carries a checksum" {
    s = "snapshot-payload-aaaa-bbbb-aaaa"
    assert_eq(decompress_frame(compress_frame(s)) or "", s)
}
```

```text
round trip ok = true
crc differs = true
```

### 16.9 Identifiers, logs, metrics, and durations

`Uuid` produces and parses RFC 4122 identifiers. `Logger` formats structured lines and can be given a fixed clock, which makes log assertions deterministic. `Metrics` keeps counters, gauges, and histograms. `Duration` carries its unit, so a timeout is not mistaken for a count. The literals of the language do too: `250.ms` times a number is a duration again, and one duration divided by another is a number.

```super
use std.core.uuid.{Uuid}
use std.diag.log.{Logger}
use std.diag.metrics.{Metrics}
use std.sys.time.{Duration}
use std.core.str.{byte_len}

+main() {
    id = Uuid.v4()
    shown = id.to_str()
    print("request id has {byte_len(shown)} characters")

    lg = Logger.new("orders")
    @lg.set_clock(1700000000000)
    @lg.info("order created")
    print(lg.last())

    m = Metrics.new()
    @m.histogram("latency_ms", [5.0, 10.0, 50.0])
    for [3.0, 7.0, 12.0, 80.0] { @m.observe("latency_ms", it) }
    @m.inc("orders_total", 1.0)
    seen = m.hist_count("latency_ms")
    print("observations = {seen}")

    budget = Duration.ms(250)
    print("budget = {budget.as_ms()} ms")
    wait = 250.ms
    print("{wait * 3 / 2}, {wait / 40.ms} pauses of 40 ms, {wait % 40.ms} left")
}

test "uuid v4 text form" {
    assert_eq(byte_len(Uuid.v4().to_str()), 36)
    parsed = Uuid.parse("123e4567-e89b-42d3-a456-426614174000") or Uuid.nil()
    assert_eq(parsed.to_str(), "123e4567-e89b-42d3-a456-426614174000")
}

test "deterministic log lines" {
    lg = Logger.new("t")
    @lg.set_clock(0)
    @lg.info("hello")
    assert_eq(lg.last(), "1970-01-01T00:00:00.000Z INFO  [t] hello")
}

test "durations convert" {
    assert_eq(Duration.s(2).as_ms(), 2000)
}
```

```text
request id has 36 characters
2023-11-14T22:13:20.000Z INFO  [orders] order created
observations = 4
budget = 250 ms
375ms, 6 pauses of 40 ms, 10ms left
```

The fixed clock `1700000000000` always renders as `2023-11-14T22:13:20.000Z`, so the same test passes on every machine.

### 16.10 Differences, versions, and Markdown

`std.fmt.diff` compares texts by lines, words or characters, writes and reads unified patches, and merges two changes of the same text. `std.fmt.semver` orders versions and tells which of them satisfy a requirement. `std.fmt.markdown` reads CommonMark, with tables, strikethrough and task lists, into a tree. `to_html` of that tree is safe for text from strangers: HTML in the text is shown as text, and links that would run scripts keep only their text.

```super
use std.core.str
use std.fmt.diff.{Diff, Merge, Patch}
use std.fmt.markdown.{Markdown}
use std.fmt.semver.{Semver, VersionReq}

+main() {
    old = "one\ntwo\nthree\n"
    new = "one\n2\nthree\nfour\n"
    d = Diff.lines(old, new)
    print("+{d.added()} -{d.removed()}")
    text = d.unified("a/list", "b/list", 1)
    print(text.trim())
    patch = Patch.parse(text) or err { panic err }
    print((patch.apply(old) or "") == new)
    merged = Merge.of(old, "zero\n" + old, new)
    print("{merged.conflicts} conflicts, {merged.text.lines()}")

    wanted = VersionReq.parse("^1.2, <1.9") or VersionReq.any()
    versions = ["1.1.0", "1.4.2", "1.10.0", "2.0.0"].map(Semver.parse(it) or Semver.of(0, 0, 0))
    print(wanted.best(versions) or Semver.of(0, 0, 0))

    page = Markdown.parse("# Notes\n\n- [x] *read* <b>this</b>\n- [bad](javascript:alert)\n")
    print(page.to_html().trim())
}

test "a patch goes both ways" {
    patch = Diff.lines("a\nb\n", "a\nc\n").patch("x", "x", 3)
    assert_eq(patch.apply("a\nb\n") or "", "a\nc\n")
    assert_eq(patch.reverse().apply("a\nc\n") or "", "a\nb\n")
}
```

```text
+2 -1
--- a/list
+++ b/list
@@ -1,3 +1,4 @@
 one
-two
+2
 three
+four
true
0 conflicts, ["zero", "one", "2", "three", "four", ""]
1.4.2
<h1>Notes</h1>
<ul>
<li><input type="checkbox" checked="" disabled="" /> <em>read</em> &lt;b&gt;this&lt;/b&gt;</li>
<li>bad</li>
</ul>
```

A patch that does not fit is an error that names the place. `patch.reverse()` takes a change back.

### 16.11 CBOR, Snappy and Zstandard

`std.fmt.cbor` is a binary relative of JSON (RFC 8949). `encode_sorted` gives equal values equal bytes, which signatures need. `std.fmt.snappy` compresses less than LZMA or DEFLATE do and is quick; `snappy_frame` adds checksums. Give its readers the most bytes that they may produce, so that a small file cannot fill the memory.

```super
use std.core.bytes.{str_to_bytes}
use std.fmt.cbor.{Cbor, KeyValue}
use std.fmt.snappy.{snappy_frame, snappy_unframe}

+main() {
    order = Cbor.Map([KeyValue.of("id", Cbor.Int(7)), KeyValue.of("tags", Cbor.Array([Cbor.Text("new"), Cbor.Text("paid")]))])
    data = order.encode() or err { panic err }
    print("{len(data)} bytes")
    back = Cbor.decode(data) or err { panic err }
    print("{back}")
    print((back.get("id") or Cbor.Null).as_int() or 0)

    page = str_to_bytes((0..100).map("line {it}\n").join(""))
    stream = snappy_frame(page)
    print("{len(page)} bytes, {len(stream)} packed")
    again = snappy_unframe(stream, 10_000) or err { panic err }
    print(again == page)
    stream[20] = stream[20] ^ 1
    _ = snappy_unframe(stream, 10_000) or err { return print(err) }
}
```

```text
20 bytes
{"id": 7, "tags": ["new", "paid"]}
7
790 bytes, 424 packed
true
snappy: the copy at byte 20 begins 108 bytes back, before the data
```

`std.fmt.zstd` is Zstandard (RFC 8878), which compresses about as well as `zstd -3` does. The program `zstd` and everything else that knows the format reads what it writes, and it reads what they write, unless that needs a dictionary. A frame holds a checksum, so that no damage goes unnoticed.

```super
use std.core.bytes.{str_to_bytes}
use std.fmt.zstd.{zstd_compress, zstd_decompress}

+main() {
    page = str_to_bytes((0..100).map("line {it}\n").join(""))
    packed = zstd_compress(page)
    print("{len(page)} bytes, {len(packed)} packed")
    print((zstd_decompress(packed, 10_000) or []) == page)
    _ = zstd_decompress(packed, 100) or err { print(err) }
}
```

```text
790 bytes, 208 packed
true
zstd: the data stands for more bytes than are allowed
```

### 16.12 Searches, routes, caches, and estimates

`Fuzzy` finds texts that contain the letters of a pattern in their order and puts the best first, as the pickers of editors do. `closest` answers "did you mean". A `Trie` finds keys by their beginning, and a `RouteTable` the most specific network of an address. `RecentCache` keeps the entries that were used last. The types in `std.core.sketch` answer questions about streams that are too long to keep: `HyperLogLog` counts different items with a fixed number of small counters, 4096 at the setting below, and an error of about 1.6 %.

```super
use std.core.cache.{RecentCache}
use std.core.fuzzy.{closest, Fuzzy}
use std.core.sketch.{HyperLogLog}
use std.core.trie.{RouteTable, Trie}

+main() {
    for Fuzzy.of("sbar").rank(["crossbar", "SideBar", "ruler"]) { print(it.marked("[", "]")) }
    print(closest("instal", ["install", "remove"]) or "?")

    pages = Trie[i64].new()
    _ = @pages.put("/docs", 1)
    _ = @pages.put("/docs/install", 2)
    print(pages.keys_with("/docs/"))
    routes = RouteTable[str].new()
    _ = @routes.put("10.0.0.0/8", "inside") or err { panic err }
    _ = @routes.put("0.0.0.0/0", "outside") or err { panic err }
    print("{routes.lookup(\"10.1.2.3\") or \"?\"} {routes.lookup(\"9.9.9.9\") or \"?\"}")

    squares = RecentCache[i64, i64].new(2) or err { panic err }
    for [3, 4, 3, 5, 3] { _ = @squares.get_or(it, |n| => n * n) or 0 }
    print("{squares.keys()} {squares.usage().hits} hits")

    visitors = HyperLogLog.new(12) or err { panic err }
    for 0..50000 { @visitors.add("guest {it % 10000}") }
    count = visitors.count()
    print(count > 9500 && count < 10500)
}
```

```text
[S]ide[Bar]
cros[sbar]
install
["/docs/install"]
inside outside
[5, 3] 2 hits
true
```

`TimedCache` also forgets entries after a time. It takes the time as an argument, so that a test need not wait.

### 16.13 Graphs

Nodes and edges of a `Graph` are numbers. It has searches, shortest paths, components, bridges, spanning trees, matching and maximum flow; none of them recurses.

```super
use std.core.graph.{Graph, Ordering}

+main() {
    roads = Graph.undirected(5)
    for [.{a: 0, b: 1, km: 2.5}, .{a: 1, b: 2, km: 1.0}, .{a: 0, b: 2, km: 4.0}, .{a: 2, b: 3, km: 1.5}] {
        _ = @roads.add_edge(it.a, it.b, it.km) or err { panic err }
    }
    paths = roads.dijkstra(0) or err { panic err }
    print("{paths.distance(3)} over {paths.nodes_to(3)}")
    print(paths.distance(4) == none)

    // Step 3 needs 1 and 2, and those need 0.
    steps = Graph.directed(4)
    for [[0, 1], [0, 2], [1, 3], [2, 3]] { _ = @steps.connect(it[0], it[1]) or err { panic err } }
    when steps.topological_sort() or err { panic err } {
        Ordering.Sorted { order } => print(order)
        Ordering.Cyclic { cycle } => print("a circle: {cycle}")
    }
}
```

```text
5 over [0, 1, 2, 3]
true
[0, 1, 2, 3]
```

### 16.14 Groups of tasks

Chapter 14 shows tasks and channels. `std.core.tasks` has the usual groups of them. Each work is a function without parameters that may fail.

```super
use std.core.tasks.{all, limited, race_ok, within}
use std.sys.time.{sleep_ms}

/// A page that takes `ms` milliseconds to come.
load(name: str, ms: i64) : str! {
    ensure name != "" else { fail "no name" }
    sleep_ms(ms)
    "<{name}>"
}

+main() {
    print(all([|| => load("a", 20), || => load("b", 5)]) or err { panic err })
    print(race_ok([|| => load("far", 2000), || => load("near", 5), || => load("", 0)]) or err { panic err })
    print(within(20.ms, || => load("slow", 2000)) or "too late")
    names = ["a", "b", "c", "d", "e"]
    print(limited(2, names.map(|name| => || => load(name, 5))) or err { panic err })
    _ = all([|| => load("a", 1), || => load("", 1)]) or err { return print("failed: {err}") }
}
```

```text
["<a>", "<b>"]
<near>
too late
["<a>", "<b>", "<c>", "<d>", "<e>"]
failed: no name
```

`all` gives the results in the order of the works and ends at the first error; `limited` does the same with a few at a time. `race` takes what ends first, `race_ok` the first that does not fail. `within` gives up after a time.

A running task cannot be stopped from outside. The works that lost a race run on beside the program until they end, and what they still do happens. Give the group a `Stop` as its last argument, and look at `stop.asked()` in the works, to end them early.

### 16.15 The time zone of this system

`system_zone()` of `std.datetime.local` finds the zone in `TZ`, `/etc/localtime` or `/etc/timezone`. When it finds none, the zone is UTC and `problem` says why. `zone_load("Africa/Cairo")` reads a zone file, and `zone_from_rule` a rule as in `TZ`.

```super
use std.datetime
use std.datetime.local.{system_zone, zone_from_rule}

+main() {
    rule = zone_from_rule("CET-1CEST,M3.5.0,M10.5.0/3") or err { panic err }
    for [1_767_225_600, 1_782_864_000] { print(ZonedDateTime.from_unix(it, rule)) }
}

test "this system has a zone" {
    here = system_zone()
    #assert(here.source != "" || here.problem != "")
}
```

```text
2026-01-01T01:00:00+01:00
2026-07-01T02:00:00+02:00
```

### 16.16 Simulated disks, checked designs, and traces

Code that takes a `Files`, a `Clock` or an `Entropy` from `std.diag.sim` can be tested with a disk that fails or a machine that stops at any operation. The test below stops it at each step of a save. `std.diag.model` visits every state that a small model can reach and shows the shortest way to a broken rule; here it finds the count that is lost when two programs read before either writes. `std.diag.trace` follows a request through several programs and sends what it measured to a collector that takes OTLP.

```super
use std.core.str
use std.diag.model.{Model}
use std.diag.sim.{FaultyFiles, Files, SeededEntropy}
use std.diag.trace.{MemSpans, Tracer}

save(@files: Files, text: str) : bool! {
    @files.write_atomic("notes", text) or err { fail err }
}

/// Two programs that read a number and write it back one larger.
Shared = { value: i64 = 0, read: [i64] = [-1, -1], done: [bool] = [false, false] }

step(s: Shared, who: i64) : Shared {
    if s.read[who] < 0 {
        s.read[who] = s.value
    } else {
        s.value = s.read[who] + 1
        s.done[who] = true
    }
    s
}

+main() {
    counter = Model[Shared, i64].new([Shared{}], |s| => [0, 1].keep(!s.done[it]), |s, who| => step(s, who))
        .may_end(|s| => s.done == [true, true])
        .invariant("no count is lost", |s| => s.done != [true, true] || s.value == 2)
    verdict = counter.check()
    path = verdict.counterexample() or panic "nothing found"
    print("wrong after the steps {path.actions()}")

    seeds = SeededEntropy.new(1)
    tracer = Tracer.new(@seeds) or err { panic err }
    order = @tracer.root("GET /orders", 1_000)
    query = @tracer.child(order.context, "load orders", 2_000)
    @query.finish(5_000)
    @order.finish(9_000)
    spans = MemSpans{}
    _ = @spans.export([query, order])
    print(spans.tree().trim())
}

test "a crash leaves the old or the new text" {
    for n in 1..6 {
        files = FaultyFiles.new()
        #assert(@save(@files, "old") or false)
        @files.crash_at(n)
        _ = save(@files, "new")
        @files.restart()
        #assert(["old", "new"].contains(@files.read("notes") or "?"))
    }
}
```

```text
wrong after the steps [0, 1, 0, 1]
GET /orders 0.008 ms
  load orders 0.003 ms
```

The verdict `Proved` means that all states were seen. When a limit ended the search it is `Bounded`, and says so.

---

## 17. `std.io`: buffers, `io_uring`, `epoll`, and event loops

This chapter is for programs that speak a protocol of their own. For a web
server you do not need it: `App.serve` in Chapter 18 has its own event loop.

`std.io.poll` tells you which of many sockets are ready. It uses epoll or
io_uring on Linux, kqueue on macOS and FreeBSD, and WSAPoll on Windows. `std.io.buf` supplies fixed-capacity byte rings and `std.io.stdio`
wraps process streams; `std.sys.epoll` and `std.sys.io_uring` exist on Linux
only. The recipes connect to the same machine only.

### 17.0 Process stdio

`print` writes a line to standard output. `std.io.stdio` has the rest: standard error, output without a line end, flushing, and reading from standard input:

```super
use std.io.stdio.{eprint, stdin, stdout}

+main() {
    stdout.write_str("ready\n") or 0
    eprint("diag: waiting for a line\n") or 0
    line = stdin.read_line() or "eof"
    stdout.write_str("got={line}\n") or 0
    stdout.flush() or false
}
```

```text
$ echo tea | super run stdio.sr
ready
diag: waiting for a line
got=tea
```

### 17.1 Ring buffers for byte streams

`RingWriter` accepts bytes until it is full and answers `false` when it refuses one; `RingReader` takes bytes out of an array. Both have a fixed size.

```super
use std.io.buf.{RingReader, RingWriter}

+main() {
    out = RingWriter.new(8)
    for 1..11 {
        stored = @out.push(it * 10)
        if !stored { print("full after {out.len()} bytes") }
    }
    first = @out.pop()
    print("popped {first}, {out.remaining()} slot free")

    incoming = RingReader.from_bytes([7, 8, 9])
    total = 0
    while incoming.available() > 0 {
        total += @incoming.read_byte()
    }
    print("drained sum = {total}")
}

test "writer refuses bytes once full" {
    w = RingWriter.new(2)
    #assert(@w.push(1))
    #assert(@w.push(2))
    #assert(!(@w.push(3)))
    assert_eq(@w.pop(), 1)
    #assert(@w.push(3))
}
```

```text
full after 8 bytes
full after 8 bytes
popped 10, 1 slot free
drained sum = 24
```

Ten pushes into a writer of size 8: the last two are refused. That is the moment to send what is there.

### 17.2 `io_uring`: submit, complete, repeat

`IoUring.new()` asks the kernel for a submission/completion ring pair. `submit_nop` queues a no-op tagged with a token of your choosing, `wait(max, timeout_ms)` returns the completions, and `is_native()` tells you whether this is a real ring of the kernel or the replacement on top of epoll, which the library uses where the kernel refuses a ring. The same token-based API drives socket polls through `poll_add`.

```super
use std.sys.io_uring.{IoUring}

+main() {
    ring = IoUring.new() or err {
        print("io_uring unavailable: {err}")
        return
    }
    submitted = @ring.submit_nop(42) or err { false }
    ready = ring.wait(4, 0) or err { [] }
    print("submitted={submitted} completions={len(ready)}")
    print("native ring = {ring.is_native()}")
    @ring.close()
}

test "nop completes with its token" {
    ring = IoUring.new() or err {
        assert_eq(1, 1)
        return
    }
    _ = @ring.submit_nop(73)
    ready = ring.wait(4, 0) or err { [] }
    assert_eq(ready[0].token, 73)
    #assert(@ring.close())
}
```

```text
submitted=true completions=1
native ring = true
```

The `or err { … }` on `IoUring.new()` handles a system that offers neither.

### 17.3 `epoll`: a real loopback echo

This recipe stands up a listener, connects a client to it, and uses a single `Epoll` instance to learn *when* each socket is ready, then echoes a message back. The tokens (`1`, `2`) are values you choose when registering a socket; they come back with every readiness event so you can tell sockets apart without a lookup table.

```super
use std.sys.epoll.{Epoll, epoll_failed, EPOLL_HUP, EPOLL_IN, epoll_readable, epoll_writable}
use std.net.tcp.{TcpListener, TcpStream}
use std.core.bytes.{bytes_to_str}

+ADDR = "127.0.0.1:39911"

+main() {
    listener = TcpListener.bind(ADDR) or err {
        print("sockets unavailable: {err}")
        return
    }
    ep = Epoll.new() or err { return }
    @ep.add(listener.fd, EPOLL_IN, 1) or err { return }

    client = TcpStream.connect(ADDR) or err { return }
    ready = ep.wait(8, 1000) or err { return }
    print("listener events: {len(ready)}, token {ready[0].token}")

    conn = @listener.accept() or err { return }
    @client.write_str("ping") or err { return }
    @ep.add(conn.fd, EPOLL_IN, 2) or err { return }
    ready2 = ep.wait(8, 1000) or err { return }
    print("connection token: {ready2[0].token}")

    data = @conn.read(64) or err { return }
    @conn.write(data) or err { return }
    echoed = @client.read(64) or err { return }
    print("echoed: {bytes_to_str(echoed)}")
    @ep.close()
}

test "readiness flags classify events" {
    #assert(epoll_readable(EPOLL_IN))
    #assert(!(epoll_writable(EPOLL_IN)))
    #assert(epoll_failed(EPOLL_HUP))
}
```

```text
listener events: 1, token 1
connection token: 2
echoed: ping
```

`EPOLL_IN`, `EPOLL_OUT`, `EPOLL_ERR`, `EPOLL_HUP`, and `EPOLL_EDGE` are bit flags, and `epoll_readable`, `epoll_writable`, and `epoll_failed` classify an event mask for you. Add `EPOLL_EDGE` to a registration when you want edge-triggered delivery, and call `socket_set_nonblock(fd, true)` on the socket first.

### 17.4 A multi-client event loop

For many clients, use one `Epoll`, one token per socket, and a loop that handles whichever token comes back. Token `0` is the listener; every accepted connection registers with its own file descriptor as its token.

```super
use std.sys.epoll.{Epoll, EPOLL_IN, EPOLL_OUT, epoll_readable}
use std.net.tcp.{TcpListener, TcpStream}
use std.core.bytes.{bytes_to_str}

+ADDR = "127.0.0.1:39912"
+CLIENTS = 3

+main() {
    listener = TcpListener.bind(ADDR) or err {
        print("sockets unavailable: {err}")
        return
    }
    ep = Epoll.new() or err { return }
    @ep.add(listener.fd, EPOLL_IN, 0) or err { return }

    peers = []
    for 0..CLIENTS {
        @peers.push(TcpStream.connect(ADDR) or err { return })
    }

    conns = []
    handled = 0
    spins = 0
    while handled < CLIENTS && spins < 50 {
        spins += 1
        ready = ep.wait(16, 200) or err { return }
        for ev in ready {
            token = ev.token
            if token == 0 {
                conn = @listener.accept() or err { return }
                @conns.push(conn)
                @ep.add(conn.fd, EPOLL_IN, conn.fd) or err { return }
                slot = len(conns) - 1
                @peers[slot].write_str("hello from client {slot}")
            } else {
                for c in conns {
                    if c.fd == token {
                        data = @c.read(64) or err { return }
                        print("a client said: {bytes_to_str(data)}")
                        @ep.remove(c.fd) or err { return }
                        handled += 1
                    }
                }
            }
        }
    }
    print("handled {handled} of {CLIENTS} clients")
    @ep.close()
}

test "event flags are distinct bits" {
    assert_eq(EPOLL_IN | EPOLL_OUT, 5)
    #assert(epoll_readable(EPOLL_IN | EPOLL_OUT))
}
```

```text
a client said: hello from client 0
a client said: hello from client 1
a client said: hello from client 2
handled 3 of 3 clients
```

Keep the work per event short, since all other clients wait for it, and remove a socket (`@ep.remove(fd)`) before you close it. The limit on `spins` only makes sure that this example ends.

### 17.5 `std.io.poll`: the same on every system

`std.io.poll` offers the same loop as `PollLoop`, on every system. Its methods mirror `Epoll` one for one — `register` is `add` (and it switches the socket to non-blocking mode for you), `update` is `modify`, `unregister` is `remove`, and `wait` and `close` are unchanged:

| `PollLoop` | `Epoll` equivalent | Meaning |
|---|---|---|
| `POLL_READ` | `EPOLL_IN` | the socket has bytes to read or a connection to accept |
| `POLL_WRITE` | `EPOLL_OUT` | the socket can accept more bytes |
| `POLL_ERROR` | `EPOLL_ERR \| EPOLL_HUP` | the peer failed or hung up |
| `poll_can_read(m)` | `epoll_readable(m)` | classify a returned mask |

### 17.6 Walking and watching directories

`std.io.walk` goes through a directory in the order of the names, can leave out what `.gitignore` names, and knows patterns such as `src/**/*.sr`. `std.io.watch` compares two looks at a tree and tells what was created, modified, removed or renamed. `MemTree` is a tree in memory for tests; a program takes `DiskTree{}`.

```super
use std.io.walk.{Glob, MemTree, Walker}
use std.io.watch.{TreeSnapshot}

+main() {
    tree = MemTree.of({"app/.gitignore": "*.log\nbuild/\n", "app/main.sr": "main() \{}", "app/run.log": "x", "app/build/out.c": "x"})
    walker = Walker.new(tree, "app")
    @walker.use_gitignore()
    before = TreeSnapshot.take([walker], TreeSnapshot{}, 100)
    for walker { print(it.path) }

    @tree.rename("app/main.sr", "app/start.sr")
    @tree.put("app/more.sr", "x", 101)
    walker = Walker.new(tree, "app")
    @walker.use_gitignore()
    after = TreeSnapshot.take([walker], before, 102)
    for before.changes_to(after) { print(it.text()) }
}

test "patterns" {
    sources = Glob.compile("src/**/*.\{sr,md}") or err { panic err }
    #assert(sources.matches("src/main.sr"))
    #assert(sources.matches("src/a/b/notes.md"))
    #assert(!sources.matches("main.sr"))
}
```

```text
app
app/.gitignore
app/main.sr
renamed app/main.sr to app/start.sr
created app/more.sr
```

To watch a real directory, make a `Watcher` from the walker and call `wait`. It looks again and again, on every system in the same way, and reports when nothing has changed for a moment.

### 17.7 Other programs

`proc_run` in `std.sys.proc` runs a program to its end. A `ProcCommand` can also start one that runs beside yours, so that the two can talk. No shell reads the arguments.

```super
use std.sys.proc.{ProcCommand, ProcStatus, ProcStream}

/// Sort lines with the program `sort`.
sorted(lines: [str]) : str! {
    command = ProcCommand{program: "sort", stdin: ProcStream.Pipe, stdout: ProcStream.Pipe}
    child = command.start() or err { fail err }
    for lines { _ = child.write("{it}\n") or err { fail err } }
    _ = child.close_input() or err { fail err }
    text = child.read_all() or err { fail err }
    status = child.wait() or err { fail err }
    ensure status.ok() else { fail "sort ended with {status.shell_code()}" }
    text
}

+main() {
    print(sorted(["pear", "apple", "fig"]) or err { err })

    // One that takes too long.
    sleeper = ProcCommand{program: "sleep", args: ["30"]}.start() or err { panic err }
    status = sleeper.wait_within(50) or none
    if status == none {
        _ = sleeper.kill() or false
        ended = sleeper.wait() or ProcStatus{}
        print("stopped by signal {ended.signal}")
    }
}
```

```text
apple
fig
pear

stopped by signal 9
```

Each stream leads to your program's own (`Inherit`, the default), to a pipe (`Pipe`) or nowhere (`Null`), and `stderr` can lead to `stdout`. `read_line` gives one line as soon as it is there. With `group: true`, a signal also reaches the programs that the child started. Reading, writing and waiting let your other tasks run. When the last value of a `ProcChild` is gone, its pipes are closed.

### 17.8 C libraries, and memory by its address

`std.sys.ffi` calls the functions of a C library. You declare a function as Super writes it, with the types of C. `std.sys.mem` has memory with a fixed address for the functions that want one, and `CLayout` places the fields of a C struct in it.

```super
use std.sys.ffi.{CLayout, CLib}
use std.sys.mem.{MemBuffer, mem_i32}

+main() {
    c = CLib.system() or err { panic err }
    length = c.fun("strlen(text: str) : i64") or err { panic err }
    n = length.call(["seven"]) or 0
    print("strlen: {n}")

    // `qsort` calls back to compare. The numbers lie in memory with a fixed address.
    numbers = MemBuffer.new(4 * 4) or err { panic err }
    for [30, 10, 40, 20] { numbers.set_i32(index * 4, it) or err { panic err } }
    sort = c.fun("qsort(base: ptr, n: i64, size: i64, order: (ptr, ptr) : i32)") or err { panic err }
    order = |a, b| => (mem_i32(a) or 0) - (mem_i32(b) or 0)
    sort.call([numbers.address(), 4, 4, order]) or err { panic err }
    sorted = [0, 4, 8, 12].map(numbers.i32(it) or 0)
    print("sorted: {sorted}")

    // A C struct: `struct { char kind; double weight; }`
    layout = CLayout.of("kind: i8, weight: f64") or err { panic err }
    item = layout.new({kind: 7, weight: 2.5}) or err { panic err }
    weight = layout.get(item, 0, "weight") or 0.0
    print("{layout.size} bytes, weight {weight}")
    past = numbers.i32(16) or err {
        print("no fifth number: {err}")
        0
    }
    print(past)
}
```

```text
strlen: 5
sorted: [10, 20, 30, 40]
16 bytes, weight 2.5
no fifth number: mem: 4 bytes at 16 are not in a block of 16
0
```

A `MemBuffer` checks every access and frees its memory when nobody holds it any more. Nothing can check a declaration against the library, and `mem_i32(address)` reads whatever is there: a mistake in either ends the program or changes something else, as it does in C. Only these two modules can do that, so look for them first when a program dies without a message.

`std.sys.mmap` maps a file into the memory, `mm_map_file`, or memory that several programs share, `mm_map_shared`. A `MmapRegion` checks the bounds and what the mapping permits.

---

## 18. `std.net` over HTTP: routers, middleware, and responses

A web server is an `App` with routes. A route has a function that takes a `Request` and gives a `Response`. Both are ordinary values, so you can test a complete server without opening a socket.

### 18.1 A small API

```super
use std.core.str.{contains}
use std.net.http.{App, bad_request, created, ok, request}

Task = {
    id: i64
    title: str
    done: bool = false
}

NewTask = {
    title: str
}

state tasks = []

+build() : App {
    app = App.new()
    app = @app.get("/tasks", |_req| { ok(tasks) })
    app = @app.post("/tasks", |req| {
        input = req.json(NewTask) or err { return bad_request({error: "{err}"}) }
        task = Task{id: tasks.len() + 1, title: input.title}
        @tasks.push(task)
        created(task)
    })
    app
}

+main() {
    app = build()
    @app.serve("127.0.0.1:8080") or err { panic "{err}" }
}

test "a task is stored" {
    app = build()
    made = @app.handle(request("POST", "/tasks", "{\"title\": \"write\"}"))
    assert_eq(made.status, 201)
    list = @app.handle(request("GET", "/tasks", ""))
    #assert(list.body.contains("write"))
}

test "a wrong body is refused" {
    app = build()
    res = @app.handle(request("POST", "/tasks", "{\"title\": 5}"))
    assert_eq(res.status, 400)
}
```

`ok`, `created`, `bad_request`, `not_found` and the others take a value and write it as JSON; a text is sent as it is. A handler that returns something else than a `Response` does not compile. `req.json(NewTask)` fills the struct or says what is wrong: `title: expected str, found i64`. That goes for everything inside as well: with a field `tags: [str]`, the answer to a wrong list is `tags[1]: expected str, found i64`.

`serve` opens the port, answers requests until the program gets Ctrl-C or SIGTERM, lets running requests finish, and returns. `app.handle(request(…))` gives the same answer without a port, which is what the tests use.

Routes can also be written as a list, `app = #routes { get "/health" { ok("up") } }`, or as functions with `#get("/health")` on the line before; an `App` finds these by itself, also in the files that the program imports. `http.declared_routes()` gives the `App` that has them all, to add more routes or middleware before `@app.serve(…)`.

**Many clients.** One event loop watches all connections. A client that is slow or says nothing does not delay the others. Handlers run one after the other, so a handler that computes for a second makes everybody wait for a second. `serve_with` takes a `ServeConfig` with limits for time, header, body and number of connections.

**HTTPS and several processors.** HTTPS needs a certificate and a key in two files. `workers(4)` starts four copies of the program that share the port:

```super
use std.net.http.{App, ok, ServeConfig}

+main() : i64 {
    app = App.new()
    app = @app.get("/health", |_req| { ok("up") })
    config = ServeConfig.defaults()
    config = @config.tls("cert.pem", "key.pem").redirect_http("0.0.0.0:8080").workers(4)
    @app.serve_with("0.0.0.0:8443", config) or err {
        print("server failed: {err}")
        return 1
    }
    0
}
```

**When something goes wrong.** A panic in a handler ends its process, because nobody knows what state it left behind. The client whose request it was still gets a 500, and those that wait get a 503 that asks them to come back. With several workers the others go on, and a new one takes the place of the one that ended. With one worker, add `.restart_on_crash()` to the config for that. A request that waits longer than `queue_timeout` (10 seconds) for a handler gets a 503 as well, so a flood of requests does not make everybody wait for ever.

New certificate files are picked up without a restart. Workers are processes and share no memory, so with more than one, a `state` such as `tasks` above belongs into a database (18.4).

All of this works under `super run` and in a program made with `super build`.

### 18.2 A router and a handler you can test

`App` uses a `Router`, and you can use one yourself, for instance to test routes on their own. It turns a method and a path into a number that you chose, and remembers the parts of the path written as `:name`:

```super
use std.net.http.{
    bad_request, created, method_not_allowed, mw_require_token, not_found, ok, render,
    req_with_header, Request, request, Response, route_param, Router,
}
use std.fmt.json.{json_get_str}

+ROUTE_HEALTH = 1
+ROUTE_LIST = 2
+ROUTE_CREATE = 3
+ROUTE_SHOW = 4

+build_router() : Router {
    r = Router.new()
    @r.add("GET", "/health", ROUTE_HEALTH)
    @r.add("GET", "/tasks", ROUTE_LIST)
    @r.add("POST", "/tasks", ROUTE_CREATE)
    @r.add("GET", "/tasks/:id", ROUTE_SHOW)
    r
}

+handle(r: Router, req: Request) : Response {
    m = r.match(req.method, req.path)
    if m.status == 405 { return method_not_allowed({error: "method not allowed"}) }
    if m.status != 200 { return not_found({error: "no such route"}) }
    if m.id == ROUTE_HEALTH { return ok({status: "ok"}) }
    if m.id == ROUTE_LIST { return ok([]) }
    if m.id == ROUTE_CREATE {
        title = json_get_str(req.body, "title") or ""
        if title == "" { return bad_request({error: "title required"}) }
        return created({id: "1", title: title})
    }
    ok({id: route_param(m, "id"), title: "demo"})
}

+main() {
    r = build_router()
    print(render(handle(r, request("GET", "/health", ""))))
    fresh = handle(r, request("POST", "/tasks", "{\"title\":\"Ship Super\"}"))
    print("{fresh.status} {fresh.body}")
    shown = handle(r, request("GET", "/tasks/42?verbose=1", ""))
    print("{shown.status} {shown.body}")
    wrong = handle(r, request("DELETE", "/tasks", ""))
    print("{wrong.status}")
}

test "unknown paths are 404 and wrong verbs are 405" {
    r = build_router()
    assert_eq(handle(r, request("GET", "/nope", "")).status, 404)
    assert_eq(handle(r, request("DELETE", "/tasks", "")).status, 405)
}

test "creating a task validates the body" {
    r = build_router()
    bad = handle(r, request("POST", "/tasks", "{}"))
    assert_eq(bad.status, 400)
    good = handle(r, request("POST", "/tasks", "{\"title\":\"x\"}"))
    assert_eq(good.status, 201)
}

test "bearer middleware guards routes" {
    req = req_with_header(request("GET", "/tasks", ""), "Authorization", "Bearer s3cret")
    guard = mw_require_token(req, "s3cret") or ok("pass")
    assert_eq(guard.status, 200)
    anon = mw_require_token(request("GET", "/tasks", ""), "s3cret") or ok("pass")
    assert_eq(anon.status, 401)
}
```

```text
HTTP/1.1 200 OK
Content-Type: application/json
Content-Length: 15

{"status":"ok"}
201 {"id":"1","title":"Ship Super"}
200 {"id":"42","title":"demo"}
405
```

The router tells three cases apart: a route that fits (`200`), a path that exists with another method (`405`), and no such path (`404`).

### 18.3 Before and after a handler

- `@app.use(Mw.Logger)` adds a step that sees every request and response. There are ready ones: `@app.use_bearer(token)`, `@app.use_cors(origins, false)`, `@app.use_rate_limit(rate, burst)`, `@app.use_max_body(bytes)`, `@app.use_hsts(…)`, `@app.use_csp(…)`.
- With `use_cors(origins, true)`, browsers send cookies along, but only from origins that the list names. An origin that only `"*"` lets in gets no credentials.
- `req_client_ip(req)` is the address of the client, and `use_rate_limit` counts by it. Behind a proxy, name it with `@app.trust_proxies(["10.0.0.0/8"])`; from anybody else, `X-Forwarded-For` is ignored.
- A group's steps also hold for paths written with escapes: `/%61dmin/users` is in the group `/admin`.
- For uploads, `multipart_parse(req.bytes(), boundary)` reads the parts of a form, and `mp_bytes(form, name)` gives a file as it was sent. `req.bytes()` keeps what is not text.
- A `panic` in a handler ends the server. Answer errors with a response; a panic is for faults in the program.
- With a router of your own, call the check first: `mw_require_token(req, token)` gives the response that refuses the request, or `none`.
- `with_header` and `with_cookie` add to a finished response. `query_get(req.path, "page")` reads one parameter of the address.
- For a stream or a WebSocket, a handler returns `takeover(|conn| { … })` and then has the connection to itself, beside all others.

### 18.4 Keeping data: a database

`std.db.sqlite` keeps data in a file, with nothing to install. The values go in as parameters, never as part of the SQL text, and rows come back as structs:

```super
use std.db.sqlite.{Sqlite}
use std.db.migrate.{migrate, Migration}

+Task = {
    id: i64
    title: str
    done: bool = false
}

FIRST = "CREATE TABLE tasks (id INTEGER PRIMARY KEY, title TEXT NOT NULL, done BOOLEAN NOT NULL DEFAULT 0)"

+open_store(path: str) : Sqlite! {
    db = Sqlite.open(path) or err { fail err }
    migrate(db, [Migration{version: 1, name: "tasks", up: FIRST}]) or err { fail err }
    db
}

+main() {
    db = open_store(":memory:") or err { panic "{err}" }
    for ["write a chapter", "tea'; DROP TABLE tasks"] {
        db.run("INSERT INTO tasks (title) VALUES (?)", [it]) or err { panic "{err}" }
    }
    db.run("UPDATE tasks SET done = 1 WHERE id = ?", [1]) or err { panic "{err}" }

    tasks = db.query(Task, "SELECT * FROM tasks ORDER BY id", []) or err { panic "{err}" }
    for tasks { print("{it.id} {it.title} {it.done}") }

    db.tx(|c| {
        c.run("DELETE FROM tasks", []) or err { fail err }
        fail "changed my mind"
    }) or err { print("not deleted: {err}") }
    print(db.value("SELECT count(*) FROM tasks", []) or 0)
}
```

```text
1 write a chapter true
2 tea'; DROP TABLE tasks false
not deleted: changed my mind
2
```

`tx` runs a function in a transaction and takes everything back if the function fails. `migrate` brings the tables up to date: it remembers in the database which steps have run, and refuses a step that was edited afterwards. Use a file name instead of `":memory:"` to keep the data.

`std.db.pg` (PostgreSQL) and `std.db.mysql` have the same methods. `Pg` and `Mysql` keep several connections open and share them between tasks. What one task leaves behind on a connection, such as a setting, a lock or a temporary table, is gone before the next one gets it; `db.session()` holds one connection for as long as you need it. `std.db.redis` and `std.db.clickhouse` speak to Redis and ClickHouse.

### 18.5 Rate limits and JSON-RPC

`Rate.new(60, Duration.min(1), 2)` means 60 a minute, and at most 2 at once. A `KeyedLimiter` counts for each caller and remembers at most as many as you say. The time is an argument; a server passes `monotonic_ns()`. `std.net.jsonrpc` has the messages of JSON-RPC 2.0 without a connection: `handle` takes the text that came in and gives the text to send back, or nothing for a notification.

```super
use std.fmt.json.{json_decode}
use std.net.jsonrpc.{RpcError, RpcMethods, RpcReply}
use std.net.ratelimit.{KeyedLimiter, Rate}
use std.sys.time.{Duration}

Pair = { a: i64, b: i64 }

add(params: str) : RpcReply {
    pair = json_decode(Pair, params) or err { return RpcReply.Fail(RpcError.invalid_params("{err}")) }
    RpcReply.ok(pair.a + pair.b)
}

+main() {
    rate = Rate.new(60, Duration.min(1), 2) or err { panic err }
    limits = KeyedLimiter.new(rate, 100_000)
    second = 1_000_000_000
    for now in [0, 0, 0, second] {
        answer = @limits.take("10.0.0.7", now, 1)
        print(answer.allowed)
    }

    methods = RpcMethods.new()
    _ = @methods.on("add", add) or err { panic err }
    print(methods.handle("\{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"add\",\"params\":\{\"a\":2,\"b\":3}}") or "nothing")
    print(methods.handle("\{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"sub\"}") or "nothing")
}
```

```text
true
true
false
true
{"jsonrpc":"2.0","id":1,"result":5}
{"jsonrpc":"2.0","id":2,"error":{"code":-32601,"message":"Method not found","data":"sub"}}
```

For language servers and similar programs, `RpcDecoder` cuts a stream into messages, one a line or with a `Content-Length` before each.

---

## 19. `std.net` over WebSocket: handshakes, frames, and rooms

`std.net.ws` implements WebSocket (RFC 6455) as functions over byte arrays: the handshake, the coding of frames, and a list of who is in a room. They need no socket, so they are easy to test.

### 19.1 Handshake, codec, and fan-out

This recipe makes the handshake for the RFC's sample key, joins three clients to a `WsRoom`, encodes a text frame, decodes it again, and builds a close frame. `broadcast` shows the standard fan-out shape: encode **once**, then queue the same bytes for every subscriber except the sender.

```super
use std.net.ws.{
    ws_close, ws_close_code, WS_CLOSE_NORMAL, WS_CLOSE_PROTOCOL_ERROR, ws_decode, ws_encode,
    ws_text, ws_text_of, ws_upgrade_response, WsRoom,
}
use std.core.str.{find}

+broadcast(room: WsRoom, sender: i64, message: str) : i64 {
    wire = ws_encode(ws_text(message), 0) or []
    delivered = 0
    for client in room.subscribers() {
        if client != sender {
            delivered += 1
        }
    }
    delivered * len(wire)
}

+main() {
    reply = ws_upgrade_response("dGhlIHNhbXBsZSBub25jZQ==") or "handshake failed"
    print(reply)

    room = WsRoom.new(8)
    @room.join(101)
    @room.join(102)
    @room.join(103)
    print("{room.count} clients in the room")
    bytes_out = broadcast(room, 101, "hello team")
    print("fan-out from 101 queued {bytes_out} bytes")

    wire = ws_encode(ws_text("hi room"), 0) or []
    frame = ws_decode(wire) or ws_close(WS_CLOSE_PROTOCOL_ERROR, "bad frame")
    print("decoded: {ws_text_of(frame)}")
    bye = ws_close(WS_CLOSE_NORMAL, "bye")
    print("close code: {ws_close_code(bye)}")
}

test "handshake derives the RFC 6455 accept key" {
    reply = ws_upgrade_response("dGhlIHNhbXBsZSBub25jZQ==") or ""
    assert_eq(find(reply, "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=") >= 0, true)
}

test "text frames round trip" {
    wire = ws_encode(ws_text("ping"), 0) or []
    assert_eq(ws_text_of(ws_decode(wire) or ws_close(1002, "x")), "ping")
}

test "rooms deduplicate members and fan out" {
    room = WsRoom.new(4)
    #assert(@room.join(1))
    #assert(!(@room.join(1)))
    @room.join(2)
    assert_eq(broadcast(room, 1, "x"), 3)
    #assert(@room.leave(1))
    assert_eq(room.count, 1)
}
```

```text
HTTP/1.1 101 Switching Protocols
Upgrade: websocket
Connection: Upgrade
Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=


3 clients in the room
fan-out from 101 queued 24 bytes
decoded: hi room
close code: 1000
```

Details worth knowing:

- `ws_encode(frame, mask_key)` takes a mask key because clients must mask and servers must not; pass `0` on the server side.
- `ws_decode` returns a value-error, so a malformed frame becomes an ordinary failure you convert into a close frame with `WS_CLOSE_PROTOCOL_ERROR`.
- Control frames (`ws_ping`, `ws_pong`, `ws_close`) are capped at 125 bytes of payload by the protocol; `ws_pong_for(ping)` echoes a ping's payload.
- `WsRoom` rejects duplicate joins and removes members in O(1) by swapping the last member into the hole.

---

## 20. `std.game`: ECS, a fixed timestep, physics, and AI

`std.game.ecs` stores entities and their components. `std.game.app` turns real time into steps of a fixed length. `std.game.physics2d` has circles, boxes, and collisions. `std.game.ai` has path finding (A\*), steering, state machines, and behavior trees.

### 20.1 An ECS world driven by a fixed clock

Entities are plain integers that carry a generation, so a stale handle can never reach a recycled slot. Components are stored by name. `App.new(60)` creates a 60 Hz clock; `advance(real_dt)` returns how many whole ticks have accumulated, so the screen may be drawn at any rate while the simulation always takes 60 steps per second.

```super
use std.game.ecs.{World}
use std.game.app.{App}
use std.math.core.{round}

+Pos = {
    x: f64 = 0.0
    y: f64 = 0.0
}

+Vel = {
    vx: f64 = 0.0
    vy: f64 = 0.0
}

+spawn_mover(@world, x: f64, vx: f64) : i64 {
    e = @world.spawn()
    @world.add(e, "Pos", Pos{x: x, y: 0.0})
    @world.add(e, "Vel", Vel{vx: vx, vy: 1.0})
    e
}

+movement(@world, dt: f64) : i64 {
    moved = 0
    for e in world.query(["Pos", "Vel"]) {
        p = world.get(e, "Pos")
        v = world.get(e, "Vel")
        @world.add(e, "Pos", Pos{x: p.x + v.vx * dt, y: p.y + v.vy * dt})
        moved += 1
    }
    moved
}

+main() {
    world = World.new()
    a = spawn_mover(@world, 0.0, 2.0)
    spawn_mover(@world, 10.0, -1.0)

    clock = App.new(60)
    steps = 0
    for 0..30 {
        ticks = @clock.advance(1.0 / 30.0)
        for 0..ticks {
            movement(@world, clock.dt)
            steps += 1
        }
    }
    p = world.get(a, "Pos")
    seconds = round(clock.time * 100.0) / 100.0
    px = round(p.x * 100.0) / 100.0
    py = round(p.y * 100.0) / 100.0
    print("simulated {steps} ticks over {seconds} s")
    print("mover a is at ({px}, {py})")
    print("entities alive: {world.count()}")
}

test "movement applies velocity once per tick" {
    world = World.new()
    e = spawn_mover(@world, 0.0, 4.0)
    assert_eq(movement(@world, 0.5), 1)
    p = world.get(e, "Pos")
    assert_eq(p.x, 2.0)
    assert_eq(p.y, 0.5)
}

test "stale handles cannot touch recycled slots" {
    world = World.new()
    old = @world.spawn()
    @world.despawn(old)
    fresh = @world.spawn()
    assert_eq(@world.add(old, "Hp", 5), false)
    assert_eq(@world.add(fresh, "Hp", 9), true)
}

test "fixed timestep yields a steady tick count" {
    clock = App.new(60)
    assert_eq(@clock.run_frames(120, 1.0 / 60.0), 120)
}
```

```text
simulated 60 ticks over 1 s
mover a is at (2, 1)
entities alive: 2
```

Thirty frames at 30 fps is one second of real time, which the clock converts into exactly sixty 60 Hz ticks; the mover with velocity `(2, 1)` therefore ends at `(2, 1)`. Keep to this shape and a game replays the same way each time: a fixed `dt`, and adding or removing entities only outside the loop over them.

### 20.2 Physics and AI in one scene

A 2D world with gravity, a falling circle, and a static floor; an 8×8 grid with a wall that A\* must route around; and a two-state finite machine for an NPC. 

```super
use std.game.physics2d.{p2_add, p2_box, p2_circle, p2_step, p2_world}
use std.game.ai.{Fsm, Grid}

+drop_ball(frames: i64) : f64 {
    w = p2_world(0.0, -9.0)
    @w.p2_add(p2_circle(0.0, 5.0, 0.5, 1.0))
    @w.p2_add(p2_box(0.0, -1.0, 10.0, 1.0, 0.0))
    for 0..frames {
        @w.p2_step(1.0 / 60.0)
    }
    w.bodies[0].y
}

+main() {
    y = drop_ball(180)
    print("ball rests at y = {y}")

    maze = Grid.new(8, 8)
    for 1..6 { @maze.block(3, it) }
    route = maze.astar(0, 3, 6, 3, false)
    print("path length: {len(route)}")
    print("walls: {maze.walls()}")

    npc = Fsm.new("idle")
    @npc.on("idle", "see_player", "chase")
    @npc.on("chase", "lose_player", "idle")
    @npc.fire("see_player")
    print("npc is now {npc.cur}")
}

test "the ball comes to rest on the floor" {
    y = drop_ball(180)
    #assert(y > 0.0 && y < 1.0)
}

test "a wall forces a detour" {
    g = Grid.new(8, 8)
    for 1..6 { @g.block(3, it) }
    straight = 7
    assert_eq(len(g.astar(0, 3, 6, 3, false)) > straight, true)
}

test "state machines only follow declared edges" {
    m = Fsm.new("idle")
    @m.on("idle", "see_player", "chase")
    #assert(!(@m.fire("jump")))
    #assert(@m.fire("see_player"))
    assert_eq(m.cur, "chase")
}
```

```text
ball rests at y = 0.4899966613247863
path length: 13
walls: 5
npc is now chase
```

A body with infinite mass (`mass 0.0`) is static, which is how the floor stays put. `astar(sx, sy, gx, gy, diag)` returns the cell path as flat indices, so its length is the number of cells visited, start and goal included.

### 20.3 Choosing the right game tool

| You want… | Reach for… |
|---|---|
| thousands of similar entities with optional components | `std.game.ecs` `World` |
| a frame-rate-independent simulation | `std.game.app` `App` with a fixed `hz` |
| collision and response between circles and boxes | `std.game.physics2d` `p2_collide`, `p2_step` |
| grid pathfinding, steering, or decision logic | `std.game.ai` `Grid.astar`, `ai_seek`, `Fsm`, `Bt` |
| procedural terrain or loot | `std.math.noise` and `std.math.rand` (chapter 22) |
| a sprite cel, a looping frame, or a sound cue on the display list | `std.game.fx` `Sprite`, `Clip`, `Cue`, `Mixer` |

`Sprite` declares `Widget`, so a window can take `ball.paint()` and mount it. The recipe in the interface chapter prints one cel and one cue. 
---

## 21. `std.sec`: hashes, signatures, passwords, tokens, and post-quantum keys

The `sec` modules have digests, HMAC, comparison in constant time, password hashing, signed messages, one-time codes (TOTP), base64 and percent encoding, JSON Web Tokens, signatures with public keys, passkeys, BLAKE3 and SHA-3, and the NIST post-quantum schemes for keys and signatures.

### 21.1 Everyday primitives

This recipe computes a digest and a keyed tag, round-trips base64, percent-encodes a query value, hashes and verifies a password, and issues and verifies a session token with an expiry.

```super
use std.sec.crypto.{
    ct_eq, hmac_sha256_hex, open_message, pw_hash_with, pw_verify, sha256_hex, sign_message, totp,
}
use std.sec.encoding.{base64_decode, base64_encode, url_encode}
use std.sec.jwt.{jwt_make, jwt_verify}
use std.core.str.{byte_len}

+issue_session(secret: str, user: str, now: i64) : str {
    jwt_make(secret, user, now, now + 900)
}

+main() {
    digest = sha256_hex("super")
    print("sha256 = {digest}")
    tag = hmac_sha256_hex("api-key", "GET /orders")
    print("hmac   = {tag}")

    b64 = base64_encode("hello, super")
    print("base64 = {b64}")
    plain = base64_decode(b64) or "decode failed"
    print("back   = {plain}")
    query = url_encode("a b&c=d")
    print("query  = {query}")

    stored = pw_hash_with("correct horse", "fixed-salt", 1000)
    right = pw_verify("correct horse", stored)
    wrong = pw_verify("battery staple", stored)
    print("password ok    = {right}")
    print("password wrong = {wrong}")

    token = issue_session("s3cret", "user-7", 1000)
    good = jwt_verify("s3cret", token, 1500)
    print("token valid = {good.valid}, subject = {good.sub}")
    stale = jwt_verify("s3cret", token, 5000)
    print("expired valid = {stale.valid}")
}

test "signed messages detect tampering" {
    signed = sign_message("k", "pay 10")
    assert_eq(open_message("k", signed) or "rejected", "pay 10")
    assert_eq(open_message("other", signed) or "rejected", "rejected")
}

test "tokens expire and reject wrong secrets" {
    token = issue_session("s3cret", "user-1", 1000)
    assert_eq(jwt_verify("s3cret", token, 1500).valid, true)
    assert_eq(jwt_verify("s3cret", token, 2500).valid, false)
    assert_eq(jwt_verify("wrong", token, 1500).valid, false)
}

test "constant time compare" {
    assert_eq(ct_eq("abc", "abc"), true)
    assert_eq(ct_eq("abc", "abd"), false)
}

test "totp matches the RFC 6238 length" {
    code = totp("12345678901234567890", 59, 30, 8)
    assert_eq(byte_len(code), 8)
}
```

```text
sha256 = 73d1b1b1bc1dabfb97f216d897b7968e44b06457920f00f2dc6c1ed3be25ad4c
hmac   = 196ad605d8375cab842e29946668ba414fac6bf0f789c7fa733120d0b810a0ba
base64 = aGVsbG8sIHN1cGVy
back   = hello, super
query  = a%20b%26c%3Dd
password ok    = true
password wrong = false
token valid = true, subject = user-7
expired valid = false
```

What to copy:

- Compare secrets with `ct_eq`, never with `==`.
- Store `pw_hash(password, salt)` records (they carry the scheme, iteration count, and salt), verify with `pw_verify`, and use `pw_needs_rehash` to upgrade old records at login. The recipe passes a small iteration count so it finishes instantly; the default is deliberately expensive.
- Tokens carry their own expiry, and `jwt_verify(secret, token, now)` takes the clock as an argument, so expiry tests need no sleeping.
- `sign_message` / `open_message` protect a text against changes; for a forged one, `open_message` gives `none`.

### 21.2 Modern hashes and post-quantum cryptography

`std.sec.hash` adds BLAKE3, SHA-3, and cheap non-cryptographic checksums (`fnv1a32`, `crc32`). `std.sec.pq` provides an ML-KEM key encapsulation (agree on a session key), an ML-DSA signature scheme, and a hybrid X25519+ML-KEM option for the transition period.

`std.sec.hash` and `std.sec.crypto` have some names in common. If you import both, write `hash.…` or `crypto.…` for these.

```super
use std.sec.hash.{blake3_hex, fnv1a32, sha3_256_hex}
use std.sec.pq.{pq_kem_decaps, pq_kem_encaps, pq_kem_keygen, pq_sign, pq_sign_keygen, pq_verify}
use std.core.str.{byte_len}

+fingerprint(payload: str) : str  => blake3_hex(payload)

+seal_session_key() : bool! {
    keys = pq_kem_keygen()
    sealed = pq_kem_encaps(keys.ek) or err { fail err }
    opened = pq_kem_decaps(keys.seed, sealed.ct) or err { fail err }
    opened == sealed.ss
}

+main() {
    fp = fingerprint("user-7:profile")
    print("blake3 = {fp}")
    sha3 = sha3_256_hex("super")
    fnv = fnv1a32("super")
    print("sha3   = {sha3}")
    print("fnv1a  = {fnv}")
    print("kem round trip = {seal_session_key() or false}")

    signer = pq_sign_keygen()
    sig = pq_sign(signer.id, "release-0.1.0") or err { panic err }
    genuine = pq_verify(signer.vk, "release-0.1.0", sig)
    forged = pq_verify(signer.vk, "release-0.1.1", sig)
    print("signature verifies = {genuine}")
    print("tampered verifies  = {forged}")
}

test "blake3 digests are 64 hex characters and deterministic" {
    d = fingerprint("audit")
    assert_eq(byte_len(d), 64)
    #assert(d == fingerprint("audit"))
}

test "kem shared secrets agree" {
    #assert(seal_session_key() or false)
}
```

```text
blake3 = f2dd7fdde42e22cce901a3e11c264f792ea913023e624baa16de723bbdf6120a
sha3   = 79de1c617efcf3d784ca3b5d1be7fefb1d1287b079fe4527640c36446cd29ea0
fnv1a  = 4152230356
kem round trip = true
signature verifies = true
tampered verifies  = false
```

The key encapsulation flow is: the receiver publishes `ek`; the sender runs `pq_kem_encaps(ek)` and keeps the shared secret `ss` while sending the ciphertext `ct`; the receiver runs `pq_kem_decaps(seed, ct)` and recovers the same `ss`. Both can fail, on a key or ciphertext that is damaged or cut short, so take their values with `or`. Derive working keys from that secret with `pq_kdf`.

### 21.3 A list that one hash fixes

A `HashTree` is the tree of RFC 6962. Publish its root and its length, and anybody can check with a few hashes that an entry is in the list, or that the list only grew since an earlier root.

```super
use std.core.bytes.{str_to_bytes}
use std.sec.merkle.{HashTree}

+main() {
    entries = ["amina paid 10", "omar paid 20", "lina paid 30"].map(str_to_bytes(it))
    log = HashTree.new()
    for entries { _ = @log.append(it) or panic "no list of bytes" }
    root = log.root()
    proof = log.inclusion_proof(1, 3) or panic "no entry 1"
    print("{len(proof)} hashes prove entry 1: {HashTree.has_entry(root, 3, 1, entries[1], proof)}")
    print("and not another: {HashTree.has_entry(root, 3, 1, entries[0], proof)}")
}
```

```text
2 hashes prove entry 1: true
and not another: false
```

The tree signs nothing. Sign the root together with the length.

### 21.4 Signatures that others can check

A tag made with `hmac_sha256_hex` can be checked only by those who could also have made it. A signature is made with a private key and checked with the public one. `std.sec.sign` has ECDSA (`ES256`, `ES384`), RSA (`RS256`, `PS256` and longer ones) and Ed25519 (`EdDSA`), and reads keys from PEM files, certificates and JSON Web Keys.

```super
use std.sec.jwt.{jwt_sign_key, jwt_verify_key}
use std.sec.sign.{SignKey, VerifyKey}

+main() {
    key = SignKey.new("EdDSA") or err { panic err }
    // What the others get: a text that they may keep in a file.
    pem = (key.public() or err { panic err }).to_pem()

    signature = key.sign("release 1.4.2") or err { panic err }
    public = VerifyKey.from_pem("EdDSA", pem) or err { panic err }
    for ["release 1.4.2", "release 1.4.3"] {
        right = public.verifies(it, signature)
        print("{it}: {right}")
    }

    // A token that every holder of the public key can check, and only we can make.
    token = jwt_sign_key(key, "2026-12", "\{\"sub\":\"user-7\",\"exp\":2000\}") or err { panic err }
    seen = jwt_verify_key(public, token, 1500, 0, "", "")
    print("token valid = {seen.valid}, subject = {seen.sub}")
    print(key)
}
```

```text
release 1.4.2: true
release 1.4.3: false
token valid = true, subject = user-7
SignKey(EdDSA, ***)
```

Printing a `SignKey` shows the algorithm alone. `JwtKeys` holds the keys that a sign-in service publishes, and `jwt_verify_keys` picks the one that a token names. For a login with such a service, `for_program` in `std.net.oauth2` is the whole exchange.

### 21.5 Sign-in without passwords

A passkey is a key pair in a telephone, a computer or a security key. The site keeps the public key only, so nobody can steal a password from it. `std.sec.passkey` is the side of the server: `passkey_challenge` makes the number that the browser has to answer, `PasskeySite.register` accepts a new passkey, and `PasskeySite.sign_in` checks a signature and gives the passkey back with its new counter, to store. Both fail with the reason unless the challenge, the page, the site and the presence of a person are right. The head of the module shows the calls in the browser that belong to them.

---

## 22. `std.math.core`: scalars, vectors, randomness, noise, and statistics

`std.math.core` holds scalar functions; `std.math.linalg` holds `Vec2`, `Vec3`, and 4×4 matrix helpers; `std.math.rand` is a seedable generator with the same sequence on every platform; `std.math.noise` produces value, Perlin, fractal, and Worley noise; `std.math.stats` has means, medians, percentiles and the like.

### 22.1 One tour of the numeric toolbox

```super
use std.math.core.{clamp, round, sqrt}
use std.math.rand.{Rng}
use std.math.stats.{mean, median, percentile, stddev}
use std.math.linalg.{v2, v2_dot, v2_len, v2_norm, v2_rotate, v3, v3_cross, Vec2}
use std.math.noise.{perlin2}

+orbit(radius: f64, angle: f64) : Vec2 {
    v2_rotate(v2(radius, 0.0), angle)
}

+main() {
    print("sqrt(2) => {sqrt(2.0)}")
    print("clamp(15, 0, 10) => {clamp(15.0, 0.0, 10.0)}")

    dice = Rng.new(42)
    rolls = []
    for 0..1000 {
        @rolls.push(@dice.range(1, 7))
    }
    avg = round(mean(rolls) * 10.0) / 10.0
    print("mean of 1000 d6 rolls ~ {avg}")

    p = orbit(2.0, 1.5707963267948966)
    px = round(p.x * 1000.0) / 1000.0
    py = round(p.y * 1000.0) / 1000.0
    print("quarter turn: ({px}, {py})")

    heading = v2_norm(v2(3.0, 4.0))
    print("unit vector: ({heading.x}, {heading.y})")

    height = perlin2(1.5, 2.5, 7)
    print("terrain sample is deterministic: {height == perlin2(1.5, 2.5, 7)}")
}

test "same seed gives the same sequence" {
    a = Rng.new(7)
    b = Rng.new(7)
    for 0..20 { assert_eq(@a.range(0, 100), @b.range(0, 100)) }
}

test "dice stay in range" {
    r = Rng.new(1)
    for 0..200 {
        v = @r.range(1, 7)
        #assert(v >= 1 && v < 7)
    }
}

test "vector helpers" {
    assert_eq(v2_len(v2(3.0, 4.0)), 5.0)
    assert_eq(v2_dot(v2(1.0, 0.0), v2(0.0, 1.0)), 0.0)
    assert_eq(v3_cross(v3(1.0, 0.0, 0.0), v3(0.0, 1.0, 0.0)).z, 1.0)
}

test "statistics" {
    xs = [1.0, 2.0, 3.0, 4.0, 5.0]
    assert_eq(mean(xs), 3.0)
    assert_eq(median(xs), 3.0)
    assert_eq(percentile(xs, 0.5), 3.0)
    #assert(stddev(xs) > 1.41 && stddev(xs) < 1.42)
}
```

```text
sqrt(2) => 1.4142135623730951
clamp(15, 0, 10) => 10
mean of 1000 d6 rolls ~ 3.5
quarter turn: (0, 2)
unit vector: (0.6, 0.8)
terrain sample is deterministic: true
```

Three things to know:

- **Same seed, same numbers.** `Rng.new(seed)` gives the same numbers for the same seed on every system. That is what replays, generated worlds, and tests need. `Rng.from_clock()` gives other numbers each time. For keys and passwords use `std.sec`, not `Rng`.
- **`@` on every draw.** Each draw changes the generator, so it is written `@dice.range(1, 7)`.
- **New values.** Vector functions return new values (`v2_rotate`, `v2_norm`, `v3_cross`) and leave their arguments alone.

*A note on `stats`:* percentile and quantile take their probability in the range 0 to 1 (`percentile(xs, 0.9)` is the 90th percentile), and the `median` of an even number of values is the mean of the two in the middle.

### 22.2 Large whole numbers, exact fractions, and colors

An `i64` wraps around when a result does not fit. `BigInt` has no limit but memory, and `Rational` is a fraction without rounding. `Color` reads and writes the colors of CSS, mixes them in the space you name, and measures contrast.

```super
use std.math.bigint.{BigInt}
use std.math.color.{Color, MixSpace}
use std.math.rational.{Rational, round_to}

+main() {
    big = BigInt.of(2).pow(100) or err { panic err }
    print("{big} {(big + BigInt.of(1)).is_prime()}")
    third = Rational.of(1, 3)
    print("{third + third} {(third + third).to_decimal(4)}")
    print("{0.1 + 0.2 == 0.3} {Rational.of(1, 10) + Rational.of(2, 10) == Rational.of(3, 10)}")
    print(round_to(2.675, 2))

    brand = Color.parse("#3366cc") or err { panic err }
    print("{brand.mix(Color.white(), 0.5, MixSpace.OkLab).to_gamut().hex()}")
    print("readable on white: {brand.contrast(Color.white()) >= 4.5}")
}
```

```text
1267650600228229401496703205376 false
2/3 0.6667
false true
2.67
#96b4e9
readable on white: true
```

`round_to(2.675, 2)` is 2.67: the float nearest to 2.675 lies a little below it, and `round_to` looks at that value exactly. `BigInt` does not take the same time for all numbers, so use `std.sec` for secrets.

---

## Interfaces — `std.cli.cmd`, `std.tui`, and `std.gui`

`std.cli.cmd` reads command lines, `std.tui` draws in a terminal, and `std.gui` opens windows.

One import, `use std.cli.cmd.{Command}` (or `use std.cli`, `use std.clap`), has everything for commands and options:

```super
use std.cli.cmd.{Command}

+main() {
    cmd = Command.new("tasks")
    cmd = cmd.about("task tracker")
    cmd = cmd.version("1.0")
    cmd = cmd.flag("verbose", "v", "more logs")
    cmd = cmd.opt("port", "p", "PORT", "8080", "listen port", false)
    cmd = cmd.as_int()
    add = Command.new("add")
    add = add.about("add a task")
    add = add.pos("title", true, "task title")
    cmd = @cmd.sub(add)
    print(cmd.help())
}
```

`super run` prints:

```text
tasks 1.0
task tracker

Usage: tasks [OPTIONS] [COMMAND]

Commands:
  add             add a task

Options:
  -v, --verbose           more logs
  -p, --port <PORT>       listen port [default: 8080]
  -h, --help              Print help
  -V, --version           Print version
```

`parse_args` reads the command line of the process, and `parse` takes the arguments as an array, which is handy in tests. An option takes its value from the command line, then from an environment variable if you named one with `from_env`, then from its default. More that you can say about an option or a command:

| Method | Effect |
|---|---|
| `as_int`, `as_float` | the option added last must be a number |
| `counts` | a repeated flag counts: `-vv` is 2 |
| `conflicts`, `requires` | which options exclude or need each other |
| `alias` | another name for a subcommand |
| `group`, `author`, `after_help` | more lines in the help |
| `complete_bash` | the words for completion in bash |

`-h` and `-V` are there by themselves. For a misspelled option, the message suggests the nearest one.

`std.tui` draws on a `Screen` of cells: `print_at`, `block`, `paragraph`, `list`, `gauge`, `tabs`, `sparkline`, `table`, `scrollbar` and `bars`. `theme` and `Style` choose colors. `layout_grid` divides an area, `tier` says whether the terminal is narrow (`compact`, under 40 columns) or wide (`wide`, from 100), and `reflow` puts cells below each other when they would get too narrow. `plain` gives the screen as text, for tests. `ansi` gives only what changed since the last frame. `Term.open` switches the terminal to raw mode, and does so only if there is one; `mouse_parse` reads mouse events.

```super
use std.tui

+hud_line(score: i64, health: i64) : str {
    text = "SCORE={score} HP={health}"
    view = Screen.new(byte_len(text), 1)
    @view.print_at(0, 0, text, 7, 0, 0)
    view.row(0)
}

+main() { print(hud_line(1200, 3)) }
```

```text
$ super run hud.sr
SCORE=1200 HP=3
```

`std.gui` builds a tree of controls: containers (`column`, `row`, `grid`, `scroll`) with labels, buttons, inputs, lists, sliders and more inside. `layout` computes the places. Then `run` opens a window and handles its events. For tests there is `paint`, which gives the drawing as text, one line per shape, without a window, and `mirror`, which draws the tree on a `std.tui` screen.

Each control can have colors, a font size, alignment, padding and opacity (`style`, `metrics`); `theme` sets all colors at once (`dark`, `light`, `contrast`). In a window narrower than 480 pixels, a row becomes a column and a grid has one column. `animate` moves or fades a control over time. `note` puts an event into the queue and `take` gets the next one, so a test can click.

The controls come from the operating system: GTK 4 on Linux (Wayland first, then X11), Win32 on Windows, and Cocoa on macOS. If the first choice cannot open a window, the others are tried. The environment variable `SUPER_GUI` overrides this:

| `SUPER_GUI` | What opens |
|---|---|
| unset | The control set of the system: GTK on Linux, Win32 on Windows, Cocoa on macOS. On Linux without `DISPLAY` and `WAYLAND_DISPLAY`, no window; the program says so and goes on |
| `1`, `native`, `window` | The same, even without `DISPLAY` or `WAYLAND_DISPLAY` |
| `gtk` | GTK 4. On Linux this is Wayland, then X11 |
| `wayland`, `x11` | GTK 4 on that display system |
| `win32` | Win32 controls |
| `cocoa`, `macos` | Cocoa controls |
| `0`, `headless`, `quiet` | No window. `super test` does this when the variable is unset |
| `ppm` | A Portable Pixmap of the display list (`SUPER_GUI_OUT` names the file) |
| `dump` | No window; the drawing commands on standard error |

```super
use std.gui

+inspector() : str {
    app = Gui.new("Physics", 160, 80)
    root = @app.column("root")
    @app.label(root, "title", "World")
    @app.layout()
    @app.paint()
}

+main() { print(inspector()) }
```

```text
$ super run inspector.sr
fill 0 0 160 80 18 18 24
text 16 12 230 230 230 |World
```

The drawing begins with the background, and has a line with `World`.

There are more controls: `toggle`, `checkbox`, `radio`, `dialog`, `field`, `toast`, `flash`, `shape`, `titlebar`, `chrome`, and `badge`. Escape closes a dialog, and choosing a radio button clears the others of its group.

For a control of your own, declare the trait `Widget` of `std.gui.widgets`: `paint` gives the drawing, `hit` says whether a point belongs to it, and `measure` gives its width. `custom` puts what `paint` returned into the window:

```super
use std.gui
use std.gui.widgets.{Widget, widget_hit, widget_measure}
use std.core.str.{contains}

+BadgeCard: Widget = {
    label: str = ""
    w: i64 = 80
    paint(self) : str  => "text 8 8 230 220 255 |{self.label}\n"
    hit(self, x: i64, y: i64) : bool  => widget_hit(x, y, 0, 0, self.w, 24)
    measure(self, max_w: i64) : i64  => widget_measure(max_w, self.w)
}

+main() {
    app = Gui.new("Desk", 160, 80)
    root = @app.column("root")
    @app.toggle(root, "sound", "Sound", true)
    card = BadgeCard{label: "new"}
    @app.custom(root, "pin", card.paint())
    @app.layout()
    frame = @app.paint()
    sound = "Sound"
    label = "new"
    print("{contains(frame, sound)} {contains(frame, label)} {card.hit(4, 4)}")
}
```

```text
$ super run desk.sr
true true true
```

`std.game.fx` does the same for games. `Sprite` declares `Widget`, so `paint` is a `sprite x y w h name frame` line and `step` advances the cel. `Clip` counts frames. `Cue.play` is a `sound name gain` line, and `Mixer` concatenates the cues it has heard. The module itself opens no sound device; the window plays the cue.

```super
use std.game.fx.{Cue, Sprite}

+main() {
    ball = Sprite{name: "ball", x: 10, y: 20, w: 8, h: 8, frame: 0, frames: 4}
    @ball.step()
    cue = Cue{name: "bounce", gain: 80}
    print("{ball.paint()}{cue.play()}")
}
```

```text
$ super run sprite.sr
sprite 10 20 8 8 ball 1
sound bounce 80
```

<!-- part: scientific_math.md -->

<!-- part: data_engineering.md -->
