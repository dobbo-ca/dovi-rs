//! Prints one line per field of every RPU of an RPU list file: `<rpu index>.<path>=<value>`.
//!
//! Usage: `dump <RPU.bin>`. The file is the output of `dovi_tool generate`.
//!
//! The paths, the values and the order are those of the JSON that the `dolby_vision` crate
//! serializes with its `serde` feature, flattened by the rules of `.github/ci/oracle`:
//!
//! - An object key is appended to the path after a dot, in the order of the object.
//! - An array element is appended with its index, as a number.
//! - An empty array is the line `<path>=[]`.
//! - A scalar is the JSON scalar: a number, `true`, `false` or a quoted string.
//!
//! Fields the crate does not serialize (an absent option) have no line. Values that the crate
//! derives (`dovi_profile`, `el_type`, `coefficient_log2_denom_length`, `num_ext_blocks`) are
//! derived here the same way, and the fields this crate does not store (`rpu_nal_prefix`,
//! `compressed`) have their fixed value.
//!
//! `is_mel` is ported from `src/rpu/rpu_data_nlq.rs` of the `dolby_vision` crate (MIT,
//! quietvoid).

use dovi::Limits;
use dovi::rpu::Rpu;
use dovi::rpu::dm::{DmData, VdrDmData};
use dovi::rpu::ext::ExtMetadataBlock;
use dovi::rpu::header::RpuDataHeader;
use dovi::rpu::mapping::{DoviMappingMethod, DoviNlqMethod, DoviReshapingCurve, RpuDataMapping};
use dovi::rpu::nlq::RpuDataNlq;
use std::fmt::Display;
use std::sync::atomic::AtomicBool;

#[path = "../tests/common/mod.rs"]
mod common;

/// `put` of each scalar field of `$s`, under the path `$b`.
#[rustfmt::skip]
macro_rules! fields {
    ($b:expr, $s:expr; $($f:ident),+) => { $(put($b, stringify!($f), $s.$f);)+ };
}

/// `$list` of each list field of `$s`, under the path `$b`.
#[rustfmt::skip]
macro_rules! lists {
    ($list:ident, $b:expr, $s:expr; $($f:ident),+) => {
        $($list(&sub($b, stringify!($f)), &$s.$f);)+
    };
}

fn sub(base: &str, name: impl Display) -> String {
    format!("{base}.{name}")
}

fn put(base: &str, name: &str, value: impl Display) {
    println!("{base}.{name}={value}");
}

fn text(base: &str, name: &str, value: &str) {
    println!("{base}.{name}=\"{value}\"");
}

fn list1<T: Display>(path: &str, items: &[T]) {
    if items.is_empty() {
        println!("{path}=[]");
    }
    for (i, item) in items.iter().enumerate() {
        println!("{path}.{i}={item}");
    }
}

fn list2<T: Display>(path: &str, items: &[Vec<T>]) {
    if items.is_empty() {
        println!("{path}=[]");
    }
    for (i, item) in items.iter().enumerate() {
        list1(&sub(path, i), item);
    }
}

fn list3<T: Display>(path: &str, items: &[Vec<Vec<T>>]) {
    if items.is_empty() {
        println!("{path}=[]");
    }
    for (i, item) in items.iter().enumerate() {
        list2(&sub(path, i), item);
    }
}

fn zeros(a: &[u64]) -> bool {
    a.iter().all(|v| *v == 0)
}

/// The crate's rule: a residual layer of all-neutral parameters is MEL, any other is FEL.
fn is_mel(n: &RpuDataNlq) -> bool {
    let mut mel = n.nlq_offset.iter().all(|v| *v == 0);
    mel &= n.vdr_in_max_int.iter().all(|v| *v == 1);
    mel &= zeros(&n.vdr_in_max);
    mel &= zeros(&n.linear_deadzone_slope_int);
    mel &= zeros(&n.linear_deadzone_slope);
    mel &= zeros(&n.linear_deadzone_threshold_int);
    mel &= zeros(&n.linear_deadzone_threshold);
    mel
}

