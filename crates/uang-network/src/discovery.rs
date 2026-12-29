//! Buku alamat tahan-eclipse, mengikuti rancangan tabel "baru" dan "teruji" Bitcoin Core.
//!
//! Posisi alamat ditentukan hash ber-kunci rahasia dari kelompok jaringan (/16 IPv4, /32 IPv6).
//! Satu sumber hanya dapat mengisi sebagian kecil tabel, sebanyak apa pun alamat yang ia kirim.

use crate::protocol::PeerAddr;
use std::collections::HashMap;
use std::io::Write;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use uang_core::encoding::{put_count, DecodeError, Reader};
use uang_crypto::tagged_hash;

const NEW_BUCKETS: u64 = 256;
const TRIED_BUCKETS: u64 = 64;
const SLOTS: u64 = 64;
/// Keranjang "baru" yang dapat dicapai satu kelompok sumber.
const NEW_PER_SOURCE: u64 = 32;
/// Keranjang "teruji" yang dapat dicapai satu kelompok alamat.
const TRIED_PER_GROUP: u64 = 8;
const DAY: u64 = 86_400;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Slot {
    tried: bool,
    bucket: u64,
    pos: u64,
}

#[derive(Debug, Clone, Copy)]
struct Entry {
    last_seen: u64,
    last_try: u64,
    last_success: u64,
    failures: u32,
    source: IpAddr,
    slot: Slot,
}

pub struct AddressBook {
    key: [u8; 32],
    entries: HashMap<SocketAddr, Entry>,
    table: HashMap<Slot, SocketAddr>,
    /// Izinkan alamat LAN dan loopback (devnet privat).
    allow_private: bool,
}

/// Kelompok jaringan sebuah alamat. Alamat lokal dianggap masing-masing berdiri sendiri,
/// karena semuanya berada di bawah satu operator.
pub fn group(a: &SocketAddr) -> Vec<u8> {
    if !is_public(&a.ip()) {
        return [&[0], a.ip().to_string().as_bytes(), &a.port().to_le_bytes()].concat();
    }
    ip_group(&a.ip())
}
/// Kelompok tanpa memandang port; dipakai untuk sumber dan sambungan masuk.
pub fn ip_group(ip: &IpAddr) -> Vec<u8> {
    match ip.to_canonical() {
        IpAddr::V4(v) => [&[4], &v.octets()[..2]].concat(),
        IpAddr::V6(v) => [&[6], &v.octets()[..4]].concat(),
    }
}
pub fn is_public(ip: &IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v) => {
            let o = v.octets();
            !(v.is_private() || v.is_loopback() || v.is_link_local() || v.is_documentation()
                || o[0] == 0 || o[0] >= 224 || (o[0] == 100 && o[1] & 0xc0 == 64) || (o[0] == 198 && o[1] & 0xfe == 18))
        }
        // Hanya 2000::/3, tanpa rentang dokumentasi.
        IpAddr::V6(v) => v.segments()[0] & 0xe000 == 0x2000 && !(v.segments()[0] == 0x2001 && v.segments()[1] == 0xdb8),
    }
}

pub fn random_u64() -> u64 {
    let mut b = [0u8; 8];
    getrandom::getrandom(&mut b).expect("sumber entropi sistem operasi");
    u64::from_le_bytes(b)
}

