# 19_distributed_raft_wal_kv — single-process Raft log replication (leader + 2 followers):
# CRC32-protected WAL records, lossy/corrupting virtual links, majority commit, KV state machine. (Julia 1.13)
# Run: julia -O3 --check-bounds=no algo.jl

const MOD = 1_000_000_007
const TICKS, DRAIN, REC, BATCH, KEYS = 6000, 200, 20, 4, 512
const DROP_PCT, ACK_DROP_PCT, CORRUPT_PCT = 35, 15, 3
const CAP = TICKS * REC

# CRC[b+1, k+1] is the effect of byte b with k more bytes behind it: sixteen bytes at a time.
const CRC = let t = zeros(UInt32, 256, 16)
    for i in 0:255
        c = UInt32(i)
        for _ in 1:8
            c = (c >> 1) ⊻ (-(c & 1) & 0xEDB88320)
        end
        t[i+1, 1] = c
    end
    for k in 2:16, i in 1:256
        c = t[i, k-1]
        t[i, k] = (c >> 8) ⊻ t[(c&0xff)+1, 1]
    end
    t
end

# `o` is a 0-based byte offset into `d`.
load(::Type{T}, d::Vector{UInt8}, o::Int) where {T} = GC.@preserve d unsafe_load(Ptr{T}(pointer(d, o + 1)))
get32(d::Vector{UInt8}, o::Int) = ntoh(load(UInt32, d, o))
put32!(d::Vector{UInt8}, o::Int, v) = GC.@preserve d unsafe_store!(Ptr{UInt32}(pointer(d, o + 1)), hton(v % UInt32))

# The effect of the four bytes of w with k more bytes behind them
@inline word(w::UInt32, k::Int) = @inbounds CRC[(w&0xff)+1, k+4] ⊻ CRC[(w>>8&0xff)+1, k+3] ⊻
                                            CRC[(w>>16&0xff)+1, k+2] ⊻ CRC[(w>>24)+1, k+1]

function crc32(d::Vector{UInt8}, o::Int, n::Int)
    c = 0xFFFFFFFF
    stop = o + n
    while o + 16 <= stop
        c = word(c ⊻ load(UInt32, d, o), 12) ⊻ word(load(UInt32, d, o + 4), 8) ⊻
            word(load(UInt32, d, o + 8), 4) ⊻ word(load(UInt32, d, o + 12), 0)
        o += 16
    end
    @inbounds for i in o+1:stop
        c = CRC[((c⊻d[i])&0xff)+1, 1] ⊻ (c >> 8)
    end
    return ~c
end
intact(d::Vector{UInt8}, o::Int) = crc32(d, o, 16) == get32(d, o + 16)

mutable struct Node
    const wal::Vector{UInt8}
    const kv::Vector{UInt32}
    len::Int
    applied::Int
    match::Int
    next::Int
end
Node() = Node(Vector{UInt8}(undef, CAP), zeros(UInt32, KEYS), 0, 0, 0, 1)

function apply_upto!(n::Node, upto::Int)
    @inbounds while n.applied < upto
        o = n.applied * REC
        if intact(n.wal, o)
            n.kv[get32(n.wal, o + 8)%KEYS+1] = get32(n.wal, o + 12)
        end
        n.applied += 1
    end
end

@inline function draw!(rng::Ref{Int}, m::Int)
    rng[] = rng[] * 48271 % 2147483647
    return rng[] % m
end

fold(cs::Int, v) = (cs * 131 + v) % MOD

function compute()
    rng = Ref(19019)
    nodes = (Node(), Node(), Node())   # the first is the leader
    leader = nodes[1]
    commit = sent = dropped = crc_rejects = acks_lost = 0
    msg = zeros(UInt8, BATCH * REC)
    for t in 0:(TICKS+DRAIN-1)
        if t < TICKS
            o = leader.len * REC
            leader.len += 1
            put32!(leader.wal, o, leader.len)
            put32!(leader.wal, o + 4, 1)
            put32!(leader.wal, o + 8, draw!(rng, KEYS))
            put32!(leader.wal, o + 12, draw!(rng, 1000000))
            put32!(leader.wal, o + 16, crc32(leader.wal, o, 16))
        end
        leader_commit = commit
        for f in (nodes[2], nodes[3])
            size = min(leader.len - f.next + 1, BATCH) * REC
            size <= 0 && continue
            drop, corrupt, lose_ack = draw!(rng, 100), draw!(rng, 100), draw!(rng, 100)
            sent += 1
            if drop < DROP_PCT
                dropped += 1
                continue
            end
            copyto!(msg, 1, leader.wal, (f.next - 1) * REC + 1, size)
            if corrupt < CORRUPT_PCT
                msg[draw!(rng, size)+1] ⊻= 0x5A
            end
            for o in 0:REC:size-1
                if !intact(msg, o)
                    crc_rejects += 1
                    break
                end
                idx = Int(get32(msg, o))
                if idx == f.len + 1
                    copyto!(f.wal, f.len * REC + 1, msg, o + 1, REC)
                    f.len += 1
                elseif idx > f.len + 1
                    break
                end
            end
            apply_upto!(f, min(leader_commit, f.len))
            if lose_ack < ACK_DROP_PCT
                acks_lost += 1
                continue
            end
            f.match = max(f.match, f.len)
            f.next = f.len + 1
        end
        a, b, c = leader.len, nodes[2].match, nodes[3].match
        commit = max(commit, min(a, b), min(max(a, b), c))   # with the median of the three
        apply_upto!(leader, commit)
    end
    cs = 0
    for v in (leader.len, nodes[2].len, nodes[3].len, commit, leader.applied, nodes[2].applied, nodes[3].applied,
              sent, dropped, crc_rejects, acks_lost)
        cs = fold(cs, v)
    end
    for n in nodes
        d = 0
        for v in n.kv
            d = fold(d, v)
        end
        cs = fold(cs, d)
    end
    for n in (leader, nodes[2])
        cs = fold(cs, crc32(n.wal, 0, n.len * REC))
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
