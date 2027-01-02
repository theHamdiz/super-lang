# 18_stdlib_core_algorithms — one checksum from four std-style kernels:
# (A) field extraction with a KMP automaton over 3000 generated log lines,
# (B) strict UTF-8 validation/counting over 60 documents (some corrupted),
# (C) SQL-ish filter / group-by / order-by-limit over 6000 rows x 24 queries,
# (D) HM-style type unification (union-find, iterative) over 8504 type nodes. (Julia 1.13)
# Run: julia -O3 --check-bounds=no algo.jl

const MOD = 1_000_000_007
const NL = 3000
const NDOC = 60
const PERDOC = 200
const NR = 6000
const NQ = 24
const NVARS = 2500
const NCOMP = 6000
const NCON = 5000
const NTOT = NVARS + 4 + NCOMP

const P = 0x7fffffff

mutable struct Ctx
    rng::UInt32
    cs::Int
end
# The next number below m. The product modulo 2^31 - 1: the bits above the 31st count once more from below.
@inline function draw!(c::Ctx, m::Integer)
    x = UInt64(c.rng) * 0x0000bc8f
    r = (x % UInt32 & P) + (x >> 31) % UInt32
    c.rng = min(r, r - P)
    return Int(c.rng % (m % UInt32))
end
@inline fold!(c::Ctx, v) = (c.cs = (c.cs * 131 + v) % MOD)

# ---------- (A) log extraction ----------
# The KMP automaton: one column per state (0-based), one row per byte
function build_dfa(needle::String)
    n = ncodeunits(needle)
    dfa = zeros(UInt8, 256, n)
    x = 0
    for j in 1:n
        b = codeunit(needle, j) + 1
        if j > 1
            for c in 1:256
                dfa[c, j] = dfa[c, x+1]
            end
            x = Int(dfa[b, x+1])
        end
        dfa[b, j] = j
    end
    return dfa
end

# The number after the first needle that digits follow in line[1:e], or -1
function extract(line::Vector{UInt8}, e::Int, dfa::Matrix{UInt8})
    st, i = 0, 1
    @inbounds while i <= e
        st = Int(dfa[line[i]+1, st+1])
        i += 1
        if st == size(dfa, 2)
            v, start = 0, i
            while i <= e && 0x30 <= line[i] <= 0x39
                v = v * 10 + line[i] - 48
                i += 1
            end
            i > start && return v
            st = 0
        end
    end
    return -1
end

# These write to the line after `at` bytes and return the new end.
@inline function put!(line::Vector{UInt8}, at::Int, s::String)
    GC.@preserve line s unsafe_copyto!(pointer(line, at + 1), pointer(s), ncodeunits(s))
    return at + ncodeunits(s)
end
@inline function put_two!(line::Vector{UInt8}, at::Int, v::Int)
    @inbounds line[at+1], line[at+2] = 48 + v ÷ 10, 48 + v % 10
    return at + 2
end
@inline function put_int!(line::Vector{UInt8}, at::Int, v::Int)
    stop = at + 1 + (v > 9) + (v > 99) + (v > 999) + (v > 9999)
    @inbounds for i in stop:-1:at+1
        line[i] = 48 + v % 10
        v = v ÷ 10
    end
    return stop
end

const LEVELS = ("INFO", "WARN", "ERROR", "DEBUG")
const CODES = [200, 201, 204, 301, 400, 401, 404, 500, 503]

# Writes the log line i and returns its length.
function write_line!(line::Vector{UInt8}, c::Ctx, i::Int)
    put_two!(line, 5, 1 + draw!(c, 12))
    put_two!(line, 8, 1 + draw!(c, 28))
    put_two!(line, 11, draw!(c, 24))
    put_two!(line, 14, draw!(c, 60))
    put_two!(line, 17, draw!(c, 60))
    e = put!(line, 20, LEVELS[draw!(c, 4)+1])
    e = put_two!(line, put!(line, e, " svc-"), draw!(c, 100))
    e = put!(line, put_int!(line, put!(line, e, " user="), draw!(c, 100000)), " status=")
    code, ms = CODES[draw!(c, 9)+1], draw!(c, 3000)
    e = i % 13 == 5 ? put!(line, e, "abc") : put_int!(line, e, code)
    i % 17 == 3 && return e
    return put!(line, put_int!(line, put!(line, e, " took="), ms), "ms")
end

