// Ported from the dolby_vision crate (MIT, quietvoid, tag libdovi-3.4.0):
// src/rpu/vdr_dm_data.rs and src/rpu/extension_metadata/{mod,cmv29,cmv40}.rs.
//
// The DM data: the fixed fields, then the CM v2.9 extension blocks, then the CM v4.0 blocks if
// at least 16 bits (the size of the required L254 block) remain before the CRC. That last rule
// is the heuristic of the crate and is kept; shorter leftovers stay in `Rpu::remaining`.

use crate::bits::{BitReader, BitWriter};
use crate::error::{Error, Reason, Res, ensure};
use crate::limits::{Budget, check_cancel};
use crate::rpu::ext::ExtMetadataBlock;
use crate::rpu::header::RpuDataHeader;
use std::sync::atomic::AtomicBool;

/// The crate reads a CM v4.0 part if at least 56 bits remain, counting the 32 of the CRC and the
/// 8 of the terminator. Here the reader stops before them, so the limit is 16 bits.
const MIN_V40_BITS: usize = 16;

/// The version of the colour management of a list of extension blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CmVersion {
    V29,
    V40,
}

impl CmVersion {
    /// Whether a block of `level` belongs to this version.
    pub(crate) fn allows(self, level: u8) -> bool {
        match self {
            Self::V29 => matches!(level, 1 | 2 | 4 | 5 | 6 | 255),
            Self::V40 => matches!(level, 3 | 8..=11 | 254),
        }
    }
}

/// The most blocks of each level, per version.
const V29_MAX: [(u8, usize); 6] = [(1, 1), (2, 8), (4, 1), (5, 1), (6, 1), (255, 1)];
const V40_MAX: [(u8, usize); 6] = [(3, 1), (8, 5), (9, 1), (10, 4), (11, 1), (254, 1)];

/// The extension blocks of one colour management version, in the order they were parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DmData {
    pub ext_metadata_blocks: Vec<ExtMetadataBlock>,
}

impl DmData {
    fn parse(r: &mut BitReader, cm: CmVersion, b: &mut Budget, cancel: &AtomicBool) -> Res<Self> {
        let num_ext_blocks = r.ue()?;
        // dm_alignment_zero_bit
        while !r.byte_aligned() {
            ensure(!r.read_bool()?)?;
        }
        let n = usize::try_from(num_ext_blocks).map_err(|_| Error::TRUNCATED)?;
        // A block takes at least 9 bits.
        if n > r.bits_left() {
            return Err(Error::Malformed(Reason::TooLarge));
        }
        let mut blocks = b.vec::<ExtMetadataBlock>(n)?;
        for _ in 0..n {
            check_cancel(cancel)?;
            blocks.push(ExtMetadataBlock::parse(r, b, cm)?);
        }
        Ok(Self {
            ext_metadata_blocks: blocks,
        })
    }

    fn write(&self, w: &mut BitWriter, cancel: &AtomicBool) -> Res<()> {
        w.ue(self.ext_metadata_blocks.len() as u64)?;
        w.align()?;
        for block in &self.ext_metadata_blocks {
            check_cancel(cancel)?;
            block.write(w)?;
        }
        Ok(())
    }

    fn count(&self, level: u8) -> usize {
        let blocks = self.ext_metadata_blocks.iter();
        blocks.filter(|b| b.level() == level).count()
    }

    fn validate(&self, cm: CmVersion) -> Res<()> {
        for block in &self.ext_metadata_blocks {
            let typed = !matches!(block, ExtMetadataBlock::Reserved(_));
            ensure(!typed || cm.allows(block.level()))?;
        }
        let table = match cm {
            CmVersion::V29 => V29_MAX,
            CmVersion::V40 => V40_MAX,
        };
        for (level, max) in table {
            ensure(self.count(level) <= max)?;
        }
        ensure(cm == CmVersion::V29 || self.count(254) == 1)
    }
}

