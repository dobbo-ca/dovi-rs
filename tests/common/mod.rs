//! Test-only helper: splits an RPU list file into RPU payloads.
//!
//! The file is the output of `dovi_tool generate`: Annex B NAL units, each after a start code
//! (`00 00 01`, with an optional zero byte before it). `generate` drops the 2-byte NAL header
//! `7C 01`, so a unit starts with the escaped payload; a unit with the header is also taken.

/// The NAL unit header of an RPU: type 62.
const NAL_HEADER: [u8; 2] = [0x7C, 0x01];

/// The RPU payloads of the file, in order.
///
/// Each payload starts with 0x19. The NAL header is removed, and so are the emulation
/// prevention bytes (`00 00 03` becomes `00 00`).
pub fn payloads(data: &[u8]) -> Result<Vec<Vec<u8>>, String> {
    let mut codes = Vec::new();
    for (i, w) in data.windows(3).enumerate() {
        if w == [0, 0, 1] {
            codes.push(i);
        }
    }
    let first = *codes.first().ok_or("no start code")?;
    let leading = data.get(..first).ok_or("bad start code")?;
    if leading.iter().any(|b| *b != 0) {
        return Err("bytes before the first start code".to_string());
    }
    let mut out = Vec::new();
    for (n, code) in codes.iter().enumerate() {
        let start = code + 3;
        let mut end = data.len();
        if let Some(next) = codes.get(n + 1) {
            end = *next;
            // The zero byte of a 4-byte start code.
            if end > start && data.get(end - 1) == Some(&0) {
                end -= 1;
            }
        }
        let nal = data.get(start..end).ok_or("bad NAL range")?;
        out.push(unescape(nal).map_err(|e| format!("NAL {n}: {e}"))?);
    }
    Ok(out)
}

/// The NAL without its header and without emulation prevention bytes.
fn unescape(nal: &[u8]) -> Result<Vec<u8>, String> {
    let body = nal.strip_prefix(&NAL_HEADER).unwrap_or(nal);
    let mut out = Vec::with_capacity(body.len());
    let mut zeros = 0;
    for b in body {
        if zeros >= 2 && *b == 3 {
            zeros = 0;
            continue;
        }
        out.push(*b);
        zeros = if *b == 0 { zeros + 1 } else { 0 };
    }
    if out.first() != Some(&0x19) {
        return Err("payload does not start with 0x19".to_string());
    }
    Ok(out)
}
