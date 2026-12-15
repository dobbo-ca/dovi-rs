// Ported from the dolby_vision crate (MIT, quietvoid, tag libdovi-3.4.0):
// src/av1/mod.rs (`convert_av1_rpu_payload_to_regular`, `convert_regular_rpu_to_av1_payload`)
// and src/av1/emdf.rs (`parse_emdf_container`, `write_emdf_container_with_dovi_rpu_payload`).

//! AV1 carriage of an RPU: the payload of an ITU-T T.35 metadata OBU with an EMDF wrapper.
//!
//! [`rpu_from_t35`] takes the T.35 bytes (they start with the country code `0xB5`) and gives the
//! RPU for [`Rpu::parse`](crate::rpu::Rpu::parse), with `0x19` put back in front;
//! [`t35_from_rpu`] does the reverse for the bytes of [`Rpu::write`](crate::rpu::Rpu::write).
//!
//! The layout of the T.35 bytes, most significant bit first:
//!
//! | Field | Bits | Value |
//! |---|---|---|
//! | country code | 8 | `0xB5` |
//! | provider code | 16 | `0x003B` |
//! | provider-oriented code | 32 | `0x00000800` |
//! | EMDF header | 27 | `0x01BE6841` |
//! | payload size | 9 or 18 | `variable_bits(8)` |
//! | payload | 8 x size | the RPU without `0x19` and without the zero bytes after `0x80` |
//! | EMDF footer | 17 | `0x400` |
//! | padding | 2 or 3 | 1-bits up to the byte boundary |
//!
//! The OBU around these bytes is the caller's: the OBU header, `obu_size`, the metadata type
//! (leb128, 4 for ITU-T T.35) and the OBU trailing bits (one `0x80` byte after the padding, as
//! the AV1 specification asks of a metadata OBU; the T.35 bytes here do not include it).

use crate::bits::{BitReader, BitWriter};
use crate::error::{Error, Reason};
use crate::limits::{Budget, Limits, check_cancel};
use crate::rpu::MAX_RPU_BYTES;
use std::sync::atomic::AtomicBool;

/// Country code (United States), provider code `0x003B` and provider-oriented code `0x800`.
const T35_PREFIX: [u8; 7] = [0xB5, 0x00, 0x3B, 0x00, 0x00, 0x08, 0x00];

/// `emdf_version` 0 (2 bits), `key_id` 6 (3), `emdf_payload_id` 31 (5), `emdf_payload_id_ext`
/// 225 (`variable_bits(5)`: 00110 1 00001 0), four zero flags and `discard_unknown_payload` 1.
const EMDF_HEADER: u64 = 0x01BE_6841;
const EMDF_HEADER_BITS: u32 = 27;

/// `emdf_payload_id` 0 (5 bits), `protection_length_primary` 1 (2), `protection_length_secondary`
/// 0 (2) and 8 zero bits of protection.
const EMDF_FOOTER: u64 = 0x400;
const EMDF_FOOTER_BITS: u32 = 17;

/// The payload sizes a write gives (the range FFmpeg reads).
const MIN_WRITE: usize = 6;
const MAX_WRITE: usize = 512;

/// More than the bytes around the payload: the prefix, the header, the size, the footer and the
/// padding take at most 16.
const T35_SLACK: usize = 16;

/// How many payload bytes are copied between two looks at the cancel flag.
const CANCEL_STEP: usize = 4096;

