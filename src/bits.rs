//! Bit reader and writer, most significant bit first, with `ue(v)`, `se(v)` and the
//! `variable_bits` form of the EMDF syntax.

use crate::error::{Error, Res};

/// Most leading zero bits of an `ue(v)` code (values up to 2^33 - 2).
const MAX_UE_ZEROS: u32 = 32;

pub(crate) struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
}

// The carriage modules use the methods the RPU code does not.
#[allow(dead_code)]
impl<'a> BitReader<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    /// `n` bits (0 to 64) as an unsigned value. A short read moves nothing.
    pub(crate) fn read(&mut self, n: u32) -> Res<u64> {
        if n > 64 {
            return Err(Error::FIELD_RANGE);
        }
        if n as usize > self.bits_left() {
            return Err(Error::TRUNCATED);
        }
        let mut v = 0u64;
        let mut left = n;
        while left > 0 {
            let byte = *self.data.get(self.pos / 8).ok_or(Error::TRUNCATED)?;
            // The bits of this byte not read yet, and how many of them this field takes.
            let unread = 8 - (self.pos % 8) as u32;
            let take = left.min(unread);
            let bits = (u32::from(byte) >> (unread - take)) & ((1 << take) - 1);
            v = (v << take) | u64::from(bits);
            self.pos += take as usize;
            left -= take;
        }
        Ok(v)
    }

    pub(crate) fn read_bool(&mut self) -> Res<bool> {
        Ok(self.read(1)? != 0)
    }

    /// Exp-Golomb `ue(v)`.
    pub(crate) fn ue(&mut self) -> Res<u64> {
        let mut zeros = 0u32;
        while !self.read_bool()? {
            zeros += 1;
            if zeros > MAX_UE_ZEROS {
                return Err(Error::FIELD_RANGE);
            }
        }
        Ok((1u64 << zeros) - 1 + self.read(zeros)?)
    }

    /// Exp-Golomb `se(v)`.
    pub(crate) fn se(&mut self) -> Res<i64> {
        let u = self.ue()?;
        let m = u.div_ceil(2) as i64;
        Ok(if (u & 1) == 1 { m } else { -m })
    }

    /// The EMDF `variable_bits(n)`: groups of `n` bits, each followed by a "more" bit.
    pub(crate) fn variable_bits(&mut self, n: u32) -> Res<u64> {
        if n == 0 || n > 32 {
            return Err(Error::FIELD_RANGE);
        }
        let step = 1u64 << n;
        let mut value = 0u64;
        loop {
            let group = self.read(n)?;
            value = value.checked_add(group).ok_or(Error::FIELD_RANGE)?;
            if !self.read_bool()? {
                return Ok(value);
            }
            let shifted = value.checked_mul(step).ok_or(Error::FIELD_RANGE)?;
            value = shifted.checked_add(step).ok_or(Error::FIELD_RANGE)?;
        }
    }

    pub(crate) fn bits_left(&self) -> usize {
        let total = self.data.len().saturating_mul(8);
        total.saturating_sub(self.pos)
    }

    pub(crate) fn byte_aligned(&self) -> bool {
        (self.pos & 7) == 0
    }

    pub(crate) fn position(&self) -> usize {
        self.pos
    }
}

pub(crate) struct BitWriter {
    buf: Vec<u8>,
    bits: usize,
    max_bytes: usize,
}

// The carriage modules use the methods the RPU code does not.
#[allow(dead_code)]
impl BitWriter {
    pub(crate) fn new(max_bytes: usize) -> Self {
        Self {
            buf: Vec::new(),
            bits: 0,
            max_bytes,
        }
    }

    /// Starts the next byte, all zero.
    fn push_byte(&mut self) -> Res<()> {
        if self.buf.len() >= self.max_bytes {
            return Err(Error::LimitExceeded);
        }
        let len = self.buf.len();
        if len == self.buf.capacity() {
            let more = len.max(64).min(self.max_bytes.saturating_sub(len));
            let grown = self.buf.try_reserve_exact(more);
            grown.map_err(|_| Error::LimitExceeded)?;
        }
        self.buf.push(0);
        Ok(())
    }

    /// The low `n` bits (0 to 64) of `v`; a `v` that does not fit in `n` bits is an error.
    pub(crate) fn write(&mut self, n: u32, v: u64) -> Res<()> {
        if n > 64 || (n < 64 && (v >> n) != 0) {
            return Err(Error::FIELD_RANGE);
        }
        let mut left = n;
        while left > 0 {
            if self.byte_aligned() {
                self.push_byte()?;
            }
            // The free bits of the last byte, and how many of them this field takes.
            let free = 8 - (self.bits & 7) as u32;
            let take = left.min(free);
            left -= take;
            let chunk = (v >> left) as u8 & (0xFF >> (8 - take));
            if let Some(last) = self.buf.last_mut() {
                *last |= chunk << (free - take);
            }
            self.bits += take as usize;
        }
        Ok(())
    }

