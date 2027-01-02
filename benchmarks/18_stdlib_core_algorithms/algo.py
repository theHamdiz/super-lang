"""18_stdlib_core_algorithms - one checksum from four std-style kernels:
(A) field extraction with a KMP automaton over 3000 generated log lines,
(B) strict UTF-8 validation/counting over 60 documents (some corrupted),
(C) SQL-ish filter / group-by / order-by-limit over 6000 rows x 24 queries,
(D) HM-style type unification (union-find, iterative) over 8504 type nodes."""

from itertools import islice

MOD = 1_000_000_007
NL, NDOC, PERDOC, NR, NQ = 3000, 60, 200, 6000, 24
NVARS, NCOMP, NCON = 2500, 6000, 5000
NTOT = NVARS + 4 + NCOMP


def numbers(s):
    while True:
        s = s * 48271 % 2147483647
        yield s


rand = numbers(18018)
cs = 0


def fold(*values):
    global cs
    for v in values:
        cs = (cs * 131 + v) % MOD


# ---------- (A) log extraction ----------
def build_dfa(needle):
    """The first and the last state of the KMP automaton: a state is the list of the states that follow it."""
    states = [[] for _ in range(len(needle) + 1)]
    states[0].extend([states[0]] * 256)
    back = states[0]
    for j, byte in enumerate(needle):
        if j:
            states[j].extend(back)
            back = back[byte]
        states[j][byte] = states[j + 1]
    return states[0], states[-1]


def extract(line, dfa):
    """The number after the first needle that digits follow, or -1"""
    start, last = dfa
    state = start
    rest = iter(line)
    for b in rest:
        state = state[b]
        if state is last:
            v = -1
            for b in rest:
                if not 48 <= b <= 57:
                    break
                v = b - 48 if v < 0 else v * 10 + b - 48
            if v >= 0:
                return v
            state = start[b]
    return -1


def part_a():
    levels = "INFO", "WARN", "ERROR", "DEBUG"
    codes = 200, 201, 204, 301, 400, 401, 404, 500, 503
    two = [f"{i:02}" for i in range(100)]
    d_status, d_took, d_user = build_dfa(b"status="), build_dfa(b"took="), build_dfa(b"user=")
    cls = [0] * 8
    tooks = []
    user_sum = bad = total = 0
    for i, mo, dd, hh, mi, ss, lv, svc, uid, sidx, ms in zip(range(NL), *[rand] * 10):
        status = "abc" if i % 13 == 5 else codes[sidx % 9]
        took = f" took={ms % 3000}ms" if i % 17 != 3 else ""
        line = (f"2026-{two[1 + mo % 12]}-{two[1 + dd % 28]} {two[hh % 24]}:{two[mi % 60]}:{two[ss % 60]} "
                f"{levels[lv % 4]} svc-{two[svc % 100]} user={uid % 100000} status={status}{took}").encode()
        st = extract(line, d_status)
        if st < 0:
            bad += 1
        else:
            cls[st // 100] += 1
        tk = extract(line, d_took)
        if tk >= 0:
            tooks.append(tk)
        user_sum += extract(line, d_user)
        total += len(line) + 1
    fold(*cls, sum(tooks), max(tooks), len(tooks), user_sum, bad, total)


# ---------- (B) UTF-8 ----------
def part_b():
    spans = (0, 128), (128, 1920), (2048, 53248), (65536, 1048576)
    badb = 0x80, 0xC0, 0xC1, 0xF5, 0xFF, 0xE0
    valid_docs = total_cp = 0
    for d in range(NDOC):
        chars = []
        for _, cat, r in zip(range(PERDOC), rand, rand):
            low, span = spans[cat % 4]
            chars.append(chr(low + r % span))
        doc = bytearray("".join(chars).encode())
        if d % 5 == 2:
            p = next(rand) % len(doc)
            doc[p] = badb[next(rand) % 6]
        try:
            ok, cnt = 1, len(doc.decode())
        except UnicodeDecodeError:
            ok, cnt = 0, 0
        fold(ok, cnt, len(doc))
        valid_docs += ok
        total_cp += cnt
    fold(valid_docs, total_cp)


# ---------- (C) SQL-ish ----------
def part_c():
    depts = [[] for _ in range(16)]
    for _, g, age, sal, act in zip(range(NR), *[rand] * 4):
        depts[g % 16].append((18 + age % 50, 30000 + sal % 90000, act % 10 != 0))
    for age_lo, sal_max, need in islice(zip(rand, rand, rand), NQ):
        age_lo, sal_max, need = 18 + age_lo % 30, 40000 + sal_max % 80000, need % 2
        groups = []
        for g, rows in enumerate(depts):
            hits = [(age, sal) for age, sal, act in rows if age >= age_lo and sal < sal_max and act >= need]
            if len(hits) >= 5:
                groups.append((-sum([sal for _, sal in hits]), g, len(hits), max(hits)[0]))
        groups.sort()
        for total, g, cnt, oldest in groups[:3]:
            fold(g, cnt, -total, oldest, -total // ((g + 1) * 1000))
        for _ in range(3 - len(groups)):
            fold(999)


# ---------- (D) HM unification ----------
def part_d():
    # kinds: 0 variable, 1 base, 2 compound
    kind = [0] * NVARS + [1] * 4 + [2] * NCOMP
    args = [None] * NVARS + [(c, 0) for c in range(4)]
    args += [(next(rand) % i, next(rand) % i) for i in range(NVARS + 4, NTOT)]
    parent = list(range(NTOT))

    def find(x):
        while (up := parent[x]) != x:
            parent[x] = x = parent[up]
        return x

    unions = fails = 0
    for _, t, x, y in zip(range(NCON), rand, rand, rand):
        stack = [(x % (NTOT if t % 2 else NVARS), y % NTOT)]
        while stack:
            x, y = stack.pop()
            x, y = find(x), find(y)
            if x == y:
                continue
            kx, ky = kind[x], kind[y]
            if kx == 0:
                parent[x] = y
            elif ky == 0:
                parent[y] = x
            elif kx != ky or kx == 1 and args[x] != args[y]:
                fails += 1
                break
            else:
                parent[y] = x
                if kx == 2:
                    stack += zip(args[x], args[y])
            unions += 1
    roots = [find(i) for i in range(NTOT)]
    fold(fails, unions)
    fold(*[r * 3 + kind[r] for r in roots])
    fold(sum([r == i for i, r in enumerate(roots)]))


part_a()
part_b()
part_c()
part_d()
print(f"CHECKSUM={cs}")
