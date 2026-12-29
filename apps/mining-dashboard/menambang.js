import { $, angka, api, buat, isi, jam, lama, pantau, ringkas, saatKirim, tabel, uang } from "/umum.js";

let jalan = false, siap = false;

function tampil(s) {
  const m = s.mining, n = s.node;
  jalan = m.running;
  if (!siap) {
    siap = true;
    $("thread").max = m.max_threads;
    $("thread").value = m.threads || Math.max(1, Math.floor(m.max_threads / 2));
  }
  $("n-thread").value = `${$("thread").value} dari ${m.max_threads}`;
  $("thread").disabled = $("hadiah").disabled = jalan;
  if (jalan) {
    $("hadiah").value = m.address;
    $("thread").value = m.threads;
  }
  isi("tombol", jalan ? "Berhenti" : "Mulai menambang");
  $("tombol").classList.toggle("lain", jalan);
  // Rata-rata setengah menit terakhir, supaya angkanya tidak melompat.
  const baru = m.rates.slice(-6);
  const laju = jalan && !m.waiting && baru.length ? baru.reduce((a, b) => a + b, 0) / baru.length : 0;
  isi("hash", angka(laju, laju < 10 ? 1 : 0));
  isi("status", !jalan ? "Tidak menambang" : m.waiting || (baru.length ? `Menambang blok ${angka((n.height ?? 0) + 1)}` : "Mengukur hashrate"));
  grafik(m.rates, m.sample_seconds);
  isi("matang", angka(s.maturity));
  isi("ketemu", angka(m.found));
  isi("dapat", uang(m.reward) + " UANG");
  isi("kalah", angka(m.lost));
  isi("waktu", n.error ? "…" : lama(n.hashes_per_block / laju));
  isi("sulit", n.error ? "…" : angka(n.difficulty, 2));
  $("t-blok").hidden = !m.blocks.length;
  $("kosong").hidden = m.blocks.length > 0;
  tabel($("blok"), m.blocks, () => m.blocks.map((b) => [
    jam(b.time),
    angka(b.height),
    Object.assign(buat("span", ringkas(b.hash), "kode"), { title: b.hash }),
    b.active ? uang(b.reward) : "Kalah cepat",
  ]));
}

function grafik(laju, detik) {
  $("laju").hidden = laju.length < 2;
  if (laju.length < 2) return;
  const atas = Math.max(...laju, 1), awal = 120 - laju.length;
  // Batang dari nol, satu per pengukuran; yang terbaru di kanan.
  $("garis").setAttribute("d", laju.map((v, i) => `M${awal + i} 100V${(100 - v / atas * 100).toFixed(2)}h.8V100z`).join(""));
  isi("puncak", `${lama(laju.length * detik)} terakhir. Tertinggi ${angka(atas)} H/s.`);
}

const segarkan = pantau(tampil);
$("thread").oninput = () => ($("n-thread").value = `${$("thread").value} dari ${$("thread").max}`);
saatKirim($("f-tambang"), async () => {
  if (jalan) {
    await api("berhenti");
    $("hadiah").value = "";
  } else {
    await api("tambang", { alamat: $("hadiah").value, thread: +$("thread").value });
  }
  jalan = !jalan;
  await segarkan();
});
