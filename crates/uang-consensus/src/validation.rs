//! Validasi header, transaksi, dan blok.

use crate::{difficulty::next_bits, pow::PowHasher, subsidy::block_subsidy, ChainParams};
use std::collections::{HashMap, HashSet};
use uang_core::{
    amount::checked_sum, block::BLOCK_VERSION, transaction::TX_VERSION, Block, BlockHeader,
    Encode, OutPoint, SighashCache, Transaction, TxOut,
};
use uang_crypto::Address;

/// Output yang belum dibelanjakan beserta asal-usulnya.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Coin {
    pub output: TxOut,
    pub height: u32,
    pub coinbase: bool,
}

/// Sumber UTXO hanya-baca.
pub trait UtxoView {
    fn coin(&self, outpoint: &OutPoint) -> Option<Coin>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsensusError {
    BadVersion,
    BadHeight,
    BadPrevious,
    BadDifficulty,
    TimeTooOld,
    TimeTooNew,
    InsufficientWork,
    BlockTooLarge,
    NoCoinbase,
    MultipleCoinbase,
    BadCoinbaseHeight,
    CoinbaseExtraTooLong,
    CoinbaseHasWitness,
    CoinbaseOverpays,
    TxRootMismatch,
    WitnessRootMismatch,
    NoOutputs,
    ZeroValueOutput,
    ValueOutOfRange,
    ExtraNotAllowed,
    DuplicateInput,
    WitnessCountMismatch,
    MissingOrSpentInput(OutPoint),
    ImmatureCoinbase,
    LockHeightNotReached,
    AlgorithmNotAllowed(u8),
    WitnessLockMismatch,
    BadSignature,
    InsufficientInputs,
}
impl std::fmt::Display for ConsensusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "melanggar konsensus: {self:?}")
    }
}
impl std::error::Error for ConsensusError {}
use ConsensusError as E;

/// Konteks rantai yang dibutuhkan untuk memeriksa sebuah header.
pub struct HeaderContext<'a> {
    pub parent: &'a BlockHeader,
    pub grandparent: Option<&'a BlockHeader>,
    pub median_time_past: u64,
    /// Jam lokal; `None` ketika memutar ulang blok yang sudah pernah diterima.
    pub now: Option<u64>,
}

/// Bukti bahwa PoW sebuah header sudah dihitung dan memenuhi `bits`-nya sendiri.
/// Hanya bisa dibuat oleh [`verify_pow`], jadi tidak mungkin dipalsukan pemanggil.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerifiedPow(uang_core::Hash256);

impl VerifiedPow {
    /// Id blok yang PoW-nya sudah diperiksa.
    pub fn block_hash(&self) -> uang_core::Hash256 {
        self.0
    }
}

pub fn verify_pow(h: &BlockHeader, pow: &mut PowHasher) -> Result<VerifiedPow, E> {
    if pow.check(h) { Ok(VerifiedPow(h.hash())) } else { Err(E::InsufficientWork) }
}

/// Semua aturan header kecuali PoW, yang mahal dan diperiksa terpisah dengan [`verify_pow`].
/// Header baru sah bila KEDUANYA lulus.
pub fn check_header_rules(p: &ChainParams, h: &BlockHeader, ctx: &HeaderContext<'_>) -> Result<(), E> {
    if h.version != BLOCK_VERSION {
        return Err(E::BadVersion);
    }
    if h.prev != ctx.parent.hash() {
        return Err(E::BadPrevious);
    }
    if ctx.parent.height.checked_add(1) != Some(h.height) {
        return Err(E::BadHeight);
    }
    if h.bits != next_bits(p, ctx.parent, ctx.grandparent) {
        return Err(E::BadDifficulty);
    }
    if h.timestamp <= ctx.median_time_past {
        return Err(E::TimeTooOld);
    }
    if ctx.now.is_some_and(|now| h.timestamp > now.saturating_add(p.max_future_drift)) {
        return Err(E::TimeTooNew);
    }
    Ok(())
}

/// Aturan transaksi biasa yang tidak bergantung pada keadaan rantai.
pub fn check_transaction(tx: &Transaction) -> Result<(), E> {
    if tx.version != TX_VERSION {
        return Err(E::BadVersion);
    }
    if tx.outputs.is_empty() {
        return Err(E::NoOutputs);
    }
    check_outputs(tx)?;
    if !tx.extra.is_empty() {
        return Err(E::ExtraNotAllowed);
    }
    if tx.witnesses.len() != tx.inputs.len() {
        return Err(E::WitnessCountMismatch);
    }
    let mut seen = HashSet::with_capacity(tx.inputs.len());
    if !tx.inputs.iter().all(|i| seen.insert(i.prev)) {
        return Err(E::DuplicateInput);
    }
    Ok(())
}

fn check_outputs(tx: &Transaction) -> Result<u64, E> {
    if tx.outputs.iter().any(|o| o.value == 0) {
        return Err(E::ZeroValueOutput);
    }
    checked_sum(tx.outputs.iter().map(|o| o.value)).ok_or(E::ValueOutOfRange)
}

