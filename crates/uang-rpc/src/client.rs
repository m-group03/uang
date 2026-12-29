//! Klien RPC untuk wallet, penambang, dan alat lain di komputer yang sama.

use crate::COOKIE;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;
use uang_core::{Decode, Hash256};
use uang_crypto::hex;

/// Panggilan gagal. `code` terisi bila node yang menjawab dengan kesalahan, dan kosong bila
/// node tidak dapat dihubungi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallError {
    pub code: Option<i64>,
    pub message: String,
}
impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for CallError {}
impl From<String> for CallError {
    fn from(message: String) -> Self {
        Self { code: None, message }
    }
}

#[derive(Debug, Clone)]
pub struct Client {
    addr: SocketAddr,
    token: String,
}

impl Client {
    /// Baca alamat dan token dari direktori data node yang sedang berjalan.
    pub fn from_data_dir(dir: &Path) -> Result<Self, String> {
        let path = dir.join(COOKIE);
        let s = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}. Apakah node sedang berjalan?", path.display()))?;
        let mut l = s.lines();
        let addr = l.next().and_then(|a| a.parse().ok());
        match (addr, l.next()) {
            (Some(addr), Some(t)) => Ok(Self { addr, token: t.into() }),
            _ => Err(format!("{} rusak", path.display())),
        }
    }
    pub fn new(addr: SocketAddr, token: String) -> Self {
        Self { addr, token }
    }

    /// Seperti [`Self::from_data_dir`], sekaligus memastikan node berada di jaringan yang sama.
    pub fn for_chain(dir: &Path, genesis: &Hash256) -> Result<Self, String> {
        let c = Self::from_data_dir(dir)?;
        if c.call("getinfo", Value::Null).map_err(|e| e.message)?["genesis"] != genesis.to_string() {
            return Err("node itu memakai jaringan lain".into());
        }
        Ok(c)
    }

    pub fn call(&self, method: &str, params: Value) -> Result<Value, CallError> {
        let io = |e: std::io::Error| format!("RPC {method}: {e}");
        let mut s = TcpStream::connect_timeout(&self.addr, Duration::from_secs(5)).map_err(io)?;
        s.set_read_timeout(Some(Duration::from_secs(90))).map_err(io)?;
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }).to_string();
        let head = format!(
            "POST / HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            self.addr, self.token, body.len()
        );
        s.write_all(head.as_bytes()).and_then(|()| s.write_all(body.as_bytes())).map_err(io)?;
        let mut raw = vec![];
        s.read_to_end(&mut raw).map_err(io)?;
        let split = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(|| "jawaban RPC terpotong".to_owned())?;
        if !raw.starts_with(b"HTTP/1.1 200") {
            let line = String::from_utf8_lossy(&raw[..split]).lines().next().unwrap_or_default().to_owned();
            return Err(format!("RPC {method}: {line}").into());
        }
        let mut v: Value = serde_json::from_slice(&raw[split + 4..]).map_err(|e| format!("RPC {method}: {e}"))?;
        match v.get("error") {
            Some(e) => Err(CallError { code: e["code"].as_i64(), message: e["message"].as_str().unwrap_or("kesalahan tanpa pesan").into() }),
            None => Ok(v["result"].take()),
        }
    }
}

/// Baca objek biner dari teks heksadesimal di jawaban RPC.
pub fn from_hex<T: Decode>(v: &Value) -> Result<T, String> {
    let raw = v.as_str().and_then(hex::decode).ok_or("jawaban RPC bukan heksadesimal")?;
    T::decode(&raw).map_err(|e| format!("jawaban RPC rusak: {e:?}"))
}
