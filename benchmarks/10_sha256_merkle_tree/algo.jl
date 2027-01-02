# 10_sha256_merkle_tree — 1024 leaves × 64 bytes, SHA-256 Merkle root (the OpenSSL that comes with Julia)
# Run: julia -O3 --check-bounds=no algo.jl

using OpenSSL_jll: libcrypto

const LEAVES = 1024
const LEAF_SZ = 64

# The hash of the 64 bytes at `message` goes to `out`; they may overlap.
@inline function sha256!(out::Ptr{UInt8}, message::Ptr{UInt8}, state::Vector{UInt8})
    @ccall libcrypto.SHA256_Init(state::Ptr{UInt8})::Cint
    @ccall libcrypto.SHA256_Update(state::Ptr{UInt8}, message::Ptr{UInt8}, 64::Csize_t)::Cint
    @ccall libcrypto.SHA256_Final(out::Ptr{UInt8}, state::Ptr{UInt8})::Cint
end

function compute()::Int
    # All hashes of a level, one after the other; the next level is written over it.
    level = Vector{UInt8}(undef, 32 * LEAVES)
    leaf = Vector{UInt8}(undef, LEAF_SZ)
    state = Vector{UInt8}(undef, 112)   # sizeof(SHA256_CTX)
    GC.@preserve level leaf begin
        at = pointer(level)
        for i in 0:LEAVES-1
            @inbounds @simd for b in 0:LEAF_SZ-1
                leaf[b+1] = (i * 131 + b * 17) % UInt8
            end
            sha256!(at + 32i, pointer(leaf), state)
        end
        n = LEAVES
        while n > 1
            # The last hash of an odd level is its own partner.
            isodd(n) && copyto!(level, 32n + 1, level, 32n - 31, 32)
            n = (n + 1) ÷ 2
            for i in 0:n-1
                sha256!(at + 32i, at + 64i, state)
            end
        end
    end
    cs = 0
    for i in 1:32
        cs = cs * 131 + Int(level[i])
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
