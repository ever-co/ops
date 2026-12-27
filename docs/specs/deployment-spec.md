# Spec — deployment of Ever Ops (roles, configuration, self-host)

How Ever Ops is deployed: the processes and their ports, the database roles, every environment variable, the images,
and the self-host release. Agent machines, their provisioning and the inference gateway belong to **Ever One**; this
spec references them and does not specify them.

> **What is built.** The self-host release is `deploy/selfhost/` (§11): one image with every role, and Postgres. The
> server, web and admin images of §4 are the same code split into three processes;
> [`deploy/ever-one/README.md`](../../deploy/ever-one/README.md) is an example of that layout. The split into one
> Deployment per role (§2) is a design the binary supports through `--roles`; no manifests for it are shipped. **Not
> built in the product:** object storage (no `EVER_OPS_STORAGE` variable is read), the Stripe Connect and Ever Works
> variables and flags, the PostHog and OTLP variables, connectors-key rotation, the jobs `meter-rollup`,
> `slot-scheduler`, `usage-report`, `platform-reconcile`, `costs-pull`, `payout-statements`, `retention-sweep` and
> `ledger-close`, and the instance endpoints other than `/v1/instance/meter-events`. A linked seller workspace's
> credential is sealed in the database under `EVER_OPS_CONNECTORS_KEK`.

## 1. Origins and hosts

The host names in these specs are those of Ever's hosted service. A self-hosted instance uses its own and sets them
with `EVER_OPS_PUBLIC_URL`, `EVER_OPS_ADMIN_URL`, `EVER_OPS_HOOKS_URL` and `EVER_OPS_INSTANCE_URL` (§2.3).

- **One public origin per app** (architecture §12 P2): the API has no public host of its own; `/v1/*`, `/rt/*` and
  `/og/*` on the app's origin are proxied by its web server, or by the reverse proxy in front of it. **Inbound
  webhooks** have an origin of their own, so they get their own rate limits and no proxy rewrites their signature
  headers. **Catalogue media** is served read-only from its own origin.
- **The instance endpoint is private.** `/v1/instance/*` (role `instance`) is for agent machines only. Publish its port
  on the private network the machines share with Ever Ops, with mutual TLS, and never on the public internet.
- **Mail**: transactional mail is sent from `EVER_OPS_MAIL_FROM`; publish SPF and DKIM records for that domain. The
  agents' mail identities belong to the gateway spec.

### 1.1 Host → Service → binary role → path (the one table)

One binary, `ever-ops-server` (`--roles api,worker,gateway,instance,hooks`). Every other spec's host or path statement
defers to this table.

