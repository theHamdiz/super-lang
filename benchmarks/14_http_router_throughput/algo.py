"""14_http_router_throughput - 30k simulated HTTP requests: parse bytes, radix route match,
HMAC-SHA256 bearer-token check, JSON body validation, status-code checksum"""

import json

from _hmac import compute_sha256  # the hmac module without the loading of OpenSSL

NREQ = 30000
NOW = 1700000000
KEY = bytes((i * 37 + 11) % 256 for i in range(32))
LETTERS = "abcdefghijklmnopqrstuvwxyz"

rng = 140014


def draw(m):
    global rng
    rng = (rng * 1103515245 + 12345) & 0x7FFFFFFF
    return (rng >> 8) % m


def letters(n):
    return "".join([LETTERS[draw(26)] for _ in range(n)])


def path_id():
    bad = draw(50)
    id = 1 + draw(99999)
    return "abc" if bad == 0 else id


def order_body(v, sp):
    user = 1 + draw(9999)
    qty = 1 + draw(100)
    if v == 0:
        qty = 0
    if v == 3:
        user = 10000
    sku = letters(4)
    last = "" if v == 1 else f',{sp}"sku":{sp}"{sku}"'
    return f'{{"user":{sp}{user},{sp}"qty":{sp}{qty}{last}{"" if v == 2 else "}"}'


def update_body(v, sp):
    qty = 1 + draw(100)
    note = letters(3 + draw(5))
    if v == 0:
        qty = 101
    first = "" if v == 1 else f'"qty":{sp}{qty},{sp}'
    return f'{{{first}"note":{sp}"{note}"{"" if v == 2 else "}"}'


def login_body(v, sp):
    user = letters(4 + draw(6))
    password = letters(6 + draw(7))
    if v == 0:
        password = ""
    first = "" if v == 1 else f'"user":{sp}"{user}",{sp}'
    return f'{{{first}"pass":{sp}"{password}"}}{"x" if v == 2 else ""}'


def build_request():
    a = draw(100)
    body_of = None
    if a < 5:
        line = "GET /health"
    elif a < 15:
        line = "GET /users"
    elif a < 35:
        line = f"GET /users/{path_id()}"
    elif a < 45:
        line = f"GET /users/{path_id()}/orders"
    elif a < 55:
        line = "POST /orders"
        body_of = order_body
    elif a < 65:
        line = f"GET /orders/{path_id()}"
    elif a < 70:
        line = f"PUT /orders/{path_id()}"
        body_of = update_body
    elif a < 75:
        line = f"DELETE /orders/{path_id()}"
    elif a < 85:
        line = f"GET /static/a{draw(10)}/f{draw(100)}.js"
    elif a < 90:
        line = "POST /auth/login"
        body_of = login_body
    elif a < 95:
        line = f"GET /v1/items/{path_id()}/tags/t{draw(50)}"
    elif a < 98:
        line = f"GET /nope/{path_id()}"
    else:
        line = "DELETE /users"

    t = draw(20)
    uid = 1 + draw(9999)
    ex = draw(1000)
    token = length = body = ""
    if t >= 2:
        claims = f"{uid}.{NOW - 1 - ex if t == 4 else NOW + 1000 + ex}"
        mac = compute_sha256(KEY, claims.encode())[:4]
        if t < 4:
            mac = bytes([mac[0] ^ 1]) + mac[1:]
        token = f"Authorization: Bearer {claims}.{mac.hex()}\r\n"
    if body_of:
        v = draw(10)
        body = body_of(v, " " if draw(2) else "")
        length = f"Content-Length: {len(body)}\r\n"
    return f"{line} HTTP/1.1\r\nHost: api.local\r\n{token}{length}\r\n{body}".encode()


class Node:
    """A node of the radix router; the children with a fixed name are found by it."""

    __slots__ = "fixed", "param", "wildcard", "handlers"

    def __init__(self):
        self.fixed = {}
        self.param = self.wildcard = None
        self.handlers = {}


ROOT = Node()


def add_route(method, path, rid):
    node = ROOT
    for seg in path[1:].split(b"/"):
        if seg.startswith(b":"):
            node.param = node = node.param or Node()
        elif seg.startswith(b"*"):
            node.wildcard = node = node.wildcard or Node()
        else:
            node = node.fixed.setdefault(seg, Node())
    node.handlers[method] = rid


