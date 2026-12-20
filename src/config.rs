//! The Dolby Vision configuration record of an ISO base media file (`dvcC`, `dvvC` or `dvwC`),
//! and the level for a coded size and frame rate.
//!
//! The record is 24 bytes: `dv_version_major` (8 bits), `dv_version_minor` (8), `dv_profile`
//! (7), `dv_level` (6), `rpu_present_flag`, `el_present_flag` and `bl_present_flag` (1 each),
//! `dv_bl_signal_compatibility_id` (4), `dv_md_compression` (2), `dv_feature_flags` (10), then
//! reserved bits (16, then 4 x 32). [`DoviConfig`] keeps every field, so a record writes back as
//! it was read. [`DoviConfig::box_type`] says which box a record goes in; the three boxes have the
//! same payload.

use crate::error::{Error, Reason};
use crate::limits::{Budget, Limits, check_cancel};
use std::sync::atomic::AtomicBool;

/// The size of the record in bytes.
const RECORD_BYTES: usize = 24;

/// A configuration record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DoviConfig {
    pub dv_version_major: u8,
    pub dv_version_minor: u8,
    /// 7 bits.
    pub dv_profile: u8,
    /// 6 bits.
    pub dv_level: u8,
    pub rpu_present_flag: bool,
    pub el_present_flag: bool,
    pub bl_present_flag: bool,
    /// 4 bits.
    pub dv_bl_signal_compatibility_id: u8,
    /// 2 bits.
    pub dv_md_compression: u8,
    /// 10 bits; flag 0 is the most significant of the 10 (see [`DoviConfig::dolby_vision_2`]).
    pub dv_feature_flags: u16,
    /// The 16 + 4 x 32 reserved bits, kept for a byte-exact round trip.
    pub reserved: [u8; 18],
}

impl DoviConfig {
    /// Reads a record of exactly 24 bytes: fewer is `Error::Malformed(Reason::Truncated)`, more
    /// is `Error::Malformed(Reason::TooLarge)`. No field is checked; see [`DoviConfig::validate`].
    pub fn parse(payload: &[u8], _limits: &Limits, cancel: &AtomicBool) -> Result<Self, Error> {
        check_cancel(cancel)?;
        if payload.len() < RECORD_BYTES {
            return Err(Error::TRUNCATED);
        }
        let b: [u8; RECORD_BYTES] = payload
            .try_into()
            .map_err(|_| Error::Malformed(Reason::TooLarge))?;
        let [major, minor, p, l, c, f, reserved @ ..] = b;
        Ok(Self {
            dv_version_major: major,
            dv_version_minor: minor,
            dv_profile: p >> 1,
            dv_level: ((p & 1) << 5) | (l >> 3),
            rpu_present_flag: (l & 4) != 0,
            el_present_flag: (l & 2) != 0,
            bl_present_flag: (l & 1) != 0,
            dv_bl_signal_compatibility_id: c >> 4,
            dv_md_compression: (c >> 2) & 3,
            dv_feature_flags: (u16::from(c & 3) << 8) | u16::from(f),
            reserved,
        })
    }

    /// The 24 bytes of the record. A field wider than its bits is
    /// `Error::Malformed(Reason::FieldRange)`.
    pub fn write(&self, limits: &Limits, cancel: &AtomicBool) -> Result<Vec<u8>, Error> {
        check_cancel(cancel)?;
        let fits = self.dv_profile < 128
            && self.dv_level < 64
            && self.dv_bl_signal_compatibility_id < 16
            && self.dv_md_compression < 4
            && self.dv_feature_flags < 1024;
        if !fits {
            return Err(Error::FIELD_RANGE);
        }
        let rpu = u8::from(self.rpu_present_flag) << 2;
        let el = u8::from(self.el_present_flag) << 1;
        let flags = rpu | el | u8::from(self.bl_present_flag);
        let compat = self.dv_bl_signal_compatibility_id << 4;
        let compression = self.dv_md_compression << 2;
        let top = (self.dv_feature_flags >> 8) as u8;
        let mut out = Budget::new(limits).vec::<u8>(RECORD_BYTES)?;
        out.push(self.dv_version_major);
        out.push(self.dv_version_minor);
        out.push((self.dv_profile << 1) | (self.dv_level >> 5));
        out.push(((self.dv_level & 0x1F) << 3) | flags);
        out.push(compat | compression | top);
        out.push(self.dv_feature_flags as u8);
        out.extend_from_slice(&self.reserved);
        Ok(out)
    }

