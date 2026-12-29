//! Kriptografi UANG.
//!
//! Crate ini hanya membungkus implementasi standar NIST (FIPS 202, 203, 204, 205).
//! Tidak ada primitif tanda tangan atau hash buatan sendiri di sini.

pub mod address;
pub mod hex;
pub mod kem;
pub mod key_manager;
pub mod mldsa;
pub mod sha3;
pub mod slhdsa;

pub use address::{Address, AddressError, Hrp};
pub use key_manager::{KeyPair, MasterSeed};
pub use sha3::{tagged_hash, Hash256};

/// Konteks FIPS 204/205 untuk semua tanda tangan transaksi UANG.
pub const TX_CONTEXT: &[u8] = b"UANG-TX-v1";

/// Kesalahan kriptografi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CryptoError {
    /// Sumber entropi sistem operasi gagal.
    Entropy,
    /// Penandatanganan gagal, atau tanda tangan hasil tidak lolos verifikasi ulang.
    Signing,
    /// Pertukaran kunci gagal karena masukan lawan tidak sah.
    KeyExchange,
}

impl std::fmt::Display for CryptoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Entropy => write!(f, "sumber entropi sistem operasi gagal"),
            Self::Signing => write!(f, "penandatanganan gagal"),
            Self::KeyExchange => write!(f, "pertukaran kunci gagal"),
        }
    }
}
impl std::error::Error for CryptoError {}

/// Algoritma tanda tangan. Nilai numerik adalah bagian dari konsensus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum SigAlg {
    /// ML-DSA-65 (FIPS 204, kategori keamanan 3). Bawaan.
    MlDsa65 = 1,
    /// SLH-DSA-SHAKE-128s (FIPS 205, kategori keamanan 1). Alternatif berbasis hash.
    SlhDsaShake128s = 2,
}

impl SigAlg {
    pub const ALL: [SigAlg; 2] = [SigAlg::MlDsa65, SigAlg::SlhDsaShake128s];

    pub fn from_id(id: u8) -> Option<Self> {
        match id {
            1 => Some(Self::MlDsa65),
            2 => Some(Self::SlhDsaShake128s),
            _ => None,
        }
    }
    pub fn id(self) -> u8 {
        self as u8
    }
    pub fn public_key_len(self) -> usize {
        match self {
            Self::MlDsa65 => mldsa::PUBLIC_KEY_LEN,
            Self::SlhDsaShake128s => slhdsa::PUBLIC_KEY_LEN,
        }
    }
    pub fn signature_len(self) -> usize {
        match self {
            Self::MlDsa65 => mldsa::SIGNATURE_LEN,
            Self::SlhDsaShake128s => slhdsa::SIGNATURE_LEN,
        }
    }
    /// Verifikasi tanda tangan. Panjang yang salah menghasilkan `false`, tidak pernah panik.
    pub fn verify(self, public_key: &[u8], message: &[u8], signature: &[u8], context: &[u8]) -> bool {
        match self {
            Self::MlDsa65 => mldsa::verify(public_key, message, signature, context),
            Self::SlhDsaShake128s => slhdsa::verify(public_key, message, signature, context),
        }
    }
}
