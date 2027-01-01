// Ported from the dolby_vision crate (MIT, quietvoid, tag libdovi-3.4.0):
// src/rpu/dovi_rpu.rs and src/rpu/utils.rs (the CRC and the 0x80 terminator handling).

//! Dolby Vision RPU parse and write.
//!
//! An [`Rpu`] holds every syntax element in source order, so that [`Rpu::write`] of an
//! unmodified value gives the bytes it was parsed from: the extension blocks keep their order,
//! the declared block lengths and the zero padding bits, a block of an unknown level is kept as
//! raw bytes, the bytes between the DM data and the CRC are kept, and so are the zero bytes
//! after the 0x80 terminator.

pub mod dm;
pub mod ext;
pub mod header;
pub mod mapping;
pub mod nlq;

use crate::bits::{BitReader, BitWriter};
use crate::crc::crc32_mpeg2;
use crate::error::{Error, Reason, Res, ensure};
use crate::limits::{Budget, Limits, check_cancel};
use crate::rpu::dm::VdrDmData;
use crate::rpu::header::RpuDataHeader;
use crate::rpu::mapping::RpuDataMapping;
use std::sync::atomic::AtomicBool;

/// The components of the picture: Y, Cb and Cr.
pub const NUM_COMPONENTS: usize = 3;

/// One RPU is at most 64 KiB.
pub(crate) const MAX_RPU_BYTES: usize = 1 << 16;

/// The terminator after the CRC.
const FINAL_BYTE: u8 = 0x80;

/// `s[i]`, or the field range error.
pub(crate) fn at<T>(s: &[T], i: usize) -> Res<&T> {
    s.get(i).ok_or(Error::FIELD_RANGE)
}

/// The Dolby Vision profile, from the RPU header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    /// `vdr_rpu_profile` 0.
    P5,
    /// `vdr_rpu_profile` 1 with a residual (NLQ) layer.
    P7,
    /// `vdr_rpu_profile` 1 without a residual layer (8.1, 8.4 and the others).
    P8,
}

/// A parsed RPU.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rpu {
    pub header: RpuDataHeader,
    /// Absent when `header.use_prev_vdr_rpu_flag` is set.
    pub rpu_data_mapping: Option<RpuDataMapping>,
    /// Present exactly when `header.vdr_dm_metadata_present_flag` is set.
    pub vdr_dm_data: Option<VdrDmData>,
    /// The whole bytes between the DM data and the CRC that no syntax element covers, if any.
    pub remaining: Option<Vec<u8>>,
    /// The CRC-32 as parsed. `write` computes a fresh one and ignores this field.
    pub rpu_data_crc32: u32,
    /// The zero bytes after the 0x80 terminator.
    pub trailing_zeroes: usize,
}

/// The profile number of the crate, if this crate handles it.
fn checked_profile(h: &RpuDataHeader) -> Res<u8> {
    match h.dovi_profile() {
        p @ (5 | 7 | 8) => Ok(p),
        4 => Err(Error::Unsupported(Reason::FieldRange)),
        _ => Err(Error::FIELD_RANGE),
    }
}

