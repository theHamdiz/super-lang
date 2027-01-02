/* 20_end_to_end_lakehouse_service - in-process pipeline:
   ingest JSONL customers + CSV order batches -> filter/join/group -> fixed-point GD linear fit on the
   per-product aggregates -> serve HTTP-like request bytes (bearer-token check via SHA-256, Merkle root of
   the group table in every response) -> checksum of response bytes. */
const MOD = 1000000007;
const NCUST = 500, NPROD = 50, NREG = 8, NTIER = 4, NGRP = NREG * NTIER;
const BATCHES = 6, ROWS_PB = 4000, NREQ = 3000, NCLIENT = 8, ITERS = 400;

const generator = { state: 20020 };
/** The next number below `m`. The product modulo 2^31 - 1: the bits above the 31st count once more from below. */
function draw(m) {
  const x = generator.state;
  let s = (Math.imul(x, 48271) & 0x7fffffff) - 0x7fffffff + ((x * 48271) / 2 ** 31 | 0) | 0;
  if (s < 0) s = s + 0x7fffffff | 0;
  generator.state = s;
  return s % m;
}

/** Text as bytes: written at the end `n`, read from the place `p`. */
class Text {
  constructor(size) {
    this.b = new Uint8Array(size);
    this.n = this.p = 0;
  }
  put(s) {
    const b = this.b, n = this.n;
    for (let i = 0; i < s.length; i++) b[n + i] = s.charCodeAt(i);
    this.n = n + s.length;
    return this;
  }
  byte(c) {
    this.b[this.n++] = c;
    return this;
  }
  int(v) {
    const b = this.b;
    let end = this.n + 1;
    for (let rest = v / 10 | 0; rest > 0; rest = rest / 10 | 0) end++;
    this.n = end;
    do {
      const rest = v / 10 | 0;
      b[--end] = 48 + v - rest * 10;
      v = rest;
    } while (v > 0);
    return this;
  }
  /** The number at `p`, which goes on behind its digits; -1 when there are none. */
  scan() {
    const b = this.b, from = this.p;
    let p = from, v = 0;
    for (let d = b[p] - 48; d >= 0 && d <= 9; d = b[++p] - 48) v = v * 10 + d | 0;
    this.p = p;
    return p > from ? v : -1;
  }
  /** The next number, whatever stands before it */
  next() {
    const b = this.b;
    let p = this.p;
    while (b[p] < 48 || b[p] > 57) p++;
    this.p = p;
    return this.scan();
  }
}

/* ---- ingest customers (JSONL) ---- */
const regionOf = new Int32Array(NCUST).fill(-1), tierOf = new Int32Array(NCUST).fill(-1);

function ingestCustomers() {
  const text = new Text(NCUST * 48);
  for (let i = 0; i < NCUST; i++) {
    text.put('{"id":').int((i * 7919) % NCUST).put(',"region":').int(draw(NREG));
    text.put(',"tier":').int(draw(NTIER)).put("}\n");
  }
  let count = 0;
  while (text.p < text.n) {
    const id = text.next();
    regionOf[id] = text.next();
    tierOf[id] = text.next();
    count++;
    text.p += 2;
  }
  return count;
}

/* ---- ingest + filter/join/group order batches (CSV) ---- */
const COMMA = 44, LF = 10;
const grpCnt = new Int32Array(NGRP), grpQty = new Int32Array(NGRP), grpRev = new Int32Array(NGRP);
const prodCnt = new Int32Array(NPROD), prodRev = new Int32Array(NPROD), prodPrice = new Int32Array(NPROD);
const regProdRev = new Int32Array(NREG * NPROD);
const count = { rows: 0, nullCust: 0, badQty: 0, valid: 0 };

function writeOrders(text, oid) {
  text.n = text.p = 0;
  text.put("order_id,cust_id,product,qty,price_cents\n");
  for (let i = 0; i < ROWS_PB; i++) {
    const nf = draw(100), c = draw(NCUST), p = draw(NPROD), q = draw(9);
    text.int(oid + i).byte(COMMA);
    if (nf !== 0) text.int(c);
    text.byte(COMMA).int(p).byte(COMMA).int(q).byte(COMMA).int(100 + p * 37 + draw(200)).byte(LF);
  }
}

function field(text) {
  const v = text.scan();
  text.p++;
  return v;
}

function readOrders(text) {
  text.p = text.b.indexOf(LF) + 1;
  while (text.p < text.n) {
    field(text);
    const cust = field(text), p = field(text), qty = field(text), price = field(text);
    count.rows++;
    if (cust < 0) {
      count.nullCust++;
    } else if (qty <= 0) {
      count.badQty++;
    } else {
      count.valid++;
      const rev = qty * price, region = regionOf[cust], g = region * NTIER + tierOf[cust];
      grpCnt[g]++;
      grpQty[g] += qty;
      grpRev[g] += rev;
      prodCnt[p]++;
      prodRev[p] += rev;
      prodPrice[p] += price;
      regProdRev[region * NPROD + p] += rev;
    }
  }
}

/* ---- fit y = w*x + b (w in Q16) by gradient descent on per-product aggregates ---- */
const mean = (sum, p) => (prodCnt[p] > 0 ? (sum[p] / prodCnt[p] | 0) / 16 | 0 : 0);
const predict = (w, bias, x) => (w * x / 65536 | 0) + bias;

