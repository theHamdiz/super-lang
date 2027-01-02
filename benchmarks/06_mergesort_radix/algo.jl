# 06_mergesort_radix — sort 50000 u64, verify + checksum (Julia 1.13)
# Run: julia -O3 --check-bounds=no algo.jl

const N = 50000

@inline lcg(r::Int) = (r * 1103515245 + 12345) & 0x7fffffff

# Merge the sorted halves of `from` into `to`; picking without a jump, as no processor can guess it.
function merge!(from::Vector{UInt64}, to::Vector{UInt64}, lo::Int, mid::Int, hi::Int)
    i, j, k = lo, mid, lo
    @inbounds while i < mid && j < hi
        x, y = from[i], from[j]
        left = x <= y
        to[k] = ifelse(left, x, y)
        i += left
        j += !left
        k += 1
    end
    @inbounds while i < mid
        to[k] = from[i]
        i += 1
        k += 1
    end
    @inbounds while j < hi
        to[k] = from[j]
        j += 1
        k += 1
    end
    return nothing
end

# Both arrays hold the same numbers; `to` gets [lo, hi) in order, and `from` is used up.
function mergesort!(from::Vector{UInt64}, to::Vector{UInt64}, lo::Int, hi::Int)
    hi - lo <= 1 && return nothing
    mid = (lo + hi) >> 1
    mergesort!(to, from, lo, mid)
    mergesort!(to, from, mid, hi)
    merge!(from, to, lo, mid, hi)
end

function compute()::Int
    a = Vector{UInt64}(undef, N)
    rng = 395799
    @inbounds for i in 1:N
        rng = lcg(rng)
        a[i] = UInt64(rng)
    end
    mergesort!(copy(a), a, 1, N + 1)
    cs = 0
    ok = true
    @inbounds for i in 1:N
        v = a[i]
        cs ⊻= Int(v & 0xffffffff)
        cs = cs * 131 + Int(v >> 32)
        i > 1 && v < a[i-1] && (ok = false)
    end
    return cs ⊻ (ok ? 1 : 0)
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
