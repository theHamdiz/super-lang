# 14_http_router_throughput - 30k simulated HTTP requests: parse bytes, radix route match,
# HMAC-SHA256 bearer-token check, JSON body validation, status-code checksum (Julia, with its OpenSSL)
# Run: julia -O3 --check-bounds=no algo.jl
using OpenSSL_jll: libcrypto

const NREQ = 30000
const NOW = 1700000000
const HEXC = Tuple(codeunits("0123456789abcdef"))
const AUTH = (false, true, true, true, true, true, true, true, false, false, true)

mutable struct Rng
    s::Int
end

@inline function draw!(r::Rng, m::Int)::Int
    r.s = (r.s * 1103515245 + 12345) & 0x7fffffff
    return (r.s >> 8) % m
end

# HMAC-SHA256. The states of the inner and the outer hash after the padded key are kept;
# a message goes on from a copy of them.
struct Mac
    inner::Vector{UInt8}
    outer::Vector{UInt8}
    state::Vector{UInt8}
    digest::Vector{UInt8}
end

const STATE_SIZE = 112   # sizeof(SHA256_CTX)
update!(state, data::Ptr{UInt8}, n::Int) =
    @ccall libcrypto.SHA256_Update(state::Ptr{UInt8}, data::Ptr{UInt8}, n::Csize_t)::Cint
final!(digest, state) = @ccall libcrypto.SHA256_Final(digest::Ptr{UInt8}, state::Ptr{UInt8})::Cint

function keyed(pad::UInt8)
    state = zeros(UInt8, STATE_SIZE)
    @ccall libcrypto.SHA256_Init(state::Ptr{UInt8})::Cint
    block = UInt8[(i < 32 ? (i * 37 + 11) % 256 : 0) ⊻ pad for i in 0:63]
    GC.@preserve block update!(state, pointer(block), 64)
    return state
end
Mac() = Mac(keyed(0x36), keyed(0x5c), zeros(UInt8, STATE_SIZE), zeros(UInt8, 32))

# The first four bytes of the code for the `n` bytes at `p` (0-based), as a number.
function hmac!(m::Mac, b::Vector{UInt8}, p::Int, n::Int)::UInt32
    GC.@preserve b m begin
        copyto!(m.state, m.inner)
        update!(m.state, pointer(b, p + 1), n)
        final!(m.digest, m.state)
        copyto!(m.state, m.outer)
        update!(m.state, pointer(m.digest), 32)
        final!(m.digest, m.state)
        return ntoh(unsafe_load(Ptr{UInt32}(pointer(m.digest))))
    end
end

# Text as bytes, one after the other.
mutable struct Writer
    const b::Vector{UInt8}
    n::Int
end
Writer(size::Int) = Writer(Vector{UInt8}(undef, size), 0)

@inline function put!(w::Writer, s::String)
    n = ncodeunits(s)
    GC.@preserve s w unsafe_copyto!(pointer(w.b, w.n + 1), pointer(s), n)
    w.n += n
end
@inline function put!(w::Writer, o::Writer)
    copyto!(w.b, w.n + 1, o.b, 1, o.n)
    w.n += o.n
end
@inline function put!(w::Writer, v::Int)
    n = ndigits(v)
    @inbounds for i in w.n+n:-1:w.n+1
        v, d = divrem(v, 10)
        w.b[i] = 0x30 + d % UInt8
    end
    w.n += n
end
@inline put!(w::Writer, x, y, more...) = (put!(w, x); put!(w, y, more...))

function chars!(w::Writer, r::Rng, cnt::Int)
    for _ in 1:cnt
        w.b[w.n += 1] = 0x61 + draw!(r, 26) % UInt8
    end
end

function id!(w::Writer, r::Rng)
    bad = draw!(r, 50)
    id = 1 + draw!(r, 99999)
    bad == 0 ? put!(w, "abc") : put!(w, id)
end

