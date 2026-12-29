//! Sinkronisasi header-dulu, unduhan blok dari banyak peer, dan relai transaksi.
//!
//! Prinsip ketahanan:
//! - Blok hanya diunduh setelah rangkaian header-nya terbukti memiliki kerja lebih besar dari
//!   rantai kita. Rantai murah tidak pernah menghabiskan disk.
//! - PoW header dihitung di thread peer tanpa memegang kunci node.
//! - Blok atau transaksi yang tidak diminta adalah pelanggaran.
//!
//! Urutan kunci: `peer.sync` -> `node` -> `downloads`. Kunci lain tidak pernah dipegang bersamaan.

use crate::peer::Peer;
use crate::events::{now_ms, Event, EventKind};
use crate::protocol::{Message, Service, PRUNED_RANGE, MAX_GET_BLOCKS, MAX_GET_TX, MAX_HEADERS, MAX_TXIDS};
use crate::{unix_now, Server};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::time::Instant;
use uang_consensus::validation::{check_header_rules, verify_pow, HeaderContext, VerifiedPow};
use uang_consensus::{ChainParams, ConsensusError, PowHasher};
use uang_core::{chain::median, Block, BlockHeader, Encode, Hash256, Transaction, U256};
use uang_node::chain_manager::{Accepted, ChainError, HeaderTail};
use uang_node::mempool::MempoolError;

/// Header tertunda per peer. Lebih dari ini tanpa kemajuan berarti peer membuang waktu kita.
const MAX_QUEUE: usize = 50_000;
/// Hanya sekian blok pertama yang diunduh sekaligus, agar blok yang datang tak berurutan terbatas.
const WINDOW: usize = 64;
const MAX_STASH_BYTES: usize = 64 * 1024 * 1024;
const MAX_TX_IN_FLIGHT: usize = 200;
const MAX_REJECTED: usize = 20_000;

/// Rantai header yang sudah diperiksa dari satu peer.
#[derive(Default)]
pub struct PeerSync {
    tail: Option<HeaderTail>,
    /// Blok yang belum kita punya, dari yang tertua.
    queue: VecDeque<Hash256>,
}
impl PeerSync {
    pub(crate) fn has_queue(&self) -> bool {
        !self.queue.is_empty()
    }
}

struct Stashed {
    block: Block,
    from: u64,
    size: usize,
    at: Instant,
}

/// Unduhan yang sedang berjalan di semua peer.
#[derive(Default)]
pub struct Downloads {
    blocks: HashMap<Hash256, (u64, Instant)>,
    /// Blok yang tiba sebelum induknya, dikelompokkan menurut induk.
    stash: HashMap<Hash256, Vec<Stashed>>,
    stash_bytes: usize,
    txs: HashMap<Hash256, (u64, Instant)>,
    rejected: HashSet<Hash256>,
}

fn tip_hash(t: &HeaderTail) -> Hash256 {
    t.headers.last().expect("ekor tidak pernah kosong").hash()
}

/// Periksa header terhadap ekor rantai dan sambungkan. `known_pow` melewati PoW yang sudah dihitung.
fn extend(
    p: &ChainParams,
    t: &mut HeaderTail,
    h: &BlockHeader,
    now: u64,
    pow: &mut PowHasher,
    known_pow: bool,
) -> Result<Option<VerifiedPow>, ConsensusError> {
    let n = t.headers.len();
    let times = t.headers.iter().rev().take(p.median_time_span).map(|x| x.timestamp).collect();
    let ctx = HeaderContext {
        parent: &t.headers[n - 1],
        grandparent: n.checked_sub(2).map(|i| &t.headers[i]),
        median_time_past: median(times).expect("ekor tidak pernah kosong"),
        now: Some(now),
    };
    check_header_rules(p, h, &ctx)?;
    let proof = if known_pow { None } else { Some(verify_pow(h, pow)?) };
    t.chain_work = t.chain_work.checked_add(h.work()).unwrap_or(U256::MAX);
    t.headers.push(*h);
    if t.headers.len() > p.median_time_span.max(2) {
        t.headers.remove(0);
    }
    Ok(proof)
}

impl Server {
    pub(crate) fn request_headers(&self, peer: &Peer) {
        let loc = self.node.lock().unwrap().chain.locator();
        // Tidak menunggu: dipanggil juga dari thread utama, yang tidak boleh tertahan satu peer.
        peer.broadcast(&Message::GetHeaders(loc));
    }

