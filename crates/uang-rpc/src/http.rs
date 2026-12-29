//! Pembaca HTTP/1.1 kecil, dipakai server RPC, explorer, dan aplikasi desktop.

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::time::Instant;

const MAX_HEAD: usize = 8 * 1024;

/// Permintaan HTTP sampai akhir header.
pub struct Request {
    pub line: String,
    pub headers: Vec<(String, String)>,
    /// Bagian isi yang ikut terbaca bersama header.
    pub rest: Vec<u8>,
}
impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}
/// Baca sebagian, paling lambat sampai `end`.
pub fn read_some(s: &mut TcpStream, buf: &mut [u8], end: Instant) -> io::Result<usize> {
    let left = end.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()).ok_or(io::ErrorKind::TimedOut)?;
    s.set_read_timeout(Some(left))?;
    match s.read(buf)? {
        0 => Err(io::ErrorKind::UnexpectedEof.into()),
        n => Ok(n),
    }
}
/// `None` bila bukan HTTP yang sah atau header terlalu besar.
pub fn read_head(s: &mut TcpStream, end: Instant) -> io::Result<Option<Request>> {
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

/// Lengkapi `r.rest` sesuai Content-Length. Tanpa header itu (misalnya chunked) ditolak, supaya
/// batas isi selalu diketahui. `Err` di dalam berisi status HTTP penolakan.
pub fn read_body(s: &mut TcpStream, r: &mut Request, max: usize, end: Instant) -> io::Result<Result<(), &'static str>> {
    let Some(len) = r.header("content-length").and_then(|v| v.parse::<usize>().ok()) else {
        return Ok(Err("411 Length Required"));
    };
    if len > max || r.rest.len() > len {
        return Ok(Err("413 Content Too Large"));
    }
    while r.rest.len() < len {
        let mut b = [0u8; 16 * 1024];
        let want = b.len().min(len - r.rest.len());
        let n = read_some(s, &mut b[..want], end)?;
        r.rest.extend_from_slice(&b[..n]);
    }
    Ok(Ok(()))
}

/// Header `Host` menunjuk ke mesin ini. Menangkal DNS rebinding.
pub fn loopback_host(h: &str) -> bool {
    let name = h.rsplit_once(':').filter(|(_, p)| p.bytes().all(|c| c.is_ascii_digit())).map_or(h, |x| x.0);
    name == "localhost" || name.trim_matches(['[', ']']).parse::<std::net::IpAddr>().is_ok_and(|i| i.is_loopback())
}
/// Bandingkan tanpa berhenti di perbedaan pertama.
pub fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |x, (a, b)| x | (a ^ b)) == 0
}

/// Berkas baru dengan izin 0600 sejak dibuat, lalu dipindahkan ke tempatnya.
pub fn write_private(path: &Path, text: &str) -> io::Result<()> {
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
