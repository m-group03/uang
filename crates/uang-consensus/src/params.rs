//! Parameter per jaringan. Alasan tiap nilai ada di docs/TECHNICAL_SPEC.md.
//!
//! Sengaja belum ada parameter mainnet: mainnet baru boleh didefinisikan setelah
//! audit independen (Tahap 12).

use crate::pow::PowParams;
use uang_core::{Block, BlockHeader, Hash256, Transaction, COIN};
use uang_crypto::{Hrp, SigAlg};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Network {
    /// Jaringan pengembangan privat, dengan PoW dan difficulty sungguhan.
    Devnet,
    /// Khusus tes otomatis: PoW kecil dan difficulty tetap. Tidak aman.
    Regtest,
}

/// Masa berlaku algoritma tanda tangan. Inilah mekanisme migrasi kriptografi:
/// aktifkan algoritma baru, larang output baru untuk yang lama, baru nonaktifkan.
#[derive(Debug, Clone, Copy)]
pub struct AlgorithmRule {
    pub alg: SigAlg,
    pub active_from: u32,
    /// Mulai tinggi ini tidak boleh ada output baru yang dikunci dengan algoritma ini.
    pub no_new_outputs_from: Option<u32>,
    /// Mulai tinggi ini output yang tersisa tidak bisa dibelanjakan.
    pub disabled_from: Option<u32>,
}

impl AlgorithmRule {
    pub fn can_create(&self, height: u32) -> bool {
        self.can_spend(height) && self.no_new_outputs_from.is_none_or(|h| height < h)
    }
    pub fn can_spend(&self, height: u32) -> bool {
        height >= self.active_from && self.disabled_from.is_none_or(|h| height < h)
    }
}

#[derive(Debug, Clone)]
pub struct ChainParams {
    pub network: Network,
    pub name: &'static str,
    pub hrp: Hrp,
    pub genesis: Block,
    pub genesis_hash: Hash256,
    pub pow: PowParams,
    /// Target termudah yang diizinkan (format ringkas).
    pub pow_limit_bits: u32,
    /// Difficulty tidak pernah berubah (hanya Regtest).
    pub fixed_difficulty: bool,
    /// Jarak antar blok yang dituju, dalam detik.
    pub block_time: u64,
    /// Waktu paruh ASERT, dalam detik.
    pub asert_half_life: u64,
    pub initial_subsidy: u64,
    pub halving_interval: u32,
    pub coinbase_maturity: u32,
    pub max_block_size: usize,
    pub max_coinbase_extra: usize,
    pub median_time_span: usize,
    /// Batas stempel waktu di depan jam lokal, dalam detik.
    pub max_future_drift: u64,
    pub algorithms: Vec<AlgorithmRule>,
    /// Kebijakan lokal, BUKAN konsensus: reorganisasi yang lebih dalam dari ini
    /// ditahan dan butuh persetujuan operator node.
    pub park_depth: u32,
}

impl ChainParams {
    pub fn devnet() -> Self {
        Self::build(Network::Devnet, "devnet", Hrp("duang"), PowParams::STANDARD, 0x2000_ffff, false, DEVNET_GENESIS_NONCE)
    }
    pub fn regtest() -> Self {
        Self::build(Network::Regtest, "regtest", Hrp("ruang"), PowParams::TINY, 0x207f_ffff, true, 0)
    }
    pub fn by_name(name: &str) -> Option<Self> {
        match name {
            "devnet" => Some(Self::devnet()),
            "regtest" => Some(Self::regtest()),
            _ => None,
        }
    }
    pub fn algorithm(&self, version: u8) -> Option<&AlgorithmRule> {
        self.algorithms.iter().find(|r| r.alg.id() == version)
    }

    fn build(network: Network, name: &'static str, hrp: Hrp, pow: PowParams, limit: u32, fixed: bool, nonce: u64) -> Self {
        let genesis = genesis_block(name, limit, nonce);
        let rule = |alg| AlgorithmRule { alg, active_from: 0, no_new_outputs_from: None, disabled_from: None };
        Self {
            network,
            name,
            hrp,
            genesis_hash: genesis.hash(),
            genesis,
            pow,
            pow_limit_bits: limit,
            fixed_difficulty: fixed,
            block_time: 120,
            asert_half_life: 8 * 3600,
            initial_subsidy: 10 * COIN,
            halving_interval: 1_050_000,
            coinbase_maturity: 100,
            max_block_size: 2_000_000,
            max_coinbase_extra: 100,
            median_time_span: 11,
            max_future_drift: 600,
            algorithms: SigAlg::ALL.into_iter().map(rule).collect(),
            park_depth: 720,
        }
    }
}

/// Nonce genesis devnet yang memenuhi PoW; diperiksa oleh tes.
const DEVNET_GENESIS_NONCE: u64 = 27;
/// 2026-12-29 00:00:00 UTC.
const GENESIS_TIME: u64 = 1_798_502_400;

/// Genesis tidak punya output sama sekali: tidak ada premine yang mungkin tersembunyi.
fn genesis_block(name: &str, bits: u32, nonce: u64) -> Block {
    let coinbase = Transaction {
        version: 1,
        inputs: vec![],
        outputs: vec![],
        lock_height: 0,
        extra: format!("UANG {name} genesis 2026-12-29: fair launch, tanpa premine").into_bytes(),
        witnesses: vec![],
    };
    let mut b = Block {
        header: BlockHeader {
            version: 1,
            prev: Hash256::ZERO,
            tx_root: Hash256::ZERO,
            witness_root: Hash256::ZERO,
            timestamp: GENESIS_TIME,
            bits,
            height: 0,
            nonce,
        },
        transactions: vec![coinbase],
    };
    b.seal_roots();
    b
}
