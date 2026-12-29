//! Wallet UANG. Hanya modul `sync` (fitur `online`) yang berbicara dengan node; kunci rahasia hanya ada di [`Signer`].

pub mod builder;
pub mod files;
pub mod keystore;
pub mod ledger;
pub mod mnemonic;
#[cfg(feature = "online")]
pub mod sync;
pub mod watch;

use std::collections::HashMap;
use uang_core::{Lock, Transaction};
use uang_crypto::{MasterSeed, SigAlg};

/// Akun 0 untuk menerima, akun 1 untuk kembalian.
pub const RECEIVE: u32 = 0;
pub const CHANGE: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WalletError {
    /// Kata sandi salah atau berkas dirusak; AEAD tidak bisa membedakannya.
    WrongPassword,
    BadFile(&'static str),
    Phrase(String),
    WrongNetwork,
    NotOurs,
    InsufficientFunds { available: u64, needed: u64 },
    /// Terlalu banyak koin kecil untuk satu transaksi.
    TooManyInputs { max_value: u64 },
    BadAmount,
    FeeTooHigh { fee: u64, limit: u64 },
    NeedMoreAddresses,
    Crypto(String),
    Io(String),
}
impl std::fmt::Display for WalletError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use uang_core::format_amount as a;
        match self {
            Self::WrongPassword => write!(f, "kata sandi salah, atau berkas wallet rusak"),
            Self::BadFile(m) => write!(f, "berkas tidak sah: {m}"),
            Self::Phrase(m) => write!(f, "frasa pemulihan salah: {m}"),
            Self::WrongNetwork => write!(f, "berkas ini milik jaringan lain"),
            Self::NotOurs => write!(f, "transaksi memuat koin atau kembalian yang bukan milik wallet ini"),
            Self::InsufficientFunds { available, needed } => write!(f, "saldo tidak cukup: tersedia {}, butuh {} termasuk biaya", a(*available), a(*needed)),
            Self::TooManyInputs { max_value } => write!(f, "koin terlalu terpecah: satu transaksi hanya dapat mengirim sekitar {}. Kirim \"semua\" ke alamat sendiri untuk menggabungkannya", a(*max_value)),
            Self::BadAmount => write!(f, "jumlah tidak sah"),
            Self::FeeTooHigh { fee, limit } => write!(f, "biaya {} melebihi batas wajar {}", a(*fee), a(*limit)),
            Self::NeedMoreAddresses => write!(f, "alamat cadangan habis; jalankan perintah extend"),
            Self::Crypto(m) | Self::Io(m) => write!(f, "{m}"),
        }
    }
}
impl std::error::Error for WalletError {}

/// Letak kunci dalam pohon turunan seed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyPath {
    pub alg: SigAlg,
    pub account: u32,
    pub index: u32,
}

/// Satu-satunya bagian yang memegang rahasia.
pub struct Signer(MasterSeed);

impl Signer {
    pub fn new(seed: MasterSeed) -> Self {
        Self(seed)
    }
    pub fn seed(&self) -> &MasterSeed {
        &self.0
    }
    pub fn address(&self, p: KeyPath) -> Lock {
        self.0.derive(p.alg, p.account, p.index).address()
    }
    /// Tanda tangani setelah memastikan semua input dan kembalian benar-benar milik seed ini.
    /// Keterangan dari perangkat online tidak dipercaya begitu saja.
    pub fn sign(&self, u: &builder::Unsigned) -> Result<Transaction, WalletError> {
        u.check()?;
        if let Some((i, path)) = u.change {
            if u.tx.outputs[i as usize].lock != self.address(path) {
                return Err(WalletError::NotOurs);
            }
        }
        let mut keys = HashMap::new();
        for (o, path) in &u.spent {
            let k = keys.entry(*path).or_insert_with(|| self.0.derive(path.alg, path.account, path.index));
            if k.address() != o.lock {
                return Err(WalletError::NotOurs);
            }
        }
        let order: Vec<_> = u.spent.iter().map(|(_, p)| &keys[p]).collect();
        let spent: Vec<_> = u.spent.iter().map(|(o, _)| *o).collect();
        let mut tx = u.tx.clone();
        tx.sign(&u.chain_id, &spent, &order).map_err(|e| WalletError::Crypto(e.to_string()))?;
        Ok(tx)
    }
}
