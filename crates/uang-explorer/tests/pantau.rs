//! Pemantau dijalankan terhadap lima node sungguhan yang saling tersambung.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};
use uang_explorer::monitor::{Monitor, Report, Watch};
use uang_explorer::Explorer;
use uang_network::{unix_now, NetConfig, Network};
use uang_node::{chain_manager::Options, Node};
use uang_rpc::RpcServer;
use uang_tests::*;

struct Site {
    net: Arc<Network>,
    web: Option<Explorer>,
    _rpc: RpcServer,
    dir: TempDir,
}
fn site(peers: Vec<SocketAddr>) -> Site {
    let dir = TempDir::new();
    let node = Node::open_with(params(), &dir.0, Options { archive: true, ..Options::default() }).unwrap();
    let any: SocketAddr = "127.0.0.1:0".parse().unwrap();
    let cfg = NetConfig { listen: Some(any), peers, allow_private: true, discover: false, max_per_ip: 100, max_per_group: 100, event_file: Some(dir.0.join("kejadian.csv")), ..NetConfig::default() };
    let net = Arc::new(Network::start(node, cfg).unwrap());
    let rpc = RpcServer::start(net.clone(), any, &dir.0).unwrap();
    let web = Some(Explorer::start(params(), &dir.0, any, None).unwrap());
    Site { net, web, _rpc: rpc, dir }
}
fn mine(s: &Site) {
    let b = solve(&params(), s.net.with_node(|n| n.block_template(key(1).address(), vec![], unix_now())));
    s.net.submit_block(b).unwrap();
}
#[track_caller]
fn until(what: &str, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !f() {
        assert!(Instant::now() < end, "waktu habis: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn lima_node_diukur_dan_ingatan_bertahan() {
    let hub = site(vec![]);
    let to = hub.net.local_addr().unwrap();
    let mut all: Vec<_> = (0..4).map(|_| site(vec![to])).collect();
    all.insert(0, hub);
    until("semua tersambung", || all[0].net.health().peers.len() == 4);
    let store = TempDir::new();
    let nodes: Vec<_> = all.iter().map(|s| s.web.as_ref().unwrap().addr()).collect();
    let watch = Watch { nodes, store: store.0.clone(), every: Duration::from_millis(300) };
    // Node ditetapkan satu per satu, jadi direktori node pemantau tidak dipakai.
    let start = |w: &Watch| Monitor::start(w.clone(), &w.store, params().genesis_hash).unwrap();
    let m = start(&watch);
    for i in 0..15 {
        mine(&all[i % 5]);
        let h = i as u32 + 1;
        until("blok menyebar", || all.iter().all(|s| s.net.with_node(|n| n.chain.height()) == h));
    }
    let healthy = |r: &Report| r.blocks == 15 && r.nodes.len() == 5 && r.nodes.iter().all(|n| n.up && n.agrees && n.height == 15);
    until("laporan lengkap", || healthy(&m.report()));
    let r = m.report();
    assert_eq!((r.stale, r.reorgs.len()), (0, 0));
    let (p50, p99) = (r.delay(50).unwrap(), r.delay(99).unwrap());
    assert!(p50 <= p99 && p99 < 5000, "{p50} {p99}");
    assert!(r.nodes.iter().all(|n| n.clock_off_ms.abs() < 200 && n.restarts == 0 && n.ok == n.samples));

    // Satu node mati: terlihat mati, yang lain tetap sehat.
    all[4].web = None;
    until("node mati terlihat", || m.report().nodes.iter().filter(|n| !n.up).count() == 1);
    drop(m);
    // Pemantau dimulai ulang: ukuran lama tetap ada, dan tidak dihitung dua kali.
    std::fs::OpenOptions::new().append(true).open(store.0.join("pantau.jsonl")).unwrap().write_all(b"{\"at\":1,\"no").unwrap();
    let m = start(&watch);
    std::thread::sleep(Duration::from_millis(700));
    let again = m.report();
    assert_eq!((again.blocks, again.delay(50)), (15, Some(p50)));
    assert_eq!(again.nodes.iter().filter(|n| n.up).count(), 4);
    drop(m);

    // Halamannya sendiri.
    let web = Explorer::start(params(), &all[0].dir.0, "127.0.0.1:0".parse().unwrap(), Some(watch)).unwrap();
    until("halaman jaringan", || get(web.addr(), "/jaringan").contains("4 dari 5 node menyala"));
    assert!(get(web.addr(), "/").contains("pantau jaringan"));
    assert!(get(all[0].web.as_ref().unwrap().addr(), "/jaringan").starts_with("HTTP/1.1 404"));
    let public = get(all[0].web.as_ref().unwrap().addr(), "/pantau.json");
    assert!(!public.contains("127.0.0.1"), "alamat peer tidak boleh ikut");
}
fn get(a: SocketAddr, path: &str) -> String {
    let mut s = TcpStream::connect(a).unwrap();
    write!(s, "GET {path} HTTP/1.1\r\n\r\n").unwrap();
    let mut o = String::new();
    s.read_to_string(&mut o).unwrap();
    o
}

/// Node jahat: jawaban raksasa, rantai lain, isi berbahaya, dan waktu dari masa depan.
#[test]
fn jawaban_jahat_tidak_dipercaya() {
    let genesis = params().genesis_hash.to_string();
    let good = |events: &str| format!("{{\"genesis\":\"{genesis}\",\"now_ms\":{},\"uptime\":5,\"height\":1,\"tip\":\"{genesis}\",\"titipan\":\"<script>\",\"events\":[{events}]}}", unix_now() * 1000);
    let h = "ab".repeat(32);
    let bodies = [
        "x".repeat(3_000_000),
        good("").replace(&genesis, &"00".repeat(32)),
        "[[[[".into(),
        good(&format!("{{\"ms\":99999999999999,\"height\":1,\"hash\":\"{h}\",\"depth\":0}},{{\"ms\":5,\"height\":-1,\"hash\":\"<script>\",\"depth\":0}}")),
    ];
    let nodes = bodies
        .into_iter()
        .map(|b| {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            let a = l.local_addr().unwrap();
            std::thread::spawn(move || {
                for s in l.incoming().flatten() {
                    let mut s = s;
                    let _ = s.read(&mut [0u8; 1000]);
                    let _ = write!(s, "HTTP/1.1 200 OK\r\n\r\n{b}");
                }
            });
            a
        })
        .collect();
    let store = TempDir::new();
    let m = Monitor::start(Watch { nodes, store: store.0.clone(), every: Duration::from_millis(200) }, &store.0, params().genesis_hash).unwrap();
    until("semua ditanyai", || m.report().nodes.len() == 4);
    let r = m.report();
    assert_eq!(r.nodes.iter().filter(|n| n.up).count(), 1);
    assert_eq!(r.blocks, 0);
    let saved = std::fs::read_to_string(store.0.join("pantau.jsonl")).unwrap();
    assert!(!saved.contains("script") && !saved.contains("99999999999999") && saved.len() < 100_000);
}
