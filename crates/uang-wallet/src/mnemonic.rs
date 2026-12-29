//! Frasa pemulihan 24 kata: 256 bit seed + 8 bit checksum.
//!
//! Kata berasal dari daftar bahasa Inggris BIP-39, tetapi checksum dan turunannya khusus UANG.
//! Frasa Bitcoin sengaja tidak berlaku di sini, supaya satu frasa tidak dipakai di dua tempat.

use crate::WalletError;
use uang_crypto::{tagged_hash, MasterSeed};
use zeroize::Zeroizing;

const WORDS: usize = 24;

fn list() -> Vec<&'static str> {
    include_str!("bip39_english.txt").lines().collect()
}
fn checksum(seed: &[u8; 32]) -> u8 {
    tagged_hash("UANG/mnemonic/v1", &[seed]).0[0]
}

pub fn encode(seed: &MasterSeed) -> Zeroizing<String> {
    let words = list();
    let mut raw = Zeroizing::new([0u8; 33]);
    raw[..32].copy_from_slice(seed.expose());
    raw[32] = checksum(seed.expose());
    let mut out = Zeroizing::new(String::with_capacity(WORDS * 9));
    for w in 0..WORDS {
        let n = (0..11).fold(0usize, |a, b| {
            let bit = w * 11 + b;
            a << 1 | usize::from(raw[bit / 8] >> (7 - bit % 8) & 1)
        });
        if w > 0 {
            out.push(' ');
        }
        out.push_str(words[n]);
    }
    out
}

/// Baca frasa. Huruf besar dan spasi berlebih diabaikan; empat huruf pertama sudah cukup.
pub fn decode(phrase: &str) -> Result<MasterSeed, WalletError> {
    let words = list();
    let lower = Zeroizing::new(phrase.to_lowercase());
    let given: Vec<_> = lower.split_whitespace().collect();
    if given.len() != WORDS {
        return Err(WalletError::Phrase(format!("harus {WORDS} kata, terbaca {}", given.len())));
    }
    let mut raw = Zeroizing::new([0u8; 33]);
    for (i, g) in given.iter().enumerate() {
        let prefix = |w: &&str| g.len() == 4 && w.starts_with(g);
        let n = words
            .iter()
            .position(|w| w == g)
            .or_else(|| words.iter().position(prefix))
            // Jangan mengulang katanya: pesan kesalahan bisa masuk ke log.
            .ok_or_else(|| WalletError::Phrase(format!("kata ke-{} tidak ada dalam daftar", i + 1)))?;
        for b in 0..11 {
            let bit = i * 11 + b;
            raw[bit / 8] |= ((n >> (10 - b) & 1) as u8) << (7 - bit % 8);
        }
    }
    let seed: Zeroizing<[u8; 32]> = Zeroizing::new(raw[..32].try_into().expect("32 byte"));
    if checksum(&seed) != raw[32] {
        return Err(WalletError::Phrase("checksum tidak cocok; periksa ejaan dan urutan".into()));
    }
    Ok(MasterSeed::from_bytes(*seed))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bolak_balik_dan_salah_ketik() {
        let l = list();
        assert_eq!((l.len(), l[0], l[2047]), (2048, "abandon", "zoo"));
        assert!(l.windows(2).all(|w| w[0] < w[1]), "daftar harus urut");
        let mut wrong = 0;
        for i in 0..50u8 {
            let s = MasterSeed::from_bytes([i.wrapping_mul(37); 32]);
            let p = encode(&s);
            assert_eq!(decode(&p).unwrap().expose(), s.expose());
            let short: Vec<_> = p.split(' ').map(|w| w[..w.len().min(4)].to_uppercase()).collect();
            assert_eq!(decode(&short.join("  ")).unwrap().expose(), s.expose());
            let mut v: Vec<_> = p.split(' ').collect();
            v[5] = if v[5] == "zoo" { "abandon" } else { "zoo" };
            wrong += usize::from(decode(&v.join(" ")).is_ok());
        }
        assert!(wrong <= 3, "checksum 8 bit meloloskan sekitar 1 dari 256: {wrong}");
        assert!(decode("abandon").is_err());
        let e = decode(&"rahasiaku ".repeat(24)).unwrap_err().to_string();
        assert!(!e.contains("rahasiaku"));
    }
}
