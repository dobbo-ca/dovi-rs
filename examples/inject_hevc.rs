//! Puts one RPU after every access unit of an HEVC Annex B stream.
//!
//! Usage: `inject_hevc [--corrupt-crc <index>] <base.hevc> <RPU.bin> <out.hevc>`. `RPU.bin` is an
//! RPU list file (the output of `dovi_tool generate`). The RPUs are taken in order, one per access
//! unit, in decode order: the count must equal the number of access units, else the exit code is
//! non-zero. Each RPU is written as a NAL unit of type 62 by `dovi::hevc::nal_from_rpu`, after
//! the last NAL unit of its access unit.
//!
//! An access unit starts at an access unit delimiter, at a VPS, SPS, PPS or prefix SEI after a
//! slice, or at a slice with `first_slice_segment_in_pic_flag` set after a slice.
//!
//! `--corrupt-crc <index>` flips one bit of the CRC32 of the RPU at that index (counted from 0),
//! so that a decoder that checks the CRC rejects it. The gate uses it to show that the check runs.

use dovi::Limits;
use dovi::hevc::nal_from_rpu;
use std::sync::atomic::AtomicBool;

#[path = "../tests/common/mod.rs"]
mod common;

const USAGE: &str = "usage: inject_hevc [--corrupt-crc <index>] <base.hevc> <RPU.bin> <out.hevc>";

/// The NAL units of an Annex B stream, without start codes and without trailing zero bytes.
fn split_nals(data: &[u8]) -> Result<Vec<&[u8]>, String> {
    let mut codes = Vec::new();
    for (i, w) in data.windows(3).enumerate() {
        if w == [0, 0, 1] {
            codes.push(i);
        }
    }
    let first = *codes.first().ok_or("no start code")?;
    let leading = data.get(..first).ok_or("bad start code")?;
    if leading.iter().any(|b| *b != 0) {
        return Err("bytes before the first start code".to_string());
    }
    let mut out = Vec::new();
    for (n, code) in codes.iter().enumerate() {
        let start = code + 3;
        let end = codes.get(n + 1).copied().unwrap_or(data.len());
        let nal = data.get(start..end).ok_or("bad NAL range")?;
        let len = nal.iter().rposition(|b| *b != 0).map_or(0, |p| p + 1);
        let nal = nal.get(..len).ok_or("bad NAL range")?;
        if nal.len() < 3 {
            return Err(format!("NAL {n}: shorter than 3 bytes"));
        }
        out.push(nal);
    }
    Ok(out)
}

/// The NAL units grouped by access unit.
fn access_units<'a>(nals: &[&'a [u8]]) -> Vec<Vec<&'a [u8]>> {
    let mut units: Vec<Vec<&[u8]>> = Vec::new();
    let mut has_slice = false;
    for &nal in nals {
        let kind = nal.first().map_or(0, |b| (b >> 1) & 0x3F);
        let first_slice = nal.get(2).is_some_and(|b| b & 0x80 != 0);
        let starts = has_slice && (matches!(kind, 32..=35 | 39) || (kind <= 31 && first_slice));
        if starts || units.is_empty() {
            units.push(Vec::new());
            has_slice = false;
        }
        has_slice |= kind <= 31;
        if let Some(unit) = units.last_mut() {
            unit.push(nal);
        }
    }
    units
}

/// Flips the lowest bit of the last CRC32 byte: the RPU ends with the CRC32 and a 0x80 byte,
/// and maybe zero bytes after it.
fn corrupt_crc(payload: &mut [u8]) -> Result<(), String> {
    let last = payload.iter().rposition(|b| *b != 0);
    let end = last.ok_or("empty RPU")?;
    if payload.get(end) != Some(&0x80) {
        return Err("RPU does not end with 0x80".to_string());
    }
    let at = end.checked_sub(1).ok_or("RPU too short")?;
    let byte = payload.get_mut(at).ok_or("RPU too short")?;
    *byte ^= 1;
    Ok(())
}

fn run() -> Result<(), String> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut corrupt = None;
    if args.first().map(String::as_str) == Some("--corrupt-crc") {
        let index = args.get(1).ok_or(USAGE)?;
        let index = index.parse::<usize>();
        corrupt = Some(index.map_err(|e| format!("--corrupt-crc: {e}"))?);
        args = args.split_off(2);
    }
    let [base, rpus, out] = args.as_slice() else {
        return Err(USAGE.to_string());
    };
    let read = std::fs::read(base);
    let data = read.map_err(|e| format!("{base}: {e}"))?;
    let read = std::fs::read(rpus);
    let list = read.map_err(|e| format!("{rpus}: {e}"))?;
    let split = common::payloads(&list);
    let mut payloads = split.map_err(|e| format!("{rpus}: {e}"))?;
    let split = split_nals(&data);
    let nals = split.map_err(|e| format!("{base}: {e}"))?;
    let units = access_units(&nals);
    if units.len() != payloads.len() {
        let (a, r) = (units.len(), payloads.len());
        return Err(format!("{a} access units in {base}, {r} RPUs in {rpus}"));
    }
    if let Some(index) = corrupt {
        let payload = payloads.get_mut(index);
        let payload = payload.ok_or("--corrupt-crc: no such RPU")?;
        corrupt_crc(payload).map_err(|e| format!("RPU {index}: {e}"))?;
    }
    let limits = Limits::default();
    let cancel = AtomicBool::new(false);
    let mut stream = Vec::new();
    for (i, (unit, payload)) in units.iter().zip(&payloads).enumerate() {
        for (n, nal) in unit.iter().enumerate() {
            let code: &[u8] = if n == 0 { &[0, 0, 0, 1] } else { &[0, 0, 1] };
            stream.extend_from_slice(code);
            stream.extend_from_slice(nal);
        }
        let rpu_nal = nal_from_rpu(payload, &limits, &cancel);
        let rpu_nal = rpu_nal.map_err(|e| format!("RPU {i}: {e:?}"))?;
        stream.extend_from_slice(&[0, 0, 1]);
        stream.extend_from_slice(&rpu_nal);
    }
    let written = std::fs::write(out, &stream);
    written.map_err(|e| format!("{out}: {e}"))
}

fn main() {
    if let Err(e) = run() {
        eprintln!("inject_hevc: {e}");
        std::process::exit(1);
    }
}
