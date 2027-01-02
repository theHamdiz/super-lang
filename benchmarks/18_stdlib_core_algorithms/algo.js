/* 18_stdlib_core_algorithms — one checksum from four std-style kernels:
   (A) field extraction with a KMP automaton over 3000 generated log lines,
   (B) strict UTF-8 validation/counting over 60 documents (some corrupted),
   (C) SQL-ish filter / group-by / order-by-limit over 6000 rows x 24 queries,
   (D) HM-style type unification (union-find, iterative) over 8504 type nodes. */
const MOD = 1000000007;
const NL = 3000, NDOC = 60, PERDOC = 200, NR = 6000, NQ = 24;
const NVARS = 2500, NCOMP = 6000, NCON = 5000;
const NTOT = NVARS + 4 + NCOMP;

const P = 2 ** 31 - 1;

let rng = 18018;
// The next number below m. The product modulo P: the bits above the 31st count once more from below.
function draw(m) {
  const high = ((rng * 48271) / 2 ** 31) | 0;
  rng = (Math.imul(rng, 48271) & P) - P + high;
  if (rng < 0) rng += P;
  return rng % m;
}
let cs = 0;
function fold(v) {
  cs = (cs * 131 + v) % MOD;
}

// ---------- (A) log extraction ----------
function buildDfa(needle) {
  const n = needle.length, dfa = new Uint8Array(n * 256);
  dfa[needle[0]] = 1;
  let x = 0;
  for (let j = 1; j < n; j++) {
    dfa.copyWithin(j * 256, x * 256, x * 256 + 256);
    dfa[j * 256 + needle[j]] = j + 1;
    x = dfa[x * 256 + needle[j]];
  }
  return dfa;
}

// The number after the first needle of n bytes that digits follow, or -1
function extract(e, dfa, n) {
  let st = 0, i = 0;
  while (i < e) {
    st = dfa[st * 256 + line[i++]];
    if (st === n) {
      const start = i;
      let v = 0;
      while (i < e && line[i] >= 48 && line[i] <= 57) v = v * 10 + line[i++] - 48;
      if (i > start) return v;
      st = 0;
    }
  }
  return -1;
}

const line = new Uint8Array(160);
function put(at, bytes) {
  for (let i = 0; i < bytes.length; i++) line[at + i] = bytes[i];
  return at + bytes.length;
}
function putTwo(at, v) {
  line[at] = 48 + ((v / 10) | 0);
  line[at + 1] = 48 + (v % 10);
}
function putInt(at, v) {
  let end = at + 1;
  for (let rest = v; rest > 9; rest = (rest / 10) | 0) end++;
  for (let i = end - 1; i >= at; i--) {
    line[i] = 48 + (v % 10);
    v = (v / 10) | 0;
  }
  return end;
}

const [HEAD, SVC, USER, STATUS, TOOK, ABC, MS] =
  ["2026-mm-dd hh:mm:ss ", " svc-", " user=", " status=", " took=", "abc", "ms"].map((s) => Buffer.from(s));
const LEVELS = ["INFO", "WARN", "ERROR", "DEBUG"].map((s) => Buffer.from(s));
const CODES = [200, 201, 204, 301, 400, 401, 404, 500, 503];

// Writes the log line i and returns its length.
function writeLine(i) {
  putTwo(5, 1 + draw(12));
  putTwo(8, 1 + draw(28));
  putTwo(11, draw(24));
  putTwo(14, draw(60));
  putTwo(17, draw(60));
  let e = put(put(HEAD.length, LEVELS[draw(4)]), SVC);
  putTwo(e, draw(100));
  e = put(putInt(put(e + 2, USER), draw(100000)), STATUS);
  const code = CODES[draw(9)], ms = draw(3000);
  e = i % 13 === 5 ? put(e, ABC) : putInt(e, code);
  return i % 17 === 3 ? e : put(putInt(put(e, TOOK), ms), MS);
}