function hex!(w::Writer, v::UInt32)
    for shift in 28:-4:0
        w.b[w.n += 1] = HEXC[(v>>shift&0xf)+1]
    end
end

struct Request
    wire::Writer
    body::Writer
    name::Writer
    pass::Writer
end

function order_body!(q::Request, r::Rng, v::Int, sp::String)
    user = 1 + draw!(r, 9999)
    qty = 1 + draw!(r, 100)
    v == 0 && (qty = 0)
    v == 3 && (user = 10000)
    put!(q.body, "{\"user\":", sp, user, ",", sp, "\"qty\":", sp, qty)
    q.name.n = 0
    chars!(q.name, r, 4)
    v != 1 && put!(q.body, ",", sp, "\"sku\":", sp, "\"", q.name, "\"")
    v != 2 && put!(q.body, "}")
end

function update_body!(q::Request, r::Rng, v::Int, sp::String)
    qty = 1 + draw!(r, 100)
    nl = 3 + draw!(r, 5)
    v == 0 && (qty = 101)
    put!(q.body, "{")
    v != 1 && put!(q.body, "\"qty\":", sp, qty, ",", sp)
    put!(q.body, "\"note\":", sp, "\"")
    chars!(q.body, r, nl)
    put!(q.body, v == 2 ? "\"" : "\"}")
end

function login_body!(q::Request, r::Rng, v::Int, sp::String)
    q.name.n = 0
    chars!(q.name, r, 4 + draw!(r, 6))
    q.pass.n = 0
    chars!(q.pass, r, 6 + draw!(r, 7))
    v == 0 && (q.pass.n = 0)
    put!(q.body, "{")
    v != 1 && put!(q.body, "\"user\":", sp, "\"", q.name, "\",", sp)
    put!(q.body, "\"pass\":", sp, "\"", q.pass, v == 2 ? "\"}x" : "\"}")
end

function build_request!(r::Rng, q::Request, m::Mac)
    wire = q.wire
    wire.n = 0
    q.body.n = 0
    a = draw!(r, 100)
    if a < 5
        put!(wire, "GET /health")
    elseif a < 15
        put!(wire, "GET /users")
    elseif a < 35
        put!(wire, "GET /users/")
        id!(wire, r)
    elseif a < 45
        put!(wire, "GET /users/")
        id!(wire, r)
        put!(wire, "/orders")
    elseif a < 55
        put!(wire, "POST /orders")
    elseif a < 65
        put!(wire, "GET /orders/")
        id!(wire, r)
    elseif a < 70
        put!(wire, "PUT /orders/")
        id!(wire, r)
    elseif a < 75
        put!(wire, "DELETE /orders/")
        id!(wire, r)
    elseif a < 85
        put!(wire, "GET /static/a", draw!(r, 10), "/f", draw!(r, 100), ".js")
    elseif a < 90
        put!(wire, "POST /auth/login")
    elseif a < 95
        put!(wire, "GET /v1/items/")
        id!(wire, r)
        put!(wire, "/tags/t", draw!(r, 50))
    elseif a < 98
        put!(wire, "GET /nope/")
        id!(wire, r)
    else
        put!(wire, "DELETE /users")
    end
    put!(wire, " HTTP/1.1\r\nHost: api.local\r\n")

    t = draw!(r, 20)
    uid = 1 + draw!(r, 9999)
    ex = draw!(r, 1000)
    if t >= 2
        put!(wire, "Authorization: Bearer ")
        claims = wire.n
        put!(wire, uid, ".", t == 4 ? NOW - 1 - ex : NOW + 1000 + ex)
        mac = hmac!(m, wire.b, claims, wire.n - claims)
        put!(wire, ".")
        hex!(wire, t < 4 ? mac ⊻ 0x01000000 : mac)
        put!(wire, "\r\n")
    end
    if 45 <= a < 55 || 65 <= a < 70 || 85 <= a < 90
        v = draw!(r, 10)
        sp = draw!(r, 2) == 1 ? " " : ""
        a < 55 ? order_body!(q, r, v, sp) : a < 70 ? update_body!(q, r, v, sp) : login_body!(q, r, v, sp)
        put!(wire, "Content-Length: ", q.body.n, "\r\n")
    end
    put!(wire, "\r\n", q.body)
    return nothing