    /// `announced`: header datang dari pengumuman, jadi induk yang belum dikenal adalah hal wajar.
    pub(crate) fn on_headers(self: &Arc<Self>, peer: &Arc<Peer>, headers: Vec<BlockHeader>, pow: &mut PowHasher, announced: bool) {
        let Some(last) = headers.last() else { return };
        peer.height.fetch_max(last.height, Relaxed);
        let full = headers.len() == MAX_HEADERS;
        let last_hash = last.hash();
        let mut sync = peer.sync.lock().unwrap();
        // Lewati awalan yang sudah kita punya, lalu tentukan konteks header baru pertama.
        let (rest, known_pow): (&[BlockHeader], Vec<bool>) = {
            let node = self.node.lock().unwrap();
            let hashes: Vec<_> = headers.iter().map(BlockHeader::hash).collect();
            if hashes.iter().any(|h| node.chain.is_invalid(h)) {
                drop(node);
                drop(sync);
                return self.misbehave(peer, 100, "menawarkan rantai yang tidak sah");
            }
            let skip = hashes.iter().take_while(|h| node.chain.header(h).is_some()).count();
            let rest = &headers[skip..];
            if let Some(first) = rest.first() {
                let continues = sync.tail.as_ref().is_some_and(|t| tip_hash(t) == first.prev);
                if !continues {
                    match node.chain.header_tail(&first.prev) {
                        Some(t) => *sync = PeerSync { tail: Some(t), queue: VecDeque::new() },
                        None => {
                            drop(node);
                            drop(sync);
                            if !announced {
                                self.misbehave(peer, 20, "header tidak menyambung");
                            }
                            return self.request_headers(peer);
                        }
                    }
                }
            }
            (rest, hashes[skip..].iter().map(|h| node.chain.pow_noted(h)).collect())
        };
        let mut proofs = Vec::with_capacity(rest.len());
        let mut failure = None;
        for (h, known) in rest.iter().zip(known_pow) {
            let tail = sync.tail.as_mut().expect("diisi di atas");
            match extend(&self.params, tail, h, unix_now(), pow, known) {
                Ok(p) => {
                    proofs.extend(p);
                    sync.queue.push_back(h.hash());
                }
                Err(e) => {
                    failure = Some(e);
                    break;
                }
            }
        }
        {
            let mut node = self.node.lock().unwrap();
            proofs.into_iter().for_each(|p| node.chain.note_pow(p));
        }
        let too_long = sync.queue.len() > MAX_QUEUE;
        drop(sync);
        match failure {
            // Jam yang berbeda bukan bukti niat jahat.
            Some(ConsensusError::TimeTooNew) => return,
            Some(e) => return self.misbehave(peer, 100, &format!("header tidak sah: {e:?}")),
            None => {}
        }
        if too_long && !self.has_more_work(peer) {
            return self.misbehave(peer, 100, "rantai panjang dengan kerja rendah");
        }
        if full {
            // Lanjutkan dari header terakhir, dengan locator kita sebagai cadangan.
            let mut loc = vec![last_hash];
            loc.extend(self.node.lock().unwrap().chain.locator());
            peer.reply(&Message::GetHeaders(loc));
        }
        self.request_blocks(peer);
    }

    fn has_more_work(&self, peer: &Peer) -> bool {
        let sync = peer.sync.lock().unwrap();
        self.is_heavier(&sync)
    }
    /// Apakah rantai header peer ini lebih berat dari rantai aktif kita.
    pub(crate) fn is_heavier(&self, sync: &PeerSync) -> bool {
        let ours = self.node.lock().unwrap().chain.total_work();
        sync.tail.as_ref().is_some_and(|t| t.chain_work > ours)
    }

