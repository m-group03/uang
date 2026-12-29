//! Pembacaan argumen jaringan, dipakai bersama oleh `uang-node` dan `uang-miner`.

use crate::NetConfig;
use std::net::{SocketAddr, ToSocketAddrs};
use std::path::Path;

/// Ambil `--nama nilai` pertama dan keluarkan dari daftar.
pub fn take(a: &mut Vec<String>, name: &str) -> Result<Option<String>, String> {
    let Some(i) = a.iter().position(|x| x == name) else { return Ok(None) };
    if i + 1 >= a.len() {
        return Err(format!("{name} butuh nilai"));
    }
    a.remove(i);
    Ok(Some(a.remove(i)))
}
pub fn flag(a: &mut Vec<String>, name: &str) -> bool {
    let n = a.len();
    a.retain(|x| x != name);
    a.len() < n
}
fn addresses(a: &mut Vec<String>, name: &str) -> Result<Vec<SocketAddr>, String> {
    let mut v = vec![];
    while let Some(s) = take(a, name)? {
        let mut found = s.to_socket_addrs().map_err(|e| format!("{name} {s}: {e}"))?;
        v.push(found.next().ok_or_else(|| format!("{name} {s}: alamat tidak ditemukan"))?);
    }
    Ok(v)
}

/// Baca `--listen`, `--peer`, `--seed`, dan `--private`.
pub fn net_config(a: &mut Vec<String>, data: &Path) -> Result<NetConfig, String> {
    let d = NetConfig::default();
    let allow_private = flag(a, "--private");
    let listen = take(a, "--listen")?.map(|s| s.parse().map_err(|_| format!("--listen {s}: bukan IP:PORT"))).transpose()?;
    Ok(NetConfig {
        listen,
        peers: addresses(a, "--peer")?,
        seeds: addresses(a, "--seed")?,
        address_file: Some(data.join("peers.dat")),
        allow_private,
        // Di jaringan privat, banyak node wajar berbagi satu IP.
        max_per_ip: if allow_private { 16 } else { d.max_per_ip },
        max_per_group: if allow_private { d.max_inbound } else { d.max_per_group },
        ..d
    })
}
