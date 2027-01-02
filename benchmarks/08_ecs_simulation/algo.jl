# 08_ecs_simulation — 2000 entities × 20 ticks, spatial-grid neighbour queries (Julia 1.13)
# Run: julia -O3 --check-bounds=no algo.jl

const N = 2000
const TICKS = 20
const CELL = 10
const GRID = 64
const WIDE = GRID + 2   # a border of empty cells, so that every cell has eight neighbours

@inline lcg(r::Int) = (r * 1103515245 + 12345) & 0x7fffffff
@inline unit(r::Int) = r / 2147483648.0
@inline cell_of(p::Float64)::Int32 = clamp(unsafe_trunc(Int32, p / CELL), Int32(0), Int32(GRID - 1)) + Int32(1)

function integrate!(p::Vector{Float64}, v::Vector{Float64})
    @inbounds @simd for i in 1:N
        p[i] += v[i]
        v[i] = ifelse((p[i] < 0) | (p[i] > 600), -v[i], v[i])
    end
end

function rebuild!(heads::Vector{Int32}, nxt::Vector{Int32}, cells::Vector{Int32}, px, py)
    @inbounds @simd for i in 1:N
        cells[i] = cell_of(py[i]) * Int32(WIDE) + cell_of(px[i]) + Int32(1)
    end
    fill!(heads, Int32(0))
    @inbounds for i in 1:N
        cell = cells[i]
        nxt[i] = heads[cell]
        heads[cell] = i % Int32
    end
end

function collide!(hp::Vector{Int32}, heads::Vector{Int32}, nxt::Vector{Int32}, cells::Vector{Int32}, px, py)
    @inbounds for i in 1:N
        x, y, cell = px[i], py[i], Int(cells[i])
        hits = -1   # an entity finds itself too
        for row in cell-WIDE:WIDE:cell+WIDE, near in row-1:row+1
            id = heads[near]
            while id != 0
                dx = x - px[id]
                dy = y - py[id]
                hits += (dx * dx + dy * dy < 4.0)
                id = nxt[id]
            end
        end
        hits > 3 && (hp[i] -= Int32(1))
    end
end

function compute()::Int
    px = zeros(N); py = zeros(N); vx = zeros(N); vy = zeros(N)
    hp = zeros(Int32, N)
    rng = 15482888
    @inbounds for i in 1:N
        rng = lcg(rng); px[i] = unit(rng) * 600.0
        rng = lcg(rng); py[i] = unit(rng) * 600.0
        rng = lcg(rng); vx[i] = (unit(rng) - 0.5) * 2.0
        rng = lcg(rng); vy[i] = (unit(rng) - 0.5) * 2.0
        rng = lcg(rng); hp[i] = 10 + rng % 20
    end
    heads = Vector{Int32}(undef, WIDE * WIDE)
    nxt = Vector{Int32}(undef, N)
    cells = Vector{Int32}(undef, N)
    for _ in 1:TICKS
        integrate!(px, vx)
        integrate!(py, vy)
        rebuild!(heads, nxt, cells, px, py)
        collide!(hp, heads, nxt, cells, px, py)
    end
    cs = 0
    @inbounds for i in 1:N
        cs += hp[i] + floor(Int, px[i] * 10.0) + floor(Int, py[i] * 10.0)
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