    /// The box this record goes in by Dolby's rule: `dvcC` for profiles 0 to 7 and 20, `dvvC` for
    /// 8 to 10, none for the reserved profiles. A `dvwC` box is never chosen (it is reserved for
    /// future use), but its payload parses the same.
    pub fn box_type(&self) -> Option<[u8; 4]> {
        match self.dv_profile {
            0..=7 | 20 => Some(*b"dvcC"),
            8..=10 => Some(*b"dvvC"),
            _ => None,
        }
    }

    /// `Ok` if the record follows the version, compression and reserved-bit rules below, else
    /// `Error::Unsupported(Reason::FieldRange)`.
    ///
    /// The version is 3.0 for profile 20 and 1.0 for the others; `dv_md_compression` is not 2
    /// (reserved) and is 0 for profiles up to 7; feature flags 1 to 9 and the reserved bits are
    /// zero.
    pub fn validate(&self) -> Result<(), Error> {
        let major = if self.dv_profile == 20 { 3 } else { 1 };
        let compression_ok =
            self.dv_md_compression != 2 && (self.dv_profile > 7 || self.dv_md_compression == 0);
        let ok = self.dv_version_major == major
            && self.dv_version_minor == 0
            && compression_ok
            && (self.dv_feature_flags & 0x1FF) == 0
            && self.reserved == [0; 18];
        if ok {
            Ok(())
        } else {
            Err(Error::Unsupported(Reason::FieldRange))
        }
    }

    /// Feature flag 0: the stream is authored for a Dolby Vision 2 experience.
    pub fn dolby_vision_2(&self) -> bool {
        (self.dv_feature_flags & 0x200) != 0
    }
}

/// The limits of one Dolby Vision level (Dolby Vision Profiles and Levels, version 1.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LevelLimits {
    pub level: u8,
    /// Most luma samples per second.
    pub max_pixel_rate: u64,
    /// Most luma samples per row.
    pub max_width: u32,
    /// Most Mbit/s in the main tier.
    pub main_tier_mbps: u32,
    /// Most Mbit/s in the high tier.
    pub high_tier_mbps: u32,
}

const fn lv(level: u8, rate: u64, width: u32, main: u32, high: u32) -> LevelLimits {
    LevelLimits {
        level,
        max_pixel_rate: rate,
        max_width: width,
        main_tier_mbps: main,
        high_tier_mbps: high,
    }
}

/// Levels 1 to 13, in order.
pub const LEVELS: [LevelLimits; 13] = [
    lv(1, 22_118_400, 1280, 20, 50),
    lv(2, 27_648_000, 1280, 20, 50),
    lv(3, 49_766_400, 1920, 20, 70),
    lv(4, 62_208_000, 2560, 20, 70),
    lv(5, 124_416_000, 3840, 20, 70),
    lv(6, 199_065_600, 3840, 25, 130),
    lv(7, 248_832_000, 3840, 25, 130),
    lv(8, 398_131_200, 3840, 40, 130),
    lv(9, 497_664_000, 3840, 40, 130),
    lv(10, 995_328_000, 3840, 60, 240),
    lv(11, 995_328_000, 7680, 60, 240),
    lv(12, 1_990_656_000, 7680, 120, 480),
    lv(13, 3_981_312_000, 7680, 240, 800),
];

