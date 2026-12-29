//! Penyimpanan di disk: buka ulang cepat, mati mendadak, pemangkasan, dan mode arsip.

use proptest::prelude::*;
use uang_core::{Block, OutPoint, COIN};
use uang_node::chain_manager::{Accepted, ChainError, Options};
use uang_node::Node;
use uang_storage::{StorageError, Touch};
use uang_tests::*;

const STATE: &str = "state.redb";

fn reopen(n: Net, o: Options) -> Result<Net, ChainError> {
    let Net { node, dir, now } = n;
    drop(node);
    Node::open_with(params(), &dir.0, o).map(|node| Net { node, dir, now })
}
fn state(n: &Net) -> impl PartialEq + std::fmt::Debug {
    (n.node.chain.tip().0, n.node.chain.utxo_snapshot().unwrap(), n.node.chain.audit().unwrap())
}
/// Rantai dengan transaksi, kembalian, dan dua cabang.
fn busy_chain(tag: &str, n: usize) -> (Net, Vec<Block>) {
    let mut net = Net::new();
    let id = net.params().genesis_hash;
    let mut blocks = net.mine_many(&key(0), tag, 4);
    for i in 0..n {
        let tx = pay(&id, &[coinbase_out(&blocks[i])], &key(0), &[(4 * COIN, &key(1)), (5 * COIN, &key(0))]);
        net.node.submit_transaction(tx).unwrap();
        blocks.push(net.mine(&key(0), tag));
    }
    (net, blocks)
}

#[test]
fn buka_ulang_sama_dengan_bangun_ulang() {
    let (net, _) = busy_chain("a", 6);
    let want = format!("{:?}", state(&net));
    let net = reopen(net, Options::default()).unwrap();
    assert_eq!(format!("{:?}", state(&net)), want);
    let net = reopen(net, Options { reindex: true, ..Options::default() }).unwrap();
    assert_eq!(format!("{:?}", state(&net)), want);
    // Basis data hilang sama sekali: dibangun ulang dari log.
    let Net { node, dir, now } = net;
    drop(node);
    std::fs::remove_file(dir.0.join(STATE)).unwrap();
    let net = Net { node: Node::open(params(), &dir.0).unwrap(), dir, now };
    assert_eq!(format!("{:?}", state(&net)), want);
}

/// Basis data tertinggal dari log di titik mana pun, seperti setelah mati mendadak.
#[test]
fn basis_data_tertinggal_dikejar_dari_log() {
    let (src, blocks) = busy_chain("a", 5);
    let (_, side) = busy_chain("b", 7);
    let mut net = Net::new();
    net.now = src.now + 10_000;
    let mut copies = vec![];
    for b in blocks.iter().chain(&side) {
        net.node.submit_block(b.clone(), net.now).unwrap();
        net.node.chain.flush().unwrap();
        copies.push(std::fs::read(net.dir.0.join(STATE)).unwrap());
    }
    assert_eq!(net.node.chain.tip().0, side.last().unwrap().hash());
    let want = format!("{:?}", state(&net));
    for old in copies {
        let Net { node, dir, now } = net;
        drop(node);
        std::fs::write(dir.0.join(STATE), old).unwrap();
        net = Net { node: Node::open(params(), &dir.0).unwrap(), dir, now };
        assert_eq!(format!("{:?}", state(&net)), want);
    }
}

#[test]
fn log_yang_lebih_pendek_atau_hilang_terdeteksi() {
    let (net, _) = busy_chain("a", 2);
    let Net { node, dir, .. } = net;
    drop(node);
    let log = dir.0.join("blocks-00000.log");
    let full = std::fs::read(&log).unwrap();
    std::fs::write(&log, &full[..full.len() / 2]).unwrap();
    assert!(matches!(Node::open(params(), &dir.0), Err(ChainError::Storage(StorageError::State(_)))));
    std::fs::remove_file(&log).unwrap();
    assert!(matches!(Node::open(params(), &dir.0), Err(ChainError::Storage(StorageError::State(_)))));
    // Basis data yang isinya sampah ditolak, lalu dapat dibangun ulang.
    std::fs::write(&log, &full).unwrap();
    std::fs::write(dir.0.join(STATE), vec![7u8; 8192]).unwrap();
    assert!(Node::open(params(), &dir.0).is_err());
    let node = Node::open_with(params(), &dir.0, Options { reindex: true, ..Options::default() }).unwrap();
    assert_eq!(node.chain.height(), 6);
}

