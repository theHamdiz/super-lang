# 05_parallel_mapreduce — 64 KiB corpus, word + 3-gram frequencies: one table per part, merged (Julia 1.13)
# Run: julia -O3 --check-bounds=no -t auto algo.jl

const CORPUS = 65536
const BUCKETS = 65536
const PARTS = 32
const WORDS = ("alpha", "bravo", "charlie", "delta", "echo",
               "foxtrot", "golf", "hotel", "india", "juliet")

@inline lcg(r::Int) = (r * 1103515245 + 12345) & 0x7fffffff

# FNV-1a of `n` bytes from `start`.
@inline function hash_bytes(text::Vector{UInt8}, start::Int, n::Int)::UInt32
    h = 0x811c9dc5
    @inbounds for i in start:start+n-1
        h = (h ⊻ text[i]) * 0x01000193
    end
    return h
end

# Add to the count of `key`. The upper half of an entry is the key, the lower the count; 0 is free.
@inline function bump!(tab::Vector{UInt64}, key::UInt32, add::UInt32)
    at = key % BUCKETS
    @inbounds while tab[at+1] != 0 && (tab[at+1] >> 32) % UInt32 != key
        at = (at + 1) % BUCKETS
    end
    @inbounds tab[at+1] = UInt64(key) << 32 | (tab[at+1] % UInt32 + add)
    return nothing
end

@inline isletter8(b::UInt8) = UInt8('a') <= b <= UInt8('z')

# Count the words of text[lo:hi-1] and their first three letters.
function scan!(tab::Vector{UInt64}, text::Vector{UInt8}, lo::Int, hi::Int)
    i = lo
    @inbounds while i < hi
        while i < hi && !isletter8(text[i])
            i += 1
        end
        start = i
        while i < hi && isletter8(text[i])
            i += 1
        end
        len = i - start
        len > 0 && bump!(tab, hash_bytes(text, start, len), 0x00000001)
        len >= 3 && bump!(tab, hash_bytes(text, start, 3) ⊻ 0x00c0ffee, 0x00000001)
    end
    return nothing
end

# Add the counts of a part to `merged` and clear its table. Most groups of eight places are empty.
function merge!(merged::Vector{UInt64}, tab::Vector{UInt64})
    @inbounds for group in 1:8:BUCKETS
        used = zero(UInt64)
        @simd for k in group:group+7
            used |= tab[k]
        end
        used == 0 && continue
        for k in group:group+7
            entry = tab[k]
            entry != 0 && bump!(merged, (entry >> 32) % UInt32, entry % UInt32)
            tab[k] = 0
        end
    end
    return nothing
end

function make_corpus()::Vector{UInt8}
    text = fill(UInt8('x'), CORPUS)
    rng = 370945
    off = 0
    while off + 16 < CORPUS
        rng = lcg(rng)
        w = codeunits(WORDS[rng % 10 + 1])
        copyto!(text, off + 1, w, 1, length(w))
        off += length(w) + 1
        text[off] = UInt8(' ')
    end
    return text
end

function summarize(tab::Vector{UInt64})::Int
    total = best = best_key = 0
    for entry in tab
        entry == 0 && continue
        key = Int(entry >> 32)
        count = Int(entry % UInt32)
        total += count
        if count > best || (count == best && key < best_key)
            best = count
            best_key = key
        end
    end
    return total ⊻ (best * 1315423911) ⊻ best_key
end

function compute()::Int
    text = make_corpus()
    # Starting tasks takes longer than counting a part, so the parts are counted one after the other.
    tab = zeros(UInt64, BUCKETS)
    merged = zeros(UInt64, BUCKETS)
    part = CORPUS ÷ PARTS
    for p in 0:PARTS-1
        scan!(tab, text, p * part + 1, (p + 1) * part + 1)
        merge!(merged, tab)
    end
    summarize(merged)

    # The parts may cut words, so the checksum comes from one more pass over the whole text.
    scan!(tab, text, 1, CORPUS + 1)
    return summarize(tab)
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