/// The RPU in the T.35 bytes of a metadata OBU, with `0x19` put in front.
///
/// `t35` starts with the country code `0xB5` and ends with the EMDF padding (no OBU trailing
/// bits). A wrong country, provider or provider-oriented code is
/// `Error::Malformed(Reason::T35Header)`. A wrong EMDF header or footer, a size of 0 and wrong
/// padding (it must be 1-bits up to the byte boundary, with nothing after) are
/// `Error::Malformed(Reason::Emdf)`. A payload of 1 byte to 64 KiB - 1 is read, so that the
/// RPU with its `0x19` fits [`crate::rpu::Rpu::parse`] (FFmpeg reads 6 to 512 bytes only); a
/// larger size is [`Error::LimitExceeded`].
pub fn rpu_from_t35(t35: &[u8], limits: &Limits, cancel: &AtomicBool) -> Result<Vec<u8>, Error> {
    check_cancel(cancel)?;
    if t35.len() > MAX_RPU_BYTES + T35_SLACK {
        return Err(Error::LimitExceeded);
    }
    let rest = t35
        .strip_prefix(&T35_PREFIX)
        .ok_or(Error::Malformed(Reason::T35Header))?;
    let bad = Error::Malformed(Reason::Emdf);
    let mut r = BitReader::new(rest);
    if r.read(EMDF_HEADER_BITS)? != EMDF_HEADER {
        return Err(bad);
    }
    // A size that overflows 64 bits is far over the cap too.
    let size = match r.variable_bits(8) {
        Err(e) if e == Error::FIELD_RANGE => return Err(Error::LimitExceeded),
        other => other?,
    };
    let size = usize::try_from(size).map_err(|_| Error::LimitExceeded)?;
    if size >= MAX_RPU_BYTES {
        return Err(Error::LimitExceeded);
    }
    if size == 0 {
        return Err(bad);
    }
    if size * 8 > r.bits_left() {
        return Err(Error::TRUNCATED);
    }
    let mut budget = Budget::new(limits);
    let mut out = budget.vec::<u8>(size + 1)?;
    out.push(0x19);
    for i in 0..size {
        if i.is_multiple_of(CANCEL_STEP) {
            check_cancel(cancel)?;
        }
        out.push(r.read(8)? as u8);
    }
    if r.read(EMDF_FOOTER_BITS)? != EMDF_FOOTER {
        return Err(bad);
    }
    let pad = ((8 - r.position() % 8) % 8) as u32;
    if r.bits_left() != pad as usize || r.read(pad)? != (1 << pad) - 1 {
        return Err(bad);
    }
    Ok(out)
}

