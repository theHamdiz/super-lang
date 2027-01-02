// 13_polars_data_pipeline - 64k orders: filter -> inner join -> group_by aggregates -> rolling-mean window
const ROWS = 64000, CUSTOMERS = 2000, KNOWN = 1800, REGIONS = 16, WINDOW = 8;

// One step of the generator; the random bits of a state are above the lowest eight.
function lcg(s) {
  return (Math.imul(s, 1103515245) + 12345) & 0x7fffffff;
}

// The columns, each as narrow as its values allow; 32 bits hold every multiple of 1/4 here exactly.
const cust = new Uint16Array(ROWS), qty = new Uint8Array(ROWS), amtq = new Uint16Array(ROWS);
const amt = new Float32Array(ROWS);
function makeOrders(from, to, rng) {
  for (let i = from; i < to; i++) {
    const c = lcg(rng), a = lcg(c);
    rng = lcg(a);
    const q = 1 + (a >> 8) % 9;
    const p = q * ((rng >> 8) % 400);
    cust[i] = (c >> 8) % CUSTOMERS;
    qty[i] = q;
    amtq[i] = p;
    amt[i] = p * 0.25;
  }
  return rng;
}

const total = { big: 0, joined: 0, rollSum: 0, rollCnt: 0 };
const tot = new Int32Array(REGIONS), n = new Int32Array(REGIONS), mx = new Int32Array(REGIONS);
const sumAmt = new Float64Array(REGIONS);
const ring = new Float64Array(REGIONS * WINDOW);
// dimension table: direct-address hash on customer id
const regionOf = new Int8Array(CUSTOMERS).fill(-1);

function addOrders(from, to) {
  let big = 0, joined = 0, rollSum = 0, rollCnt = 0;
  for (let i = from; i < to; i++) {
    const a = amt[i];
    if (!(a >= 20.0 && qty[i] > 1)) continue;
    big++;
    const r = regionOf[cust[i]];
    if (r < 0) continue;
    joined++;
    const quarters = amtq[i], first = r * WINDOW, count = n[r] + 1;
    tot[r] += quarters;
    sumAmt[r] += a;
    if (quarters > mx[r]) mx[r] = quarters;
    ring[first + (count - 1) % WINDOW] = a;
    n[r] = count;
    if (count < WINDOW) continue;
    let s = 0.0;
    for (let k = 0; k < WINDOW; k++) s += ring[first + k];
    rollSum += Math.floor(s / WINDOW * 1024.0);
    rollCnt++;
  }
  total.big += big;
  total.joined += joined;
  total.rollSum += rollSum;
  total.rollCnt += rollCnt;
}

let rng = 130013;
for (let i = 0; i < ROWS; i += 1000) rng = makeOrders(i, i + 1000, rng);
for (let c = 0; c < KNOWN; c++) {
  rng = lcg(rng);
  regionOf[c] = (rng >> 8) % REGIONS;
}
for (let i = 0; i < ROWS; i += 1000) addOrders(i, i + 1000);

let cs = total.big + total.joined * 3 + total.rollSum + 5 * total.rollCnt;
for (let r = 0; r < REGIONS; r++) {
  if (n[r] === 0) continue;
  const avg = sumAmt[r] / n[r];
  cs += (r + 1) * (tot[r] + 7 * n[r] + Math.floor(avg * 1024.0) + 13 * mx[r]);
}
console.log(`CHECKSUM=${cs}`);
