//! Toko blok di atas [`RecordLog`], dibagi menjadi beberapa berkas agar blok lama bisa dipangkas.
//!
//! Log ini adalah sumber kebenaran: basis data UTXO selalu dapat dibangun ulang darinya.

use crate::database::{RecordLog, StorageError};
use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use uang_core::{Block, Decode, Encode, Hash256};

/// Isi log menurut urutan penerimaan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    Block(Box<Block>),
    /// Operator menyetujui cabang yang sebelumnya ditahan.
    ApproveBranch(Hash256),
}

/// Letak rekaman: nomor berkas, lalu posisi byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Pos {
    pub segment: u32,
    pub offset: u64,
}

const KIND_BLOCK: u8 = 0;
const KIND_APPROVE: u8 = 1;
/// Ukuran berkas sebelum pindah ke berkas berikutnya.
pub const SEGMENT_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug)]
pub struct BlockStore {
    dir: PathBuf,
    chain_id: Hash256,
    segment_bytes: u64,
    log: RecordLog,
    current: u32,
    /// Berkas lama yang terakhir dibaca.
    old: Option<(u32, RecordLog)>,
    positions: HashMap<Hash256, Pos>,
    /// Memegang kunci direktori selama toko terbuka.
    _lock: File,
}

fn segment_path(dir: &Path, n: u32) -> PathBuf {
    dir.join(format!("blocks-{n:05}.log"))
}
fn segments(dir: &Path) -> Result<Vec<u32>, StorageError> {
    let mut v = vec![];
    for e in std::fs::read_dir(dir)? {
        let name = e?.file_name();
        let n: Option<u32> = name.to_str().and_then(|s| s.strip_prefix("blocks-")?.strip_suffix(".log")?.parse().ok());
        v.extend(n);
    }
    v.sort_unstable();
    Ok(v)
}
fn decode(at: u64, raw: &[u8]) -> Result<Entry, StorageError> {
    let bad = StorageError::Corrupt(at);
    match raw.split_first() {
        Some((&KIND_BLOCK, b)) => Ok(Entry::Block(Box::new(Block::decode(b).map_err(|_| bad)?))),
        Some((&KIND_APPROVE, h)) => Ok(Entry::ApproveBranch(Hash256(h.try_into().map_err(|_| bad)?))),
        _ => Err(bad),
    }
}

