# Arsitektur Implementasi

## Modul

```
uang-crypto      tanda tangan, hash, kunci, alamat          (ada)
   └─ uang-core       blok, transaksi, Merkle, pohon rantai (ada)
        └─ uang-consensus  PoW, difficulty, subsidi, validasi (ada)
             └─ uang-storage   log blok, UTXO, undo          (ada)
                  └─ uang-node     chain manager, mempool     (pustaka ada; daemon Tahap 7)
                       ├─ uang-miner    mining solo           (ada)
                       ├─ uang-network  P2P                   (ada)
                       ├─ uang-rpc      API                   (Tahap 7)
                       └─ uang-explorer                       (Tahap 8)
uang-wallet      hanya bergantung pada crypto dan core        (ada)
```

Aturan: `uang-consensus` bebas I/O dan deterministik; `unsafe` dilarang di seluruh workspace; blok yang ditolak tidak boleh mengubah state (diuji).

## Keputusan penyimpanan

Sekarang: satu log blok append-only dengan checksum dan fsync, UTXO dan data undo di memori, dan validasi ulang penuh saat dibuka. Sederhana dan mudah diaudit, tetapi waktu buka tumbuh sekitar 5,4 ms per blok dan memori mengikuti jumlah UTXO. Tahap 7 menggantinya dengan basis data di disk untuk UTXO dan undo. Kandidat: `redb` (Rust murni) atau RocksDB (matang, C++). Rekomendasi: `redb`, setelah diuji crash.

## Jaringan (`uang-network`)

| Berkas | Isi |
|---|---|
| `transport.rs` | Jabat tangan hibrida dan bingkai terenkripsi |
| `protocol.rs` | Pesan dan batas ukurannya |
| `discovery.rs` | Buku alamat tahan-eclipse |
| `peer.rs` | Antrean kirim, reputasi, batas laju |
| `sync.rs` | Header dulu, unduhan paralel, relai transaksi |
| `lib.rs` | Sambungan, sanksi, perawatan berkala, pemantauan kesehatan |

Dua thread per peer dengan TCP biasa, tanpa runtime async: lebih sedikit dependency dan lebih mudah diaudit, cukup untuk 72 peer. PoW header dihitung di thread peer tanpa memegang kunci node. Urutan kunci: `peer.sync` → `node` → `downloads`.

Ditunda: blok ringkas. Tanda tangan ML-DSA membuat blok penuh sampai 2 MB dikirim utuh; manfaatnya diukur dulu di devnet Tahap 9.

## Wallet (`uang-wallet`)

| Berkas | Isi |
|---|---|
| `keystore.rs` | Seed terenkripsi: Argon2id (128 MiB, 3 putaran) + ChaCha20-Poly1305 |
| `mnemonic.rs` | Frasa 24 kata: daftar BIP-39, checksum khusus UANG |
| `watch.rs` | Daftar alamat tanpa rahasia |
| `ledger.rs` | Saldo dan riwayat dari blok yang divalidasi node sendiri |
| `builder.rs` | Pemilihan koin, biaya, kembalian, transaksi belum bertanda tangan |
| `files.rs` | Berkas pemindah transaksi antar perangkat |
| `online.rs` | Perintah jaringan; tidak ikut dibangun dengan `--no-default-features` |

ML-DSA dan SLH-DSA tidak mengenal turunan kunci publik seperti xpub Bitcoin. Karena itu 200 alamat dibuat di muka, dan perangkat online hanya memegang daftarnya. Akibatnya, alamat bisa habis dan harus ditambah dengan `extend` di perangkat yang memegang seed.

Perintah jaringan menjalankan node penuh sendiri. Lebih lambat daripada bertanya ke server, tetapi tidak ada pihak yang mengetahui alamat pengguna atau bisa memalsukan saldo. Tahap 7 menambahkan RPC agar wallet dapat memakai node lokal yang sudah berjalan.

Dukungan hardware wallet bergantung pada perangkat yang mendukung ML-DSA; berkas `prepare` dan `sign` adalah protokol yang dapat mereka pakai.

## Tahap 7 dan 8

Daemon `uang-node` dengan mode penuh, arsip, pangkas, dan bootstrap. RPC hanya di localhost secara bawaan, dengan autentikasi. Explorer membaca dari full node milik penggunanya dan menampilkan bukti Merkle, sehingga tidak menjadi sumber kebenaran.
