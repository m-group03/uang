# Keamanan UANG

UANG memakai kriptografi yang **dirancang** tahan komputer kuantum. Itu bukan klaim kebal. Belum ada audit independen atas kode ini.

## Ancaman kuantum

| Ancaman | Dampak pada UANG | Mitigasi | Risiko tersisa |
|---|---|---|---|
| Algoritma Shor | Mematahkan ECDSA/RSA; tidak berlaku untuk kisi dan hash | Tidak ada ECDSA di mana pun | Terobosan baru terhadap kisi |
| Algoritma Grover | Pencarian preimage SHAKE256 256-bit menjadi sekitar 2¹²⁸ langkah kuantum | Keluaran 256 bit | Praktis tidak ada |
| Grover untuk mining | Penambang kuantum mendapat percepatan kuadratik | Sirkuit harus memuat 2 MiB keadaan, sehingga sangat mahal | Keuntungan bagi pemilik mesin kuantum besar di masa jauh |
| Tabrakan hash | Sekitar 2¹²⁸ klasik | Domain terpisah, keluaran 256 bit | Praktis tidak ada |
| Serangan pada tanda tangan | Pemalsuan bila ML-DSA melemah | SLH-DSA berbasis hash tersedia sejak genesis; jadwal algoritma | Dana di alamat ML-DSA harus sempat dipindahkan |
| Kunci terekspos lama | Kunci publik di rantai bisa diserang bertahun-tahun | Alamat hanya memuat hash; anjuran satu alamat sekali pakai | Pemakaian ulang alamat |
| Downgrade | Penyerang memaksa algoritma lemah | Id algoritma ikut di-hash ke alamat dan disimpan di output | Tidak diketahui |

## Ancaman klasik

| Ancaman | Mitigasi sekarang | Belum ada |
|---|---|---|
| Serangan 51% | Aturan kerja terbesar, penahanan reorganisasi > 720 blok | **Risiko terbesar.** Jaringan kecil dengan PoW CPU mudah dikalahkan oleh cloud sewaan atau botnet. Tidak ada solusi selain hashrate jujur yang besar |
| Pembelanjaan ganda, replay | Aturan UTXO; hash genesis di setiap tanda tangan | |
| Pencetakan koin, overflow | Aritmetika terperiksa, `overflow-checks` aktif di rilis, audit suplai | |
| Manipulasi waktu | Median 11 blok, batas 600 detik, ASERT | |
| Blok atau transaksi cacat | Enkode kanonik, batas alokasi, uji data acak, urutan pemeriksaan murah ke mahal | Fuzzing terpandu cakupan berjalan lama |
| Header palsu tanpa kerja | `bits`, waktu, dan induk dicek sebelum PoW (5 ms); pengirim diblokir 24 jam | |
| Sybil | Batas sambungan per IP dan per kelompok jaringan; penggusuran mengenai kelompok terpadat | Penyerang dengan banyak /16 berbeda tetap mampu, hanya lebih mahal |
| Eclipse | Buku alamat berkeranjang, sambungan keluar dari kelompok berbeda, jangkar, rotasi saat ujung macet, peringatan operator | Keragaman ASN; uji di internet nyata (Tahap 9). Dengan satu bootstrap saja, node baru bergantung pada kejujurannya |
| Banjir pesan, memori, slowloris | Batas laju, batas antrean dan ukuran, tenggat jabat tangan dan pesan, 64 jabat tangan bersamaan | Banjir lalu lintas mentah harus ditahan penyedia jaringan |
| Rantai murah atau blok ditahan | Isi blok hanya diunduh setelah kerjanya terbukti lebih besar; unduhan macet dialihkan | |
| Penyadapan antar node | Kanal hibrida ML-KEM-768 + X25519, ChaCha20-Poly1305 | **Identitas peer tidak diautentikasi**: penyerang aktif di jalur bisa menjadi perantara. Ia tidak bisa memalsukan blok atau transaksi. Asal transaksi masih bisa ditebak pengamat yang tersambung ke banyak node |
| Partisi jaringan | Pulih sendiri ke rantai dengan kerja terbesar | Partisi lebih dari 720 blok (sekitar sehari) ditahan sampai operator menyetujui |
| Pencurian seed | Seed terenkripsi Argon2id; dihapus dari memori saat drop; tidak pernah dikirim ke mana pun; tanda tangan offline | Malware di komputer yang membuka wallet tetap bisa mencurinya. `uang-miner keygen` menyimpan seed **tanpa enkripsi**; pakai alamat dari `uang-wallet` |
| Perangkat online menipu penanda tangan | Kunci input dan kembalian diturunkan ulang; nilai input ikut ditandatangani; batas biaya | Pengguna tetap harus mencocokkan alamat tujuan di layar perangkat offline |
| Halaman web atau program lain memanggil RPC | Hanya loopback; token acak di berkas 0600; `Origin` dan `Host` asing ditolak; batas sambungan, ukuran, dan waktu | Program yang berjalan sebagai pengguna yang sama dapat membaca token. Ia bisa menghentikan node, tetapi node tidak menyimpan kunci |
| Explorer palsu atau dibobol | Tidak menyimpan data dan hanya memanggil metode pembaca; tanpa skrip pihak ketiga; bukti dapat diperiksa di browser | Server yang jahat juga mengirim skrip pemeriksanya. Hanya node sendiri yang memberi kepastian |
| Halaman web lain memanggil wallet desktop | Hanya loopback; token acak per sesi; `Origin` dan `Host` asing ditolak; CSP ketat; kata sandi untuk setiap kiriman | Ekstensi browser yang jahat dapat membaca kata sandi dan frasa yang diketik |
| Basis data node rusak | Log blok ber-checksum sebagai sumber kebenaran; `--reindex`; `uang-miner status` menghitung ulang semuanya | Kerusakan diam-diam pada `state.redb` baru ketahuan saat diperiksa |
| Daftar alamat diganti | `uang-wallet verify` | Tidak diperiksa otomatis saat `receive` |

