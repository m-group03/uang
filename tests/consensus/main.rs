//! Aturan konsensus: setiap aturan diuji dengan blok yang melanggarnya.

use uang_consensus::{
    difficulty::next_bits, params::AlgorithmRule, pow::PowParams, ChainParams, ConsensusError as E, PowHasher,
};
use uang_core::{Block, BlockHeader, Encode, OutPoint, Transaction, TxOut, COIN, U256};
use uang_crypto::{hex, tagged_hash, MasterSeed, SigAlg};
use uang_node::chain_manager::ChainError;
use uang_tests::*;

/// Kirim blok yang sudah diselesaikan PoW-nya dan ambil alasan penolakannya.
fn reject(n: &mut Net, b: Block) -> E {
    let before = (n.node.chain.tip().0, n.node.chain.utxo_snapshot().unwrap());
    let b = solve_header(n.node.chain.params(), b);
    let err = match n.node.submit_block(b, n.now) {
        Err(ChainError::Consensus(e)) => e,
        r => panic!("seharusnya ditolak, hasil: {r:?}"),
    };
    assert_eq!(before, (n.node.chain.tip().0, n.node.chain.utxo_snapshot().unwrap()), "penolakan tidak boleh mengubah state");
    err
}
/// Ubah templat, hitung ulang akar Merkle, lalu harapkan penolakan.
fn reject_with(n: &mut Net, f: impl FnOnce(&mut Block)) -> E {
    let mut b = n.template(&key(0), "uji");
    f(&mut b);
    b.seal_roots();
    reject(n, b)
}

#[test]
fn genesis_devnet_sah_dan_tanpa_premine() {
    for p in [ChainParams::devnet(), ChainParams::regtest()] {
        assert!(p.genesis.transactions.iter().all(|t| t.outputs.is_empty()));
        assert_eq!(p.genesis.header.tx_root, p.genesis.tx_root());
        assert_eq!(p.genesis.header.witness_root, p.genesis.witness_root());
        assert!(PowHasher::new(p.pow).check(&p.genesis.header), "{}: PoW genesis", p.name);
    }
}

/// Membekukan aturan: perubahan tak sengaja pada enkode, PoW, atau genesis akan gagal di sini.
#[test]
fn vektor_beku() {
    let p = ChainParams::devnet();
    let got = [
        p.genesis_hash.to_string(),
        ChainParams::regtest().genesis_hash.to_string(),
        PowHasher::new(PowParams::STANDARD).hash_bytes(b"UANG").to_string(),
        PowHasher::new(PowParams::TINY).hash_bytes(b"UANG").to_string(),
        MasterSeed::from_bytes([0; 32]).derive(SigAlg::MlDsa65, 0, 0).address().encode(p.hrp),
        MasterSeed::from_bytes([0; 32]).derive(SigAlg::SlhDsaShake128s, 0, 0).address().encode(p.hrp),
    ];
    let want: Vec<_> = include_str!("frozen.txt").lines().collect();
    assert_eq!(got.to_vec(), want);
}

#[test]
fn aturan_header() {
    let mut n = Net::new();
    n.mine_many(&key(0), "a", 12);
    let mtp = n.node.chain.median_time_past();
    let now = n.now + 120;
    assert_eq!(reject_with(&mut n, |b| b.header.version = 2), E::BadVersion);
    assert_eq!(reject_with(&mut n, |b| b.header.height += 1), E::BadHeight);
    assert_eq!(reject_with(&mut n, |b| b.header.bits = 0x207f_fffe), E::BadDifficulty);
    assert_eq!(reject_with(&mut n, |b| b.header.timestamp = mtp), E::TimeTooOld);
    assert_eq!(reject_with(&mut n, |b| b.header.timestamp = now + 1_000_000), E::TimeTooNew);
}

#[test]
fn pow_tidak_cukup_ditolak() {
    let mut n = Net::new();
    let mut b = n.template(&key(0), "x");
    let p = n.params();
    let mut pow = PowHasher::new(p.pow);
    while pow.check(&b.header) {
        b.header.nonce += 1;
    }
    let r = n.node.submit_block(b, n.now);
    assert!(matches!(r, Err(ChainError::Consensus(E::InsufficientWork))), "{r:?}");
}

