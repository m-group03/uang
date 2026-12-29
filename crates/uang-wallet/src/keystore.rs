//! Berkas wallet terenkripsi: Argon2id lalu ChaCha20-Poly1305.
//!
//! Susunan: magic (8) ‖ hash genesis (32) ‖ m, t, p (u32 LE) ‖ salt (16) ‖ nonce (12) ‖ seed+tag (48).
//! Semua byte sebelum seed ikut diautentikasi.

use crate::WalletError;
use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{AeadInPlace, KeyInit};
use chacha20poly1305::ChaCha20Poly1305;
use uang_crypto::{Hash256, MasterSeed};
use zeroize::Zeroizing;

const MAGIC: &[u8; 8] = b"UANGWLT1";
const HEAD: usize = 8 + 32 + 12 + 16 + 12;
const LEN: usize = HEAD + 32 + 16;
pub const MIN_PASSWORD: usize = 8;

/// Biaya Argon2id.
#[derive(Debug, Clone, Copy)]
pub struct Cost {
    pub memory_kib: u32,
    pub passes: u32,
}
impl Cost {
    /// 128 MiB, 3 putaran: di atas rekomendasi kedua RFC 9106 (64 MiB), masih ringan untuk ponsel.
    pub const DEFAULT: Self = Self { memory_kib: 128 * 1024, passes: 3 };
}

fn derive(password: &str, salt: &[u8], c: Cost, lanes: u32) -> Result<Zeroizing<[u8; 32]>, WalletError> {
    let bad = |_| WalletError::BadFile("parameter Argon2");
    let p = Params::new(c.memory_kib, c.passes, lanes, Some(32)).map_err(bad)?;
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, p).hash_password_into(password.as_bytes(), salt, key.as_mut()).map_err(bad)?;
    Ok(key)
}

pub fn seal(seed: &MasterSeed, password: &str, genesis: &Hash256, cost: Cost) -> Result<Vec<u8>, WalletError> {
    if password.chars().count() < MIN_PASSWORD {
        return Err(WalletError::Crypto(format!("kata sandi minimal {MIN_PASSWORD} karakter")));
    }
    let mut rnd = [0u8; 28];
    getrandom::getrandom(&mut rnd).map_err(|_| WalletError::Crypto("sumber acak gagal".into()))?;
    let mut o = [MAGIC.as_slice(), &genesis.0].concat();
    for x in [cost.memory_kib, cost.passes, 1] {
        o.extend_from_slice(&x.to_le_bytes());
    }
    o.extend_from_slice(&rnd);
    let key = derive(password, &rnd[..16], cost, 1)?;
    let mut body = Zeroizing::new(*seed.expose());
    let tag = ChaCha20Poly1305::new(key.as_slice().into())
        .encrypt_in_place_detached(rnd[16..].into(), &o, body.as_mut())
        .map_err(|_| WalletError::Crypto("enkripsi gagal".into()))?;
    o.extend_from_slice(body.as_ref());
    o.extend_from_slice(&tag);
    Ok(o)
}

pub fn open(raw: &[u8], password: &str, genesis: &Hash256) -> Result<MasterSeed, WalletError> {
    if raw.len() != LEN || raw[..8] != MAGIC[..] {
        return Err(WalletError::BadFile("bukan berkas wallet UANG"));
    }
    if raw[8..40] != genesis.0 {
        return Err(WalletError::WrongNetwork);
    }
    let n = |i: usize| u32::from_le_bytes(raw[40 + 4 * i..44 + 4 * i].try_into().expect("4 byte"));
    let (cost, lanes) = (Cost { memory_kib: n(0), passes: n(1) }, n(2));
    // Berkas yang dirusak tidak boleh menghabiskan memori atau waktu.
    if cost.memory_kib > 1024 * 1024 || cost.passes > 20 || lanes > 8 {
        return Err(WalletError::BadFile("parameter Argon2 di luar batas"));
    }
    let key = derive(password, &raw[52..68], cost, lanes)?;
    let mut seed: Zeroizing<[u8; 32]> = Zeroizing::new(raw[HEAD..HEAD + 32].try_into().expect("32 byte"));
    ChaCha20Poly1305::new(key.as_slice().into())
        .decrypt_in_place_detached(raw[68..HEAD].into(), &raw[..HEAD], seed.as_mut(), raw[HEAD + 32..].into())
        .map_err(|_| WalletError::WrongPassword)?;
    Ok(MasterSeed::from_bytes(*seed))
}

#[cfg(test)]
mod tests {
    use super::*;
    const FAST: Cost = Cost { memory_kib: 64, passes: 1 };

    /// Vektor Argon2id dari RFC 9106 bagian 5.3.
    #[test]
    fn vektor_rfc9106() {
        let p = argon2::ParamsBuilder::new()
            .m_cost(32).t_cost(3).p_cost(4).output_len(32)
            .data(argon2::AssociatedData::new(&[4; 12]).unwrap())
            .build().unwrap();
        let mut out = [0u8; 32];
        Argon2::new_with_secret(&[3; 8], Algorithm::Argon2id, Version::V0x13, p).unwrap()
            .hash_password_into(&[1; 32], &[2; 16], &mut out).unwrap();
        assert_eq!(uang_crypto::hex::encode(&out), "0d640df58d78766c08c037a34a8b53c9d01ef0452d75b65eb52520e96b01e659");
    }

    #[test]
    fn buka_tutup_dan_kerusakan() {
        let (s, g) = (MasterSeed::from_bytes([9; 32]), Hash256([1; 32]));
        let f = seal(&s, "kata sandi benar", &g, FAST).unwrap();
        assert_eq!(f.len(), LEN);
        assert!(!f.windows(8).any(|w| w == [9; 8]), "seed terlihat di berkas");
        assert_eq!(open(&f, "kata sandi benar", &g).unwrap().expose(), s.expose());
        assert_eq!(open(&f, "kata sandi salah", &g).unwrap_err(), WalletError::WrongPassword);
        assert_eq!(open(&f, "kata sandi benar", &Hash256([2; 32])).unwrap_err(), WalletError::WrongNetwork);
        assert_ne!(f, seal(&s, "kata sandi benar", &g, FAST).unwrap());
        // Membalik bit mana pun harus terdeteksi. Byte biaya bisa berarti memori besar, jadi diuji terpisah.
        for i in (0..LEN).filter(|i| !(40..52).contains(i)) {
            let mut b = f.clone();
            b[i] ^= 1;
            assert!(open(&b, "kata sandi benar", &g).is_err(), "byte {i}");
        }
        let mut b = f.clone();
        b[43] = 0xff;
        assert_eq!(open(&b, "kata sandi benar", &g).unwrap_err(), WalletError::BadFile("parameter Argon2 di luar batas"));
        assert!(open(&f[1..], "kata sandi benar", &g).is_err());
        assert!(seal(&s, "pendek", &g, FAST).is_err());
    }
}
