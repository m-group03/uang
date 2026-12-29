//! Wallet diuji melawan node sebenarnya: setiap transaksi harus diterima mempool dan blok.

use proptest::prelude::*;
use std::sync::Arc;
use uang_core::{Decode, Encode, Lock, COIN};
use uang_crypto::{address::Hrp, MasterSeed, SigAlg};
use uang_node::mempool::MempoolError;
use uang_tests::{key, Net};
use uang_wallet::builder::{build, Amount, Unsigned, MAX_FEE_RATE, MAX_TX_SIZE, MIN_FEE_RATE};
use uang_wallet::{files, ledger::Ledger, watch::WatchList, KeyPath, Signer, WalletError, CHANGE, RECEIVE};

const HRP: Hrp = Hrp("ruang");

struct User {
    signer: Signer,
    list: Arc<WatchList>,
}
fn user(n: u8) -> User {
    let signer = Signer::new(MasterSeed::from_bytes([n; 32]));
    let list = Arc::new(WatchList::generate(&signer, 30, 1));
    User { signer, list }
}
impl User {
    fn ledger(&self, net: &mut Net) -> Ledger {
        let mut l = Ledger::new(self.list.clone(), net.params().coinbase_maturity);
        for h in 0..=net.node.chain.height() {
            let hash = net.node.chain.hash_at(h).unwrap();
            l.apply_block(&net.node.chain.block(&hash).unwrap().unwrap());
        }
        net.node.mempool.select(usize::MAX).0.iter().for_each(|t| l.apply_pending(t));
        l
    }
    fn receive(&self, net: &mut Net, alg: SigAlg) -> Lock {
        let l = self.ledger(net);
        self.list.first_unused(alg, RECEIVE, |a| l.is_used(a)).unwrap().1
    }
    fn prepare(&self, net: &mut Net, to: Lock, amount: Amount) -> Result<Unsigned, WalletError> {
        let l = self.ledger(net);
        let change = self.list.first_unused(SigAlg::MlDsa65, CHANGE, |a| l.is_used(a))?;
        build(net.params().genesis_hash, &l.spendable(), to, amount, change, MIN_FEE_RATE)
    }
}
/// Tambang satu blok yang membayar `to`.
fn mine_to(net: &mut Net, to: Lock) {
    net.now += 120;
    let b = net.node.block_template(to, vec![], net.now);
    let b = uang_tests::solve(&net.params(), b);
    net.node.submit_block(b, net.now).unwrap();
}
fn mature(net: &mut Net) {
    net.mine_many(&key(99), "matang", 3);
}

#[test]
fn terima_kirim_kembalian_dan_riwayat() {
    let (mut net, a, b) = (Net::new(), user(1), user(2));
    let addr = a.receive(&mut net, SigAlg::MlDsa65);
    mine_to(&mut net, addr);
    let bal = a.ledger(&mut net).balance();
    assert_eq!((bal.spendable, bal.immature), (0, 10 * COIN));
    mature(&mut net);
    assert_eq!(a.ledger(&mut net).balance().spendable, 10 * COIN);
    assert_ne!(a.receive(&mut net, SigAlg::MlDsa65), addr, "alamat terpakai tidak ditawarkan lagi");

    let to = b.receive(&mut net, SigAlg::MlDsa65);
    let u = a.prepare(&mut net, to, Amount::Exact(3 * COIN)).unwrap();
    let fee = u.fee().unwrap();
    let tx = a.signer.sign(&u).unwrap();
    assert_eq!((fee, u.size()), (tx.encode().len() as u64 * MIN_FEE_RATE, tx.encode().len()), "biaya tepat minimum");
    net.node.submit_transaction(tx.clone()).unwrap();
    assert_eq!(b.ledger(&mut net).balance().pending, 3 * COIN);
    assert_eq!(a.ledger(&mut net).balance().pending, 7 * COIN - fee);
    // Koin yang sudah dipakai di mempool tidak ditawarkan lagi.
    assert!(matches!(a.prepare(&mut net, to, Amount::Exact(1)), Err(WalletError::InsufficientFunds { .. })));
    net.mine(&key(99), "x");
    let (la, lb) = (a.ledger(&mut net), b.ledger(&mut net));
    assert_eq!((la.balance().spendable, lb.balance().spendable), (7 * COIN - fee, 3 * COIN));
    let e = la.history.last().unwrap();
    assert_eq!((e.txid, e.spent - e.received), (tx.txid(), 3 * COIN + fee));
}

