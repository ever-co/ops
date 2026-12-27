# syntax=docker/dockerfile:1
# SPDX-License-Identifier: Apache-2.0
# =============================================================================
#  ghcr.io/ever-co/ever-ops-admin — ops-admin.ever.co (own origin, noindex). Same build as the web
#  image with APP=admin; the admin server listens on EVER_OPS_ADMIN_PORT (3000 in its own pod).
#
#    docker build -f deploy/docker/admin/Dockerfile --build-arg EVER_OPS_BUILD_SHA=$(git rev-parse --short HEAD) .
# =============================================================================
FROM node:26.12.1-alpine AS base
RUN npm install -g corepack@0.36.0 && corepack enable
WORKDIR /repo

FROM base AS builder
ARG VERDACCIO_REGISTRY=""
RUN if [ -n "$VERDACCIO_REGISTRY" ]; then echo "registry=${VERDACCIO_REGISTRY}" >> /repo/.npmrc; fi
COPY package.json pnpm-lock.yaml pnpm-workspace.yaml tsconfig.base.json ./
COPY apps apps
COPY packages packages
RUN corepack prepare --activate && pnpm install --frozen-lockfile --filter "@ever-ops/admin..."
ARG EVER_OPS_BUILD_SHA=dev
RUN pnpm --filter "@ever-ops/admin" build \
 && pnpm --filter "@ever-ops/admin" deploy --prod --legacy /out \
 && rm -rf /out/dist \
 && cp -r apps/admin/dist /out/dist

FROM node:26.12.1-alpine AS runtime
RUN apk add --no-cache tini
ENV NODE_ENV=production EVER_OPS_ADMIN_PORT=3000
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
  CMD ["node", "-e", "fetch('http://127.0.0.1:'+(process.env.EVER_OPS_ADMIN_PORT||3000)+'/healthz').then(r=>process.exit(r.ok?0:1),()=>process.exit(1))"]
ENTRYPOINT ["tini", "--", "node", "serve.mjs"]
