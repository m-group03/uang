//! Bilangan 256-bit tak bertanda seperlunya: target PoW dan akumulasi kerja.

/// Limb little-endian.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct U256(pub [u64; 4]);

impl PartialOrd for U256 {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for U256 {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        self.0.iter().rev().cmp(o.0.iter().rev())
    }
}

impl U256 {
    pub const ZERO: U256 = U256([0; 4]);
    pub const MAX: U256 = U256([u64::MAX; 4]);

    pub fn from_u64(v: u64) -> Self {
        Self([v, 0, 0, 0])
    }
    pub fn from_be_bytes(b: &[u8; 32]) -> Self {
        let mut l = [0u64; 4];
        for (i, c) in b.as_chunks::<8>().0.iter().enumerate() {
            l[3 - i] = u64::from_be_bytes(*c);
        }
        Self(l)
    }
    pub fn bits(&self) -> u32 {
        (0..4).rev().find(|i| self.0[*i] != 0).map_or(0, |i| {
            64 * i as u32 + 64 - self.0[i].leading_zeros()
        })
    }
    pub fn checked_add(self, o: Self) -> Option<Self> {
        let (mut r, mut c) = ([0u64; 4], false);
        for i in 0..4 {
            let (a, c1) = self.0[i].overflowing_add(o.0[i]);
            let (a, c2) = a.overflowing_add(u64::from(c));
            r[i] = a;
            c = c1 | c2;
        }
        (!c).then_some(Self(r))
    }
    fn wrapping_sub(self, o: Self) -> Self {
        let (mut r, mut c) = ([0u64; 4], false);
        for i in 0..4 {
            let (a, c1) = self.0[i].overflowing_sub(o.0[i]);
            let (a, c2) = a.overflowing_sub(u64::from(c));
            r[i] = a;
            c = c1 | c2;
        }
        Self(r)
    }
    pub fn checked_mul_u64(self, m: u64) -> Option<Self> {
        let (mut r, mut c) = ([0u64; 4], 0u128);
        for i in 0..4 {
            let v = u128::from(self.0[i]) * u128::from(m) + c;
            r[i] = v as u64;
            c = v >> 64;
        }
        (c == 0).then_some(Self(r))
    }
    /// Geser kiri; `None` bila ada bit yang hilang.
    pub fn checked_shl(self, n: u32) -> Option<Self> {
        if self == Self::ZERO {
            return Some(self);
        }
        if self.bits().checked_add(n)? > 256 {
            return None;
        }
        let (w, b) = ((n / 64) as usize, n % 64);
        let mut r = [0u64; 4];
        for i in w..4 {
            r[i] = self.0[i - w] << b;
            if b > 0 && i > w {
                r[i] |= self.0[i - w - 1] >> (64 - b);
            }
        }
        Some(Self(r))
    }
    #[allow(clippy::should_implement_trait)]
    pub fn shr(self, n: u32) -> Self {
        if n >= 256 {
            return Self::ZERO;
        }
        let (w, b) = ((n / 64) as usize, n % 64);
        let mut r = [0u64; 4];
        for i in 0..4 - w {
            r[i] = self.0[i + w] >> b;
            if b > 0 && i + w + 1 < 4 {
                r[i] |= self.0[i + w + 1] << (64 - b);
            }
        }
        Self(r)
    }
    /// Pembagian bulat ke bawah. `d` tidak boleh nol.
    #[allow(clippy::should_implement_trait)]
    pub fn div(self, d: Self) -> Self {
        assert!(d != Self::ZERO, "pembagian dengan nol");
        let (mut q, mut rem) = ([0u64; 4], Self::ZERO);
        for i in (0..256usize).rev() {
            let carry = rem.0[3] >> 63 == 1;
            rem = Self([
                rem.0[0] << 1 | (self.0[i / 64] >> (i % 64)) & 1,
                rem.0[1] << 1 | rem.0[0] >> 63,
                rem.0[2] << 1 | rem.0[1] >> 63,
                rem.0[3] << 1 | rem.0[2] >> 63,
            ]);
            if carry || rem >= d {
                rem = rem.wrapping_sub(d);
                q[i / 64] |= 1 << (i % 64);
            }
        }
        Self(q)
    }

    /// Format ringkas: byte teratas = jumlah byte, 23 bit bawah = mantissa.
    /// Hanya bentuk kanonik yang diterima; nol, negatif, dan luapan ditolak.
    pub fn from_compact(bits: u32) -> Option<Self> {
        let (exp, man) = (bits >> 24, bits & 0x00ff_ffff);
        if man == 0 || man > 0x007f_ffff {
            return None;
        }
        let t = if exp <= 3 {
            Self::from_u64(u64::from(man >> (8 * (3 - exp))))
        } else {
            Self::from_u64(u64::from(man)).checked_shl(8 * (exp - 3))?
        };
        (t.to_compact() == bits).then_some(t)
    }
    pub fn to_compact(self) -> u32 {
        let mut size = self.bits().div_ceil(8);
        let mut man = if size <= 3 {
            (self.0[0] << (8 * (3 - size))) as u32
        } else {
            self.shr(8 * (size - 3)).0[0] as u32
        };
        if man & 0x0080_0000 != 0 {
            man >>= 8;
            size += 1;
        }
        man | size << 24
    }
    /// Perkiraan jumlah hash untuk menemukan nilai <= target: floor(2^256 / (target+1)).
    pub fn work_from_target(target: Self) -> Self {
        match target.checked_add(Self::from_u64(1)) {
            None => Self::from_u64(1),
            // floor(2^256/x) = floor((2^256-x)/x) + 1
            Some(x) => Self::ZERO
                .wrapping_sub(x)
                .div(x)
                .checked_add(Self::from_u64(1))
                .unwrap_or(Self::MAX),
        }
    }
    pub fn to_f64(self) -> f64 {
        self.0.iter().rev().fold(0.0, |a, l| a * 18_446_744_073_709_551_616.0 + *l as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compact_kanonik() {
        for b in [0x1d00_ffffu32, 0x1b04_04cb, 0x207f_ffff, 0x1f00_ffff, 0x0300_8000, 0x0101_0000] {
            assert_eq!(U256::from_compact(b).unwrap().to_compact(), b, "{b:x}");
        }
        for b in [0, 0x1d00_0000, 0x1d80_0000, 0x1d00_00ff, 0xff12_3456, 0x2200_ffff + 0x0100_0000] {
            assert!(U256::from_compact(b).is_none(), "{b:x}");
        }
    }
    #[test]
    fn kerja_blok_bitcoin_pertama() {
        // Nilai kerja genesis Bitcoin yang terkenal: 0x100010001.
        let t = U256::from_compact(0x1d00_ffff).unwrap();
        assert_eq!(U256::work_from_target(t), U256::from_u64(0x1_0001_0001));
        assert_eq!(U256::work_from_target(U256::MAX), U256::from_u64(1));
    }
    #[test]
    fn aritmetika() {
        let a = U256([u64::MAX, 5, 0, 9]);
        assert_eq!(a.checked_shl(3).unwrap().shr(3), a);
        assert_eq!(a.checked_mul_u64(7).unwrap().div(U256::from_u64(7)), a);
        assert_eq!(a.div(a), U256::from_u64(1));
        assert!(U256::MAX.checked_add(U256::from_u64(1)).is_none());
        assert!(U256::MAX.checked_mul_u64(2).is_none());
        assert!(a.checked_shl(200).is_none());
    }
}
