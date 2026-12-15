// Ported from the dolby_vision crate (MIT, quietvoid, tag libdovi-3.4.0):
// src/rpu/rpu_data_mapping.rs.
//
// Differences from the crate: every piece of a curve must use the curve's mapping method (the
// crate keeps only the last piece's method), and the polynomial interpolation form, which the
// crate does not implement, is refused.

use crate::bits::{BitReader, BitWriter};
use crate::error::{Error, Reason, Res, ensure};
use crate::limits::{Budget, check_cancel};
use crate::rpu::header::RpuDataHeader;
use crate::rpu::nlq::RpuDataNlq;
use crate::rpu::{NUM_COMPONENTS, at};
use std::sync::atomic::AtomicBool;

/// Coefficients of one MMR order.
const MMR_MAX_COEFFS: usize = 7;
/// A curve has 2 to 9 pivots.
const MAX_PIVOTS_MINUS2: u64 = 7;

#[allow(clippy::upper_case_acronyms)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DoviMappingMethod {
    Polynomial,
    MMR,
}

impl DoviMappingMethod {
    fn from_ue(v: u64) -> Res<Self> {
        match v {
            0 => Ok(Self::Polynomial),
            1 => Ok(Self::MMR),
            _ => Err(Error::FIELD_RANGE),
        }
    }

