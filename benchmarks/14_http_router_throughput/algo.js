/* 14_http_router_throughput - 30k simulated HTTP requests: parse bytes, radix route match,
   HMAC-SHA256 bearer-token check, JSON body validation, status-code checksum */
const NREQ = 30000;
const NOW = 1700000000;
const KEY = Buffer.alloc(32);
for (let i = 0; i < 32; i++) KEY[i] = (i * 37 + 11) % 256;
const HEX = Buffer.from("0123456789abcdef");

let rng = 140014;
function draw(m) {
  rng = (Math.imul(rng, 1103515245) + 12345) & 0x7fffffff;
  return (rng >> 8) % m;
}

// HMAC-SHA256: `inner` and `outer` begin with the padded key; `outer` ends with the hash of the inner message.
const inner = Buffer.alloc(128, 0x36), outer = Buffer.alloc(96, 0x5c);
for (let i = 0; i < 32; i++) {
  inner[i] ^= KEY[i];
  outer[i] ^= KEY[i];
}
const innerHash = outer.subarray(64), mac = new Uint8Array(32);
const innerOf = Array.from({ length: 65 }, (_, n) => inner.subarray(0, 64 + n)); // for every length of message

/** The authentication code of the bytes from `p` to `e`, 64 at the most, goes to `mac`. */
function sign(b, p, e) {
  for (let i = p; i < e; i++) inner[64 + i - p] = b[i];
  Bun.SHA256.hash(innerOf[e - p], innerHash);
  Bun.SHA256.hash(outer, mac);
}

/** Text as bytes, one after the other. */
class Writer {
  constructor(size) {
    this.b = new Uint8Array(size);
    this.n = 0;
  }
  text(s) {
    const b = this.b, n = this.n;
    for (let i = 0; i < s.length; i++) b[n + i] = s.charCodeAt(i);
    this.n = n + s.length;
    return this;
  }
  int(v) {
    let n = 1;
    for (let rest = v; rest > 9; rest = rest / 10 | 0) n++;
    this.n += n;
    for (let at = this.n - 1; n > 0; n--, at--) {
      this.b[at] = 48 + v % 10;
      v = v / 10 | 0;
    }
    return this;
  }
  letters(n) {
    for (; n > 0; n--) this.b[this.n++] = 97 + draw(26);
    return this;
  }
  hex(v) {
    this.b[this.n++] = HEX[v >> 4];
    this.b[this.n++] = HEX[v & 15];
    return this;
  }
  add(o) {
    for (let i = 0; i < o.n; i++) this.b[this.n + i] = o.b[i];
    this.n += o.n;
    return this;
  }
  id() {
    const bad = draw(50), id = 1 + draw(99999);
    return bad === 0 ? this.text("abc") : this.int(id);
  }
}

const wire = new Writer(512), body = new Writer(256), name = new Writer(32), pass = new Writer(32);

function orderBody(v, sp) {
  let user = 1 + draw(9999), qty = 1 + draw(100);
  if (v === 0) qty = 0;
  if (v === 3) user = 10000;
  body.text('{"user":').text(sp).int(user).text(",").text(sp).text('"qty":').text(sp).int(qty);
  name.n = 0;
  name.letters(4);
  if (v !== 1) body.text(",").text(sp).text('"sku":').text(sp).text('"').add(name).text('"');
  if (v !== 2) body.text("}");
}

function updateBody(v, sp) {
  let qty = 1 + draw(100);
  const length = 3 + draw(5);
  if (v === 0) qty = 101;
  body.text("{");
  if (v !== 1) body.text('"qty":').text(sp).int(qty).text(",").text(sp);
  body.text('"note":').text(sp).text('"').letters(length).text('"');
  if (v !== 2) body.text("}");
}

function loginBody(v, sp) {
  name.n = 0;
  name.letters(4 + draw(6));
  pass.n = 0;
  pass.letters(6 + draw(7));
  if (v === 0) pass.n = 0;
  body.text("{");
  if (v !== 1) body.text('"user":').text(sp).text('"').add(name).text('",').text(sp);
  body.text('"pass":').text(sp).text('"').add(pass).text('"}');
  if (v === 2) body.text("x");
}

