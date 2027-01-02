# 11_symbolic_autodiff_ode — 20k random expressions: simplify + forward dual AD,
# then dual-RK4 sensitivities of a stiff-ish ODE (Julia)
# Run: julia -O3 --check-bounds=no algo.jl

const OP_CONST = 0; const OP_VAR = 1; const OP_ADD = 2; const OP_SUB = 3
const OP_MUL = 4; const OP_NEG = 5; const OP_SIN = 6
const KINDS = (OP_ADD, OP_ADD, OP_ADD, OP_ADD, OP_SUB, OP_MUL, OP_MUL, OP_MUL, OP_NEG, OP_SIN)
const EXPRS = 20000; const POINTS = 7; const TRAJ = 1024; const STEPS = 1000; const MAXN = 64
const LANES = 8   # the points, filled up to a full vector
const LEAF = (0.0, 1.0, 2.0, 0.5, -1.0)

mutable struct Tree
    const op::Vector{UInt8}
    const a::Vector{UInt8}
    const b::Vector{UInt8}
    const cv::Vector{Float64}
    cnt::Int
end
Tree() = Tree(zeros(UInt8, MAXN), zeros(UInt8, MAXN), zeros(UInt8, MAXN), zeros(MAXN), 0)

mutable struct Rng; s::Int; end
@inline lcg!(r::Rng) = r.s = (r.s * 1103515245 + 12345) & 0x7fffffff

# Node indices are 0-based; storage is index + 1.
function gen!(t::Tree, r::Rng, depth::Int)::Int
    k = (lcg!(r) >> 8) % 10
    if k < 2 || depth == 0
        m = (lcg!(r) >> 8) % 8
        return m < 3 ? push!(t, OP_VAR, 0, 0, 0.0) : push!(t, OP_CONST, 0, 0, LEAF[m-2])
    end
    a = gen!(t, r, depth - 1)
    b = k < 8 ? gen!(t, r, depth - 1) : 0
    return push!(t, KINDS[k+1], a, b, 0.0)
end

@inline is_const(s::Tree, i::Int, c::Float64) = s.op[i+1] == OP_CONST && s.cv[i+1] == c

@inline function push!(s::Tree, kind::Int, a::Int, b::Int, c::Float64)::Int
    n = s.cnt
    s.cnt = n + 1
    s.op[n+1] = kind % UInt8
    s.a[n+1] = a % UInt8
    s.b[n+1] = b % UInt8
    s.cv[n+1] = c
    return n
end

function simp_node!(s::Tree, kind::Int, cv::Float64, l::Int, r::Int)::Int
    if kind == OP_CONST
        return push!(s, OP_CONST, 0, 0, cv)
    elseif kind == OP_VAR
        return push!(s, OP_VAR, 0, 0, 0.0)
    elseif kind == OP_ADD
        is_const(s, l, 0.0) && return r
        is_const(s, r, 0.0) && return l
        (s.op[l+1] == OP_CONST && s.op[r+1] == OP_CONST) && return push!(s, OP_CONST, 0, 0, s.cv[l+1] + s.cv[r+1])
        return push!(s, OP_ADD, l, r, 0.0)
    elseif kind == OP_SUB
        is_const(s, r, 0.0) && return l
        (s.op[l+1] == OP_CONST && s.op[r+1] == OP_CONST) && return push!(s, OP_CONST, 0, 0, s.cv[l+1] - s.cv[r+1])
        l == r && return push!(s, OP_CONST, 0, 0, 0.0)
        return push!(s, OP_SUB, l, r, 0.0)
    elseif kind == OP_MUL
        (is_const(s, l, 0.0) || is_const(s, r, 0.0)) && return push!(s, OP_CONST, 0, 0, 0.0)
        is_const(s, l, 1.0) && return r
        is_const(s, r, 1.0) && return l
        (s.op[l+1] == OP_CONST && s.op[r+1] == OP_CONST) && return push!(s, OP_CONST, 0, 0, s.cv[l+1] * s.cv[r+1])
        return push!(s, OP_MUL, l, r, 0.0)
    elseif kind == OP_NEG
        s.op[l+1] == OP_CONST && return push!(s, OP_CONST, 0, 0, -s.cv[l+1])
        s.op[l+1] == OP_NEG && return Int(s.a[l+1])
        return push!(s, OP_NEG, l, 0, 0.0)
    end
    is_const(s, l, 0.0) && return push!(s, OP_CONST, 0, 0, 0.0)
    return push!(s, OP_SIN, l, 0, 0.0)
end

function simplify!(t::Tree, s::Tree, rep::Vector{Int})
    s.cnt = 0
    for i in 0:t.cnt-1
        rep[i+1] = simp_node!(s, Int(t.op[i+1]), t.cv[i+1], rep[t.a[i+1]+1], rep[t.b[i+1]+1])
    end
end