/// Aturan blok yang tidak bergantung pada UTXO.
pub fn check_block_structure(p: &ChainParams, b: &Block) -> Result<(), E> {
    if b.encode().len() > p.max_block_size {
        return Err(E::BlockTooLarge);
    }
    let (cb, rest) = b.transactions.split_first().ok_or(E::NoCoinbase)?;
    if !cb.is_coinbase() {
        return Err(E::NoCoinbase);
    }
    if rest.iter().any(Transaction::is_coinbase) {
        return Err(E::MultipleCoinbase);
    }
    if b.tx_root() != b.header.tx_root {
        return Err(E::TxRootMismatch);
    }
    if b.witness_root() != b.header.witness_root {
        return Err(E::WitnessRootMismatch);
    }
    if cb.version != TX_VERSION {
        return Err(E::BadVersion);
    }
    if cb.lock_height != b.header.height {
        return Err(E::BadCoinbaseHeight);
    }
    if cb.extra.len() > p.max_coinbase_extra {
        return Err(E::CoinbaseExtraTooLong);
    }
    if !cb.witnesses.is_empty() {
        return Err(E::CoinbaseHasWitness);
    }
    check_outputs(cb)?;
    rest.iter().try_for_each(check_transaction)
}

fn check_output_locks(p: &ChainParams, tx: &Transaction, height: u32) -> Result<(), E> {
    for o in &tx.outputs {
        let v = o.lock.version;
        if !p.algorithm(v).is_some_and(|r| r.can_create(height)) {
            return Err(E::AlgorithmNotAllowed(v));
        }
    }
    Ok(())
}

/// Periksa transaksi biasa terhadap UTXO untuk dimasukkan ke blok pada `height`.
/// Mengembalikan biaya transaksi.
pub fn check_transaction_inputs(
    p: &ChainParams,
    tx: &Transaction,
    view: &impl UtxoView,
    height: u32,
) -> Result<u64, E> {
    if height < tx.lock_height {
        return Err(E::LockHeightNotReached);
    }
    check_output_locks(p, tx, height)?;
    if tx.witnesses.len() != tx.inputs.len() {
        return Err(E::WitnessCountMismatch);
    }
    let mut spent = Vec::with_capacity(tx.inputs.len());
    for (i, w) in tx.inputs.iter().zip(&tx.witnesses) {
        let c = view.coin(&i.prev).ok_or(E::MissingOrSpentInput(i.prev))?;
        if c.coinbase && height.saturating_sub(c.height) < p.coinbase_maturity {
            return Err(E::ImmatureCoinbase);
        }
        let v = c.output.lock.version;
        if !p.algorithm(v).is_some_and(|r| r.can_spend(height)) {
            return Err(E::AlgorithmNotAllowed(v));
        }
        // Mengikat algoritma sekaligus kunci: mencegah serangan downgrade.
        if Address::from_public_key(w.alg, &w.public_key) != c.output.lock {
            return Err(E::WitnessLockMismatch);
        }
        spent.push(c.output);
    }
    let input = checked_sum(spent.iter().map(|o| o.value)).ok_or(E::ValueOutOfRange)?;
    let output = checked_sum(tx.outputs.iter().map(|o| o.value)).ok_or(E::ValueOutOfRange)?;
    let fee = input.checked_sub(output).ok_or(E::InsufficientInputs)?;
    // Tanda tangan terakhir, karena paling mahal.
    let cache = SighashCache::new(tx, &p.genesis_hash, &spent);
    for (i, w) in tx.witnesses.iter().enumerate() {
        if !cache.verify(i as u32, w) {
            return Err(E::BadSignature);
        }
    }
    Ok(fee)
}

/// Lapisan UTXO sementara selama satu blok diperiksa.
struct Overlay<'a, V> {
    base: &'a V,
    added: HashMap<OutPoint, Coin>,
    spent: HashSet<OutPoint>,
}
impl<V: UtxoView> UtxoView for Overlay<'_, V> {
    fn coin(&self, o: &OutPoint) -> Option<Coin> {
        if self.spent.contains(o) {
            return None;
        }
        self.added.get(o).copied().or_else(|| self.base.coin(o))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockEffects {
    pub fees: u64,
    /// Total output coinbase.
    pub coinbase_value: u64,
}

/// Periksa seluruh isi blok terhadap UTXO induknya, tanpa mengubah apa pun.
pub fn check_block_connects(p: &ChainParams, b: &Block, base: &impl UtxoView) -> Result<BlockEffects, E> {
    let height = b.header.height;
    let mut view = Overlay { base, added: HashMap::new(), spent: HashSet::new() };
    let mut fees = 0u64;
    let (cb, rest) = b.transactions.split_first().ok_or(E::NoCoinbase)?;
    for tx in rest {
        let fee = check_transaction_inputs(p, tx, &view, height)?;
        fees = checked_sum([fees, fee]).ok_or(E::ValueOutOfRange)?;
        view.spent.extend(tx.inputs.iter().map(|i| i.prev));
        let txid = tx.txid();
        for (n, o) in tx.outputs.iter().enumerate() {
            let coin = Coin { output: *o, height, coinbase: false };
            view.added.insert(OutPoint { txid, index: n as u32 }, coin);
        }
    }
    check_output_locks(p, cb, height)?;
    let coinbase_value = check_outputs(cb)?;
    if coinbase_value > block_subsidy(p, height) + fees {
        return Err(E::CoinbaseOverpays);
    }
    Ok(BlockEffects { fees, coinbase_value })
}
