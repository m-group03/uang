# Menjalankan UANG

Yang tersedia adalah **devnet**: full node, penambang, dan wallet baris perintah. Belum ada bootstrap publik.

## Kebutuhan

Rust 1.89+, compiler C sistem (untuk linker), 2 MiB RAM per thread mining. Diuji di Linux x86-64.

## Langkah

```sh
./scripts/build.sh
./target/release/uang-miner keygen --out devnet.seed
./target/release/uang-miner mine --address duang1... --data ./data --threads 4
./target/release/uang-miner status --data ./data
```

- `keygen --alg slhdsa128s` membuat alamat berbasis hash.
- `devnet.seed` tidak terenkripsi. Jangan pakai untuk apa pun yang bernilai.
- Menghentikan miner kapan saja aman. Blok yang sedang ditulis saat mati listrik dibuang, sisanya utuh.
- Satu direktori data hanya bisa dipakai satu proses.

## Menjalankan node

```sh
./target/release/uang-node run --data ./node
```

Biarkan berjalan, lalu di terminal lain:

```sh
./target/release/uang-node rpc getinfo --data ./node
./target/release/uang-miner mine --address duang1... --node ./node --threads 4
./target/release/uang-wallet balance --wallet dompet --node ./node
./target/release/uang-node stop --data ./node
```

| Mode | Untuk apa |
|---|---|
| (bawaan) | Menyimpan dan melayani semua blok |
| `--archive` | Ditambah indeks transaksi dan alamat, untuk explorer |
| `--prune N` | Menghapus isi blok lama; minimal 1440 blok disimpan. Validasi tetap penuh, tetapi wallet tidak bisa memindai dari node ini |
| `--bootstrap` | Hanya membantu penemuan peer |

- Mengganti mode arsip pada data yang sudah ada butuh `--reindex`.
- Bila node menolak dibuka karena basis datanya rusak, jalankan sekali dengan `--reindex`. Blok tidak diunduh ulang.
- RPC hanya di `127.0.0.1:17651`; lihat [RPC](RPC.md). Beberapa node di satu mesin butuh `--rpc-listen` berbeda.

## Menghubungkan beberapa node

Di komputer pertama (misalnya 192.168.1.10):

```sh
./target/release/uang-node run --private --data ./node-a --listen 0.0.0.0:17650
```

Di komputer lain, node biasa atau penambang:

```sh
./target/release/uang-node run --private --data ./node-b --listen 0.0.0.0:17650 --seed 192.168.1.10:17650
./target/release/uang-miner mine --address duang1... --data ./miner --private --seed 192.168.1.10:17650
```

- `--private` diperlukan untuk alamat LAN dan loopback. Jangan dipakai di internet terbuka.
- `--seed` hanya untuk menemukan peer pertama. `--peer` selalu disambung ulang dan tidak pernah diblokir.
- Node di balik router tetap bekerja dengan sambungan keluar saja. Buka port TCP 17650 agar dapat menerima sambungan.
- Penambang menyinkronkan rantai lebih dulu dan mengganti pekerjaannya begitu blok baru datang.
- Explorer web untuk node Anda: lihat [EXPLORER](EXPLORER.md).
- `peers.dat` di direktori data menyimpan alamat yang dikenal. Aman dihapus.
- Uji sejauh ini dilakukan di satu mesin, belum lewat internet.

## Wallet

```sh
./target/release/uang-wallet create --wallet dompet
./target/release/uang-wallet balance --wallet dompet --private --peer 192.168.1.10:17650
./target/release/uang-wallet receive --wallet dompet --private --peer 192.168.1.10:17650
./target/release/uang-wallet send --wallet dompet --to duang1... --amount 1.5 --private --peer 192.168.1.10:17650
```

- Tulis frasa 24 kata di kertas. Itu satu-satunya cadangan yang diperlukan, dan siapa pun yang memilikinya menguasai dana.
- Untuk menambang ke wallet, pakai alamat dari `receive` sebagai `--address` penambang.
- `--amount semua` ke alamat sendiri menggabungkan koin kecil. Satu transaksi memuat sekitar 18 koin.
- Hadiah mining baru bisa dipakai setelah 100 blok.

**Tanda tangan offline.** Bangun `cargo build --release -p uang-wallet --no-default-features` untuk komputer yang tidak pernah online, lalu buat wallet di sana. Salin hanya `dompet.alamat` ke komputer online.

```sh
# online
uang-wallet prepare --wallet dompet --to duang1... --amount 1.5 --out kirim.txt --peer ...
# offline
uang-wallet sign --wallet dompet --in kirim.txt --out jadi.txt
# online
uang-wallet broadcast --in jadi.txt --peer ...
```

## Memeriksa hasil build

`scripts/build.sh` mencetak SHA-256 biner. Dua build di folder berbeda pada mesin yang sama sudah terbukti identik. Kesamaan lintas mesin menuntut versi Rust yang sama dan belum diuji.

## Memeriksa aturan tanpa kode Rust

```sh
python3 scripts/verify_vectors.py
```