    /// Minta blok berikutnya dari peer ini, selama rantainya memang lebih berat dari milik kita.
    pub(crate) fn request_blocks(&self, peer: &Peer) {
        if peer.hello.service == Service::Bootstrap {
            return;
        }
        let mut sync = peer.sync.lock().unwrap();
        let want: Vec<Hash256> = {
            let node = self.node.lock().unwrap();
            let far = node.chain.height() + PRUNED_RANGE < peer.height.load(Relaxed);
            if peer.hello.service == Service::Pruned && far {
                return;
            }
            if sync.tail.as_ref().is_none_or(|t| t.chain_work <= node.chain.total_work()) {
                return;
            }
            while sync.queue.front().is_some_and(|h| node.chain.header(h).is_some()) {
                sync.queue.pop_front();
            }
            sync.queue.iter().take(WINDOW).filter(|h| node.chain.header(h).is_none()).copied().collect()
        };
        let mut d = self.downloads.lock().unwrap();
        let busy = d.blocks.values().filter(|(p, _)| *p == peer.id).count();
        let stashed: HashSet<Hash256> = d.stash.values().flatten().map(|s| s.block.hash()).collect();
        let pick: Vec<_> = want
            .into_iter()
            .filter(|h| !d.blocks.contains_key(h) && !stashed.contains(h))
            .take(MAX_GET_BLOCKS.saturating_sub(busy))
            .collect();
        for h in &pick {
            d.blocks.insert(*h, (peer.id, Instant::now()));
        }
        drop(d);
        drop(sync);
        if !pick.is_empty() {
            peer.broadcast(&Message::GetBlocks(pick));
        }
    }

    pub(crate) fn on_block(self: &Arc<Self>, peer: &Arc<Peer>, block: Block) {
        let hash = block.hash();
        {
            let mut d = self.downloads.lock().unwrap();
            if d.blocks.get(&hash).is_none_or(|(p, _)| *p != peer.id) {
                drop(d);
                return self.misbehave(peer, 20, "blok tidak diminta");
            }
            d.blocks.remove(&hash);
            // Peer terbukti mengirim; perpanjang tenggat sisa permintaannya.
            for (p, at) in d.blocks.values_mut() {
                if *p == peer.id {
                    *at = Instant::now();
                }
            }
        }
        peer.mark_known(hash);
        let mut todo = vec![(block, peer.id)];
        while let Some((b, from)) = todo.pop() {
            let h = b.hash();
            if self.process_block(b, from) {
                let mut d = self.downloads.lock().unwrap();
                for s in d.stash.remove(&h).unwrap_or_default() {
                    d.stash_bytes -= s.size;
                    todo.push((s.block, s.from));
                }
            }
        }
        self.request_blocks(peer);
    }

    /// Serahkan blok ke chain manager. `true` bila blok kini tersimpan.
    fn process_block(self: &Arc<Self>, block: Block, from: u64) -> bool {
        let header = block.header;
        let res = self.node.lock().unwrap().submit_block(block.clone(), unix_now());
        match res {
            Ok(r) => {
                self.after_accept(&header, &r, Some(from));
                true
            }
            Err(ChainError::Orphan(prev)) => {
                let size = block.encode().len();
                let mut d = self.downloads.lock().unwrap();
                if d.stash_bytes + size <= MAX_STASH_BYTES {
                    d.stash_bytes += size;
                    d.stash.entry(prev).or_default().push(Stashed { block, from, size, at: Instant::now() });
                }
                false
            }
            Err(ChainError::Consensus(ConsensusError::TimeTooNew)) => false,
            Err(e @ (ChainError::Consensus(_) | ChainError::KnownInvalid)) => {
                if let Some(p) = self.peer(from) {
                    *p.sync.lock().unwrap() = PeerSync::default();
                    self.misbehave(&p, 100, &format!("blok tidak sah: {e}"));
                }
                false
            }
            Err(e) => {
                // Disk rusak atau penuh: berhenti, jangan menyalahkan peer.
                self.alert(&format!("KESALAHAN PENYIMPANAN, node berhenti: {e}"));
                self.stop.store(true, Relaxed);
                false
            }
        }
    }

