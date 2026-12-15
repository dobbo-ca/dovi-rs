#!/usr/bin/env bash
# The gate, run by the gate job inside the ci image (dovi_tool 2.3.4 is in the image).
#
# Row 1: every RPU that `dovi_tool generate` makes from each fixture parses and writes back to
#        the same bytes (tests/gate.rs, with DOVI_GATE_DIR set).
# Row 2: examples/dump.rs prints the same lines as the oracle (the pinned dolby_vision crate,
#        .github/ci/oracle), line for line, and the RPUs the oracle writes back are the same
#        bytes as the source RPUs (tests/gate.rs reads <name>.oracle.bin).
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

echo "gate passed"
