//! Indeks pohon blok dan pemilihan cabang dengan kerja kumulatif terbesar.

use crate::{block::BlockHeader, u256::U256};
use std::collections::HashMap;
use uang_crypto::Hash256;

#[derive(Debug, Clone)]
pub struct IndexEntry {
    pub header: BlockHeader,
    /// Total kerja dari genesis sampai blok ini.
    pub chain_work: U256,
    /// Urutan diterima; pemenang bila kerja sama persis (yang pertama terlihat).
    pub sequence: u64,
    /// Blok ini atau leluhurnya terbukti melanggar konsensus.
    pub invalid: bool,
}

#[derive(Debug, Default)]
pub struct BlockIndex {
    entries: HashMap<Hash256, IndexEntry>,
    next_sequence: u64,
}

/// Rute dari ujung lama ke ujung baru.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    pub fork: Hash256,
    /// Blok yang dilepas, dari ujung lama ke bawah.
    pub disconnect: Vec<Hash256>,
    /// Blok yang dipasang, dari titik cabang ke atas.
    pub connect: Vec<Hash256>,
}

impl BlockIndex {
    pub fn get(&self, h: &Hash256) -> Option<&IndexEntry> {
        self.entries.get(h)
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    /// Masukkan header. Induk harus sudah ada, kecuali untuk entri pertama (genesis).
    /// Mengembalikan `false` bila induk tidak dikenal atau kerja meluap.
    pub fn insert(&mut self, hash: Hash256, header: BlockHeader) -> bool {
        let (base, invalid) = match self.entries.get(&header.prev) {
            Some(p) => (p.chain_work, p.invalid),
            None if self.entries.is_empty() => (U256::ZERO, false),
            None => return false,
        };
        let Some(chain_work) = base.checked_add(header.work()) else { return false };
        let sequence = self.next_sequence;
        self.next_sequence += 1;
        self.entries.insert(hash, IndexEntry { header, chain_work, sequence, invalid });
        true
    }
    /// Tandai blok dan seluruh keturunannya tidak sah.
    pub fn mark_invalid(&mut self, hash: &Hash256) {
        let mut stack = vec![*hash];
        while let Some(h) = stack.pop() {
            if let Some(e) = self.entries.get_mut(&h) {
                e.invalid = true;
            }
            stack.extend(self.entries.iter().filter(|(_, e)| e.header.prev == h && !e.invalid).map(|(k, _)| *k));
        }
    }
    /// Kandidat yang kerjanya melebihi `than`, dari yang terbaik.
    pub fn better_than(&self, than: U256) -> Vec<Hash256> {
        let mut v: Vec<_> =
            self.entries.iter().filter(|(_, e)| !e.invalid && e.chain_work > than).collect();
        v.sort_by(|a, b| b.1.chain_work.cmp(&a.1.chain_work).then(a.1.sequence.cmp(&b.1.sequence)));
        v.into_iter().map(|(h, _)| *h).collect()
    }
    pub fn route(&self, from: &Hash256, to: &Hash256) -> Option<Route> {
        let (mut a, mut b) = (*from, *to);
        let (mut disconnect, mut connect) = (vec![], vec![]);
        while a != b {
            let (ha, hb) = (self.get(&a)?.header, self.get(&b)?.header);
            if ha.height >= hb.height {
                disconnect.push(a);
                a = ha.prev;
            }
            if hb.height >= ha.height {
                connect.push(b);
                b = hb.prev;
            }
        }
        connect.reverse();
        Some(Route { fork: a, disconnect, connect })
    }
    /// Median waktu `span` blok terakhir, berakhir di `tip`.
    pub fn median_time_past(&self, tip: &Hash256, span: usize) -> Option<u64> {
        let mut times = Vec::with_capacity(span);
        let mut h = *tip;
        while times.len() < span {
            let Some(e) = self.get(&h) else { break };
            times.push(e.header.timestamp);
            h = e.header.prev;
        }
        median(times)
    }
}

/// Median atas (elemen ke-n/2 setelah diurutkan).
pub fn median(mut times: Vec<u64>) -> Option<u64> {
    times.sort_unstable();
    times.get(times.len() / 2).copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn add(ix: &mut BlockIndex, prev: Hash256, height: u32, salt: u64) -> Hash256 {
        let h = BlockHeader {
            version: 1, prev, tx_root: Hash256::ZERO, witness_root: Hash256::ZERO,
            timestamp: u64::from(height) * 10, bits: 0x207f_ffff, height, nonce: salt,
        };
        assert!(ix.insert(h.hash(), h));
        h.hash()
    }
    #[test]
    fn rute_dan_cabang() {
        let mut ix = BlockIndex::default();
        let g = add(&mut ix, Hash256::ZERO, 0, 0);
        let a1 = add(&mut ix, g, 1, 1);
        let a2 = add(&mut ix, a1, 2, 1);
        let b1 = add(&mut ix, g, 1, 2);
        let b2 = add(&mut ix, b1, 2, 2);
        let b3 = add(&mut ix, b2, 3, 2);
        let r = ix.route(&a2, &b3).unwrap();
        assert_eq!(r, Route { fork: g, disconnect: vec![a2, a1], connect: vec![b1, b2, b3] });
        let work = ix.get(&a2).unwrap().chain_work;
        assert_eq!(ix.better_than(work), vec![b3]);
        ix.mark_invalid(&b1);
        assert!(ix.get(&b3).unwrap().invalid);
        assert!(ix.better_than(work).is_empty());
        assert_eq!(ix.median_time_past(&a2, 11), Some(10));
        assert!(!ix.insert(Hash256([1; 32]), BlockHeader { prev: Hash256([9; 32]), ..ix.get(&g).unwrap().header }));
    }
}
