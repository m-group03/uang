# Arsitektur Implementasi

## Modul

```
uang-crypto      tanda tangan, hash, kunci, alamat          (ada)
   └─ uang-core       blok, transaksi, Merkle, pohon rantai (ada)
        └─ uang-consensus  PoW, difficulty, subsidi, validasi (ada)
             └─ uang-storage   log blok, UTXO, undo          (ada)
                  └─ uang-node     chain manager, mempool     (pustaka ada; daemon Tahap 7)
                       ├─ uang-miner    mining solo           (ada, lokal)
                       ├─ uang-network  P2P                   (Tahap 5)
                       ├─ uang-rpc      API                   (Tahap 7)
                       └─ uang-explorer                       (Tahap 8)
uang-wallet      hanya bergantung pada crypto dan core        (Tahap 6)
```

Aturan: `uang-consensus` bebas I/O dan deterministik; `unsafe` dilarang di seluruh workspace; blok yang ditolak tidak boleh mengubah state (diuji).

## Keputusan penyimpanan

Sekarang: satu log blok append-only dengan checksum dan fsync, UTXO dan data undo di memori, dan validasi ulang penuh saat dibuka. Sederhana dan mudah diaudit, tetapi waktu buka tumbuh sekitar 5,4 ms per blok dan memori mengikuti jumlah UTXO. Tahap 7 menggantinya dengan basis data di disk untuk UTXO dan undo. Kandidat: `redb` (Rust murni) atau RocksDB (matang, C++). Rekomendasi: `redb`, setelah diuji crash.

## Tahap 5: jaringan

- TCP langsung antar node dengan pesan biner ber-versi, magic per jaringan, dan batas ukuran per jenis pesan.
- Kanal terenkripsi: ML-KEM-768 digabung X25519 (hibrida), agar aman selama salah satunya masih kuat. Identitas node sementara, bukan pendaftaran.
- Sinkronisasi header dulu, lalu blok dari banyak peer. Blok ringkas untuk mengurangi propagasi ulang tanda tangan besar.
- Penemuan peer: daftar alamat dari peer lain, beberapa bootstrap node dari operator berbeda, dan penambahan manual. DNS hanya salah satu sumber.
- Sybil dan eclipse: koneksi keluar tersebar menurut blok alamat IP, tabel alamat "baru" dan "teruji" berisi keranjang, koneksi jangkar yang disimpan antar restart, skor peer, dan batas laju per peer.
- Sebelum menyimpan header panjang, node memeriksa total kerjanya agar rantai murah tidak menghabiskan memori.

## Tahap 6: wallet

Kunci tidak pernah meninggalkan perangkat. Seed dienkripsi dengan Argon2id dan AEAD. Alur offline: buat transaksi di perangkat online, tanda tangani di perangkat offline, siarkan lagi. Dukungan hardware wallet bergantung pada perangkat yang mendukung ML-DSA; UANG hanya dapat menyediakan protokolnya.

## Tahap 7 dan 8

Daemon `uang-node` dengan mode penuh, arsip, pangkas, dan bootstrap. RPC hanya di localhost secara bawaan, dengan autentikasi. Explorer membaca dari full node milik penggunanya dan menampilkan bukti Merkle, sehingga tidak menjadi sumber kebenaran.
