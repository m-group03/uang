//! UTXO, data pembatalan, dan indeks blok di disk (redb).
//!
//! Semua perubahan satu blok atau satu reorganisasi berada dalam satu transaksi: terjadi
//! seluruhnya atau tidak sama sekali. Bersama tiap commit dicatat sampai mana log blok sudah
//! diproses, sehingga setelah mati mendadak hanya ekor log yang diputar ulang.

use crate::{Pos, StorageError};
use redb::{Database, Durability, ReadOnlyTable, ReadableDatabase, ReadableTable, TableDefinition, WriteTransaction};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;
use uang_consensus::{validation::check_block_connects, ChainParams, Coin, ConsensusError, UtxoView};
use uang_core::encoding::Reader;
use uang_core::{Block, BlockHeader, Decode, Encode, Hash256, Lock, OutPoint, TxOut};

type Bytes = &'static [u8];
const META: TableDefinition<&str, Bytes> = TableDefinition::new("meta");
/// txid ‖ indeks -> nilai, kunci, tinggi, coinbase
const UTXO: TableDefinition<Bytes, Bytes> = TableDefinition::new("utxo");
/// hash blok -> koin yang dibelanjakan blok itu
const UNDO: TableDefinition<Bytes, Bytes> = TableDefinition::new("undo");
/// urutan diterima -> letak di log, tidak sah, header
const BLOCKS: TableDefinition<u64, Bytes> = TableDefinition::new("blocks");
const APPROVED: TableDefinition<Bytes, ()> = TableDefinition::new("approved");
/// Mode arsip. txid -> hash blok ‖ urutan dalam blok
const TXS: TableDefinition<Bytes, Bytes> = TableDefinition::new("txs");
/// Mode arsip. alamat ‖ tinggi BE ‖ urutan BE -> txid ‖ perubahan saldo i64
const HISTORY: TableDefinition<Bytes, Bytes> = TableDefinition::new("history");
/// Mode arsip. alamat -> saldo u64 ‖ jumlah transaksi u64
const BALANCES: TableDefinition<Bytes, Bytes> = TableDefinition::new("balances");

const VERSION: u8 = 1;
/// Naik bila isi indeks arsip berubah; 0 = bukan arsip.
const ARCHIVE_VERSION: u8 = 2;

fn db(e: impl Into<redb::Error>) -> StorageError {
    StorageError::State(e.into().to_string())
}
fn broken(what: &str) -> StorageError {
    StorageError::State(format!("catatan {what} rusak"))
}

fn outpoint_key(o: &OutPoint) -> [u8; 36] {
    o.encode().try_into().expect("36 byte")
}
fn put_coin(o: &mut Vec<u8>, c: &Coin) {
    c.output.encode_to(o);
    o.extend_from_slice(&c.height.to_le_bytes());
    o.push(u8::from(c.coinbase));
}
fn read_coin(r: &mut Reader<'_>) -> Result<Coin, StorageError> {
    let mut f = || Ok::<_, uang_core::DecodeError>(Coin { output: TxOut::decode_from(r)?, height: r.u32()?, coinbase: r.u8()? == 1 });
    f().map_err(|_| broken("koin"))
}
fn lock_key(l: &Lock) -> [u8; 33] {
    let mut k = [l.version; 33];
    k[1..].copy_from_slice(&l.hash.0);
    k
}
fn history_key(l: &Lock, height: u32, n: u32) -> Vec<u8> {
    [lock_key(l).as_slice(), &height.to_be_bytes(), &n.to_be_bytes()].concat()
}

/// Pembaca UTXO untuk aturan konsensus. Kegagalan disk dicatat terpisah, karena "koin tidak ada"
/// dan "koin tidak terbaca" berbeda: yang kedua tidak boleh membuat blok dianggap tidak sah.
pub struct View<T> {
    table: T,
    error: RefCell<Option<StorageError>>,
}
impl<T: ReadableTable<Bytes, Bytes>> View<T> {
    fn new(table: T) -> Self {
        Self { table, error: RefCell::new(None) }
    }
    fn get(&self, o: &OutPoint) -> Result<Option<Coin>, StorageError> {
        let v = self.table.get(outpoint_key(o).as_slice()).map_err(db)?;
        v.map(|g| read_coin(&mut Reader::new(g.value()))).transpose()
    }
    /// Wajib dipanggil sebelum mempercayai hasil pemeriksaan apa pun yang memakai pembaca ini.
    pub fn finish(self) -> Result<T, StorageError> {
        self.error.into_inner().map_or(Ok(self.table), Err)
    }
}
impl<T: ReadableTable<Bytes, Bytes>> UtxoView for View<T> {
    fn coin(&self, o: &OutPoint) -> Option<Coin> {
        self.get(o).unwrap_or_else(|e| {
            self.error.borrow_mut().get_or_insert(e);
            None
        })
    }
}
pub type ReadView = View<ReadOnlyTable<Bytes, Bytes>>;

