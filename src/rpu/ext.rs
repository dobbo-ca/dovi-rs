// Ported from the dolby_vision crate (MIT, quietvoid, tag libdovi-3.4.0):
// src/rpu/extension_metadata/blocks/{mod,level1,level2,level3,level4,level5,level6,level8,
// level9,level10,level11,level254,level255,reserved}.rs.
//
// The extension blocks of the DM data. Unlike the crate, a block with a level this crate does
// not know is kept as raw bytes (`Reserved`), and the bytes of every block round-trip: the
// declared length, the zero padding bits and the order of the blocks are all kept.

use crate::bits::{BitReader, BitWriter};
use crate::error::{Error, Res, ensure};
use crate::limits::Budget;
use crate::rpu::dm::CmVersion;

/// Declares a block of fixed-width unsigned fields.
#[rustfmt::skip]
macro_rules! fixed_block {
    ($name:ident { $($field:ident: $ty:ty = $bits:expr),+ }) => {
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub struct $name {
            $(pub $field: $ty),+
        }

        impl $name {
            fn read(r: &mut BitReader) -> Res<Self> {
                Ok(Self {
                    $($field: r.read($bits)? as $ty),+
                })
            }

            fn write(&self, w: &mut BitWriter) -> Res<()> {
                $(w.write($bits, u64::from(self.$field))?;)+
                Ok(())
            }
        }
    };
}

// L1: min, max and average brightness of the frame.
#[rustfmt::skip]
fixed_block!(ExtMetadataBlockLevel1 { min_pq: u16 = 12, max_pq: u16 = 12, avg_pq: u16 = 12 });

// L3: level 1 offsets.
#[rustfmt::skip]
fixed_block!(ExtMetadataBlockLevel3 { min_pq_offset: u16 = 12, max_pq_offset: u16 = 12, avg_pq_offset: u16 = 12 });

// L4: temporal stability.
#[rustfmt::skip]
fixed_block!(ExtMetadataBlockLevel4 { anchor_pq: u16 = 12, anchor_power: u16 = 12 });

// L5: active area of the picture.
#[rustfmt::skip]
fixed_block!(ExtMetadataBlockLevel5 { active_area_left_offset: u16 = 13, active_area_right_offset: u16 = 13, active_area_top_offset: u16 = 13, active_area_bottom_offset: u16 = 13 });

// L6: ST 2086 fallback.
#[rustfmt::skip]
fixed_block!(ExtMetadataBlockLevel6 { max_display_mastering_luminance: u16 = 16, min_display_mastering_luminance: u16 = 16, max_content_light_level: u16 = 16, max_frame_average_light_level: u16 = 16 });

// L254: CM v4.0 marker.
#[rustfmt::skip]
fixed_block!(ExtMetadataBlockLevel254 { dm_mode: u8 = 8, dm_version_index: u8 = 8 });

// L255: display modes and debugging, CM v2.9.
#[rustfmt::skip]
fixed_block!(ExtMetadataBlockLevel255 { dm_run_mode: u8 = 8, dm_run_version: u8 = 8, dm_debug0: u8 = 8, dm_debug1: u8 = 8, dm_debug2: u8 = 8, dm_debug3: u8 = 8 });

fn r8(r: &mut BitReader) -> Res<u8> {
    Ok(r.read(8)? as u8)
}

fn r16(r: &mut BitReader, n: u32) -> Res<u16> {
    Ok(r.read(n)? as u16)
}

fn wr8(w: &mut BitWriter, v: u8) -> Res<()> {
    w.write(8, u64::from(v))
}

fn wr16(w: &mut BitWriter, n: u32, v: u16) -> Res<()> {
    w.write(n, u64::from(v))
}

/// Creative intent trim per target display peak brightness (CM v2.9).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtMetadataBlockLevel2 {
    pub target_max_pq: u16,
    pub trim_slope: u16,
    pub trim_offset: u16,
    pub trim_power: u16,
    pub trim_chroma_weight: u16,
    pub trim_saturation_gain: u16,
    /// 13 bits on the wire; only -1 and 0 to 4095 are accepted.
    pub ms_weight: i16,
}

