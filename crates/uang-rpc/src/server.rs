//! Server HTTP kecil khusus RPC. Hanya POST, hanya loopback, dan token wajib.
//!
//! Halaman web yang dibuka pengguna bisa mencoba menghubungi localhost. Permintaan seperti itu
//! ditolak tiga lapis: token tidak diketahui halaman, header `Origin` ditolak, dan `Host`
//! harus loopback (menutup DNS rebinding).

use crate::{api, COOKIE};
use serde_json::{json, Value};
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::Arc;
use std::time::{Duration, Instant};
use uang_crypto::hex;
use uang_network::Network;

const MAX_HEAD: usize = 8 * 1024;
/// Satu blok 2 MB dalam heksadesimal, ditambah kelonggaran.
const MAX_BODY: usize = 4_300_000;
const MAX_CONNECTIONS: usize = 32;
const READ_LIMIT: Duration = Duration::from_secs(10);

pub struct RpcServer {
    addr: SocketAddr,
    cookie: PathBuf,
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}
struct Shared {
    net: Arc<Network>,
    token: String,
    stop: AtomicBool,
    /// Diminta berhenti lewat RPC.
    quit: AtomicBool,
    open: AtomicUsize,
}

impl RpcServer {
    /// Mulai melayani dan tulis berkas token ke `data`.
    pub fn start(net: Arc<Network>, listen: SocketAddr, data: &Path) -> io::Result<Self> {
        if !listen.ip().is_loopback() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "RPC hanya boleh di loopback; pakai terowongan SSH untuk akses jauh"));
        }
        let l = TcpListener::bind(listen)?;
        l.set_nonblocking(true)?;
        let addr = l.local_addr()?;
        let mut raw = [0u8; 32];
        getrandom::getrandom(&mut raw).map_err(|_| io::Error::other("sumber acak gagal"))?;
        let token = hex::encode(&raw);
        let cookie = data.join(COOKIE);
        write_private(&cookie, &format!("{addr}\n{token}\n"))?;
        let shared = Arc::new(Shared { net, token, stop: AtomicBool::new(false), quit: AtomicBool::new(false), open: AtomicUsize::new(0) });
        let s = shared.clone();
        let thread = Some(std::thread::spawn(move || accept(&l, &s)));
        Ok(Self { addr, cookie, shared, thread })
    }
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }
    pub fn quit_requested(&self) -> bool {
        self.shared.quit.load(SeqCst)
    }
    /// Berhenti menerima dan tunggu permintaan yang sedang berjalan.
    pub fn stop(mut self) {
        self.shutdown();
    }
    fn shutdown(&mut self) {
        let Some(t) = self.thread.take() else { return };
        self.shared.stop.store(true, SeqCst);
        // Membangunkan `waittip` yang sedang menunggu.
        self.shared.quit.store(true, SeqCst);
        let _ = t.join();
        let end = Instant::now() + Duration::from_secs(15);
        while Arc::strong_count(&self.shared) > 1 && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = std::fs::remove_file(&self.cookie);
    }
}
impl Drop for RpcServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Berkas baru dengan izin 0600 sejak dibuat, lalu dipindahkan ke tempatnya.
fn write_private(path: &Path, text: &str) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(&tmp)?.write_all(text.as_bytes())?;
    std::fs::rename(tmp, path)
}

fn accept(l: &TcpListener, s: &Arc<Shared>) {
    while !s.stop.load(SeqCst) {
        let Ok((stream, _)) = l.accept() else {
            std::thread::sleep(Duration::from_millis(10));
            continue;
        };
        let s = s.clone();
        let busy = s.open.fetch_add(1, SeqCst) >= MAX_CONNECTIONS;
        let run = move || {
            let _ = stream.set_nonblocking(false);
            let _ = serve(stream, &s, busy);
            s.open.fetch_sub(1, SeqCst);
        };
        if busy {
            run();
        } else {
            std::thread::spawn(run);
        }
    }
}

