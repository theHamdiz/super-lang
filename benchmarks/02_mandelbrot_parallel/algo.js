/* 02_mandelbrot — 1024×1024 maxiter 128, parallel by row */
const W = 1024;
const H = 1024;
const MAXIT = 128;
// More workers cost more to start than they save.
const WORKERS = 8;

/** The iterations of row `y`; two points at a time, because one point does not fill the processor. */
function row(y) {
  const cy = (y / H) * 2.0 - 1.0;
  let sum = 0;
  for (let x = 0; x < W; x += 2) {
    const ca = (x / W) * 3.5 - 2.5;
    const cb = ((x + 1) / W) * 3.5 - 2.5;
    let ax = 0.0, ay = 0.0, bx = 0.0, by = 0.0;
    for (let it = 0; it < MAXIT; it++) {
      const ax2 = ax * ax, ay2 = ay * ay, bx2 = bx * bx, by2 = by * by;
      // A point that has left the circle never comes back, so it needs no mark.
      const more = (ax2 + ay2 <= 4.0 ? 1 : 0) + (bx2 + by2 <= 4.0 ? 1 : 0);
      if (more === 0) break;
      sum += more;
      ay = 2.0 * ax * ay + cy;
      ax = ax2 - ay2 + ca;
      by = 2.0 * bx * by + cy;
      bx = bx2 - by2 + cb;
    }
  }
  return sum;
}

/** Take rows until none is left; `shared` holds the next row and the sum. */
function work(shared) {
  for (let y; (y = Atomics.add(shared, 0, 1)) < H; ) Atomics.add(shared, 1, row(y));
}

if (Bun.isMainThread) {
  const shared = new Int32Array(new SharedArrayBuffer(8));
  let left = WORKERS;
  for (let w = 0; w < WORKERS; w++) {
    const worker = new Worker(import.meta.url);
    worker.onmessage = () => {
      if (--left > 0) return;
      console.log(`CHECKSUM=${shared[1]}`);
      process.exit();
    };
    worker.postMessage(shared);
  }
} else {
  self.onmessage = (event) => {
    work(event.data);
    postMessage("done");
  };
}
