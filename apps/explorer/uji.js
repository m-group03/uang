// Dipanggil tes Rust: bukti asli harus lulus semua langkah, dan setiap perubahan harus tertangkap.
"use strict";
const assert = require("node:assert");
const { tagged, hex, unhex, verify } = require("./periksa.js");
const { cases, shake } = JSON.parse(require("node:fs").readFileSync(process.argv[2]));

for (const [m, want] of shake) assert.equal(hex(tagged("x", unhex(m))), want);

const flip = (s, i) => s.slice(0, i) + (s[i] === "0" ? "1" : "0") + s.slice(i + 1);
const ok = (id, d, rows) => {
  const v = verify(id, d, rows);
  return v.length === 4 && v.every((s) => s.ok);
};
for (const { id, d, rows } of cases) {
  assert(ok(id, d, rows), id);
  assert(!ok(flip(id, 5), d, rows));
  assert(!ok(id, { ...d, core: flip(d.core, d.core.length - 20) }, rows));
  assert(!ok(id, { ...d, header: flip(d.header, 100) }, rows));
  assert(!ok(id, { ...d, header: flip(d.header, 3) }, rows));
  assert(!ok(id, { ...d, block: flip(d.block, 0) }, rows));
  assert(!ok(id, { ...d, proof: [...d.proof, { side: "left", hash: id }] }, rows));
  if (d.proof.length) assert(!ok(id, { ...d, proof: d.proof.map((s) => ({ ...s, side: s.side === "left" ? "right" : "left" })) }, rows));
  if (rows.length) {
    assert(!ok(id, d, [{ ...rows[0], sen: rows[0].sen + "0" }]));
    const a = rows[0].address;
    const other = a[10] === "q" ? "p" : "q";
    assert(!ok(id, d, [{ ...rows[0], address: a.slice(0, 10) + other + a.slice(11) }]));
    assert(!ok(id, d, [{ ...rows[0], n: rows.length }]));
  }
}
