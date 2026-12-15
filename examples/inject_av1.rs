//! Puts one RPU in a metadata OBU in every temporal unit of an AV1 IVF file.
//!
//! Usage: `inject_av1 [--corrupt-crc <index>] [--dump-t35 <file>] <in.ivf> <RPU.bin> <out.ivf>`.
//! `RPU.bin` is an RPU list file (the output of `dovi_tool generate`). The RPUs are taken in
//! order, one per temporal unit (one IVF frame): the count must equal the number of temporal
//! units, else the exit code is non-zero.
//!
//! Each RPU goes through `dovi::av1::t35_from_rpu` and is written as a metadata OBU
//! (`obu_type` 5, with `obu_has_size_field`): `metadata_type` 4 (ITU-T T.35) as a leb128, the T.35
//! bytes, and the OBU trailing bits, one 0x80 byte (the T.35 bytes end on a byte boundary, so the
//! trailing bits are the single byte 0x80). The OBU is put before the first frame header OBU or
//! frame OBU of the temporal unit, after the temporal delimiter and any sequence header. Every
//! OBU of the input must have a size field.
//!
//! This puts the RPU before each frame, so it assumes each temporal unit holds one shown frame
//! (the gate encodes without look-ahead frames).
//!
//! `--corrupt-crc <index>` flips one bit of the CRC32 of the RPU at that index (counted from 0),
//! so that a decoder that checks the CRC rejects it. `--dump-t35 <file>` writes the T.35 bytes of
//! every RPU to a file, each after its length as 4 bytes, big endian, for the oracle.

use dovi::Limits;
use dovi::av1::t35_from_rpu;
use std::sync::atomic::AtomicBool;

#[path = "../tests/common/mod.rs"]
mod common;

const USAGE: &str =
    "usage: inject_av1 [--corrupt-crc <index>] [--dump-t35 <file>] <in.ivf> <RPU.bin> <out.ivf>";

const IVF_HEADER: usize = 32;
const IVF_FRAME_HEADER: usize = 12;

/// An IVF frame: its 8 byte timestamp and its temporal unit.
struct Frame<'a> {
    pts: &'a [u8],
    unit: &'a [u8],
}

fn le32(data: &[u8], at: usize) -> Result<u32, String> {
    let end = at.checked_add(4).ok_or("offset overflow")?;
    let bytes = data.get(at..end).ok_or("truncated")?;
    let bytes: [u8; 4] = bytes.try_into().map_err(|_| "truncated")?;
    Ok(u32::from_le_bytes(bytes))
}

/// The frames of an IVF file after its 32 byte header.
fn ivf_frames(data: &[u8]) -> Result<Vec<Frame<'_>>, String> {
    if data.get(..4) != Some(&b"DKIF"[..]) {
        return Err("not an IVF file".to_string());
    }
    // Version 0, header length 32, both 16 bits, little endian.
    if data.get(4..8) != Some(&[0u8, 0, 32, 0][..]) {
        return Err("unexpected IVF version or header length".to_string());
    }
    let mut frames = Vec::new();
    let mut at = IVF_HEADER;
    while at < data.len() {
        let size = le32(data, at)?;
        let size = usize::try_from(size).map_err(|e| e.to_string())?;
        let start = at + IVF_FRAME_HEADER;
        let end = start.checked_add(size).ok_or("frame size overflow")?;
        let pts = data.get(at + 4..start).ok_or("truncated frame header")?;
        let unit = data.get(start..end).ok_or("truncated frame")?;
        frames.push(Frame { pts, unit });
        at = end;
    }
    Ok(frames)
}

/// A leb128 value and the number of bytes it takes.
fn read_leb128(data: &[u8]) -> Result<(usize, usize), String> {
    let mut value = 0usize;
    for i in 0..8 {
        let byte = *data.get(i).ok_or("truncated leb128")?;
        value |= usize::from(byte & 0x7F) << (7 * i);
        if byte & 0x80 == 0 {
            return Ok((value, i + 1));
        }
    }
    Err("leb128 longer than 8 bytes".to_string())
}

fn push_leb128(out: &mut Vec<u8>, mut value: usize) {
    loop {
        let low = (value & 0x7F) as u8;
        value >>= 7;
        if value == 0 {
            out.push(low);
            return;
        }
        out.push(low | 0x80);
    }
}

