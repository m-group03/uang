//! Pembaca HTTP/1.1 kecil, dipakai server RPC dan explorer.

use std::io::{self, Read};
use std::net::TcpStream;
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
