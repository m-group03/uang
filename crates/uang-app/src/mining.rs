//! Penambangan di dalam aplikasi: satu sesi, dengan hashrate terukur dan pulih sendiri.

use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uang_consensus::ChainParams;
use uang_crypto::Address;
use uang_miner::session::{self, Remote};
use uang_rpc::Client;

/// Jarak ukur hashrate dan banyaknya titik di grafik (10 menit).
const SAMPLE: Duration = Duration::from_secs(5);
const SAMPLES: usize = 120;
/// Blok terakhir yang ditampilkan.
const SHOWN: usize = 15;

struct Session {
    stop: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<()>,
}
#[derive(Default)]
struct Log {
    address: String,
    threads: usize,
    /// Mengapa belum menambang; kosong bila sedang menambang.
    waiting: String,
    rates: VecDeque<f64>,
    blocks: VecDeque<Value>,
    found: u64,
    lost: u64,
    reward: u64,
}
pub struct Mining {
    params: ChainParams,
    node: PathBuf,
    session: Mutex<Option<Session>>,
    log: Arc<Mutex<Log>>,
    hashes: Arc<AtomicU64>,
}

pub fn max_threads() -> usize {
    std::thread::available_parallelism().map_or(1, std::num::NonZero::get)
}

impl Mining {
    pub fn new(params: ChainParams, node: PathBuf) -> Self {
        Self { params, node, session: Mutex::default(), log: Arc::default(), hashes: Arc::default() }
    }

    pub fn start(&self, to: Address, threads: usize) -> Result<(), String> {
        let mut now = self.session.lock().unwrap();
        if now.is_some() {
            return Err("penambangan sudah berjalan".into());
        }
        if !(1..=max_threads()).contains(&threads) {
            return Err(format!("jumlah thread harus 1 sampai {}", max_threads()));
        }
        {
            let mut l = self.log.lock().unwrap();
            *l = Log { address: to.encode(self.params.hrp), threads, waiting: "Menghubungi node".into(), ..Log::default() };
        }
        self.hashes.store(0, SeqCst);
        let stop = Arc::new(AtomicBool::new(false));
        let (p, node, log, hashes, s) = (self.params.clone(), self.node.clone(), self.log.clone(), self.hashes.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            std::thread::scope(|t| {
                t.spawn(|| measure(&log, &hashes, &s));
                while !s.load(SeqCst) {
                    if let Err(e) = attempt(&p, &node, to, threads, &log, &hashes, &s) {
                        log.lock().unwrap().waiting = e;
                        pause(&s, Duration::from_secs(2));
                    }
                }
            });
        });
        *now = Some(Session { stop, thread });
        Ok(())
    }
    /// Kembali setelah semua thread benar-benar berhenti.
    pub fn stop(&self) {
        let mut now = self.session.lock().unwrap();
        if let Some(s) = now.take() {
            s.stop.store(true, SeqCst);
            let _ = s.thread.join();
        }
    }

    pub fn status(&self) -> Value {
        let running = self.session.lock().unwrap().is_some();
        let l = self.log.lock().unwrap();
        json!({
            "running": running,
            "waiting": if running { l.waiting.as_str() } else { "" },
            "address": l.address,
            "threads": l.threads,
            "max_threads": max_threads(),
            "memory_mib": self.params.pow.memory_bytes() >> 20,
            "hashes": self.hashes.load(SeqCst),
            "rates": l.rates,
            "sample_seconds": SAMPLE.as_secs(),
            "found": l.found,
            "lost": l.lost,
            "reward": l.reward,
            "blocks": l.blocks,
        })
    }
}
impl Drop for Mining {
    fn drop(&mut self) {
        self.stop();
    }
}

fn pause(stop: &AtomicBool, d: Duration) {
    let end = Instant::now() + d;
    while !stop.load(SeqCst) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn measure(log: &Mutex<Log>, hashes: &AtomicU64, stop: &AtomicBool) {
    let (mut last, mut at) = (0, Instant::now());
    loop {
        pause(stop, SAMPLE);
        if stop.load(SeqCst) {
            return;
        }
        let n = hashes.load(SeqCst);
        let mut l = log.lock().unwrap();
        l.rates.push_back((n - last) as f64 / at.elapsed().as_secs_f64());
        if l.rates.len() > SAMPLES {
            l.rates.pop_front();
        }
        (last, at) = (n, Instant::now());
    }
}

fn attempt(p: &ChainParams, node: &std::path::Path, to: Address, threads: usize, log: &Mutex<Log>, hashes: &AtomicU64, stop: &AtomicBool) -> Result<(), String> {
    // Menambang sebelum tersinkron hanya menghasilkan blok yang pasti kalah.
    let c = Client::from_data_dir(node)?;
    if c.call("getnetwork", Value::Null).map_err(|e| e.message)?["syncing"] == true {
        return Err("Menunggu node selesai sinkronisasi".into());
    }
    let src = Remote::connect(p, node)?;
    log.lock().unwrap().waiting.clear();
    session::run(p, &src, to, None, threads, hashes, stop, &mut |b| {
        let mut l = log.lock().unwrap();
        if b.active {
            l.found += 1;
            l.reward += b.reward;
        } else {
            l.lost += 1;
        }
        l.blocks.push_front(json!({
            "height": b.header.height,
            "hash": b.header.hash().to_string(),
            "time": uang_network::unix_now(),
            "reward": b.reward,
            "active": b.active,
        }));
        l.blocks.truncate(SHOWN);
    })
}
