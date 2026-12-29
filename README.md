# UANG

Blockchain Layer-1 independen: Proof of Work, UTXO transparan, tanda tangan post-quantum NIST sejak genesis, suplai maksimum 21 juta, tanpa premine. Ditulis dalam Rust.

**Status: pengembangan awal. Hanya ada devnet. Belum diaudit. Jangan dipakai untuk menyimpan nilai.** Kode sengaja tidak memuat parameter mainnet.

## Yang sudah berjalan

| Tahap | Isi | Status |
|---|---|---|
| 1. Riset dan arsitektur | `docs/` | Selesai, terbuka untuk ditinjau |
| 2. Fondasi kriptografi | `uang-crypto` | Selesai, lulus vektor NIST |
| 3. Inti blockchain | `uang-core`, `uang-storage`, `uang-node` | Selesai untuk devnet |
| 4. Konsensus dan mining | `uang-consensus`, `uang-miner` | Selesai untuk devnet |
| 5. Jaringan P2P | `uang-network` | Selesai, diuji di satu mesin |
| 6. Wallet | `uang-wallet` (baris perintah), `uang-app` (desktop, dengan dasbor mining) | Selesai untuk devnet |
| 7. Full node dan RPC | `uang-rpc`, daemon `uang-node` | Berfungsi di devnet; uji stabil 7 hari belum dilakukan |
| 8. Explorer | `uang-explorer`, `apps/explorer` | Selesai untuk devnet |
| 9. Devnet privat | `scripts/pasang-node.sh`, pemantau jaringan | Alat siap; uji 2 minggu belum dimulai |
| 10 sampai 13 | aplikasi ponsel, testnet, audit, mainnet | **Belum ada** |

Folder aplikasi lain di `apps/` baru dibuat ketika isinya nyata. Kriteria kelulusan tiap tahap ada di [docs/ROADMAP.md](docs/ROADMAP.md).

## Coba sendiri

Butuh Rust 1.89 atau lebih baru.

```sh
./scripts/build.sh
./target/release/uang-miner keygen --out devnet.seed
./target/release/uang-miner mine --address ALAMAT_ANDA --blocks 10
./target/release/uang-miner status
```

`status` memvalidasi ulang seluruh rantai dari genesis dan membandingkan jumlah koin yang ada dengan rumus penerbitan.

Wallet dan mining lewat browser: `./target/release/uang-app`, lihat [APP](docs/APP.md).

Wallet baris perintah dan menghubungkan beberapa node: lihat [NODE_SETUP](docs/NODE_SETUP.md).

Pengujian: `./scripts/test.sh`

## Dokumen

- [TECHNICAL_SPEC](docs/TECHNICAL_SPEC.md): aturan lengkap, cukup untuk menulis implementasi kedua
- [ARCHITECTURE](docs/ARCHITECTURE.md): modul dan rancangan tahap berikutnya
- [TOKENOMICS](docs/TOKENOMICS.md), [SECURITY](docs/SECURITY.md), [WHITEPAPER](docs/WHITEPAPER.md), [NODE_SETUP](docs/NODE_SETUP.md), [APP](docs/APP.md), [RPC](docs/RPC.md), [EXPLORER](docs/EXPLORER.md), [DEVNET](docs/DEVNET.md), [ROADMAP](docs/ROADMAP.md)
- [CONTRIBUTING](CONTRIBUTING.md): cara mengusulkan perubahan protokol

Lisensi: MIT.
