// 04_json_serde — 10k orders written as one JSON text and parsed again
const N = 10000;
const WORDS = [
  "plain text", 'say "hi"', "C:\\temp\\", "line\nbreak",
  "tab\there", "caf\u00e9 au lait", "a/b & <c>", "\u0001mark",
];

let rng = 4861952;
function lcg() {
  rng = (Math.imul(rng, 1103515245) + 12345) & 0x7fffffff;
  return rng;
}

const orders = [];
for (let i = 0; i < N; i++) {
  const id = lcg() % 1000000, total = lcg() % 100000, qty = (lcg() % 8) + 1;
  const note = WORDS[(lcg() >> 8) % 8] + ", " + WORDS[(lcg() >> 8) % 8];
  orders.push({ id, note, qty, total });
}

const text = JSON.stringify({ orders });
let cs = Buffer.byteLength(text);
for (const { id, total, qty, note } of JSON.parse(text).orders) {
  cs += 2 * (id + total + qty * 17) + Buffer.byteLength(note) + note.charCodeAt(note.length - 1);
}
console.log(`CHECKSUM=${cs}`);
