# UANG: Uang Digital Independen dengan Tanda Tangan Post-Quantum

Draf 0.1, Desember 2026

## Ringkasan

UANG adalah sistem uang elektronik peer-to-peer dengan blockchain sendiri. Ia mengambil model yang sudah teruji dari Bitcoin (UTXO transparan, Proof of Work, 21 juta koin) dan mengganti bagian yang paling rentan terhadap komputer kuantum: tanda tangan. Sejak blok pertama, setiap transaksi ditandatangani dengan standar NIST ML-DSA atau SLH-DSA.

## Masalah

Tanda tangan ECDSA dan Schnorr dapat dipatahkan oleh komputer kuantum yang cukup besar melalui algoritma Shor. Kapan mesin itu ada, tidak ada yang tahu. Jaringan yang sudah besar harus memindahkan jutaan pengguna dan menghadapi koin lama yang kunci publiknya sudah terbuka. Jaringan baru dapat menghindari masalah itu dengan tidak pernah memakai kriptografi lama.

## Rancangan

**Kepemilikan.** Koin dikunci pada hash dari algoritma dan kunci publik. Pengguna memilih ML-DSA-65 untuk pemakaian sehari-hari, atau SLH-DSA yang hanya bergantung pada fungsi hash untuk simpanan jangka panjang.

**Kelincahan kriptografi.** Setiap algoritma punya jadwal aktif, berhenti menerima output baru, dan nonaktif. Bila satu algoritma melemah, jaringan dapat berpindah tanpa mengubah format dasar.

**Konsensus.** Rantai dengan kerja terbesar menang. UangHash membutuhkan 2 MiB memori per percobaan agar komputer biasa dapat ikut menambang. Difficulty disesuaikan di setiap blok.

**Penerbitan.** 10 UANG per blok, dibagi dua setiap 1.050.000 blok, hingga maksimum 21 juta. Tidak ada premine. Coinbase genesis tidak punya output.

**Tanpa pengendali.** Tidak ada kunci admin, saldo yang bisa diubah, atau server yang harus dipercaya. Setiap node memeriksa semua aturan sendiri.

## Harga yang dibayar

- Transaksi sekitar 5,4 KB, sekitar 38 kali transaksi Bitcoin biasa. Kapasitasnya sekitar 3 transaksi per detik.
- UangHash adalah konstruksi baru dan perlu ditinjau ahli. Ia memperkecil keuntungan perangkat khusus, bukan menghapusnya.
- Jaringan Proof of Work yang masih kecil rentan terhadap serangan 51%.
- Transaksi transparan: siapa pun dapat menelusuri aliran dana.
- ML-DSA dan SLH-DSA jauh lebih muda daripada ECDSA. "Post-quantum" berarti belum ada serangan yang diketahui, bukan jaminan.

## Status

Kriptografi, inti rantai, konsensus, dan miner lokal sudah berjalan dan diuji. Jaringan, wallet, explorer, testnet, audit, dan mainnet belum ada. Lihat [ROADMAP](ROADMAP.md) dan [spesifikasi](TECHNICAL_SPEC.md).
