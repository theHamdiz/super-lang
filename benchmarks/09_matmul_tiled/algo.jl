# 09_matmul_tiled — 256×256 f64 tiled multiply (Julia 1.13)
# Run: julia -O3 --check-bounds=no algo.jl

const N = 256
const TILE = 32

const Row = NTuple{TILE,Float64}   # a row of a tile, which fits into the vector registers

@inline load(M::Vector{Float64}, at::Int)::Row = @inbounds ntuple(j -> M[at+j], Val(TILE))
@inline fma_row(a::Float64, b::Row, c::Row)::Row = ntuple(j -> muladd(a, b[j], c[j]), Val(TILE))
@inline function store!(M::Vector{Float64}, at::Int, row::Row)
    @inbounds for j in 1:TILE
        M[at+j] = row[j]
    end
end

# Row-major flat storage (index i*N + j, 0-based -> +1), as in algo.c. Two rows of C at a time.
function matmul_tiled!(C::Vector{Float64}, A::Vector{Float64}, B::Vector{Float64})
    @inbounds for ii in 0:TILE:N-1, jj in 0:TILE:N-1, kk in 0:TILE:N-1
        for i in ii:2:ii+TILE-1
            c1 = load(C, i * N + jj)
            c2 = load(C, (i + 1) * N + jj)
            for k in kk:kk+TILE-1
                b = load(B, k * N + jj)
                c1 = fma_row(A[i*N+k+1], b, c1)
                c2 = fma_row(A[(i+1)*N+k+1], b, c2)
            end
            store!(C, i * N + jj, c1)
            store!(C, (i + 1) * N + jj, c2)
        end
    end
    return C
end

function compute()::Int
    A = Vector{Float64}(undef, N * N)
    B = Vector{Float64}(undef, N * N)
    @inbounds for i in 0:N*N-1
        A[i+1] = ((i * 17) % 100) / 100.0
        B[i+1] = ((i * 31) % 100) / 100.0
    end
    C = zeros(N * N)
    matmul_tiled!(C, A, B)
    fro = 0.0
    @inbounds @simd for i in 1:N*N
        fro += C[i] * C[i]
    end
    return floor(Int, sqrt(fro) * 1000.0)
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
