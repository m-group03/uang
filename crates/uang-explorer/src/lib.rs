//! Explorer: halaman web hanya-baca di atas RPC sebuah `uang-node` arsip.
//!
//! Explorer tidak menyimpan data rantai apa pun. Setiap halaman dibaca dari node saat diminta,
//! dan hanya metode RPC pembaca yang pernah dipanggil.

pub mod monitor;
pub mod pages;
pub mod server;

pub use server::Explorer;
