# 17_ai_tensor_hnsw_search - fixed-point (Q10) transformer blocks (causal attention, softmax,
# ReLU FFN, RMS norm) on 12 sequences, then brute-force top-10 cosine search over 4096 unit
# vectors of dim 32 using the pooled embeddings as queries. Integer-only => bit-exact everywhere. (Julia 1.13)
# Run: julia -O3 --check-bounds=no algo.jl

const MOD = 1_000_000_007
const BIAS = 1 << 40
const D = 32
const T = 16
const FF = 64
const LAYERS = 2
const SEQS = 12
const NV = 4096
const K = 10
const LANES = 32   # random numbers drawn side by side

# a * b modulo P = 2^31 - 1: the bits above the 31st count once more from below
const P = 0x7fffffff
@inline function mulmod(a::UInt32, b::UInt32)
    x = UInt64(a) * b
    r = (x % UInt32 & P) + (x >> 31) % UInt32
    return min(r, r - P)
end

struct Lcg
    state::Vector{UInt32}   # the next LANES numbers
    jump::UInt32            # the factor that leads to those after them
end
function Lcg(s::UInt32)
    state, jump = Vector{UInt32}(undef, LANES), 0x00000001
    for l in 1:LANES
        state[l] = s = mulmod(s, UInt32(48271))
        jump = mulmod(jump, UInt32(48271))
    end
    return Lcg(state, jump)
end

# A matrix with numbers from -half to half
function draw(g::Lcg, rows::Int, columns::Int, half::Int)
    out = Matrix{Int16}(undef, rows, columns)
    span = UInt32(2half + 1)
    @inbounds for i in 0:LANES:rows*columns-1
        @simd ivdep for l in 1:LANES
            out[i+l] = (g.state[l] % span) % Int16 - half % Int16
            g.state[l] = mulmod(g.state[l], g.jump)
        end
    end
    return out
end

# exact, as a Float64 holds every n here
root(n) = unsafe_trunc(Int32, sqrt(Float64(n)))

# exp(-f/1024) in Q10 for f in [0,1024] via 6-term Taylor series
@inline function exp_frac(f::Int32)
    term = total = Int32(1024)
    for k in Int32(1):Int32(6)
        term = ((term * f) >> 10) ÷ k
        total += ifelse(isodd(k), -term, term)
    end
    return max(total, Int32(0))
end

const E1 = exp_frac(Int32(1024))

# exp(-a/1024) in Q10 for a >= 0
function exp_q(a::Int32)
    n = a >> 10
    n >= 16 && return Int32(0)
    r = exp_frac(a & Int32(1023))
    for _ in 1:n
        r = (r * E1) >> 10
    end
    return r
end

# One vector per column; y = w * x >> 10
function matmul!(y::Matrix{Int32}, w::Matrix{Int16}, x::Matrix{Int32})
    fill!(y, 0)
    @inbounds for t in axes(x, 2)
        for i in axes(x, 1)
            v = x[i, t]
            @simd ivdep for o in axes(y, 1)
                y[o, t] += v * w[o, i]
            end
        end
        @simd ivdep for o in axes(y, 1)
            y[o, t] >>= 10
        end
    end
end

function add_norm!(h::Matrix{Int32}, o::Matrix{Int32})
    @inbounds for t in 1:T
        ss = 0
        @simd for d in 1:D
            h[d, t] += o[d, t]
            ss += Int(h[d, t]) * h[d, t]
        end
        inv = (1 << 20) ÷ (root(ss ÷ D) + 1)
        @simd ivdep for d in 1:D
            h[d, t] = (h[d, t] * inv) >> 10 % Int32
        end
    end
end

# The product of column i of a and column j of b
@inline function dot(a, i, b, j)
    s = Int32(0)
    @inbounds @simd for d in 1:D
        s += Int32(a[d, i]) * Int32(b[d, j])
    end
    return s
end

