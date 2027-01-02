#!/usr/bin/env python3
"""20_end_to_end_lakehouse_service - in-process pipeline:
ingest JSONL customers + CSV order batches -> filter/join/group -> fixed-point GD linear fit on the
per-product aggregates -> serve HTTP-like request bytes (bearer-token check via SHA-256, Merkle root of
the group table in every response) -> checksum of response bytes."""
from binascii import crc32
from itertools import chain
from math import sumprod
from _sha2 import sha256  # what hashlib gives without OpenSSL, and quicker to load

MOD = 1_000_000_007
P = 2147483647
NCUST, NPROD, NREG, NTIER = 500, 50, 8, 4
NGRP = NREG * NTIER
BATCHES, ROWS_PB, NREQ, NCLIENT, ITERS = 6, 4000, 3000, 8, 400
LANES = 1000


def random_blocks(rng):
    """The random numbers in blocks of LANES, worked out side by side in one big integer with 64 bits for each."""
    ones = int.from_bytes(b"\1\0\0\0\0\0\0\0" * LANES, "little")
    low = P * ones
    state = 0
    for lane in range(LANES):
        rng = rng * 48271 % P
        state |= rng << 64 * lane
    jump = pow(48271, LANES, P)
    while True:
        yield memoryview(state.to_bytes(8 * LANES, "little")).cast("Q")
        # The products modulo 2^31 - 1: the bits above the 31st count once more from below.
        state *= jump
        state = (state & low) + (state >> 31 & low)
        state = state + (state + ones >> 31 & ones) & low


def ingest_customers(rand):
    text = "".join([f'{{"id":{i * 7919 % NCUST},"region":{r % NREG},"tier":{t % NTIER}}}\n'
                    for i, r, t in zip(range(NCUST), rand, rand)])
    region_of, tier_of = [0] * NCUST, [0] * NCUST
    lines = text.splitlines()
    for line in lines:
        cust, region, tier = [int(field.rpartition(":")[2]) for field in line[:-1].split(",")]
        region_of[cust], tier_of[cust] = region, tier
    return len(lines), region_of, tier_of


def write_orders(first, rand):
    rows = zip(range(first, first + ROWS_PB), rand, rand, rand, rand, rand)
    return "order_id,cust_id,product,qty,price_cents\n" + "".join([
        f"{oid},{c % NCUST if nf % 100 else ""},{(product := p % NPROD)},{q % 9},{100 + product * 37 + extra % 200}\n"
        for oid, nf, c, p, q, extra in rows])


def root_of(leaves):
    """Merkle root"""
    level = [sha256(leaf).digest() for leaf in leaves]
    while len(level) > 1:
        level = [sha256(a + b).digest() for a, b in zip(level[::2], level[1::2])]
    return level[0]


def number(s):
    return int(s) if s.isdigit() else -1


