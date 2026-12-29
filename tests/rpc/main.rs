//! Tes RPC lewat soket sungguhan: autentikasi, batas, dan isi jawaban.

use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};
use uang_core::merkle::verify_proof;
use uang_core::{Block, Encode, Hash256, COIN};
use uang_crypto::hex;
use uang_network::{NetConfig, Network};
use uang_node::{chain_manager::Options, Node};
use uang_rpc::{client::from_hex, Client, RpcServer, COOKIE};
use uang_tests::*;

struct Rpc {
    server: Option<RpcServer>,
    net: Arc<Network>,
    client: Client,
    dir: TempDir,
}
fn local(discover: bool, listen: bool) -> NetConfig {
    NetConfig {
        listen: listen.then(|| "127.0.0.1:0".parse().unwrap()),
        allow_private: true,
        discover,
        poll_interval: Duration::from_secs(1),
        ..NetConfig::default()
    }
}
impl Rpc {
    fn new(o: Options) -> Self {
        let dir = TempDir::new();
        let net = Arc::new(Network::start(Node::open_with(params(), &dir.0, o).unwrap(), local(false, true)).unwrap());
        let server = Some(RpcServer::start(net.clone(), "127.0.0.1:0".parse().unwrap(), &dir.0).unwrap());
        Self { server, net, client: Client::for_chain(&dir.0, &params().genesis_hash).unwrap(), dir }
    }
    fn archive() -> Self {
        Self::new(Options { archive: true, ..Options::default() })
    }
    fn ok(&self, m: &str, p: Value) -> Value {
        self.client.call(m, p).unwrap()
    }
    fn addr(&self) -> SocketAddr {
        self.server.as_ref().unwrap().addr()
    }
    fn token(&self) -> String {
        std::fs::read_to_string(self.dir.0.join(COOKIE)).unwrap().lines().nth(1).unwrap().into()
    }
    /// Kirim byte apa adanya dan ambil baris status beserta isinya.
    fn raw(&self, bytes: &[u8]) -> String {
        let mut s = TcpStream::connect(self.addr()).unwrap();
        let _ = s.write_all(bytes);
        let mut out = vec![];
        let _ = s.read_to_end(&mut out);
        String::from_utf8_lossy(&out).into_owned()
    }
    fn mine(&self, n: u32) -> Block {
        let v = self.ok("getblocktemplate", json!({ "address": key(n).address().encode(params().hrp) }));
        let b = solve(&params(), from_hex(&v["block"]).unwrap());
        assert_eq!(self.ok("submitblock", json!({ "block": hex::encode(&b.encode()) }))["result"], "aktif");
        b
    }
}
fn head(token: &str, extra: &str, len: usize) -> String {
    format!("POST / HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\n{extra}Content-Length: {len}\r\n\r\n")
}