/// The lowest level whose width and pixel rate hold the stream.
///
/// The pixel rate is `width * height * rate_num / rate_den`, rounded up. Dolby gives no height
/// limit. A zero size or a zero rate is `Error::Malformed(Reason::FieldRange)`; a stream
/// over level 13 is `Error::Unsupported(Reason::TooLarge)`. The bitrate is not looked at.
pub fn level(
    _limits: &Limits,
    width: u32,
    height: u32,
    rate_num: u32,
    rate_den: u32,
) -> Result<u8, Error> {
    if width == 0 || height == 0 || rate_num == 0 || rate_den == 0 {
        return Err(Error::FIELD_RANGE);
    }
    let pixels = u128::from(width) * u128::from(height);
    let scaled = pixels * u128::from(rate_num);
    let rate = scaled.div_ceil(u128::from(rate_den));
    for l in &LEVELS {
        if width <= l.max_width && rate <= u128::from(l.max_pixel_rate) {
            return Ok(l.level);
        }
    }
    Err(Error::Unsupported(Reason::TooLarge))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits() -> Limits {
        Limits::default()
    }

    fn parse(b: &[u8]) -> Result<DoviConfig, Error> {
        DoviConfig::parse(b, &limits(), &AtomicBool::new(false))
    }

    fn write(c: &DoviConfig) -> Result<Vec<u8>, Error> {
        c.write(&limits(), &AtomicBool::new(false))
    }

    fn lvl(w: u32, h: u32, num: u32, den: u32) -> Result<u8, Error> {
        level(&limits(), w, h, num, den)
    }

    // Profile 8.4, level 9, laid out as `ff_isom_put_dvcc_dvvc` (libavformat/dovi_isom.c) does:
    //   01 00          version 1.0
    //   10 4D          profile 8 (0001000), level 9 (001001), rpu 1, el 0, bl 1:
    //                  0001000 001001 1 0 1 = 0001 0000 0100 1101
    //   40             compatibility id 4 (0100), compression 0 (00), flag bits 0 and 1 (00)
    //   00             flag bits 2 to 9
    //   18 zero bytes  the 16 + 4 x 32 reserved bits
    const P84: [u8; 24] = {
        let mut b = [0u8; 24];
        b[0] = 0x01;
        b[2] = 0x10;
        b[3] = 0x4D;
        b[4] = 0x40;
        b
    };

    #[test]
    fn profile_8_4_dvvc_round_trips() {
        let c = parse(&P84).unwrap();
        assert_eq!(c.dv_version_major, 1);
        assert_eq!(c.dv_version_minor, 0);
        assert_eq!(c.dv_profile, 8);
        assert_eq!(c.dv_level, 9);
        assert!(c.rpu_present_flag);
        assert!(!c.el_present_flag);
        assert!(c.bl_present_flag);
        assert_eq!(c.dv_bl_signal_compatibility_id, 4);
        assert_eq!(c.dv_md_compression, 0);
        assert_eq!(c.dv_feature_flags, 0);
        assert_eq!(c.reserved, [0; 18]);
        assert_eq!(c.box_type(), Some(*b"dvvC"));
        assert_eq!(c.validate(), Ok(()));
        assert!(!c.dolby_vision_2());
        assert_eq!(write(&c).unwrap(), P84);
    }

    // Profile 10.4 (an AV1 copy of an 8.4 source), level 9: as P84 but profile 10 (0001010):
    //   0001010 001001 1 0 1 = 0001 0100 0100 1101 = 14 4D
    const P104: [u8; 24] = {
        let mut b = P84;
        b[2] = 0x14;
        b
    };

    #[test]
    fn profile_10_4_dvvc_round_trips() {
        let c = parse(&P104).unwrap();
        assert_eq!((c.dv_profile, c.dv_level), (10, 9));
        assert_eq!(c.dv_bl_signal_compatibility_id, 4);
        assert!(c.rpu_present_flag && c.bl_present_flag && !c.el_present_flag);
        assert_eq!((c.dv_md_compression, c.dv_feature_flags), (0, 0));
        assert_eq!(c.box_type(), Some(*b"dvvC"));
        assert_eq!(c.validate(), Ok(()));
        assert_eq!(write(&c).unwrap(), P104);
        // Built field by field, as a copy writer does.
        let built = DoviConfig {
            dv_profile: 10,
            ..parse(&P84).unwrap()
        };
        assert_eq!(write(&built).unwrap(), P104);
    }

    #[test]
    fn profile_7_dvcc_round_trips() {
        // Profile 7 (0000111), level 6 (000110), rpu, el and bl present: 0E, then 30 | 07.
        let mut b = P84;
        b[2] = 0x0E;
        b[3] = 0x37;
        b[4] = 0x60;
        let c = parse(&b).unwrap();
        assert_eq!((c.dv_profile, c.dv_level), (7, 6));
        assert!(c.rpu_present_flag);
        assert!(c.el_present_flag);
        assert!(c.bl_present_flag);
        assert_eq!(c.dv_bl_signal_compatibility_id, 6);
        assert_eq!(c.box_type(), Some(*b"dvcC"));
        assert_eq!(c.validate(), Ok(()));
        assert_eq!(write(&c).unwrap(), b);
    }

    #[test]
    fn profile_20_dvcc_round_trips() {
        // Version 3.0, profile 20 (0010100), level 13 (001101), rpu 1, el 0, bl 1:
        // 0010100 001101 1 0 1 = 0010 1000 0110 1101 = 28 6D.
        let mut b = P84;
        b[0] = 3;
        b[2] = 0x28;
        b[3] = 0x6D;
        let c = parse(&b).unwrap();
        assert_eq!((c.dv_version_major, c.dv_profile, c.dv_level), (3, 20, 13));
        assert_eq!(c.box_type(), Some(*b"dvcC"));
        assert_eq!(c.validate(), Ok(()));
        assert_eq!(write(&c).unwrap(), b);
        let mut one = c;
        one.dv_version_major = 1;
        assert_eq!(one.validate(), Err(Error::Unsupported(Reason::FieldRange)));
    }

    #[test]
    fn dvwc_payload_parses() {
        // The payload of a `dvwC` box has the same layout; a profile over 10 has no box type.
        let mut b = P84;
        b[2] = 0x1E;
        let c = parse(&b).unwrap();
        assert_eq!(c.dv_profile, 15);
        assert_eq!(c.box_type(), None);
        assert_eq!(write(&c).unwrap(), b);
    }

    #[test]
    fn feature_flag_0_and_reserved_bits_round_trip() {
        let mut b = P84;
        b[4] |= 0x02;
        b[5] = 0x01;
        b[6] = 0xAA;
        b[23] = 0x55;
        let c = parse(&b).unwrap();
        assert!(c.dolby_vision_2());
        assert_eq!(c.dv_feature_flags, 0x201);
        assert_eq!(c.reserved[0], 0xAA);
        assert_eq!(c.reserved[17], 0x55);
        assert_eq!(write(&c).unwrap(), b);
        assert!(c.validate().is_err());
        let mut only = parse(&P84).unwrap();
        only.dv_feature_flags = 0x200;
        assert!(only.dolby_vision_2());
        assert_eq!(only.validate(), Ok(()));
    }

    #[test]
    fn parse_wants_24_bytes() {
        assert_eq!(parse(&P84[..23]), Err(Error::TRUNCATED));
        assert_eq!(parse(&[]), Err(Error::TRUNCATED));
        let mut long = P84.to_vec();
        long.push(0);
        assert_eq!(parse(&long), Err(Error::Malformed(Reason::TooLarge)));
    }

    #[test]
    fn write_refuses_wide_fields() {
        let ok = parse(&P84).unwrap();
        let mut c = ok;
        c.dv_profile = 128;
        assert_eq!(write(&c), Err(Error::FIELD_RANGE));
        let mut c = ok;
        c.dv_level = 64;
        assert_eq!(write(&c), Err(Error::FIELD_RANGE));
        let mut c = ok;
        c.dv_bl_signal_compatibility_id = 16;
        assert_eq!(write(&c), Err(Error::FIELD_RANGE));
        let mut c = ok;
        c.dv_md_compression = 4;
        assert_eq!(write(&c), Err(Error::FIELD_RANGE));
        let mut c = ok;
        c.dv_feature_flags = 0x400;
        assert_eq!(write(&c), Err(Error::FIELD_RANGE));
        c.dv_feature_flags = 0x3FF;
        assert!(write(&c).is_ok());
    }

    #[test]
    fn validate_rules() {
        let bad = Err(Error::Unsupported(Reason::FieldRange));
        let ok = parse(&P84).unwrap();
        assert_eq!(ok.validate(), Ok(()));
        let mut c = ok;
        c.dv_version_major = 2;
        assert_eq!(c.validate(), bad);
        let mut c = ok;
        c.dv_version_minor = 1;
        assert_eq!(c.validate(), bad);
        let mut c = ok;
        c.dv_md_compression = 2;
        assert_eq!(c.validate(), bad);
        // Compression 1 and 3 are fine for profile 8, not for profiles up to 7.
        let mut c = ok;
        c.dv_md_compression = 1;
        assert_eq!(c.validate(), Ok(()));
        c.dv_md_compression = 3;
        assert_eq!(c.validate(), Ok(()));
        c.dv_profile = 7;
        assert_eq!(c.validate(), bad);
        let mut c = ok;
        c.dv_feature_flags = 0x100;
        assert_eq!(c.validate(), bad);
        c.dv_feature_flags = 0x001;
        assert_eq!(c.validate(), bad);
        let mut c = ok;
        c.reserved[9] = 1;
        assert_eq!(c.validate(), bad);
        // Profile 20 wants version 3.
        let mut c = ok;
        c.dv_profile = 20;
        assert_eq!(c.validate(), bad);
    }

    #[test]
    fn box_types() {
        let mut c = parse(&P84).unwrap();
        for p in [0, 5, 7, 20] {
            c.dv_profile = p;
            assert_eq!(c.box_type(), Some(*b"dvcC"), "profile {p}");
        }
        for p in [8, 9, 10] {
            c.dv_profile = p;
            assert_eq!(c.box_type(), Some(*b"dvvC"), "profile {p}");
        }
        for p in [11, 15, 19, 21, 127] {
            c.dv_profile = p;
            assert_eq!(c.box_type(), None, "profile {p}");
        }
    }

    #[test]
    fn levels_of_common_streams() {
        assert_eq!(lvl(1280, 720, 24, 1), Ok(1));
        assert_eq!(lvl(1920, 1080, 24, 1), Ok(3));
        assert_eq!(lvl(1920, 1080, 30, 1), Ok(4));
        assert_eq!(lvl(3840, 2160, 60, 1), Ok(9));
        assert_eq!(lvl(3840, 2160, 120, 1), Ok(10));
        assert_eq!(lvl(7680, 4320, 60, 1), Ok(12));
        assert_eq!(lvl(7680, 4320, 120, 1), Ok(13));
    }

    #[test]
    fn level_rate_fractions() {
        // 3840 x 2160 at 24000/1001 is 198,866,733.3 pixels per second: level 6 (199,065,600).
        assert_eq!(lvl(3840, 2160, 24000, 1001), Ok(6));
        assert_eq!(lvl(1920, 1080, 24000, 1001), Ok(3));
        assert_eq!(lvl(1280, 720, 24000, 1001), Ok(1));
        // The rate that gives exactly the level 1 limit is level 1; half a pixel over it is
        // rounded up to one pixel over, so level 2.
        assert_eq!(lvl(1280, 720, 44_236_800, 1_843_200), Ok(1));
        assert_eq!(lvl(1280, 720, 44_236_801, 1_843_200), Ok(2));
    }

    #[test]
    fn level_refusals() {
        let range = Err(Error::FIELD_RANGE);
        assert_eq!(lvl(1920, 1080, 24, 0), range);
        assert_eq!(lvl(3840, 2160, 0, 1), range);
        assert_eq!(lvl(0, 1080, 24, 1), range);
        assert_eq!(lvl(1920, 0, 24, 1), range);
        let big = Err(Error::Unsupported(Reason::TooLarge));
        assert_eq!(lvl(7681, 100, 1, 1), big);
        assert_eq!(lvl(7680, 4320, 121, 1), big);
        assert_eq!(lvl(u32::MAX, u32::MAX, u32::MAX, 1), big);
    }

    /// FFmpeg n9.1 `dv_levels` (libavcodec/dovi_rpuenc.c): pixel rate, width, main tier and high
    /// tier, for levels 1 to 13.
    const FFMPEG: [(u64, u64, u64, u64); 13] = [
        (1280 * 720 * 24, 1280, 20, 50),
        (1280 * 720 * 30, 1280, 20, 50),
        (1920 * 1080 * 24, 1920, 20, 70),
        (1920 * 1080 * 30, 2560, 20, 70),
        (1920 * 1080 * 60, 3840, 20, 70),
        (3840 * 2160 * 24, 3840, 25, 130),
        (3840 * 2160 * 30, 3840, 25, 130),
        (3840 * 2160 * 48, 3840, 40, 130),
        (3840 * 2160 * 60, 3840, 40, 130),
        (3840 * 2160 * 120, 3840, 60, 240),
        (3840 * 2160 * 120, 7680, 60, 240),
        (7680 * 4320 * 60, 7680, 120, 450),
        (7680 * 4320 * 120, 7680, 240, 800),
    ];

    #[test]
    fn table_matches_ffmpeg_except_level_12_high_tier() {
        let names = ["rate", "width", "main", "high"];
        let mut diffs = Vec::new();
        for (l, f) in LEVELS.iter().zip(FFMPEG) {
            let width = u64::from(l.max_width);
            let main = u64::from(l.main_tier_mbps);
            let high = u64::from(l.high_tier_mbps);
            let ours = [l.max_pixel_rate, width, main, high];
            let theirs = [f.0, f.1, f.2, f.3];
            for ((o, t), name) in ours.into_iter().zip(theirs).zip(names) {
                if o != t {
                    diffs.push((l.level, name, o, t));
                }
            }
        }
        // Dolby's table says 480 Mbit/s, FFmpeg 450.
        assert_eq!(diffs, [(12, "high", 480, 450)]);
        for (i, l) in LEVELS.iter().enumerate() {
            assert_eq!(usize::from(l.level), i + 1);
        }
    }

    #[test]
    fn cancelled_and_small_budget() {
        let l = limits();
        let flag = AtomicBool::new(true);
        assert_eq!(DoviConfig::parse(&P84, &l, &flag), Err(Error::Cancelled));
        let c = parse(&P84).unwrap();
        assert_eq!(c.write(&l, &flag), Err(Error::Cancelled));
        let tiny = Limits {
            max_alloc: 23,
            max_threads: 1,
        };
        let cancel = AtomicBool::new(false);
        assert_eq!(c.write(&tiny, &cancel), Err(Error::LimitExceeded));
    }
}
