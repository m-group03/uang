# Arsitektur Implementasi

## Modul

```
uang-crypto      tanda tangan, hash, kunci, alamat          (ada)
   └─ uang-core       blok, transaksi, Merkle, pohon rantai (ada)
        └─ uang-consensus  PoW, difficulty, subsidi, validasi (ada)
             └─ uang-storage   log blok, basis data UTXO     (ada)
                  └─ uang-node     chain manager, mempool     (ada)
                       └─ uang-network  P2P                   (ada)
                            └─ uang-rpc    API, daemon uang-node (ada)
                                 ├─ uang-miner    mining solo (ada)
                                 ├─ uang-explorer explorer web (ada)
                                 └─ uang-app      wallet dan mining desktop (ada)
uang-wallet      inti hanya bergantung pada crypto dan core   (ada)
```

Aturan: `uang-consensus` bebas I/O dan deterministik; `unsafe` dilarang di seluruh workspace; blok yang ditolak tidak boleh mengubah state (diuji).

Biner `uang-node` berada di crate `uang-rpc`, karena daemon membutuhkan jaringan dan RPC, sedangkan keduanya bergantung pada pustaka `uang-node`.

## Keputusan penyimpanan

Dua lapis, dengan peran yang tegas:

1. **Log blok** (`blocks-00000.log`, segmen 64 MB) adalah sumber kebenaran: append-only, checksum per rekaman, fsync sebelum blok diakui.
2. **`state.redb`** hanya turunannya: UTXO, data undo, indeks blok, dan indeks arsip. Bisa dihapus kapan saja dan dibangun ulang dengan `--reindex`.

Setiap blok atau reorganisasi adalah satu transaksi basis data: berlaku seluruhnya atau tidak sama sekali. Basis data mencatat posisi log terakhir yang sudah diterapkan; setelah mati mendadak, node memutar ulang sisa log. Bila basis data mencatat lebih banyak daripada isi log, node menolak berjalan dan menyarankan `--reindex`.

`redb` dipilih daripada RocksDB karena murni Rust tanpa kode C++, sehingga lebih mudah diaudit. Risikonya: lebih muda, dan kerusakan diam-diam di dalamnya tidak terdeteksi checksum log. Penangkalnya `uang-miner status`, yang menghitung ulang semuanya dari log tanpa menyentuh basis data node.

Pengukuran 29 Desember 2026, regtest (PoW ringan, satu transaksi per blok):

| Blok | Buka ulang | Bangun ulang |
|---|---|---|
| 2.000 | 6 ms | 0,19 detik |
| 20.000 | 52 ms | 2,1 detik |

Di devnet, bangun ulang ditambah sekitar 5 ms PoW per blok, sedangkan buka ulang tidak. Header semua blok masih dimuat ke memori.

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
| `files.rs` | Berkas wallet di disk dan pemindah transaksi antar perangkat |
| `sync.rs` | Pemindaian bertahap lewat RPC, dengan titik pulih untuk reorganisasi |
| `online.rs` | Perintah jaringan; tidak ikut dibangun dengan `--no-default-features` |

ML-DSA dan SLH-DSA tidak mengenal turunan kunci publik seperti xpub Bitcoin. Karena itu 200 alamat dibuat di muka, dan perangkat online hanya memegang daftarnya. Akibatnya, alamat bisa habis dan harus ditambah dengan `extend` di perangkat yang memegang seed.

Perintah jaringan memakai node milik pengguna: yang sudah berjalan (`--node`, lewat RPC lokal) atau node penuh di dalam proses wallet. Lewat RPC pun wallet mengambil blok mentah dan menghitung saldonya sendiri, jadi daftar alamat tidak pernah dikirim. Kekurangannya, setiap perintah membaca seluruh rantai. Aplikasi desktop hanya melakukannya sekali saat dibuka.

Dukungan hardware wallet bergantung pada perangkat yang mendukung ML-DSA; berkas `prepare` dan `sign` adalah protokol yang dapat mereka pakai.

## Daemon dan RPC (`uang-rpc`)

| Berkas | Isi |
|---|---|
| `main.rs` | Daemon `uang-node`: mode penuh, arsip, pangkas, bootstrap |
| `server.rs` | Server HTTP kecil: loopback, token, batas ukuran, waktu, dan sambungan |
| `api.rs` | Isi setiap metode |
| `client.rs` | Klien untuk wallet, penambang, dan alat lain |

Server HTTP ditulis sendiri karena yang dibutuhkan hanya satu bentuk permintaan; framework web membawa puluhan dependency. Daftar metode: [RPC](RPC.md).

Node pangkas menyatakan dirinya saat jabat tangan. Peer hanya meminta blok darinya bila jaraknya ke ujung paling jauh 1200 blok, sedangkan ia menyimpan sedikitnya 1440.

## Explorer (`uang-explorer`, `apps/explorer`)

| Berkas | Isi |
|---|---|
| `server.rs` | Server HTTP hanya-baca dengan batas sambungan |
| `pages.rs` | Semua halaman, dibuat di server |
| `apps/explorer/gaya.css`, `ikon.svg` | Tampilan |
| `apps/explorer/periksa.js` | Pemeriksa bukti di browser, termasuk SHAKE256, tanpa pustaka |

Explorer tidak punya basis data sendiri, sehingga tidak bisa berbeda dari node yang dibacanya. Saldo alamat berasal dari indeks arsip node, yang berubah dalam transaksi basis data yang sama dengan UTXO dan ikut mundur saat reorganisasi. Pemakaian: [EXPLORER](EXPLORER.md).

## Aplikasi desktop (`uang-app`, `apps/wallet-desktop`, `apps/mining-dashboard`)

| Berkas | Isi |
|---|---|
| `main.rs` | Menjalankan node (atau memakai yang sudah ada) dan membuka browser |
| `server.rs` | Halaman dan panggilan lokal: loopback, token, `Host`, `Origin` |
| `wallet.rs` | Pemindaian di latar, draf kiriman, tanda tangan |
| `mining.rs` | Sesi mining yang pulih sendiri, di atas `uang_miner::session` |

Dipilih halaman lokal, bukan toolkit jendela, karena toolkit membawa ratusan dependency ke proses yang membuka kunci. Aplikasi ini tidak menambah satu pun crate pihak ketiga. Harganya: rahasia melewati browser pengguna ([APP](APP.md)).
