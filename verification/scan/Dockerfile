FROM rust:1.100.1-trixie@sha256:df62ac7989cb1de3fe91497ed50fdb5148534baafcb75bdabef0a5f7b965f7a2 AS compiler
ENV CARGO_BUILD_JOBS=2 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
RUN timeout -s KILL 900 cargo install --locked kani-verifier --version 0.68.0

FROM compiler AS tools
ARG TARGETARCH
RUN set -eu; \
    case "$TARGETARCH" in \
        arm64) arch=aarch64; digest=0042d2688bf1550270def4a79c96aaeea138631818cb4ab5480120f2d51a942c ;; \
        amd64) arch=x86_64; digest=32e2b484d73ede0bbf64a2cf0879c4259422497d8aec4ee67d448de9ae7843d3 ;; \
        *) echo "Unsupported verification architecture $TARGETARCH" >&2; exit 1 ;; \
    esac; \
    url="https://github.com/model-checking/kani/releases/download/kani-0.68.0/kani-0.68.0-${arch}-unknown-linux-gnu.tar.gz"; \
    curl --proto '=https' --fail --silent --show-error --location --max-time 900 "$url" -o /tmp/kani.tar.gz; \
    printf '%s  /tmp/kani.tar.gz\n' "$digest" > /tmp/kani.sha256; \
    sha256sum --check --strict /tmp/kani.sha256; \
    timeout -s KILL 900 cargo kani setup --use-local-bundle /tmp/kani.tar.gz; \
    rm -f /tmp/kani.tar.gz /tmp/kani.sha256
RUN timeout -s KILL 900 cargo install --locked cargo-mutants --version 27.1.0
# The elapsed time and the round number range over all 64 bits.
RUN set -eu; \
    case "$TARGETARCH" in \
        arm64) package=z3-5.4.1-arm64-glibc-2.38; digest=9e8f781f15a423ede5bd491b665966dbb607d9f9c4f9f9b502116f271d1b050f ;; \
        amd64) package=z3-5.4.1-x64-glibc-2.39; digest=b548bac48ef2452b4e09ea2945cf4b011d5f43fcf39e4799df268ee7e0769d85 ;; \
        *) echo "Unsupported verification architecture $TARGETARCH" >&2; exit 1 ;; \
    esac; \
    url="https://github.com/Z3Prover/z3/releases/download/z3-5.4.1/$package.zip"; \
    curl --proto '=https' --fail --silent --show-error --location --max-time 900 "$url" -o /tmp/z3.zip; \
    printf '%s  /tmp/z3.zip\n' "$digest" > /tmp/z3.sha256; \
    sha256sum --check --strict /tmp/z3.sha256; \
    unzip -p /tmp/z3.zip "$package/bin/z3" > /usr/local/bin/z3; \
    chmod 755 /usr/local/bin/z3; \
    z3 -version; \
    rm -f /tmp/z3.zip /tmp/z3.sha256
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
