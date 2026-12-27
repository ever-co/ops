# SPDX-License-Identifier: Apache-2.0
# Ever Ops task runner (deployment-spec §12). `just --list` shows everything.

set shell := ["bash", "-uc"]

# The local test database (the self-host compose's Postgres on 127.0.0.1:55439).
export EVER_OPS_TEST_DATABASE_URL := env_var_or_default("EVER_OPS_TEST_DATABASE_URL", "postgres://postgres:postgres@127.0.0.1:55439/postgres")

default:
    @just --list

# Start a throwaway Postgres 17 for tests on 127.0.0.1:55439.
db:
    docker start ever-ops-test-pg 2>/dev/null || docker run -d --name ever-ops-test-pg -e POSTGRES_PASSWORD=postgres -p 127.0.0.1:55439:5432 postgres:17
    until docker exec ever-ops-test-pg pg_isready -U postgres >/dev/null 2>&1; do sleep 1; done

# Every gate CI runs (needs `just db` first).
preflight:
    tools/preflight.sh

# Install the pre-push hook that runs preflight.
hooks:
    printf '#!/usr/bin/env bash\nexec tools/preflight.sh\n' > .git/hooks/pre-push && chmod +x .git/hooks/pre-push

# Rust tests only.
test:
    cargo test --workspace

# Apply migrations to $EVER_OPS_MIGRATE_DATABASE_URL.
migrate *ARGS:
    cargo run -q -p ever-ops-admin -- migrate {{ARGS}}

# Run the server with every role against a local database (see deploy/selfhost/.env.example).
serve:
    cargo run -p ever-ops-server

# Print the OpenAPI document.
openapi:
    cargo run -q -p ever-ops-admin -- openapi

# The a11y gate: axe on the gallery and the apps, both themes (after `pnpm build`).
a11y:
    node tools/check-a11y.mjs --self-test --screenshots gallery-screenshots

# The UI kit gallery (dev only) on http://localhost:3100.
gallery:
    pnpm --filter @ever-ops/ui-gallery dev