/** Writes a request to `wire`. */
function buildRequest() {
  wire.n = 0;
  body.n = 0;
  const a = draw(100);
  if (a < 5) wire.text("GET /health");
  else if (a < 15) wire.text("GET /users");
  else if (a < 35) wire.text("GET /users/").id();
  else if (a < 45) wire.text("GET /users/").id().text("/orders");
  else if (a < 55) wire.text("POST /orders");
  else if (a < 65) wire.text("GET /orders/").id();
  else if (a < 70) wire.text("PUT /orders/").id();
  else if (a < 75) wire.text("DELETE /orders/").id();
  else if (a < 85) wire.text("GET /static/a").int(draw(10)).text("/f").int(draw(100)).text(".js");
  else if (a < 90) wire.text("POST /auth/login");
  else if (a < 95) wire.text("GET /v1/items/").id().text("/tags/t").int(draw(50));
  else if (a < 98) wire.text("GET /nope/").id();
  else wire.text("DELETE /users");
  wire.text(" HTTP/1.1\r\nHost: api.local\r\n");

  const t = draw(20), uid = 1 + draw(9999), ex = draw(1000);
  if (t >= 2) {
    wire.text("Authorization: Bearer ");
    const claims = wire.n;
    wire.int(uid).text(".").int(t === 4 ? NOW - 1 - ex : NOW + 1000 + ex);
    sign(wire.b, claims, wire.n);
    if (t < 4) mac[0] ^= 1;
    wire.text(".").hex(mac[0]).hex(mac[1]).hex(mac[2]).hex(mac[3]).text("\r\n");
  }
  let writeBody = null;
  if (a >= 45 && a < 55) writeBody = orderBody;
  else if (a >= 65 && a < 70) writeBody = updateBody;
  else if (a >= 85 && a < 90) writeBody = loginBody;
  if (writeBody !== null) {
    const v = draw(10);
    writeBody(v, draw(2) === 1 ? " " : "");
    wire.text("Content-Length: ").int(body.n).text("\r\n");
  }
  wire.text("\r\n").add(body);
}

// ---- radix router: node = { kind, lit, first, next, h:[4] } ----
const nodes = [{ kind: 0, lit: Buffer.alloc(0), first: -1, next: -1, h: [-1, -1, -1, -1] }];

function addRoute(tpl, method, rid) {
  let cur = 0;
  for (const seg of tpl.slice(1).split("/")) {
    const kind = seg[0] === ":" ? 1 : seg[0] === "*" ? 2 : 0;
    const lit = Buffer.from(kind === 0 ? seg : "");
    let found = -1;
    for (let c = nodes[cur].first; c >= 0 && found < 0; c = nodes[c].next) {
      const nd = nodes[c];
      if (nd.kind === kind && (kind !== 0 || nd.lit.equals(lit))) found = c;
    }
    if (found < 0) {
      nodes.push({ kind, lit, first: -1, next: nodes[cur].first, h: [-1, -1, -1, -1] });
      found = nodes.length - 1;
      nodes[cur].first = found;
    }
    cur = found;
  }
  nodes[cur].h[method] = rid;
}

const AUTH = [false, true, true, true, true, true, true, true, false, false, true];

function parseDigits(b, p, e) {
  if (e <= p || e - p > 10) return -1;
  let v = 0;
  for (let i = p; i < e; i++) {
    const c = b[i];
    if (c < 48 || c > 57) return -1;
    v = v * 10 + (c - 48);
  }
  return v;
}

/** Whether the bytes `lit` stand at `p`, before `e`. */
function startsAt(b, p, e, lit) {
  const n = lit.length;
  if (p + n > e) return false;
  for (let i = 0; i < n; i++) if (b[p + i] !== lit[i]) return false;
  return true;
}

