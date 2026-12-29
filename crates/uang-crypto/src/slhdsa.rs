//! SLH-DSA-SHAKE-128s (FIPS 205) mode "pure" dengan string konteks.

use crate::{sha3::tagged_xof, CryptoError};
use fips205::slh_dsa_shake_128s as imp;
use fips205::traits::{KeyGen, SerDes, Signer, Verifier};
use zeroize::Zeroizing;

pub const PUBLIC_KEY_LEN: usize = imp::PK_LEN;
pub const SIGNATURE_LEN: usize = imp::SIG_LEN;

/// FIPS 205 butuh tiga seed 16 byte; ketiganya diturunkan dari satu seed 32 byte.
fn keypair(seed: &[u8; 32]) -> (imp::PublicKey, imp::PrivateKey) {
    let mut s = Zeroizing::new([[0u8; 16]; 3]);
    tagged_xof("UANG/slh-dsa-keygen/v1", &[seed], s.as_flattened_mut());
    imp::KG::keygen_from_seed(&s[0], &s[1], &s[2])
}

pub fn public_key(seed: &[u8; 32]) -> Vec<u8> {
    keypair(seed).0.into_bytes().to_vec()
}

pub fn sign(seed: &[u8; 32], message: &[u8], context: &[u8]) -> Result<Vec<u8>, CryptoError> {
    let (_, sk) = keypair(seed);
    let sig = sk.try_sign(message, context, true).map_err(|_| CryptoError::Signing)?;
    Ok(sig.to_vec())
}

pub fn verify(public_key: &[u8], message: &[u8], signature: &[u8], context: &[u8]) -> bool {
    let Ok(pk) = <[u8; PUBLIC_KEY_LEN]>::try_from(public_key) else { return false };
    let Ok(sig) = <[u8; SIGNATURE_LEN]>::try_from(signature) else { return false };
    let Ok(pk) = imp::PublicKey::try_from_bytes(pk) else { return false };
    pk.verify(message, &sig, context)
}
