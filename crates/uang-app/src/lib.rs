//! Aplikasi desktop: halaman lokal di atas node milik pengguna.
//!
//! Halaman hanya dilayani di loopback dan setiap panggilannya butuh token acak. Seed dibuka
//! dari berkas terenkripsi hanya selama satu tanda tangan, lalu dihapus dari memori.

pub mod mining;
pub mod server;
pub mod wallet;

pub use server::App;
