//! Isi setiap metode RPC. Nilai uang selalu bilangan bulat dalam sen.

use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::{Duration, Instant};
use uang_consensus::{difficulty::relative_difficulty, subsidy::block_subsidy};
use uang_core::merkle::{merkle_proof, ProofStep};
use uang_core::{Block, BlockHeader, Decode, Encode, Hash256, OutPoint, Transaction, TxOut};
use uang_crypto::{address::Hrp, hex, Address};
use uang_network::events::{now_ms, EventKind};
use uang_network::Network;
use uang_node::chain_manager::Accepted;

/// Batas jumlah byte blok mentah dalam satu jawaban `getblocks`.
const MAX_BLOCKS_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug)]
pub struct RpcError {
    pub code: i32,
    pub message: String,
}
impl RpcError {
    fn params(m: impl Into<String>) -> Self {
        Self { code: -32602, message: m.into() }
    }
}
/// Kesalahan node apa pun menjadi kode -1 dengan pesannya.
impl<E: std::error::Error> From<E> for RpcError {
    fn from(e: E) -> Self {
        Self { code: -1, message: e.to_string() }
    }
}
type Res = Result<Value, RpcError>;

struct Params<'a>(&'a Map<String, Value>);
impl Params<'_> {
    fn str(&self, k: &str) -> Result<&str, RpcError> {
        self.0.get(k).and_then(Value::as_str).ok_or_else(|| RpcError::params(format!("{k} wajib berupa teks")))
    }
    fn hash(&self, k: &str) -> Result<Hash256, RpcError> {
        Hash256::from_hex(self.str(k)?).ok_or_else(|| RpcError::params(format!("{k} wajib 64 karakter heksadesimal")))
    }
    /// Bilangan bulat dengan nilai bawaan; `None` sebagai bawaan berarti wajib.
    fn num(&self, k: &str, default: Option<u32>) -> Result<u32, RpcError> {
        match self.0.get(k) {
            None => default.ok_or_else(|| RpcError::params(format!("{k} wajib diisi"))),
            Some(v) => v.as_u64().and_then(|n| n.try_into().ok()).ok_or_else(|| RpcError::params(format!("{k} wajib bilangan bulat"))),
        }
    }
    fn decode<T: Decode>(&self, k: &str) -> Result<T, RpcError> {
        let raw = hex::decode(self.str(k)?).ok_or_else(|| RpcError::params(format!("{k} bukan heksadesimal")))?;
        T::decode(&raw).map_err(|e| RpcError::params(format!("{k} tidak dapat dibaca: {e:?}")))
    }
}

