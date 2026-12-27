# Self-hosting Ever Ops

Ever Ops is Apache-2.0 and self-hostable by any agency: one all-in-one image (`ghcr.io/ever-co/ever-ops`, the
`ever-ops-server` binary with every role plus the customer app and the staff admin) and Postgres 17, through **one
compose file** (deployment-spec §11, §12).

## First run

```
cp deploy/selfhost/.env.example deploy/selfhost/.env    # set the passwords, your URLs, your e-mail
docker compose -f deploy/selfhost/compose.yaml up -d     # add --build to build the image from this checkout
```

1. Postgres starts and creates the four Ever Ops roles (`ever_ops_owner`, `ever_ops_app`, `ever_ops_worker`, `ever_ops_ro`)
   and the `ever_ops` database (`initdb/01-ever-ops.sh`).
2. The container migrates the fresh database, seeds **your agency as the instance's one provider** with
   `EVER_OPS_SEED_OWNER_EMAIL` as provider owner and staff (idempotent), then starts every role.
3. Open `EVER_OPS_PUBLIC_URL` (default http://localhost:3000), enter your e-mail, follow the link. The staff admin
   answers on `EVER_OPS_ADMIN_URL` (default http://localhost:3001).

To try it without a mail server, start the `dev` profile: Mailpit catches every e-mail at http://127.0.0.1:8025.

```
docker compose -f deploy/selfhost/compose.yaml --profile dev up -d
```

## Upgrades and backups

- The `backup` service writes a `pg_dump` into `./backups` every 24 h. Keep that directory on storage you back up.
- Migrations are additive and immutable. On a database that already holds data, `ever-ops-admin migrate` refuses to
  apply new migrations until you confirm a backup: take one, set `EVER_OPS_MIGRATE_ARGS=--i-have-a-backup` for that
  start, then clear it again.
- There is no downgrade path other than restoring a backup.

## Two set-ups

- **Ever Ops alone — operations only.** Direct engagements, usage statements, no money inside Ever Ops: your agency
  bills its clients outside Ever Ops.
- **Ever Ops + Ever Now.** Point `EVER_OPS_EVER_NOW_URL` and your own `EVER_OPS_EVER_NOW_WORKSPACE_ID` /
  `EVER_OPS_EVER_NOW_API_KEY` / `EVER_OPS_EVER_NOW_WEBHOOK_SECRET` at hosted Ever Now (or a self-hosted Ever Now, both
  Apache-2.0) and turn on `ever_now.seller_workspace`: listings, checkout and the trial slot live in Ever Now, which
  pays your workspace directly.

Agent machines come from Ever One — your own or Ever's hosted one (`EVER_OPS_EVER_ONE_URL`).

## Proof

`tools/selfhost-smoke.sh` boots this compose file, signs in by magic link through Mailpit and checks the build
marker; CI runs it on every change to what it boots (`.github/workflows/selfhost-smoke.yml`).

Ever does not operate self-hosted instances: you run, back up and upgrade your own.
