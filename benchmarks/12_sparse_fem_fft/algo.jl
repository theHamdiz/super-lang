# 12_sparse_fem_fft - 128x128 reaction-Poisson CSR, Jacobi-PCG x20, 2D FFT low-pass bank (Julia)
# Run: julia -O3 --check-bounds=no algo.jl

const G = 128
const N = 16384
const ITERS = 20

# Every matrix entry is a multiple of 1/4, so a Float32 holds it exactly; a column number fits 16 bits.
struct System
    indptr::Vector{Int32}
    indices::Vector{UInt16}
    values::Vector{Float32}
    diag::Vector{Float32}
end

# 0-based CSR columns, 1-based storage (index + 1).
function build_system()
    indptr, indices = zeros(Int32, N + 1), Vector{UInt16}(undef, 5N)
    values, diag = Vector{Float32}(undef, 5N), Vector{Float32}(undef, N)
    nz = 0
    @inbounds for i in 0:N-1
        col = i % G
        d = 4.0f0 + (i * 37 % 11) * 0.25f0
        diag[i+1] = d
        for (there, j, v) in ((i >= G, i - G, -1.0f0), (col > 0, i - 1, -1.0f0), (true, i, d),
                              (col < G - 1, i + 1, -1.0f0), (i < N - G, i + G, -1.0f0))
            there || continue
            nz += 1
            indices[nz], values[nz] = j, v
        end
        indptr[i+2] = nz
    end
    return System(indptr, indices, values, diag)
end

function matvec!(out, m::System, x)
    @inbounds for r in 1:N
        s = 0.0
        for k in m.indptr[r]+1:m.indptr[r+1]
            s += m.values[k] * x[m.indices[k]+1]
        end
        out[r] = s
    end
end

function dot(a, b)
    s = 0.0
    @inbounds @simd for i in 1:N
        s += a[i] * b[i]
    end
    return s
end

# Solves A x = r from x = 0; r becomes the residual. `ap` holds A p, then the preconditioned residual z.
function pcg!(x, r, p, ap, m::System)
    diag = m.diag
    @inbounds for i in 1:N
        p[i] = ap[i] = r[i] / diag[i]
    end
    rz = dot(r, ap)
    for _ in 1:ITERS
        matvec!(ap, m, p)
        alpha = rz / dot(p, ap)
        @inbounds @simd ivdep for i in 1:N
            x[i] += alpha * p[i]
            r[i] -= alpha * ap[i]
            ap[i] = r[i] / diag[i]
        end
        rz_new = dot(r, ap)
        beta = rz_new / rz
        @inbounds @simd ivdep for i in 1:N
            p[i] = ap[i] + beta * p[i]
        end
        rz = rz_new
    end
    return dot(r, r)
end

const BITREV = [bitreverse(UInt8(i)) >> 1 for i in 0:G-1]
const TWIDDLES = [cispi(-k / half) for half in (1, 2, 4, 8, 16, 32, 64) for k in 0:half-1]

# Two levels of the radix-2 FFT at once on four whole columns, `half` numbers apart, the first one after `a`:
# u is the turn of the first level, w that of the second, which has a quarter turn more for the other half.
function butterflies!(re, im, a, half, u, w)
    ur, ui, wr, wi = real(u), imag(u), real(w), imag(w)
    @inbounds @simd ivdep for i in a+1:a+G
        j, k, l = i + half, i + 2half, i + 3half
        br, bi = re[j] * ur - im[j] * ui, re[j] * ui + im[j] * ur
        dr, di = re[l] * ur - im[l] * ui, re[l] * ui + im[l] * ur
        er, ei, fr, fi = re[i] + br, im[i] + bi, re[i] - br, im[i] - bi
        gr, gi, hr, hi = re[k] + dr, im[k] + di, re[k] - dr, im[k] - di
        tr, ti = gr * wr - gi * wi, gr * wi + gi * wr
        sr, si = hr * wi + hi * wr, hi * wi - hr * wr
        re[i], im[i] = er + tr, ei + ti
        re[j], im[j] = fr + sr, fi + si
        re[k], im[k] = er - tr, ei - ti
        re[l], im[l] = fr - sr, fi - si
    end
end

# Transforms every line of a square and turns the square over: the lines of the result are the columns.
function fft_lines!(out_re, out_im, re, im)
    @inbounds for i in 0:2:G-1
        from, to = BITREV[i+1] + 1, i * G
        for j in 1:G
            k = (j - 1) * G + from
            ar, ai, br, bi = re[k], im[k], re[k+G÷2], im[k+G÷2]
            out_re[to+j], out_im[to+j] = ar + br, ai + bi   # the first level, where nothing is turned
            out_re[to+G+j], out_im[to+G+j] = ar - br, ai - bi
        end
    end
    half = 2
    while half < G
        for k in 0:half-1, a in k:4half:G-1
            butterflies!(out_re, out_im, a * G, half * G, TWIDDLES[half+k], TWIDDLES[2half+k])
        end
        half *= 4
    end
end

function compute()::Int
    x, r, p, ap = zeros(N), Vector{Float64}(undef, N), Vector{Float64}(undef, N), Vector{Float64}(undef, N)
    for i in 0:N-1
        r[i+1] = ((i * 7 + i ÷ G * 13) % 17 - 8) / 8.0
    end
    res = sqrt(pcg!(x, r, p, ap, build_system()))
    norm = sqrt(dot(x, x))

    # The solver is done: its vectors take the spectrum of x, and the parts of every filtered copy.
    fill!(r, 0.0)
    fft_lines!(p, ap, x, r)
    fft_lines!(x, r, p, ap)
    tre, tim = similar(x), similar(x)
    energy, corner = 0.0, 0.0
    for cut in (64, 256, 1024)
        @inbounds for ky in 0:G-1
            fy = min(ky, G - ky)
            @simd ivdep for kx in 0:G-1
                fx = min(kx, G - kx)
                k = ky * G + kx + 1
                kept = fx * fx + fy * fy <= cut
                p[k], ap[k] = ifelse(kept, x[k] / N, 0.0), ifelse(kept, r[k] / N, 0.0)
            end
        end
        # With the parts exchanged it is the inverse transform.
        fft_lines!(tim, tre, ap, p)
        fft_lines!(ap, p, tim, tre)
        energy += dot(p, p)
        corner += p[1] + p[N÷2+G÷2+1] + p[N]
    end

    return floor(Int, norm * 1000000.0) + floor(Int, energy * 1000.0) +
           floor(Int, corner * 1000000.0) + floor(Int, res * 1000000000.0)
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
