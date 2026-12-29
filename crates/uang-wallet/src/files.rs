//! Berkas wallet di disk, dan berkas teks untuk memindahkan transaksi antar perangkat.

use crate::keystore::{self, Cost};
use crate::{builder::Unsigned, watch::WatchList, Signer, WalletError, RECEIVE};
use std::io::Write;
use std::path::{Path, PathBuf};
use uang_consensus::ChainParams;
use uang_core::{Decode, Encode, Hash256, Transaction};
use uang_crypto::{hex, tagged_hash, MasterSeed, SigAlg};

const UNSIGNED: &str = "UANG-TX-BELUM-DITANDATANGANI 1";
const SIGNED: &str = "UANG-TX-BERTANDA-TANGAN 1";

fn armor(title: &str, raw: &[u8]) -> String {
    let sum = tagged_hash("UANG/armor/v1", &[title.as_bytes(), raw]);
    format!("{title}\n{}\n{}\n", hex::encode(raw), hex::encode(&sum.0[..4]))
}
fn dearmor(title: &str, s: &str) -> Result<Vec<u8>, WalletError> {
    let l: Vec<_> = s.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let [head, body, sum] = l[..] else { return Err(WalletError::BadFile("isi tidak lengkap")) };
    if head != title {
        return Err(WalletError::BadFile("jenis berkas tidak sesuai"));
    }
    let raw = hex::decode(body).ok_or(WalletError::BadFile("bukan heksadesimal"))?;
    // Hanya mendeteksi salah salin; keamanan datang dari tanda tangan.
    if hex::encode(&tagged_hash("UANG/armor/v1", &[title.as_bytes(), &raw]).0[..4]) != sum {
        return Err(WalletError::BadFile("checksum tidak cocok"));
    }
    Ok(raw)
}

pub fn unsigned_to_text(u: &Unsigned) -> String {
    armor(UNSIGNED, &u.encode())
}
pub fn unsigned_from_text(s: &str, chain_id: &Hash256) -> Result<Unsigned, WalletError> {
    let u = Unsigned::decode(&dearmor(UNSIGNED, s)?).map_err(|_| WalletError::BadFile("transaksi rusak"))?;
    if u.chain_id != *chain_id {
        return Err(WalletError::WrongNetwork);
    }
    u.check()?;
    Ok(u)
}
pub fn signed_to_text(t: &Transaction) -> String {
    armor(SIGNED, &t.encode())
}
pub fn signed_from_text(s: &str) -> Result<Transaction, WalletError> {
    Transaction::decode(&dearmor(SIGNED, s)?).map_err(|_| WalletError::BadFile("transaksi rusak"))
}

/// Tulis berkas baru yang hanya bisa dibaca pemiliknya. Berkas yang sudah ada tidak pernah ditimpa.
pub fn write_new(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o.open(path)?;
    f.write_all(data)?;
    f.sync_all()
}
/// Ganti isi berkas secara atomik.
pub fn replace(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    write_new(&tmp, data)?;
    std::fs::rename(tmp, path)
}

/// Banyaknya alamat per akun di wallet baru: ML-DSA-65 dan SLH-DSA.
const ADDRESSES: (u32, u32) = (200, 10);
const MAX_ADDRESSES: u32 = 100_000;

fn io(path: &Path) -> impl Fn(std::io::Error) -> WalletError + '_ {
    move |e| WalletError::Io(format!("{}: {e}", path.display()))
}
/// Daftar alamat disimpan di samping berkas wallet.
pub fn list_path(wallet: &Path) -> PathBuf {
    let mut s = wallet.as_os_str().to_owned();
    s.push(".alamat");
    s.into()
}
/// Gagal bila salah satu berkasnya sudah ada.
pub fn check_absent(wallet: &Path) -> Result<(), WalletError> {
    match [wallet.to_path_buf(), list_path(wallet)].iter().find(|p| p.exists()) {
        Some(p) => Err(WalletError::Io(format!("{} sudah ada dan tidak akan ditimpa", p.display()))),
        None => Ok(()),
    }
}
/// Simpan seed terenkripsi dan daftar alamatnya. Berkas lama tidak pernah ditimpa.
pub fn create(p: &ChainParams, wallet: &Path, seed: MasterSeed, password: &str) -> Result<(Signer, WatchList), WalletError> {
    check_absent(wallet)?;
    write_new(wallet, &keystore::seal(&seed, password, &p.genesis_hash, Cost::DEFAULT)?).map_err(io(wallet))?;
    let signer = Signer::new(seed);
    let list = WatchList::generate(&signer, ADDRESSES.0, ADDRESSES.1);
    let path = list_path(wallet);
    write_new(&path, list.to_text(p.name, p.hrp).as_bytes()).map_err(io(&path))?;
    Ok((signer, list))
}
pub fn load_list(p: &ChainParams, wallet: &Path) -> Result<WatchList, WalletError> {
    let path = list_path(wallet);
    WatchList::from_text(&std::fs::read_to_string(&path).map_err(io(&path))?, p.name, p.hrp)
}
pub fn unlock(p: &ChainParams, wallet: &Path, password: &str) -> Result<Signer, WalletError> {
    Ok(Signer::new(keystore::open(&std::fs::read(wallet).map_err(io(wallet))?, password, &p.genesis_hash)?))
}
/// Buat ulang daftar dengan `count` alamat per akun. Juga dipakai bila berkas daftarnya hilang.
pub fn extend(p: &ChainParams, wallet: &Path, s: &Signer, count: u32) -> Result<WatchList, WalletError> {
    let path = list_path(wallet);
    let old = if path.exists() { load_list(p, wallet)?.account(SigAlg::MlDsa65, RECEIVE).count() as u32 } else { 0 };
    if count <= old || count > MAX_ADDRESSES {
        return Err(WalletError::Io(format!("jumlah alamat harus lebih dari {old} dan paling banyak {MAX_ADDRESSES}")));
    }
    let list = WatchList::generate(s, count, (count / 20).max(ADDRESSES.1));
    replace(&path, list.to_text(p.name, p.hrp).as_bytes()).map_err(io(&path))?;
    Ok(list)
}
