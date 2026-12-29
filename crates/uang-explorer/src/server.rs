//! Server HTTP hanya-baca.

use crate::monitor::{Monitor, Watch};
use crate::pages::{self, Page};
use std::collections::HashMap;
use std::io::{self, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uang_consensus::ChainParams;
use uang_rpc::{http::read_head, Client};

/// Lebih kecil dari batas RPC (32), sehingga wallet dan penambang selalu kebagian tempat.
const MAX_CONNECTIONS: usize = 24;
const MAX_PER_IP: usize = 8;
const LIMIT: Duration = Duration::from_secs(10);

/// Tidak ada skrip atau gaya di dalam HTML, dan tidak ada sumber dari pihak ketiga.
const SECURITY: &str = "Content-Security-Policy: default-src 'none'; style-src 'self'; script-src 'self'; img-src 'self'; connect-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'\r\n\
X-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n";

pub struct Explorer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
struct Shared {
    node: PathBuf,
    params: ChainParams,
    monitor: Option<Arc<Monitor>>,
    open: Mutex<HashMap<IpAddr, usize>>,
}

impl Explorer {
    /// `node` adalah direktori data `uang-node` yang sedang berjalan.
    pub fn start(params: ChainParams, node: &Path, listen: SocketAddr, watch: Option<Watch>) -> Result<Self, String> {
        let info = Client::for_chain(node, &params.genesis_hash)?.call("getinfo", serde_json::Value::Null).map_err(|e| e.message)?;
        if info["mode"] != "arsip" {
            return Err("explorer butuh node arsip; jalankan uang-node run --archive".into());
        }
        let monitor = watch.map(|w| Monitor::start(w, node, params.genesis_hash)).transpose().map_err(|e| format!("data pantauan: {e}"))?;
        let l = TcpListener::bind(listen).map_err(|e| format!("{listen}: {e}"))?;
        l.set_nonblocking(true).map_err(|e| e.to_string())?;
        let addr = l.local_addr().map_err(|e| e.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Shared { node: node.into(), params, monitor, open: Mutex::default() });
        let s = stop.clone();
        let thread = Some(std::thread::spawn(move || accept(&l, &shared, &s)));
        Ok(Self { addr, stop, thread })
    }
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }
}
impl Drop for Explorer {
    fn drop(&mut self) {
        self.stop.store(true, SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn accept(l: &TcpListener, s: &Arc<Shared>, stop: &AtomicBool) {
    while !stop.load(SeqCst) {
        let Ok((mut stream, from)) = l.accept() else {
            std::thread::sleep(Duration::from_millis(10));
            continue;
        };
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_write_timeout(Some(LIMIT));
        let ip = from.ip();
        {
            let mut open = s.open.lock().unwrap();
            let mine = open.get(&ip).copied().unwrap_or(0);
            // Dari loopback biasanya proxy balik, yang membatasi per IP sendiri.
            if open.values().sum::<usize>() >= MAX_CONNECTIONS || (mine >= MAX_PER_IP && !ip.is_loopback()) {
                drop(open);
                let _ = respond(&mut stream, &pages::busy(), false);
                continue;
            }
            *open.entry(ip).or_default() += 1;
        }
        let s = s.clone();
        std::thread::spawn(move || {
            let _ = serve(stream, &s);
            let mut open = s.open.lock().unwrap();
            if let Some(n) = open.get_mut(&ip) {
                *n -= 1;
                if *n == 0 {
                    open.remove(&ip);
                }
            }
        });
    }
}

fn respond(s: &mut TcpStream, p: &Page, head_only: bool) -> io::Result<()> {
    let location = p.location.as_ref().map(|l| format!("Location: {l}\r\n")).unwrap_or_default();
    let cache = if p.fixed { "public, max-age=3600" } else { "no-cache" };
    write!(
        s,
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: {cache}\r\nConnection: close\r\n{location}{SECURITY}\r\n",
        p.status,
        p.kind,
        p.body.len()
    )?;
    if !head_only {
        s.write_all(p.body.as_bytes())?;
    }
    s.flush()
}

fn serve(mut s: TcpStream, shared: &Shared) -> io::Result<()> {
    let Some(r) = read_head(&mut s, Instant::now() + LIMIT)? else {
        return respond(&mut s, &pages::problem("400 Bad Request", "Permintaan tidak dapat dibaca."), false);
    };
    let mut parts = r.line.split(' ');
    let (method, target) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
    if !matches!(method, "GET" | "HEAD") {
        return respond(&mut s, &pages::problem("405 Method Not Allowed", "Explorer hanya bisa dibaca."), false);
    }
    // Token dibaca setiap kali, karena node membuat yang baru setiap dijalankan ulang.
    let page = pages::route(&shared.params, shared.monitor.as_deref(), target, || Client::from_data_dir(&shared.node));
    respond(&mut s, &page, method == "HEAD")
}