#[test]
fn pulih_dari_frasa_menemukan_semua_dana() {
    let mut net = Net::new();
    let signer = Signer::new(MasterSeed::generate().unwrap());
    let a = User { list: Arc::new(WatchList::generate(&signer, 30, 1)), signer };
    for alg in [SigAlg::MlDsa65, SigAlg::SlhDsaShake128s, SigAlg::MlDsa65] {
        let addr = a.receive(&mut net, alg);
        mine_to(&mut net, addr);
    }
    mature(&mut net);
    let u = a.prepare(&mut net, key(5).address(), Amount::Exact(12 * COIN)).unwrap();
    net.node.submit_transaction(a.signer.sign(&u).unwrap()).unwrap();
    net.mine(&key(99), "x");
    let before = a.ledger(&mut net).balance();
    let phrase = uang_wallet::mnemonic::encode(a.signer.seed());
    drop(a.signer);

    let signer = Signer::new(uang_wallet::mnemonic::decode(&phrase).unwrap());
    let r = User { list: Arc::new(WatchList::generate(&signer, 30, 1)), signer };
    assert_eq!(r.ledger(&mut net).balance(), before);
    // Dana hasil pemulihan benar-benar bisa dibelanjakan, termasuk koin SLH-DSA.
    let u = r.prepare(&mut net, key(6).address(), Amount::All).unwrap();
    net.node.submit_transaction(r.signer.sign(&u).unwrap()).unwrap();
    net.mine(&key(99), "y");
    assert_eq!(r.ledger(&mut net).balance().total(), 0);
}

/// Alur offline penuh: perangkat online hanya memegang teks daftar alamat.
#[test]
fn tanda_tangan_offline_ujung_ke_ujung() {
    let mut net = Net::new();
    let offline = user(3);
    let text = offline.list.to_text("regtest", HRP);
    let online = WatchList::from_text(&text, "regtest", HRP).unwrap();
    assert_eq!(online, *offline.list);
    assert!(online.verify(&offline.signer));
    let addr = offline.receive(&mut net, SigAlg::MlDsa65);
    mine_to(&mut net, addr);
    mature(&mut net);
    let g = net.params().genesis_hash;
    let u = offline.prepare(&mut net, key(7).address(), Amount::Exact(COIN)).unwrap();
    let carried = files::unsigned_to_text(&u);

    // Di perangkat offline.
    let seen = files::unsigned_from_text(&carried, &g).unwrap();
    assert_eq!(seen, u);
    let back = files::signed_to_text(&offline.signer.sign(&seen).unwrap());

    // Kembali di perangkat online.
    let tx = files::signed_from_text(&back).unwrap();
    net.node.submit_transaction(tx).unwrap();
    assert_eq!(net.mine(&key(99), "x").transactions.len(), 2);

    assert_eq!(files::unsigned_from_text(&carried, &uang_core::Hash256([1; 32])), Err(WalletError::WrongNetwork));
    assert!(files::signed_from_text(&carried).is_err(), "jenis berkas tertukar");
    assert!(files::unsigned_from_text(&carried.replacen("a", "b", 1), &g).is_err(), "salah salin");
}

