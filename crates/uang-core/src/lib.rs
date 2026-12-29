//! Struktur data inti UANG. Crate ini tidak berisi kebijakan maupun I/O.

pub mod amount;
pub mod block;
pub mod chain;
pub mod encoding;
pub mod merkle;
pub mod transaction;
pub mod u256;

pub use amount::{format_amount, COIN, MAX_MONEY};
pub use block::{Block, BlockHeader};
pub use encoding::{Decode, DecodeError, Encode};
pub use transaction::{Lock, OutPoint, SighashCache, Transaction, TxIn, TxOut, Witness};
pub use u256::U256;
pub use uang_crypto::Hash256;
