//! Server HTTP lokal untuk halaman aplikasi.

use crate::mining::Mining;
use crate::wallet::Wallet;
use serde_json::{json, Value};
use std::io::{self, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::Arc;
use std::time::{Duration, Instant};
use uang_consensus::ChainParams;
use uang_core::U256;
use uang_crypto::{hex, Address};
use uang_rpc::http::{loopback_host, read_body, read_head, same};
use uang_rpc::Client;
use zeroize::{Zeroize, Zeroizing};

const MAX_CONNECTIONS: usize = 32;
const MAX_BODY: usize = 16 * 1024;
const LIMIT: Duration = Duration::from_secs(10);

/// Halaman hanya boleh memuat berkasnya sendiri, dan DOM tidak bisa diisi HTML dari teks.
const SECURITY: &str = "Content-Security-Policy: default-src 'none'; style-src 'self'; script-src 'self'; img-src 'self'; connect-src 'self'; form-action 'none'; base-uri 'none'; frame-ancestors 'none'; require-trusted-types-for 'script'\r\n\
X-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nCross-Origin-Resource-Policy: same-origin\r\nCross-Origin-Opener-Policy: same-origin\r\nCache-Control: no-store\r\n";

const HTML: &str = "text/html; charset=utf-8";
const JS: &str = "text/javascript; charset=utf-8";
const CSS: &str = "text/css; charset=utf-8";
const FILES: [(&str, &str, &str); 8] = [
    ("/", HTML, include_str!("../../../apps/wallet-desktop/wallet.html")),
    ("/wallet.js", JS, include_str!("../../../apps/wallet-desktop/wallet.js")),
    ("/umum.js", JS, include_str!("../../../apps/wallet-desktop/umum.js")),
    ("/dasar.css", CSS, include_str!("../../../apps/explorer/gaya.css")),
    ("/gaya.css", CSS, include_str!("../../../apps/wallet-desktop/gaya.css")),
    ("/ikon.svg", "image/svg+xml", include_str!("../../../apps/explorer/ikon.svg")),
    ("/menambang", HTML, include_str!("../../../apps/mining-dashboard/menambang.html")),
    ("/menambang.js", JS, include_str!("../../../apps/mining-dashboard/menambang.js")),
];

struct Shared {
    params: ChainParams,
    node: PathBuf,
    token: String,
    wallet: Arc<Wallet>,
    mining: Mining,
    open: AtomicUsize,
    stop: AtomicBool,
}
pub struct App {
    addr: SocketAddr,
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl App {
    /// `node` adalah direktori data node yang sedang berjalan, `wallet` berkas wallet (boleh belum ada).
    pub fn start(params: ChainParams, node: &Path, wallet: &Path, port: u16) -> Result<Self, String> {
        let l = TcpListener::bind(("127.0.0.1", port)).map_err(|e| format!("port {port}: {e}. Coba --port lain"))?;
        l.set_nonblocking(true).map_err(|e| e.to_string())?;
        let addr = l.local_addr().map_err(|e| e.to_string())?;
        let mut token = [0u8; 32];
        getrandom::getrandom(&mut token).map_err(|e| e.to_string())?;
        let shared = Arc::new(Shared {
            wallet: Wallet::open(params.clone(), wallet.into(), node.into())?,
            mining: Mining::new(params.clone(), node.into()),
            params,
            node: node.into(),
            token: hex::encode(&token),
            open: AtomicUsize::new(0),
            stop: AtomicBool::new(false),
        });
        let s = shared.clone();
        let thread = Some(std::thread::spawn(move || accept(&l, &s)));
        Ok(Self { addr, shared, thread })
    }
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }
    pub fn token(&self) -> &str {
        &self.shared.token
    }
    /// Token ada di fragmen, yang tidak pernah dikirim browser ke server mana pun.
    pub fn url(&self) -> String {
        format!("http://{}/#{}", self.addr, self.shared.token)
    }
}
impl Drop for App {
    fn drop(&mut self) {
        self.shared.stop.store(true, SeqCst);
        self.shared.wallet.close();
        self.shared.mining.stop();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        // Kiriman yang sedang diproses dibiarkan selesai.
        let end = Instant::now() + Duration::from_secs(10);
        while self.shared.open.load(SeqCst) > 0 && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn accept(l: &TcpListener, s: &Arc<Shared>) {
    while !s.stop.load(SeqCst) {
        let Ok((mut stream, _)) = l.accept() else {
            std::thread::sleep(Duration::from_millis(10));
            continue;
        };
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_write_timeout(Some(LIMIT));
        if s.open.load(SeqCst) >= MAX_CONNECTIONS {
            let _ = fail(&mut stream, "503 Service Unavailable", "terlalu banyak sambungan");
            continue;
        }
        s.open.fetch_add(1, SeqCst);
        let s = s.clone();
        std::thread::spawn(move || {
            let _ = serve(stream, &s);
            s.open.fetch_sub(1, SeqCst);
        });
    }
}

fn respond(s: &mut TcpStream, status: &str, kind: &str, body: &[u8]) -> io::Result<()> {
    write!(s, "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n{SECURITY}\r\n", body.len())?;
    s.write_all(body)?;
    s.flush()
}
fn fail(s: &mut TcpStream, status: &str, message: &str) -> io::Result<()> {
    respond(s, status, "application/json", json!({ "error": message }).to_string().as_bytes())
}

fn serve(mut s: TcpStream, shared: &Shared) -> io::Result<()> {
    let end = Instant::now() + LIMIT;
    let Some(mut r) = read_head(&mut s, end)? else { return fail(&mut s, "400 Bad Request", "permintaan tidak sah") };
    let host = r.header("host").unwrap_or_default().to_owned();
    if !loopback_host(&host) {
        return fail(&mut s, "403 Forbidden", "hanya untuk komputer ini");
    }
    let mut parts = r.line.split(' ');
    let (method, path) = (parts.next().unwrap_or_default().to_owned(), parts.next().unwrap_or_default().to_owned());
    if method == "GET" {
        // Berkas halaman tidak memuat rahasia, jadi tidak butuh token.
        return match FILES.iter().find(|f| f.0 == path) {
            Some((_, kind, body)) => respond(&mut s, "200 OK", kind, body.as_bytes()),
            None => fail(&mut s, "404 Not Found", "tidak ada"),
        };
    }
    let Some(name) = path.strip_prefix("/api/").filter(|_| method == "POST") else {
        return fail(&mut s, "405 Method Not Allowed", "tidak didukung");
    };
    if r.header("origin").is_some_and(|o| o != format!("http://{host}")) {
        return fail(&mut s, "403 Forbidden", "asal permintaan tidak dikenal");
    }
    let token = r.header("authorization").and_then(|v| v.strip_prefix("Bearer ")).unwrap_or_default();
    if !same(token.as_bytes(), shared.token.as_bytes()) {
        return fail(&mut s, "401 Unauthorized", "Sesi ini sudah berakhir. Buka lagi aplikasi dari terminal.");
    }
    if let Err(status) = read_body(&mut s, &mut r, MAX_BODY, end)? {
        return fail(&mut s, status, "isi permintaan tidak sah");
    }
    // Isi permintaan bisa memuat kata sandi atau frasa.
    let raw = Zeroizing::new(std::mem::take(&mut r.rest));
    let Ok(Value::Object(mut args)) = serde_json::from_slice::<Value>(&raw) else {
        return fail(&mut s, "400 Bad Request", "JSON tidak sah");
    };
    let result = call(shared, name, &mut args);
    args.values_mut().for_each(|v| if let Value::String(t) = v { t.zeroize() });
    match result {
        Ok(v) => {
            let body = Zeroizing::new(v.to_string());
            if let Value::String(mut t) = v {
                t.zeroize();
            }
            respond(&mut s, "200 OK", "application/json", body.as_bytes())
        }
        Err(e) => fail(&mut s, "422 Unprocessable Content", &e),
    }
}

fn call(s: &Shared, name: &str, a: &mut serde_json::Map<String, Value>) -> Result<Value, String> {
    let mut text = |k: &str| match a.get_mut(k) {
        Some(Value::String(t)) => Ok(Zeroizing::new(std::mem::take(t))),
        _ => Err(format!("{k} wajib diisi")),
    };
    match name {
        "keadaan" => Ok(json!({
            "network": s.params.name,
            "hrp": s.params.hrp.0,
            "maturity": s.params.coinbase_maturity,
            "node": node_status(s).unwrap_or_else(|e| json!({ "error": e })),
            "wallet": s.wallet.status(),
            "mining": s.mining.status(),
        })),
        "buat" => Ok(Value::String(s.wallet.create(&text("sandi")?)?.to_string())),
        "pulihkan" => s.wallet.restore(&text("frasa")?, &text("sandi")?).map(|()| Value::Null),
        "frasa" => Ok(Value::String(s.wallet.phrase(&text("sandi")?)?.to_string())),
        "tambah-alamat" => s.wallet.extend(&text("sandi")?).map(|()| Value::Null),
        "siapkan" => {
            let (to, amount) = (text("ke")?, text("jumlah")?);
            let rate = a.get("tarif").and_then(Value::as_u64).ok_or("tarif wajib diisi")?;
            s.wallet.prepare(&to, &amount, rate)
        }
        "kirim" => s.wallet.send(&text("id")?, &text("sandi")?),
        "tambang" => {
            let to = text("alamat")?;
            let to = if to.trim().is_empty() { s.wallet.next_address()? } else { Address::decode(to.trim(), s.params.hrp).map_err(|e| e.to_string())? };
            let threads = a.get("thread").and_then(Value::as_u64).ok_or("thread wajib diisi")?;
            s.mining.start(to, threads as usize).map(|()| Value::Null)
        }
        "berhenti" => {
            s.mining.stop();
            Ok(Value::Null)
        }
        _ => Err("perintah tidak dikenal".into()),
    }
}

fn node_status(s: &Shared) -> Result<Value, String> {
    let c = Client::from_data_dir(&s.node)?;
    let ask = |m| c.call(m, Value::Null).map_err(|e| e.message);
    let (i, n) = (ask("getinfo")?, ask("getnetwork")?);
    if i["genesis"] != s.params.genesis_hash.to_string() {
        return Err("node itu memakai jaringan lain".into());
    }
    // Rata-rata percobaan per blok pada difficulty berikutnya: 2^256 / target.
    let limit = U256::from_compact(s.params.pow_limit_bits).map_or(f64::NAN, U256::to_f64);
    Ok(json!({
        "height": i["height"],
        "best": n["best_peer_height"],
        "tip_time": i["tip_time"],
        "difficulty": i["next_difficulty"],
        "hashes_per_block": 2f64.powi(256) / limit * i["next_difficulty"].as_f64().unwrap_or(1.0),
        "subsidy": i["next_subsidy"],
        "peers": n["peers"].as_array().map_or(0, Vec::len),
        "syncing": n["syncing"],
        "warnings": n["warnings"],
    }))
}
