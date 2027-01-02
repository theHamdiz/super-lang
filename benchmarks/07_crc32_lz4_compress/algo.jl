# 07_crc32_lz4_compress — IEEE CRC32 on expanded LCG-scrambled block (Julia 1.13)
# Run: julia -O3 --check-bounds=no algo.jl

using Zlib_jll: libz

const SEED = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ.."

@inline lcg(r::Int) = (r * 1103515245 + 12345) & 0x7fffffff

# The checksum of zlib, which comes with Julia.
crc32(data::Vector{UInt8})::Int = @ccall libz.crc32(0::Culong, data::Ptr{UInt8}, length(data)::Cuint)::Culong

function compute()::Int
    seed = Vector{UInt8}(codeunits(SEED))
    block = repeat(seed, 64)               # 6 doublings
    block_len = length(block)
    rng = 8137778
    acc = 0
    @inbounds for i in 0:4095
        rng = lcg(rng)
        acc += rng % 255 + Int(block[i % block_len + 1])
    end
    payload = repeat(block, 9)
    return crc32(payload) + crc32(block) + acc % 1000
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
