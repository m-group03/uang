//! Cari nonce genesis terkecil yang memenuhi PoW: cargo run --release -p uang-consensus --example genesis
use uang_consensus::{ChainParams, PowHasher};

fn main() {
    for p in [ChainParams::devnet(), ChainParams::regtest()] {
        let (mut pow, mut h) = (PowHasher::new(p.pow), p.genesis.header);
        h.nonce = 0;
        while !pow.check(&h) {
            h.nonce += 1;
        }
        println!("{}: nonce {} hash {}", p.name, h.nonce, h.hash());
    }
}