/// The DM data of the RPU.
///
/// `cmv29_metadata` is always present in a parsed value; `cmv40_metadata` is present when the
/// RPU has the CM v4.0 part.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VdrDmData {
    pub affected_dm_metadata_id: u64,
    pub current_dm_metadata_id: u64,
    pub scene_refresh_flag: u64,
    pub ycc_to_rgb_coef0: i16,
    pub ycc_to_rgb_coef1: i16,
    pub ycc_to_rgb_coef2: i16,
    pub ycc_to_rgb_coef3: i16,
    pub ycc_to_rgb_coef4: i16,
    pub ycc_to_rgb_coef5: i16,
    pub ycc_to_rgb_coef6: i16,
    pub ycc_to_rgb_coef7: i16,
    pub ycc_to_rgb_coef8: i16,
    pub ycc_to_rgb_offset0: u32,
    pub ycc_to_rgb_offset1: u32,
    pub ycc_to_rgb_offset2: u32,
    pub rgb_to_lms_coef0: i16,
    pub rgb_to_lms_coef1: i16,
    pub rgb_to_lms_coef2: i16,
    pub rgb_to_lms_coef3: i16,
    pub rgb_to_lms_coef4: i16,
    pub rgb_to_lms_coef5: i16,
    pub rgb_to_lms_coef6: i16,
    pub rgb_to_lms_coef7: i16,
    pub rgb_to_lms_coef8: i16,
    pub signal_eotf: u16,
    pub signal_eotf_param0: u16,
    pub signal_eotf_param1: u16,
    pub signal_eotf_param2: u32,
    pub signal_bit_depth: u8,
    pub signal_color_space: u8,
    pub signal_chroma_format: u8,
    pub signal_full_range_flag: u8,
    pub source_min_pq: u16,
    pub source_max_pq: u16,
    pub source_diagonal: u16,
    pub cmv29_metadata: Option<DmData>,
    pub cmv40_metadata: Option<DmData>,
}

fn ri16(r: &mut BitReader) -> Res<i16> {
    Ok(r.read(16)? as i16)
}

fn ru16(r: &mut BitReader, n: u32) -> Res<u16> {
    Ok(r.read(n)? as u16)
}

fn ru8(r: &mut BitReader, n: u32) -> Res<u8> {
    Ok(r.read(n)? as u8)
}

fn ru32(r: &mut BitReader) -> Res<u32> {
    Ok(r.read(32)? as u32)
}

fn wi16(w: &mut BitWriter, v: i16) -> Res<()> {
    w.write(16, u64::from(v as u16))
}

fn wu(w: &mut BitWriter, n: u32, v: impl Into<u64>) -> Res<()> {
    w.write(n, v.into())
}

/// The compressed form of the DM data is not handled.
fn check_not_compressed(h: &RpuDataHeader) -> Res<()> {
    if h.reserved_zero_3bits == 1 {
        return Err(Error::Unsupported(Reason::CompressedDm));
    }
    Ok(())
}

impl VdrDmData {
    pub(crate) fn parse(
        r: &mut BitReader,
        h: &RpuDataHeader,
        b: &mut Budget,
        cancel: &AtomicBool,
    ) -> Res<Self> {
        check_not_compressed(h)?;
        let mut dm = Self {
            affected_dm_metadata_id: r.ue()?,
            current_dm_metadata_id: r.ue()?,
            scene_refresh_flag: r.ue()?,
            ycc_to_rgb_coef0: ri16(r)?,
            ycc_to_rgb_coef1: ri16(r)?,
            ycc_to_rgb_coef2: ri16(r)?,
            ycc_to_rgb_coef3: ri16(r)?,
            ycc_to_rgb_coef4: ri16(r)?,
            ycc_to_rgb_coef5: ri16(r)?,
            ycc_to_rgb_coef6: ri16(r)?,
            ycc_to_rgb_coef7: ri16(r)?,
            ycc_to_rgb_coef8: ri16(r)?,
            ycc_to_rgb_offset0: ru32(r)?,
            ycc_to_rgb_offset1: ru32(r)?,
            ycc_to_rgb_offset2: ru32(r)?,
            rgb_to_lms_coef0: ri16(r)?,
            rgb_to_lms_coef1: ri16(r)?,
            rgb_to_lms_coef2: ri16(r)?,
            rgb_to_lms_coef3: ri16(r)?,
            rgb_to_lms_coef4: ri16(r)?,
            rgb_to_lms_coef5: ri16(r)?,
            rgb_to_lms_coef6: ri16(r)?,
            rgb_to_lms_coef7: ri16(r)?,
            rgb_to_lms_coef8: ri16(r)?,
            signal_eotf: ru16(r, 16)?,
            signal_eotf_param0: ru16(r, 16)?,
            signal_eotf_param1: ru16(r, 16)?,
            signal_eotf_param2: ru32(r)?,
            signal_bit_depth: ru8(r, 5)?,
            signal_color_space: ru8(r, 2)?,
            signal_chroma_format: ru8(r, 2)?,
            signal_full_range_flag: ru8(r, 2)?,
            source_min_pq: ru16(r, 12)?,
            source_max_pq: ru16(r, 12)?,
            source_diagonal: ru16(r, 10)?,
            ..Default::default()
        };
        dm.cmv29_metadata = Some(DmData::parse(r, CmVersion::V29, b, cancel)?);
        if r.bits_left() >= MIN_V40_BITS {
            dm.cmv40_metadata = Some(DmData::parse(r, CmVersion::V40, b, cancel)?);
        }
        Ok(dm)
    }