impl ExtMetadataBlockLevel2 {
    fn read(r: &mut BitReader) -> Res<Self> {
        let target_max_pq = r16(r, 12)?;
        let trim_slope = r16(r, 12)?;
        let trim_offset = r16(r, 12)?;
        let trim_power = r16(r, 12)?;
        let trim_chroma_weight = r16(r, 12)?;
        let trim_saturation_gain = r16(r, 12)?;
        let ms_weight = match r.read(13)? {
            v @ 0..=4095 => v as i16,
            8191 => -1,
            _ => return Err(Error::FIELD_RANGE),
        };
        Ok(Self {
            target_max_pq,
            trim_slope,
            trim_offset,
            trim_power,
            trim_chroma_weight,
            trim_saturation_gain,
            ms_weight,
        })
    }

    fn write(&self, w: &mut BitWriter) -> Res<()> {
        let ms_weight = match self.ms_weight {
            -1 => 8191,
            0..=4095 => self.ms_weight as u64,
            _ => return Err(Error::FIELD_RANGE),
        };
        wr16(w, 12, self.target_max_pq)?;
        wr16(w, 12, self.trim_slope)?;
        wr16(w, 12, self.trim_offset)?;
        wr16(w, 12, self.trim_power)?;
        wr16(w, 12, self.trim_chroma_weight)?;
        wr16(w, 12, self.trim_saturation_gain)?;
        w.write(13, ms_weight)
    }
}

/// Creative intent trim per target display (CM v4.0).
///
/// `length` is 10, 12, 13, 19 or 25 bytes. The fields past the length are zero and not written.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExtMetadataBlockLevel8 {
    pub length: u64,
    pub target_display_index: u8,
    pub trim_slope: u16,
    pub trim_offset: u16,
    pub trim_power: u16,
    pub trim_chroma_weight: u16,
    pub trim_saturation_gain: u16,
    pub ms_weight: u16,
    pub target_mid_contrast: u16,
    pub clip_trim: u16,
    pub saturation_vector_field0: u8,
    pub saturation_vector_field1: u8,
    pub saturation_vector_field2: u8,
    pub saturation_vector_field3: u8,
    pub saturation_vector_field4: u8,
    pub saturation_vector_field5: u8,
    pub hue_vector_field0: u8,
    pub hue_vector_field1: u8,
    pub hue_vector_field2: u8,
    pub hue_vector_field3: u8,
    pub hue_vector_field4: u8,
    pub hue_vector_field5: u8,
}

impl ExtMetadataBlockLevel8 {
    fn read(r: &mut BitReader, length: u64) -> Res<Self> {
        let mut b = Self {
            length,
            target_display_index: r8(r)?,
            trim_slope: r16(r, 12)?,
            trim_offset: r16(r, 12)?,
            trim_power: r16(r, 12)?,
            trim_chroma_weight: r16(r, 12)?,
            trim_saturation_gain: r16(r, 12)?,
            ms_weight: r16(r, 12)?,
            ..Default::default()
        };
        if length > 10 {
            b.target_mid_contrast = r16(r, 12)?;
        }
        if length > 12 {
            b.clip_trim = r16(r, 12)?;
        }
        if length > 13 {
            b.saturation_vector_field0 = r8(r)?;
            b.saturation_vector_field1 = r8(r)?;
            b.saturation_vector_field2 = r8(r)?;
            b.saturation_vector_field3 = r8(r)?;
            b.saturation_vector_field4 = r8(r)?;
            b.saturation_vector_field5 = r8(r)?;
        }
        if length > 19 {
            b.hue_vector_field0 = r8(r)?;
            b.hue_vector_field1 = r8(r)?;
            b.hue_vector_field2 = r8(r)?;
            b.hue_vector_field3 = r8(r)?;
            b.hue_vector_field4 = r8(r)?;
            b.hue_vector_field5 = r8(r)?;
        }
        Ok(b)
    }

    fn write(&self, w: &mut BitWriter) -> Res<()> {
        wr8(w, self.target_display_index)?;
        wr16(w, 12, self.trim_slope)?;
        wr16(w, 12, self.trim_offset)?;
        wr16(w, 12, self.trim_power)?;
        wr16(w, 12, self.trim_chroma_weight)?;
        wr16(w, 12, self.trim_saturation_gain)?;
        wr16(w, 12, self.ms_weight)?;
        if self.length > 10 {
            wr16(w, 12, self.target_mid_contrast)?;
        }
        if self.length > 12 {
            wr16(w, 12, self.clip_trim)?;
        }
        if self.length > 13 {
            wr8(w, self.saturation_vector_field0)?;
            wr8(w, self.saturation_vector_field1)?;
            wr8(w, self.saturation_vector_field2)?;
            wr8(w, self.saturation_vector_field3)?;
            wr8(w, self.saturation_vector_field4)?;
            wr8(w, self.saturation_vector_field5)?;
        }
        if self.length > 19 {
            wr8(w, self.hue_vector_field0)?;
            wr8(w, self.hue_vector_field1)?;
            wr8(w, self.hue_vector_field2)?;
            wr8(w, self.hue_vector_field3)?;
            wr8(w, self.hue_vector_field4)?;
            wr8(w, self.hue_vector_field5)?;
        }
        Ok(())
    }
}