| Host (hosted service) | Exposure | Port | Role | Paths |
|---|---|---|---|---|
| `ops-app.ever.co` | public | web 3000 | SolidStart `apps/web` | customer app, `/console`, `/provider`; `/v1/*` and `/og/*` proxied by `serve.mjs` to the API; `/_errors` → GlitchTip tunnel |
| `ops-app.ever.co/rt/` | public; response buffering off, long read timeout (3,600 s) | 8080 | `api` | `/rt/sse` |
| `ops-admin.ever.co` | public, staff sign-in with TOTP | admin 3001 | SolidStart `apps/admin` | staff admin incl. `/console`; `/v1/staff/*` proxied to the API |
| *(the API has no public host)* | internal only | 8080 | `api` | `/v1/{public,client,provider,staff}/*`, `/mcp`, `/v1/openapi.json`, `/healthz`, `/v1/internal/platform/events` (Ever One machine events, service token) |
| the instance endpoint (`ops-instance.ever.co`) | private network only; **mTLS with client certificates issued by Ever One** (`spiffe://one.ever.co/instance/<id>`) | 8443 | `instance` | `/v1/instance/*` of Ever One's `instance-proto` (instance-agent-spec §0A): `/enroll` (a **pass-through** of the CSR to Ever One's issuer — Ever Ops issues no certificates), `/link` (mTLS WebSocket + frame catalogue), `/meter-events`, `/uploads`, `/github/token`, `/secrets/lease` (Ever Ops items only) |
| **`ops-hooks.ever.co`** | public; no proxy rewrites signature headers | 8082 | `hooks` | **`/v1/webhooks/ever-now/{workspace_id}`** (the seller workspace selects the secret; hosted or a self-hosted instance's own workspace), `/v1/webhooks/stripe/connect`, `/v1/webhooks/everworks` |
| `ops-hooks.ever.co` | same origin, other paths | 8081 | `gateway` (ingress part) | `/hooks/{tool}[/{app_key}]`, `/oauth/{tool}/{callback\|setup}` (Slack, Telegram, Discord, Linear, Plane, GitHub, e-mail inbound; gateway spec §1.3) |
| the gateway's instance part | private network only, mTLS | 8443 | `gateway` | the gateway's `/v1/instance/*` (gateway spec §9) |
| the gateway's internal part | internal only, service token | 8080 | `gateway` | `/v1/internal/*` (gateway spec §14) |
| `ops-media.ever.co` | public, read-only | — | storage | catalogue media |

## 2. Processes

Every role runs from the **same binary** `ever-ops-server` with a different `--roles` set. A small installation runs all
of them in one process (§11); a larger one splits them:

| Process | `--roles` | Ports | DB role · pool per process | Notes |
|---|---|---|---|---|
| API | `api,instance,hooks` | 8080 api, 8443 instance (mTLS), 8082 hooks, 9090 metrics | `ever_ops_app` · api 16 + instance 8 + hooks 4; `ever_ops_worker` · 4 for the staff routes | stateless; run two or more for availability |
| Worker | `worker` | 9090 | `ever_ops_worker` · 8 | leader-elected scheduler (1 active + standby); SKIP LOCKED jobs scale horizontally |
| Connector gateway | `gateway` | 8081 hooks, 8080 internal, 8443 instance, 9090 | `ever_ops_app` (sets `app.provider_ids` from the resolved `provider_apps` row) · 4 | parts: ingress, router, egress, instance, discord, sweeper (gateway spec §1.2) |
| Web | — | 3000 | — | customer app, `/console` (operator console), `/provider` (SolidStart SSR, `serve.mjs`) |
| Admin | — | 3001 | — | own origin, `noindex`, origin guard |
| Migrate (one-off) | `ever-ops-admin migrate` | — | `ever_ops_owner` · 1, a direct session | refuses a database that holds data unless a backup is confirmed (§2.1) |
| Schedules (inside `worker`, due-dated jobs) | `worker` | — | — | `meter-rollup` hourly, `catalog-sync` 15 min (the "List on Ever Now" drift repair + price-mirror refresh), `slot-scheduler` 15 min (operator slots → Ever Now next slots), `usage-report` daily per customer timezone close (+ hourly retry of unacknowledged reports), `platform-reconcile` hourly, `costs-pull` hourly (Ever One's signed `CostStatement` lines), `payout-statements` daily, `retention-sweep` daily (exports past `retention_days`, applicant PII anonymised 12 months after an application closes), `ledger-close` monthly. **No** checkout, invoicing, fee or Gauzy jobs (commerce and the Gauzy connector are Ever Now's; an Ever Ops → Gauzy push is off by default) |
| Error tracking (optional) | — | — | — | GlitchTip, or any service that takes a Sentry DSN. Browser SDKs send through the app origin's tunnel route `/_errors` (SDK `tunnel` option, rate-limited), so it needs no public host; PII scrubbing on |

### 2.1 Postgres

- **Postgres 17, a database of its own.** Ever Ops owns its database (`ever_ops` by default) and shares it with no other
  product. The Postgres server or cluster may be dedicated or shared; on a shared one, give each environment its own
  database and its own four roles.
- **Extensions**: `btree_gist` and `citext`. The first migration (`core_preflight`) creates them when the migration role
  may, and asserts that they exist (data-model D2, D12).
- **The four roles of data-model §1 (RLS: §3.4)**: `ever_ops_owner` (owns objects, runs migrations), `ever_ops_app`
  (roles `api`, `instance`, `hooks`, `gateway`; RLS applies), `ever_ops_worker` (role `worker` + `ever-ops-admin`;
  `BYPASSRLS`), `ever_ops_ro` (reporting; read-only, `BYPASSRLS`). They must exist before the first migration; the
  compose file's init script creates them (`deploy/selfhost/initdb`).
- **Pools per role** (`EVER_OPS_DB_POOL_SIZE`, per process): api 16 (+ 4 staff-route connections as `ever_ops_worker`),
  instance 8, hooks 4, worker 8, gateway 4, migrate 1. Behind a pooler the app role can use transaction mode; the worker
  needs session mode (advisory locks), and migrations need a direct connection.
- **Backups before data**: take a backup before every migration of a database that holds data, and check that it can be
  restored. The migrator refuses to run on such a database until you confirm one (`--i-have-a-backup`).

### 2.2 Valkey and object storage

- **Valkey** (gateway streams, rate limits, caches) is reached through Sentinel, with a key prefix per environment. It is
  optional on self-host: without it, rate limits and event fan-out run in the process.
- **Object storage** through the storage contract: `EVER_OPS_STORAGE=s3` (any S3-compatible store) or **`fs`** (the
  `storage-fs` plugin, `EVER_OPS_STORAGE_DIR`), the self-host default (§11). Four buckets (or four directories under
  `fs`), named with `EVER_OPS_STORAGE_S3_BUCKET_PREFIX`: **assets** (catalogue media, served read-only), **diary** (diary
  attachments and screenshots), **releases** (release bundles of provider agent repos, private) and **data exports** (a
  customer's download of its own Ever Ops records — diary, usage statements, audit — lifecycle per object = the
  engagement's `retention_days`, 7–180).
- **Workspace exports (export-before-destroy) live in Ever One's storage**, never in Ever Ops's buckets: Ever One writes
  them to the export storage of the tenant's target (provisioning spec §7.6) before any agent machine is destroyed,
  age-encrypted per instance, fully stream-decrypted and verified; Ever Ops records `export.verified`, passes the
  engagement's `retention_days` (7–180, default 30), and its retention job requests deletion at the end of the period
  (Ever One enforces `retention_until` + 7 days itself).

### 2.3 Configuration — environment variables only

**Env vars only, one prefix `EVER_OPS_`, no config files (no TOML).** Keep the ones marked *secret* in your
deployment's secret store (§2.4). Each crate resolves its variables once at boot: a malformed value fails the boot, an
absent optional one switches its feature off with a warning. Roles: `api`, `instance`, `hooks`, `worker`, `gateway`;
"web" / "admin" = the SolidStart servers.

| Variable | Role(s) | Required | Kind |
|---|---|---|---|
| `EVER_OPS_ROLES` (= `--roles`) | all Rust | no (default all five) | setting |
| `EVER_OPS_MODE` (`hosted` \| `selfhost`) | all | yes | setting |
| `EVER_OPS_PUBLIC_URL` (sole public-origin input), `EVER_OPS_ADMIN_URL`, `EVER_OPS_HOOKS_URL`, `EVER_OPS_INSTANCE_URL` | all, web, admin | yes (`ADMIN_URL` optional on self-host) | setting |
| `EVER_OPS_API_URL` (internal API base for the proxies) | web, admin | yes | setting |
| `EVER_OPS_BIND`, `EVER_OPS_PORT_{API,INSTANCE,HOOKS,GATEWAY,METRICS}`, `EVER_OPS_TRUSTED_PROXY_HOPS` | all Rust | no (defaults §2) | setting |
| `EVER_OPS_WEB_PORT`, `EVER_OPS_ADMIN_PORT` (3000 / 3001), `EVER_OPS_WEB_METRICS_PORT`, `EVER_OPS_ADMIN_METRICS_PORT` (9091 / 9092: `/metrics` of the web servers — `ever_ops_web_ttfb_seconds`, `ever_ops_glitchtip_*`) | web, admin | no | setting |
| `EVER_OPS_DATABASE_URL` | api, instance, hooks, gateway | yes | secret |
| `EVER_OPS_WORKER_DATABASE_URL` | worker, cli; api (the staff routes' `BYPASSRLS` pool, data-model D5) | yes for those | secret |
| `EVER_OPS_MIGRATE_DATABASE_URL` | `ever-ops-admin migrate` | yes for the Job | secret |
| `EVER_OPS_DB_POOL_SIZE` | all Rust | no (§2.1 defaults) | setting |
| `EVER_OPS_VALKEY_SENTINELS`, `EVER_OPS_VALKEY_MASTER`, `EVER_OPS_VALKEY_PREFIX` / `EVER_OPS_VALKEY_PASSWORD` | api, worker, gateway | hosted: yes; self-host: no (in-process fallback) | setting / secret |
| `EVER_OPS_TOTP_KEY` (XChaCha20-Poly1305 key for TOTP seeds) | api | yes | secret |
| `EVER_OPS_OIDC_ISSUERS` (issuer ids, URLs, client ids) / `EVER_OPS_OIDC_<ISSUER>_CLIENT_SECRET` | api | no (magic link works without) | setting / secret |
| `EVER_OPS_OIDC_ADMIN_ISSUERS` / `EVER_OPS_OIDC_ADMIN_<ISSUER>_CLIENT_SECRET` (the admin origin's own clients, admin-spec §2.1) | api | no (staff magic link works without) | setting / secret |
| `EVER_OPS_MAIL_PROVIDER` (`resend` \| `smtp` \| `none`), `EVER_OPS_MAIL_FROM` / `EVER_OPS_RESEND_API_KEY`, `EVER_OPS_SMTP_URL` | worker | yes | setting / secret |
| `EVER_OPS_STORAGE` (`s3` \| `fs`), `EVER_OPS_STORAGE_DIR`, `EVER_OPS_STORAGE_S3_{ENDPOINT,REGION,PATH_STYLE,BUCKET_PREFIX}` / `EVER_OPS_STORAGE_S3_{ACCESS_KEY_ID,SECRET_ACCESS_KEY}` | api, worker | yes (`fs` needs only the dir) | setting / secret |
| `EVER_OPS_CONNECTORS_KEK_ID` / `EVER_OPS_CONNECTORS_KEK`, `EVER_OPS_CONNECTORS_KEK_PREVIOUS` (rotation) | api, worker, gateway | yes | setting / secret |
| `EVER_OPS_EVER_ONE_URL`, `EVER_OPS_EVER_ONE_CA_BUNDLE` (trust root for instance certificates: the Instance CA) / `EVER_OPS_EVER_ONE_CLIENT_{CERT,KEY}`, `EVER_OPS_EVER_ONE_API_CA` (optional: the CA of Ever One's API certificate when it is not publicly trusted), `EVER_OPS_INSTANCE_TLS_{CERT,KEY}` (server certificate of `ops-instance`, issued by Ever One for the Ever Ops tenant), `EVER_OPS_EVER_ONE_RESIDENCY` (default `eu`). Each certificate variable holds the PEM itself or the path of a PEM file. The instance listener switches on only when its certificate and key are set. The legacy names `EVER_OPS_PLATFORM_*` (`EVER_OPS_PLATFORM_CA_FILE` → `EVER_OPS_EVER_ONE_API_CA`), `EVER_OPS_INSTANCE_TLS_{CERT,KEY}_FILE` and `EVER_OPS_INSTANCE_CA_FILE` (→ `EVER_OPS_EVER_ONE_CA_BUNDLE`) are still read while the current name is unset, with a boot warning (and a louder one when both are set). `EVER_OPS_EVER_ONE_TENANT` is not read: Ever One tenants are per provider (api-spec §8A) | api, instance, worker | hosted: yes | setting / secret |
| `EVER_OPS_EVER_NOW_URL` | hooks, worker | no (`ever_now.seller_workspace` off without it) | setting |
| `EVER_OPS_EVER_NOW_WORKSPACE_ID` / `EVER_OPS_EVER_NOW_API_KEY`, `EVER_OPS_EVER_NOW_WEBHOOK_SECRET` (**self-host**: the instance's own workspace) | hooks, worker | self-host only (on the hosted service each provider links its workspace in the app) | setting / secret |
| `EVER_OPS_PLATFORM_ENTITY` (default `ever-co`), `EVER_OPS_STRIPE_LIVE_MODE_ACK` / `EVER_OPS_STRIPE_SECRET_KEY`, `EVER_OPS_STRIPE_CONNECT_WEBHOOK_SECRET` | hooks, worker | hosted with `payouts.stripe_connect` | setting / secret |
| `EVER_OPS_EVERWORKS_URL` / `EVER_OPS_EVERWORKS_API_KEY`, `EVER_OPS_EVERWORKS_WEBHOOK_SECRET` | hooks, worker | with `everworks.door` | setting / secret |
| `EVER_OPS_GW_<TOOL>_ENABLED` / the shared apps' secrets `EVER_OPS_GW_<TOOL>_*` (gateway spec §1.4) | gateway | per tool | setting / secret |
| `EVER_OPS_FLAGS` (`payouts.stripe_connect`, `ever_now.seller_workspace`, `everworks.door`, …), `EVER_OPS_MONEY_MODE` (`ledger` \| `statements_only`) | all | no | setting |
| `EVER_OPS_RETENTION_{MIN,MAX,DEFAULT}_DAYS` (7 / 180 / 30) | api, worker | no | setting |
| `EVER_OPS_GLITCHTIP_DSN` (server; a process running one role prefers `EVER_OPS_GLITCHTIP_DSN_<ROLE>` — `_API`, `_WORKER`, `_GATEWAY`, `_HOOKS`, `_INSTANCE` — for one project per app; events carry a `role` tag), `EVER_OPS_GLITCHTIP_WEB_DSN`, `EVER_OPS_GLITCHTIP_ADMIN_DSN`, `EVER_OPS_ENV` (the GlitchTip environment; default from the public host: `ops-app-dev` → `dev`, `ops-app-stage` → `stage`, `ops-app` → `prod`, else `selfhost`) | all | no (optional for self-host) | setting / secret |
| `EVER_OPS_LOG` (tracing filter), `EVER_OPS_OTLP_ENDPOINT`, `EVER_OPS_TELEMETRY` (`off`) | all | no | setting |
| `EVER_OPS_POSTHOG_HOST` / `EVER_OPS_POSTHOG_KEY` (the one PostHog outbound path: worker → PostHog, observability spec §7) | worker | no (unset = no forwarding) | setting / secret |
| `EVER_OPS_BRAND_NAME` | web, admin | self-host | setting |

Unprefixed variables (`DATABASE_URL`, `RUST_LOG`, `OTEL_*`, `OPS_*`) are **not read**; a boot check warns when one is set.

### 2.4 Secrets

- Secrets reach the process as **environment variables**; the certificate variables also take the path of a mounted
  file. Never put a secret in the repository, in an image or in a log line. Give each environment its own values.
- `EVER_OPS_CONNECTORS_KEK` (256-bit, base64) protects the tokens below. Back it up apart from the database: without it
  they cannot be read.

**Connector tokens** (customers' Slack, GitHub, Linear … grants, provider-branded app secrets and linked seller
workspaces) are **ciphertext in the database** — one data key per row, wrapped by the KEK (XChaCha20-Poly1305), `kek_id`
stored with the row. That is the single model; crypto-shredding a grant = deleting its wrapped data key.

## 3. Running on Kubernetes

There is no Helm chart. The images of §4 run as ordinary Deployments with the ports of §2. When you write your own
manifests:

- Run migrations as a Job before the new version starts, with `EVER_OPS_MIGRATE_DATABASE_URL`.
- Pull the database URLs by `secretKeyRef`, so that a missing key stops the pod instead of starting one that answers 503.
- When one variable comes from both a ConfigMap and a Secret through `envFrom`, the last source wins.
- A changed ConfigMap does not restart pods; put its checksum in a pod-template annotation.
- Keep the database out of automatic pruning.

## 4. Images (`.github/workflows/k8s-build.yml`)

- Three images: `ghcr.io/ever-co/ever-ops-server` (`ever-ops-server` + `ever-ops-admin`), `ghcr.io/ever-co/ever-ops-web`
  and `ghcr.io/ever-co/ever-ops-admin`; the all-in-one image `ghcr.io/ever-co/ever-ops` is built on `main` (§11).
- Built on push to `develop`, `stage` and `main`, tagged `:dev`, `:stage` and `:prod` + `:sha-<7>`. Deploy by `:sha-<7>`
  or by digest; the branch tags move.
- Each image passes a boot smoke before its tags are pushed (web/admin: `/healthz` answers the build sha; server:
  `ever-ops-server --version` = sha). `cargo deny` and the secret scan run in `ci.yml`. An SBOM and an image scan are not
  built.
- **Node 26** in every Dockerfile stage (the latest Node line); Rust toolchain pinned by `rust-toolchain.toml`.

## 5. Networking

- Terminate TLS in front of the app, admin and hooks origins, and set `EVER_OPS_TRUSTED_PROXY_HOPS` to the number
  of `X-Forwarded-For` hops to trust (default 1, the web server's own proxy).
- `/rt/` needs response buffering off and a long read timeout (server-sent events).
- Allow large request headers on the app and admin origins; small limits lock out signed-in users.
- The web and admin servers talk to the API only. The API talks to Postgres and Valkey; the gateway to the connected
  tools; the worker to the mail provider, Ever Now, Ever One and, when they are switched on, Stripe Connect, Ever Works
  and PostHog.
- Accept traffic on the `instance` port only from the private network of the agent machines.

## 6. Observability

Every process serves Prometheus metrics on its metrics port and logs to stdout. Metrics, labels and suggested alerts:
[`observability-spec.md`](observability-spec.md).

## 7. Ever One services and agent machines (referenced, not specified here)

The provisioner, the agent-runtime release channel and the inference gateway are Ever One plugins. Agent machines run
where Ever One's **target policy** for the tenant puts them: Kubernetes — by default a **gVisor-sandboxed pod per
instance** (`runtimeClassName: gvisor`) in a per-tenant namespace with a ResourceQuota, an egress allowlist and a volume
per instance; **KubeVirt VMs** for tenants whose policy requires VM isolation —, Hetzner, Proxmox, other clouds. The
provisioner destroys a machine at engagement end or after 72 h hibernation **only after a verified workspace export**
(start → export → verify → destroy, one export per hibernation), with an audit record.

Ever Ops's only obligations: hold the client certificate and API credentials for the Ever One APIs, publish the
`instance` port on the private network (§1.1), forward enrollment CSRs to **Ever One, the only issuer of instance
certificates** (`spiffe://one.ever.co/instance/<id>`), and call the Provisioner API with idempotency keys.

## 8. After a deployment

Check `/healthz` on every process (it answers the running build), a sign-in, one SSE subscription, one signed webhook
test event on the hooks origin and, with agent machines, one instance-link heartbeat. To go back, run the previous image;
migrations are additive, so the older code still runs on the newer schema.

## 11. Self-host — any agency runs Ever Ops itself

The whole product is shipped for self-hosting:

| Piece | What |
|---|---|
| Image | `ghcr.io/ever-co/ever-ops:latest` and `:sha-<7>` — **all-in-one**: the `ever-ops-server` binary with every role (`--roles api,worker,gateway,instance,hooks`, default all) and the built SolidStart servers for the app and the admin under one entrypoint (architecture §12 P14); Node 26 + Rust release build; amd64 |
| Compose | `deploy/selfhost/compose.yaml` — **the only compose path** (`docker compose -f deploy/selfhost/compose.yaml up`): `ever-ops` + `postgres:17` (named volume; an init script creates the four roles of §2.1) + optional `valkey` profile + a nightly `pg_dump` sidecar into `./backups/` (data-model §12.3); `.env.example` with every variable of §2.3 documented |
| Config | env vars of §2.3 only (`EVER_OPS_` prefix, `.env` file): `EVER_OPS_MODE=selfhost`, `EVER_OPS_PUBLIC_URL` (the app) and `EVER_OPS_ADMIN_URL` (the admin, on its own port or host), `EVER_OPS_BRAND_NAME`, `EVER_OPS_DATABASE_URL` / `EVER_OPS_WORKER_DATABASE_URL` / `EVER_OPS_MIGRATE_DATABASE_URL`, `EVER_OPS_STORAGE` (not built), `EVER_OPS_EVER_ONE_URL` + client credentials (a self-hosted Ever One or Ever's hosted one), mail (SMTP or Resend), OIDC issuer (optional; magic link works without), `EVER_OPS_EVER_NOW_URL` + `EVER_OPS_EVER_NOW_{WORKSPACE_ID,API_KEY,WEBHOOK_SECRET}` (optional: the instance's **own** credentials for the seller-workspace API of hosted Ever Now or of a self-hosted Ever Now), `EVER_OPS_CONNECTORS_KEK`, `EVER_OPS_TOTP_KEY`, `EVER_OPS_GLITCHTIP_DSN` (optional), retention bounds (`EVER_OPS_RETENTION_MIN_DAYS=7`, `EVER_OPS_RETENTION_MAX_DAYS=180`, default 30). **No payment keys**: Ever Ops takes no purchases; the `.env` holds the secrets |
| Feature flags off by default | `payouts.stripe_connect` (hosted only — a self-hosted listing is paid by Ever Now directly to the workspace owner), `ever_now.seller_workspace` (until credentials are set), `everworks.door`; the rest of the product — catalogue, teams, engagements, gate modes, console, metering, usage reports and statements, ledger, the operator slot scheduler, trials, human engagements, the retention job — is the same code |
| Two set-ups the guide covers | **Ever Ops alone** — operations only: direct engagements, usage statements, no money in Ever Ops (the agency bills its clients outside); **Ever Ops + Ever Now** — the agency points its Ever Ops at hosted Ever Now with its own seller-workspace credentials, or self-hosts Ever Now from `ever-co/now`'s self-host bundle next to Ever Ops (one compose project, separate databases), and gets listings, checkout, the trial slot and payouts to itself as workspace owner |
| Agent machines | a self-hosted Ever One or Ever's hosted one (`EVER_OPS_EVER_ONE_URL`), with the tenant's target policy (Kubernetes default: gVisor-sandboxed pod per instance; KubeVirt or Hetzner / Proxmox by policy) and export-before-destroy; exports land in the target's storage for the configured retention |
| First run | `docker compose -f deploy/selfhost/compose.yaml up` → migrations (refused if the backup check fails, unless `--i-have-a-backup`) → `ever-ops-admin seed --set selfhost` (data-model §9 item 13) → the first owner signs in by magic link and becomes provider owner + staff |
| Kubernetes | the same image with `--roles` split across Deployments; there is no Helm chart |
| Upgrades | migrations are additive (data-model §7) and run at start; no downgrade path other than restore from backup |
| Support boundary | Ever does not operate self-hosted instances |

CI proves it on every merge to `develop` and `main`: the self-host smoke of the testing strategy (§6.6) boots the
compose file on a runner, migrates, seeds, signs in by magic link, checks every role, the admin's own origin and the
hosted-only routes, restarts (a migration no-op), then tears down. A failing self-host smoke blocks the release tag.

## 12. Bootstrap — from a fresh clone to a running stack

| Tool | Version | Pinned in |
|---|---|---|
| Node | 26.x (the latest Node line) | `.nvmrc`, `package.json` `engines`, every Dockerfile stage |
| pnpm | 10.x | `package.json` `packageManager` (Corepack) |
| turbo, Biome | as pinned | root `devDependencies` |
| Rust | the stable channel pinned in `rust-toolchain.toml` with clippy, rustfmt, rust-src, rust-analyzer | `rust-toolchain.toml`, `[workspace.package] rust-version` |
| `just`, Docker (Compose v2) | current | — |

```
corepack enable                        # pnpm from "packageManager"
rustup show                            # installs the pinned toolchain
pnpm install --frozen-lockfile
just db                                # a throwaway Postgres 17 for tests on 127.0.0.1:55439
just preflight                         # tools/preflight.sh: fmt, clippy -D warnings, cargo test, cargo deny,
                                       # tier/purity/tenancy checkers, biome, typecheck, vitest, css budget
just serve                             # `ever-ops-server` with every role against a local database; the web apps run from
                                       # `pnpm build` with `node apps/web/serve.mjs` and `node apps/admin/serve.mjs`
docker compose -f deploy/selfhost/compose.yaml up   # the all-in-one image + Postgres (the one compose path)
```

Local config is a `.env` copied from `deploy/selfhost/.env.example` (§2.3 names); no TOML. `preflight` fails when no Postgres is reachable, so `just db` comes first.
