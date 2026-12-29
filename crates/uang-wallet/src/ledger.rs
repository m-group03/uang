//! Saldo dan riwayat, dihitung dari blok yang sudah divalidasi node.

use crate::{watch::WatchList, KeyPath, WalletError, CHANGE, RECEIVE};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use uang_core::{Block, Hash256, Lock, OutPoint, Transaction, TxOut};
use uang_crypto::SigAlg;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OwnedCoin {
    pub outpoint: OutPoint,
    pub output: TxOut,
    pub path: KeyPath,
    /// `None` = masih di mempool.
    pub height: Option<u32>,
    pub coinbase: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub txid: Hash256,
    pub height: Option<u32>,
    /// Stempel waktu blok.
    pub time: Option<u64>,
    pub received: u64,
    pub spent: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Balance {
    pub spendable: u64,
    /// Hadiah mining yang belum matang.
    pub immature: u64,
    /// Kiriman masuk dan kembalian yang belum masuk blok.
    pub pending: u64,
}
impl Balance {
    pub fn total(&self) -> u64 {
        self.spendable + self.immature + self.pending
    }
}

#[derive(Debug, Clone)]
pub struct Ledger {
    watch: Arc<WatchList>,
    maturity: u32,
    height: u32,
    coins: HashMap<OutPoint, OwnedCoin>,
    used: HashSet<Lock>,
    pub history: Vec<Entry>,
}

impl Ledger {
    pub fn new(watch: Arc<WatchList>, coinbase_maturity: u32) -> Self {
        Self { watch, maturity: coinbase_maturity, height: 0, coins: HashMap::new(), used: HashSet::new(), history: vec![] }
    }
    /// Blok harus diberikan berurutan dari genesis di rantai aktif.
    pub fn apply_block(&mut self, b: &Block) {
        self.height = b.header.height;
        b.transactions.iter().for_each(|t| self.apply(t, Some((b.header.height, b.header.timestamp))));
    }
    /// Transaksi mempool, induk sebelum anak.
    pub fn apply_pending(&mut self, t: &Transaction) {
        self.apply(t, None);
    }
    fn apply(&mut self, t: &Transaction, block: Option<(u32, u64)>) {
        let (height, time) = (block.map(|b| b.0), block.map(|b| b.1));
        let spent: u64 = t.inputs.iter().filter_map(|i| self.coins.remove(&i.prev)).map(|c| c.output.value).sum();
        let (txid, mut received) = (t.txid(), 0);
        for (i, o) in t.outputs.iter().enumerate() {
            let Some(path) = self.watch.path(&o.lock) else { continue };
            self.used.insert(o.lock);
            received += o.value;
            let outpoint = OutPoint { txid, index: i as u32 };
            self.coins.insert(outpoint, OwnedCoin { outpoint, output: *o, path, height, coinbase: t.is_coinbase() });
        }
        if spent > 0 || received > 0 {
            self.history.push(Entry { txid, height, time, received, spent });
        }
    }

    /// Bisa dibelanjakan di blok berikutnya.
    fn spendable_now(&self, c: &OwnedCoin) -> bool {
        c.height.is_some_and(|h| !c.coinbase || self.height + 1 - h >= self.maturity)
    }
    /// Koin terkonfirmasi dan matang, dari yang terbesar.
    pub fn spendable(&self) -> Vec<OwnedCoin> {
        let mut v: Vec<_> = self.coins.values().filter(|c| self.spendable_now(c)).copied().collect();
        v.sort_by_key(|c| (std::cmp::Reverse(c.output.value), c.outpoint));
        v
    }
    pub fn balance(&self) -> Balance {
        let mut b = Balance::default();
        for c in self.coins.values() {
            let slot = match c.height {
                None => &mut b.pending,
                Some(_) if self.spendable_now(c) => &mut b.spendable,
                Some(_) => &mut b.immature,
            };
            *slot += c.output.value;
        }
        b
    }
    /// Alamat kembalian untuk belanja `coins`, dari keluarga algoritma yang sama dengan koinnya.
    pub fn change(&self, coins: &[OwnedCoin]) -> Result<(KeyPath, Lock), WalletError> {
        let slh = !coins.is_empty() && coins.iter().all(|k| k.path.alg == SigAlg::SlhDsaShake128s);
        self.watch.first_unused(if slh { SigAlg::SlhDsaShake128s } else { SigAlg::MlDsa65 }, CHANGE, |a| self.is_used(a))
    }
    /// Alamat berikutnya untuk menerima.
    pub fn receive(&self, alg: SigAlg) -> Result<(KeyPath, Lock), WalletError> {
        self.watch.first_unused(alg, RECEIVE, |a| self.is_used(a))
    }
    pub fn is_used(&self, l: &Lock) -> bool {
        self.used.contains(l)
    }
    pub fn height(&self) -> u32 {
        self.height
    }
}
