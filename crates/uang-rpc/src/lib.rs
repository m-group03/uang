//! RPC lokal: JSON-RPC 2.0 lewat HTTP, hanya di loopback dan selalu dengan token.
//! Daftar metode ada di docs/RPC.md.

pub mod api;
pub mod client;
pub mod http;
pub mod server;

pub use client::{CallError, Client};
pub use server::RpcServer;

/// Port bawaan; satu di atas port P2P.
pub const DEFAULT_PORT: u16 = 17651;
/// Berkas di direktori data berisi alamat dan token RPC. Dibuat baru setiap node dijalankan.
pub const COOKIE: &str = "rpc.cookie";
