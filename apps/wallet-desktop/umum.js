// Dipakai wallet dan dasbor mining. Semua teks masuk lewat textContent, tidak pernah sebagai HTML.
export const $ = (id) => document.getElementById(id);

// Token hanya ada di fragmen alamat; dipindahkan ke tab ini lalu dihapus dari bilah alamat.
if (location.hash.length > 1) {
  sessionStorage.setItem("token", location.hash.slice(1));
  history.replaceState(null, "", location.pathname);
}
for (const a of document.querySelectorAll("nav a")) {
  a.toggleAttribute("aria-current", a.pathname === location.pathname);
}

export async function api(nama, isi = {}) {
  let r;
  try {
    r = await fetch("/api/" + nama, {
      method: "POST",
      headers: { Authorization: "Bearer " + sessionStorage.getItem("token"), "Content-Type": "application/json" },
      body: JSON.stringify(isi),
    });
  } catch {
    throw new Error("Aplikasi sudah ditutup. Jalankan lagi uang-app.");
  }
  const v = await r.json();
  if (!r.ok) throw new Error(v.error);
  return v;
}

export const angka = (n, d = 0) => n.toLocaleString("id-ID", { maximumFractionDigits: d });
// Nilai penuh tanpa pembulatan. Suplai penuh dalam sen masih di bawah 2^53.
export function uang(sen) {
  const b = BigInt(sen), k = 100000000n;
  const pecah = (b % k).toString().padStart(8, "0").replace(/0+$/, "");
  return (b / k).toLocaleString("id-ID") + (pecah && "," + pecah);
}
export const jam = (detik) => new Date(detik * 1000).toLocaleString("id-ID", { dateStyle: "medium", timeStyle: "short" });
export function lama(d) {
  if (!isFinite(d)) return "belum terukur";
  if (d < 90) return `${angka(Math.max(d, 0), d < 10 ? 1 : 0)} detik`;
  if (d < 5400) return `${angka(d / 60)} menit`;
  if (d < 172800) return `${angka(d / 3600, 1)} jam`;
  return `${angka(d / 86400)} hari`;
}
export const ringkas = (s) => s.slice(0, 10) + "…" + s.slice(-6);

export function buat(nama, isi = "", kelas = "") {
  const e = document.createElement(nama);
  if (kelas) e.className = kelas;
  e.append(isi);
  return e;
}
// Isi tabel; label kolom dipakai tampilan ponsel. Tidak menyentuh DOM bila datanya sama.
export function tabel(tbody, kunci, baris) {
  const k = JSON.stringify(kunci);
  if (tbody.dataset.k === k) return;
  tbody.dataset.k = k;
  const label = [...tbody.parentElement.querySelectorAll("th")].map((t) => t.textContent);
  tbody.replaceChildren(...baris().map((sel) => {
    const tr = document.createElement("tr");
    sel.forEach((s, i) => {
      const td = document.createElement("td");
      td.dataset.l = label[i];
      const d = document.createElement("div");
      d.append(...[s].flat());
      td.append(d);
      tr.append(td);
    });
    return tr;
  }));
}
export const isi = (id, teks) => {
  const e = $(id);
  if (e.textContent !== teks) e.textContent = teks;
};
// Jalankan aksi formulir sekali saja, dan tampilkan kesalahannya di formulir itu.
export function saatKirim(form, aksi) {
  const tombol = form.querySelector("button:not([type=button])"), salah = form.querySelector(".salah");
  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    if (tombol.disabled) return;
    const teks = tombol.textContent, sibuk = tombol.dataset.sibuk || teks;
    tombol.disabled = true;
    tombol.textContent = sibuk;
    salah.textContent = "";
    try {
      await aksi();
    } catch (x) {
      salah.textContent = x.message[0].toUpperCase() + x.message.slice(1);
    } finally {
      tombol.disabled = false;
      if (tombol.textContent === sibuk) tombol.textContent = teks;
    }
  });
}

function simpul(s) {
  const n = s.node;
  if (n.error) return "Node tidak menjawab";
  const peer = n.peers ? `${n.peers} peer` : "tanpa peer";
  return `${s.network}, blok ${angka(n.height)}, ${n.syncing ? "menyinkronkan" : peer}`;
}
// Perbarui terus-menerus; satu permintaan pada satu waktu.
export function pantau(tampil) {
  let jalan = Promise.resolve();
  const sekali = () => (jalan = jalan.then(async () => {
    try {
      const s = await api("keadaan");
      isi("simpul", simpul(s));
      // Keadaan tanpa peer sudah tertulis di kepala halaman.
      const kabar = [s.node.error && `Node: ${s.node.error}`, ...(s.node.warnings || []).filter((w) => w !== "tidak ada peer")].filter(Boolean);
      $("kabar").hidden = !kabar.length;
      isi("kabar", kabar.join(". "));
      tampil(s);
    } catch (e) {
      $("kabar").hidden = false;
      isi("kabar", e.message);
    }
  }));
  const ulang = () => sekali().then(() => setTimeout(ulang, document.hidden ? 10000 : 2000));
  ulang();
  return sekali;
}