function partA() {
  const dStatus = buildDfa(STATUS.subarray(1)), dTook = buildDfa(TOOK.subarray(1)), dUser = buildDfa(USER.subarray(1));
  const cls = new Int32Array(8);
  let tookSum = 0, tookMax = 0, tookN = 0, userSum = 0, bad = 0, total = 0;
  put(0, HEAD);
  for (let i = 0; i < NL; i++) {
    const e = writeLine(i);
    const st = extract(e, dStatus, 7), tk = extract(e, dTook, 5);
    if (st < 0) bad++;
    else cls[(st / 100) | 0]++;
    if (tk >= 0) {
      tookSum += tk;
      tookN++;
      tookMax = Math.max(tookMax, tk);
    }
    userSum += extract(e, dUser, 5);
    total += e + 1;
  }
  cls.forEach(fold);
  [tookSum, tookMax, tookN, userSum, bad, total].forEach(fold);
}

// ---------- (B) UTF-8 ----------
const cont = (b) => (b & 0xc0) === 0x80;

function utf8Valid(d, n) {
  let i = 0;
  while (i < n) {
    const b0 = d[i];
    if (b0 < 128) {
      i++;
    } else if (b0 < 194) {
      return false;
    } else if (b0 < 224) {
      if (i + 1 >= n || !cont(d[i + 1])) return false;
      i += 2;
    } else if (b0 < 240) {
      if (i + 2 >= n || !cont(d[i + 1]) || !cont(d[i + 2])) return false;
      const cp = ((b0 & 15) << 12) | ((d[i + 1] & 63) << 6) | (d[i + 2] & 63);
      if (cp < 2048 || (cp >= 55296 && cp <= 57343)) return false;
      i += 3;
    } else if (b0 < 245) {
      if (i + 3 >= n || !cont(d[i + 1]) || !cont(d[i + 2]) || !cont(d[i + 3])) return false;
      const cp = ((b0 & 7) << 18) | ((d[i + 1] & 63) << 12) | ((d[i + 2] & 63) << 6) | (d[i + 3] & 63);
      if (cp < 65536 || cp > 1114111) return false;
      i += 4;
    } else {
      return false;
    }
  }
  return true;
}

function utf8Count(d, n) {
  let c = 0;
  for (let i = 0; i < n; i++) if (!cont(d[i])) c++;
  return c;
}

// Writes a code point and returns the place after it.
function encode(cp, o, at) {
  if (cp < 128) {
    o[at] = cp;
    return at + 1;
  }
  if (cp < 2048) {
    o[at] = 192 | (cp >> 6);
  } else {
    if (cp < 65536) {
      o[at] = 224 | (cp >> 12);
    } else {
      o[at++] = 240 | (cp >> 18);
      o[at] = 128 | ((cp >> 12) & 63);
    }
    o[++at] = 128 | ((cp >> 6) & 63);
  }
  o[at + 1] = 128 | (cp & 63);
  return at + 2;
}

function partB() {
  const badb = [0x80, 0xc0, 0xc1, 0xf5, 0xff, 0xe0];
  const doc = new Uint8Array(PERDOC * 4);
  let validDocs = 0, totalCp = 0;
  for (let d = 0; d < NDOC; d++) {
    let n = 0;
    for (let k = 0; k < PERDOC; k++) {
      const cat = draw(4), r = draw(P);
      let cp = 65536 + (r % 1048576);
      if (cat === 0) cp = r % 128;
      else if (cat === 1) cp = 128 + (r % 1920);
      else if (cat === 2) cp = 2048 + (r % 53248);
      n = encode(cp, doc, n);
    }
    if (d % 5 === 2) {
      const p = draw(n), b = draw(6);
      doc[p] = badb[b];
    }
    const ok = utf8Valid(doc, n) ? 1 : 0;
    const cnt = ok ? utf8Count(doc, n) : 0;
    [ok, cnt, n].forEach(fold);
    validDocs += ok;
    totalCp += cnt;
  }
  [validDocs, totalCp].forEach(fold);
}

