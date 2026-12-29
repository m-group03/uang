# Spesifikasi Teknis UANG

Versi protokol 1. Dokumen ini normatif. `scripts/verify_vectors.py` adalah implementasi kedua (Python, pustaka standar saja) dari bagian 2, 5, dan 6 dan harus selalu cocok dengan kode Rust.

## 1. Ringkasan parameter

| Parameter | Nilai | Alasan singkat |
|---|---|---|
| Suplai maksimum | 21.000.000 UANG | Keputusan proyek |
| Satuan terkecil | 1 sen = 10⁻⁸ UANG | Presisi sama dengan Bitcoin, muat di u64 |
| Jarak blok | 120 detik | Lihat 1.1 |
| Subsidi awal | 10 UANG | 10 × 1.050.000 × 2 = 21 juta |
| Halving | setiap 1.050.000 blok (3,995 tahun) | Laju tahunan sama dengan Bitcoin |
| Difficulty | ASERT per blok, waktu paruh 8 jam | Lihat 6 |
| Ukuran blok maksimum | 2.000.000 byte | Lihat 1.2 |
| Kematangan coinbase | 100 blok | Mencegah koin hilang akibat reorganisasi |
| Tanda tangan | ML-DSA-65; alternatif SLH-DSA-SHAKE-128s | Lihat 3 |
| Hash | SHAKE256, keluaran 256 bit | Lihat 2 |
| PoW | UangHash v1, 2 MiB | Lihat 5 |
| Batas waktu ke depan | 600 detik | Kebijakan penerimaan berdasarkan jam lokal |
| Waktu minimum | lebih besar dari median 11 blok terakhir | Mencegah mundurnya waktu |

### 1.1 Jarak blok: 120 detik

Pilihan yang dipertimbangkan: 600 detik (seperti Bitcoin) memberi blok yatim paling sedikit tetapi konfirmasi pertama lambat; 30 detik terasa cepat tetapi blok besar dengan tanda tangan post-quantum sulit merambat tepat waktu dan penambang besar diuntungkan. 120 detik adalah kompromi. Laju penerbitan per tahun tidak berubah oleh pilihan ini. Angka ini harus divalidasi dengan pengukuran propagasi pada Tahap 9 sebelum testnet publik.

### 1.2 Kapasitas

Transaksi ML-DSA-65 dengan 1 input dan 2 output berukuran **5.402 byte** (Bitcoin sekitar 141 vbyte). Blok penuh memuat sekitar 370 transaksi seperti itu, atau **sekitar 3 transaksi per detik**. Bila semua blok penuh, rantai tumbuh sekitar 526 GB per tahun. Ini harga nyata dari tanda tangan post-quantum. Menaikkan ukuran blok menaikkan kapasitas tetapi mempersulit orang biasa menjalankan full node.

## 2. Hash dan enkode

`H(tag, data) = SHAKE256(len(tag) sebagai u8 || tag || data)`, 32 byte kecuali disebut lain. Setiap kegunaan punya tag sendiri, sehingga hash dari satu konteks tidak pernah sah di konteks lain.

Pilihan: SHA-256 ganda (terbukti, tetapi brief meminta tidak bergantung padanya), BLAKE3 (cepat, bukan standar NIST), SHAKE256 (standar FIPS 202, juga dipakai di dalam ML-DSA dan SLH-DSA). **Dipilih SHAKE256**: satu keluarga hash untuk seluruh sistem. Risikonya, cacat pada Keccak akan berdampak ke semua bagian sekaligus.

Bilangan ditulis little-endian dengan panjang tetap. Jumlah elemen adalah u32. Tidak ada enkode alternatif, dan byte sisa ditolak.

**Transaksi (inti)**: `version u16 | n_in u32 | n_in × (txid 32 | index u32) | n_out u32 | n_out × (value u64 | lock_version u8 | lock_hash 32) | lock_height u32 | extra_len u32 | extra`

**Transaksi (penuh)**: `inti | n_wit u32 | n_wit × (alg u8 | kunci publik | tanda tangan)`. Panjang kunci dan tanda tangan ditentukan oleh `alg`.

- `txid = H("UANG/txid/v1", inti)`
- `wtxid = H("UANG/wtxid/v1", penuh)`

**Header (124 byte)**: `version u32 | prev 32 | tx_root 32 | witness_root 32 | timestamp u64 | bits u32 | height u32 | nonce u64`

- `id blok = H("UANG/block/v1", header)`

