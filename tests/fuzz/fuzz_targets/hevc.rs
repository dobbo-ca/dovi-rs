#![no_main]

use std::sync::atomic::AtomicBool;

use dovi::hevc::{nal_from_rpu, rpu_from_nal};
use dovi::{Error, Limits};
use libfuzzer_sys::fuzz_target;

// A NAL that unescapes gives a payload that escapes to a NAL with no 00 00 00, 00 00 01 or
// 00 00 02 after the header, and that unescapes to the same payload.
fn check(data: &[u8]) {
    let limits = Limits::default();
    let cancel = AtomicBool::new(false);
    let Ok(payload) = rpu_from_nal(data, &limits, &cancel) else {
        return;
    };
    // The unescaped bytes of a long NAL can pass the 64 KiB cap of a payload.
    let nal = match nal_from_rpu(&payload, &limits, &cancel) {
        Ok(nal) => nal,
        Err(Error::LimitExceeded) if payload.len() > 1 << 16 => return,
        Err(e) => panic!("nal_from_rpu of an unescaped payload: {e}"),
    };
    assert_eq!(nal.get(..2), Some(&[0x7C, 0x01][..]));
    let body = nal.get(2..).expect("header");
    for w in body.windows(3) {
        assert!(!(w[0] == 0 && w[1] == 0 && w[2] <= 2));
    }
    let again = rpu_from_nal(&nal, &limits, &cancel).expect("unescape of escaped bytes");
    assert_eq!(again, payload);
}

// The input as is, then with the header put in front, so that most inputs pass the header check.
fuzz_target!(|data: &[u8]| {
    check(data);
    let mut with_header = vec![0x7C, 0x01];
    with_header.extend_from_slice(data);
    check(&with_header);
});
