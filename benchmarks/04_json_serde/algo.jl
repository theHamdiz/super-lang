# 04_json_serde — 10k orders written as one JSON text and parsed again (no JSON in the standard library)
# Run: julia -O3 --check-bounds=no algo.jl

const N = 10000
const WORDS = ("plain text", "say \"hi\"", "C:\\temp\\", "line\nbreak",
               "tab\there", "café au lait", "a/b & <c>", "\x01mark")

struct Order
    id::Int
    total::Int
    qty::Int
    note::SubString{String}   # a part of the text wherever it can be
end

mutable struct Rng
    s::Int
end
@inline lcg!(r::Rng) = r.s = (r.s * 1103515245 + 12345) & 0x7fffffff

# ---- writing ----

# How the bytes are written that a JSON string cannot hold as they are; "" for the others.
const ESCAPES = [b == UInt8('"') ? "\\\"" : b == UInt8('\\') ? "\\\\" : b == UInt8('\n') ? "\\n" :
                 b == UInt8('\t') ? "\\t" : b == UInt8('\r') ? "\\r" : b == UInt8('\b') ? "\\b" :
                 b == UInt8('\f') ? "\\f" : b < 0x20 ? "\\u" * string(b, base = 16, pad = 4) : ""
                 for b in 0x00:0xff]

function put_string(out::IOBuffer, s::SubString{String})
    write(out, UInt8('"'))
    n = ncodeunits(s)
    from = 1
    GC.@preserve s begin
        for i in 1:n
            escape = ESCAPES[codeunit(s, i)+1]
            isempty(escape) && continue
            unsafe_write(out, pointer(s, from), i - from)
            write(out, escape)
            from = i + 1
        end
        unsafe_write(out, pointer(s, from), n + 1 - from)
    end
    write(out, UInt8('"'))
    return nothing
end

function put_int(out::IOBuffer, v::Int)
    v < 0 && write(out, UInt8('-'))
    rest = unsigned(abs(v))
    unit = UInt(10)^(ndigits(rest) - 1)
    while unit > 0
        write(out, UInt8('0') + (rest ÷ unit % 10) % UInt8)
        unit ÷= 10
    end
    return nothing
end

function encode(orders::Vector{Order})::String
    out = IOBuffer(sizehint = 100 * length(orders))
    write(out, "{\"orders\":[")
    for (i, o) in enumerate(orders)
        write(out, i > 1 ? ",{\"id\":" : "{\"id\":")
        put_int(out, o.id)
        write(out, ",\"note\":")
        put_string(out, o.note)
        write(out, ",\"qty\":")
        put_int(out, o.qty)
        write(out, ",\"total\":")
        put_int(out, o.total)
        write(out, UInt8('}'))
    end
    write(out, "]}")
    return String(take!(out))
end

# ---- parsing ----

mutable struct Reader
    const text::String
    at::Int
end

bad(r::Reader, what) = error("invalid JSON: $what at $(r.at)")

# The next byte, or 0 at the end; JSON has no byte 0.
@inline peek(r::Reader) = r.at <= ncodeunits(r.text) ? codeunit(r.text, r.at) : 0x00

function skip_space(r::Reader)
    while peek(r) in (0x20, 0x0a, 0x09, 0x0d)
        r.at += 1
    end
end

# Whether `c` comes next; if so, it is read.
function next_is(r::Reader, c::Char)::Bool
    skip_space(r)
    peek(r) == UInt8(c) || return false
    r.at += 1
    return true
end

expect(r::Reader, c::Char) = next_is(r, c) || bad(r, "expected '$c'")

function read_int(r::Reader)::Int
    negative = next_is(r, '-')
    start = r.at
    v = 0
    while 0x30 <= peek(r) <= 0x39
        v = Base.checked_add(Base.checked_mul(v, 10), Int(peek(r) - 0x30))
        r.at += 1
    end
    r.at == start && bad(r, "expected a number")
    return negative ? -v : v
