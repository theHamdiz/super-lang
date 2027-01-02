# 16_crypto_pq_argon2_suite — Argon2id-like KDF (m=8KiB t=2 p=1) x32, SHA-256 Merkle of tags,
# toy lattice negacyclic NTT poly-mul (q=12289, n=256) (Julia 1.13, with its OpenSSL)
# Run: julia -O3 --check-bounds=no algo.jl

using OpenSSL_jll: libcrypto

const MOD = 1_000_000_007
const NH = 32
const BW = 64
const NB = 32
const PASSES = 2
const Q = 12289
const N = 256
const PAIRS = 6

mutable struct Lcg
    s::Int
end
@inline function next!(g::Lcg)
    g.s = g.s * 48271 % 2147483647
    return g.s
end

const SHA256 = Ref(C_NULL)   # the algorithm, looked up once by OpenSSL

sha256!(out::Ptr{UInt8}, data::Ptr{UInt8}, len::Int) =
    @ccall libcrypto.EVP_Digest(data::Ptr{UInt8}, len::Csize_t, out::Ptr{UInt8}, C_NULL::Ptr{Cuint},
                                SHA256[]::Ptr{Cvoid}, C_NULL::Ptr{Cvoid})::Cint

@inline blamka(x::UInt32, y::UInt32) = x + y + 0x00000002 * (x & 0x0000FFFF) * (y & 0x0000FFFF)

# The quarter-round on the words of four rows of an 8 x 8 block, for its 8 columns at once.
@inline function mix!(z::Vector{UInt32}, ia::Int, ib::Int, ic::Int, id::Int)
    @inbounds @simd ivdep for k in 1:8
        a, b, c, d = z[8ia+k], z[8ib+k], z[8ic+k], z[8id+k]
        a = blamka(a, b)
        d = bitrotate(d ⊻ a, -16)
        c = blamka(c, d)
        b = bitrotate(b ⊻ c, -12)
        a = blamka(a, b)
        d = bitrotate(d ⊻ a, -8)
        c = blamka(c, d)
        b = bitrotate(b ⊻ c, -7)
        z[8ia+k], z[8ib+k], z[8ic+k], z[8id+k] = a, b, c, d
    end
end

function mix_columns!(z::Vector{UInt32})
    mix!(z, 0, 2, 4, 6)
    mix!(z, 1, 3, 5, 7)
    mix!(z, 0, 3, 4, 7)
    mix!(z, 1, 2, 5, 6)
end

@inline function transpose8!(out::Vector{UInt32}, z::Vector{UInt32})
    @inbounds for i in 0:7
        @simd ivdep for j in 0:7
            out[8i+j+1] = z[8j+i+1]
        end
    end
end

# Mix the blocks at `x` and `y` and add the result to the one at `out`; `r` and `turned` are blocks to work in.
function compress!(m::Vector{UInt32}, x::Int, y::Int, out::Int, r::Vector{UInt32}, turned::Vector{UInt32})
    @inbounds @simd ivdep for i in 1:BW
        r[i] = m[x+i] ⊻ m[y+i]
        m[out+i] ⊻= r[i]
    end
    # The rows are mixed as the columns of the block turned over its diagonal.
    transpose8!(turned, r)
    mix_columns!(turned)
    transpose8!(r, turned)
    mix_columns!(r)
    @inbounds @simd ivdep for i in 1:BW
        m[out+i] ⊻= r[i]
    end
end

# Block j is a hash that a lagged generator stretches.
function init_block!(m::Vector{UInt32}, h0::Vector{UInt8}, j::Int)
    h0[33] = j
    o = j * BW
    GC.@preserve m h0 sha256!(Ptr{UInt8}(pointer(m, o + 1)), pointer(h0), 33)
    @inbounds for k in o+1:o+8
        m[k] = bswap(m[k])
    end
    @inbounds for k in o+9:o+BW
        m[k] = m[k-8] + (m[k-3] & 0x0000FFFF) * 0x00009E37 + (m[k-1] >> 16) * 0x00010DCD
    end
end

function argon2_like!(tag::Ptr{UInt8}, idx_pw::Int, rng::Lcg, m::Vector{UInt32}, r::Vector{UInt32},
                      turned::Vector{UInt32})
    msg = Vector{UInt8}(undef, 36)
    msg[1], msg[2], msg[3], msg[4] = idx_pw, NB * 256 ÷ 1024, PASSES, 1
    for i in 5:36
        msg[i] = next!(rng) % UInt8
    end
    h0 = Vector{UInt8}(undef, 33)
    GC.@preserve msg h0 sha256!(pointer(h0), pointer(msg), 36)
    fill!(m, 0)
    init_block!(m, h0, 0)
    init_block!(m, h0, 1)
    for pass in 0:PASSES-1, idx in (pass == 0 ? 2 : 0):NB-1
        prev = (idx + NB - 1) % NB * BW
        early = pass == 0 && idx < NB ÷ 2
        first = early ? ((pass * 131 + idx) * 40503 + 12345) * 69069 % 4294967296 : Int(m[prev+1])
        x = (first >> 16)^2 >> 16
        area = pass == 0 ? idx - 1 : NB - 2
        ref = area - 1 - ((area * x) >> 16)
        pass > 0 && (ref = (idx + 1 + ref) % NB)
        compress!(m, prev, ref * BW, idx * BW, r, turned)
    end
    map!(bswap, r, view(m, (NB-1)*BW+1:NB*BW))
    GC.@preserve r sha256!(tag, Ptr{UInt8}(pointer(r)), 4 * BW)