fn el_type(rpu: &Rpu) -> Option<&'static str> {
    let n = rpu.rpu_data_mapping.as_ref()?.nlq.as_ref()?;
    let name = if is_mel(n) { "MEL" } else { "FEL" };
    Some(name)
}

fn header(b: &str, h: &RpuDataHeader) {
    let b = sub(b, "header");
    put(&b, "rpu_nal_prefix", 25);
    fields! { &b, h; rpu_type, rpu_format, vdr_rpu_profile, vdr_rpu_level }
    fields! { &b, h; vdr_seq_info_present_flag, chroma_resampling_explicit_filter_flag }
    fields! { &b, h; coefficient_data_type, coefficient_log2_denom }
    let len = h.coefficient_log2_denom_length();
    put(&b, "coefficient_log2_denom_length", len);
    fields! { &b, h; vdr_rpu_normalized_idc, bl_video_full_range_flag, bl_bit_depth_minus8 }
    fields! { &b, h; el_bit_depth_minus8, ext_mapping_idc_0_4, ext_mapping_idc_5_7 }
    fields! { &b, h; vdr_bit_depth_minus8, spatial_resampling_filter_flag }
    fields! { &b, h; reserved_zero_3bits, el_spatial_resampling_filter_flag }
    fields! { &b, h; disable_residual_flag, vdr_dm_metadata_present_flag }
    fields! { &b, h; use_prev_vdr_rpu_flag, prev_vdr_rpu_id }
}

fn curve(b: &str, c: &DoviReshapingCurve) {
    put(b, "num_pivots_minus2", c.num_pivots_minus2);
    lists! { list1, b, c; pivots }
    match c.mapping_idc {
        DoviMappingMethod::Polynomial => text(b, "mapping_idc", "Polynomial"),
        DoviMappingMethod::MMR => text(b, "mapping_idc", "MMR"),
    }
    if let Some(p) = &c.polynomial {
        lists! { list1, b, p; poly_order_minus1, linear_interp_flag }
        lists! { list2, b, p; poly_coef_int, poly_coef }
    }
    if let Some(m) = &c.mmr {
        lists! { list1, b, m; mmr_order_minus1, mmr_constant_int, mmr_constant }
        lists! { list3, b, m; mmr_coef_int, mmr_coef }
    }
}

fn nlq(b: &str, n: &RpuDataNlq) {
    lists! { list1, b, n; nlq_offset, vdr_in_max_int, vdr_in_max }
    lists! { list1, b, n; linear_deadzone_slope_int, linear_deadzone_slope }
    lists! { list1, b, n; linear_deadzone_threshold_int, linear_deadzone_threshold }
}

fn mapping(b: &str, m: &RpuDataMapping) {
    let b = sub(b, "rpu_data_mapping");
    fields! { &b, m; vdr_rpu_id, mapping_color_space, mapping_chroma_format_idc }
    fields! { &b, m; num_x_partitions_minus1, num_y_partitions_minus1 }
    let curves = sub(&b, "curves");
    for (i, c) in m.curves.iter().enumerate() {
        curve(&sub(&curves, i), c);
    }
    if let Some(method) = &m.nlq_method_idc {
        let name = match method {
            DoviNlqMethod::LinearDeadzone => "LinearDeadzone",
        };
        text(&b, "nlq_method_idc", name);
    }
    if let Some(v) = m.nlq_num_pivots_minus2 {
        put(&b, "nlq_num_pivots_minus2", v);
    }
    if let Some(v) = &m.nlq_pred_pivot_value {
        list1(&sub(&b, "nlq_pred_pivot_value"), v);
    }
    if let Some(n) = &m.nlq {
        nlq(&sub(&b, "nlq"), n);
    }
}