// ---------- (C) SQL-ish ----------
function partC() {
  const dept = new Uint8Array(NR), age = new Uint8Array(NR), act = new Uint8Array(NR), sal = new Int32Array(NR);
  for (let i = 0; i < NR; i++) {
    dept[i] = draw(16);
    age[i] = 18 + draw(50);
    sal[i] = 30000 + draw(90000);
    act[i] = draw(10) !== 0 ? 1 : 0;
  }
  const cnt = new Int32Array(16), sum = new Int32Array(16), mx = new Int32Array(16);
  for (let q = 0; q < NQ; q++) {
    const ageLo = 18 + draw(30), salMax = 40000 + draw(80000), need = draw(2);
    cnt.fill(0);
    sum.fill(0);
    mx.fill(0);
    for (let i = 0; i < NR; i++) {
      if (age[i] >= ageLo && sal[i] < salMax && act[i] >= need) {
        const g = dept[i];
        cnt[g]++;
        sum[g] += sal[i];
        if (age[i] > mx[g]) mx[g] = age[i];
      }
    }
    for (let pick = 0; pick < 3; pick++) {
      let best = -1;
      for (let g = 0; g < 16; g++) if (cnt[g] >= 5 && (best < 0 || sum[g] > sum[best])) best = g;
      if (best >= 0) {
        [best, cnt[best], sum[best], mx[best], Math.floor(sum[best] / ((best + 1) * 1000))].forEach(fold);
        cnt[best] = 0;  // taken
      } else {
        fold(999);
      }
    }
  }
}

// ---------- (D) HM unification ----------
const kind = new Uint8Array(NTOT);  // 0 variable, 1 base, 2 compound
const na = new Uint16Array(NTOT), nb = new Uint16Array(NTOT), parent = new Uint16Array(NTOT);
const stkA = new Uint16Array(NTOT + 2), stkB = new Uint16Array(NTOT + 2);
let unions = 0;

function find(x) {
  while (parent[x] !== x) x = parent[x] = parent[parent[x]];
  return x;
}

function unify(x, y) {
  stkA[0] = x;
  stkB[0] = y;
  for (let sp = 1; sp > 0;) {
    const rx = find(stkA[--sp]), ry = find(stkB[sp]);
    if (rx === ry) continue;
    const kx = kind[rx], ky = kind[ry];
    if (kx === 0) {
      parent[rx] = ry;
    } else if (ky === 0) {
      parent[ry] = rx;
    } else if (kx !== ky || (kx === 1 && na[rx] !== na[ry])) {
      return false;
    } else {
      parent[ry] = rx;
      if (kx === 2) {
        stkA[sp] = na[rx];
        stkB[sp++] = na[ry];
        stkA[sp] = nb[rx];
        stkB[sp++] = nb[ry];
      }
    }
    unions++;
  }
  return true;
}

function partD() {
  for (let i = 0; i < NTOT; i++) parent[i] = i;
  for (let c = 0; c < 4; c++) {
    kind[NVARS + c] = 1;
    na[NVARS + c] = c;
  }
  for (let i = NVARS + 4; i < NTOT; i++) {
    kind[i] = 2;
    na[i] = draw(i);
    nb[i] = draw(i);
  }
  let fails = 0;
  for (let c = 0; c < NCON; c++) {
    const x = draw(2) === 0 ? draw(NVARS) : draw(NTOT);
    if (!unify(x, draw(NTOT))) fails++;
  }
  fold(fails);
  fold(unions);
  let classes = 0;
  for (let i = 0; i < NTOT; i++) {
    const r = find(i);
    if (r === i) classes++;
    fold(r * 3 + kind[r]);
  }
  fold(classes);
}

partA();
partB();
partC();
partD();
console.log(`CHECKSUM=${cs}`);
