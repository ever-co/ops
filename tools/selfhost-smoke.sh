#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# The self-host smoke (testing-strategy §6.6): boots the all-in-one image + Postgres
# through the ONE compose path and proves, on the running containers:
#   1. migrations ran on a fresh database; the seed made the first owner provider owner + staff;
#   2. every role answers and reports this build (`/v1/meta` build == EVER_OPS_BUILD_SHA — the marker);
#   3. the landing page is server-rendered, dark by default, with its CSS inlined (≤ 64 KB);
#   4. magic-link sign-in end to end (Mailpit) → `/hello` greets the owner with the provider;
#   5. the staff admin answers on its own origin with noindex;
#   6. hosted-only routes answer `404 feature_disabled`;
#   7. a restart is a migration no-op; logs carry no session or sign-in token.
# Usage: tools/selfhost-smoke.sh [--keep]   (CI: copies deploy/selfhost/ci.env to .env)
set -euo pipefail
cd "$(dirname "$0")/.."

KEEP=0
[ "${1:-}" = "--keep" ] && KEEP=1
export EVER_OPS_BUILD_SHA="${EVER_OPS_BUILD_SHA:-$(git rev-parse --short HEAD)}"
export EVER_OPS_IMAGE="${EVER_OPS_IMAGE:-ever-ops-allinone:smoke}"
ENV_FILE=deploy/selfhost/.env
if [ ! -f "$ENV_FILE" ] || [ "${EVER_OPS_SMOKE_USE_CI_ENV:-1}" = "1" ]; then cp deploy/selfhost/ci.env "$ENV_FILE"; fi
# shellcheck disable=SC1090
set -a; . "$ENV_FILE"; set +a
COMPOSE=(docker compose -f deploy/selfhost/compose.yaml --profile dev)
WEB=http://127.0.0.1:${EVER_OPS_WEB_PUBLISH:-3000}
ADMIN=http://127.0.0.1:${EVER_OPS_ADMIN_PUBLISH:-3001}
MAIL=http://127.0.0.1:${EVER_OPS_MAILPIT_PUBLISH:-8025}
JAR="$(mktemp)"

pass() { printf 'ok   %s\n' "$*"; }
fail() {
  printf 'FAIL %s\n' "$*" >&2
  "${COMPOSE[@]}" logs --no-color --tail=80 ever-ops >&2 || true
  exit 1
}
# The backup sidecar writes its dumps into deploy/selfhost/backups as root: remove them through a container, or a
# runner that deletes its working directory afterwards (the in-cluster act runner does) fails on them.
cleanup() {
  rm -f "$JAR"
  [ "$KEEP" = 1 ] && return 0
  "${COMPOSE[@]}" down -v >/dev/null 2>&1 || true
  if [ -d deploy/selfhost/backups ]; then
    docker run --rm -v "$PWD/deploy/selfhost/backups:/b" postgres:17 sh -c 'rm -f /b/ever_ops-*.dump' >/dev/null 2>&1 || true
  fi
}
trap cleanup EXIT

echo "── building and starting (build ${EVER_OPS_BUILD_SHA})"
"${COMPOSE[@]}" up -d --build

echo "── waiting for the web server"
for _ in $(seq 1 120); do
  curl -fsS "$WEB/healthz" >/dev/null 2>&1 && break
  sleep 2
done
curl -fsS "$WEB/healthz" >/dev/null || fail "web /healthz never answered"

logs="$("${COMPOSE[@]}" logs --no-color ever-ops)"
grep -q "migrate: applied" <<<"$logs" && grep -q "to a fresh database" <<<"$logs" || fail "migrations did not run on a fresh database"
pass "migrations applied to a fresh database"
grep -q "seed selfhost: provider ${EVER_OPS_SEED_PROVIDER_SLUG}" <<<"$logs" || fail "self-host seed did not run"
pass "self-host seed: provider ${EVER_OPS_SEED_PROVIDER_SLUG}, owner ${EVER_OPS_SEED_OWNER_EMAIL}"

# The web answers /healthz before the API role listens (they start side by side in the container): on a busy
# runner the proxy answered 502 here. Wait for the API through the proxy, then assert.
for _ in $(seq 1 60); do
  curl -fsS "$WEB/v1/meta" >/dev/null 2>&1 && break
  sleep 2
