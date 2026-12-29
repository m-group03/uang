//! Penyesuaian difficulty per blok: ASERT (eksponensial) dalam bentuk relatif terhadap induk.
//!
//! target_baru = target_induk * 2^((selisih_waktu - 120) / waktu_paruh)
//!
//! Pendekatan kubik untuk 2^x sama dengan aserti3-2d Bitcoin Cash (galat < 0,013%).
//! Hanya bilangan bulat, sehingga hasilnya sama di semua mesin.

use crate::ChainParams;
use uang_core::{BlockHeader, U256};

/// `bits` wajib untuk anak dari `parent`.
pub fn next_bits(p: &ChainParams, parent: &BlockHeader, grandparent: Option<&BlockHeader>) -> u32 {
    let Some(gp) = grandparent else { return p.genesis.header.bits };
    if p.fixed_difficulty {
        return p.pow_limit_bits;
    }
    let dt = i128::from(parent.timestamp) - i128::from(gp.timestamp);
    let target = U256::from_compact(parent.bits).expect("bits induk sudah divalidasi");
    let limit = U256::from_compact(p.pow_limit_bits).expect("konstanta sah");
    scale_target(target, dt - i128::from(p.block_time), p.asert_half_life, limit).to_compact()
}

/// target * 2^(offset / half_life), dibatasi ke rentang [1, limit].
pub fn scale_target(target: U256, offset: i128, half_life: u64, limit: U256) -> U256 {
    let one = U256::from_u64(1);
    // Pembagian memotong ke arah nol, sama seperti aserti3-2d.
    let exponent = offset * 65536 / i128::from(half_life);
    let shifts = exponent >> 16;
    let f = (exponent & 0xffff) as u128;
    if shifts > 256 {
        return limit;
    }
    if shifts < -256 {
        return one;
    }
    let factor = 65536
        + ((195_766_423_245_049 * f + 971_821_376 * f * f + 5_127 * f * f * f + (1 << 47)) >> 48) as u64;
    let scaled = match target.checked_mul_u64(factor) {
        Some(x) => x.shr(16),
        // Target sangat besar: geser dulu. Kehilangan presisi di bawah 2^-200.
        None => match target.shr(16).checked_mul_u64(factor) {
            Some(x) => x,
            None => return limit,
        },
    };
    let t = if shifts >= 0 {
        scaled.checked_shl(shifts as u32).unwrap_or(limit)
    } else {
        scaled.shr(shifts.unsigned_abs() as u32)
    };
    t.clamp(one, limit)
}

/// Difficulty relatif terhadap target termudah jaringan ini.
pub fn relative_difficulty(p: &ChainParams, bits: u32) -> f64 {
    let f = |b| U256::from_compact(b).map_or(f64::NAN, U256::to_f64);
    f(p.pow_limit_bits) / f(bits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dekat_dengan_eksponensial_sejati() {
        let limit = U256::from_compact(0x207f_ffff).unwrap();
        let t = U256::from_compact(0x1c12_3456).unwrap();
        for offset in (-200_000..200_000).step_by(977) {
            let got = scale_target(t, offset, 28_800, limit).to_f64() / t.to_f64();
            let want = (offset as f64 / 28_800.0).exp2();
            assert!((got / want - 1.0).abs() < 3e-4, "{offset}: {got} vs {want}");
        }
    }
    #[test]
    fn batas_ekstrem() {
        let limit = U256::from_compact(0x2000_ffff).unwrap();
        assert_eq!(scale_target(limit, i128::from(u64::MAX), 28_800, limit), limit);
        assert_eq!(scale_target(limit, -i128::from(u64::MAX), 28_800, limit), U256::from_u64(1));
        assert_eq!(scale_target(limit, 1, 28_800, limit), limit);
        assert!(scale_target(limit, -28_800, 28_800, limit) < limit);
        assert_eq!(scale_target(limit, 0, 28_800, limit), limit);
    }
}