    /// Dipanggil setelah blok diterima dari mana pun, termasuk penambang lokal.
    pub(crate) fn after_accept(&self, header: &BlockHeader, r: &Accepted, from: Option<u64>) {
        let kind = match r {
            Accepted::Active { reorg_depth, .. } => Some(EventKind::Tip { depth: *reorg_depth }),
            Accepted::SideChain => Some(EventKind::Side),
            _ => None,
        };
        // Blok lama dari sinkronisasi awal bukan ukuran propagasi.
        if let Some(kind) = kind.filter(|_| header.timestamp + 7200 >= unix_now()) {
            let e = Event { ms: now_ms(), kind, height: header.height, hash: header.hash(), local: from.is_none() };
            self.events.lock().unwrap().push(e);
        }
        match r {
            Accepted::Active { reorg_depth, .. } => {
                self.tip_changed();
                if *reorg_depth > 0 {
                    self.log(&format!("reorganisasi sedalam {reorg_depth} blok ke tinggi {}", header.height));
                }
                // Jangan membanjiri jaringan dengan blok lama selama sinkronisasi awal.
                if header.timestamp + 7200 < unix_now() {
                    return;
                }
                let hash = header.hash();
                for p in self.peers() {
                    if Some(p.id) != from && p.mark_known(hash) {
                        p.broadcast(&Message::AnnounceBlock(*header));
                    }
                }
            }
            Accepted::Parked { tip, depth } => self.alert(&format!(
                "PERINGATAN: cabang {tip} lebih berat, tetapi butuh reorganisasi {depth} blok. Ditahan sampai operator menyetujui."
            )),
            Accepted::SideChain | Accepted::AlreadyKnown => {}
        }
    }

    pub(crate) fn on_announce(self: &Arc<Self>, peer: &Arc<Peer>, h: BlockHeader, pow: &mut PowHasher) {
        peer.mark_known(h.hash());
        self.on_headers(peer, vec![h], pow, true);
    }

    pub(crate) fn serve_headers(&self, peer: &Peer, locator: &[Hash256]) {
        let v = self.node.lock().unwrap().chain.headers_after(locator, MAX_HEADERS);
        peer.reply(&Message::Headers(v));
    }
    pub(crate) fn serve_blocks(&self, peer: &Peer, hashes: &[Hash256]) {
        for h in hashes {
            let b = self.node.lock().unwrap().chain.block(h);
            match b {
                Ok(Some(b)) if !self.cfg.bootstrap_only => peer.reply(&Message::Block(Box::new(b))),
                _ => peer.reply(&Message::NotFound(*h)),
            }
        }
    }
    pub(crate) fn on_not_found(&self, peer: &Arc<Peer>, h: &Hash256) {
        let mine = {
            let mut d = self.downloads.lock().unwrap();
            let mine = d.blocks.get(h).is_some_and(|(p, _)| *p == peer.id);
            if mine {
                d.blocks.remove(h);
            }
            mine
        };
        peer.sync.lock().unwrap().queue.clear();
        // Node pangkas wajar tidak punya blok lama; antrean dikosongkan supaya peer lain dicoba.
        if mine && peer.hello.service == Service::Pruned {
            return;
        }
        self.misbehave(peer, if mine { 10 } else { 20 }, "blok yang ditawarkan tidak ada");
    }

    // ---- transaksi ----

