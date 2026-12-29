//! Satuan nilai. 1 UANG = 100.000.000 sen.

pub const COIN: u64 = 100_000_000;
/// Batas atas mutlak: 21 juta UANG.
pub const MAX_MONEY: u64 = 21_000_000 * COIN;

pub fn format_amount(sen: u64) -> String {
    format!("{}.{:08} UANG", sen / COIN, sen % COIN)
}

/// Baca jumlah seperti `1`, `1.5`, atau `0.00000001`. Tanda, koma, spasi, dan pecahan
/// lebih dari 8 angka ditolak daripada ditebak.
pub fn parse_amount(s: &str) -> Option<u64> {
    let (whole, frac) = s.split_once('.').map_or((s, "0"), |(w, f)| (w, f));
    let digits = |x: &str| !x.is_empty() && x.bytes().all(|c| c.is_ascii_digit());
    if !digits(whole) || !digits(frac) || frac.len() > 8 {
        return None;
    }
    let frac: u64 = format!("{frac:0<8}").parse().ok()?;
    whole.parse::<u64>().ok()?.checked_mul(COIN)?.checked_add(frac).filter(|v| *v <= MAX_MONEY)
}

/// Jumlahkan nilai; `None` bila overflow atau melewati `MAX_MONEY`.
pub fn checked_sum(values: impl IntoIterator<Item = u64>) -> Option<u64> {
    values
        .into_iter()
        .try_fold(0u64, |a, v| a.checked_add(v).filter(|s| *s <= MAX_MONEY))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn jumlah_dibatasi() {
        assert_eq!(checked_sum([1, 2]), Some(3));
        assert_eq!(checked_sum([MAX_MONEY, 1]), None);
        assert_eq!(checked_sum([u64::MAX, 2]), None);
        for (s, v) in [("1", COIN), ("1.5", 150_000_000), ("0.00000001", 1), ("21000000", MAX_MONEY), ("007.10", 710_000_000)] {
            assert_eq!(parse_amount(s), Some(v), "{s}");
        }
        for s in ["", ".", "1.", ".5", "-1", "+1", "1,5", "1e3", " 1", "1.123456789", "21000000.00000001", "99999999999999999999", "1.2.3"] {
            assert_eq!(parse_amount(s), None, "{s}");
        }
        assert_eq!(format_amount(150_000_001), "1.50000001 UANG");
    }
}
