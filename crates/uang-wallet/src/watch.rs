//! Daftar alamat tanpa rahasia. Cukup untuk melihat saldo dan menyiapkan transaksi.
//!
//! Skema tanda tangan ini tidak mengenal turunan kunci publik, jadi alamat dibuat di muka
//! oleh pemegang seed. Berkasnya berupa teks: jaringan di baris pertama, lalu
//! `algoritma akun indeks alamat` per baris.

use crate::{KeyPath, Signer, WalletError, CHANGE, RECEIVE};
use std::collections::HashMap;
use uang_core::Lock;
use uang_crypto::{address::Hrp, Address, SigAlg};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchList {
    /// Urut menurut pembuatannya.
    entries: Vec<(KeyPath, Lock)>,
    by_lock: HashMap<Lock, KeyPath>,
}

impl WatchList {
    /// Buat `count` alamat per akun untuk ML-DSA-65, dan `slh_count` untuk SLH-DSA (lebih lambat).
    pub fn generate(s: &Signer, count: u32, slh_count: u32) -> Self {
        let mut paths = vec![];
        for (alg, n) in [(SigAlg::MlDsa65, count), (SigAlg::SlhDsaShake128s, slh_count)] {
            for account in [RECEIVE, CHANGE] {
                paths.extend((0..n).map(|index| KeyPath { alg, account, index }));
            }
        }
        // Setiap thread mengambil jalur berselang, supaya SLH-DSA yang lambat terbagi rata.
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
        let mut v = vec![None; paths.len()];
        std::thread::scope(|t| {
            let jobs: Vec<_> = (0..threads)
                .map(|k| {
                    let paths = &paths;
                    t.spawn(move || (k..paths.len()).step_by(threads).map(|i| (i, s.address(paths[i]))).collect::<Vec<_>>())
                })
                .collect();
            for (i, l) in jobs.into_iter().flat_map(|j| j.join().expect("thread alamat")) {
                v[i] = Some((paths[i], l));
            }
        });
        let v = v.into_iter().map(|x| x.expect("setiap jalur dikerjakan")).collect();
        Self::from_entries(v)
    }
    fn from_entries(entries: Vec<(KeyPath, Lock)>) -> Self {
        let by_lock = entries.iter().map(|(p, l)| (*l, *p)).collect();
        Self { entries, by_lock }
    }
    pub fn path(&self, l: &Lock) -> Option<KeyPath> {
        self.by_lock.get(l).copied()
    }
    pub fn account(&self, alg: SigAlg, account: u32) -> impl Iterator<Item = (u32, Lock)> + '_ {
        self.entries.iter().filter(move |(p, _)| p.alg == alg && p.account == account).map(|(p, l)| (p.index, *l))
    }
    /// Alamat pertama yang belum pernah terlihat di rantai atau mempool.
    pub fn first_unused(&self, alg: SigAlg, account: u32, used: impl Fn(&Lock) -> bool) -> Result<(KeyPath, Lock), WalletError> {
        // Setelah pemakaian terakhir, bukan celah di tengah: alamat lama mungkin sudah pernah dibagikan.
        let all: Vec<_> = self.account(alg, account).collect();
        let next = all.iter().rposition(|(_, l)| used(l)).map_or(0, |i| i + 1);
        let (index, l) = all.get(next).ok_or(WalletError::NeedMoreAddresses)?;
        Ok((KeyPath { alg, account, index: *index }, *l))
    }

    pub fn to_text(&self, network: &str, hrp: Hrp) -> String {
        let mut s = format!("UANG-ALAMAT 1 {network}\n");
        for (p, l) in &self.entries {
            s += &format!("{} {} {} {}\n", p.alg.id(), p.account, p.index, l.encode(hrp));
        }
        s
    }
    pub fn from_text(s: &str, network: &str, hrp: Hrp) -> Result<Self, WalletError> {
        let mut lines = s.lines();
        match lines.next().and_then(|l| l.strip_prefix("UANG-ALAMAT 1 ")) {
            Some(n) if n == network => {}
            Some(_) => return Err(WalletError::WrongNetwork),
            None => return Err(WalletError::BadFile("bukan daftar alamat UANG")),
        }
        let parse = |l: &str| {
            let f: Vec<_> = l.split(' ').collect();
            let [alg, account, index, addr] = f[..] else { return None };
            let alg = SigAlg::from_id(alg.parse().ok()?)?;
            let lock = Address::decode(addr, hrp).ok()?;
            let p = KeyPath { alg, account: account.parse().ok()?, index: index.parse().ok()? };
            (lock.version == alg.id()).then_some((p, lock))
        };
        let v: Option<Vec<_>> = lines.map(parse).collect();
        Ok(Self::from_entries(v.ok_or(WalletError::BadFile("baris alamat rusak"))?))
    }
    /// Buktikan bahwa setiap alamat memang berasal dari seed ini.
    pub fn verify(&self, s: &Signer) -> bool {
        self.entries.iter().all(|(p, l)| s.address(*p) == *l)
    }
}
