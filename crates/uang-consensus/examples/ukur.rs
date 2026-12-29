//! Ukur biaya nyata PoW dan tanda tangan: cargo run --release -p uang-consensus --example ukur
use std::time::Instant;
use uang_consensus::{pow::PowParams, PowHasher};
use uang_crypto::{MasterSeed, SigAlg, TX_CONTEXT};

fn main() {
    let mut h = PowHasher::new(PowParams::STANDARD);
    let t = Instant::now();
    for i in 0..200u32 {
        h.hash_bytes(&i.to_le_bytes());
    }
    println!("UangHash v1 ({} MiB): {:.2} ms/hash", PowParams::STANDARD.memory_bytes() >> 20, t.elapsed().as_secs_f64() * 5.0);
    for threads in [2usize, 4] {
        let t = Instant::now();
        std::thread::scope(|s| {
            for n in 0..threads {
                s.spawn(move || {
                    let mut h = PowHasher::new(PowParams::STANDARD);
                    (0..200u32).for_each(|i| { h.hash_bytes(&[n as u8, i as u8]); });
                });
            }
        });
        println!("  {threads} thread: {:.0} H/s", (threads * 200) as f64 / t.elapsed().as_secs_f64());
    }
    let seed = MasterSeed::from_bytes([1; 32]);
    for alg in SigAlg::ALL {
        let k = seed.derive(alg, 0, 0);
        let n = if alg == SigAlg::MlDsa65 { 200 } else { 5 };
        let t = Instant::now();
        let mut sig = vec![];
        (0..n).for_each(|_| sig = k.sign(b"m").unwrap());
        let sign = t.elapsed().as_secs_f64() * 1e3 / f64::from(n);
        let t = Instant::now();
        (0..200).for_each(|_| assert!(alg.verify(k.public_key(), b"m", &sig, TX_CONTEXT)));
        println!("{alg:?}: kunci publik {} B, tanda tangan {} B, tanda tangani {sign:.2} ms, verifikasi {:.3} ms",
            alg.public_key_len(), alg.signature_len(), t.elapsed().as_secs_f64() * 5.0);
    }
}