/** The user of a token `uid.exp.signature`, or -1 when it is wrong or too old. */
function verifyToken(b, off, e) {
  let d1 = -1, d2 = -1;
  for (let i = off; i < e; i++) {
    if (b[i] === 46) {
      if (d1 < 0) d1 = i;
      else if (d2 < 0) d2 = i;
      else return -1;
    }
  }
  if (d1 < 0 || d2 < 0 || e - d2 - 1 !== 8 || d2 - off > 64) return -1;
  const u = parseDigits(b, off, d1);
  const ex = parseDigits(b, d1 + 1, d2);
  if (u < 0 || ex < 0) return -1;
  sign(b, off, d2);
  for (let i = 0; i < 4; i++) {
    const at = d2 + 1 + 2 * i;
    if (b[at] !== HEX[mac[i] >> 4] || b[at + 1] !== HEX[mac[i] & 15]) return -1;
  }
  if (ex <= NOW) return -1;
  return u;
}

const isWs = (c) => c === 32 || c === 9 || c === 10 || c === 13;
function skipWs(b, p, e) {
  while (p < e && isWs(b[p])) p++;
  return p;
}

const KEYS = ["", "user", "qty", "sku", "note", "pass"].map((s) => Buffer.from(s));
function keyId(b, p, e) {
  for (let id = 1; id < KEYS.length; id++) if (KEYS[id].length === e - p && startsAt(b, p, e, KEYS[id])) return id;
  return 0;
}

// What the last body held, by the number of the key: 1 for a number, 2 for a text, 0 for nothing;
// and the number or the length of the text.
const types = new Int32Array(6), values = new Float64Array(6);

/** The place of the quote that ends the text from `p`, or -1; a backslash is not allowed. */
function textEnd(b, p, e) {
  while (p < e && b[p] !== 34 && b[p] !== 92) p++;
  return p < e && b[p] === 34 ? p : -1;
}

/** Reads a JSON object to `types` and `values`; returns whether it is well formed. */
function parseJson(b, off, e) {
  types.fill(0);
  let p = skipWs(b, off, e);
  if (p >= e || b[p] !== 123) return false;
  p = skipWs(b, p + 1, e);
  if (p < e && b[p] === 125) return skipWs(b, p + 1, e) === e;
  for (;;) {
    if (p >= e || b[p] !== 34) return false;
    let end = textEnd(b, p + 1, e);
    if (end < 0) return false;
    const key = keyId(b, p + 1, end);
    p = skipWs(b, end + 1, e);
    if (p >= e || b[p] !== 58) return false;
    p = skipWs(b, p + 1, e);
    if (p < e && b[p] === 34) {
      end = textEnd(b, p + 1, e);
      if (end < 0) return false;
      types[key] = 2;
      values[key] = end - p - 1;
      p = end + 1;
    } else {
      const start = p < e && b[p] === 45 ? p + 1 : p;
      end = start;
      while (end < e && b[end] >= 48 && b[end] <= 57) end++;
      const v = parseDigits(b, start, end);
      if (v < 0) return false;
      types[key] = 1;
      values[key] = start > p ? -v : v;
      p = end;
    }
    p = skipWs(b, p, e);
    if (p >= e) return false;
    const c = b[p++];
    if (c === 125) return skipWs(b, p, e) === e;
    if (c !== 44) return false;
    p = skipWs(b, p, e);
  }
}

const hasInt = (i, lo, hi) => types[i] === 1 && values[i] >= lo && values[i] <= hi;
const hasStr = (i, lo, hi) => types[i] === 2 && values[i] >= lo && values[i] <= hi;

function bodyValid(rid, b, off, e) {
  if (!parseJson(b, off, e)) return false;
  if (rid === 4) return hasInt(1, 1, 9999) && hasInt(2, 1, 100) && hasStr(3, 4, 4);
  if (rid === 6) return hasInt(2, 1, 100) && (types[4] === 0 || hasStr(4, 0, 1000));
  return hasStr(1, 1, 64) && hasStr(5, 1, 64);
}

const VERBS = ["GET ", "POST ", "PUT ", "DELETE "].map((s) => Buffer.from(s));
const BEARER = Buffer.from("Authorization: Bearer "), LENGTH = Buffer.from("Content-Length: ");

