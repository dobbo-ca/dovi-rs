// Ported from the dolby_vision crate (MIT, quietvoid, tag libdovi-3.4.0):
// src/rpu/rpu_data_header.rs.
//
// The 0x19 prefix byte is not part of the header here; `Rpu` reads and writes it.

use crate::bits::{BitReader, BitWriter};
use crate::error::{Error, Reason, Res, ensure};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RpuDataHeader {
    /// Must be 2.
    pub rpu_type: u8,
    pub rpu_format: u16,
    pub vdr_rpu_profile: u8,
    pub vdr_rpu_level: u8,
    pub vdr_seq_info_present_flag: bool,
    pub chroma_resampling_explicit_filter_flag: bool,
    pub coefficient_data_type: u8,
    pub coefficient_log2_denom: u64,
    pub vdr_rpu_normalized_idc: u8,
    pub bl_video_full_range_flag: bool,
    pub bl_bit_depth_minus8: u64,
    pub el_bit_depth_minus8: u64,
    /// Extended base layer inverse mapping indicator.
    pub ext_mapping_idc_0_4: u8,
    /// Reserved.
    pub ext_mapping_idc_5_7: u8,
    pub vdr_bit_depth_minus8: u64,
    pub spatial_resampling_filter_flag: bool,
    /// 1 marks compressed DM data, which is refused.
    pub reserved_zero_3bits: u8,
    pub el_spatial_resampling_filter_flag: bool,
    pub disable_residual_flag: bool,
    pub vdr_dm_metadata_present_flag: bool,
    pub use_prev_vdr_rpu_flag: bool,
    pub prev_vdr_rpu_id: u64,
}

impl RpuDataHeader {
    pub(crate) fn parse(r: &mut BitReader) -> Res<Self> {
        let rpu_type = r.read(6)? as u8;
        if rpu_type != 2 {
            return Err(Error::Unsupported(Reason::RpuType));
        }
        let mut h = Self {
            rpu_type,
            rpu_format: r.read(11)? as u16,
            vdr_rpu_profile: r.read(4)? as u8,
            vdr_rpu_level: r.read(4)? as u8,
            vdr_seq_info_present_flag: r.read_bool()?,
            ..Default::default()
        };
        if h.vdr_seq_info_present_flag {
            h.chroma_resampling_explicit_filter_flag = r.read_bool()?;
            h.coefficient_data_type = r.read(2)? as u8;
            if h.coefficient_data_type == 0 {
                h.coefficient_log2_denom = r.ue()?;
            }
            h.vdr_rpu_normalized_idc = r.read(2)? as u8;
            h.bl_video_full_range_flag = r.read_bool()?;
            if (h.rpu_format & 0x700) == 0 {
                h.bl_bit_depth_minus8 = r.ue()?;
                // The low 8 bits are the EL bit depth, the next 8 the extended mapping idc.
                let el = r.ue()?;
                ensure((el >> 16) == 0)?;
                h.el_bit_depth_minus8 = el & 0xFF;
                let ext = ((el >> 8) & 0xFF) as u8;
                h.ext_mapping_idc_0_4 = ext & 0x1F;
                h.ext_mapping_idc_5_7 = ext >> 5;
                h.vdr_bit_depth_minus8 = r.ue()?;
                h.spatial_resampling_filter_flag = r.read_bool()?;
                h.reserved_zero_3bits = r.read(3)? as u8;
                h.el_spatial_resampling_filter_flag = r.read_bool()?;
                h.disable_residual_flag = r.read_bool()?;
            }
            ensure(h.coefficient_data_type <= 1)?;
        }
        h.vdr_dm_metadata_present_flag = r.read_bool()?;
        h.use_prev_vdr_rpu_flag = r.read_bool()?;
        if h.use_prev_vdr_rpu_flag {
            h.prev_vdr_rpu_id = r.ue()?;
        }
        Ok(h)
    }

    pub(crate) fn write(&self, w: &mut BitWriter) -> Res<()> {
        w.write(6, u64::from(self.rpu_type))?;
        w.write(11, u64::from(self.rpu_format))?;
        w.write(4, u64::from(self.vdr_rpu_profile))?;
        w.write(4, u64::from(self.vdr_rpu_level))?;
        w.write_bool(self.vdr_seq_info_present_flag)?;
        if self.vdr_seq_info_present_flag {
            w.write_bool(self.chroma_resampling_explicit_filter_flag)?;
            w.write(2, u64::from(self.coefficient_data_type))?;
            if self.coefficient_data_type == 0 {
                w.ue(self.coefficient_log2_denom)?;
            }
            w.write(2, u64::from(self.vdr_rpu_normalized_idc))?;
            w.write_bool(self.bl_video_full_range_flag)?;
            if (self.rpu_format & 0x700) == 0 {
                w.ue(self.bl_bit_depth_minus8)?;
                let hi = u64::from(self.ext_mapping_idc_5_7) << 5;
                let ext = hi | u64::from(self.ext_mapping_idc_0_4);
                w.ue((ext << 8) | self.el_bit_depth_minus8)?;
                w.ue(self.vdr_bit_depth_minus8)?;
                w.write_bool(self.spatial_resampling_filter_flag)?;
                w.write(3, u64::from(self.reserved_zero_3bits))?;
                w.write_bool(self.el_spatial_resampling_filter_flag)?;
                w.write_bool(self.disable_residual_flag)?;
            }
        }
        w.write_bool(self.vdr_dm_metadata_present_flag)?;
        w.write_bool(self.use_prev_vdr_rpu_flag)?;
        if self.use_prev_vdr_rpu_flag {
            w.ue(self.prev_vdr_rpu_id)?;
        }
        Ok(())
    }

    /// The checks of the crate that bound the fields the later syntax depends on.
    pub(crate) fn validate(&self) -> Res<()> {
        ensure(self.rpu_type == 2)?;
        ensure(self.vdr_rpu_level == 0)?;
        ensure(self.vdr_seq_info_present_flag && (self.rpu_format & 0x700) == 0)?;
        ensure(self.bl_bit_depth_minus8 == 2)?;
        ensure(self.el_bit_depth_minus8 == 2)?;
        ensure(self.vdr_bit_depth_minus8 <= 6)?;
        ensure(self.coefficient_log2_denom <= 23)?;
        ensure(self.coefficient_data_type <= 1)?;
        ensure(self.ext_mapping_idc_0_4 <= 0x1F)?;
        ensure(self.ext_mapping_idc_5_7 <= 7)
    }

    /// The profile number of the crate: 0 (unknown), 4, 5, 7 or 8.
    pub fn dovi_profile(&self) -> u8 {
        let el_residual = self.el_spatial_resampling_filter_flag && !self.disable_residual_flag;
        match self.vdr_rpu_profile {
            0 if self.bl_video_full_range_flag => 5,
            1 if el_residual && self.vdr_bit_depth_minus8 == 4 => 7,
            1 if el_residual => 4,
            1 => 8,
            _ => 0,
        }
    }

    /// Whether the mapping carries the residual (NLQ) parameters.
    pub(crate) fn has_residual(&self) -> bool {
        (self.rpu_format & 0x700) == 0 && !self.disable_residual_flag
    }

    /// The width in bits of the coefficients: `coefficient_log2_denom`, or 32 for floats.
    pub fn coefficient_log2_denom_length(&self) -> u32 {
        if self.coefficient_data_type == 0 {
            self.coefficient_log2_denom.min(32) as u32
        } else {
            32
        }
    }
}