fn respond(s: &mut TcpStream, status: &str, body: &Value) -> io::Result<()> {
    let b = body.to_string();
    write!(s, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n", b.len())?;
    s.write_all(b.as_bytes())?;
    s.flush()
}

struct Request {
    line: String,
    headers: Vec<(String, String)>,
    /// Bagian isi yang ikut terbaca bersama header.
    rest: Vec<u8>,
}
impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}
fn read_some(s: &mut TcpStream, buf: &mut [u8], end: Instant) -> io::Result<usize> {
    let left = end.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()).ok_or(io::ErrorKind::TimedOut)?;
    s.set_read_timeout(Some(left))?;
    match s.read(buf)? {
        0 => Err(io::ErrorKind::UnexpectedEof.into()),
        n => Ok(n),
    }
}
fn read_head(s: &mut TcpStream, end: Instant) -> io::Result<Option<Request>> {
    let mut raw = vec![];
    let split = loop {
        if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        if raw.len() > MAX_HEAD {
            return Ok(None);
        }
        let mut b = [0u8; 1024];
        let n = read_some(s, &mut b, end)?;
        raw.extend_from_slice(&b[..n]);
    };
    let Ok(text) = std::str::from_utf8(&raw[..split]) else { return Ok(None) };
    let mut lines = text.split("\r\n");
    let line = lines.next().unwrap_or_default().to_owned();
    let headers: Option<Vec<_>> = lines.map(|l| l.split_once(':').map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_owned()))).collect();
    Ok(headers.map(|headers| Request { line, headers, rest: raw[split + 4..].to_vec() }))
}
fn loopback_host(h: &str) -> bool {
    let name = h.rsplit_once(':').filter(|(_, p)| p.bytes().all(|c| c.is_ascii_digit())).map_or(h, |x| x.0);
    name == "localhost" || name.trim_matches(['[', ']']).parse::<std::net::IpAddr>().is_ok_and(|i| i.is_loopback())
}
/// Bandingkan tanpa berhenti di perbedaan pertama.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |x, (a, b)| x | (a ^ b)) == 0
}

fn serve(mut s: TcpStream, shared: &Shared, busy: bool) -> io::Result<()> {
    s.set_write_timeout(Some(READ_LIMIT))?;
    let deny = |s: &mut TcpStream, status: &str| respond(s, status, &json!({ "error": status }));
    if busy {
        return deny(&mut s, "503 Service Unavailable");
    }
    let end = Instant::now() + READ_LIMIT;
    let Some(mut r) = read_head(&mut s, end)? else { return deny(&mut s, "400 Bad Request") };
    if !r.header("host").is_some_and(loopback_host) || r.header("origin").is_some() {
        return deny(&mut s, "403 Forbidden");
    }
    let token = r.header("authorization").and_then(|v| v.strip_prefix("Bearer ")).unwrap_or_default();
    if !same(token.as_bytes(), shared.token.as_bytes()) {
        return deny(&mut s, "401 Unauthorized");
    }
    if !r.line.starts_with("POST / HTTP/1.") {
        return deny(&mut s, "405 Method Not Allowed");
    }
    // Tanpa Content-Length (misalnya chunked) ditolak, supaya batas isi selalu diketahui.
    let Some(len) = r.header("content-length").and_then(|v| v.parse::<usize>().ok()) else {
        return deny(&mut s, "411 Length Required");
    };
    if len > MAX_BODY || r.rest.len() > len {
        return deny(&mut s, "413 Content Too Large");
    }
    while r.rest.len() < len {
        let mut b = [0u8; 16 * 1024];
        let want = b.len().min(len - r.rest.len());
        let n = read_some(&mut s, &mut b[..want], end)?;
        r.rest.extend_from_slice(&b[..n]);
    }
    let fail = |id: &Value, code: i32, m: &str| json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": m } });
    let Ok(q) = serde_json::from_slice::<Value>(&r.rest) else {
        return respond(&mut s, "200 OK", &fail(&Value::Null, -32700, "JSON tidak sah"));
    };
    let id = q.get("id").unwrap_or(&Value::Null);
    let Some(method) = q.get("method").and_then(Value::as_str) else {
        return respond(&mut s, "200 OK", &fail(id, -32600, "method wajib diisi"));
    };
    let body = match api::call(&shared.net, method, q.get("params").unwrap_or(&Value::Null), &shared.quit) {
        Ok(v) => json!({ "jsonrpc": "2.0", "id": id, "result": v }),
        Err(e) => fail(id, e.code, &e.message),
    };
    respond(&mut s, "200 OK", &body)
}
