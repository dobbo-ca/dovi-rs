#![no_main]

use std::sync::atomic::AtomicBool;

use dovi::Limits;
use dovi::rpu::Rpu;
use libfuzzer_sys::fuzz_target;

// A parsed RPU writes back the bytes it came from, and those bytes parse to an equal value.
fuzz_target!(|data: &[u8]| {
    let limits = Limits::default();
    let cancel = AtomicBool::new(false);
    let Ok(rpu) = Rpu::parse(data, &limits, &cancel) else {
        return;
    };
    let out = rpu.write(&limits, &cancel).expect("write of a parsed RPU");
    assert_eq!(out, data);
    let again = Rpu::parse(&out, &limits, &cancel).expect("parse of written bytes");
    assert_eq!(again, rpu);
});