impl Rpu {
    /// Parses an RPU that starts with 0x19 and has no emulation prevention bytes.
    ///
    /// Zero bytes after the 0x80 terminator are accepted and kept. The CRC-32 is checked.
    pub fn parse(payload: &[u8], limits: &Limits, cancel: &AtomicBool) -> Result<Rpu, Error> {
        check_cancel(cancel)?;
        if payload.len() > MAX_RPU_BYTES {
            return Err(Error::LimitExceeded);
        }
        let mut budget = Budget::new(limits);
        let trailing_zeroes = payload.iter().rev().take_while(|b| **b == 0).count();
        let end = payload.len().saturating_sub(trailing_zeroes);
        let body = payload.get(..end).ok_or(Error::TRUNCATED)?;
        let first = body.first().ok_or(Error::TRUNCATED)?;
        if *first != 0x19 {
            return Err(Error::Malformed(Reason::Prefix));
        }
        // The prefix, one byte of data at least, the CRC-32 and the terminator.
        if end < 7 {
            return Err(Error::TRUNCATED);
        }
        let (data, tail) = body.split_at_checked(end - 5).ok_or(Error::TRUNCATED)?;
        let (crc_bytes, terminator) = tail.split_at_checked(4).ok_or(Error::TRUNCATED)?;
        if terminator != [FINAL_BYTE] {
            return Err(Error::Malformed(Reason::Terminator));
        }
        let crc_bytes = <[u8; 4]>::try_from(crc_bytes).map_err(|_| Error::TRUNCATED)?;
        let rpu_data_crc32 = u32::from_be_bytes(crc_bytes);
        let covered = data.get(1..).ok_or(Error::TRUNCATED)?;
        if crc32_mpeg2(covered) != rpu_data_crc32 {
            return Err(Error::Malformed(Reason::Crc));
        }

        let mut r = BitReader::new(covered);
        let header = RpuDataHeader::parse(&mut r)?;
        let profile = checked_profile(&header)?;
        header.validate()?;
        let mut rpu_data_mapping = None;
        if !header.use_prev_vdr_rpu_flag {
            let m = RpuDataMapping::parse(&mut r, &header, &mut budget, cancel)?;
            m.validate(profile)?;
            rpu_data_mapping = Some(m);
        }
        let mut vdr_dm_data = None;
        if header.vdr_dm_metadata_present_flag {
            let dm = VdrDmData::parse(&mut r, &header, &mut budget, cancel)?;
            dm.validate()?;
            vdr_dm_data = Some(dm);
        }
        // rpu_alignment_zero_bit
        while !r.byte_aligned() {
            ensure(!r.read_bool()?)?;
        }
        let n = r.bits_left() / 8;
        let mut remaining = None;
        if n > 0 {
            let mut bytes = budget.vec::<u8>(n)?;
            for _ in 0..n {
                bytes.push(r.read(8)? as u8);
            }
            remaining = Some(bytes);
        }
        Ok(Rpu {
            header,
            rpu_data_mapping,
            vdr_dm_data,
            remaining,
            rpu_data_crc32,
            trailing_zeroes,
        })
    }

    /// Writes the RPU: 0x19, the syntax elements, the alignment zeros, the bytes of
    /// `remaining`, a fresh CRC-32, 0x80 and `trailing_zeroes` zero bytes.
    pub fn write(&self, limits: &Limits, cancel: &AtomicBool) -> Result<Vec<u8>, Error> {
        check_cancel(cancel)?;
        let profile = checked_profile(&self.header)?;
        self.header.validate()?;
        let mut w = BitWriter::new(limits.max_alloc.min(MAX_RPU_BYTES));
        w.write(8, 0x19)?;
        self.header.write(&mut w)?;
        let has_mapping = self.rpu_data_mapping.is_some();
        ensure(has_mapping != self.header.use_prev_vdr_rpu_flag)?;
        if let Some(m) = &self.rpu_data_mapping {
            m.validate(profile)?;
            m.write(&mut w, &self.header, cancel)?;
        }
        let has_dm = self.vdr_dm_data.is_some();
        ensure(has_dm == self.header.vdr_dm_metadata_present_flag)?;
        if let Some(dm) = &self.vdr_dm_data {
            dm.validate()?;
            dm.write(&mut w, &self.header, cancel)?;
        }
        w.align()?;
        if let Some(bytes) = &self.remaining {
            // The parser reads an empty tail as none, and 2 or more tail bytes after DM data
            // without CM v4.0 as CM v4.0: such a value does not parse back the same.
            ensure(!bytes.is_empty())?;
            let dm = self.vdr_dm_data.as_ref();
            let no_v40 = dm.is_some_and(|d| d.cmv40_metadata.is_none());
            ensure(!(no_v40 && bytes.len() >= 2))?;
            for &b in bytes {
                w.write(8, u64::from(b))?;
            }
        }
        let covered = w.bytes().get(1..).ok_or(Error::TRUNCATED)?;
        let crc = crc32_mpeg2(covered);
        w.write(32, u64::from(crc))?;
        w.write(8, u64::from(FINAL_BYTE))?;
        for _ in 0..self.trailing_zeroes {
            w.write(8, 0)?;
        }
        Ok(w.into_bytes())
    }