/// Jalankan satu metode. `quit` menandai node sedang berhenti; dinaikkan oleh metode `stop`.
pub fn call(net: &Network, method: &str, params: &Value, quit: &AtomicBool) -> Res {
    let empty = Map::new();
    let p = Params(match params {
        Value::Null => &empty,
        Value::Object(m) => m,
        _ => return Err(RpcError::params("params harus berupa objek")),
    });
    let hrp = net.with_node(|n| n.chain.params().hrp);
    let address = |k: &str| Address::decode(p.str(k)?, hrp).map_err(|e| RpcError::params(e.to_string()));
    match method {
        "getinfo" => net.with_node(|n| {
            let c = &n.chain;
            let (hash, tip) = c.tip();
            let (supply, cap) = c.supply()?;
            Ok(json!({
                "network": c.params().name,
                "genesis": c.params().genesis_hash.to_string(),
                "height": tip.height,
                "tip": hash.to_string(),
                "tip_time": tip.timestamp,
                "difficulty": relative_difficulty(c.params(), tip.bits),
                "next_difficulty": relative_difficulty(c.params(), c.next_bits()),
                "supply": supply as u64,
                "supply_limit_now": cap,
                "next_subsidy": block_subsidy(c.params(), tip.height + 1),
                "coinbase_maturity": c.params().coinbase_maturity,
                "utxo_count": c.coin_count()?,
                "mempool": n.mempool.len(),
                "mempool_bytes": n.mempool.bytes(),
                "mode": if c.is_archive() { "arsip" } else if c.is_pruned() { "pangkas" } else { "penuh" },
            }))
        }),
        "getnetwork" => {
            let block_time = net.with_node(|n| n.chain.params().block_time);
            let h = net.health();
            Ok(json!({
                "syncing": net.is_syncing(),
                "best_peer_height": h.best_peer_height,
                "known_addresses": h.known_addresses,
                "banned": h.banned,
                "seconds_since_block": h.since_last_block.as_secs(),
                "warnings": h.warnings(block_time),
                "peers": h.peers.iter().map(|x| json!({
                    "address": x.addr.to_string(),
                    "inbound": x.inbound,
                    "height": x.height,
                    "latency_ms": x.latency.as_micros() as f64 / 1000.0,
                    "score": x.score,
                    "bytes_in": x.bytes_in,
                    "bytes_out": x.bytes_out,
                    "seconds": x.connected.as_secs(),
                })).collect::<Vec<_>>(),
            }))
        }
        // Bahan pemantauan jaringan: tanpa alamat peer, jadi aman ditampilkan untuk umum.
        "getmonitor" => {
            let since = p.0.get("since").and_then(Value::as_u64).unwrap_or(0);
            let (genesis, tip, height) = net.with_node(|n| (n.chain.params().genesis_hash, n.chain.tip().0, n.chain.height()));
            let events: Vec<_> = net
                .events(since, 2000)
                .iter()
                .map(|e| {
                    let depth = match e.kind {
                        EventKind::Tip { depth } => json!(depth),
                        EventKind::Side => Value::Null,
                    };
                    json!({ "ms": e.ms, "height": e.height, "hash": e.hash.to_string(), "local": e.local, "depth": depth })
                })
                .collect();
            Ok(json!({
                "genesis": genesis.to_string(),
                "now_ms": now_ms(),
                "uptime": net.uptime().as_secs(),
                "memory_kb": memory_kb(),
                "height": height,
                "tip": tip.to_string(),
                "peers": net.health().peers.len(),
                "syncing": net.is_syncing(),
                "events": events,
            }))
        }
        "addpeer" => {
            let a = p.str("address")?.parse().map_err(|_| RpcError::params("address wajib IP:PORT"))?;
            net.connect(a);
            Ok(Value::Null)
        }
        "getblockhash" => {
            let h = p.num("height", None)?;
            net.with_node(|n| n.chain.hash_at(h)).map(|h| json!(h.to_string())).ok_or_else(|| RpcError::params("tinggi melewati ujung rantai"))
        }
        "getheader" => {
            let h = p.hash("hash")?;
            net.with_node(|n| {
                let x = *n.chain.header(&h).ok_or_else(|| RpcError::params("blok tidak dikenal"))?;
                Ok(header_json(&x, n.chain.is_active(&h), n.chain.height()))
            })
        }
        "getblock" => {
            let h = p.hash("hash")?;
            net.with_node(|n| {
                let b = n.chain.block(&h)?.ok_or_else(|| RpcError::params("blok tidak dikenal"))?;
                let mut v = header_json(&b.header, n.chain.is_active(&h), n.chain.height());
                v["size"] = json!(b.encode().len());
                v["transactions"] = b.transactions.iter().map(|t| tx_json(t, hrp)).collect();
                Ok(v)
            })
        }
        // Blok mentah berurutan, untuk wallet yang menghitung saldonya sendiri.
        "getblocks" => {
            let (from, count) = (p.num("from", None)?, p.num("count", Some(500))?.min(2000));
            net.with_node(|n| {
                let (mut v, mut size) = (vec![], 0);
                for height in from..from.saturating_add(count) {
                    let Some(h) = n.chain.hash_at(height) else { break };
                    let raw = n.chain.block(&h)?.ok_or_else(|| RpcError::params("blok tidak dikenal"))?.encode();
                    size += raw.len();
                    if size > MAX_BLOCKS_BYTES && !v.is_empty() {
                        break;
                    }
                    v.push(hex::encode(&raw));
                }
                Ok(json!({ "tip": n.chain.tip().0.to_string(), "blocks": v }))
            })
        }
        // Ringkasan blok dari `from` ke bawah.
        "listblocks" => {
            let (from, count) = (p.num("from", Some(u32::MAX))?, p.num("count", Some(15))?.min(50));
            let from = from.min(net.with_node(|n| n.chain.height()));
            let mut v = vec![];
            for height in (0..=from).rev().take(count as usize) {
                // Kunci node dilepas di antara blok, supaya daftar panjang tidak menahan konsensus.
                v.push(net.with_node(|n| -> Res {
                    let h = n.chain.hash_at(height).ok_or_else(|| RpcError::params("rantai berubah"))?;
                    let b = n.chain.block(&h)?.ok_or_else(|| RpcError::params("blok tidak dikenal"))?;
                    let mut v = header_json(&b.header, true, n.chain.height());
                    v["size"] = json!(b.encode().len());
                    v["count"] = json!(b.transactions.len());
                    v["reward"] = json!(b.transactions[0].outputs.iter().map(|o| o.value).sum::<u64>());
                    v["miner"] = json!(b.transactions[0].outputs.first().map(|o| o.lock.encode(hrp)));
                    Ok(v)
                })?);
            }
            Ok(json!(v))
        }
        "getmempool" => {
            let raw = p.0.get("raw").and_then(Value::as_bool).unwrap_or(false);
            let txs = net.with_node(|n| n.mempool.select(usize::MAX).0);
            Ok(txs.iter().map(|t| if raw { json!(hex::encode(&t.encode())) } else { json!(t.txid().to_string()) }).collect())
        }
        "gettransaction" => {
            let id = p.hash("txid")?;
            let mut v = net.with_node(|n| -> Res {
                if let Some(t) = n.mempool.get(&id) {
                    let mut v = tx_json(t, hrp);
                    v["core"] = core_hex(t);
                    v["confirmations"] = json!(0);
                    return Ok(v);
                }
                need_archive(n.chain.is_archive())?;
                let (b, i) = n.chain.find_tx(&id)?.ok_or_else(|| RpcError::params("transaksi tidak ditemukan"))?;
                let ids: Vec<_> = b.transactions.iter().map(Transaction::txid).collect();
                let mut v = tx_json(&b.transactions[i as usize], hrp);
                v["core"] = core_hex(&b.transactions[i as usize]);
                v["header"] = json!(hex::encode(&b.header.encode()));
                v["block"] = json!(b.hash().to_string());
                v["height"] = json!(b.header.height);
                v["time"] = json!(b.header.timestamp);
                v["confirmations"] = json!(n.chain.height() - b.header.height + 1);
                // Bukti Merkle: penerima dapat memeriksanya terhadap tx_root di header.
                v["proof"] = merkle_proof(&ids, i as usize).unwrap_or_default().iter().map(proof_json).collect();
                Ok(v)
            })?;
            if p.0.get("prevouts").and_then(Value::as_bool).unwrap_or(false) {
                prevouts(net, &mut v, hrp)?;
            }
            Ok(v)
        }
        "getaddress" => {
            let a = address("address")?;
            let (skip, count) = (p.num("skip", Some(0))? as usize, p.num("count", Some(50))?.min(200) as usize);
            net.with_node(|n| {
                need_archive(n.chain.is_archive())?;
                let h = n.chain.history(&a, skip, count)?;
                let (balance, total) = n.chain.balance(&a)?;
                Ok(json!({ "address": a.encode(hrp), "balance": balance, "count": total, "transactions": h.iter().map(|t| json!({ "height": t.height, "txid": t.txid.to_string(), "delta": t.delta })).collect::<Vec<_>>() }))
            })
        }
        "getcoin" => {
            let o = OutPoint { txid: p.hash("txid")?, index: p.num("index", None)? };
            net.with_node(|n| {
                Ok(n.chain.coin(&o)?.map_or(Value::Null, |c| {
                    let mut v = out_json(&c.output, hrp);
                    v["height"] = json!(c.height);
                    v["coinbase"] = json!(c.coinbase);
                    v
                }))
            })
        }
        "sendtransaction" => {
            let t: Transaction = p.decode("transaction")?;
            let id = net.submit_transaction(t)?;
            // Tunggu sebentar supaya pemanggil tahu apakah transaksinya sudah menyebar.
            let end = Instant::now() + Duration::from_secs(5);
            while net.accepted_by_peers(&id) == 0 && Instant::now() < end && !net.health().peers.is_empty() {
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(json!({ "txid": id.to_string(), "peers": net.accepted_by_peers(&id) }))
        }
        "getblocktemplate" => {
            let a = address("address")?;
            let extra = match p.0.get("extra") {
                None => vec![],
                Some(_) => hex::decode(p.str("extra")?).ok_or_else(|| RpcError::params("extra bukan heksadesimal"))?,
            };
            net.with_node(|n| {
                if extra.len() > n.chain.params().max_coinbase_extra {
                    return Err(RpcError::params("extra terlalu panjang"));
                }
                Ok(json!({ "block": hex::encode(&n.block_template(a, extra, uang_network::unix_now()).encode()) }))
            })
        }
        "submitblock" => {
            let b: Block = p.decode("block")?;
            let hash = b.hash().to_string();
            Ok(json!({ "hash": hash, "result": accepted(&net.submit_block(b)?) }))
        }
        // Kembali begitu ujung berbeda dari `tip`, atau setelah `seconds`.
        "waittip" => {
            let old = p.hash("tip")?;
            let end = Instant::now() + Duration::from_secs(p.num("seconds", Some(30))?.min(60).into());
            loop {
                let now = net.with_node(|n| n.chain.tip().0);
                if now != old || Instant::now() >= end || !net.is_running() || quit.load(SeqCst) {
                    return Ok(json!(now.to_string()));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        "approvebranch" => {
            let h = p.hash("hash")?;
            Ok(json!(accepted(&net.approve_branch(&h)?)))
        }
        "stop" => {
            quit.store(true, SeqCst);
            Ok(json!("node berhenti"))
        }
        _ => Err(RpcError { code: -32601, message: format!("metode tidak dikenal: {method}") }),
    }
}

/// Lengkapi input dengan nilai dan alamat koin asalnya.
fn prevouts(net: &Network, v: &mut Value, hrp: Hrp) -> Result<(), RpcError> {
    let mut last: Option<(Hash256, Transaction)> = None;
    for i in v["inputs"].as_array_mut().into_iter().flatten() {
        let id = i["txid"].as_str().and_then(Hash256::from_hex).unwrap_or_default();
        if last.as_ref().is_none_or(|(h, _)| *h != id) {
            // Kunci node dilepas di antara input.
            last = net.with_node(|n| -> Result<_, RpcError> {
                if let Some(t) = n.mempool.get(&id) {
                    return Ok(Some((id, t.clone())));
                }
                need_archive(n.chain.is_archive())?;
                Ok(n.chain.find_tx(&id)?.map(|(mut b, k)| (id, b.transactions.swap_remove(k as usize))))
            })?;
        }
        let index = i["index"].as_u64().unwrap_or(u64::MAX) as usize;
        if let Some(o) = last.as_ref().and_then(|(_, t)| t.outputs.get(index)) {
            i["value"] = json!(o.value);
            i["address"] = json!(o.lock.encode(hrp));
        }
    }
    Ok(())
}
/// Memori yang dipakai proses ini; hanya diketahui di Linux.
fn memory_kb() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/self/status").ok()?;
    s.lines().find_map(|l| l.strip_prefix("VmRSS:"))?.split_whitespace().next()?.parse().ok()
}
fn core_hex(t: &Transaction) -> Value {
    let mut o = vec![];
    t.encode_core(&mut o);
    json!(hex::encode(&o))
}
fn need_archive(on: bool) -> Result<(), RpcError> {
    if on { Ok(()) } else { Err(RpcError { code: -2, message: "butuh node arsip (--archive)".into() }) }
}
fn accepted(a: &Accepted) -> String {
    match a {
        Accepted::AlreadyKnown => "sudah dikenal".into(),
        Accepted::Active { .. } => "aktif".into(),
        Accepted::SideChain => "cabang".into(),
        Accepted::Parked { tip, depth } => format!("ditahan: cabang {tip} butuh reorganisasi {depth} blok"),
    }
}
fn header_json(h: &BlockHeader, active: bool, tip: u32) -> Value {
    json!({
        "hash": h.hash().to_string(),
        "height": h.height,
        "previous": h.prev.to_string(),
        "tx_root": h.tx_root.to_string(),
        "witness_root": h.witness_root.to_string(),
        "time": h.timestamp,
        "bits": format!("{:08x}", h.bits),
        "nonce": h.nonce.to_string(),
        "active": active,
        "confirmations": if active { tip - h.height + 1 } else { 0 },
    })
}
fn out_json(o: &TxOut, hrp: Hrp) -> Value {
    json!({ "value": o.value, "address": o.lock.encode(hrp) })
}
fn tx_json(t: &Transaction, hrp: Hrp) -> Value {
    json!({
        "txid": t.txid().to_string(),
        "coinbase": t.is_coinbase(),
        "size": t.encode().len(),
        "lock_height": t.lock_height,
        "inputs": t.inputs.iter().map(|i| json!({ "txid": i.prev.txid.to_string(), "index": i.prev.index })).collect::<Vec<_>>(),
        "outputs": t.outputs.iter().map(|o| out_json(o, hrp)).collect::<Vec<_>>(),
        "algorithms": t.witnesses.iter().map(|w| w.alg.id()).collect::<Vec<_>>(),
    })
}
fn proof_json((left, hash): &ProofStep) -> Value {
    json!({ "side": if *left { "left" } else { "right" }, "hash": hash.to_string() })
}
