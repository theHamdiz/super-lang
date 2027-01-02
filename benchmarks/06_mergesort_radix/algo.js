/* 06_mergesort_radix — sort 50000 numbers, verify + checksum */
const N = 50000;

/** Merge the sorted halves of `from` into `to`. */
function merge(from, to, lo, mid, hi) {
  let i = lo, j = mid, k = lo;
  while (i < mid && j < hi) {
    const x = from[i], y = from[j];
    if (x <= y) {
      to[k++] = x;
      i++;
    } else {
      to[k++] = y;
      j++;
    }
  }
  while (i < mid) to[k++] = from[i++];
  while (j < hi) to[k++] = from[j++];
}

/** Both arrays hold the same numbers; `to` gets them in order, and `from` is used up. */
function mergesort(from, to, lo, hi) {
  if (hi - lo <= 1) return;
  const mid = (lo + hi) >> 1;
  mergesort(to, from, lo, mid);
  mergesort(to, from, mid, hi);
  merge(from, to, lo, mid, hi);
}

// Numbers up to 2^53 are exact in a double, and need no BigInt.
const a = new Float64Array(N);
let rng = 395799;
for (let i = 0; i < N; i++) {
  rng = (Math.imul(rng, 1103515245) + 12345) & 0x7fffffff;
  a[i] = rng;
}
mergesort(a.slice(), a, 0, N);

// The checksum has 64 bits, kept in two halves.
let low = 0, high = 0, ok = 1;
for (let i = 0; i < N; i++) {
  low = ((low ^ (a[i] % 2 ** 32)) >>> 0) * 131;
  high = (Math.imul(high, 131) + Math.floor(low / 2 ** 32)) | 0;
  low = (low % 2 ** 32) + Math.floor(a[i] / 2 ** 32);
  if (low >= 2 ** 32) high = (high + 1) | 0;
  low |= 0;
  if (i > 0 && a[i] < a[i - 1]) ok = 0;
}
console.log(`CHECKSUM=${(BigInt(high) << 32n) | BigInt((low ^ ok) >>> 0)}`);