    fn code(self) -> u64 {
        match self {
            Self::Polynomial => 0,
            Self::MMR => 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DoviNlqMethod {
    LinearDeadzone = 0,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RpuDataMapping {
    pub vdr_rpu_id: u64,
    pub mapping_color_space: u64,
    pub mapping_chroma_format_idc: u64,
    pub num_x_partitions_minus1: u64,
    pub num_y_partitions_minus1: u64,
    pub curves: [DoviReshapingCurve; NUM_COMPONENTS],
    pub nlq_method_idc: Option<DoviNlqMethod>,
    pub nlq_num_pivots_minus2: Option<u8>,
    pub nlq_pred_pivot_value: Option<[u16; 2]>,
    pub nlq: Option<RpuDataNlq>,
}

/// The mapping of one component: luma is a polynomial, chroma is a polynomial or MMR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoviReshapingCurve {
    pub num_pivots_minus2: u64,
    pub pivots: Vec<u16>,
    pub mapping_idc: DoviMappingMethod,
    /// Present when `mapping_idc` is `Polynomial`.
    pub polynomial: Option<DoviPolynomialCurve>,
    /// Present when `mapping_idc` is `MMR`.
    pub mmr: Option<DoviMMRCurve>,
}

/// One entry per piece of the curve.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoviPolynomialCurve {
    pub poly_order_minus1: Vec<u64>,
    pub linear_interp_flag: Vec<bool>,
    pub poly_coef_int: Vec<Vec<i64>>,
    pub poly_coef: Vec<Vec<u64>>,
}

/// One entry per piece of the curve.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoviMMRCurve {
    pub mmr_order_minus1: Vec<u8>,
    pub mmr_constant_int: Vec<i64>,
    pub mmr_constant: Vec<u64>,
    pub mmr_coef_int: Vec<Vec<Vec<i64>>>,
    pub mmr_coef: Vec<Vec<Vec<u64>>>,
}

fn bl_depth(h: &RpuDataHeader) -> u32 {
    h.bl_bit_depth_minus8.saturating_add(8).min(64) as u32
}

/// The count and the pivots of one component.
fn read_head(r: &mut BitReader, depth: u32, b: &mut Budget) -> Res<(u64, Vec<u16>)> {
    let num_pivots_minus2 = r.ue()?;
    if num_pivots_minus2 > MAX_PIVOTS_MINUS2 {
        return Err(Error::Malformed(Reason::TooLarge));
    }
    let n = num_pivots_minus2 as usize + 2;
    let mut pivots = b.vec::<u16>(n)?;
    for _ in 0..n {
        pivots.push(r.read(depth)? as u16);
    }
    Ok((num_pivots_minus2, pivots))
}

/// The pieces of one component.
fn read_curve(
    r: &mut BitReader,
    h: &RpuDataHeader,
    b: &mut Budget,
    cancel: &AtomicBool,
    head: (u64, Vec<u16>),
) -> Res<DoviReshapingCurve> {
    let (num_pivots_minus2, pivots) = head;
    let pieces = num_pivots_minus2 as usize + 1;
    let mut mapping_idc = DoviMappingMethod::Polynomial;
    let mut polynomial = None;
    let mut mmr = None;
    for i in 0..pieces {
        check_cancel(cancel)?;
        let idc = DoviMappingMethod::from_ue(r.ue()?)?;
        if i == 0 {
            mapping_idc = idc;
            if idc == DoviMappingMethod::Polynomial {
                polynomial = Some(DoviPolynomialCurve::new(pieces, b)?);
            } else {
                mmr = Some(DoviMMRCurve::new(pieces, b)?);
            }
        }
        ensure(idc == mapping_idc)?;
        if let Some(p) = polynomial.as_mut() {
            p.read_piece(r, h, b)?;
        }
        if let Some(m) = mmr.as_mut() {
            m.read_piece(r, h, b)?;
        }
    }
    Ok(DoviReshapingCurve {
        num_pivots_minus2,
        pivots,
        mapping_idc,
        polynomial,
        mmr,
    })
}

impl RpuDataMapping {
    pub(crate) fn parse(
        r: &mut BitReader,
        h: &RpuDataHeader,
        b: &mut Budget,
        cancel: &AtomicBool,
    ) -> Res<Self> {
        let vdr_rpu_id = r.ue()?;
        let mapping_color_space = r.ue()?;
        let mapping_chroma_format_idc = r.ue()?;
        let depth = bl_depth(h);
        let h0 = read_head(r, depth, b)?;
        let h1 = read_head(r, depth, b)?;
        let h2 = read_head(r, depth, b)?;
        let residual = h.has_residual();
        let mut pred_pivots = None;
        if residual {
            ensure(r.read(3)? == 0)?;
            let p0 = r.read(depth)? as u16;
            let p1 = r.read(depth)? as u16;
            pred_pivots = Some([p0, p1]);
        }
        let num_x_partitions_minus1 = r.ue()?;
        let num_y_partitions_minus1 = r.ue()?;
        let c0 = read_curve(r, h, b, cancel, h0)?;
        let c1 = read_curve(r, h, b, cancel, h1)?;
        let c2 = read_curve(r, h, b, cancel, h2)?;
        let mut nlq = None;
        if residual {
            nlq = Some(RpuDataNlq::parse(r, h)?);
        }
        Ok(Self {
            vdr_rpu_id,
            mapping_color_space,
            mapping_chroma_format_idc,
            num_x_partitions_minus1,
            num_y_partitions_minus1,
            curves: [c0, c1, c2],
            nlq_method_idc: residual.then_some(DoviNlqMethod::LinearDeadzone),
            nlq_num_pivots_minus2: residual.then_some(0),
            nlq_pred_pivot_value: pred_pivots,
            nlq,
        })
    }

    pub(crate) fn write(
        &self,
        w: &mut BitWriter,
        h: &RpuDataHeader,
        cancel: &AtomicBool,
    ) -> Res<()> {
        let depth = bl_depth(h);
        let residual = h.has_residual();
        ensure(self.nlq_method_idc.is_some() == residual)?;
        ensure(self.nlq_num_pivots_minus2 == residual.then_some(0))?;
        ensure(self.nlq_pred_pivot_value.is_some() == residual)?;
        ensure(self.nlq.is_some() == residual)?;
        w.ue(self.vdr_rpu_id)?;
        w.ue(self.mapping_color_space)?;
        w.ue(self.mapping_chroma_format_idc)?;
        for c in &self.curves {
            ensure(c.num_pivots_minus2 <= MAX_PIVOTS_MINUS2)?;
            ensure(c.pivots.len() == c.num_pivots_minus2 as usize + 2)?;
            w.ue(c.num_pivots_minus2)?;
            for &p in &c.pivots {
                w.write(depth, u64::from(p))?;
            }
        }
        if let Some(pivots) = &self.nlq_pred_pivot_value {
            w.write(3, DoviNlqMethod::LinearDeadzone as u64)?;
            for &p in pivots {
                w.write(depth, u64::from(p))?;
            }
        }
        w.ue(self.num_x_partitions_minus1)?;
        w.ue(self.num_y_partitions_minus1)?;
        for c in &self.curves {
            check_cancel(cancel)?;
            c.write_pieces(w, h, cancel)?;
        }
        if let Some(nlq) = &self.nlq {
            nlq.write(w, h)?;
        }
        Ok(())
    }

