//! SHAKE256 (FIPS 202) dengan pemisahan domain.

use sha3::digest::{ExtendableOutput, Update, XofReader};
use sha3::Shake256;

/// Hash 256-bit. Ditampilkan sebagai hex dengan urutan byte apa adanya.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Hash256(pub [u8; 32]);

impl Hash256 {
    pub const ZERO: Hash256 = Hash256([0; 32]);

    pub fn from_hex(s: &str) -> Option<Self> {
        Some(Self(crate::hex::decode(s)?.try_into().ok()?))
    }
}
impl std::fmt::Display for Hash256 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&crate::hex::encode(&self.0))
    }
}
impl std::fmt::Debug for Hash256 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self}")
    }
}

/// `SHAKE256(len(tag) || tag || parts[0] || parts[1] ...)` dengan panjang keluaran bebas.
///
/// `parts` disambung tanpa pemisah, jadi pemanggil wajib memakai enkode yang tidak ambigu.
pub fn tagged_xof(tag: &str, parts: &[&[u8]], out: &mut [u8]) {
    let len = u8::try_from(tag.len()).expect("tag adalah konstanta pendek");
    let mut h = Shake256::default();
    h.update(&[len]);
    h.update(tag.as_bytes());
    for p in parts {
        h.update(p);
    }
    h.finalize_xof().read(out);
}

/// Versi 32 byte dari [`tagged_xof`].
pub fn tagged_hash(tag: &str, parts: &[&[u8]]) -> Hash256 {
    let mut out = [0u8; 32];
    tagged_xof(tag, parts, &mut out);
    Hash256(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shake256_vektor_resmi_pesan_kosong() {
        let mut out = [0u8; 32];
        Shake256::default().finalize_xof().read(&mut out);
        assert_eq!(
            crate::hex::encode(&out),
            "46b9dd2b0ba88d13233b3feb743eeb243fcd52ea62b81b82b50c27646ed5762f"
        );
    }

    #[test]
    fn domain_terpisah() {
        assert_ne!(tagged_hash("a", &[b"bc"]), tagged_hash("ab", &[b"c"]));
        assert_ne!(tagged_hash("a", &[b"x"]), tagged_hash("b", &[b"x"]));
        assert_eq!(tagged_hash("a", &[b"x", b"y"]), tagged_hash("a", &[b"xy"]));
    }
}