def main():
    rand = chain.from_iterable(random_blocks(20020))
    ncust, region_of, tier_of = ingest_customers(rand)

    # ---- ingest + filter/join/group order batches (CSV) ----
    grp_cnt, grp_qty, grp_rev = [0] * NGRP, [0] * NGRP, [0] * NGRP
    prod_cnt, prod_rev, prod_price = [0] * NPROD, [0] * NPROD, [0] * NPROD
    reg_prod_rev = [0] * (NREG * NPROD)
    rows = null_cust = bad_qty = valid = 0
    for batch in range(BATCHES):
        lines = write_orders(batch * ROWS_PB, rand).splitlines()
        rows += len(lines) - 1
        for line in lines[1:]:
            _, cust, p, qty, price = line.split(",")
            if not cust:
                null_cust += 1
                continue
            qty = int(qty)
            if qty <= 0:
                bad_qty += 1
                continue
            valid += 1
            cust = int(cust)
            p = int(p)
            price = int(price)
            rev = qty * price
            region = region_of[cust]
            g = region * NTIER + tier_of[cust]
            grp_cnt[g] += 1
            grp_qty[g] += qty
            grp_rev[g] += rev
            prod_cnt[p] += 1
            prod_rev[p] += rev
            prod_price[p] += price
            reg_prod_rev[region * NPROD + p] += rev

    # ---- fit y = w*x + b (w in Q16) by gradient descent on per-product aggregates ----
    mean_price = [s // c // 16 if c else 0 for s, c in zip(prod_price, prod_cnt)]
    xs = [x for x, c in zip(mean_price, prod_cnt) if c]
    ys = [s // c // 16 for s, c in zip(prod_rev, prod_cnt) if c]
    w = bias = 0

    def predict(xs):  # rounded toward zero; no x is negative
        return [(w * x >> 16) + bias for x in xs] if w >= 0 else [bias - (-w * x >> 16) for x in xs]

    for _ in range(ITERS):
        errs = [a - y for a, y in zip(predict(xs), ys)]
        w -= int(sumprod(errs, xs) * 65536 / (len(xs) * 8000))
        bias -= int(sum(errs) / (len(xs) * 4))
    loss = sum([(a - y) ** 2 for a, y in zip(predict(xs), ys)])
    forecast = [max(y, 0) * 16 for y in predict(mean_price)]

    root = root_of([b"".join([v.to_bytes(8) for v in leaf]) for leaf in zip(range(NGRP), grp_cnt, grp_qty, grp_rev)])
    root_hex = root.hex()
    tokens = [sha256(b"key-%d" % k).hexdigest()[:16] for k in range(NCLIENT)]

    # ---- serve ----
    ok200 = un401 = nf404 = total_bytes = resp_cs = 0
    for _, k, p, region, bad, at in zip(range(NREQ), rand, rand, rand, rand, rand):
        k %= NCLIENT
        token = tokens[k]
        if bad % 100 < 8:
            token = f"{token[:at % 16]}z{token[at % 16 + 1:]}"
        req = (f"GET /v1/product/{p % 60}?region={region % NREG} HTTP/1.1\r\nHost: lake\r\nX-Client: {k}\r\n"
               f"Authorization: Bearer {token}\r\n\r\n")
        # server side: parse the request
        status, body = "400 Bad Request", '{"error":"bad request"}'
        if req.startswith("GET /v1/product/"):
            query = req.find("?region=", 16)
            end = req.find(" ", query)
            client = req.find("X-Client: ", end) + 10
            bearer = req.find("Bearer ", end) + 7
            if client >= 10 and bearer >= 7:
                p, region = number(req[16:query]), number(req[query + 8:end])
                k = number(req[client:req.find("\r", client)])
                if not (0 <= k < NCLIENT and req.startswith(tokens[k], bearer)):
                    status, body = "401 Unauthorized", '{"error":"unauthorized"}'
                    un401 += 1
                elif not (0 <= p < NPROD and 0 <= region < NREG and prod_cnt[p]):
                    status, body = "404 Not Found", '{"error":"not found"}'
                    nf404 += 1
                else:
                    status = "200 OK"
                    body = (f'{{"product":{p},"region":{region},"orders":{prod_cnt[p]},"revenue":{prod_rev[p]},'
                            f'"region_revenue":{reg_prod_rev[region * NPROD + p]},"forecast":{forecast[p]},'
                            f'"root":"{root_hex}"}}')
                    ok200 += 1
        resp = f"HTTP/1.1 {status}\r\nContent-Length: {len(body)}\r\n\r\n{body}".encode()
        total_bytes += len(resp)
        resp_cs = (resp_cs * 131 + crc32(resp)) % MOD

    # ---- checksum ----
    values = [ncust, rows, null_cust, bad_qty, valid]
    for group in zip(grp_cnt, grp_qty, grp_rev):
        values += group
    for product in zip(prod_cnt, prod_rev):
        values += product
    values += (w, bias, loss, *root, ok200, un401, nf404, total_bytes, resp_cs)
    cs = 0
    for v in values:
        cs = (cs * 131 + v) % MOD
    print(f"CHECKSUM={cs}")


main()
