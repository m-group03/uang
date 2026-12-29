import { $, angka, api, buat, isi, jam, pantau, ringkas, saatKirim, tabel, uang } from "/umum.js";

let akhir = null; // keadaan terakhir
let kunci = null; // kata yang sedang ditampilkan
let draf = null;
let banyak = 15; // baris riwayat yang ditampilkan

const ambil = (id) => {
  const v = $(id).value;
  $(id).value = "";
  return v;
};

// Koma adalah tanda desimal. Titik yang tampak seperti pemisah ribuan ditolak daripada ditebak.
export function bacaJumlah(s) {
  s = s.trim();
  if (/^\d{1,3}(\.\d{3})+(,\d*)?$/.test(s)) throw new Error("Tulis angka ribuan tanpa titik. Untuk pecahan, pakai koma.");
  if (!/^\d+([.,]\d{1,8})?$/.test(s)) throw new Error("Jumlah tidak sah. Contoh: 1,5 dengan paling banyak 8 angka di belakang koma.");
  return s.replace(",", ".");
}

function halaman() {
  const w = akhir.wallet.state;
  $("frasa").hidden = !kunci;
  $("mulai").hidden = !!kunci || w !== "belum ada";
  $("perbaiki").hidden = !!kunci || w !== "tanpa daftar";
  $("dompet").hidden = !!kunci || w !== "siap";
}

function tampil(s) {
  akhir = s;
  halaman();
  const w = s.wallet, b = w.balance;
  isi("berkas", w.path);
  isi("total", b ? uang(b.total) : "…");
  for (const [id, k] of [["bisa", "spendable"], ["mentah", "immature"], ["tunggu", "pending"]]) isi(id, b ? uang(b[k]) : "…");
  const jauh = s.node.height ?? 0;
  isi("pindai", w.ready ? "" : w.error ? "Saldo mungkin usang: " + w.error : `Membaca blok ${angka(w.scanned)} dari ${angka(jauh)}`);
  const alg = document.querySelector("[name=alg]:checked").value;
  const alamat = w.receive?.[alg];
  isi("alamat", alamat ?? (w.ready ? "Alamat cadangan habis." : "Menunggu pemindaian selesai"));
  $("salin").disabled = !alamat;
  $("f-tambah").hidden = !(w.ready && w.addresses_left <= 20);
  $("ke").placeholder = s.hrp + "1…";
  const semuanya = w.history ?? [], h = semuanya.slice(0, banyak);
  $("kosong").hidden = h.length > 0;
  $("t-riwayat").hidden = !h.length;
  $("buka-riwayat").hidden = semuanya.length <= h.length;
  $("lebih").hidden = !(w.history_count > h.length);
  isi("lebih", `Menampilkan ${h.length} terbaru dari ${angka(w.history_count ?? 0)} transaksi.`);
  tabel($("riwayat"), h, () => h.map((e) => {
    const n = e.received - e.spent;
    return [
      e.time ? jam(e.time) : "Baru saja",
      e.height === null ? "Menunggu blok" : `${angka(e.confirmations)} konfirmasi`,
      Object.assign(buat("span", ringkas(e.txid), "kode"), { title: e.txid }),
      buat("span", (n < 0 ? "−" : "+") + uang(Math.abs(n)), n < 0 ? "keluar" : "masuk"),
    ];
  }));
}
const segarkan = pantau(tampil);

function tampilkanFrasa(frasa, uji) {
  kunci = frasa.split(" ");
  $("kata").replaceChildren(...kunci.map((k) => buat("li", k)));
  $("f-cocok").hidden = !uji;
  $("tutup-frasa").hidden = uji;
  const nomor = new Set();
  while (uji && nomor.size < 3) nomor.add(crypto.getRandomValues(new Uint8Array(1))[0] % 24);
  $("ujian").replaceChildren(...[...nomor].sort((a, b) => a - b).map((n) => {
    const l = buat("label", `Kata ke-${n + 1}`), i = document.createElement("input");
    Object.assign(i, { required: true, autocomplete: "off", autocapitalize: "none", spellcheck: false });
    i.dataset.n = n;
    l.append(i);
    return l;
  }));
  halaman();
  scrollTo(0, 0);
}
function lupakanFrasa() {
  kunci = null;
  $("kata").replaceChildren();
  $("ujian").replaceChildren();
  halaman();
}
$("tutup-frasa").onclick = lupakanFrasa;