end

# ---- radix router ----
mutable struct Node
    const kind::Int
    const lit::String
    first::Int
    const next::Int
    const h::Vector{Int}
end

function add_route!(nodes::Vector{Node}, tpl::String, method::Int, rid::Int)
    cur = 0
    for seg in split(tpl[2:end], '/')
        kind = seg[1] == ':' ? 1 : seg[1] == '*' ? 2 : 0
        lit = kind == 0 ? String(seg) : ""
        found = -1
        c = nodes[cur + 1].first
        while c >= 0 && found < 0
            nd = nodes[c + 1]
            if nd.kind == kind && (kind != 0 || nd.lit == lit)
                found = c
            end
            c = nd.next
        end
        if found < 0
            push!(nodes, Node(kind, lit, -1, nodes[cur + 1].first, [-1, -1, -1, -1]))
            found = length(nodes) - 1
            nodes[cur + 1].first = found
        end
        cur = found
    end
    nodes[cur + 1].h[method + 1] = rid
end

const Buf = Vector{UInt8}
# 0-based byte access on 1-based vectors
@inline at(b::Buf, i::Int) = @inbounds b[i + 1]

function parse_digits(b::Buf, p::Int, e::Int)::Int
    (e <= p || e - p > 10) && return -1
    v = 0
    for i in p:(e - 1)
        c = at(b, i)
        (c < 0x30 || c > 0x39) && return -1
        v = v * 10 + (c - 0x30)
    end
    return v
end

# Whether the text `s` stands at `p`, before `e`.
@inline function starts_at(b::Buf, p::Int, e::Int, s::String)::Bool
    n = ncodeunits(s)
    p + n > e && return false
    for i in 1:n
        at(b, p + i - 1) != codeunit(s, i) && return false
    end
    return true
end

# The user of a token `uid.exp.signature`, or -1 when it is wrong or too old.
function verify_token(m::Mac, b::Buf, off::Int, e::Int)::Int
    d1, d2 = -1, -1
    for i in off:(e - 1)
        if at(b, i) == 0x2e
            if d1 < 0
                d1 = i
            elseif d2 < 0
                d2 = i
            else
                return -1
            end
        end
    end
    (d1 < 0 || d2 < 0 || e - d2 - 1 != 8) && return -1
    u = parse_digits(b, off, d1)
    ex = parse_digits(b, d1 + 1, d2)
    (u < 0 || ex < 0) && return -1
    mac = hmac!(m, b, off, d2 - off)
    for i in 0:7
        at(b, d2 + 1 + i) != HEXC[(mac>>(28-4i)&0xf)+1] && return -1
    end
    ex <= NOW && return -1
    return u
end

@inline isws(c::UInt8) = c == 0x20 || c == 0x09 || c == 0x0a || c == 0x0d
function skip_ws(b::Buf, p::Int, e::Int)::Int
    while p < e && isws(at(b, p))
        p += 1
    end
    return p
end

const KEYS = ("user", "qty", "sku", "note", "pass")
function key_id(b::Buf, p::Int, e::Int)::Int
    for (id, key) in enumerate(KEYS)
        ncodeunits(key) == e - p && starts_at(b, p, e, key) && return id
    end
    return 0
end

# The place of the quote that ends the text from `p`, or -1; a backslash is not allowed.
function text_end(b::Buf, p::Int, e::Int)::Int
    while p < e && at(b, p) != 0x22 && at(b, p) != 0x5c
        p += 1
    end
    return p < e && at(b, p) == 0x22 ? p : -1
end