fn ext_block(b: &str, e: &ExtMetadataBlock) {
    match e {
        ExtMetadataBlock::Level1(x) => {
            let b = sub(b, "Level1");
            fields! { &b, x; min_pq, max_pq, avg_pq }
        }
        ExtMetadataBlock::Level2(x) => {
            let b = sub(b, "Level2");
            fields! { &b, x; target_max_pq, trim_slope, trim_offset, trim_power }
            fields! { &b, x; trim_chroma_weight, trim_saturation_gain, ms_weight }
        }
        ExtMetadataBlock::Level3(x) => {
            let b = sub(b, "Level3");
            fields! { &b, x; min_pq_offset, max_pq_offset, avg_pq_offset }
        }
        ExtMetadataBlock::Level4(x) => {
            let b = sub(b, "Level4");
            fields! { &b, x; anchor_pq, anchor_power }
        }
        ExtMetadataBlock::Level5(x) => {
            let b = sub(b, "Level5");
            fields! { &b, x; active_area_left_offset, active_area_right_offset }
            fields! { &b, x; active_area_top_offset, active_area_bottom_offset }
        }
        ExtMetadataBlock::Level6(x) => {
            let b = sub(b, "Level6");
            fields! { &b, x; max_display_mastering_luminance, min_display_mastering_luminance }
            fields! { &b, x; max_content_light_level, max_frame_average_light_level }
        }
        ExtMetadataBlock::Level8(x) => {
            let b = sub(b, "Level8");
            fields! { &b, x; length, target_display_index, trim_slope, trim_offset }
            fields! { &b, x; trim_power, trim_chroma_weight, trim_saturation_gain, ms_weight }
            if x.length > 10 {
                fields! { &b, x; target_mid_contrast }
            }
            if x.length > 12 {
                fields! { &b, x; clip_trim }
            }
            if x.length > 13 {
                fields! { &b, x; saturation_vector_field0, saturation_vector_field1 }
                fields! { &b, x; saturation_vector_field2, saturation_vector_field3 }
                fields! { &b, x; saturation_vector_field4, saturation_vector_field5 }
            }
            if x.length > 19 {
                fields! { &b, x; hue_vector_field0, hue_vector_field1, hue_vector_field2 }
                fields! { &b, x; hue_vector_field3, hue_vector_field4, hue_vector_field5 }
            }
        }
        ExtMetadataBlock::Level9(x) => {
            let b = sub(b, "Level9");
            fields! { &b, x; length, source_primary_index }
            if x.length > 1 {
                fields! { &b, x; source_primary_red_x, source_primary_red_y }
                fields! { &b, x; source_primary_green_x, source_primary_green_y }
                fields! { &b, x; source_primary_blue_x, source_primary_blue_y }
                fields! { &b, x; source_primary_white_x, source_primary_white_y }
            }
        }
        ExtMetadataBlock::Level10(x) => {
            let b = sub(b, "Level10");
            fields! { &b, x; length, target_display_index, target_max_pq, target_min_pq }
            fields! { &b, x; target_primary_index }
            if x.length > 5 {
                fields! { &b, x; target_primary_red_x, target_primary_red_y }
                fields! { &b, x; target_primary_green_x, target_primary_green_y }
                fields! { &b, x; target_primary_blue_x, target_primary_blue_y }
                fields! { &b, x; target_primary_white_x, target_primary_white_y }
            }
        }
        ExtMetadataBlock::Level11(x) => {
            let b = sub(b, "Level11");
            fields! { &b, x; content_type, whitepoint, reference_mode_flag }
            fields! { &b, x; reserved_byte2, reserved_byte3 }
        }
        ExtMetadataBlock::Level254(x) => {
            let b = sub(b, "Level254");
            fields! { &b, x; dm_mode, dm_version_index }
        }
        ExtMetadataBlock::Level255(x) => {
            let b = sub(b, "Level255");
            fields! { &b, x; dm_run_mode, dm_run_version, dm_debug0, dm_debug1 }
            fields! { &b, x; dm_debug2, dm_debug3 }
        }
        ExtMetadataBlock::Reserved(x) => {
            let b = sub(b, "Reserved");
            put(&b, "ext_block_length", x.data.len());
            fields! { &b, x; ext_block_level }
            list1(&sub(&b, "data"), &x.data);
        }
    }
}

