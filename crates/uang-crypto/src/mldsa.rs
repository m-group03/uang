//! ML-DSA-65 (FIPS 204) mode "pure" dengan string konteks.

use crate::CryptoError;
use fips204::ml_dsa_65 as imp;
use fips204::traits::{KeyGen, SerDes, Signer, Verifier};

pub const PUBLIC_KEY_LEN: usize = imp::PK_LEN;
pub const SIGNATURE_LEN: usize = imp::SIG_LEN;

/// Kunci publik dari seed 32 byte (`xi` pada FIPS 204, Algoritma 1).
pub fn public_key(seed: &[u8; 32]) -> Vec<u8> {
    imp::KG::keygen_from_seed(seed).0.into_bytes().to_vec()
}

/// Tanda tangan "hedged": memakai entropi OS sekaligus kunci rahasia.
pub fn sign(seed: &[u8; 32], message: &[u8], context: &[u8]) -> Result<Vec<u8>, CryptoError> {
    let (_, sk) = imp::KG::keygen_from_seed(seed);
    let sig = sk.try_sign(message, context).map_err(|_| CryptoError::Signing)?;
    Ok(sig.to_vec())
}

pub fn verify(public_key: &[u8], message: &[u8], signature: &[u8], context: &[u8]) -> bool {
    let Ok(pk) = <[u8; PUBLIC_KEY_LEN]>::try_from(public_key) else { return false };
    let Ok(sig) = <[u8; SIGNATURE_LEN]>::try_from(signature) else { return false };
    let Ok(pk) = imp::PublicKey::try_from_bytes(pk) else { return false };
    pk.verify(message, &sig, context)
}