**Merkle**: daun `H("UANG/merkle-leaf/v1", item)`, simpul `H("UANG/merkle-node/v1", kiri || kanan)`. Simpul tanpa pasangan naik apa adanya. Ini menutup CVE-2012-2459 yang ada pada skema duplikasi Bitcoin.

**`bits`**: format ringkas ala Bitcoin. Hanya bentuk kanonik yang sah.

## 3. Tanda tangan dan alamat

| | ML-DSA-65 (id 1) | SLH-DSA-SHAKE-128s (id 2) |
|---|---|---|
| Standar | FIPS 204 | FIPS 205 |
| Dasar keamanan | kisi (lattice) | hanya hash |
| Kategori NIST | 3 | 1 |
| Kunci publik / tanda tangan | 1.952 / 3.309 byte | 32 / 7.856 byte |
| Tanda tangani / verifikasi (diukur, x86-64) | 0,9 ms / 0,14 ms | 1.600 ms / 1,4 ms |
| Peran | bawaan | simpanan jangka panjang; cadangan bila kisi melemah |

ML-DSA-44 lebih hemat 1.529 byte per input, tetapi hanya kategori 2. Nilai di blockchain harus bertahan puluhan tahun dan kunci tidak bisa ditarik kembali, jadi margin ML-DSA-65 dipilih. ML-KEM (FIPS 203) bukan algoritma tanda tangan; ia dipakai untuk kanal terenkripsi antar node (bagian 9).

Kedua algoritma memakai mode "pure" dengan string konteks `UANG-TX-v1` dan penandatanganan hedged.

- `lock_hash = H("UANG/address/v1", alg || kunci publik)`
- Alamat: Bech32m atas `alg` diikuti `lock_hash`. Awalan `duang` (devnet), `ruang` (regtest).
- Karena `alg` ikut di-hash dan disimpan di output, pembelanja tidak dapat memilih algoritma lain.
- Kunci publik baru terlihat di rantai ketika output dibelanjakan. Pakai alamat baru untuk setiap penerimaan.

**Turunan kunci**: `seed = H("UANG/derive/v1", induk || alg || akun u32 || indeks u32)`. Semua turunan hardened; tidak ada padanan xpub.

**Pesan yang ditandatangani**:

- `umum = H("UANG/sighash-common/v1", hash genesis || inti || n u32 || semua output yang dibelanjakan)`
- `pesan[i] = H("UANG/sighash-input/v1", umum || i u32)`

Hash genesis mencegah replay lintas jaringan. Nilai output yang dibelanjakan ikut ditandatangani, sehingga perangkat offline tidak bisa ditipu soal biaya.

### Jadwal algoritma

Tiap algoritma punya tiga tinggi blok: `active_from`, `no_new_outputs_from`, `disabled_from`. Migrasi berjalan bertahap: aktifkan pengganti, larang output baru untuk yang lama, dan baru nonaktifkan setelah masa pindah yang panjang. Versi yang tidak dikenal selalu ditolak. Mengubah jadwal adalah perubahan konsensus dan butuh proses UIP.

## 4. Validasi

**Header**: versi 1; induk dikenal; tinggi = induk + 1; `bits` tepat sama dengan hasil bagian 6; waktu > median 11 blok dan ≤ jam lokal + 600 detik; PoW memenuhi target.

**Blok**: ukuran ≤ batas; transaksi pertama dan hanya itu yang coinbase; kedua akar Merkle cocok.

**Coinbase**: tanpa input dan witness; `lock_height` = tinggi blok; `extra` ≤ 100 byte; total output ≤ subsidi + biaya. Kelebihan yang tidak diambil tidak pernah terbit.

**Transaksi biasa**: versi 1; minimal satu input dan output; tidak ada output nol; semua jumlah ≤ 21 juta UANG dengan aritmetika terperiksa; `extra` kosong; tidak ada input ganda; `lock_height` ≤ tinggi blok; setiap input ada dan belum dibelanjakan; coinbase berumur ≥ 100 blok; kunci cocok dengan `lock`; tanda tangan sah; input ≥ output. Transaksi boleh membelanjakan output transaksi sebelumnya di blok yang sama.

**Pemilihan rantai**: kerja kumulatif terbesar, dengan kerja = ⌊2²⁵⁶ / (target + 1)⌋. Bila sama persis, yang pertama diterima menang.

**Finalitas** bersifat probabilistik. Anjuran untuk devnet: 10 konfirmasi (sekitar 20 menit), lebih banyak untuk nilai besar. Angka ini bergantung pada total hashrate dan harus ditinjau ulang sebelum mainnet.

