-- 18_stdlib_core_algorithms — one checksum from four std-style kernels:
-- (A) field extraction with a KMP automaton over 3000 generated log lines,
-- (B) strict UTF-8 validation/counting over 60 documents (some corrupted),
-- (C) SQL-ish filter / group-by / order-by-limit over 6000 rows x 24 queries,
-- (D) HM-style type unification (union-find, iterative) over 8504 type nodes.
local ffi = require("ffi")
local bit = require("bit")
local floor, max = math.floor, math.max
local band, bor, bnot, rshift, arshift = bit.band, bit.bor, bit.bnot, bit.rshift, bit.arshift

local MOD = 1000000007
local NL, NDOC, PERDOC, NR, NQ = 3000, 60, 200, 6000, 24
local NVARS, NCOMP, NCON = 2500, 6000, 5000
local NTOT = NVARS + 4 + NCOMP

local rng = 18018
-- The next number below m.
local function draw(m)
  rng = rng * 48271 % 2147483647
  return rng % m
end
local cs = 0
local function fold(v) cs = (cs * 131 + v) % MOD end
local function bytes(n) return ffi.new("uint8_t[?]", n) end
local function ints(n) return ffi.new("int32_t[?]", n) end

-- ---------- (A) log extraction ----------
local function build_dfa(needle)
  local n = #needle
  local dfa = bytes(n * 256)
  dfa[needle:byte(1)] = 1
  local x = 0
  for j = 1, n - 1 do
    ffi.copy(dfa + j * 256, dfa + x * 256, 256)
    local nj = needle:byte(j + 1)
    dfa[j * 256 + nj] = j + 1
    x = dfa[x * 256 + nj]
  end
  return dfa
end

local line = bytes(160)

-- The number after the first needle of n bytes that digits follow, or -1
local function extract(e, dfa, n)
  local st, i = 0, 0
  while i < e do
    st = dfa[st * 256 + line[i]]
    i = i + 1
    if st == n then
      local v, start = 0, i
      while i < e and line[i] >= 48 and line[i] <= 57 do
        v = v * 10 + line[i] - 48
        i = i + 1
      end
      if i > start then return v end
      st = 0
    end
  end
  return -1
end