#[test]
fn direktori_dikunci_dan_tata_letak_lama_dipindahkan() {
    let (net, _) = busy_chain("a", 2);
    assert!(matches!(Node::open(params(), &net.dir.0), Err(ChainError::Storage(StorageError::Locked))));
    let tip = net.node.chain.tip().0;
    let Net { node, dir, .. } = net;
    drop(node);
    std::fs::remove_file(dir.0.join(STATE)).unwrap();
    std::fs::rename(dir.0.join("blocks-00000.log"), dir.0.join("blocks.log")).unwrap();
    assert_eq!(Node::open(params(), &dir.0).unwrap().chain.tip().0, tip);
}

#[test]
fn pangkas_menghapus_blok_lama_tetapi_tetap_memvalidasi() {
    let small = Options { segment_bytes: 3000, prune: Some(0), ..Options::default() };
    let mut net = reopen(Net::new(), small.clone()).unwrap();
    let first = net.mine_many(&key(0), "a", 120);
    let keep = params().park_depth * 2;
    let c = &mut net.node.chain;
    assert!(matches!(c.block(&first[0].hash()), Err(ChainError::Storage(StorageError::Pruned))));
    assert!(c.block(&first[119 - keep as usize].hash()).unwrap().is_some(), "blok dalam batas reorganisasi disimpan");
    assert!(c.header(&first[0].hash()).is_some());
    let files = std::fs::read_dir(&net.dir.0).unwrap().count();
    assert!(files < 25, "{files}");
    let want = format!("{:?}", state(&net));
    let mut net = reopen(net, small.clone()).unwrap();
    assert_eq!(format!("{:?}", state(&net)), want);
    // Koin dari blok yang sudah dihapus masih bisa dibelanjakan.
    let tx = pay(&params().genesis_hash, &[coinbase_out(&first[0])], &key(0), &[(9 * COIN, &key(1))]);
    net.node.submit_transaction(tx).unwrap();
    assert_eq!(net.mine(&key(0), "b").transactions.len(), 2);
    let e = reopen(net, Options { reindex: true, ..small });
    assert!(matches!(e, Err(ChainError::Storage(StorageError::State(_)))));
}