saatKirim($("f-buat"), async () => {
  if ($("sandi1").value !== $("sandi2").value) throw new Error("Kedua kata sandi tidak sama.");
  const frasa = await api("buat", { sandi: $("sandi1").value });
  ambil("sandi1"), ambil("sandi2");
  tampilkanFrasa(frasa, true);
});
saatKirim($("f-cocok"), async () => {
  for (const i of $("ujian").querySelectorAll("input")) {
    if (i.value.trim().toLowerCase() !== kunci[i.dataset.n]) throw new Error(`Kata ke-${+i.dataset.n + 1} tidak cocok. Periksa lagi tulisan Anda.`);
  }
  lupakanFrasa();
  await segarkan();
});
saatKirim($("f-pulih"), async () => {
  await api("pulihkan", { frasa: $("frasa-lama").value, sandi: $("sandi3").value });
  ambil("frasa-lama"), ambil("sandi3");
  await segarkan();
});
saatKirim($("f-perbaiki"), async () => {
  await api("tambah-alamat", { sandi: ambil("sandi5") });
  await segarkan();
});
saatKirim($("f-tambah"), async () => {
  await api("tambah-alamat", { sandi: ambil("sandi6") });
  await segarkan();
});

async function periksa(jumlah) {
  $("terkirim").hidden = true;
  draf = await api("siapkan", { ke: $("ke").value, jumlah, tarif: +$("tarif").value });
  isi("k-jumlah", uang(draf.amount));
  isi("k-ke", draf.to);
  isi("k-biaya", uang(draf.fee) + " UANG");
  isi("k-total", uang(draf.total) + " UANG");
  $("k-sendiri").hidden = !draf.own;
  $("d-kirim").querySelector(".salah").textContent = "";
  $("d-kirim").showModal();
  $("sandi4").focus();
}
let semua = false;
$("semua").onclick = () => {
  semua = true;
  $("jumlah").required = false;
  $("f-kirim").requestSubmit();
  $("jumlah").required = true;
  semua = false;
};
saatKirim($("f-kirim"), () => periksa(semua ? "semua" : bacaJumlah($("jumlah").value)));
saatKirim($("f-pasti"), async () => {
  const r = await api("kirim", { id: draf.id, sandi: ambil("sandi4") });
  $("d-kirim").close();
  $("ke").value = $("jumlah").value = "";
  $("terkirim").hidden = false;
  isi("terkirim", r.peers ? "Terkirim ke jaringan. Tunggu masuk blok sebelum menganggapnya final."
    : "Diterima node Anda, tetapi belum ada peer yang mengakuinya. Biarkan aplikasi terbuka sampai kiriman masuk blok.");
  await segarkan();
});
saatKirim($("f-frasa"), async () => {
  const frasa = await api("frasa", { sandi: ambil("sandi7") });
  $("d-frasa").close();
  tampilkanFrasa(frasa, false);
});
$("buka-riwayat").onclick = () => {
  banyak = Infinity;
  tampil(akhir);
};
$("lihat-frasa").onclick = () => $("d-frasa").showModal();
for (const t of document.querySelectorAll("[data-tutup]")) t.onclick = () => t.closest("dialog").close();
for (const d of document.querySelectorAll("dialog")) {
  d.addEventListener("close", () => d.querySelectorAll("input").forEach((i) => (i.value = "")));
}

$("salin").onclick = async () => {
  try {
    await navigator.clipboard.writeText($("alamat").textContent);
    $("salin").textContent = "Tersalin";
  } catch {
    getSelection().selectAllChildren($("alamat"));
    $("salin").textContent = "Tekan Ctrl+C";
  }
  setTimeout(() => ($("salin").textContent = "Salin alamat"), 2000);
};
for (const r of document.querySelectorAll("[name=alg]")) r.onchange = () => tampil(akhir);
