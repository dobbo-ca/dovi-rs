//! The oracle of the gate: the pinned `dolby_vision` crate as the reference for the dovi crate.
//!
//! - `oracle dump <RPU.bin>` parses every RPU of an RPU list file (Annex B NAL units, as made by
//!   `dovi_tool generate`), serializes each `DoviRpu` with serde_json and prints one line per
//!   field, `<rpu index>.<path>=<value>`.
//! - `oracle write <RPU.bin> <out.bin>` parses every RPU and writes it back with the crate's
//!   writer. `out.bin` is the written payloads (they start with 0x19, with no emulation
//!   prevention), each after its length as 4 bytes, big endian.
//! - `oracle t35 <RPU.bin> <out.bin>` writes the crate's own T.35 bytes of the AV1 metadata OBU
//!   for every RPU (`write_av1_rpu_metadata_obu_t35_complete`: 0xB5 to the EMDF padding), each
//!   after its length.
//! - `oracle unwrap <t35.bin> <out.bin>` reads length-prefixed T.35 payloads (of the dovi
//!   crate), parses each with `parse_itu_t35_dovi_metadata_obu`, and writes the RPU back with
//!   `write_rpu`, each after its length.
//!
//! The flattening rules of `dump`, which `examples/dump.rs` of the dovi crate follows:
//!
//! - An object: each key is appended to the path after a dot, in the order of the object (the
//!   field order of the crate's serialization, kept by serde_json's `preserve_order`). An empty
//!   object is an error.
//! - An array: each element is appended with its index, as a number. An empty array is the line
//!   `<path>=[]`.
//! - A scalar is printed as compact JSON: an integer, `true`, `false`, `null` or a quoted
//!   string. A number that is not an integer is an error.
//!
//! Any other shape is an error and the exit status is 1, so a new field of the crate that this
//! flattening does not handle can never drop out of the comparison silently.

use dolby_vision::rpu::dovi_rpu::DoviRpu;
use serde_json::Value;

/// The NAL units of an Annex B byte stream, with their 2-byte header and escaped bytes.
fn split_nals(data: &[u8]) -> Result<Vec<&[u8]>, String> {
    let mut codes = Vec::new();
    for (i, w) in data.windows(3).enumerate() {
        if w == [0, 0, 1] {
            codes.push(i);
        }
    }
    let first = *codes.first().ok_or("no start code")?;
    if data[..first].iter().any(|b| *b != 0) {
        return Err("bytes before the first start code".to_string());
    }
    let mut nals = Vec::new();
    for (n, code) in codes.iter().enumerate() {
        let start = code + 3;
        let mut end = data.len();
        if let Some(next) = codes.get(n + 1) {
            end = *next;
            // The zero byte of a 4-byte start code.
            if end > start && data[end - 1] == 0 {
                end -= 1;
            }
        }
        nals.push(&data[start..end]);
    }
    Ok(nals)
}

fn parse_all(path: &str) -> Result<Vec<DoviRpu>, String> {
    let data = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let mut rpus = Vec::new();
    for (i, nal) in split_nals(&data)?.into_iter().enumerate() {
        let rpu = DoviRpu::parse_unspec62_nalu(nal).map_err(|e| format!("RPU {i}: {e:#}"))?;
        rpus.push(rpu);
    }
    if rpus.is_empty() {
        return Err(format!("{path}: no RPU"));
    }
    Ok(rpus)
}

fn line(out: &mut String, path: &str, value: &str) {
    out.push_str(path);
    out.push('=');
    out.push_str(value);
    out.push('\n');
}

fn flatten(path: &str, value: &Value, out: &mut String) -> Result<(), String> {
    match value {
        Value::Null | Value::Bool(_) | Value::String(_) => line(out, path, &value.to_string()),
        Value::Number(n) if n.is_i64() || n.is_u64() => line(out, path, &value.to_string()),
        Value::Number(n) => return Err(format!("{path}: the number {n} is not an integer")),
        Value::Array(items) => {
            if items.is_empty() {
                line(out, path, "[]");
            }
            for (i, item) in items.iter().enumerate() {
                flatten(&format!("{path}.{i}"), item, out)?;
            }
        }
        Value::Object(map) => {
            if map.is_empty() {
                return Err(format!("{path}: an empty object"));
            }
            for (key, item) in map {
                flatten(&format!("{path}.{key}"), item, out)?;
            }
        }
    }
    Ok(())
}

