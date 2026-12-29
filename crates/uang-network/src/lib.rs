//! Jaringan P2P UANG: sambungan langsung antar node tanpa server pusat.

pub mod events;
pub mod cli;
pub mod discovery;
pub mod peer;
pub mod protocol;
pub mod sync;
pub mod transport;

use discovery::{ip_group, random_u64, AddressBook};
use peer::{Peer, TokenBucket};
use events::{Event, EventLog};
use protocol::{Hello, Message, PeerAddr, Service, MAX_ADDRS, PROTOCOL_VERSION};
use std::collections::{HashMap, HashSet};
use std::io;
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use sync::Downloads;
use uang_consensus::{ChainParams, PowHasher};
use uang_core::{Block, Decode, Encode, Hash256, Transaction};
use uang_node::{
    chain_manager::{Accepted, ChainError},
    mempool::MempoolError,
    Node,
};

pub const DEFAULT_PORT: u16 = 17650;

pub fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Batas transaksi sendiri yang tanda terimanya diingat.
const MAX_LOCAL_TXS: usize = 1000;

#[derive(Debug, Clone)]
pub struct NetConfig {
    /// Alamat untuk menerima sambungan; `None` berarti hanya sambungan keluar.
    pub listen: Option<SocketAddr>,
    /// Peer tetap dari operator; selalu disambung ulang dan tidak pernah diblokir.
    pub peers: Vec<SocketAddr>,
    /// Node bootstrap: hanya dihubungi saat belum punya peer atau buku alamat masih tipis.
    pub seeds: Vec<SocketAddr>,
    /// Berkas buku alamat; `None` berarti tidak disimpan.
    pub address_file: Option<PathBuf>,
    /// Terima alamat LAN dan loopback. Hanya untuk devnet privat.
    pub allow_private: bool,
    /// Cari peer sendiri dari buku alamat. Bila mati, hanya `peers` yang disambung.
    pub discover: bool,
    pub bootstrap_only: bool,
    pub max_outbound: usize,
    pub max_inbound: usize,
    pub max_per_ip: usize,
    pub max_per_group: usize,
    pub handshake_timeout: Duration,
    pub idle_timeout: Duration,
    pub ping_interval: Duration,
    pub message_timeout: Duration,
    pub block_timeout: Duration,
    pub tx_timeout: Duration,
    /// Jeda permintaan header berkala ke setiap peer; memulihkan partisi dan siaran yang hilang.
    pub poll_interval: Duration,
    /// Tanpa blok baru selama ini, satu peer keluar diganti.
    pub stale_tip: Duration,
    pub feeler_interval: Duration,
    pub ban_time: Duration,
    pub verbose: bool,
    /// Catatan waktu kedatangan blok; `None` = hanya di memori.
    pub event_file: Option<PathBuf>,
}

impl Default for NetConfig {
    fn default() -> Self {
        Self {
            listen: None,
            peers: vec![],
            seeds: vec![],
            address_file: None,
            allow_private: false,
            discover: true,
            bootstrap_only: false,
            max_outbound: 8,
            max_inbound: 64,
            max_per_ip: 3,
            max_per_group: 12,
            handshake_timeout: Duration::from_secs(10),
            idle_timeout: Duration::from_secs(90),
            ping_interval: Duration::from_secs(30),
            message_timeout: Duration::from_secs(60),
            block_timeout: Duration::from_secs(60),
            tx_timeout: Duration::from_secs(20),
            poll_interval: Duration::from_secs(30),
            stale_tip: Duration::from_secs(40 * 60),
            feeler_interval: Duration::from_secs(120),
            ban_time: Duration::from_secs(24 * 3600),
            verbose: false,
            event_file: None,
        }
    }
}

