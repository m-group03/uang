//! Header dan blok.

use crate::encoding::{put_count, Decode, DecodeError, Encode, Reader};
use crate::{merkle::merkle_root, transaction::Transaction, u256::U256};
use uang_crypto::{tagged_hash, Hash256};

pub const BLOCK_VERSION: u32 = 1;
pub const HEADER_SIZE: usize = 124;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockHeader {
    pub version: u32,
    pub prev: Hash256,
    /// Akar Merkle atas txid.
    pub tx_root: Hash256,
    /// Akar Merkle atas wtxid (termasuk tanda tangan).
    pub witness_root: Hash256,
    /// Detik sejak epoch Unix.
    pub timestamp: u64,
    /// Target PoW dalam format ringkas.
    pub bits: u32,
    pub height: u32,
    pub nonce: u64,
}

impl BlockHeader {
    /// Id blok. Murah dihitung, dan berbeda dari hash PoW yang memakai banyak memori.
    pub fn hash(&self) -> Hash256 {
        tagged_hash("UANG/block/v1", &[&self.encode()])
    }
    pub fn work(&self) -> U256 {
        U256::from_compact(self.bits).map_or(U256::ZERO, U256::work_from_target)
    }
}

impl Encode for BlockHeader {
    fn encode_to(&self, o: &mut Vec<u8>) {
        o.extend_from_slice(&self.version.to_le_bytes());
        o.extend_from_slice(&self.prev.0);
        o.extend_from_slice(&self.tx_root.0);
        o.extend_from_slice(&self.witness_root.0);
        o.extend_from_slice(&self.timestamp.to_le_bytes());
        o.extend_from_slice(&self.bits.to_le_bytes());
        o.extend_from_slice(&self.height.to_le_bytes());
        o.extend_from_slice(&self.nonce.to_le_bytes());
    }
}
impl Decode for BlockHeader {
    fn decode_from(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            version: r.u32()?,
            prev: r.hash()?,
            tx_root: r.hash()?,
            witness_root: r.hash()?,
            timestamp: r.u64()?,
            bits: r.u32()?,
            height: r.u32()?,
            nonce: r.u64()?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub header: BlockHeader,
    pub transactions: Vec<Transaction>,
}

impl Block {
    pub fn hash(&self) -> Hash256 {
        self.header.hash()
    }
    pub fn tx_root(&self) -> Hash256 {
        merkle_root(&self.transactions.iter().map(Transaction::txid).collect::<Vec<_>>())
    }
    pub fn witness_root(&self) -> Hash256 {
        merkle_root(&self.transactions.iter().map(Transaction::wtxid).collect::<Vec<_>>())
    }
    /// Isi kedua akar Merkle dari daftar transaksi.
    pub fn seal_roots(&mut self) {
        self.header.tx_root = self.tx_root();
        self.header.witness_root = self.witness_root();
    }
}
impl Encode for Block {
    fn encode_to(&self, o: &mut Vec<u8>) {
        self.header.encode_to(o);
        put_count(o, self.transactions.len());
        for t in &self.transactions {
            t.encode_to(o);
        }
    }
}
impl Decode for Block {
    fn decode_from(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let header = BlockHeader::decode_from(r)?;
        // Ukuran transaksi terkecil: versi 2 + empat penghitung/tinggi 5*4 byte.
        let n = r.count(22)?;
        let transactions = (0..n).map(|_| Transaction::decode_from(r)).collect::<Result<_, _>>()?;
        Ok(Self { header, transactions })
    }
}