done
meta="$(curl -fsS "$WEB/v1/meta")" || fail "/v1/meta never answered through the web proxy"
grep -q "\"build\":\"${EVER_OPS_BUILD_SHA}\"" <<<"$meta" || fail "/v1/meta does not report build ${EVER_OPS_BUILD_SHA}: $meta"
grep -q '"commerce":false' <<<"$meta" || fail "/v1/meta must say commerce:false"
pass "/v1/meta through the web proxy reports build ${EVER_OPS_BUILD_SHA} (marker) and commerce:false (control)"
web_health="$(curl -fsS "$WEB/healthz")"
grep -q "\"build\":\"${EVER_OPS_BUILD_SHA}\"" <<<"$web_health" || fail "web /healthz build mismatch: $web_health"
pass "web /healthz reports build ${EVER_OPS_BUILD_SHA}"
"${COMPOSE[@]}" exec -T ever-ops ever-ops-admin healthcheck --url http://127.0.0.1:8080/healthz >/dev/null || fail "api role /healthz"
"${COMPOSE[@]}" exec -T ever-ops ever-ops-admin healthcheck --url http://127.0.0.1:8082/healthz >/dev/null || fail "hooks role /healthz"
"${COMPOSE[@]}" exec -T ever-ops ever-ops-admin healthcheck --url http://127.0.0.1:8081/healthz >/dev/null || fail "gateway role /healthz"
"${COMPOSE[@]}" exec -T ever-ops ever-ops-admin healthcheck --url http://127.0.0.1:8443/healthz >/dev/null || fail "instance role /healthz"
"${COMPOSE[@]}" exec -T ever-ops ever-ops-admin healthcheck --url http://127.0.0.1:9090/healthz >/dev/null || fail "metrics /healthz"
# the old name of the maintenance tool still works in the image
"${COMPOSE[@]}" exec -T ever-ops ever-ops-cli healthcheck --url http://127.0.0.1:9090/healthz >/dev/null || fail "old name ever-ops-cli"
pass "roles api, hooks, gateway, instance and the metrics port answer /healthz"

landing="$(curl -fsS "$WEB/")"
grep -q 'data-theme="dark"' <<<"$landing" || fail "landing is not dark by default"
grep -q '<style data-href=' <<<"$landing" || fail "landing CSS was not inlined (64 KB budget)"
grep -q 'action="/sign-in"' <<<"$landing" || fail "landing has no sign-in form"
pass "landing: SSR, dark by default, CSS inlined, sign-in form"

code="$(curl -s -o /dev/null -w '%{http_code}' -X POST --data-urlencode "email=${EVER_OPS_SEED_OWNER_EMAIL}" "$WEB/sign-in")"
[ "$code" = 303 ] || fail "POST /sign-in answered $code"
link=""
for _ in $(seq 1 20); do
  link="$(curl -fsS "$MAIL/api/v1/search?query=to:${EVER_OPS_SEED_OWNER_EMAIL}" \
    | node -e 'let s="";process.stdin.on("data",d=>s+=d).on("end",async()=>{const m=JSON.parse(s).messages?.[0];if(!m)return;const r=await fetch(process.argv[1]+"/api/v1/message/"+m.ID);const t=(await r.json()).Text;const l=t.match(/https?:\/\/\S+\/auth\/magic\?token=\S+/);if(l)process.stdout.write(l[0])})' "$MAIL" || true)"
  [ -n "$link" ] && break
  sleep 1
done
[ -n "$link" ] || fail "no sign-in mail reached Mailpit"
path="/auth/magic?${link#*\?}"
code="$(curl -s -c "$JAR" -o /dev/null -w '%{http_code}' "$WEB$path")"
[ "$code" = 303 ] || fail "magic link answered $code"
hello="$(curl -fsS -b "$JAR" "$WEB/hello")"
grep -q 'data-testid="hello"' <<<"$hello" || fail "/hello did not greet the signed-in owner"
grep -q "${EVER_OPS_SEED_PROVIDER_NAME}" <<<"$hello" || fail "/hello does not list the provider"
pass "magic-link sign-in → /hello greets the owner of ${EVER_OPS_SEED_PROVIDER_NAME}"

curl -fsS "$ADMIN/healthz" >/dev/null || fail "admin /healthz"
admin_headers="$(curl -fsS -D - -o /dev/null "$ADMIN/")"
grep -qi '^x-robots-tag: noindex' <<<"$admin_headers" || fail "admin is not noindex"
pass "staff admin answers on its own origin, noindex"

hooks="$("${COMPOSE[@]}" exec -T ever-ops node -e 'fetch("http://127.0.0.1:8082/v1/webhooks/stripe/connect",{method:"POST"}).then(async r=>process.stdout.write(r.status+" "+await r.text()))')"
grep -q '^404 .*feature_disabled' <<<"$hooks" || fail "hosted-only webhook route: $hooks"
pass "hosted-only route answers 404 feature_disabled"

"${COMPOSE[@]}" restart ever-ops >/dev/null
for _ in $(seq 1 60); do curl -fsS "$WEB/healthz" >/dev/null 2>&1 && break; sleep 2; done
# Capture the logs first: `logs | grep -q` under pipefail fails when grep exits early and the writer
# gets EPIPE (flaky once the log outgrows the pipe buffer).
logs_after="$("${COMPOSE[@]}" logs --no-color ever-ops)"
grep -q "migrate: nothing to apply" <<<"$logs_after" || fail "restart was not a migration no-op"
pass "restart: migrations are a no-op"

all_logs="$("${COMPOSE[@]}" logs --no-color)"
if grep -Eq 'ops_sess_[A-Za-z0-9_-]{20}|ops_ml_[A-Za-z0-9_-]{20}|smoketest(owner|app|worker|ro|superuser)' <<<"$all_logs"; then
  fail "logs contain a session token, a sign-in token or a database password"
fi
pass "logs carry no session token, sign-in token or password"

echo "selfhost-smoke: green (build ${EVER_OPS_BUILD_SHA})"
