# syntax=docker/dockerfile:1
# SPDX-License-Identifier: Apache-2.0
# =============================================================================
#  ghcr.io/ever-co/ever-ops — the self-host all-in-one image (architecture §12 P14, deployment-spec §11):
#  the `ever-ops-server` binary with every role + `ever-ops-admin`, and the built SolidStart servers for the
#  customer app (:3000) and the staff admin (:3001), under one entrypoint. Postgres comes from
#  deploy/selfhost/compose.yaml (the one compose path).
#
#    docker build -f deploy/docker/allinone/Dockerfile --build-arg EVER_OPS_BUILD_SHA=$(git rev-parse --short HEAD) .
# =============================================================================

# ── Rust: the same build as deploy/docker/server ──────────────────────────────
FROM lukemathwalker/cargo-chef:0.1.78-rust-1.98.1-bookworm AS chef
WORKDIR /src
ENV RUSTUP_TOOLCHAIN=1.98.1 CARGO_TERM_COLOR=always
RUN apt-get update && apt-get install -y --no-install-recommends cmake clang && rm -rf /var/lib/apt/lists/*

FROM chef AS planner
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates crates
COPY vendor vendor
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS rust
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

# ── Node 26: both SolidStart apps ─────────────────────────────────────────────
FROM node:26.12.1-bookworm-slim AS node
RUN npm install -g corepack@0.36.0 && corepack enable
WORKDIR /repo
ARG VERDACCIO_REGISTRY=""
RUN if [ -n "$VERDACCIO_REGISTRY" ]; then echo "registry=${VERDACCIO_REGISTRY}" >> /repo/.npmrc; fi
COPY package.json pnpm-lock.yaml pnpm-workspace.yaml tsconfig.base.json ./
COPY apps apps
COPY packages packages
RUN corepack prepare --activate && pnpm install --frozen-lockfile --filter "@ever-ops/web..." --filter "@ever-ops/admin..."
RUN pnpm --filter "@ever-ops/web" --filter "@ever-ops/admin" build \
 && pnpm --filter "@ever-ops/web" deploy --prod --legacy /out/web \
 && pnpm --filter "@ever-ops/admin" deploy --prod --legacy /out/admin \
 && rm -rf /out/web/dist /out/admin/dist \
 && cp -r apps/web/dist /out/web/dist \
 && cp -r apps/admin/dist /out/admin/dist

# ── runtime ───────────────────────────────────────────────────────────────────
FROM node:26.12.1-bookworm-slim AS runtime
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates tini \
 && rm -rf /var/lib/apt/lists/*
COPY --from=rust /out/ever-ops-server /out/ever-ops-admin /usr/local/bin/
# The names both programs had before: `ever-ops` and `ever-ops-cli` keep starting them in this image, for the
# manifests and operators that call them. Outside it, those names are kept for the Ever Ops command line.
RUN ln -s ever-ops-server /usr/local/bin/ever-ops \
 && ln -s ever-ops-admin /usr/local/bin/ever-ops-cli
COPY --from=node /out/web /opt/ever-ops/web
COPY --from=node /out/admin /opt/ever-ops/admin
COPY deploy/docker/allinone/entrypoint.sh /usr/local/bin/ever-ops-allinone
ARG EVER_OPS_BUILD_SHA=dev
ENV EVER_OPS_BUILD_SHA=${EVER_OPS_BUILD_SHA} NODE_ENV=production EVER_OPS_MODE=selfhost \
    EVER_OPS_API_URL=http://127.0.0.1:8080 EVER_OPS_WEB_PORT=3000 EVER_OPS_ADMIN_PORT=3001 \
    EVER_OPS_STORAGE=fs EVER_OPS_STORAGE_DIR=/var/lib/ever-ops/storage
RUN mkdir -p /var/lib/ever-ops/storage && chown -R node:node /var/lib/ever-ops
LABEL org.opencontainers.image.source="https://github.com/ever-co/ops" \
      org.opencontainers.image.licenses="Apache-2.0" \
      org.opencontainers.image.revision="${EVER_OPS_BUILD_SHA}" \
      org.opencontainers.image.description="Ever Ops self-host all-in-one: ever-ops-server (all roles) + web + admin"
USER node
EXPOSE 3000 3001 8082
VOLUME ["/var/lib/ever-ops"]
HEALTHCHECK --interval=15s --timeout=5s --start-period=60s --retries=4 \
  CMD ["ever-ops-admin", "healthcheck", "--url", "http://127.0.0.1:8080/healthz"]
ENTRYPOINT ["tini", "--", "ever-ops-allinone"]
