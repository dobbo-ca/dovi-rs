#!/usr/bin/env bash
# The gate, run by the gate job inside the gate image (dovi_tool 2.3.4, x265 and the pinned
# FFmpeg build are in the image).
#
# Row 1: every RPU that `dovi_tool generate` makes from each fixture parses and writes back to
#        the same bytes (tests/gate.rs, with DOVI_GATE_DIR set).
# Row 2: examples/dump.rs prints the same lines as the oracle (the pinned dolby_vision crate,
#        .github/ci/oracle), line for line, and the RPUs the oracle writes back are the same
#        bytes as the source RPUs (tests/gate.rs reads <name>.oracle.bin).
# Row 3: an x265 HLG Main 10 encode of a test pattern, with the p84 RPUs injected by
#        examples/inject_hevc.rs: `dovi_tool extract-rpu` gives the same RPUs back, and ffprobe
#        with the CRC checked shows the RPU data and the parsed metadata on every frame; with
#        one CRC flipped it shows them on one frame less.
# Row 4: a libaom encode of the same pattern as 10-bit HLG AV1 in IVF, with the p84 RPUs injected
#        as metadata OBUs by examples/inject_av1.rs: ffprobe (libdav1d, CRC checked) shows the
#        parsed metadata on every frame, equal to our parse field by field, and on one frame
#        less with one CRC flipped; the oracle's T.35 payload is ours, and the oracle unwraps
#        ours to the source RPUs.
# Row 5: the rewrite. The base stream is decoded to 48 frames, a copy is made of 36 of them
#        (every frame but those with n % 4 == 2) scaled to 128x72 and encoded with x265, and the
#        p84 RPUs go through the rewrite (tests/gate.rs, rewrite_matches): 36 RPUs that are the
#        source RPUs but for L5 and the scene cut flag. They are injected into the copy and
#        ffprobe with the CRC checked shows them on all 36 frames. A report (l1_gap_report) prints
#        how far an L1 computed from the luma of the copy is from that of the source; it is not a
#        pass or fail check. A second report (l1_gap_report_smooth) does the same on a 1920x1080
#        clip of soft gradients and shapes with mild noise, scaled to 960x540.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../.."

fixtures=(p84 p81 p5)
frames=48
out=target/gate

rm -rf "$out"
mkdir -p "$out"

for f in "${fixtures[@]}"; do
    dovi_tool generate -j ".github/ci/fixtures/$f.json" -o "$out/$f.bin"
    test -s "$out/$f.bin"
done

echo "== row 1: parse then write gives the same bytes"
DOVI_GATE_DIR="$out" cargo test --locked --test gate

echo "== build the dump example and the oracle"
cargo build --locked --example dump
lock=.github/ci/oracle/Cargo.lock
if [ ! -f "$lock" ]; then
    # First run only: make the lock file, print it for a commit, and fail.
    cargo generate-lockfile --manifest-path .github/ci/oracle/Cargo.toml
    echo "$lock is missing; commit this file:" >&2
    echo "----- BEGIN $lock"
    cat "$lock"
    echo "----- END $lock"
    exit 1
fi
CARGO_TARGET_DIR="$PWD/target/oracle" \
    cargo build --locked --release --manifest-path .github/ci/oracle/Cargo.toml
dump=target/debug/examples/dump
oracle=target/oracle/release/oracle

echo "== row 2: dump against the oracle"
for f in "${fixtures[@]}"; do
    "$oracle" dump "$out/$f.bin" > "$out/$f.oracle.txt"
    "$oracle" write "$out/$f.bin" "$out/$f.oracle.bin"
    "$dump" "$out/$f.bin" > "$out/$f.dump.txt"
    # A comparison of two empty dumps would pass: count the RPUs of each.
    for txt in oracle dump; do
        n=$(grep -c '^[0-9][0-9]*\.rpu_data_crc32=' "$out/$f.$txt.txt" || true)
        if [ "$n" -ne "$frames" ]; then
            echo "$f: the $txt output has $n RPUs, expected $frames" >&2
            exit 1
        fi
    done
    if ! diff -u "$out/$f.oracle.txt" "$out/$f.dump.txt" > "$out/$f.diff"; then
        head -n 60 "$out/$f.diff" >&2
        echo "$f: the dump differs from the oracle" >&2
        exit 1
    fi
    echo "$f: $(wc -l < "$out/$f.dump.txt") lines equal"
done

echo "== row 2: the oracle's write-back against the source bytes"
DOVI_GATE_DIR="$out" DOVI_GATE_ORACLE=1 cargo test --locked --test gate -- --nocapture

