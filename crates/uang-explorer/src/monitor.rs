//! Pemantau jaringan: menanyai `/pantau.json` setiap node secara berkala dan mengukur
//! propagasi blok, ketersediaan, dan reorganisasi.
//!
//! Jawaban node lain tidak dipercaya: ukurannya dibatasi, isinya hanya angka dan hash, dan node
//! yang rantainya berbeda ditolak.

use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use uang_core::Hash256;
use uang_network::events::now_ms;
use uang_rpc::Client;

/// Port explorer di node lain.
pub const PORT: u16 = 17660;
/// Explorer di komputer ini, saat memantau otomatis.
const OWN: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), PORT);
const EVERY: Duration = Duration::from_secs(60);
const MAX_NODES: usize = 50;
const MAX_REPLY: u64 = 1024 * 1024;
/// Blok yang disimpan di memori untuk menghitung laporan; sekitar 28 hari.
const MAX_BLOCKS: usize = 20_000;

#[derive(Debug, Clone)]
pub struct Watch {
    /// Kosong = temukan sendiri dari daftar peer.
    pub nodes: Vec<SocketAddr>,
    pub store: PathBuf,
    pub every: Duration,
}
impl Watch {
    pub fn parse(mode: &str, store: PathBuf) -> Result<Self, String> {
        let nodes = match mode {
            "otomatis" => vec![],
            list => list.split(',').map(|a| a.trim().parse().map_err(|_| format!("--pantau: {a} bukan IP:PORT"))).collect::<Result<_, _>>()?,
        };
        Ok(Self { nodes, store, every: EVERY })
    }
}

#[derive(Debug, Clone, Default)]
pub struct NodeState {
    pub name: String,
    pub up: bool,
    /// Ujungnya dikenal node lain, atau sama dengan mayoritas.
    pub agrees: bool,
    pub height: u32,
    pub uptime: u64,
    pub memory_kb: Option<u64>,
    pub clock_off_ms: i64,
    pub samples: u64,
    pub ok: u64,
    pub restarts: u64,
    pub last_ok_ms: u64,
    tip: Option<Hash256>,
    /// Waktu kejadian terakhir yang sudah diambil.
    seen_ms: u64,
}

#[derive(Default)]
struct Seen {
    height: u32,
    /// Waktu setiap node menerima blok ini.
    at: HashMap<SocketAddr, u64>,
}

#[derive(Default)]
struct State {
    since_ms: u64,
    nodes: BTreeMap<SocketAddr, NodeState>,
    blocks: HashMap<Hash256, Seen>,
    /// Kedalaman -> jumlah kejadian, dihitung per node.
    reorgs: BTreeMap<u32, u64>,
}

pub struct Report {
    pub since_ms: u64,
    pub nodes: Vec<NodeState>,
    /// Jeda setiap node selain yang pertama, terurut.
    delays: Vec<u64>,
    pub blocks: u64,
    pub stale: u64,
    /// Detik.
    pub interval: Option<u64>,
    pub reorgs: Vec<(u32, u64)>,
}
impl Report {
    /// Persentil dengan peringkat terdekat.
    pub fn delay(&self, percent: usize) -> Option<u64> {
        let n = self.delays.len();
        self.delays.get((n * percent).div_ceil(100).max(1) - 1).copied()
    }
}

pub struct Monitor {
    watch: Watch,
    node: PathBuf,
    genesis: Hash256,
    state: Mutex<State>,
    file: Mutex<File>,
}

/// Satu baris di berkas: hasil satu kali menanyai satu node. `reply` kosong = tidak menjawab.
fn apply(s: &mut State, at: u64, node: SocketAddr, reply: &Value) {
    if s.since_ms == 0 {
        s.since_ms = at;
    }
    let n = s.nodes.entry(node).or_insert_with(|| NodeState { name: if node == OWN { "Node ini".into() } else { node.to_string() }, ..NodeState::default() });
    n.samples += 1;
    n.up = reply.is_object();
    if !n.up {
        return;
    }
    let int = |v: &Value| v.as_u64().unwrap_or(0);
    let uptime = int(&reply["uptime"]);
    // Umur proses berkurang berarti proses sempat berganti.
    if n.ok > 0 && uptime < n.uptime {
        n.restarts += 1;
    }
    n.ok += 1;
    n.last_ok_ms = at;
    n.uptime = uptime;
    n.height = int(&reply["height"]) as u32;
    n.memory_kb = reply["memory_kb"].as_u64();
    n.clock_off_ms = reply["clock_off_ms"].as_i64().unwrap_or(0);
    n.tip = reply["tip"].as_str().and_then(Hash256::from_hex);
    for e in reply["events"].as_array().into_iter().flatten() {
        let (ms, Some(hash)) = (int(&e["ms"]), e["hash"].as_str().and_then(Hash256::from_hex)) else { continue };
        n.seen_ms = n.seen_ms.max(ms);
        let b = s.blocks.entry(hash).or_default();
        b.height = int(&e["height"]) as u32;
        b.at.entry(node).or_insert(ms);
        if let Some(d) = e["depth"].as_u64().filter(|d| *d > 0) {
            *s.reorgs.entry(d as u32).or_default() += 1;
        }
    }
    if s.blocks.len() > MAX_BLOCKS + 1000 {
        let mut heights: Vec<_> = s.blocks.values().map(|b| b.height).collect();
        heights.sort_unstable();
        let cut = heights[heights.len() - MAX_BLOCKS];
        s.blocks.retain(|_, b| b.height >= cut);
    }
}

