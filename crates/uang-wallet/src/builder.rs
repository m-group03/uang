//! Pemilihan koin dan transaksi belum bertanda tangan untuk perangkat offline.

use crate::{ledger::OwnedCoin, KeyPath, WalletError};
use uang_core::encoding::{put_count, Reader};
use uang_core::transaction::TX_VERSION;
use uang_core::{amount::checked_sum, Decode, DecodeError, Encode, Hash256, Lock, Transaction, TxIn, TxOut, Witness};
use uang_crypto::SigAlg;

/// Sama dengan batas mempool; transaksi lebih besar tidak akan disebarkan node.
pub const MAX_TX_SIZE: usize = 100_000;
/// Tarif minimum node, dalam sen per byte.
pub const MIN_FEE_RATE: u64 = 10;
/// Tarif tertinggi yang mau ditandatangani; melindungi dari salah ketik dan perangkat online yang jahat.
pub const MAX_FEE_RATE: u64 = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Amount {
    Exact(u64),
    /// Seluruh koin yang muat dalam satu transaksi, dikurangi biaya.
    All,
}

/// Semua yang perlu diketahui penanda tangan, tanpa rahasia.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unsigned {
    pub chain_id: Hash256,
    pub tx: Transaction,
    pub spent: Vec<(TxOut, KeyPath)>,
    /// Output kembalian dan kuncinya.
    pub change: Option<(u32, KeyPath)>,
}

fn dummy_witness(alg: SigAlg) -> Witness {
    Witness { alg, public_key: vec![0; alg.public_key_len()], signature: vec![0; alg.signature_len()] }
}

/// Susun transaksi. Koin terbesar dipakai lebih dulu: tanda tangan post-quantum besar,
/// sehingga input sesedikit mungkin adalah penghematan terbesar.
pub fn build(
    chain_id: Hash256,
    coins: &[OwnedCoin],
    to: Lock,
    amount: Amount,
    change: (KeyPath, Lock),
    rate: u64,
) -> Result<Unsigned, WalletError> {
    if amount == Amount::Exact(0) {
        return Err(WalletError::BadAmount);
    }
    // Dijepit agar perkalian tidak meluap; tarif di atas batas tetap ditolak oleh `check`.
    let rate = rate.clamp(MIN_FEE_RATE, MAX_FEE_RATE * 10);
    let mut coins = coins.to_vec();
    coins.sort_by_key(|c| (std::cmp::Reverse(c.output.value), c.outpoint));
    let total = checked_sum(coins.iter().map(|c| c.output.value)).ok_or(WalletError::BadAmount)?;
    // Ukuran dan biaya dihitung dari enkode sebenarnya dengan tanda tangan kosong berukuran sama.
    let assemble = |n: usize, outputs: usize| {
        let used = &coins[..n];
        let tx = Transaction {
            version: TX_VERSION,
            inputs: used.iter().map(|c| TxIn { prev: c.outpoint }).collect(),
            outputs: vec![TxOut { value: 0, lock: to }; outputs],
            lock_height: 0,
            extra: vec![],
            witnesses: used.iter().map(|c| dummy_witness(c.path.alg)).collect(),
        };
        let size = tx.encode().len();
        (tx, size, size as u64 * rate)
    };
    let sum = |n: usize| coins[..n].iter().map(|c| c.output.value).sum::<u64>();
    let most = (1..=coins.len()).take_while(|n| assemble(*n, 2).1 <= MAX_TX_SIZE).last().unwrap_or(0);

    let (n, pay, with_change) = match amount {
        Amount::All => {
            // Koin yang lebih murah daripada biaya membelanjakannya tidak diikutkan.
            let mut n = most;
            while n > 1 && coins[n - 1].output.value <= assemble(n, 1).2 - assemble(n - 1, 1).2 {
                n -= 1;
            }
            let fee = if n == 0 { 0 } else { assemble(n, 1).2 };
            let pay = sum(n).checked_sub(fee).filter(|v| *v > 0);
            (n, pay.ok_or(WalletError::InsufficientFunds { available: total, needed: fee + 1 })?, false)
        }
        Amount::Exact(v) => {
            let enough = |n: &usize| sum(*n) >= v.saturating_add(assemble(*n, 1).2);
            let Some(n) = (1..=most).find(enough) else {
                let needed = v.saturating_add(assemble(most.max(1).min(coins.len()), 1).2);
                return Err(if most < coins.len() && total >= needed {
                    WalletError::TooManyInputs { max_value: sum(most).saturating_sub(assemble(most, 1).2) }
                } else {
                    WalletError::InsufficientFunds { available: total, needed }
                });
            };
            // Kembalian yang lebih kecil dari biaya membelanjakannya dijadikan biaya.
            let left = sum(n) - v;
            let spend_cost = (dummy_witness(change.0.alg).encode().len() + 36) as u64 * rate;
            (n, v, left > assemble(n, 2).2 + spend_cost)
        }
    };
    let (mut tx, _, fee) = assemble(n, if with_change { 2 } else { 1 });
    tx.witnesses.clear();
    tx.outputs[0].value = pay;
    if with_change {
        tx.outputs[1] = TxOut { value: sum(n) - pay - fee, lock: change.1 };
        // Urutan menurut hash alamat, supaya letak kembalian tidak bisa ditebak dari posisinya.
        tx.outputs.sort_by_key(|o| o.lock.hash);
    }
    let at = tx.outputs.iter().position(|o| with_change && o.lock == change.1);
    let u = Unsigned {
        chain_id,
        spent: coins[..n].iter().map(|c| (c.output, c.path)).collect(),
        change: at.map(|i| (i as u32, change.0)),
        tx,
    };
    u.check()?;
    Ok(u)
}

