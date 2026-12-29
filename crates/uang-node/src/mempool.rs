//! Transaksi menunggu. Semua aturan di sini adalah kebijakan lokal, bukan konsensus.

use crate::chain_manager::{ChainError, ChainManager};
use std::collections::{HashMap, HashSet};
use uang_consensus::{
    validation::{check_transaction, check_transaction_inputs},
    Coin, ConsensusError, UtxoView,
};
use uang_core::{Encode, Hash256, OutPoint, Transaction};
use uang_storage::state::ReadView;

/// Biaya minimum: 10 sen per byte (transaksi ML-DSA 1-input 2-output sekitar 0,0005 UANG).
pub const MIN_FEE_PER_BYTE: u64 = 10;
pub const MAX_TX_SIZE: usize = 100_000;
/// Jumlah leluhur belum terkonfirmasi yang diizinkan.
pub const MAX_ANCESTORS: usize = 25;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MempoolError {
    AlreadyKnown,
    Coinbase,
    TooLarge,
    FeeTooLow { required: u64, offered: u64 },
    /// Input sudah dipakai transaksi lain di mempool (pembelanjaan ganda).
    Conflict(Hash256),
    TooManyAncestors,
    Full,
    /// Kegagalan disk, bukan kesalahan transaksi.
    Storage(String),
    Invalid(ConsensusError),
}
impl std::fmt::Display for MempoolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "transaksi ditolak: {self:?}")
    }
}
impl std::error::Error for MempoolError {}

#[derive(Debug, Clone)]
struct Item {
    tx: Transaction,
    fee: u64,
    size: usize,
}
impl Item {
    /// Bandingkan tarif biaya per byte tanpa pecahan.
    fn cmp_rate(&self, o: &Self) -> std::cmp::Ordering {
        (u128::from(self.fee) * o.size as u128).cmp(&(u128::from(o.fee) * self.size as u128))
    }
}

pub struct Mempool {
    items: HashMap<Hash256, Item>,
    spent_by: HashMap<OutPoint, Hash256>,
    bytes: usize,
    max_bytes: usize,
}
impl Default for Mempool {
    fn default() -> Self {
        Self::with_limit(64 * 1024 * 1024)
    }
}

struct View<'a> {
    utxo: &'a ReadView,
    pool: &'a Mempool,
    height: u32,
}
impl UtxoView for View<'_> {
    fn coin(&self, o: &OutPoint) -> Option<Coin> {
        self.utxo.coin(o).or_else(|| {
            let output = *self.pool.items.get(&o.txid)?.tx.outputs.get(o.index as usize)?;
            Some(Coin { output, height: self.height, coinbase: false })
        })
    }
}

