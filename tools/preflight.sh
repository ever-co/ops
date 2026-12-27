#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Ever Ops preflight (testing-strategy §3.1): the gates CI's `gates` job runs, in the same order,
# runnable before every push (`just preflight`, `just hooks` installs it as pre-push).
#
# Never skips: no Postgres → fail (rule 5, green by absence is red). Every checker runs its
# --self-test first, so a checker that cannot see its known-bad control fails the run.
set -euo pipefail
cd "$(dirname "$0")/.."

step() { printf '\n\033[1m── %s\033[0m\n' "$*"; }
fail() { printf '\npreflight: %s\n' "$*" >&2; exit 1; }

: "${EVER_OPS_TEST_DATABASE_URL:?EVER_OPS_TEST_DATABASE_URL must name a Postgres 17 superuser URL (run 'just db'); preflight never skips database tests}"
command -v node >/dev/null || fail "node is required (Node 26, see .nvmrc)"
command -v cargo-deny >/dev/null || fail "cargo-deny is required: cargo install cargo-deny --locked"

step "licence: LICENSE / NOTICE / SPDX headers"
node tools/check-spdx.mjs --self-test

step "rustfmt"
cargo fmt --all -- --check

step "clippy -D warnings"
cargo clippy --workspace --all-targets --locked -- -D warnings

step "tests against real Postgres (with the test floor)"
log="$(mktemp)"
cargo test --workspace --locked 2>&1 | tee "$log"
passed="$(grep -Eo 'test result: ok\. [0-9]+ passed' "$log" | awk '{s += $4} END {print s + 0}')"
if grep -Eq 'test result: FAILED|error: test failed' "$log"; then fail "tests failed"; fi
floor="$(node -e 'process.stdout.write(String(JSON.parse(require("fs").readFileSync("tools/test-floors.json","utf8")).rust))')"
echo "rust tests passed: ${passed} (floor ${floor})"
[ "${passed}" -ge "${floor}" ] || fail "only ${passed} Rust tests ran; the floor is ${floor} (tools/test-floors.json)"
rm -f "$log"

step "cargo deny (licences, bans, sources, advisories)"
cargo deny --all-features check licenses bans sources advisories

step "vendored upstream code is byte-identical to its tag (vendor/*/VENDORED.md)"
node tools/check-vendor.mjs --self-test

step "architecture: crate tiers incl. the domain tier"
node tools/check-crate-tiers.mjs --self-test

step "tenancy: RLS on every tenant table, tenant keys in queries (P8)"
node tools/check-tenancy.mjs --self-test

step "no commerce in Ever Ops (M9)"
mkdir -p target
cargo run -q --locked -p ever-ops-admin -- openapi > target/openapi.json
node tools/check-no-commerce.mjs --self-test
node tools/check-no-commerce.mjs target/openapi.json

step "disclosure strings say \"via Ever\" (T15)"
node tools/check-disclosure.mjs --self-test

step "metric registry: every emitted metric is in observability-spec §2 with its type"
node tools/check-metrics.mjs --self-test

step "working-tree secret scan"
node tools/check-secrets.mjs --self-test

step "ci-complete aggregator control"
node tools/ci-complete.mjs --self-test

step "anti-absence: no skipped or focused test outside quarantine/ (testing-strategy §3.4)"
node tools/check-no-skips.mjs --self-test

step "the gate of the gates: every checker has a control and runs with --self-test"
node tools/check-gates.mjs --self-test

if [ -f package.json ]; then
  step "web: install, biome, typecheck, unit tests, inline-CSS budget"
  pnpm install --frozen-lockfile
  pnpm run gates
fi

printf '\n\033[1mpreflight: all gates green\033[0m\n'
