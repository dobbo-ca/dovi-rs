#![no_main]

use std::sync::atomic::AtomicBool;

use dovi::Limits;
use dovi::config::DoviConfig;
use libfuzzer_sys::fuzz_target;

// A record that parses writes back the bytes it came from.
fuzz_target!(|data: &[u8]| {
    let limits = Limits::default();
    let cancel = AtomicBool::new(false);
    let Ok(config) = DoviConfig::parse(data, &limits, &cancel) else {
        return;
    };
    let out = config.write(&limits, &cancel).expect("write of a parsed record");
    assert_eq!(out, data);
    let _ = (config.validate(), config.box_type(), config.dolby_vision_2());
});
