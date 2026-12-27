# syntax=docker/dockerfile:1
# SPDX-License-Identifier: Apache-2.0
# =============================================================================
#  ghcr.io/ever-co/ever-ops-web (APP=web, ops-app.ever.co) and ghcr.io/ever-co/ever-ops-admin (APP=admin,
#  ops-admin.ever.co, see deploy/docker/admin/Dockerfile): a SolidStart 2 build served by
#  @ever-ops/serve on Node 26 (latest-versions rule).
#
#    docker build -f deploy/docker/web/Dockerfile --build-arg EVER_OPS_BUILD_SHA=$(git rev-parse --short HEAD) .
#
#  Runtime needs EVER_OPS_API_URL (the internal API) and EVER_OPS_PUBLIC_URL / EVER_OPS_ADMIN_URL.
# =============================================================================
FROM node:26.12.1-alpine AS base
# Node 25+ ships no corepack; install it, then let it activate the pnpm pinned in package.json.
RUN npm install -g corepack@0.36.0 && corepack enable
WORKDIR /repo

FROM base AS builder
ARG APP=web
# An npm registry mirror for in-cluster builds; empty = the public registry.
ARG VERDACCIO_REGISTRY=""
RUN if [ -n "$VERDACCIO_REGISTRY" ]; then echo "registry=${VERDACCIO_REGISTRY}" >> /repo/.npmrc; fi
COPY package.json pnpm-lock.yaml pnpm-workspace.yaml tsconfig.base.json ./
COPY apps apps
COPY packages packages
RUN corepack prepare --activate && pnpm install --frozen-lockfile --filter "@ever-ops/${APP}..."
ARG EVER_OPS_BUILD_SHA=dev
RUN pnpm --filter "@ever-ops/${APP}" build \
 && pnpm --filter "@ever-ops/${APP}" deploy --prod --legacy /out \
 && rm -rf /out/dist \
 && cp -r "apps/${APP}/dist" /out/dist

FROM node:26.12.1-alpine AS runtime
RUN apk add --no-cache tini
ENV NODE_ENV=production
WORKDIR /app
COPY --from=builder /out /app
ARG EVER_OPS_BUILD_SHA=dev
ENV EVER_OPS_BUILD_SHA=${EVER_OPS_BUILD_SHA}
LABEL org.opencontainers.image.source="https://github.com/ever-co/ops" \
      org.opencontainers.image.licenses="Apache-2.0" \
      org.opencontainers.image.revision="${EVER_OPS_BUILD_SHA}"
USER node
EXPOSE 3000
HEALTHCHECK --interval=15s --timeout=5s --start-period=10s --retries=3 \
  CMD ["node", "-e", "fetch('http://127.0.0.1:'+(process.env.EVER_OPS_WEB_PORT||process.env.EVER_OPS_ADMIN_PORT||3000)+'/healthz').then(r=>process.exit(r.ok?0:1),()=>process.exit(1))"]
ENTRYPOINT ["tini", "--", "node", "serve.mjs"]
