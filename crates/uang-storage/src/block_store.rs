//! Toko blok di atas [`RecordLog`]. Blok dibaca kembali dari disk saat dibutuhkan.

use crate::database::{RecordLog, StorageError};
use std::collections::HashMap;
use std::path::Path;
use uang_core::{Block, Decode, Encode, Hash256};

/// Isi log menurut urutan penerimaan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    Block(Box<Block>),
    /// Operator menyetujui cabang yang sebelumnya ditahan.
    ApproveBranch(Hash256),
}

const KIND_BLOCK: u8 = 0;
const KIND_APPROVE: u8 = 1;

#[derive(Debug)]
pub struct BlockStore {
    log: RecordLog,
    offsets: HashMap<Hash256, u64>,
}

impl BlockStore {
    /// Buka toko dan putar ulang setiap entri menurut urutan aslinya.
    pub fn open(
        dir: &Path,
        chain_id: &Hash256,
        mut replay: impl FnMut(Entry) -> Result<(), StorageError>,
    ) -> Result<Self, StorageError> {
        std::fs::create_dir_all(dir)?;
        let mut offsets = HashMap::new();
        let log = RecordLog::open(&dir.join("blocks.log"), chain_id, |at, raw| {
            let bad = StorageError::Corrupt(at);
            let entry = match raw.split_first() {
                Some((&KIND_BLOCK, b)) => Entry::Block(Box::new(Block::decode(b).map_err(|_| bad)?)),
                Some((&KIND_APPROVE, h)) => {
                    Entry::ApproveBranch(Hash256(h.try_into().map_err(|_| bad)?))
                }
                _ => return Err(bad),
            };
            if let Entry::Block(b) = &entry {
                offsets.insert(b.hash(), at);
            }
            replay(entry)
        })?;
        Ok(Self { log, offsets })
    }
    pub fn put(&mut self, block: &Block) -> Result<(), StorageError> {
        let hash = block.hash();
        if !self.offsets.contains_key(&hash) {
            let mut raw = vec![KIND_BLOCK];
            block.encode_to(&mut raw);
            let at = self.log.append(&raw)?;
            self.offsets.insert(hash, at);
        }
        Ok(())
    }
    pub fn put_approval(&mut self, hash: &Hash256) -> Result<(), StorageError> {
        self.log.append(&[&[KIND_APPROVE], hash.0.as_slice()].concat()).map(|_| ())
    }
    pub fn get(&mut self, hash: &Hash256) -> Result<Option<Block>, StorageError> {
        let Some(&at) = self.offsets.get(hash) else { return Ok(None) };
        let raw = self.log.read(at)?;
        Block::decode(&raw[1..]).map(Some).map_err(|_| StorageError::Corrupt(at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("uang-store-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    fn read_all(p: &Path, id: &Hash256) -> Result<Vec<Vec<u8>>, StorageError> {
        let mut v = vec![];
        RecordLog::open(p, id, |_, r| { v.push(r); Ok(()) })?;
        Ok(v)
    }

    #[test]
    fn ekor_terpotong_dipulihkan_di_setiap_posisi() {
        let d = tmp("torn");
        let (p, id) = (d.join("x.log"), Hash256([3; 32]));
        let mut log = RecordLog::open(&p, &id, |_, _| Ok(())).unwrap();
        log.append(b"satu").unwrap();
        let keep = std::fs::metadata(&p).unwrap().len();
        log.append(b"dua dua").unwrap();
        drop(log);
        let full = std::fs::read(&p).unwrap();
        for cut in keep..full.len() as u64 {
            std::fs::write(&p, &full[..cut as usize]).unwrap();
            assert_eq!(read_all(&p, &id).unwrap(), vec![b"satu".to_vec()], "potong di {cut}");
            assert_eq!(std::fs::metadata(&p).unwrap().len(), keep);
        }
        // Setelah pemulihan, log dapat ditulisi lagi.
        let mut log = RecordLog::open(&p, &id, |_, _| Ok(())).unwrap();
        log.append(b"tiga").unwrap();
        drop(log);
        assert_eq!(read_all(&p, &id).unwrap(), vec![b"satu".to_vec(), b"tiga".to_vec()]);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn kerusakan_di_tengah_dilaporkan() {
        let d = tmp("corrupt");
        let (p, id) = (d.join("x.log"), Hash256([3; 32]));
        let mut log = RecordLog::open(&p, &id, |_, _| Ok(())).unwrap();
        log.append(b"satu").unwrap();
        log.append(b"dua").unwrap();
        assert!(matches!(RecordLog::open(&p, &id, |_, _| Ok(())), Err(StorageError::Locked)));
        drop(log);
        assert!(matches!(read_all(&p, &Hash256([4; 32])), Err(StorageError::WrongFile)));
        let mut b = std::fs::read(&p).unwrap();
        b[62] ^= 1;
        std::fs::File::create(&p).unwrap().write_all(&b).unwrap();
        assert!(matches!(read_all(&p, &id), Err(StorageError::Corrupt(40))));
        std::fs::remove_dir_all(d).unwrap();
    }
}