    /// The profile, from the header: `vdr_rpu_profile` 0 is 5; 1 with `disable_residual_flag`
    /// is 8; 1 with a residual layer is 7.
    pub fn profile(&self) -> Profile {
        match self.header.dovi_profile() {
            5 => Profile::P5,
            7 => Profile::P7,
            _ => Profile::P8,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::rpu::dm::DmData;
    use crate::rpu::ext::*;
    use crate::rpu::mapping::*;
    use crate::rpu::nlq::RpuDataNlq;

    fn header(profile: u8) -> RpuDataHeader {
        let mut h = RpuDataHeader {
            rpu_type: 2,
            rpu_format: 18,
            vdr_rpu_profile: 1,
            vdr_seq_info_present_flag: true,
            coefficient_log2_denom: 23,
            vdr_rpu_normalized_idc: 1,
            bl_bit_depth_minus8: 2,
            el_bit_depth_minus8: 2,
            vdr_bit_depth_minus8: 4,
            disable_residual_flag: true,
            vdr_dm_metadata_present_flag: true,
            ..Default::default()
        };
        if profile == 5 {
            h.vdr_rpu_profile = 0;
            h.bl_video_full_range_flag = true;
        }
        if profile == 7 {
            h.el_spatial_resampling_filter_flag = true;
            h.disable_residual_flag = false;
        }
        h
    }

    fn poly_curve() -> DoviReshapingCurve {
        DoviReshapingCurve {
            num_pivots_minus2: 1,
            pivots: vec![0, 512, 1023],
            mapping_idc: DoviMappingMethod::Polynomial,
            polynomial: Some(DoviPolynomialCurve {
                poly_order_minus1: vec![0, 1],
                linear_interp_flag: vec![false, false],
                poly_coef_int: vec![vec![0, 1], vec![0, 1, -2]],
                poly_coef: vec![vec![0, 0], vec![5, 6, 7]],
            }),
            mmr: None,
        }
    }

    fn mmr_curve() -> DoviReshapingCurve {
        DoviReshapingCurve {
            num_pivots_minus2: 0,
            pivots: vec![0, 1023],
            mapping_idc: DoviMappingMethod::MMR,
            polynomial: None,
            mmr: Some(DoviMMRCurve {
                mmr_order_minus1: vec![2],
                mmr_constant_int: vec![-1],
                mmr_constant: vec![5],
                mmr_coef_int: vec![vec![vec![1, -2, 3, 0, 0, 0, -1]; 3]],
                mmr_coef: vec![vec![vec![7, 6, 5, 4, 3, 2, 1]; 3]],
            }),
        }
    }

    fn nlq_data() -> RpuDataNlq {
        RpuDataNlq {
            nlq_offset: [1, 2, 3],
            vdr_in_max_int: [1, 1, 1],
            vdr_in_max: [0, 5, 6],
            linear_deadzone_slope_int: [0, 1, 0],
            linear_deadzone_slope: [7, 8, 9],
            linear_deadzone_threshold_int: [2, 3, 4],
            linear_deadzone_threshold: [10, 11, 12],
        }
    }

    fn mapping(profile: u8) -> RpuDataMapping {
        let chroma = match profile {
            5 => poly_curve(),
            _ => mmr_curve(),
        };
        let mut m = RpuDataMapping {
            vdr_rpu_id: 0,
            mapping_color_space: 0,
            mapping_chroma_format_idc: 0,
            num_x_partitions_minus1: 0,
            num_y_partitions_minus1: 0,
            curves: [poly_curve(), chroma.clone(), chroma],
            nlq_method_idc: None,
            nlq_num_pivots_minus2: None,
            nlq_pred_pivot_value: None,
            nlq: None,
        };
        if profile == 7 {
            m.nlq_method_idc = Some(DoviNlqMethod::LinearDeadzone);
            m.nlq_num_pivots_minus2 = Some(0);
            m.nlq_pred_pivot_value = Some([0, 1023]);
            m.nlq = Some(nlq_data());
        }
        m
    }

    fn dm_data(blocks: Vec<ExtMetadataBlock>) -> DmData {
        DmData {
            ext_metadata_blocks: blocks,
        }
    }

    fn dm(v29: Vec<ExtMetadataBlock>, v40: Option<Vec<ExtMetadataBlock>>) -> VdrDmData {
        VdrDmData {
            affected_dm_metadata_id: 0,
            current_dm_metadata_id: 1,
            scene_refresh_flag: 1,
            ycc_to_rgb_coef0: 9574,
            ycc_to_rgb_coef4: -1540,
            ycc_to_rgb_offset0: 16_777_216,
            ycc_to_rgb_offset1: 134_217_728,
            rgb_to_lms_coef0: 7222,
            rgb_to_lms_coef8: 15962,
            signal_eotf: 65535,
            signal_bit_depth: 12,
            signal_full_range_flag: 1,
            source_min_pq: 7,
            source_max_pq: 3079,
            source_diagonal: 42,
            cmv29_metadata: Some(dm_data(v29)),
            cmv40_metadata: v40.map(dm_data),
            ..Default::default()
        }
    }

    pub(crate) fn l1() -> ExtMetadataBlock {
        ExtMetadataBlock::Level1(ExtMetadataBlockLevel1 {
            min_pq: 20,
            max_pq: 3000,
            avg_pq: 1200,
        })
    }

    fn l2(target_max_pq: u16, ms_weight: i16) -> ExtMetadataBlock {
        ExtMetadataBlock::Level2(ExtMetadataBlockLevel2 {
            target_max_pq,
            trim_slope: 2048,
            trim_offset: 2049,
            trim_power: 2050,
            trim_chroma_weight: 2051,
            trim_saturation_gain: 2052,
            ms_weight,
        })
    }

    fn l3() -> ExtMetadataBlock {
        ExtMetadataBlock::Level3(ExtMetadataBlockLevel3 {
            min_pq_offset: 2048,
            max_pq_offset: 2049,
            avg_pq_offset: 2050,
        })
    }

    fn l4() -> ExtMetadataBlock {
        ExtMetadataBlock::Level4(ExtMetadataBlockLevel4 {
            anchor_pq: 1000,
            anchor_power: 2000,
        })
    }

    fn l5() -> ExtMetadataBlock {
        ExtMetadataBlock::Level5(ExtMetadataBlockLevel5 {
            active_area_left_offset: 0,
            active_area_right_offset: 8191,
            active_area_top_offset: 140,
            active_area_bottom_offset: 140,
        })
    }

    fn l6() -> ExtMetadataBlock {
        ExtMetadataBlock::Level6(ExtMetadataBlockLevel6 {
            max_display_mastering_luminance: 1000,
            min_display_mastering_luminance: 1,
            max_content_light_level: 1000,
            max_frame_average_light_level: 400,
        })
    }

    fn l8(length: u64) -> ExtMetadataBlock {
        let mut b = ExtMetadataBlockLevel8 {
            length,
            target_display_index: 1,
            trim_slope: 2048,
            trim_offset: 2049,
            trim_power: 2050,
            trim_chroma_weight: 2051,
            trim_saturation_gain: 2052,
            ms_weight: 2053,
            ..Default::default()
        };
        if length > 10 {
            b.target_mid_contrast = 2054;
        }
        if length > 12 {
            b.clip_trim = 2055;
        }
        if length > 13 {
            b.saturation_vector_field0 = 1;
            b.saturation_vector_field3 = 4;
            b.saturation_vector_field5 = 6;
        }
        if length > 19 {
            b.hue_vector_field0 = 7;
            b.hue_vector_field2 = 9;
            b.hue_vector_field5 = 12;
        }
        ExtMetadataBlock::Level8(b)
    }

    fn l9(length: u64) -> ExtMetadataBlock {
        let mut b = ExtMetadataBlockLevel9 {
            length,
            source_primary_index: 1,
            ..Default::default()
        };
        if length > 1 {
            b.source_primary_index = 255;
            b.source_primary_red_x = 100;
            b.source_primary_red_y = 200;
            b.source_primary_green_x = 300;
            b.source_primary_green_y = 400;
            b.source_primary_blue_x = 500;
            b.source_primary_blue_y = 600;
            b.source_primary_white_x = 700;
            b.source_primary_white_y = 800;
        }
        ExtMetadataBlock::Level9(b)
    }

    fn l10(length: u64) -> ExtMetadataBlock {
        let mut b = ExtMetadataBlockLevel10 {
            length,
            target_display_index: 20,
            target_max_pq: 2081,
            target_min_pq: 7,
            target_primary_index: 2,
            ..Default::default()
        };
        if length > 5 {
            b.target_primary_index = 255;
            b.target_primary_red_x = 1;
            b.target_primary_red_y = 2;
            b.target_primary_green_x = 3;
            b.target_primary_green_y = 4;
            b.target_primary_blue_x = 5;
            b.target_primary_blue_y = 6;
            b.target_primary_white_x = 7;
            b.target_primary_white_y = 8;
        }
        ExtMetadataBlock::Level10(b)
    }

    fn l11() -> ExtMetadataBlock {
        ExtMetadataBlock::Level11(ExtMetadataBlockLevel11 {
            content_type: 1,
            whitepoint: 3,
            reference_mode_flag: true,
            reserved_byte2: 9,
            reserved_byte3: 0,
        })
    }

    fn l254() -> ExtMetadataBlock {
        ExtMetadataBlock::Level254(ExtMetadataBlockLevel254 {
            dm_mode: 0,
            dm_version_index: 2,
        })
    }

    fn l255() -> ExtMetadataBlock {
        ExtMetadataBlock::Level255(ExtMetadataBlockLevel255 {
            dm_run_mode: 1,
            dm_run_version: 2,
            dm_debug0: 3,
            dm_debug1: 4,
            dm_debug2: 5,
            dm_debug3: 6,
        })
    }

    fn reserved(level: u8, data: Vec<u8>) -> ExtMetadataBlock {
        ExtMetadataBlock::Reserved(ReservedExtMetadataBlock {
            ext_block_level: level,
            data,
        })
    }

    pub(crate) fn rpu(
        profile: u8,
        v29: Vec<ExtMetadataBlock>,
        v40: Option<Vec<ExtMetadataBlock>>,
    ) -> Rpu {
        Rpu {
            header: header(profile),
            rpu_data_mapping: Some(mapping(profile)),
            vdr_dm_data: Some(dm(v29, v40)),
            remaining: None,
            rpu_data_crc32: 0,
            trailing_zeroes: 0,
        }
    }

    fn sample_rpu() -> Rpu {
        let v40 = Some(vec![l254(), l8(25)]);
        rpu(8, vec![l1(), l2(2081, 2048), l5()], v40)
    }

    /// Writes, parses, compares and writes again; returns the bytes.
    fn round_trip(mut rpu: Rpu) -> Vec<u8> {
        let limits = Limits::default();
        let cancel = AtomicBool::new(false);
        let bytes = rpu.write(&limits, &cancel).unwrap();
        let parsed = Rpu::parse(&bytes, &limits, &cancel).unwrap();
        rpu.rpu_data_crc32 = parsed.rpu_data_crc32;
        assert_eq!(parsed, rpu);
        assert_eq!(parsed.write(&limits, &cancel).unwrap(), bytes);
        bytes
    }

    fn parse(bytes: &[u8]) -> Result<Rpu, Error> {
        Rpu::parse(bytes, &Limits::default(), &AtomicBool::new(false))
    }

    fn flip(bytes: &[u8], i: usize, bit: u32) -> Vec<u8> {
        let mut v = bytes.to_vec();
        v[i] ^= 1u8 << bit;
        v
    }

    /// Recomputes the CRC of a payload without trailing zeros.
    fn fix_crc(bytes: &mut [u8]) {
        let n = bytes.len();
        let crc = crc32_mpeg2(&bytes[1..n - 5]);
        bytes[n - 5..n - 1].copy_from_slice(&crc.to_be_bytes());
    }

    /// 0x19, the header only, then the alignment, a valid CRC and 0x80.
    fn header_only(h: &RpuDataHeader) -> Vec<u8> {
        let mut w = BitWriter::new(1024);
        w.write(8, 0x19).unwrap();
        h.write(&mut w).unwrap();
        w.align().unwrap();
        w.write(32, 0).unwrap();
        let mut bytes = w.into_bytes();
        bytes.push(0x80);
        fix_crc(&mut bytes);
        bytes
    }

    #[test]
    fn profile_5() {
        let r = rpu(5, vec![l1(), l5(), l6()], None);
        assert_eq!(r.profile(), Profile::P5);
        round_trip(r);
    }

    #[test]
    fn profile_7_with_nlq() {
        let r = rpu(7, vec![l1(), l5(), l6()], None);
        assert_eq!(r.profile(), Profile::P7);
        let bytes = round_trip(r);
        let nlq = parse(&bytes).unwrap().rpu_data_mapping.unwrap().nlq;
        assert_eq!(nlq, Some(nlq_data()));
    }

    #[test]
    fn profile_8_level_1_to_8_and_255() {
        let mut v29 = vec![l5(), l1(), l2(2081, -1), l2(3079, 2048)];
        v29.extend([l4(), l6(), l255()]);
        let v40 = vec![l254(), l3(), l8(10), l8(12), l8(13), l8(19), l8(25)];
        let r = rpu(8, v29, Some(v40));
        assert_eq!(r.profile(), Profile::P8);
        round_trip(r);
    }

    #[test]
    fn profile_8_level_9_to_11_and_unknown() {
        let mut v40 = vec![l9(1), l10(5), l10(21), l11(), l254()];
        v40.push(reserved(7, vec![1, 2, 3]));
        round_trip(rpu(8, vec![l1()], Some(v40)));
    }

    #[test]
    fn profile_8_level_9_long_and_unknown_in_v29() {
        let v29 = vec![l1(), reserved(200, vec![0xAA; 4])];
        round_trip(rpu(8, v29, Some(vec![l9(17), l254()])));
    }

    #[test]
    fn profile_8_without_cm_v40() {
        round_trip(rpu(8, vec![], None));
    }

    #[test]
    fn short_tail_after_cm_v29_and_trailing_zeros_are_kept() {
        let mut r = rpu(8, vec![l1(), l5()], None);
        r.remaining = Some(vec![0xAB]);
        r.trailing_zeroes = 3;
        let bytes = round_trip(r);
        assert!(bytes.ends_with(&[0x80, 0, 0, 0]));
        let parsed = parse(&bytes).unwrap();
        assert_eq!(parsed.remaining, Some(vec![0xAB]));
        assert!(parsed.vdr_dm_data.unwrap().cmv40_metadata.is_none());
    }

    #[test]
    fn tail_without_mapping_and_dm_is_kept() {
        let mut h = header(8);
        h.use_prev_vdr_rpu_flag = true;
        h.prev_vdr_rpu_id = 3;
        h.vdr_dm_metadata_present_flag = false;
        round_trip(Rpu {
            header: h,
            rpu_data_mapping: None,
            vdr_dm_data: None,
            remaining: Some(vec![1, 2, 3]),
            rpu_data_crc32: 0,
            trailing_zeroes: 0,
        });
    }

    #[test]
    fn crc_bit_flips_are_crc_errors() {
        let bytes = round_trip(sample_rpu());
        let n = bytes.len();
        for i in n - 5..n - 1 {
            for bit in 0..8 {
                let flipped = flip(&bytes, i, bit);
                assert_eq!(parse(&flipped), Err(Error::Malformed(Reason::Crc)));
            }
        }
        // A bit of a field.
        let flipped = flip(&bytes, 5, 0);
        assert_eq!(parse(&flipped), Err(Error::Malformed(Reason::Crc)));
    }

    #[test]
    fn prefix_terminator_and_size_errors() {
        let bytes = round_trip(sample_rpu());
        let mut b = bytes.clone();
        b[0] = 0x18;
        assert_eq!(parse(&b), Err(Error::Malformed(Reason::Prefix)));
        let mut b = bytes.clone();
        let n = b.len();
        b[n - 1] = 0x81;
        assert_eq!(parse(&b), Err(Error::Malformed(Reason::Terminator)));
        assert_eq!(parse(&[]), Err(Error::TRUNCATED));
        assert_eq!(parse(&[0x19, 0x80]), Err(Error::TRUNCATED));
        assert_eq!(parse(&vec![0x19u8; 65_537]), Err(Error::LimitExceeded));
    }

    #[test]
    fn rpu_type_and_compressed_dm_are_unsupported() {
        let mut h = header(8);
        h.use_prev_vdr_rpu_flag = true;
        h.vdr_dm_metadata_present_flag = false;
        h.rpu_type = 1;
        let expected = Err(Error::Unsupported(Reason::RpuType));
        assert_eq!(parse(&header_only(&h)), expected);

        h.rpu_type = 2;
        h.vdr_dm_metadata_present_flag = true;
        h.reserved_zero_3bits = 1;
        let expected = Err(Error::Unsupported(Reason::CompressedDm));
        assert_eq!(parse(&header_only(&h)), expected);
        let mut r = rpu(8, vec![l1()], None);
        r.header.reserved_zero_3bits = 1;
        let limits = Limits::default();
        let written = r.write(&limits, &AtomicBool::new(false));
        assert_eq!(written, Err(Error::Unsupported(Reason::CompressedDm)));
    }

    #[test]
    fn profile_4_is_unsupported() {
        let mut h = header(8);
        h.use_prev_vdr_rpu_flag = true;
        h.vdr_dm_metadata_present_flag = false;
        h.el_spatial_resampling_filter_flag = true;
        h.disable_residual_flag = false;
        h.vdr_bit_depth_minus8 = 3;
        let expected = Err(Error::Unsupported(Reason::FieldRange));
        assert_eq!(parse(&header_only(&h)), expected);
    }

    #[test]
    fn truncation_at_every_byte_is_an_error() {
        let bytes = round_trip(sample_rpu());
        for len in 0..bytes.len() {
            let r = parse(&bytes[..len]);
            assert!(matches!(r, Err(Error::Malformed(_))), "len {len}: {r:?}");
        }
    }

    #[test]
    fn truncated_fields_under_a_valid_crc_are_malformed_or_exact() {
        let bytes = round_trip(sample_rpu());
        let covered = &bytes[1..bytes.len() - 5];
        let limits = Limits::default();
        let cancel = AtomicBool::new(false);
        for k in 0..covered.len() {
            let mut b = vec![0x19];
            b.extend_from_slice(&covered[..k]);
            b.extend_from_slice(&[0, 0, 0, 0, 0x80]);
            fix_crc(&mut b);
            match Rpu::parse(&b, &limits, &cancel) {
                Err(Error::Malformed(_)) => {}
                Ok(rpu) => assert_eq!(rpu.write(&limits, &cancel).unwrap(), b, "k {k}"),
                Err(e) => panic!("k {k}: {e:?}"),
            }
        }
    }

    #[test]
    fn one_bit_changes_never_panic_and_stay_exact() {
        let bytes = round_trip(sample_rpu());
        let limits = Limits::default();
        let cancel = AtomicBool::new(false);
        for i in 0..bytes.len() {
            for bit in 0..8 {
                let mut flipped = flip(&bytes, i, bit);
                fix_crc(&mut flipped);
                if let Ok(rpu) = Rpu::parse(&flipped, &limits, &cancel) {
                    assert_eq!(rpu.write(&limits, &cancel).unwrap(), flipped);
                }
            }
        }
    }

    #[test]
    fn cancel_flag_is_checked() {
        let bytes = round_trip(sample_rpu());
        let limits = Limits::default();
        let cancel = AtomicBool::new(true);
        assert_eq!(Rpu::parse(&bytes, &limits, &cancel), Err(Error::Cancelled));
        assert_eq!(sample_rpu().write(&limits, &cancel), Err(Error::Cancelled));
    }

    #[test]
    fn allocation_limit_is_checked() {
        let bytes = round_trip(sample_rpu());
        let limits = Limits {
            max_alloc: 0,
            max_threads: 1,
        };
        let cancel = AtomicBool::new(false);
        let parsed = Rpu::parse(&bytes, &limits, &cancel);
        assert_eq!(parsed, Err(Error::LimitExceeded));
        let written = sample_rpu().write(&limits, &cancel);
        assert_eq!(written, Err(Error::LimitExceeded));
    }

    #[test]
    fn inconsistent_values_are_refused_on_write() {
        let limits = Limits::default();
        let cancel = AtomicBool::new(false);
        let mut r = sample_rpu();
        r.rpu_data_mapping = None;
        assert_eq!(r.write(&limits, &cancel), Err(Error::FIELD_RANGE));
        let mut r = sample_rpu();
        r.vdr_dm_data = None;
        assert_eq!(r.write(&limits, &cancel), Err(Error::FIELD_RANGE));
        let mut r = rpu(8, vec![l3()], None);
        assert_eq!(r.write(&limits, &cancel), Err(Error::FIELD_RANGE));
        r.vdr_dm_data = Some(dm(vec![l1()], Some(vec![l254(), l254()])));
        assert_eq!(r.write(&limits, &cancel), Err(Error::FIELD_RANGE));
        r.vdr_dm_data = Some(dm(vec![l1()], Some(vec![l8(11), l254()])));
        assert_eq!(r.write(&limits, &cancel), Err(Error::EXT_LENGTH));
        let mut r = sample_rpu();
        r.remaining = Some(vec![]);
        assert_eq!(r.write(&limits, &cancel), Err(Error::FIELD_RANGE));
        let mut r = rpu(8, vec![l1()], None);
        r.remaining = Some(vec![1, 2]);
        assert_eq!(r.write(&limits, &cancel), Err(Error::FIELD_RANGE));
    }

    #[test]
    fn header_without_bit_depths_is_refused_on_write() {
        let limits = Limits::default();
        let cancel = AtomicBool::new(false);
        let bytes = round_trip(sample_rpu());
        let mut no_seq_info = parse(&bytes).unwrap();
        no_seq_info.header.vdr_seq_info_present_flag = false;
        let mut other_format = parse(&bytes).unwrap();
        other_format.header.rpu_format |= 0x100;
        for r in [no_seq_info, other_format] {
            let written = r.write(&limits, &cancel);
            let back = written.as_deref().map(parse);
            assert_eq!(written, Err(Error::FIELD_RANGE), "parsed back: {back:?}");
        }
    }
}
