#![no_main]

use std::sync::atomic::AtomicBool;

use dovi::Limits;
use dovi::av1::{rpu_from_t35, t35_from_rpu};
use libfuzzer_sys::fuzz_target;

// The country, provider and provider-oriented codes, so that most inputs pass the first check.
const PREFIX: [u8; 7] = [0xB5, 0x00, 0x3B, 0x00, 0x00, 0x08, 0x00];

// A T.35 payload that reads gives an RPU. If that RPU has 6 to 512 bytes after the 0x19 and ends
// in 0x80, it writes back to the input bytes exactly: the reader checks every bit, so the form
// is canonical.
fn check_read(data: &[u8]) {
    let limits = Limits::default();
    let cancel = AtomicBool::new(false);
    let Ok(rpu) = rpu_from_t35(data, &limits, &cancel) else {
        return;
    };
    assert_eq!(rpu.first(), Some(&0x19));
    let body = rpu.get(1..).expect("0x19");
    if (6..=512).contains(&body.len()) && body.last() == Some(&0x80) {
        let t35 = t35_from_rpu(&rpu, &limits, &cancel).expect("write of a read RPU");
        assert_eq!(t35, data);
    }
}

// Any bytes after a 0x19 write without a panic; if they write, they read back as the RPU without
// its trailing zero bytes.
fn check_write(data: &[u8]) {
    let limits = Limits::default();
    let cancel = AtomicBool::new(false);
    let mut rpu = vec![0x19];
    rpu.extend_from_slice(data);
    let Ok(t35) = t35_from_rpu(&rpu, &limits, &cancel) else {
        return;
    };
    let back = rpu_from_t35(&t35, &limits, &cancel).expect("read of a written payload");
    let end = rpu.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
    assert_eq!(Some(back.as_slice()), rpu.get(..end));
}

fuzz_target!(|data: &[u8]| {
    check_read(data);
    check_read(&[&PREFIX[..], data].concat());
    check_write(data);
});
