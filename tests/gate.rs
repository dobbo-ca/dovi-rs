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

use dovi::Limits;
use dovi::rpu::Rpu;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

mod common;

/// A `.bin` file that is not an oracle output.
fn is_input(path: &Path) -> bool {
    let name = path.to_string_lossy();
    let output = name.ends_with(".oracle.bin") || name.ends_with(".extracted.bin");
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
