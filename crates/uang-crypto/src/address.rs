//! Alamat UANG: versi (= id algoritma) + hash 256-bit kunci publik, dalam Bech32m (BIP-350).

use crate::{tagged_hash, Hash256, SigAlg};

/// Awalan alamat yang dapat dibaca manusia; berbeda untuk setiap jaringan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hrp(pub &'static str);

/// Tujuan pembayaran. Id algoritma ikut di-hash, sehingga penanda tangan tidak
/// dapat memilih algoritma yang lebih lemah daripada yang ditetapkan pemilik alamat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Address {
    pub version: u8,
    pub hash: Hash256,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressError {
    Format,
    Checksum,
    WrongNetwork,
    UnknownVersion(u8),
}
impl std::fmt::Display for AddressError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Format => write!(f, "format alamat salah"),
            Self::Checksum => write!(f, "checksum alamat salah (kemungkinan salah ketik)"),
            Self::WrongNetwork => write!(f, "alamat milik jaringan lain"),
            Self::UnknownVersion(v) => write!(f, "versi alamat {v} tidak dikenal"),
        }
    }
}
impl std::error::Error for AddressError {}

impl Address {
    pub fn from_public_key(alg: SigAlg, public_key: &[u8]) -> Self {
        let hash = tagged_hash("UANG/address/v1", &[&[alg.id()], public_key]);
        Self { version: alg.id(), hash }
    }
    pub fn encode(&self, hrp: Hrp) -> String {
        let mut data = vec![self.version];
        data.extend(to_base32(&self.hash.0));
        bech32m_encode(hrp.0, &data)
    }
    pub fn decode(s: &str, hrp: Hrp) -> Result<Self, AddressError> {
        let (h, data) = bech32m_decode(s)?;
        if h != hrp.0 {
            return Err(AddressError::WrongNetwork);
        }
        let (&version, rest) = data.split_first().ok_or(AddressError::Format)?;
        if SigAlg::from_id(version).is_none() {
            return Err(AddressError::UnknownVersion(version));
        }
        let bytes = from_base32(rest).ok_or(AddressError::Format)?;
        let hash = Hash256(bytes.try_into().map_err(|_| AddressError::Format)?);
        Ok(Self { version, hash })
    }
}

const CHARSET: &[u8; 32] = b"qpzry9x8gf2tvdw0s3jn54khce6mua7l";
const BECH32M: u32 = 0x2bc8_30a3;

fn polymod(values: impl Iterator<Item = u8>) -> u32 {
    const GEN: [u32; 5] = [0x3b6a_57b2, 0x2650_8e6d, 0x1ea1_19fa, 0x3d42_33dd, 0x2a14_62b3];
    let mut chk: u32 = 1;
    for v in values {
        let top = chk >> 25;
        chk = ((chk & 0x01ff_ffff) << 5) ^ u32::from(v);
        for (i, g) in GEN.iter().enumerate() {
            if (top >> i) & 1 == 1 {
                chk ^= g;
            }
        }
    }
    chk
}
fn expand(hrp: &str) -> Vec<u8> {
    let b = hrp.as_bytes();
    b.iter().map(|c| c >> 5).chain([0]).chain(b.iter().map(|c| c & 31)).collect()
}
fn bech32m_encode(hrp: &str, data: &[u8]) -> String {
    let m = polymod(expand(hrp).into_iter().chain(data.iter().copied()).chain([0; 6])) ^ BECH32M;
    let chk = (0..6).map(|i| ((m >> (5 * (5 - i))) & 31) as u8);
    let body = data.iter().copied().chain(chk).map(|v| CHARSET[usize::from(v)] as char);
    format!("{hrp}1{}", body.collect::<String>())
}
fn bech32m_decode(s: &str) -> Result<(String, Vec<u8>), AddressError> {
    let bad = AddressError::Format;
    if s.len() > 90 || s.bytes().any(|c| !(33..=126).contains(&c)) {
        return Err(bad);
    }
    let lower = s.to_ascii_lowercase();
    if s != lower && s != s.to_ascii_uppercase() {
        return Err(bad);
    }
    let pos = lower.rfind('1').ok_or(bad)?;
    if pos == 0 || pos + 7 > lower.len() {
        return Err(bad);
    }
    let (hrp, rest) = (&lower[..pos], &lower[pos + 1..]);
    let data: Vec<u8> = rest
        .bytes()
        .map(|c| CHARSET.iter().position(|x| *x == c).map(|p| p as u8))
        .collect::<Option<_>>()
        .ok_or(bad)?;
    if polymod(expand(hrp).into_iter().chain(data.iter().copied())) != BECH32M {
        return Err(AddressError::Checksum);
    }
    Ok((hrp.to_string(), data[..data.len() - 6].to_vec()))
}
fn to_base32(bytes: &[u8]) -> Vec<u8> {
    let (mut acc, mut bits, mut out) = (0u32, 0u32, Vec::new());
    for b in bytes {
        acc = ((acc << 8) | u32::from(*b)) & 0xfff;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(((acc >> bits) & 31) as u8);
        }
    }
    if bits > 0 {
        out.push(((acc << (5 - bits)) & 31) as u8);
    }
    out
}
fn from_base32(data: &[u8]) -> Option<Vec<u8>> {
    let (mut acc, mut bits, mut out) = (0u32, 0u32, Vec::new());
    for v in data {
        acc = ((acc << 5) | u32::from(*v)) & 0xfff;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xff) as u8);
        }
    }
    // Bit sisa harus nol dan kurang dari satu simbol, agar enkode bersifat unik.
    (bits < 5 && acc & ((1 << bits) - 1) == 0).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    const H: Hrp = Hrp("duang");

    #[test]
    fn vektor_bip350() {
        for s in [
            "A1LQFN3A",
            "a1lqfn3a",
            "abcdef1l7aum6echk45nj3s0wdvt2fg8x9yrzpqzd3ryx",
            "split1checkupstagehandshakeupstreamerranterredcaperredlc445v",
            "?1v759aa",
        ] {
            let (h, d) = bech32m_decode(s).unwrap_or_else(|e| panic!("{s}: {e}"));
            assert_eq!(bech32m_encode(&h, &d), s.to_ascii_lowercase());
        }
        for s in ["1xj0phk", "M1VUXWEZ", "16plkw9", "1p2gdwpf", "y1b0jsk6g", "in1muywd"] {
            assert!(bech32m_decode(s).is_err(), "{s}");
        }
        // Checksum Bech32 lama (BIP-173) harus ditolak.
        assert_eq!(bech32m_decode("A12UEL5L"), Err(AddressError::Checksum));
    }

    #[test]
    fn bolak_balik_dan_deteksi_salah_ketik() {
        let a = Address { version: 1, hash: tagged_hash("t", &[b"x"]) };
        let s = a.encode(H);
        assert_eq!(Address::decode(&s, H), Ok(a));
        assert_eq!(Address::decode(&s.to_uppercase(), H), Ok(a));
        assert_eq!(Address::decode(&s, Hrp("uang")), Err(AddressError::WrongNetwork));
        for i in 6..s.len() {
            let mut b = s.clone().into_bytes();
            b[i] = if b[i] == b'q' { b'p' } else { b'q' };
            assert!(Address::decode(std::str::from_utf8(&b).unwrap(), H).is_err(), "posisi {i}");
        }
        let v = Address { version: 9, hash: a.hash }.encode(H);
        assert_eq!(Address::decode(&v, H), Err(AddressError::UnknownVersion(9)));
    }
}
