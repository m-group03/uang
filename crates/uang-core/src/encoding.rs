//! Enkode biner kanonik: little-endian, panjang tetap, tanpa bentuk alternatif.
//! Setiap nilai punya tepat satu representasi byte, dan byte sisa ditolak.

use uang_crypto::Hash256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    /// Data habis sebelum waktunya.
    UnexpectedEnd,
    /// Ada byte sisa setelah struktur selesai.
    TrailingBytes,
    /// Jumlah elemen melebihi batas.
    TooMany,
    /// Id algoritma tanda tangan tidak dikenal.
    UnknownAlgorithm(u8),
    /// Penanda jenis tidak dikenal.
    UnknownTag(u8),
}
impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "gagal membaca data: {self:?}")
    }
}
impl std::error::Error for DecodeError {}

pub struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    pub fn new(b: &'a [u8]) -> Self {
        Self(b)
    }
    pub fn remaining(&self) -> usize {
        self.0.len()
    }
    pub fn take(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        let (a, b) = self.0.split_at_checked(n).ok_or(DecodeError::UnexpectedEnd)?;
        self.0 = b;
        Ok(a)
    }
    pub fn array<const N: usize>(&mut self) -> Result<[u8; N], DecodeError> {
        self.take(N)?.try_into().map_err(|_| DecodeError::UnexpectedEnd)
    }
    pub fn u8(&mut self) -> Result<u8, DecodeError> {
        Ok(self.array::<1>()?[0])
    }
    pub fn u16(&mut self) -> Result<u16, DecodeError> {
        Ok(u16::from_le_bytes(self.array()?))
    }
    pub fn u32(&mut self) -> Result<u32, DecodeError> {
        Ok(u32::from_le_bytes(self.array()?))
    }
    pub fn u64(&mut self) -> Result<u64, DecodeError> {
        Ok(u64::from_le_bytes(self.array()?))
    }
    pub fn hash(&mut self) -> Result<Hash256, DecodeError> {
        Ok(Hash256(self.array()?))
    }
    /// Jumlah elemen (u32), ditolak bila mustahil muat dalam sisa data.
    /// Ini mencegah alokasi memori besar dari pesan kecil.
    pub fn count(&mut self, min_item_size: usize) -> Result<usize, DecodeError> {
        let n = self.u32()? as usize;
        if n > self.remaining() / min_item_size.max(1) {
            return Err(DecodeError::TooMany);
        }
        Ok(n)
    }
}

pub trait Encode {
    fn encode_to(&self, out: &mut Vec<u8>);
    fn encode(&self) -> Vec<u8> {
        let mut v = Vec::new();
        self.encode_to(&mut v);
        v
    }
}
pub trait Decode: Sized {
    fn decode_from(r: &mut Reader<'_>) -> Result<Self, DecodeError>;
    fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut r = Reader::new(bytes);
        let v = Self::decode_from(&mut r)?;
        if r.remaining() != 0 {
            return Err(DecodeError::TrailingBytes);
        }
        Ok(v)
    }
}

/// Tulis jumlah elemen sebagai u32.
pub fn put_count(out: &mut Vec<u8>, n: usize) {
    let n = u32::try_from(n).expect("koleksi lebih dari 2^32 elemen tidak mungkin sah");
    out.extend_from_slice(&n.to_le_bytes());
}
