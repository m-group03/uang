//! Keadaan satu sambungan: antrean kirim, reputasi, batas laju, dan inventaris.

use crate::protocol::{Hello, Message};
use crate::sync::PeerSync;
use std::collections::{HashSet, VecDeque};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};
use uang_core::{Encode, Hash256};

/// Nilai pelanggaran yang memutus dan memblokir peer.
pub const BAN_SCORE: u32 = 100;
/// Balasan menunggu bila antrean melebihi ini, sehingga peer lambat menahan dirinya sendiri.
const REPLY_LIMIT: usize = 4 * 1024 * 1024;
/// Siaran dibuang bila antrean melebihi ini.
const BROADCAST_LIMIT: usize = 6 * 1024 * 1024;
const MAX_KNOWN: usize = 20_000;

/// Ember token: `rate` per detik dengan simpanan sampai `burst`.
#[derive(Debug)]
pub struct TokenBucket {
    tokens: f64,
    rate: f64,
    burst: f64,
    last: Instant,
}
impl TokenBucket {
    pub fn new(rate: f64, burst: f64) -> Self {
        Self { tokens: burst, rate, burst, last: Instant::now() }
    }
    pub fn take(&mut self, n: f64) -> bool {
        let now = Instant::now();
        self.tokens = (self.tokens + now.duration_since(self.last).as_secs_f64() * self.rate).min(self.burst);
        self.last = now;
        let ok = self.tokens >= n;
        if ok {
            self.tokens -= n;
        }
        ok
    }
}

#[derive(Default)]
struct Queue {
    items: VecDeque<Vec<u8>>,
    bytes: usize,
    closed: bool,
}

pub struct Peer {
    pub id: u64,
    pub addr: SocketAddr,
    pub inbound: bool,
    /// Ditambahkan manual oleh operator; tidak pernah diblokir atau dirotasi.
    pub manual: bool,
    pub hello: Hello,
    pub since: Instant,
    stream: TcpStream,
    queue: Mutex<Queue>,
    wake: Condvar,
    score: AtomicU32,
    pub height: AtomicU32,
    pub bytes_in: AtomicU64,
    pub bytes_out: AtomicU64,
    /// Latensi terakhir dalam mikrodetik; 0 bila belum diukur.
    pub latency_us: AtomicU64,
    /// Ping terakhir: angka, waktu kirim, dan apakah masih menunggu balasan.
    pub(crate) ping: Mutex<Option<(u64, Instant, bool)>>,
    pub(crate) sync: Mutex<PeerSync>,
    known: Mutex<HashSet<Hash256>>,
    pub(crate) tx_out: Mutex<Vec<Hash256>>,
    pub(crate) addr_bucket: Mutex<TokenBucket>,
    pub(crate) sent_addrs: AtomicBool,
}

impl Peer {
    pub(crate) fn new(id: u64, addr: SocketAddr, inbound: bool, manual: bool, hello: Hello, stream: TcpStream) -> Self {
        Self {
            id,
            addr,
            inbound,
            manual,
            height: AtomicU32::new(hello.height),
            hello,
            since: Instant::now(),
            stream,
            queue: Mutex::default(),
            wake: Condvar::new(),
            score: AtomicU32::new(0),
            bytes_in: AtomicU64::new(0),
            bytes_out: AtomicU64::new(0),
            latency_us: AtomicU64::new(0),
            ping: Mutex::new(None),
            sync: Mutex::default(),
            known: Mutex::default(),
            tx_out: Mutex::default(),
            // Cukup untuk satu balasan GetAddr, lalu satu alamat per 10 detik.
            addr_bucket: Mutex::new(TokenBucket::new(0.1, 260.0)),
            sent_addrs: AtomicBool::new(false),
        }
    }

    /// Kirim balasan; menunggu bila peer lambat membaca.
    pub fn reply(&self, m: &Message) {
        self.push(m.encode(), REPLY_LIMIT, true);
    }
    /// Kirim siaran; dibuang bila antrean penuh. Peer akan mengejar lewat sinkronisasi berkala.
    pub fn broadcast(&self, m: &Message) {
        self.push(m.encode(), BROADCAST_LIMIT, false);
    }
    fn push(&self, raw: Vec<u8>, limit: usize, wait: bool) {
        let mut q = self.queue.lock().unwrap();
        while q.bytes > limit && !q.closed {
            if !wait {
                return;
            }
            q = self.wake.wait_timeout(q, Duration::from_millis(200)).unwrap().0;
        }
        if !q.closed {
            q.bytes += raw.len();
            q.items.push_back(raw);
            self.wake.notify_all();
        }
    }
    /// Pesan berikutnya untuk thread penulis; `None` setelah ditutup.
    pub(crate) fn next_outgoing(&self) -> Option<Vec<u8>> {
        let mut q = self.queue.lock().unwrap();
        loop {
            if q.closed {
                return None;
            }
            if let Some(m) = q.items.pop_front() {
                q.bytes -= m.len();
                self.wake.notify_all();
                return Some(m);
            }
            q = self.wake.wait(q).unwrap();
        }
    }

    pub fn close(&self) {
        self.queue.lock().unwrap().closed = true;
        self.wake.notify_all();
        let _ = self.stream.shutdown(Shutdown::Both);
    }
    pub fn is_closed(&self) -> bool {
        self.queue.lock().unwrap().closed
    }

    /// Tambah nilai pelanggaran; `true` tepat sekali, ketika batas blokir terlewati.
    pub(crate) fn add_score(&self, points: u32) -> bool {
        let old = self.score.fetch_add(points, Relaxed);
        old < BAN_SCORE && old.saturating_add(points) >= BAN_SCORE
    }
    pub fn score(&self) -> u32 {
        self.score.load(Relaxed)
    }

    /// Tandai bahwa peer sudah punya objek ini. `true` bila sebelumnya belum tercatat.
    pub(crate) fn mark_known(&self, h: Hash256) -> bool {
        let mut k = self.known.lock().unwrap();
        if k.len() >= MAX_KNOWN {
            k.clear();
        }
        k.insert(h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ember_token() {
        let mut b = TokenBucket::new(1000.0, 5.0);
        assert!((0..5).all(|_| b.take(1.0)));
        assert!(!b.take(5.0));
        std::thread::sleep(Duration::from_millis(20));
        assert!(b.take(5.0));
    }
}
