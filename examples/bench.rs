//! Times the RPU parse, the write and the two carriages.
//!
//! Usage: `bench <RPU.bin>...`. Each file is the output of `dovi_tool generate`. Every line is the
//! best of 7 runs, in nanoseconds per RPU. Each call must succeed and give the source bytes back.

use dovi::Limits;
use dovi::av1::{rpu_from_t35, t35_from_rpu};
use dovi::hevc::{nal_from_rpu, rpu_from_nal};
use dovi::rpu::Rpu;
use std::hint::black_box;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

#[path = "../tests/common/mod.rs"]
mod common;

/// Passes over the RPU list in one run.
const PASSES: usize = 500;

fn time<T>(name: &str, items: &[T], f: impl Fn(&T)) {
    let mut best = u128::MAX;
    for _ in 0..7 {
        let start = Instant::now();
        for _ in 0..PASSES {
            for item in items {
                f(black_box(item));
            }
        }
        best = best.min(start.elapsed().as_nanos());
    }
    let ns = best / (PASSES * items.len().max(1)) as u128;
    println!("bench {name}: {ns} ns/RPU");
}

fn main() -> Result<(), String> {
    let limits = Limits::default();
    let cancel = AtomicBool::new(false);
    let mut payloads = Vec::new();
    for path in std::env::args().skip(1) {
        let data = std::fs::read(&path).map_err(|e| format!("{path}: {e}"))?;
        payloads.extend(common::payloads(&data)?);
    }
    if payloads.is_empty() {
        return Err("usage: bench <RPU.bin>...".to_string());
    }
    let mut rpus = Vec::new();
    let mut nals = Vec::new();
    let mut t35s = Vec::new();
    for p in &payloads {
        let rpu = Rpu::parse(p, &limits, &cancel).map_err(|e| e.to_string())?;
        let out = rpu.write(&limits, &cancel).map_err(|e| e.to_string())?;
        let nal = nal_from_rpu(p, &limits, &cancel).map_err(|e| e.to_string())?;
        let t35 = t35_from_rpu(p, &limits, &cancel).map_err(|e| e.to_string())?;
        let from_nal = rpu_from_nal(&nal, &limits, &cancel).map_err(|e| e.to_string())?;
        let from_t35 = rpu_from_t35(&t35, &limits, &cancel).map_err(|e| e.to_string())?;
        if out != *p || from_nal != *p || from_t35 != *p {
            return Err("a round trip changed the bytes".to_string());
        }
        rpus.push(rpu);
        nals.push(nal);
        t35s.push(t35);
    }
    println!("bench: {} RPUs", payloads.len());
    time("parse", &payloads, |p| {
        black_box(Rpu::parse(p, &limits, &cancel).ok());
    });
    time("write", &rpus, |r| {
        black_box(r.write(&limits, &cancel).ok());
    });
    time("nal_from_rpu", &payloads, |p| {
        black_box(nal_from_rpu(p, &limits, &cancel).ok());
    });
    time("rpu_from_nal", &nals, |n| {
        black_box(rpu_from_nal(n, &limits, &cancel).ok());
    });
    time("t35_from_rpu", &payloads, |p| {
        black_box(t35_from_rpu(p, &limits, &cancel).ok());
    });
    time("rpu_from_t35", &t35s, |t| {
        black_box(rpu_from_t35(t, &limits, &cancel).ok());
    });
    Ok(())
}