impl AddressBook {
    pub fn new(allow_private: bool) -> Self {
        let mut key = [0u8; 32];
        getrandom::getrandom(&mut key).expect("sumber entropi sistem operasi");
        Self { key, entries: HashMap::new(), table: HashMap::new(), allow_private }
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    pub fn tried_len(&self) -> usize {
        self.entries.values().filter(|e| e.slot.tried).count()
    }
    fn h(&self, parts: &[&[u8]]) -> u64 {
        // Beri panjang pada tiap bagian agar tidak ambigu.
        let mut v = self.key.to_vec();
        for p in parts {
            v.extend_from_slice(&(p.len() as u32).to_le_bytes());
            v.extend_from_slice(p);
        }
        u64::from_le_bytes(tagged_hash("UANG/addrbook/v1", &[&v]).0[..8].try_into().expect("8 byte"))
    }
    fn slot(&self, a: &SocketAddr, source: &IpAddr, tried: bool) -> Slot {
        let (g, full) = (group(a), a.to_string());
        let bucket = if tried {
            let x = self.h(&[b"t1", full.as_bytes()]) % TRIED_PER_GROUP;
            self.h(&[b"t2", &g, &x.to_le_bytes()]) % TRIED_BUCKETS
        } else {
            let sg = ip_group(source);
            let x = self.h(&[b"n1", &g, &sg]) % NEW_PER_SOURCE;
            self.h(&[b"n2", &sg, &x.to_le_bytes()]) % NEW_BUCKETS
        };
        let pos = self.h(&[b"p", &[u8::from(tried)], &bucket.to_le_bytes(), full.as_bytes()]) % SLOTS;
        Slot { tried, bucket, pos }
    }
    fn acceptable(&self, a: &SocketAddr) -> bool {
        let ip = a.ip();
        a.port() != 0 && !ip.is_unspecified() && !ip.is_multicast() && (self.allow_private || is_public(&ip))
    }
    /// Alamat yang boleh digusur: terlalu tua, atau berulang kali gagal.
    fn is_stale(e: &Entry, now: u64) -> bool {
        now.saturating_sub(e.last_seen) > 30 * DAY
            || (e.last_success == 0 && e.failures >= 3)
            || (e.failures >= 10 && now.saturating_sub(e.last_success) > 7 * DAY)
    }

    /// Catat alamat dari `source`. Mengembalikan `true` bila alamat ini baru dan tersimpan.
    pub fn add(&mut self, a: PeerAddr, source: IpAddr, now: u64) -> bool {
        if !self.acceptable(&a.addr) {
            return false;
        }
        let last_seen = a.last_seen.min(now);
        if let Some(e) = self.entries.get_mut(&a.addr) {
            e.last_seen = e.last_seen.max(last_seen);
            return false;
        }
        let slot = self.slot(&a.addr, &source, false);
        if let Some(old) = self.table.get(&slot).copied() {
            if !Self::is_stale(&self.entries[&old], now) {
                return false;
            }
            self.remove(&old);
        }
        let e = Entry { last_seen, last_try: 0, last_success: 0, failures: 0, source, slot };
        self.entries.insert(a.addr, e);
        self.table.insert(slot, a.addr);
        true
    }
    pub fn remove(&mut self, a: &SocketAddr) {
        if let Some(e) = self.entries.remove(a) {
            self.table.remove(&e.slot);
        }
    }
    pub fn failed(&mut self, a: &SocketAddr, now: u64) {
        if let Some(e) = self.entries.get_mut(a) {
            e.last_try = now;
            e.failures += 1;
        }
    }
    /// Jabat tangan keluar berhasil: pindahkan ke tabel "teruji".
    /// Penghuni lama yang masih sehat tidak digusur (uji-sebelum-gusur).
    pub fn succeeded(&mut self, a: &SocketAddr, now: u64) {
        let Some(mut e) = self.entries.get(a).copied() else { return };
        (e.last_seen, e.last_try, e.last_success, e.failures) = (now, now, now, 0);
        if !e.slot.tried {
            let slot = self.slot(a, &e.source, true);
            let free = match self.table.get(&slot).copied() {
                None => true,
                Some(old) if self.entries[&old].failures >= 3 => {
                    self.remove(&old);
                    true
                }
                Some(_) => false,
            };
            if free {
                self.table.remove(&e.slot);
                e.slot = slot;
                self.table.insert(slot, *a);
            }
        }
        self.entries.insert(*a, e);
    }

    /// Pilih alamat untuk dicoba. Tabel "baru" dan "teruji" mendapat peluang sama, dan keranjang
    /// dipilih acak merata, sehingga penyerang yang menumpuk alamat tidak menaikkan peluangnya.
    pub fn select(&self, only_new: bool, now: u64, skip: impl Fn(&SocketAddr) -> bool) -> Option<SocketAddr> {
        for _ in 0..40 {
            let want_tried = !only_new && random_u64() & 1 == 0;
            let mut buckets: Vec<u64> =
                self.table.keys().filter(|s| s.tried == want_tried).map(|s| s.bucket).collect();
            buckets.sort_unstable();
            buckets.dedup();
            if buckets.is_empty() {
                continue;
            }
            let b = buckets[(random_u64() % buckets.len() as u64) as usize];
            let c: Vec<_> = self.table.iter().filter(|(s, _)| s.tried == want_tried && s.bucket == b).map(|(_, a)| *a).collect();
            let a = c[(random_u64() % c.len() as u64) as usize];
            let e = &self.entries[&a];
            // Jeda percobaan ulang bertambah: 10 detik, 20, 40, ... sampai sekitar 3 jam.
            let wait = if e.failures == 0 { 0 } else { 10u64 << (e.failures - 1).min(10) };
            if now >= e.last_try.saturating_add(wait) && !skip(&a) {
                return Some(a);
            }
        }
        None
    }
    /// Contoh acak untuk menjawab `GetAddr`: paling banyak seperempat isi buku, agar peta
    /// lengkap jaringan tidak mudah disedot.
    pub fn sample(&self, max: usize, now: u64) -> Vec<PeerAddr> {
        let mut v: Vec<_> = self.entries.iter().filter(|(_, e)| !Self::is_stale(e, now)).collect();
        let n = v.len().div_ceil(4).max(v.len().min(8)).min(max);
        for i in 0..n {
            let j = i + (random_u64() % (v.len() - i) as u64) as usize;
            v.swap(i, j);
        }
        v[..n].iter().map(|(a, e)| PeerAddr { addr: **a, last_seen: e.last_seen }).collect()
    }

    /// Simpan secara atomik. `anchors` adalah peer keluar yang disambung ulang lebih dulu.
    pub fn save(&self, path: &Path, anchors: &[SocketAddr]) -> std::io::Result<()> {
        let mut o = self.key.to_vec();
        put_count(&mut o, self.entries.len());
        for (a, e) in &self.entries {
            put_addr(&mut o, a);
            put_addr(&mut o, &SocketAddr::new(e.source, 0));
            for x in [e.last_seen, e.last_try, e.last_success, u64::from(e.failures), u64::from(e.slot.tried)] {
                o.extend_from_slice(&x.to_le_bytes());
            }
        }
        put_count(&mut o, anchors.len());
        anchors.iter().for_each(|a| put_addr(&mut o, a));
        let sum = tagged_hash("UANG/addrbook-file/v1", &[&o]);
        let tmp = path.with_extension("tmp");
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&sum.0)?;
        f.write_all(&o)?;
        f.sync_all()?;
        std::fs::rename(tmp, path)
    }
    /// Muat buku dan jangkar. Berkas hilang atau rusak menghasilkan buku kosong; isinya hanya petunjuk.
    pub fn load(path: &Path, allow_private: bool) -> (Self, Vec<SocketAddr>) {
        std::fs::read(path)
            .ok()
            .and_then(|raw| Self::parse(&raw, allow_private).ok())
            .unwrap_or_else(|| (Self::new(allow_private), vec![]))
    }
    fn parse(raw: &[u8], allow_private: bool) -> Result<(Self, Vec<SocketAddr>), DecodeError> {
        let mut r = Reader::new(raw);
        let sum = r.hash()?;
        if sum != tagged_hash("UANG/addrbook-file/v1", &[&raw[32..]]) {
            return Err(DecodeError::TrailingBytes);
        }
        let mut b = Self { key: r.array()?, entries: HashMap::new(), table: HashMap::new(), allow_private };
        for _ in 0..r.count(76)? {
            let (a, source) = (get_addr(&mut r)?, get_addr(&mut r)?.ip());
            let (last_seen, last_try, last_success) = (r.u64()?, r.u64()?, r.u64()?);
            let (failures, tried) = (r.u64()? as u32, r.u64()? == 1);
            let slot = b.slot(&a, &source, tried);
            if b.acceptable(&a) && !b.table.contains_key(&slot) && !b.entries.contains_key(&a) {
                b.entries.insert(a, Entry { last_seen, last_try, last_success, failures, source, slot });
                b.table.insert(slot, a);
            }
        }
        let anchors = (0..r.count(18)?).map(|_| get_addr(&mut r)).collect::<Result<_, _>>()?;
        Ok((b, anchors))
    }
}

