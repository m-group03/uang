//! uang-wallet: wallet baris perintah.

#[cfg(feature = "online")]
mod online;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use uang_consensus::ChainParams;
use uang_core::format_amount;
use uang_crypto::{MasterSeed, SigAlg};
use uang_wallet::keystore::{self, Cost};
use uang_wallet::{builder::Unsigned, files, mnemonic, watch::WatchList, Signer, RECEIVE};
use zeroize::Zeroizing;

const HELP: &str = "\
uang-wallet - wallet UANG

Tanpa jaringan (aman di komputer yang tidak pernah online):
  create   --wallet BERKAS                 Buat wallet baru dan tampilkan frasa 24 kata
  restore  --wallet BERKAS                 Pulihkan wallet dari frasa 24 kata
  phrase   --wallet BERKAS                 Tampilkan lagi frasa pemulihan
  verify   --wallet BERKAS                 Periksa bahwa daftar alamat berasal dari seed wallet
  extend   --wallet BERKAS --count N       Perbanyak daftar alamat menjadi N per akun
  sign     --wallet BERKAS --in TX --out TX   Tanda tangani transaksi

Dengan jaringan (hanya butuh BERKAS.alamat, kecuali send):
  balance  --wallet BERKAS [JARINGAN]      Saldo
  receive  --wallet BERKAS [--alg slhdsa128s] [JARINGAN]   Alamat baru untuk menerima
  history  --wallet BERKAS [JARINGAN]      Riwayat transaksi
  send     --wallet BERKAS --to ALAMAT --amount 1.5|semua [--fee-rate N] [JARINGAN]
  prepare  sama seperti send, ditambah --out TX; hasilnya ditandatangani di perangkat offline
  broadcast --in TX [JARINGAN]             Siarkan transaksi yang sudah ditandatangani

JARINGAN, salah satu:
  --node DIR   Pakai uang-node yang sedang berjalan dengan direktori data itu (paling cepat)
  [--data DIR] [--peer IP:PORT]... [--seed IP:PORT]... [--private]   Jalankan node penuh sendiri
Umum: [--network devnet]  [--password-file BERKAS]  [--yes] melewati konfirmasi

BERKAS menyimpan seed terenkripsi. BERKAS.alamat hanya berisi alamat dan boleh disalin
ke perangkat online. Frasa 24 kata adalah satu-satunya cadangan yang diperlukan.";

type Res<T> = Result<T, Box<dyn std::error::Error>>;

struct Ctx {
    args: Vec<String>,
    params: ChainParams,
}
impl Ctx {
    fn take(&mut self, name: &str) -> Res<Option<String>> {
        let Some(i) = self.args.iter().position(|a| a == name) else { return Ok(None) };
        if i + 1 >= self.args.len() {
            return Err(format!("{name} butuh nilai").into());
        }
        self.args.remove(i);
        Ok(Some(self.args.remove(i)))
    }
    fn need(&mut self, name: &str) -> Res<String> {
        self.take(name)?.ok_or_else(|| format!("{name} wajib diisi").into())
    }
    fn flag(&mut self, name: &str) -> bool {
        let n = self.args.len();
        self.args.retain(|a| a != name);
        self.args.len() < n
    }
    fn done(&self) -> Res<()> {
        self.args.first().map_or(Ok(()), |a| Err(format!("argumen tidak dikenal: {a}").into()))
    }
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
    let mut args: Vec<_> = std::env::args().skip(1).collect();
    if args.is_empty() || args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{HELP}");
        return Ok(());
    }
    let cmd = args.remove(0);
    let mut c = Ctx { args, params: ChainParams::devnet() };
    if let Some(n) = c.take("--network")? {
        c.params = ChainParams::by_name(&n).ok_or("jaringan tidak dikenal (devnet atau regtest)")?;
    }
    let pass = Password(c.take("--password-file")?.map(PathBuf::from));
    match cmd.as_str() {
        "create" | "restore" => {
            let path = PathBuf::from(c.need("--wallet")?);
            c.done()?;
            for p in [path.clone(), list_path(&path)] {
                if p.exists() {
                    return Err(format!("{} sudah ada dan tidak akan ditimpa", p.display()).into());
                }
            }
            let seed = if cmd == "create" { MasterSeed::generate()? } else { mnemonic::decode(&secret_line("Frasa 24 kata: ")?)? };
            let password = pass.new_password()?;
            files::write_new(&path, &keystore::seal(&seed, &password, &c.params.genesis_hash, Cost::DEFAULT)?)?;
            println!("Membuat daftar alamat...");
            let signer = Signer::new(seed);
            let list = WatchList::generate(&signer, 200, 10);
            files::write_new(&list_path(&path), list.to_text(c.params.name, c.params.hrp).as_bytes())?;
            println!("Wallet tersimpan di {}", path.display());
            let first = list.account(SigAlg::MlDsa65, RECEIVE).next().expect("daftar tidak kosong").1;
            println!("Alamat pertama: {}", first.encode(c.params.hrp));
            if cmd == "create" {
                show_phrase(&signer);
            } else {
                println!("Bila wallet lama pernah memakai lebih dari 200 alamat, jalankan extend sebelum memeriksa saldo.");
            }
            Ok(())
        }
        "phrase" => {
            let path = PathBuf::from(c.need("--wallet")?);
            c.done()?;
            show_phrase(&unlock(&c.params, &path, &pass)?);
            Ok(())
        }
        "verify" => {
            let path = PathBuf::from(c.need("--wallet")?);
            c.done()?;
            let list = load_list(&c.params, &path)?;
            if !list.verify(&unlock(&c.params, &path, &pass)?) {
                return Err("daftar alamat TIDAK berasal dari seed ini. Jangan dipakai untuk menerima dana.".into());
            }
            println!("Daftar alamat cocok dengan seed.");
            Ok(())
        }
        "extend" => {
            let path = PathBuf::from(c.need("--wallet")?);
            let count: u32 = c.need("--count")?.parse()?;
            c.done()?;
            let old = load_list(&c.params, &path)?.account(SigAlg::MlDsa65, RECEIVE).count() as u32;
            if count <= old || count > 100_000 {
                return Err(format!("--count harus lebih dari {old} dan paling banyak 100000").into());
            }
            let list = WatchList::generate(&unlock(&c.params, &path, &pass)?, count, (count / 20).max(10));
            files::replace(&list_path(&path), list.to_text(c.params.name, c.params.hrp).as_bytes())?;
            println!("Daftar alamat kini {count} per akun.");
            Ok(())
        }
        "sign" => {
            let path = PathBuf::from(c.need("--wallet")?);
            let (input, out) = (c.need("--in")?, PathBuf::from(c.need("--out")?));
            let yes = c.flag("--yes");
            c.done()?;
            let u = files::unsigned_from_text(&std::fs::read_to_string(input)?, &c.params.genesis_hash)?;
            // Kembalian baru dipercaya setelah kuncinya diturunkan ulang, jadi tanda tangan dulu, lalu tampilkan.
            let tx = unlock(&c.params, &path, &pass)?.sign(&u)?;
            confirm(&c.params, &u, yes)?;
            files::write_new(&out, files::signed_to_text(&tx).as_bytes())?;
            println!("Tersimpan di {}. Siarkan dengan perintah broadcast.", out.display());
            Ok(())
        }
        #[cfg(feature = "online")]
        "balance" | "receive" | "history" | "send" | "prepare" | "broadcast" => online::run(&cmd, c, &pass),
        #[cfg(not(feature = "online"))]
        "balance" | "receive" | "history" | "send" | "prepare" | "broadcast" => {
            Err("biner ini dibangun tanpa kode jaringan; pakai di perangkat offline saja".into())
        }
        _ => Err(format!("perintah tidak dikenal: {cmd}\n\n{HELP}").into()),
    }
}