# What a body holds, by the number of the key plus 1: 1 for a number, 2 for a text, 0 for nothing;
# and the number or the length of the text.
struct Fields
    types::Vector{Int}
    values::Vector{Int}
end

# Reads a JSON object to `f`; returns whether it is well formed.
function parse_json!(b::Buf, off::Int, e::Int, f::Fields)::Bool
    fill!(f.types, 0)
    p = skip_ws(b, off, e)
    (p >= e || at(b, p) != 0x7b) && return false
    p = skip_ws(b, p + 1, e)
    p < e && at(b, p) == 0x7d && return skip_ws(b, p + 1, e) == e
    while true
        (p >= e || at(b, p) != 0x22) && return false
        stop = text_end(b, p + 1, e)
        stop < 0 && return false
        id = key_id(b, p + 1, stop)
        p = skip_ws(b, stop + 1, e)
        (p >= e || at(b, p) != 0x3a) && return false
        p = skip_ws(b, p + 1, e)
        if p < e && at(b, p) == 0x22
            stop = text_end(b, p + 1, e)
            stop < 0 && return false
            f.types[id+1], f.values[id+1] = 2, stop - p - 1
            p = stop + 1
        else
            start = p < e && at(b, p) == 0x2d ? p + 1 : p
            stop = start
            while stop < e && 0x30 <= at(b, stop) <= 0x39
                stop += 1
            end
            v = parse_digits(b, start, stop)
            v < 0 && return false
            f.types[id+1], f.values[id+1] = 1, start > p ? -v : v
            p = stop
        end
        p = skip_ws(b, p, e)
        p >= e && return false
        c = at(b, p)
        p = skip_ws(b, p + 1, e)
        c == 0x7d && return p == e
        c == 0x2c || return false
    end
end

has_int(f::Fields, id, lo, hi) = f.types[id+1] == 1 && lo <= f.values[id+1] <= hi
has_str(f::Fields, id, lo, hi) = f.types[id+1] == 2 && lo <= f.values[id+1] <= hi

function body_valid(rid::Int, b::Buf, off::Int, e::Int, f::Fields)::Bool
    parse_json!(b, off, e, f) || return false
    rid == 4 && return has_int(f, 1, 1, 9999) && has_int(f, 2, 1, 100) && has_str(f, 3, 4, 4)
    rid == 6 && return has_int(f, 2, 1, 100) && (f.types[5] == 0 || has_str(f, 4, 0, 1000))
    return has_str(f, 1, 1, 64) && has_str(f, 5, 1, 64)
end

