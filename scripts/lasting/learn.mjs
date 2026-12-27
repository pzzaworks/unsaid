// Learns which sentences hold beyond their day, and writes the table that src/lasting.rs reads.
// messages.jsonl holds made-up messages; where one has a rule in it, `rule` is that part of the text.
// node scripts/lasting/learn.mjs          prints how well it tells them apart in projects it has not seen
// node scripts/lasting/learn.mjs --write  writes the table
import fs from 'node:fs';

const SIZE = 1 << 16, L2 = 2e-7;
const TABLE = new URL('../../crates/unsaid/src/lasting.bin', import.meta.url);

/** As in said.rs: a dot inside `6.90` or `a.ts` ends none. */
function sentences(text) {
  const parts = [];
  let from = 0;
  const signs = [...text];
  let at = 0;
  signs.forEach((sign, i) => {
    const end = at + sign.length, next = signs[i + 1];
    if ('。！？'.includes(sign) || ('.!?;'.includes(sign) && (next === undefined || /\s/.test(next)))) { parts.push(text.slice(from, end).trim()); from = end; }
    at = end;
  });
  parts.push(text.slice(from).trim());
  return parts.filter(Boolean);
}

/** FNV-1a over the bytes, as the tool has to do it too. */
const enc = new TextEncoder();
function hash(text) {
  let h = 0x811c9dc5;
  for (const b of enc.encode(text)) { h ^= b; h = Math.imul(h, 0x01000193) >>> 0; }
  return ((h ^ (h >>> 16)) >>> 0) % SIZE;
}

/** The small letters of a word without their marks, so that `düzelt` is `duzelt`. */
const MARKS = new Map([["àáâãäåąă","a"],["çćč","c"],["èéêëęě","e"],["ğ","g"],["ìíîïı","i"],["ł","l"],["ñńň","n"],["òóôõöøő","o"],["ř","r"],["ßśşšș","s"],["țť","t"],["ùúûüůű","u"],["ýÿ","y"],["źżž","z"]].flatMap(([from, to]) => [...from].map((sign) => [sign, to])));
const plain = (text) => [...text.toLowerCase()].map((sign) => (/[\u0300-\u036f]/.test(sign) ? '' : MARKS.get(sign) ?? sign)).join('');

