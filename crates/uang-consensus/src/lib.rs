//! Aturan konsensus UANG. Semua fungsi di sini deterministik dan bebas I/O.

pub mod difficulty;
pub mod params;
pub mod pow;
pub mod subsidy;
pub mod validation;

pub use params::{ChainParams, Network};
pub use pow::PowHasher;
pub use validation::{Coin, ConsensusError, UtxoView};
