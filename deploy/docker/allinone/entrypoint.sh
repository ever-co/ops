#!/bin/sh
# SPDX-License-Identifier: Apache-2.0
# Entrypoint of the self-host all-in-one image (deployment-spec §11 "first run"):
#   1. migrations — refused on a database that already holds data unless a backup is confirmed
#      (EVER_OPS_MIGRATE_ARGS="--i-have-a-backup" after taking one);
#   2. the self-host seed when EVER_OPS_SEED_OWNER_EMAIL is set (idempotent): the agency running the
#      instance becomes its one provider and the owner is provider owner + staff;
#   3. `ever-ops-server` with every role, the customer app (:3000) and the staff admin (:3001).
# The container stops as soon as any of the three processes stops.
set -eu

echo "ever-ops all-in-one ${EVER_OPS_BUILD_SHA:-dev}: migrating"
# shellcheck disable=SC2086
ever-ops-admin migrate ${EVER_OPS_MIGRATE_ARGS:-}

if [ -n "${EVER_OPS_SEED_OWNER_EMAIL:-}" ]; then
  ever-ops-admin seed --set selfhost
fi

ever-ops-server --roles "${EVER_OPS_ROLES:-api,worker,gateway,instance,hooks}" &
server=$!
( cd /opt/ever-ops/web && exec node serve.mjs ) &
web=$!
( cd /opt/ever-ops/admin && exec node serve.mjs ) &
admin=$!

trap 'kill -TERM "$server" "$web" "$admin" 2>/dev/null' TERM INT
# Wait until one of the processes exits, then stop the others.
while kill -0 "$server" 2>/dev/null && kill -0 "$web" 2>/dev/null && kill -0 "$admin" 2>/dev/null; do
  sleep 2
done
echo "ever-ops all-in-one: a process stopped; shutting down" >&2
kill -TERM "$server" "$web" "$admin" 2>/dev/null || true
wait
exit 1