/// The offset of the first frame header OBU or frame OBU of a temporal unit.
fn first_frame_obu(unit: &[u8]) -> Result<usize, String> {
    let mut at = 0;
    while at < unit.len() {
        let header = *unit.get(at).ok_or("truncated OBU")?;
        let kind = (header >> 3) & 0x0F;
        if header & 0x80 != 0 || header & 0x02 == 0 {
            return Err(format!("OBU at {at}: forbidden bit set or no size field"));
        }
        if kind == 3 || kind == 6 {
            return Ok(at);
        }
        let header_len = 1 + usize::from((header >> 2) & 1);
        let rest = unit.get(at + header_len..).ok_or("truncated OBU")?;
        let (size, leb) = read_leb128(rest)?;
        let total = header_len + leb + size;
        at = at.checked_add(total).ok_or("OBU size overflow")?;
    }
    Err("no frame header or frame OBU".to_string())
}

/// A metadata OBU of type ITU-T T.35 around the T.35 bytes.
fn metadata_obu(t35: &[u8]) -> Vec<u8> {
    let mut obu = vec![(5 << 3) | 0x02];
    push_leb128(&mut obu, t35.len() + 2);
    obu.push(4);
    obu.extend_from_slice(t35);
    obu.push(0x80);
    obu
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
    let mut dump = None;
    while args.first().is_some_and(|a| a.starts_with("--")) {
        let flag = args.remove(0);
        if args.is_empty() {
            return Err(USAGE.to_string());
        }
        let value = args.remove(0);
        match flag.as_str() {
            "--corrupt-crc" => {
                let index = value.parse::<usize>();
                corrupt = Some(index.map_err(|e| format!("--corrupt-crc: {e}"))?);
            }
            "--dump-t35" => dump = Some(value),
            _ => return Err(USAGE.to_string()),
        }
    }
    let [input, rpus, out] = args.as_slice() else {
        return Err(USAGE.to_string());
    };
    let read = std::fs::read(input);
    let data = read.map_err(|e| format!("{input}: {e}"))?;
    let read = std::fs::read(rpus);
    let list = read.map_err(|e| format!("{rpus}: {e}"))?;
    let split = common::payloads(&list);
    let mut payloads = split.map_err(|e| format!("{rpus}: {e}"))?;
    let frames = ivf_frames(&data).map_err(|e| format!("{input}: {e}"))?;
    if frames.len() != payloads.len() {
        let (u, r) = (frames.len(), payloads.len());
        return Err(format!("{u} temporal units in {input}, {r} RPUs in {rpus}"));
    }
    if let Some(index) = corrupt {
        let payload = payloads.get_mut(index);
        let payload = payload.ok_or("--corrupt-crc: no such RPU")?;
        corrupt_crc(payload).map_err(|e| format!("RPU {index}: {e}"))?;
    }
    let limits = Limits::default();
    let cancel = AtomicBool::new(false);
    let header = data.get(..IVF_HEADER).ok_or("truncated IVF header")?;
    let mut file = header.to_vec();
    let mut t35_list = Vec::new();
    for (i, (frame, payload)) in frames.iter().zip(&payloads).enumerate() {
        let t35 = t35_from_rpu(payload, &limits, &cancel);
        let t35 = t35.map_err(|e| format!("RPU {i}: {e:?}"))?;
        let at = first_frame_obu(frame.unit).map_err(|e| format!("unit {i}: {e}"))?;
        let (head, tail) = frame.unit.split_at(at);
        let obu = metadata_obu(&t35);
        let size = head.len() + obu.len() + tail.len();
        let size = u32::try_from(size).map_err(|e| e.to_string())?;
        file.extend_from_slice(&size.to_le_bytes());
        file.extend_from_slice(frame.pts);
        file.extend_from_slice(head);
        file.extend_from_slice(&obu);
        file.extend_from_slice(tail);
        let len = u32::try_from(t35.len()).map_err(|e| e.to_string())?;
        t35_list.extend_from_slice(&len.to_be_bytes());
        t35_list.extend_from_slice(&t35);
    }
    if let Some(path) = dump {
        let written = std::fs::write(&path, &t35_list);
        written.map_err(|e| format!("{path}: {e}"))?;
    }
    let written = std::fs::write(out, &file);
    written.map_err(|e| format!("{out}: {e}"))
}

fn main() {
    if let Err(e) = run() {
        eprintln!("inject_av1: {e}");
        std::process::exit(1);
    }
}
