//! Alat bantu tes: jaringan regtest dengan dompet sederhana.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use uang_consensus::ChainParams;
use uang_core::{Block, Hash256, OutPoint, Transaction, TxIn, TxOut};
use uang_crypto::{KeyPair, MasterSeed, SigAlg};
use uang_node::{chain_manager::Accepted, Node};

/// Direktori sementara yang dihapus otomatis.
pub struct TempDir(pub PathBuf);
impl TempDir {
    pub fn new() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let d = std::env::temp_dir().join(format!("uang-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        Self(d)
    }
}
impl Default for TempDir {
    fn default() -> Self {
        Self::new()
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn key(n: u32) -> KeyPair {
    MasterSeed::from_bytes([42; 32]).derive(SigAlg::MlDsa65, 0, n)
}

/// Regtest dengan kematangan coinbase pendek agar tes cepat.
pub fn params() -> ChainParams {
    let mut p = ChainParams::regtest();
    p.coinbase_maturity = 3;
    p.park_depth = 20;
    p
}

/// Cari nonce yang memenuhi target; akar Merkle dihitung ulang dulu.
pub fn solve(p: &ChainParams, mut b: Block) -> Block {
    b.seal_roots();
    solve_header(p, b)
}
/// Seperti [`solve`], tetapi membiarkan akar Merkle apa adanya.
pub fn solve_header(p: &ChainParams, mut b: Block) -> Block {
    let (stop, n) = (AtomicBool::new(false), AtomicU64::new(0));
    b.header = uang_miner::mine(p.pow, &b.header, 1, &stop, &n).expect("tidak dihentikan");
    b
}

pub struct Net {
    pub node: Node,
    pub dir: TempDir,
    pub now: u64,
}

impl Default for Net {
    fn default() -> Self {
        Self::new()
    }
}

impl Net {
    pub fn new() -> Self {
        Self::with(params())
    }
    pub fn with(p: ChainParams) -> Self {
        let now = p.genesis.header.timestamp + 1000;
        let dir = TempDir::new();
        Self { node: Node::open(p, &dir.0).unwrap(), dir, now }
    }
    pub fn params(&self) -> ChainParams {
        self.node.chain.params().clone()
    }
    /// Templat dengan penanda agar cabang berbeda menghasilkan blok berbeda.
    pub fn template(&mut self, to: &KeyPair, tag: &str) -> Block {
        self.now += 120;
        self.node.block_template(to.address(), tag.as_bytes().to_vec(), self.now)
    }
    pub fn mine(&mut self, to: &KeyPair, tag: &str) -> Block {
        let t = self.template(to, tag);
        let b = solve(self.node.chain.params(), t);
        let r = self.node.submit_block(b.clone(), self.now).unwrap();
        assert!(matches!(r, Accepted::Active { .. }), "{r:?}");
        b
    }
    pub fn mine_many(&mut self, to: &KeyPair, tag: &str, n: usize) -> Vec<Block> {
        (0..n).map(|_| self.mine(to, tag)).collect()
    }
    /// UTXO, tinggi, dan ujung; dua node yang sepakat harus punya nilai yang sama.
    pub fn assert_supply(&self) {
        let (actual, cap) = self.node.chain.audit().unwrap();
        assert!(actual <= u128::from(cap), "{actual} > {cap}");
    }
}

pub fn coinbase_out(b: &Block) -> (OutPoint, TxOut) {
    let cb = &b.transactions[0];
    (OutPoint { txid: cb.txid(), index: 0 }, cb.outputs[0])
}

/// Bangun dan tanda tangani transaksi untuk `chain_id`.
pub fn pay(chain_id: &Hash256, from: &[(OutPoint, TxOut)], key: &KeyPair, to: &[(u64, &KeyPair)]) -> Transaction {
    let mut tx = unsigned(from, to);
    let spent: Vec<_> = from.iter().map(|f| f.1).collect();
    tx.sign(chain_id, &spent, &vec![key; from.len()]).unwrap();
    tx
}
pub fn unsigned(from: &[(OutPoint, TxOut)], to: &[(u64, &KeyPair)]) -> Transaction {
    Transaction {
        version: 1,
        inputs: from.iter().map(|f| TxIn { prev: f.0 }).collect(),
        outputs: to.iter().map(|(v, k)| TxOut { value: *v, lock: k.address() }).collect(),
        lock_height: 0,
        extra: vec![],
        witnesses: vec![],
    }
}
