//! Perintah yang membutuhkan rantai. Wallet memakai node penuh milik pengguna, di dalam proses
//! ini atau lewat RPC lokal: tidak ada pihak lain yang tahu alamatnya atau bisa memalsukan saldo.

use crate::{confirm, unlock, Ctx, Password, Res};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use serde_json::json;
use uang_core::{amount::parse_amount, format_amount, Encode, Transaction};
use uang_crypto::{hex, Address, SigAlg};
use uang_network::{cli, NetConfig, Network};
use uang_node::Node;
use uang_rpc::Client;
use uang_wallet::builder::{build, Amount, MIN_FEE_RATE};
use uang_wallet::{files, ledger::Ledger, sync::Scanner, watch::WatchList, RECEIVE};

enum Options {
    Remote(PathBuf),
    Own(PathBuf, Box<NetConfig>),
}

pub fn run(cmd: &str, mut c: Ctx, pass: &Password) -> Res<()> {
    let opts = match c.take("--node")? {
        Some(dir) => Options::Remote(dir.into()),
        None => {
            let data = PathBuf::from(c.take("--data")?.unwrap_or_else(|| format!("uang-wallet-data-{}", c.params.name)));
            let cfg = cli::net_config(&mut c.args, &data)?;
            Options::Own(data, Box::new(cfg))
        }
    };
    let yes = c.flag("--yes");
    if cmd == "broadcast" {
        let tx = files::signed_from_text(&std::fs::read_to_string(c.need("--in")?)?)?;
        c.done()?;
        return broadcast(&connect(&c, opts)?, tx);
    }
    let wallet = PathBuf::from(c.need("--wallet")?);
    let list = Arc::new(files::load_list(&c.params, &wallet)?);
    let alg = match c.take("--alg")?.as_deref() {
        None | Some("mldsa65") => SigAlg::MlDsa65,
        Some("slhdsa128s") => SigAlg::SlhDsaShake128s,
        Some(_) => return Err("--alg harus mldsa65 atau slhdsa128s".into()),
    };
    if let "send" | "prepare" = cmd {
        // Periksa semua masukan sebelum sinkronisasi yang bisa memakan waktu.
        let to = Address::decode(&c.need("--to")?, c.params.hrp)?;
        let amount = match c.need("--amount")?.as_str() {
            "semua" => Amount::All,
            s => Amount::Exact(parse_amount(s).ok_or("jumlah tidak sah; contoh: 1.5")?),
        };
        let rate = c.take("--fee-rate")?.map_or(Ok(MIN_FEE_RATE), |s| s.parse())?;
        let out = if cmd == "prepare" { Some(PathBuf::from(c.need("--out")?)) } else { None };
        c.done()?;
        let net = connect(&c, opts)?;
        let l = scan(&c, &net, &list)?;
        let coins = l.spendable();
        let change = l.change(&coins)?;
        let u = build(c.params.genesis_hash, &coins, to, amount, change, rate)?;
        if let Some(out) = out {
            files::write_new(&out, files::unsigned_to_text(&u).as_bytes())?;
            println!("Biaya {}. Tersimpan di {}; tanda tangani di perangkat offline.", format_amount(u.fee()?), out.display());
            return Ok(());
        }
        let tx = unlock(&c.params, &wallet, pass)?.sign(&u)?;
        confirm(&c.params, &u, yes)?;
        return broadcast(&net, tx);
    }
    c.done()?;
    let net = connect(&c, opts)?;
    let l = scan(&c, &net, &list)?;
    match cmd {
        "balance" => {
            let b = l.balance();
            println!("Tinggi blok   : {}", l.height());
            println!("Bisa dipakai  : {}", format_amount(b.spendable));
            println!("Belum matang  : {}", format_amount(b.immature));
            println!("Menunggu blok : {}", format_amount(b.pending));
            println!("Total         : {}", format_amount(b.total()));
        }
        "receive" => {
            let (p, a) = list.first_unused(alg, RECEIVE, |a| l.is_used(a))?;
            println!("{}", a.encode(c.params.hrp));
            if p.index as usize + 20 > list.account(alg, RECEIVE).count() {
                println!("Peringatan: alamat cadangan hampir habis. Jalankan extend.");
            }
        }
        _ => {
            for e in &l.history {
                let h = e.height.map_or("menunggu".into(), |h| format!("blok {h}"));
                let (sign, v) = if e.received >= e.spent { ('+', e.received - e.spent) } else { ('-', e.spent - e.received) };
                println!("{h:<12} {sign}{:<26} {}", format_amount(v), e.txid);
            }
        }
    }
    Ok(())
}

