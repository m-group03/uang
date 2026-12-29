# Devnet privat (Tahap 9)

Tujuannya membuktikan UANG bekerja di internet sungguhan: minimal 5 node di lokasi berbeda selama 2 minggu. Semua langkah bisa dilakukan dari ponsel lewat situs penyedia server.

## Yang dibutuhkan

- 5 server Linux kecil (VPS): 1 vCPU, 1 GB RAM, 20 GB disk, IPv4 publik, Ubuntu 24.04 atau 22.04.
- Di 5 kota berbeda, sebaiknya lebih dari satu benua dan lebih dari satu penyedia.
- Penyedia yang punya kolom **User data**, **Cloud-init**, atau **Startup script** saat membuat server. Dengan kolom itu Anda tidak perlu terminal.

Koin devnet tidak bernilai, dan devnet dapat diulang dari nol kapan saja.

## 1. Server pertama

Buat satu server dan tempel ini di kolom User data:

```sh
#!/bin/bash
export UANG_PANTAU=1
curl -fsSL https://raw.githubusercontent.com/m-group03/uang/main/scripts/pasang-node.sh | bash
```

Setelah 10 sampai 30 menit, buka `http://IP-SERVER-PERTAMA:17660/` di browser. Bila halaman explorer muncul, catat IP itu.

## 2. Empat server lain

Tempel ini, ganti `IP-SERVER-PERTAMA`:

```sh
#!/bin/bash
export UANG_SEED=IP-SERVER-PERTAMA:17650
curl -fsSL https://raw.githubusercontent.com/m-group03/uang/main/scripts/pasang-node.sh | bash
```

Setiap node menemukan node lain sendiri, dan pemantau di server pertama menemukan semuanya.

## 3. Memantau

Buka `http://IP-SERVER-PERTAMA:17660/jaringan`. Halaman itu diperbarui dari ukuran setiap menit.

| Yang terlihat | Artinya |
|---|---|
| Sehat | Node menyala dan sepakat dengan yang lain |
| Berbeda ujung | Tertinggal atau di cabang lain. Wajar sebentar; laporkan bila lebih dari 30 menit |
| Mati | Tidak menjawab. Periksa server di situs penyedianya |
| Jam meleset | Waktu sebar dari node itu tidak bisa dipercaya |

Difficulty mulai sangat rendah, jadi pada jam-jam pertama blok datang jauh lebih cepat dari 2 menit dan banyak yang kalah. Itu bukan ukuran yang dinilai.

## Kriteria lulus

- Sedikitnya 5 node, masing-masing terjangkau minimal 99% selama 14 hari.
- Memori tidak terus naik dan tidak ada node yang berhenti sendiri selama 7 hari (syarat Tahap 7).
- Setelah difficulty stabil: 99% blok sampai di semua node dalam 10 detik, dan blok yang kalah di bawah 2%.
- Semua node berada di rantai yang sama setelah pemutusan dan penyambungan sengaja.
- Kedalaman reorganisasi terbesar dicatat, lalu jarak blok final ditetapkan darinya.

## Untuk yang memakai terminal

```sh
systemctl status uang-node uang-explorer uang-miner
journalctl -u uang-node -n 50
sudo -u uang /opt/uang/bin/uang-node rpc getinfo --data /var/lib/uang/node
```

Memperbarui: jalankan lagi baris `curl ... | bash`. Pengaturan di `/etc/uang.conf` dan data rantai dipertahankan.

## Keamanan

- Skrip dijalankan sebagai root dari cabang `main`. Untuk mengunci isinya, ganti `main` di alamat dengan hash commit, dan tambahkan `export UANG_VERSI=HASH-COMMIT`.
- Node berjalan sebagai pengguna `uang` tanpa hak lain. Yang terbuka hanya port 17650 (P2P) dan 17660 (explorer, hanya-baca, tanpa HTTPS). RPC tetap di dalam server.
- Kunci penambang dibuat di server **tanpa enkripsi** (`/var/lib/uang/kunci-devnet.seed`). Itu hanya layak untuk devnet. Isi `UANG_ALAMAT` bila ingin memakai alamat wallet sendiri.
- Siapa pun yang tahu IP dapat ikut jaringan. Pada devnet kecil, orang dengan komputer kuat bisa menguasai mining, jadi jangan sebarkan IP-nya selama pengujian.