echo "== row 3: HEVC carriage"
# A 48-frame 10-bit test pattern, encoded as HLG Main 10 with x265. --bframes 0 keeps the decode
# order equal to the display order: an RPU goes after each access unit in decode order, so with
# B-frames the order of the RPU list would have to be the decode order, not the frame order.
# --aud puts an access unit delimiter before every access unit; --repeat-headers puts the
# parameter sets before every IDR.
size=256x144
ffmpeg -v error -f lavfi -i "testsrc2=size=$size:rate=24" -frames:v 48 \
    -pix_fmt yuv420p10le -f rawvideo "$out/pattern.yuv"
# 256 * 144 * 1.5 samples of 2 bytes, 48 frames.
test "$(wc -c < "$out/pattern.yuv")" -eq 5308416
x265 --input "$out/pattern.yuv" --input-res "$size" --fps 24 --frames 48 \
    --input-depth 10 --output-depth 10 --profile main10 \
    --colorprim bt2020 --transfer arib-std-b67 --colormatrix bt2020nc --range limited \
    --bframes 0 --keyint 24 --no-scenecut --aud --repeat-headers \
    --output "$out/base.hevc"
test -s "$out/base.hevc"

cargo build --locked --example inject_hevc
inject=target/debug/examples/inject_hevc
"$inject" "$out/base.hevc" "$out/p84.bin" "$out/p84.hevc"
# The same stream with one bit of the CRC of RPU 10 flipped.
"$inject" --corrupt-crc 10 "$out/base.hevc" "$out/p84.bin" "$out/p84.corrupt.hevc"

dovi_tool extract-rpu -i "$out/p84.hevc" -o "$out/p84.extracted.bin"
test -s "$out/p84.extracted.bin"
DOVI_GATE_DIR="$out" DOVI_GATE_HEVC=1 cargo test --locked --test gate hevc_extract_matches \
    -- --nocapture --exact | tee "$out/extract.txt"
# The name filter matches nothing if the test is renamed: require that it ran and compared.
grep -q 'dovi_tool extracted the same 48 RPUs' "$out/extract.txt"

# ffprobe, with the CRC of every RPU checked and a mismatch an error. The flat output has one
# line per field, so grep counts the frames and the two kinds of Dolby Vision side data.
probe() {
    ffprobe -v error -err_detect crccheck+explode -select_streams v:0 -show_frames \
        -of flat "$1"
}
# expect <file> <frames> <RPU data> <metadata>: the counts in a probe output must be exact.
# grep -c prints 0 and exits 1 when nothing matches; any other failure stops the gate.
count() {
    local n
    n=$(grep -c -- "$1" "$2") || [ $? -eq 1 ] || exit 1
    echo "${n:-0}"
}
expect() {
    local frames raw meta
    frames=$(count '^frames\.frame\.[0-9]*\.media_type="video"' "$1")
    raw=$(count 'side_data_type="Dolby Vision RPU Data"' "$1")
    meta=$(count 'side_data_type="Dolby Vision Metadata"' "$1")
    echo "$1: $frames frames, $raw RPU data, $meta metadata"
    if [ "$frames" != "$2" ] || [ "$raw" != "$3" ] || [ "$meta" != "$4" ]; then
        echo "ffprobe: expected $2 frames, $3 RPU data, $4 metadata" >&2
        exit 1
    fi
}
probe "$out/p84.hevc" > "$out/p84.probe.txt"
expect "$out/p84.probe.txt" 48 48 48

# Negative check: with crccheck+explode the decoder drops RPU 10 (a CRC mismatch is an error,
# the frame still decodes), so all 48 frames decode and 47 carry the side data.
probe "$out/p84.corrupt.hevc" > "$out/p84.corrupt.probe.txt"
expect "$out/p84.corrupt.probe.txt" 48 47 47
if grep -q '^frames\.frame\.10\..*Dolby Vision' "$out/p84.corrupt.probe.txt"; then
    echo "ffprobe: frame 10 kept the RPU with the bad CRC" >&2
    exit 1
fi

echo "== row 4: AV1 carriage"
# The same test pattern, encoded as 10-bit HLG AV1 in IVF with libaom. No look-ahead and no
# alt-ref frames, so every temporal unit holds one shown frame, in display order.
ffmpeg -v error -f lavfi -i "testsrc2=size=$size:rate=24" -frames:v 48 -pix_fmt yuv420p10le \
    -c:v libaom-av1 -cpu-used 8 -g 24 -lag-in-frames 0 -auto-alt-ref 0 -crf 30 -b:v 0 \
    -color_primaries bt2020 -color_trc arib-std-b67 -colorspace bt2020nc -color_range tv \
    -f ivf "$out/base.ivf"