function part_a!(c::Ctx)
    d_status, d_took, d_user = build_dfa("status="), build_dfa("took="), build_dfa("user=")
    cls = zeros(Int, 8)
    took_sum = took_max = took_n = user_sum = bad = total = 0
    line = zeros(UInt8, 160)
    put!(line, 0, "2026-mm-dd hh:mm:ss ")
    for i in 0:NL-1
        e = write_line!(line, c, i)
        st, tk, us = extract(line, e, d_status), extract(line, e, d_took), extract(line, e, d_user)
        if st < 0
            bad += 1
        else
            cls[st÷100+1] += 1
        end
        if tk >= 0
            took_sum += tk
            took_n += 1
            took_max = max(took_max, tk)
        end
        user_sum += us
        total += e + 1
    end
    for v in cls
        fold!(c, v)
    end
    for v in (took_sum, took_max, took_n, user_sum, bad, total)
        fold!(c, v)
    end
end

# ---------- (B) UTF-8 ----------
# The number of code points in the n bytes after d[3], or -1 if they are not strict UTF-8. Every byte is judged by
# itself and the three before it, so many are checked at once; needs 3 zeros before the text and 3 after it.
function utf8_count(d::Vector{UInt8}, n::Int)
    bad, count = false, 0
    @inbounds @simd for i in 4:n+6
        b, before = d[i], d[i-1]
        cont = (b & 0xc0) == 0x80
        due = (before >= 0xc0) | (d[i-2] >= 0xe0) | (d[i-3] >= 0xf0)
        bad |= (cont != due) | (b == 0xc0) | (b == 0xc1) | (b >= 0xf5)
        bad |= ((before == 0xe0) & (b < 0xa0)) | ((before == 0xed) & (b >= 0xa0))   # too long; surrogates
        bad |= ((before == 0xf0) & (b < 0x90)) | ((before == 0xf4) & (b >= 0x90))   # too long; too large
        count += !cont
    end
    return bad ? -1 : count - 3
end

# Writes a code point after `at` bytes and returns the new end.
@inline function encode!(o::Vector{UInt8}, at::Int, cp::Int)
    tail(shift) = (0x80 | (cp >> shift & 0x3f)) % UInt8
    @inbounds if cp < 0x80
        o[at+1] = cp
        return at + 1
    elseif cp < 0x800
        o[at+1], o[at+2] = 0xc0 | cp >> 6, tail(0)
        return at + 2
    elseif cp < 0x10000
        o[at+1], o[at+2], o[at+3] = 0xe0 | cp >> 12, tail(6), tail(0)
        return at + 3
    else
        o[at+1], o[at+2], o[at+3], o[at+4] = 0xf0 | cp >> 18, tail(12), tail(6), tail(0)
        return at + 4
    end
end

function part_b!(c::Ctx)
    badb = (0x80, 0xC0, 0xC1, 0xF5, 0xFF, 0xE0)
    lows, spans = [0, 128, 2048, 65536], [128, 1920, 53248, 1048576]
    doc = zeros(UInt8, 3 + PERDOC * 4 + 3)
    valid_docs = total_cp = 0
    for d in 0:NDOC-1
        e = 3
        for _ in 1:PERDOC
            cat = draw!(c, 4) + 1
            e = encode!(doc, e, lows[cat] + draw!(c, P) % spans[cat])
        end
        doc[e+1] = doc[e+2] = doc[e+3] = 0
        n = e - 3
        if d % 5 == 2
            p = draw!(c, n)
            doc[p+4] = badb[draw!(c, 6)+1]
        end
        cnt = utf8_count(doc, n)
        ok = cnt >= 0
        cnt = max(cnt, 0)
        fold!(c, ok)
        fold!(c, cnt)
        fold!(c, n)
        valid_docs += ok
        total_cp += cnt
    end
    fold!(c, valid_docs)
    fold!(c, total_cp)
end

