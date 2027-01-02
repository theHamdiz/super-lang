# 20_end_to_end_lakehouse_service - in-process pipeline:
# ingest JSONL customers + CSV order batches -> filter/join/group -> fixed-point GD linear fit on the
# per-product aggregates -> serve HTTP-like request bytes (bearer-token check via SHA-256, Merkle root of
# the group table in every response) -> checksum of response bytes. (Julia, with its OpenSSL and zlib)
# Run: julia -O3 --check-bounds=no algo.jl
using OpenSSL_jll: libcrypto
using Zlib_jll: libz

const MOD = 1_000_000_007
const NCUST, NPROD, NREG, NTIER = 500, 50, 8, 4
const NGRP = NREG * NTIER
const BATCHES, ROWS_PB, NREQ, NCLIENT, ITERS = 6, 4000, 3000, 8, 400
const LANES = 32   # random numbers drawn side by side

# a * b modulo P = 2^31 - 1: the bits above the 31st count once more from below
const P = 0x7fffffff
@inline function mulmod(a::UInt32, b::UInt32)
    x = UInt64(a) * b
    r = (x % UInt32 & P) + (x >> 31) % UInt32
    return min(r, r - P)
end

mutable struct Lcg
    const state::Vector{UInt32}   # the next LANES numbers
    const jump::UInt32            # the factor that leads to those after them
    drawn::Int
end
function Lcg(s::UInt32)
    state, jump = Vector{UInt32}(undef, LANES), 0x00000001
    for l in 1:LANES
        state[l] = s = mulmod(s, UInt32(48271))
        jump = mulmod(jump, UInt32(48271))
    end
    return Lcg(state, jump, 0)
end
@inline function draw!(g::Lcg, m::Int)
    if g.drawn == LANES
        @inbounds @simd ivdep for l in 1:LANES
            g.state[l] = mulmod(g.state[l], g.jump)
        end
        g.drawn = 0
    end
    g.drawn += 1
    return Int(@inbounds(g.state[g.drawn]) % UInt32(m))
end

# Text as bytes: written behind the first n, read behind the first p. Numbers are written and read
# 8 digits at a time, so there are 8 bytes to spare.
mutable struct Text
    const b::Vector{UInt8}
    n::Int
    p::Int
end
Text(size::Int) = Text(zeros(UInt8, size + 8), 0, 0)

@inline function put!(t::Text, s::Union{String,Vector{UInt8}}, n::Int = sizeof(s))
    GC.@preserve s t unsafe_copyto!(pointer(t.b, t.n + 1), pointer(s), n)
    t.n += n
end
@inline function put!(t::Text, v::Int)
    stop = 1 << 56   # where the count of leading zeros, which are left out, stops at the latest
    if v >= 10^8
        put!(t, v ÷ 10^8)
        v %= 10^8
        stop = 1
    end
    x = v ÷ 10^4 | (v % 10^4) << 32   # two halves, then four pairs, then eight digits
    q = ((x * 10486) >> 20) & 0x7f0000007f
    x = q | (x - q * 100) << 16
    q = ((x * 103) >> 10) & 0x000f000f000f000f
    x = q | (x - q * 10) << 8
    zeros = trailing_zeros(x | stop) >> 3
    GC.@preserve t unsafe_store!(Ptr{Int}(pointer(t.b, t.n + 1)), (x | 0x3030303030303030) >> 8zeros)
    t.n += 8 - zeros
end
@inline put!(t::Text, c::Char) = @inbounds t.b[t.n+=1] = c % UInt8
@inline puts!(t::Text, x, more...) = (put!(t, x); puts!(t, more...))
puts!(t::Text) = nothing

# The number of up to 8 digits at the place, which goes on behind it; -1 when there are none.
@inline function scan!(t::Text)
    x = GC.@preserve t unsafe_load(Ptr{UInt64}(pointer(t.b, t.p + 1))) ⊻ 0x3030303030303030
    # Only a digit leaves the upper half of its byte empty, also with 6 more.
    digits = trailing_zeros((x | (x + 0x0606060606060606)) & 0xf0f0f0f0f0f0f0f0) >> 3
    digits == 0 && return -1
    t.p += digits
    x <<= 64 - 8digits
    x = (x * 10 + (x >> 8)) & 0x00ff00ff00ff00ff   # pairs, then halves, then all of it
    x = (x * 100 + (x >> 16)) & 0x0000ffff0000ffff
    return ((x * 10000 + (x >> 32)) & 0xffffffff) % Int
end
@inline function next!(t::Text)
    while !(0x30 <= @inbounds(t.b[t.p+1]) <= 0x39)
        t.p += 1
    end
    return scan!(t)
end
@inline function field!(t::Text)
    v = scan!(t)
    t.p += 1
    return v
end

@inline function holds(t::Text, s, at::Int)
    n = sizeof(s)
    at + n <= t.n || return false
    GC.@preserve t s begin
        return 0 == @ccall memcmp(pointer(t.b, at + 1)::Ptr{UInt8}, pointer(s)::Ptr{UInt8}, n::Csize_t)::Cint
    end
