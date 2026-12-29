//! uang-explorer: explorer blok di atas full node sendiri.

use std::path::PathBuf;
use std::process::ExitCode;
use uang_consensus::ChainParams;
use uang_explorer::{monitor::Watch, Explorer};

const HELP: &str = "\
uang-explorer - explorer blok UANG

  uang-explorer --node DIR [--listen 127.0.0.1:17660] [--network devnet]
                [--pantau otomatis|IP:PORT,IP:PORT...] [--pantau-data DIR]

  --node     Direktori data uang-node yang sedang berjalan dengan --archive
  --listen   Alamat halaman web. Bawaannya hanya bisa dibuka dari komputer ini.
  --pantau   Kumpulkan ukuran jaringan setiap menit dan tampilkan di /jaringan. Kata otomatis
             memantau setiap peer node ini yang juga menjalankan explorer di port 17660.
  --pantau-data   Tempat menyimpan ukuran (bawaan: DIR node/pantau)

Explorer hanya membaca. Panduan membukanya untuk umum: docs/EXPLORER.md";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Gagal: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let mut a: Vec<_> = std::env::args().skip(1).collect();
    if a.is_empty() || a.iter().any(|x| x == "--help" || x == "-h") {
        println!("{HELP}");
        return Ok(());
    }
    let mut take = |name: &str| -> Result<Option<String>, String> {
        let Some(i) = a.iter().position(|x| x == name) else { return Ok(None) };
        if i + 1 >= a.len() {
            return Err(format!("{name} butuh nilai"));
        }
        a.remove(i);
        Ok(Some(a.remove(i)))
    };
    let node = PathBuf::from(take("--node")?.ok_or("--node wajib diisi")?);
    let listen = take("--listen")?.unwrap_or_else(|| "127.0.0.1:17660".into()).parse().map_err(|_| "--listen harus IP:PORT")?;
    let net = take("--network")?.unwrap_or_else(|| "devnet".into());
    let mode = take("--pantau")?;
    let store = take("--pantau-data")?.map_or_else(|| node.join("pantau"), PathBuf::from);
    let watch = mode.map(|m| Watch::parse(&m, store)).transpose()?;
    if let Some(x) = a.first() {
        return Err(format!("argumen tidak dikenal: {x}"));
    }
    let params = ChainParams::by_name(&net).ok_or("jaringan tidak dikenal (devnet atau regtest)")?;
    let e = Explorer::start(params, &node, listen, watch)?;
    println!("Explorer di http://{}/ (Ctrl+C untuk berhenti)", e.addr());
    loop {
        std::thread::park();
    }
}
