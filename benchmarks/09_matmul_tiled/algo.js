/* 09_matmul_tiled — 256×256 f64 tiled multiply */
const N = 256;
const TILE = 32;

/** Add the product of one tile of A and one of B to C; four rows of B at a time, so C is touched less often. */
function multiplyTile(A, B, C, ii, jj, kk) {
  for (let i = ii * N; i < (ii + TILE) * N; i += N) {
    for (let k = kk; k < kk + TILE; k += 4) {
      const a0 = A[i + k], a1 = A[i + k + 1], a2 = A[i + k + 2], a3 = A[i + k + 3];
      let b = k * N + jj;
      for (let c = i + jj; c < i + jj + TILE; c++, b++) {
        C[c] = C[c] + a0 * B[b] + a1 * B[b + N] + a2 * B[b + 2 * N] + a3 * B[b + 3 * N];
      }
    }
  }
}

const A = new Float64Array(N * N);
const B = new Float64Array(N * N);
const C = new Float64Array(N * N);
for (let i = 0; i < N * N; i++) {
  A[i] = ((i * 17) % 100) / 100.0;
  B[i] = ((i * 31) % 100) / 100.0;
}
for (let ii = 0; ii < N; ii += TILE) {
  for (let jj = 0; jj < N; jj += TILE) {
    for (let kk = 0; kk < N; kk += TILE) multiplyTile(A, B, C, ii, jj, kk);
  }
}
let fro = 0.0;
for (let i = 0; i < N * N; i++) fro += C[i] * C[i];
console.log(`CHECKSUM=${Math.floor(Math.sqrt(fro) * 1000.0)}`);
