// Ported from the dolby_vision crate (MIT, quietvoid, tag libdovi-3.4.0):
// src/utils.rs (`clear_start_code_emulation_prevention_3_byte` and
// `add_start_code_emulation_prevention_3_byte`) and src/rpu/dovi_rpu.rs
// (`parse_unspec62_nalu`, `write_hevc_unspec62_nalu`).

//! HEVC carriage of an RPU: one NAL unit of type 62 (header `7C 01`).
//!
//! [`rpu_from_nal`] takes a NAL unit without start code and gives the RPU payload for
//! [`Rpu::parse`](crate::rpu::Rpu::parse); [`nal_from_rpu`] does the reverse for the bytes of
//! [`Rpu::write`](crate::rpu::Rpu::write).
//!
//! ```
//! use dovi::Limits;
//! use dovi::hevc::{nal_from_rpu, rpu_from_nal};
//! use std::sync::atomic::AtomicBool;
//!
//! let limits = Limits::default();
//! let cancel = AtomicBool::new(false);
//! let payload = [0x19, 0, 0, 1, 0x80];
//! let nal = nal_from_rpu(&payload, &limits, &cancel).unwrap();
//! assert_eq!(nal, [0x7C, 0x01, 0x19, 0, 0, 3, 1, 0x80]);
//! assert_eq!(rpu_from_nal(&nal, &limits, &cancel).unwrap(), payload);
//! ```

use crate::error::{Error, Reason};
use crate::limits::{Budget, Limits, check_cancel};
use crate::rpu::MAX_RPU_BYTES;
use std::sync::atomic::AtomicBool;

/// The NAL unit header of an RPU: type 62, layer 0, temporal id 0.
const NAL_HEADER: [u8; 2] = [0x7C, 0x01];

/// The most bytes escaping adds: a 03 after every second byte of an all-zero payload.
const MAX_GROWTH: usize = MAX_RPU_BYTES / 2;

/// The RPU payload of a NAL unit: the bytes after the `7C 01` header, with every `00 00 03`
/// turned into `00 00`.
///
/// `nal` has no start code. The result starts with `0x19` for an RPU; [`Rpu::parse`] checks
/// that, this function does not. A NAL longer than 64 KiB plus the growth of escaping is
/// [`Error::LimitExceeded`]; a NAL that does not start with `7C 01` is
/// `Error::Malformed(Reason::NalHeader)`.
///
/// [`Rpu::parse`]: crate::rpu::Rpu::parse
pub fn rpu_from_nal(nal: &[u8], limits: &Limits, cancel: &AtomicBool) -> Result<Vec<u8>, Error> {
    check_cancel(cancel)?;
    if nal.len() > NAL_HEADER.len() + MAX_RPU_BYTES + MAX_GROWTH {
        return Err(Error::LimitExceeded);
    }
    let bad = Error::Malformed(Reason::NalHeader);
    let body = nal.strip_prefix(&NAL_HEADER).ok_or(bad)?;
    let mut budget = Budget::new(limits);
    let mut out = budget.vec::<u8>(body.len())?;
    // As upstream: a 03 is dropped when the two bytes before it in the input are 00 00. The
    // spans between those bytes are copied whole.
    let mut start = 0;
    for (i, w) in body.windows(3).enumerate() {
        if w[2] == 3 && w[1] == 0 && w[0] == 0 {
            out.extend_from_slice(&body[start..i + 2]);
            start = i + 3;
        }
    }
    out.extend_from_slice(&body[start..]);
    Ok(out)
}

