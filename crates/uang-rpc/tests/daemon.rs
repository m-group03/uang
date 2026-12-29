//! Tes proses `uang-node` sungguhan, termasuk dimatikan paksa berulang kali.

use serde_json::{json, Value};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use uang_consensus::ChainParams;
use uang_core::Encode;
use uang_crypto::hex;
use uang_rpc::{client::from_hex, Client, COOKIE};
use uang_tests::{key, solve, TempDir};

fn command(dir: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_uang-node"));
    c.args(["run", "--network", "regtest", "--rpc-listen", "127.0.0.1:0", "--quiet", "--data"]).arg(dir).args(args).stdout(Stdio::null());
    c
}
fn start(dir: &Path, args: &[&str]) -> (Child, Client) {
    let _ = std::fs::remove_file(dir.join(COOKIE));
    let mut p = command(dir, args).spawn().unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(c) = Client::from_data_dir(dir).ok().filter(|c| c.call("getinfo", Value::Null).is_ok()) {
            return (p, c);
        }
        assert!(p.try_wait().unwrap().is_none(), "node berhenti saat dibuka");
        assert!(Instant::now() < end, "node tidak siap");
        std::thread::sleep(Duration::from_millis(10));
    }
}
/// Tambang satu blok lewat RPC; `None` bila node mati di tengah jalan.
fn mine(c: &Client, n: u32) -> Option<String> {
    let p = ChainParams::regtest();
    let t = c.call("getblocktemplate", json!({ "address": key(n % 4).address().encode(p.hrp), "extra": hex::encode(&n.to_le_bytes()) })).ok()?;
    let b = solve(&p, from_hex(&t["block"]).ok()?);
    let r = c.call("submitblock", json!({ "block": hex::encode(&b.encode()) })).ok()?;
    assert_eq!(r["result"], "aktif");
    Some(b.hash().to_string())
}
fn summary(c: &Client) -> [Value; 4] {
    let i = c.call("getinfo", Value::Null).unwrap();
    ["tip", "height", "utxo_count", "supply"].map(|k| i[k].clone())
}

/// `kill -9` pada saat acak. Blok yang sudah dijawab "aktif" tidak boleh hilang, dan hasil akhirnya
/// harus sama dengan validasi ulang penuh.
#[test]
fn dimatikan_paksa_berulang_kali() {
    let dir = TempDir::new();
    let mut n = 0;
    let mut acked = 0;
    for round in 0..12u64 {
        let (mut p, c) = start(&dir.0, &[]);
        let i = c.call("getinfo", Value::Null).unwrap();
        assert!(i["height"].as_u64().unwrap() >= acked, "blok yang sudah diakui hilang");
        assert_eq!(i["supply"], i["supply_limit_now"]);
        let killer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30 + round * 37 % 170));
            p.kill().unwrap();
            p.wait().unwrap();
        });
        while let Some(h) = mine(&c, n) {
            n += 1;
            acked = c.call("getheader", json!({ "hash": h })).map_or(acked, |h| h["height"].as_u64().unwrap());
        }
        killer.join().unwrap();
        n += 1;
    }
    assert!(acked > 20, "terlalu sedikit blok untuk menguji apa pun: {acked}");
    let (mut p, c) = start(&dir.0, &[]);
    let want = summary(&c);
    c.call("stop", Value::Null).unwrap();
    assert!(p.wait().unwrap().success());
    let (mut p, c) = start(&dir.0, &["--reindex"]);
    assert_eq!(summary(&c), want);
    c.call("stop", Value::Null).unwrap();
    assert!(p.wait().unwrap().success());
}

#[cfg(unix)]
#[test]
fn sinyal_berhenti_menutup_dengan_rapi() {
    let dir = TempDir::new();
    let (mut p, c) = start(&dir.0, &["--archive"]);
    mine(&c, 1).unwrap();
    assert!(Command::new("kill").args(["-TERM", &p.id().to_string()]).status().unwrap().success());
    assert!(p.wait().unwrap().success());
    assert!(!dir.0.join(COOKIE).exists(), "token dihapus saat berhenti");
}

#[test]
fn opsi_yang_salah_ditolak() {
    let dir = TempDir::new();
    for bad in [&["--archive", "--prune", "2000"][..], &["--prune", "10"], &["--bootstrap", "--archive"], &["--tidak-ada"], &["--rpc-listen", "0.0.0.0:0"]] {
        let mut c = command(&dir.0, bad);
        let end = Instant::now() + Duration::from_secs(10);
        let mut p = c.stderr(Stdio::null()).spawn().unwrap();
        while p.try_wait().unwrap().is_none() {
            assert!(Instant::now() < end, "{bad:?} diterima");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!p.wait().unwrap().success(), "{bad:?}");
    }
}
