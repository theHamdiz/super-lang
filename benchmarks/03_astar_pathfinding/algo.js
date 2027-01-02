/* 03_astar — 64×64 grid, 40 queries, binary min-heap */
const S = 64;
const CELLS = S * S;
const QUERIES = 40;
const INF = 0x3fffffff;

let rng = 10846167;
function nextCell() {
  rng = (Math.imul(rng, 1103515245) + 12345) & 0x7fffffff;
  return rng % CELLS;
}

const wall = new Uint8Array(CELLS);
const cost = new Int32Array(CELLS);
// The open cells, nearest first. An entry is the priority times CELLS plus the cell.
const heap = new Int32Array(4 * CELLS);
let size = 0;

function push(entry) {
  let i = size++;
  while (i > 0) {
    const parent = (i - 1) >> 1;
    if (heap[parent] <= entry) break;
    heap[i] = heap[parent];
    i = parent;
  }
  heap[i] = entry;
}

function pop() {
  const top = heap[0];
  const last = heap[--size];
  let i = 0;
  for (let child = 1; child < size; child = 2 * i + 1) {
    if (child + 1 < size && heap[child + 1] < heap[child]) child++;
    if (heap[child] >= last) break;
    heap[i] = heap[child];
    i = child;
  }
  heap[i] = last;
  return top;
}

const dist = (x, y, goal) => Math.abs(x - (goal % S)) + Math.abs(y - ((goal / S) | 0));

/** The cell at (x, y) can be reached in `steps`. */
function visit(x, y, steps, goal) {
  if (x < 0 || y < 0 || x >= S || y >= S) return;
  const cell = y * S + x;
  if (wall[cell] === 1 || steps >= cost[cell]) return;
  cost[cell] = steps;
  push((steps + dist(x, y, goal)) * CELLS + cell);
}

/** The number of steps from `start` to `goal`, or -1. */
function astar(start, goal) {
  cost.fill(INF);
  size = 0;
  visit(start % S, (start / S) | 0, 0, goal);
  while (size > 0) {
    const cell = pop() % CELLS;
    const steps = cost[cell] + 1;
    if (cell === goal) return steps - 1;
    const x = cell % S, y = (cell / S) | 0;
    visit(x + 1, y, steps, goal);
    visit(x - 1, y, steps, goal);
    visit(x, y + 1, steps, goal);
    visit(x, y - 1, steps, goal);
  }
  return -1;
}

for (let i = 0; i < ((CELLS / 5) | 0); i++) {
  const cell = nextCell();
  if (cell !== 0 && cell !== CELLS - 1) wall[cell] = 1;
}
let cs = 0;
for (let q = 0; q < QUERIES; q++) {
  let a = nextCell();
  let b = nextCell();
  while (wall[a] === 1) a = nextCell();
  while (wall[b] === 1) b = nextCell();
  cs += astar(a, b);
}
console.log(`CHECKSUM=${cs}`);
