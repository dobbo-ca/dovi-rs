//! The RPU changes a re-encoded copy needs: the active area follows the new picture size, and a
//! scene cut on a dropped frame moves to the next kept frame.
//!
//! L1, L3 and L4 are kept byte for byte, scaled or not. [`Rewriter::push`] allocates nothing:
//! the RPU is moved in and out.

use crate::error::{Error, Reason};
use crate::limits::{Limits, check_cancel};
use crate::rpu::Rpu;
use crate::rpu::ext::ExtMetadataBlock;
use std::sync::atomic::AtomicBool;

/// The largest value of an active area offset (13 bits).
const MAX_OFFSET: u64 = 8191;

/// The picture size of the source and of the copy, as (width, height) in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scale {
    /// The source size.
    pub from: (u32, u32),
    /// The size of the copy.
    pub to: (u32, u32),
}

/// Rewrites a run of RPUs for a copy in which some frames are dropped and the picture may be
/// scaled.
///
/// The RPUs must be pushed in source presentation order, one per source frame. In an HEVC stream
/// with B-frames the RPUs come in decode order: the caller reorders them by picture order count
/// first, or the scene cut moves to the wrong frame. The output is in presentation order too. A
/// P-only low-delay encoder writes its frames in that order already.
#[derive(Debug)]
pub struct Rewriter {
    scale: Option<Scale>,
    // Kept so that `new` and `push` agree on one set of limits; `push` allocates nothing.
    #[allow(dead_code)]
    limits: Limits,
    carry: bool,
}

/// `v` scaled by `to / from`, rounded half up, at most 8191.
fn scale_offset(v: u16, to: u32, from: u32) -> Result<u16, Error> {
    let num = u64::from(v)
        .checked_mul(2)
        .and_then(|n| n.checked_mul(u64::from(to)))
        .and_then(|n| n.checked_add(u64::from(from)))
        .ok_or(Error::FIELD_RANGE)?;
    let den = u64::from(from).checked_mul(2).ok_or(Error::FIELD_RANGE)?;
    let scaled = num.checked_div(den).ok_or(Error::FIELD_RANGE)?;
    u16::try_from(scaled.min(MAX_OFFSET)).map_err(|_| Error::FIELD_RANGE)
}

impl Rewriter {
    /// A rewriter for a copy at `scale` (`None`: the picture size is kept).
    ///
    /// A zero width or height in `scale` is `Malformed(FieldRange)`.
    pub fn new(scale: Option<Scale>, limits: &Limits) -> Result<Rewriter, Error> {
        if let Some(s) = scale
            && [s.from.0, s.from.1, s.to.0, s.to.1].contains(&0)
        {
            return Err(Error::FIELD_RANGE);
        }
        Ok(Rewriter {
            scale,
            limits: *limits,
            carry: false,
        })
    }

