//! Penerbitan koin: 10 UANG per blok, dibagi dua setiap 1.050.000 blok (sekitar 4 tahun).

use crate::ChainParams;

/// Koin baru yang boleh diterbitkan pada `height`. Genesis (0) tidak menerbitkan apa pun.
pub fn block_subsidy(p: &ChainParams, height: u32) -> u64 {
    match height.checked_sub(1) {
        None => 0,
        Some(h) => p.initial_subsidy.checked_shr(h / p.halving_interval).unwrap_or(0),
    }
}

/// Batas atas suplai setelah blok `height`, dihitung dari rumus tanpa membaca rantai.
pub fn max_supply_at(p: &ChainParams, height: u32) -> u64 {
    let (mut left, mut total, mut subsidy) = (height, 0u64, p.initial_subsidy);
    while left > 0 && subsidy > 0 {
        let n = left.min(p.halving_interval);
        total += u64::from(n) * subsidy;
        left -= n;
        subsidy >>= 1;
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;
    use uang_core::{COIN, MAX_MONEY};

    #[test]
    fn suplai_total_tidak_melebihi_21_juta() {
        let p = ChainParams::devnet();
        let total = max_supply_at(&p, u32::MAX);
        println!("suplai akhir persis: {total} sen");
        assert!(total <= MAX_MONEY);
        assert!(MAX_MONEY - total < COIN * 1000);
    }
    #[test]
    fn batas_halving() {
        let p = ChainParams::devnet();
        assert_eq!(block_subsidy(&p, 0), 0);
        assert_eq!(block_subsidy(&p, 1), 10 * COIN);
        assert_eq!(block_subsidy(&p, 1_050_000), 10 * COIN);
        assert_eq!(block_subsidy(&p, 1_050_001), 5 * COIN);
        assert_eq!(block_subsidy(&p, u32::MAX), 0);
    }
    #[test]
    fn rumus_sama_dengan_penjumlahan_per_blok() {
        let mut p = ChainParams::regtest();
        p.halving_interval = 7;
        let mut sum = 0;
        for h in 0..400 {
            sum += block_subsidy(&p, h);
            assert_eq!(sum, max_supply_at(&p, h));
        }
    }
}