end

function pow_mod(b0::Int, e0::Int)
    r, b, e = 1, b0 % Q, e0
    while e > 0
        (e & 1 == 1) && (r = r * b % Q)
        b = b * b % Q
        e >>= 1
    end
    return r
end

# a is 1-based; the 0-based butterfly layout is preserved via +1 offsets
function ntt!(a::Vector{Int32}, w::Int)
    j = 0
    @inbounds for i in 1:N-1
        bit = N >> 1
        while j & bit != 0
            j ⊻= bit
            bit >>= 1
        end
        j ⊻= bit
        if i < j
            a[i+1], a[j+1] = a[j+1], a[i+1]
        end
    end
    half = 1
    factors = Vector{Int32}(undef, N ÷ 2)
    while half < N
        wl = pow_mod(w, N ÷ (2half))
        wn = 1
        @inbounds for k in 1:half
            factors[k] = wn
            wn = wn * wl % Q
        end
        @inbounds for i in 0:2half:N-1
            @simd ivdep for k in 1:half
                u = a[i+k]
                v = a[i+k+half] * factors[k] % Int32(Q)
                a[i+k] = ifelse(u + v >= Q, u + v - Int32(Q), u + v)
                a[i+k+half] = ifelse(u >= v, u - v, u - v + Int32(Q))
            end
        end
        half *= 2
    end
    return nothing
end

function polymul(a0::Vector{Int32}, b0::Vector{Int32}, psi::Int)
    psi_inv = pow_mod(psi, Q - 2)
    omega = psi * psi % Q
    n_inv = pow_mod(N, Q - 2)
    a, b = zeros(Int32, N), zeros(Int32, N)
    p = 1
    for i in 1:N
        a[i] = a0[i] * p % Q
        b[i] = b0[i] * p % Q
        p = p * psi % Q
    end
    ntt!(a, omega)
    ntt!(b, omega)
    for i in 1:N
        a[i] = a[i] * b[i] % Int32(Q)
    end
    ntt!(a, pow_mod(omega, Q - 2))
    p = n_inv
    for i in 1:N
        a[i] = a[i] * p % Q
        p = p * psi_inv % Q
    end
    return a
end

# x^N is -1, so what goes beyond x^(N-1) is taken off again; the sums stay far below 2^63.
function schoolbook(a::Vector{Int32}, b::Vector{Int32})
    c = zeros(Int, N)
    @inbounds for i in 0:N-1
        @simd ivdep for j in 1:N-i
            c[i+j] += a[i+1] * b[j]
        end
        @simd ivdep for j in N-i+1:N
            c[i+j-N] -= a[i+1] * b[j]
        end
    end
    return Int[mod(v, Q) for v in c]
end

function compute()
    rng = Lcg(16001)
    SHA256[] = @ccall libcrypto.EVP_sha256()::Ptr{Cvoid}
    m, r, turned = Vector{UInt32}(undef, NB * BW), Vector{UInt32}(undef, BW), Vector{UInt32}(undef, BW)
    # The tags stand one after the other, and each level of the tree is written over the one below.
    tags = Vector{UInt8}(undef, 32 * NH)
    GC.@preserve tags begin
        at = pointer(tags)
        for i in 0:NH-1
            argon2_like!(at + 32i, i, rng, m, r, turned)
        end
        n = NH ÷ 2
        while n > 0
            for i in 0:n-1
                sha256!(at + 32i, at + 64i, 64)
            end
            n ÷= 2
        end
    end
    cs = 0
    for i in 1:32
        cs = (cs * 131 + Int(tags[i])) % MOD
    end
    psi = pow_mod(11, (Q - 1) ÷ (2 * N))
    ok = pow_mod(psi, N) == Q - 1 ? 1 : 0
    for pr in 0:PAIRS-1
        a = Int32[next!(rng) % Q for _ in 1:N]
        b = Int32[next!(rng) % Q for _ in 1:N]
        c = polymul(a, b, psi)
        if pr < 2 && schoolbook(a, b) != c
            ok = 0
        end
        for v in c
            cs = (cs * 131 + v) % MOD
        end
    end
    return (cs * 131 + ok) % MOD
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
