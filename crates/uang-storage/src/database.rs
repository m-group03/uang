//! Log rekaman append-only dengan checksum.
//!
//! Format berkas: magic 8 byte, 32 byte id rantai, lalu rekaman
//! `panjang u32 | checksum 16 byte | isi`. Setiap penambahan di-fsync.
//! Rekaman terakhir yang terpotong (listrik mati) dibuang saat dibuka;
//! kerusakan di tengah berkas dilaporkan sebagai kesalahan, tidak pernah disembunyikan.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use uang_crypto::{tagged_hash, Hash256};

const MAGIC: &[u8; 8] = b"UANGLOG1";
const FILE_HEADER: u64 = 40;
const RECORD_HEADER: u64 = 20;
/// Batas ukuran rekaman, agar panjang yang rusak tidak memicu alokasi raksasa.
const MAX_RECORD: u32 = 16 * 1024 * 1024;

#[derive(Debug)]
pub enum StorageError {
    Io(std::io::Error),
    /// Berkas bukan milik UANG atau milik jaringan lain.
    WrongFile,
    /// Data rusak pada posisi byte ini.
    Corrupt(u64),
    /// Proses lain sedang memakai direktori data.
    Locked,
    TooLarge,
    /// Basis data UTXO gagal atau tidak cocok dengan log blok; dapat dibangun ulang.
    State(String),
    /// Blok ini sudah dipangkas.
    Pruned,
}
impl std::fmt::Display for StorageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "kesalahan I/O: {e}"),
            Self::WrongFile => write!(f, "berkas data bukan milik jaringan ini"),
            Self::Corrupt(p) => write!(f, "berkas data rusak pada byte {p}"),
            Self::Locked => write!(f, "direktori data sedang dipakai proses lain"),
            Self::TooLarge => write!(f, "rekaman terlalu besar"),
            Self::State(m) => write!(f, "basis data UTXO: {m}. Jalankan ulang dengan --reindex"),
            Self::Pruned => write!(f, "blok lama sudah dipangkas di node ini"),
        }
    }
}
impl std::error::Error for StorageError {}
impl From<std::io::Error> for StorageError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

#[derive(Debug)]
pub struct RecordLog {
    file: File,
    end: u64,
}

fn checksum(payload: &[u8]) -> [u8; 16] {
    let h = tagged_hash("UANG/record/v1", &[payload]);
    h.0[..16].try_into().expect("16 dari 32 byte")
}

impl RecordLog {
    /// Buka atau buat log, lalu panggil `visit(offset, isi)` untuk setiap rekaman.
    pub fn open(
        path: &Path,
        chain_id: &Hash256,
        visit: impl FnMut(u64, Vec<u8>) -> Result<(), StorageError>,
    ) -> Result<Self, StorageError> {
        Self::open_from(path, chain_id, 0, visit)
    }
    /// Seperti [`RecordLog::open`], tetapi rekaman sebelum `from` tidak dibaca lagi.
    pub fn open_from(
        path: &Path,
        chain_id: &Hash256,
        from: u64,
        mut visit: impl FnMut(u64, Vec<u8>) -> Result<(), StorageError>,
    ) -> Result<Self, StorageError> {
        let mut file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)?;
        file.try_lock().map_err(|e| match e {
            std::fs::TryLockError::WouldBlock => StorageError::Locked,
            std::fs::TryLockError::Error(e) => StorageError::Io(e),
        })?;
        let len = file.metadata()?.len();
        if len < FILE_HEADER {
            // Kosong, atau crash ketika header pertama kali ditulis.
            let mut have = Vec::new();
            file.read_to_end(&mut have)?;
            let want = [MAGIC.as_slice(), &chain_id.0].concat();
            if !want.starts_with(&have) {
                return Err(StorageError::WrongFile);
            }
            file.set_len(0)?;
            file.seek(SeekFrom::Start(0))?;
            file.write_all(&want)?;
            file.sync_all()?;
            if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
                File::open(dir)?.sync_all()?;
            }
            if from > FILE_HEADER {
                return Err(StorageError::State("log blok lebih pendek dari catatan".into()));
            }
            return Ok(Self { file, end: FILE_HEADER });
        }
        let mut head = [0u8; FILE_HEADER as usize];
        file.read_exact(&mut head)?;
        if head[..8] != MAGIC[..] || head[8..] != chain_id.0[..] {
            return Err(StorageError::WrongFile);
        }
        let mut log = Self { file, end: from.max(FILE_HEADER) };
        if log.end > len {
            return Err(StorageError::State("log blok lebih pendek dari catatan".into()));
        }
        while log.end < len {
            let at = log.end;
            let left = len - at;
            let mut torn = left < RECORD_HEADER;
            if !torn {
                let (size, sum) = log.record_header(at)?;
                let total = RECORD_HEADER + u64::from(size);
                if total > left {
                    torn = true;
                } else if size > MAX_RECORD {
                    return Err(StorageError::Corrupt(at));
                } else {
                    let mut payload = vec![0; size as usize];
                    log.file.read_exact(&mut payload)?;
                    if checksum(&payload) == sum {
                        visit(at, payload)?;
                        log.end = at + total;
                    } else if total == left {
                        torn = true;
                    } else {
                        return Err(StorageError::Corrupt(at));
                    }
                }
            }
            if torn {
                log.file.set_len(at)?;
                log.file.sync_all()?;
                break;
            }
        }
        Ok(log)
    }

    /// Posisi rekaman berikutnya.
    pub fn end(&self) -> u64 {
        self.end
    }

    fn record_header(&mut self, at: u64) -> Result<(u32, [u8; 16]), StorageError> {
        let mut h = [0u8; RECORD_HEADER as usize];
        self.file.seek(SeekFrom::Start(at))?;
        self.file.read_exact(&mut h)?;
        let size = u32::from_le_bytes(h[..4].try_into().expect("4 byte"));
        Ok((size, h[4..].try_into().expect("16 byte")))
    }

    /// Tambahkan rekaman dan kembalikan posisinya. Setelah sukses, data sudah di disk.
    pub fn append(&mut self, payload: &[u8]) -> Result<u64, StorageError> {
        let size = u32::try_from(payload.len()).ok().filter(|s| *s <= MAX_RECORD).ok_or(StorageError::TooLarge)?;
        let mut rec = Vec::with_capacity(payload.len() + RECORD_HEADER as usize);
        rec.extend_from_slice(&size.to_le_bytes());
        rec.extend_from_slice(&checksum(payload));
        rec.extend_from_slice(payload);
        let at = self.end;
        self.file.seek(SeekFrom::Start(at))?;
        if let Err(e) = self.file.write_all(&rec).and_then(|()| self.file.sync_data()) {
            // Buang tulisan yang mungkin setengah jadi.
            let _ = self.file.set_len(at);
            return Err(e.into());
        }
        self.end += rec.len() as u64;
        Ok(at)
    }

    pub fn read(&mut self, at: u64) -> Result<Vec<u8>, StorageError> {
        let (size, sum) = self.record_header(at)?;
        if size > MAX_RECORD {
            return Err(StorageError::Corrupt(at));
        }
        let mut payload = vec![0; size as usize];
        self.file.read_exact(&mut payload)?;
        if checksum(&payload) != sum {
            return Err(StorageError::Corrupt(at));
        }
        Ok(payload)
    }
}
