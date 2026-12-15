//! The gate tests that read RPU list files made by `dovi_tool generate`.
//!
//! They run when `DOVI_GATE_DIR` names a directory; `.github/ci/gate.sh` sets it. Without it
//! each test prints a skip line and passes, so the tests of a pull request do not need
//! dovi_tool.
//!
//! - `rpus_round_trip`: every RPU of every `<name>.bin` parses and writes back to the same bytes.
//! - `oracle_write_back_matches`: when `<name>.oracle.bin` is next to `<name>.bin`, the RPUs
//!   that the `dolby_vision` crate wrote back are the same bytes as the source RPUs. The file is
//!   a list of RPUs, each after its length as 4 bytes, big endian.
//! - `hevc_extract_matches`: the RPUs that `dovi_tool extract-rpu` reads from the HEVC stream
//!   with our RPUs injected (`p84.extracted.bin`) are the RPUs of `p84.bin`. With `DOVI_GATE_HEVC`
//!   set a missing `p84.extracted.bin` fails; without it the test is skipped.
//! - `av1_probe_matches`: every key that ffprobe prints for the Dolby Vision metadata of a frame
//!   of the AV1 stream made by `inject_av1` (`p84.av1.probe.txt`) is the value of our parse of
//!   RPU N of `p84.bin`. It runs when `DOVI_GATE_AV1` is set (a missing file then fails).
//! - `av1_oracle_matches`: our T.35 bytes of every RPU (`p84.t35`) are the oracle's
//!   (`p84.oracle.t35`), and the oracle unwraps them to the source RPUs (`p84.oracle.rpus`).
//!   Both files are lists of byte strings, each after its length as 4 bytes, big endian. It runs
//!   when `DOVI_GATE_AV1` is set.
//! - `rewrite_matches`: the RPUs of `p84.bin` through the rewrite (frames with `i % 4 == 2`
//!   dropped, 256x144 scaled to 128x72) are the source RPUs but for L5 and the scene cut flag,
//!   and the kept ones are written to `p84.rewritten.bin`. It runs when `DOVI_GATE_REWRITE` is
//!   set.
//! - `l1_gap_report`: prints how far a recomputed L1 of the scaled copy (`copy.yuv`) would be
//!   from that of the source (`src.yuv`). It is a report: it asserts nothing about the numbers.
//!   It runs when `DOVI_GATE_REWRITE` is set.

use dovi::Limits;
use dovi::av1::rpu_from_t35;
use dovi::hevc::nal_from_rpu;
use dovi::rewrite::{Rewriter, Scale};
use dovi::rpu::Rpu;
use dovi::rpu::dm::VdrDmData;
use dovi::rpu::ext::ExtMetadataBlock;
use dovi::rpu::mapping::{DoviMappingMethod, DoviReshapingCurve, RpuDataMapping};
use dovi::rpu::nlq::RpuDataNlq;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

mod common;

/// A `.bin` file that is not an oracle output.
fn is_input(path: &Path) -> bool {
    let name = path.to_string_lossy();
    let output = name.ends_with(".oracle.bin")
        || name.ends_with(".extracted.bin")
        || name.ends_with(".rewritten.bin");
    name.ends_with(".bin") && !output
}

/// The `.bin` files of `DOVI_GATE_DIR`, not the oracle or extract outputs, or `None` if the
/// variable is not set.
fn gate_files() -> Option<Vec<PathBuf>> {
    let Some(dir) = std::env::var_os("DOVI_GATE_DIR") else {
        println!("DOVI_GATE_DIR is not set: gate test skipped");
        return None;
    };
    let entries = std::fs::read_dir(dir).expect("readable DOVI_GATE_DIR");
    let mut files = Vec::new();
    for entry in entries {
        let path = entry.expect("directory entry").path();
        if is_input(&path) {
            files.push(path);
        }
    }
    files.sort();
    assert!(!files.is_empty(), "no .bin file in DOVI_GATE_DIR");
    Some(files)
}

fn read_payloads(file: &Path) -> Result<Vec<Vec<u8>>, String> {
    let read = std::fs::read(file);
    let data = read.map_err(|e| e.to_string())?;
    let payloads = common::payloads(&data)?;
    if payloads.is_empty() {
        return Err("no RPU".to_string());
    }
    Ok(payloads)
}

fn round_trip(payloads: &[Vec<u8>]) -> Result<(), String> {
    let limits = Limits::default();
    let cancel = AtomicBool::new(false);
    for (i, payload) in payloads.iter().enumerate() {
        let parsed = Rpu::parse(payload, &limits, &cancel);
        let rpu = parsed.map_err(|e| format!("RPU {i}: parse: {e:?}"))?;
        let written = rpu.write(&limits, &cancel);
        let out = written.map_err(|e| format!("RPU {i}: write: {e:?}"))?;
        if out != *payload {
            let at = out.iter().zip(payload).position(|(a, b)| a != b);
            let msg = format!("RPU {i}: bytes differ at {at:?}");
            return Err(msg);
        }
    }
    Ok(())
}

