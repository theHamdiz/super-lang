# 03_astar_pathfinding — 64×64 grid, 40 queries, binary min-heap (Julia 1.13)
# Run: julia -O3 --check-bounds=no algo.jl

const S = 64
const CELLS = S * S
const QUERIES = 40
const INF = Int32(0x3fffffff)

@inline lcg(r::Int) = (r * 1103515245 + 12345) & 0x7fffffff

# The open cells, nearest first. An entry is the priority times CELLS plus the cell.
mutable struct Open
    const items::Vector{Int32}
    n::Int
end

@inline function push_open!(open::Open, entry::Int32)
    items = open.items
    i = open.n += 1
    @inbounds while i > 1 && items[i>>1] > entry
        items[i] = items[i>>1]
        i >>= 1
    end
    @inbounds items[i] = entry
    return nothing
end

@inline function pop_open!(open::Open)::Int
    items = open.items
    @inbounds begin
        top = items[1]
        last = items[open.n]
        n = open.n -= 1
        i, child = 1, 2
        while child <= n
            child += child < n && items[child+1] < items[child]
            items[child] >= last && break
            items[i] = items[child]
            i, child = child, 2child
        end
        items[i] = last
    end
    return Int(top)
end

# Cells are numbered from 0 (as in the C/Super versions); arrays are indexed cell+1.
# The cell at (x, y) can be reached in `steps`.
@inline function visit!(cost::Vector{Int32}, open::Open, wall::Vector{Bool}, x::Int, y::Int, steps::Int32, goal::Int)
    (x < 0 || y < 0 || x >= S || y >= S) && return nothing
    cell = y * S + x
    @inbounds (wall[cell+1] || steps >= cost[cell+1]) && return nothing
    @inbounds cost[cell+1] = steps
    push_open!(open, ((steps + abs(x - goal % S) + abs(y - goal ÷ S)) * CELLS + cell) % Int32)
end

# The number of steps from `start` to `goal`, or -1.
function astar!(cost::Vector{Int32}, open::Open, wall::Vector{Bool}, start::Int, goal::Int)::Int
    fill!(cost, INF)
    open.n = 0
    visit!(cost, open, wall, start % S, start ÷ S, Int32(0), goal)
    while open.n > 0
        cell = pop_open!(open) % CELLS
        @inbounds steps = cost[cell+1]
        cell == goal && return steps
        x, y = cell % S, cell ÷ S
        visit!(cost, open, wall, x + 1, y, steps + Int32(1), goal)
        visit!(cost, open, wall, x - 1, y, steps + Int32(1), goal)
        visit!(cost, open, wall, x, y + 1, steps + Int32(1), goal)
        visit!(cost, open, wall, x, y - 1, steps + Int32(1), goal)
    end
    return -1
end

function compute()::Int
    wall = fill(false, CELLS)
    cost = Vector{Int32}(undef, CELLS)
    open = Open(Vector{Int32}(undef, 4 * CELLS), 0)   # a cell gets nearer at most four times
    rng = 10846167
    for _ in 1:(CELLS ÷ 5)
        rng = lcg(rng)
        cell = rng % CELLS
        (cell != 0 && cell != CELLS - 1) && (wall[cell+1] = true)
    end
    cs = 0
    for _ in 1:QUERIES
        rng = lcg(rng); a = rng % CELLS
        rng = lcg(rng); b = rng % CELLS
        while wall[a+1]
            rng = lcg(rng); a = rng % CELLS
        end
        while wall[b+1]
            rng = lcg(rng); b = rng % CELLS
        end
        cs += astar!(cost, open, wall, a, b)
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
