//! Penambang CPU multi-thread. Tidak membutuhkan pool.

pub mod session;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use uang_consensus::{pow::PowParams, PowHasher};
use uang_core::BlockHeader;

/// Cari nonce yang memenuhi `header.bits`. Mengembalikan `None` bila `stop` dinyalakan.
/// `hashes` terus bertambah dan dapat dibaca thread lain untuk menghitung hashrate.
pub fn mine(
    pow: PowParams,
    header: &BlockHeader,
    threads: usize,
    stop: &AtomicBool,
    hashes: &AtomicU64,
) -> Option<BlockHeader> {
    let threads = threads.max(1);
    let done = AtomicBool::new(false);
    std::thread::scope(|s| {
        let workers: Vec<_> = (0..threads)
            .map(|n| {
                let done = &done;
                let mut h = *header;
                s.spawn(move || {
                    let mut hasher = PowHasher::new(pow);
                    h.nonce = header.nonce.wrapping_add(n as u64);
                    while !stop.load(Relaxed) && !done.load(Relaxed) {
                        let ok = hasher.check(&h);
                        hashes.fetch_add(1, Relaxed);
                        if ok {
                            done.store(true, Relaxed);
                            return Some(h);
                        }
                        h.nonce = h.nonce.wrapping_add(threads as u64);
                    }
                    None
                })
            })
            .collect();
        workers.into_iter().filter_map(|w| w.join().expect("thread penambang")).next()
    })
}