/// The T.35 bytes of an RPU, for the metadata OBU.
///
/// `rpu` starts with `0x19` (else `Error::Malformed(Reason::Prefix)`) and has no emulation
/// prevention. The `0x19` and the zero bytes after the last `0x80` are dropped (an RPU that does
/// not end in `0x80` is `Error::Malformed(Reason::Terminator)`). The rest must be 6 to 512
/// bytes, else `Error::Unsupported(Reason::Av1PayloadSize)`: FFmpeg reads no other sizes, so a
/// caller fails closed instead of writing an RPU that some players drop.
///
/// The size is written as `variable_bits(8)` in its shortest form. For 256 that is two groups
/// (`00000000 1 00000000 0`), as in FFmpeg; the upstream crate's `write_variable_bits` tests
/// `value > max` with `max` 256, so it tries 256 as one 8-bit group and fails with an error.
pub fn t35_from_rpu(rpu: &[u8], limits: &Limits, cancel: &AtomicBool) -> Result<Vec<u8>, Error> {
    check_cancel(cancel)?;
    let body = rpu
        .strip_prefix(&[0x19])
        .ok_or(Error::Malformed(Reason::Prefix))?;
    let end = body.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
    let payload = body.get(..end).unwrap_or_default();
    if payload.last() != Some(&0x80) {
        return Err(Error::Malformed(Reason::Terminator));
    }
    if !(MIN_WRITE..=MAX_WRITE).contains(&payload.len()) {
        return Err(Error::Unsupported(Reason::Av1PayloadSize));
    }
    let cap = payload.len() + T35_SLACK;
    Budget::new(limits).take(cap)?;
    let mut w = BitWriter::new(cap);
    for &b in &T35_PREFIX {
        w.write(8, u64::from(b))?;
    }
    w.write(EMDF_HEADER_BITS, EMDF_HEADER)?;
    w.variable_bits(8, payload.len() as u64)?;
    for &b in payload {
        w.write(8, u64::from(b))?;
    }
    w.write(EMDF_FOOTER_BITS, EMDF_FOOTER)?;
    while !w.byte_aligned() {
        w.write_bool(true)?;
    }
    Ok(w.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits() -> Limits {
        Limits::default()
    }

    fn to_rpu(t35: &[u8]) -> Result<Vec<u8>, Error> {
        rpu_from_t35(t35, &limits(), &AtomicBool::new(false))
    }

    fn to_t35(rpu: &[u8]) -> Result<Vec<u8>, Error> {
        t35_from_rpu(rpu, &limits(), &AtomicBool::new(false))
    }

    /// `0x19`, then `n` bytes that end in `0x80` and have no zero byte.
    fn rpu(n: usize) -> Vec<u8> {
        let mut v = vec![0x19];
        v.extend((1..n).map(|i| (i % 251) as u8 + 1));
        v.push(0x80);
        v
    }

    fn push(bits: &mut Vec<bool>, n: u32, v: u64) {
        for i in (0..n).rev() {
            bits.push((v >> i) & 1 == 1);
        }
    }

    /// FFmpeg's writer (libavcodec/dovi_rpuenc.c, `FF_DOVI_WRAP_T35`), bit by bit: the same
    /// steps in the same order, with the size as `(size >> 8) - 1`, a 1 and the low byte when it
    /// is over 255.
    fn ffmpeg_t35(payload: &[u8]) -> Vec<u8> {
        let mut b = Vec::new();
        push(&mut b, 8, 0xB5);
        push(&mut b, 16, 0x3B);
        push(&mut b, 32, 0x800);
        push(&mut b, 27, 0x01BE_6841);
        let size = payload.len() as u64;
        if size > 0xFF {
            push(&mut b, 8, (size >> 8) - 1);
            push(&mut b, 1, 1);
            push(&mut b, 8, size & 0xFF);
            push(&mut b, 1, 0);
        } else {
            push(&mut b, 8, size);
            push(&mut b, 1, 0);
        }
        for &x in payload {
            push(&mut b, 8, u64::from(x));
        }
        push(&mut b, 17, 0x400);
        while !b.len().is_multiple_of(8) {
            b.push(true);
        }
        let pack = |c: &[bool]| c.iter().fold(0u8, |a, &x| (a << 1) | u8::from(x));
        b.chunks(8).map(pack).collect()
    }

    fn flip(v: &[u8], bit: usize) -> Vec<u8> {
        let mut o = v.to_vec();
        if let Some(b) = o.get_mut(bit / 8) {
            *b ^= 0x80 >> (bit % 8);
        }
        o
    }

    #[test]
    fn emdf_constants_from_their_fields() {
        let mut w = BitWriter::new(8);
        w.write(2, 0).unwrap();
        w.write(3, 6).unwrap();
        w.write(5, 31).unwrap();
        w.variable_bits(5, 225).unwrap();
        w.write(4, 0).unwrap();
        w.write_bool(true).unwrap();
        assert_eq!(w.bit_len(), 27);
        let b: [u8; 4] = w.bytes().try_into().unwrap();
        assert_eq!(u64::from(u32::from_be_bytes(b) >> 5), EMDF_HEADER);

        let mut w = BitWriter::new(8);
        w.write(5, 0).unwrap();
        w.write(2, 1).unwrap();
        w.write(2, 0).unwrap();
        w.write(8, 0).unwrap();
        assert_eq!(w.bit_len(), 17);
        let b = w.bytes();
        let v = u32::from_be_bytes([b[0], b[1], b[2], 0]) >> 15;
        assert_eq!(u64::from(v), EMDF_FOOTER);
    }

    // Derivation of one complete T.35 payload, by hand. The RPU is 19 11 22 33 44 55 80, so the
    // payload is 11 22 33 44 55 80 (6 bytes).
    //
    // dovi_tool (av1/mod.rs): provider code 0x003B (16 bits), provider-oriented code 0x800
    // (32 bits), then the EMDF container (emdf.rs): header, `variable_bits(8)` size, payload,
    // footer (5 zero bits, 2 bits = 1, 2 bits = 0, 8 zero bits), then 1-bits to the byte
    // boundary. FFmpeg (dovi_rpuenc.c) puts the country code 0xB5 in front and writes the same.
    //
    //   B5 | 00 3B | 00 00 08 00                       (7 bytes)
    //   header 27 bits  00110111 11001101 00001000 001
    //   size 6          00000110 0                    (9 bits)
    //   payload         11 22 33 44 55 80             (48 bits)
    //   footer 17 bits  00000010000000000
    //   padding         111   (27 + 9 + 48 + 17 = 101 bits, 3 short of 104)
    //
    // Cut into bytes after the 7 fixed ones (the payload sits 4 bits off a byte boundary, so
    // each byte joins the low nibble of one payload byte with the high nibble of the next):
    //   37 CD 08           header bits 0 to 23
    //   001 00000 = 20     header bits 24 to 26, size bits 0 to 4
    //   1100 0001 = C1     size bits 5 to 8, high nibble of 11
    //   12 23 34 45 58     low nibble of 11 and high of 22, ... low of 55 and high of 80
    //   0000 0000 = 00     low nibble of 80, footer bits 0 to 3
    //   00100000 = 20      footer bits 4 to 11
    //   00000 111 = 07     footer bits 12 to 16, padding
    const HAND_HEAD: [u8; 10] = [0xB5, 0x00, 0x3B, 0x00, 0x00, 0x08, 0x00, 0x37, 0xCD, 0x08];
    const HAND_TAIL: [u8; 10] = [0x20, 0xC1, 0x12, 0x23, 0x34, 0x45, 0x58, 0x00, 0x20, 0x07];

    fn hand() -> Vec<u8> {
        [HAND_HEAD, HAND_TAIL].concat()
    }

    #[test]
    fn hand_derived_payload() {
        let r = [0x19, 0x11, 0x22, 0x33, 0x44, 0x55, 0x80];
        assert_eq!(to_t35(&r).unwrap(), hand());
        assert_eq!(to_rpu(&hand()).unwrap(), r);
        assert_eq!(ffmpeg_t35(&r[1..]), hand());
    }

    #[test]
    fn sizes_match_ffmpeg_and_round_trip() {
        for n in [6, 7, 100, 255, 256, 257, 300, 511, 512] {
            let r = rpu(n);
            let t35 = to_t35(&r).unwrap();
            assert_eq!(t35, ffmpeg_t35(&r[1..]), "size {n}");
            assert_eq!(to_rpu(&t35).unwrap(), r, "size {n}");
        }
    }

    #[test]
    fn size_field_bits() {
        // 255 is one group, 11111111 0: after the 3 header bits 001 the byte is 001 11111.
        let t = to_t35(&rpu(255)).unwrap();
        assert_eq!(t[10], 0x3F);
        assert_eq!(t[11] >> 4, 0b1110);
        // 256 is two groups, 00000000 1 00000000 0: 001 00000, then 000 1 0000.
        let t = to_t35(&rpu(256)).unwrap();
        assert_eq!(t[10], 0x20);
        assert_eq!(t[11], 0x10);
    }

    #[test]
    fn write_refuses_other_sizes() {
        let bad = Error::Unsupported(Reason::Av1PayloadSize);
        assert_eq!(to_t35(&rpu(5)), Err(bad));
        assert_eq!(to_t35(&rpu(513)), Err(bad));
        assert_eq!(to_t35(&[0x19, 0x80]), Err(bad));
        assert!(to_t35(&rpu(6)).is_ok());
        assert!(to_t35(&rpu(512)).is_ok());
    }

    #[test]
    fn read_takes_more_than_the_write_size() {
        let body = &rpu(600)[1..];
        let want = [&[0x19][..], body].concat();
        assert_eq!(to_rpu(&ffmpeg_t35(body)).unwrap(), want);
        let big = vec![0x55; MAX_RPU_BYTES - 1];
        let got = to_rpu(&ffmpeg_t35(&big)).unwrap();
        assert_eq!(got.len(), MAX_RPU_BYTES);
        let over = ffmpeg_t35(&vec![0x55; MAX_RPU_BYTES]);
        assert_eq!(to_rpu(&over), Err(Error::LimitExceeded));
        let long = vec![0xB5; MAX_RPU_BYTES + 17];
        assert_eq!(to_rpu(&long), Err(Error::LimitExceeded));
    }

    #[test]
    fn wrong_codes_are_t35_header_errors() {
        let want = Error::Malformed(Reason::T35Header);
        let t = to_t35(&rpu(20)).unwrap();
        for i in 0..T35_PREFIX.len() {
            let bad = flip(&t, i * 8 + 7);
            assert_eq!(to_rpu(&bad), Err(want), "byte {i}");
        }
        assert_eq!(to_rpu(&[0xB5]), Err(want));
    }

    #[test]
    fn wrong_header_footer_padding_are_emdf_errors() {
        let emdf = Error::Malformed(Reason::Emdf);
        let t = to_t35(&rpu(20)).unwrap();
        let start = T35_PREFIX.len() * 8;
        for bit in start..start + 27 {
            assert_eq!(to_rpu(&flip(&t, bit)), Err(emdf), "header bit {bit}");
        }
        // 27 header bits, 9 size bits, 20 payload bytes, then the footer and the padding.
        let foot = start + 27 + 9 + 160;
        for bit in foot..foot + 17 {
            assert_eq!(to_rpu(&flip(&t, bit)), Err(emdf), "footer bit {bit}");
        }
        for bit in foot + 17..t.len() * 8 {
            assert_eq!(to_rpu(&flip(&t, bit)), Err(emdf), "padding bit {bit}");
        }
        let mut more = t.clone();
        more.push(0xFF);
        assert_eq!(to_rpu(&more), Err(emdf));
        more.pop();
        more.push(0x00);
        assert_eq!(to_rpu(&more), Err(emdf));
        assert_eq!(to_rpu(&ffmpeg_t35(&[])), Err(emdf));
    }

    #[test]
    fn short_input_is_truncated() {
        let t = to_t35(&rpu(20)).unwrap();
        let cut = t.get(..t.len() - 1).unwrap();
        assert_eq!(to_rpu(cut), Err(Error::TRUNCATED));
        let head = t.get(..9).unwrap();
        assert_eq!(to_rpu(head), Err(Error::TRUNCATED));
    }

    #[test]
    fn trailing_zeros_are_dropped() {
        let plain = rpu(40);
        let mut padded = plain.clone();
        padded.extend([0, 0, 0, 0]);
        assert_eq!(to_t35(&padded).unwrap(), to_t35(&plain).unwrap());
        assert_eq!(to_rpu(&to_t35(&padded).unwrap()).unwrap(), plain);
    }

    #[test]
    fn rpu_checks() {
        let prefix = Error::Malformed(Reason::Prefix);
        let term = Error::Malformed(Reason::Terminator);
        let mut p = rpu(10);
        p[0] = 0x18;
        assert_eq!(to_t35(&p), Err(prefix));
        assert_eq!(to_t35(&[]), Err(prefix));
        let no_end = [0x19, 1, 2, 3, 4, 5, 6, 7];
        assert_eq!(to_t35(&no_end), Err(term));
        assert_eq!(to_t35(&[0x19, 0, 0]), Err(term));
    }

    #[test]
    fn cancelled() {
        let flag = AtomicBool::new(true);
        let l = limits();
        let h = hand();
        assert_eq!(rpu_from_t35(&h, &l, &flag), Err(Error::Cancelled));
        assert_eq!(t35_from_rpu(&rpu(10), &l, &flag), Err(Error::Cancelled));
    }

    #[test]
    fn tiny_budget() {
        let l = Limits {
            max_alloc: 4,
            max_threads: 1,
        };
        let cancel = AtomicBool::new(false);
        let h = hand();
        assert_eq!(rpu_from_t35(&h, &l, &cancel), Err(Error::LimitExceeded));
        let r = rpu(10);
        assert_eq!(t35_from_rpu(&r, &l, &cancel), Err(Error::LimitExceeded));
    }
}
