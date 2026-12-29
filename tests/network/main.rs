//! Tes jaringan nyata: beberapa node dalam satu proses, tersambung lewat TCP loopback.
//! "Penyerang" berbicara protokol asli memakai `transport` dan `protocol`, dari 127.0.0.x lain
//! agar pemblokiran IP dapat diperiksa.

use proptest::prelude::*;
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uang_core::{Block, Decode, Encode, Hash256, Transaction};
use uang_network::protocol::{Hello, Message, PeerAddr, Service, MAX_ADDRS, MAX_HEADERS, PROTOCOL_VERSION};
use uang_network::transport::{handshake, SecureReader, SecureWriter};
use uang_network::{unix_now, NetConfig, Network};
use uang_node::Node;
use uang_tests::{coinbase_out, key, params, pay, solve, solve_header, TempDir};

static RUN: AtomicBool = AtomicBool::new(false);
const SEC: Duration = Duration::from_secs(1);

fn config() -> NetConfig {
    NetConfig {
        listen: Some("127.0.0.1:0".parse().unwrap()),
        allow_private: true,
        discover: false,
        max_per_ip: 100,
        max_per_group: 100,
        poll_interval: SEC,
        block_timeout: 2 * SEC,
        ..NetConfig::default()
    }
}
struct TestNode {
    net: Network,
    _dir: TempDir,
}
impl TestNode {
    fn new(cfg: NetConfig) -> Self {
        let dir = TempDir::new();
        Self { net: Network::start(Node::open(params(), &dir.0).unwrap(), cfg).unwrap(), _dir: dir }
    }
    fn addr(&self) -> SocketAddr {
        self.net.local_addr().unwrap()
    }
    fn template(&self, tag: &str) -> Block {
        self.net.with_node(|n| n.block_template(key(1).address(), tag.as_bytes().to_vec(), unix_now()))
    }
    fn mine(&self, tag: &str) -> Block {
        let b = solve(&params(), self.template(tag));
        self.net.submit_block(b.clone()).unwrap();
        b
    }
    fn mine_many(&self, tag: &str, n: usize) -> Vec<Block> {
        (0..n).map(|_| self.mine(tag)).collect()
    }
    fn tip(&self) -> Hash256 {
        self.net.with_node(|n| n.chain.tip().0)
    }
    fn height(&self) -> u32 {
        self.net.with_node(|n| n.chain.height())
    }
    fn peers(&self) -> usize {
        self.net.health().peers.len()
    }
}
fn nodes(n: usize) -> Vec<TestNode> {
    (0..n).map(|_| TestNode::new(config())).collect()
}
#[track_caller]
fn wait(what: &str, f: impl Fn() -> bool) {
    let end = Instant::now() + 40 * SEC;
    while !f() {
        assert!(Instant::now() < end, "waktu habis menunggu: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}
#[track_caller]
fn wait_same_tip(v: &[&TestNode], tip: Hash256) {
    wait("semua node di ujung yang sama", || v.iter().all(|n| n.tip() == tip));
}

/// Peer buatan yang mengendalikan setiap pesan.
struct Raw {
    r: SecureReader,
    w: SecureWriter,
    ip: IpAddr,
}
impl Raw {
    fn try_connect(to: SocketAddr, last_octet: u8) -> std::io::Result<Self> {
        let ip = IpAddr::from([127, 0, 0, last_octet]);
        let s = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None)?;
        s.bind(&SocketAddr::new(ip, 0).into())?;
        s.connect(&to.into())?;
        let (mut r, mut w) = handshake(TcpStream::from(s), true, &params().genesis_hash, 5 * SEC, &RUN)?;
        w.write(&Message::Hello(hello()).encode())?;
        r.read(5 * SEC, 5 * SEC, &RUN)?;
        Ok(Self { r, w, ip })
    }
    fn connect(to: &TestNode, last_octet: u8) -> Self {
        Self::try_connect(to.addr(), last_octet).unwrap()
    }
    fn send(&mut self, m: &Message) {
        let _ = self.w.write(&m.encode());
    }
    fn recv(&mut self, wait: Duration) -> Option<Message> {
        self.r.read(wait, 5 * SEC, &RUN).ok().map(|raw| Message::decode(&raw).unwrap())
    }
    /// Baca sampai menemukan pesan yang dicari.
    fn until<T>(&mut self, mut f: impl FnMut(Message) -> Option<T>) -> T {
        let end = Instant::now() + 20 * SEC;
        while Instant::now() < end {
            if let Some(t) = self.recv(5 * SEC).and_then(&mut f) {
                return t;
            }
        }
        panic!("pesan yang ditunggu tidak datang");
    }
    #[track_caller]
    fn assert_banned(&mut self, by: &TestNode) {
        wait("peer jahat diblokir", || by.net.is_banned(self.ip));
        while self.recv(5 * SEC).is_some() {}
        let octet = self.ip.to_string().rsplit('.').next().unwrap().parse().unwrap();
        assert!(Self::try_connect(by.addr(), octet).is_err(), "IP yang diblokir masih bisa masuk");
    }
}
fn hello() -> Hello {
    Hello { version: PROTOCOL_VERSION, nonce: 7, height: 0, listen_port: 0, service: Service::Full }
}
/// Kabel jaringan tiruan yang bisa dicabut dan dipasang lagi.
struct Cable {
    addr: SocketAddr,
    up: Arc<AtomicBool>,
    streams: Arc<Mutex<Vec<TcpStream>>>,
}
impl Cable {
    fn new(to: SocketAddr) -> Self {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let c = Self { addr: l.local_addr().unwrap(), up: Arc::new(AtomicBool::new(true)), streams: Arc::default() };
        let (up, streams) = (c.up.clone(), c.streams.clone());
        std::thread::spawn(move || {
            for a in l.incoming().map_while(Result::ok) {
                let Some(b) = up.load(SeqCst).then(|| TcpStream::connect(to).ok()).flatten() else { continue };
                for (x, y) in [(&a, &b), (&b, &a)] {
                    let (mut x, mut y) = (x.try_clone().unwrap(), y.try_clone().unwrap());
                    std::thread::spawn(move || {
                        let _ = std::io::copy(&mut x, &mut y);
                        let _ = y.shutdown(Shutdown::Both);
                    });
                }
                streams.lock().unwrap().extend([a, b]);
            }
        });
        c
    }
    fn set(&self, up: bool) {
        self.up.store(up, SeqCst);
        if !up {
            self.streams.lock().unwrap().drain(..).for_each(|s| drop(s.shutdown(Shutdown::Both)));
        }
    }
}
/// Rantai terpisah yang ditambang tanpa jaringan.
fn private_chain(tag: &str, n: usize) -> Vec<Block> {
    TestNode::new(NetConfig { listen: None, ..config() }).mine_many(tag, n)
}

// ---- jaringan jujur ----

#[test]
fn lima_node_berantai_sinkron_dan_menyebarkan_blok() {
    let n = nodes(5);
    n[0].mine_many("awal", 30);
    // Garis lurus: 0 - 1 - 2 - 3 - 4. Tidak ada node pusat.
    for i in 1..5 {
        n[i].net.connect(n[i - 1].addr());
    }
    let all: Vec<_> = n.iter().collect();
    wait_same_tip(&all, n[0].tip());
    // Blok baru dari kedua ujung merambat ke semua node.
    n[4].mine("ekor");
    wait_same_tip(&all, n[4].tip());
    n[0].mine("kepala");
    wait_same_tip(&all, n[0].tip());
    assert_eq!(n[2].height(), 32);
    let h = n[2].net.health();
    assert_eq!(h.peers.len(), 2);
    assert!(h.peers.iter().all(|p| p.score == 0), "{h:?}");
    wait("latensi terukur", || n[2].net.health().peers.iter().all(|p| p.latency > Duration::ZERO));
}

#[test]
fn sinkronisasi_lebih_dari_satu_kelompok_header() {
    let n = nodes(3);
    let count = MAX_HEADERS + 120;
    n[0].mine_many("panjang", count);
    n[1].net.connect(n[0].addr());
    wait("node 1 mengejar", || n[1].height() == count as u32);
    // Node 2 mengunduh dari dua sumber sekaligus.
    n[2].net.connect(n[0].addr());
    n[2].net.connect(n[1].addr());
    wait_same_tip(&[&n[1], &n[2]], n[0].tip());
    let h = n[2].net.health();
    assert!(h.peers.iter().all(|p| p.score == 0 && p.bytes_in > 50_000), "{h:?}");
}

#[test]
fn partisi_pulih_sendiri_dan_transaksi_kembali() {
    let mut n = nodes(2);
    let cable = Cable::new(n[1].addr());
    // Satu-satunya jalur antara kiri {0,1} dan kanan {2,3} adalah kabel ini.
    n.push(TestNode::new(NetConfig { peers: vec![cable.addr], ..config() }));
    n.push(TestNode::new(NetConfig { peers: vec![n[2].addr()], ..config() }));
    n[1].net.connect(n[0].addr());
    let all: Vec<_> = n.iter().collect();
    let first = n[0].mine_many("bersama", 5);
    wait_same_tip(&all, n[0].tip());

    cable.set(false);
    wait("terputus", || n[1].peers() == 1 && n[2].peers() == 1);
    // Sisi kiri memasukkan transaksi ke bloknya, tetapi kerjanya lebih sedikit.
    let tx = pay(&params().genesis_hash, &[coinbase_out(&first[0])], &key(1), &[(9 * 100_000_000, &key(2))]);
    n[0].net.submit_transaction(tx.clone()).unwrap();
    let left = n[0].mine("kiri");
    assert_eq!(left.transactions.len(), 2);
    wait("kiri sepakat", || n[1].tip() == left.hash());
    n[3].mine_many("kanan", 4);
    wait("kanan sepakat", || n[2].tip() == n[3].tip());
    assert_ne!(n[0].tip(), n[3].tip());

    // Kabel pulih. Tanpa perintah apa pun, semua pindah ke rantai dengan kerja terbesar.
    cable.set(true);
    wait_same_tip(&all, n[3].tip());
    // Transaksi dari cabang yang kalah kembali ke mempool dan bisa ditambang.
    assert!(n[0].net.with_node(|x| x.mempool.contains(&tx.txid())));
    assert!(n[0].mine("setelah").transactions.iter().any(|t| t.txid() == tx.txid()));
    wait_same_tip(&all, n[0].tip());
    assert!(all.iter().flat_map(|x| x.net.health().peers).all(|p| p.score == 0));
}

#[test]
fn transaksi_menyebar_lalu_ditambang_node_lain() {
    let n = nodes(3);
    n[1].net.connect(n[0].addr());
    n[2].net.connect(n[1].addr());
    let b = n[0].mine_many("x", 5);
    let all: Vec<_> = n.iter().collect();
    wait_same_tip(&all, n[0].tip());
    let tx = pay(&params().genesis_hash, &[coinbase_out(&b[0])], &key(1), &[(9 * 100_000_000, &key(2))]);
    let id = n[0].net.submit_transaction(tx).unwrap();
    wait("transaksi sampai", || n[2].net.with_node(|x| x.mempool.contains(&id)));
    // Node yang baru bergabung juga menerima isi mempool.
    let late = TestNode::new(config());
    late.net.connect(n[2].addr());
    wait("isi mempool sampai ke node baru", || late.net.with_node(|x| x.mempool.contains(&id)));
    let mined = n[2].mine("y");
    assert!(mined.transactions.iter().any(|t| t.txid() == id));
    wait("mempool bersih", || all.iter().all(|x| x.net.with_node(|m| m.mempool.is_empty())));
}

#[test]
fn restart_menyimpan_rantai_dan_buku_alamat() {
    let a = TestNode::new(NetConfig { discover: true, ..config() });
    a.mine_many("a", 5);
    let dir = TempDir::new();
    let cfg = NetConfig { address_file: Some(dir.0.join("peers.dat")), discover: true, seeds: vec![a.addr()], ..config() };
    let start = |cfg| Network::start(Node::open(params(), &dir.0).unwrap(), cfg).unwrap();
    let b = start(cfg.clone());
    // Alamat yang ditemukan lewat jaringan, bukan yang diberikan operator.
    let c = TestNode::new(NetConfig { discover: true, seeds: vec![a.addr()], ..config() });
    wait("B menemukan C", || b.health().peers.iter().any(|p| p.addr == c.addr()) || c.peers() >= 2);
    wait("B punya alamat dan rantai", || b.health().known_addresses > 0 && b.with_node(|n| n.chain.height()) == 5);
    b.stop(); // harus melepas kunci penyimpanan
    drop(c);
    let b = start(NetConfig { seeds: vec![], ..cfg });
    assert_eq!(b.with_node(|n| n.chain.height()), 5);
    assert!(b.health().known_addresses > 0);
}

#[test]
fn bootstrap_hanya_memperkenalkan_peer() {
    let boot = TestNode::new(NetConfig { bootstrap_only: true, discover: true, handshake_timeout: 2 * SEC, ..config() });
    let make = || TestNode::new(NetConfig { discover: true, seeds: vec![boot.addr()], ..config() });
    let n = [make(), make(), make()];
    n[0].mine_many("b", 10);
    let all: Vec<_> = n.iter().collect();
    wait_same_tip(&all, n[0].tip());
    let direct = |x: &TestNode| x.net.health().peers.iter().filter(|p| p.addr != boot.addr()).count();
    wait("sambungan langsung", || all.iter().all(|x| direct(x) >= 1));
    assert_eq!(boot.height(), 0, "bootstrap tidak menyimpan rantai");
    // Bootstrap mati; jaringan tetap berjalan.
    boot.net.stop();
    n[1].mine("tanpa bootstrap");
    wait_same_tip(&all, n[1].tip());
}

#[test]
fn sambungan_ke_diri_sendiri_dan_jaringan_lain_ditolak() {
    let a = TestNode::new(config());
    a.net.connect(a.addr());
    std::thread::sleep(SEC / 2);
    assert_eq!(a.peers(), 0);
    let s = TcpStream::connect(a.addr()).unwrap();
    assert!(handshake(s, true, &Hash256([9; 32]), 3 * SEC, &RUN).is_err());
}

// ---- peer jahat ----

#[test]
fn header_tanpa_kerja_diblokir() {
    let n = TestNode::new(config());
    let mut p = Raw::connect(&n, 11);
    let mut b = n.template("palsu");
    b.seal_roots();
    // Cari nonce yang justru TIDAK memenuhi target.
    let limit = uang_consensus::validation::verify_pow;
    let mut h = uang_consensus::PowHasher::new(params().pow);
    while limit(&b.header, &mut h).is_ok() {
        b.header.nonce += 1;
    }
    p.send(&Message::Headers(vec![b.header]));
    p.assert_banned(&n);
}

#[test]
fn blok_tidak_sah_diblokir_dan_jaringan_tidak_terpengaruh() {
    let v = nodes(2);
    v[1].net.connect(v[0].addr());
    let mut b = v[0].template("curang");
    b.transactions[0].outputs[0].value += 1; // mencetak koin dari ketiadaan
    let b = solve(&params(), b);
    let mut p = Raw::connect(&v[0], 12);
    p.send(&Message::Headers(vec![b.header]));
    p.until(|m| matches!(m, Message::GetBlocks(v) if v == [b.hash()]).then_some(()));
    p.send(&Message::Block(Box::new(b)));
    p.assert_banned(&v[0]);
    assert_eq!((v[0].height(), v[1].height()), (0, 0));
    let good = v[0].mine("jujur");
    wait_same_tip(&[&v[1]], good.hash());
}

/// Badan blok yang dirusak tidak boleh membuat blok jujur dengan header sama ikut tertolak.
#[test]
fn badan_blok_rusak_tidak_meracuni_blok_asli() {
    let v = nodes(2);
    let good = v[1].mine("asli");
    let mut p = Raw::connect(&v[0], 13);
    p.send(&Message::Headers(vec![good.header]));
    p.until(|m| matches!(m, Message::GetBlocks(_)).then_some(()));
    let mut bad = good.clone();
    bad.transactions[0].outputs[0].value -= 1;
    p.send(&Message::Block(Box::new(bad)));
    p.assert_banned(&v[0]);
    v[0].net.connect(v[1].addr());
    wait_same_tip(&[&v[0]], good.hash());
}

#[test]
fn pesan_cacat_dan_pesan_tak_diminta_diblokir() {
    let n = TestNode::new(config());
    let mut p = Raw::connect(&n, 14);
    p.w.write(&[200, 1, 2, 3]).unwrap();
    p.assert_banned(&n);

    let mut p = Raw::connect(&n, 15);
    p.send(&Message::Hello(hello()));
    p.assert_banned(&n);

    let blocks = private_chain("liar", 5);
    let mut p = Raw::connect(&n, 16);
    blocks.iter().for_each(|b| p.send(&Message::Block(Box::new(b.clone()))));
    p.assert_banned(&n);
    assert_eq!(n.height(), 0);
}

#[test]
fn tanda_tangan_palsu_diblokir_tanpa_memblokir_transaksi_asli() {
    let n = TestNode::new(config());
    let b = n.mine_many("x", 5);
    let good = pay(&params().genesis_hash, &[coinbase_out(&b[0])], &key(1), &[(9 * 100_000_000, &key(2))]);
    let mut bad = good.clone();
    bad.witnesses[0].signature[100] ^= 1;
    assert_eq!(bad.txid(), good.txid());
    let offer = |octet: u8, tx: Transaction| {
        let mut p = Raw::connect(&n, octet);
        p.send(&Message::AnnounceTx(vec![tx.txid()]));
        p.until(|m| matches!(m, Message::GetTx(_)).then_some(()));
        p.send(&Message::Tx(Box::new(tx)));
        p
    };
    offer(17, bad).assert_banned(&n);
    let _p = offer(18, good.clone());
    wait("transaksi asli diterima", || n.net.with_node(|x| x.mempool.contains(&good.txid())));
}

#[test]
fn rantai_lebih_ringan_tidak_diunduh() {
    let n = TestNode::new(config());
    n.mine_many("utama", 10);
    let low = private_chain("ringan", 9);
    let mut p = Raw::connect(&n, 19);
    p.send(&Message::Headers(low.iter().map(|b| b.header).collect()));
    p.send(&Message::Ping(77));
    p.until(|m| match m {
        Message::GetBlocks(_) => panic!("mengunduh rantai yang kerjanya lebih kecil"),
        Message::Pong(77) => Some(()),
        _ => None,
    });
    assert!(!n.net.is_banned(p.ip));
}

/// Peer menawarkan rantai berat, lalu tidak pernah mengirim bloknya.
#[test]
fn peer_yang_menahan_blok_diganti() {
    let v = nodes(2);
    let blocks = v[1].mine_many("ditahan", 20);
    let mut p = Raw::connect(&v[0], 20);
    p.send(&Message::Headers(blocks.iter().map(|b| b.header).collect()));
    p.until(|m| matches!(m, Message::GetBlocks(_)).then_some(()));
    v[0].net.connect(v[1].addr());
    wait_same_tip(&[&v[0]], v[1].tip());
    while p.recv(5 * SEC).is_some() {}
    assert!(v[0].net.health().peers.iter().all(|x| x.addr.ip() != p.ip), "peer penahan masih tersambung");
}

#[test]
fn banjir_pesan_ditahan_dan_node_tetap_melayani() {
    let v = nodes(2);
    v[1].net.connect(v[0].addr());
    wait("tersambung", || v[1].peers() == 1);
    let mut p = Raw::connect(&v[0], 21);
    let mut writer = p.w;
    writer.stream().set_write_timeout(Some(SEC)).unwrap();
    let begin = Instant::now();
    let flood = std::thread::spawn(move || {
        let (start, mut n) = (Instant::now(), 0u32);
        while start.elapsed() < 3 * SEC && writer.write(&Message::Ping(1).encode()).is_ok() {
            n += 1;
        }
        (n, writer)
    });
    // Selama dibanjiri, node tetap menyebarkan blok dengan cepat.
    for i in 0..5 {
        let (b, t) = (v[0].mine("banjir"), Instant::now());
        wait_same_tip(&[&v[1]], b.hash());
        assert!(t.elapsed() < 2 * SEC, "blok {i} terlambat {:?}", t.elapsed());
    }
    let (sent, _keep) = flood.join().unwrap();
    // Simpanan 1000 pesan, lalu 50 per detik.
    let (end, mut pongs) = (Instant::now() + 3 * SEC, 0);
    while Instant::now() < end {
        if let Ok(raw) = p.r.read(SEC / 2, SEC, &RUN) {
            pongs += u32::from(raw[0] == 2);
        }
    }
    assert!(sent > 5000, "banjir terlalu kecil: {sent}");
    let limit = 1100 + 50 * begin.elapsed().as_secs() as u32;
    assert!((1000..limit).contains(&pongs), "laju tidak dibatasi: {pongs} dari {sent}, batas {limit}");
}

/// Penyerang mengirim header ukuran besar tanpa isi dan membuka banyak jabat tangan kosong.
#[test]
fn jabat_tangan_menggantung_tidak_menghabiskan_slot() {
    let n = TestNode::new(NetConfig { max_per_ip: 3, handshake_timeout: SEC, ..config() });
    let idle: Vec<_> = (0..50).filter_map(|_| TcpStream::connect(n.addr()).ok()).collect();
    // IP lain tetap bisa masuk.
    let _p = Raw::connect(&n, 22);
    wait("IP lain masuk", || n.peers() == 1);
    drop(idle);
}

#[test]
fn batas_per_ip_menahan_sybil() {
    let n = TestNode::new(NetConfig { max_per_ip: 3, max_per_group: 5, max_inbound: 6, ..config() });
    let mut keep: Vec<Raw> = (0..10).filter_map(|_| Raw::try_connect(n.addr(), 30).ok()).collect();
    std::thread::sleep(SEC / 2);
    assert_eq!(n.peers(), 3);
    keep.extend((31..40).filter_map(|o| Raw::try_connect(n.addr(), o).ok()));
    std::thread::sleep(SEC / 2);
    assert_eq!(n.peers(), 5, "satu kelompok jaringan tidak boleh mengisi semua slot");
}

/// Eclipse: penyerang memenuhi buku alamat korban. Korban harus tetap menemukan rantai jujur.
#[test]
fn racun_buku_alamat_tidak_mengisolasi_node() {
    let honest = TestNode::new(NetConfig { discover: true, ..config() });
    honest.mine_many("jujur", 10);
    let victim = TestNode::new(NetConfig { discover: true, seeds: vec![honest.addr()], ..config() });
    for octet in 40..50 {
        let mut p = Raw::connect(&victim, octet);
        for k in 0..20u8 {
            let v = (0..MAX_ADDRS).map(|i| PeerAddr {
                addr: SocketAddr::from(([10, octet, k, i as u8], 9)),
                last_seen: unix_now(),
            });
            p.send(&Message::Addr(v.collect()));
        }
    }
    wait_same_tip(&[&victim], honest.tip());
    std::thread::sleep(SEC);
    let h = victim.net.health();
    // 10 penyerang mengirim 50.000 alamat; batas laju hanya meloloskan sekitar 260 per sambungan.
    assert!(h.known_addresses < 2700, "{}", h.known_addresses);
    honest.mine("lagi");
    wait_same_tip(&[&victim], honest.tip());
}

/// GetAddr dijawab satu kali saja per sambungan.
#[test]
fn getaddr_hanya_dijawab_sekali() {
    let n = TestNode::new(config());
    let mut p = Raw::connect(&n, 51);
    for _ in 0..5 {
        p.send(&Message::GetAddr);
    }
    p.send(&Message::Ping(5));
    let mut answers = 0;
    p.until(|m| {
        answers += u32::from(matches!(m, Message::Addr(_)));
        matches!(m, Message::Pong(5)).then_some(())
    });
    assert_eq!(answers, 1);
}

#[test]
fn pesan_yang_diubah_di_jalan_ditolak() {
    use std::io::{Read, Write};
    let (l, stop) = (std::net::TcpListener::bind("127.0.0.1:0").unwrap(), AtomicBool::new(false));
    let g = params().genesis_hash;
    let a = l.local_addr().unwrap();
    std::thread::scope(|s| {
        let server = s.spawn(|| {
            let (mut r, _w) = handshake(l.accept().unwrap().0, false, &g, 5 * SEC, &stop).unwrap();
            (r.read(5 * SEC, 5 * SEC, &stop).unwrap(), r.read(5 * SEC, 5 * SEC, &stop).is_err())
        });
        // Perantara yang meneruskan byte, lalu membalik satu bit pada pesan kedua.
        let mid = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let ma = mid.local_addr().unwrap();
        let relay = s.spawn(move || {
            let (mut c, mut u) = (mid.accept().unwrap().0, TcpStream::connect(a).unwrap());
            let (mut c2, mut u2) = (c.try_clone().unwrap(), u.try_clone().unwrap());
            std::thread::spawn(move || std::io::copy(&mut u2, &mut c2));
            let mut buf = vec![0; 16 + uang_crypto::kem::OFFER_LEN];
            c.read_exact(&mut buf).unwrap();
            u.write_all(&buf).unwrap();
            let mut frame = vec![0; 4 + 5 + 16];
            c.read_exact(&mut frame).unwrap();
            assert!(!frame.windows(5).any(|w| w == b"hallo"), "isi pesan terlihat di jalur");
            u.write_all(&frame).unwrap();
            c.read_exact(&mut frame).unwrap();
            frame[6] ^= 1;
            u.write_all(&frame).unwrap();
        });
        let (_r, mut w) = handshake(TcpStream::connect(ma).unwrap(), true, &g, 5 * SEC, &stop).unwrap();
        w.write(b"hallo").unwrap();
        w.write(b"hallo").unwrap();
        assert_eq!(server.join().unwrap(), (b"hallo".to_vec(), true));
        relay.join().unwrap();
    });
}

#[test]
fn header_berurutan_tetapi_curang_waktu_diblokir() {
    let n = TestNode::new(config());
    let mut b = n.template("t");
    b.header.timestamp = params().genesis.header.timestamp - 1;
    let b = solve_header(&params(), b);
    let mut p = Raw::connect(&n, 52);
    p.send(&Message::Headers(vec![b.header]));
    p.assert_banned(&n);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]
    /// Byte acak tidak pernah membuat dekoder panik, dan bentuk biner selalu tunggal.
    #[test]
    fn dekoder_pesan_tahan_byte_acak(tag in 0u8..16, mut raw in proptest::collection::vec(any::<u8>(), 0..600)) {
        raw.insert(0, tag);
        if let Ok(m) = Message::decode(&raw) {
            prop_assert_eq!(m.encode(), raw);
        }
    }
}

#[test]
fn semua_pesan_bolak_balik() {
    let b = params().genesis;
    let h = Hash256([3; 32]);
    let v4 = PeerAddr { addr: "1.2.3.4:5".parse().unwrap(), last_seen: 9 };
    let v6 = PeerAddr { addr: "[2400::1]:5".parse().unwrap(), last_seen: 9 };
    for m in [
        Message::Hello(hello()), Message::Ping(1), Message::Pong(2), Message::GetAddr, Message::Addr(vec![v4, v6]),
        Message::GetHeaders(vec![h]), Message::Headers(vec![b.header; 3]), Message::GetBlocks(vec![h]),
        Message::Block(Box::new(b.clone())), Message::NotFound(h), Message::AnnounceBlock(b.header),
        Message::AnnounceTx(vec![h; 2]), Message::GetTx(vec![h]), Message::Tx(Box::new(b.transactions[0].clone())),
    ] {
        assert_eq!(Message::decode(&m.encode()).unwrap(), m);
    }
    assert!(Message::decode(&Message::GetHeaders(vec![h; 65]).encode()).is_err());
}