impl Monitor {
    pub fn start(watch: Watch, node: &Path, genesis: Hash256) -> io::Result<Arc<Self>> {
        std::fs::create_dir_all(&watch.store)?;
        let path = watch.store.join("pantau.jsonl");
        let mut state = State::default();
        if path.exists() {
            for l in BufReader::new(File::open(&path)?).lines() {
                // Baris terpotong karena mati mendadak dilewati.
                let Ok(v) = serde_json::from_str::<Value>(&l?) else { continue };
                if let (Some(at), Some(node)) = (v["at"].as_u64(), v["node"].as_str().and_then(|n| n.parse().ok())) {
                    apply(&mut state, at, node, &v["reply"]);
                }
            }
        }
        let mut file = OpenOptions::new().create(true).append(true).open(path)?;
        file.write_all(b"\n")?;
        let m = Arc::new(Self { watch, node: node.into(), genesis, state: Mutex::new(state), file: Mutex::new(file) });
        let w = Arc::downgrade(&m);
        std::thread::spawn(move || run(&w));
        Ok(m)
    }

    /// Node yang akan ditanyai: yang ditetapkan, atau yang pernah menjawab ditambah peer saat ini.
    fn targets(&self) -> Vec<(SocketAddr, bool)> {
        let known: Vec<_> = self.state.lock().unwrap().nodes.keys().copied().collect();
        if !self.watch.nodes.is_empty() {
            return self.watch.nodes.iter().map(|a| (*a, true)).collect();
        }
        let mut v = vec![(OWN, true)];
        v.extend(known.into_iter().filter(|a| *a != OWN).map(|a| (a, true)));
        let peers = Client::from_data_dir(&self.node).ok().and_then(|c| c.call("getnetwork", Value::Null).ok()).unwrap_or_default();
        for p in peers["peers"].as_array().into_iter().flatten() {
            let Some(ip) = p["address"].as_str().and_then(|a| a.parse::<SocketAddr>().ok()).map(|a| a.ip()) else { continue };
            // Hanya alamat internet: peer tidak boleh mengarahkan pemantau ke jaringan dalam.
            let a = SocketAddr::new(ip, PORT);
            if v.len() < MAX_NODES && is_public(ip) && !v.iter().any(|x| x.0 == a) {
                v.push((a, false));
            }
        }
        v
    }

    fn poll(&self) {
        let work: Vec<_> = self
            .targets()
            .into_iter()
            .map(|(a, known)| {
                let (since, genesis) = (self.state.lock().unwrap().nodes.get(&a).map_or(0, |n| n.seen_ms), self.genesis);
                std::thread::spawn(move || (a, known, ask(a, since, &genesis)))
            })
            .collect();
        for w in work {
            let Ok((a, known, reply)) = w.join() else { continue };
            // Peer yang tidak menjalankan explorer tidak dihitung sebagai node mati.
            if reply.is_none() && !known {
                continue;
            }
            let (at, reply) = (now_ms(), reply.unwrap_or(Value::Null));
            let line = json!({ "at": at, "node": a.to_string(), "reply": reply }).to_string() + "\n";
            if let Err(e) = self.file.lock().unwrap().write_all(line.as_bytes()) {
                eprintln!("Pantauan tidak tersimpan: {e}");
            }
            apply(&mut self.state.lock().unwrap(), at, a, &reply);
        }
    }

