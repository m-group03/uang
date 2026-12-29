//! Menerima blok, memilih rantai dengan kerja terbesar, dan menjalankan reorganisasi.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use uang_consensus::{
    difficulty::next_bits, subsidy::max_supply_at, validation::*, ChainParams, ConsensusError, PowHasher,
};
use uang_core::{chain::BlockIndex, Block, BlockHeader, Hash256, Transaction, U256};
use uang_storage::{BlockStore, BlockUndo, Entry, StorageError, UtxoSet};

#[derive(Debug)]
pub enum ChainError {
    Consensus(ConsensusError),
    /// Induk belum dikenal; pemanggil perlu mengambilnya dulu.
    Orphan(Hash256),
    /// Blok atau leluhurnya sudah pernah terbukti tidak sah.
    KnownInvalid,
    UnknownBlock,
    Storage(StorageError),
}
impl std::fmt::Display for ChainError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Consensus(e) => write!(f, "{e}"),
            Self::Orphan(h) => write!(f, "induk {h} belum dikenal"),
            Self::KnownInvalid => write!(f, "blok sudah diketahui tidak sah"),
            Self::UnknownBlock => write!(f, "blok tidak dikenal"),
            Self::Storage(e) => write!(f, "{e}"),
        }
    }
}
impl std::error::Error for ChainError {}
impl From<ConsensusError> for ChainError {
    fn from(e: ConsensusError) -> Self {
        Self::Consensus(e)
    }
}
impl From<StorageError> for ChainError {
    fn from(e: StorageError) -> Self {
        Self::Storage(e)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Accepted {
    AlreadyKnown,
    /// Ujung rantai aktif berubah. `reorg_depth` = jumlah blok lama yang dilepas,
    /// `returned` = transaksi dari blok yang dilepas.
    Active { reorg_depth: u32, returned: Vec<Transaction> },
    /// Tersimpan di cabang dengan kerja yang tidak lebih besar.
    SideChain,
    /// Kerja lebih besar, tetapi reorganisasi melebihi `park_depth`. Butuh persetujuan operator.
    Parked { tip: Hash256, depth: u32 },
}

pub struct ChainManager {
    params: ChainParams,
    index: BlockIndex,
    store: BlockStore,
    state: State,
    pow: PowHasher,
    approved: HashSet<Hash256>,
    /// Blok yang PoW-nya sudah diperiksa saat sinkronisasi header, agar tidak dihitung dua kali.
    pow_done: HashSet<Hash256>,
}

/// Potongan akhir sebuah rantai header: konteks untuk memeriksa header berikutnya.
#[derive(Debug, Clone)]
pub struct HeaderTail {
    /// Dari yang tertua ke yang terbaru; cukup untuk median waktu dan difficulty.
    pub headers: Vec<BlockHeader>,
    pub chain_work: U256,
}

const MAX_POW_DONE: usize = 100_000;

/// Rantai aktif beserta UTXO-nya; selalu konsisten satu sama lain.
struct State {
    active: Vec<Hash256>,
    utxo: UtxoSet,
    undo: HashMap<Hash256, BlockUndo>,
}

impl State {
    fn connect(&mut self, p: &ChainParams, hash: Hash256, block: &Block) -> Result<(), ConsensusError> {
        check_block_connects(p, block, &self.utxo)?;
        self.undo.insert(hash, self.utxo.apply(block));
        self.active.push(hash);
        Ok(())
    }
    fn disconnect(&mut self, block: &Block) {
        let hash = self.active.pop().expect("genesis tidak pernah dilepas");
        assert_eq!(hash, block.hash());
        let undo = self.undo.remove(&hash).expect("blok aktif punya data undo");
        self.utxo.revert(block, undo);
    }
}

impl ChainManager {
    /// Buka direktori data. Seluruh blok divalidasi ulang dari genesis, termasuk PoW dan
    /// tanda tangan, sehingga isi disk tidak pernah dipercaya begitu saja.
    pub fn open(params: ChainParams, dir: &Path) -> Result<Self, ChainError> {
        let mut entries = Vec::new();
        let store = BlockStore::open(dir, &params.genesis_hash, |e| {
            // Hanya hash yang disimpan; blok dibaca ulang satu per satu agar hemat memori.
            entries.push(match e {
                Entry::Block(b) => (true, b.hash()),
                Entry::ApproveBranch(h) => (false, h),
            });
            Ok(())
        })?;
        let mut index = BlockIndex::default();
        index.insert(params.genesis_hash, params.genesis.header);
        let mut cm = Self {
            state: State { active: vec![params.genesis_hash], utxo: UtxoSet::default(), undo: HashMap::new() },
            pow: PowHasher::new(params.pow),
            params,
            index,
            store,
            approved: HashSet::new(),
            pow_done: HashSet::new(),
        };
        for (is_block, hash) in entries {
            if is_block {
                let b = cm.stored(&hash)?;
                match cm.accept(b, None) {
                    // Blok cabang yang ternyata tidak sah memang bisa ada di disk.
                    Ok(_) | Err(ChainError::Consensus(_) | ChainError::KnownInvalid) => {}
                    Err(e) => return Err(e),
                }
            } else {
                cm.approved.insert(hash);
                cm.activate_best()?;
            }
        }
        Ok(cm)
    }

    pub fn params(&self) -> &ChainParams {
        &self.params
    }
    pub fn tip(&self) -> (Hash256, &BlockHeader) {
        let h = *self.state.active.last().expect("genesis selalu ada");
        (h, self.header(&h).expect("ujung ada di indeks"))
    }
    pub fn height(&self) -> u32 {
        self.tip().1.height
    }
    pub fn header(&self, h: &Hash256) -> Option<&BlockHeader> {
        self.index.get(h).map(|e| &e.header)
    }
    pub fn hash_at(&self, height: u32) -> Option<Hash256> {
        self.state.active.get(height as usize).copied()
    }
    pub fn block(&mut self, h: &Hash256) -> Result<Option<Block>, ChainError> {
        if *h == self.params.genesis_hash {
            return Ok(Some(self.params.genesis.clone()));
        }
        Ok(self.store.get(h)?)
    }
    pub fn utxo(&self) -> &UtxoSet {
        &self.state.utxo
    }
    pub fn total_work(&self) -> U256 {
        self.index.get(&self.tip().0).expect("ujung ada di indeks").chain_work
    }
    pub fn median_time_past(&self) -> u64 {
        self.mtp(&self.tip().0)
    }
    /// `bits` untuk blok berikutnya di atas ujung aktif.
    pub fn next_bits(&self) -> u32 {
        let tip = self.tip().1;
        next_bits(&self.params, tip, self.header(&tip.prev))
    }
    /// (suplai menurut UTXO, batas atas menurut rumus). Yang pertama tidak boleh lebih besar.
    pub fn supply(&self) -> (u128, u64) {
        (self.state.utxo.total_value(), max_supply_at(&self.params, self.height()))
    }

    pub fn is_invalid(&self, h: &Hash256) -> bool {
        self.index.get(h).is_some_and(|e| e.invalid)
    }
    pub fn is_active(&self, h: &Hash256) -> bool {
        self.header(h).is_some_and(|x| self.hash_at(x.height) == Some(*h))
    }
    /// Catat hasil pemeriksaan PoW yang dilakukan di luar kunci node.
    pub fn note_pow(&mut self, proof: VerifiedPow) {
        if self.pow_done.len() >= MAX_POW_DONE {
            self.pow_done.clear();
        }
        self.pow_done.insert(proof.block_hash());
    }
    pub fn pow_noted(&self, h: &Hash256) -> bool {
        self.pow_done.contains(h)
    }
    /// Konteks untuk header yang menyambung ke `h`.
    pub fn header_tail(&self, h: &Hash256) -> Option<HeaderTail> {
        let chain_work = self.index.get(h)?.chain_work;
        let mut headers = Vec::new();
        let mut at = *h;
        while headers.len() < self.params.median_time_span.max(2) {
            let Some(x) = self.header(&at) else { break };
            headers.push(*x);
            at = x.prev;
        }
        headers.reverse();
        Some(HeaderTail { headers, chain_work })
    }
    /// Hash rantai aktif dari ujung ke genesis, makin renggang makin dalam.
    pub fn locator(&self) -> Vec<Hash256> {
        let (mut v, mut h, mut step) = (vec![], self.height(), 1);
        while h > 0 {
            v.push(self.state.active[h as usize]);
            if v.len() >= 10 {
                step *= 2;
            }
            h = h.saturating_sub(step);
        }
        v.push(self.params.genesis_hash);
        v
    }
    /// Header rantai aktif setelah hash pertama di `locator` yang kita kenal.
    pub fn headers_after(&self, locator: &[Hash256], max: usize) -> Vec<BlockHeader> {
        let from = locator.iter().find(|h| self.is_active(h)).and_then(|h| self.header(h)).map_or(0, |h| h.height);
        self.state.active.iter().skip(from as usize + 1).take(max).filter_map(|h| self.header(h)).copied().collect()
    }

    pub fn accept_block(&mut self, block: Block, now: u64) -> Result<Accepted, ChainError> {
        self.accept(block, Some(now))
    }

    fn mtp(&self, h: &Hash256) -> u64 {
        self.index.median_time_past(h, self.params.median_time_span).expect("blok ada di indeks")
    }
    fn stored(&mut self, h: &Hash256) -> Result<Block, ChainError> {
        self.block(h)?.ok_or(ChainError::UnknownBlock)
    }

    fn accept(&mut self, block: Block, now: Option<u64>) -> Result<Accepted, ChainError> {
        let hash = block.hash();
        if let Some(e) = self.index.get(&hash) {
            return if e.invalid { Err(ChainError::KnownInvalid) } else { Ok(Accepted::AlreadyKnown) };
        }
        let prev = block.header.prev;
        let parent = self.index.get(&prev).ok_or(ChainError::Orphan(prev))?;
        if parent.invalid {
            return Err(ChainError::KnownInvalid);
        }
        let mtp = self.mtp(&prev);
        let ctx = HeaderContext {
            parent: &parent.header,
            grandparent: self.index.get(&parent.header.prev).map(|e| &e.header),
            median_time_past: mtp,
            now,
        };
        check_header_rules(&self.params, &block.header, &ctx)?;
        if !self.pow_done.remove(&hash) {
            verify_pow(&block.header, &mut self.pow)?;
        }
        check_block_structure(&self.params, &block)?;

        if prev == self.tip().0 {
            // Jalur umum: validasi penuh dulu, baru tulis ke disk, baru ubah state.
            check_block_connects(&self.params, &block, &self.state.utxo)?;
            self.store.put(&block)?;
            self.insert(hash, &block.header);
            self.state.undo.insert(hash, self.state.utxo.apply(&block));
            self.state.active.push(hash);
            return Ok(Accepted::Active { reorg_depth: 0, returned: vec![] });
        }
        self.store.put(&block)?;
        self.insert(hash, &block.header);
        let res = self.activate_best()?;
        if self.index.get(&hash).is_some_and(|e| e.invalid) {
            return Err(ChainError::KnownInvalid);
        }
        Ok(res)
    }

    fn insert(&mut self, hash: Hash256, header: &BlockHeader) {
        assert!(self.index.insert(hash, *header), "induk sudah diperiksa");
    }

    /// Pindah ke cabang sah dengan kerja terbesar, bila ada yang lebih baik dari ujung kini.
    fn activate_best(&mut self) -> Result<Accepted, ChainError> {
        let mut parked = None;
        'cari: loop {
            for cand in self.index.better_than(self.total_work()) {
                let route = self.index.route(&self.tip().0, &cand).expect("semua blok berakar di genesis");
                let depth = route.disconnect.len() as u32;
                if depth > self.params.park_depth && !route.connect.iter().any(|h| self.approved.contains(h)) {
                    parked.get_or_insert(Accepted::Parked { tip: cand, depth });
                    continue;
                }
                // Baca semua blok lebih dulu, agar kegagalan disk tidak meninggalkan state setengah jadi.
                let load = |cm: &mut Self, v: &[Hash256]| v.iter().map(|h| cm.stored(h)).collect::<Result<Vec<_>, _>>();
                let old = load(self, &route.disconnect)?;
                let new = load(self, &route.connect)?;
                old.iter().for_each(|b| self.state.disconnect(b));
                let mut done = 0;
                let mut failed = false;
                for (h, b) in route.connect.iter().zip(&new) {
                    if self.state.connect(&self.params, *h, b).is_err() {
                        self.index.mark_invalid(h);
                        failed = true;
                        break;
                    }
                    done += 1;
                }
                if failed {
                    new[..done].iter().rev().for_each(|b| self.state.disconnect(b));
                    for (h, b) in route.disconnect.iter().zip(&old).rev() {
                        self.state.connect(&self.params, *h, b).expect("cabang lama sudah pernah sah");
                    }
                    continue 'cari;
                }
                let returned = old.into_iter().rev().flat_map(|b| b.transactions.into_iter().skip(1)).collect();
                return Ok(Accepted::Active { reorg_depth: depth, returned });
            }
            return Ok(parked.unwrap_or(Accepted::SideChain));
        }
    }

    /// Persetujuan operator untuk cabang yang ditahan; disimpan agar bertahan setelah restart.
    pub fn approve_branch(&mut self, hash: &Hash256) -> Result<Accepted, ChainError> {
        if self.index.get(hash).is_none() {
            return Err(ChainError::UnknownBlock);
        }
        if self.approved.insert(*hash) {
            self.store.put_approval(hash)?;
        }
        self.activate_best()
    }
}