function fit() {
  const sold = [...prodCnt.keys()].filter((p) => prodCnt[p] > 0), n = sold.length;
  const xs = Int32Array.from(sold, (p) => mean(prodPrice, p)), ys = Int32Array.from(sold, (p) => mean(prodRev, p));
  let w = 0, bias = 0;
  for (let it = 0; it < ITERS; it++) {
    let gw = 0, gb = 0;
    for (let i = 0; i < n; i++) {
      const err = predict(w, bias, xs[i]) - ys[i];
      gw += err * xs[i];
      gb += err;
    }
    w -= gw * 65536 / (n * 8000) | 0;
    bias -= gb / (n * 4) | 0;
  }
  const loss = xs.reduce((sum, x, i) => sum + (predict(w, bias, x) - ys[i]) ** 2, 0);
  return { w, bias, loss };
}

/* ---- merkle root over the region x tier group table ---- */
function merkleRoot() {
  const level = new Uint8Array(32 * NGRP), numbers = new DataView(level.buffer);
  for (let g = 0; g < NGRP; g++) {
    [g, grpCnt[g], grpQty[g], grpRev[g]].forEach((v, k) => numbers.setInt32(32 * g + 8 * k + 4, v));
    const leaf = level.subarray(32 * g, 32 * g + 32);
    Bun.SHA256.hash(leaf, leaf);
  }
  for (let n = NGRP / 2; n >= 1; n /= 2) {
    for (let i = 0; i < n; i++) {
      Bun.SHA256.hash(level.subarray(64 * i, 64 * i + 64), level.subarray(32 * i, 32 * i + 32));
    }
  }
  return level.subarray(0, 32);
}

/* ---- serve ---- */
const tokens = Array.from({ length: NCLIENT }, (_, k) => Bun.SHA256.hash(`key-${k}`, "hex").slice(0, 16));

function makeRequest() {
  const k = draw(NCLIENT), p = draw(60), region = draw(NREG), bad = draw(100), at = draw(16);
  const token = bad < 8 ? `${tokens[k].slice(0, at)}z${tokens[k].slice(at + 1)}` : tokens[k];
  return `GET /v1/product/${p}?region=${region} HTTP/1.1\r\nHost: lake\r\nX-Client: ${k}\r\n` +
    `Authorization: Bearer ${token}\r\n\r\n`;
}

/** The number whose digits start at `p`; -1 when there are none. */
function scan(s, p) {
  let v = -1;
  for (let d = s.charCodeAt(p) - 48; d >= 0 && d <= 9; d = s.charCodeAt(++p) - 48) v = (v < 0 ? 0 : v * 10) + d;
  return v;
}

/** The status and the body of the answer */
function handle(req, forecast, rootHex) {
  if (req.startsWith("GET /v1/product/")) {
    const query = req.indexOf("?region=", 16);
    const p = scan(req, 16), region = scan(req, query + 8);
    const client = req.indexOf("X-Client: ", query), bearer = req.indexOf("Bearer ", query);
    if (client >= 0 && bearer >= 0) {
      const k = scan(req, client + 10);
      if (k < 0 || k >= NCLIENT || !req.startsWith(tokens[k], bearer + 7)) return [401, '{"error":"unauthorized"}'];
      const known = p >= 0 && p < NPROD && region >= 0 && region < NREG && prodCnt[p] > 0;
      if (!known) return [404, '{"error":"not found"}'];
      return [200, `{"product":${p},"region":${region},"orders":${prodCnt[p]},"revenue":${prodRev[p]},` +
        `"region_revenue":${regProdRev[region * NPROD + p]},"forecast":${forecast[p]},"root":"${rootHex}"}`];
    }
  }
  return [400, '{"error":"bad request"}'];
}

const REASON = { 200: "200 OK", 400: "400 Bad Request", 401: "401 Unauthorized", 404: "404 Not Found" };

const ncust = ingestCustomers();
const orders = new Text(ROWS_PB * 32);
for (let b = 0; b < BATCHES; b++) {
  writeOrders(orders, b * ROWS_PB);
  readOrders(orders);
}
const { w, bias, loss } = fit();
const forecast = prodPrice.map((_, p) => Math.max(predict(w, bias, mean(prodPrice, p)), 0) * 16);
const root = merkleRoot(), rootHex = root.toHex();

const served = { 200: 0, 400: 0, 401: 0, 404: 0 };
let totalBytes = 0, respCs = 0;
for (let i = 0; i < NREQ; i++) {
  const [status, body] = handle(makeRequest(), forecast, rootHex);
  served[status]++;
  const resp = `HTTP/1.1 ${REASON[status]}\r\nContent-Length: ${body.length}\r\n\r\n${body}`;
  totalBytes += resp.length;
  respCs = (respCs * 131 + Bun.hash.crc32(resp)) % MOD;
}

/* ---- checksum ---- */
let cs = 0;
const fold = (v) => {
  cs = (cs * 131 + v) % MOD;
};
[ncust, count.rows, count.nullCust, count.badQty, count.valid].forEach(fold);
for (let g = 0; g < NGRP; g++) [grpCnt[g], grpQty[g], grpRev[g]].forEach(fold);
for (let p = 0; p < NPROD; p++) [prodCnt[p], prodRev[p]].forEach(fold);
[w, bias, loss, ...root, served[200], served[401], served[404], totalBytes, respCs].forEach(fold);
console.log(`CHECKSUM=${cs}`);