/// Compares the oracle's RPUs with `payloads`.
fn compare_oracle(written: &[u8], payloads: &[Vec<u8>]) -> Result<(), String> {
    let mut rest = written;
    let mut n = 0;
    while !rest.is_empty() {
        let (head, tail) = rest.split_at_checked(4).ok_or("truncated length")?;
        let head: [u8; 4] = head.try_into().map_err(|_| "length")?;
        let len = u32::from_be_bytes(head);
        let len = usize::try_from(len).map_err(|e| e.to_string())?;
        let (body, tail) = tail.split_at_checked(len).ok_or("truncated RPU")?;
        let want = payloads.get(n).ok_or("more RPUs than the source")?;
        if body != want.as_slice() {
            return Err(format!("RPU {n}: the oracle wrote other bytes"));
        }
        rest = tail;
        n += 1;
    }
    let total = payloads.len();
    if n != total {
        return Err(format!("{n} RPUs written, {total} in the source"));
    }
    Ok(())
}

#[test]
fn rpus_round_trip() {
    if let Some(files) = gate_files() {
        for file in files {
            let name = file.display();
            let split = read_payloads(&file);
            let payloads = split.unwrap_or_else(|e| panic!("{name}: {e}"));
            if let Err(e) = round_trip(&payloads) {
                panic!("{name}: {e}");
            }
            let total = payloads.len();
            println!("{name}: {total} RPUs round trip");
        }
    }
}

#[test]
fn oracle_write_back_matches() {
    if let Some(files) = gate_files() {
        for file in files {
            let name = file.display();
            let oracle = file.with_extension("oracle.bin");
            if !oracle.exists() {
                let needed = std::env::var_os("DOVI_GATE_ORACLE").is_some();
                assert!(!needed, "{name}: no oracle output");
                println!("{name}: no oracle output, skipped");
                continue;
            }
            let split = read_payloads(&file);
            let payloads = split.unwrap_or_else(|e| panic!("{name}: {e}"));
            let read = std::fs::read(oracle);
            let written = read.unwrap_or_else(|e| panic!("{name}: {e}"));
            if let Err(e) = compare_oracle(&written, &payloads) {
                panic!("{name}: {e}");
            }
            let total = payloads.len();
            println!("{name}: the oracle wrote the same {total} RPUs");
        }
    }
}

/// Row 3: the RPUs that `dovi_tool extract-rpu` reads from the HEVC stream made by
/// `inject_hevc` are the RPUs of `p84.bin`, byte for byte.
#[test]
fn hevc_extract_matches() {
    let Some(dir) = std::env::var_os("DOVI_GATE_DIR") else {
        println!("DOVI_GATE_DIR is not set: gate test skipped");
        return;
    };
    let source = Path::new(&dir).join("p84.bin");
    let extracted = Path::new(&dir).join("p84.extracted.bin");
    let name = extracted.display();
    if !extracted.exists() {
        let needed = std::env::var_os("DOVI_GATE_HEVC").is_some();
        assert!(!needed, "{name}: no extracted RPUs");
        println!("{name}: no extracted RPUs, skipped");
        return;
    }
    let split = read_payloads(&source);
    let want = split.unwrap_or_else(|e| panic!("p84.bin: {e}"));
    let split = read_payloads(&extracted);
    let got = split.unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(got.len(), want.len(), "RPU count");
    for (i, (a, b)) in got.iter().zip(&want).enumerate() {
        assert!(a == b, "RPU {i}: dovi_tool extracted other bytes");
    }
    println!("dovi_tool extracted the same {} RPUs", want.len());
}

/// The directory of the gate files if row 4 is on: `DOVI_GATE_DIR` and `DOVI_GATE_AV1` are set.
fn av1_dir() -> Option<PathBuf> {
    let Some(dir) = std::env::var_os("DOVI_GATE_DIR") else {
        println!("DOVI_GATE_DIR is not set: gate test skipped");
        return None;
    };
    if std::env::var_os("DOVI_GATE_AV1").is_none() {
        println!("DOVI_GATE_AV1 is not set: gate test skipped");
        return None;
    }
    Some(PathBuf::from(dir))
}