    /// Checks the RPU of the next source frame. `kept` says whether the copy has this frame.
    ///
    /// The RPUs must be pushed in source presentation order (see [`Rewriter`]); with B-frames the
    /// caller reorders them by picture order count first.
    ///
    /// Every RPU is checked, dropped or kept: a profile other than 8, a reuse of the previous RPU
    /// or more than one mapping partition is `Unsupported`. A dropped frame returns `Ok(None)`;
    /// if it starts a scene, the next kept frame starts one instead (several dropped cuts in a
    /// row give one flag, and a cut on a dropped frame with no kept frame after it is lost). If
    /// that kept frame has no DM data the call is `Unsupported(SceneCut)`. A kept frame returns
    /// its RPU with the active area (L5) scaled, if the rewriter has a scale; every other field
    /// is unchanged.
    ///
    /// What an `Unsupported` result means for the copy (no copy, or a copy without Dolby Vision
    /// metadata) is the caller's choice; this crate does not make it.
    pub fn push(
        &mut self,
        mut rpu: Rpu,
        kept: bool,
        cancel: &AtomicBool,
    ) -> Result<Option<Rpu>, Error> {
        check_cancel(cancel)?;
        if rpu.header.dovi_profile() != 8 {
            return Err(Error::Unsupported(Reason::Profile));
        }
        if rpu.header.use_prev_vdr_rpu_flag {
            return Err(Error::Unsupported(Reason::PrevRpu));
        }
        let partitioned = rpu
            .rpu_data_mapping
            .as_ref()
            .is_some_and(|m| m.num_x_partitions_minus1 > 0 || m.num_y_partitions_minus1 > 0);
        if partitioned {
            return Err(Error::Unsupported(Reason::Partitions));
        }
        if !kept {
            let cut = rpu
                .vdr_dm_data
                .as_ref()
                .is_some_and(|dm| dm.scene_refresh_flag != 0);
            self.carry |= cut;
            return Ok(None);
        }
        if self.carry {
            let dm = rpu
                .vdr_dm_data
                .as_mut()
                .ok_or(Error::Unsupported(Reason::SceneCut))?;
            dm.scene_refresh_flag = 1;
            self.carry = false;
        }
        if let Some(s) = self.scale
            && let Some(cm) = rpu
                .vdr_dm_data
                .as_mut()
                .and_then(|dm| dm.cmv29_metadata.as_mut())
        {
            for block in &mut cm.ext_metadata_blocks {
                if let ExtMetadataBlock::Level5(b) = block {
                    let (w, h) = (s.to.0, s.to.1);
                    let (fw, fh) = (s.from.0, s.from.1);
                    b.active_area_left_offset = scale_offset(b.active_area_left_offset, w, fw)?;
                    b.active_area_right_offset = scale_offset(b.active_area_right_offset, w, fw)?;
                    b.active_area_top_offset = scale_offset(b.active_area_top_offset, h, fh)?;
                    b.active_area_bottom_offset = scale_offset(b.active_area_bottom_offset, h, fh)?;
                }
            }
        }
        Ok(Some(rpu))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpu::ext::ExtMetadataBlockLevel5;
    use crate::rpu::tests::{l1, rpu};

    fn l5(left: u16, right: u16, top: u16, bottom: u16) -> ExtMetadataBlock {
        ExtMetadataBlock::Level5(ExtMetadataBlockLevel5 {
            active_area_left_offset: left,
            active_area_right_offset: right,
            active_area_top_offset: top,
            active_area_bottom_offset: bottom,
        })
    }

    /// A profile 8 RPU with L1 and the given L5, a cut flag and a marker in `source_diagonal`.
    fn frame(flag: u64, marker: u16, l5: ExtMetadataBlock) -> Rpu {
        let mut r = rpu(8, vec![l1(), l5], None);
        let dm = r.vdr_dm_data.as_mut().unwrap();
        dm.scene_refresh_flag = flag;
        dm.source_diagonal = marker;
        r
    }

    /// A frame with no active area offsets.
    fn plain(flag: u64) -> Rpu {
        frame(flag, 0, l5(0, 0, 0, 0))
    }

    fn flag(r: &Rpu) -> u64 {
        r.vdr_dm_data.as_ref().unwrap().scene_refresh_flag
    }

    fn marker(r: &Rpu) -> u16 {
        r.vdr_dm_data.as_ref().unwrap().source_diagonal
    }

    fn area(r: &Rpu) -> Vec<[u16; 4]> {
        let dm = r.vdr_dm_data.as_ref().unwrap();
        let cm = dm.cmv29_metadata.as_ref().unwrap();
        cm.ext_metadata_blocks
            .iter()
            .filter_map(|b| match b {
                ExtMetadataBlock::Level5(b) => Some([
                    b.active_area_left_offset,
                    b.active_area_right_offset,
                    b.active_area_top_offset,
                    b.active_area_bottom_offset,
                ]),
                _ => None,
            })
            .collect()
    }

    fn scale(from: (u32, u32), to: (u32, u32)) -> Option<Scale> {
        Some(Scale { from, to })
    }

    fn rewriter(scale: Option<Scale>) -> Rewriter {
        Rewriter::new(scale, &Limits::default()).unwrap()
    }

    fn push(w: &mut Rewriter, r: &Rpu, kept: bool) -> Result<Option<Rpu>, Error> {
        w.push(r.clone(), kept, &AtomicBool::new(false))
    }

    /// Pushes a kept frame and returns its rewritten RPU.
    fn keep(w: &mut Rewriter, r: &Rpu) -> Rpu {
        push(w, r, true).unwrap().unwrap()
    }

    /// Pushes a dropped frame and checks that nothing comes out.
    fn drop(w: &mut Rewriter, r: &Rpu) {
        assert_eq!(push(w, r, false), Ok(None));
    }

    #[test]
    fn keeps_everything_but_l5_and_the_flag() {
        let src = frame(0, 5, l5(0, 0, 40, 40));
        let mut w = rewriter(scale((256, 144), (128, 72)));
        let mut out = keep(&mut w, &src);
        assert_eq!(area(&out), vec![[0, 0, 20, 20]]);
        let mut expected = src;
        let dm = expected.vdr_dm_data.as_mut().unwrap();
        let cm = dm.cmv29_metadata.as_mut().unwrap();
        cm.ext_metadata_blocks[1] = l5(0, 0, 20, 20);
        assert_eq!(out, expected);
        let limits = Limits::default();
        let cancel = AtomicBool::new(false);
        let bytes = out.write(&limits, &cancel).unwrap();
        let parsed = Rpu::parse(&bytes, &limits, &cancel).unwrap();
        out.rpu_data_crc32 = parsed.rpu_data_crc32;
        assert_eq!(parsed, out);
    }

    #[test]
    fn l5_rounds_half_up_and_clamps() {
        let one = |v: u16, from: (u32, u32), to: (u32, u32)| {
            let mut w = rewriter(scale(from, to));
            let out = keep(&mut w, &frame(0, 0, l5(v, v, v, v)));
            area(&out)[0][0]
        };
        // 0.5 and 1.5 round up.
        assert_eq!(one(1, (2, 2), (1, 1)), 1);
        assert_eq!(one(3, (2, 2), (1, 1)), 2);
        assert_eq!(one(1, (1, 1), (2, 2)), 2);
        // 16382 clamps to 8191.
        assert_eq!(one(8191, (1, 1), (2, 2)), 8191);
    }

    #[test]
    fn l5_uses_width_for_left_right_and_height_for_top_bottom() {
        let mut w = rewriter(scale((200, 100), (100, 400)));
        let out = keep(&mut w, &frame(0, 0, l5(10, 20, 10, 20)));
        assert_eq!(area(&out), vec![[5, 10, 40, 80]]);
    }

    #[test]
    fn scene_cut_moves_to_next_kept() {
        let mut w = rewriter(None);
        drop(&mut w, &plain(1));
        let a = keep(&mut w, &plain(0));
        let b = keep(&mut w, &plain(0));
        assert_eq!((flag(&a), flag(&b)), (1, 0));
    }

    #[test]
    fn two_dropped_cuts_in_a_row_give_one_flag() {
        let mut w = rewriter(None);
        drop(&mut w, &plain(1));
        drop(&mut w, &plain(1));
        let a = keep(&mut w, &plain(0));
        let b = keep(&mut w, &plain(0));
        assert_eq!((flag(&a), flag(&b)), (1, 0));
    }

    #[test]
    fn cut_on_last_dropped_frame_is_lost() {
        let mut w = rewriter(None);
        let kept = keep(&mut w, &plain(0));
        assert_eq!(flag(&kept), 0);
        drop(&mut w, &plain(1));
    }

    #[test]
    fn scene_cut_onto_frame_without_dm_is_refused() {
        let mut w = rewriter(None);
        drop(&mut w, &plain(1));
        let mut no_dm = plain(0);
        no_dm.vdr_dm_data = None;
        no_dm.header.vdr_dm_metadata_present_flag = false;
        let want = Err(Error::Unsupported(Reason::SceneCut));
        assert_eq!(push(&mut w, &no_dm, true), want);
    }

    #[test]
    fn refusals() {
        let p5 = rpu(5, vec![l1()], None);
        let p7 = rpu(7, vec![l1()], None);
        let mut prev = plain(0);
        prev.header.use_prev_vdr_rpu_flag = true;
        prev.rpu_data_mapping = None;
        let mut x = plain(0);
        x.rpu_data_mapping.as_mut().unwrap().num_x_partitions_minus1 = 2;
        let mut y = plain(0);
        y.rpu_data_mapping.as_mut().unwrap().num_y_partitions_minus1 = 2;
        let cases = [
            (p5, Reason::Profile),
            (p7, Reason::Profile),
            (prev, Reason::PrevRpu),
            (x, Reason::Partitions),
            (y, Reason::Partitions),
        ];
        for (r, reason) in cases {
            for kept in [false, true] {
                let mut w = rewriter(None);
                assert_eq!(push(&mut w, &r, kept), Err(Error::Unsupported(reason)));
            }
        }
    }

    #[test]
    fn no_scale_changes_nothing() {
        let src = frame(1, 3, l5(1, 2, 3, 4));
        let mut w = rewriter(None);
        assert_eq!(push(&mut w, &src, true), Ok(Some(src)));
    }

    #[test]
    fn zero_scale_is_field_range() {
        let limits = Limits::default();
        let sizes = [
            ((0, 1), (1, 1)),
            ((1, 0), (1, 1)),
            ((1, 1), (0, 1)),
            ((1, 1), (1, 0)),
        ];
        for (from, to) in sizes {
            let got = Rewriter::new(scale(from, to), &limits).unwrap_err();
            assert_eq!(got, Error::Malformed(Reason::FieldRange));
        }
    }

    #[test]
    fn cancel_is_checked() {
        let mut w = rewriter(None);
        let cancel = AtomicBool::new(true);
        assert_eq!(w.push(plain(0), true, &cancel), Err(Error::Cancelled));
    }

    #[test]
    fn order_matters() {
        let kept_x = frame(0, 1, l5(0, 0, 0, 0));
        let cut = frame(1, 2, l5(0, 0, 0, 0));
        let kept_y = frame(0, 3, l5(0, 0, 0, 0));
        let run = |order: [(&Rpu, bool); 3]| {
            let mut w = rewriter(None);
            let mut flags = Vec::new();
            for (r, kept) in order {
                if let Some(out) = push(&mut w, r, kept).unwrap() {
                    flags.push((marker(&out), flag(&out)));
                }
            }
            flags
        };
        let a = run([(&kept_x, true), (&cut, false), (&kept_y, true)]);
        let b = run([(&cut, false), (&kept_x, true), (&kept_y, true)]);
        assert_eq!(a, vec![(1, 0), (3, 1)]);
        assert_eq!(b, vec![(1, 1), (3, 0)]);
    }
}
