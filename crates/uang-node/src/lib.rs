//! Inti node UANG sebagai pustaka: chain manager, mempool, dan templat blok.
//! Daemon jaringan dibangun di atas ini pada Tahap 5 dan 7.

pub mod chain_manager;
pub mod mempool;

use chain_manager::{Accepted, ChainError, ChainManager, Options};
use mempool::{Mempool, MempoolError};
use std::path::Path;
use uang_consensus::{subsidy::block_subsidy, ChainParams};
use uang_core::{block::BLOCK_VERSION, transaction::TX_VERSION, Block, BlockHeader, Encode, Hash256, Lock, Transaction, TxOut};

pub struct Node {
    pub chain: ChainManager,
    pub mempool: Mempool,
}

impl Node {
    pub fn open(params: ChainParams, dir: &Path) -> Result<Self, ChainError> {
        Self::open_with(params, dir, Options::default())
    }
    pub fn open_with(params: ChainParams, dir: &Path, options: Options) -> Result<Self, ChainError> {
        Ok(Self { chain: ChainManager::open_with(params, dir, options)?, mempool: Mempool::default() })
    }

    /// Terima blok, lalu selaraskan mempool dengan rantai aktif yang baru.
    pub fn submit_block(&mut self, block: Block, now: u64) -> Result<Accepted, ChainError> {
        let res = self.chain.accept_block(block, now)?;
        self.sync_mempool(&res);
        Ok(res)
    }
    /// Setujui cabang yang ditahan kebijakan reorganisasi.
    pub fn approve_branch(&mut self, hash: &Hash256) -> Result<Accepted, ChainError> {
        let res = self.chain.approve_branch(hash)?;
        self.sync_mempool(&res);
        Ok(res)
    }
    fn sync_mempool(&mut self, res: &Accepted) {
        if let Accepted::Active { returned, .. } = res {
            self.mempool.rebuild(&self.chain, returned);
        }
    }
    pub fn submit_transaction(&mut self, tx: Transaction) -> Result<Hash256, MempoolError> {
        self.mempool.add(&self.chain, tx)
    }

    /// Blok siap ditambang yang membayar subsidi dan biaya ke `payout`.
    pub fn block_template(&self, payout: Lock, extra: Vec<u8>, now: u64) -> Block {
        let p = self.chain.params();
        let (tip_hash, tip) = self.chain.tip();
        let height = tip.height + 1;
        let mut coinbase = Transaction {
            version: TX_VERSION,
            inputs: vec![],
            outputs: vec![TxOut { value: 1, lock: payout }],
            lock_height: height,
            extra,
            witnesses: vec![],
        };
        let used = uang_core::block::HEADER_SIZE + 4 + coinbase.encode().len();
        let (txs, fees) = self.mempool.select(p.max_block_size - used);
        let value = block_subsidy(p, height) + fees;
        if value == 0 {
            coinbase.outputs.clear();
        } else {
            coinbase.outputs[0].value = value;
        }
        let mut b = Block {
            header: BlockHeader {
                version: BLOCK_VERSION,
                prev: tip_hash,
                tx_root: Hash256::ZERO,
                witness_root: Hash256::ZERO,
                timestamp: now.max(self.chain.median_time_past() + 1),
                bits: self.chain.next_bits(),
                height,
                nonce: 0,
            },
            transactions: std::iter::once(coinbase).chain(txs).collect(),
        };
        b.seal_roots();
        b
    }
}
