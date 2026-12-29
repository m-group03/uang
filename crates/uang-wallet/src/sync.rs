//! Pemindaian bertahap lewat RPC node milik pengguna. Node tidak pernah melihat daftar alamat.

use crate::{ledger::Ledger, watch::WatchList};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::Arc;
use uang_core::{Block, Hash256};
use uang_rpc::{client::from_hex, CallError, Client};

/// Jarak antar titik pulih, dan jumlah yang disimpan.
const EVERY: u32 = 100;
const KEEP: usize = 3;

/// Buku besar dan hash blok terakhir yang sudah masuk ke dalamnya.
#[derive(Clone)]
struct Point {
    ledger: Ledger,
    tip: Option<Hash256>,
}
impl Point {
    fn next(&self) -> u32 {
        self.tip.map_or(0, |_| self.ledger.height() + 1)
    }
}

pub struct Scanner {
    at: Point,
    start: Ledger,
    /// Titik pulih bila rantai bereorganisasi, dari yang tertua.
    points: VecDeque<Point>,
}

impl Scanner {
    pub fn new(list: Arc<WatchList>, coinbase_maturity: u32) -> Self {
        let start = Ledger::new(list, coinbase_maturity);
        Self { at: Point { ledger: start.clone(), tip: None }, start, points: VecDeque::new() }
    }
    pub fn tip(&self) -> Option<Hash256> {
        self.at.tip
    }
    /// Jumlah blok yang sudah dibaca.
    pub fn scanned(&self) -> u32 {
        self.at.next()
    }

    /// Kejar ujung rantai. `go` dipanggil setelah setiap kelompok blok; `false` menghentikan
    /// lebih awal, dan pemanggilan berikutnya melanjutkan dari sana.
    pub fn update(&mut self, r: &Client, mut go: impl FnMut(u32) -> bool) -> Result<(), CallError> {
        for _ in 0..20 {
            if self.follow(r, &mut go)? {
                return Ok(());
            }
            // Blok berikutnya tidak menyambung: mundur ke titik pulih terdekat, lalu dari genesis.
            self.at = self.points.pop_back().unwrap_or_else(|| Point { ledger: self.start.clone(), tip: None });
        }
        Err("rantai terus berubah; coba lagi".to_owned().into())
    }

    /// `false` bila rantai node bukan lanjutan dari yang sudah dibaca.
    fn follow(&mut self, r: &Client, go: &mut impl FnMut(u32) -> bool) -> Result<bool, CallError> {
        loop {
            // Blok terakhir ikut diminta lagi, supaya reorganisasi ke rantai yang lebih pendek ketahuan.
            let from = self.at.next().saturating_sub(1);
            let v = r.call("getblocks", json!({ "from": from }))?;
            let blocks = v["blocks"].as_array().ok_or_else(|| "jawaban node tidak sah".to_owned())?;
            let mut blocks = blocks.iter();
            if let Some(tip) = self.at.tip {
                match blocks.next() {
                    Some(b) if from_hex::<Block>(b)?.hash() == tip => {}
                    _ => return Ok(false),
                }
            }
            let before = self.at.next();
            for raw in blocks {
                let b: Block = from_hex(raw)?;
                if b.header.height != self.at.next() || self.at.tip.is_some_and(|t| t != b.header.prev) {
                    return Ok(false);
                }
                if b.header.height > 0 && b.header.height.is_multiple_of(EVERY) {
                    self.points.push_back(self.at.clone());
                    if self.points.len() > KEEP {
                        self.points.pop_front();
                    }
                }
                self.at.ledger.apply_block(&b);
                self.at.tip = Some(b.hash());
            }
            if self.at.tip.is_some_and(|t| v["tip"] == t.to_string()) {
                return Ok(true);
            }
            if self.at.next() == before {
                return Ok(false);
            }
            if !go(self.at.next()) {
                return Ok(true);
            }
        }
    }

    /// Buku besar sampai ujung ditambah isi mempool.
    pub fn view(&self, r: &Client) -> Result<Ledger, CallError> {
        self.view_with(&r.call("getmempool", json!({ "raw": true }))?)
    }
    /// Seperti [`Self::view`], dengan jawaban `getmempool` yang sudah diambil.
    pub fn view_with(&self, mempool: &Value) -> Result<Ledger, CallError> {
        let mut l = self.at.ledger.clone();
        for raw in mempool.as_array().ok_or_else(|| "jawaban node tidak sah".to_owned())? {
            l.apply_pending(&from_hex(raw)?);
        }
        Ok(l)
    }
}