    pub(crate) fn write_bool(&mut self, v: bool) -> Res<()> {
        self.write(1, u64::from(v))
    }

    /// Exp-Golomb `ue(v)`.
    pub(crate) fn ue(&mut self, v: u64) -> Res<()> {
        let x = v.checked_add(1).ok_or(Error::FIELD_RANGE)?;
        let len = 64 - x.leading_zeros();
        if len - 1 > MAX_UE_ZEROS {
            return Err(Error::FIELD_RANGE);
        }
        self.write(len - 1, 0)?;
        self.write(len, x)
    }

    /// Exp-Golomb `se(v)`.
    pub(crate) fn se(&mut self, v: i64) -> Res<()> {
        let abs = v.unsigned_abs();
        let mag = abs.checked_mul(2).ok_or(Error::FIELD_RANGE)?;
        self.ue(if v > 0 { mag - 1 } else { mag })
    }

    /// The EMDF `variable_bits(n)`, the shortest form of `v`.
    pub(crate) fn variable_bits(&mut self, n: u32, v: u64) -> Res<()> {
        if n == 0 || n > 32 {
            return Err(Error::FIELD_RANGE);
        }
        let v = u128::from(v);
        let mut offset = 0u128;
        let mut groups = 1u32;
        while v >= offset + (1u128 << (n * groups)) {
            offset = (offset << n) + (1u128 << n);
            groups += 1;
        }
        let rest = v - offset;
        let mask = (1u128 << n) - 1;
        for i in (0..groups).rev() {
            let group = (rest >> (n * i)) & mask;
            self.write(n, group as u64)?;
            self.write_bool(i != 0)?;
        }
        Ok(())
    }

    /// Zero bits up to the next byte boundary.
    pub(crate) fn align(&mut self) -> Res<()> {
        while !self.byte_aligned() {
            self.write_bool(false)?;
        }
        Ok(())
    }

    pub(crate) fn byte_aligned(&self) -> bool {
        (self.bits & 7) == 0
    }

    pub(crate) fn bit_len(&self) -> usize {
        self.bits
    }

    /// The bytes written so far (the last one may be partial).
    pub(crate) fn bytes(&self) -> &[u8] {
        &self.buf
    }

