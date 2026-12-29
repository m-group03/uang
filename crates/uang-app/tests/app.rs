//! Aplikasi dijalankan lewat HTTP sungguhan di atas node regtest sungguhan.

use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::{Duration, Instant};
use uang_app::App;
use uang_core::{Block, Hash256, COIN};
use uang_crypto::{Address, KeyPair};
use uang_network::{unix_now, NetConfig, Network};
use uang_node::Node;
use uang_rpc::{Client, RpcServer};
use uang_tests::*;
use uang_wallet::{files, ledger::Ledger, sync::Scanner};

const SANDI: &str = "sandi yang panjang";

struct Desk {
    app: App,
    rpc: Option<RpcServer>,
    net: Arc<Network>,
    dir: TempDir,
}
impl Desk {
    fn new() -> Self {
        let dir = TempDir::new();
        let node = Node::open(params(), &dir.0.join("node")).unwrap();
        let net = Arc::new(Network::start(node, NetConfig { discover: false, ..NetConfig::default() }).unwrap());
        let rpc = Some(RpcServer::start(net.clone(), "127.0.0.1:0".parse().unwrap(), &dir.0.join("node")).unwrap());
        let app = Self::open(&dir);
        Self { app, rpc, net, dir }
    }
    fn open(dir: &TempDir) -> App {
        App::start(params(), &dir.0.join("node"), &dir.0.join("dompet"), 0).unwrap()
    }
    fn raw(&self, req: &str) -> String {
        let mut s = TcpStream::connect(self.app.addr()).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        let mut o = String::new();
        s.read_to_string(&mut o).unwrap();
        o
    }
    fn post(&self, name: &str, headers: &str, body: &str) -> String {
        self.raw(&format!("POST /api/{name} HTTP/1.1\r\nContent-Length: {}\r\n{headers}\r\n{body}", body.len()))
    }
    fn call(&self, name: &str, body: Value) -> Result<Value, String> {
        let r = self.post(name, &format!("Host: {}\r\nAuthorization: Bearer {}\r\n", self.app.addr(), self.app.token()), &body.to_string());
        let v: Value = serde_json::from_str(r.split_once("\r\n\r\n").unwrap().1).unwrap();
        if r.starts_with("HTTP/1.1 200") { Ok(v) } else { Err(v["error"].as_str().unwrap().to_owned()) }
    }
    fn state(&self) -> Value {
        self.call("keadaan", json!({})).unwrap()
    }
    /// Tunggu sampai wallet mencapai ujung dan `ok` terpenuhi.
    #[track_caller]
    fn until(&self, ok: impl Fn(&Value) -> bool) -> Value {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let s = self.state();
            if s["wallet"]["ready"] == true && s["wallet"]["height"] == s["node"]["height"] && ok(&s) {
                return s;
            }
            assert!(Instant::now() < end, "tidak tercapai: {s:#}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    fn mine(&self, to: Address) -> Block {
        let b = solve(&params(), self.net.with_node(|n| n.block_template(to, vec![], unix_now())));
        self.net.submit_block(b.clone()).unwrap();
        b
    }
    fn receive(&self) -> Address {
        let s = self.until(|_| true);
        Address::decode(s["wallet"]["receive"]["mldsa65"].as_str().unwrap(), params().hrp).unwrap()
    }
}
fn text(k: &KeyPair) -> String {
    k.address().encode(params().hrp)
}

#[test]
fn buat_terima_kirim_dan_pulihkan() {
    let d = Desk::new();
    assert_eq!(d.state()["wallet"]["state"], "belum ada");
    assert!(d.call("buat", json!({ "sandi": "pendek" })).unwrap_err().contains("minimal 8"));
    assert_eq!(d.state()["wallet"]["state"], "belum ada", "kata sandi yang ditolak tidak meninggalkan berkas");
    let phrase = d.call("buat", json!({ "sandi": SANDI })).unwrap().as_str().unwrap().to_owned();
    assert_eq!(phrase.split(' ').count(), 24);
    assert!(d.call("buat", json!({ "sandi": SANDI })).unwrap_err().contains("tidak akan ditimpa"));
    assert!(d.call("frasa", json!({ "sandi": "bukan sandinya" })).unwrap_err().contains("kata sandi salah"));
    assert_eq!(d.call("frasa", json!({ "sandi": SANDI })).unwrap(), phrase);

    let first = d.receive();
    d.mine(first);
    assert_eq!(d.until(|s| s["wallet"]["balance"]["total"] != 0)["wallet"]["balance"]["immature"], 10 * COIN);
    assert_ne!(d.receive(), first, "alamat terpakai tidak ditawarkan lagi");
    for _ in 0..3 {
        d.mine(key(9).address());
    }
    d.until(|s| s["wallet"]["balance"]["spendable"] == 10 * COIN);

    let to = text(&key(5));
    for (body, why) in [
        (json!({ "ke": "ruang1salah", "jumlah": "1", "tarif": 10 }), "alamat"),
        (json!({ "ke": to, "jumlah": "1,5", "tarif": 10 }), "jumlah tidak sah"),
        (json!({ "ke": to, "jumlah": "-1", "tarif": 10 }), "jumlah tidak sah"),
        (json!({ "ke": to, "jumlah": "10", "tarif": 10 }), "saldo tidak cukup"),
        (json!({ "ke": to, "jumlah": "1", "tarif": 5000 }), "melebihi batas"),
        (json!({ "ke": to, "jumlah": 1, "tarif": 10 }), "jumlah wajib"),
    ] {
        let e = d.call("siapkan", body).unwrap_err();
        assert!(e.contains(why), "{e}");
    }
    let old = d.call("siapkan", json!({ "ke": to, "jumlah": "1", "tarif": 10 })).unwrap();
    let draft = d.call("siapkan", json!({ "ke": to, "jumlah": "2.5", "tarif": 10 })).unwrap();
    assert_eq!((&draft["to"], &draft["amount"], &draft["own"]), (&json!(to), &json!(5 * COIN / 2), &json!(false)));
    assert!(d.call("kirim", json!({ "id": old["id"], "sandi": SANDI })).unwrap_err().contains("tidak berlaku"), "hanya draf yang terakhir dilihat");
    assert!(d.call("kirim", json!({ "id": draft["id"], "sandi": "bukan sandinya" })).unwrap_err().contains("kata sandi salah"));
    assert_eq!(d.net.with_node(|n| n.mempool.len()), 0);
    // Klik ganda: hanya satu yang boleh terkirim.
    let two: Vec<_> = std::thread::scope(|s| {
        let t: Vec<_> = (0..2).map(|_| s.spawn(|| d.call("kirim", json!({ "id": draft["id"], "sandi": SANDI })))).collect();
        t.into_iter().map(|t| t.join().unwrap()).collect()
    });
    assert_eq!(two.iter().filter(|r| r.is_ok()).count(), 1, "{two:?}");
    let sent = two.iter().find_map(|r| r.as_ref().ok()).unwrap();
    assert_eq!((d.net.with_node(|n| n.mempool.len()), &sent["peers"]), (1, &json!(0)));
    // Koinnya langsung terpakai di tampilan.
    let w = &d.state()["wallet"];
    assert_eq!((&w["history"][0]["txid"], &w["balance"]["spendable"]), (&sent["txid"], &json!(0)));
    d.mine(key(9).address());
    let left = 10 * COIN - draft["total"].as_u64().unwrap();
    let s = d.until(|s| s["wallet"]["balance"]["spendable"] == left);
    let paid = d.net.with_node(|n| {
        let b = n.chain.block(&n.chain.tip().0).unwrap().unwrap();
        b.transactions[1].outputs.iter().filter(|o| o.lock == key(5).address()).map(|o| o.value).sum::<u64>()
    });
    assert_eq!(paid, 5 * COIN / 2);
    assert_eq!(s["wallet"]["history_count"], 2);
    assert_eq!((&s["wallet"]["history"][0]["confirmations"], &s["wallet"]["history"][1]["confirmations"]), (&json!(1), &json!(5)));

    // Tidak ada rahasia yang tersimpan di luar berkas terenkripsi.
    let word = phrase.split(' ').take(3).collect::<Vec<_>>().join(" ");
    for f in std::fs::read_dir(&d.dir.0).unwrap().map(|f| f.unwrap().path()).filter(|p| p.is_file()) {
        let raw = std::fs::read(&f).unwrap();
        assert!(!raw.windows(word.len()).any(|w| w == word.as_bytes()), "{}", f.display());
    }

    // Wallet hilang, lalu dipulihkan dari frasa di aplikasi yang dibuka ulang.
    let Desk { app, rpc, net, dir } = d;
    drop(app);
    let wallet = dir.0.join("dompet");
    std::fs::remove_file(&wallet).unwrap();
    std::fs::remove_file(files::list_path(&wallet)).unwrap();
    let d = Desk { app: Desk::open(&dir), rpc, net, dir };
    assert!(d.call("pulihkan", json!({ "frasa": "satu dua", "sandi": SANDI })).unwrap_err().contains("harus 24 kata"));
    d.call("pulihkan", json!({ "frasa": phrase.to_uppercase(), "sandi": "sandi yang lain" })).unwrap();
    d.until(|s| s["wallet"]["balance"]["total"] == left);

    // Daftar alamat hilang: berkas kunci cukup untuk membuatnya lagi.
    let Desk { app, rpc, net, dir } = d;
    drop(app);
    std::fs::remove_file(files::list_path(&wallet)).unwrap();
    let d = Desk { app: Desk::open(&dir), rpc, net, dir };
    assert_eq!(d.state()["wallet"]["state"], "tanpa daftar");
    d.call("tambah-alamat", json!({ "sandi": "sandi yang lain" })).unwrap();
    let s = d.until(|s| s["wallet"]["balance"]["total"] == left);
    assert_eq!(s["wallet"]["addresses_left"], 199);
    d.call("tambah-alamat", json!({ "sandi": "sandi yang lain" })).unwrap();
    assert_eq!(d.until(|s| s["wallet"]["balance"]["total"] == left)["wallet"]["addresses_left"], 399);

    // Kirim semua mengosongkan wallet.
    let draft = d.call("siapkan", json!({ "ke": to, "jumlah": "semua", "tarif": 10 })).unwrap();
    assert_eq!(draft["total"], left);
    d.call("kirim", json!({ "id": draft["id"], "sandi": "sandi yang lain" })).unwrap();
    d.until(|s| s["wallet"]["balance"]["total"] == 0);
}

#[test]
fn hanya_halaman_sendiri_yang_boleh_memanggil() {
    let d = Desk::new();
    let (host, token) = (d.app.addr(), d.app.token().to_owned());
    let auth = format!("Authorization: Bearer {token}\r\n");
    let status = |h: &str| d.post("keadaan", h, "{}").split(' ').nth(1).unwrap().to_owned();
    assert_eq!(status(&format!("Host: {host}\r\n{auth}")), "200");
    assert_eq!(status(&format!("Host: {host}\r\nOrigin: http://{host}\r\n{auth}")), "200");
    assert_eq!(status(&format!("Host: {host}\r\n")), "401");
    assert_eq!(status(&format!("Host: {host}\r\nAuthorization: Bearer {}\r\n", "0".repeat(64))), "401");
    assert_eq!(status(&format!("Host: jahat.example\r\n{auth}")), "403", "DNS rebinding");
    assert_eq!(status(&format!("Host: {host}\r\nOrigin: http://jahat.example\r\n{auth}")), "403");
    assert_eq!(status(&format!("Host: {host}\r\nOrigin: http://127.0.0.1:1\r\n{auth}")), "403", "halaman lain di komputer yang sama");
    assert_eq!(status(&format!("Host: {host}\r\nOrigin: null\r\n{auth}")), "403");
    assert!(d.raw(&format!("GET /api/keadaan HTTP/1.1\r\nHost: {host}\r\n{auth}\r\n")).starts_with("HTTP/1.1 404"));
    assert!(d.raw("GET / HTTP/1.1\r\nHost: jahat.example\r\n\r\n").starts_with("HTTP/1.1 403"));
    for path in ["/", "/menambang", "/wallet.js", "/umum.js", "/menambang.js", "/gaya.css", "/dasar.css", "/ikon.svg"] {
        let r = d.raw(&format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n\r\n"));
        assert!(r.starts_with("HTTP/1.1 200"), "{path}");
        assert!(r.contains("default-src 'none'") && r.contains("frame-ancestors 'none'") && r.contains("no-store"));
        assert!(!r.contains(&token) && !r.contains("Access-Control"), "{path}");
        let body = r.split_once("\r\n\r\n").unwrap().1;
        assert!(!body.contains("https://") && !body.contains("innerHTML") && !body.contains("<script>") && !body.contains("style="), "{path}");
    }
    let good = format!("Host: {host}\r\n{auth}");
    assert!(d.post("keadaan", &good, "[]").starts_with("HTTP/1.1 400"));
    assert!(d.post("keadaan", &good, "{").starts_with("HTTP/1.1 400"));
    assert!(d.post("tidak-ada", &good, "{}").starts_with("HTTP/1.1 422"));
    assert!(d.raw(&format!("POST /api/keadaan HTTP/1.1\r\n{good}Content-Length: 99999\r\n\r\n")).starts_with("HTTP/1.1 413"));
}

#[test]
fn menambang_berhenti_dan_pulih_saat_node_kembali() {
    let mut d = Desk::new();
    let start = |to: &str, n: u64| d.call("tambang", json!({ "alamat": to, "thread": n }));
    assert!(start("", 1).unwrap_err().contains("belum ada wallet"));
    assert!(start("ruang1salah", 1).is_err());
    assert!(start(&text(&key(3)), 0).is_err() && start(&text(&key(3)), 100_000).is_err());
    start(&text(&key(3)), 1).unwrap();
    assert!(start(&text(&key(3)), 1).unwrap_err().contains("sudah berjalan"));
    let found = |d: &Desk, n: u64| {
        let end = Instant::now() + Duration::from_secs(20);
        while d.state()["mining"]["found"].as_u64().unwrap() < n {
            assert!(Instant::now() < end, "{:#}", d.state()["mining"]);
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    found(&d, 5);

    // Node mati di tengah jalan: halaman tetap hidup dan mengatakannya, lalu lanjut sendiri.
    let at = d.dir.0.join("node");
    d.rpc.take().unwrap().stop();
    let end = Instant::now() + Duration::from_secs(20);
    while d.state()["mining"]["waiting"] == "" {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(d.state()["node"]["error"].is_string());
    let before = d.state()["mining"]["found"].as_u64().unwrap();
    d.rpc = Some(RpcServer::start(d.net.clone(), "127.0.0.1:0".parse().unwrap(), &at).unwrap());
    found(&d, before + 3);

    d.call("berhenti", json!({})).unwrap();
    let (s, height) = (d.state(), d.net.with_node(|n| n.chain.height()));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(d.net.with_node(|n| n.chain.height()), height, "masih menambang setelah dihentikan");
    let m = &s["mining"];
    assert_eq!((m["running"].as_bool(), m["found"].as_u64()), (Some(false), Some(u64::from(height))));
    assert_eq!(m["reward"], u64::from(height) * 10 * COIN);
    let all = d.net.with_node(|n| (1..=height).all(|h| n.chain.block(&n.chain.hash_at(h).unwrap()).unwrap().unwrap().transactions[0].outputs[0].lock == key(3).address()));
    assert!(all, "hadiah masuk ke alamat yang dipilih");
}

/// Pemindaian bertahap harus selalu sama dengan pemindaian penuh, juga setelah reorganisasi
/// yang lebih dalam daripada semua titik pulih.
#[test]
fn pemindaian_bertahap_mengikuti_reorganisasi() {
    let d = Desk::new();
    let s = uang_wallet::Signer::new(uang_crypto::MasterSeed::from_bytes([7; 32]));
    let list = Arc::new(uang_wallet::watch::WatchList::generate(&s, 40, 1));
    let own: Vec<_> = list.account(uang_crypto::SigAlg::MlDsa65, 0).map(|x| x.1).collect();
    let c = Client::from_data_dir(&d.dir.0.join("node")).unwrap();
    let mut scan = Scanner::new(list.clone(), params().coinbase_maturity);
    let t0 = params().genesis.header.timestamp;
    // Dua rantai terpisah dari genesis yang sama; node beralih ke yang lebih berat.
    let mut chains = [Net::new(), Net::new()];
    chains.iter_mut().for_each(|n| n.now = t0);
    let grow = |n: &mut Net, k: usize, who: usize| -> Vec<Block> {
        (0..k)
            .map(|i| {
                n.now += 1;
                let to = if (i + who).is_multiple_of(7) { own[(i / 7 + who) % 30] } else { key(who as u32).address() };
                let b = solve(&params(), n.node.block_template(to, vec![who as u8], n.now));
                n.node.submit_block(b.clone(), n.now).unwrap();
                b
            })
            .collect()
    };
    let mut check = |why: &str| {
        scan.update(&c, |_| true).unwrap();
        let got = scan.view(&c).unwrap();
        let mut want = Ledger::new(list.clone(), params().coinbase_maturity);
        d.net.with_node(|n| (0..=n.chain.height()).for_each(|h| want.apply_block(&n.chain.block(&n.chain.hash_at(h).unwrap()).unwrap().unwrap())));
        assert_eq!((got.height(), got.balance(), &got.history, got.spendable()), (want.height(), want.balance(), &want.history, want.spendable()), "{why}");
    };
    // Cabang yang ditahan karena terlalu dalam disetujui pemilik node.
    let approve = |tip: Hash256| if d.net.with_node(|n| n.chain.tip().0) != tip { c.call("approvebranch", json!({ "hash": tip.to_string() })).unwrap(); };
    check("genesis");
    let [a, b] = &mut chains;
    for (n, (who, k)) in [(1, 130), (2, 131), (1, 60), (2, 420), (1, 700)].into_iter().enumerate() {
        let blocks = grow(if who == 1 { &mut *a } else { &mut *b }, k, who);
        let tip = blocks.last().unwrap().hash();
        for x in blocks {
            d.net.submit_block(x).unwrap();
        }
        approve(tip);
        assert_eq!(d.net.with_node(|n| n.chain.tip().0), tip, "rantai harus berpindah di langkah {n}");
        check(&format!("langkah {n}"));
    }
    // Cabang pendek: sebagian riwayat tetap, sebagian diganti.
    for (cut, k) in [(30, 31), (150, 160)] {
        let mut fork = Net::new();
        let old: Vec<_> = d.net.with_node(|n| (1..=n.chain.height() - cut).map(|h| n.chain.block(&n.chain.hash_at(h).unwrap()).unwrap().unwrap()).collect());
        for x in old {
            fork.now = x.header.timestamp;
            fork.node.submit_block(x, fork.now).unwrap();
        }
        let blocks = grow(&mut fork, k, 3 + cut as usize % 7);
        let tip = blocks.last().unwrap().hash();
        blocks.into_iter().for_each(|x| drop(d.net.submit_block(x).unwrap()));
        approve(tip);
        assert_eq!(d.net.with_node(|n| n.chain.tip().0), tip);
        check(&format!("cabang {cut}"));
    }
}