    pub(crate) fn on_announce_tx(&self, peer: &Peer, ids: Vec<Hash256>) {
        ids.iter().for_each(|h| { peer.mark_known(*h); });
        let unknown: Vec<_> = {
            let node = self.node.lock().unwrap();
            // Selama sinkronisasi awal, transaksi belum bisa diperiksa.
            if node.chain.tip().1.timestamp + 86_400 < unix_now() {
                return;
            }
            ids.into_iter().filter(|h| !node.mempool.contains(h)).collect()
        };
        let mut d = self.downloads.lock().unwrap();
        let mut busy = d.txs.values().filter(|(p, _)| *p == peer.id).count();
        let mut want = Vec::new();
        for h in unknown {
            let waiting = d.txs.get(&h).is_some_and(|(_, at)| at.elapsed() < self.cfg.tx_timeout);
            if busy < MAX_TX_IN_FLIGHT && !waiting && !d.rejected.contains(&h) {
                d.txs.insert(h, (peer.id, Instant::now()));
                want.push(h);
                busy += 1;
            }
        }
        drop(d);
        want.chunks(MAX_GET_TX).for_each(|c| peer.reply(&Message::GetTx(c.to_vec())));
    }
    pub(crate) fn serve_txs(&self, peer: &Peer, ids: &[Hash256]) {
        for h in ids {
            let t = self.node.lock().unwrap().mempool.get(h).cloned();
            if let Some(t) = t {
                peer.reply(&Message::Tx(Box::new(t)));
                // Peer memproses pesan berurutan, jadi permintaan ini dijawab hanya bila ia menerimanya.
                if self.local_txs.lock().unwrap().contains_key(h) {
                    peer.broadcast(&Message::GetTx(vec![*h]));
                }
            }
        }
    }
    pub(crate) fn on_tx(&self, peer: &Arc<Peer>, tx: Transaction) {
        let id = tx.txid();
        if let Some(n) = self.local_txs.lock().unwrap().get_mut(&id) {
            *n += 1;
            return;
        }
        {
            let mut d = self.downloads.lock().unwrap();
            if d.txs.get(&id).is_none_or(|(p, _)| *p != peer.id) {
                drop(d);
                return self.misbehave(peer, 2, "transaksi tidak diminta");
            }
            d.txs.remove(&id);
        }
        let res = self.node.lock().unwrap().submit_transaction(tx);
        match res {
            Ok(_) => self.queue_tx(id, Some(peer.id)),
            Err(MempoolError::AlreadyKnown) => {}
            Err(MempoolError::Storage(e)) => {
                self.alert(&format!("KESALAHAN PENYIMPANAN, node berhenti: {e}"));
                self.stop.store(true, Relaxed);
            }
            Err(e) => {
                if is_provably_invalid(&e) {
                    // Jangan catat txid sebagai ditolak: witness rusak tidak mengubah txid, jadi
                    // penyerang bisa memakai txid sah untuk memblokir transaksi orang lain.
                    return self.misbehave(peer, 100, &format!("transaksi tidak sah: {e:?}"));
                }
                let mut d = self.downloads.lock().unwrap();
                if d.rejected.len() >= MAX_REJECTED {
                    d.rejected.clear();
                }
                d.rejected.insert(id);
            }
        }
    }
    /// Jadwalkan pengumuman ke semua peer lain. Dikirim berkelompok oleh thread utama.
    pub(crate) fn queue_tx(&self, id: Hash256, from: Option<u64>) {
        for p in self.peers() {
            if Some(p.id) != from {
                p.tx_out.lock().unwrap().push(id);
            }
        }
    }
    pub(crate) fn flush_txs(&self, p: &Peer) {
        let ids: Vec<_> = std::mem::take(&mut *p.tx_out.lock().unwrap()).into_iter().filter(|h| p.mark_known(*h)).collect();
        ids.chunks(MAX_TXIDS).for_each(|c| p.broadcast(&Message::AnnounceTx(c.to_vec())));
    }

    // ---- perawatan ----

    /// Ujung rantai berubah: transaksi yang dulu ditolak mungkin kini sah.
    fn tip_changed(&self) {
        self.tip_sequence.fetch_add(1, Relaxed);
        self.last_tip.lock().unwrap().clone_from(&Instant::now());
        self.downloads.lock().unwrap().rejected.clear();
    }
    pub(crate) fn forget_peer(&self, id: u64) {
        let mut d = self.downloads.lock().unwrap();
        d.blocks.retain(|_, (p, _)| *p != id);
        d.txs.retain(|_, (p, _)| *p != id);
    }
    /// Lepaskan unduhan macet agar peer lain mengambil alih.
    pub(crate) fn expire_downloads(&self) {
        let slow: HashSet<u64> = {
            let mut d = self.downloads.lock().unwrap();
            let limit = self.cfg.block_timeout;
            let slow = d.blocks.values().filter(|(_, at)| at.elapsed() > limit).map(|(p, _)| *p).collect::<HashSet<_>>();
            d.blocks.retain(|_, (p, _)| !slow.contains(p));
            d.txs.retain(|_, (_, at)| at.elapsed() < self.cfg.tx_timeout);
            let mut freed = 0;
            d.stash.retain(|_, v| {
                v.retain(|s| {
                    let keep = s.at.elapsed() < limit * 4;
                    freed += if keep { 0 } else { s.size };
                    keep
                });
                !v.is_empty()
            });
            d.stash_bytes -= freed;
            slow
        };
        for p in slow.into_iter().filter_map(|id| self.peer(id)) {
            self.misbehave(&p, 34, "terlalu lama mengirim blok");
            p.close();
        }
    }
}

/// Kesalahan yang mustahil berasal dari node jujur dengan aturan yang sama.
/// Input hilang, belum matang, atau biaya rendah bisa terjadi karena beda ujung rantai atau kebijakan.
fn is_provably_invalid(e: &MempoolError) -> bool {
    use ConsensusError as C;
    match e {
        MempoolError::Coinbase => true,
        MempoolError::Invalid(c) => !matches!(
            c,
            C::MissingOrSpentInput(_) | C::ImmatureCoinbase | C::LockHeightNotReached | C::AlgorithmNotAllowed(_)
        ),
        _ => false,
    }
}