**Penahanan reorganisasi (kebijakan lokal, bukan konsensus)**: reorganisasi lebih dari 720 blok (sekitar satu hari) ditahan sampai operator menyetujui. Manfaatnya, penyerang tidak dapat diam-diam menulis ulang sejarah panjang. Risikonya, partisi jaringan lebih dari sehari butuh tindakan manusia untuk pulih, dan node yang baru bergabung bisa memilih cabang berbeda dari node lama.

## 5. UangHash v1

Pilihan yang dipertimbangkan:

| Pilihan | Kelebihan | Risiko |
|---|---|---|
| SHA3-256 langsung | verifikasi mikrodetik, sederhana | cepat dikuasai GPU/ASIC |
| RandomX | sudah diaudit, sangat baik di CPU | C++ besar dan kompleks, bukan rancangan sendiri |
| UangHash | sederhana, bisa ditinjau, seluruhnya Rust | **konstruksi baru yang belum ditinjau pihak luar** |

Brief meminta rancangan mandiri, jadi dipilih UangHash, dengan syarat lapisan luarnya hash standar.

```
s    = SHAKE256("UANG/pow-seed/v1", header), 200 byte = 25 lane u64
ulangi untuk setiap baris r dari 16384 baris:
    s = Keccak-p[1600,12](s);  pad[r] = s[0..16]
ulangi 8192 kali:
    a = s[24]
    untuk k = 0..15:
        x = pad[a mod 16384][k]
        a = rotl64((a xor x) * (s[k] | 1), 29)
        s[k] = s[k] xor a
    s = Keccak-p[1600,12](s)
    pad[s[16] mod 16384] ^= s[0..16]
hasil = H("UANG/pow-final/v1", header || s)
```

Blok sah bila `hasil`, dibaca big-endian, ≤ target.

- Memori 2 MiB per percobaan, 131.072 pembacaan acak berantai.
- Terukur: 5,4 ms per hash pada satu inti, sekitar 700 H/s pada 4 inti. Verifikasi PoW satu tahun header butuh sekitar 24 menit pada satu inti.
- Bila bagian memori ternyata lemah, yang hilang adalah ketahanan terhadap perangkat khusus. Setiap percobaan tetap harus menghitung SHAKE256 terakhir.
- **Bukan klaim anti-ASIC.** SRAM 2 MiB pada chip khusus tetap mungkin, dan Keccak murah di perangkat keras.

## 6. Difficulty

`target = target_induk × 2^((waktu_induk − waktu_kakek − 120) / 28800)`, dibatasi pada `[1, target termudah]`. Blok 1 memakai `bits` genesis.

Eksponen dihitung sebagai bilangan tetap 16 bit pecahan, dengan pembagian memotong ke nol. Untuk bagian pecahan `f`:

`faktor = 65536 + ((195766423245049·f + 971821376·f² + 5127·f³ + 2⁴⁷) >> 48)`

Ini pendekatan yang sama dengan aserti3-2d Bitcoin Cash (galat < 0,013%). Bedanya, UANG memakai bentuk relatif terhadap induk, bukan jangkar tetap, agar waktu peluncuran yang meleset dari waktu genesis tidak membuat utang blok murah.

Dalam simulasi 27.000 blok dengan hashrate naik dan turun 10×, rata-rata kembali ke 119 sampai 120 detik.

## 7. Genesis

Coinbase genesis **tidak punya output**, sehingga tidak ada premine yang mungkin tersembunyi.

- devnet: `3ffbdff7479aa32eaca8fb340eea45bca1f3961b786ccfe6324d0c02ca2715ba`
- regtest: `03a90412b2be7bdd37a7cab5350d454169cfdcd1e8081b337f682e4cb2108976`

Genesis testnet dan mainnet belum ada.

## 8. Mempool (kebijakan lokal)

Biaya minimum 10 sen per byte (sekitar 0,00054 UANG untuk transaksi umum); transaksi ≤ 100.000 byte; 25 leluhur; total 64 MiB dengan pengusiran tarif terendah; pembelanjaan ganda ditolak, yang pertama terlihat menang. Belum ada penggantian transaksi (RBF).

## 9. Protokol P2P (versi 1)

Bukan bagian konsensus: dua node dengan versi protokol berbeda tetap berada di rantai yang sama. Kode: `crates/uang-network`.