## Library kriptografi

Tidak ada implementasi Rust murni untuk ML-DSA yang kami temukan sudah diaudit secara independen dan menyeluruh (Desember 2026):

| Library | Catatan |
|---|---|
| **fips204 0.5.2, fips205 0.5.0 (dipakai)** | Rust tanpa `unsafe`. Tidak menyebut audit pihak luar. RUSTSEC-2026-0682 dan -0707 sudah diperbaiki di versi ini |
| ml-dsa 0.1.3 (RustCrypto) | README-nya menyatakan belum pernah diaudit |
| libcrux-ml-dsa 0.0.13 | Sebagian terverifikasi formal, tetapi pernah menerima tanda tangan yang harus ditolak (RUSTSEC-2026-0077, -0125) |

Kanal antar node memakai fips203 0.5.0 (lulus 80 vektor NIST ML-KEM-768, belum diaudit), x25519-dalek 3, dan chacha20poly1305 0.10.1. Cacat di sini membuka isi lalu lintas, bukan dana. Wallet memakai argon2 0.6.0 (RustCrypto, lulus vektor RFC 9106, belum diaudit).

**Pelajaran penting:** bug verifikasi seperti itu bukan sekadar risiko pemalsuan. Bila dua versi library memberi putusan berbeda, jaringan terbelah. Karena itu:

- versi library kriptografi dikunci persis (`=`), dan menaikkannya diperlakukan sebagai perubahan konsensus;
- tes membandingkan putusan ketiga library pada vektor NIST dan ratusan tanda tangan yang dirusak;
- setiap tanda tangan baru diverifikasi ulang sebelum dikeluarkan.

Brief meminta tidak mengandalkan library kriptografi yang tidak diaudit. Syarat itu **belum terpenuhi** dan menjadi penghalang mainnet: `fips203`, `fips204`, `fips205`, dan UangHash harus masuk cakupan audit Tahap 11.

## Melaporkan celah

Jangan buka laporan publik. Alamat pelaporan privat harus ditetapkan sebelum testnet publik.
