//! Pembentukan kunci hibrida ML-KEM-768 (FIPS 203) + X25519 untuk kanal antar node.
//!
//! Rahasia bersama aman selama salah satu dari keduanya masih kuat. Kunci selalu sekali pakai.
//! Penggabungan memakai SHAKE256 atas kedua rahasia dan seluruh transkrip, sehingga tidak
//! mungkin mencampur ciphertext dari sesi yang berbeda.

use crate::{sha3::tagged_xof, CryptoError};
use fips203::ml_kem_768 as kem;
use fips203::traits::{Decaps, Encaps, KeyGen, SerDes};
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::Zeroizing;

const X_LEN: usize = 32;
/// Pesan pemulai: kunci publik X25519 + kunci enkapsulasi ML-KEM.
pub const OFFER_LEN: usize = X_LEN + kem::EK_LEN;
/// Pesan penjawab: kunci publik X25519 + ciphertext ML-KEM.
pub const ANSWER_LEN: usize = X_LEN + kem::CT_LEN;

/// Sepasang kunci sesi: arah pemulai ke penjawab, lalu sebaliknya.
pub struct SessionKeys {
    pub initiator: Zeroizing<[u8; 32]>,
    pub responder: Zeroizing<[u8; 32]>,
}

/// Rahasia pemulai selama menunggu jawaban.
pub struct Offer {
    x: StaticSecret,
    dk: kem::DecapsKey,
    pub message: Vec<u8>,
}

fn x25519_secret() -> Result<StaticSecret, CryptoError> {
    let mut b = Zeroizing::new([0u8; 32]);
    getrandom::getrandom(b.as_mut()).map_err(|_| CryptoError::Entropy)?;
    Ok(StaticSecret::from(*b))
}

fn combine(kem_ss: &[u8; 32], x_ss: &[u8; 32], context: &[u8; 32], offer: &[u8], answer: &[u8]) -> SessionKeys {
    let mut out = Zeroizing::new([[0u8; 32]; 2]);
    // Semua bagian berpanjang tetap, jadi penyambungan tidak ambigu.
    tagged_xof("UANG/p2p-session/v1", &[kem_ss, x_ss, context, offer, answer], out.as_flattened_mut());
    SessionKeys { initiator: Zeroizing::new(out[0]), responder: Zeroizing::new(out[1]) }
}

impl Offer {
    pub fn new() -> Result<Self, CryptoError> {
        let x = x25519_secret()?;
        let (ek, dk) = kem::KG::try_keygen().map_err(|_| CryptoError::Entropy)?;
        let message = [PublicKey::from(&x).as_bytes().as_slice(), &ek.into_bytes()].concat();
        Ok(Self { x, dk, message })
    }
    /// Selesaikan pertukaran. `context` mengikat jaringan (hash genesis).
    pub fn finish(self, answer: &[u8; ANSWER_LEN], context: &[u8; 32]) -> Result<SessionKeys, CryptoError> {
        let (xp, ct) = answer.split_at(X_LEN);
        let xs = self.x.diffie_hellman(&PublicKey::from(<[u8; 32]>::try_from(xp).expect("32 byte")));
        let ct = kem::CipherText::try_from_bytes(ct.try_into().expect("panjang tetap")).map_err(|_| CryptoError::KeyExchange)?;
        let ks = self.dk.try_decaps(&ct).map_err(|_| CryptoError::KeyExchange)?;
        if !xs.was_contributory() {
            return Err(CryptoError::KeyExchange);
        }
        Ok(combine(&Zeroizing::new(ks.into_bytes()), xs.as_bytes(), context, &self.message, answer))
    }
}

/// Jawab tawaran pemulai.
pub fn answer(offer: &[u8; OFFER_LEN], context: &[u8; 32]) -> Result<(Vec<u8>, SessionKeys), CryptoError> {
    let (xp, ek) = offer.split_at(X_LEN);
    let ek = kem::EncapsKey::try_from_bytes(ek.try_into().expect("panjang tetap")).map_err(|_| CryptoError::KeyExchange)?;
    let x = x25519_secret()?;
    let xs = x.diffie_hellman(&PublicKey::from(<[u8; 32]>::try_from(xp).expect("32 byte")));
    if !xs.was_contributory() {
        return Err(CryptoError::KeyExchange);
    }
    let (ks, ct) = ek.try_encaps().map_err(|_| CryptoError::Entropy)?;
    let msg = [PublicKey::from(&x).as_bytes().as_slice(), &ct.into_bytes()].concat();
    let keys = combine(&Zeroizing::new(ks.into_bytes()), xs.as_bytes(), context, offer, &msg);
    Ok((msg, keys))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn kedua_pihak_sepakat_dan_konteks_mengikat() {
        let run = |ca: [u8; 32], cb: [u8; 32], flip: Option<usize>| {
            let o = Offer::new().unwrap();
            let (mut a, kb) = answer(o.message.as_slice().try_into().unwrap(), &cb).unwrap();
            if let Some(i) = flip {
                a[i] ^= 1;
            }
            let ka = o.finish(a.as_slice().try_into().unwrap(), &ca).unwrap();
            assert_ne!(ka.initiator, ka.responder);
            (*ka.initiator == *kb.initiator, *ka.responder == *kb.responder)
        };
        assert_eq!(run([1; 32], [1; 32], None), (true, true));
        assert_eq!(run([1; 32], [2; 32], None), (false, false));
        assert_eq!(run([1; 32], [1; 32], Some(3)), (false, false));
        assert_eq!(run([1; 32], [1; 32], Some(500)), (false, false));
    }
    #[test]
    fn titik_x25519_nol_ditolak() {
        let mut o = Offer::new().unwrap().message;
        o[..32].fill(0);
        assert!(matches!(answer(o.as_slice().try_into().unwrap(), &[0; 32]), Err(CryptoError::KeyExchange)));
    }
}
