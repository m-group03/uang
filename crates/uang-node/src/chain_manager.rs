//! Menerima blok, memilih rantai dengan kerja terbesar, dan menjalankan reorganisasi.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use uang_consensus::{
    difficulty::next_bits, subsidy::max_supply_at, validation::*, ChainParams, Coin, ConsensusError, PowHasher,
};
use uang_core::{chain::BlockIndex, Block, BlockHeader, Hash256, OutPoint, Transaction, U256};
use uang_storage::block_store::SEGMENT_BYTES;
use uang_storage::state::{ConnectError, ReadView, StoredBlock};
use uang_storage::{BlockStore, Entry, Pos, StateDb, StateTxn, StorageError};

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
impl From<ConnectError> for ChainError {
    fn from(e: ConnectError) -> Self {
        match e {
            ConnectError::Invalid(e) => Self::Consensus(e),
            ConnectError::Storage(e) => Self::Storage(e),
        }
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

/// Cara node menyimpan data. Tidak satu pun memengaruhi aturan konsensus.
#[derive(Debug, Clone)]
pub struct Options {
    /// Indeks tambahan: transaksi menurut txid dan riwayat per alamat.
    pub archive: bool,
    /// Hapus isi blok yang lebih tua dari sekian blok. Header dan UTXO tetap disimpan.
    pub prune: Option<u32>,
    /// Bangun ulang UTXO dengan memvalidasi seluruh log blok dari genesis.
    pub reindex: bool,
    pub segment_bytes: u64,
    /// Nama berkas basis data. Nama lain memungkinkan audit penuh tanpa menyentuh yang dipakai node.
    pub state_file: &'static str,
}
impl Default for Options {
    fn default() -> Self {
        Self { archive: false, prune: None, reindex: false, segment_bytes: SEGMENT_BYTES, state_file: "state.redb" }
    }
}
/// Blok yang selalu disimpan node pangkas: dua kali batas reorganisasi otomatis.
pub const MIN_PRUNE_KEEP: u32 = 1440;
/// Paling banyak sekian blok diputar ulang setelah mati mendadak di tengah sinkronisasi awal.
const FLUSH_EVERY: u32 = 256;

pub struct ChainManager {
    params: ChainParams,
    options: Options,
    index: BlockIndex,
    store: BlockStore,
    state: StateDb,
    /// Hash rantai aktif menurut tinggi; selalu sama dengan ujung di `state`.
    active: Vec<Hash256>,
    /// Log blok sudah masuk ke `state` sampai di sini.
    log_end: Pos,
    unflushed: u32,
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

impl ChainManager {
    pub fn open(params: ChainParams, dir: &Path) -> Result<Self, ChainError> {
        Self::open_with(params, dir, Options::default())
    }
    /// Buka direktori data. Bila basis data UTXO ada, hanya blok yang belum tercatat di sana
    /// yang divalidasi. Bila tidak ada, atau dengan `reindex`, semuanya divalidasi dari genesis,
    /// termasuk PoW dan tanda tangan.
    pub fn open_with(params: ChainParams, dir: &Path, options: Options) -> Result<Self, ChainError> {
        let genesis = params.genesis_hash;
        let lock = BlockStore::lock(dir)?;
        let db_path = dir.join(options.state_file);
        if options.reindex && db_path.exists() {
            if !BlockStore::is_complete(dir)? {
                return Err(StorageError::State("log blok sudah dipangkas, jadi tidak bisa dibangun ulang; sinkronkan ke direktori baru".into()).into());
            }
            std::fs::remove_file(&db_path).map_err(StorageError::from)?;
        }
        let state = StateDb::open(&db_path, &genesis, options.archive)?;
        let loaded = state.load()?;
        let from = loaded.as_ref().map_or(Pos::default(), |l| l.log_end);
        let mut entries = Vec::new();
        let store = BlockStore::open(lock, dir, &genesis, from, options.segment_bytes, |pos, e| {
            // Hanya hash yang disimpan; blok dibaca ulang satu per satu agar hemat memori.
            entries.push(match e {
                Entry::Block(b) => (pos, true, b.hash()),
                Entry::ApproveBranch(h) => (pos, false, h),
            });
            Ok(())
        })?;
        let mut index = BlockIndex::default();
        index.insert(genesis, params.genesis.header);
        let mut cm = Self {
            pow: PowHasher::new(params.pow),
            params,
            options,
            index,
            store,
            state,
            active: vec![genesis],
            log_end: from,
            unflushed: 0,
            approved: HashSet::new(),
            pow_done: HashSet::new(),
        };
        if let Some(l) = loaded {
            cm.restore(&l)?;
        }
        for i in 0..entries.len() {
            let (_, is_block, hash) = entries[i];
            let next = entries.get(i + 1).map_or(cm.store.end(), |e| e.0);
            if is_block {
                let b = cm.stored(&hash)?;
                match cm.accept(b, None, Some(next)) {
                    // Blok cabang yang ternyata tidak sah memang bisa ada di disk.
                    Ok(_) | Err(ChainError::Consensus(_) | ChainError::KnownInvalid) => {}
                    Err(e) => return Err(e),
                }
            } else {
                cm.log_end = next;
                cm.approve(hash)?;
            }
        }
        // Mati mendadak bisa terjadi setelah blok dicatat tetapi sebelum cabangnya diaktifkan.
        cm.activate_best()?;
        cm.flush()?;
        Ok(cm)
    }

    fn restore(&mut self, l: &uang_storage::state::Loaded) -> Result<(), ChainError> {
        let bad = |m: &str| ChainError::Storage(StorageError::State(m.into()));
        let mut invalid = vec![];
        for b in &l.blocks {
            let h = b.header.hash();
            if !self.index.insert(h, b.header) {
                return Err(bad("indeks blok tidak menyambung"));
            }
            self.store.remember(h, b.pos);
            if b.invalid {
                invalid.push(h);
            }
        }
        invalid.iter().for_each(|h| self.index.mark_invalid(h));
        self.approved = l.approved.iter().copied().collect();
        let route = self.index.route(&self.params.genesis_hash, &l.tip).ok_or_else(|| bad("ujung rantai tidak dikenal"))?;
        self.active.extend(route.connect);
        Ok(())
    }

    /// Pastikan semua perubahan sudah di disk.
    pub fn flush(&mut self) -> Result<(), ChainError> {
        self.state.begin(true)?.commit(&self.tip().0, self.log_end)?;
        self.unflushed = 0;
        Ok(())
    }
    /// Setelah blok diterima: tulis tuntas bila perlu, lalu pangkas.
    fn settle(&mut self, recent: bool) -> Result<(), ChainError> {
        self.unflushed += 1;
        if recent || self.unflushed >= FLUSH_EVERY {
            self.flush()?;
            self.prune()?;
        }
        Ok(())
    }
    fn prune(&mut self) -> Result<(), ChainError> {
        let Some(keep) = self.options.prune else { return Ok(()) };
        let limit = self.height().saturating_sub(keep.max(self.params.park_depth * 2));
        let index = &self.index;
        let gone = self.store.prune(|h| index.get(h).is_some_and(|e| e.header.height < limit))?;
        if !gone.is_empty() {
            let t = self.state.begin(true)?;
            t.forget_undo(&gone)?;
            t.commit(&self.tip().0, self.log_end)?;
        }
        Ok(())
    }

    pub fn params(&self) -> &ChainParams {
        &self.params
    }
    pub fn tip(&self) -> (Hash256, &BlockHeader) {
        let h = *self.active.last().expect("genesis selalu ada");
        (h, self.header(&h).expect("ujung ada di indeks"))
    }
    pub fn height(&self) -> u32 {
        self.tip().1.height
    }
    pub fn header(&self, h: &Hash256) -> Option<&BlockHeader> {
        self.index.get(h).map(|e| &e.header)
    }
    pub fn hash_at(&self, height: u32) -> Option<Hash256> {
        self.active.get(height as usize).copied()
    }
    pub fn block(&mut self, h: &Hash256) -> Result<Option<Block>, ChainError> {
        if *h == self.params.genesis_hash {
            return Ok(Some(self.params.genesis.clone()));
        }
        Ok(self.store.get(h)?)
    }
    /// Pembaca UTXO untuk validasi; panggil `finish` sebelum mempercayai hasilnya.
    pub fn view(&self) -> Result<ReadView, ChainError> {
        Ok(self.state.view()?)
    }
    pub fn coin(&self, o: &OutPoint) -> Result<Option<Coin>, ChainError> {
        Ok(self.state.coin(o)?)
    }
    pub fn coin_count(&self) -> Result<u64, ChainError> {
        Ok(self.state.coin_count()?)
    }
    /// Salinan seluruh UTXO di memori; untuk audit dan tes.
    pub fn utxo_snapshot(&self) -> Result<BTreeMap<OutPoint, Coin>, ChainError> {
        let mut m = BTreeMap::new();
        self.state.for_each_coin(|o, c| {
            m.insert(o, c);
        })?;
        Ok(m)
    }
    pub fn is_archive(&self) -> bool {
        self.options.archive
    }
    pub fn is_pruned(&self) -> bool {
        self.options.prune.is_some()
    }
    /// Mode arsip: transaksi terkonfirmasi beserta bloknya dan urutannya di sana.
    pub fn find_tx(&mut self, txid: &Hash256) -> Result<Option<(Block, u32)>, ChainError> {
        // Genesis tidak pernah "disambungkan", jadi tidak ada di indeks.
        let genesis = &self.params.genesis;
        if genesis.transactions[0].txid() == *txid {
            return Ok(Some((genesis.clone(), 0)));
        }
        let Some((h, n)) = self.state.find_tx(txid)? else { return Ok(None) };
        Ok(Some((self.stored(&h)?, n)))
    }
    /// Mode arsip: riwayat alamat dari yang terbaru.
    pub fn history(&self, l: &uang_core::Lock, skip: usize, max: usize) -> Result<Vec<uang_storage::Touch>, ChainError> {
        Ok(self.state.history(l, skip, max)?)
    }
    /// Mode arsip: saldo dan jumlah transaksi satu alamat.
    pub fn balance(&self, l: &uang_core::Lock) -> Result<(u64, u64), ChainError> {
        Ok(self.state.balance(l)?)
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
    pub fn supply(&self) -> Result<(u128, u64), ChainError> {
        Ok((self.state.total_value()?, max_supply_at(&self.params, self.height())))
    }
    /// Jumlahkan ulang semua UTXO satu per satu dan bandingkan dengan penghitungnya.
    pub fn audit(&self) -> Result<(u128, u64), ChainError> {
        let (mut value, mut n) = (0u128, 0u64);
        self.state.for_each_coin(|_, c| {
            value += u128::from(c.output.value);
            n += 1;
        })?;
        if (value, n) != (self.state.total_value()?, self.state.coin_count()?) {
            return Err(StorageError::State("jumlah UTXO tidak cocok dengan isinya".into()).into());
        }
        self.supply()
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
            v.push(self.active[h as usize]);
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
        self.active.iter().skip(from as usize + 1).take(max).filter_map(|h| self.header(h)).copied().collect()
    }

    pub fn accept_block(&mut self, block: Block, now: u64) -> Result<Accepted, ChainError> {
        self.accept(block, Some(now), None)
    }

    fn mtp(&self, h: &Hash256) -> u64 {
        self.index.median_time_past(h, self.params.median_time_span).expect("blok ada di indeks")
    }
    fn stored(&mut self, h: &Hash256) -> Result<Block, ChainError> {
        self.block(h)?.ok_or(ChainError::UnknownBlock)
    }

    fn accept(&mut self, block: Block, now: Option<u64>, replayed: Option<Pos>) -> Result<Accepted, ChainError> {
        if let Some(p) = replayed {
            self.log_end = p;
        }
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

        let recent = now.is_some_and(|n| block.header.timestamp.saturating_add(3600) > n);
        if prev == self.tip().0 {
            // Jalur umum. Transaksi basis data memvalidasi dan menerapkan sekaligus, tetapi baru
            // di-commit setelah blok aman di log. Penolakan membatalkan semuanya.
            let t = self.state.begin(false)?;
            t.connect(&self.params, &hash, &block)?;
            self.record(&t, hash, &block, replayed)?;
            t.commit(&hash, self.log_end)?;
            self.active.push(hash);
            self.settle(recent)?;
            return Ok(Accepted::Active { reorg_depth: 0, returned: vec![] });
        }
        let t = self.state.begin(false)?;
        self.record(&t, hash, &block, replayed)?;
        t.commit(&self.tip().0, self.log_end)?;
        let res = self.activate_best()?;
        self.settle(recent)?;
        if self.index.get(&hash).is_some_and(|e| e.invalid) {
            return Err(ChainError::KnownInvalid);
        }
        Ok(res)
    }

    /// Tulis blok ke log dan catat di indeks.
    fn record(&mut self, t: &StateTxn, hash: Hash256, b: &Block, replayed: Option<Pos>) -> Result<(), ChainError> {
        let pos = self.store.put(b)?;
        if replayed.is_none() {
            self.log_end = self.store.end();
        }
        assert!(self.index.insert(hash, b.header), "induk sudah diperiksa");
        t.add_block(self.row(&hash), &StoredBlock { header: b.header, pos, invalid: false })?;
        Ok(())
    }
    /// Nomor baris blok di basis data; genesis tidak disimpan.
    fn row(&self, h: &Hash256) -> u64 {
        self.index.get(h).expect("blok ada di indeks").sequence - 1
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
                // Seluruh reorganisasi satu transaksi: kegagalan apa pun mengembalikan keadaan semula.
                let t = self.state.begin(false)?;
                let mut returned = vec![];
                for h in &route.disconnect {
                    let b = self.stored(h)?;
                    t.disconnect(h, &b)?;
                    returned.push(b);
                }
                for h in &route.connect {
                    let b = self.stored(h)?;
                    match t.connect(&self.params, h, &b) {
                        Ok(()) => {}
                        Err(ConnectError::Storage(e)) => return Err(e.into()),
                        Err(ConnectError::Invalid(_)) => {
                            drop(t);
                            self.index.mark_invalid(h);
                            let t = self.state.begin(false)?;
                            t.mark_invalid(self.row(h))?;
                            t.commit(&self.tip().0, self.log_end)?;
                            continue 'cari;
                        }
                    }
                }
                t.commit(&cand, self.log_end)?;
                self.active.truncate(self.active.len() - route.disconnect.len());
                self.active.extend(route.connect);
                let returned = returned.into_iter().rev().flat_map(|b| b.transactions.into_iter().skip(1)).collect();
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
        if !self.approved.contains(hash) {
            self.store.put_approval(hash)?;
            self.log_end = self.store.end();
        }
        let res = self.approve(*hash)?;
        self.flush()?;
        Ok(res)
    }
    fn approve(&mut self, hash: Hash256) -> Result<Accepted, ChainError> {
        self.approved.insert(hash);
        let t = self.state.begin(false)?;
        t.approve(&hash)?;
        t.commit(&self.tip().0, self.log_end)?;
        self.activate_best()
    }
}

impl Drop for ChainManager {
    fn drop(&mut self) {
        // Bila gagal, log blok tetap lengkap dan diputar ulang saat dibuka lagi.
        let _ = self.flush();
    }
}