#[test]
fn hanya_pemegang_token_dari_mesin_ini() {
    let r = Rpc::new(Options::default());
    let t = r.token();
    let body = r#"{"method":"getinfo"}"#;
    let ok = r.raw((head(&t, "", body.len()) + body).as_bytes());
    assert!(ok.starts_with("HTTP/1.1 200") && ok.contains("regtest"), "{ok}");
    let cases = [
        ("401", head("", "", body.len()) + body),
        ("401", head(&"0".repeat(64), "", body.len()) + body),
        ("401", head(&t[..63], "", body.len()) + body),
        ("403", head(&t, "Origin: http://127.0.0.1\r\n", body.len()) + body),
        ("403", head(&t, "", body.len()).replace("Host: 127.0.0.1", "Host: jahat.example:17651") + body),
        ("403", head(&t, "", body.len()).replace("Host: 127.0.0.1", "Host: 127.0.0.1.jahat.example") + body),
        ("403", head(&t, "", body.len()).replace("Host: 127.0.0.1\r\n", "") + body),
        ("405", head(&t, "", 0).replace("POST", "GET")),
        ("405", head(&t, "", 0).replace("POST /", "POST /x")),
        ("411", head(&t, "", 0).replace("Content-Length: 0", "Transfer-Encoding: chunked")),
        ("411", head(&t, "", 0).replace("Content-Length: 0", "Content-Length: -1")),
        ("413", head(&t, "", 999_999_999)),
        ("400", "omong kosong\r\ntanpa titik dua\r\n\r\n".into()),
        ("400", format!("POST / HTTP/1.1\r\nX: {}", "a".repeat(20_000))),
    ];
    for (code, req) in cases {
        let a = r.raw(req.as_bytes());
        // Server boleh memutus lebih dulu saat header terlalu besar; yang penting tidak dilayani.
        assert!(a.starts_with(&format!("HTTP/1.1 {code}")) || (code == "400" && a.is_empty()), "{code}: {a}");
        assert!(!a.contains("regtest"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let m = std::fs::metadata(r.dir.0.join(COOKIE)).unwrap().permissions().mode();
        assert_eq!(m & 0o777, 0o600);
    }
    let e = RpcServer::start(r.net.clone(), "0.0.0.0:0".parse().unwrap(), &r.dir.0);
    assert!(e.is_err(), "RPC tidak boleh terbuka ke jaringan");
}

#[test]
fn permintaan_rusak_dijawab_tanpa_menjatuhkan_server() {
    let r = Rpc::new(Options::default());
    let t = r.token();
    let deep = "[".repeat(100_000);
    for (body, code) in [("{", -32700), (deep.as_str(), -32700), ("[]", -32600), ("{\"method\":5}", -32600), (r#"{"method":"hapus"}"#, -32601), (r#"{"method":"getinfo","params":[1]}"#, -32602)] {
        let a = r.raw((head(&t, "", body.len()) + body).as_bytes());
        assert!(a.contains(&format!("\"code\":{code}")), "{code}: {a}");
    }
    for (m, p) in [
        ("getblock", json!({ "hash": "zz" })),
        ("getblock", json!({ "hash": Hash256([9; 32]).to_string() })),
        ("getblockhash", json!({ "height": 99 })),
        ("getblockhash", json!({ "height": -1 })),
        ("getblockhash", json!({ "height": 4_294_967_296u64 })),
        ("getblockhash", Value::Null),
        ("sendtransaction", json!({ "transaction": "00ff" })),
        ("submitblock", json!({ "block": "" })),
        ("getblocktemplate", json!({ "address": "duang1salah" })),
        ("getblocktemplate", json!({ "address": key(1).address().encode(params().hrp), "extra": "00".repeat(5000) })),
        ("addpeer", json!({ "address": "bukan alamat" })),
        ("approvebranch", json!({ "hash": Hash256([9; 32]).to_string() })),
        ("gettransaction", json!({ "txid": Hash256([9; 32]).to_string() })),
        ("getaddress", json!({ "address": key(1).address().encode(params().hrp) })),
    ] {
        assert!(r.client.call(m, p.clone()).is_err(), "{m} {p}");
    }
    assert_eq!(r.ok("getblocks", json!({ "from": u32::MAX }))["blocks"], json!([]));
    assert_eq!(r.ok("getinfo", Value::Null)["height"], 0);
}

#[test]
fn sambungan_lambat_dibatasi_dan_dilepas() {
    let r = Rpc::new(Options::default());
    let slow: Vec<_> = (0..32)
        .map(|_| {
            let mut s = TcpStream::connect(r.addr()).unwrap();
            s.write_all(b"POST / HT").unwrap();
            s
        })
        .collect();
    let start = Instant::now();
    while !r.raw(b"").starts_with("HTTP/1.1 503") {
        assert!(start.elapsed() < Duration::from_secs(5), "batas sambungan tidak berlaku");
    }
    // Setelah batas waktu 10 detik, tempatnya kosong lagi walaupun penyerang tidak menutup.
    while r.client.call("getinfo", Value::Null).is_err() {
        assert!(start.elapsed() < Duration::from_secs(20), "sambungan lambat tidak dilepas");
        std::thread::sleep(Duration::from_millis(100));
    }
    drop(slow);
}

#[test]
fn explorer_dapat_memeriksa_semua_jawaban() {
    let r = Rpc::archive();
    let first = r.mine(0);
    r.mine(0);
    r.mine(0);
    let tx = pay(&params().genesis_hash, &[coinbase_out(&first)], &key(0), &[(4 * COIN, &key(1)), (5 * COIN, &key(0))]);
    let id = tx.txid().to_string();
    let sent = r.ok("sendtransaction", json!({ "transaction": hex::encode(&tx.encode()) }));
    assert_eq!((&sent["txid"], &sent["peers"]), (&json!(id), &json!(0)));
    assert_eq!(r.ok("getmempool", Value::Null), json!([id]));
    assert_eq!(r.ok("gettransaction", json!({ "txid": id }))["confirmations"], 0);
    let b = r.mine(2);
    r.mine(2);

    let t = r.ok("gettransaction", json!({ "txid": id }));
    assert_eq!((&t["confirmations"], &t["height"], &t["block"]), (&json!(2), &json!(4), &json!(b.hash().to_string())));
    // Bukti Merkle diperiksa terhadap header, tanpa mempercayai node.
    let proof: Vec<_> = t["proof"].as_array().unwrap().iter().map(|s| (s["side"] == "left", Hash256::from_hex(s["hash"].as_str().unwrap()).unwrap())).collect();
    let h = r.ok("getheader", json!({ "hash": t["block"] }));
    assert!(verify_proof(&tx.txid(), &proof, &Hash256::from_hex(h["tx_root"].as_str().unwrap()).unwrap()));

    let block = r.ok("getblock", json!({ "hash": t["block"] }));
    assert_eq!(block["transactions"][1]["txid"], json!(id));
    assert_eq!(block["transactions"][1]["outputs"][0]["value"], 4 * COIN);
    let a = r.ok("getaddress", json!({ "address": key(1).address().encode(params().hrp) }));
    assert_eq!(a["transactions"], json!([{ "height": 4, "txid": id, "delta": 4 * COIN }]));
    assert_eq!((&a["balance"], &a["count"]), (&json!(4 * COIN), &json!(1)));
    assert_eq!(r.ok("getcoin", json!({ "txid": id, "index": 0 }))["value"], 4 * COIN);
    assert_eq!(r.ok("getcoin", json!({ "txid": id, "index": 7 })), Value::Null);
    let i = r.ok("getinfo", Value::Null);
    assert_eq!((&i["supply"], &i["mode"], &i["height"]), (&i["supply_limit_now"], &json!("arsip"), &json!(5)));

    // Jawaban `getblocks` membentuk rantai utuh sejak genesis.
    let v = r.ok("getblocks", json!({ "from": 0 }));
    let blocks: Vec<Block> = v["blocks"].as_array().unwrap().iter().map(|b| from_hex(b).unwrap()).collect();
    assert_eq!(blocks.len(), 6);
    assert!(blocks.windows(2).all(|w| w[1].header.prev == w[0].hash()));
    assert_eq!(v["tip"], blocks[5].hash().to_string());
}

#[test]
fn menunggu_ujung_baru_dan_berhenti() {
    let mut r = Rpc::new(Options::default());
    let tip = r.ok("getinfo", Value::Null)["tip"].clone();
    let t = Instant::now();
    assert_eq!(r.ok("waittip", json!({ "tip": tip, "seconds": 1 })), tip);
    assert!(t.elapsed() >= Duration::from_secs(1));
    let (c, old) = (r.client.clone(), tip.clone());
    let w = std::thread::spawn(move || c.call("waittip", json!({ "tip": old, "seconds": 30 })).unwrap());
    let b = r.mine(1);
    assert_eq!(w.join().unwrap(), b.hash().to_string());
    assert!(t.elapsed() < Duration::from_secs(10));
    assert!(!r.server.as_ref().unwrap().quit_requested());
    let (c, tip) = (r.client.clone(), json!(b.hash().to_string()));
    let w = std::thread::spawn(move || c.call("waittip", json!({ "tip": tip, "seconds": 60 })));
    std::thread::sleep(Duration::from_millis(200));
    let t = Instant::now();
    r.ok("stop", Value::Null);
    let s = r.server.take().unwrap();
    assert!(s.quit_requested());
    s.stop();
    w.join().unwrap().unwrap();
    assert!(t.elapsed() < Duration::from_secs(2), "penunggu tidak boleh menahan penutupan");
    assert!(!r.dir.0.join(COOKIE).exists());
    assert!(r.client.call("getinfo", Value::Null).is_err());
}

/// Node pangkas menyatakan dirinya, tetap menyebarkan blok baru, dan tidak dihukum peer.
#[test]
fn node_pangkas_ikut_dalam_jaringan() {
    let full = Rpc::new(Options::default());
    for _ in 0..90 {
        full.mine(0);
    }
    let pruned = Rpc::new(Options { prune: Some(0), segment_bytes: 3000, ..Options::default() });
    pruned.ok("addpeer", json!({ "address": full.net.local_addr().unwrap().to_string() }));
    let end = Instant::now() + Duration::from_secs(30);
    let wait = |what: &str, f: &dyn Fn() -> bool| {
        while !f() {
            assert!(Instant::now() < end, "waktu habis: {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let height = |r: &Rpc| r.ok("getinfo", Value::Null)["height"].as_u64().unwrap();
    wait("sinkron", &|| height(&pruned) == 90);
    let old = pruned.ok("getblockhash", json!({ "height": 1 }));
    assert!(pruned.client.call("getblock", json!({ "hash": old })).is_err(), "blok lama sudah dihapus");
    let b = pruned.mine(1);
    wait("blok dari node pangkas", &|| full.ok("getinfo", Value::Null)["tip"] == b.hash().to_string());
    // Node baru yang hanya mengenal node pangkas masih dekat dengan ujung, jadi mencoba lalu gagal
    // dengan rapi: tidak ada yang diblokir dan node tetap berjalan.
    let fresh = Rpc::new(Options::default());
    fresh.ok("addpeer", json!({ "address": pruned.net.local_addr().unwrap().to_string() }));
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(height(&fresh), 0);
    assert_eq!(pruned.ok("getnetwork", Value::Null)["banned"], 0);
    fresh.ok("addpeer", json!({ "address": full.net.local_addr().unwrap().to_string() }));
    wait("node baru tetap bisa sinkron dari node penuh", &|| height(&fresh) == 91);
}