end

function read_hex4(r::Reader)::UInt32
    v = UInt32(0)
    for _ in 1:4
        b = peek(r)
        d = 0x30 <= b <= 0x39 ? b - 0x30 : 0x61 <= (b | 0x20) <= 0x66 ? (b | 0x20) - 0x57 : bad(r, "bad \\u escape")
        v = v << 4 | d
        r.at += 1
    end
    return v
end

# Read on to the next quote or backslash; returns the place where it began.
function plain(r::Reader)::Int
    from = r.at
    while peek(r) >= 0x20 && peek(r) != UInt8('"') && peek(r) != UInt8('\\')
        r.at += 1
    end
    peek(r) < 0x20 && bad(r, "string without an end")
    return from
end

function read_string(r::Reader)::SubString{String}
    expect(r, '"')
    from = plain(r)
    # Without an escape, the string is a part of the text.
    if peek(r) == UInt8('"')
        r.at += 1
        return @inbounds SubString(r.text, from, thisind(r.text, r.at - 2))
    end
    out = IOBuffer()
    while true
        GC.@preserve r unsafe_write(out, pointer(r.text, from), r.at - from)
        r.at += 1
        codeunit(r.text, r.at - 1) == UInt8('"') && return SubString(String(take!(out)))
        e = peek(r)
        r.at += 1
        escape = findfirst(==(e), b"\"\\/ntrbf")
        if escape !== nothing
            write(out, b"\"\\/\n\t\r\b\f"[escape])
        elseif e == UInt8('u')
            v = read_hex4(r)
            if 0xd800 <= v < 0xe000
                v < 0xdc00 && next_is(r, '\\') && next_is(r, 'u') || bad(r, "lone surrogate")
                low = read_hex4(r)
                0xdc00 <= low < 0xe000 || bad(r, "lone surrogate")
                v = 0x10000 + ((v - 0xd800) << 10) + (low - 0xdc00)
            end
            write(out, Char(v))
        else
            bad(r, "unknown escape")
        end
        from = plain(r)
    end
end

function read_order(r::Reader)::Order
    id = total = qty = 0
    note = SubString("")
    expect(r, '{')
    if !next_is(r, '}')
        while true
            key = read_string(r)
            expect(r, ':')
            if key == "id"
                id = read_int(r)
            elseif key == "total"
                total = read_int(r)
            elseif key == "qty"
                qty = read_int(r)
            elseif key == "note"
                note = read_string(r)
            else
                bad(r, "unknown key")
            end
            next_is(r, ',') || break
        end
        expect(r, '}')
    end
    return Order(id, total, qty, note)
end

function decode(text::String)::Vector{Order}
    r = Reader(text, 1)
    orders = Order[]
    expect(r, '{')
    read_string(r) == "orders" || bad(r, "unknown key")
    expect(r, ':')
    expect(r, '[')
    if !next_is(r, ']')
        while true
            push!(orders, read_order(r))
            next_is(r, ',') || break
        end
        expect(r, ']')
    end
    expect(r, '}')
    skip_space(r)
    r.at > ncodeunits(text) || bad(r, "text after the end")
    return orders
end

function compute()::Int
    r = Rng(4861952)
    word() = WORDS[lcg!(r) ÷ 256 % 8 + 1]
    made = Vector{Order}(undef, N)
    for i in 1:N
        id = lcg!(r) % 1000000; total = lcg!(r) % 100000; qty = lcg!(r) % 8 + 1
        a = word(); b = word()
        made[i] = Order(id, total, qty, SubString(a * ", " * b))
    end

    text = encode(made)
    cs = ncodeunits(text)
    for o in decode(text)
        n = ncodeunits(o.note)
        cs += 2 * (o.id + o.total + o.qty * 17) + n + codeunit(o.note, n)
    end
    return cs
end

function main()
    # In-process wall time (excludes Julia process startup / sysimage load).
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