let pidOut = 0;
function handle(b, n) {
  pidOut = 0;
  let method = 0;
  while (method < 4 && !startsAt(b, 0, n, VERBS[method])) method++;
  if (method === 4) return 400;
  let p = VERBS[method].length;
  const po = p;
  while (p < n && b[p] !== 32) p++;
  const pe = p;
  while (p < n && b[p] !== 13) p++;
  p += 2;

  let tokOff = -1, tokEnd = -1, clen = -1;
  while (p < n) {
    if (b[p] === 13) {
      p += 2;
      break;
    }
    let le = p;
    while (le < n && b[le] !== 13) le++;
    if (startsAt(b, p, le, BEARER)) {
      tokOff = p + BEARER.length;
      tokEnd = le;
    } else if (startsAt(b, p, le, LENGTH)) clen = parseDigits(b, p + LENGTH.length, le);
    p = le + 2;
  }
  if (clen >= 0 && clen !== n - p) return 400; // the body goes from p to the end

  if (pe === po || b[po] !== 47) return 404;
  let cur = 0, nparam = 0, badId = false, pid = -1;
  for (let i = po + 1; i <= pe;) {
    let e = i;
    while (e < pe && b[e] !== 47) e++;
    if (e === i) return 404;
    let st = -1, pm = -1, wc = -1;
    for (let c = nodes[cur].first; c >= 0 && st < 0; c = nodes[c].next) {
      const nd = nodes[c];
      if (nd.kind === 1) pm = c;
      else if (nd.kind === 2) wc = c;
      else if (nd.lit.length === e - i && startsAt(b, i, e, nd.lit)) st = c;
    }
    if (st >= 0) cur = st;
    else if (pm >= 0) {
      cur = pm;
      if (nparam === 0) {
        pid = parseDigits(b, i, e);
        badId = pid < 0;
      }
      nparam++;
    } else if (wc >= 0) {
      cur = wc;
      break;
    } else return 404;
    i = e + 1;
  }
  const hs = nodes[cur].h;
  const rid = hs[method];
  if (rid < 0) return Math.max(hs[0], hs[1], hs[2], hs[3]) >= 0 ? 405 : 404;
  pidOut = badId || pid < 0 ? 0 : pid;

  if (AUTH[rid]) {
    if (tokOff < 0) return 401;
    const uid = verifyToken(b, tokOff, tokEnd);
    if (uid < 0) return 401;
    if ((rid === 6 || rid === 7) && uid % 13 === 0) return 403;
  }
  if (badId) return 400;
  if ((rid === 4 || rid === 6 || rid === 9) && !bodyValid(rid, b, p, n)) return 400;
  if (rid === 2) return pid > 90000 ? 404 : 200;
  if (rid === 4) return 201;
  if (rid === 5) return pid % 7 === 0 ? 404 : 200;
  if (rid === 7) return 204;
  return 200;
}

addRoute("/health", 0, 0);
addRoute("/users", 0, 1);
addRoute("/users/:id", 0, 2);
addRoute("/users/:id/orders", 0, 3);
addRoute("/orders", 1, 4);
addRoute("/orders/:id", 0, 5);
addRoute("/orders/:id", 2, 6);
addRoute("/orders/:id", 3, 7);
addRoute("/static/*path", 0, 8);
addRoute("/auth/login", 1, 9);
addRoute("/v1/items/:id/tags/:tag", 0, 10);

let cs = 0, sumPid = 0, ok2xx = 0;
const byStatus = new Int32Array(600);
for (let i = 0; i < NREQ; i++) {
  buildRequest();
  const st = handle(wire.b, wire.n);
  byStatus[st]++;
  cs += st * (i % 97 + 1);
  sumPid += pidOut;
  if (st < 300) ok2xx++;
}
let mix = 0;
for (let s = 0; s < 600; s++) mix += byStatus[s] * (s % 53 + 1) * (Math.floor(s / 100) + 1);
cs += sumPid + 5 * ok2xx + 7 * mix;
console.log(`CHECKSUM=${cs}`);
