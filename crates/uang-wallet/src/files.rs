//! Berkas teks untuk memindahkan transaksi antar perangkat, dan penulisan berkas yang aman.

use crate::{builder::Unsigned, WalletError};
use std::io::Write;
use std::path::Path;
use uang_core::{Decode, Encode, Hash256, Transaction};
use uang_crypto::{hex, tagged_hash};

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