    pub(crate) fn write(
        &self,
        w: &mut BitWriter,
        h: &RpuDataHeader,
        cancel: &AtomicBool,
    ) -> Res<()> {
        check_not_compressed(h)?;
        w.ue(self.affected_dm_metadata_id)?;
        w.ue(self.current_dm_metadata_id)?;
        w.ue(self.scene_refresh_flag)?;
        wi16(w, self.ycc_to_rgb_coef0)?;
        wi16(w, self.ycc_to_rgb_coef1)?;
        wi16(w, self.ycc_to_rgb_coef2)?;
        wi16(w, self.ycc_to_rgb_coef3)?;
        wi16(w, self.ycc_to_rgb_coef4)?;
        wi16(w, self.ycc_to_rgb_coef5)?;
        wi16(w, self.ycc_to_rgb_coef6)?;
        wi16(w, self.ycc_to_rgb_coef7)?;
        wi16(w, self.ycc_to_rgb_coef8)?;
        wu(w, 32, self.ycc_to_rgb_offset0)?;
        wu(w, 32, self.ycc_to_rgb_offset1)?;
        wu(w, 32, self.ycc_to_rgb_offset2)?;
        wi16(w, self.rgb_to_lms_coef0)?;
        wi16(w, self.rgb_to_lms_coef1)?;
        wi16(w, self.rgb_to_lms_coef2)?;
        wi16(w, self.rgb_to_lms_coef3)?;
        wi16(w, self.rgb_to_lms_coef4)?;
        wi16(w, self.rgb_to_lms_coef5)?;
        wi16(w, self.rgb_to_lms_coef6)?;
        wi16(w, self.rgb_to_lms_coef7)?;
        wi16(w, self.rgb_to_lms_coef8)?;
        wu(w, 16, self.signal_eotf)?;
        wu(w, 16, self.signal_eotf_param0)?;
        wu(w, 16, self.signal_eotf_param1)?;
        wu(w, 32, self.signal_eotf_param2)?;
        wu(w, 5, self.signal_bit_depth)?;
        wu(w, 2, self.signal_color_space)?;
        wu(w, 2, self.signal_chroma_format)?;
        wu(w, 2, self.signal_full_range_flag)?;
        wu(w, 12, self.source_min_pq)?;
        wu(w, 12, self.source_max_pq)?;
        wu(w, 10, self.source_diagonal)?;
        let v29 = self.cmv29_metadata.as_ref().ok_or(Error::FIELD_RANGE)?;
        v29.write(w, cancel)?;
        if let Some(v40) = &self.cmv40_metadata {
            v40.write(w, cancel)?;
        }
        Ok(())
    }

    pub(crate) fn validate(&self) -> Res<()> {
        ensure(self.affected_dm_metadata_id <= 15)?;
        ensure((8..=16).contains(&self.signal_bit_depth))?;
        let p01 = self.signal_eotf_param0 | self.signal_eotf_param1;
        let eotf_ok = p01 != 0 || self.signal_eotf_param2 != 0 || self.signal_eotf == 65535;
        ensure(eotf_ok)?;
        let v29 = self.cmv29_metadata.as_ref().ok_or(Error::FIELD_RANGE)?;
        v29.validate(CmVersion::V29)?;
        if let Some(v40) = &self.cmv40_metadata {
            v40.validate(CmVersion::V40)?;
        }
        Ok(())
    }
}
