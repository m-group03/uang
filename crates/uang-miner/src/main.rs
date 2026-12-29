//! uang-miner: solo mining dengan node penuh di dalamnya, sendirian atau tersambung ke jaringan P2P.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};
use uang_consensus::{difficulty::relative_difficulty, subsidy::block_subsidy, ChainParams};
use uang_core::format_amount;
use uang_miner::session::{self, Remote, Source};
use uang_crypto::{hex, Address, MasterSeed, SigAlg};
use uang_network::cli::{net_config, take};
use uang_network::{NetConfig, Network};
use uang_node::{chain_manager::Options, Node};

const HELP: &str = "\
uang-miner - penambang solo UANG

  uang-miner keygen --out BERKAS [--alg mldsa65|slhdsa128s] [--network devnet]
      Buat seed baru dan tampilkan alamatnya. Seed TIDAK terenkripsi: khusus devnet.
  uang-miner mine --address ALAMAT [--data DIR] [--blocks N] [--threads N] [--network devnet]
                  [--node DIR | --listen IP:PORT] [--peer IP:PORT]... [--seed IP:PORT]... [--private]
      Tambang N blok (bawaan: terus sampai dihentikan). Dengan --listen, --peer, atau --seed,
      penambang tersambung ke jaringan UANG: menyinkronkan rantai dulu, lalu menyebarkan blok.
      Dengan --node, pakai uang-node yang sedang berjalan dengan direktori data itu.
  uang-miner status [--data DIR] [--network devnet]
      Validasi ulang seluruh rantai dari genesis dan periksa suplai.";

type Res<T> = Result<T, Box<dyn std::error::Error>>;

fn finish(rest: &[String]) -> Res<()> {
    rest.first().map_or(Ok(()), |a| Err(format!("argumen tidak dikenal: {a}").into()))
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
            if let Some(dir) = take(&mut a, "--node")? {
                finish(&a)?;
                let src = Remote::connect(&params, Path::new(&dir))?;
                return mine(&params, &src, addr, blocks, threads);
            }
            let cfg = net_config(&mut a, &data)?;
            finish(&a)?;
            let net = start(&params, &data, &cfg)?;
            mine(&params, &net, addr, blocks, threads)?;
            // Beri waktu pengumuman blok terakhir dan permintaan isinya dari peer.
            if !net.health().peers.is_empty() {
                std::thread::sleep(Duration::from_secs(2));
            }
            net.stop();
            Ok(())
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

fn start(p: &ChainParams, data: &Path, cfg: &NetConfig) -> Res<Network> {
    let node = Node::open(p.clone(), data)?;
    println!("Jaringan {}, tinggi {}", p.name, node.chain.height());
    let online = cfg.listen.is_some() || !cfg.peers.is_empty() || !cfg.seeds.is_empty();
    // Tanpa opsi jaringan, tidak ada satu pun sambungan yang dibuat.
    let net = Network::start(node, NetConfig { discover: online, ..cfg.clone() })?;
    if let Some(l) = net.local_addr() {
        println!("Mendengarkan di {l}");
    }
    if !cfg.peers.is_empty() || !cfg.seeds.is_empty() {
        println!("Mencari peer dan menyinkronkan rantai...");
        if !net.wait_synced(Duration::from_secs(30), |h| println!("Sinkronisasi: tinggi {h}")) {
            println!("Belum ada peer; menambang sendirian sambil terus mencari.");
        }
    }
    Ok(net)
}

fn mine(p: &ChainParams, net: &dyn Source, addr: Address, blocks: Option<u32>, threads: usize) -> Res<()> {
    println!("Menambang dengan {threads} thread, {} MiB per thread", p.pow.memory_bytes() >> 20);
    let (hashes, start) = (AtomicU64::new(0), Instant::now());
    session::run(p, net, addr, blocks, threads, &hashes, &AtomicBool::new(false), &mut |b| {
        if !b.active {
            return println!("Blok {} kalah cepat dari blok lain", b.header.height);
        }
        println!(
            "Blok {} | {:.16}... | difficulty {:.2} | {:.0} H/s | hadiah {} (subsidi {})",
            b.header.height,
            b.header.hash().to_string(),
            relative_difficulty(p, b.header.bits),
            hashes.load(Relaxed) as f64 / start.elapsed().as_secs_f64(),
            format_amount(b.reward),
            format_amount(block_subsidy(p, b.header.height)),
        );
    })?;
    Ok(())
}

/// Audit memakai basis data sementara, sehingga data node tidak berubah.
const AUDIT: &str = "audit.redb";

fn status(p: ChainParams, data: &Path) -> Res<()> {
    if !data.exists() {
        return Err(format!("direktori data {} tidak ada", data.display()).into());
    }
    let t = Instant::now();
    let node = Node::open_with(p.clone(), data, Options { reindex: true, state_file: AUDIT, ..Options::default() })?;
    let (hash, tip) = node.chain.tip();
    let (actual, cap) = node.chain.audit()?;
    println!("Jaringan        : {}", p.name);
    println!("Tinggi          : {} (divalidasi ulang dalam {:.1} detik)", tip.height, t.elapsed().as_secs_f64());
    println!("Ujung           : {hash}");
    println!("Difficulty      : {:.2} (berikutnya {:.2})", relative_difficulty(&p, tip.bits), relative_difficulty(&p, node.chain.next_bits()));
    println!("UTXO            : {}", node.chain.coin_count()?);
    println!("Suplai (UTXO)   : {}", format_amount(u64::try_from(actual)?));
    println!("Batas (rumus)   : {}", format_amount(cap));
    if actual > u128::from(cap) {
        return Err("suplai melebihi batas!".into());
    }
    println!("Pemeriksaan suplai: LULUS");
    drop(node);
    std::fs::remove_file(data.join(AUDIT))?;
    Ok(())
}
