# Ever Ops as an Ever One app

`app.json` is an example Ever Ops manifest for Ever One (spec 021 in `ever-co/one`). `ever-one apps render` turns it into
the GitOps files of one environment (`apps/ever-ops-<env>/`, `argocd/applications/ever-ops-<env>.json`,
`apps/databases/database-ever-ops-<env>.json`). Copy the manifest to a private configuration repository. Replace the
example repository name and matching secret paths, domains, mail sender, OIDC issuers and client IDs before
rendering. Review database names, image references and the API service name for your installation.
Keep credentials in the configured secret store. Never edit rendered files by hand.

Run these commands from your configuration repository after setting `GITOPS_CHECKOUT` to the output directory.

```sh
ever-one apps validate deploy/ever-one/app.json
ever-one apps render deploy/ever-one/app.json --env dev --out "$GITOPS_CHECKOUT"   # or --env stage / --env prod
```

The variables are described in
[`docs/specs/deployment-spec.md`](../../docs/specs/deployment-spec.md) §2.3. Without Kubernetes, use the compose stack
in [`deploy/selfhost/`](../selfhost/README.md).

## What runs

| Process  | Image             | What                                                                                                                                     |
| -------- | ----------------- | ---------------------------------------------------------------------------------------------------------------------------------------- |
| `server` | `ever-ops-server` | `ever-ops-cli migrate`, then `ever-ops --roles api,worker,hooks` (API on 8080, inbound webhooks on 8082, `/healthz` + `/readyz` on 9090) |
| `web`    | `ever-ops-web`    | the customer app; it proxies `/v1/`, `/rt/` and `/og/` to the API                                                                        |
| `admin`  | `ever-ops-admin`  | the staff console, on an origin of its own                                                                                               |

The manifest starts the server's two programs by their old names. In the image `ever-ops` is a link to
`ever-ops-server` and `ever-ops-cli` a link to `ever-ops-admin`, so one manifest runs images from before and after
the rename. Change `command` in `app.json` to the new names only when every environment runs an image that has them.

Sign-in mail goes through Resend from `EVER_OPS_MAIL_FROM` (config only, no default in code); the sender's domain must
be verified in Resend (SPF/DKIM) before mail delivers.

## Ever Now

Purchases on Ever Now reach Ever Ops through the `hooks` role (`docs/specs/now-sync-spec.md`):

- Route `hooks`: `<hooks host>/v1/webhooks/` → `server:hooks` (8082). Only that path: the host serves nothing else. It
  is public and has no gate; every delivery is verified by its signature. Ever Now accepts only an `https` endpoint, so
  it calls this public name (`EVER_OPS_HOOKS_URL`), never an in-cluster address.
- `EVER_OPS_FLAGS=ever_now.seller_workspace` turns the seller-workspace link on.
- `EVER_OPS_EVER_NOW_URL`: Ever Now's public origin. Its web passes the workspace credential through to its API, and the
  same origin is what profile links are built from.
- `EVER_OPS_EVER_NOW_PUSH` stays unset: on a hosted instance the worker only reads Ever Now.
- The workspace credential is never in the manifest: it is given once to `ever-ops-admin ever-now link-workspace` in the
  environment, and stored sealed under `EVER_OPS_CONNECTORS_KEK`.

## Sign-in

Magic link always works. The OIDC buttons come from the issuer lists in `env` (`<id>|<issuer>|<client id>`,
comma-separated, in button order; `crates/auth/src/issuers.rs`): `EVER_OPS_OIDC_ISSUERS` for the customer app,
`EVER_OPS_OIDC_ADMIN_ISSUERS` for the staff console. Each origin has its own client. The known ids are `ever_id` and
`rauthy`; a self-hosted installation lists its own provider's issuer.

Each listed issuer reads its client secret from `EVER_OPS_OIDC_<ID>_CLIENT_SECRET` (web) or
`EVER_OPS_OIDC_ADMIN_<ID>_CLIENT_SECRET` (admin), and the server refuses to start when one is missing, so add the secret
before the issuer.

## Things the generic render does not say

The render's README is written for an app with one database role. Ever Ops has four (data-model §2), and its
migrations name three of them, so when several environments share one database server the roles are created by hand
before the first sync:

| Role                                             | Attributes                                                                     | Used by                  | Secret key                                                           |
| ------------------------------------------------ | ------------------------------------------------------------------------------ | ------------------------ | -------------------------------------------------------------------- |
| `ever_ops_<env>` (owner)                         | `LOGIN`, owns the database                                                     | `ever-ops-admin migrate` | `EVER_OPS_MIGRATE_DATABASE_URL`                                      |
| `ever_ops_app_<env>`                             | `LOGIN`, member of `ever_ops_app`; row-level security applies                  | api roles                | `EVER_OPS_DATABASE_URL` (the render points it at the session pooler) |
| `ever_ops_worker_<env>`                          | `LOGIN BYPASSRLS`, member of `ever_ops_worker`                                 | worker, auth lookups     | `EVER_OPS_WORKER_DATABASE_URL`                                       |
| `ever_ops_app`, `ever_ops_worker`, `ever_ops_ro` | `NOLOGIN` group roles the migrations grant to (`ever_ops_ro` also `BYPASSRLS`) | every environment        | none                                                                 |

`EVER_OPS_DATABASE_URL` must be an `ever_ops_app_<env>` role, never the owner: the owner bypasses row-level security.

Role names are server-wide, and the migrations name `ever_ops_app`, `ever_ops_worker` and `ever_ops_ro`. On a shared
server those stay `NOLOGIN` group roles that every environment's database grants to. Each environment logs in
with its own members of them, and each database admits only its own environment:

```sql
CREATE ROLE ever_ops_app_<env> LOGIN INHERIT CONNECTION LIMIT <n> PASSWORD '…';
GRANT ever_ops_app TO ever_ops_app_<env>;
-- BYPASSRLS is a role attribute: membership does not pass it on.
CREATE ROLE ever_ops_worker_<env> LOGIN INHERIT BYPASSRLS CONNECTION LIMIT <n> PASSWORD '…';
GRANT ever_ops_worker TO ever_ops_worker_<env>;
REVOKE CONNECT, TEMPORARY ON DATABASE ever_ops_<env> FROM PUBLIC;
GRANT CONNECT ON DATABASE ever_ops_<env> TO ever_ops_<env>, ever_ops_app_<env>, ever_ops_worker_<env>;
```

Also grant `CONNECT` to your metrics exporter's role, if it has one. Row-level security policies are `TO ever_ops_app`,
so they apply to its members. The seeds' temporary tables run as the owner, which keeps `TEMPORARY`.

Migrations run when the server starts. A pending migration on a database that holds data stops the new pod until
`EVER_OPS_MIGRATE_ARGS` holds `--i-have-a-backup`: prove a backup first, then set it. Leave it empty in production.