fn dump(input: &str) -> Result<(), String> {
    let mut out = String::new();
    for (i, rpu) in parse_all(input)?.iter().enumerate() {
        let value = serde_json::to_value(rpu).map_err(|e| format!("RPU {i}: {e}"))?;
        if !value.is_object() {
            return Err(format!("RPU {i}: not serialized as an object"));
        }
        flatten(&i.to_string(), &value, &mut out)?;
    }
    print!("{out}");
    Ok(())
}

fn write_back(input: &str, output: &str) -> Result<(), String> {
    let mut out = Vec::new();
    for (i, rpu) in parse_all(input)?.iter().enumerate() {
        let payload = rpu.write_rpu().map_err(|e| format!("RPU {i}: {e:#}"))?;
        let len = u32::try_from(payload.len()).map_err(|e| e.to_string())?;
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(&payload);
    }
    std::fs::write(output, out).map_err(|e| format!("{output}: {e}"))
}

fn push_with_length(out: &mut Vec<u8>, payload: &[u8]) -> Result<(), String> {
    let len = u32::try_from(payload.len()).map_err(|e| e.to_string())?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(payload);
    Ok(())
}

/// `DoviRpu::write_av1_rpu_metadata_obu_t35_complete` of every RPU: the T.35 bytes of the
/// metadata OBU, from the country code 0xB5 to the EMDF padding (no OBU trailing bits).
fn t35(input: &str, output: &str) -> Result<(), String> {
    let mut out = Vec::new();
    for (i, rpu) in parse_all(input)?.iter().enumerate() {
        let payload = rpu
            .write_av1_rpu_metadata_obu_t35_complete()
            .map_err(|e| format!("RPU {i}: {e:#}"))?;
        push_with_length(&mut out, &payload)?;
    }
    std::fs::write(output, out).map_err(|e| format!("{output}: {e}"))
}

/// Parses each length-prefixed T.35 payload with `DoviRpu::parse_itu_t35_dovi_metadata_obu` and
/// writes the RPU back with `write_rpu`, each after its length.
fn unwrap(input: &str, output: &str) -> Result<(), String> {
    let data = std::fs::read(input).map_err(|e| format!("{input}: {e}"))?;
    let mut rest = data.as_slice();
    let mut out = Vec::new();
    let mut n = 0;
    while !rest.is_empty() {
        let (head, tail) = rest.split_at_checked(4).ok_or("truncated length")?;
        let len = u32::from_be_bytes(head.try_into().map_err(|_| "length")?);
        let (body, tail) = tail.split_at_checked(len as usize).ok_or("truncated payload")?;
        let rpu = DoviRpu::parse_itu_t35_dovi_metadata_obu(body)
            .map_err(|e| format!("T.35 payload {n}: {e:#}"))?;
        let payload = rpu.write_rpu().map_err(|e| format!("T.35 payload {n}: {e:#}"))?;
        push_with_length(&mut out, &payload)?;
        rest = tail;
        n += 1;
    }
    if n == 0 {
        return Err(format!("{input}: no T.35 payload"));
    }
    std::fs::write(output, out).map_err(|e| format!("{output}: {e}"))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        ["dump", input] => dump(input),
        ["write", input, output] => write_back(input, output),
        ["t35", input, output] => t35(input, output),
        ["unwrap", input, output] => unwrap(input, output),
        _ => Err("usage: oracle dump <RPU.bin> | oracle write <RPU.bin> <out.bin> | \
                  oracle t35 <RPU.bin> <out.bin> | oracle unwrap <t35.bin> <out.bin>"
            .to_string()),
    };
    if let Err(e) = result {
        eprintln!("oracle: {e}");
        std::process::exit(1);
    }
}