fn dm_blocks(b: &str, d: &DmData) {
    put(b, "num_ext_blocks", d.ext_metadata_blocks.len());
    let path = sub(b, "ext_metadata_blocks");
    if d.ext_metadata_blocks.is_empty() {
        println!("{path}=[]");
    }
    for (i, e) in d.ext_metadata_blocks.iter().enumerate() {
        ext_block(&sub(&path, i), e);
    }
}

fn dm_data(b: &str, d: &VdrDmData) {
    let b = sub(b, "vdr_dm_data");
    put(&b, "compressed", false);
    fields! { &b, d; affected_dm_metadata_id, current_dm_metadata_id, scene_refresh_flag }
    fields! { &b, d; ycc_to_rgb_coef0, ycc_to_rgb_coef1, ycc_to_rgb_coef2 }
    fields! { &b, d; ycc_to_rgb_coef3, ycc_to_rgb_coef4, ycc_to_rgb_coef5 }
    fields! { &b, d; ycc_to_rgb_coef6, ycc_to_rgb_coef7, ycc_to_rgb_coef8 }
    fields! { &b, d; ycc_to_rgb_offset0, ycc_to_rgb_offset1, ycc_to_rgb_offset2 }
    fields! { &b, d; rgb_to_lms_coef0, rgb_to_lms_coef1, rgb_to_lms_coef2 }
    fields! { &b, d; rgb_to_lms_coef3, rgb_to_lms_coef4, rgb_to_lms_coef5 }
    fields! { &b, d; rgb_to_lms_coef6, rgb_to_lms_coef7, rgb_to_lms_coef8 }
    fields! { &b, d; signal_eotf, signal_eotf_param0, signal_eotf_param1, signal_eotf_param2 }
    fields! { &b, d; signal_bit_depth, signal_color_space, signal_chroma_format }
    fields! { &b, d; signal_full_range_flag, source_min_pq, source_max_pq, source_diagonal }
    if let Some(m) = &d.cmv29_metadata {
        dm_blocks(&sub(&b, "cmv29_metadata"), m);
    }
    if let Some(m) = &d.cmv40_metadata {
        dm_blocks(&sub(&b, "cmv40_metadata"), m);
    }
}

fn rpu_lines(b: &str, rpu: &Rpu) {
    put(b, "dovi_profile", rpu.header.dovi_profile());
    if let Some(t) = el_type(rpu) {
        text(b, "el_type", t);
    }
    header(b, &rpu.header);
    if let Some(m) = &rpu.rpu_data_mapping {
        mapping(b, m);
    }
    if let Some(d) = &rpu.vdr_dm_data {
        dm_data(b, d);
    }
    if let Some(bytes) = &rpu.remaining {
        // The crate serializes the bits, most significant first.
        let mut bits = Vec::new();
        for byte in bytes {
            for i in (0..8u32).rev() {
                bits.push((*byte >> i) & 1);
            }
        }
        list1(&sub(b, "remaining"), &bits);
    }
    put(b, "rpu_data_crc32", rpu.rpu_data_crc32);
}

fn run() -> Result<(), String> {
    let mut args = std::env::args();
    let path = args.nth(1).ok_or("usage: dump <RPU.bin>")?;
    let read = std::fs::read(&path);
    let data = read.map_err(|e| format!("{path}: {e}"))?;
    let payloads = common::payloads(&data)?;
    let limits = Limits::default();
    let cancel = AtomicBool::new(false);
    for (i, payload) in payloads.iter().enumerate() {
        let parsed = Rpu::parse(payload, &limits, &cancel);
        let rpu = parsed.map_err(|e| format!("RPU {i}: {e:?}"))?;
        rpu_lines(&i.to_string(), &rpu);
    }
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("dump: {e}");
        std::process::exit(1);
    }
}