test -s "$out/base.ivf"

cargo build --locked --example inject_av1
inject_av1=target/debug/examples/inject_av1
# --dump-t35 also writes our T.35 bytes of every RPU, for the oracle.
"$inject_av1" --dump-t35 "$out/p84.t35" "$out/base.ivf" "$out/p84.bin" "$out/p84.av1.ivf"
# The same stream with one bit of the CRC of the last RPU (47) flipped.
"$inject_av1" --corrupt-crc 47 "$out/base.ivf" "$out/p84.bin" "$out/p84.corrupt.av1.ivf"

# ffprobe with libdav1d and the CRC checked. FFmpeg exports only the parsed metadata for AV1,
# not the raw RPU data, so the expected count of "Dolby Vision RPU Data" is 0.
probe_av1() {
    ffprobe -v error -c:v libdav1d -err_detect crccheck+explode -select_streams v:0 \
        -show_frames -of flat "$1"
}
probe_av1 "$out/p84.av1.ivf" > "$out/p84.av1.probe.txt"
expect "$out/p84.av1.probe.txt" 48 0 48

# Negative check: the last RPU (47) is dropped for its CRC, the frame still decodes. The flipped
# RPU is the last one because FFmpeg 9.1 forgets that the stream is AV1 after a failed RPU
# (ff_dovi_ctx_unref clears the profile 10 default), so it then drops every later AV1 RPU too.
probe_av1 "$out/p84.corrupt.av1.ivf" > "$out/p84.corrupt.av1.probe.txt" \
    2> "$out/p84.corrupt.av1.err.txt"
cat "$out/p84.corrupt.av1.err.txt" >&2
expect "$out/p84.corrupt.av1.probe.txt" 48 0 47
if grep -q '^frames\.frame\.47\..*Dolby Vision' "$out/p84.corrupt.av1.probe.txt"; then
    echo "ffprobe: frame 47 kept the RPU with the bad CRC" >&2
    exit 1
fi
grep -q 'RPU CRC mismatch' "$out/p84.corrupt.av1.err.txt"

# The metadata that ffprobe prints is our parse of the RPUs, field by field.
DOVI_GATE_DIR="$out" DOVI_GATE_AV1=1 cargo test --locked --test gate av1_probe_matches \
    -- --nocapture --exact | tee "$out/av1_probe.txt"
grep -q 'ffprobe printed our parse of 48 RPUs' "$out/av1_probe.txt"

# The oracle writes its own T.35 payload of every RPU and unwraps ours.
"$oracle" t35 "$out/p84.bin" "$out/p84.oracle.t35"
"$oracle" unwrap "$out/p84.t35" "$out/p84.oracle.rpus"
DOVI_GATE_DIR="$out" DOVI_GATE_AV1=1 cargo test --locked --test gate av1_oracle_matches \
    -- --nocapture --exact | tee "$out/av1_oracle.txt"
grep -q 'the oracle agrees on 48 T.35 payloads' "$out/av1_oracle.txt"

echo "== row 5: rewrite"
# The base stream decoded: 48 frames of 256 * 144 * 1.5 samples of 2 bytes.
ffmpeg -v error -i "$out/base.hevc" -pix_fmt yuv420p10le -f rawvideo "$out/src.yuv"
test "$(wc -c < "$out/src.yuv")" -eq 5308416
# The copy: every frame but those with n % 4 == 2 (36 of 48), scaled to 128x72.
ffmpeg -v error -f rawvideo -pix_fmt yuv420p10le -video_size "$size" -framerate 24 \
    -i "$out/src.yuv" \
    -vf "select='not(eq(mod(n,4),2))',scale=128:72,setpts=N/(24*TB)" \
    -pix_fmt yuv420p10le -f rawvideo "$out/copy_in.yuv"
# 128 * 72 * 1.5 samples of 2 bytes, 36 frames.
test "$(wc -c < "$out/copy_in.yuv")" -eq 995328
x265 --input "$out/copy_in.yuv" --input-res 128x72 --fps 24 --frames 36 \
    --input-depth 10 --output-depth 10 --profile main10 \
    --colorprim bt2020 --transfer arib-std-b67 --colormatrix bt2020nc --range limited \
    --bframes 0 --keyint 24 --no-scenecut --aud --repeat-headers \
    --output "$out/copy_base.hevc"
test -s "$out/copy_base.hevc"

