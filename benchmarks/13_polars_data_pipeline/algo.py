"""13_polars_data_pipeline - 64k orders: filter -> inner join -> group_by aggregates -> rolling-mean window"""

from array import array

ROWS = 64000
CUSTOMERS = 2000
KNOWN = 1800
REGIONS = 16


def make_orders(rng):
    """The columns customer, quantity, amount in quarters, amount; and the state of the generator."""
    cust, qty, amtq, amt = array("H"), array("B"), array("H"), array("f")
    for _ in range(ROWS):
        rng = (rng * 1103515245 + 12345) & 0x7FFFFFFF
        cust.append((rng >> 8) % CUSTOMERS)
        rng = (rng * 1103515245 + 12345) & 0x7FFFFFFF
        q = 1 + (rng >> 8) % 9
        rng = (rng * 1103515245 + 12345) & 0x7FFFFFFF
        p = q * ((rng >> 8) % 400)
        qty.append(q)
        amtq.append(p)
        amt.append(p * 0.25)
    return cust, qty, amtq, amt, rng


def main():
    cust, qty, amtq, amt, rng = make_orders(130013)
    # The other side of the join: the group of every customer; the orders of unknown ones go to a group of their own.
    groups = [[] for _ in range(REGIONS + 1)]
    group_of = [groups[REGIONS]] * CUSTOMERS
    for c in range(KNOWN):
        rng = (rng * 1103515245 + 12345) & 0x7FFFFFFF
        group_of[c] = groups[(rng >> 8) % REGIONS]

    for c, q, quarters, a in zip(cust, qty, amtq, amt):
        if a >= 20.0 and q > 1:
            group_of[c].append(quarters)

    unknown = groups.pop()
    joined = sum(map(len, groups))
    cs = len(unknown) + joined + joined * 3
    for r, group in enumerate(groups):
        if not group:
            continue
        amounts = [quarters * 0.25 for quarters in group]
        avg = sum(amounts) / len(group)
        cs += (r + 1) * (sum(group) + 7 * len(group) + int(avg * 1024.0) + 13 * max(group))
        windows = zip(*[amounts[k:] for k in range(8)])
        means = [int((a + b + c + d + e + f + g + h) / 8.0 * 1024.0) for a, b, c, d, e, f, g, h in windows]
        cs += sum(means) + 5 * len(means)
    print(f"CHECKSUM={cs}")


main()