/// Source display primaries.
///
/// `length` is 1 or 17 bytes. The primaries are zero and not written when it is 1.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExtMetadataBlockLevel9 {
    pub length: u64,
    pub source_primary_index: u8,
    pub source_primary_red_x: u16,
    pub source_primary_red_y: u16,
    pub source_primary_green_x: u16,
    pub source_primary_green_y: u16,
    pub source_primary_blue_x: u16,
    pub source_primary_blue_y: u16,
    pub source_primary_white_x: u16,
    pub source_primary_white_y: u16,
}

impl ExtMetadataBlockLevel9 {
    fn read(r: &mut BitReader, length: u64) -> Res<Self> {
        let mut b = Self {
            length,
            source_primary_index: r8(r)?,
            ..Default::default()
        };
        if length > 1 {
            b.source_primary_red_x = r16(r, 16)?;
            b.source_primary_red_y = r16(r, 16)?;
            b.source_primary_green_x = r16(r, 16)?;
            b.source_primary_green_y = r16(r, 16)?;
            b.source_primary_blue_x = r16(r, 16)?;
            b.source_primary_blue_y = r16(r, 16)?;
            b.source_primary_white_x = r16(r, 16)?;
            b.source_primary_white_y = r16(r, 16)?;
        }
        Ok(b)
    }

    fn write(&self, w: &mut BitWriter) -> Res<()> {
        wr8(w, self.source_primary_index)?;
        if self.length > 1 {
            wr16(w, 16, self.source_primary_red_x)?;
            wr16(w, 16, self.source_primary_red_y)?;
            wr16(w, 16, self.source_primary_green_x)?;
            wr16(w, 16, self.source_primary_green_y)?;
            wr16(w, 16, self.source_primary_blue_x)?;
            wr16(w, 16, self.source_primary_blue_y)?;
            wr16(w, 16, self.source_primary_white_x)?;
            wr16(w, 16, self.source_primary_white_y)?;
        }
        Ok(())
    }
}

/// Custom target display.
///
/// `length` is 5 or 21 bytes. The primaries are zero and not written when it is 5.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExtMetadataBlockLevel10 {
    pub length: u64,
    pub target_display_index: u8,
    pub target_max_pq: u16,
    pub target_min_pq: u16,
    pub target_primary_index: u8,
    pub target_primary_red_x: u16,
    pub target_primary_red_y: u16,
    pub target_primary_green_x: u16,
    pub target_primary_green_y: u16,
    pub target_primary_blue_x: u16,
    pub target_primary_blue_y: u16,
    pub target_primary_white_x: u16,
    pub target_primary_white_y: u16,
}

impl ExtMetadataBlockLevel10 {
    fn read(r: &mut BitReader, length: u64) -> Res<Self> {
        let mut b = Self {
            length,
            target_display_index: r8(r)?,
            target_max_pq: r16(r, 12)?,
            target_min_pq: r16(r, 12)?,
            target_primary_index: r8(r)?,
            ..Default::default()
        };
        if length > 5 {
            b.target_primary_red_x = r16(r, 16)?;
            b.target_primary_red_y = r16(r, 16)?;
            b.target_primary_green_x = r16(r, 16)?;
            b.target_primary_green_y = r16(r, 16)?;
            b.target_primary_blue_x = r16(r, 16)?;
            b.target_primary_blue_y = r16(r, 16)?;
            b.target_primary_white_x = r16(r, 16)?;
            b.target_primary_white_y = r16(r, 16)?;
        }
        Ok(b)
    }

    fn write(&self, w: &mut BitWriter) -> Res<()> {
        wr8(w, self.target_display_index)?;
        wr16(w, 12, self.target_max_pq)?;
        wr16(w, 12, self.target_min_pq)?;
        wr8(w, self.target_primary_index)?;
        if self.length > 5 {
            wr16(w, 16, self.target_primary_red_x)?;
            wr16(w, 16, self.target_primary_red_y)?;
            wr16(w, 16, self.target_primary_green_x)?;
            wr16(w, 16, self.target_primary_green_y)?;
            wr16(w, 16, self.target_primary_blue_x)?;
            wr16(w, 16, self.target_primary_blue_y)?;
            wr16(w, 16, self.target_primary_white_x)?;
            wr16(w, 16, self.target_primary_white_y)?;
        }
        Ok(())
    }
}

