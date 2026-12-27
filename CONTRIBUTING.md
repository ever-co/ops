# Contributing

Thank you for helping. Bug reports, feature requests and pull requests are all welcome.

1. Start with [`docs/README.md`](docs/README.md) (scope) and [`docs/architecture.md`](docs/architecture.md) (the
   engineering principles and the repository tree). The design of each part is in [`docs/specs/`](docs/specs/).
2. Base pull requests on `develop`. Branches cascade `develop` → `stage` → `main`; there is no cherry-picking between
   them.
3. Set up: the Rust version in `rust-toolchain.toml`, Node.js 26, pnpm 10, Docker and [`just`](https://just.systems).
   Then:

   ```sh
   just db           # a throwaway Postgres 17 for the tests
   just preflight    # every gate CI runs: format, lints, tests, licences, checkers, web build
   just hooks        # optional: run the preflight before every push
   ```

4. A change is done when it has its docs and its tests, and updates the spec it changes. A change that touches money,
   approvals or tenant isolation needs an integration test against a real Postgres.
5. Never edit a migration that is already on `develop`: sqlx checksums the whole file, comments included. Add a new one.
6. Never edit `vendor/`: it is byte-identical to its upstream tag
   ([`vendor/ever-one/VENDORED.md`](vendor/ever-one/VENDORED.md)).
7. A new dependency needs a licence that `cargo deny` accepts (`deny.toml`). Prefer a good open-source library over
   writing your own. Files copied from another project are listed in [`CREDITS.md`](CREDITS.md) with their licence.
8. This repository is licensed under the [Apache License 2.0](LICENSE). Every new first-party source file starts with
   `SPDX-License-Identifier: Apache-2.0` in its first comment block; `tools/check-spdx.mjs` names the files that miss it.
   Do not submit code you do not hold the rights to.
9. Never commit a secret, a customer's data or a real person's contact details. Test data uses made-up names.
10. The names and logos are not licensed with the code; see [`TRADEMARKS.md`](TRADEMARKS.md).
11. Report a security vulnerability privately, as [`SECURITY.md`](SECURITY.md) describes, never in a public issue or pull
    request.
