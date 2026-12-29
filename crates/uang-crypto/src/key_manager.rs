//! Seed induk, turunan kunci, dan pasangan kunci.
//!
//! Semua turunan bersifat "hardened": skema tanda tangan NIST ini tidak menyediakan
//! turunan kunci publik tanpa kunci rahasia seperti BIP32 non-hardened.

use crate::{address::Address, mldsa, sha3::tagged_xof, slhdsa, CryptoError, SigAlg, TX_CONTEXT};
use zeroize::Zeroizing;

/// Rahasia induk 256-bit. Dihapus dari memori ketika di-drop.
#[derive(Clone)]
pub struct MasterSeed(Zeroizing<[u8; 32]>);

impl MasterSeed {
    /// Seed acak dari sumber entropi sistem operasi.
    pub fn generate() -> Result<Self, CryptoError> {
        let mut b = Zeroizing::new([0u8; 32]);
        getrandom::getrandom(b.as_mut()).map_err(|_| CryptoError::Entropy)?;
        Ok(Self(b))
    }
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(Zeroizing::new(bytes))
    }
    /// Akses eksplisit ke rahasia, hanya untuk pencadangan.
    pub fn expose(&self) -> &[u8; 32] {
        &self.0
    }
    /// Turunkan pasangan kunci untuk algoritma, akun, dan indeks tertentu.
    pub fn derive(&self, alg: SigAlg, account: u32, index: u32) -> KeyPair {
        let mut seed = Zeroizing::new([0u8; 32]);
        tagged_xof(
            "UANG/derive/v1",
            &[self.0.as_ref(), &[alg.id()], &account.to_le_bytes(), &index.to_le_bytes()],
            seed.as_mut(),
        );
        KeyPair::from_seed(alg, seed)
    }
}
impl std::fmt::Debug for MasterSeed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MasterSeed(<rahasia>)")
    }
}

#[derive(Clone)]
pub struct KeyPair {
    alg: SigAlg,
    seed: Zeroizing<[u8; 32]>,
    public_key: Vec<u8>,
}

impl KeyPair {
    fn from_seed(alg: SigAlg, seed: Zeroizing<[u8; 32]>) -> Self {
        let public_key = match alg {
            SigAlg::MlDsa65 => mldsa::public_key(&seed),
            SigAlg::SlhDsaShake128s => slhdsa::public_key(&seed),
        };
        Self { alg, seed, public_key }
    }
    pub fn alg(&self) -> SigAlg {
        self.alg
    }
    pub fn public_key(&self) -> &[u8] {
        &self.public_key
    }
    pub fn address(&self) -> Address {
        Address::from_public_key(self.alg, &self.public_key)
    }
    /// Tanda tangani dengan konteks transaksi, lalu verifikasi ulang hasilnya
    /// agar kesalahan komputasi tidak pernah membocorkan tanda tangan cacat.
    pub fn sign(&self, message: &[u8]) -> Result<Vec<u8>, CryptoError> {
        let sig = match self.alg {
            SigAlg::MlDsa65 => mldsa::sign(&self.seed, message, TX_CONTEXT)?,
            SigAlg::SlhDsaShake128s => slhdsa::sign(&self.seed, message, TX_CONTEXT)?,
        };
        if self.alg.verify(&self.public_key, message, &sig, TX_CONTEXT) {
            Ok(sig)
        } else {
            Err(CryptoError::Signing)
        }
    }
}
impl std::fmt::Debug for KeyPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "KeyPair({:?}, <rahasia>)", self.alg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turunan_deterministik_dan_terpisah() {
        let m = MasterSeed::from_bytes([7; 32]);
        let a = m.derive(SigAlg::MlDsa65, 0, 0);
        assert_eq!(a.address(), m.derive(SigAlg::MlDsa65, 0, 0).address());
        assert_ne!(a.address(), m.derive(SigAlg::MlDsa65, 0, 1).address());
        assert_ne!(a.address(), m.derive(SigAlg::MlDsa65, 1, 0).address());
    }

    #[test]
    fn tanda_tangan_dan_penolakan() {
        let m = MasterSeed::generate().unwrap();
        for alg in SigAlg::ALL {
            let k = m.derive(alg, 0, 0);
            let sig = k.sign(b"pesan").unwrap();
            assert_eq!(sig.len(), alg.signature_len());
            assert_eq!(k.public_key().len(), alg.public_key_len());
            assert!(alg.verify(k.public_key(), b"pesan", &sig, TX_CONTEXT));
            assert!(!alg.verify(k.public_key(), b"pesan!", &sig, TX_CONTEXT));
            assert!(!alg.verify(k.public_key(), b"pesan", &sig, b"konteks lain"));
            assert!(!alg.verify(k.public_key(), b"pesan", &sig[1..], TX_CONTEXT));
            assert!(!alg.verify(&k.public_key()[1..], b"pesan", &sig, TX_CONTEXT));
            let mut bad = sig.clone();
            bad[100] ^= 1;
            assert!(!alg.verify(k.public_key(), b"pesan", &bad, TX_CONTEXT));
        }
    }

    #[test]
    fn debug_tidak_membocorkan_rahasia() {
        let m = MasterSeed::from_bytes([0xab; 32]);
        assert!(!format!("{m:?} {:?}", m.derive(SigAlg::MlDsa65, 0, 0)).contains("171"));
        assert!(format!("{m:?}").contains("rahasia"));
    }
}