fn put_addr(o: &mut Vec<u8>, a: &SocketAddr) {
    let ip = match a.ip() {
        IpAddr::V4(v) => v.to_ipv6_mapped(),
        IpAddr::V6(v) => v,
    };
    o.extend_from_slice(&ip.octets());
    o.extend_from_slice(&a.port().to_le_bytes());
}
fn get_addr(r: &mut Reader<'_>) -> Result<SocketAddr, DecodeError> {
    let ip = std::net::Ipv6Addr::from(r.array::<16>()?).to_canonical();
    Ok(SocketAddr::new(ip, r.u16()?))
}

/// Bagian dari [`AddressBook`] yang perlu diketahui tes serangan.
impl AddressBook {
    /// Berapa bagian tabel "baru" yang terisi (0 sampai 1).
    pub fn new_table_fill(&self) -> f64 {
        self.table.keys().filter(|s| !s.tried).count() as f64 / (NEW_BUCKETS * SLOTS) as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pa(s: &str) -> PeerAddr {
        PeerAddr { addr: s.parse().unwrap(), last_seen: 1000 }
    }

    #[test]
    fn alamat_tidak_publik_ditolak() {
        let mut b = AddressBook::new(false);
        let src = "8.8.8.8".parse().unwrap();
        for s in ["10.0.0.1:1", "127.0.0.1:1", "192.168.1.1:1", "100.64.0.1:1", "0.0.0.0:1", "224.0.0.1:1",
                  "8.8.4.4:0", "[::1]:1", "[fe80::1]:1", "[fc00::1]:1", "[2001:db8::1]:1", "[::ffff:10.0.0.1]:1"] {
            assert!(!b.add(pa(s), src, 1000), "{s}");
        }
        assert!(b.add(pa("8.8.4.4:9"), src, 1000));
        assert!(b.add(pa("[2400:cb00::1]:9"), src, 1000));
        assert!(AddressBook::new(true).add(pa("10.0.0.1:1"), src, 1000));
    }

    /// Eclipse: satu sumber mengirim 100.000 alamat dari 256 kelompok.
    #[test]
    fn satu_sumber_tidak_bisa_menguasai_tabel() {
        let mut b = AddressBook::new(false);
        let honest: Vec<_> = (0..200u32).map(|i| pa(&format!("{}.{}.1.1:7", 20 + i % 50, i))).collect();
        for h in &honest {
            b.add(*h, h.addr.ip(), 1000);
        }
        let before = honest.iter().filter(|h| b.entries.contains_key(&h.addr)).count();
        let evil = "66.66.6.6".parse().unwrap();
        for i in 0..100_000u32 {
            let [_, x, y, z] = i.to_be_bytes();
            b.add(PeerAddr { addr: SocketAddr::from(([99, z, y, x], 7)), last_seen: 1000 }, evil, 1000);
        }
        let after = honest.iter().filter(|h| b.entries.contains_key(&h.addr)).count();
        assert_eq!(before, after, "alamat jujur yang sehat tidak tergusur");
        assert!(b.new_table_fill() <= 0.14, "{}", b.new_table_fill()); // 32 dari 256 keranjang
        // Pilihan acak masih sering jatuh ke alamat jujur.
        let hits = (0..2000).filter(|_| b.select(true, 2000, |_| false).is_some_and(|a| a.ip().to_string().split('.').next() != Some("99"))).count();
        assert!(hits > 1200, "{hits}");
    }

    #[test]
    fn teruji_simpan_muat_dan_jeda() {
        let mut b = AddressBook::new(false);
        let (a, src) = (pa("8.8.4.4:9"), "9.9.9.9".parse().unwrap());
        b.add(a, src, 1000);
        b.failed(&a.addr, 1000);
        assert_eq!(b.select(true, 1005, |_| false), None);
        assert_eq!(b.select(true, 1010, |_| false), Some(a.addr));
        b.succeeded(&a.addr, 1010);
        assert_eq!((b.tried_len(), b.len()), (1, 1));
        assert_eq!(b.select(true, 2000, |_| false), None);
        let p = std::env::temp_dir().join(format!("uang-book-{}", std::process::id()));
        b.save(&p, &[a.addr]).unwrap();
        let (c, anchors) = AddressBook::load(&p, false);
        assert_eq!((c.len(), c.tried_len(), anchors), (1, 1, vec![a.addr]));
        let mut raw = std::fs::read(&p).unwrap();
        raw[50] ^= 1;
        std::fs::write(&p, raw).unwrap();
        assert!(AddressBook::load(&p, false).0.is_empty());
        std::fs::remove_file(p).unwrap();
    }
}
