//! uang-node: full node UANG.

use serde_json::Value;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::Arc;
use std::time::{Duration, Instant};
use uang_consensus::ChainParams;
use uang_network::{cli, NetConfig, Network};
use uang_node::chain_manager::{Options, MIN_PRUNE_KEEP};
use uang_node::Node;
use uang_rpc::{Client, RpcServer, DEFAULT_PORT};

const HELP: &str = "\
uang-node - full node UANG

  uang-node run [--data DIR] [--network devnet] [--listen IP:PORT] [--peer IP:PORT]...
                [--seed IP:PORT]... [--private] [MODE] [--rpc-listen 127.0.0.1:17651] [--no-rpc]
                [--reindex] [--run-seconds N] [--quiet]
  uang-node rpc METODE [PARAMETER-JSON] [--data DIR]    Panggil RPC node yang sedang berjalan
  uang-node stop [--data DIR]                           Hentikan node dengan rapi

MODE, pilih paling banyak satu:
  (tanpa opsi)   Penuh: semua blok disimpan dan dilayani
  --archive      Penuh, ditambah indeks transaksi dan alamat untuk explorer
  --prune N      Hapus isi blok yang lebih tua dari N blok (minimal 1440)
  --bootstrap    Hanya membantu penemuan peer

  --listen       Terima sambungan masuk, misalnya 0.0.0.0:17650
  --peer         Peer tetap; selalu disambung ulang
  --seed         Node bootstrap untuk menemukan peer pertama
  --private      Izinkan alamat LAN dan loopback (devnet privat)
  --reindex      Validasi ulang seluruh blok dari genesis

Belum ada node bootstrap publik; tentukan --seed atau --peer sendiri. RPC: docs/RPC.md";

type Res<T> = Result<T, Box<dyn std::error::Error>>;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Gagal: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Res<()> {
    let mut a: Vec<_> = std::env::args().skip(1).collect();
    if a.is_empty() || a.iter().any(|x| x == "--help" || x == "-h") {
        println!("{HELP}");
        return Ok(());
    }
    let cmd = a.remove(0);
    let name = cli::take(&mut a, "--network")?.unwrap_or_else(|| "devnet".into());
    let params = ChainParams::by_name(&name).ok_or("jaringan tidak dikenal (devnet atau regtest)")?;
    let data = PathBuf::from(cli::take(&mut a, "--data")?.unwrap_or_else(|| format!("uang-data-{name}")));
    match cmd.as_str() {
        "run" => node(params, data, a),
        "stop" | "rpc" => {
            let method = if cmd == "stop" { "stop".into() } else if a.is_empty() { return Err("METODE wajib diisi".into()) } else { a.remove(0) };
            let p: Value = if a.is_empty() { Value::Null } else { serde_json::from_str(&a.remove(0))? };
            done(&a)?;
            println!("{:#}", Client::from_data_dir(&data)?.call(&method, p)?);
            Ok(())
        }
        _ => Err(format!("perintah tidak dikenal: {cmd}\n\n{HELP}").into()),
    }
}
fn done(a: &[String]) -> Res<()> {
    a.first().map_or(Ok(()), |x| Err(format!("argumen tidak dikenal: {x}").into()))
}

fn node(params: ChainParams, data: PathBuf, mut a: Vec<String>) -> Res<()> {
    let limit = cli::take(&mut a, "--run-seconds")?.map(|s| s.parse()).transpose()?.map(Duration::from_secs);
    let prune: Option<u32> = cli::take(&mut a, "--prune")?.map(|s| s.parse()).transpose()?;
    if prune.is_some_and(|n| n < MIN_PRUNE_KEEP) {
        return Err(format!("--prune minimal {MIN_PRUNE_KEEP}").into());
    }
    let (archive, bootstrap_only) = (cli::flag(&mut a, "--archive"), cli::flag(&mut a, "--bootstrap"));
    if usize::from(archive) + usize::from(bootstrap_only) + usize::from(prune.is_some()) > 1 {
        return Err("pilih satu saja: --archive, --prune, atau --bootstrap".into());
    }
    let (reindex, no_rpc, quiet) = (cli::flag(&mut a, "--reindex"), cli::flag(&mut a, "--no-rpc"), cli::flag(&mut a, "--quiet"));
    let rpc = cli::take(&mut a, "--rpc-listen")?.map_or(Ok(([127, 0, 0, 1], DEFAULT_PORT).into()), |s| s.parse())?;
    let cfg = NetConfig { event_file: Some(data.join("kejadian.csv")), bootstrap_only, verbose: !quiet, ..cli::net_config(&mut a, &data)? };
    done(&a)?;

    let term = Arc::new(AtomicBool::new(false));
    let t = term.clone();
    ctrlc::set_handler(move || t.store(true, SeqCst))?;

    let block_time = params.block_time;
    let start = Instant::now();
    if reindex {
        println!("Memvalidasi ulang semua blok...");
    }
    let node = Node::open_with(params, &data, Options { archive, prune, reindex, ..Options::default() })?;
    println!("Terbuka di tinggi {} dalam {:.1} detik", node.chain.height(), start.elapsed().as_secs_f64());
    let net = Arc::new(Network::start(node, cfg)?);
    if let Some(l) = net.local_addr() {
        println!("P2P mendengarkan di {l}");
    }
    let server = if no_rpc { None } else { Some(RpcServer::start(net.clone(), rpc, &data)?) };
    if let Some(s) = &server {
        println!("RPC di {} (token di {})", s.addr(), data.join(uang_rpc::COOKIE).display());
    }
    let mut shown = None::<Instant>;
    while net.is_running() && !term.load(SeqCst) && limit.is_none_or(|l| start.elapsed() < l) && !server.as_ref().is_some_and(RpcServer::quit_requested) {
        if !quiet && shown.is_none_or(|t| t.elapsed() > Duration::from_secs(60)) {
            shown = Some(Instant::now());
            let h = net.health();
            println!("tinggi {} | ujung {:.16} | {} peer | mempool {} | {} alamat | {} diblokir", h.height, h.tip.to_string(), h.peers.len(), h.mempool, h.known_addresses, h.banned);
            h.warnings(block_time).iter().for_each(|w| println!("  peringatan: {w}"));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let failed = !net.is_running();
    println!("Menutup node...");
    if let Some(s) = server {
        s.stop();
    }
    drop(net);
    if failed {
        return Err("node berhenti karena kesalahan penyimpanan".into());
    }
    println!("Selesai.");
    Ok(())
}
