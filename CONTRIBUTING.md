# Berkontribusi

Jalankan `./scripts/test.sh` sebelum mengirim perubahan. Jangan menandai fitur selesai tanpa tes yang membuktikannya.

## Perubahan protokol: UIP (UANG Improvement Proposal)

1. **Draf.** Tulis masalah, usulan, alternatif, dampak keamanan, dan kompatibilitas di `docs/uip/`.
2. **Diskusi publik** minimal 30 hari.
3. **Implementasi dan vektor uji**, ditinjau minimal dua orang yang bukan penulisnya.
4. **Aktivasi** pada tinggi blok yang diumumkan minimal 90 hari sebelumnya. Node memilih menjalankannya atau tidak. Tidak ada tombol aktivasi milik pengembang.

Termasuk perubahan konsensus: `uang-consensus`, format enkode, `tests/consensus/frozen.txt`, dan **versi library kriptografi**.

**Darurat.** Celah berat boleh diperbaiki lebih dulu secara tertutup, lalu dirilis dengan penjelasan lengkap setelah pengguna sempat memperbarui. Jalur ini tidak boleh dipakai untuk mengubah suplai, menyita koin, atau membatalkan transaksi.

Belum ada mekanisme pemungutan suara on-chain. Suara penambang hanya mengukur kesiapan, bukan hak memutuskan.
