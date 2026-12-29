//! Pohon Merkle dengan pemisahan domain daun/simpul.
//!
//! Simpul ganjil dinaikkan apa adanya, bukan diduplikasi seperti Bitcoin, sehingga
//! kelemahan CVE-2012-2459 (dua daftar transaksi dengan akar sama) tidak ada.

use uang_crypto::{tagged_hash, Hash256};

fn leaf(h: &Hash256) -> Hash256 {
    tagged_hash("UANG/merkle-leaf/v1", &[&h.0])
}
fn node(l: &Hash256, r: &Hash256) -> Hash256 {
    tagged_hash("UANG/merkle-node/v1", &[&l.0, &r.0])
}
fn parents(level: &[Hash256]) -> Vec<Hash256> {
    level.chunks(2).map(|p| if p.len() == 2 { node(&p[0], &p[1]) } else { p[0] }).collect()
}

pub fn merkle_root(items: &[Hash256]) -> Hash256 {
    let mut level: Vec<_> = items.iter().map(leaf).collect();
    if level.is_empty() {
        return Hash256::ZERO;
    }
    while level.len() > 1 {
        level = parents(&level);
    }
    level[0]
}

/// Satu langkah bukti: hash saudara dan apakah saudara berada di kiri.
pub type ProofStep = (bool, Hash256);

/// Bukti bahwa item ke-`index` termasuk dalam akar; dipakai node ringan.
pub fn merkle_proof(items: &[Hash256], mut index: usize) -> Option<Vec<ProofStep>> {
    if index >= items.len() {
        return None;
    }
    let mut level: Vec<_> = items.iter().map(leaf).collect();
    let mut proof = Vec::new();
    while level.len() > 1 {
        if let Some(h) = level.get(index ^ 1) {
            proof.push((index & 1 == 1, *h));
        }
        level = parents(&level);
        index /= 2;
    }
    Some(proof)
}

pub fn verify_proof(item: &Hash256, proof: &[ProofStep], root: &Hash256) -> bool {
    let h = proof.iter().fold(leaf(item), |acc, (left, sib)| {
        if *left { node(sib, &acc) } else { node(&acc, sib) }
    });
    h == *root
}

#[cfg(test)]
mod tests {
    use super::*;
    fn items(n: u8) -> Vec<Hash256> {
        (0..n).map(|i| Hash256([i; 32])).collect()
    }

    #[test]
    fn bukti_untuk_semua_ukuran() {
        for n in 1..=17 {
            let it = items(n);
            let root = merkle_root(&it);
            for i in 0..it.len() {
                let p = merkle_proof(&it, i).unwrap();
                assert!(verify_proof(&it[i], &p, &root));
                assert!(!verify_proof(&Hash256([99; 32]), &p, &root));
            }
            assert!(merkle_proof(&it, it.len()).is_none());
        }
    }

    #[test]
    fn duplikasi_daun_mengubah_akar() {
        let a = items(3);
        let mut b = a.clone();
        b.push(a[2]);
        assert_ne!(merkle_root(&a), merkle_root(&b));
    }
}
