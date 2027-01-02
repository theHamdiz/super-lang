# 15_physics2d_broadphase_solver - 6k circles/boxes: uniform spatial-hash broadphase,
# circle/box manifolds, sequential-impulse solver (4 iterations x 10 steps) (Julia)
# Mirrors std.game.physics2d (grid build, candidate order, narrowphase, resolve).
# Run: julia -O3 --check-bounds=no algo.jl

const COLS = 100
const ROWS = 60
const N_DYN = COLS * ROWS
const FLOOR_TILES = 62
const WALL_TILES = 40
const N = FLOOR_TILES + 2 * WALL_TILES + N_DYN
const STEPS = 10
const ITERS = 4
const MOD = 1000000007

mutable struct Rng
    s::Int
end

@inline function draw!(r::Rng, m::Int)::Int
    r.s = (r.s * 1103515245 + 12345) & 0x7fffffff
    return (r.s >> 8) % m
end

# Restitution and friction are the same for every pair of bodies.
const E = 0.2
const MU = sqrt(0.4 * 0.4)

# For a circle both half sizes are the radius.
struct Body
    x::Float64
    y::Float64
    vx::Float64
    vy::Float64
    inv_mass::Float64
    hw::Float64
    hh::Float64
    box::Bool
end

inv_of(m::Float64) = m <= 0.0 ? 0.0 : 1.0 / m
moved(b::Body, x, y, vx, vy) = Body(x, y, vx, vy, b.inv_mass, b.hw, b.hh, b.box)

@inline sgn(v::Float64) = ifelse(v < 0.0, -1.0, 1.0)
@inline clampf(v::Float64, lo::Float64, hi::Float64) = ifelse(v < lo, lo, ifelse(v > hi, hi, v))
@inline pmax(a::Float64, b::Float64) = ifelse(a > b, a, b)

# narrowphase: returns (hit, nx, ny, depth), the normal pointing from a to b
const NOHIT = (false, 0.0, 0.0, 0.0)

@inline function collide(a::Body, b::Body)
    dx, dy = b.x - a.x, b.y - a.y
    ox, oy = a.hw + b.hw - abs(dx), a.hh + b.hh - abs(dy)
    (ox <= 0.0) | (oy <= 0.0) | (a.inv_mass + b.inv_mass == 0.0) && return NOHIT
    if !a.box && !b.box
        rr = a.hw + b.hw
        d2 = dx * dx + dy * dy
        d2 >= rr * rr && return NOHIT
        d2 == 0.0 && return (true, 1.0, 0.0, rr)
        d = sqrt(d2)
        return (true, dx / d, dy / d, rr - d)
    end
    if a.box && b.box
        return ox < oy ? (true, sgn(dx), 0.0, ox) : (true, 0.0, sgn(dy), oy)
    end
    r, hw, hh = a.box ? (b.hw, a.hw, a.hh) : (a.hw, b.hw, b.hh)
    # How far the middle of the circle is outside of the box.
    px, py = abs(dx) - hw, abs(dy) - hh
    fx, fy = pmax(px, 0.0), pmax(py, 0.0)
    d2 = fx * fx + fy * fy
    if d2 > 0.0
        d2 >= r * r && return NOHIT
        d = sqrt(d2)
        return (true, sgn(dx) * fx / d, sgn(dy) * fy / d, r - d)
    end
    return px > py ? (true, sgn(dx), 0.0, r - px) : (true, 0.0, sgn(dy), r - py)
end

@inline function resolve(a::Body, b::Body, nx::Float64, ny::Float64, depth::Float64)
    ia, ib = a.inv_mass, b.inv_mass
    isum = ia + ib
    avx, avy, bvx, bvy = a.vx, a.vy, b.vx, b.vy
    rvx, rvy = bvx - avx, bvy - avy
    vn = rvx * nx + rvy * ny
    if vn < 0.0
        j = -(1.0 + E) * vn / isum
        tx, ty = rvx - vn * nx, rvy - vn * ny
        tl = sqrt(tx * tx + ty * ty)
        jt = 0.0
        if tl > 0.000001
            tx /= tl
            ty /= tl
            jt = clampf(-(rvx * tx + rvy * ty) / isum, -MU * j, MU * j)
        end
        avx = avx - j * ia * nx - jt * ia * tx
        avy = avy - j * ia * ny - jt * ia * ty
        bvx = bvx + j * ib * nx + jt * ib * tx
        bvy = bvy + j * ib * ny + jt * ib * ty
    end
    corr = pmax(depth - 0.01, 0.0) / isum * 0.8
    return moved(a, a.x - corr * ia * nx, a.y - corr * ia * ny, avx, avy),
           moved(b, b.x + corr * ib * nx, b.y + corr * ib * ny, bvx, bvy)
end

struct Entry
    next::Int32
    cell::UInt32
    body::Int32
end

# A uniform spatial hash; `heads` holds the newest entry of every bucket, 0 for none.
mutable struct Grid
    const heads::Vector{Int32}
    const entries::Vector{Entry}
    const mark::Vector{Int32}
    const cands::Vector{Int32}
    inv::Float64
end

@inline bucket(cx::Int, cy::Int, g::Grid) = ((cx * 73856093) ⊻ (cy * 19349663)) & (length(g.heads) - 1) + 1
@inline key_of(cx::Int, cy::Int) = (cx << 16 | cy & 0xffff) % UInt32
@inline cell_of(v::Float64) = unsafe_trunc(Int, floor(v))
@inline cells(b::Body, pad::Float64, inv::Float64) =
    cell_of((b.y - b.hh - pad) * inv):cell_of((b.y + b.hh + pad) * inv),
    cell_of((b.x - b.hw - pad) * inv):cell_of((b.x + b.hw + pad) * inv)