pub struct Server {
    pub(crate) cfg: NetConfig,
    pub(crate) params: ChainParams,
    pub(crate) node: Mutex<Node>,
    peers: Mutex<HashMap<u64, Arc<Peer>>>,
    book: Mutex<AddressBook>,
    bans: Mutex<HashMap<IpAddr, Instant>>,
    pub(crate) downloads: Mutex<Downloads>,
    pub(crate) stop: AtomicBool,
    pub(crate) tip_sequence: AtomicU64,
    /// Transaksi yang dikirim dari node ini, dan berapa peer yang terbukti menyimpannya.
    pub(crate) local_txs: Mutex<HashMap<Hash256, u32>>,
    pub(crate) last_tip: Mutex<Instant>,
    pub(crate) events: Mutex<EventLog>,
    started: Instant,
    /// Alamat yang sedang disambung.
    dialing: Mutex<HashSet<SocketAddr>>,
    /// IP yang sedang berjabat tangan.
    handshakes: Mutex<Vec<IpAddr>>,
    next_id: AtomicU64,
    nonce: u64,
    listen_port: u16,
}

#[derive(Debug, Clone)]
pub struct PeerInfo {
    pub addr: SocketAddr,
    pub inbound: bool,
    pub height: u32,
    pub latency: Duration,
    pub score: u32,
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub connected: Duration,
}

/// Potret kesehatan jaringan dari sudut pandang node ini.
#[derive(Debug, Clone)]
pub struct NetworkHealth {
    pub height: u32,
    pub tip: Hash256,
    /// Tinggi tertinggi yang diklaim peer; belum tentu benar.
    pub best_peer_height: u32,
    pub mempool: usize,
    pub known_addresses: usize,
    pub tried_addresses: usize,
    pub banned: usize,
    /// Banyaknya kelompok jaringan berbeda pada sambungan keluar.
    pub outbound_groups: usize,
    pub since_last_block: Duration,
    pub peers: Vec<PeerInfo>,
}

impl NetworkHealth {
    /// Hal yang perlu diperhatikan operator.
    pub fn warnings(&self, block_time: u64) -> Vec<String> {
        let mut w = vec![];
        let out = self.peers.iter().filter(|p| !p.inbound).count();
        if self.peers.is_empty() {
            w.push("tidak ada peer".into());
        } else if out > 0 && self.outbound_groups < 3 {
            w.push(format!("sambungan keluar hanya dari {} kelompok jaringan: rawan eclipse", self.outbound_groups));
        }
        if self.since_last_block.as_secs() > block_time * 10 {
            w.push(format!("tidak ada blok baru selama {} menit", self.since_last_block.as_secs() / 60));
        }
        if self.best_peer_height > self.height + 2 {
            w.push(format!("tertinggal {} blok dari klaim peer", self.best_peer_height - self.height));
        }
        w
    }
}

/// Pegangan jaringan yang berjalan. Berhenti ketika di-drop.
pub struct Network {
    server: Arc<Server>,
    main: Vec<JoinHandle<()>>,
    local: Option<SocketAddr>,
}

/// Satu jatah jabat tangan masuk; dikembalikan ketika selesai atau gagal.
struct Handshake<'a>(&'a Server, IpAddr);
impl Drop for Handshake<'_> {
    fn drop(&mut self) {
        let mut v = self.0.handshakes.lock().unwrap();
        if let Some(i) = v.iter().position(|x| *x == self.1) {
            v.swap_remove(i);
        }
    }
}

impl Network {
    pub fn start(node: Node, cfg: NetConfig) -> io::Result<Self> {
        let listener = cfg.listen.map(TcpListener::bind).transpose()?;
        let local = listener.as_ref().map(TcpListener::local_addr).transpose()?;
        let (book, anchors) = match &cfg.address_file {
            Some(p) => AddressBook::load(p, cfg.allow_private),
            None => (AddressBook::new(cfg.allow_private), vec![]),
        };
        let server = Arc::new(Server {
            params: node.chain.params().clone(),
            node: Mutex::new(node),
            peers: Mutex::default(),
            book: Mutex::new(book),
            bans: Mutex::default(),
            downloads: Mutex::default(),
            stop: AtomicBool::new(false),
            tip_sequence: AtomicU64::new(0),
            local_txs: Mutex::default(),
            last_tip: Mutex::new(Instant::now()),
            events: Mutex::new(EventLog::open(cfg.event_file.as_ref())?),
            started: Instant::now(),
            dialing: Mutex::default(),
            handshakes: Mutex::default(),
            next_id: AtomicU64::new(1),
            nonce: random_u64(),
            listen_port: local.map_or(0, |a| a.port()),
            cfg,
        });
        let mut main = vec![];
        if let Some(l) = listener {
            l.set_nonblocking(true)?;
            let s = server.clone();
            main.push(std::thread::spawn(move || s.accept_loop(&l)));
        }
        if server.cfg.discover {
            // Jangkar: peer keluar terakhir, agar restart tidak menyerahkan semua slot ke penyerang.
            anchors.into_iter().for_each(|a| server.dial(a, false, false));
        }
        let s = server.clone();
        main.push(std::thread::spawn(move || s.maintenance_loop()));
        Ok(Self { server, main, local })
    }

