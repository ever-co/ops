# syntax=docker/dockerfile:1
# SPDX-License-Identifier: Apache-2.0
# =============================================================================
#  ghcr.io/ever-co/ever-ops-server — the one Rust image: `ever-ops-server` (every role, chosen with --roles)
#  and `ever-ops-admin` (migrate, seed, healthcheck, …). The hosted service runs one role set per Deployment.
#
#    docker build -f deploy/docker/server/Dockerfile --build-arg EVER_OPS_BUILD_SHA=$(git rev-parse --short HEAD) .
#
#  Build from the repository root. Rust is pinned by rust-toolchain.toml (1.98); the builder image
#  carries the same release, and RUSTUP_TOOLCHAIN makes rustup use it instead of installing a
#  second toolchain named "1.98".
# =============================================================================
FROM lukemathwalker/cargo-chef:0.1.78-rust-1.98.1-bookworm AS chef
WORKDIR /src
ENV RUSTUP_TOOLCHAIN=1.98.1 CARGO_TERM_COLOR=always
RUN apt-get update && apt-get install -y --no-install-recommends cmake clang && rm -rf /var/lib/apt/lists/*

# The dependency recipe: only manifests and the lockfile, so source edits keep the cook layer.
FROM chef AS planner
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates crates
COPY vendor vendor
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS builder
COPY --from=planner /src/recipe.json recipe.json
RUN cargo chef cook --release --locked --recipe-path recipe.json -p ever-ops-server -p ever-ops-admin
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates crates
COPY vendor vendor
ARG EVER_OPS_BUILD_SHA=dev
ENV EVER_OPS_BUILD_SHA=${EVER_OPS_BUILD_SHA}
RUN cargo build --release --locked -p ever-ops-server -p ever-ops-admin \
 && install -D target/release/ever-ops-server /out/ever-ops-server \
 && install -D target/release/ever-ops-admin /out/ever-ops-admin

FROM debian:bookworm-slim AS runtime
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates tini \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --home /nonexistent --shell /usr/sbin/nologin ever-ops
COPY --from=builder /out/ever-ops-server /out/ever-ops-admin /usr/local/bin/
# The names both programs had before: `ever-ops` and `ever-ops-cli` keep starting them in this image, for the
# manifests and operators that call them. Outside it, those names are kept for the Ever Ops command line.
RUN ln -s ever-ops-server /usr/local/bin/ever-ops \
 && ln -s ever-ops-admin /usr/local/bin/ever-ops-cli
ARG EVER_OPS_BUILD_SHA=dev
ENV EVER_OPS_BUILD_SHA=${EVER_OPS_BUILD_SHA}
LABEL org.opencontainers.image.source="https://github.com/ever-co/ops" \
      org.opencontainers.image.licenses="Apache-2.0" \
      org.opencontainers.image.revision="${EVER_OPS_BUILD_SHA}"
USER 10001
EXPOSE 8080 8081 8082 8443 9090
HEALTHCHECK --interval=15s --timeout=5s --start-period=20s --retries=3 \
  CMD ["ever-ops-admin", "healthcheck", "--url", "http://127.0.0.1:9090/healthz"]
ENTRYPOINT ["tini", "--", "ever-ops-server"]
