# CI image: Rust runs here, built with docker buildx on GitHub-hosted runners (ubuntu-24.04 for
# x86_64, ubuntu-24.04-arm for the native arm64 stages).
# The crate has no dependencies, so no step needs a token and no secret reaches the build. Two
# other crates have dependencies from crates.io: the fuzz crate (libfuzzer-sys) and the oracle
# (.github/ci/oracle, the dolby_vision crate). The fuzz crate is fetched in its own layer before
# `COPY . .`, then every later step runs offline. The oracle is built in the gate-tools stage, from
# its own directory alone, so a new commit does not build it again.
# Every tool is installed in a stage before `COPY . .`, so a new commit does not install it again,
# and the fetch runs from the manifests and lockfiles alone.
FROM rust:1.99.1-bookworm AS toolchain
ARG TARGETARCH
# On x86_64, gcc-aarch64-linux-gnu is the linker of `cargo build --target aarch64-unknown-linux-gnu`
# (the aarch64 lint and link check in `ci`). On arm64 that target is the host: no cross toolchain.
# No rust:1.101.0-bookworm image is published yet, so rustup installs 1.101.0 (the channel of
# rust-toolchain.toml) into the 1.99.1 image and makes it the default.
RUN rustup toolchain install 1.101.0 --profile minimal --component rustfmt,clippy \
    && rustup default 1.101.0 && rustup target add aarch64-unknown-linux-gnu \
    && if [ "$TARGETARCH" = amd64 ]; then \
         apt-get update && apt-get install -y --no-install-recommends gcc-aarch64-linux-gnu libc6-dev-arm64-cross \
         && rm -rf /var/lib/apt/lists/* \
         && printf '[target.aarch64-unknown-linux-gnu]\nlinker = "aarch64-linux-gnu-gcc"\n' >> "$CARGO_HOME/config.toml"; \
       fi
WORKDIR /src
# The manifests and lockfiles of the crate and of the fuzz crate, with stub targets, so the fetch
# is a layer that only a change to them rebuilds. The crate has no dependencies: only the fuzz
# crate has something to fetch.
COPY Cargo.toml Cargo.lock ./
COPY tests/fuzz/Cargo.* tests/fuzz/
RUN mkdir -p src tests/fuzz/fuzz_targets && touch src/lib.rs \
    && for t in rpu hevc av1 config rewrite; do touch tests/fuzz/fuzz_targets/$t.rs; done \
    && L=; [ -f tests/fuzz/Cargo.lock ] && L=--locked; cargo fetch $L --manifest-path tests/fuzz/Cargo.toml \
    && rm -rf src tests/fuzz/fuzz_targets

# dovi_tool 2.3.4 from the GitHub release (musl build, one per architecture), checked by SHA-256.
# CI only: it makes the fixtures and is a reference for the gate. It is never linked into the crate.
# The binary is found by name, so a tarball with it at the root or in a directory both work.
FROM toolchain AS dovi-tool
ARG TARGETARCH
RUN set -eu; \
    case "$TARGETARCH" in \
      amd64) arch=x86_64; sha=1844258e13c26607b32224bf1fa82b595d3b35949f5467405fda560daad32b3f ;; \
      arm64) arch=aarch64; sha=b4f22a7db56954efe4ed8d02276d0f991799e84602f3584711be6c9df950cb15 ;; \
      *) echo "unsupported architecture: $TARGETARCH" >&2; exit 1 ;; \
    esac; \
    name="dovi_tool-2.3.4-$arch-unknown-linux-musl.tar.gz"; \
    curl -fsSL -o "/tmp/$name" "https://github.com/quietvoid/dovi_tool/releases/download/2.3.4/$name"; \
    echo "$sha  /tmp/$name" | sha256sum -c -; \
    mkdir /tmp/dt && tar -xzf "/tmp/$name" -C /tmp/dt; \
    bin=$(find /tmp/dt -type f -name dovi_tool | head -n 1); \
    [ -n "$bin" ]; \
    install -m 0755 "$bin" /usr/local/bin/dovi_tool; \
    rm -rf /tmp/dt "/tmp/$name"; \
    dovi_tool --version

FROM toolchain AS src
ENV CARGO_NET_OFFLINE=true
COPY . .

# The checks run in the build, so a red check fails the build; a rerun of the same source is a
# BuildKit cache hit. The target dir is a cache mount, so it persists across builds. The target
# cache is shared by every branch and cargo compares mtimes: another branch's newer build would be
# reused as this one's, so every RUN touches the .rs files itself, just before cargo starts.
FROM src AS ci
COPY --from=dovi-tool /usr/local/bin/dovi_tool /usr/local/bin/dovi_tool
RUN --mount=type=cache,id=dovi-rs-target-ci,sharing=locked,target=/src/target \
    find src examples tests -name '*.rs' -exec touch {} + && cargo fmt --check
RUN --mount=type=cache,id=dovi-rs-target-ci,sharing=locked,target=/src/target \
    find src examples tests -name '*.rs' -exec touch {} + && cargo clippy --locked --all-targets -- -D warnings
# Lint the aarch64 target too: the same code, but a cfg(target_arch) would show here.
RUN --mount=type=cache,id=dovi-rs-target-ci,sharing=locked,target=/src/target \
    find src examples tests -name '*.rs' -exec touch {} + && cargo clippy --locked --all-targets --target aarch64-unknown-linux-gnu -- -D warnings
RUN --mount=type=cache,id=dovi-rs-target-ci,sharing=locked,target=/src/target \
    find src examples tests -name '*.rs' -exec touch {} + && cargo test --locked --no-fail-fast
# The examples are built too, so the cross linker runs (a lib alone is not linked).
RUN --mount=type=cache,id=dovi-rs-target-ci,sharing=locked,target=/src/target \
    find src examples tests -name '*.rs' -exec touch {} + && cargo build --locked --release --target aarch64-unknown-linux-gnu --examples

# FFmpeg 9.1 from the release tarball, checked by SHA-256, with Debian bookworm's libdav1d (1.0.0)
# and libaom (3.6.0). CI only: ffprobe shows the Dolby Vision side data of a stream, ffmpeg makes
# the test pattern and the AV1 encode. Debian's own FFmpeg (5.1.3) is not installed. The build
# is minimal (--disable-everything, then exactly the pieces the gate uses). This stage does not
# copy the source, so the gate job's layer cache (scope dovi-rs-gate) reuses it while this text,
# the base image and the cache entry are unchanged. The test job never builds it.
FROM rust:1.99.1-bookworm AS ffmpeg
RUN apt-get update && apt-get install -y --no-install-recommends \
      nasm pkg-config xz-utils "libdav1d-dev=1.0.0-2*" "libaom-dev=3.6.0-1*" \
    && rm -rf /var/lib/apt/lists/*
RUN set -eu; \
    cd /tmp; \
    curl -fsSL -o ffmpeg-9.1.tar.xz https://ffmpeg.org/releases/ffmpeg-9.1.tar.xz; \
    echo "1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433  ffmpeg-9.1.tar.xz" \
      | sha256sum -c -; \
    tar -xJf ffmpeg-9.1.tar.xz; \
    cd ffmpeg-9.1; \
    ./configure --prefix=/opt/ffmpeg --disable-everything --disable-autodetect --disable-network \
      --disable-doc --disable-debug --enable-libdav1d --enable-libaom \
      --enable-protocol=file,pipe --enable-demuxer=hevc,ivf,rawvideo --enable-muxer=null,rawvideo,ivf \
      --enable-parser=hevc,av1 --enable-decoder=hevc,libdav1d,wrapped_avframe,rawvideo \
      --enable-encoder=libaom_av1,rawvideo --enable-indev=lavfi \
      --enable-filter=testsrc2,format,scale,null,select,setpts,gradients,gblur,overlay,noise; \
    make -j"$(nproc)"; \
    make install; \
    cd /; rm -rf /tmp/ffmpeg-9.1 /tmp/ffmpeg-9.1.tar.xz

# The gate image: the toolchain, dovi_tool, x265 3.5 and the runtime libraries of FFmpeg from
# Debian bookworm (the same versions the FFmpeg stage links), and FFmpeg first on PATH. It is
# built from the toolchain, not from `ci`, so the test job's checks are not repeated. The oracle
# (.github/ci/oracle) is built here, with the network on.
FROM toolchain AS gate-tools
RUN apt-get update && apt-get install -y --no-install-recommends \
      "x265=3.5-2*" "libdav1d6=1.0.0-2*" "libaom3=3.6.0-1*" \
    && rm -rf /var/lib/apt/lists/*
COPY --from=dovi-tool /usr/local/bin/dovi_tool /usr/local/bin/dovi_tool
COPY --from=ffmpeg /opt/ffmpeg /opt/ffmpeg
ENV PATH=/opt/ffmpeg/bin:$PATH
RUN ffmpeg -hide_banner -version | head -n 1 && ffprobe -hide_banner -version | head -n 1 \
    && x265 --version 2>&1 | head -n 1
COPY .github/ci/oracle /opt/oracle-src
RUN CARGO_TARGET_DIR=/tmp/oracle cargo build --locked --release --manifest-path /opt/oracle-src/Cargo.toml \
    && install -m 0755 /tmp/oracle/release/oracle /usr/local/bin/oracle && rm -rf /tmp/oracle

FROM gate-tools AS gate
ENV CARGO_NET_OFFLINE=true
COPY . .
# The gate runs in the build, so a red gate fails the build. target/ holds large raw video files:
# remove it, so it goes into no layer and no cache export.
RUN bash .github/ci/gate.sh && rm -rf target

# The arm64 stages are built natively on an arm64 runner (ubuntu-24.04-arm): no emulator.
FROM toolchain AS native-arm64
ENV CARGO_NET_OFFLINE=true
COPY . .

# aarch64 tests. dovi-rs has no SIMD: the code is the same on both architectures. The unit tests
# (--lib) check the integer width and byte order assumptions of the bit reader and the CRC on a
# second architecture.
FROM native-arm64 AS arm64
COPY --from=dovi-tool /usr/local/bin/dovi_tool /usr/local/bin/dovi_tool
RUN --mount=type=cache,id=dovi-rs-target-arm64,sharing=locked,target=/src/target \
    find src examples tests -name '*.rs' -exec touch {} + \
    && cargo test --locked --target aarch64-unknown-linux-gnu --lib
# The bench (examples/bench.rs) on the RPUs of the three fixtures. It prints times and fails only
# if a round trip changes a byte.
RUN --mount=type=cache,id=dovi-rs-target-arm64,sharing=locked,target=/src/target \
    for f in p84 p81 p5; do dovi_tool generate -j .github/ci/fixtures/$f.json -o /tmp/$f.bin; done \
    && find src examples tests -name '*.rs' -exec touch {} + \
    && cargo run --locked --release --example bench -- /tmp/p84.bin /tmp/p81.bin /tmp/p5.bin

# Fuzzing (fuzz.yml): nightly and cargo-fuzz, with the targets built into the image. The workflow
# runs it with `docker create` + `docker start`, so a BuildKit cache hit cannot skip the fuzzing.
FROM toolchain AS fuzz-tools
RUN rustup toolchain install nightly --profile minimal \
    && cargo install cargo-fuzz --locked --version 0.13.1
ENV CARGO_NET_OFFLINE=true

# No seed corpus: the RPU is a small bit-packed structure and the fuzzer grows its own.
FROM fuzz-tools AS fuzz
COPY . .
RUN cargo +nightly fuzz build --fuzz-dir tests/fuzz