/// Perangkat online yang jahat mencoba menipu penanda tangan offline.
#[test]
fn penanda_tangan_menolak_tipuan() {
    let (mut net, a, evil) = (Net::new(), user(4), user(66));
    let addr = a.receive(&mut net, SigAlg::MlDsa65);
    mine_to(&mut net, addr);
    mature(&mut net);
    let good = a.prepare(&mut net, key(7).address(), Amount::Exact(COIN)).unwrap();
    let (ci, cp) = good.change.unwrap();

    // Kembalian dialihkan ke penyerang tetapi tetap diakui sebagai kembalian.
    let mut u = good.clone();
    u.tx.outputs[ci as usize].lock = evil.signer.address(cp);
    assert_eq!(a.signer.sign(&u), Err(WalletError::NotOurs));
    // Pembayaran ke pihak lain disamarkan sebagai kembalian.
    let mut u = good.clone();
    u.change = Some((1 - ci, cp));
    assert_eq!(a.signer.sign(&u), Err(WalletError::NotOurs));
    // Kembalian dihapus supaya habis menjadi biaya.
    let mut u = good.clone();
    u.tx.outputs.remove(ci as usize);
    u.change = None;
    assert!(matches!(a.signer.sign(&u), Err(WalletError::FeeTooHigh { .. })));
    // Nilai input dipalsukan agar biaya tampak kecil: tanda tangannya tidak laku di jaringan.
    let mut u = good.clone();
    u.tx.outputs[ci as usize].value -= 8 * COIN;
    u.spent[0].0.value -= 8 * COIN;
    let tx = a.signer.sign(&u).unwrap();
    assert!(matches!(net.node.submit_transaction(tx), Err(MempoolError::Invalid(_))));
    // Input milik orang lain dan indeks yang di luar batas.
    let mut u = good.clone();
    u.spent[0].1.index += 1;
    assert_eq!(a.signer.sign(&u), Err(WalletError::NotOurs));
    let mut u = good.clone();
    u.change = Some((9, cp));
    assert!(a.signer.sign(&u).is_err());
    let mut u = good.clone();
    u.tx.outputs[0].value = u64::MAX;
    assert!(a.signer.sign(&u).is_err());
    assert_eq!(evil.signer.sign(&good), Err(WalletError::NotOurs));
    // Daftar alamat yang diganti penyerang terdeteksi.
    let mixed = evil.list.to_text("regtest", HRP);
    assert!(!WatchList::from_text(&mixed, "regtest", HRP).unwrap().verify(&a.signer));
    net.node.submit_transaction(a.signer.sign(&good).unwrap()).unwrap();
}

#[test]
fn banyak_koin_kecil_dan_penggabungan() {
    let (mut net, a) = (Net::new(), user(5));
    for _ in 0..25 {
        let addr = a.receive(&mut net, SigAlg::MlDsa65);
        mine_to(&mut net, addr);
    }
    mature(&mut net);
    let to = key(8).address();
    let Err(WalletError::TooManyInputs { max_value }) = a.prepare(&mut net, to, Amount::Exact(200 * COIN)) else {
        panic!("harus menolak transaksi yang terlalu besar")
    };
    assert!(max_value > 170 * COIN);
    let me = a.receive(&mut net, SigAlg::MlDsa65);
    let u = a.prepare(&mut net, me, Amount::All).unwrap();
    assert!(u.size() <= MAX_TX_SIZE);
    net.node.submit_transaction(a.signer.sign(&u).unwrap()).unwrap();
    net.mine(&key(99), "x");
    let u = a.prepare(&mut net, to, Amount::Exact(200 * COIN)).unwrap();
    net.node.submit_transaction(a.signer.sign(&u).unwrap()).unwrap();
    net.mine(&key(99), "y");
    assert!(a.ledger(&mut net).balance().total() < 50 * COIN);
}

