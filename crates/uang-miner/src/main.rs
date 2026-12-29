//! uang-miner: solo mining dengan node penuh di dalamnya, sendirian atau tersambung ke jaringan P2P.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use uang_consensus::{difficulty::relative_difficulty, subsidy::block_subsidy, ChainParams};
use serde_json::{json, Value};
use uang_core::{format_amount, Block, Encode};
use uang_crypto::{address::Hrp, hex, Address, MasterSeed, SigAlg};
use uang_network::cli::{net_config, take};
use uang_network::{discovery::random_u64, NetConfig, Network};
use uang_rpc::Client;
use uang_node::{chain_manager::{Accepted, Options}, Node};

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

/// Asal templat blok: node di dalam proses ini, atau `uang-node` lewat RPC.
trait Source: Sync {
    fn template(&self, addr: Address, extra: Vec<u8>) -> Res<Block>;
    /// `true` bila blok menjadi ujung rantai.
    fn submit(&self, b: Block) -> Res<bool>;
    /// Berubah setiap kali ujung rantai berubah.
    fn sequence(&self) -> u64;
    fn is_running(&self) -> bool;
}
impl Source for Network {
    fn template(&self, addr: Address, extra: Vec<u8>) -> Res<Block> {
        Ok(self.with_node(|n| n.block_template(addr, extra, now())))
    }
    fn submit(&self, b: Block) -> Res<bool> {
        Ok(matches!(self.submit_block(b)?, Accepted::Active { .. }))
    }
    fn sequence(&self) -> u64 {
        self.tip_sequence()
    }
    fn is_running(&self) -> bool {
        Network::is_running(self)
    }
}

struct Remote {
    client: Client,
    hrp: Hrp,
    /// Dinaikkan pengamat setiap ujung berubah; `u64::MAX` = node tidak menjawab.
    sequence: Arc<AtomicU64>,
}
impl Remote {
    fn connect(p: &ChainParams, dir: &Path) -> Res<Self> {
        let client = Client::for_chain(dir, &p.genesis_hash)?;
        let mut tip = client.call("getinfo", Value::Null)?["tip"].clone();
        let sequence = Arc::new(AtomicU64::new(0));
        let (c, s) = (client.clone(), sequence.clone());
        std::thread::spawn(move || {
            while let Ok(new) = c.call("waittip", json!({ "tip": tip })) {
                if new != tip {
                    tip = new;
                    s.fetch_add(1, Relaxed);
                }
            }
            s.store(u64::MAX, Relaxed);
        });
        Ok(Self { client, hrp: p.hrp, sequence })
    }
}
impl Source for Remote {
    fn template(&self, addr: Address, extra: Vec<u8>) -> Res<Block> {
        let v = self.client.call("getblocktemplate", json!({ "address": addr.encode(self.hrp), "extra": hex::encode(&extra) }))?;
        Ok(uang_rpc::client::from_hex(&v["block"])?)
    }
    fn submit(&self, b: Block) -> Res<bool> {
        Ok(self.client.call("submitblock", json!({ "block": hex::encode(&b.encode()) }))?["result"] == "aktif")
    }
    fn sequence(&self) -> u64 {
        self.sequence.load(Relaxed)
    }
    fn is_running(&self) -> bool {
        self.sequence() != u64::MAX
    }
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
    let mut found = 0;
    while blocks.is_none_or(|n| found < n) {
        if !net.is_running() {
            return Err("node berhenti".into());
        }
        let tip = net.sequence();
        // Penanda acak: dua mesin dengan alamat sama tidak mengulang pencarian yang persis sama.
        let extra = random_u64().to_le_bytes().to_vec();
        let mut b = net.template(addr, extra)?;
        let stop = AtomicBool::new(false);
        // Ganti templat setiap 30 detik (stempel waktu, transaksi baru) atau begitu ada blok baru.
        let solved = std::thread::scope(|s| {
            let (tx, rx) = std::sync::mpsc::channel::<()>();
            let stop = &stop;
            s.spawn(move || {
                let end = Instant::now() + Duration::from_secs(30);
                while rx.recv_timeout(Duration::from_millis(50)) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                    if Instant::now() > end || net.sequence() != tip || !net.is_running() {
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
        if !net.submit(b)? {
            println!("Blok {} kalah cepat dari blok lain", header.height);
            continue;
        }
        found += 1;
        println!(
            "Blok {} | {:.16}... | difficulty {:.2} | {:.0} H/s | hadiah {} (subsidi {})",
            header.height,
            hash.to_string(),
            relative_difficulty(p, header.bits),
            hashes.load(Relaxed) as f64 / start.elapsed().as_secs_f64(),
            format_amount(value),
            format_amount(block_subsidy(p, header.height)),
        );
    }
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