    pub fn report(&self) -> Report {
        let s = self.state.lock().unwrap();
        let mut delays = vec![];
        let (mut first, mut last) = ((u32::MAX, 0), (0, 0));
        let mut blocks = 0;
        // Setiap tinggi hanya punya satu pemenang; selebihnya blok yang kalah.
        let heights: HashSet<_> = s.blocks.values().map(|b| b.height).collect();
        let stale = (s.blocks.len() - heights.len()) as u64;
        for b in s.blocks.values() {
            let Some(t0) = b.at.values().min().copied() else { continue };
            if b.at.len() > 1 {
                blocks += 1;
                let mut d: Vec<_> = b.at.values().map(|t| t - t0).collect();
                d.sort_unstable();
                delays.extend_from_slice(&d[1..]);
            }
            first = first.min((b.height, t0));
            last = last.max((b.height, t0));
        }
        delays.sort_unstable();
        let mut nodes: Vec<_> = s.nodes.values().cloned().collect();
        let best = nodes.iter().filter(|n| n.up).map(|n| n.height).max().unwrap_or(0);
        for n in &mut nodes {
            // Tertinggal satu dua blok saat ditanyai adalah wajar, asal bloknya dikenal node lain.
            let shared = n.tip.is_some_and(|t| s.nodes.values().filter(|o| o.up && o.tip == Some(t)).count() > 1 || s.blocks.get(&t).is_some_and(|b| b.at.len() > 1));
            n.agrees = n.up && n.height + 3 > best && (shared || s.nodes.len() == 1 || n.height == best);
        }
        Report {
            since_ms: s.since_ms,
            nodes,
            delays,
            blocks,
            stale,
            interval: (last.0 > first.0).then(|| last.1.saturating_sub(first.1) / 1000 / u64::from(last.0 - first.0)),
            reorgs: s.reorgs.iter().map(|(d, n)| (*d, *n)).collect(),
        }
    }
}

fn run(m: &Weak<Monitor>) {
    loop {
        let Some(every) = m.upgrade().map(|m| {
            m.poll();
            m.watch.every
        }) else {
            return;
        };
        let end = Instant::now() + every;
        while Instant::now() < end {
            if m.strong_count() == 0 {
                return;
            }
            std::thread::sleep(Duration::from_millis(200).min(every));
        }
    }
}

fn is_public(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(i) => !(i.is_private() || i.is_loopback() || i.is_link_local() || i.is_unspecified() || i.is_multicast() || i.is_broadcast() || i.octets()[0] == 0 || (i.octets()[0] == 100 && i.octets()[1] & 0xc0 == 64)),
        IpAddr::V6(i) => i.segments()[0] & 0xe000 == 0x2000,
    }
}

/// Satu pertanyaan ke satu node. `None` bila tidak menjawab dengan benar dalam 10 detik.
fn ask(a: SocketAddr, since: u64, genesis: &Hash256) -> Option<Value> {
    let end = Instant::now() + Duration::from_secs(10);
    let mut s = TcpStream::connect_timeout(&a, Duration::from_secs(5)).ok()?;
    s.set_write_timeout(Some(Duration::from_secs(5))).ok()?;
    let sent = (now_ms(), Instant::now());
    s.write_all(format!("GET /pantau.json?sejak={since} HTTP/1.1\r\nHost: {a}\r\nConnection: close\r\n\r\n").as_bytes()).ok()?;
    let mut raw = vec![];
    let mut buf = [0u8; 16 * 1024];
    loop {
        s.set_read_timeout(Some(end.checked_duration_since(Instant::now()).filter(|d| !d.is_zero())?)).ok()?;
        match s.read(&mut buf).ok()? {
            0 => break,
            n => raw.extend_from_slice(&buf[..n]),
        }
        if raw.len() as u64 > MAX_REPLY {
            return None;
        }
    }
    let half = sent.1.elapsed().as_millis() as u64 / 2;
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    if !raw.starts_with(b"HTTP/1.1 200") {
        return None;
    }
    let v: Value = serde_json::from_slice(&raw[split + 4..]).ok()?;
    if v["genesis"] != genesis.to_string() {
        return None;
    }
    // Hanya bidang yang dikenal yang disimpan, sehingga node lain tidak bisa menitipkan data.
    let off = i64::try_from(v["now_ms"].as_u64()?).ok()? - i64::try_from(sent.0 + half).ok()?;
    let events: Vec<_> = v["events"]
        .as_array()?
        .iter()
        .take(2000)
        // Waktu dari masa depan akan membuat pertanyaan berikutnya melewatkan kejadian asli.
        .filter(|e| e["ms"].as_u64().is_some_and(|t| t <= sent.0 + 600_000) && e["hash"].as_str().and_then(Hash256::from_hex).is_some())
        .map(|e| json!({ "ms": e["ms"], "height": e["height"].as_u32(), "hash": e["hash"], "depth": e["depth"].as_u32() }))
        .collect();
    Some(json!({
        "uptime": v["uptime"].as_u64()?,
        "height": v["height"].as_u32()?,
        "tip": v["tip"].as_str().and_then(Hash256::from_hex)?.to_string(),
        "memory_kb": v["memory_kb"].as_u64(),
        "clock_off_ms": off,
        "events": events,
    }))
}

trait AsU32 {
    fn as_u32(&self) -> Option<u32>;
}
impl AsU32 for Value {
    fn as_u32(&self) -> Option<u32> {
        self.as_u64()?.try_into().ok()
    }
}
