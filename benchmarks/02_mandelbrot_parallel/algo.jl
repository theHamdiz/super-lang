# 02_mandelbrot_parallel — 1024×1024, maxiter 128, threaded rows (Julia 1.13)
# Run: julia -O3 --check-bounds=no -t auto algo.jl

const W = 1024
const H = 1024
const MAXIT = 128

const LANES = 16

@inline lanes(f::F) where {F} = ntuple(f, Val(LANES))

# Row `y`, LANES points at a time: the loops over the lanes become vector instructions.
function row_iters(y::Int)::Int
    cy = (y / H) * 2.0 - 1.0
    total = 0
    for x in 0:LANES:W-1
        cx = lanes(k -> ((x + k - 1) / W) * 3.5 - 2.5)
        zx = zy = lanes(k -> 0.0)
        for _ in 1:MAXIT
            # A point that has left the circle never comes back, so it needs no mark.
            inside = 0
            for k in 1:LANES
                inside += zx[k] * zx[k] + zy[k] * zy[k] <= 4.0
            end
            inside == 0 && break
            total += inside
            zx, zy = let zx = zx, zy = zy
                lanes(k -> zx[k] * zx[k] - zy[k] * zy[k] + cx[k]), lanes(k -> 2.0 * zx[k] * zy[k] + cy)
            end
        end
    end
    return total
end

function compute()::Int
    rows = Vector{Int}(undef, H)
    Threads.@threads :static for y in 0:H-1
        @inbounds rows[y+1] = row_iters(y)
    end
    return sum(rows)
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
