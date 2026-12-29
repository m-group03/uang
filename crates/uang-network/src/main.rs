//! uang-p2p: node jaringan tanpa dompet dan tanpa penambang.

use std::process::ExitCode;
use std::time::{Duration, Instant};
use uang_consensus::ChainParams;
use uang_network::{cli, NetConfig, Network};
use uang_node::Node;

const HELP: &str = "\
uang-p2p - node jaringan UANG

  uang-p2p [--network devnet] [--data DIR] [--listen IP:PORT] [--peer IP:PORT]...
           [--seed IP:PORT]... [--private] [--bootstrap] [--run-seconds N]

  --listen       Terima sambungan masuk, misalnya 0.0.0.0:17650
  --peer         Peer tetap; selalu disambung ulang (boleh diulang)
  --seed         Node bootstrap untuk menemukan peer pertama (boleh diulang)
  --private      Izinkan alamat LAN dan loopback (devnet privat)
  --bootstrap    Hanya membantu penemuan peer, tidak menyimpan rantai
  --run-seconds  Berhenti sendiri setelah N detik

Belum ada node bootstrap publik. Semua peer dan bootstrap harus Anda tentukan sendiri.";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Gagal: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut a: Vec<_> = std::env::args().skip(1).collect();
    if a.is_empty() || a.iter().any(|x| x == "--help" || x == "-h") {
        println!("{HELP}");
        return Ok(());
    }
    let name = cli::take(&mut a, "--network")?.unwrap_or_else(|| "devnet".into());
    let params = ChainParams::by_name(&name).ok_or("jaringan tidak dikenal (devnet atau regtest)")?;
    let data = cli::take(&mut a, "--data")?.unwrap_or_else(|| format!("uang-data-{name}"));
    let limit = cli::take(&mut a, "--run-seconds")?.map(|s| s.parse()).transpose()?.map(Duration::from_secs);
    let bootstrap_only = cli::flag(&mut a, "--bootstrap");
    let cfg = NetConfig { bootstrap_only, verbose: true, ..cli::net_config(&mut a, data.as_ref())? };
    if let Some(x) = a.first() {
        return Err(format!("argumen tidak dikenal: {x}").into());
    }
    let block_time = params.block_time;
    let net = Network::start(Node::open(params, data.as_ref())?, cfg)?;
    if let Some(l) = net.local_addr() {
        println!("Mendengarkan di {l}");
    }
    let (start, mut shown) = (Instant::now(), None::<Instant>);
    while net.is_running() && limit.is_none_or(|l| start.elapsed() < l) {
        if shown.is_none_or(|t| t.elapsed() > Duration::from_secs(10)) {
            shown = Some(Instant::now());
            let h = net.health();
            println!(
                "tinggi {} | ujung {:.16} | peer {} ({} keluar) | mempool {} | alamat {} | diblokir {}",
                h.height,
                h.tip.to_string(),
                h.peers.len(),
                h.peers.iter().filter(|p| !p.inbound).count(),
                h.mempool,
                h.known_addresses,
                h.banned
            );
            h.warnings(block_time).iter().for_each(|w| println!("  peringatan: {w}"));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let failed = !net.is_running();
    net.stop();
    if failed { Err("node berhenti karena kesalahan penyimpanan".into()) } else { Ok(()) }
}
