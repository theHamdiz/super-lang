# 13_polars_data_pipeline - 64k orders: filter -> inner join -> group_by aggregates -> rolling-mean window (Julia)
# Run: julia -O3 --check-bounds=no algo.jl

const ROWS = 64000
const CUSTOMERS = 2000
const KNOWN = 1800
const REGIONS = 16
const WINDOW = 8
const LANES = 16   # rows generated side by side

# One step of the generator, modulo 2^31; the random bits are above the lowest eight.
@inline lcg(s::UInt32) = (s * 0x41c64e6d + 0x3039) & 0x7fffffff
@inline pick(s::UInt32, m) = (s >> 8) % UInt32(m)

# The columns, each as narrow as its values allow; a Float32 holds every multiple of 1/4 here exactly.
struct Orders
    cust::Vector{UInt16}
    qty::Vector{UInt8}
    amtq::Vector{UInt16}
    amt::Vector{Float32}
end

# Makes the orders and returns them with the state of the generator after them.
# Every lane jumps LANES rows, of three numbers each, at once.
function make_orders(rng::UInt32)
    o = Orders(Vector{UInt16}(undef, ROWS), Vector{UInt8}(undef, ROWS),
               Vector{UInt16}(undef, ROWS), Vector{Float32}(undef, ROWS))
    state = Vector{UInt32}(undef, LANES)
    mul, add = 0x00000001, 0x00000000
    for l in 1:LANES
        state[l] = rng
        for _ in 1:3
            rng = lcg(rng)
            mul, add = mul * 0x41c64e6d, add * 0x41c64e6d + 0x3039
        end
    end
    for i in 0:LANES:ROWS-1
        @inbounds @simd ivdep for l in 1:LANES
            c = lcg(state[l])
            a = lcg(c)
            b = lcg(a)
            q = 0x00000001 + pick(a, 9)
            p = q * pick(b, 400)
            o.cust[i+l] = pick(c, CUSTOMERS) % UInt16
            o.qty[i+l] = q % UInt8
            o.amtq[i+l] = p % UInt16
            o.amt[i+l] = p * 0.25f0
            state[l] = (state[l] * mul + add) & 0x7fffffff
        end
    end
    return o, state[1]
end

mutable struct Group
    tot::Int
    n::Int
    mx::Int
    sum_amt::Float64
    const ring::Vector{Float64}
end

function compute()::Int
    o, rng = make_orders(UInt32(130013))
    # dimension table: direct-address hash on customer id, 0 for an unknown customer
    region_of = zeros(UInt8, CUSTOMERS)
    for c in 1:KNOWN
        rng = lcg(rng)
        region_of[c] = pick(rng, REGIONS) + 1
    end

    big, joined, roll_sum, roll_cnt = 0, 0, 0, 0
    groups = [Group(0, 0, 0, 0.0, zeros(WINDOW)) for _ in 1:REGIONS]
    @inbounds for i in 1:ROWS
        a = Float64(o.amt[i])
        (a >= 20.0 && o.qty[i] > 1) || continue
        big += 1
        r = region_of[o.cust[i]+1]
        r == 0 && continue
        joined += 1
        g = groups[r]
        g.tot += o.amtq[i]
        g.sum_amt += a
        g.mx = max(g.mx, o.amtq[i])
        g.ring[g.n%WINDOW+1] = a
        g.n += 1
        if g.n >= WINDOW
            s = 0.0
            @simd for k in 1:WINDOW
                s += g.ring[k]
            end
            roll_sum += unsafe_trunc(Int, s / WINDOW * 1024.0)
            roll_cnt += 1
        end
    end

    cs = big + joined * 3 + roll_sum + 5 * roll_cnt
    for (r, g) in enumerate(groups)
        g.n == 0 && continue
        avg = g.sum_amt / g.n
        cs += r * (g.tot + 7 * g.n + floor(Int, avg * 1024.0) + 13 * g.mx)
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
    warm = parse(Int, get(ENV, "JULIA_BENCH_WARM", "2"))
    for _ in 1:warm
        compute()
    end
    main()
end
