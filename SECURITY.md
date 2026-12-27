# Security Policy

Thank you for helping keep Ever® Ops™ and its users safe. This page explains how to report a security vulnerability
and what happens after you do.

## Supported versions

Security fixes are made on the `develop` branch and ship with the next release. We support:

| Version                                               | Supported                        |
| ----------------------------------------------------- | -------------------------------- |
| The `develop` branch and the images built from it     | Yes                              |
| The latest release, once [releases][releases] are cut | Yes                              |
| Older releases                                        | No: please upgrade to the latest |

This covers everything in this repository: the server, `ever-ops-server` (API, worker, connector gateway,
instance link and webhook roles), the `ever-ops-admin` tool, the customer app and the staff admin, the UI kit packages, and the Docker
images we publish from it (`ghcr.io/ever-co/ever-ops` and `ghcr.io/ever-co/ever-ops-*`).

## Reporting a vulnerability

**Please do not report security vulnerabilities in public GitHub issues, discussions or pull requests.**

Report them privately, in one of these two ways:

1. **GitHub private vulnerability reporting (preferred):** open
   <https://github.com/ever-co/ops/security/advisories/new>. Only you and the maintainers can see the report, and we
   can discuss it, prepare the fix in a private fork and publish the advisory from the same place.
2. **Email:** <mailto:security@ever.co>.

Please include as much of the following as you can:

- the affected component (API route, server role, web page, CLI command, Docker image) and version or commit;
- the type of issue (for example authentication bypass, missing authorization or tenant isolation, a broken approval
  gate, injection, XSS, SSRF through a connector or webhook, secret exposure);
- step-by-step instructions to reproduce it, with a proof of concept if you have one;
- the impact: what an attacker can do, and what access they need first (buyer, operator, provider, staff, an agent
  machine);
- any configuration the issue depends on (feature flags, `EVER_OPS_*` environment variables, reverse proxy, OIDC
  issuers).

Please test only against your own installation (for example the self-host compose stack in
[`deploy/selfhost/`](deploy/selfhost/README.md)). Do not test against Ever's hosted service (`ops-app.ever.co`,
`ops-admin.ever.co`) or other people's data, and do not run denial-of-service or spam tests against our services.

## What happens next

- We aim to acknowledge your report promptly, and we keep you updated while we investigate and fix it.
- We fix confirmed issues on `develop`, release the fix, and publish a GitHub Security Advisory (with a CVE when one
  applies) once a fixed release is available.
- We credit reporters in the advisory, unless you ask us not to.
- Please keep the details private until the advisory is published.

## Security notes for self-hosting

- Set every password and key in `deploy/selfhost/.env` (start from
  [`deploy/selfhost/.env.example`](deploy/selfhost/.env.example)); never reuse the example values.
- Serve the customer app and the staff admin over HTTPS only, and keep the staff admin on its own origin.
- Keep the database roles as the compose file creates them: the app role the API uses is subject to row-level
  security; only the worker and read-only roles bypass it.
- The `backup` service writes a daily `pg_dump`; keep that directory on storage you back up, and take a backup before
  every upgrade (migrations refuse to run on a database that holds data until you confirm one).

[releases]: https://github.com/ever-co/ops/releases
