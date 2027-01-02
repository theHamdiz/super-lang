-- 14_http_router_throughput - 30k simulated HTTP requests: parse bytes, radix route match,
-- HMAC-SHA256 bearer-token check, JSON body validation, status-code checksum (LuaJIT)
local ffi = require("ffi")
local bit = require("bit")
local buffer = require("string.buffer")
local band, bxor, bswap, ror, rshift, tobit = bit.band, bit.bxor, bit.bswap, bit.ror, bit.rshift, bit.tobit
local byte, char, tohex = string.byte, string.char, bit.tohex

local NREQ = 30000
local NOW = 1700000000

local K = ffi.new("const int32_t[64]", {
  0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
  0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
  0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
  0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
  0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
  0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
  0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
  0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
})
local START = ffi.new("const int32_t[8]", {
  0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
})
local w, state = ffi.new("int32_t[64]"), ffi.new("int32_t[8]")

-- Work the 16 words at the start of `w` into the state `s`.
local function compress(s)
  for i = 16, 63 do
    local x, y = w[i - 15], w[i - 2]
    local s0 = bxor(ror(x, 7), ror(x, 18), rshift(x, 3))
    local s1 = bxor(ror(y, 17), ror(y, 19), rshift(y, 10))
    w[i] = tobit(w[i - 16] + s0 + w[i - 7] + s1)
  end
  local a, b, c, d, e, f, g, h = s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]
  for i = 0, 63 do
    local t = tobit(h + bxor(ror(e, 6), ror(e, 11), ror(e, 25)) + bxor(g, band(e, bxor(f, g))) + K[i] + w[i])
    h, g, f, e = g, f, e, tobit(d + t)
    d, c, b, a = c, b, a, tobit(t + bxor(ror(a, 2), ror(a, 13), ror(a, 22)) + bxor(band(a, b), band(c, bxor(a, b))))
  end
  s[0], s[1], s[2], s[3] = s[0] + a, s[1] + b, s[2] + c, s[3] + d
  s[4], s[5], s[6], s[7] = s[4] + e, s[5] + f, s[6] + g, s[7] + h
end

-- Work the last `len` bytes of a message and its padding into `state`; one block stands before them.
local block = ffi.cast("uint8_t *", w)
local function finish(message, len)
  local at = 0
  repeat
    local rest = len - at
    ffi.fill(block, 64)
    if rest > 0 then ffi.copy(block, message + at, math.min(rest, 64)) end
    if rest >= 0 and rest < 64 then block[rest] = 0x80 end
    for i = 0, 15 do w[i] = bswap(w[i]) end
    if rest < 56 then w[15] = 8 * (len + 64) end
    compress(state)
    at = at + 64
  until rest < 56
end

-- HMAC-SHA256: the states after the padded key, for the inner and the outer hash.
local INNER, OUTER = ffi.new("int32_t[8]"), ffi.new("int32_t[8]")
for state_of, pad in pairs({ [INNER] = 0x36, [OUTER] = 0x5c }) do
  for i = 0, 63 do block[i] = bxor(i < 32 and (i * 37 + 11) % 256 or 0, pad) end
  for i = 0, 15 do w[i] = bswap(w[i]) end
  ffi.copy(state_of, START, 32)
  compress(state_of)
end

-- The first four bytes of the code for a message, as a number.
local digest = ffi.new("int32_t[8]")
local function hmac(message, len)
  ffi.copy(state, INNER, 32)
  finish(message, len)
  for i = 0, 7 do digest[i] = bswap(state[i]) end
  ffi.copy(state, OUTER, 32)
  finish(ffi.cast("const uint8_t *", digest), 32)
  return state[0]
end

local rng = 140014LL
local function draw(m)
  rng = band(rng * 1103515245LL + 12345LL, 0x7fffffffLL)
  return rshift(tonumber(rng), 8) % m
end

local LETTERS = {}
for i = 0, 25 do LETTERS[i] = char(97 + i) end
local function letters(n)
  local s = ""
  for _ = 1, n do s = s .. LETTERS[draw(26)] end
  return s
end

local function path_id()
  local bad, id = draw(50), 1 + draw(99999)
  return bad == 0 and "abc" or id
end

local wire, body = buffer.new(512), buffer.new(256)

