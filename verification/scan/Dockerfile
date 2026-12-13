ARG BUNDLE=bundle-${TARGETARCH}
FROM rust:1.100.0-trixie@sha256:e84068000361bf3d4a5ba2b7647f62893528b1eb9f847d7a23b493f5ce8ea254 AS compiler
ENV CARGO_BUILD_JOBS=2 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
RUN timeout -s KILL 900 cargo install --locked kani-verifier --version 0.68.0

FROM compiler AS bundle-arm64
ADD --checksum=sha256:0042d2688bf1550270def4a79c96aaeea138631818cb4ab5480120f2d51a942c https://github.com/model-checking/kani/releases/download/kani-0.68.0/kani-0.68.0-aarch64-unknown-linux-gnu.tar.gz /tmp/kani.tar.gz

FROM compiler AS bundle-amd64
ADD --checksum=sha256:32e2b484d73ede0bbf64a2cf0879c4259422497d8aec4ee67d448de9ae7843d3 https://github.com/model-checking/kani/releases/download/kani-0.68.0/kani-0.68.0-x86_64-unknown-linux-gnu.tar.gz /tmp/kani.tar.gz

FROM ${BUNDLE} AS tools
RUN timeout -s KILL 900 cargo kani setup --use-local-bundle /tmp/kani.tar.gz \
    && timeout -s KILL 900 cargo install --locked cargo-mutants --version 27.1.0
WORKDIR /work
ENTRYPOINT ["timeout", "-s", "KILL", "900"]

FROM tools AS verification
ENV RUSTUP_TOOLCHAIN=1.100.0
COPY Cargo.toml Cargo.lock justfile mise.toml clippy.toml rust-toolchain.toml ./
COPY crates/ crates/
COPY fixtures/emulator/ fixtures/emulator/
COPY verification/lint-fixtures/Cargo.toml verification/lint-fixtures/
COPY verification/lint-fixtures/src/ verification/lint-fixtures/src/
COPY verification/scan/ verification/scan/
COPY xtask/ xtask/
RUN timeout -s KILL 900 cargo fetch --locked
ENV CARGO_NET_OFFLINE=true