#[test]
fn aturan_coinbase_dan_pencetakan_koin() {
    let mut n = Net::new();
    n.mine(&key(0), "a");
    assert_eq!(reject_with(&mut n, |b| b.transactions[0].outputs[0].value += 1), E::CoinbaseOverpays);
    assert_eq!(reject_with(&mut n, |b| b.transactions[0].outputs[0].value = u64::MAX), E::ValueOutOfRange);
    assert_eq!(
        reject_with(&mut n, |b| {
            let o = b.transactions[0].outputs[0];
            b.transactions[0].outputs = vec![TxOut { value: u64::MAX, ..o }, TxOut { value: 10 * COIN + 1, ..o }];
        }),
        E::ValueOutOfRange,
        "overflow tidak boleh membungkus"
    );
    assert_eq!(reject_with(&mut n, |b| b.transactions[0].outputs[0].value = 0), E::ZeroValueOutput);
    assert_eq!(reject_with(&mut n, |b| b.transactions[0].lock_height += 1), E::BadCoinbaseHeight);
    assert_eq!(reject_with(&mut n, |b| b.transactions[0].extra = vec![0; 101]), E::CoinbaseExtraTooLong);
    assert_eq!(reject_with(&mut n, |b| b.transactions[0].version = 2), E::BadVersion);
    assert_eq!(reject_with(&mut n, |b| b.transactions.clear()), E::NoCoinbase);
    assert_eq!(reject_with(&mut n, |b| { let c = b.transactions[0].clone(); b.transactions.push(c) }), E::MultipleCoinbase);
    assert_eq!(reject_with(&mut n, |b| b.transactions[0].outputs[0].lock.version = 77), E::AlgorithmNotAllowed(77));
    // Mengambil kurang dari hak diperbolehkan; sisanya tidak pernah terbit.
    let mut b = n.template(&key(0), "kurang");
    b.transactions[0].outputs[0].value = 1;
    let b = solve(&n.params(), b);
    n.node.submit_block(b, n.now).unwrap();
    n.assert_supply();
}

#[test]
fn akar_merkle_dan_ukuran() {
    let mut n = Net::new();
    let mut b = n.template(&key(0), "x");
    b.header.tx_root.0[0] ^= 1;
    assert_eq!(reject(&mut n, b), E::TxRootMismatch);
    let mut b = n.template(&key(0), "x");
    b.header.witness_root.0[0] ^= 1;
    assert_eq!(reject(&mut n, b), E::WitnessRootMismatch);
    assert_eq!(
        reject_with(&mut n, |b| {
            let o = b.transactions[0].outputs[0];
            b.transactions[0].outputs = vec![TxOut { value: 1, ..o }; 2_000_000 / 41];
        }),
        E::BlockTooLarge
    );
}

/// Rantai dengan satu coinbase matang, siap dibelanjakan.
fn funded() -> (Net, (OutPoint, TxOut)) {
    let mut n = Net::new();
    let b = n.mine(&key(0), "dana");
    n.mine_many(&key(9), "isi", 5);
    (n, coinbase_out(&b))
}

#[test]
fn aturan_transaksi() {
    let (mut n, coin) = funded();
    let id = n.params().genesis_hash;
    let good = pay(&id, &[coin], &key(0), &[(9 * COIN, &key(1))]);
    let spent = [coin.1];
    let resign = |mut t: Transaction, spent: &[TxOut]| {
        t.sign(&id, spent, &vec![&key(0); spent.len()]).unwrap();
        t
    };
    let mut with = |f: &dyn Fn(Transaction) -> Transaction| {
        let t = f(good.clone());
        reject_with(&mut n, |b| b.transactions.push(t))
    };

    assert_eq!(with(&|t| resign(Transaction { version: 9, ..t }, &spent)), E::BadVersion);
    assert_eq!(with(&|t| resign(Transaction { extra: vec![1], ..t }, &spent)), E::ExtraNotAllowed);
    assert_eq!(with(&|t| resign(Transaction { outputs: vec![], ..t }, &spent)), E::NoOutputs);
    assert_eq!(with(&|t| resign(Transaction { lock_height: 1000, ..t }, &spent)), E::LockHeightNotReached);
    assert_eq!(with(&|t| Transaction { witnesses: vec![], ..t }), E::WitnessCountMismatch);
    assert_eq!(
        with(&|mut t| { t.outputs[0].value = 10 * COIN + 1; resign(t, &spent) }),
        E::InsufficientInputs
    );
    assert_eq!(
        with(&|mut t| { t.outputs[0].lock.version = 3; resign(t, &spent) }),
        E::AlgorithmNotAllowed(3)
    );
    // Input sama dua kali dalam satu transaksi (kelas bug CVE-2018-17144).
    assert_eq!(
        with(&|mut t| { t.inputs.push(t.inputs[0]); resign(t, &[coin.1, coin.1]) }),
        E::DuplicateInput
    );
    // Isi diubah setelah ditandatangani.
    assert_eq!(with(&|mut t| { t.outputs[0].value -= 1; t }), E::BadSignature);
    assert_eq!(with(&|mut t| { t.outputs[0].lock = key(7).address(); t }), E::BadSignature);
    assert_eq!(with(&|mut t| { t.witnesses[0].signature[5] ^= 1; t }), E::BadSignature);
    // Kunci orang lain.
    assert_eq!(
        with(&|mut t| {
            let k = key(5);
            t.witnesses[0].public_key = k.public_key().to_vec();
            t
        }),
        E::WitnessLockMismatch
    );
    // Downgrade: menyodorkan algoritma lain untuk kunci ML-DSA.
    assert_eq!(
        with(&|mut t| {
            let k = MasterSeed::from_bytes([42; 32]).derive(SigAlg::SlhDsaShake128s, 0, 0);
            t.witnesses[0].alg = k.alg();
            t.witnesses[0].public_key = k.public_key().to_vec();
            t.witnesses[0].signature = vec![0; k.alg().signature_len()];
            t
        }),
        E::WitnessLockMismatch
    );
    // Replay lintas jaringan: tanda tangan untuk genesis lain.
    let other = ChainParams::devnet().genesis_hash;
    assert_eq!(with(&|_| pay(&other, &[coin], &key(0), &[(9 * COIN, &key(1))])), E::BadSignature);
    // Nilai input yang dibohongkan kepada penanda tangan offline.
    let lied = TxOut { value: 5 * COIN, ..coin.1 };
    assert_eq!(with(&|t| resign(t, &[lied])), E::BadSignature);

    // Versi yang sah diterima, sehingga penolakan di atas memang karena aturan yang diuji.
    let mut b = n.template(&key(0), "sah");
    b.transactions.push(good);
    let b = solve(&n.params(), b);
    n.node.submit_block(b, n.now).unwrap();
}

