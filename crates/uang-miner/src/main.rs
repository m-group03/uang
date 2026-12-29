//! uang-miner: solo mining dengan node penuh di dalamnya, sendirian atau tersambung ke jaringan P2P.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use uang_consensus::{difficulty::relative_difficulty, subsidy::block_subsidy, ChainParams};
use uang_core::format_amount;
use uang_crypto::{hex, Address, MasterSeed, SigAlg};
use uang_network::cli::{net_config, take};
use uang_network::{discovery::random_u64, NetConfig, Network};
use uang_node::{chain_manager::Accepted, Node};

const HELP: &str = "\
uang-miner - penambang solo UANG

  uang-miner keygen --out BERKAS [--alg mldsa65|slhdsa128s] [--network devnet]
      Buat seed baru dan tampilkan alamatnya. Seed TIDAK terenkripsi: khusus devnet.
  uang-miner mine --address ALAMAT [--data DIR] [--blocks N] [--threads N] [--network devnet]
                  [--listen IP:PORT] [--peer IP:PORT]... [--seed IP:PORT]... [--private]
      Tambang N blok (bawaan: terus sampai dihentikan). Dengan --listen, --peer, atau --seed,
      penambang tersambung ke jaringan UANG: menyinkronkan rantai dulu, lalu menyebarkan blok.
  uang-miner status [--data DIR] [--network devnet]
      Validasi ulang seluruh rantai dari genesis dan periksa suplai.";

type Res<T> = Result<T, Box<dyn std::error::Error>>;

fn finish(rest: &[String]) -> Res<()> {
    rest.first().map_or(Ok(()), |a| Err(format!("argumen tidak dikenal: {a}").into()))
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).expect("jam sistem sebelum 1970").as_secs()
}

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
    let mut argv: Vec<_> = std::env::args().skip(1).collect();
    if argv.is_empty() || argv.iter().any(|a| a == "--help" || a == "-h") {
        println!("{HELP}");
        return Ok(());
    }
    let cmd = argv.remove(0);
    let mut a = argv;
    let net = take(&mut a, "--network")?.unwrap_or_else(|| "devnet".into());
    let params = ChainParams::by_name(&net).ok_or("jaringan tidak dikenal (devnet atau regtest)")?;
    let data = take(&mut a, "--data")?.map_or_else(|| PathBuf::from(format!("uang-data-{net}")), PathBuf::from);
    match cmd.as_str() {
        "keygen" => {
            let out = take(&mut a, "--out")?.ok_or("--out wajib diisi")?;
            let alg = match take(&mut a, "--alg")?.as_deref() {
                None | Some("mldsa65") => SigAlg::MlDsa65,
                Some("slhdsa128s") => SigAlg::SlhDsaShake128s,
                Some(_) => return Err("--alg harus mldsa65 atau slhdsa128s".into()),
            };
            finish(&a)?;
            keygen(&params, Path::new(&out), alg)
        }
        "mine" => {
            let addr = take(&mut a, "--address")?.ok_or("--address wajib diisi")?;
            let addr = Address::decode(&addr, params.hrp)?;
            let blocks = take(&mut a, "--blocks")?.map(|s| s.parse()).transpose()?;
            let threads = match take(&mut a, "--threads")? {
                Some(s) => s.parse()?,
                None => std::thread::available_parallelism()?.get(),
            };
            let cfg = net_config(&mut a, &data)?;
            finish(&a)?;
            mine(params, &data, addr, blocks, threads, cfg)
        }
        "status" => {
            finish(&a)?;
            status(params, &data)
        }
        _ => Err(format!("perintah tidak dikenal: {cmd}\n\n{HELP}").into()),
    }
}

fn keygen(p: &ChainParams, out: &Path, alg: SigAlg) -> Res<()> {
    let seed = MasterSeed::generate()?;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o.open(out).map_err(|e| format!("tidak bisa membuat {}: {e}", out.display()))?;
    writeln!(f, "{}", hex::encode(seed.expose()))?;
    f.sync_all()?;
    println!("Seed disimpan di {} (tidak terenkripsi, khusus {})", out.display(), p.name);
    println!("Alamat: {}", seed.derive(alg, 0, 0).address().encode(p.hrp));
    Ok(())
}

