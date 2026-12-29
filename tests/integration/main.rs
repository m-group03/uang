//! Perilaku ujung-ke-ujung: reorg, restart, mempool, penambang, dan data acak.

mod disk;

use proptest::prelude::*;
use uang_consensus::ConsensusError as E;
use uang_core::{Block, Decode, Encode, OutPoint, Transaction, COIN};
use uang_node::{
    chain_manager::{Accepted, ChainError},
    mempool::{Mempool, MempoolError, MIN_FEE_PER_BYTE},
    Node,
};
use uang_tests::*;

fn feed(n: &mut Net, blocks: &[Block]) -> Vec<Accepted> {
    let now = blocks.iter().map(|b| b.header.timestamp).max().unwrap().max(n.now);
    n.now = now;
    blocks.iter().map(|b| n.node.submit_block(b.clone(), now).unwrap()).collect()
}
fn same_state(a: &Net, b: &Net) {
    assert_eq!(a.node.chain.tip(), b.node.chain.tip());
    assert_eq!(a.node.chain.utxo_snapshot().unwrap(), b.node.chain.utxo_snapshot().unwrap());
}

#[test]
fn siklus_hidup_transaksi() {
    let mut n = Net::new();
    let id = n.params().genesis_hash;
    let coin = coinbase_out(&n.mine(&key(0), "a"));
    n.mine_many(&key(9), "a", 3);
    let fee = 60_000;
    let tx = pay(&id, &[coin], &key(0), &[(4 * COIN, &key(1)), (6 * COIN - fee, &key(0))]);
    let txid = n.node.submit_transaction(tx.clone()).unwrap();
    assert_eq!(n.node.submit_transaction(tx), Err(MempoolError::AlreadyKnown));
    let b = n.mine(&key(2), "b");
    assert_eq!(b.transactions.len(), 2);
    assert_eq!(b.transactions[0].outputs[0].value, 10 * COIN + fee, "penambang menerima biaya");
    assert!(!n.node.mempool.contains(&txid));
    // Suplai menurut UTXO persis sama dengan rumus: biaya berpindah, tidak menciptakan koin.
    let (actual, cap) = n.node.chain.supply().unwrap();
    assert_eq!(actual, u128::from(cap));
}

#[test]
fn reorg_ke_kerja_terbesar_dan_transaksi_kembali() {
    let (mut a, mut b) = (Net::new(), Net::new());
    let id = a.params().genesis_hash;
    let base = a.mine_many(&key(0), "dasar", 5);
    feed(&mut b, &base);
    // Cabang A: transaksi terkonfirmasi, lalu tersingkir oleh cabang B yang lebih panjang.
    let tx = pay(&id, &[coinbase_out(&base[0])], &key(0), &[(9 * COIN, &key(1))]);
    let txid = a.node.submit_transaction(tx).unwrap();
    let on_a = a.mine_many(&key(1), "A", 2);
    assert!(!a.node.mempool.contains(&txid));
    let on_b = b.mine_many(&key(2), "B", 3);
    let r = feed(&mut a, &on_b);
    assert_eq!(r[..2], [Accepted::SideChain, Accepted::SideChain], "kerja sama: yang pertama terlihat menang");
    assert!(matches!(&r[2], Accepted::Active { reorg_depth: 2, returned } if returned.len() == 1));
    same_state(&a, &b);
    assert!(a.node.mempool.contains(&txid), "transaksi kembali ke mempool");
    a.mine(&key(3), "lanjut");
    assert!(!a.node.mempool.contains(&txid), "dan dikonfirmasi ulang");
    a.assert_supply();
    assert!(matches!(feed(&mut b, &on_a)[..], [Accepted::SideChain, Accepted::SideChain]));
}