#[test]
fn pembelanjaan_ganda_dan_kematangan() {
    let (mut n, coin) = funded();
    let id = n.params().genesis_hash;
    let a = pay(&id, &[coin], &key(0), &[(9 * COIN, &key(1))]);
    let b = pay(&id, &[coin], &key(0), &[(8 * COIN, &key(2))]);
    let (a2, b2) = (a.clone(), b.clone());
    assert_eq!(reject_with(&mut n, |bl| bl.transactions.extend([a2, b2])), E::MissingOrSpentInput(coin.0));
    let a2 = a.clone();
    assert_eq!(reject_with(&mut n, |bl| bl.transactions.extend([a2.clone(), a2])), E::MissingOrSpentInput(coin.0));
    let mut bl = n.template(&key(0), "x");
    bl.transactions.push(a.clone());
    let bl = solve(&n.params(), bl);
    n.node.submit_block(bl.clone(), n.now).unwrap();
    assert_eq!(reject_with(&mut n, |x| x.transactions.push(b)), E::MissingOrSpentInput(coin.0));
    assert_eq!(reject_with(&mut n, |x| x.transactions.push(a)), E::MissingOrSpentInput(coin.0), "replay di rantai yang sama");
    // Coinbase dari blok barusan belum matang.
    let young = coinbase_out(&bl);
    let t = pay(&id, &[young], &key(0), &[(COIN, &key(1))]);
    assert_eq!(reject_with(&mut n, |x| x.transactions.push(t)), E::ImmatureCoinbase);
    // Membelanjakan output transaksi yang baru muncul kemudian di blok yang sama.
    let c2 = coinbase_out(&n.node.chain.block(&n.node.chain.hash_at(2).unwrap()).unwrap().unwrap());
    let parent = pay(&id, &[c2], &key(9), &[(9 * COIN, &key(3))]);
    let child = pay(&id, &[(OutPoint { txid: parent.txid(), index: 0 }, parent.outputs[0])], &key(3), &[(8 * COIN, &key(4))]);
    let (p1, c1) = (parent.clone(), child.clone());
    assert!(matches!(reject_with(&mut n, |x| x.transactions.extend([c1, p1])), E::MissingOrSpentInput(_)));
    let mut ok = n.template(&key(0), "urut");
    ok.transactions.extend([parent, child]);
    let ok = solve(&n.params(), ok);
    n.node.submit_block(ok, n.now).unwrap();
    n.assert_supply();
}

