//! Hex minimal, supaya tidak perlu dependensi tambahan.

pub fn encode(bytes: &[u8]) -> String {
    const T: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(T[usize::from(b >> 4)] as char);
        s.push(T[usize::from(b & 15)] as char);
    }
    s
}

pub fn decode(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    if !b.len().is_multiple_of(2) {
        return None;
    }
    let nib = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    b.as_chunks::<2>().0.iter().map(|p| Some((nib(p[0])? << 4) | nib(p[1])?)).collect()
}
