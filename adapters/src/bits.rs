//! Big-endian bit fields, most significant bit first, as AIS and ASTERIX lay them out.
//! Reads past the end return `None`; nothing panics.

#[derive(Debug, Clone)]
pub struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    len: usize,
}

impl<'a> BitReader<'a> {
    /// Read the first `len_bits` bits of `data`.
    pub fn new(data: &'a [u8], len_bits: usize) -> BitReader<'a> {
        BitReader { data, pos: 0, len: len_bits.min(data.len() * 8) }
    }

    pub fn remaining(&self) -> usize {
        self.len - self.pos
    }

    /// Move past `n` bits. `None`, without moving, if fewer remain.
    pub fn skip(&mut self, n: usize) -> Option<()> {
        (self.remaining() >= n).then(|| self.pos += n)
    }

    /// An unsigned field of `n` bits (1 to 64).
    pub fn u(&mut self, n: usize) -> Option<u64> {
        if n == 0 || n > 64 || self.remaining() < n {
            return None;
        }
        let mut v = 0u64;
        for _ in 0..n {
            let bit = (self.data[self.pos / 8] >> (7 - self.pos % 8)) & 1;
            v = (v << 1) | u64::from(bit);
            self.pos += 1;
        }
        Some(v)
    }

    /// A two's-complement signed field of `n` bits (1 to 64).
    pub fn i(&mut self, n: usize) -> Option<i64> {
        let v = self.u(n)?;
        Some(if n < 64 && v >> (n - 1) & 1 == 1 { (v as i64) - (1i64 << n) } else { v as i64 })
    }
}

#[derive(Debug, Clone, Default)]
pub struct BitWriter {
    data: Vec<u8>,
    len: usize,
}

impl BitWriter {
    pub fn new() -> BitWriter {
        BitWriter::default()
    }

    /// Append the low `n` bits of `v`.
    pub fn u(&mut self, v: u64, n: usize) {
        for k in (0..n).rev() {
            if self.len % 8 == 0 {
                self.data.push(0);
            }
            let bit = ((v >> k) & 1) as u8;
            let last = self.data.len() - 1;
            self.data[last] |= bit << (7 - self.len % 8);
            self.len += 1;
        }
    }

    /// Append `v` as an `n`-bit two's-complement field.
    pub fn i(&mut self, v: i64, n: usize) {
        self.u(v as u64, n);
    }

    pub fn len_bits(&self) -> usize {
        self.len
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.data
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_and_unsigned_round_trip() {
        let mut w = BitWriter::new();
        w.u(5, 3);
        w.i(-3, 6);
        w.u(0xabcdef, 24);
        w.i(-1, 64);
        let len = w.len_bits();
        let bytes = w.into_bytes();
        let mut r = BitReader::new(&bytes, len);
        assert_eq!((r.u(3), r.i(6), r.u(24), r.i(64)), (Some(5), Some(-3), Some(0xabcdef), Some(-1)));
        assert_eq!(r.u(1), None);
    }
}
