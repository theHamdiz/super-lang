"""19_distributed_raft_wal_kv - single-process Raft log replication (leader + 2 followers):
CRC32-protected WAL records, lossy/corrupting virtual links, majority commit, KV state machine."""

from binascii import crc32
from struct import Struct

MOD = 1_000_000_007
TICKS, DRAIN, REC, BATCH, KEYS = 6000, 200, 20, 4, 512
DROP_PCT, ACK_DROP_PCT, CORRUPT_PCT = 35, 15, 3
CAP = TICKS * REC

RECORD = Struct(">5I")  # number, term, key, value, checksum of these
read, write = RECORD.unpack_from, RECORD.pack_into


def numbers(s):
    while True:
        s = s * 48271 % 2147483647
        yield s


class Node:
    __slots__ = "wal", "kv", "len", "applied", "match", "next"

    def __init__(self):
        self.wal = bytearray(CAP)
        self.kv = [0] * KEYS
        self.len = self.applied = self.match = 0
        self.next = 1

    def apply_upto(self, upto):
        wal = self.wal
        for o in range(self.applied * REC, upto * REC, REC):
            _, _, key, value, crc = read(wal, o)
            if crc32(wal[o:o + 16]) == crc:
                self.kv[key % KEYS] = value
        self.applied = max(self.applied, upto)


def main():
    rand = numbers(19019)
    nodes = leader, *followers = Node(), Node(), Node()
    log = leader.wal
    commit = sent = dropped = crc_rejects = acks_lost = 0
    for t in range(TICKS + DRAIN):
        if t < TICKS:
            o = leader.len * REC
            leader.len += 1
            write(log, o, leader.len, 1, next(rand) % KEYS, next(rand) % 1000000, 0)
            log[o + 16:o + 20] = crc32(log[o:o + 16]).to_bytes(4)
        leader_commit = commit
        for f in followers:
            start = (f.next - 1) * REC
            size = min(leader.len * REC - start, BATCH * REC)
            if size <= 0:
                continue
            drop, corrupt, lose_ack = next(rand) % 100, next(rand) % 100, next(rand) % 100
            sent += 1
            if drop < DROP_PCT:
                dropped += 1
                continue
            msg = log[start:start + size]
            if corrupt < CORRUPT_PCT:
                msg[next(rand) % size] ^= 0x5A
            for o in range(0, size, REC):
                idx, _, _, _, crc = read(msg, o)
                if crc32(msg[o:o + 16]) != crc:
                    crc_rejects += 1
                    break
                if idx == f.len + 1:
                    f.wal[f.len * REC:idx * REC] = msg[o:o + REC]
                    f.len = idx
                elif idx > f.len + 1:
                    break
            f.apply_upto(min(leader_commit, f.len))
            if lose_ack < ACK_DROP_PCT:
                acks_lost += 1
                continue
            f.match = max(f.match, f.len)
            f.next = f.len + 1
        commit = max(commit, sorted((leader.len, followers[0].match, followers[1].match))[1])
        leader.apply_upto(commit)

    results = [n.len for n in nodes] + [commit] + [n.applied for n in nodes]
    results += sent, dropped, crc_rejects, acks_lost
    for n in nodes:
        d = 0
        for v in n.kv:
            d = (d * 131 + v) % MOD
        results.append(d)
    results += [crc32(n.wal[:n.len * REC]) for n in nodes[:2]]
    cs = 0
    for v in results:
        cs = (cs * 131 + v) % MOD
    print(f"CHECKSUM={cs}")


main()
