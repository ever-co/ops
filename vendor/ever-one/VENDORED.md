# Vendored: Ever One's platform contract (`platform-api-v1.0.0`)

| | |
|---|---|
| **Source repository** | `ever-co/one` (Ever One, an Ever product like Ever Ops) |
| **Version** | `platform-api-v1.0.0`: version 1.0.0 of Ever One's platform contract (Ever One's spec `specs/014-ever-one-platform-api/`) |
| **Licence** | Apache-2.0 — upstream [`LICENSE`](LICENSE) copied unchanged; every crate manifest says `license = "Apache-2.0"` |
| **Why vendored** | Ever Ops builds without fetching Ever One: the contract's crates live here, and `SHA256SUMS` pins every file. |

## What is here

| Directory | Upstream path | Crate | Used by Ever Ops |
|---|---|---|---|
| `platform-api/` | `crates/contracts/platform-api` | `ever-one-platform-api` | wire types of the Provisioner API v1 and the Inference control API v1, the problem set, caller identity, the target-policy engine, the OpenAPI documents |
| `instance-proto/` | `crates/contracts/instance-proto` | `ever-one-instance-proto` | the Runtime API Ever Ops serves on `ops-instance.ever.co` (enrollment, link frames, meter events, …) |
| `platform-client/` | `crates/platform-client` | `ever-one-platform-client` | the client `crates/plugins/platform-ever-one` calls Ever One with (mTLS caller certificate `spiffe://one.ever.co/caller/ever-ops/<env>`) |
| `platform-fake/` | `crates/platform-fake` | `ever-one-platform-fake` | the in-memory platform API Ever Ops's tests run against (**dev-dependency / tests only** — `tools/check-crate-tiers.mjs` rule 5) |

Not vendored: `ever-one-platform-conformance` (Ever One runs it against its fake and its real service; Ever Ops
does not need it to consume the API).

## Rules

1. **Sources are byte-identical to the tag**, except the one local change listed under "Local changes" below.
   `SHA256SUMS` lists the SHA-256 of every file as vendored; `tools/check-vendor.mjs` (preflight, CI) fails on any
   difference and on any file that is not upstream. Fix bugs upstream in `ever-co/one`, tag a new
   `platform-api-v*`, re-sync.
2. **Only the manifests are rewritten** (`*/Cargo.toml`, not in `SHA256SUMS`): Ever One's workspace-inherited keys
   (`version`, `edition`, `rust-version`, `license`, `repository`, `authors`, `publish`) are written out, dependencies
   resolve through Ever Ops's `[workspace.dependencies]`, and `ever-one-platform-client` pins `reqwest` 0.12 (Ever One's
   line; the source calls `use_rustls_tls()`), next to Ever Ops's own reqwest 0.13. `Cargo.lock` pins the versions
   Ever One's lock had at the tag for `utoipa` 5.5.0, `ulid` 1.2.1, `rust_decimal` 1.43.0, `rcgen` 0.14.10 and
   `reqwest` 0.12.28 (the vendored golden OpenAPI tests depend on them).
3. **Outside the tiers.** The crates are workspace members (so `cargo test --workspace` runs their own tests, and
   clippy / rustfmt cover them under the same lints Ever One uses); `tools/check-crate-tiers.mjs` places
   `vendor/<origin>/<crate>` outside the frozen tiers, refuses any vendored → `ever-ops-*` edge, and refuses
   `ever-one-platform-fake` as a normal dependency of an Ever Ops crate. `tools/check-spdx.mjs` exempts `vendor/` from
   the per-file SPDX header only while this file, an Apache-2.0 `LICENSE` and Apache-2.0 manifests are present.
4. **Caller registration.** Ever Ops is Ever One caller **`ever-ops`** with `required_labels: ["engagement"]` (spec 014
   §2.5 #10): every machine Ever Ops requests carries the label `engagement=<engagement id>`. Tests register the
   caller that way in `platform-fake`'s `FakeConfig.callers`; the real service's `provisioner.callers` config gets the
   same entry when Ever Ops is enrolled.

## Local changes

- **The product name.** The prose and OpenAPI descriptions say Ever Ops, the tests and the fake register caller
  `ever-ops`, and `instance-proto`'s enrollment-host constant is `EVER_OPS_ENROLLMENT_HOST` =
  `ops-instance.ever.co`. Nothing else differs from the tag; `SHA256SUMS` lists the renamed bytes. The next re-sync
  from an Ever One tag that has the same names drops this section.
- **Ever product names.** The sources use the current Ever names (`ever-one*` crates and headers, Ever One, Ever Now,
  the runtime `ever-zero`, the SPIFFE and label domain (`spiffe://one.ever.co/…`, `one.ever.co/mode`),
  `X-Ever-Fake-Caller`); `SHA256SUMS` lists those bytes. Ever One's `develop` uses the same names, so the next re-sync
  drops this item too.

## Re-sync (a new tag, or when CI can read `ever-co/one`)

```bash
TAG=platform-api-v1.0.0                     # the new tag
ONE=/path/to/ever-co/one                    # a clone with the tag fetched
cd "$(git rev-parse --show-toplevel)"
tmp="$(mktemp -d)"
git -C "$ONE" archive "$TAG" crates/contracts/platform-api crates/contracts/instance-proto \
  crates/platform-client crates/platform-fake LICENSE | tar -x -C "$tmp"
for pair in contracts/platform-api:platform-api contracts/instance-proto:instance-proto \
            platform-client:platform-client platform-fake:platform-fake; do
  src="$tmp/crates/${pair%%:*}"; dst="vendor/ever-one/${pair##*:}"
  diff -u "$dst/Cargo.toml" "$src/Cargo.toml" || true      # review upstream manifest changes by hand
  cp "$dst/Cargo.toml" "$tmp/keep.toml"; rm -rf "$dst"; cp -r "$src" "$dst"; cp "$tmp/keep.toml" "$dst/Cargo.toml"
done
cp "$tmp/LICENSE" vendor/ever-one/LICENSE
( cd "$ONE" && git ls-tree -r --name-only "$TAG" crates/contracts/platform-api crates/contracts/instance-proto \
      crates/platform-client crates/platform-fake LICENSE | grep -v Cargo.toml | while read -r f; do
    printf '%s  %s\n' "$(git show "$TAG:$f" | sha256sum | cut -d' ' -f1)" "$(echo "$f" | sed -e 's#crates/contracts/##' -e 's#crates/##')"
  done ) > vendor/ever-one/SHA256SUMS
node tools/check-vendor.mjs --self-test && cargo test -p ever-one-platform-api -p ever-one-instance-proto \
  -p ever-one-platform-client -p ever-one-platform-fake
```

Update the version in the table above in the same PR. **When `ever-co/ops` CI can read `ever-co/one`**, replace
the four `[workspace.dependencies]` path entries with `{ git = "ssh://git@github.com/ever-co/one.git", tag = "…" }`,
add the git source to `deny.toml` `[sources] allow-git`, and delete this tree in the same PR (the no-removal rule's
"replaced by the real thing" case).
