//! UangHash v1: fungsi Proof of Work yang membutuhkan memori.
//!
//! Susunan (lihat docs/TECHNICAL_SPEC.md bagian PoW):
//!   seed  = SHAKE256(tag seed || header)
//!   isi   = tulis scratchpad secara berurutan dengan Keccak-p[1600, 12]
//!   aduk  = pembacaan acak berantai yang bergantung data, lalu tulis balik
//!   hasil = SHAKE256(tag final || header || state akhir)
//!
//! Lapisan luar memakai SHAKE256 standar. Karena itu cacat pada bagian "aduk" hanya dapat
//! mengurangi ketahanan terhadap ASIC, bukan memungkinkan PoW dipalsukan tanpa menghitung
//! SHAKE256 terakhir untuk setiap percobaan. Konstruksi memorinya BELUM ditinjau pihak luar.

use uang_core::{BlockHeader, Encode, Hash256, U256};
use uang_crypto::{sha3::tagged_xof, tagged_hash};

/// Lane 64-bit per baris scratchpad (128 byte).
const ROW: usize = 16;
const ROUNDS: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PowParams {
    /// Jumlah baris 128 byte = 2^log2_rows.
    pub log2_rows: u32,
    pub mix_steps: u32,
}

impl PowParams {
    /// 2 MiB per hash, 8192 langkah, 131.072 pembacaan acak.
    pub const STANDARD: Self = Self { log2_rows: 14, mix_steps: 8192 };
    /// 8 KiB; hanya untuk tes.
    pub const TINY: Self = Self { log2_rows: 6, mix_steps: 32 };

    pub fn memory_bytes(&self) -> usize {
        (ROW * 8) << self.log2_rows
    }
}

/// Penghitung PoW yang memakai ulang scratchpad-nya. Buat satu untuk setiap thread.
pub struct PowHasher {
    params: PowParams,
    pad: Vec<[u64; ROW]>,
}

impl PowHasher {
    pub fn new(params: PowParams) -> Self {
        Self { params, pad: vec![[0; ROW]; 1 << params.log2_rows] }
    }

    pub fn hash(&mut self, header: &BlockHeader) -> Hash256 {
        self.hash_bytes(&header.encode())
    }

    pub fn hash_bytes(&mut self, input: &[u8]) -> Hash256 {
        let mut seed = [0u8; 200];
        tagged_xof("UANG/pow-seed/v1", &[input], &mut seed);
        let mut s = [0u64; 25];
        for (l, c) in s.iter_mut().zip(seed.as_chunks::<8>().0) {
            *l = u64::from_le_bytes(*c);
        }

        for row in &mut self.pad {
            keccak::p1600(&mut s, ROUNDS);
            row.copy_from_slice(&s[..ROW]);
        }

        let mask = self.pad.len() - 1;
        for _ in 0..self.params.mix_steps {
            // Alamat tiap pembacaan bergantung pada hasil pembacaan sebelumnya.
            let mut a = s[24];
            for (k, lane) in s[..ROW].iter_mut().enumerate() {
                let x = self.pad[(a as usize) & mask][k];
                // Perkalian 64-bit: murah pada CPU, relatif mahal pada sirkuit khusus.
                a = (a ^ x).wrapping_mul(*lane | 1).rotate_left(29);
                *lane ^= a;
            }
            keccak::p1600(&mut s, ROUNDS);
            let row = &mut self.pad[(s[16] as usize) & mask];
            for (r, l) in row.iter_mut().zip(&s[..ROW]) {
                *r ^= l;
            }
        }

        let mut fin = [0u8; 200];
        for (c, l) in fin.as_chunks_mut::<8>().0.iter_mut().zip(&s) {
            c.copy_from_slice(&l.to_le_bytes());
        }
        tagged_hash("UANG/pow-final/v1", &[input, &fin])
    }

    /// Benar bila hash PoW (dibaca big-endian) tidak melebihi target header.
    pub fn check(&mut self, header: &BlockHeader) -> bool {
        U256::from_compact(header.bits)
            .is_some_and(|t| U256::from_be_bytes(&self.hash(header).0) <= t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministik_walau_scratchpad_dipakai_ulang() {
        let mut a = PowHasher::new(PowParams::TINY);
        let x = a.hash_bytes(b"x");
        a.hash_bytes(b"y");
        assert_eq!(a.hash_bytes(b"x"), x);
        assert_eq!(PowHasher::new(PowParams::TINY).hash_bytes(b"x"), x);
        assert_ne!(a.hash_bytes(b"y"), x);
    }
}
