//! Keadaan wallet di dalam aplikasi: daftar alamat, pemindaian di latar, dan satu draf kiriman.

use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use uang_consensus::ChainParams;
use uang_core::{amount::parse_amount, Encode};
use uang_crypto::{hex, Address, MasterSeed, SigAlg};
use uang_rpc::Client;
use uang_wallet::builder::{build, Amount, Unsigned};
use uang_wallet::{files, ledger::Ledger, mnemonic, sync::Scanner, watch::WatchList, RECEIVE};
use zeroize::Zeroizing;

/// Baris riwayat yang dikirim ke halaman.
const HISTORY: usize = 100;
const MORE_ADDRESSES: u32 = 200;

type Res<T> = Result<T, String>;
fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Default)]
struct View {
    ledger: Option<Ledger>,
    scanned: u32,
    /// Sudah sampai ujung rantai node.
    ready: bool,
    error: String,
}
pub struct Wallet {
    params: ChainParams,
    path: PathBuf,
    node: PathBuf,
    list: Mutex<Option<Arc<WatchList>>>,
    view: Mutex<View>,
    draft: Mutex<Option<(String, Unsigned)>>,
    /// Pekerjaan yang membuka seed berjalan satu per satu: Argon2 memakai 128 MiB.
    busy: Mutex<()>,
    stop: AtomicBool,
}

impl Wallet {
    pub fn open(params: ChainParams, path: PathBuf, node: PathBuf) -> Res<Arc<Self>> {
        // Daftar yang rusak harus terlihat saat aplikasi dibuka, bukan disamarkan sebagai wallet kosong.
        let list = if path.exists() && files::list_path(&path).exists() { Some(Arc::new(files::load_list(&params, &path).map_err(text)?)) } else { None };
        let w = Arc::new(Self {
            params,
            path,
            node,
            list: Mutex::new(list),
            view: Mutex::default(),
            draft: Mutex::default(),
            busy: Mutex::default(),
            stop: AtomicBool::new(false),
        });
        let weak = Arc::downgrade(&w);
        std::thread::spawn(move || {
            let mut job = None;
            while let Some(w) = weak.upgrade() {
                if w.stop.load(SeqCst) {
                    return;
                }
                w.follow(&mut job);
                drop(w);
                std::thread::sleep(Duration::from_millis(500));
            }
        });
        Ok(w)
    }
    pub fn close(&self) {
        self.stop.store(true, SeqCst);
    }

    /// Satu putaran pemindaian.
    fn follow(&self, job: &mut Option<(Arc<WatchList>, Scanner, Value)>) {
        let Some(list) = self.list.lock().unwrap().clone() else { return };
        if job.as_ref().is_none_or(|j| !Arc::ptr_eq(&j.0, &list)) {
            *job = Some((list.clone(), Scanner::new(list.clone(), self.params.coinbase_maturity), Value::Null));
            *self.view.lock().unwrap() = View::default();
        }
        let Some((_, scan, pool)) = job else { return };
        let r = (|| {
            let c = Client::for_chain(&self.node, &self.params.genesis_hash)?;
            let before = scan.tip();
            let mut whole = true;
            scan.update(&c, |n| {
                self.view.lock().unwrap().scanned = n;
                whole = !self.stop.load(SeqCst);
                whole
            })
            .map_err(|e| e.message)?;
            if !whole {
                return Ok(());
            }
            let now = c.call("getmempool", json!({ "raw": true })).map_err(|e| e.message)?;
            let mut v = self.view.lock().unwrap();
            // Menyalin buku besar hanya bila ada yang berubah.
            if !v.ready || scan.tip() != before || now != *pool {
                v.ledger = Some(scan.view_with(&now).map_err(|e| e.message)?);
                *pool = now;
            }
            v.scanned = scan.scanned();
            v.ready = true;
            v.error.clear();
            Ok::<_, String>(())
        })();
        if let Err(e) = r {
            let mut v = self.view.lock().unwrap();
            v.error = e;
            v.ready = false;
        }
    }

    pub fn status(&self) -> Value {
        let exists = self.path.exists();
        let list = self.list.lock().unwrap().clone();
        let v = self.view.lock().unwrap();
        let mut o = json!({
            "state": match (&list, exists) { (Some(_), _) => "siap", (None, true) => "tanpa daftar", (None, false) => "belum ada" },
            "path": self.path.display().to_string(),
            "scanned": v.scanned,
            "ready": v.ready,
            "error": v.error,
        });
        let (Some(l), Some(list)) = (&v.ledger, list) else { return o };
        let b = l.balance();
        o["balance"] = json!({ "total": b.total(), "spendable": b.spendable, "immature": b.immature, "pending": b.pending });
        o["height"] = json!(l.height());
        o["history_count"] = json!(l.history.len());
        o["history"] = l
            .history
            .iter()
            .rev()
            .take(HISTORY)
            .map(|e| {
                json!({
                    "txid": e.txid.to_string(),
                    "height": e.height,
                    "time": e.time,
                    "received": e.received,
                    "spent": e.spent,
                    "confirmations": e.height.map_or(0, |h| l.height() + 1 - h),
                })
            })
            .collect();
        // Selama belum sampai ujung, alamat "berikutnya" bisa saja sudah pernah dipakai.
        if v.ready {
            let next = |alg| l.receive(alg).ok().map(|(p, a)| (p.index, a.encode(self.params.hrp)));
            let main = next(SigAlg::MlDsa65);
            o["addresses_left"] = json!(main.as_ref().map_or(0, |m| list.account(SigAlg::MlDsa65, RECEIVE).count() as u32 - m.0));
            o["receive"] = json!({ "mldsa65": main.map(|m| m.1), "slhdsa128s": next(SigAlg::SlhDsaShake128s).map(|m| m.1) });
        }
        o
    }