/// Dari mana wallet membaca rantai.
enum Source {
    Own(Box<Network>),
    /// `uang-node` milik pengguna, lewat RPC lokal. Node itu hanya melihat transaksi jadi,
    /// tidak pernah menerima kunci atau daftar alamat.
    Remote(Client),
}

fn connect(c: &Ctx, o: Options) -> Res<Source> {
    let (data, cfg) = match o {
        Options::Remote(dir) => return Ok(Source::Remote(Client::for_chain(&dir, &c.params.genesis_hash)?)),
        Options::Own(data, cfg) => (data, *cfg),
    };
    let online = !cfg.peers.is_empty() || !cfg.seeds.is_empty();
    let node = Node::open(c.params.clone(), &data)?;
    let net = Network::start(node, NetConfig { discover: online, ..cfg })?;
    if !online {
        eprintln!("Tanpa --node, --peer, atau --seed: memakai rantai lokal yang mungkin usang.");
    } else if !net.wait_synced(Duration::from_secs(30), |h| eprintln!("Sinkronisasi: tinggi {h}")) {
        eprintln!("PERINGATAN: tidak ada peer. Data di bawah mungkin usang.");
    }
    Ok(Source::Own(Box::new(net)))
}

fn scan(c: &Ctx, src: &Source, list: &Arc<WatchList>) -> Res<Ledger> {
    match src {
        Source::Own(net) => net.with_node(|n| {
            let mut l = Ledger::new(list.clone(), c.params.coinbase_maturity);
            for h in 0..=n.chain.height() {
                let hash = n.chain.hash_at(h).ok_or("rantai tidak lengkap")?;
                l.apply_block(&n.chain.block(&hash)?.ok_or("blok hilang")?);
            }
            n.mempool.select(usize::MAX).0.iter().for_each(|t| l.apply_pending(t));
            Ok(l)
        }),
        Source::Remote(r) => {
            let mut s = Scanner::new(list.clone(), c.params.coinbase_maturity);
            s.update(r, |_| true)?;
            Ok(s.view(r)?)
        }
    }
}

/// Serahkan ke node, lalu tunggu sampai ada peer yang menyimpannya di mempool.
fn broadcast(src: &Source, tx: Transaction) -> Res<()> {
    let id = tx.txid();
    match src {
        Source::Remote(r) => {
            let v = r.call("sendtransaction", json!({ "transaction": hex::encode(&tx.encode()) }))?;
            if v["peers"] == 0 {
                println!("Diterima node Anda, tetapi BELUM ada peer yang mengakuinya. Id transaksi: {id}");
                println!("Biarkan node berjalan, lalu periksa history sebelum mencoba lagi.");
                return Ok(());
            }
        }
        Source::Own(net) => {
            net.submit_transaction(tx)?;
            let start = Instant::now();
            while net.accepted_by_peers(&id) == 0 {
                if start.elapsed() > Duration::from_secs(20) {
                    return Err("transaksi sah, tetapi belum ada peer yang mengakui menerimanya. Anggap BELUM terkirim, dan periksa history sebelum mencoba lagi.".into());
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
    println!("Terkirim ke jaringan. Id transaksi: {id}");
    println!("Tunggu masuk blok sebelum menganggapnya final.");
    Ok(())
}