# returns (status, path id)
function handle(b::Buf, n::Int, nodes::Vector{Node}, f::Fields, m::Mac)::Tuple{Int,Int}
    if starts_at(b, 0, n, "GET ")
        method, p = 0, 4
    elseif starts_at(b, 0, n, "POST ")
        method, p = 1, 5
    elseif starts_at(b, 0, n, "PUT ")
        method, p = 2, 4
    elseif starts_at(b, 0, n, "DELETE ")
        method, p = 3, 7
    else
        return (400, 0)
    end
    po = p
    while p < n && at(b, p) != 0x20
        p += 1
    end
    pe = p
    while p < n && at(b, p) != 0x0d
        p += 1
    end
    p += 2

    tok_off, tok_end, clen = -1, -1, -1
    while p < n && at(b, p) != 0x0d
        le = p
        while le < n && at(b, le) != 0x0d
            le += 1
        end
        if starts_at(b, p, le, "Authorization: Bearer ")
            tok_off, tok_end = p + 22, le
        elseif starts_at(b, p, le, "Content-Length: ")
            clen = parse_digits(b, p + 16, le)
        end
        p = le + 2
    end
    p = min(p + 2, n)   # the body goes from here to the end
    clen >= 0 && clen != n - p && return (400, 0)

    (pe == po || at(b, po) != 0x2f) && return (404, 0)
    cur, nparam, bad_id, pid = 0, 0, false, -1
    i = po + 1
    while i <= pe
        e = i
        while e < pe && at(b, e) != 0x2f
            e += 1
        end
        e == i && return (404, 0)
        st, pm, wc = -1, -1, -1
        c = nodes[cur + 1].first
        while c >= 0 && st < 0
            nd = nodes[c + 1]
            if nd.kind == 1
                pm = c
            elseif nd.kind == 2
                wc = c
            elseif ncodeunits(nd.lit) == e - i && starts_at(b, i, e, nd.lit)
                st = c
            end
            c = nd.next
        end
        if st >= 0
            cur = st
        elseif pm >= 0
            cur = pm
            if nparam == 0
                pid = parse_digits(b, i, e)
                bad_id = pid < 0
            end
            nparam += 1
        elseif wc >= 0
            cur = wc
            break
        else
            return (404, 0)
        end
        i = e + 1
    end
    hs = nodes[cur + 1].h
    rid = hs[method + 1]
    if rid < 0
        return (maximum(hs) >= 0 ? 405 : 404, 0)
    end
    pout = (bad_id || pid < 0) ? 0 : pid

    if AUTH[rid + 1]
        tok_off < 0 && return (401, pout)
        uid = verify_token(m, b, tok_off, tok_end)
        uid < 0 && return (401, pout)
        ((rid == 6 || rid == 7) && uid % 13 == 0) && return (403, pout)
    end
    bad_id && return (400, pout)
    ((rid == 4 || rid == 6 || rid == 9) && !body_valid(rid, b, p, n, f)) && return (400, pout)
    (rid == 2 && pid > 90000) && return (404, pout)
    rid == 4 && return (201, pout)
    (rid == 5 && pid % 7 == 0) && return (404, pout)
    rid == 7 && return (204, pout)
    return (200, pout)
end

function compute()::Int
    nodes = Node[Node(0, "", -1, -1, [-1, -1, -1, -1])]
    add_route!(nodes, "/health", 0, 0)
    add_route!(nodes, "/users", 0, 1)
    add_route!(nodes, "/users/:id", 0, 2)
    add_route!(nodes, "/users/:id/orders", 0, 3)
    add_route!(nodes, "/orders", 1, 4)
    add_route!(nodes, "/orders/:id", 0, 5)
    add_route!(nodes, "/orders/:id", 2, 6)
    add_route!(nodes, "/orders/:id", 3, 7)
    add_route!(nodes, "/static/*path", 0, 8)
    add_route!(nodes, "/auth/login", 1, 9)
    add_route!(nodes, "/v1/items/:id/tags/:tag", 0, 10)

    r = Rng(140014)
    cs, sum_pid, ok2xx = 0, 0, 0
    by_status = zeros(Int, 600)
    q = Request(Writer(512), Writer(256), Writer(32), Writer(32))
    f = Fields(zeros(Int, 6), zeros(Int, 6))
    m = Mac()
    for i in 0:(NREQ - 1)
        build_request!(r, q, m)
        st, pid = handle(q.wire.b, q.wire.n, nodes, f, m)
        by_status[st + 1] += 1
        cs += st * (i % 97 + 1)
        sum_pid += pid
        st < 300 && (ok2xx += 1)
    end
    mix = 0
    for s in 0:599
        mix += by_status[s + 1] * (s % 53 + 1) * (s ÷ 100 + 1)
    end
    return cs + sum_pid + 5 * ok2xx + 7 * mix
end

function main()
    t0 = time_ns()
    cs = compute()
    elapsed = (time_ns() - t0) / 1e9
    println("CHECKSUM=", cs)
    println("ELAPSED_S=", elapsed)
end

if abspath(PROGRAM_FILE) == @__FILE__
    warm = parse(Int, get(ENV, "JULIA_BENCH_WARM", "2"))
    for _ in 1:warm
        compute()
    end
    main()
end