end
# How many bytes stand before the first s behind the place, or -1
function find(t::Text, s::String)
    first = codeunit(s, 1)
    for at in t.p:t.n-1
        @inbounds t.b[at+1] == first && holds(t, s, at) && return at
    end
    return -1
end

function ingest_customers(g::Lcg)
    text = Text(NCUST * 48)
    for i in 0:NCUST-1
        puts!(text, "{\"id\":", i * 7919 % NCUST, ",\"region\":", draw!(g, NREG), ",\"tier\":", draw!(g, NTIER), "}\n")
    end
    region_of, tier_of = zeros(Int, NCUST), zeros(Int, NCUST)
    count = 0
    while text.p < text.n
        cust = next!(text)
        region_of[cust+1] = next!(text)
        tier_of[cust+1] = next!(text)
        count += 1
        text.p += 2
    end
    return count, region_of, tier_of
end

struct Sums
    grp::Matrix{Int}    # count, quantity, revenue of every region and tier
    prod::Matrix{Int}   # count, revenue, price of every product
    reg_prod::Matrix{Int}
end

function write_orders!(text::Text, g::Lcg, first::Int)
    text.n = text.p = 0
    put!(text, "order_id,cust_id,product,qty,price_cents\n")
    for oid in first:first+ROWS_PB-1
        nf, c, p, q = draw!(g, 100), draw!(g, NCUST), draw!(g, NPROD), draw!(g, 9)
        price = 100 + p * 37 + draw!(g, 200)
        puts!(text, oid, ',')
        nf != 0 && put!(text, c)
        puts!(text, ',', p, ',', q, ',', price, '\n')
    end
end

# Filters, joins and groups the orders; returns how many there are, without customer, without quantity, valid.
function read_orders!(s::Sums, text::Text, region_of::Vector{Int}, tier_of::Vector{Int})
    rows = null_cust = bad_qty = valid = 0
    while @inbounds text.b[text.p+=1] != UInt8('\n')
    end
    @inbounds while text.p < text.n
        field!(text)
        cust, p, qty, price = field!(text), field!(text) + 1, field!(text), field!(text)
        rows += 1
        if cust < 0
            null_cust += 1
        elseif qty <= 0
            bad_qty += 1
        else
            valid += 1
            rev, region = qty * price, region_of[cust+1]
            g = region * NTIER + tier_of[cust+1] + 1
            s.grp[1, g] += 1
            s.grp[2, g] += qty
            s.grp[3, g] += rev
            s.prod[1, p] += 1
            s.prod[2, p] += rev
            s.prod[3, p] += price
            s.reg_prod[p, region+1] += rev
        end
    end
    return rows, null_cust, bad_qty, valid
end

@inline predict(w::Int, bias::Int, x::Int) = w * x ÷ 65536 + bias

# y = w*x + b (w in Q16) by gradient descent; returns w, b and the loss.
function fit(xs::Vector{Int}, ys::Vector{Int})
    w = bias = loss = 0
    n = length(xs)
    for _ in 1:ITERS
        gw = gb = 0
        @inbounds @simd for i in 1:n
            err = predict(w, bias, xs[i]) - ys[i]
            gw += err * xs[i]
            gb += err
        end
        w -= gw * 65536 ÷ (n * 8000)
        bias -= gb ÷ (n * 4)
    end
    for i in 1:n
        loss += (predict(w, bias, xs[i]) - ys[i])^2
    end
    return w, bias, loss
end

sha256!(out::Ptr{UInt8}, message::Ptr{UInt8}, n::Int) =
    @ccall libcrypto.SHA256(message::Ptr{UInt8}, n::Csize_t, out::Ptr{UInt8})::Ptr{UInt8}

# The Merkle root over the region x tier group table is the first 32 bytes.
function merkle_root(grp::Matrix{Int})
    level = Vector{UInt8}(undef, 32 * NGRP)
    GC.@preserve level begin
        at = pointer(level)
        for g in 0:NGRP-1
            for (k, v) in enumerate((g, grp[1, g+1], grp[2, g+1], grp[3, g+1]))
                unsafe_store!(Ptr{Int}(at + 32g), hton(v), k)
            end
            sha256!(at + 32g, at + 32g, 32)
        end
        n = NGRP ÷ 2
        while n >= 1
            for i in 0:n-1
                sha256!(at + 32i, at + 64i, 64)
            end
            n ÷= 2
        end
    end
    return level
end

hex(d::Vector{UInt8}, n::Int) = UInt8[codeunit("0123456789abcdef", (d[i÷2+1]>>(4-i%2*4)&0xf)+1) for i in 0:2n-1]

function token(k::Int)
    key, digest = Vector{UInt8}("key-0"), Vector{UInt8}(undef, 32)
    key[5] += k % UInt8
    GC.@preserve key digest sha256!(pointer(digest), pointer(key), 5)
    return hex(digest, 8)