function build!(g::Grid, bodies::Vector{Body})
    sum, big = 0.0, 0.0
    for b in bodies
        e = pmax(b.hw, b.hh)
        sum += e
        big = pmax(e, big)
    end
    cell = pmax(2.0 * sum / length(bodies), big / 8.0)
    cell < 0.000001 && (cell = 1.0)
    g.inv = 1.0 / cell
    fill!(g.heads, 0)
    empty!(g.entries)
    @inbounds for i in eachindex(bodies)
        rows, columns = cells(bodies[i], cell * 0.1, g.inv)
        for cy in rows, cx in columns
            slot = bucket(cx, cy, g)
            push!(g.entries, Entry(g.heads[slot], key_of(cx, cy), i))
            g.heads[slot] = length(g.entries)
        end
    end
end

# Lists the bodies after i in the cells of body i, each once and in order; returns their number.
@inline function candidates!(g::Grid, b::Body, i::Int)::Int
    mark, cands = g.mark, g.cands
    count = 0
    rows, columns = cells(b, 0.1 / g.inv, g.inv)
    @inbounds for cy in rows, cx in columns
        key = key_of(cx, cy)
        at = g.heads[bucket(cx, cy, g)]
        while at != 0
            e = g.entries[at]
            # The bodies of a bucket come from the last to the first: those after i stand in front.
            e.body <= i && break
            if e.cell == key && mark[e.body] != i
                mark[e.body] = i
                # Put in order at once: the lists are short.
                k = count += 1
                while k > 1 && cands[k-1] > e.body
                    cands[k] = cands[k-1]
                    k -= 1
                end
                cands[k] = e.body
            end
            at = e.next
        end
    end
    return count
end

function solve_grid!(bodies::Vector{Body}, g::Grid)::Int
    build!(g, bodies)
    fill!(g.mark, 0)
    last = 0
    @inbounds for i in eachindex(bodies)
        a = bodies[i]
        for k in 1:candidates!(g, a, i)
            j = g.cands[k]
            hit, nx, ny, depth = collide(a, bodies[j])
            if hit
                a, bodies[j] = resolve(a, bodies[j], nx, ny, depth)
                last += 1
            end
        end
        bodies[i] = a
    end
    return last
end

posmod(v::Int) = ((v % MOD) + MOD) % MOD

function compute()::Int
    bodies = Body[]
    sizehint!(bodies, N)
    for k in 0:(FLOOR_TILES - 1)
        push!(bodies, Body(1.0 + 2.0 * k, -1.0, 0.0, 0.0, 0.0, 1.0, 1.0, true))
    end
    for k in 0:(WALL_TILES - 1)
        push!(bodies, Body(-1.0, 1.0 + 2.0 * k, 0.0, 0.0, 0.0, 1.0, 1.0, true))
    end
    for k in 0:(WALL_TILES - 1)
        push!(bodies, Body(122.0, 1.0 + 2.0 * k, 0.0, 0.0, 0.0, 1.0, 1.0, true))
    end
    r = Rng(150015)
    for i in 0:(N_DYN - 1)
        col = i % COLS; row = i ÷ COLS
        kind = draw!(r, 3)
        sw = 0.35 + draw!(r, 400001) * 0.000001
        sh = 0.35 + draw!(r, 400001) * 0.000001
        mass = 1.0 + draw!(r, 4)
        jx = (draw!(r, 600001) - 300000) * 0.000001
        jy = (draw!(r, 600001) - 300000) * 0.000001
        vx = (draw!(r, 8000001) - 4000000) * 0.000001
        vy = (draw!(r, 8000001) - 4000000) * 0.000001
        x = 0.75 + col * 1.2 + jx
        y = 1.75 + row * 1.2 + jy
        push!(bodies, Body(x, y, vx, vy, inv_of(mass), sw, kind == 0 ? sh : sw, kind == 0))
    end

    n = length(bodies)
    g = Grid(zeros(Int32, max(16, nextpow(2, 2n))), Entry[], zeros(Int32, n), zeros(Int32, n), 1.0)
    cs = 0
    dt = 1.0 / 60.0
    for s in 0:(STEPS - 1)
        for (i, b) in enumerate(bodies)
            if b.inv_mass > 0.0
                vy = b.vy + -9.81 * dt
                bodies[i] = moved(b, b.x + b.vx * dt, b.y + vy * dt, b.vx, vy)
            end
        end
        last = 0
        for _ in 1:ITERS
            last = solve_grid!(bodies, g)
        end
        cs += last * (s + 1)
    end
    h = 0; ke = 0.0
    for b in bodies
        h = (h * 131 + posmod(floor(Int, b.x * 1000.0))) % MOD
        h = (h * 131 + posmod(floor(Int, b.y * 1000.0))) % MOD
        h = (h * 131 + posmod(floor(Int, b.vx * 1000.0))) % MOD
        h = (h * 131 + posmod(floor(Int, b.vy * 1000.0))) % MOD
        b.inv_mass > 0.0 && (ke += 0.5 * (b.vx * b.vx + b.vy * b.vy) / b.inv_mass)
    end
    return cs + h + floor(Int, ke * 10.0)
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
