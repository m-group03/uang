//! Satuan nilai. 1 UANG = 100.000.000 sen.

pub const COIN: u64 = 100_000_000;
/// Batas atas mutlak: 21 juta UANG.
pub const MAX_MONEY: u64 = 21_000_000 * COIN;

pub fn format_amount(sen: u64) -> String {
    format!("{}.{:08} UANG", sen / COIN, sen % COIN)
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
        assert_eq!(format_amount(150_000_001), "1.50000001 UANG");
    }
}