**Jabat tangan.** Pemulai mengirim `"UANGP2P1"` + 8 byte pertama hash genesis + kunci publik X25519 (32) + kunci enkapsulasi ML-KEM-768 (1184). Penjawab memeriksa 16 byte pertama sebelum melakukan kriptografi apa pun, lalu mengirim kunci publik X25519 (32) + ciphertext ML-KEM (1088). Kunci sesi:

`SHAKE256("UANG/p2p-session/v1", ss_mlkem ‖ ss_x25519 ‖ hash_genesis ‖ pesan_1 ‖ pesan_2, 64 byte)`

32 byte pertama untuk arah pemulai ke penjawab, sisanya untuk arah balik. Titik X25519 berorde kecil ditolak.

**Bingkai.** `panjang u32 LE ‖ ChaCha20-Poly1305(pesan)`. Panjang mencakup tag 16 byte dan menjadi data terautentikasi. Nonce adalah 4 byte nol + penghitung u64 LE per arah. Pesan paling besar 2.100.000 byte.

**Pesan.** Byte pertama adalah jenis. Bilangan LE; jumlah elemen daftar memakai enkode bagian 2. Alamat: IPv6 atau IPv4-mapped (16) + port u16 + waktu u64.

| Jenis | Isi | Batas |
|---|---|---|
| 0 Hello | versi u32, nonce u64, tinggi u32, port u16, layanan u8 (0 penuh, 1 bootstrap, 2 pangkas) | tepat sekali, pesan pertama |
| 1, 2 Ping, Pong | u64 | |
| 3, 4 GetAddr, Addr | daftar alamat | 250; dijawab sekali, hanya untuk sambungan masuk |
| 5, 6 GetHeaders, Headers | locator hash; daftar header | 64; 500 |
| 7, 8, 9 GetBlocks, Block, NotFound | hash; blok; hash | 8 per permintaan |
| 10 AnnounceBlock | header | |
| 11, 12, 13 AnnounceTx, GetTx, Tx | txid; txid; transaksi | 1000; 100 |

**Sinkronisasi.** Header lebih dulu. Setiap header diperiksa lengkap dengan PoW. Isi blok hanya diminta bila kerja rantai header itu melebihi rantai aktif, paling banyak 8 blok per peer dalam jendela 64 blok, dari banyak peer sekaligus. Peer yang diam 60 detik diputus dan bagiannya dialihkan. Header diminta ulang ke setiap peer tiap 30 detik, sehingga partisi pulih walau pengumuman hilang.

**Sanksi.** Pada 100 poin, peer diputus dan IP-nya diblokir 24 jam. Peer yang ditambahkan operator hanya diputus.

| Poin | Pelanggaran |
|---|---|
| 100 | pesan cacat, header atau blok tidak sah, tanda tangan palsu |
| 34 | menahan blok yang ditawarkan |
| 20 | blok tidak diminta, header tidak menyambung |
| 2 | transaksi tidak diminta |
| 0 | biaya rendah, input belum dikenal, jam terlalu maju |

**Batas laju.** 50 pesan per detik dengan simpanan 1000. Kelebihan tidak dibuang; pembacaan melambat sehingga pengirim tertahan sendiri. Alamat: 260 di awal, lalu 1 per 10 detik.

**Buku alamat.** Tabel baru 256 × 64, tabel teruji 64 × 64. Posisi berasal dari hash berkunci rahasia atas kelompok jaringan (/16 IPv4, /32 IPv6). Satu kelompok sumber mencapai paling banyak 32 keranjang baru. Alamat sehat tidak digusur. Sambungan: 8 keluar dari kelompok berbeda, 64 masuk (3 per IP, 12 per kelompok), 2 jangkar disimpan antar restart, uji alamat acak tiap 2 menit, dan ganti satu peer bila tidak ada blok selama 40 menit.

## 10. Wallet

Bukan konsensus, tetapi harus sama antar implementasi agar cadangan bisa dipindahkan.

- **Kunci:** `SHAKE256("UANG/derive/v1", seed ‖ id_algoritma ‖ akun u32 ‖ indeks u32)`. Akun 0 menerima, akun 1 kembalian.
- **Frasa:** seed 256 bit ‖ byte pertama `H("UANG/mnemonic/v1", seed)`, dibagi menjadi 24 kelompok 11 bit, dari bit paling berarti, ke daftar kata Inggris BIP-39.
- **Berkas:** `"UANGWLT1"` ‖ hash genesis ‖ m KiB, t, p (u32 LE) ‖ salt 16 ‖ nonce 12 ‖ ChaCha20-Poly1305(seed). Kunci dari Argon2id versi 0x13; semua byte sebelum seed terautentikasi.