    /// Alamat tempat node ini menerima sambungan.
    pub fn local_addr(&self) -> Option<SocketAddr> {
        self.local
    }
    pub fn is_running(&self) -> bool {
        !self.server.stop.load(Relaxed)
    }
    /// Lama proses ini berjalan.
    pub fn uptime(&self) -> Duration {
        self.server.started.elapsed()
    }
    /// Kejadian rantai setelah `since` (milidetik Unix), dari yang terlama.
    pub fn events(&self, since: u64, max: usize) -> Vec<Event> {
        self.server.events.lock().unwrap().since(since, max)
    }
    /// Naik setiap kali ujung rantai berubah; dipakai penambang untuk mengganti templat.
    pub fn tip_sequence(&self) -> u64 {
        self.server.tip_sequence.load(Relaxed)
    }
    /// Ada peer dengan rantai header (PoW sudah diperiksa) yang lebih berat dari milik kita.
    pub fn is_syncing(&self) -> bool {
        self.server.peers().iter().any(|p| {
            let sync = p.sync.lock().unwrap();
            sync.has_queue() && self.server.is_heavier(&sync)
        })
    }
    /// Akses node. Jangan memanggil metode `Network` lain dari dalam `f`.
    pub fn with_node<T>(&self, f: impl FnOnce(&mut Node) -> T) -> T {
        f(&mut self.server.node.lock().unwrap())
    }
    /// Kirim blok hasil tambang sendiri, lalu umumkan.
    pub fn submit_block(&self, block: Block) -> Result<Accepted, ChainError> {
        let header = block.header;
        let r = self.server.node.lock().unwrap().submit_block(block, unix_now())?;
        self.server.after_accept(&header, &r, None);
        Ok(r)
    }
    /// Setujui cabang yang ditahan karena reorganisasinya terlalu dalam.
    pub fn approve_branch(&self, hash: &Hash256) -> Result<Accepted, ChainError> {
        let (header, r) = {
            let mut n = self.server.node.lock().unwrap();
            let r = n.approve_branch(hash)?;
            (*n.chain.tip().1, r)
        };
        self.server.after_accept(&header, &r, None);
        Ok(r)
    }
    pub fn submit_transaction(&self, tx: Transaction) -> Result<Hash256, MempoolError> {
        let id = self.server.node.lock().unwrap().submit_transaction(tx)?;
        let mut mine = self.server.local_txs.lock().unwrap();
        // Daemon berjalan lama; catatan tanda terima lama tidak perlu disimpan selamanya.
        if mine.len() >= MAX_LOCAL_TXS {
            mine.clear();
        }
        mine.insert(id, 0);
        drop(mine);
        self.server.queue_tx(id, None);
        Ok(id)
    }
    /// Banyaknya peer yang menerima transaksi kita ke mempoolnya. Dibuktikan dengan meminta
    /// transaksi itu kembali setelah dikirim; peer yang menolaknya tidak akan menjawab.
    pub fn accepted_by_peers(&self, id: &Hash256) -> u32 {
        self.server.local_txs.lock().unwrap().get(id).copied().unwrap_or(0)
    }
    /// Tunggu peer pertama, lalu sampai sinkronisasi tenang. `false` bila tidak ada peer sampai `limit`.
    pub fn wait_synced(&self, limit: Duration, mut progress: impl FnMut(u32)) -> bool {
        let start = Instant::now();
        while self.server.peers().is_empty() {
            if start.elapsed() > limit {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let (mut quiet, mut shown) = (Instant::now(), Instant::now());
        while quiet.elapsed() < Duration::from_secs(3) {
            if self.is_syncing() {
                quiet = Instant::now();
            }
            if shown.elapsed() > Duration::from_secs(5) {
                shown = Instant::now();
                progress(self.with_node(|n| n.chain.height()));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        true
    }
    /// Sambungkan ke satu alamat sekarang juga.
    pub fn connect(&self, addr: SocketAddr) {
        self.server.dial(addr, false, false);
    }
    pub fn disconnect_all(&self) {
        self.server.peers().iter().for_each(|p| p.close());
    }
    pub fn is_banned(&self, ip: IpAddr) -> bool {
        self.server.is_banned(&ip)
    }
    pub fn health(&self) -> NetworkHealth {
        let s = &self.server;
        let peers = s.peers();
        let (height, tip, mempool) = self.with_node(|n| (n.chain.height(), n.chain.tip().0, n.mempool.len()));
        let (known, tried) = { let b = s.book.lock().unwrap(); (b.len(), b.tried_len()) };
        NetworkHealth {
            height,
            tip,
            mempool,
            best_peer_height: peers.iter().map(|p| p.height.load(Relaxed)).max().unwrap_or(0),
            known_addresses: known,
            tried_addresses: tried,
            banned: s.bans.lock().unwrap().values().filter(|t| **t > Instant::now()).count(),
            outbound_groups: peers.iter().filter(|p| !p.inbound).map(|p| discovery::group(&p.addr)).collect::<HashSet<_>>().len(),
            since_last_block: s.last_tip.lock().unwrap().elapsed(),
            peers: peers
                .iter()
                .map(|p| PeerInfo {
                    addr: p.addr,
                    inbound: p.inbound,
                    height: p.height.load(Relaxed),
                    latency: Duration::from_micros(p.latency_us.load(Relaxed)),
                    score: p.score(),
                    bytes_in: p.bytes_in.load(Relaxed),
                    bytes_out: p.bytes_out.load(Relaxed),
                    connected: p.since.elapsed(),
                })
                .collect(),
        }
    }
    /// Hentikan semua thread dan simpan buku alamat.
    pub fn stop(mut self) {
        self.shutdown();
    }
    fn shutdown(&mut self) {
        let s = &self.server;
        if self.main.is_empty() {
            return;
        }
        s.save_book();
        s.stop.store(true, SeqCst);
        for t in self.main.drain(..) {
            let _ = t.join();
        }
        let end = Instant::now() + Duration::from_secs(15);
        // Setiap thread memegang satu `Arc`. Bila tinggal satu, kunci penyimpanan pasti ikut lepas.
        while Arc::strong_count(s) > 1 && Instant::now() < end {
            s.peers().iter().for_each(|p| p.close());
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
impl Drop for Network {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl Server {
    pub(crate) fn log(&self, m: &str) {
        if self.cfg.verbose {
            eprintln!("[p2p] {m}");
        }
    }
    /// Hal yang harus dilihat operator walau log dimatikan.
    pub(crate) fn alert(&self, m: &str) {
        eprintln!("[p2p] {m}");
    }
    pub(crate) fn peers(&self) -> Vec<Arc<Peer>> {
        self.peers.lock().unwrap().values().cloned().collect()
    }
    pub(crate) fn peer(&self, id: u64) -> Option<Arc<Peer>> {
        self.peers.lock().unwrap().get(&id).cloned()
    }
    fn is_banned(&self, ip: &IpAddr) -> bool {
        self.bans.lock().unwrap().get(&ip.to_canonical()).is_some_and(|t| *t > Instant::now())
    }
    pub(crate) fn misbehave(&self, p: &Peer, points: u32, why: &str) {
        self.log(&format!("peer {} +{points}: {why}", p.addr));
        if p.add_score(points) {
            if !p.manual {
                let ip = p.addr.ip().to_canonical();
                self.bans.lock().unwrap().insert(ip, Instant::now() + self.cfg.ban_time);
                self.peers().iter().filter(|q| !q.manual && q.addr.ip().to_canonical() == ip).for_each(|q| q.close());
                self.book.lock().unwrap().remove(&p.addr);
            }
            p.close();
        }
    }
    fn save_book(&self) {
        let Some(path) = &self.cfg.address_file else { return };
        let mut out: Vec<_> = self.peers().into_iter().filter(|p| !p.inbound && !p.manual).collect();
        out.sort_by_key(|p| p.since);
        let anchors: Vec<_> = out.iter().take(2).map(|p| p.addr).collect();
        if let Err(e) = self.book.lock().unwrap().save(path, &anchors) {
            self.log(&format!("buku alamat gagal disimpan: {e}"));
        }
    }

    fn spawn(self: &Arc<Self>, f: impl FnOnce(&Arc<Self>) + Send + 'static) {
        let s = self.clone();
        std::thread::spawn(move || f(&s));
    }

    fn accept_loop(self: &Arc<Self>, l: &TcpListener) {
        while !self.stop.load(Relaxed) {
            match l.accept() {
                Ok((stream, addr)) => {
                    let ip = addr.ip().to_canonical();
                    {
                        // Batasi jabat tangan bersamaan: masing-masing memakai CPU dan satu thread.
                        let mut h = self.handshakes.lock().unwrap();
                        let same = h.iter().filter(|x| **x == ip).count();
                        if self.is_banned(&ip) || h.len() >= 64 || same >= self.cfg.max_per_ip {
                            continue;
                        }
                        h.push(ip);
                    }
                    let _ = stream.set_nonblocking(false);
                    self.spawn(move |s| {
                        let guard = Handshake(s, ip);
                        s.run_peer(stream, addr, true, false, false, Some(guard));
                    });
                }
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    }

    /// Putuskan apakah sambungan masuk boleh diterima, dan gusur bila perlu.
    fn admit_inbound(&self, addr: &SocketAddr) -> bool {
        let inbound: Vec<_> = self.peers().into_iter().filter(|p| p.inbound).collect();
        let ip = addr.ip().to_canonical();
        let g = ip_group(&ip);
        if inbound.iter().filter(|p| p.addr.ip().to_canonical() == ip).count() >= self.cfg.max_per_ip
            || inbound.iter().filter(|p| ip_group(&p.addr.ip()) == g).count() >= self.cfg.max_per_group
        {
            return false;
        }
        if inbound.len() < self.cfg.max_inbound {
            return true;
        }
        // Penuh: gusur yang termuda dari kelompok terpadat, bila kelompok itu lebih padat
        // daripada kelompok pendatang. Penyerang dari satu jaringan menggusur dirinya sendiri.
        let mut groups: HashMap<Vec<u8>, Vec<&Arc<Peer>>> = HashMap::new();
        inbound.iter().for_each(|p| groups.entry(ip_group(&p.addr.ip())).or_default().push(p));
        let own = groups.get(&g).map_or(0, Vec::len);
        match groups.into_values().max_by_key(Vec::len) {
            Some(v) if v.len() > own + 1 => {
                v.iter().max_by_key(|p| p.since).expect("tidak kosong").close();
                true
            }
            _ => false,
        }
    }

    /// Mulai sambungan keluar di thread sendiri. `feeler`: hanya menguji alamat lalu putus.
    fn dial(self: &Arc<Self>, addr: SocketAddr, manual: bool, feeler: bool) {
        if (!manual && self.is_banned(&addr.ip()))
            || self.peers().iter().any(|p| p.addr == addr)
            || !self.dialing.lock().unwrap().insert(addr)
        {
            return;
        }
        self.spawn(move |s| {
            match TcpStream::connect_timeout(&addr, s.cfg.handshake_timeout) {
                Ok(stream) => s.run_peer(stream, addr, false, manual, feeler, None),
                Err(_) => s.book.lock().unwrap().failed(&addr, unix_now()),
            }
            s.dialing.lock().unwrap().remove(&addr);
        });
    }

    fn run_peer(self: &Arc<Self>, stream: TcpStream, addr: SocketAddr, inbound: bool, manual: bool, feeler: bool, guard: Option<Handshake<'_>>) {
        let res = self.greet(stream, inbound);
        drop(guard);
        let (mut r, mut w, hello) = match res {
            Ok(x) => x,
            Err(e) => {
                self.log(&format!("jabat tangan dengan {addr} gagal: {e}"));
                if !inbound {
                    self.book.lock().unwrap().failed(&addr, unix_now());
                }
                return;
            }
        };
        if hello.nonce == self.nonce {
            // Diri sendiri.
            return self.book.lock().unwrap().remove(&addr);
        }
        if !inbound {
            self.book.lock().unwrap().succeeded(&addr, unix_now());
        }
        if inbound && !self.admit_inbound(&addr) {
            return;
        }
        let Ok(stream) = w.stream().try_clone() else { return };
        if feeler || self.stop.load(Relaxed) {
            return;
        }
        let id = self.next_id.fetch_add(1, Relaxed);
        let peer = Arc::new(Peer::new(id, addr, inbound, manual, hello, stream));
        self.peers.lock().unwrap().insert(id, peer.clone());
        self.log(&format!("tersambung {} {addr}, tinggi {}", if inbound { "dari" } else { "ke" }, peer.hello.height));
        let wp = peer.clone();
        self.spawn(move |_| {
            while let Some(m) = wp.next_outgoing() {
                if w.write(&m).is_err() {
                    break;
                }
                wp.bytes_out.fetch_add(m.len() as u64, Relaxed);
            }
            wp.close();
        });
        self.on_connected(&peer);
        let why = self.read_loop(&peer, &mut r);
        peer.close();
        self.peers.lock().unwrap().remove(&id);
        self.forget_peer(id);
        self.log(&format!("terputus {addr}: {why}"));
    }

    fn greet(&self, stream: TcpStream, inbound: bool) -> io::Result<(transport::SecureReader, transport::SecureWriter, Hello)> {
        let t = self.cfg.handshake_timeout;
        let (mut r, mut w) = transport::handshake(stream, !inbound, &self.params.genesis_hash, t, &self.stop)?;
        let (height, pruned) = {
            let n = self.node.lock().unwrap();
            (n.chain.height(), n.chain.is_pruned())
        };
        let mine = Hello {
            version: PROTOCOL_VERSION,
            nonce: self.nonce,
            height,
            listen_port: self.listen_port,
            service: match (self.cfg.bootstrap_only, pruned) {
                (true, _) => Service::Bootstrap,
                (_, true) => Service::Pruned,
                _ => Service::Full,
            },
        };
        w.write(&Message::Hello(mine).encode())?;
        let raw = r.read(t, t, &self.stop)?;
        match Message::decode(&raw) {
            Ok(Message::Hello(h)) if h.version >= 1 => Ok((r, w, h)),
            _ => Err(io::Error::new(io::ErrorKind::InvalidData, "salam tidak sah")),
        }
    }

    fn on_connected(self: &Arc<Self>, p: &Arc<Peer>) {
        if p.inbound {
            if p.hello.listen_port != 0 {
                // Alamat yang diklaim hanya berlaku untuk IP yang memang terlihat.
                let a = PeerAddr { addr: SocketAddr::new(p.addr.ip().to_canonical(), p.hello.listen_port), last_seen: unix_now() };
                if self.book.lock().unwrap().add(a, p.addr.ip(), unix_now()) {
                    self.relay_addr(a, p.id);
                }
            }
        } else {
            p.reply(&Message::GetAddr);
        }
        if !self.cfg.bootstrap_only {
            self.request_headers(p);
            let ids: Vec<_> = self.node.lock().unwrap().mempool.txids().copied().collect();
            p.tx_out.lock().unwrap().extend(ids);
        }
    }
    fn relay_addr(&self, a: PeerAddr, from: u64) {
        let mut v: Vec<_> = self.peers().into_iter().filter(|p| p.id != from && p.addr != a.addr).collect();
        for _ in 0..2.min(v.len()) {
            let p = v.swap_remove((random_u64() % v.len() as u64) as usize);
            p.broadcast(&Message::Addr(vec![a]));
        }
    }

    fn read_loop(self: &Arc<Self>, p: &Arc<Peer>, r: &mut transport::SecureReader) -> String {
        let mut pow = PowHasher::new(self.params.pow);
        // 50 pesan per detik dengan simpanan 1000. Kelebihan membuat pembacaan berhenti
        // sejenak, sehingga tekanan balik TCP mengenai pengirimnya sendiri.
        let mut bucket = TokenBucket::new(50.0, 1000.0);
        loop {
            let raw = match r.read(self.cfg.idle_timeout, self.cfg.message_timeout, &self.stop) {
                Ok(raw) => raw,
                Err(e) => return e.to_string(),
            };
            if p.is_closed() {
                return "ditutup".into();
            }
            p.bytes_in.fetch_add(raw.len() as u64, Relaxed);
            let msg = match Message::decode(&raw) {
                Ok(m) => m,
                Err(e) => {
                    self.misbehave(p, 100, &format!("pesan cacat: {e:?}"));
                    return "pesan cacat".into();
                }
            };
            // Blok selalu hasil permintaan kita sendiri, jadi tidak ikut dibatasi.
            if !matches!(msg, Message::Block(_)) {
                while !bucket.take(1.0) {
                    if p.is_closed() || self.stop.load(Relaxed) {
                        return "ditutup".into();
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            self.dispatch(p, msg, &mut pow);
        }
    }

    fn dispatch(self: &Arc<Self>, p: &Arc<Peer>, m: Message, pow: &mut PowHasher) {
        match m {
            Message::Hello(_) => self.misbehave(p, 100, "salam kedua"),
            Message::Ping(n) => p.reply(&Message::Pong(n)),
            Message::Pong(n) => {
                let mut ping = p.ping.lock().unwrap();
                if let Some((want, at, waiting @ true)) = ping.as_mut() {
                    if *want == n {
                        p.latency_us.store(at.elapsed().as_micros() as u64, Relaxed);
                        *waiting = false;
                    }
                }
            }
            Message::GetAddr => {
                // Hanya untuk sambungan masuk dan sekali saja, agar buku alamat tidak mudah dipetakan.
                if p.inbound && !p.sent_addrs.swap(true, Relaxed) {
                    let v = self.book.lock().unwrap().sample(MAX_ADDRS, unix_now());
                    p.reply(&Message::Addr(v));
                }
            }
            Message::Addr(v) => {
                let (now, small) = (unix_now(), v.len() <= 10);
                for a in v {
                    if !p.addr_bucket.lock().unwrap().take(1.0) {
                        break;
                    }
                    let fresh = self.book.lock().unwrap().add(a, p.addr.ip(), now);
                    if fresh && small && now.saturating_sub(a.last_seen) < 600 {
                        self.relay_addr(a, p.id);
                    }
                }
            }
            Message::GetHeaders(l) => self.serve_headers(p, &l),
            Message::GetBlocks(v) => self.serve_blocks(p, &v),
            Message::GetTx(v) => self.serve_txs(p, &v),
            // Node bootstrap tidak ikut menyimpan rantai.
            _ if self.cfg.bootstrap_only => {}
            Message::Headers(v) => self.on_headers(p, v, pow, false),
            Message::Block(b) => self.on_block(p, *b),
            Message::NotFound(h) => self.on_not_found(p, &h),
            Message::AnnounceBlock(h) => self.on_announce(p, h, pow),
            Message::AnnounceTx(v) => self.on_announce_tx(p, v),
            Message::Tx(t) => self.on_tx(p, *t),
        }
    }

    fn maintenance_loop(self: &Arc<Self>) {
        let start = Instant::now();
        let (mut polled, mut saved, mut felt, mut rotated) = (start, start, start, start);
        let (mut manual, mut seeded) = (None::<Instant>, None::<Instant>);
        while !self.stop.load(Relaxed) {
            let peers = self.peers();
            for p in &peers {
                self.flush_txs(p);
                self.keep_alive(p);
            }
            self.expire_downloads();
            // Peer yang menganggur mengambil alih blok yang ditinggalkan peer lain.
            // `try_lock`: thread peer bisa sedang menghitung PoW; lewati saja sampai putaran berikutnya.
            peers.iter().filter(|p| p.sync.try_lock().is_ok_and(|s| s.has_queue())).for_each(|p| self.request_blocks(p));
            if polled.elapsed() > self.cfg.poll_interval && !self.cfg.bootstrap_only {
                polled = Instant::now();
                // Peer yang sedang mengirim rantai lebih berat tidak diganggu.
                let quiet = |p: &&Arc<Peer>| p.sync.try_lock().is_ok_and(|s| !(s.has_queue() && self.is_heavier(&s)));
                peers.iter().filter(quiet).for_each(|p| self.request_headers(p));
            }
            if manual.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
                manual = Some(Instant::now());
                self.cfg.peers.iter().for_each(|a| self.dial(*a, true, false));
            }
            if self.cfg.discover {
                self.fill_outbound(&peers);
                let thin = peers.is_empty() || self.book.lock().unwrap().len() < 8;
                if thin && seeded.is_none_or(|t| t.elapsed() > self.cfg.poll_interval) {
                    seeded = Some(Instant::now());
                    self.cfg.seeds.iter().for_each(|a| self.dial(*a, false, false));
                }
                if felt.elapsed() > self.cfg.feeler_interval {
                    felt = Instant::now();
                    let pick = self.book.lock().unwrap().select(true, unix_now(), |a| peers.iter().any(|p| p.addr == *a));
                    if let Some(a) = pick {
                        self.dial(a, false, true);
                    }
                }
                let stale = self.last_tip.lock().unwrap().elapsed() > self.cfg.stale_tip;
                if stale && rotated.elapsed() > self.cfg.stale_tip / 4 {
                    rotated = Instant::now();
                    self.rotate_outbound(&peers);
                }
            }
            if saved.elapsed() > Duration::from_secs(300) {
                saved = Instant::now();
                self.save_book();
            }
            self.bans.lock().unwrap().retain(|_, t| *t > Instant::now());
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn keep_alive(&self, p: &Peer) {
        // Node bootstrap melepas peer setelah alamat diberikan, supaya selalu ada tempat.
        if self.cfg.bootstrap_only && p.inbound && p.since.elapsed() > self.cfg.handshake_timeout {
            return p.close();
        }
        let mut ping = p.ping.lock().unwrap();
        match *ping {
            Some((_, at, true)) if at.elapsed() > self.cfg.idle_timeout => p.close(),
            Some((_, at, waiting)) if waiting || at.elapsed() < self.cfg.ping_interval => {}
            _ => {
                let n = random_u64();
                *ping = Some((n, Instant::now(), true));
                p.broadcast(&Message::Ping(n));
            }
        }
    }

    /// Isi slot keluar, paling banyak satu peer per kelompok jaringan.
    fn fill_outbound(self: &Arc<Self>, peers: &[Arc<Peer>]) {
        let out: Vec<_> = peers.iter().filter(|p| !p.inbound).collect();
        let dialing = self.dialing.lock().unwrap().clone();
        let pending = dialing.iter().filter(|a| !out.iter().any(|p| p.addr == **a)).count();
        if out.len() + pending >= self.cfg.max_outbound {
            return;
        }
        let groups: HashSet<_> = out.iter().map(|p| discovery::group(&p.addr)).chain(dialing.iter().map(discovery::group)).collect();
        // Peer masuk dikenali lewat port yang diumumkannya, agar tidak tersambung dua kali.
        let linked: HashSet<_> = peers.iter().filter(|p| p.inbound).map(|p| SocketAddr::new(p.addr.ip().to_canonical(), p.hello.listen_port)).collect();
        let pick = self.book.lock().unwrap().select(false, unix_now(), |a| groups.contains(&discovery::group(a)) || linked.contains(a));
        if let Some(a) = pick {
            self.dial(a, false, false);
        }
    }
    /// Ujung rantai macet: mungkin kita terisolasi. Ganti peer keluar yang klaim tingginya terendah.
    fn rotate_outbound(&self, peers: &[Arc<Peer>]) {
        let out = peers.iter().filter(|p| !p.inbound && !p.manual);
        if let Some(p) = out.min_by_key(|p| p.height.load(Relaxed)) {
            self.log(&format!("ujung rantai macet, mengganti peer {}", p.addr));
            p.close();
        }
    }
}