impl BlockStore {
    /// Kunci direktori data. Harus dipanggil sebelum berkas apa pun di dalamnya disentuh.
    pub fn lock(dir: &Path) -> Result<File, StorageError> {
        std::fs::create_dir_all(dir)?;
        let f = std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(dir.join("LOCK"))?;
        f.try_lock().map_err(|e| match e {
            std::fs::TryLockError::WouldBlock => StorageError::Locked,
            std::fs::TryLockError::Error(e) => StorageError::Io(e),
        })?;
        Ok(f)
    }
    /// Buka toko. Entri mulai `from` diputar ulang menurut urutan aslinya; letak entri
    /// sebelumnya harus diberikan lewat [`BlockStore::remember`].
    pub fn open(
        lock: File,
        dir: &Path,
        chain_id: &Hash256,
        from: Pos,
        segment_bytes: u64,
        mut replay: impl FnMut(Pos, Entry) -> Result<(), StorageError>,
    ) -> Result<Self, StorageError> {
        // Tata letak Tahap 3 sampai 6 memakai satu berkas.
        let legacy = dir.join("blocks.log");
        if legacy.exists() && !segment_path(dir, 0).exists() {
            std::fs::rename(&legacy, segment_path(dir, 0))?;
        }
        let mut list = segments(dir)?;
        list.retain(|n| *n >= from.segment);
        if list.first().is_some_and(|n| *n != from.segment) || (list.is_empty() && from != Pos::default()) {
            return Err(StorageError::State("berkas blok hilang".into()));
        }
        if list.windows(2).any(|w| w[1] != w[0] + 1) {
            return Err(StorageError::State("berkas blok di tengah hilang".into()));
        }
        if list.is_empty() {
            list.push(0);
        }
        let mut positions = HashMap::new();
        let mut last = None;
        for (i, n) in list.iter().enumerate() {
            let start = if *n == from.segment { from.offset } else { 0 };
            let path = segment_path(dir, *n);
            let before = std::fs::metadata(&path).map_or(0, |m| m.len());
            let log = RecordLog::open_from(&path, chain_id, start, |offset, raw| {
                let (pos, entry) = (Pos { segment: *n, offset }, decode(offset, &raw)?);
                if let Entry::Block(b) = &entry {
                    positions.insert(b.hash(), pos);
                }
                replay(pos, entry)
            })?;
            // Hanya berkas terakhir yang boleh berakhir setengah jadi.
            if i + 1 < list.len() && log.end() < before {
                return Err(StorageError::Corrupt(log.end()));
            }
            last = Some((*n, log));
        }
        let (current, log) = last.expect("minimal satu berkas");
        Ok(Self { dir: dir.into(), chain_id: *chain_id, segment_bytes, log, current, old: None, positions, _lock: lock })
    }
    pub fn remember(&mut self, hash: Hash256, pos: Pos) {
        self.positions.insert(hash, pos);
    }
    fn append(&mut self, raw: &[u8]) -> Result<Pos, StorageError> {
        if self.log.end() >= self.segment_bytes {
            let n = self.current + 1;
            self.log = RecordLog::open(&segment_path(&self.dir, n), &self.chain_id, |at, _| Err(StorageError::Corrupt(at)))?;
            self.current = n;
        }
        Ok(Pos { segment: self.current, offset: self.log.append(raw)? })
    }
    /// Posisi tepat setelah rekaman terakhir.
    pub fn end(&self) -> Pos {
        Pos { segment: self.current, offset: self.log.end() }
    }
    pub fn put(&mut self, block: &Block) -> Result<Pos, StorageError> {
        let hash = block.hash();
        if let Some(p) = self.positions.get(&hash) {
            return Ok(*p);
        }
        let mut raw = vec![KIND_BLOCK];
        block.encode_to(&mut raw);
        let at = self.append(&raw)?;
        self.positions.insert(hash, at);
        Ok(at)
    }
    pub fn put_approval(&mut self, hash: &Hash256) -> Result<(), StorageError> {
        self.append(&[&[KIND_APPROVE], hash.0.as_slice()].concat()).map(|_| ())
    }
    pub fn get(&mut self, hash: &Hash256) -> Result<Option<Block>, StorageError> {
        let Some(&Pos { segment, offset }) = self.positions.get(hash) else { return Ok(None) };
        let raw = if segment == self.current {
            self.log.read(offset)?
        } else {
            if self.old.as_ref().is_none_or(|(n, _)| *n != segment) {
                self.old = None;
                let path = segment_path(&self.dir, segment);
                if !path.exists() {
                    return Err(StorageError::Pruned);
                }
                let end = std::fs::metadata(&path)?.len();
                self.old = Some((segment, RecordLog::open_from(&path, &self.chain_id, end, |_, _| Ok(()))?));
            }
            self.old.as_mut().expect("baru dibuka").1.read(offset)?
        };
        match decode(offset, &raw)? {
            Entry::Block(b) if b.hash() == *hash => Ok(Some(*b)),
            _ => Err(StorageError::Corrupt(offset)),
        }
    }
    /// Hapus berkas lama yang seluruh bloknya memenuhi `old`. Mengembalikan blok yang terhapus.
    pub fn prune(&mut self, old: impl Fn(&Hash256) -> bool) -> Result<Vec<Hash256>, StorageError> {
        let mut gone = vec![];
        for n in segments(&self.dir)?.into_iter().filter(|n| *n < self.current) {
            let inside: Vec<_> = self.positions.iter().filter(|(_, p)| p.segment == n).map(|(h, _)| *h).collect();
            // Berhenti di berkas pertama yang masih dibutuhkan, supaya sisa log tetap berurutan.
            if !inside.iter().all(&old) {
                break;
            }
            self.old = None;
            std::fs::remove_file(segment_path(&self.dir, n))?;
            gone.extend(inside);
        }
        Ok(gone)
    }
    /// Apakah log masih lengkap sejak genesis.
    pub fn is_complete(dir: &Path) -> Result<bool, StorageError> {
        Ok(dir.join("blocks.log").exists() || segments(dir)?.first().is_none_or(|n| *n == 0))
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
