# Menjalankan UANG

Hari ini yang tersedia adalah **devnet lokal satu mesin**. Belum ada daemon node atau sambungan antar komputer (Tahap 5 dan 7).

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

## Memeriksa hasil build

`scripts/build.sh` mencetak SHA-256 biner. Dua build di folder berbeda pada mesin yang sama sudah terbukti identik. Kesamaan lintas mesin menuntut versi Rust yang sama dan belum diuji.

## Memeriksa aturan tanpa kode Rust

```sh
python3 scripts/verify_vectors.py
```