# Divides column i by its length.
function normalize!(a::Matrix{Int16}, i::Int)
    inv = Int32(1 << 20) ÷ (root(dot(a, i, a, i)) + Int32(1))
    @inbounds @simd ivdep for d in 1:D
        a[d, i] = (a[d, i] * inv) >> 10 % Int16
    end
end

struct Layer
    wq::Matrix{Int16}
    wk::Matrix{Int16}
    wv::Matrix{Int16}
    wo::Matrix{Int16}
    w1::Matrix{Int16}
    w2::Matrix{Int16}
end
weights(g::Lcg, din::Int, dout::Int) = draw(g, dout, din, 128)
Layer(g::Lcg) = Layer(weights(g, D, D), weights(g, D, D), weights(g, D, D),
                      weights(g, D, D), weights(g, D, FF), weights(g, FF, D))

square() = Matrix{Int32}(undef, D, T)
struct Work
    q::Matrix{Int32}
    k::Matrix{Int32}
    v::Matrix{Int32}
    at::Matrix{Int32}
    o::Matrix{Int32}
    f::Matrix{Int32}
    shares::Vector{Int32}
end
Work() = Work(square(), square(), square(), square(), square(), Matrix{Int32}(undef, FF, T), zeros(Int32, T))

function attention!(w::Work)
    at, v, shares = w.at, w.v, w.shares
    fill!(at, 0)
    @inbounds for t in 1:T
        top, total = typemin(Int32), Int32(0)
        for j in 1:t
            shares[j] = dot(w.q, t, w.k, j) >> 13
            top = max(top, shares[j])
        end
        for j in 1:t
            shares[j] = exp_q(top - shares[j])
            total += shares[j]
        end
        for j in 1:t
            p = shares[j] * Int32(1024) ÷ total
            @simd ivdep for d in 1:D
                at[d, t] += p * v[d, j]
            end
        end
        @simd ivdep for d in 1:D
            at[d, t] >>= 10
        end
    end
end

function block!(ly::Layer, h::Matrix{Int32}, w::Work)
    matmul!(w.q, ly.wq, h)
    matmul!(w.k, ly.wk, h)
    matmul!(w.v, ly.wv, h)
    attention!(w)
    matmul!(w.o, ly.wo, w.at)
    add_norm!(h, w.o)
    matmul!(w.f, ly.w1, h)
    @inbounds @simd ivdep for i in 1:T*FF
        w.f[i] = max(w.f[i], Int32(0))
    end
    matmul!(w.o, ly.w2, w.f)
    add_norm!(h, w.o)
end

function search!(top_s::Vector{Int32}, top_i::Vector{Int}, query::Matrix{Int16}, db::Matrix{Int16})
    fill!(top_s, typemin(Int32))
    @inbounds for i in 1:NV
        score = dot(query, 1, db, i)
        score > top_s[K] || continue
        p = K
        while p > 1 && top_s[p-1] < score
            top_s[p], top_i[p] = top_s[p-1], top_i[p-1]
            p -= 1
        end
        top_s[p], top_i[p] = score, i - 1
    end
end

fold(cs::Int, v) = (cs * 131 + v + BIAS) % MOD

function compute()
    rng = Lcg(UInt32(17017))
    layers = [Layer(rng) for _ in 1:LAYERS]
    db = draw(rng, D, NV, 1024)
    for i in 1:NV
        normalize!(db, i)
    end
    w, h, query = Work(), square(), Matrix{Int16}(undef, D, 1)
    top_s, top_i = zeros(Int32, K), zeros(Int, K)
    cs = 0
    for _ in 1:SEQS
        copyto!(h, draw(rng, D, T, 1024))
        for ly in layers
            block!(ly, h, w)
        end
        for d in 1:D
            total = Int32(0)
            for t in 1:T
                total += h[d, t]
            end
            query[d] = total >> 4
            cs = fold(cs, query[d])
        end
        normalize!(query, 1)
        search!(top_s, top_i, query, db)
        for j in 1:K
            cs = fold(fold(cs, top_i[j]), top_s[j])
        end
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
