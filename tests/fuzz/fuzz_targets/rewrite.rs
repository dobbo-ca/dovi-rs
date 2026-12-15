#![no_main]

use std::sync::atomic::AtomicBool;

use dovi::Limits;
use dovi::rewrite::{Rewriter, Scale};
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

// The first 4 bytes give the scale (each byte plus 1, so never zero); the rest is an RPU. If it
// parses, it is pushed 4 times (kept, dropped, kept, kept). Errors are fine; every RPU that comes
// out writes, and the bytes parse to an equal RPU.
fn check(scale: [u8; 4], data: &[u8]) {
    let limits = Limits::default();
    let cancel = AtomicBool::new(false);
    let Ok(rpu) = Rpu::parse(data, &limits, &cancel) else {
        return;
    };
    let [fw, fh, tw, th] = scale.map(|b| u32::from(b) + 1);
    let scale = Scale {
        from: (fw, fh),
        to: (tw, th),
    };
    let Ok(mut rewriter) = Rewriter::new(Some(scale), &limits) else {
        return;
    };
    for kept in [true, false, true, true] {
        if let Ok(Some(out)) = rewriter.push(rpu.clone(), kept, &cancel) {
            let bytes = out.write(&limits, &cancel).expect("write");
            let again = Rpu::parse(&bytes, &limits, &cancel).expect("parse of written bytes");
            // The CRC field is not compared: `write` computes a fresh one.
            let mut want = out;
            want.rpu_data_crc32 = again.rpu_data_crc32;
            assert_eq!(again, want);
        }
    }
}

// The input as is, then with 0x19, a valid CRC and 0x80 put in after the scale bytes, so that
// most inputs reach the field parsers and are not stopped by the CRC check.
fuzz_target!(|data: &[u8]| {
    let Some((head, rest)) = data.split_first_chunk::<4>() else {
        return;
    };
    check(*head, rest);
    let mut fixed = vec![0x19];
    fixed.extend_from_slice(rest);
    let crc = crc32_mpeg2(rest);
    fixed.extend_from_slice(&crc.to_be_bytes());
    fixed.push(0x80);
    check(*head, &fixed);
});