    pub(crate) fn validate(&self, profile: u8) -> Res<()> {
        if profile == 7 {
            let pivots = self.nlq_pred_pivot_value.ok_or(Error::FIELD_RANGE)?;
            let [p0, p1] = pivots;
            // The pivots add up to the base layer maximum.
            ensure(u32::from(p0) + u32::from(p1) == 1023)?;
        } else {
            ensure(self.nlq_method_idc.is_none())?;
            ensure(self.nlq_num_pivots_minus2.is_none())?;
            ensure(self.nlq_pred_pivot_value.is_none())?;
        }
        ensure(self.mapping_color_space == 0)?;
        ensure(self.mapping_chroma_format_idc == 0)
    }
}

impl DoviReshapingCurve {
    fn write_pieces(&self, w: &mut BitWriter, h: &RpuDataHeader, cancel: &AtomicBool) -> Res<()> {
        let pieces = self.num_pivots_minus2 as usize + 1;
        match (self.mapping_idc, &self.polynomial, &self.mmr) {
            (DoviMappingMethod::Polynomial, Some(p), None) => p.write(w, h, pieces, cancel),
            (DoviMappingMethod::MMR, None, Some(m)) => m.write(w, h, pieces, cancel),
            _ => Err(Error::FIELD_RANGE),
        }
    }
}

impl DoviPolynomialCurve {
    fn new(pieces: usize, b: &mut Budget) -> Res<Self> {
        Ok(Self {
            poly_order_minus1: b.vec(pieces)?,
            linear_interp_flag: b.vec(pieces)?,
            poly_coef_int: b.vec(pieces)?,
            poly_coef: b.vec(pieces)?,
        })
    }

    fn read_piece(&mut self, r: &mut BitReader, h: &RpuDataHeader, b: &mut Budget) -> Res<()> {
        let type0 = h.coefficient_data_type == 0;
        let len = h.coefficient_log2_denom_length();
        let order = r.ue()?;
        ensure(order <= 1)?;
        let linear = order == 0 && r.read_bool()?;
        if linear {
            return Err(Error::Unsupported(Reason::FieldRange));
        }
        let count = order as usize + 2;
        let mut ints = b.vec::<i64>(if type0 { count } else { 0 })?;
        let mut coefs = b.vec::<u64>(count)?;
        for _ in 0..count {
            if type0 {
                ints.push(r.se()?);
            }
            coefs.push(r.read(len)?);
        }
        self.poly_order_minus1.push(order);
        self.linear_interp_flag.push(linear);
        self.poly_coef_int.push(ints);
        self.poly_coef.push(coefs);
        Ok(())
    }