function features(sentence, first, last, hurried = false) {
  // An address or a path is one sign: the words in it say nothing about the sentence.
  const words = plain(sentence).split(/\s+/).map((word) => ([...word].length > 3 && word.includes('/') ? '/' : word)).join(' ').match(/[\p{L}\p{N}']+|[^\s\p{L}\p{N}]/gu) ?? [], set = new Set();
  const shown = words.map((w) => (/^\p{N}+$/u.test(w) ? '0' : w));
  shown.forEach((w, i) => {
    set.add(`w ${w}`);
    if (i + 1 < shown.length) set.add(`b ${w} ${shown[i + 1]}`);
    if (/^\p{L}/u.test(w)) { const p = `<${w}>`, c = [...p]; for (const n of [4, 5]) for (let k = 0; k + n <= c.length; k++) set.add(`c ${c.slice(k, k + n).join('')}`); }
    // Without spaces between words, two signs stand for one.
    if (/[\u3040-\u30ff\u4e00-\u9fff\uac00-\ud7af]/.test(w)) { const c = [...w]; for (let k = 0; k + 2 <= c.length; k++) set.add(`z ${c[k]}${c[k + 1]}`); }
  });
  if (shown.length) { set.add(`s ${shown[0]}`); set.add(`e ${shown.at(-1)}`); if (shown.length > 1) set.add(`s2 ${shown[0]} ${shown[1]}`); }
  const long = shown.length;
  set.add(`l ${long < 4 ? 0 : long < 7 ? 1 : long < 12 ? 2 : long < 20 ? 3 : 4}`);
  set.add(first ? 'first' : 'later'); set.add(last ? 'last' : 'before'); if (/\p{N}/u.test(sentence)) set.add('number');
  return [...new Set([...set].filter((name) => !hurried || /^[wbc] /.test(name)).map(hash))];
}

const flat = (text) => text.replace(/\s+/g, ' ').trim();

/** The sentences of a message, each with its places in the table and whether it holds. */
function units(message) {
  const text = flat(message.text), rule = flat(message.rule ?? ''), from = rule ? text.indexOf(rule) : -1, list = sentences(text);
  // Messages typed in a hurry, of the projects `c0` to `c24`, are short and come from a list of patterns.
  // They teach what the words say, and nothing about how long a rule is or where it stands.
  const hurried = /^c\d/.test(message.project);
  let at = 0;
  return list.map((sentence, i) => {
    const begins = text.indexOf(sentence, at);
    at = begins + sentence.length;
    return { x: features(sentence, i === 0, i === list.length - 1, hurried), y: from >= 0 && begins < from + rule.length && from < at ? 1 : 0 };
  });
}

function train(rows, epochs = 8) {
  const w = new Float64Array(SIZE + 1), sums = new Float64Array(SIZE + 1);
  let seed = 7, steps = 0;
  const next = () => (seed = (seed * 48271) % 2147483647) / 2147483647, order = rows.map((_, i) => i);
  const yes = rows.filter((r) => r.y).length, weigh = [1, Math.min(3, (rows.length - yes) / Math.max(1, yes))];
  for (let e = 0; e < epochs; e++) {
    for (let i = order.length - 1; i > 0; i--) { const j = Math.floor(next() * (i + 1)); [order[i], order[j]] = [order[j], order[i]]; }
    const rate = 0.25 / (1 + e * 0.6);
    for (const i of order) {
      const r = rows[i], norm = 1 / Math.sqrt(r.x.length);
      let z = w[SIZE]; for (const f of r.x) z += w[f] * norm;
      const g = (1 / (1 + Math.exp(-z)) - r.y) * weigh[r.y] * rate;
      for (const f of r.x) w[f] -= g * norm + rate * L2 * rows.length * w[f] / 50;
      w[SIZE] -= g * 0.1;
    }
    if (e >= epochs / 2) { steps++; for (let k = 0; k <= SIZE; k++) sums[k] += w[k]; }
  }
  return sums.map((v) => v / steps);
}
const score = (w, x) => { let z = w[SIZE]; const norm = 1 / Math.sqrt(x.length); for (const f of x) z += w[f] * norm; return z; };

function auc(rows) {
  const sorted = [...rows].sort((a, b) => a.z - b.z);
  let rank = 0, yes = 0;
  sorted.forEach((r, i) => { if (r.y) { rank += i + 1; yes++; } });
  return (rank - (yes * (yes + 1)) / 2) / (yes * (rows.length - yes));
}

const messages = fs.readFileSync(new URL('messages.jsonl', import.meta.url), 'utf8').trim().split('\n').map((line) => JSON.parse(line));
if (process.argv.includes('--write')) {
  const rows = messages.flatMap(units), w = train(rows), most = Math.max(...w.subarray(0, SIZE).map(Math.abs)), step = most / 127, bytes = Buffer.alloc(8 + SIZE);
  bytes.writeFloatLE(step, 0);
  bytes.writeFloatLE(w[SIZE], 4);
  for (let k = 0; k < SIZE; k++) bytes.writeInt8(Math.round(w[k] / step), 8 + k);
  fs.writeFileSync(TABLE, bytes);
  console.log(`learnt from ${rows.length} sentences, ${rows.filter((row) => row.y).length} of them rules`);
} else {
  // Whole projects are left out in turn, so nothing is known from its neighbours.
  const projects = [...new Set(messages.map((message) => message.project))], scores = [];
  for (let part = 0; part < 5; part++) {
    const out = new Set(projects.filter((_, i) => i % 5 === part)), of = (inside) => messages.filter((message) => out.has(message.project) === inside).flatMap(units);
    const w = train(of(false)), rows = of(true);
    for (const row of rows) row.z = score(w, row.x);
    scores.push(auc(rows));
  }
  console.log(`a rule is above another sentence in ${scores.map((value) => (100 * value).toFixed(1)).join(', ')} of 100 cases`);
}