end

function write_request!(req::Text, g::Lcg, tokens::Vector{Vector{UInt8}})
    k, p, region, bad, at = draw!(g, NCLIENT), draw!(g, 60), draw!(g, NREG), draw!(g, 100), draw!(g, 16)
    req.n = 0
    puts!(req, "GET /v1/product/", p, "?region=", region, " HTTP/1.1\r\nHost: lake\r\nX-Client: ", k)
    puts!(req, "\r\nAuthorization: Bearer ", tokens[k+1], "\r\n\r\n")
    if bad < 8
        req.b[req.n-19+at] = UInt8('z')
    end
end

# Reads the request and writes the body of the answer; returns the status.
function handle!(body::Text, req::Text, tokens, s::Sums, forecast::Vector{Int}, root_hex::Vector{UInt8})
    body.n = 0
    if holds(req, "GET /v1/product/", 0)
        req.p = 16
        p = scan!(req)
        req.p += 8
        region = scan!(req)
        client, bearer = find(req, "X-Client: "), find(req, "Bearer ")
        if client >= 0 && bearer >= 0
            req.p = client + 10
            k = scan!(req)
            if !(0 <= k < NCLIENT && holds(req, tokens[k+1], bearer + 7))
                put!(body, "{\"error\":\"unauthorized\"}")
                return 401
            elseif !(0 <= p < NPROD && 0 <= region < NREG && s.prod[1, p+1] > 0)
                put!(body, "{\"error\":\"not found\"}")
                return 404
            end
            puts!(body, "{\"product\":", p, ",\"region\":", region, ",\"orders\":", s.prod[1, p+1])
            puts!(body, ",\"revenue\":", s.prod[2, p+1], ",\"region_revenue\":", s.reg_prod[p+1, region+1])
            puts!(body, ",\"forecast\":", forecast[p+1], ",\"root\":\"", root_hex, "\"}")
            return 200
        end
    end
    put!(body, "{\"error\":\"bad request\"}")
    return 400
end

fold(cs::Int, v) = (cs * 131 + v) % MOD

function compute()
    g = Lcg(UInt32(20020))
    ncust, region_of, tier_of = ingest_customers(g)
    s = Sums(zeros(Int, 3, NGRP), zeros(Int, 3, NPROD), zeros(Int, NPROD, NREG))
    rows = null_cust = bad_qty = valid = 0
    orders = Text(ROWS_PB * 32)
    for batch in 0:BATCHES-1
        write_orders!(orders, g, batch * ROWS_PB)
        r, c, q, v = read_orders!(s, orders, region_of, tier_of)
        rows += r
        null_cust += c
        bad_qty += q
        valid += v
    end

    mean(sum, p) = s.prod[1, p] > 0 ? s.prod[sum, p] ÷ s.prod[1, p] ÷ 16 : 0
    sold = Int[p for p in 1:NPROD if s.prod[1, p] > 0]
    w, bias, loss = fit(Int[mean(3, p) for p in sold], Int[mean(2, p) for p in sold])
    forecast = Int[max(predict(w, bias, mean(3, p)), 0) * 16 for p in 1:NPROD]
    root = merkle_root(s.grp)
    root_hex = hex(root, 32)
    tokens = Vector{UInt8}[token(k) for k in 0:NCLIENT-1]

    ok200 = un401 = nf404 = total_bytes = resp_cs = 0
    req, body, resp = Text(256), Text(256), Text(512)
    for _ in 1:NREQ
        write_request!(req, g, tokens)
        status = handle!(body, req, tokens, s, forecast, root_hex)
        resp.n = 0
        if status == 200
            ok200 += 1
            put!(resp, "HTTP/1.1 200 OK")
        elseif status == 401
            un401 += 1
            put!(resp, "HTTP/1.1 401 Unauthorized")
        elseif status == 404
            nf404 += 1
            put!(resp, "HTTP/1.1 404 Not Found")
        else
            put!(resp, "HTTP/1.1 400 Bad Request")
        end
        puts!(resp, "\r\nContent-Length: ", body.n, "\r\n\r\n")
        put!(resp, body.b, body.n)
        total_bytes += resp.n
        crc = @ccall libz.crc32(0::Culong, resp.b::Ptr{UInt8}, resp.n::Cuint)::Culong
        resp_cs = (resp_cs * 131 + Int(crc)) % MOD
    end

    cs = 0
    for v in (ncust, rows, null_cust, bad_qty, valid)
        cs = fold(cs, v)
    end
    for v in s.grp
        cs = fold(cs, v)
    end
    for p in 1:NPROD
        cs = fold(fold(cs, s.prod[1, p]), s.prod[2, p])
    end
    for v in (w, bias, loss)
        cs = fold(cs, v)
    end
    for i in 1:32
        cs = fold(cs, Int(root[i]))
    end
    for v in (ok200, un401, nf404, total_bytes, resp_cs)
        cs = fold(cs, v)
    end
    return cs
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