local function order_body(v, sp)
  local user, qty = 1 + draw(9999), 1 + draw(100)
  if v == 0 then qty = 0 end
  if v == 3 then user = 10000 end
  local sku = letters(4)
  body:put('{"user":', sp, user, ",", sp, '"qty":', sp, qty)
  if v ~= 1 then body:put(",", sp, '"sku":', sp, '"', sku, '"') end
  if v ~= 2 then body:put("}") end
end

local function update_body(v, sp)
  local qty = 1 + draw(100)
  local note = letters(3 + draw(5))
  if v == 0 then qty = 101 end
  body:put("{")
  if v ~= 1 then body:put('"qty":', sp, qty, ",", sp) end
  body:put('"note":', sp, '"', note, '"')
  if v ~= 2 then body:put("}") end
end

local function login_body(v, sp)
  local user = letters(4 + draw(6))
  local pass = letters(6 + draw(7))
  if v == 0 then pass = "" end
  body:put("{")
  if v ~= 1 then body:put('"user":', sp, '"', user, '",', sp) end
  body:put('"pass":', sp, '"', pass, '"}')
  if v == 2 then body:put("x") end
end

-- Writes a request to `wire`.
local function build_request()
  wire:reset()
  body:reset()
  local a = draw(100)
  local write_body
  if a < 5 then wire:put("GET /health")
  elseif a < 15 then wire:put("GET /users")
  elseif a < 35 then wire:put("GET /users/", path_id())
  elseif a < 45 then wire:put("GET /users/", path_id(), "/orders")
  elseif a < 55 then
    wire:put("POST /orders")
    write_body = order_body
  elseif a < 65 then wire:put("GET /orders/", path_id())
  elseif a < 70 then
    wire:put("PUT /orders/", path_id())
    write_body = update_body
  elseif a < 75 then wire:put("DELETE /orders/", path_id())
  elseif a < 85 then wire:put("GET /static/a", draw(10), "/f", draw(100), ".js")
  elseif a < 90 then
    wire:put("POST /auth/login")
    write_body = login_body
  elseif a < 95 then wire:put("GET /v1/items/", path_id(), "/tags/t", draw(50))
  elseif a < 98 then wire:put("GET /nope/", path_id())
  else wire:put("DELETE /users") end
  wire:put(" HTTP/1.1\r\nHost: api.local\r\n")

  local t, uid, ex = draw(20), 1 + draw(9999), draw(1000)
  if t >= 2 then
    wire:put("Authorization: Bearer ")
    local before = #wire
    wire:put(uid, ".", t == 4 and NOW - 1 - ex or NOW + 1000 + ex)
    local start, len = wire:ref()
    local mac = hmac(start + before, len - before)
    if t < 4 then mac = bxor(mac, 0x1000000) end
    wire:put(".", tohex(mac), "\r\n")
  end
  if write_body then
    local v = draw(10)
    write_body(v, draw(2) == 1 and " " or "")
    wire:put("Content-Length: ", #body, "\r\n")
  end
  wire:put("\r\n", body)
end

-- ---- radix router ----
local nodes = { [0] = { kind = 0, lit = "", first = -1, next = -1, h = { [0] = -1, -1, -1, -1 } } }

local function add_route(tpl, method, rid)
  local cur = 0
  for seg in tpl:gmatch("[^/]+") do
    local kind = seg:sub(1, 1) == ":" and 1 or seg:sub(1, 1) == "*" and 2 or 0
    local lit = kind == 0 and seg or ""
    local found, c = -1, nodes[cur].first
    while c >= 0 and found < 0 do
      if nodes[c].kind == kind and nodes[c].lit == lit then found = c end
      c = nodes[c].next
    end
    if found < 0 then
      found = #nodes + 1
      nodes[found] = { kind = kind, lit = lit, first = -1, next = nodes[cur].first, h = { [0] = -1, -1, -1, -1 } }
      nodes[cur].first = found
    end
    cur = found
  end
  nodes[cur].h[method] = rid
end

local AUTH = { [0] = false, true, true, true, true, true, true, true, false, false, true }

local function parse_digits(b, p, e)
  if e <= p or e - p > 10 then return -1 end
  local v = 0
  for i = p, e - 1 do
    local c = b[i]
    if c < 48 or c > 57 then return -1 end
    v = v * 10 + (c - 48)
  end
  return v
end

-- Whether the text `s` stands at `p`, before `e`.
local function starts_at(b, p, e, s)
  if p + #s > e then return false end
  for i = 1, #s do if b[p + i - 1] ~= byte(s, i) then return false end end
  return true
end

-- The user of a token `uid.exp.signature`, or -1 when it is wrong or too old.
local function verify_token(b, off, e)
  local d1, d2 = -1, -1
  for i = off, e - 1 do
    if b[i] == 46 then
      if d1 < 0 then d1 = i elseif d2 < 0 then d2 = i else return -1 end
    end
  end
  if d1 < 0 or d2 < 0 or e - d2 - 1 ~= 8 then return -1 end
  local u, ex = parse_digits(b, off, d1), parse_digits(b, d1 + 1, d2)
  if u < 0 or ex < 0 then return -1 end
  if not starts_at(b, d2 + 1, e, tohex(hmac(b + off, d2 - off))) then return -1 end
  if ex <= NOW then return -1 end
  return u
end

local function skip_ws(b, p, e)
  while p < e and (b[p] == 32 or b[p] == 9 or b[p] == 10 or b[p] == 13) do p = p + 1 end
  return p
end

local KEYS = { "user", "qty", "sku", "note", "pass" }
local function key_id(b, p, e)
  for id = 1, #KEYS do
    if #KEYS[id] == e - p and starts_at(b, p, e, KEYS[id]) then return id end
  end
  return 0
end

-- The place of the quote that ends the text from `p`, or -1; a backslash is not allowed.
local function text_end(b, p, e)
  while p < e and b[p] ~= 34 and b[p] ~= 92 do p = p + 1 end
  return p < e and b[p] == 34 and p or -1
end

-- What the last body held, by the number of the key: 1 for a number, 2 for a text, 0 for nothing;
-- and the number or the length of the text.
local types, values = ffi.new("int32_t[6]"), ffi.new("double[6]")

-- Reads a JSON object to `types` and `values`; returns whether it is well formed.
local function parse_json(b, off, e)
  ffi.fill(types, ffi.sizeof(types))
  local p = skip_ws(b, off, e)
  if p >= e or b[p] ~= 123 then return false end
  p = skip_ws(b, p + 1, e)
  if p < e and b[p] == 125 then return skip_ws(b, p + 1, e) == e end
  while true do
    if p >= e or b[p] ~= 34 then return false end
    local stop = text_end(b, p + 1, e)
    if stop < 0 then return false end
    local key = key_id(b, p + 1, stop)
    p = skip_ws(b, stop + 1, e)
    if p >= e or b[p] ~= 58 then return false end
    p = skip_ws(b, p + 1, e)
    if p < e and b[p] == 34 then
      stop = text_end(b, p + 1, e)
      if stop < 0 then return false end
      types[key], values[key] = 2, stop - p - 1
      p = stop + 1
    else
      local start = p < e and b[p] == 45 and p + 1 or p
      stop = start
      while stop < e and b[stop] >= 48 and b[stop] <= 57 do stop = stop + 1 end
      local v = parse_digits(b, start, stop)
      if v < 0 then return false end
      types[key], values[key] = 1, start > p and -v or v
      p = stop
    end
    p = skip_ws(b, p, e)
    if p >= e then return false end
    local c = b[p]
    p = skip_ws(b, p + 1, e)
    if c == 125 then return p == e end
    if c ~= 44 then return false end
  end
end

local function has_int(id, lo, hi) return types[id] == 1 and values[id] >= lo and values[id] <= hi end
local function has_str(id, lo, hi) return types[id] == 2 and values[id] >= lo and values[id] <= hi end

local function body_valid(rid, b, off, e)
  if not parse_json(b, off, e) then return false end
  if rid == 4 then return has_int(1, 1, 9999) and has_int(2, 1, 100) and has_str(3, 4, 4) end
  if rid == 6 then return has_int(2, 1, 100) and (types[4] == 0 or has_str(4, 0, 1000)) end
  return has_str(1, 1, 64) and has_str(5, 1, 64)
end

local pid_out = 0

local function handle(b, n)
  pid_out = 0
  local method, p
  if starts_at(b, 0, n, "GET ") then method, p = 0, 4
  elseif starts_at(b, 0, n, "POST ") then method, p = 1, 5
  elseif starts_at(b, 0, n, "PUT ") then method, p = 2, 4
  elseif starts_at(b, 0, n, "DELETE ") then method, p = 3, 7
  else return 400 end
  local po = p
  while p < n and b[p] ~= 32 do p = p + 1 end
  local pe = p
  while p < n and b[p] ~= 13 do p = p + 1 end
  p = p + 2

  local tok_off, tok_end, clen = -1, -1, -1
  while p < n and b[p] ~= 13 do
    local le = p
    while le < n and b[le] ~= 13 do le = le + 1 end
    if starts_at(b, p, le, "Authorization: Bearer ") then tok_off, tok_end = p + 22, le
    elseif starts_at(b, p, le, "Content-Length: ") then clen = parse_digits(b, p + 16, le) end
    p = le + 2
  end
  p = math.min(p + 2, n) -- the body goes from here to the end
  if clen >= 0 and clen ~= n - p then return 400 end

  if pe == po or b[po] ~= 47 then return 404 end
  local cur, nparam, bad_id, pid = 0, 0, false, -1
  local i = po + 1
  while i <= pe do
    local e = i
    while e < pe and b[e] ~= 47 do e = e + 1 end
    if e == i then return 404 end
    local st, pm, wc = -1, -1, -1
    local c = nodes[cur].first
    while c >= 0 and st < 0 do
      local nd = nodes[c]
      if nd.kind == 1 then pm = c
      elseif nd.kind == 2 then wc = c
      elseif #nd.lit == e - i and starts_at(b, i, e, nd.lit) then st = c end
      c = nd.next
    end
    if st >= 0 then cur = st
    elseif pm >= 0 then
      cur = pm
      if nparam == 0 then
        pid = parse_digits(b, i, e)
        bad_id = pid < 0
      end
      nparam = nparam + 1
    elseif wc >= 0 then
      cur = wc
      break
    else return 404 end
    i = e + 1
  end
  local hs = nodes[cur].h
  local rid = hs[method]
  if rid < 0 then
    return (hs[0] >= 0 or hs[1] >= 0 or hs[2] >= 0 or hs[3] >= 0) and 405 or 404
  end
  pid_out = (bad_id or pid < 0) and 0 or pid

  if AUTH[rid] then
    if tok_off < 0 then return 401 end
    local uid = verify_token(b, tok_off, tok_end)
    if uid < 0 then return 401 end
    if (rid == 6 or rid == 7) and uid % 13 == 0 then return 403 end
  end
  if bad_id then return 400 end
  if (rid == 4 or rid == 6 or rid == 9) and not body_valid(rid, b, p, n) then return 400 end
  if rid == 2 and pid > 90000 then return 404 end
  if rid == 4 then return 201 end
  if rid == 5 and pid % 7 == 0 then return 404 end
  if rid == 7 then return 204 end
  return 200
end

add_route("/health", 0, 0)
add_route("/users", 0, 1)
add_route("/users/:id", 0, 2)
add_route("/users/:id/orders", 0, 3)
add_route("/orders", 1, 4)
add_route("/orders/:id", 0, 5)
add_route("/orders/:id", 2, 6)
add_route("/orders/:id", 3, 7)
add_route("/static/*path", 0, 8)
add_route("/auth/login", 1, 9)
add_route("/v1/items/:id/tags/:tag", 0, 10)

local cs, sum_pid, ok2xx = 0, 0, 0
local by_status = {}
for s = 0, 599 do by_status[s] = 0 end
for i = 0, NREQ - 1 do
  build_request()
  local st = handle(wire:ref())
  by_status[st] = by_status[st] + 1
  cs = cs + st * (i % 97 + 1)
  sum_pid = sum_pid + pid_out
  if st < 300 then ok2xx = ok2xx + 1 end
end
local mix = 0
for s = 0, 599 do mix = mix + by_status[s] * (s % 53 + 1) * (math.floor(s / 100) + 1) end
cs = cs + sum_pid + 5 * ok2xx + 7 * mix
print(string.format("CHECKSUM=%d", cs))