def digits(b):
    return int(b) if b.isdigit() and len(b) <= 10 else -1


def route(path):
    """The node of a path and the number in its first parameter: None without one, -1 for a wrong one."""
    if not path.startswith(b"/"):
        return None, None
    node, pid = ROOT, None
    for seg in path[1:].split(b"/"):
        if not seg:
            return None, None
        if seg in node.fixed:
            node = node.fixed[seg]
        elif node.param:
            node = node.param
            if pid is None:
                pid = digits(seg)
        else:
            return node.wildcard, pid
    return node, pid


def verify_token(token):
    """The user of a token `uid.exp.signature`, or -1 when it is wrong or too old."""
    parts = token.split(b".")
    if len(parts) != 3 or len(parts[2]) != 8:
        return -1
    uid = digits(parts[0])
    exp = digits(parts[1])
    if uid < 0 or exp < 0 or compute_sha256(KEY, token[:-9])[:4].hex().encode() != parts[2]:
        return -1
    return uid if exp > NOW else -1


def is_int(v, lo, hi):
    return type(v) is int and lo <= v <= hi


def is_str(v, lo, hi):
    return type(v) is str and lo <= len(v) <= hi


def body_valid(rid, body):
    try:
        f = json.loads(body)
    except ValueError:
        return False
    if type(f) is not dict:
        return False
    if rid == 4:
        return is_int(f.get("user"), 1, 9999) and is_int(f.get("qty"), 1, 100) and is_str(f.get("sku"), 4, 4)
    if rid == 6:
        return is_int(f.get("qty"), 1, 100) and is_str(f.get("note", ""), 0, 1000)
    return is_str(f.get("user"), 1, 64) and is_str(f.get("pass"), 1, 64)


METHODS = (b"GET", b"POST", b"PUT", b"DELETE")
OPEN = (0, 8, 9)  # the routes without a token


def handle(req):
    """Returns (status, path id)."""
    head, _, body = req.partition(b"\r\n\r\n")
    line, *headers = head.split(b"\r\n")
    parts = line.split(b" ")
    if len(parts) != 3 or parts[0] not in METHODS:
        return 400, 0
    method, path, _ = parts
    token = None
    for header in headers:
        if header.startswith(b"Authorization: Bearer "):
            token = header[22:]
        elif header.startswith(b"Content-Length: "):
            length = digits(header[16:])
            if length >= 0 and length != len(body):
                return 400, 0

    node, pid = route(path)
    if not node or not node.handlers:
        return 404, 0
    rid = node.handlers.get(method)
    if rid is None:
        return 405, 0
    bad_id = pid == -1
    pid = 0 if bad_id or pid is None else pid

    if rid not in OPEN:
        uid = verify_token(token) if token else -1
        if uid < 0:
            return 401, pid
        if rid in (6, 7) and uid % 13 == 0:
            return 403, pid
    if bad_id or rid in (4, 6, 9) and not body_valid(rid, body):
        return 400, pid
    if rid == 2 and pid > 90000 or rid == 5 and pid % 7 == 0:
        return 404, pid
    return 201 if rid == 4 else 204 if rid == 7 else 200, pid


def main():
    add_route(b"GET", b"/health", 0)
    add_route(b"GET", b"/users", 1)
    add_route(b"GET", b"/users/:id", 2)
    add_route(b"GET", b"/users/:id/orders", 3)
    add_route(b"POST", b"/orders", 4)
    add_route(b"GET", b"/orders/:id", 5)
    add_route(b"PUT", b"/orders/:id", 6)
    add_route(b"DELETE", b"/orders/:id", 7)
    add_route(b"GET", b"/static/*path", 8)
    add_route(b"POST", b"/auth/login", 9)
    add_route(b"GET", b"/v1/items/:id/tags/:tag", 10)

    cs = sum_pid = ok2xx = 0
    by_status = [0] * 600
    for i in range(NREQ):
        status, pid = handle(build_request())
        by_status[status] += 1
        cs += status * (i % 97 + 1)
        sum_pid += pid
        ok2xx += status < 300
    mix = sum(n * (s % 53 + 1) * (s // 100 + 1) for s, n in enumerate(by_status))
    print(f"CHECKSUM={cs + sum_pid + 5 * ok2xx + 7 * mix}")


main()
