//! Penambangan terus-menerus: ambil templat, cari nonce, kirim, ulangi.

use serde_json::{json, Value};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};
use uang_consensus::ChainParams;
use uang_core::{Block, BlockHeader, Encode};
use uang_crypto::{address::Hrp, hex, Address};
use uang_network::{discovery::random_u64, unix_now, Network};
use uang_node::chain_manager::Accepted;
use uang_rpc::{client::from_hex, Client};

/// Asal templat blok: node di dalam proses ini, atau `uang-node` lewat RPC.
pub trait Source: Sync {
    fn template(&self, addr: Address, extra: Vec<u8>) -> Result<Block, String>;
    /// `true` bila blok menjadi ujung rantai.
    fn submit(&self, b: Block) -> Result<bool, String>;
    /// Berubah setiap kali ujung rantai berubah.
    fn sequence(&self) -> u64;
    fn is_running(&self) -> bool;
}
impl Source for Network {
    fn template(&self, addr: Address, extra: Vec<u8>) -> Result<Block, String> {
        Ok(self.with_node(|n| n.block_template(addr, extra, unix_now())))
    }
    fn submit(&self, b: Block) -> Result<bool, String> {
        Ok(matches!(self.submit_block(b).map_err(|e| e.to_string())?, Accepted::Active { .. }))
    }
    fn sequence(&self) -> u64 {
        self.tip_sequence()
    }
    fn is_running(&self) -> bool {
        Network::is_running(self)
    }
}

pub struct Remote {
    client: Client,
    hrp: Hrp,
    /// Dinaikkan pengamat setiap ujung berubah; `u64::MAX` = node tidak menjawab.
    sequence: Arc<AtomicU64>,
}
impl Remote {
    pub fn connect(p: &ChainParams, dir: &Path) -> Result<Self, String> {
        let client = Client::for_chain(dir, &p.genesis_hash)?;
        let mut tip = client.call("getinfo", Value::Null).map_err(|e| e.message)?["tip"].clone();
        let sequence = Arc::new(AtomicU64::new(0));
        // `Weak`: pengamat ikut berhenti setelah `Remote` tidak dipakai lagi.
        let (c, s) = (client.clone(), Arc::downgrade(&sequence));
        std::thread::spawn(move || loop {
            let new = c.call("waittip", json!({ "tip": tip }));
            let Some(s) = s.upgrade() else { return };
            match new {
                Ok(new) if new != tip => {
                    tip = new;
                    s.fetch_add(1, Relaxed);
                }
                Ok(_) => {}
                Err(_) => return s.store(u64::MAX, Relaxed),
            }
        });
        Ok(Self { client, hrp: p.hrp, sequence })
    }
}
impl Source for Remote {
    fn template(&self, addr: Address, extra: Vec<u8>) -> Result<Block, String> {
        let v = self.client.call("getblocktemplate", json!({ "address": addr.encode(self.hrp), "extra": hex::encode(&extra) })).map_err(|e| e.message)?;
        from_hex(&v["block"])
    }
    fn submit(&self, b: Block) -> Result<bool, String> {
        Ok(self.client.call("submitblock", json!({ "block": hex::encode(&b.encode()) })).map_err(|e| e.message)?["result"] == "aktif")
    }
    fn sequence(&self) -> u64 {
        self.sequence.load(Relaxed)
    }
    fn is_running(&self) -> bool {
        self.sequence() != u64::MAX
    }
}

/// Blok yang ditemukan sesi ini.
pub struct Found {
    pub header: BlockHeader,
    /// Subsidi ditambah biaya transaksi.
    pub reward: u64,
    /// `false` bila blok lain di tinggi yang sama lebih dulu sampai.
    pub active: bool,
}

/// Menambang sampai `blocks` blok aktif ditemukan, atau `stop` dinyalakan.
#[allow(clippy::too_many_arguments)]
pub fn run(
    p: &ChainParams,
    src: &dyn Source,
    reward: Address,
    blocks: Option<u32>,
    threads: usize,
    hashes: &AtomicU64,
    stop: &AtomicBool,
    on: &mut dyn FnMut(&Found),
) -> Result<(), String> {
    let mut found = 0;
    while blocks.is_none_or(|n| found < n) && !stop.load(Relaxed) {
        if !src.is_running() {
            return Err("node berhenti".into());
        }
        let tip = src.sequence();
        // Penanda acak: dua mesin dengan alamat sama tidak mengulang pencarian yang persis sama.
        let mut b = src.template(reward, random_u64().to_le_bytes().to_vec())?;
        let renew = AtomicBool::new(false);
        // Ganti templat setiap 30 detik (stempel waktu, transaksi baru) atau begitu ada blok baru.
        let solved = std::thread::scope(|s| {
            let (tx, rx) = std::sync::mpsc::channel::<()>();
            let renew = &renew;
            s.spawn(move || {
                let end = Instant::now() + Duration::from_secs(30);
                while rx.recv_timeout(Duration::from_millis(50)) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                    if Instant::now() > end || src.sequence() != tip || !src.is_running() || stop.load(Relaxed) {
                        return renew.store(true, Relaxed);
                    }
                }
            });
            let r = crate::mine(p.pow, &b.header, threads, renew, hashes);
            drop(tx);
            r
        });
        let Some(header) = solved else { continue };
        b.header = header;
        let reward = b.transactions[0].outputs.iter().map(|o| o.value).sum();
        let active = src.submit(b)?;
        found += u32::from(active);
        on(&Found { header, reward, active });
    }
    Ok(())
}
