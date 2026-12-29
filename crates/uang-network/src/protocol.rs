//! Pesan P2P. Setiap daftar punya batas keras yang diperiksa sebelum alokasi.

use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use uang_core::encoding::{put_count, Decode, DecodeError, Encode, Reader};
use uang_core::{Block, BlockHeader, Hash256, Transaction};

pub const PROTOCOL_VERSION: u32 = 1;
pub const MAX_HEADERS: usize = 500;
pub const MAX_LOCATOR: usize = 64;
pub const MAX_GET_BLOCKS: usize = 8;
pub const MAX_TXIDS: usize = 1000;
pub const MAX_GET_TX: usize = 100;
pub const MAX_ADDRS: usize = 250;

/// Alamat peer beserta waktu terakhir terlihat (detik Unix).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerAddr {
    pub addr: SocketAddr,
    pub last_seen: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hello {
    pub version: u32,
    /// Angka acak per proses; untuk mendeteksi sambungan ke diri sendiri.
    pub nonce: u64,
    pub height: u32,
    /// Port tempat node ini menerima sambungan; 0 bila tidak menerima.
    pub listen_port: u16,
    pub service: Service,
}

/// Apa yang dilayani node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Service {
    /// Semua blok sejak genesis.
    #[default]
    Full,
    /// Hanya membantu penemuan peer, tidak melayani blok.
    Bootstrap,
    /// Hanya blok terbaru; lihat [`PRUNED_RANGE`].
    Pruned,
}
/// Jarak dari ujung yang masih aman diminta dari node pangkas (ia menyimpan minimal 1440).
pub const PRUNED_RANGE: u32 = 1200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Hello(Hello),
    Ping(u64),
    Pong(u64),
    GetAddr,
    Addr(Vec<PeerAddr>),
    GetHeaders(Vec<Hash256>),
    Headers(Vec<BlockHeader>),
    GetBlocks(Vec<Hash256>),
    Block(Box<Block>),
    NotFound(Hash256),
    AnnounceBlock(BlockHeader),
    AnnounceTx(Vec<Hash256>),
    GetTx(Vec<Hash256>),
    Tx(Box<Transaction>),
}

fn put_hashes(o: &mut Vec<u8>, v: &[Hash256]) {
    put_count(o, v.len());
    v.iter().for_each(|h| o.extend_from_slice(&h.0));
}
fn list<T>(
    r: &mut Reader<'_>,
    size: usize,
    max: usize,
    f: impl Fn(&mut Reader<'_>) -> Result<T, DecodeError>,
) -> Result<Vec<T>, DecodeError> {
    let n = r.count(size)?;
    if n > max {
        return Err(DecodeError::TooMany);
    }
    (0..n).map(|_| f(r)).collect()
}

impl Encode for Message {
    fn encode_to(&self, o: &mut Vec<u8>) {
        match self {
            Self::Hello(h) => {
                o.push(0);
                o.extend_from_slice(&h.version.to_le_bytes());
                o.extend_from_slice(&h.nonce.to_le_bytes());
                o.extend_from_slice(&h.height.to_le_bytes());
                o.extend_from_slice(&h.listen_port.to_le_bytes());
                o.push(match h.service {
                    Service::Full => 0,
                    Service::Bootstrap => 1,
                    Service::Pruned => 2,
                });
            }
            Self::Ping(n) => {
                o.push(1);
                o.extend_from_slice(&n.to_le_bytes());
            }
            Self::Pong(n) => {
                o.push(2);
                o.extend_from_slice(&n.to_le_bytes());
            }
            Self::GetAddr => o.push(3),
            Self::Addr(v) => {
                o.push(4);
                put_count(o, v.len());
                for a in v {
                    let ip = match a.addr.ip() {
                        IpAddr::V4(v4) => v4.to_ipv6_mapped(),
                        IpAddr::V6(v6) => v6,
                    };
                    o.extend_from_slice(&ip.octets());
                    o.extend_from_slice(&a.addr.port().to_le_bytes());
                    o.extend_from_slice(&a.last_seen.to_le_bytes());
                }
            }
            Self::GetHeaders(v) => {
                o.push(5);
                put_hashes(o, v);
            }
            Self::Headers(v) => {
                o.push(6);
                put_count(o, v.len());
                v.iter().for_each(|h| h.encode_to(o));
            }
            Self::GetBlocks(v) => {
                o.push(7);
                put_hashes(o, v);
            }
            Self::Block(b) => {
                o.push(8);
                b.encode_to(o);
            }
            Self::NotFound(h) => {
                o.push(9);
                o.extend_from_slice(&h.0);
            }
            Self::AnnounceBlock(h) => {
                o.push(10);
                h.encode_to(o);
            }
            Self::AnnounceTx(v) => {
                o.push(11);
                put_hashes(o, v);
            }
            Self::GetTx(v) => {
                o.push(12);
                put_hashes(o, v);
            }
            Self::Tx(t) => {
                o.push(13);
                t.encode_to(o);
            }
        }
    }
}

impl Decode for Message {
    fn decode_from(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match r.u8()? {
            0 => Self::Hello(Hello {
                version: r.u32()?,
                nonce: r.u64()?,
                height: r.u32()?,
                listen_port: r.u16()?,
                service: match r.u8()? {
                    0 => Service::Full,
                    1 => Service::Bootstrap,
                    2 => Service::Pruned,
                    x => return Err(DecodeError::UnknownTag(x)),
                },
            }),
            1 => Self::Ping(r.u64()?),
            2 => Self::Pong(r.u64()?),
            3 => Self::GetAddr,
            4 => Self::Addr(list(r, 26, MAX_ADDRS, |r| {
                let ip = Ipv6Addr::from(r.array::<16>()?).to_canonical();
                Ok(PeerAddr { addr: SocketAddr::new(ip, r.u16()?), last_seen: r.u64()? })
            })?),
            5 => Self::GetHeaders(list(r, 32, MAX_LOCATOR, |r| r.hash())?),
            6 => Self::Headers(list(r, 124, MAX_HEADERS, BlockHeader::decode_from)?),
            7 => Self::GetBlocks(list(r, 32, MAX_GET_BLOCKS, |r| r.hash())?),
            8 => Self::Block(Box::new(Block::decode_from(r)?)),
            9 => Self::NotFound(r.hash()?),
            10 => Self::AnnounceBlock(BlockHeader::decode_from(r)?),
            11 => Self::AnnounceTx(list(r, 32, MAX_TXIDS, |r| r.hash())?),
            12 => Self::GetTx(list(r, 32, MAX_GET_TX, |r| r.hash())?),
            13 => Self::Tx(Box::new(Transaction::decode_from(r)?)),
            x => return Err(DecodeError::UnknownTag(x)),
        })
    }
}
