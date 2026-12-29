// Menghitung ulang hash transaksi sampai bloknya di browser pembaca. Tanpa pustaka luar.
// Aturan hash: docs/TECHNICAL_SPEC.md bagian 2.
"use strict";

const MASK = (1n << 64n) - 1n;
const ROT = [[0, 36, 3, 41, 18], [1, 44, 10, 45, 2], [62, 6, 43, 15, 61], [28, 55, 25, 21, 56], [27, 20, 39, 8, 14]];
const RC = (() => {
  // Konstanta putaran dibangkitkan dengan LFSR dari FIPS 202, bukan disalin.
  let r = 1;
  return Array.from({ length: 24 }, () => {
    let c = 0n;
    for (let j = 0; j < 7; j++) {
      if (r & 1) c |= 1n << BigInt(2 ** j - 1);
      r = r & 128 ? ((r << 1) ^ 0x171) & 255 : r << 1;
    }
    return c;
  });
})();
const rotl = (x, n) => (n ? ((x << BigInt(n)) | (x >> BigInt(64 - n))) & MASK : x);

function keccak(a) {
  for (const rc of RC) {
    const c = [0, 1, 2, 3, 4].map((x) => a[x] ^ a[x + 5] ^ a[x + 10] ^ a[x + 15] ^ a[x + 20]);
    for (let i = 0; i < 25; i++) a[i] ^= c[(i % 5 + 4) % 5] ^ rotl(c[(i % 5 + 1) % 5], 1);
    const b = [];
    for (let x = 0; x < 5; x++) for (let y = 0; y < 5; y++) b[y + 5 * ((2 * x + 3 * y) % 5)] = rotl(a[x + 5 * y], ROT[x][y]);
    for (let i = 0; i < 25; i++) {
      const y = i - (i % 5);
      a[i] = b[i] ^ (~b[y + (i % 5 + 1) % 5] & MASK & b[y + (i % 5 + 2) % 5]);
    }
    a[0] ^= rc;
  }
}

/** SHAKE256 dengan keluaran 32 byte. */
function shake256(data) {
  const RATE = 136;
  const m = new Uint8Array((Math.floor(data.length / RATE) + 1) * RATE);
  m.set(data);
  m[data.length] ^= 0x1f;
  m[m.length - 1] ^= 0x80;
  const a = Array(25).fill(0n);
  const v = new DataView(m.buffer);
  for (let p = 0; p < m.length; p += RATE) {
    for (let i = 0; i < RATE / 8; i++) a[i] ^= v.getBigUint64(p + i * 8, true);
    keccak(a);
  }
  const out = new DataView(new ArrayBuffer(32));
  for (let i = 0; i < 4; i++) out.setBigUint64(i * 8, a[i], true);
  return new Uint8Array(out.buffer);
}

const concat = (...parts) => Uint8Array.from(parts.flatMap((p) => [...p]));
const tagged = (tag, ...parts) => shake256(concat([tag.length], new TextEncoder().encode(tag), ...parts));
const hex = (b) => [...b].map((x) => x.toString(16).padStart(2, "0")).join("");
function unhex(s) {
  if (typeof s !== "string" || !/^([0-9a-f]{2})*$/.test(s)) throw new Error("jawaban server bukan heksadesimal");
  return Uint8Array.from(s.match(/../g) ?? [], (x) => parseInt(x, 16));
}

/** Tujuan transaksi dari byte yang di-hash: [{ sen, version, hash }]. */
function outputs(core) {
  const v = new DataView(core.buffer, core.byteOffset, core.length);
  let p = 6 + v.getUint32(2, true) * 36;
  const n = v.getUint32(p, true);
  p += 4;
  return Array.from({ length: n }, () => {
    const o = { sen: v.getBigUint64(p, true).toString(), version: core[p + 8], hash: hex(core.subarray(p + 9, p + 41)) };
    p += 41;
    return o;
  });
}

/** Versi dan hash di dalam alamat Bech32m. Checksum tidak perlu, karena hasilnya dicocokkan. */
function addressParts(a) {
  const d = [...a.slice(a.lastIndexOf("1") + 1, -6)].map((c) => "qpzry9x8gf2tvdw0s3jn54khce6mua7l".indexOf(c));
  let bits = 0n;
  for (const x of d.slice(1)) bits = (bits << 5n) | BigInt(x);
  return { version: d[0], hash: (bits >> 4n).toString(16).padStart(64, "0") };
}

/** Periksa berurutan. Mengembalikan daftar { ok, text }; berhenti di kegagalan pertama. */
function verify(id, d, rows) {
  const steps = [];
  const step = (ok, text) => (steps.push({ ok, text }), ok);
  const core = unhex(d.core);
  if (!step(hex(tagged("UANG/txid/v1", core)) === id, "Id transaksi cocok dengan isinya.")) return steps;
  const outs = outputs(core);
  const same = rows.every((r) => {
    const [o, a] = [outs[r.n], addressParts(r.address)];
    return o && o.sen === r.sen && o.version === a.version && o.hash === a.hash;
  });
  if (!step(same, "Alamat tujuan dan jumlah di halaman ini sama dengan isi transaksi.")) return steps;
  let h = tagged("UANG/merkle-leaf/v1", unhex(id));
  for (const s of d.proof) h = s.side === "left" ? tagged("UANG/merkle-node/v1", unhex(s.hash), h) : tagged("UANG/merkle-node/v1", h, unhex(s.hash));
  const header = unhex(d.header);
  if (!step(header.length === 124 && hex(h) === hex(header.subarray(36, 68)), "Transaksi termasuk dalam akar transaksi di header blok.")) return steps;
  step(hex(tagged("UANG/block/v1", header)) === d.block, `Header itu menghasilkan hash blok ${d.block}.`);
  return steps;
}

if (typeof document === "undefined") {
  module.exports = { shake256, tagged, hex, unhex, verify, addressParts, outputs };
} else {
  for (const t of document.querySelectorAll("time")) {
    const d = new Date(t.dateTime);
    t.title = t.textContent;
    t.textContent = d.toLocaleString("id-ID", { dateStyle: "medium", timeStyle: "medium" });
  }
  const box = document.querySelector("#periksa");
  if (box) {
    const [button, list] = [box.querySelector("button"), box.querySelector("ol")];
    button.hidden = false;
    button.addEventListener("click", async () => {
      button.disabled = true;
      list.replaceChildren();
      const say = (text) => list.append(Object.assign(document.createElement("li"), { textContent: text }));
      try {
        const id = box.dataset.tx;
        const r = await fetch(`/bukti/${id}`);
        if (!r.ok) throw new Error("server tidak memberikan bukti");
        const rows = [...document.querySelectorAll("[data-sen]")].map((e) => ({ n: Number(e.dataset.n), sen: e.dataset.sen, address: e.dataset.alamat }));
        const steps = verify(id, await r.json(), rows);
        steps.forEach((s) => say(s.ok ? s.text : `TIDAK COCOK: ${s.text} Jangan percaya halaman ini.`));
        if (steps.every((s) => s.ok)) say("Langkah terakhir ada pada Anda: cocokkan hash blok itu dengan node Anda sendiri. Tanpa itu, server masih bisa menunjukkan blok yang bukan bagian rantai utama.");
      } catch (e) {
        say(`Pemeriksaan gagal: ${e.message}`);
      }
      button.disabled = false;
    });
  }
}
