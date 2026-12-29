# RPC lokal

`uang-node` melayani JSON-RPC 2.0 lewat HTTP di `127.0.0.1:17651`. RPC selalu butuh token dan tidak bisa dibuka ke alamat selain loopback. Untuk akses jauh, pakai terowongan SSH.

## Autentikasi

Setiap kali berjalan, node membuat token acak dan menulisnya ke `rpc.cookie` di direktori data (izin 0600): baris pertama alamat, baris kedua token. Berkas dihapus saat node berhenti dengan rapi.

```sh
T=$(sed -n 2p data/rpc.cookie)
curl -s http://127.0.0.1:17651/ -H "Authorization: Bearer $T" -d '{"id":1,"method":"getinfo"}'
# atau
uang-node rpc getblockhash '{"height": 10}' --data data
```

Pemegang token dapat menghentikan node dan menyetujui reorganisasi dalam, tetapi tidak dapat mengambil dana: node tidak pernah menyimpan kunci.

Permintaan ditolak bila membawa header `Origin` (halaman web), `Host` bukan loopback, isi lebih dari 4,3 MB, atau tanpa `Content-Length`. Paling banyak 32 sambungan bersamaan, dan permintaan harus selesai dikirim dalam 10 detik.

## Metode

Parameter selalu berupa objek. Semua nilai uang adalah bilangan bulat dalam satuan terkecil (1 UANG = 100.000.000). Hash dan data biner berupa heksadesimal.

| Metode | Parameter | Hasil |
|---|---|---|
| `getinfo` | | Jaringan, tinggi, ujung, difficulty, suplai dan batasnya, jumlah UTXO, mempool, mode |
| `getnetwork` | | Peer, status sinkronisasi, peringatan kesehatan |
| `getmonitor` | `since` (milidetik Unix) | Tinggi, ujung, umur proses, memori, dan waktu kedatangan blok setelah `since` |
| `addpeer` | `address` | Sambungkan ke `IP:PORT` |
| `getblockhash` | `height` | Hash di rantai aktif |
| `getheader` | `hash` | Header, status aktif, konfirmasi |
| `getblock` | `hash` | Header dan semua transaksi |
| `getblocks` | `from`, `count` (bawaan 500, maks 2000) | Blok mentah berurutan, sekitar 2 MB per jawaban, dan `tip` |
| `listblocks` | `from` (bawaan ujung), `count` (bawaan 15, maks 50) | Ringkasan blok dari `from` ke bawah: header, ukuran, jumlah transaksi, hadiah, penambang |
| `getmempool` | `raw` (bawaan false) | Txid, atau transaksi mentah |
| `gettransaction` | `txid`, `prevouts` (bawaan false) | Transaksi, dan `core` yaitu byte yang di-hash menjadi txid. Bila sudah di blok: blok, header mentah, konfirmasi, bukti Merkle (**arsip**). `prevouts` menambahkan nilai dan alamat setiap input |
| `getaddress` | `address`, `skip`, `count` (maks 200) | Saldo, jumlah transaksi, dan riwayat dengan perubahan nilainya, terbaru dulu (**arsip**) |
| `getcoin` | `txid`, `index` | Output yang belum dibelanjakan, atau `null` |
| `sendtransaction` | `transaction` | `txid` dan jumlah peer yang terbukti menerimanya dalam 5 detik |
| `getblocktemplate` | `address`, `extra` | Blok siap ditambang |
| `submitblock` | `block` | `aktif`, `cabang`, `sudah dikenal`, atau `ditahan: ...` |
| `waittip` | `tip`, `seconds` (bawaan 30, maks 60) | Ujung baru begitu berbeda dari `tip`, atau ujung yang sama saat waktu habis |
| `approvebranch` | `hash` | Setujui cabang yang ditahan karena reorganisasinya terlalu dalam |
| `stop` | | Hentikan node dengan rapi |

**Bukti Merkle.** `proof` berisi langkah `{side, hash}` dari transaksi menuju `tx_root` di header. Aturan hash ada di TECHNICAL_SPEC, sehingga penerima dapat memeriksa jawaban tanpa mempercayai node.

## Kode kesalahan

| Kode | Arti |
|---|---|
| -32700, -32600, -32601, -32602 | JSON rusak, permintaan tidak sah, metode tidak dikenal, parameter salah |
| -1 | Ditolak node; alasannya ada di `message` |
| -2 | Butuh node arsip (`--archive`) |

Format jawaban masih bisa berubah sebelum testnet publik.
