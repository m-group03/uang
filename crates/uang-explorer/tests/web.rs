//! Explorer dijalankan lewat HTTP sungguhan di atas node arsip, lalu setiap halamannya dicocokkan
//! dengan buku besar yang dihitung ulang tes ini langsung dari blok mentah.

use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::Command;
use std::sync::Arc;
use uang_core::{Block, Hash256, OutPoint, TxOut, COIN};
use uang_crypto::{hex, Address, KeyPair};
use uang_explorer::{pages::amount, Explorer};
use uang_network::{NetConfig, Network};
use uang_node::{chain_manager::Options, Node};
use uang_rpc::{client::from_hex, Client, RpcServer};
use uang_tests::*;

struct Site {
    web: Explorer,
    rpc: Option<RpcServer>,
    net: Arc<Network>,
    client: Client,
    dir: TempDir,
}
impl Site {
    fn new() -> Self {
        let dir = TempDir::new();
        let node = Node::open_with(params(), &dir.0, Options { archive: true, ..Options::default() }).unwrap();
        let net = Arc::new(Network::start(node, NetConfig { discover: false, ..NetConfig::default() }).unwrap());
        let rpc = Some(RpcServer::start(net.clone(), "127.0.0.1:0".parse().unwrap(), &dir.0).unwrap());
        let client = Client::from_data_dir(&dir.0).unwrap();
        let web = Explorer::start(params(), &dir.0, "127.0.0.1:0".parse().unwrap(), None).unwrap();
        Self { web, rpc, net, client, dir }
    }
    fn raw(&self, req: &str) -> String {
        let mut s = TcpStream::connect(self.web.addr()).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        let mut o = String::new();
        s.read_to_string(&mut o).unwrap();
        o
    }
    fn get(&self, path: &str) -> String {
        self.raw(&format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n"))
    }
    #[track_caller]
    fn ok(&self, path: &str) -> String {
        let r = self.get(path);
        assert!(r.starts_with("HTTP/1.1 200"), "{path}: {:.300}", r);
        r
    }
    fn template(&self, k: &KeyPair) -> Block {
        self.net.with_node(|n| n.block_template(k.address(), vec![], uang_network::unix_now()))
    }
    fn mine(&self, k: u32) -> Block {
        let b = solve(&params(), self.template(&key(k)));
        self.net.submit_block(b.clone()).unwrap();
        b
    }
    fn send(&self, from: &[(OutPoint, TxOut)], k: u32, to: &[(u64, u32)]) -> Hash256 {
        let keys: Vec<_> = to.iter().map(|t| key(t.1)).collect();
        let to: Vec<_> = to.iter().zip(&keys).map(|(t, k)| (t.0, k)).collect();
        self.net.submit_transaction(pay(&params().genesis_hash, from, &key(k), &to)).unwrap()
    }
    fn addr(a: &Address) -> String {
        a.encode(params().hrp)
    }
}

/// Rantai dengan pembayaran, banyak tujuan, belanja dalam blok yang sama, dan reorganisasi.
fn busy() -> Site {
    let s = Site::new();
    let first: Vec<_> = (0..6).map(|_| s.mine(0)).collect();
    s.send(&[coinbase_out(&first[0]), coinbase_out(&first[1])], 0, &[(12 * COIN, 1), (7 * COIN + 12_345, 0)]);
    let b = s.mine(2);
    let many: Vec<_> = (0..120).map(|i| (COIN / 100 + i, 3 + (i % 5) as u32)).collect();
    let paid = (OutPoint { txid: b.transactions[1].txid(), index: 0 }, b.transactions[1].outputs[0]);
    let id = s.send(&[paid], 1, &many);
    // Rantai transaksi di dalam satu blok.
    s.send(&[(OutPoint { txid: id, index: 0 }, TxOut { value: COIN / 100, lock: key(3).address() })], 3, &[(COIN / 200, 1)]);
    s.mine(2);
    s.mine(2);
    // Cabang yang lebih berat menghapus dua blok terakhir; transaksinya kembali ke mempool.
    let mut other = Net::new();
    other.now = uang_network::unix_now() - 10_000;
    let old: Vec<Block> = s.net.with_node(|n| (1..=7).map(|h| { let h = n.chain.hash_at(h).unwrap(); n.chain.block(&h).unwrap().unwrap() }).collect());
    for b in old {
        other.now = b.header.timestamp.max(other.now);
        other.node.submit_block(b, other.now + 100).unwrap();
    }
    for _ in 0..4 {
        other.now = other.now.max(uang_network::unix_now()) - 119;
        let t = other.template(&key(9), "cabang");
        let b = solve(&params(), t);
        other.node.submit_block(b.clone(), other.now + 600).unwrap();
        s.net.submit_block(b).unwrap();
    }
    assert_eq!(s.net.with_node(|n| n.chain.height()), 11);
    s.mine(0);
    s
}

#[derive(Default)]
struct Account {
    balance: i64,
    /// (tinggi, txid, perubahan)
    history: Vec<(u32, Hash256, i64)>,
}

#[test]
fn setiap_halaman_cocok_dengan_blok_mentah() {
    let s = busy();
    let raw = s.client.call("getblocks", json!({ "from": 0 })).unwrap();
    let blocks: Vec<Block> = raw["blocks"].as_array().unwrap().iter().map(|b| from_hex(b).unwrap()).collect();
    let mut coins = BTreeMap::<OutPoint, TxOut>::new();
    let mut accounts = BTreeMap::<String, Account>::new();
    let mut spent_txs = 0;
    for b in &blocks {
        let page = s.ok(&format!("/blok/{}", b.header.height));
        assert_eq!(page, s.ok(&format!("/blok/{}", b.hash())));
        for t in [b.hash().to_string(), b.header.tx_root.to_string(), b.header.witness_root.to_string(), b.header.nonce.to_string(), format!("{} transaksi", b.transactions.len()), format!("{} konfirmasi", 13 - b.header.height)] {
            assert!(page.contains(&t), "blok {}: {t}", b.header.height);
        }
        for t in &b.transactions {
            let id = t.txid();
            assert!(page.contains(&format!("/tx/{id}")));
            let mut delta = BTreeMap::<String, i64>::new();
            let n = t.inputs.len().max(t.outputs.len());
            let html: String = (1..=n.div_ceil(50).max(1)).map(|p| s.ok(&format!("/tx/{id}?hal={p}"))).collect();
            let mut fee = 0i64;
            for i in &t.inputs {
                let o = coins.remove(&i.prev).unwrap();
                let a = Site::addr(&o.lock);
                assert!(html.contains(&format!("/alamat/{a}\" title=\"{a}\">")) && html.contains(&amount(o.value)) && html.contains(&i.prev.txid.to_string()));
                *delta.entry(a).or_default() -= o.value as i64;
                fee += o.value as i64;
            }
            for (k, o) in t.outputs.iter().enumerate() {
                let a = Site::addr(&o.lock);
                assert!(html.contains(&format!("data-n=\"{k}\" data-sen=\"{}\" data-alamat=\"{a}\">{}<", o.value, amount(o.value))), "{id} {k}");
                coins.insert(OutPoint { txid: id, index: k as u32 }, *o);
                *delta.entry(a).or_default() += o.value as i64;
                fee -= o.value as i64;
            }
            if !t.is_coinbase() {
                spent_txs += 1;
                assert!(html.contains(&format!("<dt>Biaya</dt><dd>{} UANG", amount(fee as u64))));
            }
            for (a, d) in delta {
                let acc = accounts.entry(a).or_default();
                acc.balance += d;
                acc.history.insert(0, (b.header.height, id, d));
            }
        }
    }
    assert_eq!(spent_txs, 3, "transaksi cabang lama masuk lagi");
    for (a, acc) in &accounts {
        let html = s.ok(&format!("/alamat/{a}"));
        assert!(html.contains(&format!("<dt>Saldo</dt><dd>{} UANG", amount(acc.balance as u64))), "{a}");
        assert!(html.contains(&format!("<dt>Jumlah transaksi</dt><dd>{}<", acc.history.len())));
        // Urutan antarblok harus menurun; di dalam satu blok, indeks memakai urutan transaksi.
        let v = s.client.call("getaddress", json!({ "address": a, "count": 200 })).unwrap();
        let got: Vec<_> = v["transactions"].as_array().unwrap().iter().map(|t| (t["height"].as_u64().unwrap() as u32, Hash256::from_hex(t["txid"].as_str().unwrap()).unwrap(), t["delta"].as_i64().unwrap())).collect();
        assert_eq!(got, acc.history);
        for (h, id, d) in acc.history.iter().take(50) {
            let sign = if *d < 0 { '−' } else { '+' };
            assert!(html.contains(&format!("/tx/{id}")) && html.contains(&format!("{sign}{}<", amount(d.unsigned_abs()))) && html.contains(&format!("/blok/{h}")));
        }
    }
    let supply: u64 = coins.values().map(|o| o.value).sum();
    assert_eq!(accounts.values().map(|a| a.balance).sum::<i64>(), supply as i64);
    assert!(s.ok("/suplai").contains(&format!("<h1>{} UANG beredar", amount(supply))));
    let home = s.ok("/");
    assert!(home.contains(&format!("{} UANG <small>", amount(supply))) && home.contains(&format!("<dd>{}</dd>", coins.len())));
    let list = s.ok("/blok");
    assert!(blocks.iter().all(|b| list.contains(&b.hash().to_string())));
}

#[test]
fn mempool_cabang_dan_pencarian() {
    let s = busy();
    let tip = s.net.with_node(|n| n.chain.tip().0);
    let b = s.mine(4);
    s.mine(0);
    s.mine(0);
    let id = s.send(&[coinbase_out(&b)], 4, &[(3 * COIN, 1)]).to_string();
    assert!(s.ok("/mempool").contains(&id));
    let t = s.ok(&format!("/tx/{id}"));
    assert!(t.contains("Belum masuk blok") && t.contains("<dt>Biaya</dt><dd>7 UANG") && !t.contains("id=\"periksa\""));
    assert!(s.get(&format!("/bukti/{id}")).starts_with("HTTP/1.1 404"));

    let to = |q: &str| s.get(&format!("/cari?q={q}")).lines().find_map(|l| l.strip_prefix("Location: ").map(str::to_owned)).unwrap_or_default();
    let a = Site::addr(&key(1).address());
    assert_eq!(to("5"), "/blok/5");
    assert_eq!(to(&tip.to_string().to_uppercase()), format!("/blok/{tip}"));
    assert_eq!(to(&format!("+{id}%20")), format!("/tx/{id}"));
    assert_eq!(to(&a), format!("/alamat/{a}"));
    assert_eq!(to("tidak-ada"), "");
    assert_eq!(to("4294967296"), "");

    // Blok yang tersingkir masih bisa dibuka, dengan peringatan.
    let dir = s.net.with_node(|n| n.chain.hash_at(1).unwrap());
    let mut t = s.net.with_node(|n| n.chain.block(&dir).unwrap().unwrap());
    t.transactions[0].extra = b"cabang samping".to_vec();
    let side = solve(&params(), t);
    s.net.submit_block(side.clone()).unwrap();
    assert!(s.ok(&format!("/blok/{}", side.hash())).contains("Bukan bagian dari rantai utama"));
}

#[test]
fn masukan_jahat_dan_node_mati() {
    let mut s = busy();
    let bad = "%3Cscript%3E\"'><script>alert(1)</script>";
    for p in ["/blok/", "/tx/", "/alamat/", "/bukti/", "/cari?q=", "/"] {
        let r = s.get(&format!("{p}{bad}"));
        assert!(r.starts_with("HTTP/1.1 404"), "{p}: {:.100}", r);
        assert!(!r.contains("<script>alert"));
    }
    for p in ["/../../etc/passwd", "/blok/99999999999", "/blok/4000000000", "/tx/00", "/tidak-ada", "/gaya.css/x"] {
        assert!(s.get(p).starts_with("HTTP/1.1 404"), "{p}");
    }
    for p in ["/blok/1?hal=0", "/blok/1?hal=4294967295", "/blok/1?hal=-1", "/blok?dari=4294967295", "/blok?dari=0", "/mempool?hal=9", &format!("/alamat/{}?hal=4294967295", Site::addr(&key(1).address()))] {
        s.ok(p);
    }
    for r in ["POST / HTTP/1.1\r\n\r\n", "DELETE /blok/1 HTTP/1.1\r\n\r\n"] {
        assert!(s.raw(r).starts_with("HTTP/1.1 405"));
    }
    assert!(s.raw("\r\n\r\n").starts_with("HTTP/1.1 405"));
    let head = s.raw("HEAD / HTTP/1.1\r\n\r\n");
    assert!(head.starts_with("HTTP/1.1 200") && head.ends_with("\r\n\r\n"));
    let home = s.ok("/");
    assert!(home.contains("Content-Security-Policy: default-src 'none'") && !home.contains("style=") && !home.contains("onclick"));
    let cookie = std::fs::read_to_string(s.dir.0.join(uang_rpc::COOKIE)).unwrap();
    assert!(!home.contains(cookie.lines().nth(1).unwrap()), "token tidak pernah keluar");

    // Node berhenti lalu berjalan lagi dengan token baru: explorer pulih tanpa dijalankan ulang.
    s.rpc.take().unwrap().stop();
    assert!(s.get("/").starts_with("HTTP/1.1 502"));
    s.ok("/gaya.css");
    s.rpc = Some(RpcServer::start(s.net.clone(), "127.0.0.1:0".parse().unwrap(), &s.dir.0).unwrap());
    s.ok("/");
}

#[test]
fn menolak_node_yang_bukan_arsip() {
    let dir = TempDir::new();
    let net = Arc::new(Network::start(Node::open(params(), &dir.0).unwrap(), NetConfig { discover: false, ..NetConfig::default() }).unwrap());
    let _rpc = RpcServer::start(net, "127.0.0.1:0".parse().unwrap(), &dir.0).unwrap();
    assert!(Explorer::start(params(), &dir.0, "127.0.0.1:0".parse().unwrap(), None).is_err_and(|e| e.contains("--archive")));
}

/// Skrip pemeriksa dijalankan dengan Node.js bila ada; dilewati dengan pesan bila tidak.
#[test]
fn skrip_pemeriksa_menerima_yang_benar_dan_menolak_yang_diubah() {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("DILEWATI: Node.js tidak terpasang");
        return;
    }
    let s = busy();
    let mut cases = vec![];
    for h in 1..=12 {
        let hash = s.net.with_node(|n| n.chain.hash_at(h).unwrap());
        let b = s.net.with_node(|n| n.chain.block(&hash).unwrap().unwrap());
        for t in &b.transactions {
            let body = s.ok(&format!("/bukti/{}", t.txid()));
            let d: Value = serde_json::from_str(body.split_once("\r\n\r\n").unwrap().1).unwrap();
            let rows: Vec<_> = t.outputs.iter().enumerate().map(|(n, o)| json!({ "n": n, "sen": o.value.to_string(), "address": Site::addr(&o.lock) })).collect();
            cases.push(json!({ "id": t.txid().to_string(), "d": d, "rows": rows }));
        }
    }
    assert!(cases.iter().any(|c| c["d"]["proof"].as_array().unwrap().len() >= 2));
    let shake: Vec<_> = [0usize, 1, 135, 136, 137, 272, 1000].iter().map(|n| { let m = vec![0xa5u8; *n]; json!([hex::encode(&m), uang_crypto::tagged_hash("x", &[&m]).to_string()]) }).collect();
    let dir = TempDir::new();
    std::fs::create_dir_all(&dir.0).unwrap();
    let file = dir.0.join("kasus.json");
    std::fs::write(&file, json!({ "cases": cases, "shake": shake }).to_string()).unwrap();
    let out = Command::new("node").arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../../apps/explorer/uji.js")).arg(&file).output().unwrap();
    assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
}
