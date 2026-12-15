# CI image: Rust runs here, built with docker buildx on GitHub-hosted runners (ubuntu-24.04 for
# x86_64, ubuntu-24.04-arm for the native arm64 stages).
# The crate has no dependencies, so no step needs a token and no secret reaches the build. Two
# other crates have dependencies from crates.io: the fuzz crate (libfuzzer-sys) and the oracle
# (.github/ci/oracle, the dolby_vision crate). The fuzz crate is fetched in its own layer before
# `COPY . .`, then every later step runs offline. The oracle is built by the gate script, which
# runs with the network on.
# Every tool is installed in a stage before `COPY . .`, so a new commit does not install it again,
# and the fetch runs from the manifests and lockfiles alone.
FROM rust:1.99.1-bookworm AS toolchain
ARG TARGETARCH
# On x86_64, gcc-aarch64-linux-gnu is the linker of `cargo build --target aarch64-unknown-linux-gnu`
# (the aarch64 lint and link check in `ci`). On arm64 that target is the host: no cross toolchain.
RUN rustup component add rustfmt clippy && rustup target add aarch64-unknown-linux-gnu \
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
    && for t in rpu; do touch tests/fuzz/fuzz_targets/$t.rs; done \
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

# The arm64 stages are built natively on an arm64 runner (ubuntu-24.04-arm): no emulator.
FROM toolchain AS native-arm64
ENV CARGO_NET_OFFLINE=true
COPY . .

# aarch64 tests. dovi-rs has no SIMD: the code is the same on both architectures. The unit tests
# (--lib) check the integer width and byte order assumptions of the bit reader and the CRC on a
# second architecture.
FROM native-arm64 AS arm64
RUN --mount=type=cache,id=dovi-rs-target-arm64,sharing=locked,target=/src/target \
    find src examples tests -name '*.rs' -exec touch {} + \
    && cargo test --locked --target aarch64-unknown-linux-gnu --lib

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