/// A gate file; with `DOVI_GATE_AV1` set a missing file fails the test.
fn read_gate_file(dir: &Path, name: &str) -> Vec<u8> {
    let path = dir.join(name);
    let read = std::fs::read(&path);
    read.unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The byte strings of a file of strings that are each after their length (4 bytes, big endian).
fn length_prefixed(data: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut rest = data;
    while !rest.is_empty() {
        let (head, tail) = rest.split_at_checked(4).expect("truncated length");
        let head: [u8; 4] = head.try_into().expect("4 bytes");
        let len = usize::try_from(u32::from_be_bytes(head)).expect("length");
        let (body, tail) = tail.split_at_checked(len).expect("truncated string");
        out.push(body.to_vec());
        rest = tail;
    }
    out
}

/// An RPU without the zero bytes after its 0x80 terminator.
fn strip_zeros(rpu: &[u8]) -> &[u8] {
    let end = rpu.iter().rposition(|b| *b != 0).map_or(0, |p| p + 1);
    &rpu[..end]
}

/// Row 4: the T.35 bytes of `inject_av1` are the oracle's (the `dolby_vision` writer), and the
/// oracle's parser gives back the source RPUs.
///
/// Any difference fails. The oracle's writer refuses an EMDF payload size of exactly 256 (its
/// `variable_bits` writer tests `value > 256` and then cannot fit 256 in 8 bits), so `oracle t35`
/// fails on such a fixture; the fixtures' sizes are far from 256, and the unit tests of
/// `src/av1.rs` check that size against FFmpeg's form.
#[test]
fn av1_oracle_matches() {
    let Some(dir) = av1_dir() else {
        return;
    };
    let split = read_payloads(&dir.join("p84.bin"));
    let source = split.unwrap_or_else(|e| panic!("p84.bin: {e}"));
    let ours = length_prefixed(&read_gate_file(&dir, "p84.t35"));
    let theirs = length_prefixed(&read_gate_file(&dir, "p84.oracle.t35"));
    let unwrapped = length_prefixed(&read_gate_file(&dir, "p84.oracle.rpus"));
    assert_eq!(ours.len(), source.len(), "our T.35 payloads");
    assert_eq!(theirs.len(), source.len(), "the oracle's T.35 payloads");
    assert_eq!(unwrapped.len(), source.len(), "the oracle's RPUs");
    let limits = Limits::default();
    let cancel = AtomicBool::new(false);
    for (i, rpu) in source.iter().enumerate() {
        let want = strip_zeros(rpu);
        let t35 = &ours[i];
        let back = rpu_from_t35(t35, &limits, &cancel);
        let back = back.unwrap_or_else(|e| panic!("RPU {i}: {e:?}"));
        assert!(strip_zeros(&back) == want, "RPU {i}: rpu_from_t35");
        assert!(*t35 == theirs[i], "RPU {i}: T.35 differs from the oracle's");
        let got = strip_zeros(&unwrapped[i]);
        assert!(got == want, "RPU {i}: the oracle unwrapped other bytes");
    }
    let n = source.len();
    println!("the oracle agrees on {n} T.35 payloads");
}

type Fields = BTreeMap<String, String>;
type Vdr = HashMap<u64, RpuDataMapping>;

/// The keys that ffprobe prints for Dolby Vision metadata and that this test does not compare.
/// None: `print_dovi_metadata` of FFmpeg n9.1 prints the header, the mapping (with its curves and
/// NLQ parameters) and the colour metadata, and every key is mapped below. It does not print the
/// extension blocks (L1, L2, L5, L6, ...), so those are checked by the field dump against the
/// oracle (row 2), not here. A key that ffprobe prints and that is not mapped fails the test.
const UNMAPPED: &[&str] = &[];

fn put_int(f: &mut Fields, key: &str, value: i128) {
    f.insert(key.to_string(), value.to_string());
}

fn put_str(f: &mut Fields, key: &str, value: &str) {
    f.insert(key.to_string(), format!("\"{value}\""));
}

/// A list that ffprobe prints as one string, the items after each other with a space.
fn put_list(f: &mut Fields, key: &str, items: &[String]) {
    put_str(f, key, &items.join(" "));
}

/// `put_ints! { f; "key" => value, ... }` puts each value as an integer.
macro_rules! put_ints {
    ($f:expr; $($key:literal => $value:expr),* $(,)?) => {
        $( put_int($f, $key, i128::from($value)); )*
    };
}

/// A signed coefficient as FFmpeg reads it: the integer part shifted up by the denominator,
/// with the fraction bits or-ed in.
fn coef(int: i64, frac: u64, denom: u64) -> Result<i64, String> {
    let shift = u32::try_from(denom).map_err(|e| e.to_string())?;
    let scale = 1i64.checked_shl(shift).ok_or("denominator")?;
    let high = int.checked_mul(scale).ok_or("coefficient overflow")?;
    Ok(high | frac as i64)
}

/// The same for an unsigned coefficient.
fn ucoef(int: u64, frac: u64, denom: u64) -> Result<i64, String> {
    let shift = u32::try_from(denom).map_err(|e| e.to_string())?;
    let scale = 1u64.checked_shl(shift).ok_or("denominator")?;
    let high = int.checked_mul(scale).ok_or("coefficient overflow")?;
    Ok((high | frac) as i64)
}

fn header_fields(f: &mut Fields, rpu: &Rpu) -> Result<(), String> {
    let h = &rpu.header;
    if h.coefficient_data_type != 0 {
        return Err("float coefficients are not compared".to_string());
    }
    if h.reserved_zero_3bits != 0 {
        return Err("metadata compression is not compared".to_string());
    }
    put_ints! { f;
        "rpu_type" => h.rpu_type,
        "rpu_format" => h.rpu_format,
        "vdr_rpu_profile" => h.vdr_rpu_profile,
        "vdr_rpu_level" => h.vdr_rpu_level,
        "chroma_resampling_explicit_filter_flag" => h.chroma_resampling_explicit_filter_flag,
        "coef_data_type" => h.coefficient_data_type,
        "coef_log2_denom" => h.coefficient_log2_denom,
        "vdr_rpu_normalized_idc" => h.vdr_rpu_normalized_idc,
        "bl_video_full_range_flag" => h.bl_video_full_range_flag,
        "bl_bit_depth" => h.bl_bit_depth_minus8 + 8,
        "el_bit_depth" => h.el_bit_depth_minus8 + 8,
        "vdr_bit_depth" => h.vdr_bit_depth_minus8 + 8,
        "spatial_resampling_filter_flag" => h.spatial_resampling_filter_flag,
        "el_spatial_resampling_filter_flag" => h.el_spatial_resampling_filter_flag,
        "disable_residual_flag" => h.disable_residual_flag,
    }
    Ok(())
}

/// The pieces of one curve, as ffprobe prints them under the component.
fn piece_fields(
    f: &mut Fields,
    c: usize,
    curve: &DoviReshapingCurve,
    denom: u64,
) -> Result<(), String> {
    for p in 0..curve.pivots.len() - 1 {
        let key = |name: &str| format!("components.component.{c}.pieces.piece.{p}.{name}");
        let mut coefs = Vec::new();
        match curve.mapping_idc {
            DoviMappingMethod::Polynomial => {
                let poly = curve.polynomial.as_ref().ok_or("no polynomial")?;
                put_int(f, &key("mapping_idc"), 0);
                put_str(f, &key("mapping_idc_name"), "polynomial");
                let order = poly.poly_order_minus1[p] + 1;
                put_int(f, &key("poly_order"), order.into());
                let ints = &poly.poly_coef_int[p];
                for (int, frac) in ints.iter().zip(&poly.poly_coef[p]) {
                    coefs.push(coef(*int, *frac, denom)?.to_string());
                }
                put_list(f, &key("poly_coef"), &coefs);
            }
            DoviMappingMethod::MMR => {
                let mmr = curve.mmr.as_ref().ok_or("no MMR")?;
                put_int(f, &key("mapping_idc"), 1);
                put_str(f, &key("mapping_idc_name"), "mmr");
                let order = mmr.mmr_order_minus1[p] + 1;
                put_int(f, &key("mmr_order"), order.into());
                let constant = coef(mmr.mmr_constant_int[p], mmr.mmr_constant[p], denom)?;
                put_int(f, &key("mmr_constant"), constant.into());
                let rows = mmr.mmr_coef_int[p].iter().zip(&mmr.mmr_coef[p]);
                for (row_int, row) in rows {
                    for (int, frac) in row_int.iter().zip(row) {
                        coefs.push(coef(*int, *frac, denom)?.to_string());
                    }
                }
                put_list(f, &key("mmr_coef"), &coefs);
            }
        }
    }
    Ok(())
}

fn nlq_fields(f: &mut Fields, c: usize, nlq: &RpuDataNlq, denom: u64) -> Result<(), String> {
    let key = |name: &str| format!("components.component.{c}.{name}");
    put_int(f, &key("nlq_offset"), nlq.nlq_offset[c].into());
    let (int, frac) = (nlq.vdr_in_max_int[c], nlq.vdr_in_max[c]);
    put_int(f, &key("vdr_in_max"), ucoef(int, frac, denom)?.into());
    let int = nlq.linear_deadzone_slope_int[c];
    let frac = nlq.linear_deadzone_slope[c];
    let slope = ucoef(int, frac, denom)?;
    put_int(f, &key("linear_deadzone_slope"), slope.into());
    let int = nlq.linear_deadzone_threshold_int[c];
    let frac = nlq.linear_deadzone_threshold[c];
    let threshold = ucoef(int, frac, denom)?;
    put_int(f, &key("linear_deadzone_threshold"), threshold.into());
    Ok(())
}

fn mapping_fields(f: &mut Fields, m: &RpuDataMapping, denom: u64) -> Result<(), String> {
    put_ints! { f;
        "vdr_rpu_id" => m.vdr_rpu_id,
        "mapping_color_space" => m.mapping_color_space,
        "mapping_chroma_format_idc" => m.mapping_chroma_format_idc,
        "num_x_partitions" => m.num_x_partitions_minus1 + 1,
        "num_y_partitions" => m.num_y_partitions_minus1 + 1,
    }
    if m.nlq_method_idc.is_some() {
        put_int(f, "nlq_method_idc", 0);
        put_str(f, "nlq_method_idc_name", "linear_dz");
    } else {
        put_int(f, "nlq_method_idc", -1);
        put_str(f, "nlq_method_idc_name", "none");
    }
    for (c, curve) in m.curves.iter().enumerate() {
        // FFmpeg adds up the pivot values it reads and clips the sums to 16 bits.
        let mut sum = 0u64;
        let mut pivots = Vec::new();
        for pivot in &curve.pivots {
            sum += u64::from(*pivot);
            pivots.push(sum.min(65535).to_string());
        }
        put_list(f, &format!("components.component.{c}.pivots"), &pivots);
        piece_fields(f, c, curve, denom)?;
        if let Some(nlq) = &m.nlq {
            nlq_fields(f, c, nlq, denom)?;
        }
    }
    Ok(())
}

/// FFmpeg keeps an offset above `i32::MAX` in an `AVRational` by halving both parts.
fn offset_text(offset: u32) -> String {
    if offset > i32::MAX as u32 {
        format!("{}/{}", offset >> 1, 1u32 << 27)
    } else {
        format!("{offset}/{}", 1u32 << 28)
    }
}

fn color_fields(f: &mut Fields, d: &VdrDmData) -> Result<(), String> {
    if d.affected_dm_metadata_id != d.current_dm_metadata_id {
        return Err("the two DM metadata ids differ".to_string());
    }
    put_ints! { f;
        "dm_metadata_id" => d.affected_dm_metadata_id,
        "scene_refresh_flag" => d.scene_refresh_flag,
        "signal_eotf" => d.signal_eotf,
        "signal_eotf_param0" => d.signal_eotf_param0,
        "signal_eotf_param1" => d.signal_eotf_param1,
        "signal_eotf_param2" => d.signal_eotf_param2,
        "signal_bit_depth" => d.signal_bit_depth,
        "signal_color_space" => d.signal_color_space,
        "signal_chroma_format" => d.signal_chroma_format,
        "signal_full_range_flag" => d.signal_full_range_flag,
        "source_min_pq" => d.source_min_pq,
        "source_max_pq" => d.source_max_pq,
        "source_diagonal" => d.source_diagonal,
    }
    let ycc = vec![
        format!("{}/8192", d.ycc_to_rgb_coef0),
        format!("{}/8192", d.ycc_to_rgb_coef1),
        format!("{}/8192", d.ycc_to_rgb_coef2),
        format!("{}/8192", d.ycc_to_rgb_coef3),
        format!("{}/8192", d.ycc_to_rgb_coef4),
        format!("{}/8192", d.ycc_to_rgb_coef5),
        format!("{}/8192", d.ycc_to_rgb_coef6),
        format!("{}/8192", d.ycc_to_rgb_coef7),
        format!("{}/8192", d.ycc_to_rgb_coef8),
    ];
    put_list(f, "ycc_to_rgb_matrix", &ycc);
    let offsets = vec![
        offset_text(d.ycc_to_rgb_offset0),
        offset_text(d.ycc_to_rgb_offset1),
        offset_text(d.ycc_to_rgb_offset2),
    ];
    put_list(f, "ycc_to_rgb_offset", &offsets);
    let lms = vec![
        format!("{}/16384", d.rgb_to_lms_coef0),
        format!("{}/16384", d.rgb_to_lms_coef1),
        format!("{}/16384", d.rgb_to_lms_coef2),
        format!("{}/16384", d.rgb_to_lms_coef3),
        format!("{}/16384", d.rgb_to_lms_coef4),
        format!("{}/16384", d.rgb_to_lms_coef5),
        format!("{}/16384", d.rgb_to_lms_coef6),
        format!("{}/16384", d.rgb_to_lms_coef7),
        format!("{}/16384", d.rgb_to_lms_coef8),
    ];
    put_list(f, "rgb_to_lms_matrix", &lms);
    Ok(())
}

/// The keys and values that ffprobe prints for the metadata of an RPU. `vdr` keeps the mappings
/// by id, for an RPU that reuses one.
fn expected_fields(rpu: &Rpu, vdr: &mut Vdr) -> Result<Fields, String> {
    let mut f = Fields::new();
    header_fields(&mut f, rpu)?;
    let id = match &rpu.rpu_data_mapping {
        Some(m) => {
            vdr.insert(m.vdr_rpu_id, m.clone());
            m.vdr_rpu_id
        }
        None if vdr.contains_key(&rpu.header.prev_vdr_rpu_id) => rpu.header.prev_vdr_rpu_id,
        None => 0,
    };
    let mapping = vdr.get(&id).ok_or("unknown previous RPU id")?;
    mapping_fields(&mut f, mapping, rpu.header.coefficient_log2_denom)?;
    let dm = rpu.vdr_dm_data.as_ref().ok_or("no DM metadata")?;
    color_fields(&mut f, dm)?;
    Ok(f)
}

/// The frame, the index of the side data and the key of a flat ffprobe line, if it is in the
/// side data list of a frame.
fn split_side_data(key: &str) -> Option<(usize, usize, &str)> {
    let rest = key.strip_prefix("frames.frame.")?;
    let (frame, rest) = rest.split_once('.')?;
    let rest = rest.strip_prefix("side_data_list.side_data.")?;
    let (index, leaf) = rest.split_once('.')?;
    Some((frame.parse().ok()?, index.parse().ok()?, leaf))
}

/// The keys and values printed under the "Dolby Vision Metadata" side data of each frame.
fn dovi_blocks(text: &str) -> BTreeMap<usize, Fields> {
    let lines: Vec<(&str, &str)> = text.lines().filter_map(|l| l.split_once('=')).collect();
    let mut index = BTreeMap::new();
    for (key, value) in &lines {
        let Some((frame, at, leaf)) = split_side_data(key) else {
            continue;
        };
        if leaf == "side_data_type" && *value == "\"Dolby Vision Metadata\"" {
            let old = index.insert(frame, at);
            assert!(old.is_none(), "frame {frame}: two metadata blocks");
        }
    }
    let mut blocks: BTreeMap<usize, Fields> = BTreeMap::new();
    for (key, value) in &lines {
        let Some((frame, at, leaf)) = split_side_data(key) else {
            continue;
        };
        if index.get(&frame) == Some(&at) && leaf != "side_data_type" {
            let block = blocks.entry(frame).or_default();
            block.insert(leaf.to_string(), value.to_string());
        }
    }
    blocks
}

/// Compares what ffprobe printed for a frame with what we expect; the number of keys compared.
fn compare_frame(frame: usize, printed: &Fields, want: &Fields) -> usize {
    let mut compared = 0;
    for (key, value) in printed {
        if let Some(expect) = want.get(key) {
            assert_eq!(value, expect, "frame {frame}: {key}");
            compared += 1;
        } else {
            let known = UNMAPPED.contains(&key.as_str());
            assert!(known, "frame {frame}: {key} is not compared");
        }
    }
    for key in want.keys() {
        let seen = printed.contains_key(key);
        assert!(seen, "frame {frame}: {key} was not printed");
    }
    compared
}

/// Row 4: the metadata that ffprobe (libdav1d, CRC checked) prints for frame N of the AV1 stream
/// is our parse of RPU N of `p84.bin`, key by key. The frames are in decode order, which is the
/// display order: the encode has no hidden frames.
#[test]
fn av1_probe_matches() {
    let Some(dir) = av1_dir() else {
        return;
    };
    let split = read_payloads(&dir.join("p84.bin"));
    let payloads = split.unwrap_or_else(|e| panic!("p84.bin: {e}"));
    let probe = read_gate_file(&dir, "p84.av1.probe.txt");
    let blocks = dovi_blocks(&String::from_utf8_lossy(&probe));
    assert_eq!(blocks.len(), payloads.len(), "frames with metadata");
    let limits = Limits::default();
    let cancel = AtomicBool::new(false);
    let mut vdr = Vdr::new();
    let mut keys = 0;
    for (n, payload) in payloads.iter().enumerate() {
        let parsed = Rpu::parse(payload, &limits, &cancel);
        let rpu = parsed.unwrap_or_else(|e| panic!("RPU {n}: {e:?}"));
        let built = expected_fields(&rpu, &mut vdr);
        let want = built.unwrap_or_else(|e| panic!("RPU {n}: {e}"));
        let Some(printed) = blocks.get(&n) else {
            panic!("frame {n}: no metadata");
        };
        keys += compare_frame(n, printed, &want);
    }
    let n = payloads.len();
    println!("ffprobe printed our parse of {n} RPUs ({keys} keys)");
}

/// The frames of the source stream and of `src.yuv`.
const SRC_FRAMES: usize = 48;
/// The size of the source pictures and of the copy.
const SRC_SIZE: (usize, usize) = (256, 144);
const COPY_SIZE: (usize, usize) = (128, 72);

/// The directory of the gate files if row 5 is on: `DOVI_GATE_DIR` and `DOVI_GATE_REWRITE` are
/// set.
fn rewrite_dir() -> Option<PathBuf> {
    let Some(dir) = std::env::var_os("DOVI_GATE_DIR") else {
        println!("DOVI_GATE_DIR is not set: gate test skipped");
        return None;
    };
    if std::env::var_os("DOVI_GATE_REWRITE").is_none() {
        println!("DOVI_GATE_REWRITE is not set: gate test skipped");
        return None;
    }
    Some(PathBuf::from(dir))
}

/// The source frames that the copy keeps out of `frames`: every frame but those with
/// `i % 4 == 2`.
fn kept_frames(frames: usize) -> Vec<usize> {
    (0..frames).filter(|i| i % 4 != 2).collect()
}

/// The parsed RPUs of `p84.bin`.
fn parse_p84(dir: &Path) -> Vec<Rpu> {
    let split = read_payloads(&dir.join("p84.bin"));
    let payloads = split.unwrap_or_else(|e| panic!("p84.bin: {e}"));
    assert_eq!(payloads.len(), SRC_FRAMES, "RPU count");
    let limits = Limits::default();
    let cancel = AtomicBool::new(false);
    let mut rpus = Vec::new();
    for (i, payload) in payloads.iter().enumerate() {
        let parsed = Rpu::parse(payload, &limits, &cancel);
        rpus.push(parsed.unwrap_or_else(|e| panic!("RPU {i}: {e:?}")));
    }
    rpus
}

/// The L5 block of the CM v2.9 part of an RPU.
fn level5(rpu: &mut Rpu) -> Option<&mut dovi::rpu::ext::ExtMetadataBlockLevel5> {
    let dm = rpu.vdr_dm_data.as_mut()?.cmv29_metadata.as_mut()?;
    dm.ext_metadata_blocks.iter_mut().find_map(|b| match b {
        ExtMetadataBlock::Level5(l5) => Some(l5),
        _ => None,
    })
}

/// Row 5: the p84 RPUs through the rewrite give 36 RPUs that are the source RPUs but for L5 and
/// the scene cut flag, and the written bytes parse back to the same value. The RPUs go to
/// `p84.rewritten.bin` as Annex B NAL units after a 4-byte start code, the form that
/// `inject_hevc` reads.
#[test]
fn rewrite_matches() {
    let Some(dir) = rewrite_dir() else {
        return;
    };
    let sources = parse_p84(&dir);
    let limits = Limits::default();
    let cancel = AtomicBool::new(false);
    let scale = Scale {
        from: (SRC_SIZE.0 as u32, SRC_SIZE.1 as u32),
        to: (COPY_SIZE.0 as u32, COPY_SIZE.1 as u32),
    };
    let mut rewriter = Rewriter::new(Some(scale), &limits).expect("rewriter");
    let mut outs = Vec::new();
    for (i, src) in sources.iter().enumerate() {
        let kept = i % 4 != 2;
        let pushed = rewriter.push(src.clone(), kept, &cancel);
        let got = pushed.unwrap_or_else(|e| panic!("RPU {i}: {e:?}"));
        assert_eq!(got.is_some(), kept, "RPU {i}: kept or dropped");
        if let Some(rpu) = got {
            outs.push((i, rpu));
        }
    }
    assert_eq!(outs.len(), 36, "RPUs out");
    let mut cuts = Vec::new();
    let mut list = Vec::new();
    for (i, out) in &outs {
        let mut got = out.clone();
        let flag = got.vdr_dm_data.as_ref().map(|d| d.scene_refresh_flag);
        if flag == Some(1) {
            cuts.push(*i);
        }
        let mut src = sources[*i].clone();
        let src_l5 = level5(&mut src).unwrap_or_else(|| panic!("RPU {i}: no L5 in the source"));
        let src_l5 = src_l5.clone();
        let l5 = level5(&mut got).unwrap_or_else(|| panic!("RPU {i}: no L5 out"));
        let edges = (
            l5.active_area_left_offset,
            l5.active_area_right_offset,
            l5.active_area_top_offset,
            l5.active_area_bottom_offset,
        );
        assert_eq!(edges, (0, 0, 20, 20), "RPU {i}: L5");
        *l5 = src_l5;
        let src_flag = src.vdr_dm_data.as_ref().map(|d| d.scene_refresh_flag);
        let dm = got.vdr_dm_data.as_mut().expect("DM data");
        dm.scene_refresh_flag = src_flag.expect("source DM data");
        // The CRC is not part of the comparison: `write` computes a fresh one.
        got.rpu_data_crc32 = src.rpu_data_crc32;
        assert!(
            got == src,
            "RPU {i}: a field other than L5 or the flag differs"
        );

        let written = out.write(&limits, &cancel);
        let bytes = written.unwrap_or_else(|e| panic!("RPU {i}: write: {e:?}"));
        let parsed = Rpu::parse(&bytes, &limits, &cancel);
        let parsed = parsed.unwrap_or_else(|e| panic!("RPU {i}: parse: {e:?}"));
        let mut want = out.clone();
        want.rpu_data_crc32 = parsed.rpu_data_crc32;
        assert!(
            parsed == want,
            "RPU {i}: the written bytes parse to another value"
        );
        let nal = nal_from_rpu(&bytes, &limits, &cancel);
        list.extend_from_slice(&[0, 0, 0, 1]);
        list.extend(nal.unwrap_or_else(|e| panic!("RPU {i}: NAL: {e:?}")));
    }
    assert_eq!(cuts, [0, 12, 31, 40], "source frames with a scene cut");
    let path = dir.join("p84.rewritten.bin");
    std::fs::write(&path, &list).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    println!("rewrite kept {} of {} RPUs", outs.len(), sources.len());
}

/// The L1 value (12-bit PQ code, as a float) of each 10-bit luma code, through the luma curve of
/// the RPU. The pivots of a curve are coded as differences: the sum of the first `k + 1` is the
/// pivot `k`, as FFmpeg reads them.
fn luma_lut(rpu: &Rpu) -> Vec<f64> {
    let h = &rpu.header;
    assert_eq!(h.coefficient_data_type, 0, "float coefficients");
    let mapping = rpu.rpu_data_mapping.as_ref().expect("mapping");
    let curve = &mapping.curves[0];
    assert_eq!(
        curve.mapping_idc,
        DoviMappingMethod::Polynomial,
        "luma is not polynomial"
    );
    let poly = curve.polynomial.as_ref().expect("polynomial");
    let mut pivots = Vec::new();
    let mut sum = 0u32;
    for p in &curve.pivots {
        sum += u32::from(*p);
        pivots.push(sum);
    }
    let pieces = pivots.len() - 1;
    let denom = h.coefficient_log2_denom;
    let unit = 2f64.powi(i32::try_from(denom).expect("denominator"));
    let codes = 1u32 << (h.bl_bit_depth_minus8 + 8);
    let (first, last) = (pivots[0], pivots[pieces]);
    let mut lut = Vec::new();
    for code in 0..codes {
        let code = code.clamp(first, last);
        let piece = pivots[..pieces]
            .iter()
            .rposition(|p| *p <= code)
            .expect("piece");
        let x = f64::from(code) / f64::from(codes);
        let (mut y, mut power) = (0.0, 1.0);
        for (int, frac) in poly.poly_coef_int[piece].iter().zip(&poly.poly_coef[piece]) {
            y += coef(*int, *frac, denom).expect("coefficient") as f64 / unit * power;
            power *= x;
        }
        lut.push(4095.0 * y.clamp(0.0, 1.0));
    }
    lut
}

/// The luma samples of frame `n` of a yuv420p10le file with pictures of `size`.
fn luma_of(yuv: &[u8], n: usize, size: (usize, usize)) -> &[u8] {
    let luma = size.0 * size.1 * 2;
    let start = n * luma * 3 / 2;
    yuv.get(start..start + luma).expect("frame in file")
}

/// The minimum, mean and maximum of the L1 values of the luma samples; `None` for no samples.
fn l1_of(luma: &[u8], lut: &[f64]) -> Option<[f64; 3]> {
    let (mut min, mut max, mut sum, mut n) = (f64::MAX, 0.0f64, 0.0, 0u32);
    for s in luma.as_chunks::<2>().0 {
        let code = usize::from(u16::from_le_bytes(*s));
        let l = lut[code.min(lut.len() - 1)];
        min = min.min(l);
        max = max.max(l);
        sum += l;
        n += 1;
    }
    (n > 0).then(|| [min, sum / f64::from(n), max])
}

/// One L1 report: a source and a copy, each a yuv420p10le gate file. The source has `frames`
/// frames of `sizes[0]`, the copy its kept frames of `sizes[1]`; source frame `k` goes through
/// the luma curve of p84 RPU `k`. `note` goes at the end of the report line.
fn l1_report(names: [&str; 2], frames: usize, sizes: [(usize, usize); 2], note: &str) {
    let Some(dir) = rewrite_dir() else {
        return;
    };
    let sources = parse_p84(&dir);
    assert!(frames <= sources.len(), "more frames than RPUs");
    let src_yuv = read_gate_file(&dir, names[0]);
    let copy_yuv = read_gate_file(&dir, names[1]);
    let kept = kept_frames(frames);
    let [src_size, copy_size] = sizes;
    let src_bytes = frames * src_size.0 * src_size.1 * 3;
    assert_eq!(src_yuv.len(), src_bytes, "{} size", names[0]);
    let copy_bytes = kept.len() * copy_size.0 * copy_size.1 * 3;
    assert_eq!(copy_yuv.len(), copy_bytes, "{} size", names[1]);
    let mut worst = [0.0f64; 3];
    for (j, k) in kept.iter().enumerate() {
        let lut = luma_lut(&sources[*k]);
        let a = l1_of(luma_of(&src_yuv, *k, src_size), &lut).expect("source frame has luma");
        let b = l1_of(luma_of(&copy_yuv, j, copy_size), &lut).expect("copy frame has luma");
        let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        println!(
            "frame {k} min {:.1} avg {:.1} max {:.1} delta min {:+.1} avg {:+.1} max {:+.1}",
            a[0], a[1], a[2], d[0], d[1], d[2]
        );
        for (w, v) in worst.iter_mut().zip(d) {
            *w = w.max(v.abs());
        }
    }
    println!(
        "L1 gap report: max |delta| min {:.1} avg {:.1} max {:.1} (12-bit PQ codes, {} frames{})",
        worst[0],
        worst[1],
        worst[2],
        kept.len(),
        note
    );
}

/// Row 5, report only: how far an L1 computed from the luma of the scaled copy would be from
/// one computed from the luma of the source frame. Both go through the luma curve of the source
/// RPU. Nothing is asserted about the numbers.
#[test]
fn l1_gap_report() {
    let names = ["src.yuv", "copy.yuv"];
    l1_report(names, SRC_FRAMES, [SRC_SIZE, COPY_SIZE], "");
}

/// Row 5, report only: the same on 24 frames of a 1920x1080 clip of soft gradients and shapes
/// with mild noise, scaled to 960x540. Both encodes are x265 ultrafast, which loses more than a
/// real encode, so the line says so.
#[test]
fn l1_gap_report_smooth() {
    let names = ["smooth_src.yuv", "smooth_copy.yuv"];
    let sizes = [(1920, 1080), (960, 540)];
    l1_report(names, 24, sizes, ", 1920x1080 to 960x540, x265 ultrafast");
}
