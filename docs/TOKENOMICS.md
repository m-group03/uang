# Tokenomics UANG

- **Suplai maksimum: 21.000.000 UANG.** Karena pembulatan ke bawah saat halving, jumlah persis yang bisa terbit adalah **20.999.999,8635 UANG**.
- **Tanpa premine, tanpa alokasi pendiri, tanpa pajak pengembang.** Coinbase genesis tidak punya output.
- Satu-satunya sumber koin baru adalah subsidi blok.

| Era | Blok | Subsidi | Terbit pada era ini | Kumulatif |
|---|---|---|---|---|
| 1 | 1 sampai 1.050.000 | 10 | 10.500.000 | 50,0% |
| 2 | sampai 2.100.000 | 5 | 5.250.000 | 75,0% |
| 3 | sampai 3.150.000 | 2,5 | 2.625.000 | 87,5% |
| 4 | sampai 4.200.000 | 1,25 | 1.312.500 | 93,75% |

Satu era sekitar 4 tahun. Subsidi habis setelah 30 era, sekitar 120 tahun.

## Bagaimana siapa pun memeriksanya

Setiap full node menolak blok yang coinbase-nya melebihi subsidi + biaya. `uang-miner status` menjumlahkan semua UTXO dan membandingkannya dengan rumus. Tidak ada kunci admin, fungsi cetak, atau cara mengubah saldo di dalam kode.

## Biaya

Biaya transaksi sepenuhnya milik penambang. Tidak ada yang dibakar. Biaya minimum adalah kebijakan node, bukan konsensus.

## Risiko yang perlu diketahui

1. **Penerbitan cepat di awal.** Difficulty mulai sangat rendah dan naik dua kali lipat paling cepat tiap 240 blok. Bila mainnet dibuka dengan difficulty devnet, ribuan blok pertama bisa habis dalam hitungan jam dan menguntungkan yang datang pertama. Contoh: jaringan 1 MH/s akan melewati sekitar 4.500 blok, atau 45.000 UANG (0,2% suplai), sebelum setimbang. Agar fair launch benar-benar adil, `bits` genesis mainnet harus disetel dari hashrate testnet, dan waktu peluncuran diumumkan jauh hari.
2. **Anggaran keamanan jangka panjang.** Setelah subsidi mengecil, keamanan bergantung pada biaya transaksi. Dengan kapasitas sekitar 3 transaksi per detik, itu tidak terjamin. Bitcoin menghadapi pertanyaan yang sama.
3. **Koin tidak punya nilai bawaan.** Dokumen ini bukan tawaran investasi. Sebelum mainnet, minta nasihat hukum tentang aturan aset kripto di Indonesia.
