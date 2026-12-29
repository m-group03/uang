//! Himpunan UTXO di memori, dengan data pembatalan untuk reorganisasi.

use std::collections::HashMap;
use uang_consensus::{Coin, UtxoView};
use uang_core::{Block, OutPoint};

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct UtxoSet {
    coins: HashMap<OutPoint, Coin>,
}

/// Koin yang dibelanjakan sebuah blok, menurut urutan pembelanjaan.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BlockUndo(Vec<(OutPoint, Coin)>);

impl UtxoView for UtxoSet {
    fn coin(&self, o: &OutPoint) -> Option<Coin> {
        self.coins.get(o).copied()
    }
}

impl UtxoSet {
    pub fn len(&self) -> usize {
        self.coins.len()
    }
    pub fn is_empty(&self) -> bool {
        self.coins.is_empty()
    }
    pub fn iter(&self) -> impl Iterator<Item = (&OutPoint, &Coin)> {
        self.coins.iter()
    }
    /// Suplai beredar menurut UTXO, bukan menurut rumus.
    pub fn total_value(&self) -> u128 {
        self.coins.values().map(|c| u128::from(c.output.value)).sum()
    }
    /// Terapkan blok yang sudah lolos `check_block_connects`.
    pub fn apply(&mut self, block: &Block) -> BlockUndo {
        let mut undo = Vec::new();
        for tx in &block.transactions {
            for i in &tx.inputs {
                let c = self.coins.remove(&i.prev).expect("input sudah divalidasi");
                undo.push((i.prev, c));
            }
            let txid = tx.txid();
            for (n, o) in tx.outputs.iter().enumerate() {
                let coin = Coin { output: *o, height: block.header.height, coinbase: tx.is_coinbase() };
                let old = self.coins.insert(OutPoint { txid, index: n as u32 }, coin);
                assert!(old.is_none(), "txid seharusnya unik");
            }
        }
        BlockUndo(undo)
    }
    /// Kebalikan persis dari [`UtxoSet::apply`].
    pub fn revert(&mut self, block: &Block, undo: BlockUndo) {
        let mut undo = undo.0;
        for tx in block.transactions.iter().rev() {
            let txid = tx.txid();
            for n in 0..tx.outputs.len() {
                self.coins.remove(&OutPoint { txid, index: n as u32 }).expect("output blok ini ada");
            }
            for i in tx.inputs.iter().rev() {
                let (o, c) = undo.pop().expect("undo lengkap");
                assert_eq!(o, i.prev);
                self.coins.insert(o, c);
            }
        }
    }
}
