# Peta Jalan dan Kriteria Kelulusan

Tahap berikutnya baru dimulai setelah semua kriteria tahap sebelumnya terpenuhi.

**1. Riset dan arsitektur**
- [x] Setiap parameter konsensus punya nilai dan alasan
- [x] Threat model kuantum dan klasik
- [x] Spesifikasi cukup untuk implementasi kedua (`scripts/verify_vectors.py` cocok)

**2. Fondasi kriptografi**
- [x] Lulus 93 vektor NIST ACVP (ML-DSA-65 dan SLH-DSA-SHAKE-128s), ditambah 80 vektor ML-KEM-768 untuk Tahap 5
- [x] Putusan verifikasi sama dengan dua implementasi ML-DSA lain
- [x] Tanda tangan rusak, panjang salah, dan konteks salah ditolak tanpa panik

**3. Inti blockchain**
- [x] Setiap aturan transaksi dan blok punya tes yang melanggarnya
- [x] Reorganisasi mengembalikan UTXO secara persis; cabang tidak sah tidak merusak rantai
- [x] Pulih dari penulisan yang terpotong; kerusakan di tengah berkas dilaporkan

**4. Konsensus dan mining**
- [x] Miner menghasilkan rantai devnet yang lolos validasi ulang dari genesis
- [x] Suplai UTXO sama dengan rumus
- [x] Difficulty kembali ke 120 detik setelah perubahan hashrate 10×
- [ ] Tinjauan UangHash oleh kriptografer independen (**wajib sebelum testnet publik**)

**5. Jaringan P2P**
- [x] Lima node sinkron tanpa server pusat, juga tiga node yang saling menemukan lewat bootstrap lalu berjalan tanpanya
- [x] Partisi pulih sendiri; transaksi dari cabang yang kalah kembali ke mempool
- [x] Peer jahat diblokir: header tanpa kerja, blok tidak sah, tanda tangan palsu, pesan cacat, blok ditahan
- [x] Uji racun buku alamat (eclipse), batas Sybil, dan banjir pesan
- [ ] Uji antar komputer lewat internet (dilakukan di Tahap 9; sejauh ini semua uji berjalan di satu mesin)

**6. Wallet**
- [x] Buat, terima, kirim, cadangkan, dan pulihkan; diuji melawan node dan jaringan sebenarnya
- [x] Tanda tangan offline ujung ke ujung dengan biner tanpa kode jaringan
- [x] Seed terenkripsi; vektor Argon2id RFC 9106 lulus; setiap byte berkas yang dirusak terdeteksi
- [x] Penanda tangan menolak kembalian palsu, biaya berlebihan, dan nilai input palsu dari perangkat online
- [x] Aplikasi desktop dengan dasbor mining ([APP](APP.md)); alur lengkap diuji di Chromium, dan pemindaian bertahap dicocokkan dengan pemindaian penuh setelah reorganisasi
- [ ] Windows, macOS, dan ponsel

**7. Full node**
- [x] UTXO di disk; membuka ulang 20.000 blok regtest dalam 52 ms
- [x] `kill -9` berulang kali saat blok masuk: tidak ada blok yang sudah diakui yang hilang, dan hasilnya sama dengan validasi ulang penuh
- [x] Mode penuh, arsip, pangkas, dan bootstrap; wallet dan penambang dapat memakai node yang berjalan
- [x] RPC lokal terdokumentasi ([RPC](RPC.md)) dan diuji terhadap penyalahgunaan
- [ ] Daemon stabil 7 hari tanpa henti (belum dilakukan; butuh mesin yang menyala terus)

**8. Explorer**
- [x] Setiap blok, transaksi, saldo, dan riwayat dicocokkan otomatis dengan buku besar yang dihitung ulang dari blok mentah, termasuk setelah reorganisasi
- [x] Bukti Merkle diperiksa di browser; data yang diubah satu karakter pun tertangkap dalam tes
- [x] Masukan jahat, node mati, dan node berjalan ulang ditangani
- [ ] Beban pengunjung nyata di internet (dilakukan bersama Tahap 9)

**9. Devnet privat**: minimal 5 node di lokasi berbeda selama 2 minggu; ukur propagasi blok dan tetapkan jarak blok final. Panduan dan kriteria angka: [DEVNET](DEVNET.md).
- [x] Skrip pemasangan, pencatat kejadian, dan pemantau jaringan; diuji dengan 5 node di jaringan terpisah pada satu mesin
- [ ] 5 server sungguhan selama 2 minggu

**10. Testnet publik**: peserta luar, minimal 3 bulan, program pelaporan celah.

**11. Audit keamanan**: pihak independen untuk konsensus, kriptografi, dan jaringan; semua temuan berat ditutup.

**12. Kesiapan mainnet**: genesis dan difficulty awal ditetapkan terbuka; build dapat direproduksi oleh pihak lain; tinjauan hukum.

**13. Perluasan jaringan independen**: operator node, bootstrap, dan cermin kode di luar tim awal.