#[test]
fn cabang_tidak_sah_tidak_merusak_rantai_aktif() {
    let (mut a, mut b) = (Net::new(), Net::new());
    let base = a.mine_many(&key(0), "dasar", 5);
    feed(&mut b, &base);
    let good = a.mine_many(&key(1), "A", 2);
    feed(&mut b, &good[..0].iter().chain(&base).cloned().collect::<Vec<_>>());
    // Penyerang: cabang lebih panjang, blok ke-2 membelanjakan koin yang belum matang.
    let p = b.params();
    let b1 = b.mine(&key(2), "jahat");
    let mut b2 = b.template(&key(2), "jahat");
    b2.transactions.push(pay(&p.genesis_hash, &[coinbase_out(&b1)], &key(2), &[(COIN, &key(3))]));
    let b2 = solve(&p, b2);
    let mut b3 = b2.clone();
    b3.header.prev = b2.hash();
    b3.header.height += 1;
    b3.header.timestamp += 120;
    b3.transactions.truncate(1);
    b3.transactions[0].lock_height += 1;
    let b3 = solve(&p, b3);
    let before = (a.node.chain.tip().0, a.node.chain.utxo_snapshot().unwrap());
    a.now += 10_000;
    for x in [&b1, &b2] {
        assert_eq!(a.node.submit_block(x.clone(), a.now).unwrap(), Accepted::SideChain);
    }
    assert!(matches!(a.node.submit_block(b3.clone(), a.now), Err(ChainError::KnownInvalid)));
    assert_eq!(before, (a.node.chain.tip().0, a.node.chain.utxo_snapshot().unwrap()));
    assert!(matches!(a.node.submit_block(b3, a.now), Err(ChainError::KnownInvalid)));
    a.mine(&key(1), "tetap jalan");
    // Keadaan sama setelah dibuka ulang dari disk, walau disk memuat blok tidak sah.
    let (tip, utxo) = (a.node.chain.tip().0, a.node.chain.utxo_snapshot().unwrap());
    let Net { node, dir, .. } = a;
    drop(node);
    let node = Node::open(params(), &dir.0).unwrap();
    assert_eq!((tip, utxo), (node.chain.tip().0, node.chain.utxo_snapshot().unwrap()));
}

#[test]
fn reorg_dalam_ditahan_sampai_disetujui() {
    let (mut a, mut b) = (Net::new(), Net::new());
    a.mine_many(&key(1), "A", 21);
    let old_tip = a.node.chain.tip().0;
    let long = b.mine_many(&key(2), "B", 23);
    let r = feed(&mut a, &long);
    let tip = long[22].hash();
    assert_eq!(r[22], Accepted::Parked { tip, depth: 21 });
    assert_eq!(a.node.chain.tip().0, old_tip);
    assert!(matches!(a.node.approve_branch(&tip).unwrap(), Accepted::Active { reorg_depth: 21, .. }));
    same_state(&a, &b);
    // Persetujuan bertahan setelah restart.
    let Net { node, dir, .. } = a;
    drop(node);
    let node = Node::open(params(), &dir.0).unwrap();
    assert_eq!(node.chain.tip().0, tip);
}

#[test]
fn pulih_dari_crash_saat_menulis() {
    let mut n = Net::new();
    n.mine_many(&key(0), "a", 5);
    // Log ditulis sebelum basis data, jadi saat rekaman terpotong basis data masih di blok 5.
    n.node.chain.flush().unwrap();
    let state = std::fs::read(n.dir.0.join("state.redb")).unwrap();
    n.mine(&key(0), "a");
    let want = n.node.chain.hash_at(5).unwrap();
    let last = n.node.chain.tip().0;
    let last_block = n.node.chain.block(&last).unwrap().unwrap();
    let Net { node, dir, now } = n;
    drop(node);
    let f = dir.0.join("blocks-00000.log");
    let len = std::fs::metadata(&f).unwrap().len();
    std::fs::OpenOptions::new().write(true).open(&f).unwrap().set_len(len - 7).unwrap();
    std::fs::write(dir.0.join("state.redb"), state).unwrap();
    let mut node = Node::open(params(), &dir.0).unwrap();
    assert_eq!(node.chain.tip().0, want);
    node.submit_block(last_block, now).unwrap();
    assert_eq!(node.chain.tip().0, last);
}

#[test]
fn yatim_dan_duplikat() {
    let (mut a, mut b) = (Net::new(), Net::new());
    let v = a.mine_many(&key(0), "a", 2);
    b.now = a.now;
    assert!(matches!(b.node.submit_block(v[1].clone(), b.now), Err(ChainError::Orphan(h)) if h == v[0].hash()));
    feed(&mut b, &v);
    assert_eq!(b.node.submit_block(v[0].clone(), b.now).unwrap(), Accepted::AlreadyKnown);
}