/// Content type.
///
/// The three high bits of the second byte are reserved and must be zero, and so must
/// `reserved_byte3`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtMetadataBlockLevel11 {
    pub content_type: u8,
    pub whitepoint: u8,
    pub reference_mode_flag: bool,
    pub reserved_byte2: u8,
    pub reserved_byte3: u8,
}

impl ExtMetadataBlockLevel11 {
    fn read(r: &mut BitReader) -> Res<Self> {
        let content_type = r8(r)?;
        let byte1 = r8(r)?;
        let reserved_byte2 = r8(r)?;
        let reserved_byte3 = r8(r)?;
        let reserved_ok = (byte1 & 0xE0) == 0 && reserved_byte3 == 0;
        ensure(content_type <= 15 && reserved_ok)?;
        Ok(Self {
            content_type,
            whitepoint: byte1 & 0x0F,
            reference_mode_flag: (byte1 & 0x10) != 0,
            reserved_byte2,
            reserved_byte3,
        })
    }

    fn write(&self, w: &mut BitWriter) -> Res<()> {
        ensure(self.content_type <= 15 && self.whitepoint <= 15)?;
        ensure(self.reserved_byte3 == 0)?;
        wr8(w, self.content_type)?;
        let byte1 = (u8::from(self.reference_mode_flag) << 4) | self.whitepoint;
        wr8(w, byte1)?;
        wr8(w, self.reserved_byte2)?;
        wr8(w, self.reserved_byte3)
    }
}

/// A block of a level this crate does not know, kept as raw bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReservedExtMetadataBlock {
    /// Any level that is not one of the known ones.
    pub ext_block_level: u8,
    pub data: Vec<u8>,
}

impl ReservedExtMetadataBlock {
    fn read(r: &mut BitReader, b: &mut Budget, level: u8, len: usize) -> Res<Self> {
        let mut data = b.vec::<u8>(len)?;
        for _ in 0..len {
            data.push(r.read(8)? as u8);
        }
        Ok(Self {
            ext_block_level: level,
            data,
        })
    }

    fn write(&self, w: &mut BitWriter) -> Res<()> {
        ensure(!is_known_level(self.ext_block_level))?;
        for &v in &self.data {
            wr8(w, v)?;
        }
        Ok(())
    }
}

/// One extension block, in the order it was parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtMetadataBlock {
    Level1(ExtMetadataBlockLevel1),
    Level2(ExtMetadataBlockLevel2),
    Level3(ExtMetadataBlockLevel3),
    Level4(ExtMetadataBlockLevel4),
    Level5(ExtMetadataBlockLevel5),
    Level6(ExtMetadataBlockLevel6),
    Level8(ExtMetadataBlockLevel8),
    Level9(ExtMetadataBlockLevel9),
    Level10(ExtMetadataBlockLevel10),
    Level11(ExtMetadataBlockLevel11),
    Level254(ExtMetadataBlockLevel254),
    Level255(ExtMetadataBlockLevel255),
    Reserved(ReservedExtMetadataBlock),
}

/// The levels with a typed block.
pub(crate) fn is_known_level(level: u8) -> bool {
    matches!(level, 1..=6 | 8..=11 | 254 | 255)
}

/// The byte lengths a known level allows.
fn lengths(level: u8) -> Option<&'static [u64]> {
    match level {
        1 | 3 => Some(&[5]),
        2 => Some(&[11]),
        4 => Some(&[3]),
        5 => Some(&[7]),
        6 => Some(&[8]),
        8 => Some(&[10, 12, 13, 19, 25]),
        9 => Some(&[1, 17]),
        10 => Some(&[5, 21]),
        11 => Some(&[4]),
        254 => Some(&[2]),
        255 => Some(&[6]),
        _ => None,
    }
}

fn byte_bits(length: u64) -> Res<usize> {
    let bytes = usize::try_from(length).map_err(|_| Error::TRUNCATED)?;
    bytes.checked_mul(8).ok_or(Error::TRUNCATED)
}