    fn work(&self) -> MutexGuard<'_, ()> {
        self.busy.lock().unwrap()
    }
    fn set_list(&self, l: WatchList) {
        *self.view.lock().unwrap() = View::default();
        *self.draft.lock().unwrap() = None;
        *self.list.lock().unwrap() = Some(Arc::new(l));
    }
    /// Buat wallet baru dan kembalikan frasa pemulihannya.
    pub fn create(&self, password: &str) -> Res<Zeroizing<String>> {
        let _one = self.work();
        let (s, l) = files::create(&self.params, &self.path, MasterSeed::generate().map_err(text)?, password).map_err(text)?;
        self.set_list(l);
        Ok(mnemonic::encode(s.seed()))
    }
    pub fn restore(&self, phrase: &str, password: &str) -> Res<()> {
        let _one = self.work();
        let seed = mnemonic::decode(phrase).map_err(text)?;
        self.set_list(files::create(&self.params, &self.path, seed, password).map_err(text)?.1);
        Ok(())
    }
    pub fn phrase(&self, password: &str) -> Res<Zeroizing<String>> {
        let _one = self.work();
        Ok(mnemonic::encode(files::unlock(&self.params, &self.path, password).map_err(text)?.seed()))
    }
    /// Tambah alamat cadangan, atau buat ulang daftar yang hilang.
    pub fn extend(&self, password: &str) -> Res<()> {
        let _one = self.work();
        let old = self.list.lock().unwrap().as_ref().map_or(0, |l| l.account(SigAlg::MlDsa65, RECEIVE).count() as u32);
        let s = files::unlock(&self.params, &self.path, password).map_err(text)?;
        self.set_list(files::extend(&self.params, &self.path, &s, old + MORE_ADDRESSES).map_err(text)?);
        Ok(())
    }
    /// Alamat penerima berikutnya, untuk hadiah mining.
    pub fn next_address(&self) -> Res<Address> {
        if self.list.lock().unwrap().is_none() {
            return Err("belum ada wallet; buat dulu atau isi alamat hadiah".into());
        }
        // Wallet yang baru dibuat biasanya selesai dipindai dalam sekejap.
        for _ in 0..30 {
            let v = self.view.lock().unwrap();
            if let Some(l) = v.ledger.as_ref().filter(|_| v.ready) {
                return Ok(l.receive(SigAlg::MlDsa65).map_err(text)?.1);
            }
            drop(v);
            std::thread::sleep(Duration::from_millis(100));
        }
        Err("wallet masih membaca blok; tunggu sampai selesai atau isi alamat hadiah".into())
    }

    /// Susun kiriman tanpa kunci. Yang ditandatangani nanti persis draf ini.
    pub fn prepare(&self, to: &str, amount: &str, rate: u64) -> Res<Value> {
        let to = Address::decode(to.trim(), self.params.hrp).map_err(text)?;
        let amount = match amount {
            "semua" => Amount::All,
            s => Amount::Exact(parse_amount(s).ok_or("jumlah tidak sah")?),
        };
        let u = {
            let v = self.view.lock().unwrap();
            let l = v.ledger.as_ref().filter(|_| v.ready).ok_or("wallet belum selesai memindai rantai")?;
            let coins = l.spendable();
            build(self.params.genesis_hash, &coins, to, amount, l.change(&coins).map_err(text)?, rate).map_err(text)?
        };
        let mut id = [0u8; 16];
        getrandom::getrandom(&mut id).map_err(text)?;
        let id = hex::encode(&id);
        let (fee, sent) = (u.fee().map_err(text)?, u.payments().map(|o| o.value).sum::<u64>());
        let own = self.list.lock().unwrap().as_ref().is_some_and(|l| l.path(&to).is_some());
        let r = json!({ "id": id, "to": to.encode(self.params.hrp), "amount": sent, "fee": fee, "total": sent + fee, "size": u.size(), "inputs": u.spent.len(), "own": own });
        *self.draft.lock().unwrap() = Some((id, u));
        Ok(r)
    }
    /// Tanda tangani draf `id` dan serahkan ke node. Kata sandi salah tidak menghapus draf.
    pub fn send(&self, id: &str, password: &str) -> Res<Value> {
        let _one = self.work();
        let u = self.draft.lock().unwrap().as_ref().filter(|d| d.0 == id).map(|d| d.1.clone()).ok_or("draf ini sudah tidak berlaku; susun ulang kiriman")?;
        let tx = files::unlock(&self.params, &self.path, password).map_err(text)?.sign(&u).map_err(text)?;
        let c = Client::for_chain(&self.node, &self.params.genesis_hash)?;
        // Mulai di sini draf tidak boleh terkirim dua kali.
        *self.draft.lock().unwrap() = None;
        let txid = tx.txid().to_string();
        match c.call("sendtransaction", json!({ "transaction": hex::encode(&tx.encode()) })) {
            Ok(v) => {
                // Koinnya langsung ditandai terpakai, tanpa menunggu pemindaian berikutnya.
                let mut view = self.view.lock().unwrap();
                if let Some(l) = view.ledger.as_mut().filter(|l| !l.history.iter().any(|e| e.txid == tx.txid())) {
                    l.apply_pending(&tx);
                }
                Ok(json!({ "txid": txid, "peers": v["peers"] }))
            }
            Err(e) if e.code.is_some() => Err(format!("ditolak node: {}. Tidak ada koin yang terkirim.", e.message)),
            Err(e) => Err(format!("sambungan ke node terputus ({}). Kiriman {txid} MUNGKIN sudah terkirim; periksa riwayat sebelum mencoba lagi.", e.message)),
        }
    }
}