#[test]
fn kebijakan_mempool() {
    let mut n = Net::new();
    let id = n.params().genesis_hash;
    let coins: Vec<_> = n.mine_many(&key(0), "a", 8).iter().map(coinbase_out).collect();
    let k = key(0);
    let mk = |i: usize, fee: u64| pay(&id, &[coins[i]], &k, &[(10 * COIN - fee, &k)]);
    let size = mk(0, 1).encode().len() as u64;
    let min = size * MIN_FEE_PER_BYTE;
    assert_eq!(n.node.submit_transaction(mk(0, min - 1)), Err(MempoolError::FeeTooLow { required: min, offered: min - 1 }));
    let first = n.node.submit_transaction(mk(0, min)).unwrap();
    assert_eq!(n.node.submit_transaction(mk(0, min * 5)), Err(MempoolError::Conflict(first)));
    assert_eq!(n.node.submit_transaction(mk(7, min)), Err(MempoolError::Invalid(E::ImmatureCoinbase)));
    let cb = n.node.chain.block(&n.node.chain.hash_at(1).unwrap()).unwrap().unwrap().transactions[0].clone();
    assert_eq!(n.node.submit_transaction(cb), Err(MempoolError::Coinbase));
    // Rantai induk-anak: anak membayar lebih mahal, tetapi tetap setelah induk di blok.
    let parent = mk(1, min);
    let child = pay(&id, &[(OutPoint { txid: parent.txid(), index: 0 }, parent.outputs[0])], &k, &[(COIN, &k)]);
    n.node.submit_transaction(parent.clone()).unwrap();
    n.node.submit_transaction(child.clone()).unwrap();
    let (sel, _) = n.node.mempool.select(1_000_000);
    let pos = |t: &Transaction| sel.iter().position(|x| x.txid() == t.txid()).unwrap();
    assert!(pos(&parent) < pos(&child));
    let (sel, _) = n.node.mempool.select(size as usize);
    assert_eq!(sel.len(), 1);

    // Mempool penuh: hanya tarif lebih tinggi yang bisa mengusir.
    let mut pool = Mempool::with_limit(size as usize * 2);
    pool.add(&n.node.chain, mk(2, min * 2)).unwrap();
    let low = pool.add(&n.node.chain, mk(3, min)).unwrap();
    assert_eq!(pool.add(&n.node.chain, mk(4, min)), Err(MempoolError::Full));
    pool.add(&n.node.chain, mk(4, min * 3)).unwrap();
    assert!(!pool.contains(&low));
    assert_eq!((pool.len(), pool.bytes()), (2, size as usize * 2));
    // Semua yang dipilih benar-benar sah di blok.
    n.mine(&k, "akhir");
    assert!(n.node.mempool.is_empty());
}

fn sample_block() -> Vec<u8> {
    use std::sync::OnceLock;
    static B: OnceLock<Vec<u8>> = OnceLock::new();
    B.get_or_init(|| {
        let mut n = Net::new();
        let id = n.params().genesis_hash;
        let c = coinbase_out(&n.mine(&key(0), "a"));
        n.mine_many(&key(0), "a", 3);
        n.node.submit_transaction(pay(&id, &[c], &key(0), &[(9 * COIN, &key(1))])).unwrap();
        n.mine(&key(0), "b").encode()
    })
    .clone()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(20_000))]

    /// Data dari jaringan tidak boleh membuat pembaca panik, dan enkode harus kanonik.
    #[test]
    fn dekode_byte_acak(raw in prop::collection::vec(any::<u8>(), 0..400)) {
        if let Ok(b) = Block::decode(&raw) { prop_assert_eq!(b.encode(), raw.clone()); }
        if let Ok(t) = Transaction::decode(&raw) { prop_assert_eq!(t.encode(), raw); }
    }

    #[test]
    fn dekode_blok_bermutasi(at: prop::sample::Index, v: u8, cut: prop::sample::Index, do_cut: bool) {
        let mut raw = sample_block();
        // Paruh kasus menyasar bagian awal, tempat semua penghitung berada.
        let i = if v % 2 == 0 { at.index(raw.len()) } else { at.index(300) };
        raw[i] = v;
        if do_cut { raw.truncate(cut.index(raw.len())); }
        if let Ok(b) = Block::decode(&raw) { prop_assert_eq!(b.encode(), raw); }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(40))]

    /// Dua node menerima blok yang sama dalam urutan berbeda, lalu harus sepakat pada
    /// ujung dengan kerja terbesar, UTXO yang identik, dan suplai yang benar.
    #[test]
    fn konvergensi_cabang_acak(ops in prop::collection::vec((0usize..3, 0usize..4), 4..20), late in 0usize..3) {
        let mut nets = [Net::new(), Net::new(), Net::new()];
        let mut all: Vec<Block> = vec![];
        for (who, sync) in ops {
            let b = nets[who].mine(&key(who as u32), &format!("n{who}"));
            all.push(b);
            if sync < 3 && sync != who {
                feed(&mut nets[sync], &all.clone());
            }
        }
        let best = nets.iter().map(|n| n.node.chain.total_work()).max().unwrap();
        feed(&mut nets[late], &all);
        prop_assert_eq!(nets[late].node.chain.total_work(), best);
        nets[late].assert_supply();
        // Node baru yang hanya mengikuti rantai aktif harus sampai pada UTXO yang sama.
        let mut fresh = Net::new();
        let tip = nets[late].node.chain.height();
        let path: Vec<_> = (1..=tip).map(|h| {
            let hash = nets[late].node.chain.hash_at(h).unwrap();
            nets[late].node.chain.block(&hash).unwrap().unwrap()
        }).collect();
        feed(&mut fresh, &path);
        same_state(&fresh, &nets[late]);
    }
}