/// Tunggu peer pertama dan sinkronisasi awal, supaya tidak menambang di rantai usang.
fn wait_for_sync(net: &Network) {
    println!("Mencari peer...");
    let start = Instant::now();
    while net.health().peers.is_empty() {
        if start.elapsed() > Duration::from_secs(30) {
            println!("Belum ada peer; menambang sendirian sambil terus mencari.");
            return;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let mut quiet = Instant::now();
    let mut shown = Instant::now();
    while quiet.elapsed() < Duration::from_secs(3) {
        if net.is_syncing() {
            quiet = Instant::now();
        }
        if shown.elapsed() > Duration::from_secs(5) {
            shown = Instant::now();
            println!("Sinkronisasi: tinggi {}", net.with_node(|n| n.chain.height()));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn mine(p: ChainParams, data: &Path, addr: Address, blocks: Option<u32>, threads: usize, cfg: NetConfig) -> Res<()> {
    let node = Node::open(p.clone(), data)?;
    println!("Jaringan {}, tinggi {}, {threads} thread, {} MiB per thread", p.name, node.chain.height(), p.pow.memory_bytes() >> 20);
    let online = cfg.listen.is_some() || !cfg.peers.is_empty() || !cfg.seeds.is_empty();
    // Tanpa opsi jaringan, tidak ada satu pun sambungan yang dibuat.
    let net = Network::start(node, NetConfig { discover: online, ..cfg.clone() })?;
    if let Some(l) = net.local_addr() {
        println!("Mendengarkan di {l}");
    }
    if !cfg.peers.is_empty() || !cfg.seeds.is_empty() {
        wait_for_sync(&net);
    }
    let (hashes, start) = (AtomicU64::new(0), Instant::now());
    let mut found = 0;
    while blocks.is_none_or(|n| found < n) {
        if !net.is_running() {
            return Err("node berhenti karena kesalahan penyimpanan".into());
        }
        let tip = net.tip_sequence();
        // Penanda acak: dua mesin dengan alamat sama tidak mengulang pencarian yang persis sama.
        let extra = random_u64().to_le_bytes().to_vec();
        let mut b = net.with_node(|n| n.block_template(addr, extra, now()));
        let stop = AtomicBool::new(false);
        // Ganti templat setiap 30 detik (stempel waktu, transaksi baru) atau begitu ada blok baru.
        let solved = std::thread::scope(|s| {
            let (tx, rx) = std::sync::mpsc::channel::<()>();
            let (stop, net) = (&stop, &net);
            s.spawn(move || {
                let end = Instant::now() + Duration::from_secs(30);
                while rx.recv_timeout(Duration::from_millis(50)) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                    if Instant::now() > end || net.tip_sequence() != tip || !net.is_running() {
                        return stop.store(true, Relaxed);
                    }
                }
            });
            let r = uang_miner::mine(p.pow, &b.header, threads, stop, &hashes);
            drop(tx);
            r
        });
        let Some(header) = solved else { continue };
        b.header = header;
        let value: u64 = b.transactions[0].outputs.iter().map(|o| o.value).sum();
        let hash = b.hash();
        if !matches!(net.submit_block(b)?, Accepted::Active { .. }) {
            println!("Blok {} kalah cepat dari blok lain", header.height);
            continue;
        }
        found += 1;
        println!(
            "Blok {} | {:.16}... | difficulty {:.2} | {:.0} H/s | hadiah {} (subsidi {}) | {} peer",
            header.height,
            hash.to_string(),
            relative_difficulty(&p, header.bits),
            hashes.load(Relaxed) as f64 / start.elapsed().as_secs_f64(),
            format_amount(value),
            format_amount(block_subsidy(&p, header.height)),
            net.health().peers.len(),
        );
    }
    // Beri waktu pengumuman blok terakhir dan permintaan isinya dari peer.
    if !net.health().peers.is_empty() {
        std::thread::sleep(Duration::from_secs(2));
    }
    net.stop();
    Ok(())
}

fn status(p: ChainParams, data: &Path) -> Res<()> {
    if !data.exists() {
        return Err(format!("direktori data {} tidak ada", data.display()).into());
    }
    let t = Instant::now();
    let node = Node::open(p.clone(), data)?;
    let (hash, tip) = node.chain.tip();
    let (actual, cap) = node.chain.supply();
    println!("Jaringan        : {}", p.name);
    println!("Tinggi          : {} (divalidasi ulang dalam {:.1} detik)", tip.height, t.elapsed().as_secs_f64());
    println!("Ujung           : {hash}");
    println!("Difficulty      : {:.2} (berikutnya {:.2})", relative_difficulty(&p, tip.bits), relative_difficulty(&p, node.chain.next_bits()));
    println!("UTXO            : {}", node.chain.utxo().len());
    println!("Suplai (UTXO)   : {}", format_amount(u64::try_from(actual)?));
    println!("Batas (rumus)   : {}", format_amount(cap));
    if actual > u128::from(cap) {
        return Err("suplai melebihi batas!".into());
    }
    println!("Pemeriksaan suplai: LULUS");
    Ok(())
}