    pub(crate) fn into_bytes(self) -> Vec<u8> {
        self.buf
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Reason;

    fn writer() -> BitWriter {
        BitWriter::new(1 << 16)
    }

    #[test]
    fn fixed_width_round_trip() {
        let mut w = writer();
        w.write(3, 5).unwrap();
        w.write(13, 0x1ABC).unwrap();
        w.write(0, 0).unwrap();
        w.write(64, u64::MAX).unwrap();
        w.write_bool(true).unwrap();
        assert_eq!(w.bit_len(), 81);
        assert!(!w.byte_aligned());
        let bytes = w.into_bytes();
        assert_eq!(bytes.len(), 11);
        let mut r = BitReader::new(&bytes);
        assert_eq!(r.read(3).unwrap(), 5);
        assert_eq!(r.read(13).unwrap(), 0x1ABC);
        assert_eq!(r.position(), 16);
        assert!(r.byte_aligned());
        assert_eq!(r.read(64).unwrap(), u64::MAX);
        assert!(r.read_bool().unwrap());
        assert_eq!(r.bits_left(), 7);
    }

    /// `write` and `read` move whole chunks of a byte: every width at every bit offset gives
    /// the bits that one call per bit gives.
    #[test]
    fn every_width_at_every_offset() {
        let v = 0x9E37_79B9_7F4A_7C15u64;
        for offset in 0..8 {
            for n in 0..=64 {
                let low = if n == 64 { v } else { v & ((1 << n) - 1) };
                let (mut whole, mut single) = (writer(), writer());
                whole.write(offset, 0).unwrap();
                whole.write(n, low).unwrap();
                for i in (0..offset + n).rev() {
                    single.write_bool(i < n && (low >> i) & 1 == 1).unwrap();
                }
                assert_eq!(whole.bit_len(), single.bit_len());
                assert_eq!(whole.bytes(), single.bytes(), "offset {offset} width {n}");
                let bytes = whole.into_bytes();
                let mut r = BitReader::new(&bytes);
                r.read(offset).unwrap();
                assert_eq!(r.read(n), Ok(low), "offset {offset} width {n}");
                assert_eq!(r.position(), (offset + n) as usize);
            }
        }
    }

    #[test]
    fn msb_first() {
        let mut r = BitReader::new(&[0b1010_0000]);
        assert_eq!(r.read(4).unwrap(), 0b1010);
    }

    #[test]
    fn writer_range_and_limit() {
        let mut w = writer();
        assert_eq!(w.write(3, 8), Err(Error::FIELD_RANGE));
        assert_eq!(w.write(65, 0), Err(Error::FIELD_RANGE));
        let mut small = BitWriter::new(1);
        assert_eq!(small.write(8, 0xFF), Ok(()));
        assert_eq!(small.write(1, 1), Err(Error::LimitExceeded));
    }

    #[test]
    fn ue_edge_values() {
        let values = [0, 1, 2, 3, 6, 7, 254, 255, 256, 65_535];
        let big = [1u64 << 32, (1 << 33) - 2];
        let mut w = writer();
        for v in values.into_iter().chain(big) {
            w.ue(v).unwrap();
        }
        let bytes = w.into_bytes();
        let mut r = BitReader::new(&bytes);
        for v in values.into_iter().chain(big) {
            assert_eq!(r.ue().unwrap(), v);
        }
    }

    #[test]
    fn ue_known_codes() {
        let mut w = writer();
        w.ue(0).unwrap();
        w.ue(1).unwrap();
        w.ue(2).unwrap();
        w.ue(3).unwrap();
        assert_eq!(w.bytes(), &[0b1010_0110u8, 0b0100_0000][..]);
    }

    #[test]
    fn ue_out_of_range() {
        let mut w = writer();
        assert_eq!(w.ue(u64::MAX), Err(Error::FIELD_RANGE));
        assert_eq!(w.ue((1 << 33) - 1), Err(Error::FIELD_RANGE));
        let mut r = BitReader::new(&[0; 8]);
        assert_eq!(r.ue(), Err(Error::FIELD_RANGE));
    }

    #[test]
    fn se_edge_values() {
        let values = [0, 1, -1, 2, -2, 1000, 2_147_483_647, -2_147_483_648];
        let mut w = writer();
        for v in values {
            w.se(v).unwrap();
        }
        let bytes = w.into_bytes();
        let mut r = BitReader::new(&bytes);
        for v in values {
            assert_eq!(r.se().unwrap(), v);
        }
        assert_eq!(writer().se(i64::MIN), Err(Error::FIELD_RANGE));
    }

    #[test]
    fn se_known_codes() {
        let mut w = writer();
        w.se(1).unwrap();
        w.se(-1).unwrap();
        w.se(2).unwrap();
        assert_eq!(w.bytes(), &[0b0100_1100u8, 0b1000_0000][..]);
    }

    #[test]
    fn variable_bits_round_trip() {
        let values = [0, 1, 31, 32, 1055, 1056, 1 << 20, u64::MAX];
        for n in [5, 8, 32] {
            let mut w = writer();
            for v in values {
                w.variable_bits(n, v).unwrap();
            }
            let bytes = w.into_bytes();
            let mut r = BitReader::new(&bytes);
            for v in values {
                assert_eq!(r.variable_bits(n).unwrap(), v);
            }
        }
    }

    #[test]
    fn variable_bits_known_codes() {
        let mut w = writer();
        w.variable_bits(5, 31).unwrap();
        assert_eq!(w.bit_len(), 6);
        w.variable_bits(5, 32).unwrap();
        assert_eq!(w.bit_len(), 18);
        assert_eq!(writer().variable_bits(0, 1), Err(Error::FIELD_RANGE));
        assert_eq!(writer().variable_bits(33, 1), Err(Error::FIELD_RANGE));
    }

    #[test]
    fn truncation() {
        let mut r = BitReader::new(&[0xFF]);
        assert_eq!(r.read(9), Err(Error::Malformed(Reason::Truncated)));
        assert_eq!(r.bits_left(), 8);
        assert_eq!(r.read(65), Err(Error::FIELD_RANGE));
        assert_eq!(BitReader::new(&[]).read_bool(), Err(Error::TRUNCATED));
        assert_eq!(BitReader::new(&[0]).ue(), Err(Error::TRUNCATED));
        assert_eq!(BitReader::new(&[0b1000_0000]).se(), Ok(0));
        assert_eq!(BitReader::new(&[0b0000_0001]).ue(), Err(Error::TRUNCATED));
        assert_eq!(BitReader::new(&[]).variable_bits(5), Err(Error::TRUNCATED));
        let r = BitReader::new(&[0b0000_0110]).variable_bits(5);
        assert_eq!(r, Err(Error::TRUNCATED));
    }

    #[test]
    fn align_pads_with_zeros() {
        let mut w = writer();
        w.write(3, 7).unwrap();
        w.align().unwrap();
        assert!(w.byte_aligned());
        assert_eq!(w.bytes(), &[0b1110_0000u8][..]);
        w.align().unwrap();
        assert_eq!(w.bit_len(), 8);
    }
}
