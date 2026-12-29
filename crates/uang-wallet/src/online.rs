//! Perintah yang membutuhkan rantai. Wallet menjalankan node penuh sendiri: tidak ada
//! server yang mengetahui alamatnya, dan tidak ada yang bisa memalsukan saldonya.

use crate::{confirm, load_list, unlock, Ctx, Password, Res};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use uang_core::{amount::parse_amount, format_amount, Transaction};
use uang_crypto::{Address, SigAlg};
use uang_network::{cli, NetConfig, Network};
use uang_node::Node;
use uang_wallet::builder::{build, Amount, MIN_FEE_RATE};
use uang_wallet::{files, ledger::Ledger, watch::WatchList, CHANGE, RECEIVE};

pub fn run(cmd: &str, mut c: Ctx, pass: &Password) -> Res<()> {
    let data = PathBuf::from(c.take("--data")?.unwrap_or_else(|| format!("uang-wallet-data-{}", c.params.name)));
    let cfg = cli::net_config(&mut c.args, &data)?;
    let yes = c.flag("--yes");
    if cmd == "broadcast" {
        let tx = files::signed_from_text(&std::fs::read_to_string(c.need("--in")?)?)?;
        c.done()?;
        return broadcast(&connect(&c, &data, cfg)?, tx);
    }
    let wallet = PathBuf::from(c.need("--wallet")?);
    let list = load_list(&c.params, &wallet)?;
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
        let net = connect(&c, &data, cfg)?;
        let l = scan(&c, &net, &list)?;
        let coins = l.spendable();
        // Kembalian memakai keluarga algoritma yang sama dengan koin yang dibelanjakan.
        let slh = !coins.is_empty() && coins.iter().all(|k| k.path.alg == SigAlg::SlhDsaShake128s);
        let change_alg = if slh { SigAlg::SlhDsaShake128s } else { SigAlg::MlDsa65 };
        let change = list.first_unused(change_alg, CHANGE, |a| l.is_used(a))?;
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
    let net = connect(&c, &data, cfg)?;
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

fn connect(c: &Ctx, data: &std::path::Path, cfg: NetConfig) -> Res<Network> {
    let online = !cfg.peers.is_empty() || !cfg.seeds.is_empty();
    let node = Node::open(c.params.clone(), data)?;
    let net = Network::start(node, NetConfig { discover: online, ..cfg })?;
    if !online {
        eprintln!("Tanpa --peer atau --seed: memakai rantai lokal yang mungkin usang.");
    } else if !net.wait_synced(Duration::from_secs(30), |h| eprintln!("Sinkronisasi: tinggi {h}")) {
        eprintln!("PERINGATAN: tidak ada peer. Data di bawah mungkin usang.");
    }
    Ok(net)
}

fn scan<'a>(c: &Ctx, net: &Network, list: &'a WatchList) -> Res<Ledger<'a>> {
    let mut l = Ledger::new(list, c.params.coinbase_maturity);
    net.with_node(|n| -> Res<()> {
        for h in 0..=n.chain.height() {
            let hash = n.chain.hash_at(h).ok_or("rantai tidak lengkap")?;
            l.apply_block(&n.chain.block(&hash)?.ok_or("blok hilang")?);
        }
        n.mempool.select(usize::MAX).0.iter().for_each(|t| l.apply_pending(t));
        Ok(())
    })?;
    Ok(l)
}

/// Serahkan ke node sendiri, lalu tunggu sampai ada peer yang menyimpannya di mempool.
fn broadcast(net: &Network, tx: Transaction) -> Res<()> {
    let id = net.submit_transaction(tx)?;
    let start = Instant::now();
    while net.accepted_by_peers(&id) == 0 {
        if start.elapsed() > Duration::from_secs(20) {
            return Err("transaksi sah, tetapi belum ada peer yang mengakui menerimanya. Anggap BELUM terkirim, dan periksa history sebelum mencoba lagi.".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    println!("Terkirim ke jaringan. Id transaksi: {id}");
    println!("Tunggu masuk blok sebelum menganggapnya final.");
    Ok(())
}