# Sine and cosine without a branch, so that all points go through it side by side: the quarter turns are
# taken off (pi/2 in two parts, exact for |x| < 1e6), then come polynomials on [-pi/4, pi/4].
@inline function sin_cos(x::Float64)
    n = round(x * 0.6366197723675814)
    r = muladd(-n, 6.123233995736766e-17, muladd(-n, 1.5707963267948966, x))
    z = r * r
    s = r + r * z * evalpoly(z, (-1.66666666666666324348e-01, 8.33333333332248946124e-03, -1.98412698298579493134e-04,
                                 2.75573137070700676789e-06, -2.50507602534068634195e-08, 1.58969099521155010221e-10))
    c = evalpoly(z, (1.0, -0.5, 4.16666666666666019037e-02, -1.38888888888741095749e-03, 2.48015872894767294178e-05,
                     -2.75573143513906633035e-07, 2.08757232129817482790e-09, -1.13596475577881948265e-11))
    q = unsafe_trunc(Int, n)
    a, b = ifelse(isodd(q), c, s), ifelse(isodd(q), s, c)
    return ifelse(q & 2 != 0, -a, a), ifelse((q + 1) & 2 != 0, -b, b)
end

# Value and derivative of every node at all the points; those of one node stand side by side.
function eval_duals!(t::Tree, ev::Matrix{Float64}, ed::Matrix{Float64})
    @inbounds for i in 1:t.cnt
        k, a, b = t.op[i], t.a[i] + 1, t.b[i] + 1
        if k == OP_CONST
            c = t.cv[i]
            @simd ivdep for p in 1:LANES
                ev[p, i], ed[p, i] = c, 0.0
            end
        elseif k == OP_VAR
            @simd ivdep for p in 1:LANES
                ev[p, i], ed[p, i] = (p - 4) / 4.0, 1.0
            end
        elseif k == OP_ADD
            @simd ivdep for p in 1:LANES
                ev[p, i], ed[p, i] = ev[p, a] + ev[p, b], ed[p, a] + ed[p, b]
            end
        elseif k == OP_SUB
            @simd ivdep for p in 1:LANES
                ev[p, i], ed[p, i] = ev[p, a] - ev[p, b], ed[p, a] - ed[p, b]
            end
        elseif k == OP_MUL
            @simd ivdep for p in 1:LANES
                u, v = ev[p, a], ev[p, b]
                ev[p, i], ed[p, i] = u * v, u * ed[p, b] + ed[p, a] * v
            end
        elseif k == OP_NEG
            @simd ivdep for p in 1:LANES
                ev[p, i], ed[p, i] = -ev[p, a], -ed[p, a]
            end
        else
            @simd ivdep for p in 1:LANES
                u, v = sin_cos(ev[p, a])
                ev[p, i], ed[p, i] = u, v * ed[p, a]
            end
        end
    end
end

# One step of all trajectories of y' = -lam (y - sin t) + cos(t) / 2: they share the time, and so the forcing.
function rk4_step!(t::Float64, h::Float64, yv::Vector{Float64}, yd::Vector{Float64})
    hh, h6 = 0.5 * h, h / 6.0
    s1, s2, s4 = sin(t), sin(t + hh), sin(t + h)
    c1, c2, c4 = 0.5 * cos(t), 0.5 * cos(t + hh), 0.5 * cos(t + h)
    @inbounds @simd ivdep for j in 1:TRAJ
        lam, v, d = 10.0 + (j - 1) * 0.25, yv[j], yd[j]
        v1 = v - s1
        k1v, k1d = c1 - lam * v1, -(lam * d + v1)
        v2 = v + k1v * hh - s2
        k2v, k2d = c2 - lam * v2, -(lam * (d + k1d * hh) + v2)
        v3 = v + k2v * hh - s2
        k3v, k3d = c2 - lam * v3, -(lam * (d + k2d * hh) + v3)
        v4 = v + k3v * h - s4
        k4v, k4d = c4 - lam * v4, -(lam * (d + k3d * h) + v4)
        yv[j] = v + (((k1v + k2v * 2.0) + k3v * 2.0) + k4v) * h6
        yd[j] = d + (((k1d + k2d * 2.0) + k3d * 2.0) + k4d) * h6
    end
end

differs(a::Float64, b::Float64) = abs(a - b) > 0.000000001 * (1.0 + abs(a))

function compute()::Int
    r = Rng(20240611)
    t, s = Tree(), Tree()
    rep = zeros(Int, MAXN)
    ev, ed, sev, sed = (Matrix{Float64}(undef, LANES, MAXN) for _ in 1:4)
    orig_nodes, simp_nodes, mismatch = 0, 0, 0
    acc_v, acc_d = 0.0, 0.0
    for _ in 1:EXPRS
        t.cnt = 0
        gen!(t, r, 4)
        simplify!(t, s, rep)
        orig_nodes += t.cnt
        simp_nodes += s.cnt
        eval_duals!(t, ev, ed)
        eval_duals!(s, sev, sed)
        root, simple = t.cnt, rep[t.cnt] + 1
        for p in 1:POINTS
            mismatch += differs(ev[p, root], sev[p, simple]) + differs(ed[p, root], sed[p, simple])
            acc_v += sev[p, simple]
            acc_d += sed[p, simple]
        end
    end

    yv, yd = ones(TRAJ), zeros(TRAJ)
    for k in 0:STEPS-1
        rk4_step!(k * 0.002, 0.002, yv, yd)
    end
    sum_y, sum_dy = 0.0, 0.0
    for j in 1:TRAJ
        sum_y += yv[j]
        sum_dy += yd[j]
    end

    q = floor(Int, acc_v * 10000.0)
    qd = floor(Int, acc_d * 10000.0)
    y1 = floor(Int, sum_y * 1000000.0)
    y2 = floor(Int, sum_dy * 1000000000.0)
    return orig_nodes + simp_nodes * 7 + mismatch * 13 + q * 3 + qd * 5 + y1 * 11 + y2 * 17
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
