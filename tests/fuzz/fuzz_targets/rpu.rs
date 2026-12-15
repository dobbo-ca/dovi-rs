#![no_main]

use std::sync::atomic::AtomicBool;

use dovi::Limits;
use dovi::rpu::Rpu;
use libfuzzer_sys::fuzz_target;

/// CRC-32/MPEG-2, bit by bit (the crate's own is private).
fn crc32_mpeg2(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b) << 24;
        for _ in 0..8 {
            let top = crc & 0x8000_0000 != 0;
            crc = (crc << 1) ^ if top { 0x04C1_1DB7 } else { 0 };
        }
    }
    crc
}

// A parsed RPU writes back the bytes it came from, and those bytes parse to an equal value.
fn check(data: &[u8]) {
    let limits = Limits::default();
    let cancel = AtomicBool::new(false);
    let Ok(rpu) = Rpu::parse(data, &limits, &cancel) else {
        return;
    };
    let out = rpu.write(&limits, &cancel).expect("write of a parsed RPU");
    assert_eq!(out, data);
    let again = Rpu::parse(&out, &limits, &cancel).expect("parse of written bytes");
    assert_eq!(again, rpu);
}

// The input as is, then with 0x19, a valid CRC and 0x80 put in, so that most inputs reach the
// field parsers and are not stopped by the CRC check.
fuzz_target!(|data: &[u8]| {
    check(data);
    let mut fixed = vec![0x19];
    fixed.extend_from_slice(data);
    let crc = crc32_mpeg2(data);
    fixed.extend_from_slice(&crc.to_be_bytes());
    fixed.push(0x80);
    check(&fixed);
});