    fn write(
        &self,
        w: &mut BitWriter,
        h: &RpuDataHeader,
        pieces: usize,
        cancel: &AtomicBool,
    ) -> Res<()> {
        let type0 = h.coefficient_data_type == 0;
        let len = h.coefficient_log2_denom_length();
        ensure(self.poly_order_minus1.len() == pieces)?;
        ensure(self.linear_interp_flag.len() == pieces)?;
        ensure(self.poly_coef_int.len() == pieces)?;
        ensure(self.poly_coef.len() == pieces)?;
        for i in 0..pieces {
            check_cancel(cancel)?;
            let order = *at(&self.poly_order_minus1, i)?;
            ensure(order <= 1 && !*at(&self.linear_interp_flag, i)?)?;
            let ints = at(&self.poly_coef_int, i)?;
            let coefs = at(&self.poly_coef, i)?;
            let count = order as usize + 2;
            let n_int = if type0 { count } else { 0 };
            ensure(coefs.len() == count && ints.len() == n_int)?;
            w.ue(DoviMappingMethod::Polynomial.code())?;
            w.ue(order)?;
            if order == 0 {
                w.write_bool(false)?;
            }
            for j in 0..count {
                if type0 {
                    w.se(*at(ints, j)?)?;
                }
                w.write(len, *at(coefs, j)?)?;
            }
        }
        Ok(())
    }
}

impl DoviMMRCurve {
    fn new(pieces: usize, b: &mut Budget) -> Res<Self> {
        Ok(Self {
            mmr_order_minus1: b.vec(pieces)?,
            mmr_constant_int: b.vec(pieces)?,
            mmr_constant: b.vec(pieces)?,
            mmr_coef_int: b.vec(pieces)?,
            mmr_coef: b.vec(pieces)?,
        })
    }

    fn read_piece(&mut self, r: &mut BitReader, h: &RpuDataHeader, b: &mut Budget) -> Res<()> {
        let type0 = h.coefficient_data_type == 0;
        let len = h.coefficient_log2_denom_length();
        let order = r.read(2)? as u8;
        ensure(order <= 2)?;
        if type0 {
            self.mmr_constant_int.push(r.se()?);
        }
        self.mmr_constant.push(r.read(len)?);
        let rows = order as usize + 1;
        let n_int = if type0 { MMR_MAX_COEFFS } else { 0 };
        let mut coef_int = b.vec::<Vec<i64>>(rows)?;
        let mut coef = b.vec::<Vec<u64>>(rows)?;
        for _ in 0..rows {
            let mut row_int = b.vec::<i64>(n_int)?;
            let mut row = b.vec::<u64>(MMR_MAX_COEFFS)?;
            for _ in 0..MMR_MAX_COEFFS {
                if type0 {
                    row_int.push(r.se()?);
                }
                row.push(r.read(len)?);
            }
            coef_int.push(row_int);
            coef.push(row);
        }
        self.mmr_order_minus1.push(order);
        self.mmr_coef_int.push(coef_int);
        self.mmr_coef.push(coef);
        Ok(())
    }

    fn write(
        &self,
        w: &mut BitWriter,
        h: &RpuDataHeader,
        pieces: usize,
        cancel: &AtomicBool,
    ) -> Res<()> {
        let type0 = h.coefficient_data_type == 0;
        let len = h.coefficient_log2_denom_length();
        let n_const = if type0 { pieces } else { 0 };
        let n_int = if type0 { MMR_MAX_COEFFS } else { 0 };
        ensure(self.mmr_order_minus1.len() == pieces)?;
        ensure(self.mmr_constant_int.len() == n_const)?;
        ensure(self.mmr_constant.len() == pieces)?;
        ensure(self.mmr_coef_int.len() == pieces)?;
        ensure(self.mmr_coef.len() == pieces)?;
        for i in 0..pieces {
            check_cancel(cancel)?;
            let order = *at(&self.mmr_order_minus1, i)?;
            ensure(order <= 2)?;
            let coef_int = at(&self.mmr_coef_int, i)?;
            let coef = at(&self.mmr_coef, i)?;
            let rows = order as usize + 1;
            ensure(coef_int.len() == rows && coef.len() == rows)?;
            w.ue(DoviMappingMethod::MMR.code())?;
            w.write(2, u64::from(order))?;
            if type0 {
                w.se(*at(&self.mmr_constant_int, i)?)?;
            }
            w.write(len, *at(&self.mmr_constant, i)?)?;
            for j in 0..rows {
                let row_int = at(coef_int, j)?;
                let row = at(coef, j)?;
                ensure(row.len() == MMR_MAX_COEFFS && row_int.len() == n_int)?;
                for k in 0..MMR_MAX_COEFFS {
                    if type0 {
                        w.se(*at(row_int, k)?)?;
                    }
                    w.write(len, *at(row, k)?)?;
                }
            }
        }
        Ok(())
    }
}