fn list_path(wallet: &Path) -> PathBuf {
    let mut s = wallet.as_os_str().to_owned();
    s.push(".alamat");
    s.into()
}
fn load_list(p: &ChainParams, wallet: &Path) -> Res<WatchList> {
    let path = list_path(wallet);
    let s = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(WatchList::from_text(&s, p.name, p.hrp)?)
}
fn unlock(p: &ChainParams, wallet: &Path, pass: &Password) -> Res<Signer> {
    let raw = std::fs::read(wallet).map_err(|e| format!("{}: {e}", wallet.display()))?;
    Ok(Signer::new(keystore::open(&raw, &pass.ask("Kata sandi wallet: ")?, &p.genesis_hash)?))
}

struct Password(Option<PathBuf>);
impl Password {
    fn ask(&self, prompt: &str) -> Res<Zeroizing<String>> {
        match &self.0 {
            Some(p) => {
                let raw = Zeroizing::new(std::fs::read_to_string(p)?);
                Ok(Zeroizing::new(raw.trim_end_matches(['\r', '\n']).to_owned()))
            }
            None => Ok(Zeroizing::new(rpassword::prompt_password(prompt)?)),
        }
    }
    fn new_password(&self) -> Res<Zeroizing<String>> {
        let a = self.ask("Kata sandi baru (minimal 8 karakter): ")?;
        if self.0.is_none() && a != self.ask("Ulangi kata sandi: ")? {
            return Err("kata sandi tidak sama".into());
        }
        Ok(a)
    }
}
/// Baca rahasia tanpa menampilkannya; dari pipa bila masukan bukan terminal.
fn secret_line(prompt: &str) -> Res<Zeroizing<String>> {
    use std::io::IsTerminal;
    if std::io::stdin().is_terminal() {
        return Ok(Zeroizing::new(rpassword::prompt_password(prompt)?));
    }
    let mut s = Zeroizing::new(String::new());
    std::io::stdin().read_line(&mut s)?;
    Ok(s)
}

fn show_phrase(s: &Signer) {
    println!("\nFRASA PEMULIHAN. Tulis di kertas, jangan difoto atau disimpan online.");
    println!("Siapa pun yang membacanya dapat mengambil semua dana. Bila hilang, dana tidak dapat dipulihkan.\n");
    let phrase = mnemonic::encode(s.seed());
    for (i, w) in phrase.split(' ').enumerate() {
        print!("{:>3}. {w:<10}", i + 1);
        if i % 4 == 3 {
            println!();
        }
    }
    println!();
}

fn confirm(p: &ChainParams, u: &Unsigned, yes: bool) -> Res<()> {
    println!("Jaringan : {}", p.name);
    for o in u.payments() {
        println!("Kirim    : {}\n  ke     : {}", format_amount(o.value), o.lock.encode(p.hrp));
    }
    println!("Biaya    : {} ({} byte)", format_amount(u.fee()?), u.size());
    if let Some((i, _)) = u.change {
        println!("Kembali  : {} ke wallet ini", format_amount(u.tx.outputs[i as usize].value));
    }
    if yes {
        return Ok(());
    }
    print!("Transaksi tidak bisa dibatalkan. Ketik \"kirim\" untuk melanjutkan: ");
    std::io::Write::flush(&mut std::io::stdout())?;
    let mut s = String::new();
    std::io::stdin().read_line(&mut s)?;
    if s.trim() == "kirim" { Ok(()) } else { Err("dibatalkan".into()) }
}
