//! Catatan waktu kejadian rantai di node ini, untuk mengukur propagasi blok dan reorganisasi.
//!
//! Hanya berisi data yang memang publik. Tidak ada alamat peer atau transaksi.

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use uang_core::Hash256;

/// Kejadian yang disimpan di memori; sekitar dua minggu blok.
const KEEP: usize = 12_000;
/// Berkas dipangkas menjadi `KEEP` baris terakhir setelah mencapai jumlah ini.
const ROTATE: usize = 4 * KEEP;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    /// Blok menjadi ujung rantai. `depth` = blok lama yang ditinggalkan.
    Tip { depth: u32 },
    /// Blok sah yang kalah; tidak masuk rantai utama saat diterima.
    Side,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Event {
    /// Milidetik sejak epoch Unix menurut jam node ini, setelah blok selesai divalidasi.
    pub ms: u64,
    pub kind: EventKind,
    pub height: u32,
    pub hash: Hash256,
    /// Diserahkan penambang lokal, bukan diterima dari peer.
    pub local: bool,
}
impl Event {
    fn to_line(self) -> String {
        let (kind, depth) = match self.kind {
            EventKind::Tip { depth } => ("ujung", depth),
            EventKind::Side => ("cabang", 0),
        };
        format!("{},{kind},{},{},{depth},{}\n", self.ms, self.height, self.hash, u8::from(self.local))
    }
    fn from_line(s: &str) -> Option<Self> {
        let v: Vec<_> = s.split(',').collect();
        let [ms, kind, height, hash, depth, local] = v[..] else { return None };
        let depth = depth.parse().ok()?;
        Some(Self {
            ms: ms.parse().ok()?,
            kind: match kind {
                "ujung" => EventKind::Tip { depth },
                "cabang" => EventKind::Side,
                _ => return None,
            },
            height: height.parse().ok()?,
            hash: Hash256::from_hex(hash)?,
            local: local == "1",
        })
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

#[derive(Default)]
pub(crate) struct EventLog {
    recent: VecDeque<Event>,
    file: Option<(PathBuf, File)>,
    lines: usize,
}
impl EventLog {
    pub(crate) fn open(path: Option<&PathBuf>) -> io::Result<Self> {
        let mut log = Self::default();
        if let Some(p) = path {
            if p.exists() {
                // Baris yang terpotong saat mati mendadak dilewati.
                for l in BufReader::new(File::open(p)?).lines() {
                    log.lines += 1;
                    log.remember(l.ok().and_then(|l| Event::from_line(&l)));
                }
            }
            let mut f = OpenOptions::new().create(true).append(true).open(p)?;
            f.write_all(b"\n")?;
            log.file = Some((p.clone(), f));
        }
        Ok(log)
    }
    fn remember(&mut self, e: Option<Event>) {
        self.recent.extend(e);
        if self.recent.len() > KEEP {
            self.recent.pop_front();
        }
    }
    /// Kegagalan menulis catatan ini tidak boleh mengganggu node.
    pub(crate) fn push(&mut self, e: Event) {
        self.remember(Some(e));
        self.lines += 1;
        if self.lines > ROTATE {
            let _ = self.rotate();
        } else if let Some((_, f)) = &mut self.file {
            let _ = f.write_all(e.to_line().as_bytes());
        }
    }
    fn rotate(&mut self) -> io::Result<()> {
        self.lines = self.recent.len();
        let Some((path, f)) = &mut self.file else { return Ok(()) };
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, self.recent.iter().map(|e| e.to_line()).collect::<String>())?;
        std::fs::rename(&tmp, &*path)?;
        *f = OpenOptions::new().append(true).open(path)?;
        Ok(())
    }
    /// Kejadian setelah `since`, dari yang terlama.
    pub(crate) fn since(&self, since: u64, max: usize) -> Vec<Event> {
        self.recent.iter().filter(|e| e.ms > since).take(max).copied().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bertahan_setelah_dibuka_ulang_dan_dipangkas() {
        let p = std::env::temp_dir().join(format!("uang-kejadian-{}.csv", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let e = |i: u32| Event { ms: u64::from(i), kind: if i.is_multiple_of(3) { EventKind::Side } else { EventKind::Tip { depth: i % 5 } }, height: i, hash: Hash256([i as u8; 32]), local: i.is_multiple_of(2) };
        let mut l = EventLog::open(Some(&p)).unwrap();
        for i in 1..=(ROTATE as u32 + 10) {
            l.push(e(i));
        }
        drop(l);
        OpenOptions::new().append(true).open(&p).unwrap().write_all(b"123,ujung,4").unwrap();
        let mut l = EventLog::open(Some(&p)).unwrap();
        l.push(e(ROTATE as u32 + 11));
        drop(l);
        let l = EventLog::open(Some(&p)).unwrap();
        assert!(l.lines < KEEP + 20);
        let last = l.since(ROTATE as u64 + 8, 99);
        assert_eq!(last, [9, 10, 11].map(|i| e(ROTATE as u32 + i)));
        std::fs::remove_file(&p).unwrap();
    }
}
