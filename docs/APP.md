# Aplikasi desktop

`uang-app` adalah wallet dan dasbor mining yang tampil di browser komputer Anda sendiri. Full node berjalan di dalamnya, jadi tidak ada server pihak lain yang tahu saldo Anda.

```sh
./scripts/build.sh
./target/release/uang-app --seed IP:17650
```

Tanpa `--seed` atau `--peer`, node berjalan sendirian. Bila `uang-node` sudah berjalan, sambungkan dengan `--node DIR`. Data dan wallet ada di `~/.uang/devnet/`. Semua opsi: `uang-app --help`.

## Yang bisa dilakukan

- **Wallet:** buat wallet baru, pulihkan dari 24 kata, lihat saldo dan riwayat, terima, kirim, tampilkan frasa.
- **Menambang:** pilih jumlah prosesor dan alamat hadiah, lihat hashrate dan blok yang ditemukan. Bila node berhenti atau masih menyinkronkan, penambang menunggu lalu lanjut sendiri.

Berkas wallet sama dengan milik `uang-wallet`, jadi keduanya bisa dipakai bergantian. Tanda tangan offline hanya ada di baris perintah.

## Keamanan

- Halaman hanya dilayani di `127.0.0.1`. Setiap panggilan butuh token acak yang baru setiap aplikasi dibuka; `Host` dan `Origin` asing ditolak.
- Kata sandi diminta setiap kali mengirim. Seed dibuka hanya selama satu tanda tangan dan tidak pernah dikirim ke node atau jaringan.
- Yang ditandatangani persis kiriman yang tampil di layar konfirmasi. Satu draf hanya bisa terkirim sekali.
- Halaman tidak memuat apa pun dari luar, dan teks tidak pernah diperlakukan sebagai HTML.

Batasnya:

- Kata sandi dan frasa 24 kata melewati browser. Ekstensi browser yang jahat atau malware di komputer itu dapat membacanya. Untuk nilai besar, pakai tanda tangan offline.
- Penghapusan rahasia dari memori browser tidak bisa dijamin.
- Program lain yang berjalan sebagai pengguna yang sama dapat membaca berkas wallet terenkripsi.

## Batas saat ini

- Diuji di Linux x86-64 dengan Chromium. Windows dan macOS belum pernah dicoba.
- Setiap dibuka, wallet membaca rantai dari genesis. Setelah itu hanya blok baru yang dibaca.
- Wallet tidak bisa memindai dari node pangkas.
- Belum ada aplikasi ponsel.
