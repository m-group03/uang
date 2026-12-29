//! Kanal TCP terenkripsi: ML-KEM-768 + X25519, lalu ChaCha20-Poly1305.
//!
//! Tujuannya mencegah penyadapan pasif dan pengubahan pesan di tengah sesi. Identitas node
//! TIDAK diautentikasi, jadi penyerang aktif di jalur jaringan masih bisa menjadi perantara.
//! Itu dapat diterima karena setiap blok dan transaksi diverifikasi sendiri oleh penerima.

use chacha20poly1305::aead::{AeadInPlace, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};
use uang_core::Hash256;
use uang_crypto::kem::{self, ANSWER_LEN, OFFER_LEN};

const MAGIC: &[u8; 8] = b"UANGP2P1";
const TAG: usize = 16;
/// Pesan terbesar: satu blok 2 MB ditambah kelonggaran.
pub const MAX_FRAME: usize = 2_100_000;
/// Jeda pemeriksaan tanda berhenti selama menunggu data.
const POLL: Duration = Duration::from_millis(200);

fn bad(m: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, m)
}

/// Baca persis `buf.len()` byte sebelum `deadline`, sambil memperhatikan `stop`.
fn read_full(s: &mut TcpStream, buf: &mut [u8], deadline: Instant, stop: &AtomicBool) -> io::Result<()> {
    let mut n = 0;
    while n < buf.len() {
        if stop.load(Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if Instant::now() >= deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        match s.read(&mut buf[n..]) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(k) => n += k,
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

struct Cipher {
    aead: ChaCha20Poly1305,
    counter: u64,
}
impl Cipher {
    fn new(key: &[u8; 32]) -> Self {
        Self { aead: ChaCha20Poly1305::new(Key::from_slice(key)), counter: 0 }
    }
    /// Nonce berupa penghitung; setiap arah punya kunci sendiri, jadi tidak pernah berulang.
    fn nonce(&mut self) -> io::Result<Nonce> {
        let mut n = [0u8; 12];
        n[4..].copy_from_slice(&self.counter.to_le_bytes());
        self.counter = self.counter.checked_add(1).ok_or_else(|| bad("penghitung nonce habis"))?;
        Ok(n.into())
    }
}

pub struct SecureReader {
    stream: TcpStream,
    cipher: Cipher,
}
pub struct SecureWriter {
    stream: TcpStream,
    cipher: Cipher,
}

/// Lakukan jabat tangan. Jaringan lain (genesis berbeda) langsung ditolak.
pub fn handshake(
    mut s: TcpStream,
    initiator: bool,
    genesis: &Hash256,
    timeout: Duration,
    stop: &AtomicBool,
) -> io::Result<(SecureReader, SecureWriter)> {
    let deadline = Instant::now() + timeout;
    s.set_nodelay(true)?;
    s.set_read_timeout(Some(POLL))?;
    s.set_write_timeout(Some(timeout))?;
    let hello = [MAGIC.as_slice(), &genesis.0[..8]].concat();
    let fail = |_| bad("pertukaran kunci gagal");
    let keys = if initiator {
        let offer = kem::Offer::new().map_err(fail)?;
        s.write_all(&[hello.as_slice(), &offer.message].concat())?;
        let mut a = [0u8; ANSWER_LEN];
        read_full(&mut s, &mut a, deadline, stop)?;
        offer.finish(&a, &genesis.0).map_err(fail)?
    } else {
        // Periksa jaringan dulu, sebelum pekerjaan kriptografi apa pun.
        let mut h = [0u8; 16];
        read_full(&mut s, &mut h, deadline, stop)?;
        if h[..] != hello[..] {
            return Err(bad("jaringan atau versi berbeda"));
        }
        let mut o = [0u8; OFFER_LEN];
        read_full(&mut s, &mut o, deadline, stop)?;
        let (msg, keys) = kem::answer(&o, &genesis.0).map_err(fail)?;
        s.write_all(&msg)?;
        keys
    };
    let (mine, theirs) = if initiator { (&keys.initiator, &keys.responder) } else { (&keys.responder, &keys.initiator) };
    let r = SecureReader { stream: s.try_clone()?, cipher: Cipher::new(theirs) };
    s.set_write_timeout(Some(Duration::from_secs(30)))?;
    Ok((r, SecureWriter { stream: s, cipher: Cipher::new(mine) }))
}

impl SecureReader {
    /// Baca satu pesan. `idle` = lama maksimum menunggu pesan mulai;
    /// `body` = lama maksimum sampai pesan lengkap (menutup serangan slowloris).
    pub fn read(&mut self, idle: Duration, body: Duration, stop: &AtomicBool) -> io::Result<Vec<u8>> {
        let mut len = [0u8; 4];
        read_full(&mut self.stream, &mut len[..1], Instant::now() + idle, stop)?;
        let deadline = Instant::now() + body;
        read_full(&mut self.stream, &mut len[1..], deadline, stop)?;
        let n = u32::from_le_bytes(len) as usize;
        if !(TAG + 1..=MAX_FRAME + TAG).contains(&n) {
            return Err(bad("ukuran pesan di luar batas"));
        }
        // Memori dialokasikan sejalan dengan data yang benar-benar datang.
        let mut buf = Vec::new();
        while buf.len() < n {
            let at = buf.len();
            buf.resize(n.min(at + 64 * 1024), 0);
            read_full(&mut self.stream, &mut buf[at..], deadline, stop)?;
        }
        let tag = buf.split_off(n - TAG);
        let nonce = self.cipher.nonce()?;
        self.cipher
            .aead
            .decrypt_in_place_detached(&nonce, &len, &mut buf, tag.as_slice().into())
            .map_err(|_| bad("autentikasi pesan gagal"))?;
        Ok(buf)
    }
}

impl SecureWriter {
    pub fn write(&mut self, msg: &[u8]) -> io::Result<()> {
        if msg.is_empty() || msg.len() > MAX_FRAME {
            return Err(bad("ukuran pesan di luar batas"));
        }
        let len = ((msg.len() + TAG) as u32).to_le_bytes();
        let mut buf = Vec::with_capacity(msg.len() + 4 + TAG);
        buf.extend_from_slice(&len);
        buf.extend_from_slice(msg);
        let nonce = self.cipher.nonce()?;
        let tag = self
            .cipher
            .aead
            .encrypt_in_place_detached(&nonce, &len, &mut buf[4..])
            .map_err(|_| bad("enkripsi gagal"))?;
        buf.extend_from_slice(&tag);
        self.stream.write_all(&buf)
    }
    pub fn stream(&self) -> &TcpStream {
        &self.stream
    }
}