/// The NAL unit of an RPU payload: `7C 01`, then the payload with a `03` put in after every
/// `00 00` that is followed by `00`, `01`, `02` or `03`.
///
/// The upstream function adds no byte at the end of the payload, and neither does this one: a
/// payload that ends in `00 00` keeps those bytes as they are (an RPU ends in `0x80` or in
/// zero bytes after it). A payload over 64 KiB is [`Error::LimitExceeded`].
pub fn nal_from_rpu(
    payload: &[u8],
    limits: &Limits,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, Error> {
    check_cancel(cancel)?;
    if payload.len() > MAX_RPU_BYTES {
        return Err(Error::LimitExceeded);
    }
    let mut budget = Budget::new(limits);
    let worst = NAL_HEADER.len() + payload.len() + payload.len() / 2;
    let mut out = budget.vec::<u8>(worst)?;
    out.extend_from_slice(&NAL_HEADER);
    // The zero bytes at the end of the output so far, at most 2. The upstream loop starts its
    // check at index 3 of the payload, so a payload that begins with 00 00 and a byte up to 3
    // is left as it is there; here it is escaped, as the bytes after `7C 01` need.
    let mut zeros = 0u8;
    for &b in payload {
        if zeros >= 2 && b <= 3 {
            out.push(3);
            zeros = 0;
        }
        out.push(b);
        zeros = if b == 0 { (zeros + 1).min(2) } else { 0 };
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits() -> Limits {
        Limits::default()
    }

    fn escape(p: &[u8]) -> Vec<u8> {
        nal_from_rpu(p, &limits(), &AtomicBool::new(false)).unwrap()
    }

    fn unescape(n: &[u8]) -> Result<Vec<u8>, Error> {
        rpu_from_nal(n, &limits(), &AtomicBool::new(false))
    }

    /// No `00 00 00`, `00 00 01` or `00 00 02` after the header; `00 00 03` only as an
    /// inserted byte (the round trip shows that).
    fn assert_escaped(nal: &[u8]) {
        let body = nal.get(2..).unwrap();
        for w in body.windows(3) {
            assert!(!(w[0] == 0 && w[1] == 0 && w[2] <= 2), "{nal:02X?}");
        }
    }

    fn assert_round_trip(p: &[u8]) {
        let nal = escape(p);
        assert_eq!(nal[..2], NAL_HEADER);
        assert_escaped(&nal);
        assert_eq!(unescape(&nal).unwrap(), p, "{p:02X?}");
    }

    #[test]
    fn round_trip_every_boundary() {
        for x in 0..=4u8 {
            assert_round_trip(&[0x19, 7, 0, 0, x, 9]);
            assert_round_trip(&[0x19, 0, 0, x]);
            assert_round_trip(&[0, 0, x]);
            assert_round_trip(&[0, 0, x, 0, 0, x]);
        }
        assert_round_trip(&[0x19, 0, 0]);
        assert_round_trip(&[0x19, 5, 0, 0]);
        assert_round_trip(&[0, 0]);
        assert_round_trip(&[0]);
        assert_round_trip(&[0x19, 0, 0, 0, 0, 0, 0, 0, 0x80]);
        assert_round_trip(&[0; 100]);
        assert_round_trip(&[3; 100]);
        assert_round_trip(&[0, 0, 3, 0, 0, 3, 3, 0, 3]);
        assert_round_trip(&[]);
    }

    #[test]
    fn exact_escapes() {
        assert_eq!(escape(&[0x19, 0, 0, 0]), [0x7C, 1, 0x19, 0, 0, 3, 0]);
        assert_eq!(escape(&[0x19, 0, 0, 1]), [0x7C, 1, 0x19, 0, 0, 3, 1]);
        assert_eq!(escape(&[0x19, 0, 0, 2]), [0x7C, 1, 0x19, 0, 0, 3, 2]);
        assert_eq!(escape(&[0x19, 0, 0, 3]), [0x7C, 1, 0x19, 0, 0, 3, 3]);
        assert_eq!(escape(&[0x19, 0, 0, 4]), [0x7C, 1, 0x19, 0, 0, 4]);
        assert_eq!(escape(&[0x19, 0, 0]), [0x7C, 1, 0x19, 0, 0]);
        assert_eq!(escape(&[]), [0x7C, 1]);
        let run = [0x19, 0, 0, 0, 0, 0, 0, 0, 0x80];
        let want = [0x7C, 1, 0x19, 0, 0, 3, 0, 0, 3, 0, 0, 3, 0, 0x80];
        assert_eq!(escape(&run), want);
        // The bytes right after the header are escaped too.
        assert_eq!(escape(&[0, 0, 1]), [0x7C, 1, 0, 0, 3, 1]);
    }

    #[test]
    fn unescape_follows_upstream() {
        // Only 00 00 03 in the input loses the 03; a 03 after one zero stays.
        let got = unescape(&[0x7C, 1, 0, 0, 3, 3, 0, 3]).unwrap();
        assert_eq!(got, [0, 0, 3, 0, 3]);
        assert_eq!(unescape(&[0x7C, 1]).unwrap(), []);
        assert_eq!(unescape(&[0x7C, 1, 3, 3]).unwrap(), [3, 3]);
    }

    /// Every input of up to 9 bytes over 00, 01 and 03 gives what the rule gives byte by byte.
    #[test]
    fn unescape_every_short_input() {
        for len in 0..=9u32 {
            for n in 0..3u32.pow(len) {
                let body: Vec<u8> = (0..len)
                    .map(|i| [0, 1, 3][(n / 3u32.pow(i) % 3) as usize])
                    .collect();
                let want: Vec<u8> = (0..body.len())
                    .filter(|&i| !(i >= 2 && body[i - 2..=i] == [0, 0, 3]))
                    .map(|i| body[i])
                    .collect();
                let mut nal = NAL_HEADER.to_vec();
                nal.extend_from_slice(&body);
                assert_eq!(unescape(&nal).unwrap(), want, "{body:02X?}");
            }
        }
    }

    #[test]
    fn real_rpu_shape() {
        let payload = [
            0x19, 0x08, 0x09, 0, 0, 1, 0x2A, 0, 0, 0, 3, 0xAB, 0x80, 0, 0,
        ];
        let want = [
            0x7C, 0x01, 0x19, 0x08, 0x09, 0, 0, 3, 1, 0x2A, 0, 0, 3, 0, 3, 0xAB, 0x80, 0, 0,
        ];
        assert_eq!(escape(&payload), want);
        assert_eq!(unescape(&want).unwrap(), payload);
    }

    #[test]
    fn wrong_header() {
        let bad = Error::Malformed(Reason::NalHeader);
        assert_eq!(unescape(&[0x7C, 0x00, 0x19]), Err(bad));
        assert_eq!(unescape(&[0x7D, 0x01, 0x19]), Err(bad));
        assert_eq!(unescape(&[0x19, 0x7C, 0x01]), Err(bad));
    }

    #[test]
    fn short_nal() {
        assert!(matches!(unescape(&[]), Err(Error::Malformed(_))));
        assert!(matches!(unescape(&[0x7C]), Err(Error::Malformed(_))));
    }

    #[test]
    fn cancelled() {
        let flag = AtomicBool::new(true);
        let l = limits();
        let nal = [0x7C, 1, 0x19];
        assert_eq!(rpu_from_nal(&nal, &l, &flag), Err(Error::Cancelled));
        assert_eq!(nal_from_rpu(&[0x19], &l, &flag), Err(Error::Cancelled));
    }

    #[test]
    fn tiny_budget() {
        let l = Limits {
            max_alloc: 2,
            max_threads: 1,
        };
        let cancel = AtomicBool::new(false);
        let nal = [0x7C, 1, 0x19, 1, 2, 3];
        assert_eq!(rpu_from_nal(&nal, &l, &cancel), Err(Error::LimitExceeded));
        let rpu = [0x19, 1, 2, 3];
        assert_eq!(nal_from_rpu(&rpu, &l, &cancel), Err(Error::LimitExceeded));
    }

    #[test]
    fn size_caps() {
        let cancel = AtomicBool::new(false);
        let l = limits();
        let full = vec![0u8; MAX_RPU_BYTES];
        let nal = nal_from_rpu(&full, &l, &cancel).unwrap();
        assert_eq!(nal.len(), 2 + MAX_RPU_BYTES + MAX_GROWTH - 1);
        assert_eq!(rpu_from_nal(&nal, &l, &cancel).unwrap(), full);
        let over = vec![0u8; MAX_RPU_BYTES + 1];
        assert_eq!(nal_from_rpu(&over, &l, &cancel), Err(Error::LimitExceeded));
        let big = vec![0x7Cu8; 2 + MAX_RPU_BYTES + MAX_GROWTH + 1];
        assert_eq!(rpu_from_nal(&big, &l, &cancel), Err(Error::LimitExceeded));
    }
}
