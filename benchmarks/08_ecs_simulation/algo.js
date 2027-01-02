/* 08_ecs — 2000 entities × 20 ticks, spatial grid neighbor queries */
const N = 2000;
const TICKS = 20;
const CELL = 10;
const GRID = 64;
// The grid has a border of empty cells, so that every cell has eight neighbours.
const WIDE = GRID + 2;

let rng = 15482888;
function nextU() {
  rng = (Math.imul(rng, 1103515245) + 12345) & 0x7fffffff;
  return rng;
}
const nextF = () => nextU() / 2147483648.0;

const px = new Float64Array(N);
const py = new Float64Array(N);
const vx = new Float64Array(N);
const vy = new Float64Array(N);
const hp = new Int32Array(N);
const cells = new Int32Array(N);
const heads = new Int32Array(WIDE * WIDE);
const next = new Int32Array(N);

function integrate() {
  for (let i = 0; i < N; i++) {
    const x = px[i] + vx[i];
    const y = py[i] + vy[i];
    px[i] = x;
    py[i] = y;
    if (x < 0 || x > 600) vx[i] = -vx[i];
    if (y < 0 || y > 600) vy[i] = -vy[i];
  }
}

const cellOf = (p) => Math.min(Math.max((p / CELL) | 0, 0), GRID - 1) + 1;

function rebuildGrid() {
  heads.fill(-1);
  for (let i = 0; i < N; i++) {
    const cell = cellOf(py[i]) * WIDE + cellOf(px[i]);
    cells[i] = cell;
    next[i] = heads[cell];
    heads[cell] = i;
  }
}

function collide() {
  for (let i = 0; i < N; i++) {
    const x = px[i];
    const y = py[i];
    // An entity finds itself too.
    let hits = -1;
    for (let row = cells[i] - WIDE - 1; row < cells[i] + 2 * WIDE - 1; row += WIDE) {
      for (let cell = row; cell < row + 3; cell++) {
        for (let id = heads[cell]; id >= 0; id = next[id]) {
          const dx = x - px[id];
          const dy = y - py[id];
          if (dx * dx + dy * dy < 4.0) hits++;
        }
      }
    }
    if (hits > 3) hp[i]--;
  }
}

for (let i = 0; i < N; i++) {
  px[i] = nextF() * 600.0;
  py[i] = nextF() * 600.0;
  vx[i] = (nextF() - 0.5) * 2.0;
  vy[i] = (nextF() - 0.5) * 2.0;
  hp[i] = 10 + (nextU() % 20);
}
for (let t = 0; t < TICKS; t++) {
  integrate();
  rebuildGrid();
  collide();
}
let cs = 0;
for (let i = 0; i < N; i++) cs += hp[i] + Math.floor(px[i] * 10.0) + Math.floor(py[i] * 10.0);
console.log(`CHECKSUM=${cs}`);