#[test]
fn saldo_mengikuti_reorganisasi() {
    let (mut net, mut other, a) = (Net::new(), Net::new(), user(6));
    let addr = a.receive(&mut net, SigAlg::MlDsa65);
    mine_to(&mut net, addr);
    assert_eq!(a.ledger(&mut net).balance().total(), 10 * COIN);
    for b in other.mine_many(&key(99), "lain", 2) {
        net.node.submit_block(b, net.now + 1000).unwrap();
    }
    assert_eq!(a.ledger(&mut net).balance().total(), 0);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]
    /// Untuk koin dan jumlah apa pun: nilai kekal, biaya sesuai tarif, dan ukuran di bawah batas.
    #[test]
    fn pembuat_transaksi_menjaga_nilai(
        values in proptest::collection::vec(1u64..50 * COIN, 1..30),
        want in 1u64..300 * COIN, all: bool, rate in 1u64..200,
    ) {
        let lock = |n: u8| Lock { version: 1, hash: uang_core::Hash256([n; 32]) };
        let path = |account, index| KeyPath { alg: SigAlg::MlDsa65, account, index };
        let coins: Vec<_> = values.iter().enumerate().map(|(i, v)| uang_wallet::ledger::OwnedCoin {
            outpoint: uang_core::OutPoint { txid: uang_core::Hash256([7; 32]), index: i as u32 },
            output: uang_core::TxOut { value: *v, lock: lock(1) }, path: path(0, 0), height: Some(1), coinbase: false,
        }).collect();
        let amount = if all { Amount::All } else { Amount::Exact(want) };
        if let Ok(u) = build(uang_core::Hash256([0; 32]), &coins, lock(2), amount, (path(1, 0), lock(3)), rate) {
            let paid: u64 = u.payments().map(|o| o.value).sum();
            let change = u.change.map_or(0, |(i, _)| u.tx.outputs[i as usize].value);
            let input: u64 = u.spent.iter().map(|s| s.0.value).sum();
            prop_assert_eq!(input, paid + change + u.fee().unwrap());
            prop_assert!(all || paid == want);
            prop_assert!(u.size() <= MAX_TX_SIZE);
            let min = u.size() as u64 * rate.max(MIN_FEE_RATE);
            // Kelebihan paling banyak sebesar kembalian yang tidak layak dibuat.
            prop_assert!((min..min + 6000 * rate.max(MIN_FEE_RATE)).contains(&u.fee().unwrap()));
            prop_assert!(u.change.is_none() || change > 5000 * rate.max(MIN_FEE_RATE));
            prop_assert_eq!(Unsigned::decode(&u.encode()).unwrap(), u);
        } else {
            let total: u64 = values.iter().sum();
            prop_assert!(all || values.len() > 17 || total < want + 100_000 * rate.max(MIN_FEE_RATE));
        }
    }
    #[test]
    fn berkas_acak_tidak_membuat_panik(s in ".{0,300}", raw in proptest::collection::vec(any::<u8>(), 0..400)) {
        let g = uang_core::Hash256([0; 32]);
        prop_assert!(files::unsigned_from_text(&s, &g).is_err());
        prop_assert!(files::signed_from_text(&s).is_err());
        prop_assert!(uang_wallet::mnemonic::decode(&s).is_err());
        prop_assert!(uang_wallet::keystore::open(&raw, "x", &g).is_err());
        let _ = WatchList::from_text(&s, "regtest", HRP);
        let _ = Unsigned::decode(&raw);
    }
}

#[test]
fn tarif_berlebihan_ditolak() {
    let (mut net, a) = (Net::new(), user(8));
    let addr = a.receive(&mut net, SigAlg::MlDsa65);
    mine_to(&mut net, addr);
    mature(&mut net);
    let l = a.ledger(&mut net);
    let change = a.list.first_unused(SigAlg::MlDsa65, CHANGE, |x| l.is_used(x)).unwrap();
    let go = |rate| build(net.params().genesis_hash, &l.spendable(), key(1).address(), Amount::Exact(COIN), change, rate);
    assert!(go(MAX_FEE_RATE).is_ok());
    assert!(matches!(go(MAX_FEE_RATE * 2), Err(WalletError::FeeTooHigh { .. })));
}
