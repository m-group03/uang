//! uang-app: wallet dan dasbor mining di browser, dengan full node di dalamnya.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::Arc;
use std::time::Duration;
use uang_app::App;
use uang_consensus::ChainParams;
use uang_network::{cli, NetConfig, Network};
use uang_node::{chain_manager::Options, Node};
use uang_rpc::{http::write_private, Client, RpcServer};

const HELP: &str = "\
uang-app - wallet dan dasbor mining UANG

  uang-app [--seed IP:PORT]... [--peer IP:PORT]... [--listen IP:PORT] [--private]
           [--node DIR] [--wallet BERKAS] [--port 17670] [--network devnet] [--no-open]

Menjalankan full node, lalu membuka halaman wallet di browser komputer ini.

  --seed, --peer   Node lain untuk disambungi. Tanpa ini node berjalan sendirian.
  --node     Direktori data node. Bila uang-node sudah berjalan di sana, node itu yang dipakai.
             Bawaan: ~/.uang/JARINGAN/node
  --wallet   Berkas wallet (bawaan: ~/.uang/JARINGAN/dompet)
  --port     Port halaman, hanya di 127.0.0.1
  --no-open  Jangan membuka browser; alamatnya tetap ditampilkan

Panduan: docs/APP.md";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Gagal: {e}");
            ExitCode::FAILURE
        }
    }
}

fn private_dir(p: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(p)
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut a: Vec<_> = std::env::args().skip(1).collect();
    if a.iter().any(|x| x == "--help" || x == "-h") {
        println!("{HELP}");
        return Ok(());
    }
    let name = cli::take(&mut a, "--network")?.unwrap_or_else(|| "devnet".into());
    let params = ChainParams::by_name(&name).ok_or("jaringan tidak dikenal (devnet atau regtest)")?;
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).ok_or("folder rumah tidak ditemukan")?;
    let base = PathBuf::from(home).join(".uang").join(&name);
    let node = cli::take(&mut a, "--node")?.map_or_else(|| base.join("node"), PathBuf::from);
    let wallet = cli::take(&mut a, "--wallet")?.map_or_else(|| base.join("dompet"), PathBuf::from);
    let port = cli::take(&mut a, "--port")?.map_or(Ok(17670), |s| s.parse())?;
    let quiet = cli::flag(&mut a, "--no-open");
    let cfg = cli::net_config(&mut a, &node)?;
    if let Some(x) = a.first() {
        return Err(format!("argumen tidak dikenal: {x}\n\n{HELP}").into());
    }
    private_dir(&base)?;

    let term = Arc::new(AtomicBool::new(false));
    let t = term.clone();
    ctrlc::set_handler(move || t.store(true, SeqCst))?;

    // Node yang sudah berjalan dipakai apa adanya; selain itu node dijalankan di proses ini.
    let own = if Client::for_chain(&node, &params.genesis_hash).is_ok() {
        println!("Memakai node yang sedang berjalan di {}", node.display());
        None
    } else {
        private_dir(&node)?;
        println!("Membuka node di {}", node.display());
        let discover = cfg.listen.is_some() || !cfg.peers.is_empty() || !cfg.seeds.is_empty();
        if !discover {
            println!("Tanpa --seed atau --peer: node ini berjalan sendirian.");
        }
        let n = Node::open_with(params.clone(), &node, Options::default())?;
        let net = Arc::new(Network::start(n, NetConfig { discover, ..cfg })?);
        let rpc = RpcServer::start(net.clone(), ([127, 0, 0, 1], 0).into(), &node)?;
        Some((net, rpc))
    };

    let app = App::start(params, &node, &wallet, port)?;
    println!("\nWallet terbuka di alamat ini, khusus untuk komputer ini:\n{}\n", app.url());
    println!("Siapa pun yang memegang alamat lengkap itu bisa melihat saldo Anda. Ctrl+C untuk berhenti.");
    let page = base.join("buka.html");
    if !quiet {
        // Browser diberi berkas pribadi, bukan alamat bertoken, karena argumen proses terlihat pengguna lain.
        write_private(&page, &format!("<!doctype html><meta charset=\"utf-8\"><meta name=\"referrer\" content=\"no-referrer\"><meta http-equiv=\"refresh\" content=\"0;url={}\">", app.url()))?;
        open(&page);
    }
    while !term.load(SeqCst) && own.as_ref().is_none_or(|(n, r)| n.is_running() && !r.quit_requested()) {
        std::thread::sleep(Duration::from_millis(100));
    }
    println!("Menutup...");
    let _ = std::fs::remove_file(&page);
    drop(app);
    if let Some((net, rpc)) = own {
        let failed = !net.is_running();
        rpc.stop();
        drop(net);
        if failed {
            return Err("node berhenti karena kesalahan penyimpanan".into());
        }
    }
    println!("Selesai.");
    Ok(())
}

fn open(p: &Path) {
    let (cmd, first): (&str, &[&str]) = if cfg!(target_os = "macos") {
        ("open", &[])
    } else if cfg!(windows) {
        ("cmd", &["/C", "start", ""])
    } else {
        ("xdg-open", &[])
    };
    if Command::new(cmd).args(first).arg(p).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().is_err() {
        println!("Browser tidak bisa dibuka otomatis; salin alamat di atas.");
    }
}