/// Migrasi kunci: aktifkan SLH-DSA, larang output ML-DSA baru, lalu nonaktifkan ML-DSA.
#[test]
fn jadwal_migrasi_algoritma() {
    let mut p = params();
    p.algorithms = vec![
        AlgorithmRule { alg: SigAlg::MlDsa65, active_from: 0, no_new_outputs_from: Some(8), disabled_from: Some(12) },
        AlgorithmRule { alg: SigAlg::SlhDsaShake128s, active_from: 6, no_new_outputs_from: None, disabled_from: None },
    ];
    let mut n = Net::with(p);
    let id = n.params().genesis_hash;
    let (old, new) = (key(0), MasterSeed::from_bytes([1; 32]).derive(SigAlg::SlhDsaShake128s, 0, 0));
    let c1 = coinbase_out(&n.mine(&old, "a"));
    let c2 = coinbase_out(&n.mine(&old, "a"));
    assert_eq!(reject_with(&mut n, |b| b.transactions[0].outputs[0].lock = new.address()), E::AlgorithmNotAllowed(2));
    n.mine_many(&old, "a", 5); // tinggi 7
    assert_eq!(reject_with(&mut n, |b| b.header.version = 1), E::AlgorithmNotAllowed(1), "output ML-DSA baru di tinggi 8");
    // Dana lama masih bisa dipindahkan ke algoritma baru.
    let mv = pay(&id, &[c1], &old, &[(9 * COIN, &new)]);
    let mut b = n.template(&new, "pindah");
    b.transactions.push(mv.clone());
    let b = solve(&n.params(), b);
    n.node.submit_block(b, n.now).unwrap();
    n.mine_many(&new, "b", 3); // tinggi 11
    let late = pay(&id, &[c2], &old, &[(9 * COIN, &new)]);
    let mut b = n.template(&new, "telat");
    b.transactions.push(late);
    b.seal_roots();
    assert_eq!(reject(&mut n, b), E::AlgorithmNotAllowed(1));
    // Dana yang sudah pindah dapat dibelanjakan dengan tanda tangan SLH-DSA.
    let moved = (OutPoint { txid: mv.txid(), index: 0 }, mv.outputs[0]);
    let mut b = n.template(&new, "slh");
    b.transactions.push(pay(&id, &[moved], &new, &[(8 * COIN, &new)]));
    let b = solve(&n.params(), b);
    n.node.submit_block(b, n.now).unwrap();
}

/// Simulasi: hashrate naik/turun mendadak, waktu blok harus kembali ke sekitar 120 detik.
#[test]
fn difficulty_mengikuti_hashrate() {
    let p = ChainParams::devnet();
    // Pembangkit acak deterministik untuk waktu blok eksponensial.
    let mut c = 0u64;
    let mut rnd = || {
        c += 1;
        let h = tagged_hash("sim", &[&c.to_le_bytes()]);
        (u64::from_le_bytes(h.0[..8].try_into().unwrap()) >> 11) as f64 / (1u64 << 53) as f64
    };
    let mut gp = p.genesis.header;
    // Mulai dari difficulty yang sudah setimbang untuk 100 kH/s.
    let hashrate0 = 100_000.0;
    let two256 = 2f64.powi(256);
    let start = U256::MAX.div(U256::from_u64((hashrate0 * 120.0) as u64));
    let mut parent = BlockHeader { bits: start.to_compact(), height: 1, timestamp: gp.timestamp + 120, ..gp };
    let mut run = |rate: f64, blocks: u32| {
        let t0 = parent.timestamp;
        for _ in 0..blocks {
            let bits = next_bits(&p, &parent, Some(&gp));
            let expected = two256 / U256::from_compact(bits).unwrap().to_f64() / rate;
            let dt = (-(1.0 - rnd()).ln() * expected).round().max(1.0) as u64;
            gp = parent;
            parent = BlockHeader { bits, timestamp: gp.timestamp + dt, height: gp.height + 1, ..gp };
        }
        (parent.timestamp - t0) as f64 / f64::from(blocks)
    };
    let steady = run(hashrate0, 5000);
    assert!((steady - 120.0).abs() < 8.0, "stabil: {steady}");
    for rate in [hashrate0 * 10.0, hashrate0, hashrate0 / 10.0, hashrate0] {
        let adapt = run(rate, 1500);
        let settled = run(rate, 4000);
        println!("hashrate {rate}: adaptasi {adapt:.1}s, setelah stabil {settled:.1}s");
        assert!((settled - 120.0).abs() < 8.0, "{rate}: {settled}");
    }
}

#[test]
fn ukuran_transaksi_terdokumentasi() {
    let coin = (OutPoint { txid: tagged_hash("x", &[]), index: 0 }, TxOut { value: COIN, lock: key(0).address() });
    let t = pay(&tagged_hash("g", &[]), &[coin], &key(0), &[(1, &key(1)), (2, &key(2))]);
    let n = t.encode().len();
    println!("transaksi 1-input 2-output ML-DSA-65: {n} byte");
    assert_eq!(n, 5402);
    assert_eq!(hex::decode(&hex::encode(&t.encode())).unwrap().len(), n);
}
