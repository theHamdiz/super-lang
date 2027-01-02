-- 04_json_serde — 10k orders written as one JSON text and parsed again (Lua has no JSON library)
local bit = require("bit")
local buffer = require("string.buffer")
local ffi = require("ffi")
local byte, char, format, sub = string.byte, string.char, string.format, string.sub
local N = 10000
local WORDS = {
  "plain text", 'say "hi"', "C:\\temp\\", "line\nbreak",
  "tab\there", "caf\195\169 au lait", "a/b & <c>", "\1mark",
}

local rng = 4861952LL
local function lcg()
  rng = bit.band(rng * 1103515245LL + 12345LL, 0x7fffffffLL)
  return tonumber(rng)
end

-- ---- writing ----

-- how the bytes are written that a JSON string cannot hold as they are
local ESCAPES = { [34] = '\\"', [92] = "\\\\" }
for c = 0, 31 do ESCAPES[c] = format("\\u%04x", c) end
ESCAPES[8], ESCAPES[9], ESCAPES[10], ESCAPES[12], ESCAPES[13] = "\\b", "\\t", "\\n", "\\f", "\\r"

local function put_string(out, s)
  local from = 1
  out:put('"')
  for i = 1, #s do
    local c = byte(s, i)
    if c < 32 or c == 34 or c == 92 then
      out:put(sub(s, from, i - 1), ESCAPES[c])
      from = i + 1
    end
  end
  out:put(sub(s, from), '"')
end

local function encode(orders)
  local out = buffer.new()
  out:put('{"orders":[')
  for i = 1, #orders do
    local o = orders[i]
    out:put(i > 1 and ',{"id":' or '{"id":', o.id, ',"note":')
    put_string(out, o.note)
    out:put(',"qty":', o.qty, ',"total":', o.total, "}")
  end
  return out:put("]}"):get()
end

-- ---- parsing ----

local UNESCAPES = {
  [34] = '"', [92] = "\\", [47] = "/", [98] = "\b", [102] = "\f", [110] = "\n", [114] = "\r", [116] = "\t",
}

-- the last six bits of `c` after `shift` others, as one of the later bytes of a character
local function tail(c, shift) return 0x80 + math.floor(c / shift) % 64 end

local function utf8_char(c)
  if c < 0x80 then return char(c) end
  if c < 0x800 then return char(0xc0 + math.floor(c / 64), tail(c, 1)) end
  if c < 0x10000 then return char(0xe0 + math.floor(c / 4096), tail(c, 64), tail(c, 1)) end
  return char(0xf0 + math.floor(c / 262144), tail(c, 4096), tail(c, 64), tail(c, 1))
end

-- the bytes of the text, which end with a 0, and the place of the next one
local text, at
local unescaped = buffer.new()

local function bad(what) error("invalid JSON: " .. what .. " at " .. at, 0) end

local function skip_space()
  while text[at] == 32 or text[at] == 10 or text[at] == 9 or text[at] == 13 do at = at + 1 end
end

-- whether the byte `c` comes next after white space; if so, it is read
local function next_is(c)
  skip_space()
  if text[at] ~= c then return false end
  at = at + 1
  return true
end

local function expect(c)
  if not next_is(c) then bad("expected '" .. char(c) .. "'") end
end

local QUOTE, COLON, COMMA, OPEN, CLOSE, FIRST, LAST = byte('":,{}[]', 1, 7)

local function read_int()
  local negative = next_is(45)
  local start, v = at, 0
  while text[at] >= 48 and text[at] <= 57 do
    v = v * 10 + text[at] - 48
    at = at + 1
  end
  if at == start then bad("expected a number") end
  return negative and -v or v
end

local HEX = {}
for d = 0, 15 do HEX[byte(format("%x", d))], HEX[byte(format("%X", d))] = d, d end

local function read_hex4()
  local v = 0
  for _ = 1, 4 do
    v = v * 16 + (HEX[text[at]] or bad("bad \\u escape"))
    at = at + 1
  end
  return v
end

local function read_escape()
  local e = text[at]
  at = at + 1
  if e ~= 117 then return UNESCAPES[e] or bad("unknown escape") end
  local v = read_hex4()
  if v >= 0xd800 and v < 0xe000 then
    if v >= 0xdc00 or text[at] ~= 92 or text[at + 1] ~= 117 then bad("lone surrogate") end
    at = at + 2
    local low = read_hex4()
    if low < 0xdc00 or low >= 0xe000 then bad("lone surrogate") end
    v = 0x10000 + (v - 0xd800) * 1024 + low - 0xdc00
  end
  return utf8_char(v)
end

local function read_string()
  expect(QUOTE)
  unescaped:reset()
  while true do
    local start, stop = at, at
    while text[stop] >= 32 and text[stop] ~= QUOTE and text[stop] ~= 92 do stop = stop + 1 end
    if text[stop] < 32 then bad("string without an end") end
    at = stop + 1
    if text[stop] == QUOTE then
      if #unescaped == 0 then return ffi.string(text + start, stop - start) end
      return unescaped:putcdata(text + start, stop - start):get()
    end
    unescaped:putcdata(text + start, stop - start):put(read_escape())
  end
end

local function read_order()
  local o = { id = 0, total = 0, qty = 0, note = "" }
  expect(OPEN)
  if next_is(CLOSE) then return o end
  repeat
    local key = read_string()
    expect(COLON)
    if key == "id" then o.id = read_int()
    elseif key == "total" then o.total = read_int()
    elseif key == "qty" then o.qty = read_int()
    elseif key == "note" then o.note = read_string()
    else bad("unknown key") end
  until not next_is(COMMA)
  expect(CLOSE)
  return o
end

local function decode(source)
  text, at = ffi.cast("const uint8_t *", source), 0
  local orders = {}
  expect(OPEN)
  if read_string() ~= "orders" then bad("unknown key") end
  expect(COLON)
  expect(FIRST)
  if not next_is(LAST) then
    repeat orders[#orders + 1] = read_order() until not next_is(COMMA)
    expect(LAST)
  end
  expect(CLOSE)
  skip_space()
  if at < #source then bad("text after the end") end
  return orders
end

local made = {}
for i = 1, N do
  local id, total, qty = lcg() % 1000000, lcg() % 100000, lcg() % 8 + 1
  local a, b = WORDS[math.floor(lcg() / 256) % 8 + 1], WORDS[math.floor(lcg() / 256) % 8 + 1]
  made[i] = { id = id, total = total, qty = qty, note = a .. ", " .. b }
end

local json = encode(made)
local cs = #json
for _, o in ipairs(decode(json)) do
  cs = cs + 2 * (o.id + o.total + o.qty * 17) + #o.note + byte(o.note, -1)
end
print(format("CHECKSUM=%d", cs))