impl ExtMetadataBlock {
    pub fn level(&self) -> u8 {
        match self {
            Self::Level1(_) => 1,
            Self::Level2(_) => 2,
            Self::Level3(_) => 3,
            Self::Level4(_) => 4,
            Self::Level5(_) => 5,
            Self::Level6(_) => 6,
            Self::Level8(_) => 8,
            Self::Level9(_) => 9,
            Self::Level10(_) => 10,
            Self::Level11(_) => 11,
            Self::Level254(_) => 254,
            Self::Level255(_) => 255,
            Self::Reserved(b) => b.ext_block_level,
        }
    }

    /// The payload length in bytes, as written in the block header.
    fn length(&self) -> u64 {
        match self {
            Self::Level1(_) | Self::Level3(_) => 5,
            Self::Level2(_) => 11,
            Self::Level4(_) => 3,
            Self::Level5(_) => 7,
            Self::Level6(_) => 8,
            Self::Level8(b) => b.length,
            Self::Level9(b) => b.length,
            Self::Level10(b) => b.length,
            Self::Level11(_) => 4,
            Self::Level254(_) => 2,
            Self::Level255(_) => 6,
            Self::Reserved(b) => b.data.len() as u64,
        }
    }

    /// Reads `ext_block_length`, `ext_block_level`, the fields and the zero padding bits.
    pub(crate) fn parse(r: &mut BitReader, b: &mut Budget, cm: CmVersion) -> Res<Self> {
        let length = r.ue()?;
        let level = r.read(8)? as u8;
        let total = byte_bits(length)?;
        if total > r.bits_left() {
            return Err(Error::TRUNCATED);
        }
        if is_known_level(level) && !cm.allows(level) {
            return Err(Error::FIELD_RANGE);
        }
        if !lengths(level).is_none_or(|ok| ok.contains(&length)) {
            return Err(Error::EXT_LENGTH);
        }
        let start = r.bits_left();
        let block = match level {
            1 => Self::Level1(ExtMetadataBlockLevel1::read(r)?),
            2 => Self::Level2(ExtMetadataBlockLevel2::read(r)?),
            3 => Self::Level3(ExtMetadataBlockLevel3::read(r)?),
            4 => Self::Level4(ExtMetadataBlockLevel4::read(r)?),
            5 => Self::Level5(ExtMetadataBlockLevel5::read(r)?),
            6 => Self::Level6(ExtMetadataBlockLevel6::read(r)?),
            8 => Self::Level8(ExtMetadataBlockLevel8::read(r, length)?),
            9 => Self::Level9(ExtMetadataBlockLevel9::read(r, length)?),
            10 => Self::Level10(ExtMetadataBlockLevel10::read(r, length)?),
            11 => Self::Level11(ExtMetadataBlockLevel11::read(r)?),
            254 => Self::Level254(ExtMetadataBlockLevel254::read(r)?),
            255 => Self::Level255(ExtMetadataBlockLevel255::read(r)?),
            _ => Self::Reserved(ReservedExtMetadataBlock::read(r, b, level, total / 8)?),
        };
        // ext_dm_alignment_zero_bit
        let used = start.saturating_sub(r.bits_left());
        let pad = total.checked_sub(used).ok_or(Error::FIELD_RANGE)?;
        ensure(r.read(pad as u32)? == 0)?;
        Ok(block)
    }

    pub(crate) fn write(&self, w: &mut BitWriter) -> Res<()> {
        let length = self.length();
        if !lengths(self.level()).is_none_or(|ok| ok.contains(&length)) {
            return Err(Error::EXT_LENGTH);
        }
        let total = byte_bits(length)?;
        w.ue(length)?;
        w.write(8, u64::from(self.level()))?;
        let start = w.bit_len();
        match self {
            Self::Level1(b) => b.write(w)?,
            Self::Level2(b) => b.write(w)?,
            Self::Level3(b) => b.write(w)?,
            Self::Level4(b) => b.write(w)?,
            Self::Level5(b) => b.write(w)?,
            Self::Level6(b) => b.write(w)?,
            Self::Level8(b) => b.write(w)?,
            Self::Level9(b) => b.write(w)?,
            Self::Level10(b) => b.write(w)?,
            Self::Level11(b) => b.write(w)?,
            Self::Level254(b) => b.write(w)?,
            Self::Level255(b) => b.write(w)?,
            Self::Reserved(b) => b.write(w)?,
        }
        let used = w.bit_len().saturating_sub(start);
        let pad = total.checked_sub(used).ok_or(Error::FIELD_RANGE)?;
        w.write(pad as u32, 0)
    }
}