#[test]
fn arsip_menemukan_transaksi_dan_riwayat_melewati_reorganisasi() {
    let mut net = reopen(Net::new(), Options { archive: true, reindex: true, ..Options::default() }).unwrap();
    let (src, blocks) = busy_chain("a", 3);
    net.now = src.now + 10_000;
    for b in &blocks {
        net.node.submit_block(b.clone(), net.now).unwrap();
    }
    let tx = &blocks[5].transactions[1];
    let c = &mut net.node.chain;
    let (b, n) = c.find_tx(&tx.txid()).unwrap().unwrap();
    assert_eq!((b.hash(), n), (blocks[5].hash(), 1));
    let h = c.history(&key(1).address(), 0, 10).unwrap();
    assert_eq!(h, [6, 5, 4].map(|i: u32| Touch { height: i + 1, txid: blocks[i as usize].transactions[1].txid(), delta: 4 * COIN as i64 }));
    assert_eq!(c.history(&key(1).address(), 1, 1).unwrap(), h[1..2]);
    // Cabang yang lebih berat tanpa transaksi itu: indeks harus ikut mundur.
    let mut other = Net::new();
    for b in other.mine_many(&key(5), "lain", 8) {
        net.node.submit_block(b, net.now).unwrap();
    }
    assert_eq!(net.node.chain.find_tx(&tx.txid()).unwrap(), None);
    assert_eq!(net.node.chain.balance(&key(1).address()).unwrap(), (0, 0));
    assert!(net.node.chain.history(&key(1).address(), 0, 10).unwrap().is_empty());
    assert_eq!(net.node.chain.history(&key(5).address(), 0, 99).unwrap().len(), 8);
    assert!(matches!(reopen(net, Options::default()), Err(ChainError::Storage(StorageError::State(_)))), "mode berbeda ditolak");
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(12))]
    /// Urutan kedatangan blok dari tiga cabang dan titik buka ulang diacak. Hasilnya harus sama
    /// dengan node yang hanya menerima cabang pemenang.
    #[test]
    fn urutan_acak_dan_buka_ulang(picks in proptest::collection::vec((0usize..3, 0u8..10), 60)) {
        let chains: Vec<_> = [("x", 2), ("y", 4), ("z", 6)].map(|(t, n)| busy_chain(t, n).1).into();
        let mut next = [0usize; 3];
        let mut net = Net::new();
        net.now += 1_000_000;
        for (c, dice) in picks.into_iter().chain((0..3).flat_map(|c| (0..10).map(move |_| (c, 5)))) {
            if let Some(b) = chains[c].get(next[c]) {
                next[c] += 1;
                net.node.submit_block(b.clone(), net.now).unwrap();
            }
            if dice == 0 {
                net = reopen(net, Options::default()).unwrap();
            }
        }
        let mut clean = Net::new();
        clean.now += 1_000_000;
        for b in &chains[2] {
            clean.node.submit_block(b.clone(), clean.now).unwrap();
        }
        prop_assert_eq!(format!("{:?}", state(&net)), format!("{:?}", state(&clean)));
    }
}

/// Penyambungan yang gagal di tengah reorganisasi tidak meninggalkan jejak di disk.
#[test]
fn reorganisasi_gagal_dibatalkan_di_disk() {
    let (mut net, _) = busy_chain("a", 1);
    let before = format!("{:?}", state(&net));
    let mut evil = Net::new();
    let good = evil.mine_many(&key(2), "jahat", 6);
    let ghost = OutPoint { txid: good[0].hash(), index: 0 };
    // Umpankan sampai kerjanya sama, lalu blok buruk yang membuatnya lebih berat.
    net.now += 100_000;
    for b in &good[..5] {
        assert_eq!(net.node.submit_block(b.clone(), net.now).unwrap(), Accepted::SideChain);
    }
    let mut b6 = good[5].clone();
    b6.transactions.push(pay(&params().genesis_hash, &[(ghost, coinbase_out(&good[0]).1)], &key(2), &[(COIN, &key(3))]));
    let b6 = solve(&params(), b6);
    assert!(matches!(net.node.submit_block(b6.clone(), net.now), Err(ChainError::KnownInvalid)));
    assert_eq!(format!("{:?}", state(&net)), before);
    let mut net = reopen(net, Options::default()).unwrap();
    assert_eq!(format!("{:?}", state(&net)), before);
    assert!(matches!(net.node.submit_block(b6, net.now), Err(ChainError::KnownInvalid)), "tanda tidak sah bertahan");
}

/// Pengukuran, bukan tes: `cargo test --release -p uang-tests --test integration ukur -- --ignored --nocapture`
#[test]
#[ignore = "pengukuran"]
fn ukur_waktu_buka_ulang() {
    let mut net = Net::new();
    let mut last = 0;
    for n in [2_000, 20_000] {
        net.mine_many(&key(0), "a", n - last);
        last = n;
        let t = std::time::Instant::now();
        net = reopen(net, Options::default()).unwrap();
        let open = t.elapsed();
        let t = std::time::Instant::now();
        net = reopen(net, Options { reindex: true, ..Options::default() }).unwrap();
        println!("{n} blok: buka ulang {open:?}, bangun ulang {:?}", t.elapsed());
    }
}
