//! Transaksi UTXO dengan witness terpisah.

use crate::encoding::{put_count, Decode, DecodeError, Encode, Reader};
use uang_crypto::{tagged_hash, Address, Hash256, KeyPair, SigAlg, TX_CONTEXT};

/// Kunci pengeluaran: versi algoritma + hash kunci publik.
pub type Lock = Address;

pub const TX_VERSION: u16 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OutPoint {
    pub txid: Hash256,
    pub index: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TxIn {
    pub prev: OutPoint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TxOut {
    /// Nilai dalam sen.
    pub value: u64,
    pub lock: Lock,
}

/// Bukti kepemilikan satu input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Witness {
    pub alg: SigAlg,
    pub public_key: Vec<u8>,
    pub signature: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transaction {
    pub version: u16,
    /// Kosong hanya untuk transaksi coinbase.
    pub inputs: Vec<TxIn>,
    pub outputs: Vec<TxOut>,
    /// Transaksi biasa: tinggi blok minimum. Coinbase: wajib sama dengan tinggi blok,
    /// sehingga setiap coinbase memiliki txid unik.
    pub lock_height: u32,
    /// Data bebas, hanya boleh terisi pada coinbase.
    pub extra: Vec<u8>,
    pub witnesses: Vec<Witness>,
}

impl Encode for OutPoint {
    fn encode_to(&self, o: &mut Vec<u8>) {
        o.extend_from_slice(&self.txid.0);
        o.extend_from_slice(&self.index.to_le_bytes());
    }
}
impl Decode for OutPoint {
    fn decode_from(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self { txid: r.hash()?, index: r.u32()? })
    }
}
impl Encode for TxOut {
    fn encode_to(&self, o: &mut Vec<u8>) {
        o.extend_from_slice(&self.value.to_le_bytes());
        o.push(self.lock.version);
        o.extend_from_slice(&self.lock.hash.0);
    }
}
impl Decode for TxOut {
    fn decode_from(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self { value: r.u64()?, lock: Lock { version: r.u8()?, hash: r.hash()? } })
    }
}
impl Encode for Witness {
    fn encode_to(&self, o: &mut Vec<u8>) {
        o.push(self.alg.id());
        o.extend_from_slice(&self.public_key);
        o.extend_from_slice(&self.signature);
    }
}
impl Decode for Witness {
    fn decode_from(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let id = r.u8()?;
        let alg = SigAlg::from_id(id).ok_or(DecodeError::UnknownAlgorithm(id))?;
        Ok(Self {
            alg,
            public_key: r.take(alg.public_key_len())?.to_vec(),
            signature: r.take(alg.signature_len())?.to_vec(),
        })
    }
}

impl Transaction {
    pub fn is_coinbase(&self) -> bool {
        self.inputs.is_empty()
    }

    /// Bagian yang di-hash menjadi txid: semuanya kecuali witness.
    pub fn encode_core(&self, o: &mut Vec<u8>) {
        o.extend_from_slice(&self.version.to_le_bytes());
        put_count(o, self.inputs.len());
        for i in &self.inputs {
            i.prev.encode_to(o);
        }
        put_count(o, self.outputs.len());
        for t in &self.outputs {
            t.encode_to(o);
        }
        o.extend_from_slice(&self.lock_height.to_le_bytes());
        put_count(o, self.extra.len());
        o.extend_from_slice(&self.extra);
    }

    /// Id transaksi. Tidak mencakup witness, sehingga tanda tangan tidak dapat mengubah id.
    pub fn txid(&self) -> Hash256 {
        let mut o = Vec::new();
        self.encode_core(&mut o);
        tagged_hash("UANG/txid/v1", &[&o])
    }

    /// Id yang mencakup witness; dikomit oleh `witness_root` di header.
    pub fn wtxid(&self) -> Hash256 {
        tagged_hash("UANG/wtxid/v1", &[&self.encode()])
    }

    /// Tanda tangani seluruh input. `spent[i]` adalah output yang dibelanjakan input ke-i.
    pub fn sign(
        &mut self,
        chain_id: &Hash256,
        spent: &[TxOut],
        keys: &[&KeyPair],
    ) -> Result<(), uang_crypto::CryptoError> {
        if spent.len() != self.inputs.len() || keys.len() != self.inputs.len() {
            return Err(uang_crypto::CryptoError::Signing);
        }
        let cache = SighashCache::new(self, chain_id, spent);
        let mut witnesses = Vec::with_capacity(keys.len());
        for (i, key) in keys.iter().enumerate() {
            if key.address() != spent[i].lock {
                return Err(uang_crypto::CryptoError::Signing);
            }
            witnesses.push(Witness {
                alg: key.alg(),
                public_key: key.public_key().to_vec(),
                signature: key.sign(&cache.input(i as u32).0)?,
            });
        }
        self.witnesses = witnesses;
        Ok(())
    }
}

/// Hash yang ditandatangani. Bagian bersama dihitung sekali, jadi biaya tetap linear.
///
/// Mengikat: jaringan (hash genesis), seluruh isi transaksi, serta nilai dan kunci semua
/// output yang dibelanjakan. Penanda tangan offline karena itu tidak bisa ditipu soal biaya.
pub struct SighashCache(Hash256);

impl SighashCache {
    pub fn new(tx: &Transaction, chain_id: &Hash256, spent: &[TxOut]) -> Self {
        let mut o = Vec::new();
        tx.encode_core(&mut o);
        put_count(&mut o, spent.len());
        for s in spent {
            s.encode_to(&mut o);
        }
        Self(tagged_hash("UANG/sighash-common/v1", &[&chain_id.0, &o]))
    }
    pub fn input(&self, index: u32) -> Hash256 {
        tagged_hash("UANG/sighash-input/v1", &[&self.0 .0, &index.to_le_bytes()])
    }
    pub fn verify(&self, index: u32, w: &Witness) -> bool {
        w.alg.verify(&w.public_key, &self.input(index).0, &w.signature, TX_CONTEXT)
    }
}

impl Encode for Transaction {
    fn encode_to(&self, o: &mut Vec<u8>) {
        self.encode_core(o);
        put_count(o, self.witnesses.len());
        for w in &self.witnesses {
            w.encode_to(o);
        }
    }
}
impl Decode for Transaction {
    fn decode_from(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let version = r.u16()?;
        let n = r.count(36)?;
        let inputs = (0..n)
            .map(|_| Ok(TxIn { prev: OutPoint::decode_from(r)? }))
            .collect::<Result<_, DecodeError>>()?;
        let n = r.count(41)?;
        let outputs = (0..n).map(|_| TxOut::decode_from(r)).collect::<Result<_, _>>()?;
        let lock_height = r.u32()?;
        let n = r.count(1)?;
        let extra = r.take(n)?.to_vec();
        let n = r.count(1 + 32)?;
        let witnesses = (0..n).map(|_| Witness::decode_from(r)).collect::<Result<_, _>>()?;
        Ok(Self { version, inputs, outputs, lock_height, extra, witnesses })
    }
}