impl Mempool {
    pub fn with_limit(max_bytes: usize) -> Self {
        Self { items: HashMap::new(), spent_by: HashMap::new(), bytes: 0, max_bytes }
    }
    pub fn len(&self) -> usize {
        self.items.len()
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
    pub fn bytes(&self) -> usize {
        self.bytes
    }
    pub fn contains(&self, txid: &Hash256) -> bool {
        self.items.contains_key(txid)
    }

    pub fn get(&self, txid: &Hash256) -> Option<&Transaction> {
        self.items.get(txid).map(|i| &i.tx)
    }
    pub fn txids(&self) -> impl Iterator<Item = &Hash256> {
        self.items.keys()
    }

    pub fn add(&mut self, chain: &ChainManager, tx: Transaction) -> Result<Hash256, MempoolError> {
        use MempoolError as M;
        if tx.is_coinbase() {
            return Err(M::Coinbase);
        }
        let txid = tx.txid();
        if self.contains(&txid) {
            return Err(M::AlreadyKnown);
        }
        let size = tx.encode().len();
        if size > MAX_TX_SIZE {
            return Err(M::TooLarge);
        }
        check_transaction(&tx).map_err(M::Invalid)?;
        if let Some(other) = tx.inputs.iter().find_map(|i| self.spent_by.get(&i.prev)) {
            return Err(M::Conflict(*other));
        }
        if self.ancestors(&tx).len() > MAX_ANCESTORS {
            return Err(M::TooManyAncestors);
        }
        let height = chain.height() + 1;
        let disk = |e: ChainError| M::Storage(e.to_string());
        let utxo = chain.view().map_err(disk)?;
        let view = View { utxo: &utxo, pool: self, height };
        // Biaya diperiksa sebelum tanda tangan, agar spam murah ditolak dengan murah.
        // Input yang hilang dihitung nol di sini dan ditolak oleh pemeriksaan penuh di bawah.
        let required = size as u64 * MIN_FEE_PER_BYTE;
        if tx.inputs.iter().all(|i| view.coin(&i.prev).is_some()) {
            let input: u128 = tx.inputs.iter().filter_map(|i| view.coin(&i.prev)).map(|c| u128::from(c.output.value)).sum();
            let output: u128 = tx.outputs.iter().map(|o| u128::from(o.value)).sum();
            if let Some(offered) = input.checked_sub(output).filter(|f| *f < u128::from(required)) {
                return Err(M::FeeTooLow { required, offered: offered as u64 });
            }
        }
        let fee = check_transaction_inputs(chain.params(), &tx, &view, height);
        utxo.finish().map_err(|e| disk(e.into()))?;
        let fee = fee.map_err(M::Invalid)?;
        let parents: HashSet<_> = self.ancestors(&tx);
        let item = Item { tx, fee, size };
        self.make_room(&item, &parents)?;
        self.bytes += size;
        self.spent_by.extend(item.tx.inputs.iter().map(|i| (i.prev, txid)));
        self.items.insert(txid, item);
        Ok(txid)
    }

    fn ancestors(&self, tx: &Transaction) -> HashSet<Hash256> {
        let mut seen = HashSet::new();
        let mut stack: Vec<_> = tx.inputs.iter().map(|i| i.prev.txid).collect();
        while let Some(h) = stack.pop() {
            if let Some(it) = self.items.get(&h) {
                if seen.insert(h) {
                    stack.extend(it.tx.inputs.iter().map(|i| i.prev.txid));
                }
            }
            if seen.len() > MAX_ANCESTORS {
                break;
            }
        }
        seen
    }

    /// Usir transaksi bertarif terendah, hanya bila pendatang membayar tarif lebih tinggi.
    fn make_room(&mut self, new: &Item, keep: &HashSet<Hash256>) -> Result<(), MempoolError> {
        while self.bytes + new.size > self.max_bytes {
            let worst = self.items.iter().filter(|(h, _)| !keep.contains(*h)).min_by(|a, b| a.1.cmp_rate(b.1));
            match worst {
                Some((h, it)) if it.cmp_rate(new).is_lt() => {
                    let h = *h;
                    // Keturunan ikut diusir; leluhur pendatang tidak boleh ikut hilang.
                    if self.descendants(&h).iter().any(|d| keep.contains(d)) {
                        return Err(MempoolError::Full);
                    }
                    self.remove_with_descendants(&h);
                }
                _ => return Err(MempoolError::Full),
            }
        }
        Ok(())
    }
    fn descendants(&self, txid: &Hash256) -> Vec<Hash256> {
        let (mut out, mut seen, mut stack) = (vec![], HashSet::new(), vec![*txid]);
        while let Some(h) = stack.pop() {
            let Some(it) = self.items.get(&h) else { continue };
            if !seen.insert(h) {
                continue;
            }
            out.push(h);
            let n = it.tx.outputs.len() as u32;
            stack.extend((0..n).filter_map(|index| self.spent_by.get(&OutPoint { txid: h, index })));
        }
        out
    }
    fn remove_with_descendants(&mut self, txid: &Hash256) {
        for h in self.descendants(txid) {
            let it = self.items.remove(&h).expect("keturunan ada di mempool");
            self.bytes -= it.size;
            for i in &it.tx.inputs {
                self.spent_by.remove(&i.prev);
            }
        }
    }

    /// Selaraskan dengan ujung rantai baru: transaksi yang sudah masuk blok atau tidak lagi sah
    /// dibuang, dan transaksi dari blok yang dilepas dikembalikan.
    pub(crate) fn rebuild(&mut self, chain: &ChainManager, returned: &[Transaction]) {
        let old = std::mem::replace(self, Self::with_limit(self.max_bytes));
        let mut queue: Vec<_> = returned.iter().cloned().chain(old.items.into_values().map(|i| i.tx)).collect();
        // Induk bisa muncul setelah anak, jadi ulangi selama masih ada kemajuan.
        loop {
            let before = queue.len();
            queue.retain(|tx| {
                matches!(self.add(chain, tx.clone()), Err(MempoolError::Invalid(ConsensusError::MissingOrSpentInput(_))))
            });
            if queue.is_empty() || queue.len() == before {
                break;
            }
        }
    }

    /// Pilih transaksi untuk blok: tarif tertinggi dulu, induk selalu sebelum anak.
    pub fn select(&self, max_bytes: usize) -> (Vec<Transaction>, u64) {
        let mut order: Vec<_> = self.items.iter().collect();
        order.sort_by(|a, b| b.1.cmp_rate(a.1).then(a.0.cmp(b.0)));
        let (mut chosen, mut txs, mut fees, mut used) = (HashSet::new(), vec![], 0u64, 0usize);
        loop {
            let before = txs.len();
            order.retain(|(h, it)| {
                let ready = it.tx.inputs.iter().all(|i| {
                    !self.items.contains_key(&i.prev.txid) || chosen.contains(&i.prev.txid)
                });
                if ready && used + it.size <= max_bytes {
                    chosen.insert(**h);
                    used += it.size;
                    fees += it.fee;
                    txs.push(it.tx.clone());
                    return false;
                }
                true
            });
            if txs.len() == before {
                return (txs, fees);
            }
        }
    }
}
