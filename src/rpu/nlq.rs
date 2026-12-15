// Ported from the dolby_vision crate (MIT, quietvoid, tag libdovi-3.4.0):
// src/rpu/rpu_data_nlq.rs.

use crate::bits::{BitReader, BitWriter};
use crate::error::Res;
use crate::rpu::header::RpuDataHeader;
use crate::rpu::{NUM_COMPONENTS, at};

/// The non-linear quantisation parameters of the enhancement layer (profile 7).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RpuDataNlq {
    pub nlq_offset: [u16; NUM_COMPONENTS],
    pub vdr_in_max_int: [u64; NUM_COMPONENTS],
    pub vdr_in_max: [u64; NUM_COMPONENTS],
    pub linear_deadzone_slope_int: [u64; NUM_COMPONENTS],
    pub linear_deadzone_slope: [u64; NUM_COMPONENTS],
    pub linear_deadzone_threshold_int: [u64; NUM_COMPONENTS],
    pub linear_deadzone_threshold: [u64; NUM_COMPONENTS],
}

/// The parameters of one component, as read.
struct Component {
    offset: u16,
    in_max_int: u64,
    in_max: u64,
    slope_int: u64,
    slope: u64,
    thr_int: u64,
    thr: u64,
}

fn el_depth(h: &RpuDataHeader) -> u32 {
    h.el_bit_depth_minus8.saturating_add(8).min(64) as u32
}

impl Component {
    fn read(r: &mut BitReader, h: &RpuDataHeader) -> Res<Self> {
        let type0 = h.coefficient_data_type == 0;
        let len = h.coefficient_log2_denom_length();
        let offset = r.read(el_depth(h))? as u16;
        let in_max_int = if type0 { r.ue()? } else { 0 };
        let in_max = r.read(len)?;
        let slope_int = if type0 { r.ue()? } else { 0 };
        let slope = r.read(len)?;
        let thr_int = if type0 { r.ue()? } else { 0 };
        let thr = r.read(len)?;
        Ok(Self {
            offset,
            in_max_int,
            in_max,
            slope_int,
            slope,
            thr_int,
            thr,
        })
    }
}

impl RpuDataNlq {
    pub(crate) fn parse(r: &mut BitReader, h: &RpuDataHeader) -> Res<Self> {
        let c0 = Component::read(r, h)?;
        let c1 = Component::read(r, h)?;
        let c2 = Component::read(r, h)?;
        Ok(Self {
            nlq_offset: [c0.offset, c1.offset, c2.offset],
            vdr_in_max_int: [c0.in_max_int, c1.in_max_int, c2.in_max_int],
            vdr_in_max: [c0.in_max, c1.in_max, c2.in_max],
            linear_deadzone_slope_int: [c0.slope_int, c1.slope_int, c2.slope_int],
            linear_deadzone_slope: [c0.slope, c1.slope, c2.slope],
            linear_deadzone_threshold_int: [c0.thr_int, c1.thr_int, c2.thr_int],
            linear_deadzone_threshold: [c0.thr, c1.thr, c2.thr],
        })
    }

    pub(crate) fn write(&self, w: &mut BitWriter, h: &RpuDataHeader) -> Res<()> {
        let type0 = h.coefficient_data_type == 0;
        let len = h.coefficient_log2_denom_length();
        for i in 0..NUM_COMPONENTS {
            w.write(el_depth(h), u64::from(*at(&self.nlq_offset, i)?))?;
            if type0 {
                w.ue(*at(&self.vdr_in_max_int, i)?)?;
            }
            w.write(len, *at(&self.vdr_in_max, i)?)?;
            if type0 {
                w.ue(*at(&self.linear_deadzone_slope_int, i)?)?;
            }
            w.write(len, *at(&self.linear_deadzone_slope, i)?)?;
            if type0 {
                w.ue(*at(&self.linear_deadzone_threshold_int, i)?)?;
            }
            w.write(len, *at(&self.linear_deadzone_threshold, i)?)?;
        }
        Ok(())
    }
}