local function put(at, s)
  ffi.copy(line + at, s, #s)
  return at + #s
end

local function put_two(at, v)
  line[at], line[at + 1] = 48 + floor(v / 10), 48 + v % 10
end

local function put_int(at, v)
  local stop, limit = at + 1, 10
  while v >= limit do
    stop, limit = stop + 1, limit * 10
  end
  for i = stop - 1, at, -1 do
    line[i] = 48 + v % 10
    v = floor(v / 10)
  end
  return stop
end

local LEVELS = { [0] = "INFO", "WARN", "ERROR", "DEBUG" }
local CODES = { [0] = 200, 201, 204, 301, 400, 401, 404, 500, 503 }

-- Writes the log line i and returns its length.
local function write_line(i)
  put_two(5, 1 + draw(12))
  put_two(8, 1 + draw(28))
  put_two(11, draw(24))
  put_two(14, draw(60))
  put_two(17, draw(60))
  local e = put(put(20, LEVELS[draw(4)]), " svc-")
  put_two(e, draw(100))
  e = put(put_int(put(e + 2, " user="), draw(100000)), " status=")
  local code, ms = CODES[draw(9)], draw(3000)
  if i % 13 == 5 then e = put(e, "abc") else e = put_int(e, code) end
  if i % 17 ~= 3 then e = put(put_int(put(e, " took="), ms), "ms") end
  return e
end

local function part_a()
  local d_status, d_took, d_user = build_dfa("status="), build_dfa("took="), build_dfa("user=")
  local cls = ints(8)
  local took_sum, took_max, took_n, user_sum, bad, total = 0, 0, 0, 0, 0, 0
  put(0, "2026-mm-dd hh:mm:ss ")
  for i = 0, NL - 1 do
    local e = write_line(i)
    local st, tk = extract(e, d_status, 7), extract(e, d_took, 5)
    if st < 0 then
      bad = bad + 1
    else
      local c = floor(st / 100)
      cls[c] = cls[c] + 1
    end
    if tk >= 0 then
      took_sum, took_n, took_max = took_sum + tk, took_n + 1, max(took_max, tk)
    end
    user_sum = user_sum + extract(e, d_user, 5)
    total = total + e + 1
  end
  for c = 0, 7 do fold(cls[c]) end
  for _, v in ipairs({ took_sum, took_max, took_n, user_sum, bad, total }) do fold(v) end
end

-- ---------- (B) UTF-8 ----------
local function cont(b) return band(b, 0xC0) == 0x80 end

local function utf8_valid(d, n)
  local i = 0
  while i < n do
    local b0 = d[i]
    if b0 < 128 then
      i = i + 1
    elseif b0 < 194 then
      return false
    elseif b0 < 224 then
      if i + 1 >= n or not cont(d[i + 1]) then return false end
      i = i + 2
    elseif b0 < 240 then
      if i + 2 >= n or not cont(d[i + 1]) or not cont(d[i + 2]) then return false end
      local cp = (b0 - 224) * 4096 + (d[i + 1] - 128) * 64 + (d[i + 2] - 128)
      if cp < 2048 or (cp >= 55296 and cp <= 57343) then return false end
      i = i + 3
    elseif b0 < 245 then
      if i + 3 >= n or not cont(d[i + 1]) or not cont(d[i + 2]) or not cont(d[i + 3]) then return false end
      local cp = (b0 - 240) * 262144 + (d[i + 1] - 128) * 4096 + (d[i + 2] - 128) * 64 + (d[i + 3] - 128)
      if cp < 65536 or cp > 1114111 then return false end
      i = i + 4
    else
      return false
    end
  end
  return true
end

local function utf8_count(d, n)
  local c = 0
  for i = 0, n - 1 do if not cont(d[i]) then c = c + 1 end end
  return c
end

-- Writes a code point and returns the place after it.
local function encode(cp, o, at)
  if cp < 128 then
    o[at] = cp
    return at + 1
  elseif cp < 2048 then
    o[at] = bor(192, rshift(cp, 6))
  else
    if cp < 65536 then
      o[at] = bor(224, rshift(cp, 12))
    else
      o[at], o[at + 1] = bor(240, rshift(cp, 18)), bor(128, band(rshift(cp, 12), 63))
      at = at + 1
    end
    at = at + 1
    o[at] = bor(128, band(rshift(cp, 6), 63))
  end
  o[at + 1] = bor(128, band(cp, 63))
  return at + 2
end

local function part_b()
  local badb = { [0] = 0x80, 0xC0, 0xC1, 0xF5, 0xFF, 0xE0 }
  local doc = bytes(PERDOC * 4)
  local valid_docs, total_cp = 0, 0
  for d = 0, NDOC - 1 do
    local n = 0
    for _ = 1, PERDOC do
      local cat, r = draw(4), draw(2147483647)
      local cp
      if cat == 0 then cp = r % 128
      elseif cat == 1 then cp = 128 + r % 1920
      elseif cat == 2 then cp = 2048 + r % 53248
      else cp = 65536 + r % 1048576 end
      n = encode(cp, doc, n)
    end
    if d % 5 == 2 then
      local p, b = draw(n), draw(6)
      doc[p] = badb[b]
    end
    local ok = utf8_valid(doc, n) and 1 or 0
    local cnt = ok == 1 and utf8_count(doc, n) or 0
    fold(ok)
    fold(cnt)
    fold(n)
    valid_docs, total_cp = valid_docs + ok, total_cp + cnt
  end
  fold(valid_docs)
  fold(total_cp)
end

-- ---------- (C) SQL-ish ----------
local function part_c()
  local rows = ffi.new("struct { uint8_t dept, age, act; int32_t sal; }[?]", NR)
  for i = 0, NR - 1 do
    rows[i].dept = draw(16)
    rows[i].age = 18 + draw(50)
    rows[i].sal = 30000 + draw(90000)
    rows[i].act = draw(10) ~= 0 and 1 or 0
  end
  local cnt, sum, mx = ints(16), ints(16), ints(16)
  for _ = 1, NQ do
    local age_lo, sal_max, need = 18 + draw(30), 40000 + draw(80000), draw(2)
    ffi.fill(cnt, 64)
    ffi.fill(sum, 64)
    ffi.fill(mx, 64)
    for i = 0, NR - 1 do
      -- Without a jump, as no processor can guess it: all bits set for a row that counts, none for another.
      local g, age, sal = rows[i].dept, rows[i].age, rows[i].sal
      local hit = bnot(arshift(bor(age - age_lo, sal_max - 1 - sal, rows[i].act - need), 31))
      cnt[g] = cnt[g] - hit
      sum[g] = sum[g] + band(sal, hit)
      mx[g] = max(mx[g], band(age, hit))
    end
    for _ = 1, 3 do
      local best = -1
      for g = 0, 15 do
        if cnt[g] >= 5 and (best < 0 or sum[g] > sum[best]) then best = g end
      end
      if best >= 0 then
        fold(best)
        fold(cnt[best])
        fold(sum[best])
        fold(mx[best])
        fold(floor(sum[best] / ((best + 1) * 1000)))
        cnt[best] = 0 -- taken
      else
        fold(999)
      end
    end
  end
end

-- ---------- (D) HM unification ----------
local kind = bytes(NTOT) -- 0 variable, 1 base, 2 compound
local na, nb, parent = ffi.new("uint16_t[?]", NTOT), ffi.new("uint16_t[?]", NTOT), ffi.new("uint16_t[?]", NTOT)
local stk_a, stk_b = ints(NTOT + 2), ints(NTOT + 2)
local unions = 0

local function find(x)
  while parent[x] ~= x do
    local up = parent[parent[x]]
    parent[x] = up
    x = up
  end
  return x
end

local function unify(x, y)
  stk_a[0], stk_b[0] = x, y
  local sp = 1
  while sp > 0 do
    sp = sp - 1
    local rx, ry = find(stk_a[sp]), find(stk_b[sp])
    if rx ~= ry then
      local kx, ky = kind[rx], kind[ry]
      if kx == 0 then
        parent[rx] = ry
      elseif ky == 0 then
        parent[ry] = rx
      elseif kx ~= ky or (kx == 1 and na[rx] ~= na[ry]) then
        return false
      else
        parent[ry] = rx
        if kx == 2 then
          stk_a[sp], stk_b[sp] = na[rx], na[ry]
          stk_a[sp + 1], stk_b[sp + 1] = nb[rx], nb[ry]
          sp = sp + 2
        end
      end
      unions = unions + 1
    end
  end
  return true
end

local function part_d()
  for i = 0, NTOT - 1 do parent[i] = i end
  for c = 0, 3 do kind[NVARS + c], na[NVARS + c] = 1, c end
  for i = NVARS + 4, NTOT - 1 do
    kind[i], na[i], nb[i] = 2, draw(i), draw(i)
  end
  local fails = 0
  for _ = 1, NCON do
    local x = draw(draw(2) == 0 and NVARS or NTOT)
    if not unify(x, draw(NTOT)) then fails = fails + 1 end
  end
  fold(fails)
  fold(unions)
  local classes = 0
  for i = 0, NTOT - 1 do
    local r = find(i)
    if r == i then classes = classes + 1 end
    fold(r * 3 + kind[r])
  end
  fold(classes)
end

part_a()
part_b()
part_c()
part_d()
print(string.format("CHECKSUM=%d", cs))