# ---------- (C) SQL-ish ----------
function part_c!(c::Ctx)
    dept, age, sal, act = zeros(Int32, NR), zeros(Int32, NR), zeros(Int32, NR), zeros(Int32, NR)
    for i in 1:NR
        dept[i] = draw!(c, 16) + 1
        age[i] = 18 + draw!(c, 50)
        sal[i] = 30000 + draw!(c, 90000)
        act[i] = draw!(c, 10) != 0
    end
    age_lo, sal_max, need = zeros(Int32, NQ), zeros(Int32, NQ), zeros(Int32, NQ)
    for q in 1:NQ
        age_lo[q], sal_max[q], need[q] = 18 + draw!(c, 30), 40000 + draw!(c, 80000), draw!(c, 2)
    end
    # One pass over the rows answers all queries side by side.
    cnt, sum, mx = zeros(Int32, NQ, 16), zeros(Int32, NQ, 16), zeros(Int32, NQ, 16)
    @inbounds for i in 1:NR
        g, a, s, on = dept[i], age[i], sal[i], act[i]
        @simd ivdep for q in 1:NQ
            hit = (a >= age_lo[q]) & (s < sal_max[q]) & (on >= need[q])
            cnt[q, g] += hit
            sum[q, g] += ifelse(hit, s, Int32(0))
            mx[q, g] = max(mx[q, g], ifelse(hit, a, Int32(0)))
        end
    end
    for q in 1:NQ, _ in 1:3
        best = 0
        for g in 1:16
            if cnt[q, g] >= 5 && (best == 0 || sum[q, g] > sum[q, best])
                best = g
            end
        end
        if best > 0
            fold!(c, best - 1)
            fold!(c, cnt[q, best])
            fold!(c, sum[q, best])
            fold!(c, mx[q, best])
            fold!(c, sum[q, best] ÷ (best * 1000))
            cnt[q, best] = 0   # taken
        else
            fold!(c, 999)
        end
    end
end

# ---------- (D) HM unification ----------
# Nodes are numbered from 0; arrays are indexed by the number + 1.
mutable struct Types
    const kind::Vector{UInt8}    # 0 variable, 1 base, 2 compound
    const args::Vector{NTuple{2,Int32}}
    const parent::Vector{Int32}
    const stack::Vector{NTuple{2,Int32}}
    unions::Int
end

function find!(parent::Vector{Int32}, x::Integer)
    @inbounds while (up = parent[x+1]) != x
        next = parent[up+1]
        parent[x+1] = next
        x = next
    end
    return Int32(x)
end

function unify!(t::Types, x::Integer, y::Integer)
    t.stack[1] = (x, y)
    sp = 1
    @inbounds while sp > 0
        x, y = t.stack[sp]
        sp -= 1
        x, y = find!(t.parent, x), find!(t.parent, y)
        x == y && continue
        kx, ky = t.kind[x+1], t.kind[y+1]
        if kx == 0
            t.parent[x+1] = y
        elseif ky == 0
            t.parent[y+1] = x
        elseif kx != ky || (kx == 1 && t.args[x+1] != t.args[y+1])
            return false
        else
            t.parent[y+1] = x
            if kx == 2
                (xa, xb), (ya, yb) = t.args[x+1], t.args[y+1]
                t.stack[sp+1], t.stack[sp+2] = (xa, ya), (xb, yb)
                sp += 2
            end
        end
        t.unions += 1
    end
    return true
end

function part_d!(c::Ctx)
    pairs(n) = Vector{NTuple{2,Int32}}(undef, n)
    t = Types(zeros(UInt8, NTOT), pairs(NTOT), collect(Int32, 0:NTOT-1), pairs(NTOT + 2), 0)
    for k in 0:3
        t.kind[NVARS+k+1], t.args[NVARS+k+1] = 1, (k, 0)
    end
    for i in NVARS+4:NTOT-1
        t.kind[i+1], t.args[i+1] = 2, (draw!(c, i), draw!(c, i))
    end
    fails = 0
    for _ in 1:NCON
        x = draw!(c, draw!(c, 2) == 0 ? NVARS : NTOT)
        fails += !unify!(t, x, draw!(c, NTOT))
    end
    fold!(c, fails)
    fold!(c, t.unions)
    classes = 0
    for i in 0:NTOT-1
        r = find!(t.parent, i)
        classes += r == i
        fold!(c, r * 3 + t.kind[r+1])
    end
    fold!(c, classes)
end

function compute()
    c = Ctx(18018, 0)
    part_a!(c)
    part_b!(c)
    part_c!(c)
    part_d!(c)
    return c.cs
end

function main()
    t0 = time_ns()
    cs = compute()
    elapsed = (time_ns() - t0) / 1e9
    println("CHECKSUM=", cs)
    println("ELAPSED_S=", elapsed)
end

if abspath(PROGRAM_FILE) == @__FILE__
    # Default 2 warmups so timed ELAPSED_S reflects steady-state, not first-compile.
    warm = parse(Int, get(ENV, "JULIA_BENCH_WARM", "2"))
    for _ in 1:warm
        compute()
    end
    main()
end
