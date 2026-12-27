# Ever Ops Platform

[uri_ops]: https://ops.ever.co
[uri_docs]: docs/README.md
[uri_license]: https://www.apache.org/licenses/LICENSE-2.0
[uri_license_image]: https://img.shields.io/badge/License-Apache%202.0-blue.svg

![visitors](https://visitor-badge.laobi.icu/badge?page_id=ever-co.ops-platform)
[![License: Apache 2.0][uri_license_image]][uri_license]
[![Ask DeepWiki](https://deepwiki.com/badge.svg)](https://deepwiki.com/ever-co/ops)

## 🌟 What is it

[Ever® Ops™][uri_ops] - **Mission control for operated AI agents, teams and humans** - an open-source operations
engine that lets any agency run human-operated AI agents, automated agents, humans and teams for its clients.

An agency (a _provider_) defines its agents, humans and teams in Ever Ops, lists them for sale on **Ever Now** (prices,
checkout, trials, refunds and reviews live there) and runs them on **Ever One** (machines, agent runtime, inference).
Ever Ops activates buyers, provisions agents through Ever One, connects them to the buyer's tools, gives the agency's
operators a console, enforces the approval gate and meters the working hours.

**Ever Ops has no commerce**: no price lists, no checkout, no fee engine. Every price it shows comes from Ever Now.

Ever® Ops™ is a part of [Ever® Platform™](https://ever.co) - The everything platform for businesses™.

## ✨ Features

- **Provider portal** — agents, humans, teams, releases, operators and their certification, with the prices Ever Now
  holds shown read-only
- **Catalogue** — operated and automated agents, humans and teams, imported from a roster file or edited in the portal
- **Ever Now link** — the seller-workspace API: accounts and profiles written to Ever Now, its listings read back, and
  purchases received as signed webhooks
- **Activation** — the buyer picks a gate mode, a retention period (7–180 days) and the tools to connect
- **Approval gate** — three gate modes; production deploys and other sensitive actions wait for the client's explicit
  approval
- **Operator console** — engagements, approvals, work diaries and time logs
- **Hour metering** — meter events from the agent runtime, time logs and hour balances per engagement, in minutes
- **Connector gateway** — tool credentials sealed in the database; a Linear connector today, more connectors to come
- **Offboarding** — notice, handover and export steps, and the client's retention period
- **Sign-in** — magic link, TOTP second factor and OIDC (Ever ID, Rauthy)
- **Multi-tenant by design** — Postgres row-level security on every tenant table, proven by tests
- **REST API with OpenAPI**, inbound webhooks and an MCP endpoint serving read tools
- **Self-hostable** — one all-in-one image plus Postgres, through one compose file

Read more in the [documentation][uri_docs].

## 🔗 Links

- **<https://ops.ever.co>** — the Ever Ops website.
- **<https://ops-app.ever.co>** — Ever Ops hosted by Ever (customer app, operator console and provider portal).
- **<https://ever.co>** — get more information about our company products.

## 💻 Demo, Testing and Production

### Production (SaaS)

Ever® Ops™ is hosted at <https://ops-app.ever.co>. It is in pre-release, please use it cautiously.

### Testing changes locally

Use the [self-hosted stack](deploy/selfhost/README.md) with test data. To run the development checks,
follow the [contribution guide](CONTRIBUTING.md).

## 🧱 Technology Stack and Requirements

- [Rust](https://www.rust-lang.org) (1.98, pinned in `rust-toolchain.toml`) / [Axum](https://github.com/tokio-rs/axum)
  / [SQLx](https://github.com/launchbadge/sqlx) — the server and the `ever-ops-admin` tool
- [PostgreSQL](https://www.postgresql.org) 17 — the database, with row-level security for tenancy
- [SolidStart](https://start.solidjs.com) / [SolidJS](https://www.solidjs.com) / [Kobalte](https://kobalte.dev) — the
  customer app and the staff admin
- [TypeScript](https://www.typescriptlang.org), [Node.js](https://nodejs.org) (>= 26), [pnpm](https://pnpm.io) 10
  and [Turborepo](https://turbo.build/repo) — the web workspace
- [just](https://just.systems) — the task runner
- [Docker](https://www.docker.com) and [Kubernetes](https://kubernetes.io) — the self-host compose file and the hosted
  deployment

## 🧰 Apps & Packages

The repository holds a Rust workspace in tiers and a pnpm workspace
([`docs/architecture.md`](docs/architecture.md) §13):

- `crates/core` → `crates/contracts/*` → `crates/{db,auth,realtime,ledger}` → `crates/domain/*` →
  `crates/plugin-host` → `crates/plugins/*` → `crates/{api,gateway,worker,server,cli}`. No crate depends upward, and
  CI refuses a cycle (`tools/check-crate-tiers.mjs`).
- `crates/server` — one binary, `ever-ops-server --roles api,worker,gateway,instance,hooks`.
- `crates/cli` — `ever-ops-admin`: migrations, seeds, roster import, OpenAPI.
- `apps/web` — the customer app, operator console and provider portal; `apps/admin` — the staff admin.
- `packages/kit/*` — the UI kit (`@ever-ops/ui`, `@ever-ops/tokens`, `@ever-ops/messages`) and its gallery, dark by
  default ([`docs/ui-kit/README.md`](docs/ui-kit/README.md)).
- `packages/runtime/*` — the typed API client and the web servers' runtime.
- `deploy/` — the self-host compose file, the Dockerfiles and the Ever One app manifest.
- `tools/` — the CI gates and end-to-end scripts.
- `vendor/ever-one/` — Ever One's platform contract, vendored byte-identical at its git tag
  ([`vendor/ever-one/VENDORED.md`](vendor/ever-one/VENDORED.md)).

## 📄 Documentation

Start at [`docs/README.md`](docs/README.md) (scope and product definition), then
[`docs/architecture.md`](docs/architecture.md) (with the engineering principles and the repository tree) and the specs
in [`docs/specs/`](docs/specs/). The schema follows [`docs/specs/data-model.md`](docs/specs/data-model.md); the
migrations' slot map, where they differ from it, how tenancy and "no commerce" are proven, and the app-role grants are
in [`docs/data-model-implementation.md`](docs/data-model-implementation.md). How the API and the catalogue are built is
in [`docs/api-implementation.md`](docs/api-implementation.md) and
[`docs/catalogue-implementation.md`](docs/catalogue-implementation.md).

## 🚀 Quick Start

### With Docker Compose

```sh
cp deploy/selfhost/.env.example deploy/selfhost/.env    # set the passwords, your URLs, your e-mail
docker compose -f deploy/selfhost/compose.yaml up -d     # add --build to build the image from this checkout
```

Open <http://localhost:3000>, enter your e-mail and follow the link; the staff admin answers on
<http://localhost:3001>. Add `--profile dev` to catch every e-mail in Mailpit at <http://127.0.0.1:8025>. Upgrades,
backups and the Ever Now and Ever One settings are in [`deploy/selfhost/README.md`](deploy/selfhost/README.md).

### Manually

```sh
just db                       # Postgres 17 for tests on 127.0.0.1:55439
just preflight                # every CI gate (fmt, clippy, tests on real Postgres, cargo deny, checkers, web gates)
just serve                    # the server with every role (see deploy/selfhost/.env.example)
pnpm install && pnpm build    # the SolidStart apps (Node 26, pnpm 10 via corepack)
EVER_OPS_API_URL=http://127.0.0.1:8080 node apps/web/serve.mjs     # the customer app on :3000 (admin: apps/admin, :3001)
```

Configuration is environment variables only, with one prefix: `EVER_OPS_`
([`docs/specs/deployment-spec.md`](docs/specs/deployment-spec.md) §2.3). `just --list` shows every task.

## 💌 Contact Us

- [Ever.co Website Contact Us page](https://ever.co/contacts)
- For business inquiries: <mailto:ever@ever.co>
- Please report security vulnerabilities to <mailto:security@ever.co>

## 🔐 Security

Ever® Ops™ follows good security practices, but 100% security cannot be guaranteed in any software!
Ever® Ops™ is provided AS IS without any warranty. Use at your own risk!
See more details in the [LICENSE](LICENSE).

In a production setup, all client-side to server-side (backend, APIs) communications should be encrypted using
HTTPS/WSS/SSL.

If you discover any issue regarding security, please disclose the information responsibly as described in
[SECURITY.md](SECURITY.md), and not by creating a GitHub issue.

## 🛡️ License

We support the open-source community. If you're building awesome non-profit/open-source projects, we're happy to
help — feel free to contact us at <mailto:ever@ever.co> to make a request.

This software is available under the [Apache License, Version 2.0](https://www.apache.org/licenses/LICENSE-2.0)
(Apache-2.0). Every source file carries an `SPDX-License-Identifier: Apache-2.0` header, and CI refuses files without
one.

#### Please see [LICENSE](LICENSE) and [NOTICE](NOTICE) for more information on licenses

## ™️ Trademarks

**Ever**® is a registered trademark of [Ever Co. LTD](https://ever.co).
**Ever® Ops™**, **Ever® Demand™**, **Ever® Gauzy™**, **Ever® Teams™** and **Ever® Works™** are all trademarks of
[Ever Co. LTD](https://ever.co).

The code is Apache-2.0; the names are not. The trademarks may only be used with the written permission of Ever Co.
LTD. and may not be used to promote or otherwise market competitive products or services.

All other brand and product names are trademarks, registered trademarks, or service marks of their respective holders.

## 🍺 Contribute

- Please give us a :star: on Github, it **helps**!
- You are more than welcome to submit feature requests and bug reports in the
  [issues](https://github.com/ever-co/ops/issues).
- Pull requests are always welcome! Please base pull requests against the _develop_ branch and run `just preflight`
  before you push (`just hooks` installs it as a pre-push hook).
- Read [`CONTRIBUTING.md`](CONTRIBUTING.md) first. Third-party work is credited in [`CREDITS.md`](CREDITS.md).

## 💪 Thanks to our Contributors

You can view the full list of our [contributors tracked by GitHub](https://github.com/ever-co/ops/graphs/contributors).

<img src="https://contributors-img.web.app/image?repo=ever-co/ops" />

## ⭐ Star History

[![Star History Chart](https://stats-github.ever.co/svg?repos=ever-co/ops&type=Date)](https://stats-github.ever.co/#ever-co/ops&Date)

## ©️ Copyright

#### Copyright © 2026-present, Ever Co. LTD. All rights reserved

## 🔥 P.S

- If you are interested in an Open Business Management Platform (ERP/CRM/HRM), check out our open-source
  [Ever Gauzy](https://github.com/ever-co/gauzy) platform.
- Explore the rest of the [Ever Platform](https://ever.co) family of products.
- [We are Hiring: remote developers](https://github.com/ever-co/jobs#available-positions)!