DOVI_GATE_DIR="$out" DOVI_GATE_REWRITE=1 cargo test --locked --test gate rewrite_matches \
    -- --nocapture --exact | tee "$out/rewrite.txt"
# The name filter matches nothing if the test is renamed: require that it ran and compared.
grep -q 'rewrite kept 36 of 48 RPUs' "$out/rewrite.txt"
test -s "$out/p84.rewritten.bin"

"$inject" "$out/copy_base.hevc" "$out/p84.rewritten.bin" "$out/copy.hevc"
probe "$out/copy.hevc" > "$out/copy.probe.txt"
expect "$out/copy.probe.txt" 36 36 36

# The copy decoded, for the L1 report.
ffmpeg -v error -i "$out/copy.hevc" -pix_fmt yuv420p10le -f rawvideo "$out/copy.yuv"
test "$(wc -c < "$out/copy.yuv")" -eq 995328
DOVI_GATE_DIR="$out" DOVI_GATE_REWRITE=1 cargo test --locked --test gate l1_gap_report \
    -- --nocapture --exact | tee "$out/l1_gap.txt"
grep '^L1 gap report: ' "$out/l1_gap.txt"

# A second L1 report, on a clip closer to real video than the test pattern: 24 frames of
# 1920x1080 with two moving soft gradients, a square with a centred radial fill that moves
# over them, a blur and mild noise (all seeds and points fixed, no thin lines). The same drop
# rule (18 of 24 kept), scaled to 960x540; both encodes with x265 --preset ultrafast, which
# loses more than a real encode.
graph="gradients=s=1920x1080:r=24:type=linear:speed=0.02:nb_colors=3:seed=7"
graph+=":c0=0x202020:c1=0x9a8a70:c2=0xe8e8e8[bg];"
graph+="gradients=s=480x480:r=24:type=radial:nb_colors=2:seed=11:speed=0"
graph+=":x0=240:y0=240:x1=240:y1=0:c0=0xf0f0f0:c1=0x303030[shape];"
graph+="[bg][shape]overlay=x='300+30*n':y='200+8*n',format=yuv420p,gblur=sigma=12,"
graph+="noise=alls=3:allf=t:all_seed=1,format=yuv420p10le"
ffmpeg -v error -filter_complex "$graph" -frames:v 24 -f rawvideo "$out/smooth_in.yuv"
# 1920 * 1080 * 1.5 samples of 2 bytes, 24 frames.
test "$(wc -c < "$out/smooth_in.yuv")" -eq 149299200
x265 --input "$out/smooth_in.yuv" --input-res 1920x1080 --fps 24 --frames 24 --preset ultrafast \
    --input-depth 10 --output-depth 10 --profile main10 \
    --colorprim bt2020 --transfer arib-std-b67 --colormatrix bt2020nc --range limited \
    --bframes 0 --keyint 24 --no-scenecut --output "$out/smooth_base.hevc"
ffmpeg -v error -i "$out/smooth_base.hevc" -pix_fmt yuv420p10le -f rawvideo "$out/smooth_src.yuv"
test "$(wc -c < "$out/smooth_src.yuv")" -eq 149299200
ffmpeg -v error -f rawvideo -pix_fmt yuv420p10le -video_size 1920x1080 -framerate 24 \
    -i "$out/smooth_src.yuv" \
    -vf "select='not(eq(mod(n,4),2))',scale=960:540,setpts=N/(24*TB)" \
    -pix_fmt yuv420p10le -f rawvideo "$out/smooth_copy_in.yuv"
# 960 * 540 * 1.5 samples of 2 bytes, 18 frames.
test "$(wc -c < "$out/smooth_copy_in.yuv")" -eq 27993600
x265 --input "$out/smooth_copy_in.yuv" --input-res 960x540 --fps 24 --frames 18 \
    --preset ultrafast --input-depth 10 --output-depth 10 --profile main10 \
    --colorprim bt2020 --transfer arib-std-b67 --colormatrix bt2020nc --range limited \
    --bframes 0 --keyint 24 --no-scenecut --output "$out/smooth_copy.hevc"
ffmpeg -v error -i "$out/smooth_copy.hevc" -pix_fmt yuv420p10le -f rawvideo \
    "$out/smooth_copy.yuv"
test "$(wc -c < "$out/smooth_copy.yuv")" -eq 27993600
DOVI_GATE_DIR="$out" DOVI_GATE_REWRITE=1 cargo test --locked --test gate \
    l1_gap_report_smooth -- --nocapture --exact | tee "$out/l1_gap_smooth.txt"
grep '^L1 gap report: .*x265 ultrafast' "$out/l1_gap_smooth.txt"

echo "gate passed"
