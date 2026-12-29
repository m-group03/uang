# Explorer

Halaman web untuk melihat blok, transaksi, alamat, mempool, dan suplai, dibaca langsung dari full node Anda.

```sh
./target/release/uang-node run --archive --data ./node
./target/release/uang-explorer --node ./node
```

Buka http://127.0.0.1:17660/. Node harus dalam mode arsip. Bila data node dibuat tanpa `--archive`, atau oleh versi sebelum Tahap 8, jalankan node sekali dengan `--archive --reindex`.

## Seberapa jauh bisa dipercaya

Explorer menampilkan apa yang dikatakan satu node. Tombol **Periksa di browser ini** di halaman transaksi menghitung ulang:

1. id transaksi dari isinya;
2. alamat tujuan dan jumlah yang tampil, dibandingkan dengan isi itu;
3. bukti Merkle sampai akar transaksi di header;
4. hash blok dari header.

Yang **tidak** diperiksa: Proof of Work blok itu, apakah blok itu berada di rantai utama, nilai input, dan saldo alamat. Skrip pemeriksanya juga dikirim oleh server yang sama. Untuk kepastian, cocokkan hash blok dengan node sendiri (`uang-node rpc getblockhash`), atau pakai wallet, yang memvalidasi semuanya.

`/bukti/TXID` memberikan bahan pemeriksaan dalam JSON untuk alat lain.

## Memantau jaringan

`--pantau otomatis` menanyai `/pantau.json` setiap peer yang juga menjalankan explorer di port 17660, sekali per menit. Hasilnya tampil di `/jaringan` dan disimpan di `pantau.jsonl`. Node lain tidak dipercaya: ukuran jawaban dibatasi dan hanya angka serta hash yang disimpan, tetapi node yang berbohong tentang waktunya tetap bisa mengotori ukuran. Lihat [DEVNET](DEVNET.md).

## Membukanya untuk umum

Bawaannya explorer hanya bisa dibuka dari komputer yang sama. Bila ingin membukanya ke internet:

- Letakkan di belakang proxy balik (misalnya Caddy atau nginx) dengan HTTPS dan pembatasan laju. Explorer tidak punya HTTPS sendiri.
- Pakai node khusus, bukan node yang dipakai wallet atau penambang. Halaman berat membebani node itu.
- Jangan buka port RPC node. Explorer menyimpan token RPC di sisi server dan hanya memanggil metode pembaca.
- Batas bawaan: 24 sambungan bersamaan, 8 per alamat IP (tidak berlaku untuk proxy di komputer yang sama).

Explorer publik memperlihatkan alamat mana yang dicari pengunjung kepada pengelolanya. Itu alasan lain untuk menjalankan milik sendiri.