/// Hasil menyambungkan blok: aturan dilanggar, atau penyimpanan gagal.
#[derive(Debug)]
pub enum ConnectError {
    Invalid(ConsensusError),
    Storage(StorageError),
}
impl From<StorageError> for ConnectError {
    fn from(e: StorageError) -> Self {
        Self::Storage(e)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct StoredBlock {
    pub header: BlockHeader,
    pub pos: Pos,
    pub invalid: bool,
}

/// Isi basis data yang dibutuhkan saat node dibuka.
pub struct Loaded {
    pub tip: Hash256,
    /// Log blok sudah diproses sampai di sini.
    pub log_end: Pos,
    /// Menurut urutan diterima, tanpa genesis.
    pub blocks: Vec<StoredBlock>,
    pub approved: Vec<Hash256>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Totals {
    value: u128,
    coins: u64,
}

pub struct StateDb {
    db: Database,
    archive: bool,
}

impl StateDb {
    /// Buka atau buat. Basis data milik jaringan atau mode lain ditolak.
    pub fn open(path: &Path, chain_id: &Hash256, archive: bool) -> Result<Self, StorageError> {
        let base = Database::builder().set_cache_size(128 * 1024 * 1024).create(path).map_err(db)?;
        let want = [&[VERSION, if archive { ARCHIVE_VERSION } else { 0 }], chain_id.0.as_slice()].concat();
        let t = base.begin_write().map_err(db)?;
        {
            let mut meta = t.open_table(META).map_err(db)?;
            let have = meta.get("id").map_err(db)?.map(|g| g.value().to_vec());
            match have {
                None => {
                    meta.insert("id", want.as_slice()).map_err(db)?;
                }
                Some(h) if h == want => {}
                Some(h) if h.len() == want.len() && h[2..] != want[2..] => return Err(StorageError::WrongFile),
                Some(_) => return Err(StorageError::State("dibuat dengan versi atau mode arsip yang berbeda".into())),
            }
            t.open_table(UTXO).map_err(db)?;
            t.open_table(UNDO).map_err(db)?;
            t.open_table(BLOCKS).map_err(db)?;
            t.open_table(APPROVED).map_err(db)?;
            t.open_table(TXS).map_err(db)?;
            t.open_table(HISTORY).map_err(db)?;
            t.open_table(BALANCES).map_err(db)?;
        }
        t.commit().map_err(db)?;
        Ok(Self { db: base, archive })
    }
    pub fn is_archive(&self) -> bool {
        self.archive
    }

    /// `None` bila basis data masih kosong.
    pub fn load(&self) -> Result<Option<Loaded>, StorageError> {
        let t = self.db.begin_read().map_err(db)?;
        let meta = t.open_table(META).map_err(db)?;
        let Some(raw) = meta.get("tip").map_err(db)?.map(|g| g.value().to_vec()) else { return Ok(None) };
        let mut r = Reader::new(&raw);
        let mut head = || Ok::<_, uang_core::DecodeError>((r.hash()?, Pos { segment: r.u32()?, offset: r.u64()? }));
        let (tip, log_end) = head().map_err(|_| broken("ujung"))?;
        let mut blocks = vec![];
        for (i, row) in t.open_table(BLOCKS).map_err(db)?.iter().map_err(db)?.enumerate() {
            let (k, v) = row.map_err(db)?;
            let mut r = Reader::new(v.value());
            let mut f = || {
                Ok::<_, uang_core::DecodeError>(StoredBlock {
                    pos: Pos { segment: r.u32()?, offset: r.u64()? },
                    invalid: r.u8()? == 1,
                    header: BlockHeader::decode_from(&mut r)?,
                })
            };
            if k.value() != i as u64 {
                return Err(broken("urutan blok"));
            }
            blocks.push(f().map_err(|_| broken("blok"))?);
        }
        let mut approved = vec![];
        for row in t.open_table(APPROVED).map_err(db)?.iter().map_err(db)? {
            approved.push(Hash256(row.map_err(db)?.0.value().try_into().map_err(|_| broken("persetujuan"))?));
        }
        Ok(Some(Loaded { tip, log_end, blocks, approved }))
    }

    pub fn view(&self) -> Result<ReadView, StorageError> {
        Ok(View::new(self.db.begin_read().map_err(db)?.open_table(UTXO).map_err(db)?))
    }
    pub fn coin(&self, o: &OutPoint) -> Result<Option<Coin>, StorageError> {
        self.view()?.get(o)
    }
    fn totals(&self) -> Result<Totals, StorageError> {
        let t = self.db.begin_read().map_err(db)?;
        let meta = t.open_table(META).map_err(db)?;
        read_totals(&meta)
    }
    /// Jumlah nilai semua UTXO, dari penghitung yang diperbarui bersama setiap blok.
    pub fn total_value(&self) -> Result<u128, StorageError> {
        Ok(self.totals()?.value)
    }
    pub fn coin_count(&self) -> Result<u64, StorageError> {
        Ok(self.totals()?.coins)
    }
    /// Kunjungi seluruh UTXO menurut urutan kunci.
    pub fn for_each_coin(&self, mut f: impl FnMut(OutPoint, Coin)) -> Result<(), StorageError> {
        let t = self.db.begin_read().map_err(db)?;
        for row in t.open_table(UTXO).map_err(db)?.iter().map_err(db)? {
            let (k, v) = row.map_err(db)?;
            let o = OutPoint::decode(k.value()).map_err(|_| broken("kunci koin"))?;
            f(o, read_coin(&mut Reader::new(v.value()))?);
        }
        Ok(())
    }

    /// Mode arsip: blok yang memuat transaksi, dan urutannya.
    pub fn find_tx(&self, txid: &Hash256) -> Result<Option<(Hash256, u32)>, StorageError> {
        let t = self.db.begin_read().map_err(db)?;
        let v = t.open_table(TXS).map_err(db)?.get(txid.0.as_slice()).map_err(db)?;
        v.map(|g| {
            let mut r = Reader::new(g.value());
            let mut f = || Ok::<_, uang_core::DecodeError>((r.hash()?, r.u32()?));
            f().map_err(|_| broken("indeks transaksi"))
        })
        .transpose()
    }
    /// Mode arsip: saldo alamat dan jumlah transaksi yang menyentuhnya.
    pub fn balance(&self, l: &Lock) -> Result<(u64, u64), StorageError> {
        read_balance(&self.db.begin_read().map_err(db)?.open_table(BALANCES).map_err(db)?, l)
    }
    /// Mode arsip: transaksi yang menyentuh alamat, dari yang terbaru.
    pub fn history(&self, l: &Lock, skip: usize, max: usize) -> Result<Vec<Touch>, StorageError> {
        let t = self.db.begin_read().map_err(db)?;
        let table = t.open_table(HISTORY).map_err(db)?;
        let (from, to) = (history_key(l, 0, 0), history_key(l, u32::MAX, u32::MAX));
        let mut v = vec![];
        for row in table.range(from.as_slice()..=to.as_slice()).map_err(db)?.rev().skip(skip).take(max) {
            let (k, x) = row.map_err(db)?;
            let h = k.value().get(33..37).and_then(|b| b.try_into().ok()).ok_or_else(|| broken("riwayat"))?;
            let mut r = Reader::new(x.value());
            let mut f = || Ok::<_, uang_core::DecodeError>((r.hash()?, r.u64()? as i64));
            let (txid, delta) = f().map_err(|_| broken("riwayat"))?;
            v.push(Touch { height: u32::from_be_bytes(h), txid, delta });
        }
        Ok(v)
    }

    /// Mulai perubahan. `durable = false` boleh hilang bila listrik mati, tetapi tidak pernah
    /// tersimpan setengah; log blok mengisinya kembali.
    pub fn begin(&self, durable: bool) -> Result<StateTxn, StorageError> {
        let mut t = self.db.begin_write().map_err(db)?;
        if durable {
            t.set_quick_repair(true);
        } else {
            t.set_durability(Durability::None).map_err(|e| StorageError::State(e.to_string()))?;
        }
        Ok(StateTxn { t, archive: self.archive })
    }
}

/// Pengaruh satu transaksi pada satu alamat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Touch {
    pub height: u32,
    pub txid: Hash256,
    /// Diterima dikurangi dibelanjakan.
    pub delta: i64,
}

fn read_balance(t: &impl ReadableTable<Bytes, Bytes>, l: &Lock) -> Result<(u64, u64), StorageError> {
    let Some(g) = t.get(lock_key(l).as_slice()).map_err(db)? else { return Ok((0, 0)) };
    let mut r = Reader::new(g.value());
    let mut f = || Ok::<_, uang_core::DecodeError>((r.u64()?, r.u64()?));
    f().map_err(|_| broken("saldo"))
}

fn read_totals(meta: &impl ReadableTable<&'static str, Bytes>) -> Result<Totals, StorageError> {
    let Some(g) = meta.get("totals").map_err(db)? else { return Ok(Totals::default()) };
    let b: [u8; 24] = g.value().try_into().map_err(|_| broken("jumlah"))?;
    Ok(Totals {
        value: u128::from_le_bytes(b[..16].try_into().expect("16 byte")),
        coins: u64::from_le_bytes(b[16..].try_into().expect("8 byte")),
    })
}

/// Satu perubahan atomik. Di-drop tanpa `commit` berarti dibatalkan.
pub struct StateTxn {
    t: WriteTransaction,
    archive: bool,
}

impl StateTxn {
    pub fn add_block(&self, sequence: u64, b: &StoredBlock) -> Result<(), StorageError> {
        let mut v = b.pos.segment.to_le_bytes().to_vec();
        v.extend_from_slice(&b.pos.offset.to_le_bytes());
        v.push(u8::from(b.invalid));
        b.header.encode_to(&mut v);
        self.t.open_table(BLOCKS).map_err(db)?.insert(sequence, v.as_slice()).map_err(db)?;
        Ok(())
    }
    pub fn mark_invalid(&self, sequence: u64) -> Result<(), StorageError> {
        let mut table = self.t.open_table(BLOCKS).map_err(db)?;
        let mut v = table.get(sequence).map_err(db)?.ok_or_else(|| broken("blok"))?.value().to_vec();
        v[12] = 1;
        table.insert(sequence, v.as_slice()).map_err(db)?;
        Ok(())
    }
    pub fn approve(&self, h: &Hash256) -> Result<(), StorageError> {
        self.t.open_table(APPROVED).map_err(db)?.insert(h.0.as_slice(), ()).map_err(db)?;
        Ok(())
    }

    /// Validasi blok terhadap UTXO saat ini, lalu terapkan.
    pub fn connect(&self, p: &ChainParams, hash: &Hash256, b: &Block) -> Result<(), ConnectError> {
        let mut meta = self.t.open_table(META).map_err(db)?;
        let mut utxo = self.t.open_table(UTXO).map_err(db)?;
        let view = View::new(utxo);
        let res = check_block_connects(p, b, &view);
        utxo = view.finish()?;
        res.map_err(ConnectError::Invalid)?;

        let (mut totals, mut undo) = (read_totals(&meta)?, vec![]);
        let height = b.header.height;
        // (alamat, urutan transaksi) -> perubahan saldo
        let mut touched = BTreeMap::<(Lock, u32), i64>::new();
        for (n, tx) in b.transactions.iter().enumerate() {
            for i in &tx.inputs {
                let raw = utxo.remove(outpoint_key(&i.prev).as_slice()).map_err(db)?.ok_or_else(|| broken("koin hilang"))?.value().to_vec();
                let c = read_coin(&mut Reader::new(&raw))?;
                totals.value -= u128::from(c.output.value);
                totals.coins -= 1;
                *touched.entry((c.output.lock, n as u32)).or_default() -= c.output.value as i64;
                undo.extend_from_slice(&raw);
            }
            let txid = tx.txid();
            for (i, o) in tx.outputs.iter().enumerate() {
                let mut raw = vec![];
                put_coin(&mut raw, &Coin { output: *o, height, coinbase: tx.is_coinbase() });
                let old = utxo.insert(outpoint_key(&OutPoint { txid, index: i as u32 }).as_slice(), raw.as_slice()).map_err(db)?;
                if old.is_some() {
                    return Err(broken("txid ganda").into());
                }
                totals.value += u128::from(o.value);
                totals.coins += 1;
                *touched.entry((o.lock, n as u32)).or_default() += o.value as i64;
            }
            if self.archive {
                let v = [hash.0.as_slice(), &(n as u32).to_le_bytes()].concat();
                self.t.open_table(TXS).map_err(db)?.insert(txid.0.as_slice(), v.as_slice()).map_err(db)?;
            }
        }
        if self.archive {
            let mut history = self.t.open_table(HISTORY).map_err(db)?;
            let mut balances = self.t.open_table(BALANCES).map_err(db)?;
            for ((l, n), delta) in touched {
                let v = [b.transactions[n as usize].txid().0.as_slice(), &delta.to_le_bytes()].concat();
                history.insert(history_key(&l, height, n).as_slice(), v.as_slice()).map_err(db)?;
                change_balance(&mut balances, &l, delta, 1)?;
            }
        }
        self.t.open_table(UNDO).map_err(db)?.insert(hash.0.as_slice(), undo.as_slice()).map_err(db)?;
        write_totals(&mut meta, totals)?;
        Ok(())
    }

    /// Kebalikan persis dari [`StateTxn::connect`].
    pub fn disconnect(&self, hash: &Hash256, b: &Block) -> Result<(), StorageError> {
        let mut meta = self.t.open_table(META).map_err(db)?;
        let mut utxo = self.t.open_table(UTXO).map_err(db)?;
        let undo = {
            let mut table = self.t.open_table(UNDO).map_err(db)?;
            let raw = table.remove(hash.0.as_slice()).map_err(db)?.map(|g| g.value().to_vec());
            raw.ok_or(StorageError::Pruned)?
        };
        let mut totals = read_totals(&meta)?;
        let (mut r, mut spent) = (Reader::new(&undo), vec![]);
        while r.remaining() > 0 {
            spent.push(read_coin(&mut r)?);
        }
        let height = b.header.height;
        for (n, tx) in b.transactions.iter().enumerate().rev() {
            let txid = tx.txid();
            let mut touched = BTreeMap::<Lock, i64>::new();
            for (i, o) in tx.outputs.iter().enumerate() {
                let k = outpoint_key(&OutPoint { txid, index: i as u32 });
                utxo.remove(k.as_slice()).map_err(db)?.ok_or_else(|| broken("output hilang"))?;
                totals.value -= u128::from(o.value);
                totals.coins -= 1;
                *touched.entry(o.lock).or_default() -= o.value as i64;
            }
            for i in tx.inputs.iter().rev() {
                let c = spent.pop().ok_or_else(|| broken("undo"))?;
                let mut raw = vec![];
                put_coin(&mut raw, &c);
                utxo.insert(outpoint_key(&i.prev).as_slice(), raw.as_slice()).map_err(db)?;
                totals.value += u128::from(c.output.value);
                totals.coins += 1;
                *touched.entry(c.output.lock).or_default() += c.output.value as i64;
            }
            if self.archive {
                self.t.open_table(TXS).map_err(db)?.remove(txid.0.as_slice()).map_err(db)?;
                let mut history = self.t.open_table(HISTORY).map_err(db)?;
                let mut balances = self.t.open_table(BALANCES).map_err(db)?;
                for (l, delta) in touched {
                    history.remove(history_key(&l, height, n as u32).as_slice()).map_err(db)?;
                    change_balance(&mut balances, &l, delta, -1)?;
                }
            }
        }
        if !spent.is_empty() {
            return Err(broken("undo"));
        }
        write_totals(&mut meta, totals)
    }
    pub fn forget_undo(&self, blocks: &[Hash256]) -> Result<(), StorageError> {
        let mut table = self.t.open_table(UNDO).map_err(db)?;
        for h in blocks {
            table.remove(h.0.as_slice()).map_err(db)?;
        }
        Ok(())
    }
    pub fn commit(self, tip: &Hash256, log_end: Pos) -> Result<(), StorageError> {
        let v = [tip.0.as_slice(), &log_end.segment.to_le_bytes(), &log_end.offset.to_le_bytes()].concat();
        self.t.open_table(META).map_err(db)?.insert("tip", v.as_slice()).map_err(db)?;
        self.t.commit().map_err(db)
    }
}

fn change_balance(t: &mut redb::Table<'_, Bytes, Bytes>, l: &Lock, delta: i64, txs: i64) -> Result<(), StorageError> {
    let (value, count) = read_balance(t, l)?;
    let (value, count) = value.checked_add_signed(delta).zip(count.checked_add_signed(txs)).ok_or_else(|| broken("saldo"))?;
    if count == 0 {
        t.remove(lock_key(l).as_slice()).map_err(db)?;
    } else {
        t.insert(lock_key(l).as_slice(), [value.to_le_bytes(), count.to_le_bytes()].concat().as_slice()).map_err(db)?;
    }
    Ok(())
}

fn write_totals(meta: &mut redb::Table<'_, &'static str, Bytes>, t: Totals) -> Result<(), StorageError> {
    let v = [t.value.to_le_bytes().as_slice(), &t.coins.to_le_bytes()].concat();
    meta.insert("totals", v.as_slice()).map_err(db)?;
    Ok(())
}