impl Unsigned {
    pub fn fee(&self) -> Result<u64, WalletError> {
        let i = checked_sum(self.spent.iter().map(|(o, _)| o.value)).ok_or(WalletError::BadAmount)?;
        let o = checked_sum(self.tx.outputs.iter().map(|o| o.value)).ok_or(WalletError::BadAmount)?;
        i.checked_sub(o).ok_or(WalletError::BadAmount)
    }
    pub fn size(&self) -> usize {
        self.tx.encode().len() + self.spent.iter().map(|(_, p)| dummy_witness(p.alg).encode().len()).sum::<usize>()
    }
    /// Pembayaran keluar, tanpa kembalian.
    pub fn payments(&self) -> impl Iterator<Item = &TxOut> {
        let change = self.change.map(|(i, _)| i as usize);
        self.tx.outputs.iter().enumerate().filter(move |(i, _)| Some(*i) != change).map(|(_, o)| o)
    }
    /// Pemeriksaan yang tidak butuh kunci.
    pub fn check(&self) -> Result<(), WalletError> {
        let t = &self.tx;
        if t.inputs.is_empty() || t.outputs.is_empty() || t.inputs.len() != self.spent.len() || !t.witnesses.is_empty() || !t.extra.is_empty() {
            return Err(WalletError::BadFile("susunan transaksi"));
        }
        if self.change.is_some_and(|(i, _)| i as usize >= t.outputs.len()) {
            return Err(WalletError::BadFile("letak kembalian"));
        }
        let (fee, limit) = (self.fee()?, self.size() as u64 * MAX_FEE_RATE);
        if fee > limit {
            return Err(WalletError::FeeTooHigh { fee, limit });
        }
        Ok(())
    }
}

fn put_path(o: &mut Vec<u8>, p: &KeyPath) {
    o.push(p.alg.id());
    o.extend_from_slice(&p.account.to_le_bytes());
    o.extend_from_slice(&p.index.to_le_bytes());
}
fn get_path(r: &mut Reader<'_>) -> Result<KeyPath, DecodeError> {
    let id = r.u8()?;
    Ok(KeyPath { alg: SigAlg::from_id(id).ok_or(DecodeError::UnknownAlgorithm(id))?, account: r.u32()?, index: r.u32()? })
}
impl Encode for Unsigned {
    fn encode_to(&self, o: &mut Vec<u8>) {
        o.extend_from_slice(&self.chain_id.0);
        self.tx.encode_to(o);
        put_count(o, self.spent.len());
        for (t, p) in &self.spent {
            t.encode_to(o);
            put_path(o, p);
        }
        match &self.change {
            None => o.push(0),
            Some((i, p)) => {
                o.push(1);
                o.extend_from_slice(&i.to_le_bytes());
                put_path(o, p);
            }
        }
    }
}
impl Decode for Unsigned {
    fn decode_from(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let (chain_id, tx) = (r.hash()?, Transaction::decode_from(r)?);
        let n = r.count(50)?;
        let spent = (0..n).map(|_| Ok((TxOut::decode_from(r)?, get_path(r)?))).collect::<Result<_, DecodeError>>()?;
        let change = match r.u8()? {
            0 => None,
            1 => Some((r.u32()?, get_path(r)?)),
            x => return Err(DecodeError::UnknownTag(x)),
        };
        Ok(Self { chain_id, tx, spent, change })
    }
}
